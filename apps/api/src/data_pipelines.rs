//! Read legacy processing history and import recipes into unified workflow drafts.
use super::*;

pub async fn create(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    register_pipeline_run(state, body, None).await
}

pub async fn list_runs(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let pipeline = state
        .repository
        .find_in_center(&id, "data_pipeline", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Pipeline does not exist"))?;
    let runs: Vec<_> = state
        .repository
        .list("run")
        .await?
        .into_iter()
        .filter(|r| r["config"]["pipelineId"] == id)
        .collect();
    Ok(Json(json!({"pipeline":pipeline,"runs":runs})))
}

pub async fn reuse(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let pipeline = state
        .repository
        .find_in_center(&id, "data_pipeline", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Pipeline does not exist"))?;
    let object = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Request must be a JSON object"))?;
    if object
        .keys()
        .any(|k| !["sourceDatasetId", "outputName", "resourceId", "sample"].contains(&k.as_str()))
    {
        return Err(ApiError::bad_request(
            "Re-use allows only the replacement of input versions, output names, resources and sample budgets; change the rules to create a new Pipeline",
        ));
    }
    let recipe = pipeline.get("definition").unwrap_or(&pipeline);
    let sample = recipe
        .get("sample")
        .filter(|s| s.is_object())
        .or_else(|| {
            pipeline
                .pointer("/preflight/sample")
                .filter(|s| s.is_object())
        })
        .cloned()
        .unwrap_or(json!({"maxClips":1,"maxSeconds":10}));
    let requirements = recipe.get("resourceRequirements").or_else(|| pipeline.pointer("/resourceBinding/requirements")).cloned().unwrap_or_else(|| {
        if recipe["template"] == "model-inference" { json!({"resourceType":"kubernetes_cluster","requireHealthy":true,"gpu":{"count":{"gte":1}}}) } else { json!({}) }
    });
    let mut request = json!({"pipelineName":pipeline["name"],"template":recipe["template"],"rules":recipe["rules"],"modelSpec":recipe["modelSpec"],
        "sourceDatasetId":pipeline["sourceDatasetId"],"outputName":format!("{} . New Run",pipeline["outputDatasetName"].as_str().unwrap_or("A collection.")),
        "resourceId":pipeline["resourceId"],"sample":sample,
        "resourceRequirements":requirements});
    for (key, value) in object {
        request[key] = value.clone();
    }
    register_pipeline_run(state, request, Some(pipeline)).await
}

// Compatibility entry points create editable workflow drafts only. A textual recipe
// is never silently converted into a runnable diagnostic or a fake dataset.
async fn register_pipeline_run(
    state: Arc<AppState>,
    body: Value,
    existing: Option<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if body["previewId"].is_string() {
        return Err(ApiError::conflict(
            "Unexecuted previews cannot be used as proof of trial running",
        ));
    }
    let id = body["sourceDatasetId"].as_str().unwrap_or_default();
    let source = state
        .repository
        .find_in_center(id, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Source dataset not found"))?;
    if source["lifecycle"] == "archived" {
        return Err(ApiError::conflict("Source data set archived"));
    }
    let name = body["pipelineName"].as_str().unwrap_or_default();
    if name.trim().is_empty()
        || body["outputName"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .is_empty()
    {
        return Err(ApiError::bad_request(
            "Pipeline name and output name cannot be empty",
        ));
    }
    let mut recipe = json!({});
    for key in [
        "template",
        "rules",
        "modelSpec",
        "sample",
        "resourceRequirements",
        "outputName",
    ] {
        if let Some(v) = body.get(key) {
            recipe[key] = v.clone();
        }
    }
    if let Some(old) = existing {
        recipe["legacyPipelineId"] = old["id"].clone();
        // Keep authored rules/steps, never copy frozen execution grants into a draft.
        recipe["legacySteps"] = old.get("steps").cloned().unwrap_or(Value::Null);
    }
    let binding = json!({"sourceDatasetId":dataset_model::reference(&source),"resourceId":body["resourceId"]});
    let (status,Json(mut response))=workflows::create_draft(State(state),Json(json!({"name":name,"originCenter":"data","binding":binding,
        "codeText":json!({"legacyRecipe":recipe}).to_string(),"notes":"Imported legacy recipe. Choose registered operators and validate code before saving a runnable version."}))).await?;
    response["legacyAdapter"] = json!(true);
    Ok((status, Json(response)))
}
