use super::*;
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

pub(crate) async fn bind_execution(state: &AppState, run: &mut Value) -> Result<(), ApiError> {
    let source = &run["config"]["sourceSnapshot"];
    let evidence = dataset_evidence::current(state, source).await?;
    if evidence["sourceFresh"] != true || evidence["sampleRead"]["verified"] != true {
        return Err(ApiError::conflict(
            "Please complete the storage reading check first in the dataset preview; empty path cannot submit remote data access tasks",
        ));
    }
    let backends = state.repository.list("storage_backend").await?;
    let backend = pipeline_preflight::source_backend(source, &backends)
        .ok_or_else(|| ApiError::conflict("Source storage binding is not unique"))?;
    let storage = state.object_storage.with_backend(backend);
    let (output, output_backend) = active_object_storage(state).await?;
    if !output.configured {
        return Err(ApiError::conflict("Output Storage Unconfigured"));
    }
    let key = evidence["sampleRead"]["objectKey"]
        .as_str()
        .ok_or_else(|| ApiError::conflict("No sample object"))?;
    let binding = json!({"sourceKey":key,"sourceBackendId":backend["id"],
        "sourceIdentity":dataset_evidence::source_identity(source, Some(&storage)),
        "outputIdentity":output.evidence_fingerprint(),"outputBackendId":output_backend.map(|b|b["id"].clone()),
        "outputUri":output.uri_for("datasets", &format!(".checks/{}.txt",run["id"].as_str().unwrap_or_default()))});
    run["execution"]["spec"]["accessBinding"] = binding;
    // Bind the selected objects and storage configuration into remote ownership verification.
    use sha2::{Digest, Sha256};
    run["execution"]["planHash"] = json!(hex::encode(Sha256::digest(format!(
        "{}{}",
        run["execution"]["planHash"], run["execution"]["spec"]
    ))));
    Ok(())
}

pub(crate) async fn grant_execution(state: &AppState, run: &Value) -> Result<Value, ApiError> {
    let mut execution = run["execution"].clone();
    if run["config"]["executor"]["task"] == "lerobot-prepare" {
        return dataset_preparation::grant(state, run).await;
    }
    if indoor::is_capture_task(&run["config"]["executor"]["task"]) {
        return indoor::grant(state, run).await;
    }
    if run["config"]["executor"]["task"] != "dataset-access-check" {
        return Ok(execution);
    }
    let binding = &run["execution"]["spec"]["accessBinding"];
    let source = &run["config"]["sourceSnapshot"];
    let backends = state.repository.list("storage_backend").await?;
    let backend = pipeline_preflight::source_backend(source, &backends)
        .ok_or_else(|| ApiError::conflict("Source binding changed, recheck and create tasks"))?;
    let storage = state.object_storage.with_backend(backend);
    let (output, _) = active_object_storage(state).await?;
    if binding["sourceIdentity"] != dataset_evidence::source_identity(source, Some(&storage))
        || binding["outputIdentity"] != output.evidence_fingerprint()
    {
        return Err(ApiError::conflict(
            "The storage configuration or document of the task has changed. Please recheck and create access authentication tasks",
        ));
    }
    let source_key = binding["sourceKey"]
        .as_str()
        .ok_or_else(|| ApiError::conflict("Missing frozen input objects"))?;
    let uri = Url::parse(binding["outputUri"].as_str().unwrap_or_default())
        .map_err(|_| ApiError::conflict("Output URI invalid"))?;
    let key = percent_encoding::percent_decode_str(uri.path().trim_start_matches('/'))
        .decode_utf8()
        .map_err(|_| ApiError::conflict("Output path invalid"))?;
    execution["spec"]["objectGrant"] = json!({
        "readUrl":storage.presign("GET", source_key, 600)?,
        "putUrl":output.presign("PUT", &key, 600)?,"getUrl":output.presign("GET", &key, 600)?,
        "deleteUrl":output.presign("DELETE", &key, 600)?,"expiresIn":600});
    Ok(execution)
}

pub(crate) async fn sample_preview(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    plugins::ensure_enabled(&state, "builtin.video").await?;
    let source = state
        .repository
        .find_in_center(&id, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Dataset does not exist"))?;
    if source["lifecycle"] == "archived" {
        return Err(ApiError::conflict("Data sets not yet generated"));
    }
    let evidence = dataset_evidence::current(&state, &source).await?;
    if evidence["sourceFresh"] != true || evidence["sampleRead"]["verified"] != true {
        return Err(ApiError::conflict(
            "Please complete a valid sample reading check.",
        ));
    }
    let key = evidence["sampleRead"]["objectKey"]
        .as_str()
        .ok_or_else(|| ApiError::conflict("No sample checked"))?;
    let content_type = if key.to_ascii_lowercase().ends_with(".mp4")
        && evidence["sampleRead"]["formatHint"] == "iso_bmff_header"
    {
        "video/mp4"
    } else {
        return Err(ApiError::bad_request(
            "The current player supports only MP4 of the head checked; other formats still allow viewing of the structure description",
        ));
    };
    let backends = state.repository.list("storage_backend").await?;
    let backend = pipeline_preflight::source_backend(&source, &backends)
        .ok_or_else(|| ApiError::conflict("Storage binding changed, please recheck"))?;
    let storage = state.object_storage.with_backend(backend);
    Ok(Json(
        json!({"datasetId":id,"objectKey":key,"contentType":content_type,
        "url":storage.presign("GET", key, 300)?,"expiresIn":300,"inferenceExecuted":false}),
    ))
}

pub(crate) async fn request(
    url: String,
    method: &str,
    body: Option<&str>,
    range: Option<&str>,
) -> anyhow::Result<(u16, Vec<u8>)> {
    request_bounded(url, method, body, range, 524288).await
}

/// Convert S3 list XML to the object metadata shape used by preview and Reader.
pub(crate) fn parse_s3_listing(bytes: &[u8]) -> Result<Value, ApiError> {
    fn child_text<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
        node.children()
            .find(|child| child.has_tag_name(name))?
            .text()
    }

    let invalid = || ApiError::unavailable("Invalid S3 ListObjectsV2 response");
    let xml = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let document = roxmltree::Document::parse(xml).map_err(|_| invalid())?;
    let root = document.root_element();
    if !root.has_tag_name("ListBucketResult") {
        return Err(invalid());
    }
    let encoded = match child_text(root, "EncodingType") {
        Some("url") => true,
        None => false,
        _ => return Err(invalid()),
    };
    let decode = |key: &str| {
        if encoded {
            // Some S3-compatible servers encode spaces as '+' and literal '+' as '%2B'.
            let key = key.replace('+', " ");
            percent_encoding::percent_decode_str(&key)
                .decode_utf8()
                .map(|key| key.into_owned())
                .map_err(|_| invalid())
        } else {
            Ok(key.to_owned())
        }
    };
    let truncated = child_text(root, "IsTruncated")
        .and_then(|value| value.parse::<bool>().ok())
        .ok_or_else(invalid)?;
    let mut contents = Vec::new();
    let mut directories = Vec::new();
    for child in root.children().filter(|node| node.is_element()) {
        match child.tag_name().name() {
            "Contents" => {
                let key = decode(child_text(child, "Key").ok_or_else(invalid)?)?;
                let size = child_text(child, "Size")
                    .and_then(|value| value.parse::<u64>().ok())
                    .ok_or_else(invalid)?;
                contents.push(json!({"Key":key,"Size":size,"ETag":child_text(child, "ETag")}));
            }
            "CommonPrefixes" => {
                let prefix = decode(child_text(child, "Prefix").ok_or_else(invalid)?)?;
                directories.push(json!({"Prefix":prefix}));
            }
            _ => {}
        }
    }
    Ok(json!({
        "Prefix":decode(child_text(root, "Prefix").unwrap_or_default())?,
        "Contents":contents,"CommonPrefixes":directories,"IsTruncated":truncated,
        "NextContinuationToken":child_text(root, "NextContinuationToken"),
    }))
}

pub(crate) async fn request_bounded(
    url: String,
    method: &str,
    body: Option<&str>,
    range: Option<&str>,
    maximum: usize,
) -> anyhow::Result<(u16, Vec<u8>)> {
    request_with_options(url, method, body, range, maximum, false, None).await
}

/// JSON transport for configured service endpoints; secrets stay in stdin.
pub(crate) async fn request_json(
    url: String,
    method: &str,
    body: Option<&str>,
    maximum: usize,
    token: Option<&str>,
) -> anyhow::Result<(u16, Vec<u8>)> {
    request_with_options(url, method, body, None, maximum, true, token).await
}

async fn request_with_options(
    url: String,
    method: &str,
    body: Option<&str>,
    range: Option<&str>,
    maximum: usize,
    json: bool,
    token: Option<&str>,
) -> anyhow::Result<(u16, Vec<u8>)> {
    let mut config = format!(
        "url = {}\nrequest = {}\n",
        serde_json::to_string(&url)?,
        serde_json::to_string(method)?
    );
    if let Some(data) = body {
        config.push_str(&format!("data = {}\n", serde_json::to_string(data)?));
    }
    if json && body.is_some() {
        config.push_str("header = \"Content-Type: application/json\"\n");
    }
    if let Some(token) = token {
        anyhow::ensure!(
            !token.contains(['\r', '\n']),
            "Invalid service authorization"
        );
        config.push_str(&format!(
            "header = {}\n",
            serde_json::to_string(&format!("Authorization: Bearer {token}"))?
        ));
    }
    if let Some(range) = range {
        config.push_str(&format!("range = {}\n", serde_json::to_string(range)?));
    }
    let mut command = Command::new("curl");
    // Signed URLs remain in stdin, not command arguments or API logs. Do not follow redirects.
    command
        .args([
            "--disable",
            "--silent",
            "--max-time",
            "20",
            "--max-filesize",
            &maximum.to_string(),
            "--write-out",
            "\n%{http_code}",
            "--config",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = timeout(Duration::from_secs(25), async {
        let mut child = command.spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("missing stdin"))?
            .write_all(config.as_bytes())
            .await?;
        child.wait_with_output().await
    })
    .await
    .map_err(|_| anyhow::anyhow!("Object storage request timed out"))??;
    if !output.status.success() {
        anyhow::bail!("Object storage request failed or responded to exceeding the size limit");
    }
    let at = output
        .stdout
        .iter()
        .rposition(|b| *b == b'\n')
        .ok_or_else(|| anyhow::anyhow!("Missing HTTP state"))?;
    let status: u16 = std::str::from_utf8(&output.stdout[at + 1..])?.parse()?;
    Ok((status, output.stdout[..at].to_vec()))
}

fn range_etag(value: &str) -> anyhow::Result<&str> {
    let raw = if value.starts_with('"') && value.ends_with('"') && value.len() >= 2 {
        &value[1..value.len() - 1]
    } else {
        value
    };
    if raw.is_empty()
        || raw.len() > 256
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        anyhow::bail!("invalid range object identity");
    }
    Ok(raw)
}

fn verified_range_body(
    output: Vec<u8>,
    offset: u64,
    length: u64,
    size: u64,
    etag: &str,
) -> anyhow::Result<Vec<u8>> {
    let at = output
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .ok_or_else(|| anyhow::anyhow!("missing range response headers"))?;
    if at > 16384 {
        anyhow::bail!("range headers exceed budget");
    }
    let header = std::str::from_utf8(&output[..at])?;
    let mut lines = header.split("\r\n");
    let status = lines.next().unwrap_or_default().split_whitespace().nth(1);
    if status != Some("206") {
        anyhow::bail!("object store did not honor conditional byte range");
    }
    let mut fields = std::collections::HashMap::new();
    for line in lines {
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("invalid range header"))?;
        let name = name.to_ascii_lowercase();
        if [
            "content-range",
            "content-length",
            "etag",
            "content-encoding",
        ]
        .contains(&name.as_str())
            && fields.insert(name, value.trim()).is_some()
        {
            anyhow::bail!("duplicate range identity headers");
        }
    }
    let expected = format!(
        "bytes {offset}-{}/{size}",
        offset
            .checked_add(length)
            .and_then(|n| n.checked_sub(1))
            .ok_or_else(|| anyhow::anyhow!("invalid range"))?
    );
    if fields.get("content-range").copied() != Some(expected.as_str()) {
        anyhow::bail!("object store returned the wrong byte range");
    }
    if range_etag(fields.get("etag").copied().unwrap_or_default())? != range_etag(etag)? {
        anyhow::bail!("object changed during range read");
    }
    if fields
        .get("content-encoding")
        .is_some_and(|value| *value != "identity")
    {
        anyhow::bail!("encoded byte ranges are unsupported");
    }
    if let Some(value) = fields.get("content-length") {
        if value.parse::<u64>()? != length {
            anyhow::bail!("incorrect range content length");
        }
    }
    let body = &output[at + 4..];
    if body.len() as u64 != length {
        anyhow::bail!("incomplete range body");
    }
    Ok(body.to_vec())
}

/// Conditional exact-range transport; signed URLs and headers exist only in curl stdin.
pub(crate) async fn request_range_verified(
    url: String,
    offset: u64,
    length: u64,
    size: u64,
    etag: &str,
) -> anyhow::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    if length == 0
        || length > 1024 * 1024
        || offset.checked_add(length).is_none_or(|end| end > size)
    {
        anyhow::bail!("invalid bounded range");
    }
    let identity = range_etag(etag)?;
    let config = format!(
        "url = {}\nrequest = \"GET\"\nrange = {}\nheader = {}\nheader = \"Accept-Encoding: identity\"\n",
        serde_json::to_string(&url)?,
        serde_json::to_string(&format!("{offset}-{}", offset + length - 1))?,
        serde_json::to_string(&format!("If-Match: \"{identity}\""))?
    );
    let result = timeout(Duration::from_secs(25), async {
        let mut child = Command::new("curl")
            .args([
                "--disable",
                "--silent",
                "--include",
                "--suppress-connect-headers",
                "--max-time",
                "20",
                "--max-filesize",
                &length.to_string(),
                "--config",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("missing range stdin"))?;
        input.write_all(config.as_bytes()).await?;
        drop(input);
        let mut output = Vec::new();
        child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("missing range stdout"))?
            .take(length + 16385)
            .read_to_end(&mut output)
            .await?;
        if output.len() as u64 >= length + 16385 {
            child.kill().await?;
            anyhow::bail!("range response exceeds byte budget");
        }
        if !child.wait().await?.success() {
            anyhow::bail!("range transport failed");
        }
        Ok::<_, anyhow::Error>(output)
    })
    .await
    .map_err(|_| anyhow::anyhow!("range transport timed out"))??;
    verified_range_body(result, offset, length, size, etag)
}

#[cfg(test)]
mod verified_range_tests {
    use super::*;
    fn response(range: &str, etag: &str, status: u16, body: &str) -> Vec<u8> {
        format!("HTTP/2 {status}\r\nContent-Range: {range}\r\nETag: {etag}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }
    #[test]
    fn conditional_range_rejects_wrong_offsets_identity_and_status() {
        assert_eq!(
            verified_range_body(
                response("bytes 2-5/9", "\"abc-1\"", 206, "data"),
                2,
                4,
                9,
                "abc-1"
            )
            .unwrap(),
            b"data"
        );
        for bytes in [
            response("bytes 3-6/9", "abc-1", 206, "data"),
            response("bytes 2-5/9", "other", 206, "data"),
            response("bytes 2-5/9", "abc-1", 200, "data"),
            response("bytes 2-5/10", "abc-1", 206, "data"),
            response("bytes 2-5/9", "abc-1", 206, "dat"),
        ] {
            assert!(verified_range_body(bytes, 2, 4, 9, "abc-1").is_err());
        }
        assert!(range_etag("abc\r\nInjected: true").is_err());
        assert!(range_etag("W/\"abc\"").is_err());
    }
}

pub(crate) async fn probe(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let source = state
        .repository
        .find_in_center(&id, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Dataset does not exist"))?;
    let id = crate::dataset_model::reference(&source);
    let backends = state.repository.list("storage_backend").await?;
    if source["lifecycle"] == "archived" {
        return Err(ApiError::conflict(
            "Data sets are archived, not checked as true input",
        ));
    }
    let storage = pipeline_preflight::source_backend(&source, &backends)
        .map(|backend| state.object_storage.with_backend(backend));
    let (output, _) = active_object_storage(&state).await?;
    // Snapshot both configurations before I/O; a concurrent rotation invalidates this evidence.
    let observed_at = Utc::now().timestamp();
    let source_identity = dataset_evidence::source_identity(&source, storage.as_ref());
    let output_identity = output.evidence_fingerprint();
    let result = if let Some(storage) = &storage {
        inspect(&source, storage, &output).await
    } else {
        Err(ApiError::bad_request(
            "Source storage binding is not unique, please configure or select the correct backend",
        ))
    };
    let mut report = match result {
        Ok(report) => report,
        Err(_) => json!({"listHttpStatus":null,"sampleRead":{"verified":false},
            "outputWrite":{"verified":false},"inferenceExecuted":false}),
    };
    let (status, message) = dataset_evidence::classify(&report);
    report["id"] = json!(format!("probe-{id}"));
    report["datasetId"] = json!(id);
    report["sourceUri"] = source["sourceUri"].clone();
    report["sourceVersion"] = source["version"].clone();
    report["status"] = json!(status);
    report["message"] = json!(message);
    report["scope"] = json!("control_plane");
    report["origin"] = json!("system_probe");
    report["observedAt"] = json!(observed_at);
    report["checkedAt"] = json!(Utc::now().to_rfc3339());
    report["expiresAt"] = json!(observed_at + 900);
    report["sourceIdentity"] = json!(source_identity);
    report["outputIdentity"] = json!(output_identity);
    state.repository.save_dataset_probe(&id, &report).await?;
    Ok(Json(dataset_evidence::decorate(
        report,
        &source_identity,
        &output_identity,
        Utc::now().timestamp(),
    )))
}

async fn inspect(
    source: &Value,
    storage: &ObjectStorageConfig,
    output: &ObjectStorageConfig,
) -> Result<Value, ApiError> {
    if !storage.configured {
        return Err(ApiError::bad_request(
            "Configure credentials for the source S3 backend",
        ));
    }
    let uri = Url::parse(source["sourceUri"].as_str().unwrap_or_default())
        .map_err(|_| ApiError::bad_request("Source URI invalid"))?;
    let path = percent_encoding::percent_decode_str(uri.path())
        .decode_utf8()
        .map_err(|_| ApiError::bad_request("Source path encoding invalid"))?;
    let prefix = format!("{}/", path.trim_matches('/'));
    if prefix == "/" {
        return Err(ApiError::bad_request(
            "You must specify the data set Prefix, not scan the entire barrel.",
        ));
    }
    let signed = storage.presign_list(&prefix, 32, &[])?;
    let (status, bytes) = request(signed, "GET", None, None).await?;
    if status != 200 {
        return Ok(json!({"readVerified":false,"listHttpStatus":status}));
    }
    let listing = parse_s3_listing(&bytes)?;
    let objects: Vec<Value> = listing["Contents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| {
            o["Key"]
                .as_str()
                .is_some_and(|key| key.starts_with(&prefix))
        })
        .take(32)
        .map(|o| json!({"key":o["Key"],"sizeBytes":o["Size"],"etag":o["ETag"]}))
        .collect();
    let video = objects
        .iter()
        .find(|o| {
            o["key"]
                .as_str()
                .is_some_and(|k| k.starts_with(&prefix) && k.to_ascii_lowercase().ends_with(".mp4"))
        })
        .or_else(|| {
            objects
                .iter()
                .find(|o| o["sizeBytes"].as_u64().is_some_and(|size| size > 0))
        });
    let mut read =
        json!({"verified":false,"message":"There are no sampable files in the restricted list"});
    if let Some(video) = video {
        let key = video["key"].as_str().unwrap();
        match request(storage.presign("GET", key, 300)?, "GET", None, Some("0-31")).await {
            Ok((status, bytes)) => {
                read = json!({"verified":status == 206 && !bytes.is_empty() && bytes.len() <= 32,
                    "httpStatus":status,"bytesRead":bytes.len(),"objectKey":key,"fullVideoRead":false,
                    "formatHint":if bytes.get(4..8) == Some(b"ftyp") {"iso_bmff_header"} else {"unknown"}});
            }
            Err(_) => {
                read = json!({"verified":false,"objectKey":key,"message":"Object head reading failed or timed out"})
            }
        }
    }
    let mut write = json!({"verified":false,"message":"Output Storage Unconfigured"});
    if output.configured {
        let object_uri = output.uri_for("datasets", &format!(".checks/{}.txt", Uuid::new_v4()));
        let object_url =
            Url::parse(&object_uri).map_err(|_| ApiError::internal("Output URI invalid"))?;
        let key = object_url.path().trim_start_matches('/');
        let payload = "OpenPhysicalAI bounded storage acceptance check";
        let put = request(output.presign("PUT", key, 300)?, "PUT", Some(payload), None).await;
        let put_status = put.as_ref().map(|(s, _)| *s).unwrap_or(0);
        if (200..300).contains(&put_status) {
            let get = request(output.presign("GET", key, 300)?, "GET", None, None).await;
            let deleted = request(output.presign("DELETE", key, 300)?, "DELETE", None, None).await;
            let verified = get
                .as_ref()
                .is_ok_and(|(s, b)| *s == 200 && b == payload.as_bytes());
            let cleaned = deleted.as_ref().is_ok_and(|(s, _)| (200..300).contains(s));
            write = json!({"verified":verified,"putHttpStatus":put_status,"probeObjectRemoved":cleaned,"probeObjectUri":if cleaned {Value::Null} else {json!(object_uri)}});
        } else {
            // A lost PUT response may still have created the object. Clean our exact probe key only.
            let deleted = request(output.presign("DELETE", key, 300)?, "DELETE", None, None).await;
            let cleaned = deleted
                .as_ref()
                .is_ok_and(|(s, _)| (200..300).contains(s) || *s == 404);
            write = json!({"verified":false,"putHttpStatus":put_status,"probeObjectRemoved":cleaned,
                "probeObjectUri":if cleaned {Value::Null} else {json!(object_uri)}});
        }
    }
    Ok(
        json!({"listHttpStatus":status,"objects":objects,"listingLimit":32,"isTruncated":listing["IsTruncated"],"sampleRead":read,"outputWrite":write,"inferenceExecuted":false}),
    )
}

/// Only list the immediate parent of the registered dataset; never enumerate the whole bucket.
pub(crate) async fn locate(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let source = state
        .repository
        .find_in_center(&id, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Dataset does not exist"))?;
    let backends = state.repository.list("storage_backend").await?;
    let backend = pipeline_preflight::source_backend(&source, &backends)
        .ok_or_else(|| ApiError::bad_request("Source storage binding is not unique"))?;
    let storage = state.object_storage.with_backend(backend);
    if !storage.configured {
        return Err(ApiError::bad_request(
            "Configure credentials for the source S3 backend",
        ));
    }
    let uri = Url::parse(source["sourceUri"].as_str().unwrap_or_default())
        .map_err(|_| ApiError::bad_request("Invalid Source URI"))?;
    let decoded = percent_encoding::percent_decode_str(uri.path())
        .decode_utf8()
        .map_err(|_| ApiError::bad_request("Source path encoding invalid"))?;
    let (parent, _) = decoded
        .trim_matches('/')
        .rsplit_once('/')
        .filter(|(p, _)| !p.is_empty())
        .ok_or_else(|| ApiError::bad_request("Decline the entire Bucket list, please specify the parent directory of the data set"))?;
    let prefix = format!("{parent}/");
    let url = storage.presign_list(&prefix, 32, &[("delimiter", "/")])?;
    let (status, bytes) = request(url, "GET", None, None).await?;
    if status != 200 {
        return Ok(Json(json!({"httpStatus":status,"verified":false})));
    }
    let listing = parse_s3_listing(&bytes)?;
    let directories: Vec<_> = listing["CommonPrefixes"]
        .as_array()
        .into_iter()
        .flatten()
        .take(32)
        .map(|p| p["Prefix"].clone())
        .collect();
    let objects: Vec<_> = listing["Contents"]
        .as_array()
        .into_iter()
        .flatten()
        .take(32)
        .map(|p| json!({"key":p["Key"],"sizeBytes":p["Size"]}))
        .collect();
    Ok(Json(
        json!({"datasetId":id,"httpStatus":status,"searchedPrefix":prefix,"returnedPrefix":listing["Prefix"],"directories":directories,"objects":objects,"isTruncated":listing["IsTruncated"],"limit":32,"metadataChanged":false}),
    ))
}
