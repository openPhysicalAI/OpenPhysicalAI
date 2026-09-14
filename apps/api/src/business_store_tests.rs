use super::*;
use axum::{body::Body, http::Request};
use sqlx::Row;
use tower::ServiceExt;

async fn records(
    repo: &MetadataRepository,
    table: &str,
) -> Vec<(
    String,
    String,
    String,
    Option<String>,
    String,
    String,
    String,
)> {
    sqlx::query(&format!("SELECT * FROM {table} ORDER BY id"))
        .fetch_all(&repo.pool)
        .await
        .unwrap()
        .into_iter()
        .map(|r| {
            (
                r.get("id"),
                r.get("kind"),
                r.get("center_id"),
                r.get("external_key"),
                r.get("payload_json"),
                r.get("created_at"),
                r.get("updated_at"),
            )
        })
        .collect()
}

#[tokio::test]
async fn split_preserves_records_and_retires_nonempty_tables_atomically_across_restart() {
    let file = std::env::temp_dir().join(format!("business-split-{}.db", Uuid::new_v4()));
    let url = format!("sqlite://{}?mode=rwc", file.display());
    let old = MetadataRepository::connect_legacy(&url, true)
        .await
        .unwrap();
    let run = json!({"id":"historical-run","status":"completed","config":{"definitionSnapshot":{"userField":"preserve"}}});
    old.insert("run", "training", "historical-run", None, &run)
        .await
        .unwrap();
    old.insert(
        "workflow_draft",
        "workflows",
        "draft",
        None,
        &json!({"id":"draft","codeText":"invalid draft is allowed","revision":3}),
    )
    .await
    .unwrap();
    old.insert(
        "upload_intent",
        "files",
        "intent",
        None,
        &json!({"id":"intent","expiresAt":1}),
    )
    .await
    .unwrap();
    old.save_setting("setting-lineage", &json!({"enabled":false}))
        .await
        .unwrap();
    sqlx::query("CREATE TABLE lineage_events(id TEXT PRIMARY KEY,run_id TEXT,sequence BIGINT,event_json TEXT,created_at TEXT)").execute(&old.pool).await.unwrap();
    sqlx::query("INSERT INTO lineage_events VALUES('event','historical-run',2,'{\"eventType\":\"COMPLETE\"}','before')").execute(&old.pool).await.unwrap();
    sqlx::query("CREATE TABLE file_objects(id TEXT PRIMARY KEY,bucket TEXT,object_key TEXT,size_bytes BIGINT,metadata_json TEXT,created_at TEXT)").execute(&old.pool).await.unwrap();
    sqlx::query(
        "INSERT INTO file_objects VALUES('file','bucket','key',12,'{\"custom\":true}','before')",
    )
    .execute(&old.pool)
    .await
    .unwrap();
    let before = records(&old, "entities").await;
    old.pool.close().await;
    let new = MetadataRepository::connect_business_v1(&url, false)
        .await
        .unwrap();
    let after = records(&new, "entity_records").await;
    for mut expected in before {
        if expected.0 == "setting-lineage" {
            expected.1 = "retired_lineage_setting".into();
        }
        if expected.1 == "upload_intent" {
            expected.1 = "retired_upload_intent".into();
        }
        assert!(
            after.contains(&expected),
            "changed historical record {}",
            expected.0
        );
    }
    assert_eq!(new.find("historical-run").await.unwrap().unwrap(), run);
    let archived = new
        .find_in_center("file_objects:file", "retired_file_object", "retired")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        archived,
        json!({"id":"file","bucket":"bucket","object_key":"key","size_bytes":12,"metadata_json":"{\"custom\":true}","created_at":"before"})
    );
    let event = new
        .find_in_center("lineage_events:event", "retired_lineage_event", "retired")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event["event_json"], "{\"eventType\":\"COMPLETE\"}");
    assert_eq!(event["sequence"], 2);
    let retired:i64=sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('file_objects','lineage_events','entities_before_business_split')").fetch_one(&new.pool).await.unwrap();
    assert_eq!(retired, 0);
    new.pool.close().await;
    let reopened = MetadataRepository::connect_business_v1(&url, false)
        .await
        .unwrap();
    assert_eq!(records(&reopened, "entity_records").await, after);
    assert_eq!(
        sqlx::query_scalar::<_, String>("PRAGMA integrity_check")
            .fetch_one(&reopened.pool)
            .await
            .unwrap(),
        "ok"
    );
    reopened.pool.close().await;
    std::fs::remove_file(file).unwrap();
}

#[tokio::test]
async fn unknown_legacy_scope_rolls_back_every_schema_change() {
    let old = MetadataRepository::connect_legacy("sqlite::memory:", false)
        .await
        .unwrap();
    old.insert(
        "unmapped",
        "unknown",
        "unknown",
        None,
        &json!({"id":"unknown"}),
    )
    .await
    .unwrap();
    let before = records(&old, "entities").await;
    assert!(old.migrate_business_schema().await.is_err());
    assert_eq!(records(&old, "entities").await, before);
    assert!(!old.has_business_schema().await.unwrap());
    let new_tables:i64=sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('resources','task_runs','metadata_archives')").fetch_one(&old.pool).await.unwrap();
    assert_eq!(new_tables, 0);
}

#[tokio::test]
async fn business_tables_enforce_scopes_and_crud_routes_to_single_owner() {
    let repo = MetadataRepository::connect("sqlite::memory:", false)
        .await
        .unwrap();
    for (kind, center, table) in [
        ("item", "resource", "compute_resources"),
        ("run", "training", "task_runs"),
        ("workflow_run", "workflows", "task_runs"),
        ("workflow_draft", "workflows", "workflows"),
        ("dataset_report", "data", "dataset_records"),
        ("policy", "training", "policy_versions"),
        ("metadata_backend", "settings", "entities"),
    ] {
        let id = format!("{kind}-{center}");
        repo.insert(
            kind,
            center,
            &id,
            None,
            &json!({"id":id,"name":"before","type":center}),
        )
        .await
        .unwrap();
        let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table} WHERE id=?"))
            .bind(&id)
            .fetch_one(&repo.pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
        let mut row = repo
            .find_in_center(&id, kind, center)
            .await
            .unwrap()
            .unwrap();
        row["name"] = json!("after");
        repo.update(&id, &row).await.unwrap();
        assert_eq!(
            repo.find_in_center(&id, kind, center)
                .await
                .unwrap()
                .unwrap()["name"],
            "after"
        );
        assert!(repo.delete_in_center(&id, kind, center).await.unwrap());
    }
    assert!(
        sqlx::query("INSERT INTO entities VALUES('bad','run','data',NULL,'{}','now','now')")
            .execute(&repo.pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query(
            "INSERT INTO task_runs VALUES('bad','setting','settings',NULL,'{}','now','now')"
        )
        .execute(&repo.pool)
        .await
        .is_err()
    );
    assert!(
        sqlx::query("INSERT INTO resources VALUES('bad','item','resource',NULL,'[]','now','now')")
            .execute(&repo.pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query(
            "INSERT INTO entity_records VALUES('bad','setting','settings',NULL,'{}','now','now')"
        )
        .execute(&repo.pool)
        .await
        .is_err()
    );
}

#[tokio::test]
async fn retired_endpoints_are_absent_and_new_runs_do_not_collect_export_events() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    for (method, path) in [
        ("POST", "/api/files/upload-intents"),
        ("POST", "/api/files/complete"),
        ("GET", "/api/files/id/download-intent"),
        ("GET", "/api/settings/lineage"),
        ("PUT", "/api/settings/lineage"),
        ("GET", "/api/lineage/events"),
        ("POST", "/api/lineage/events/id/retry"),
        ("POST", "/api/lineage/dispatch"),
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
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let repo = MetadataRepository::connect("sqlite::memory:", false)
        .await
        .unwrap();
    let run = json!({"id":"run","type":"data","status":"queued","config":{"executor":{"task":"dataset-inspect"}}});
    repo.insert("run", "data", "run", None, &run).await.unwrap();
    let mut next = run.clone();
    next["status"] = json!("running");
    assert!(repo.compare_and_swap_run(&run, &next).await.unwrap());
    assert!(!repo.compare_and_swap_run(&run, &next).await.unwrap());
    assert!(repo.list("retired_lineage_event").await.unwrap().is_empty());
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE type='table'")
        .fetch_one(&repo.pool)
        .await
        .unwrap();
    assert_eq!(count, 10);
}
