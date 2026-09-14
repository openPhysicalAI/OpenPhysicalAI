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

fn fixture(id: &str, task: &str) -> Value {
    json!({"id":id,"type":"data","status":"queued","config":{"executor":{"task":task},"sourceDatasetId":"source-v1@7631",
        "sourceSnapshot":{"id":"source-v1","version":"v1","sourceUri":"s3://private-bucket/secret?token=never-export"}},
        "execution":{"mode":"ready","logs":"never-export","resourceSnapshot":{"password":"never-export"},"spec":{"operator":{"version":"1"},"bundleDigest":"abc"}}})
}

async fn state(database: &str) -> Arc<AppState> {
    let config = AppConfig::for_test();
    Arc::new(AppState {
        metadata_write_gate: Default::default(),
        run_locks: Default::default(),
        repository: MetadataRepository::connect(database, false).await.unwrap(),
        object_storage: config.object_storage,
        credential_dir: config.credential_dir,
        database_kind: "sqlite".into(),
        database_location: "test".into(),
        database_source: "test".into(),
        startup_database_configuration: None,
    })
}

#[tokio::test]
async fn simulation_publication_is_visible_as_historical_output_evidence() {
    let state = state("sqlite::memory:").await;
    let dataset =
        json!({"id":"capture","version":"v1","name":"capture","sourceUri":"s3://test/output/"});
    let reference = dataset_model::reference(&dataset);
    let run = json!({"id":"run-capture-graph","name":"capture run","status":"completed","type":"simulation","config":{"executor":{"task":"indoor-driving-capture"},"outputDatasetId":reference},"execution":{"resultValidation":{"passed":true}},"publication":{"datasetRef":reference,"sha256Verified":true,"verifiedAt":"2026-10-16T00:00:00Z"}});
    state
        .repository
        .insert_bundle(&[("item", "data", &dataset), ("run", "simulation", &run)])
        .await
        .unwrap();
    let graph = lineage::graph(&state, &reference, &Default::default())
        .await
        .unwrap();
    assert_eq!(graph["runs"][0]["outputPublished"], true);
    assert_eq!(graph["runs"][0]["role"], "verified_publication");
    assert_eq!(graph["edges"], json!([])); // The scene is a source, not a fabricated parent dataset.
    let mut unverified = run.clone();
    unverified["publication"]["sha256Verified"] = json!(false);
    state
        .repository
        .update("run-capture-graph", &unverified)
        .await
        .unwrap();
    let graph = lineage::graph(&state, &reference, &Default::default())
        .await
        .unwrap();
    assert_eq!(graph["runs"][0]["outputPublished"], false);
}

#[tokio::test]
async fn preparation_graph_requires_authoritative_publication_for_verified_edges() {
    let state = state("sqlite::memory:").await;
    let source =
        json!({"id":"source-prep","version":"v1","name":"ROCO","sourceUri":"s3://test/source/"});
    let source_ref = dataset_model::reference(&source);
    let child = json!({"id":"prepared","version":"v1","name":"Training set","sourceUri":"s3://test/prepared/",
        "provenance":{"parentDatasetId":source_ref,"operation":"lerobot_training_preparation","pipelineRunId":"run-prepared","verified":true}});
    let child_ref = dataset_model::reference(&child);
    state
        .repository
        .insert_bundle(&[("item", "data", &source), ("item", "data", &child)])
        .await
        .unwrap();
    let only_verified = lineage::GraphQuery {
        include_planned: Some(false),
        ..Default::default()
    };
    assert_eq!(
        lineage::graph(&state, &child_ref, &only_verified)
            .await
            .unwrap()["edges"],
        json!([])
    );
    let run = json!({"id":"run-prepared","type":"data","status":"completed","config":{"executor":{"task":"lerobot-prepare"},
        "sourceDatasetId":source_ref,"sourceSnapshot":source,"outputDatasetId":child_ref},"execution":{"resultValidation":{"passed":true}},
        "publication":{"datasetRef":child_ref,"sha256Verified":true,"officialLoaderVerified":true}});
    state
        .repository
        .insert("run", "data", "run-prepared", None, &run)
        .await
        .unwrap();
    let graph = lineage::graph(&state, &child_ref, &only_verified)
        .await
        .unwrap();
    assert_eq!(graph["edges"][0]["kind"], "verified_publication");
    assert_eq!(graph["runs"][0]["sourceVersionId"], source_ref);
    let mut changed = run.clone();
    changed["config"]["sourceDatasetId"] = json!("another@7631");
    state
        .repository
        .update("run-prepared", &changed)
        .await
        .unwrap();
    assert_eq!(
        lineage::graph(&state, &child_ref, &only_verified)
            .await
            .unwrap()["edges"],
        json!([])
    );
    changed = run;
    changed["publication"]["officialLoaderVerified"] = json!(false);
    state
        .repository
        .update("run-prepared", &changed)
        .await
        .unwrap();
    assert_eq!(
        lineage::graph(&state, &child_ref, &only_verified)
            .await
            .unwrap()["edges"],
        json!([])
    );
}

#[tokio::test]
async fn deletion_keeps_tombstone_and_declared_graph_never_claims_transformation() {
    let state = state("sqlite::memory:").await;
    let parent = json!({"id":"source-v1","name":"\u{6e90}","version":"v1","sourceUri":"s3://private/secret"});
    let child = json!({"id":"output-v1","name":"\u{6d3e}\u{751f}\u{8ba1}\u{5212}","version":"v1","availability":"reserved","provenance":{"parentDatasetId":"source-v1","operation":"pipeline_transform","pipelineRunId":"run-old"}});
    state
        .repository
        .insert_bundle(&[("item", "data", &parent), ("item", "data", &child)])
        .await
        .unwrap();
    let graph = lineage::graph(&state, "output-v1", &Default::default())
        .await
        .unwrap();
    assert_eq!(graph["edges"][0]["kind"], "planned");
    assert_eq!(graph["nodes"].as_array().unwrap().len(), 2);
    let hidden = lineage::graph(
        &state,
        "output-v1",
        &lineage::GraphQuery {
            include_planned: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(hidden["edges"], json!([]));
    assert!(
        state
            .repository
            .delete_in_center("source-v1", "item", "data")
            .await
            .unwrap()
    );
    assert!(
        state
            .repository
            .find_in_center("source-v1", "item", "data")
            .await
            .unwrap()
            .is_none()
    );
    let graph = lineage::graph(&state, "output-v1", &Default::default())
        .await
        .unwrap();
    let node = graph["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "source-v1@7631")
        .unwrap();
    assert_eq!(node["deleted"], true);
    assert!(!node.to_string().contains("private"));
    assert!(
        !state
            .repository
            .delete_in_center("source-v1", "item", "data")
            .await
            .unwrap()
    );
    assert!(
        lineage::graph(&state, "source-v1", &Default::default())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn http_local_lineage_and_assistant_read_path() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (status, graph) = call(&app, "GET", "/api/datasets/ds-warehouse/lineage", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{graph}");
    assert_eq!(graph["source"], "platform_sql");
    assert_eq!(
        call(
            &app,
            "GET",
            "/api/datasets/ds-warehouse/lineage?depth=999",
            json!({})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&app, "GET", "/api/datasets/missing/lineage", json!({}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (status, answer) = call(
        &app,
        "POST",
        "/api/assistants/data/chat",
        json!({"message":"\u{67e5}\u{770b} #ds-warehouse \u{7684}\u{8840}\u{7f18}\u{548c}\u{5220}\u{9664}\u{5f71}\u{54cd}"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["answer"]["verificationStatus"],
        "platform_lineage_query"
    );
    assert_eq!(
        answer["answer"]["lineage"]["datasetId"],
        "ds-warehouse@763132"
    );
    assert!(answer["answer"]["pipelineDraft"].is_null());
}

#[tokio::test]
async fn graph_is_cycle_safe_and_bounded_with_paged_run_evidence() {
    let state = state("sqlite::memory:").await;
    let parent = json!({"id":"source-v1","name":"\u{6e90}","version":"v1"});
    state
        .repository
        .insert("item", "data", "source-v1", None, &parent)
        .await
        .unwrap();
    for i in 0..105 {
        let id = format!("child-{i}");
        let child = json!({"id":id,"name":id,"version":"v1","provenance":{"parentDatasetId":"source-v1","operation":"pipeline_transform"}});
        state
            .repository
            .insert("item", "data", &id, None, &child)
            .await
            .unwrap();
    }
    for i in 0..31 {
        let run = fixture(&format!("run-{i}"), "runtime-check");
        state
            .repository
            .insert("run", "data", run["id"].as_str().unwrap(), None, &run)
            .await
            .unwrap();
    }
    let graph = lineage::graph(&state, "source-v1", &Default::default())
        .await
        .unwrap();
    assert!(graph["nodes"].as_array().unwrap().len() <= 100);
    assert_eq!(graph["truncated"], true);
    assert_eq!(graph["runs"].as_array().unwrap().len(), 30);
    assert_eq!(graph["nextRunOffset"], 30);
}

#[tokio::test]
async fn legacy_migration_respects_tombstone_after_restart() {
    let file = std::env::temp_dir().join(format!("lineage-tombstone-{}.db", Uuid::new_v4()));
    let database = format!("sqlite://{}?mode=rwc", file.display());
    let first = MetadataRepository::connect_legacy(&database, false)
        .await
        .unwrap();
    let dataset = json!({"id":"legacy-dataset","name":"\u{5386}\u{53f2}\u{6e90}","version":"v1"});
    first
        .insert("item", "data", "legacy-dataset", None, &dataset)
        .await
        .unwrap();
    // Simulate the old copy retained by a previous schema migration.
    sqlx::query("INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ('legacy-dataset','item','data',?,'old','old')").bind(dataset.to_string()).execute(&first.pool).await.unwrap();
    first
        .delete_in_center("legacy-dataset", "item", "data")
        .await
        .unwrap();
    first.pool.close().await;
    drop(first);
    let reopened = state(&database).await;
    assert!(
        reopened
            .repository
            .find_in_center("legacy-dataset", "item", "data")
            .await
            .unwrap()
            .is_none()
    );
    let Json(impact) = lineage::get_impact(State(reopened.clone()), Path("legacy-dataset".into()))
        .await
        .unwrap();
    assert_eq!(impact["deleted"], true);
    assert_eq!(impact["canDelete"], false);
    assert!(
        lineage::graph(&reopened, "legacy-dataset", &Default::default())
            .await
            .is_ok()
    );
    reopened.repository.pool.close().await;
    let _ = std::fs::remove_file(file);
}
