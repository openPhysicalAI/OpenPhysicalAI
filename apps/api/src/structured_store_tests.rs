use super::*;
use sqlx::Row;

#[tokio::test]
async fn authoritative_columns_reject_duplicate_json_invalid_state_and_stale_revision() {
    let repo = MetadataRepository::connect("sqlite::memory:", false)
        .await
        .unwrap();
    let run = json!({"id":"column-run","type":"training","status":"queued","name":"Example","revision":1,"config":{"definitionId":"definition","datasetId":"dataset","hyperparameters":{"lr":0.01}},"execution":{"nextPollAt":123}});
    repo.insert("run", "training", "column-run", None, &run)
        .await
        .unwrap();
    let r=sqlx::query("SELECT status,definition_id,dataset_id,next_poll_at,details_json FROM task_runs WHERE id='column-run'").fetch_one(&repo.pool).await.unwrap();
    assert_eq!(r.get::<String, _>("status"), "queued");
    assert_eq!(r.get::<String, _>("definition_id"), "definition");
    assert_eq!(r.get::<i64, _>("next_poll_at"), 123);
    let details: Value = serde_json::from_str(r.get("details_json")).unwrap();
    for key in ["id", "status", "name", "revision", "createdAt", "updatedAt"] {
        assert!(details.get(key).is_none());
    }
    assert!(details["config"].get("definitionId").is_none());
    assert!(details["config"].get("datasetId").is_none());
    assert_eq!(details["config"]["hyperparameters"]["lr"], 0.01);
    for sql in [
        "UPDATE task_runs SET details_json=json_set(details_json,'$.status','failed')",
        "UPDATE task_runs SET status='invented'",
        "UPDATE task_runs SET revision=-1",
        "UPDATE task_runs SET revision=1.5",
        "UPDATE task_runs SET next_poll_at=1.5",
    ] {
        assert!(sqlx::query(sql).execute(&repo.pool).await.is_err(), "{sql}");
    }
    let previous = repo
        .find_in_center("column-run", "run", "training")
        .await
        .unwrap()
        .unwrap();
    let mut next = previous.clone();
    next["status"] = json!("running");
    let (a, b) = tokio::join!(
        repo.compare_and_swap_run(&previous, &next),
        repo.compare_and_swap_run(&previous, &next)
    );
    assert_eq!(i32::from(a.unwrap()) + i32::from(b.unwrap()), 1);
    let after = repo
        .find_in_center("column-run", "run", "training")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after["revision"], 2);
    assert_eq!(after["status"], "running");
}

#[tokio::test]
async fn modules_keep_local_identity_and_workflow_version_uniqueness() {
    let repo = MetadataRepository::connect("sqlite::memory:", false)
        .await
        .unwrap();
    for center in ["training", "evaluation"] {
        repo.insert(
            "item",
            center,
            "same-id",
            None,
            &json!({"id":"same-id","name":center,"status":"\u{8349}\u{7a3f}"}),
        )
        .await
        .unwrap();
    }
    assert_eq!(
        repo.find_in_center("same-id", "item", "training")
            .await
            .unwrap()
            .unwrap()["name"],
        "training"
    );
    assert_eq!(
        repo.find_in_center("same-id", "item", "evaluation")
            .await
            .unwrap()
            .unwrap()["name"],
        "evaluation"
    );
    assert!(repo.find("same-id").await.is_err());
    let version = json!({"id":"v1","name":"Code","logicalId":"workflow","revision":2,"draftId":"draft","draftRevision":3,"code":{"nodes":[]}});
    repo.insert("workflow_definition", "workflows", "v1", None, &version)
        .await
        .unwrap();
    let mut duplicate = version.clone();
    duplicate["id"] = json!("v2");
    assert!(
        repo.insert("workflow_definition", "workflows", "v2", None, &duplicate)
            .await
            .is_err()
    );
    duplicate["revision"] = json!(3);
    assert!(
        repo.insert("workflow_definition", "workflows", "v2", None, &duplicate)
            .await
            .is_err()
    );
    duplicate["draftRevision"] = json!(4);
    repo.insert("workflow_definition", "workflows", "v2", None, &duplicate)
        .await
        .unwrap();
    let r = sqlx::query("SELECT revision,version_number,details_json FROM workflows WHERE id='v2'")
        .fetch_one(&repo.pool)
        .await
        .unwrap();
    assert_eq!(r.get::<i64, _>("revision"), 1);
    assert_eq!(r.get::<i64, _>("version_number"), 3);
    let details: Value = serde_json::from_str(r.get("details_json")).unwrap();
    assert!(details.get("revision").is_none());
    assert!(details.get("logicalId").is_none());
}

#[tokio::test]
async fn migration_exports_before_images_preserves_snapshots_and_is_restart_safe() {
    let file = std::env::temp_dir().join(format!("structured-{}.db", Uuid::new_v4()));
    let url = format!("sqlite://{}?mode=rwc", file.display());
    let old = MetadataRepository::connect_business_v1(&url, false)
        .await
        .unwrap();
    let id = format!("archive-fixture-{}", Uuid::new_v4());
    let run = json!({"id":id,"type":"data","status":"completed","config":{"sourceSnapshot":{"id":"source","unknown":{"x":[1,null,2],"optional":null}}}});
    old.insert("run", "data", &id, None, &run).await.unwrap();
    old.insert("dataset_lineage","data","lineage:test",None,&json!({"id":"lineage:test","datasetRef":"test","dataset":{"big":"duplicate"},"provenance":{"operation":"copy","parentDatasetId":"parent"}})).await.unwrap();
    old.insert(
        "retired_lineage_event",
        "retired",
        "retired",
        None,
        &json!({"opaque":[1,2,3]}),
    )
    .await
    .unwrap();
    old.insert("item","asset","asset-column",None,&json!({"id":"asset-column","name":"Column fixture","version":"v1","type":"object","lifecycle":"draft","metadata":{"source":{"storageBackendId":"backend"}}})).await.unwrap();
    old.pool.close().await;
    let new = MetadataRepository::connect(&url, false).await.unwrap();
    assert_eq!(new.assets().await.unwrap().len(), 1);
    assert_eq!(
        new.asset("asset-column").await.unwrap().unwrap()["metadata"]["source"]["storageBackendId"],
        "backend"
    );
    assert_eq!(
        new.find_in_center(&id, "run", "data")
            .await
            .unwrap()
            .unwrap()["config"],
        run["config"]
    );
    assert!(
        new.find_in_center("lineage:test", "dataset_lineage", "data")
            .await
            .unwrap()
            .unwrap()
            .get("dataset")
            .is_none()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sqlite_master WHERE type='table'")
            .fetch_one(&new.pool)
            .await
            .unwrap(),
        10
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM sqlite_master WHERE name='metadata_archives'"
        )
        .fetch_one(&new.pool)
        .await
        .unwrap(),
        0
    );
    let mut archived = None;
    for f in std::fs::read_dir("var/backups/schema-v2").unwrap() {
        let f = f.unwrap();
        if f.path().extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        let rows: Vec<Value> = serde_json::from_slice(&std::fs::read(f.path()).unwrap()).unwrap();
        if rows.iter().any(|r| r["id"] == id) {
            archived = Some(rows);
            break;
        }
    }
    let archived = archived.expect("Verified before-image archive");
    let saved = archived.iter().find(|r| r["id"] == id).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(saved["payload_json"].as_str().unwrap()).unwrap(),
        run
    );
    assert!(archived.iter().any(|r| r["id"] == "retired"));
    let before: Vec<String> =
        sqlx::query_scalar("SELECT payload_json FROM entity_records ORDER BY id")
            .fetch_all(&new.pool)
            .await
            .unwrap();
    new.pool.close().await;
    let reopened = MetadataRepository::connect(&url, false).await.unwrap();
    let after: Vec<String> =
        sqlx::query_scalar("SELECT payload_json FROM entity_records ORDER BY id")
            .fetch_all(&reopened.pool)
            .await
            .unwrap();
    assert_eq!(before, after);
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
async fn invalid_legacy_state_rolls_back_all_online_schema_changes() {
    let old = MetadataRepository::connect_business_v1("sqlite::memory:", false)
        .await
        .unwrap();
    old.insert(
        "run",
        "data",
        "bad",
        None,
        &json!({"id":"bad","status":"invented"}),
    )
    .await
    .unwrap();
    assert!(old.migrate_structured_schema().await.is_err());
    assert!(!old.has_structured_schema().await.unwrap());
    assert_eq!(
        old.find_in_center("bad", "run", "data")
            .await
            .unwrap()
            .unwrap()["status"],
        "invented"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sqlite_master WHERE type='table'")
            .fetch_one(&old.pool)
            .await
            .unwrap(),
        12
    );
}
