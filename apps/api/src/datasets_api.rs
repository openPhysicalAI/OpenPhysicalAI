use crate::*;

pub async fn create(state: &AppState, body: &Value) -> Result<Value, ApiError> {
    let converted = dataset_card::input(body)?;
    let body = &converted;
    if body["name"].as_str().is_none_or(|s| s.trim().is_empty()) {
        return Err(ApiError::bad_request("Name is required"));
    }
    if body.get("description").is_some_and(|v| !v.is_string())
        || body.get("artifacts").is_some_and(|v| !v.is_object())
    {
        return Err(ApiError::bad_request(
            "must be a Markdown string; events must be a JSON object",
        ));
    }
    let mut source = body.clone();
    source["id"] = json!(Uuid::new_v4().to_string());
    if source["version"].as_str().is_none_or(|v| v.is_empty()) {
        source["version"] = json!("v1");
    }
    source["lifecycle"] = json!(if body["lifecycle"] == "draft" {
        "draft"
    } else {
        "registered"
    });
    let mut item = dataset_model::normalize(source);
    dataset_catalog::apply(&mut item, body)?;
    dataset_tags::apply(&mut item, body)?;
    dataset_model::validate(&item)?;
    if state
        .repository
        .dataset_name_exists(
            item["name"].as_str().unwrap(),
            item["version"].as_str().unwrap(),
            "",
        )
        .await?
    {
        return Err(ApiError::conflict(
            "This name + version already exists; please use different versions or names",
        ));
    }
    state
        .repository
        .insert("item", "data", item["id"].as_str().unwrap(), None, &item)
        .await?;
    add_activity(
        state,
        "data",
        &format!("{} Registered", item["name"].as_str().unwrap()),
        "neutral",
    )
    .await?;
    Ok(item)
}

pub async fn update(state: &AppState, reference: &str, body: &Value) -> Result<Value, ApiError> {
    let mut item = state
        .repository
        .find_in_center(reference, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Dataset version does not exist"))?;
    let previous = item.clone();
    if body
        .get("expectedRevision")
        .is_some_and(|v| v.as_i64() != previous["revision"].as_i64())
    {
        return Err(ApiError::conflict(
            "Metadata have changed, please reload and edit",
        ));
    }
    let reference = dataset_model::reference(&item);
    if body.get("id").is_some_and(|v| *v != item["id"])
        || body.get("version").is_some_and(|v| *v != item["version"])
    {
        return Err(ApiError::conflict(
            "id and version cannot be modified. Please create a new version (getting an independent ID)",
        ));
    }
    for key in [
        "name",
        "description",
        "sourceUri",
        "storageBackendId",
        "artifacts",
        "resources",
        "lifecycle",
    ] {
        if let Some(value) = body.get(key) {
            item[key] = value.clone();
        }
    }
    dataset_tags::apply(&mut item, body)?;
    dataset_catalog::apply(&mut item, body)?;
    if let Some(name) = item["name"].as_str() {
        item["name"] = json!(name.trim());
    }
    let locked = previous["lifecycle"] == "archived"
        || previous["lifecycle"] == "published"
        || state
            .repository
            .list("run")
            .await?
            .iter()
            .any(|run| dataset_references::run_uses_dataset(run, &reference));
    if locked
        && ["sourceUri", "storageBackendId", "artifacts"]
            .iter()
            .any(|key| item[*key] != previous[*key])
    {
        return Err(ApiError::conflict(
            "Versions published or used for running are not subject to change. Please create a new version",
        ));
    }
    if ["sourceUri", "storageBackendId"]
        .iter()
        .any(|key| item[*key] != previous[*key])
        && item
            .pointer("/artifacts/reader")
            .is_some_and(Value::is_object)
    {
        item["artifacts"]["reader"]["recipeStatus"] = json!("requires_revalidation");
    }
    if previous["lifecycle"] == "archived" && item["lifecycle"] != "archived" {
        return Err(ApiError::conflict(
            "Archiving version cannot be converted to a variable version. Please create a new version",
        ));
    }
    if previous["lifecycle"] == "published"
        && item["lifecycle"] != "published"
        && item["lifecycle"] != "archived"
    {
        return Err(ApiError::conflict(
            "Released version cannot be downgraded to variable draft, please create a new version",
        ));
    }
    if previous["lifecycle"] != "published" && item["lifecycle"] == "published" {
        return Err(ApiError::conflict(
            "Unable to be published by editing declaration; need to be validated by product",
        ));
    }
    if !item["artifacts"].is_object() {
        return Err(ApiError::bad_request("An object must be the object"));
    }
    dataset_model::validate(&item)?;
    item["updatedAt"] = json!(Utc::now().to_rfc3339());
    state.repository.update(&reference, &item).await?;
    item["revision"] = json!(previous["revision"].as_i64().unwrap_or(1) + 1);
    Ok(item)
}

pub async fn revision(state: &AppState, reference: &str, body: &Value) -> Result<Value, ApiError> {
    let previous = state
        .repository
        .find_in_center(reference, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Dataset version does not exist"))?;
    let mut item = previous.clone();
    item["id"] = json!(Uuid::new_v4().to_string());
    item["revision"] = json!(1);
    item["version"] = body
        .get("version")
        .filter(|v| v.as_str().is_some_and(|v| !v.trim().is_empty()))
        .cloned()
        .unwrap_or_else(|| json!(format!("rev-{}", short_id())));
    item["lifecycle"] = json!("draft");
    item["createdAt"] = json!(Utc::now().to_rfc3339());
    item["updatedAt"] = item["createdAt"].clone();
    dataset_model::validate(&item)?;
    let key = dataset_model::reference(&item);
    if state
        .repository
        .dataset_name_exists(
            item["name"].as_str().unwrap(),
            item["version"].as_str().unwrap(),
            "",
        )
        .await?
    {
        return Err(ApiError::conflict("The name +version already exists"));
    }
    let relation = json!({"id":format!("lineage:{key}"),"datasetRef":key,"provenance":{"operation":"metadata_revision","parentDatasetId":dataset_model::reference(&previous),"rawDataCopied":false}});
    state
        .repository
        .insert_bundle(&[
            ("item", "data", &item),
            ("dataset_lineage", "data", &relation),
        ])
        .await?;
    Ok(item)
}

pub async fn validate_metadata(state: &AppState, reference: &str) -> Result<Value, ApiError> {
    let item = state
        .repository
        .find_in_center(reference, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Dataset version does not exist"))?;
    let checks = vec![
        json!({"label":"Name","passed":!item["name"].as_str().unwrap_or_default().is_empty()}),
        json!({"label":"Data Sources","passed":!item["sourceUri"].as_str().unwrap_or_default().is_empty()}),
        json!({"label":"Markdown Data Description","passed":!item["description"].as_str().unwrap_or_default().is_empty()}),
    ];
    let valid = checks.iter().all(|c| c["passed"] == true);
    let report = json!({"id":format!("report:{}:metadata",dataset_model::reference(&item)),"datasetRef":dataset_model::reference(&item),"datasetId":item["id"],"version":item["version"],"kind":"metadata_check","scope":"metadata_only","status":if valid {"valid"} else {"invalid"},"valid":valid,"checks":checks,"contentFingerprint":dataset_model::fingerprint(&item),"validatedAt":Utc::now().to_rfc3339(),"notice":"Only registration information is checked, which does not mean that the document is readable, sample structure or data quality is passed."});
    let mut tx = state
        .repository
        .pool
        .begin()
        .await
        .map_err(anyhow::Error::from)?;
    state.repository.save_report_tx(&mut tx, &report).await?;
    tx.commit().await.map_err(anyhow::Error::from)?;
    Ok(json!({"item":item,"report":report}))
}

pub async fn get_version(
    State(state): State<Arc<AppState>>,
    Path((id, version)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    get_item(
        State(state),
        Path(("data".into(), dataset_model::reference_parts(&id, &version))),
    )
    .await
}
pub async fn patch_version(
    State(state): State<Arc<AppState>>,
    Path((id, version)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"item":update(&state,&dataset_model::reference_parts(&id,&version),&body).await?}),
    ))
}
pub async fn delete_version(
    State(state): State<Arc<AppState>>,
    Path((id, version)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    delete_item(
        State(state),
        Path(("data".into(), dataset_model::reference_parts(&id, &version))),
    )
    .await
}
