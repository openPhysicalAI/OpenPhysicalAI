//! Dataset v3: each version has a unique ID; (name, version) is the business key.
//! Task progress, validation reports and provenance are related records, not the dataset card.
use crate::locales::zh_cn;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub fn reference_parts(id: &str, version: &str) -> String {
    format!("{id}@{}", hex::encode(version.as_bytes()))
}

pub fn reference(item: &Value) -> String {
    if uuid::Uuid::try_parse(item["id"].as_str().unwrap_or_default()).is_ok() {
        return item["id"].as_str().unwrap().to_owned();
    }
    // Historical IDs keep their transport spelling so frozen runs/events stay valid.
    reference_parts(
        item["id"].as_str().unwrap_or_default(),
        item["version"].as_str().unwrap_or("v1"),
    )
}

pub fn split_reference(value: &str) -> anyhow::Result<(&str, Option<String>)> {
    match value.split_once('@') {
        None => Ok((value, None)),
        Some((id, encoded)) => {
            let version = String::from_utf8(
                hex::decode(encoded)
                    .map_err(|_| anyhow::anyhow!("dataset_reference: invalid version encoding"))?,
            )
            .map_err(|_| anyhow::anyhow!("dataset_reference: invalid UTF-8 version"))?;
            anyhow::ensure!(
                !id.is_empty() && !version.is_empty(),
                "dataset_reference: ID and version are required"
            );
            Ok((id, Some(version)))
        }
    }
}

pub fn fingerprint(item: &Value) -> String {
    hex::encode(Sha256::digest(json!({"id":item["id"],"version":item["version"],"sourceUri":item["sourceUri"],"storageBackendId":item["storageBackendId"],"description":item["description"],"artifacts":item["artifacts"]}).to_string()))
}

fn legacy_document(item: &Value) -> String {
    let mut sections = Vec::new();
    for key in ["license", "licenseUrl", "docsUrl", "sourceSite", "paperUrl"] {
        if let Some(value) = item[key].as_str().filter(|v| !v.is_empty()) {
            sections.push(format!("## {key}\n\n{value}"));
        }
    }
    for (key, label) in [
        ("detail", "Overview"),
        ("scope", "Scope of application and context/ scene"),
        ("datasetClass", "Data type"),
        ("nativeFormat", "Native format"),
        ("sampleUnit", "Sample Organization"),
        ("channels", "Modalities"),
        (
            "episodeCount",
            "Quantities of data declared (not certified)",
        ),
        ("howToRead", "Reading instructions"),
    ] {
        if let Some(value) = item
            .get(key)
            .filter(|v| !v.is_null() && **v != "" && **v != json!([]))
        {
            let content = value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string());
            sections.push(format!("## {label}\n\n{content}"));
        }
    }
    if item["howToRead"].as_str().is_none_or(|v| v.is_empty()) {
        if let Some(instructions) = item
            .pointer("/profile/readerSpec/instructions")
            .and_then(Value::as_str)
        {
            sections.push(format!("# Read Method \n \n {instructions}"));
        }
    }
    if let Some(profile) = item.get("profile").and_then(Value::as_object) {
        let notes: serde_json::Map<String, Value> = profile
            .iter()
            .filter(|(key, _)| !["readerSpec", "indexes", "validation"].contains(&key.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !notes.is_empty() {
            sections.push(format!("# Historical data description # \n \n The following is a description and reference for the relocation of the reservation, which does not serve as a basis for competence for enforcement or approval. \n \n ```json \n {} \n ```", serde_json::to_string_pretty(&notes).unwrap_or_default()));
        }
    }
    sections.join("\n\n")
}

pub fn normalize(item: Value) -> Value {
    let now = chrono::Utc::now().to_rfc3339();
    let mut artifacts = item
        .get("artifacts")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !item["description"].is_string() && !item["artifacts"].is_object() {
        if let Some(reader) = item.pointer("/profile/readerSpec") {
            let mut reader = reader.clone();
            if let Some(object) = reader.as_object_mut() {
                object.remove("instructions");
            }
            artifacts["reader"] = reader;
        }
        if let Some(indexes) = item.pointer("/profile/indexes").and_then(Value::as_object) {
            for (key, value) in indexes {
                if !value.is_null() {
                    artifacts[key] = value.clone();
                }
            }
        }
        for key in [
            "manifestUri",
            "schemaUri",
            "sampleIndexUri",
            "previewRootUri",
        ] {
            if let Some(value) = item.get(key).filter(|v| !v.is_null()) {
                artifacts[key] = value.clone();
            }
        }
    }
    let mut normalized = json!({
        "id":item["id"],"version":item["version"].as_str().unwrap_or("v1"),"revision":item["revision"].as_i64().unwrap_or(1),
        "name":item["name"].as_str().unwrap_or("Unnamed Data Set").trim(),
        "tags":item.get("tags").filter(|v|v.is_array()).cloned().unwrap_or_else(||json!([])),
        "description":item["description"].as_str().map(str::to_owned).unwrap_or_else(||legacy_document(&item)),
        "sourceUri":item["sourceUri"].as_str().or(item["location"].as_str()).unwrap_or_default(),
        "storageBackendId":item["storageBackendId"],
        "artifacts":artifacts,
        "catalog":item.get("catalog").cloned().unwrap_or_else(crate::dataset_catalog::empty),
        "lifecycle":item["lifecycle"].as_str().unwrap_or(if item["status"] == zh_cn::STATUS_PUBLISHED || item["contentLocked"] == true {"published"} else if item["status"] == zh_cn::STATUS_DRAFT {"draft"} else {"registered"}),
        "createdAt":item["createdAt"].as_str().unwrap_or(&now),"updatedAt":item["updatedAt"].as_str().unwrap_or(&now)
    });
    if let Some(resources) = item.get("resources") {
        normalized["resources"] = resources.clone();
    }
    normalized
}

pub fn validate(item: &Value) -> Result<(), crate::ApiError> {
    crate::dataset_catalog::normalize(&item["catalog"])?;
    if !item["sourceUri"].is_string()
        || !(item["storageBackendId"].is_null() || item["storageBackendId"].is_string())
    {
        return Err(crate::ApiError::bad_request(
            "sourceUri must be a string; storagebackId must be a string or full",
        ));
    }
    if !item["artifacts"].is_object() || item["artifacts"].to_string().len() > 65536 {
        return Err(crate::ApiError::bad_request(
            "Artifices must be a reference of up to 64 KiB, large files and index body to store objects",
        ));
    }
    for key in ["id", "name", "version"] {
        if item[key]
            .as_str()
            .is_none_or(|v| v.trim().is_empty() || v.chars().any(char::is_control))
        {
            return Err(crate::ApiError::bad_request(format!(
                "{key} cannot be empty or contain control characters"
            )));
        }
    }
    if item["name"]
        .as_str()
        .is_some_and(|v| v.chars().count() > 200 || v.trim() != v)
        || item["version"].as_str().is_some_and(|v| v.trim() != v)
    {
        return Err(crate::ApiError::bad_request(
            "name up to 200 characters; name and version cannot contain end blanks",
        ));
    }
    if item["id"]
        .as_str()
        .is_some_and(|v| v.contains('@') || v.contains('/'))
        || item["version"].as_str().is_some_and(|v| v.len() > 120)
    {
        return Err(crate::ApiError::bad_request(
            "ID does not allow @ or /; version identification maximum 120 bytes",
        ));
    }
    if item["description"]
        .as_str()
        .is_none_or(|v| v.len() > 131072)
    {
        return Err(crate::ApiError::bad_request(
            "description must be a Markdown text with a maximum of 128 KiB",
        ));
    }
    if !matches!(
        item["lifecycle"].as_str(),
        Some("draft" | "registered" | "published" | "archived")
    ) {
        return Err(crate::ApiError::bad_request(
            "Unsupported data set life cycle",
        ));
    }
    Ok(())
}
