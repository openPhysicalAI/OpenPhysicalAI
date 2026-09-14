//! Cross-domain definitions and durable DAG orchestration, using the existing SSH/K8s executor.
use super::*;
use axum::extract::Query;
use std::{collections::BTreeMap, sync::Weak, time::Duration};
use workflow_code::{Pipeline, compile, digest};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageQuery {
    pub offset: Option<i64>,
    pub dataset_id: Option<String>,
}

pub async fn catalog() -> Json<Value> {
    let operators: Vec<Value> = operators::catalog()["operators"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["domain"] != "simulation")
        .cloned()
        .collect();
    Json(
        json!({"language":"openphysicalai.pipeline/v1","template":workflow_code::template(),
        "templates":[{"id":"runtime-check","name":"Runtime diagnostics","code":workflow_code::template()},
            {"id":"lerobot-prepare","name":"LeRobot training-set preparation","code":workflow_code::preparation_template()}],
        "operators":operators,"limits":{"maxNodes":16,"maxParallelism":4},
        "capabilities":{"datasetInput":true,"reportOutputs":true,"arbitraryCode":false,"datasetTransformation":true,
            "boundedPreparationOnly":true,"editableDrafts":true,"immutableRuns":true}}),
    )
}

pub async fn validate(Json(body): Json<Value>) -> Result<Json<Value>, ApiError> {
    Ok(Json(compile(&body["code"])?.1))
}

pub async fn definition(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"definition":load(&state,&id,"workflow_definition").await?}),
    ))
}

async fn load(state: &AppState, id: &str, kind: &str) -> Result<Value, ApiError> {
    state
        .repository
        .find_in_center(id, kind, "workflows")
        .await?
        .ok_or_else(|| ApiError::not_found("Workflow definition or running does not exist"))
}

fn origin(value: &Value) -> Result<&str, ApiError> {
    let value = value.as_str().unwrap_or("data");
    if ![
        "data",
        "asset",
        "scenario",
        "simulation",
        "training",
        "evaluation",
        "resource",
    ]
    .contains(&value)
    {
        return Err(ApiError::bad_request("Invalid Field"));
    }
    Ok(value)
}

/// Drafts may be incomplete and invalid, but are bounded documents, not execution instructions.
fn draft_document(body: &Value) -> Result<Value, ApiError> {
    let name = body["name"].as_str().unwrap_or("Untitled Pipeline").trim();
    let code_text = body["codeText"]
        .as_str()
        .ok_or_else(|| ApiError::bad_request("codeText must be stringed"))?;
    let notes = body["notes"].as_str().unwrap_or("");
    if name.is_empty()
        || name.chars().count() > 120
        || code_text.len() > 64 * 1024
        || notes.len() > 4000
    {
        return Err(ApiError::bad_request(
            "Name maximum 120 words, code maximum 64 KiB, iterative maximum 4000 bytes",
        ));
    }
    let binding = body.get("binding").cloned().unwrap_or_else(|| json!({}));
    let fields = binding
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Binding must be a JSON object"))?;
    if binding.to_string().len() > 8192
        || fields
            .keys()
            .any(|key| !["sourceDatasetId", "resourceId", "runtime"].contains(&key.as_str()))
    {
        return Err(ApiError::bad_request(
            "Beinding only supports sourceDatasetId / sourceId / runtime, up to 8 KiB",
        ));
    }
    for key in ["sourceDatasetId", "resourceId"] {
        if fields
            .get(key)
            .is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| s.len() > 400))
        {
            return Err(ApiError::bad_request(format!(
                "{key} must be an ID of up to 400 bytes"
            )));
        }
    }
    if let Some(runtime) = fields.get("runtime").filter(|v| !v.is_null()) {
        if runtime.as_object().is_none_or(|o| {
            o.keys().any(|key| {
                !["pythonExecutable", "containerImage", "cpu", "memoryGiB"].contains(&key.as_str())
            })
        }) {
            return Err(ApiError::bad_request(
                "Runtime does not support environment variables, vouchers or arbitrary commands",
            ));
        }
    }
    let validation = match serde_json::from_str::<Value>(code_text) {
        Ok(code) => match compile(&code) {
            Ok((_, validation)) => validation,
            Err(error) => json!({"valid":false,"error":error.message}),
        },
        Err(error) => json!({"valid":false,"error":format!("JSON: {error}")}),
    };
    Ok(
        json!({"name":name,"codeText":code_text,"originCenter":origin(&body["originCenter"])?,
        "binding":binding,"notes":notes,"validation":validation}),
    )
}

async fn draft_references(state: &AppState, body: &Value) -> Result<(), ApiError> {
    if let Some(id) = body["baseDefinitionId"].as_str() {
        load(state, id, "workflow_definition").await?;
    }
    if let Some(id) = body["baseRunId"].as_str() {
        let workflow = state
            .repository
            .find_in_center(id, "workflow_run", "workflows")
            .await?;
        if workflow.is_none()
            && state
                .repository
                .find_in_center(id, "run", "data")
                .await?
                .is_none()
        {
            return Err(ApiError::not_found("Original Run does not exist"));
        }
    }
    Ok(())
}

pub async fn drafts(
    State(state): State<Arc<AppState>>,
    Query(query): Query<PageQuery>,
) -> Result<Json<Value>, ApiError> {
    page(&state, "workflow_draft", query.offset.unwrap_or(0), None).await
}

pub async fn create_draft(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let mut draft = draft_document(&body)?;
    draft_references(&state, &body).await?;
    let id = format!("workflow-draft-{}", short_id());
    draft["id"] = json!(id);
    draft["revision"] = json!(1);
    draft["baseDefinitionId"] = body["baseDefinitionId"].clone();
    draft["baseRunId"] = body["baseRunId"].clone();
    draft["createdAt"] = json!(Utc::now().to_rfc3339());
    draft["updatedAt"] = draft["createdAt"].clone();
    state
        .repository
        .insert("workflow_draft", "workflows", &id, None, &draft)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"draft":load(&state,&id,"workflow_draft").await?,"createdRun":false})),
    ))
}

pub async fn draft(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let draft = load(&state, &id, "workflow_draft").await?;
    let mut definitions: Vec<_> = state
        .repository
        .list("workflow_definition")
        .await?
        .into_iter()
        .filter(|d| d["draftId"] == id)
        .collect();
    definitions.sort_by(|a, b| b["createdAt"].as_str().cmp(&a["createdAt"].as_str()));
    definitions.truncate(50);
    let mut runs: Vec<_> = state
        .repository
        .list("workflow_run")
        .await?
        .into_iter()
        .filter(|r| r["draftId"] == id)
        .collect();
    runs.sort_by(|a, b| b["createdAt"].as_str().cmp(&a["createdAt"].as_str()));
    runs.truncate(50);
    for run in &mut runs {
        run.as_object_mut().unwrap().remove("definitionSnapshot");
    }
    Ok(Json(
        json!({"draft":draft,"definitions":definitions,"runs":runs}),
    ))
}

pub async fn update_draft(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let lock = workflow_lock(&state, &id).await;
    let _guard = lock.lock().await;
    let previous = load(&state, &id, "workflow_draft").await?;
    if body["expectedRevision"].as_u64().is_none()
        || body["expectedRevision"] != previous["revision"]
    {
        return Err(ApiError::conflict(
            "Drafts have been modified by helpers or other users. Please refresh and merge and try again",
        ));
    }
    let mut next = draft_document(&body)?;
    for key in ["id", "createdAt", "baseDefinitionId", "baseRunId"] {
        next[key] = previous[key].clone();
    }
    next["revision"] = json!(previous["revision"].as_u64().unwrap_or(0) + 1);
    next["updatedAt"] = json!(Utc::now().to_rfc3339());
    if !state
        .repository
        .compare_and_swap_workflow_draft(&previous, &next)
        .await?
    {
        return Err(ApiError::conflict(
            "The draft version has changed and no other changes are covered",
        ));
    }
    Ok(Json(json!({"draft":next})))
}

pub async fn revise(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (code, binding, base_definition, origin_center) = if let Some(run) = state
        .repository
        .find_in_center(&id, "workflow_run", "workflows")
        .await?
    {
        (
            run["definitionSnapshot"]["code"].clone(),
            run["binding"].clone(),
            run["definitionId"].clone(),
            run["originCenter"].clone(),
        )
    } else {
        let run = state
            .repository
            .find_in_center(&id, "run", "data")
            .await?
            .ok_or_else(|| ApiError::not_found("Run does not exist"))?;
        // Never copy signed grants, credentials, source snapshots or execution state into an editable draft.
        let task = run["config"]["executor"]["task"]
            .as_str()
            .unwrap_or_default();
        let mut code = if task == dataset_preparation::TASK {
            workflow_code::preparation_template()
        } else {
            workflow_code::template()
        };
        code["name"] = run["name"].clone();
        if task == dataset_preparation::TASK {
            code["nodes"][0]["parameters"] = run["config"]["preparationRequest"].clone();
        } else {
            let operator = operators::find(task).map_err(|_| {
                ApiError::bad_request(
                    "There is no reusable code for this historical operation, Pipeline",
                )
            })?;
            code["nodes"][0]["operator"] = json!(format!(
                "{task}@{}",
                operator["version"].as_str().unwrap_or_default()
            ));
            let mut params = json!({});
            for key in ["timeoutSeconds", "delaySeconds"] {
                if let Some(value) = run["config"]["executor"].get(key) {
                    params[key] = value.clone();
                }
            }
            code["nodes"][0]["parameters"] = params;
        }
        let mut binding = json!({"sourceDatasetId":run["config"]["sourceDatasetId"],"resourceId":run["resourceId"]});
        if task == dataset_preparation::TASK {
            binding["runtime"] = run["config"]["preparationRuntime"].clone();
        }
        (code, binding, Value::Null, json!("data"))
    };
    let mut binding = binding;
    if let Some(object) = binding.as_object_mut() {
        object
            .retain(|key, _| ["sourceDatasetId", "resourceId", "runtime"].contains(&key.as_str()));
    }
    create_draft(State(state), Json(json!({"name":code["name"],"codeText":serde_json::to_string_pretty(&code).unwrap(),
        "binding":binding,"originCenter":origin_center,"baseDefinitionId":base_definition,"baseRunId":id,
        "notes":"Resume from the running snapshot; changes and test runs will generate new versions and new operations, which will remain unchanged."}))).await
}

pub async fn definitions(
    State(state): State<Arc<AppState>>,
    Query(query): Query<PageQuery>,
) -> Result<Json<Value>, ApiError> {
    page(
        &state,
        "workflow_definition",
        query.offset.unwrap_or(0),
        None,
    )
    .await
}

pub async fn runs(
    State(state): State<Arc<AppState>>,
    Query(query): Query<PageQuery>,
) -> Result<Json<Value>, ApiError> {
    page(
        &state,
        "workflow_run",
        query.offset.unwrap_or(0),
        query.dataset_id.as_deref(),
    )
    .await
}

async fn page(
    state: &AppState,
    kind: &str,
    offset: i64,
    dataset_id: Option<&str>,
) -> Result<Json<Value>, ApiError> {
    if offset < 0 {
        return Err(ApiError::bad_request("You can't have negative numbers."));
    }
    let mut items = if let Some(id) = dataset_id.filter(|id| !id.is_empty()) {
        if id.len() > 400 {
            return Err(ApiError::bad_request("Dataset version ID is too long"));
        }
        let resolved = state
            .repository
            .find_in_center(id, "item", "data")
            .await?
            .map(|item| dataset_model::reference(&item))
            .unwrap_or_else(|| id.to_owned());
        state
            .repository
            .page_dataset_workflow_runs(&resolved, 51, offset)
            .await?
    } else {
        state
            .repository
            .page_center(kind, "workflows", 51, offset)
            .await?
    };
    let more = items.len() > 50;
    items.truncate(50);
    // Code is small and intentionally available on definition cards; execution snapshots/logs are detail-only.
    if kind == "workflow_run" {
        for item in &mut items {
            item.as_object_mut().unwrap().remove("definitionSnapshot");
        }
    }
    Ok(Json(
        json!({"items":items,"nextOffset":if more {Some(offset+50)} else {None}}),
    ))
}

pub async fn save(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let draft_id = body["draftId"].as_str();
    let version_lock = workflow_lock(&state, "workflow-definition-save").await;
    let _version_guard = version_lock.lock().await;
    let draft_lock = if let Some(id) = draft_id {
        Some(workflow_lock(&state, id).await)
    } else {
        None
    };
    let _draft_guard = if let Some(lock) = draft_lock.as_ref() {
        Some(lock.lock().await)
    } else {
        None
    };
    let (code, validation) = compile(&body["code"])?;
    if body["validatedSha256"] != validation["codeSha256"] {
        return Err(ApiError::conflict(
            "Please verify the current code first; change the code after validation needs to be recheck",
        ));
    }
    let origin = origin(&body["originCenter"])?;
    if workflow_code::is_preparation(&code) && origin != "data" {
        return Err(ApiError::bad_request("LeRobot, prepare Pipeline for data."));
    }
    let draft = if let Some(id) = draft_id {
        let draft = load(&state, id, "workflow_draft").await?;
        if body["draftRevision"].as_u64().is_none() || body["draftRevision"] != draft["revision"] {
            return Err(ApiError::conflict(
                "Draft version changed, save and verify the current draft",
            ));
        }
        let saved: Value = serde_json::from_str(draft["codeText"].as_str().unwrap_or_default())
            .map_err(|_| {
                ApiError::conflict(
                    "The lasting draft code is still invalid. Save the current code first",
                )
            })?;
        if compile(&saved)?.1["codeSha256"] != validation["codeSha256"]
            || draft["originCenter"] != origin
        {
            return Err(ApiError::conflict(
                "Save the draft before the definition is inconsistent with the draft.",
            ));
        }
        Some(draft)
    } else {
        None
    };
    let mut draft_versions = if let Some(id) = draft_id {
        state
            .repository
            .list("workflow_definition")
            .await?
            .into_iter()
            .filter(|d| d["draftId"] == id)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if let Some(existing) = draft_versions
        .iter()
        .find(|d| d["draftRevision"] == body["draftRevision"])
    {
        if existing["codeSha256"] != validation["codeSha256"]
            || existing["bundleDigest"] != validation["bundleDigest"]
        {
            return Err(ApiError::conflict(
                "The draft revision has been saved, but the code or running package has changed; save the new draft revision first",
            ));
        }
        return Ok((
            StatusCode::OK,
            Json(
                json!({"definition":existing,"createdRun":false,"createdDataset":false,"replayed":true}),
            ),
        ));
    }
    draft_versions.sort_by_key(|d| d["revision"].as_u64().unwrap_or(0));
    let previous_id = body["previousVersionId"]
        .as_str()
        .or_else(|| draft_versions.last().and_then(|d| d["id"].as_str()))
        .or_else(|| draft.as_ref().and_then(|d| d["baseDefinitionId"].as_str()));
    let parent = if let Some(id) = previous_id {
        Some(load(&state, id, "workflow_definition").await?)
    } else {
        None
    };
    let id = format!("workflow-{}", short_id());
    let logical_id = parent
        .as_ref()
        .and_then(|p| p["logicalId"].as_str())
        .unwrap_or(&id);
    let parent_revision = parent
        .as_ref()
        .and_then(|p| p["revision"].as_u64())
        .unwrap_or(0);
    // Editing an old run is a branch from its actual code, not an overwrite of a newer version.
    // Draft-backed branches allocate a fresh logical version while retaining the true parent.
    let revision = if draft.is_some() {
        state
            .repository
            .list("workflow_definition")
            .await?
            .iter()
            .filter(|d| d["logicalId"] == logical_id)
            .filter_map(|d| d["revision"].as_u64())
            .max()
            .unwrap_or(parent_revision)
            + 1
    } else {
        parent_revision + 1
    };
    let external_key = format!("workflow-version:{logical_id}:{revision}");
    if state.repository.external_exists(&external_key).await? {
        return Err(ApiError::conflict(
            "Updated version of code, based on the latest version, or new standalone Pipeline",
        ));
    }
    // The unique key prevents two different definitions from being called the same logical version.
    let definition = json!({"id":id,"name":code.name,"originCenter":origin,
        "logicalId":logical_id,"revision":revision,
        "previousVersionId":previous_id,"code":validation["code"],
        "codeSha256":validation["codeSha256"],"bundleDigest":validation["bundleDigest"],
        "draftId":draft_id,"draftRevision":draft.as_ref().map(|d| d["revision"].clone()),
        "notes":draft.as_ref().map(|d| d["notes"].clone()),
        "status":"validated","outputKind":validation["outputKind"],"supportsDatasetPublication":validation["supportsDatasetPublication"],"createdAt":Utc::now().to_rfc3339()});
    if let Err(error) = state
        .repository
        .insert(
            "workflow_definition",
            "workflows",
            &id,
            Some(&external_key),
            &definition,
        )
        .await
    {
        // The database unique key remains authoritative across API processes.
        if state.repository.external_exists(&external_key).await? {
            return Err(ApiError::conflict(
                "Other editors have saved a new version, please refresh it and try again; original version is not overwritten",
            ));
        }
        return Err(error.into());
    }
    Ok((
        StatusCode::CREATED,
        Json(
            json!({"definition":load(&state,&id,"workflow_definition").await?,"createdRun":false,"createdDataset":false}),
        ),
    ))
}

pub async fn create_run(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let definition = load(&state, &id, "workflow_definition").await?;
    let (code, validation) = compile(&definition["code"])?;
    let request_id = body["requestId"]
        .as_str()
        .filter(|s| {
            (8..=128).contains(&s.len())
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        .ok_or_else(|| {
            ApiError::bad_request(
                "8–128 bitrequestId (letters, numbers, short-wires) for creation, etc.",
            )
        })?;
    let parent_id = format!("workflow-run-{}", &digest(&json!(request_id))[..32]);
    let run_lock = workflow_lock(&state, &parent_id).await;
    let _run_guard = run_lock.lock().await;
    let draft_id = body["draftId"]
        .as_str()
        .or_else(|| definition["draftId"].as_str());
    let draft = if let Some(draft_id) = draft_id {
        Some(load(&state, draft_id, "workflow_draft").await?)
    } else {
        None
    };
    if body["draftId"].is_string() {
        let draft = draft.as_ref().unwrap();
        if body["draftRevision"].as_u64().is_none() || body["draftRevision"] != draft["revision"] {
            return Err(ApiError::conflict(
                "Draft changed, save the version before creating the running",
            ));
        }
        let value: Value = serde_json::from_str(draft["codeText"].as_str().unwrap_or_default())
            .map_err(|_| {
                ApiError::conflict("Draft code is invalid and cannot be used to create running")
            })?;
        if compile(&value)?.1["codeSha256"] != definition["codeSha256"] {
            return Err(ApiError::conflict(
                "Draft code is different from the non-variable version selected. Save the new version first",
            ));
        }
    }
    let base_run_id = body["baseRunId"]
        .as_str()
        .or_else(|| draft.as_ref().and_then(|d| d["baseRunId"].as_str()));
    if let Some(base) = base_run_id {
        draft_references(&state, &json!({"baseRunId":base})).await?;
    }
    let mut binding = json!({"definitionId":id,"sourceDatasetId":body["sourceDatasetId"],"resourceId":body["resourceId"]});
    if workflow_code::is_preparation(&code) {
        let resource = state
            .repository
            .find_in_center(
                body["resourceId"].as_str().unwrap_or_default(),
                "item",
                "resource",
            )
            .await?
            .ok_or_else(|| ApiError::not_found("Calculate resource does not exist"))?;
        binding["runtime"] = dataset_preparation::validate_runtime(
            resource["resourceType"].as_str().unwrap_or_default(),
            &body["runtime"],
        )?;
    } else if body
        .get("runtime")
        .is_some_and(|v| !v.is_null() && v != &json!({}))
    {
        return Err(ApiError::bad_request(
            "Pipeline does not accept custom running mirrors or commands",
        ));
    }
    dataset_references::freeze_inputs(&state, &mut binding).await?;
    let request_hash = digest(
        &json!({"binding":binding,"baseRunId":base_run_id,"draftId":draft_id,"draftRevision":body["draftRevision"]}),
    );
    if let Some(existing) = state
        .repository
        .find_in_center(&parent_id, "workflow_run", "workflows")
        .await?
    {
        if existing["requestSha256"] != request_hash {
            return Err(ApiError::conflict(
                "This requestID has been used for different running parameters",
            ));
        }
        return Ok((
            StatusCode::OK,
            Json(json!({"run":existing,"replayed":true})),
        ));
    }
    if definition["bundleDigest"] != validation["bundleDigest"]
        || definition["codeSha256"] != validation["codeSha256"]
    {
        return Err(ApiError::conflict(
            "The algorithm has changed. Please recheck and save the new version and do not quietly replace the frozen code",
        ));
    }
    let mut children = Vec::new();
    let mut node_runs = BTreeMap::new();
    let run_type = match definition["originCenter"].as_str() {
        Some("simulation") => "simulation",
        Some("training") => "training",
        Some("evaluation") => "evaluation",
        _ => "data",
    };
    for node in &code.nodes {
        let mut node_config = json!({"sourceDatasetId":body["sourceDatasetId"],
            "executor":workflow_code::config(node),"workflowRunId":parent_id,"workflowNodeId":node.id,"workflowDefinitionId":id});
        if node.operator == "lerobot-prepare@1" {
            node_config["executor"] =
                json!({"task":dataset_preparation::TASK,"timeoutSeconds":1800});
            node_config["preparationRequest"] = serde_json::to_value(&node.parameters).unwrap();
            node_config["preparationRuntime"] = binding["runtime"].clone();
        }
        let mut child = prepare_run_record(
            &state,
            &json!({"type":run_type,"name":format!("{} / {}",code.name,node.id),
            "resourceId":body["resourceId"],"config":node_config}),
        )
        .await?;
        child["statusMessage"] = json!(
            "Waiting for workflow scheduling; only submission or cancellation through parent workflow"
        );
        child["config"]["workflowLogicalId"] = definition["logicalId"].clone();
        child["config"]["workflowCodeSha256"] = definition["codeSha256"].clone();
        child["config"]["workflowBaseRunId"] = json!(base_run_id);
        node_runs.insert(node.id.clone(), child["id"].clone());
        children.push(child);
    }
    let run = json!({"id":parent_id,"name":code.name,"definitionId":id,"definitionSnapshot":definition,
        "originCenter":definition["originCenter"],"codeSha256":definition["codeSha256"],
        "draftId":draft_id,"draftRevision":body.get("draftRevision").unwrap_or(&definition["draftRevision"]),
        "baseRunId":base_run_id,"outputKind":validation["outputKind"],
        "binding":binding,"requestSha256":request_hash,"nodeRuns":node_runs,
        "status":"queued","progress":0,"createdAt":Utc::now().to_rfc3339(),"outputs":{},
        "statusMessage":"Operation is frozen and not yet submitted. Execute after confirmation; change codes or parameters must create new operations and history snapshots will not be overridden."});
    let mut records = vec![("workflow_run", "workflows", &run)];
    for child in &children {
        records.push(("run", run_type, child));
    }
    state.repository.insert_bundle(&records).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"run":load(&state,&parent_id,"workflow_run").await?,"replayed":false})),
    ))
}

pub async fn detail(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let run = load(&state, &id, "workflow_run").await?;
    let children = children(&state, &run).await?;
    Ok(Json(json!({"run":run,"children":children})))
}

async fn children(state: &AppState, run: &Value) -> Result<BTreeMap<String, Value>, ApiError> {
    let mut result = BTreeMap::new();
    for (node, id) in run["nodeRuns"]
        .as_object()
        .ok_or_else(|| ApiError::conflict("Missing Node Map"))?
    {
        let child = state
            .repository
            .find(id.as_str().unwrap_or_default())
            .await?
            .ok_or_else(|| {
                ApiError::conflict("Workstream task missing, no further submission allowed")
            })?;
        if child["config"]["workflowRunId"] != run["id"] {
            return Err(ApiError::conflict("Irresponsible for sub-mission."));
        }
        result.insert(node.clone(), child);
    }
    Ok(result)
}

fn terminal(run: &Value) -> bool {
    ["completed", "failed", "cancelled"].contains(&run["status"].as_str().unwrap_or_default())
}
fn verified(run: &Value) -> bool {
    run["status"] == "completed" && run["execution"]["resultValidation"]["passed"] == true
}

/// Pure scheduling decision: no natural-language fields or client-provided status can unlock nodes.
pub(super) fn ready_nodes(code: &Pipeline, children: &BTreeMap<String, Value>) -> Vec<String> {
    if children.len() != code.nodes.len() || children.values().any(|r| terminal(r) && !verified(r))
    {
        return vec![];
    }
    let active = children
        .values()
        .filter(|r| !terminal(r) && r["status"] != "queued")
        .count();
    code.nodes
        .iter()
        .filter(|n| {
            children.get(&n.id).is_some_and(|r| r["status"] == "queued")
                && n.needs
                    .iter()
                    .all(|dep| children.get(dep).is_some_and(verified))
        })
        .take(code.max_parallelism.saturating_sub(active))
        .map(|n| n.id.clone())
        .collect()
}

pub async fn action(
    State(state): State<Arc<AppState>>,
    Path((id, action)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let lock = workflow_lock(&state, &id).await;
    let _guard = lock.lock().await;
    let mut run = load(&state, &id, "workflow_run").await?;
    match action.as_str() {
        "start" if run["status"] == "queued" => {
            for child in children(&state, &run).await?.values() {
                dataset_references::validate_inputs(&state, &child["config"]).await?;
                executor::verify_dispatch(&child["execution"])
                    .map_err(|e| ApiError::conflict(e.to_string()))?;
            }
            run["status"] = json!("running");
            run["startedAt"] = json!(Utc::now().to_rfc3339());
            run["statusMessage"] = json!(
                "Waiting for the Protracted Scheduler to submit as dependent; remote status is based on submission reports"
            );
        }
        "cancel" if !terminal(&run) => {
            run["status"] = json!("cancelling");
            run["stopOutcome"] = json!("cancelled");
            run["statusMessage"] =
                json!("Canceled requested, awaiting the discontinuation of all remote tasks");
        }
        "start" | "cancel" => {
            return Err(ApiError::conflict(
                "The current state cannot perform this operation; rerun with the same code version to create a new running",
            ));
        }
        _ => return Err(ApiError::bad_request("Only start / cancel")),
    }
    state.repository.update(&id, &run).await?;
    // Cancelling an unsubmitted DAG is local and safe; remote reconciliation stays asynchronous.
    if action == "cancel"
        && children(&state, &run)
            .await?
            .values()
            .all(|c| c["execution"]["mode"] == "ready" || terminal(c))
    {
        tick_locked(&state, &id).await?;
        run = load(&state, &id, "workflow_run").await?;
    }
    Ok(Json(json!({"run":run})))
}

pub(super) async fn tick(state: &Arc<AppState>, id: &str) -> Result<(), ApiError> {
    let lock = workflow_lock(state, id).await;
    let _guard = lock.lock().await;
    let result = tick_locked(state, id).await;
    if let Err(error) = &result {
        if let Ok(mut latest) = load(state, id, "workflow_run").await {
            latest["lastError"] = json!(error.message);
            let _ = state.repository.update(id, &latest).await;
        }
    }
    result
}

async fn workflow_lock(state: &AppState, id: &str) -> Arc<tokio::sync::Mutex<()>> {
    state
        .run_locks
        .lock()
        .await
        .entry(id.to_string())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

async fn tick_locked(state: &Arc<AppState>, id: &str) -> Result<(), ApiError> {
    let mut run = load(state, id, "workflow_run").await?;
    if !["running", "cancelling"].contains(&run["status"].as_str().unwrap_or_default()) {
        return Ok(());
    }
    let (code, _) = compile(&run["definitionSnapshot"]["code"])?;
    let current = children(state, &run).await?;
    if current.values().any(|c| terminal(c) && !verified(c)) && run["status"] != "cancelling" {
        run["status"] = json!("cancelling");
        run["stopOutcome"] = json!("failed");
        run["statusMessage"] = json!(
            "Failure of nodes or failure of reporting; stopping follow-up nodes, stopping remaining tasks"
        );
        state.repository.update(id, &run).await?;
    }
    if run["status"] == "cancelling" {
        for child in current.values().filter(|c| !terminal(c)) {
            // Persisted child IDs and executor cancellation intent make restart reconciliation safe.
            if let Err(e) =
                run_controller::action(state, child["id"].as_str().unwrap_or_default(), "cancel")
                    .await
            {
                run["lastError"] = json!(e.message);
            }
        }
    } else {
        for node in ready_nodes(&code, &current) {
            let child = &current[&node];
            if let Err(e) =
                run_controller::action(state, child["id"].as_str().unwrap_or_default(), "start")
                    .await
            {
                // A rejected pre-submit validation is a blocked workflow, not a successful/no-op node.
                run["lastError"] = json!(e.message);
                run["status"] = json!("cancelling");
                run["stopOutcome"] = json!("failed");
                break;
            }
        }
    }
    let current = children(state, &run).await?;
    let completed = current.values().filter(|c| verified(c)).count();
    run["progress"] = json!(completed * 100 / code.nodes.len());
    if run["status"] == "cancelling" && current.values().all(terminal) {
        run["status"] = run["stopOutcome"].clone();
        run["finishedAt"] = json!(Utc::now().to_rfc3339());
        run["statusMessage"] =
            json!("All sub-tasks closed; code, input and running evidence retained");
    } else if run["status"] == "running" && completed == code.nodes.len() {
        run["status"] = json!("completed");
        run["finishedAt"] = json!(Utc::now().to_rfc3339());
        run["statusMessage"] = if workflow_code::is_preparation(&code) {
            json!(
                "Training pack preparation and official Loader reports validated; see output and visible release, not equivalent to release"
            )
        } else {
            json!(
                "The true implementation report for all nodes has been validated; the product is a diagnostic report, not a derivative data set"
            )
        };
        for (name, reference) in &code.outputs {
            let node = reference.strip_suffix(".report").unwrap();
            run["outputs"][name] = json!({"kind":if workflow_code::is_preparation(&code) {"training_dataset"} else {"diagnostic"},
                    "runId":current[node]["id"],"verified":true,"requiresPublication":workflow_code::is_preparation(&code)});
        }
    }
    run["updatedAt"] = json!(Utc::now().to_rfc3339());
    state.repository.update(id, &run).await?;
    Ok(())
}

pub fn spawn(weak: Weak<AppState>) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(5));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            let Some(state) = weak.upgrade() else {
                break;
            };
            let Ok(runs) = state.repository.pollable_runs(true).await else {
                continue;
            };
            let mut pending = tokio::task::JoinSet::new();
            for run in runs {
                if !["running", "cancelling"].contains(&run["status"].as_str().unwrap_or_default())
                {
                    continue;
                }
                // Pre-created children already protect input/resource dependencies. Remote I/O
                // is serialized per workflow, not under the platform-wide business write gate.
                while pending.len() >= 4 {
                    let _ = pending.join_next().await;
                }
                let state = Arc::clone(&state);
                pending.spawn(async move {
                    let _ = tick(&state, run["id"].as_str().unwrap_or_default()).await;
                });
            }
            while pending.join_next().await.is_some() {}
        }
    });
}
