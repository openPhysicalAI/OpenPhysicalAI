//! Trusted Python/PyArrow decoder with a verified, bounded object-range broker.
//! The child sees byte offsets and JSON only: never credentials, URLs, or local paths.
use super::*;
use std::{process::Stdio, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const HELPER: &str = include_str!("lerobot_parquet.py");
const MAX_OBJECT: u64 = 64 * 1024 * 1024 * 1024;
const MAX_RANGE: u64 = 1024 * 1024;
const MAX_DOWNLOADED: u64 = 64 * 1024 * 1024;
const MAX_REQUESTS: usize = 128;
const MAX_OUTPUT: usize = 512 * 1024;
static WORKERS: std::sync::LazyLock<tokio::sync::Semaphore> =
    std::sync::LazyLock::new(|| tokio::sync::Semaphore::new(2));

async fn monitor_rss(pid: u32) -> Result<Value, ApiError> {
    if !cfg!(target_os = "macos") {
        return std::future::pending().await;
    }
    loop {
        let report = tokio::time::timeout(
            Duration::from_secs(1),
            tokio::process::Command::new("/bin/ps")
                .args(["-o", "rss=", "-p", &pid.to_string()])
                .env_clear()
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| failure())?
        .map_err(|_| failure())?;
        if report.status.success() {
            let rss = std::str::from_utf8(&report.stdout)
                .ok()
                .and_then(|value| value.trim().parse::<u64>().ok())
                .ok_or_else(failure)?;
            if rss > 512 * 1024 {
                return Err(ApiError::unavailable(
                    "Parquet reader exceeded its 512 MiB memory budget",
                ));
            }
        } else {
            let alive = tokio::process::Command::new("/bin/kill")
                .args(["-0", &pid.to_string()])
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status()
                .await
                .map_err(|_| failure())?;
            if alive.success() {
                return Err(failure());
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn failure() -> ApiError {
    ApiError::unavailable("Parquet reader failed within its configured resource limits")
}

fn validate_range(
    value: &Value,
    object_size: u64,
    downloaded: u64,
    count: usize,
) -> Result<(u64, u64), ApiError> {
    let offset = value["offset"].as_u64().ok_or_else(failure)?;
    let length = value["length"].as_u64().ok_or_else(failure)?;
    if length == 0
        || length > MAX_RANGE
        || offset
            .checked_add(length)
            .is_none_or(|end| end > object_size)
        || downloaded
            .checked_add(length)
            .is_none_or(|sum| sum > MAX_DOWNLOADED)
        || count >= MAX_REQUESTS
    {
        return Err(ApiError::bad_request(
            "Parquet range exceeded the bounded read budget",
        ));
    }
    Ok((offset, length))
}

async fn run(
    source: Option<(&ObjectStorageConfig, &str, u64, &str)>,
    mut request: Value,
) -> Result<Value, ApiError> {
    let _permit = tokio::time::timeout(Duration::from_secs(5), WORKERS.acquire())
        .await
        .map_err(|_| ApiError::unavailable("Dataset reader is busy; try again shortly"))?
        .map_err(|_| failure())?;
    let python = match std::env::var_os("OPENPHYSICALAI_READER_PYTHON") {
        Some(path) => std::path::PathBuf::from(path),
        None => std::env::current_dir()
            .map_err(|_| failure())?
            .join("var/plugin-runtime/bin/python"),
    };
    if !python.is_absolute() || !python.is_file() {
        return Err(ApiError::unavailable(
            "Configure trusted OPENPHYSICALAI_READER_PYTHON with pyarrow 23.0.1",
        ));
    }
    if let Some((_, _, size, _)) = source {
        if !(12..=MAX_OBJECT).contains(&size) {
            return Err(ApiError::bad_request(
                "Parquet object size is outside supported bounds",
            ));
        }
        request["transport"] = json!("range");
        request["objectSize"] = json!(size);
    }
    let header = serde_json::to_vec(&request).map_err(|_| failure())?;
    if header.len() > 16384 {
        return Err(ApiError::bad_request(
            "Parquet request exceeds its header budget",
        ));
    }
    tokio::time::timeout(Duration::from_secs(90), async {
        let mut child = tokio::process::Command::new(python)
            .args(["-I", "-c", HELPER]).env_clear()
            .env("OMP_NUM_THREADS", "1").env("OPENBLAS_NUM_THREADS", "1")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .kill_on_drop(true).spawn().map_err(|_| failure())?;
        let pid = child.id().ok_or_else(failure)?;
        let operation = async {
            let mut input = child.stdin.take().ok_or_else(failure)?;
            let mut output = BufReader::new(child.stdout.take().ok_or_else(failure)?);
            input.write_all(&header).await.map_err(|_| failure())?;
            input.write_all(b"\n").await.map_err(|_| failure())?;
            input.flush().await.map_err(|_| failure())?;
            let (mut downloaded, mut requests) = (0, 0);
            loop {
                let mut line = Vec::new();
                (&mut output).take(MAX_OUTPUT as u64 + 1).read_until(b'\n', &mut line).await.map_err(|_| failure())?;
                if line.is_empty() || line.len() > MAX_OUTPUT || !line.ends_with(b"\n") { return Err(failure()); }
                let value: Value = serde_json::from_slice(&line).map_err(|_| failure())?;
                if value["type"] == "read" {
                    let (storage, key, size, etag) = source.ok_or_else(failure)?;
                    let (offset, length) = validate_range(&value, size, downloaded, requests)?;
                    let bytes = storage_access::request_range_verified(storage.presign("GET", key, 300)?, offset, length, size, etag)
                        .await.map_err(|_| ApiError::unavailable("Parquet range read failed verification; refresh the dataset and try again"))?;
                    downloaded += length;
                    requests += 1;
                    input.write_all(format!("{{\"length\":{length}}}\n").as_bytes()).await.map_err(|_| failure())?;
                    input.write_all(&bytes).await.map_err(|_| failure())?;
                    input.flush().await.map_err(|_| failure())?;
                } else {
                    let mut result = if source.is_some() {
                        if value["type"] != "result" { return Err(failure()); }
                        value["value"].clone()
                    } else { value };
                    if !result.is_object() { return Err(failure()); }
                    drop(input);
                    if !child.wait().await.map_err(|_| failure())?.success() { return Err(failure()); }
                    if result.get("error").is_some() {
                        let reason = match result["reason"].as_str() {
                            Some("candidate_rows_limit") => "candidate row groups exceed the 2,000,000-row vectorized scan limit",
                            Some("matched_rows_limit") => "episode exceeds the 200,000-frame matched-row limit",
                            Some("selected_columns_limit") => "selected column chunks exceed the 64 MiB decoded-byte limit",
                            Some("download_budget") => "range reads exceed the 64 MiB download budget",
                            Some("request_budget") => "range reads exceed the 128-request limit",
                            Some("frame_identifiers_invalid") => "episode frame identifiers are not contiguous from zero",
                            Some("timestamps_invalid") => "episode timestamps are not finite and strictly increasing",
                            Some("global_index_invalid") => "global frame indexes do not match the requested episode interval",
                            Some("vector_shape_invalid") => "feature vector dimensions change within the episode",
                            Some("identifier_type_invalid") => "frame identifiers use unsupported non-numeric types",
                            Some("required_columns_missing") => "required episode, frame or timestamp columns are missing",
                            Some("dimensions_limit") => "selected features exceed 64 dimensions",
                            Some("footer_limit") => "footer is invalid or exceeds 4 MiB",
                            Some("metadata_layout_limit") => "Parquet layout exceeds bounded metadata limits",
                            Some("external_columns_unsupported") => "external column references are unsupported",
                            Some("output_limit") => "decoded response exceeds 512 KiB; request fewer points",
                            _ => "invalid input, unsupported columns, or a configured resource limit was exceeded",
                        };
                        let diagnostics = match (result["diagnostics"]["candidateRows"].as_u64(), result["diagnostics"]["selectedDecodedBytes"].as_u64()) {
                            (Some(rows), Some(bytes)) => format!(" (candidate rows: {rows}; selected decoded bytes: {bytes})"),
                            _ => String::new(),
                        };
                        return Err(ApiError::bad_request(format!("Parquet metadata or series could not be decoded: {reason}{diagnostics}")));
                    }
                    if source.is_some() {
                        result["rangeRequests"] = json!(requests);
                        result["downloadedBytes"] = json!(downloaded);
                        result["bytesRead"] = json!(downloaded);
                        result["transport"] = json!("verified_http_range");
                    }
                    return Ok(result);
                }
            }
        };
        tokio::select! { result = operation => result, result = monitor_rss(pid) => result }
    }).await.map_err(|_| ApiError::unavailable("Parquet reader exceeded its 90 second execution limit"))?
}

pub(crate) async fn decode(
    storage: &ObjectStorageConfig,
    key: &str,
    size: u64,
    etag: &str,
    request: Value,
) -> Result<Value, ApiError> {
    if !matches!(request["operation"].as_str(), Some("decode" | "series")) {
        return Err(ApiError::bad_request("Unsupported Parquet operation"));
    }
    run(Some((storage, key, size, etag)), request).await
}

pub(crate) async fn runtime_status() -> Value {
    match run(None, json!({"operation":"probe"})).await {
        Ok(value) => {
            json!({"available":true,"kind":"bounded_python_range_subprocess","pyarrowVersion":value["pyarrowVersion"],
            "maxObjectBytes":MAX_OBJECT,"maxDownloadedBytes":MAX_DOWNLOADED,"maxRangeRequests":MAX_REQUESTS,"maxSelectedDecodedBytes":67108864})
        }
        Err(_) => {
            json!({"available":false,"kind":"bounded_python_range_subprocess","required":"pyarrow==23.0.1","configuration":"OPENPHYSICALAI_READER_PYTHON"})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_are_integer_bounded_and_cannot_overflow() {
        assert_eq!(
            validate_range(&json!({"offset":2,"length":4}), 8, 0, 0).unwrap(),
            (2, 4)
        );
        for value in [
            json!({"offset":-1,"length":1}),
            json!({"offset":0,"length":0}),
            json!({"offset":u64::MAX,"length":1}),
            json!({"offset":4,"length":5}),
            json!({"offset":true,"length":1}),
        ] {
            assert!(validate_range(&value, 8, 0, 0).is_err());
        }
        assert!(validate_range(&json!({"offset":0,"length":1}), 8, MAX_DOWNLOADED, 0).is_err());
        assert!(validate_range(&json!({"offset":0,"length":1}), 8, 0, MAX_REQUESTS).is_err());
    }
}
