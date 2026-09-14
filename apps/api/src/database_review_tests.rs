use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use sqlx::Row;
use tower::ServiceExt;
async fn call(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let r = app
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
    let status = r.status();
    let b = r.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&b).unwrap())
}
async fn backend(app: &Router, name: &str, endpoint: &str, bucket: &str) -> Value {
    let (status,v)=call(app,"POST","/api/settings/storage-backends",json!({"name":name,"provider":"s3-compatible","endpoint":endpoint,"bucket":bucket,"region":"us-east-1","credentialRef":"env://OBJECT_STORAGE","setDefault":true})).await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    v["backend"].clone()
}
#[tokio::test]
async fn failed_default_creation_rolls_back_previous_default() {
    let repo = MetadataRepository::connect("sqlite::memory:", false)
        .await
        .unwrap();
    let a = json!({"id":"a","name":"A","isDefault":true,"createdAt":"now","updatedAt":"now"});
    repo.activate_storage(&a, Some("unique-key")).await.unwrap();
    let mut b = a.clone();
    b["id"] = json!("b");
    assert!(repo.activate_storage(&b, Some("unique-key")).await.is_err());
    let rows = repo.list("storage_backend").await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["isDefault"], true);
}
#[tokio::test]
async fn normalization_migration_is_lossless_archived_and_idempotent() {
    let repo = MetadataRepository::connect_legacy("sqlite::memory:", false)
        .await
        .unwrap();
    sqlx::query("DELETE FROM entities WHERE id='schema-entity-model-v1'")
        .execute(&repo.pool)
        .await
        .unwrap();
    let original = json!({"id":"legacy","name":"T","algorithm":"PPO","profile":{"summary":"duplicate"},"assetType":"robot","metrics":["unrelated"],"hyperparameters":"lr=1"});
    sqlx::query(
        "INSERT INTO entities VALUES ('legacy','item','training',NULL,?,'before','before')",
    )
    .bind(original.to_string())
    .execute(&repo.pool)
    .await
    .unwrap();
    let run = json!({"id":"run-old","type":"training","status":"completed","config":{"definitionSnapshot":original}});
    repo.insert("run", "training", "run-old", None, &run)
        .await
        .unwrap();
    repo.migrate_entity_model().await.unwrap();
    repo.migrate_entity_model().await.unwrap();
    let raw: String = sqlx::query_scalar("SELECT payload_json FROM entities WHERE id='legacy'")
        .fetch_one(&repo.pool)
        .await
        .unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    assert!(v.get("profile").is_none());
    assert!(v.get("assetType").is_none());
    assert!(v.get("metrics").is_none());
    assert_eq!(v["algorithm"], "PPO");
    assert_eq!(
        repo.find("entity-v1-archive:legacy")
            .await
            .unwrap()
            .unwrap(),
        original
    );
    assert_eq!(repo.find("run-old").await.unwrap().unwrap(), run);
    let projected = repo.find("legacy").await.unwrap().unwrap();
    assert_eq!(projected["profile"]["method"]["algorithm"], "PPO");
    let mut changed = projected.clone();
    changed["name"] = json!("new");
    repo.update("legacy", &changed).await.unwrap();
    assert!(repo.update("legacy", &projected).await.is_err());
}
#[tokio::test]
async fn retired_discovery_routes_are_unavailable() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    for (method, path) in [
        ("GET", "/api/storage-sources"),
        ("POST", "/api/storage-sources"),
        ("POST", "/api/storage-sources/old/scan"),
        ("POST", "/api/storage-sources/old/adopt"),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}
#[tokio::test]
async fn scheduler_queries_only_due_active_runs() {
    let repo = MetadataRepository::connect("sqlite::memory:", false)
        .await
        .unwrap();
    for (id, status, at) in [
        ("done", "completed", 0),
        ("due", "running", 0),
        ("later", "running", i64::MAX),
    ] {
        repo.insert(
            "run",
            "data",
            id,
            None,
            &json!({"id":id,"type":"data","status":status,"execution":{"nextPollAt":at}}),
        )
        .await
        .unwrap();
    }
    let due = repo.pollable_runs(false).await.unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0]["id"], "due");
}

#[tokio::test]
async fn default_backend_is_unique_and_existing_activation_clears_old_first() {
    let repo = MetadataRepository::connect("sqlite::memory:", false)
        .await
        .unwrap();
    let a = json!({"id":"a","isDefault":false,"createdAt":"now","updatedAt":"now"});
    let b = json!({"id":"b","isDefault":true,"createdAt":"now","updatedAt":"now"});
    repo.insert("storage_backend", "settings", "a", None, &a)
        .await
        .unwrap();
    repo.activate_storage(&b, Some("b-key")).await.unwrap();
    repo.activate_storage(&a, None).await.unwrap();
    let rows = repo.list("storage_backend").await.unwrap();
    assert_eq!(rows.iter().filter(|r| r["isDefault"] == true).count(), 1);
    assert_eq!(repo.find("a").await.unwrap().unwrap()["isDefault"], true);
    let c = json!({"id":"c","isDefault":true});
    assert!(
        repo.insert("storage_backend", "settings", "c", None, &c)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn version_constraints_reject_invalid_direct_writes() {
    let repo = MetadataRepository::connect("sqlite::memory:", true)
        .await
        .unwrap();
    let asset = repo
        .list_center("item", "asset")
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(
        sqlx::query("UPDATE asset_versions SET revision=0 WHERE id=?")
            .bind(asset["id"].as_str())
            .execute(&repo.pool)
            .await
            .is_err()
    );
    let data = repo
        .list_center("item", "data")
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(
        sqlx::query("UPDATE dataset_versions SET lifecycle='invalid' WHERE id=?")
            .bind(data["id"].as_str())
            .execute(&repo.pool)
            .await
            .is_err()
    );
}
