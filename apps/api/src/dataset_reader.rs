//! Trusted dataset-level readers. A dataset is a collection, not a filename extension.
//! The v2.1 reader consumes bounded metadata ranges and never creates per-episode SQL rows.
use super::*;
use axum::extract::Query;
use serde::Serialize;

const PLUGIN_ID: &str = "builtin.lerobot";
const INFO_PATH: &str = "meta/info.json";
const EPISODES_PATH: &str = "meta/episodes.jsonl";
const READ_BYTES: u64 = 262_144;
const MAX_LINE_BYTES: usize = 65_536;
const MAX_PAGE_SIZE: usize = 50;
pub(crate) async fn runtime_status() -> Value {
    parquet_reader::runtime_status().await
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SamplesQuery {
    #[serde(default)]
    cursor: String,
    page_size: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SampleRequest {
    pub(crate) episode_index: u64,
    #[serde(default)]
    pub(crate) cursor: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    offset: u64,
    etag: String,
    info_digest: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct V3Cursor {
    key: String,
    row: u64,
    etag: String,
    info_digest: String,
}

pub(crate) struct ReaderInfo {
    pub(crate) dataset: Value,
    pub(crate) info: Value,
    pub(crate) digest: String,
    pub(crate) plugin: Value,
    pub(crate) description: Value,
}

fn invalid(message: &str) -> ApiError {
    ApiError::bad_request(format!("LeRobot metadata: {message}"))
}

fn supported_v21(info: &Value) -> bool {
    matches!(info["codebase_version"].as_str(), Some("v2.1" | "2.1"))
}

fn supported_v3(info: &Value) -> bool {
    matches!(info["codebase_version"].as_str(), Some("v3.0" | "3.0"))
}

/// Deliberately not Python formatting/eval: only three format fields are accepted.
fn render_path(
    template: &str,
    episode: u64,
    chunks_size: u64,
    video_key: &str,
) -> Result<String, ApiError> {
    if chunks_size == 0 {
        return Err(invalid("invalid path template or chunks_size"));
    }
    render_template(
        template,
        &[
            ("episode_index", episode),
            ("episode_chunk", episode / chunks_size),
        ],
        &["episode_index"],
        video_key,
    )
}

fn render_v3_path(
    template: &str,
    chunk: u64,
    file: u64,
    video_key: &str,
) -> Result<String, ApiError> {
    render_template(
        template,
        &[("chunk_index", chunk), ("file_index", file)],
        &["chunk_index", "file_index"],
        video_key,
    )
}

fn render_template(
    template: &str,
    numbers: &[(&str, u64)],
    required: &[&str],
    video_key: &str,
) -> Result<String, ApiError> {
    if template.len() > 2048 || template.contains("://") {
        return Err(invalid("invalid path template"));
    }
    if !video_key.is_empty()
        && (video_key.contains('/')
            || video_key.contains('\\')
            || video_key == "."
            || video_key == ".."
            || video_key.chars().any(char::is_control))
    {
        return Err(invalid(
            "video feature name must be a single path component",
        ));
    }
    let mut out = String::new();
    let mut rest = template;
    let mut found = Vec::new();
    while let Some(at) = rest.find('{') {
        let literal = &rest[..at];
        if literal.contains('}') {
            return Err(invalid("unbalanced path template"));
        }
        out.push_str(literal);
        rest = &rest[at + 1..];
        let end = rest
            .find('}')
            .ok_or_else(|| invalid("unbalanced path template"))?;
        let field = &rest[..end];
        let (name, format) = field.split_once(':').unwrap_or((field, ""));
        match name {
            "video_key" if format.is_empty() && !video_key.is_empty() => out.push_str(video_key),
            name if numbers.iter().any(|(key, _)| *key == name) => {
                found.push(name.to_owned());
                let value = numbers.iter().find(|(key, _)| *key == name).unwrap().1;
                if format.is_empty() || format == "d" {
                    out.push_str(&value.to_string());
                } else {
                    let width = format
                        .strip_prefix('0')
                        .and_then(|s| s.strip_suffix('d'))
                        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
                        .and_then(|s| s.parse::<usize>().ok())
                        .filter(|n| (1..=12).contains(n))
                        .ok_or_else(|| invalid("unsupported numeric template format"))?;
                    out.push_str(&format!("{value:0width$}"));
                }
            }
            _ => return Err(invalid("unsupported field in path template")),
        }
        rest = &rest[end + 1..];
    }
    if rest.contains('}') || required.iter().any(|key| !found.iter().any(|v| v == key)) {
        return Err(invalid(
            "required version-specific path template fields are missing",
        ));
    }
    out.push_str(rest);
    dataset_preview::safe_relative(&out)?;
    if out.is_empty() || out.ends_with('/') || out.contains("//") {
        return Err(invalid("invalid generated object path"));
    }
    Ok(out)
}

fn layout(info: &Value) -> Result<(u64, f64, Vec<String>), ApiError> {
    let chunks = info["chunks_size"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or_else(|| invalid("chunks_size must be a positive integer"))?;
    let fps = info["fps"]
        .as_f64()
        .filter(|n| n.is_finite() && *n > 0.0 && *n <= 10000.0)
        .ok_or_else(|| invalid("fps must be positive"))?;
    info["total_episodes"]
        .as_u64()
        .ok_or_else(|| invalid("total_episodes must be a nonnegative integer"))?;
    let features = info["features"]
        .as_object()
        .filter(|v| v.len() <= 256)
        .ok_or_else(|| invalid("features must contain at most 256 entries"))?;
    let video_keys: Vec<_> = features
        .iter()
        .filter(|(_, v)| v["dtype"] == "video")
        .map(|(key, _)| key.clone())
        .collect();
    if video_keys.len() > 32 {
        return Err(invalid("at most 32 video streams are supported"));
    }
    let data = info["data_path"]
        .as_str()
        .ok_or_else(|| invalid("data_path is required"))?;
    let render = |template: &str, key: &str| {
        if supported_v3(info) {
            render_v3_path(template, 0, 0, key)
        } else {
            render_path(template, 0, chunks, key)
        }
    };
    if !render(data, "")?.ends_with(".parquet") {
        return Err(invalid("data_path must address a Parquet object"));
    }
    for key in &video_keys {
        let video = info["video_path"]
            .as_str()
            .ok_or_else(|| invalid("video_path is required for video features"))?;
        if !video.contains("{video_key}") || !render(video, key)?.ends_with(".mp4") {
            return Err(invalid("video_path must address a per-feature MP4 object"));
        }
    }
    Ok((chunks, fps, video_keys))
}

fn descriptor(info: &Value) -> Result<Value, ApiError> {
    let version = info["codebase_version"].as_str().unwrap_or_default();
    let detected = !version.is_empty() && info["features"].is_object();
    let status = if !detected {
        "not_detected"
    } else if supported_v21(info) {
        layout(info)?;
        "ready"
    } else if matches!(version, "v3.0" | "3.0") {
        "needs_runtime"
    } else {
        "unsupported_version"
    };
    let warnings = match status {
        "ready" => vec![
            "Episode boundaries and streams are read from LeRobot metadata. Frame-level state/action values and camera synchronization have not been decoded or verified.",
        ],
        "needs_runtime" => vec![
            "LeRobot v3 uses Parquet episode indexes and per-stream timestamp offsets. The Parquet dataset reader is not installed; use the file browser. No v2 filename assumptions are applied.",
        ],
        "unsupported_version" => vec![
            "This LeRobot format version is not supported by the installed reader. Use the file browser.",
        ],
        _ => {
            vec!["No supported LeRobot metadata was detected. The file browser remains available."]
        }
    };
    let cameras = info["features"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, v)| v["dtype"] == "video")
        .count();
    Ok(
        json!({"status":status,"supported":status == "ready","format":"lerobot","formatVersion":version,
        "summary":{"episodeCount":info["total_episodes"],"totalFrames":info["total_frames"],"fps":info["fps"],
            "robotType":info["robot_type"],"cameraCount":cameras},"features":info["features"],
        "warnings":warnings,"fallback":"files","readOnly":true,"metadataOnly":true,
        "limits":{"maxPageSize":MAX_PAGE_SIZE,"metadataReadBytes":READ_BYTES,"maxLineBytes":MAX_LINE_BYTES,"maxVideoStreams":32},
        "capabilities":{"describe":detected,"listSamples":status == "ready","resolveStreams":status == "ready","readFrameValues":false,"verifiedSynchronization":false}}),
    )
}

pub(crate) async fn read_info(state: &AppState, id: &str) -> Result<ReaderInfo, ApiError> {
    let plugin = plugins::ensure_enabled(state, PLUGIN_ID).await?;
    let (dataset, _, _) = dataset_preview::context(state, id).await?;
    let resolved = dataset_preview::resolve_object(
        state,
        id,
        &dataset_preview::ObjectRequest {
            key: INFO_PATH.into(),
            etag: None,
        },
    )
    .await;
    let (storage, key, file) = match resolved {
        Ok(resolved) => resolved,
        Err(error) if error.status == StatusCode::NOT_FOUND => {
            return Ok(ReaderInfo {
                dataset,
                info: Value::Null,
                digest: String::new(),
                plugin,
                description: descriptor(&Value::Null)?,
            });
        }
        Err(error) => return Err(error),
    };
    if file["Size"].as_u64().is_none_or(|n| n > READ_BYTES) {
        return Err(invalid("info.json exceeds the 256 KiB metadata limit"));
    }
    let bytes = dataset_preview::get(&storage, &key, None).await?;
    if bytes.len() as u64 > READ_BYTES {
        return Err(invalid("info.json exceeds the metadata limit"));
    }
    let info: Value =
        serde_json::from_slice(&bytes).map_err(|_| invalid("info.json is not valid JSON"))?;
    let mut description = descriptor(&info)?;
    if supported_v3(&info) {
        layout(&info)?;
        if info["storage_format"]
            .as_str()
            .is_some_and(|s| s != "lerobot")
        {
            return Err(invalid(
                "only the LeRobot Parquet/MP4 storage layout is supported",
            ));
        }
        let runtime = runtime_status().await;
        if runtime["available"] == true {
            description["status"] = json!("ready");
            description["supported"] = json!(true);
            description["capabilities"]["listSamples"] = json!(true);
            description["capabilities"]["resolveStreams"] = json!(true);
            description["warnings"] = json!([
                "Episode video segments use v3 metadata offsets. State/action curves are read on request from selected Parquet columns; camera synchronization is not independently verified."
            ]);
        }
        description["capabilities"]["readFrameValues"] = runtime["available"].clone();
        description["readerRuntime"] = runtime;
        description["limits"]["parquetReadMode"] = json!("etag_verified_http_ranges");
    } else if supported_v21(&info) {
        let runtime = runtime_status().await;
        description["capabilities"]["readFrameValues"] = runtime["available"].clone();
        description["readerRuntime"] = runtime;
    }
    description["limits"]["maxSeriesPoints"] = json!(512);
    description["limits"]["maxSeriesDimensions"] = json!(64);
    // Capability discovery is not per-episode clock validation: only a series
    // response with timeline.status=ready enables linked playback.
    description["capabilities"]["metadataLinkedPreview"] =
        json!(description["capabilities"]["readFrameValues"] == true);
    use sha2::{Digest, Sha256};
    let digest = hex::encode(Sha256::digest(&bytes));
    Ok(ReaderInfo {
        dataset,
        info,
        digest,
        plugin,
        description,
    })
}

pub(crate) async fn describe(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let reader = read_info(&state, &id).await?;
    let mut result = reader.description;
    result["datasetId"] = json!(id);
    result["sourceVersion"] = reader.dataset["version"].clone();
    result["metadataDigest"] = json!(reader.digest);
    result["plugin"] = json!({"id":reader.plugin["id"],"version":reader.plugin["version"],"digest":reader.plugin["digest"]});
    Ok(Json(result))
}

fn decode_cursor(cursor: &str, digest: &str) -> Result<Option<Cursor>, ApiError> {
    if cursor.is_empty() {
        return Ok(None);
    }
    if cursor.len() > 4096 {
        return Err(invalid("invalid pagination cursor"));
    }
    let bytes = hex::decode(cursor).map_err(|_| invalid("invalid pagination cursor"))?;
    let value: Cursor =
        serde_json::from_slice(&bytes).map_err(|_| invalid("invalid pagination cursor"))?;
    if value.etag.is_empty() || value.etag.len() > 256 || value.info_digest != digest {
        return Err(ApiError::conflict(
            "LeRobot metadata changed; refresh the episode list",
        ));
    }
    Ok(Some(value))
}

fn encode_cursor(offset: u64, etag: &str, digest: &str) -> String {
    hex::encode(
        serde_json::to_vec(&Cursor {
            offset,
            etag: etag.into(),
            info_digest: digest.into(),
        })
        .expect("serializable cursor"),
    )
}

fn parse_rows(
    bytes: &[u8],
    start: u64,
    size: u64,
    limit: usize,
    etag: &str,
    digest: &str,
) -> Result<(Vec<Value>, u64), ApiError> {
    let mut rows = Vec::new();
    let mut consumed = 0;
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        let complete =
            line.last() == Some(&b'\n') || start + consumed as u64 + line.len() as u64 == size;
        if !complete {
            break;
        }
        if line.len() > MAX_LINE_BYTES {
            return Err(invalid("episode metadata line exceeds 64 KiB"));
        }
        let offset = start + consumed as u64;
        consumed += line.len();
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let value: Value = serde_json::from_slice(line)
            .map_err(|_| invalid("episodes.jsonl contains an invalid JSON row"))?;
        let index = value["episode_index"]
            .as_u64()
            .ok_or_else(|| invalid("episode_index must be a nonnegative integer"))?;
        let length = value["length"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or_else(|| invalid("episode length must be a positive integer"))?;
        let tasks = value["tasks"]
            .as_array()
            .filter(|tasks| tasks.len() <= 100 && tasks.iter().all(Value::is_string))
            .ok_or_else(|| invalid("episode tasks must be a bounded string array"))?;
        rows.push(json!({"episodeIndex":index,"length":length,"tasks":tasks,"cursor":encode_cursor(offset, etag, digest)}));
        if rows.len() == limit {
            break;
        }
    }
    if consumed == 0 && !bytes.is_empty() {
        return Err(invalid("episode row exceeds the bounded metadata window"));
    }
    Ok((rows, start + consumed as u64))
}

async fn read_rows(
    state: &AppState,
    id: &str,
    info: &ReaderInfo,
    cursor: &str,
    limit: usize,
) -> Result<Value, ApiError> {
    let cursor = decode_cursor(cursor, &info.digest)?;
    let (storage, key, file) = dataset_preview::resolve_object(
        state,
        id,
        &dataset_preview::ObjectRequest {
            key: EPISODES_PATH.into(),
            etag: cursor.as_ref().map(|c| c.etag.clone()),
        },
    )
    .await?;
    let size = file["Size"]
        .as_u64()
        .ok_or_else(|| invalid("episode index size is missing"))?;
    let etag = file["ETag"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("episode index ETag is missing"))?;
    let start = cursor.as_ref().map(|c| c.offset).unwrap_or(0);
    if start > size {
        return Err(invalid("pagination cursor is outside the episode index"));
    }
    if start == size {
        return Ok(
            json!({"samples":[],"nextCursor":null,"isTruncated":false,"readOnly":true,"indexEtag":etag}),
        );
    }
    let end = start.saturating_add(READ_BYTES - 1).min(size - 1);
    let (status, bytes) = storage_access::request(
        storage.presign("GET", &key, 300)?,
        "GET",
        None,
        Some(&format!("{start}-{end}")),
    )
    .await
    .map_err(|_| {
        ApiError::unavailable("LeRobot episode index read failed or exceeded the byte limit")
    })?;
    if status != 206 || bytes.len() as u64 != end - start + 1 {
        return Err(ApiError::unavailable(
            "LeRobot pagination requires an exact HTTP 206 byte range response",
        ));
    }
    // A changed index must not silently mix offsets from two object revisions.
    dataset_preview::resolve_object(
        state,
        id,
        &dataset_preview::ObjectRequest {
            key: EPISODES_PATH.into(),
            etag: Some(etag.into()),
        },
    )
    .await?;
    let (samples, next) = parse_rows(&bytes, start, size, limit, etag, &info.digest)?;
    let next_cursor = (next < size).then(|| encode_cursor(next, etag, &info.digest));
    Ok(
        json!({"samples":samples,"nextCursor":next_cursor,"isTruncated":next < size,"readOnly":true,"indexEtag":etag,"bytesRead":bytes.len()}),
    )
}

fn valid_v3_index(key: &str) -> bool {
    let parts: Vec<_> = key.split('/').collect();
    parts.len() == 4
        && parts[0] == "meta"
        && parts[1] == "episodes"
        && parts[2]
            .strip_prefix("chunk-")
            .is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
        && parts[3]
            .strip_prefix("file-")
            .and_then(|v| v.strip_suffix(".parquet"))
            .is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
}

fn encode_v3_cursor(cursor: &V3Cursor) -> String {
    format!(
        "v3.{}",
        hex::encode(serde_json::to_vec(cursor).expect("serializable cursor"))
    )
}

fn decode_v3_cursor(encoded: &str, digest: &str) -> Result<V3Cursor, ApiError> {
    if encoded.len() > 8192 {
        return Err(invalid("invalid metadata cursor"));
    }
    let bytes = hex::decode(
        encoded
            .strip_prefix("v3.")
            .ok_or_else(|| invalid("invalid v3 metadata cursor"))?,
    )
    .map_err(|_| invalid("invalid metadata cursor"))?;
    let value: V3Cursor =
        serde_json::from_slice(&bytes).map_err(|_| invalid("invalid metadata cursor"))?;
    if !valid_v3_index(&value.key)
        || value.row > 10_000_000
        || value.etag.is_empty()
        || value.etag.len() > 256
    {
        return Err(invalid("invalid metadata cursor"));
    }
    if value.info_digest != digest {
        return Err(ApiError::conflict(
            "LeRobot metadata changed; refresh the episode list",
        ));
    }
    Ok(value)
}

async fn next_v3_index(
    state: &AppState,
    id: &str,
    after: Option<&str>,
    digest: &str,
) -> Result<Option<V3Cursor>, ApiError> {
    if after.is_some_and(|key| !valid_v3_index(key)) {
        return Err(invalid("invalid index path"));
    }
    let (_, storage, root) = dataset_preview::context(state, id).await?;
    let prefix = format!("{root}meta/episodes/");
    let after = after.map(|key| format!("{root}{key}")).unwrap_or_default();
    let url = storage.presign_list(&prefix, 50, &[("start-after", &after)])?;
    let (status, bytes) = storage_access::request(url, "GET", None, None)
        .await
        .map_err(|_| ApiError::unavailable("LeRobot metadata shard listing failed"))?;
    if status != 200 {
        return Err(ApiError::unavailable(
            "LeRobot metadata shard listing was denied",
        ));
    }
    let listing = storage_access::parse_s3_listing(&bytes)?;
    for file in listing["Contents"]
        .as_array()
        .into_iter()
        .flatten()
        .take(50)
    {
        if let Some(key) = file["Key"]
            .as_str()
            .and_then(|key| key.strip_prefix(&root))
            .filter(|key| valid_v3_index(key))
        {
            let etag = file["ETag"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| invalid("metadata shard ETag is missing"))?;
            return Ok(Some(V3Cursor {
                key: key.into(),
                row: 0,
                etag: etag.into(),
                info_digest: digest.into(),
            }));
        }
    }
    if listing["IsTruncated"] == true {
        return Err(invalid(
            "no standard episode shard found in the bounded listing; use the file browser",
        ));
    }
    Ok(None)
}

fn v3_columns(info: &Value) -> Result<Vec<String>, ApiError> {
    let (_, _, cameras) = layout(info)?;
    let mut columns: Vec<String> = [
        "episode_index",
        "length",
        "tasks",
        "data/chunk_index",
        "data/file_index",
        "dataset_from_index",
        "dataset_to_index",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for camera in cameras {
        for field in [
            "chunk_index",
            "file_index",
            "from_timestamp",
            "to_timestamp",
        ] {
            columns.push(format!("videos/{camera}/{field}"));
        }
    }
    Ok(columns)
}

fn v3_row(raw: &Value, cursor: &V3Cursor) -> Result<Value, ApiError> {
    let index = raw["episode_index"]
        .as_u64()
        .ok_or_else(|| invalid("invalid v3 episode_index"))?;
    let length = raw["length"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or_else(|| invalid("invalid v3 episode length"))?;
    let tasks = raw["tasks"]
        .as_array()
        .filter(|v| v.len() <= 100 && v.iter().all(Value::is_string))
        .ok_or_else(|| invalid("invalid v3 episode tasks"))?;
    Ok(
        json!({"episodeIndex":index,"length":length,"tasks":tasks,"cursor":encode_v3_cursor(cursor),"metadata":raw}),
    )
}

async fn read_v3_rows(
    state: &AppState,
    id: &str,
    info: &ReaderInfo,
    encoded: &str,
    limit: usize,
) -> Result<Value, ApiError> {
    let cursor = if encoded.is_empty() {
        next_v3_index(state, id, None, &info.digest).await?
    } else {
        Some(decode_v3_cursor(encoded, &info.digest)?)
    };
    let Some(cursor) = cursor else {
        if info.info["total_episodes"].as_u64().unwrap_or(0) > 0 {
            return Err(invalid(
                "declared episodes exist but no v3 metadata shards were found",
            ));
        }
        return Ok(json!({"samples":[],"nextCursor":null,"isTruncated":false,"readOnly":true}));
    };
    let (storage, key, file) = dataset_preview::resolve_object(
        state,
        id,
        &dataset_preview::ObjectRequest {
            key: cursor.key.clone(),
            etag: Some(cursor.etag.clone()),
        },
    )
    .await?;
    let size = file["Size"]
        .as_u64()
        .filter(|n| *n >= 8)
        .ok_or_else(|| invalid("invalid v3 metadata shard size"))?;
    let decoded = parquet_reader::decode(&storage, &key, size, &cursor.etag,
        json!({"operation":"decode","columns":v3_columns(&info.info)?,"row":cursor.row,"count":limit.min(MAX_PAGE_SIZE)})).await?;
    dataset_preview::resolve_object(
        state,
        id,
        &dataset_preview::ObjectRequest {
            key: cursor.key.clone(),
            etag: Some(cursor.etag.clone()),
        },
    )
    .await?;
    let total = decoded["totalRows"]
        .as_u64()
        .ok_or_else(|| invalid("invalid decoded row count"))?;
    let rows = decoded["rows"]
        .as_array()
        .ok_or_else(|| invalid("invalid decoded rows"))?;
    let samples = rows
        .iter()
        .enumerate()
        .map(|(offset, raw)| {
            let row_cursor = V3Cursor {
                row: cursor.row + offset as u64,
                ..cursor.clone()
            };
            v3_row(raw, &row_cursor)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let end = cursor.row + rows.len() as u64;
    let next = if end < total {
        Some(V3Cursor {
            row: end,
            ..cursor.clone()
        })
    } else {
        next_v3_index(state, id, Some(&cursor.key), &info.digest).await?
    };
    Ok(
        json!({"samples":samples,"nextCursor":next.as_ref().map(encode_v3_cursor),"isTruncated":next.is_some(),
        "indexEtag":cursor.etag,"indexKey":cursor.key,"objectBytes":size,"bytesRead":decoded["bytesRead"],"rangeRequests":decoded["rangeRequests"],"readOnly":true,"readerRuntime":{"pyarrowVersion":decoded["pyarrowVersion"]}}),
    )
}

fn resolve_v3_sample(info: &Value, row: &Value) -> Result<Value, ApiError> {
    let (_, fps, cameras) = layout(info)?;
    let metadata = &row["metadata"];
    let number = |key: &str| {
        metadata[key]
            .as_u64()
            .ok_or_else(|| invalid("v3 file indexes must be nonnegative integers"))
    };
    let data_path = render_v3_path(
        info["data_path"].as_str().unwrap_or_default(),
        number("data/chunk_index")?,
        number("data/file_index")?,
        "",
    )?;
    let from = number("dataset_from_index")?;
    let to = number("dataset_to_index")?;
    if to < from || to - from != row["length"].as_u64().unwrap_or(0) {
        return Err(invalid(
            "v3 dataset row range does not match episode length",
        ));
    }
    let streams = cameras.iter().map(|camera| {
        let base = format!("videos/{camera}");
        let key = render_v3_path(info["video_path"].as_str().unwrap_or_default(), number(&format!("{base}/chunk_index"))?, number(&format!("{base}/file_index"))?, camera)?;
        let start = metadata[format!("{base}/from_timestamp")].as_f64().filter(|n| n.is_finite() && *n >= 0.0).ok_or_else(|| invalid("invalid v3 video start timestamp"))?;
        let end = metadata[format!("{base}/to_timestamp")].as_f64().filter(|n| n.is_finite() && *n > start).ok_or_else(|| invalid("invalid v3 video end timestamp"))?;
        Ok(json!({"key":key,"name":camera,"startSeconds":start,"endSeconds":end,"boundsSource":"v3_episode_metadata","verified":false}))
    }).collect::<Result<Vec<Value>, ApiError>>()?;
    Ok(
        json!({"episodeIndex":row["episodeIndex"],"length":row["length"],"tasks":row["tasks"],"fps":fps,"streams":streams,
        "dataPath":data_path,"datasetRowRange":{"from":from,"toExclusive":to},"readOnly":true,"frameValuesDecoded":false,
        "warnings":["Video segments use the metadata's per-stream timestamps, not episode filename guesses. Media existence and format are checked when opened.",
        "Episode frame values and camera synchronization have not been independently verified."]}),
    )
}

pub(crate) async fn samples(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<SamplesQuery>,
) -> Result<Json<Value>, ApiError> {
    let page_size = query.page_size.unwrap_or(20);
    if !(1..=MAX_PAGE_SIZE).contains(&page_size) {
        return Err(invalid("pageSize must be between 1 and 50"));
    }
    let reader = read_info(&state, &id).await?;
    if reader.description["status"] != "ready" {
        return Err(ApiError::conflict(
            "A supported LeRobot reader and its runtime are required; use the file browser",
        ));
    }
    let mut result = if supported_v3(&reader.info) {
        read_v3_rows(&state, &id, &reader, &query.cursor, page_size).await?
    } else {
        read_rows(&state, &id, &reader, &query.cursor, page_size).await?
    };
    for row in result["samples"].as_array_mut().into_iter().flatten() {
        if let Some(row) = row.as_object_mut() {
            row.remove("metadata");
        }
    }
    result["datasetId"] = json!(id);
    result["sourceVersion"] = reader.dataset["version"].clone();
    result["pageSize"] = json!(page_size);
    result["totalCount"] = reader.info["total_episodes"].clone();
    result["countSource"] = json!("declared_metadata");
    Ok(Json(result))
}

fn resolve_sample(info: &Value, row: &Value) -> Result<Value, ApiError> {
    let (chunks, fps, video_keys) = layout(info)?;
    let index = row["episodeIndex"]
        .as_u64()
        .ok_or_else(|| invalid("episode index missing"))?;
    let length = row["length"]
        .as_u64()
        .ok_or_else(|| invalid("episode length missing"))?;
    let data_path = render_path(
        info["data_path"].as_str().unwrap_or_default(),
        index,
        chunks,
        "",
    )?;
    let streams: Vec<Value> = video_keys
        .iter()
        .map(|name| {
            let key = render_path(
                info["video_path"].as_str().unwrap_or_default(),
                index,
                chunks,
                name,
            )?;
            Ok(
                json!({"key":key,"name":name,"startSeconds":0.0,"endSeconds":length as f64 / fps,
            "boundsSource":"episode_metadata","verified":false}),
            )
        })
        .collect::<Result<_, ApiError>>()?;
    Ok(
        json!({"episodeIndex":index,"length":length,"tasks":row["tasks"],"fps":fps,
        "streams":streams,"dataPath":data_path,"readOnly":true,"frameValuesDecoded":false,
        "warnings":["Video paths come from the dataset's declared v2.1 templates; media existence and format are checked when opened.",
        "Duration is derived from episode length / fps. Frame-level timestamp alignment has not been verified."]}),
    )
}

pub(crate) async fn sample(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(request): Json<SampleRequest>,
) -> Result<Json<Value>, ApiError> {
    let reader = read_info(&state, &id).await?;
    Ok(Json(selected_sample(&state, &id, &reader, &request).await?))
}

pub(crate) async fn selected_sample(
    state: &AppState,
    id: &str,
    reader: &ReaderInfo,
    request: &SampleRequest,
) -> Result<Value, ApiError> {
    if reader.description["status"] != "ready" {
        return Err(ApiError::conflict(
            "A supported LeRobot reader and its runtime are required; use the file browser",
        ));
    }
    let limit = if request.cursor.is_empty() {
        usize::MAX
    } else {
        1
    };
    let rows = if supported_v3(&reader.info) {
        read_v3_rows(&state, &id, &reader, &request.cursor, limit).await?
    } else {
        read_rows(&state, &id, &reader, &request.cursor, limit).await?
    };
    let row = rows["samples"].as_array().into_iter().flatten().find(|r| r["episodeIndex"].as_u64() == Some(request.episode_index))
        .ok_or_else(|| ApiError::not_found("Episode not found in the bounded metadata window; select it from the paginated episode list"))?;
    let mut result = if supported_v3(&reader.info) {
        resolve_v3_sample(&reader.info, row)?
    } else {
        resolve_sample(&reader.info, row)?
    };
    result["datasetId"] = json!(id);
    result["sourceVersion"] = reader.dataset["version"].clone();
    result["metadataDigest"] = json!(reader.digest);
    result["indexEtag"] = rows["indexEtag"].clone();
    result["indexKey"] = rows["indexKey"]
        .as_str()
        .map(|s| json!(s))
        .unwrap_or_else(|| json!(EPISODES_PATH));
    Ok(result)
}

/// One coherent bounded index window for a small preparation recipe. Reusing the
/// window avoids rereading a large Parquet footer/row group for every selected episode.
pub(crate) async fn preparation_samples(
    state: &AppState,
    id: &str,
    reader: &ReaderInfo,
    selected: &[u64],
) -> Result<Vec<Value>, ApiError> {
    if reader.description["status"] != "ready" || !supported_v3(&reader.info) || selected.len() > 8
    {
        return Err(ApiError::conflict("LeRobot v3 ready, 8 Episodes"));
    }
    let rows = read_v3_rows(state, id, reader, "", MAX_PAGE_SIZE).await?;
    selected
        .iter()
        .map(|episode| {
            let row = rows["samples"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|row| row["episodeIndex"].as_u64() == Some(*episode))
                .ok_or_else(|| {
                    ApiError::bad_request(
                        "Episode of the current training formulation that only accepts the first index fraction in 50, select this range",
                    )
                })?;
            let mut result = resolve_v3_sample(&reader.info, row)?;
            result["datasetId"] = json!(id);
            result["sourceVersion"] = reader.dataset["version"].clone();
            result["metadataDigest"] = json!(reader.digest);
            result["indexEtag"] = rows["indexEtag"].clone();
            result["indexKey"] = rows["indexKey"].clone();
            Ok(result)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> Value {
        json!({"codebase_version":"v2.1","total_episodes":2001,"total_frames":100000,"fps":50,"chunks_size":1000,
            "data_path":"data/chunk-{episode_chunk:03d}/episode_{episode_index:06d}.parquet",
            "video_path":"videos/chunk-{episode_chunk:03d}/{video_key}/episode_{episode_index:06d}.mp4",
            "features":{"observation.images.left":{"dtype":"video","shape":[480,640,3]},"action":{"dtype":"float32","shape":[14]}}})
    }

    #[test]
    fn v21_uses_metadata_paths_and_episode_length() {
        let result = resolve_sample(
            &info(),
            &json!({"episodeIndex":1007,"length":125,"tasks":["pick up cup"]}),
        )
        .unwrap();
        assert_eq!(result["dataPath"], "data/chunk-001/episode_001007.parquet");
        assert_eq!(
            result["streams"][0]["key"],
            "videos/chunk-001/observation.images.left/episode_001007.mp4"
        );
        assert_eq!(result["streams"][0]["endSeconds"], 2.5);
        assert_eq!(result["streams"][0]["verified"], false);
        assert_eq!(descriptor(&info()).unwrap()["status"], "ready");
    }

    #[test]
    fn templates_cannot_escape_or_execute() {
        for path in [
            "../{episode_index}.parquet",
            "/{episode_index}.parquet",
            "https://host/{episode_index}",
            "{episode_index.__class__}",
            "{episode_index:099999999d}",
            "{file_index}.parquet",
            "fixed.parquet",
            "{episode_index}/../../x",
        ] {
            assert!(render_path(path, 1, 1000, "cam").is_err(), "{path}");
        }
        assert!(render_path("{video_key}/{episode_index}.mp4", 0, 1000, "../../other").is_err());
        assert!(render_path("{episode_index}.parquet", 0, 0, "").is_err());
    }

    #[test]
    fn jsonl_pagination_preserves_bytes_utf8_and_last_line() {
        let lines = [
            "{\"episode_index\":0,\"length\":10,\"tasks\":[\"\u{62ff}\u{676f}\u{5b50}\"]}\n",
            "{\"episode_index\":1,\"length\":20,\"tasks\":[]}",
        ];
        let source = lines.join("");
        let (first, next) =
            parse_rows(source.as_bytes(), 0, source.len() as u64, 1, "etag", "info").unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(next, lines[0].len() as u64);
        let cursor = decode_cursor(first[0]["cursor"].as_str().unwrap(), "info")
            .unwrap()
            .unwrap();
        assert_eq!(cursor.offset, 0);
        let (last, end) = parse_rows(
            &source.as_bytes()[next as usize..],
            next,
            source.len() as u64,
            1,
            "etag",
            "info",
        )
        .unwrap();
        assert_eq!(last[0]["episodeIndex"], 1);
        assert_eq!(end, source.len() as u64);
    }

    #[test]
    fn truncated_row_is_not_reported_as_complete() {
        let source = b"{\"episode_index\":0,\"length\":10,\"tasks\":[]}\n{\"episode_index\":1";
        let (rows, next) = parse_rows(source, 0, 200, 50, "etag", "info").unwrap();
        assert_eq!(rows.len(), 1);
        assert!(next < source.len() as u64);
        assert!(parse_rows(b"{\"episode_index\":1", next, 200, 50, "etag", "info").is_err());
    }

    #[test]
    fn cursors_are_bound_to_metadata_revision() {
        let encoded = encode_cursor(42, "etag", "old-info");
        assert!(decode_cursor(&encoded, "new-info").is_err());
        assert!(decode_cursor("not-hex", "old-info").is_err());
        assert_eq!(
            decode_cursor(&encoded, "old-info").unwrap().unwrap().offset,
            42
        );
    }

    #[test]
    fn v3_never_uses_v2_filenames_or_claims_decoding() {
        let mut info = info();
        info["codebase_version"] = json!("v3.0");
        info["data_path"] = json!("data/chunk-{chunk_index:03d}/file-{file_index:03d}.parquet");
        let result = descriptor(&info).unwrap();
        assert_eq!(result["status"], "needs_runtime");
        assert_eq!(result["supported"], false);
        assert_eq!(result["capabilities"]["resolveStreams"], false);
        assert_eq!(result["fallback"], "files");
        info["codebase_version"] = json!("v99.0");
        assert_eq!(descriptor(&info).unwrap()["status"], "unsupported_version");
        assert_eq!(descriptor(&Value::Null).unwrap()["status"], "not_detected");
    }

    #[test]
    fn v3_resolves_shared_file_offsets_and_row_ranges_from_metadata() {
        let mut info = info();
        info["codebase_version"] = json!("v3.0");
        info["data_path"] = json!("data/chunk-{chunk_index:03d}/file-{file_index:03d}.parquet");
        info["video_path"] =
            json!("videos/{video_key}/chunk-{chunk_index:03d}/file-{file_index:03d}.mp4");
        let row = json!({"episodeIndex":1042,"length":125,"tasks":["pick"],"metadata":{
            "data/chunk_index":2,"data/file_index":5,"dataset_from_index":3000,"dataset_to_index":3125,
            "videos/observation.images.left/chunk_index":4,"videos/observation.images.left/file_index":7,
            "videos/observation.images.left/from_timestamp":41.25,"videos/observation.images.left/to_timestamp":43.75}});
        let resolved = resolve_v3_sample(&info, &row).unwrap();
        assert_eq!(resolved["dataPath"], "data/chunk-002/file-005.parquet");
        assert_eq!(
            resolved["streams"][0]["key"],
            "videos/observation.images.left/chunk-004/file-007.mp4"
        );
        assert_eq!(resolved["streams"][0]["startSeconds"], 41.25);
        assert_eq!(resolved["datasetRowRange"]["toExclusive"], 3125);
        let mut broken = row.clone();
        broken["metadata"]["dataset_to_index"] = json!(3999);
        assert!(resolve_v3_sample(&info, &broken).is_err());
        broken = row;
        broken["metadata"]["videos/observation.images.left/to_timestamp"] = json!(1.0);
        assert!(resolve_v3_sample(&info, &broken).is_err());
    }

    #[test]
    fn v3_cursors_are_scoped_to_known_metadata_shards() {
        let cursor = V3Cursor {
            key: "meta/episodes/chunk-000/file-001.parquet".into(),
            row: 42,
            etag: "etag".into(),
            info_digest: "digest".into(),
        };
        assert_eq!(
            decode_v3_cursor(&encode_v3_cursor(&cursor), "digest")
                .unwrap()
                .row,
            42
        );
        assert!(decode_v3_cursor(&encode_v3_cursor(&cursor), "changed").is_err());
        for key in [
            "data/chunk-000/file-001.parquet",
            "meta/episodes/../../other",
            "meta/episodes/chunk-abc/file-000.parquet",
            "meta/episodes/chunk-000/file-001.parquet/other",
        ] {
            assert!(!valid_v3_index(key));
        }
        assert!(render_v3_path("../../{chunk_index}/{file_index}", 0, 0, "").is_err());
        assert!(render_v3_path("data/{episode_index}.parquet", 0, 0, "").is_err());
    }
}
