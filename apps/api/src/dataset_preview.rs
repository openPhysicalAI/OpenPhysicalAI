//! Read-only, bounded browsing of dataset-owned objects. No probe writes, index rows or GPU required.
use super::*;
use axum::extract::Query;

const PAGE_SIZE: usize = 50;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct BrowseQuery {
    #[serde(default)]
    path: String,
    #[serde(default)]
    cursor: String,
    #[serde(default)]
    page_size: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ObjectRequest {
    pub(crate) key: String,
    #[serde(default)]
    pub(crate) etag: Option<String>,
}

pub(crate) fn safe_relative(path: &str) -> Result<(), ApiError> {
    if path.len() > 2048
        || path.starts_with('/')
        || path.contains('\\')
        || path.chars().any(char::is_control)
        || path.split('/').any(|s| s == "." || s == "..")
    {
        return Err(ApiError::bad_request(
            "Path must be located in the current data set, not using absolute path or...",
        ));
    }
    Ok(())
}

fn root_prefix(uri: &str) -> Result<String, ApiError> {
    let uri = Url::parse(uri).map_err(|_| ApiError::bad_request("Dataset URI invalid"))?;
    if uri.scheme() != "s3"
        || uri.host_str().is_none()
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.query().is_some()
        || uri.fragment().is_some()
        || uri.port().is_some()
    {
        return Err(ApiError::bad_request(
            "Dataset preview requires an s3://bucket/prefix URI",
        ));
    }
    let path = percent_encoding::percent_decode_str(uri.path())
        .decode_utf8()
        .map_err(|_| ApiError::bad_request("Dataset path encoding invalid"))?;
    let path = path.trim_matches('/');
    safe_relative(path)?;
    if path.is_empty() {
        return Err(ApiError::bad_request(
            "Please check out the data set Prefix, not the whole barrel.",
        ));
    }
    Ok(format!("{path}/"))
}

pub(crate) async fn context(
    state: &AppState,
    id: &str,
) -> Result<(Value, ObjectStorageConfig, String), ApiError> {
    let dataset = state
        .repository
        .find_in_center(id, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Dataset does not exist"))?;
    if dataset["lifecycle"] == "archived" {
        return Err(ApiError::conflict("Dataset archived"));
    }
    let backends = state.repository.list("storage_backend").await?;
    let backend = pipeline_preflight::source_backend(&dataset, &backends).ok_or_else(|| {
        ApiError::bad_request("Please bind the storage backend matching the path of the data set")
    })?;
    let storage = state.object_storage.with_backend(backend);
    if !storage.configured {
        return Err(ApiError::bad_request(
            "Configure read access for the source S3 backend to preview this dataset",
        ));
    }
    let root = root_prefix(dataset["sourceUri"].as_str().unwrap_or_default())?;
    Ok((dataset, storage, root))
}

pub(crate) async fn get(
    storage: &ObjectStorageConfig,
    key: &str,
    range: Option<&str>,
) -> Result<Vec<u8>, ApiError> {
    let (status, bytes) =
        storage_access::request(storage.presign("GET", key, 300)?, "GET", None, range)
            .await
            .map_err(|_| {
                ApiError::unavailable("Object reading failed, timeout or above 512 KiB limit")
            })?;
    if !(200..300).contains(&status) {
        return Err(ApiError::unavailable(format!(
            "Object read HTTP {status}; check source path and read-only permissions"
        )));
    }
    Ok(bytes)
}

fn page(list: &Value, root: &str, prefix: &str) -> Result<Value, ApiError> {
    let directories: Vec<_> = list["CommonPrefixes"].as_array().into_iter().flatten()
        .filter_map(|d| d["Prefix"].as_str())
        .filter(|p| p.starts_with(prefix) && *p != prefix && p.ends_with('/') && !p[prefix.len()..].trim_end_matches('/').contains('/'))
        .take(PAGE_SIZE).map(|p| json!({"path":p.strip_prefix(root).unwrap_or_default(),"name":p[prefix.len()..].trim_end_matches('/')})).collect();
    let files: Vec<_> = list["Contents"].as_array().into_iter().flatten()
        .filter(|f| f["Key"].as_str().is_some_and(|k| k.starts_with(prefix) && k != prefix && !k[prefix.len()..].contains('/')))
        .take(PAGE_SIZE).map(|f| {
            let key = f["Key"].as_str().unwrap();
            json!({"key":key.strip_prefix(root).unwrap_or_default(), "name":&key[prefix.len()..],"sizeBytes":f["Size"],"etag":f["ETag"]})
        }).collect();
    let truncated = list["IsTruncated"] == true;
    let next = list["NextContinuationToken"]
        .as_str()
        .filter(|s| !s.is_empty());
    if truncated && next.is_none() {
        return Err(ApiError::unavailable(
            "The list of directories lacks page-spectrums and cannot claim to have all the contents listed",
        ));
    }
    Ok(
        json!({"directories":directories,"files":files,"isTruncated":truncated,"nextCursor":next,"pageSize":PAGE_SIZE,"totalCount":null}),
    )
}

pub(crate) async fn list(
    storage: &ObjectStorageConfig,
    root: &str,
    relative: &str,
    cursor: &str,
    limit: usize,
) -> Result<Value, ApiError> {
    if !(1..=PAGE_SIZE).contains(&limit) {
        return Err(ApiError::bad_request("pageSize must be between 1 and 50"));
    }
    safe_relative(relative)?;
    if cursor.len() > 8192 || cursor.chars().any(char::is_control) {
        return Err(ApiError::bad_request("Page Break Cursor Invalid"));
    }
    let prefix = if relative.is_empty() {
        root.to_string()
    } else {
        format!("{}{}/", root, relative.trim_end_matches('/'))
    };
    let url = storage.presign_list(
        &prefix,
        limit,
        &[("delimiter", "/"), ("continuation-token", cursor)],
    )?;
    let (status, bytes) = storage_access::request(url, "GET", None, None)
        .await
        .map_err(|_| ApiError::unavailable("Directory reading timeout or overresponsive"))?;
    if status != 200 {
        return Err(ApiError::unavailable(format!(
            "S3 directory listing returned HTTP {status}"
        )));
    }
    let value = storage_access::parse_s3_listing(&bytes)?;
    let mut result = page(&value, root, &prefix)?;
    result["pageSize"] = json!(limit);
    Ok(result)
}

pub(crate) async fn browse(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<BrowseQuery>,
) -> Result<Json<Value>, ApiError> {
    safe_relative(&query.path)?;
    let (dataset, storage, root) = context(&state, &id).await?;
    let mut result = list(
        &storage,
        &root,
        &query.path,
        &query.cursor,
        query.page_size.unwrap_or(PAGE_SIZE),
    )
    .await?;
    result["datasetId"] = json!(id);
    result["sourceVersion"] = dataset["version"].clone();
    result["path"] = json!(query.path);
    result["readOnly"] = json!(true);
    let (plugins, warning) = plugins::preview_catalog(&state).await;
    result["previewWarning"] = json!(warning);
    for file in result["files"].as_array_mut().into_iter().flatten() {
        file["preview"] = plugins::file_preview(&plugins, file["key"].as_str().unwrap_or_default())
            .unwrap_or(Value::Null);
    }
    Ok(Json(result))
}

pub(crate) async fn episode(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<BrowseQuery>,
) -> Result<Json<Value>, ApiError> {
    safe_relative(&query.path)?;
    let (dataset, storage, root) = context(&state, &id).await?;
    let listing = list(&storage, &root, &query.path, "", PAGE_SIZE).await?;
    let mut files = listing["files"].as_array().cloned().unwrap_or_default();
    let mut partial = listing["isTruncated"] == true;
    let directories = listing["directories"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    partial |= directories.len() > 4;
    // Maximum five bounded list calls, never recursively enumerate an entire dataset.
    for directory in directories.iter().take(4) {
        let child = list(
            &storage,
            &root,
            directory["path"].as_str().unwrap_or_default(),
            "",
            PAGE_SIZE,
        )
        .await?;
        partial |= child["isTruncated"] == true
            || child["directories"]
                .as_array()
                .is_some_and(|d| !d.is_empty());
        files.extend(child["files"].as_array().into_iter().flatten().cloned());
    }
    let (plugins, warning) = plugins::preview_catalog(&state).await;
    for file in &mut files {
        file["preview"] = plugins::file_preview(&plugins, file["key"].as_str().unwrap_or_default())
            .unwrap_or(Value::Null);
    }
    let media: Vec<_> = files
        .iter()
        .filter(|f| f["preview"]["renderer"] == "video")
        .cloned()
        .collect();
    let metadata: Vec<_> = files
        .iter()
        .filter(|f| f["preview"]["renderer"] == "json")
        .cloned()
        .collect();
    Ok(Json(
        json!({"datasetId":id,"sourceVersion":dataset["version"],"path":query.path,"media":media,"metadata":metadata,
        "partial":partial,"readOnly":true,"grouping":"directory_candidate","synchronization":"unverified","inferenceExecuted":false,"previewWarning":warning,
        "message":"Synchronises with media candidates in directories and direct subdirectories; directory groups do not represent validated Episode syntax or camera."}),
    ))
}

pub(crate) async fn resolve_object(
    state: &AppState,
    id: &str,
    request: &ObjectRequest,
) -> Result<(ObjectStorageConfig, String, Value), ApiError> {
    safe_relative(&request.key)?;
    if request.key.is_empty() || request.key.ends_with('/') {
        return Err(ApiError::bad_request("Please select a specific file"));
    }
    let (_, storage, root) = context(state, id).await?;
    let key = format!("{root}{}", request.key);
    // List exact key prefix, not the entire parent; verify existence and current ETag before granting access.
    let signed = storage.presign_list(&key, 2, &[])?;
    let (status, bytes) = storage_access::request(signed, "GET", None, None)
        .await
        .map_err(|_| ApiError::unavailable("Document identification failed"))?;
    if status != 200 {
        return Err(ApiError::unavailable(format!(
            "Document identification HTTP {status}"
        )));
    }
    let listing = storage_access::parse_s3_listing(&bytes)?;
    let file = listing["Contents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|f| f["Key"] == key)
        .cloned()
        .ok_or_else(|| ApiError::not_found("File does not exist, please refresh directory"))?;
    if request
        .etag
        .as_ref()
        .is_some_and(|e| file["ETag"].as_str() != Some(e))
    {
        return Err(ApiError::conflict(
            "Object content has changed. Please re-select after refreshing the directory. Old preview cannot be used again",
        ));
    }
    Ok((storage, key, file))
}

pub(crate) async fn media(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(request): Json<ObjectRequest>,
) -> Result<Json<Value>, ApiError> {
    plugins::ensure_enabled(&state, "builtin.video").await?;
    if !request.key.to_ascii_lowercase().ends_with(".mp4") {
        return Err(ApiError::bad_request("Current Media Preview Support MP4"));
    }
    let (storage, key, file) = resolve_object(&state, &id, &request).await?;
    let header = get(&storage, &key, Some("0-31")).await?;
    if header.len() > 32 || header.get(4..8) != Some(b"ftyp") {
        return Err(ApiError::bad_request(
            "File not recognized as MP4/ISO BMFF; cannot be played by extension only",
        ));
    }
    Ok(Json(
        json!({"key":request.key,"etag":file["ETag"],"sizeBytes":file["Size"],"url":storage.presign("GET",&key,300)?,
        "expiresAt":Utc::now().timestamp()+300,"expiresIn":300,"contentType":"video/mp4","readOnly":true,"decoded":false}),
    ))
}

pub(crate) async fn metadata(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(request): Json<ObjectRequest>,
) -> Result<Json<Value>, ApiError> {
    plugins::ensure_enabled(&state, "builtin.json").await?;
    if !request.key.to_ascii_lowercase().ends_with(".json") {
        return Err(ApiError::bad_request("Please select JSON metadata"));
    }
    let (storage, key, file) = resolve_object(&state, &id, &request).await?;
    if file["Size"].as_u64().is_none_or(|n| n > 524288) {
        return Err(ApiError::bad_request(
            "JSON over 512 KiB read-only preview limit; page break is required",
        ));
    }
    let bytes = get(&storage, &key, None).await?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| ApiError::bad_request("File is not valid JSON"))?;
    Ok(Json(
        json!({"key":request.key,"etag":file["ETag"],"sizeBytes":bytes.len(),"value":value,"readOnly":true,"semanticsVerified":false}),
    ))
}

pub(crate) async fn document(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(request): Json<ObjectRequest>,
) -> Result<Json<Value>, ApiError> {
    plugins::ensure_enabled(&state, "builtin.text").await?;
    let name = request.key.to_ascii_lowercase();
    if !name.ends_with(".md") && !name.ends_with(".txt") {
        return Err(ApiError::bad_request(
            "Note preview only supports UTF-8 Markdown/ TXT",
        ));
    }
    let (storage, key, file) = resolve_object(&state, &id, &request).await?;
    if file["Size"].as_u64().is_none_or(|n| n > 65536) {
        return Err(ApiError::bad_request(
            "Note file exceeding 64 KiB preview limit",
        ));
    }
    let bytes = get(&storage, &key, None).await?;
    if bytes.len() > 65536 {
        return Err(ApiError::bad_request(
            "Note that the document is beyond the limit",
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| ApiError::bad_request("Note file is not UTF-8 text"))?;
    Ok(Json(
        json!({"key":request.key,"text":text,"readOnly":true,"renderAs":"plain_text","semanticsVerified":false}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_cannot_escape_dataset() {
        for invalid in ["../other", "/absolute", "a/../b", "a/./b", "a\\b", "a\n"] {
            assert!(safe_relative(invalid).is_err());
        }
        assert!(root_prefix("s3://bucket/").is_err());
        assert!(safe_relative("%2E%2E/literal-percent-key.mp4").is_ok()); // Percent signs are literal object-key characters, escaped again when signing.
        assert!(safe_relative("EgoRaw/Task (A)/clip/camera/video.mp4").is_ok());
        assert_eq!(
            root_prefix("s3://fixture-bucket/fixtures/egocentric/hand-motion/").unwrap(),
            "fixtures/egocentric/hand-motion/"
        );
    }
    #[test]
    fn listing_is_bounded_scoped_and_honest_about_pagination() {
        let raw = br#"<?xml version="1.0" encoding="UTF-8"?>
<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <EncodingType>url</EncodingType><Prefix>root/task/</Prefix>
  <IsTruncated>true</IsTruncated><NextContinuationToken>a+/=%2F&amp;b</NextContinuationToken>
  <Contents><Key>root/task/a+%2B%20%26%20%E6%91%84%E5%83%8F%25.mp4</Key><Size>1</Size><ETag>&quot;one&quot;</ETag></Contents>
  <Contents><Key>root/task/sub/nested.mp4</Key><Size>1</Size></Contents>
  <Contents><Key>root/other/b.mp4</Key><Size>1</Size></Contents>
  <CommonPrefixes><Prefix>root/task/sub/</Prefix></CommonPrefixes>
  <CommonPrefixes><Prefix>root-other/private/</Prefix></CommonPrefixes>
</ListBucketResult>"#;
        let listing = storage_access::parse_s3_listing(raw).unwrap();
        let result = page(&listing, "root/", "root/task/").unwrap();
        assert_eq!(result["files"].as_array().unwrap().len(), 1);
        assert_eq!(result["directories"].as_array().unwrap().len(), 1);
        assert_eq!(
            result["files"][0]["key"],
            "task/a + & \u{6444}\u{50cf}%.mp4"
        );
        assert_eq!(result["files"][0]["etag"], "\"one\"");
        assert!(result["totalCount"].is_null());
        assert_eq!(result["nextCursor"], "a+/=%2F&b");
        assert!(storage_access::parse_s3_listing(b"<Error><Code>Denied</Code></Error>").is_err());
        assert!(page(&json!({"IsTruncated":true}), "root/", "root/").is_err());
    }
}
