use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use std::collections::BTreeMap;
use tower::ServiceExt;

async fn call(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn two_nodes() -> Value {
    let mut code = workflow_code::template();
    code["nodes"].as_array_mut().unwrap().push(
        json!({"id":"second","operator":"runtime-check@1","needs":["environment"],"parameters":{}}),
    );
    code["outputs"]["second"] = json!("second.report");
    code
}

#[test]
fn compiler_rejects_natural_language_and_non_executable_definitions() {
    let mut cases = vec![
        json!(
            "\u{5c06} EgoDemo \u{8f6c}\u{6362}\u{4e3a}\u{624b}\u{90e8}\u{59ff}\u{6001}\u{6570}\u{636e}"
        ),
        json!({"steps":["\u{8bfb}\u{53d6}","\u{5bf9}\u{9f50}"]}),
    ];
    let base = workflow_code::template();
    for (key, value) in [
        ("operator", json!("hawor-inference@1")),
        ("operator", json!("lerobot-prepare@1")),
        ("operator", json!("runtime-check@2")),
        ("parameters", json!({"command":"echo unsafe"})),
        ("parameters", json!({"timeoutSeconds":10000})),
    ] {
        let mut code = base.clone();
        code["nodes"][0][key] = value;
        cases.push(code);
    }
    let mut cycle = two_nodes();
    cycle["nodes"][0]["needs"] = json!(["second"]);
    cases.push(cycle);
    let mut missing = base.clone();
    missing["nodes"][0]["needs"] = json!(["missing"]);
    cases.push(missing);
    let mut duplicate = two_nodes();
    duplicate["nodes"][1]["id"] = json!("environment");
    cases.push(duplicate);
    let mut output = base.clone();
    output["outputs"]["environment"] = json!("environment.dataset");
    cases.push(output);
    let mut extra = base.clone();
    extra["shell"] = json!("anything");
    cases.push(extra);
    for code in cases {
        assert!(workflow_code::compile(&code).is_err(), "{code}");
    }
    assert!(workflow_code::compile(&base).is_ok());
}

#[test]
fn scheduler_requires_verified_dependencies_and_respects_capacity() {
    let (code, _) = workflow_code::compile(&two_nodes()).ok().unwrap();
    let mut children: BTreeMap<String, Value> = [
        ("environment".into(), json!({"status":"queued"})),
        ("second".into(), json!({"status":"queued"})),
    ]
    .into();
    assert_eq!(
        workflows::ready_nodes(&code, &children),
        vec!["environment"]
    );
    children.get_mut("environment").unwrap()["status"] = json!("submitting");
    assert!(workflows::ready_nodes(&code, &children).is_empty());
    children.get_mut("environment").unwrap()["status"] = json!("completed");
    assert!(workflows::ready_nodes(&code, &children).is_empty());
    children.get_mut("environment").unwrap()["execution"] =
        json!({"resultValidation":{"passed":true}});
    assert_eq!(workflows::ready_nodes(&code, &children), vec!["second"]);
    children.get_mut("environment").unwrap()["status"] = json!("failed");
    assert!(workflows::ready_nodes(&code, &children).is_empty());
}

async fn definition(app: &Router) -> Value {
    let code = two_nodes();
    let (_, validation) = call(app, "POST", "/api/workflows/validate", json!({"code":code})).await;
    let (status, saved) = call(
        app,
        "POST",
        "/api/workflows/definitions",
        json!({"code":code,"validatedSha256":validation["codeSha256"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    saved["definition"].clone()
}

#[tokio::test]
async fn definitions_are_immutable_code_only_and_create_no_business_outputs() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (_, before) = call(&app, "GET", "/api/bootstrap", json!({})).await;
    let first = definition(&app).await;
    let mut code = first["code"].clone();
    code["name"] = json!("\u{65b0}\u{7248}\u{672c}");
    let (status, _) = call(
        &app,
        "POST",
        "/api/workflows/definitions",
        json!({"code":code,"validatedSha256":first["codeSha256"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (_, validated) = call(
        &app,
        "POST",
        "/api/workflows/validate",
        json!({"code":code}),
    )
    .await;
    let (_,next)=call(&app,"POST","/api/workflows/definitions",json!({"code":code,"validatedSha256":validated["codeSha256"],"previousVersionId":first["id"]})).await;
    assert_eq!(next["definition"]["revision"], 2);
    assert_eq!(next["definition"]["logicalId"], first["logicalId"]);
    let duplicate = call(&app,"POST","/api/workflows/definitions",json!({"code":code,"validatedSha256":validated["codeSha256"],"previousVersionId":first["id"]})).await;
    assert_eq!(
        duplicate.0,
        StatusCode::CONFLICT,
        "same logical revision cannot branch silently"
    );
    let (_, defs) = call(&app, "GET", "/api/workflows/definitions", json!({})).await;
    assert!(defs["items"].as_array().unwrap().contains(&first));
    let (_, after) = call(&app, "GET", "/api/bootstrap", json!({})).await;
    assert_eq!(before["runs"], after["runs"]);
    assert_eq!(before["items"]["data"], after["items"]["data"]);
}

#[tokio::test]
async fn runs_are_atomic_idempotent_and_children_cannot_bypass_workflow() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let definition = definition(&app).await;
    let (_, dataset) = call(
        &app,
        "POST",
        "/api/centers/data/items",
        json!({"name":"Workflow fixture","sourceUri":"s3://fixture/sample/","version":"v1"}),
    )
    .await;
    let (_,resource)=call(&app,"POST","/api/resources",json!({"name":"Workflow fixture","resourceType":"ssh_machine","host":"never-used.invalid","username":"qa"})).await;
    let path = format!(
        "/api/workflows/definitions/{}/runs",
        definition["id"].as_str().unwrap()
    );
    let body = json!({"requestId":"test-unique-workflow-request","sourceDatasetId":dataset["item"]["id"],"resourceId":resource["resource"]["id"]});
    let (status, created) = call(&app, "POST", &path, body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created} resource={resource}");
    let (status, replayed) = call(&app, "POST", &path, body.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replayed["run"]["id"], created["run"]["id"]);
    let mut changed = body.clone();
    changed["sourceDatasetId"] = json!("different");
    assert_eq!(
        call(&app, "POST", &path, changed).await.0,
        StatusCode::CONFLICT
    );
    let run_id = created["run"]["id"].as_str().unwrap();
    let (_, detail) = call(
        &app,
        "GET",
        &format!("/api/workflows/runs/{run_id}"),
        json!({}),
    )
    .await;
    assert_eq!(detail["children"].as_object().unwrap().len(), 2);
    for child in detail["children"].as_object().unwrap().values() {
        assert_eq!(child["execution"]["mode"], "ready");
        for action in ["start", "cancel", "retry"] {
            let path = format!(
                "/api/runs/{}/actions/{action}",
                child["id"].as_str().unwrap()
            );
            assert_eq!(
                call(&app, "POST", &path, json!({})).await.0,
                StatusCode::CONFLICT
            );
        }
    }
    let (_, cancel) = call(
        &app,
        "POST",
        &format!("/api/workflows/runs/{run_id}/actions/cancel"),
        json!({}),
    )
    .await;
    assert_eq!(cancel["run"]["status"], "cancelled");
    let (_, detail) = call(
        &app,
        "GET",
        &format!("/api/workflows/runs/{run_id}"),
        json!({}),
    )
    .await;
    assert!(
        detail["children"]
            .as_object()
            .unwrap()
            .values()
            .all(|c| c["status"] == "cancelled")
    );
    let (_, after) = call(&app, "GET", "/api/workflows/runs", json!({})).await;
    assert_eq!(after["items"].as_array().unwrap().len(), 1);
    let dataset_id = dataset["item"]["id"].as_str().unwrap();
    let (_, scoped) = call(
        &app,
        "GET",
        &format!("/api/workflows/runs?datasetId={dataset_id}"),
        json!({}),
    )
    .await;
    assert_eq!(scoped["items"][0]["id"], created["run"]["id"]);
    let (_, other) = call(
        &app,
        "GET",
        "/api/workflows/runs?datasetId=another-version",
        json!({}),
    )
    .await;
    assert!(other["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn dataset_scope_is_applied_before_workflow_pagination() {
    let state = state_fixture().await;
    for n in 0..60 {
        let run = json!({"id":format!("workflow-run-scope-{n:03}"),"binding":{"sourceDatasetId":if n<2 {"target-version"} else {"unrelated-version"}}});
        state
            .repository
            .insert(
                "workflow_run",
                "workflows",
                run["id"].as_str().unwrap(),
                None,
                &run,
            )
            .await
            .unwrap();
    }
    let first = state
        .repository
        .page_dataset_workflow_runs("target-version", 1, 0)
        .await
        .unwrap();
    let second = state
        .repository
        .page_dataset_workflow_runs("target-version", 1, 1)
        .await
        .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert_ne!(first[0]["id"], second[0]["id"]);
    assert_eq!(first[0]["binding"]["sourceDatasetId"], "target-version");
    assert!(
        state
            .repository
            .page_dataset_workflow_runs("target-version", 1, 2)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn invalid_later_node_leaves_no_partial_runs() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let mut code = two_nodes();
    code["nodes"][1]["operator"] = json!("dataset-inspect@1");
    let (_, validated) = call(
        &app,
        "POST",
        "/api/workflows/validate",
        json!({"code":code}),
    )
    .await;
    let (_, saved) = call(
        &app,
        "POST",
        "/api/workflows/definitions",
        json!({"code":code,"validatedSha256":validated["codeSha256"]}),
    )
    .await;
    let (_, dataset) = call(
        &app,
        "POST",
        "/api/centers/data/items",
        json!({"name":"Object input","sourceUri":"s3://fixture/sample/","version":"v1"}),
    )
    .await;
    let (_,resource)=call(&app,"POST","/api/resources",json!({"name":"Fixture","resourceType":"ssh_machine","host":"never-used.invalid","username":"qa"})).await;
    let (_, before) = call(&app, "GET", "/api/runs", json!({})).await;
    let (status,_)=call(&app,"POST",&format!("/api/workflows/definitions/{}/runs",saved["definition"]["id"].as_str().unwrap()),json!({"requestId":"atomic-validation-test","sourceDatasetId":dataset["item"]["id"],"resourceId":resource["resource"]["id"]})).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "object URI cannot be inspected as local directory"
    );
    let (_, after) = call(&app, "GET", "/api/runs", json!({})).await;
    assert_eq!(before, after);
    let (_, parents) = call(&app, "GET", "/api/workflows/runs", json!({})).await;
    assert!(parents["items"].as_array().unwrap().is_empty());
}

async fn state_fixture() -> Arc<AppState> {
    let config = AppConfig::for_test();
    Arc::new(AppState {
        metadata_write_gate: tokio::sync::Mutex::new(()),
        run_locks: tokio::sync::Mutex::new(HashMap::new()),
        repository: MetadataRepository::connect(&config.database_url, true)
            .await
            .unwrap(),
        object_storage: config.object_storage,
        credential_dir: config.credential_dir,
        database_kind: "sqlite".into(),
        database_location: "memory".into(),
        database_source: "test".into(),
        startup_database_configuration: None,
    })
}

async fn scheduler_fixture(state: &Arc<AppState>, verified: bool) {
    let parent = json!({"id":"workflow-run-test","status":"running","definitionSnapshot":{"code":two_nodes()},"nodeRuns":{"environment":"run-env-test","second":"run-second-test"},"outputs":{}});
    let first = json!({"id":"run-env-test","status":"completed","config":{"workflowRunId":"workflow-run-test","executor":{"task":"runtime-check"}},"execution":{"mode":"remote","resultValidation":{"passed":verified}}});
    let second = json!({"id":"run-second-test","status":if verified {"completed"} else {"queued"},"config":{"workflowRunId":"workflow-run-test","executor":{"task":"runtime-check"}},"execution":{"mode":"ready","resultValidation":{"passed":verified}}});
    state
        .repository
        .insert_bundle(&[
            ("workflow_run", "workflows", &parent),
            ("run", "data", &first),
            ("run", "data", &second),
        ])
        .await
        .unwrap();
}

#[tokio::test]
async fn scheduler_recovers_from_persisted_children_and_only_publishes_verified_reports() {
    let state = state_fixture().await;
    scheduler_fixture(&state, true).await;
    // Fresh controller state, same persisted repository, no in-memory queue or regenerated node IDs.
    let recovered = Arc::new(AppState {
        metadata_write_gate: tokio::sync::Mutex::new(()),
        run_locks: tokio::sync::Mutex::new(HashMap::new()),
        repository: state.repository.clone(),
        object_storage: state.object_storage.clone(),
        credential_dir: state.credential_dir.clone(),
        database_kind: "sqlite".into(),
        database_location: "memory".into(),
        database_source: "test".into(),
        startup_database_configuration: None,
    });
    workflows::tick(&recovered, "workflow-run-test")
        .await
        .unwrap();
    let run = recovered
        .repository
        .find("workflow-run-test")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(run["status"], "completed");
    assert_eq!(run["progress"], 100);
    assert_eq!(run["outputs"]["second"]["runId"], "run-second-test");
    let before = recovered.repository.list("run").await.unwrap();
    workflows::tick(&recovered, "workflow-run-test")
        .await
        .unwrap();
    assert_eq!(before, recovered.repository.list("run").await.unwrap());
    assert_eq!(
        run,
        recovered
            .repository
            .find("workflow-run-test")
            .await
            .unwrap()
            .unwrap()
    );
}

#[tokio::test]
async fn unverified_completed_node_stops_dag_and_cancels_pending_children() {
    let state = state_fixture().await;
    scheduler_fixture(&state, false).await;
    workflows::tick(&state, "workflow-run-test").await.unwrap();
    let parent = state
        .repository
        .find("workflow-run-test")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(parent["status"], "failed");
    assert!(parent["outputs"].as_object().unwrap().is_empty());
    let second = state
        .repository
        .find("run-second-test")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second["status"], "cancelled");
    assert_ne!(second["execution"]["submitted"], true);
}

#[tokio::test]
async fn workflow_reconciliation_is_independent_of_global_business_gate() {
    let state = state_fixture().await;
    scheduler_fixture(&state, true).await;
    let _business_write = state.metadata_write_gate.lock().await;
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        workflows::tick(&state, "workflow-run-test"),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        state
            .repository
            .find("workflow-run-test")
            .await
            .unwrap()
            .unwrap()["status"],
        "completed"
    );
}

#[test]
fn preparation_is_a_bounded_code_pipeline_not_an_arbitrary_conversion_dag() {
    let code = workflow_code::preparation_template();
    let (compiled, validation) = workflow_code::compile(&code).unwrap();
    assert!(workflow_code::is_preparation(&compiled));
    assert_eq!(validation["outputKind"], "training_dataset");
    assert_eq!(validation["supportsDatasetPublication"], true);
    assert_eq!(validation["publishesDataset"], false);
    for parameters in [
        json!({"episodeIndices":[1,2,3],"excludeEpisodes":[],"seed":42}),
        json!({"episodeIndices":[1,2,3,4],"excludeEpisodes":[1,2],"seed":42}),
        json!({"episodeIndices":[1,2,3,4],"excludeEpisodes":[9],"seed":42}),
        json!({"episodeIndices":[1,2,3,4],"excludeEpisodes":[],"seed":42,"command":"unsafe"}),
        json!({"episodeIndices":[1,2,3,4],"excludeEpisodes":[],"seed":-1}),
    ] {
        let mut bad = code.clone();
        bad["nodes"][0]["parameters"] = parameters;
        assert!(workflow_code::compile(&bad).is_err());
    }
    let mut combined = code.clone();
    combined["nodes"]
        .as_array_mut()
        .unwrap()
        .push(workflow_code::template()["nodes"][0].clone());
    assert!(workflow_code::compile(&combined).is_err());
    let mut parallel = code;
    parallel["maxParallelism"] = json!(2);
    assert!(workflow_code::compile(&parallel).is_err());
}

#[tokio::test]
async fn invalid_drafts_persist_and_optimistic_revisions_prevent_lost_updates() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let body = json!({"name":"Work in progress","codeText":"{ incomplete JSON","originCenter":"data","binding":{},"notes":"first experiment"});
    let (status, created) = call(&app, "POST", "/api/workflows/drafts", body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let draft = &created["draft"];
    assert_eq!(draft["validation"]["valid"], false);
    assert_eq!(draft["revision"], 1);
    let path = format!("/api/workflows/drafts/{}", draft["id"].as_str().unwrap());
    let mut edited = body.clone();
    edited["codeText"] = json!(serde_json::to_string_pretty(&workflow_code::template()).unwrap());
    edited["expectedRevision"] = json!(1);
    let (first, second) = tokio::join!(
        call(&app, "PUT", &path, edited.clone()),
        call(&app, "PUT", &path, edited.clone())
    );
    assert!([first.0, second.0].contains(&StatusCode::OK));
    assert!([first.0, second.0].contains(&StatusCode::CONFLICT));
    let (_, latest) = call(&app, "GET", &path, json!({})).await;
    assert_eq!(latest["draft"]["revision"], 2);
    assert_eq!(latest["draft"]["validation"]["valid"], true);
    assert!(latest["definitions"].as_array().unwrap().is_empty());
    assert!(latest["runs"].as_array().unwrap().is_empty());
    assert_eq!(
        call(&app, "PUT", &path, body).await.0,
        StatusCode::CONFLICT,
        "expectedRevision is mandatory"
    );
    let (_, runs) = call(&app, "GET", "/api/workflows/runs", json!({})).await;
    assert!(
        runs["items"].as_array().unwrap().is_empty(),
        "draft edits never submit jobs"
    );
}

#[tokio::test]
async fn drafts_save_immutable_versions_and_repeated_trials_preserve_old_runs() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let code = workflow_code::template();
    let (_, created) = call(
        &app,
        "POST",
        "/api/workflows/drafts",
        json!({"name":"Iterative pipeline","codeText":code.to_string(),"binding":{}}),
    )
    .await;
    let draft = &created["draft"];
    let save_body = json!({"code":code,"validatedSha256":draft["validation"]["codeSha256"],"draftId":draft["id"],"draftRevision":1});
    let (status, first) = call(
        &app,
        "POST",
        "/api/workflows/definitions",
        save_body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let (status, replay) = call(&app, "POST", "/api/workflows/definitions", save_body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["definition"], replay["definition"]);
    let (_, dataset) = call(
        &app,
        "POST",
        "/api/centers/data/items",
        json!({"name":"Trial source","sourceUri":"s3://fixture/trial/","version":"v1"}),
    )
    .await;
    let (_,resource)=call(&app,"POST","/api/resources",json!({"name":"Trial resource","resourceType":"ssh_machine","host":"never-used.invalid","username":"qa"})).await;
    let run_path = format!(
        "/api/workflows/definitions/{}/runs",
        first["definition"]["id"].as_str().unwrap()
    );
    let mut run_body = json!({"requestId":"first-iterative-trial","sourceDatasetId":dataset["item"]["id"],"resourceId":resource["resource"]["id"],"draftId":draft["id"],"draftRevision":1});
    let (status, trial) = call(&app, "POST", &run_path, run_body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{trial}");
    run_body["requestId"] = json!("second-iterative-trial");
    run_body["baseRunId"] = trial["run"]["id"].clone();
    let (status, second_trial) = call(&app, "POST", &run_path, run_body).await;
    assert_eq!(status, StatusCode::CREATED, "{second_trial}");
    assert_ne!(trial["run"]["id"], second_trial["run"]["id"]);
    assert_eq!(second_trial["run"]["baseRunId"], trial["run"]["id"]);
    let mut edited = code.clone();
    edited["nodes"][0]["parameters"]["timeoutSeconds"] = json!(45);
    let draft_path = format!("/api/workflows/drafts/{}", draft["id"].as_str().unwrap());
    let (_,updated)=call(&app,"PUT",&draft_path,json!({"expectedRevision":1,"name":"Iteration 2","codeText":edited.to_string(),"notes":"extend timeout","binding":{}})).await;
    let (status,new_version)=call(&app,"POST","/api/workflows/definitions",json!({"code":edited,"validatedSha256":updated["draft"]["validation"]["codeSha256"],"draftId":draft["id"],"draftRevision":2})).await;
    assert_eq!(status, StatusCode::CREATED, "{new_version}");
    assert_eq!(new_version["definition"]["revision"], 2);
    assert_eq!(
        new_version["definition"]["previousVersionId"],
        first["definition"]["id"]
    );
    let (_, old) = call(
        &app,
        "GET",
        &format!(
            "/api/workflows/runs/{}",
            trial["run"]["id"].as_str().unwrap()
        ),
        json!({}),
    )
    .await;
    assert_eq!(
        old["run"], trial["run"],
        "editing or new trials must not mutate the old snapshot"
    );
    let (_, history) = call(&app, "GET", &draft_path, json!({})).await;
    assert_eq!(history["definitions"].as_array().unwrap().len(), 2);
    assert_eq!(history["runs"].as_array().unwrap().len(), 2);
    let (status, revised) = call(
        &app,
        "POST",
        &format!(
            "/api/workflows/runs/{}/revise",
            trial["run"]["id"].as_str().unwrap()
        ),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{revised}");
    assert_eq!(revised["draft"]["baseRunId"], trial["run"]["id"]);
    assert_eq!(
        revised["draft"]["baseDefinitionId"],
        first["definition"]["id"]
    );
    assert_eq!(
        serde_json::from_str::<Value>(revised["draft"]["codeText"].as_str().unwrap()).unwrap(),
        code
    );
    let (status, branched) = call(&app,"POST","/api/workflows/definitions",json!({"code":code,
        "validatedSha256":revised["draft"]["validation"]["codeSha256"],"draftId":revised["draft"]["id"],"draftRevision":1})).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "old v1 must branch without overwriting v2: {branched}"
    );
    assert_eq!(branched["definition"]["revision"], 3);
    assert_eq!(
        branched["definition"]["logicalId"],
        first["definition"]["logicalId"]
    );
    assert_eq!(
        branched["definition"]["previousVersionId"],
        first["definition"]["id"]
    );
}

#[tokio::test]
async fn legacy_preparation_run_revises_without_copying_secrets_or_overwriting_history() {
    let state = state_fixture().await;
    let previous = json!({"id":"run-historical-prepare","type":"data","name":"ROCO historical result","status":"completed","resourceId":"ssh-example",
        "config":{"sourceDatasetId":"source@7631","executor":{"task":"lerobot-prepare"},
            "preparationRequest":{"episodeIndices":[10,11,12,13],"excludeEpisodes":[13],"seed":42},
            "preparationRuntime":{"pythonExecutable":"/opt/lerobot/bin/python"},
            "secret":"must-not-copy","preparationSnapshot":{"grants":"must-not-copy"}},
        "execution":{"workerSpec":{"grants":"must-not-copy"}},"publication":{"datasetRef":"output@7631"}});
    state
        .repository
        .insert("run", "data", "run-historical-prepare", None, &previous)
        .await
        .unwrap();
    let previous = state
        .repository
        .find("run-historical-prepare")
        .await
        .unwrap()
        .unwrap();
    let before = state.repository.list("run").await.unwrap();
    let (_, Json(response)) =
        workflows::revise(State(state.clone()), Path("run-historical-prepare".into()))
            .await
            .unwrap();
    assert!(!response.to_string().contains("must-not-copy"));
    assert_eq!(response["draft"]["baseRunId"], "run-historical-prepare");
    assert_eq!(
        response["draft"]["binding"]["runtime"]["pythonExecutable"],
        "/opt/lerobot/bin/python"
    );
    assert_eq!(response["draft"]["validation"]["valid"], true);
    assert_eq!(
        state
            .repository
            .find("run-historical-prepare")
            .await
            .unwrap()
            .unwrap(),
        previous
    );
    assert_eq!(state.repository.list("run").await.unwrap(), before);
}

#[tokio::test]
async fn preparation_completion_is_verified_but_does_not_publish_automatically() {
    let state = state_fixture().await;
    let before_items = state.repository.list("item").await.unwrap();
    let parent = json!({"id":"workflow-run-preparation","status":"running","definitionSnapshot":{"code":workflow_code::preparation_template()},"nodeRuns":{"prepare":"run-preparation"},"outputs":{}});
    let child = json!({"id":"run-preparation","type":"data","status":"completed","config":{"workflowRunId":"workflow-run-preparation","executor":{"task":"lerobot-prepare"}},"execution":{"mode":"remote","resultValidation":{"passed":true}}});
    state
        .repository
        .insert_bundle(&[
            ("workflow_run", "workflows", &parent),
            ("run", "data", &child),
        ])
        .await
        .unwrap();
    let child = state
        .repository
        .find("run-preparation")
        .await
        .unwrap()
        .unwrap();
    workflows::tick(&state, "workflow-run-preparation")
        .await
        .unwrap();
    let completed = state
        .repository
        .find("workflow-run-preparation")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(completed["status"], "completed");
    assert_eq!(
        completed["outputs"]["trainingSet"]["kind"],
        "training_dataset"
    );
    assert_eq!(
        completed["outputs"]["trainingSet"]["requiresPublication"],
        true
    );
    assert_eq!(
        completed["outputs"]["trainingSet"]["runId"],
        "run-preparation"
    );
    assert_eq!(
        state
            .repository
            .find("run-preparation")
            .await
            .unwrap()
            .unwrap(),
        child
    );
    assert_eq!(state.repository.list("item").await.unwrap(), before_items);
}
