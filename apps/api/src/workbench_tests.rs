use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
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

async fn dataset(app: &Router, name: &str) -> Value {
    let (status, result) = call(
        app,
        "POST",
        "/api/centers/data/items",
        json!({"name":name,"version":"v1","sourceUri":"s3://fixture/sample/"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{result}");
    result["item"].clone()
}

fn reference(dataset: &Value) -> Value {
    json!({"kind":"dataset","id":dataset["id"],"version":dataset["version"],"name":"\u{5ba2}\u{6237}\u{7aef}\u{540d}\u{79f0}\u{4e0d}\u{53ef}\u{4fe1}"})
}

#[tokio::test]
async fn legacy_recipe_reuse_creates_drafts_without_rewriting_history() {
    let config = AppConfig::for_test();
    let state = Arc::new(AppState {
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
    });
    let recipe = json!({"id":"pipeline-existing","name":"\u{5df2}\u{6709}\u{5b9a}\u{4e49}","template":"quality-filter","templateName":"\u{65e7}\u{7248}\u{672c}\u{6b65}\u{9aa4}","steps":["\u{4fdd}\u{7559}\u{5386}\u{53f2}\u{6b65}\u{9aa4}"],"rules":"\u{539f}\u{89c4}\u{5219}","sourceDatasetId":"ds-warehouse","sourceDatasetName":"\u{6837}\u{4f8b}","outputDatasetName":"\u{5386}\u{53f2}\u{8f93}\u{51fa}","status":"cancelled"});
    state
        .repository
        .insert("data_pipeline", "data", "pipeline-existing", None, &recipe)
        .await
        .unwrap();
    let recipe = state
        .repository
        .find("pipeline-existing")
        .await
        .unwrap()
        .unwrap();
    let (_, Json(first)) = data_pipelines::reuse(
        State(state.clone()),
        Path("pipeline-existing".into()),
        Json(json!({"outputName":"\u{72ec}\u{7acb}\u{8f93}\u{51fa}"})),
    )
    .await
    .unwrap();
    assert!(first["draft"]["id"].is_string());
    assert_eq!(first["draft"]["validation"]["valid"], false);
    assert!(
        first["draft"]["codeText"]
            .as_str()
            .unwrap()
            .contains("\u{4fdd}\u{7559}\u{5386}\u{53f2}\u{6b65}\u{9aa4}")
    );
    assert_eq!(
        state
            .repository
            .find("pipeline-existing")
            .await
            .unwrap()
            .unwrap(),
        recipe
    );
    let (_, Json(second)) = data_pipelines::reuse(
        State(state.clone()),
        Path("pipeline-existing".into()),
        Json(json!({"outputName":"\u{53e6}\u{4e00}\u{4e2a}\u{8f93}\u{51fa}"})),
    )
    .await
    .unwrap();
    assert_ne!(first["draft"]["id"], second["draft"]["id"]);
    assert_eq!(
        state
            .repository
            .find("pipeline-existing")
            .await
            .unwrap()
            .unwrap(),
        recipe
    );
}

#[tokio::test]
async fn malformed_context_and_oversized_messages_are_rejected() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    for body in [
        json!([]),
        json!({"message":"\u{5e2e}\u{52a9}","context":"invalid"}),
        json!({"message":"\u{5e2e}\u{52a9}","context":{"references":false}}),
    ] {
        assert_eq!(
            call(&app, "POST", "/api/assistants/data/chat", body)
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
    }
    let (_, s) = call(&app, "POST", "/api/assistants/data/sessions", json!({})).await;
    let path = format!(
        "/api/assistants/data/sessions/{}/messages",
        s["session"]["id"].as_str().unwrap()
    );
    assert_eq!(
        call(
            &app,
            "POST",
            &path,
            json!({"requestId":"large","expectedRevision":0,"message":"x".repeat(8001)})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn explicit_reference_wins_over_ambiguous_name_and_validates_version() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let first = dataset(&app, "\u{540c}\u{540d}\u{6837}\u{672c}").await;
    let (status, result) = call(
        &app,
        "POST",
        &format!(
            "/api/centers/data/items/{}/versions",
            first["id"].as_str().unwrap()
        ),
        json!({"version":"v2"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let second = result["item"].clone();
    let request = json!({"message":"\u{9884}\u{89c8} #\u{540c}\u{540d}\u{6837}\u{672c}", "context":{"references":[reference(&second)]}});
    let (status, result) = call(&app, "POST", "/api/assistants/data/chat", request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(
        result["answer"]["operationDraft"]["payload"]["datasetId"],
        dataset_model::reference(&second)
    );
    assert_eq!(
        result["answer"]["references"][0]["name"],
        "\u{540c}\u{540d}\u{6837}\u{672c}"
    );
    let mut wrong = request.clone();
    wrong["context"]["references"][0]["version"] = json!("v99");
    assert_eq!(
        call(&app, "POST", "/api/assistants/data/chat", wrong)
            .await
            .0,
        StatusCode::CONFLICT
    );
    let mut many = request;
    many["context"]["references"] = json!([reference(&first), reference(&second)]);
    assert_eq!(
        call(&app, "POST", "/api/assistants/data/chat", many)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn sessions_restore_context_are_idempotent_and_do_not_block_deletion() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let data = dataset(&app, "\u{4f1a}\u{8bdd}\u{6837}\u{672c}").await;
    let (_, result) = call(&app, "POST", "/api/assistants/data/sessions", json!({})).await;
    let path = format!(
        "/api/assistants/data/sessions/{}",
        result["session"]["id"].as_str().unwrap()
    );
    let message_path = format!("{path}/messages");
    let request = json!({"requestId":"turn-1","expectedRevision":0,"message":"\u{9884}\u{89c8}\u{6570}\u{636e}\u{96c6}","context":{"references":[reference(&data)]}});
    let (status, first) = call(&app, "POST", &message_path, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let (_, duplicate) = call(&app, "POST", &message_path, request.clone()).await;
    assert_eq!(duplicate["replayed"], true);
    assert_eq!(duplicate["session"]["turns"].as_array().unwrap().len(), 1);
    assert_eq!(duplicate["answer"], first["answer"]);
    let mut stale = request;
    stale["requestId"] = json!("turn-2");
    assert_eq!(
        call(&app, "POST", &message_path, stale.clone()).await.0,
        StatusCode::CONFLICT
    );
    stale["expectedRevision"] = json!(1);
    stale.as_object_mut().unwrap().remove("context");
    let (status, second) = call(&app, "POST", &message_path, stale).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(
        second["answer"]["operationDraft"]["payload"]["datasetId"],
        dataset_model::reference(&data)
    );
    assert_eq!(
        call(&app, "GET", &path, json!({})).await.1["session"],
        second["session"]
    );
    let (_, listing) = call(&app, "GET", "/api/assistants/data/sessions", json!({})).await;
    assert_eq!(listing["sessions"][0]["revision"], 2);
    assert!(listing["sessions"][0].get("turns").is_none());
    let cross = path.replace("/data/", "/asset/");
    assert_eq!(
        call(&app, "GET", &cross, json!({})).await.0,
        StatusCode::NOT_FOUND
    );
    let delete = format!("/api/centers/data/items/{}", data["id"].as_str().unwrap());
    assert_eq!(
        call(&app, "DELETE", &delete, json!({})).await.0,
        StatusCode::OK
    );
    let (status, _) = call(
        &app,
        "POST",
        &message_path,
        json!({"requestId":"turn-3","expectedRevision":2,"message":"\u{7ee7}\u{7eed}\u{9884}\u{89c8}"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        call(&app, "GET", &path, json!({})).await.1["session"]["revision"],
        2
    );
}

#[tokio::test]
async fn concurrent_session_messages_do_not_overwrite_history() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (_, s) = call(&app, "POST", "/api/assistants/asset/sessions", json!({})).await;
    let path = format!(
        "/api/assistants/asset/sessions/{}/messages",
        s["session"]["id"].as_str().unwrap()
    );
    let (a, b) = tokio::join!(
        call(
            &app,
            "POST",
            &path,
            json!({"requestId":"a","expectedRevision":0,"message":"\u{5e2e}\u{52a9}"})
        ),
        call(
            &app,
            "POST",
            &path,
            json!({"requestId":"b","expectedRevision":0,"message":"\u{4ecb}\u{7ecd}"})
        )
    );
    assert!(
        (a.0 == StatusCode::OK && b.0 == StatusCode::CONFLICT)
            || (b.0 == StatusCode::OK && a.0 == StatusCode::CONFLICT)
    );
}

#[tokio::test]
async fn direct_run_blocks_deletion_then_terminal_history_allows_it_and_retry_fails() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let data = dataset(&app, "\u{76f4}\u{63a5}\u{8fd0}\u{884c}\u{6837}\u{672c}").await;
    let item = format!("/api/centers/data/items/{}", data["id"].as_str().unwrap());
    let (status, run) = call(
        &app,
        "POST",
        "/api/runs",
        json!({"type":"data","name":"\u{8bfb}\u{53d6}\u{6837}\u{672c}","config":{"sourceDatasetId":data["id"]}}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{run}");
    let (_, check) = call(&app, "GET", &format!("{item}/deletion-check"), json!({})).await;
    assert_eq!(check["allowed"], false);
    assert_eq!(check["blockingReferences"][0]["kind"], "run");
    assert_eq!(
        call(&app, "DELETE", &item, json!({})).await.0,
        StatusCode::CONFLICT
    );
    let action = format!("/api/runs/{}/actions", run["run"]["id"].as_str().unwrap());
    assert_eq!(
        call(&app, "POST", &format!("{action}/cancel"), json!({}))
            .await
            .0,
        StatusCode::OK
    );
    let (_, deleted) = call(&app, "DELETE", &item, json!({})).await;
    assert_eq!(deleted["historicalRunsRetained"], 1);
    assert_eq!(deleted["objectStorageDeleted"], false);
    assert_eq!(
        call(&app, "POST", &format!("{action}/retry"), json!({}))
            .await
            .0,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn legacy_pipeline_create_uses_workflow_drafts_without_runs_or_outputs() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let data = dataset(&app, "Draft input").await;
    let before = call(&app, "GET", "/api/runs", json!({})).await.1;
    let (status,result)=call(&app,"POST","/api/data-pipelines",json!({"sourceDatasetId":data["id"],"pipelineName":"Legacy request","outputName":"output","template":"quality-filter","rules":"keep authored rules"})).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(result["legacyAdapter"], true);
    assert_eq!(
        result["draft"]["binding"]["sourceDatasetId"],
        dataset_model::reference(&data)
    );
    assert!(
        result["draft"]["codeText"]
            .as_str()
            .unwrap()
            .contains("keep authored rules")
    );
    assert!(result.get("run").is_none());
    assert!(result.get("plannedOutput").is_none());
    assert_eq!(before, call(&app, "GET", "/api/runs", json!({})).await.1);
    assert_eq!(
        call(
            &app,
            "DELETE",
            &format!("/api/centers/data/items/{}", data["id"].as_str().unwrap()),
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn deletion_racing_new_run_cannot_leave_a_live_dangling_input() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let data = dataset(&app, "\u{5e76}\u{53d1}\u{6837}\u{672c}").await;
    let path = format!("/api/centers/data/items/{}", data["id"].as_str().unwrap());
    let (deleted, created) = tokio::join!(
        call(&app, "DELETE", &path, json!({})),
        call(
            &app,
            "POST",
            "/api/runs",
            json!({"type":"data","config":{"datasetId":data["id"]}})
        )
    );
    assert!(
        (deleted.0 == StatusCode::OK && created.0 == StatusCode::CONFLICT)
            || (deleted.0 == StatusCode::CONFLICT && created.0 == StatusCode::CREATED),
        "{deleted:?} {created:?}"
    );
}
