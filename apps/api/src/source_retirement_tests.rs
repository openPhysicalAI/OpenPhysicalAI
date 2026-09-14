use super::*;

async fn fixture(scope_id: &str) -> (MetadataRepository, Value) {
    let mut repo = MetadataRepository::connect_business_v1("sqlite::memory:", false)
        .await
        .unwrap();
    let entry = json!({"id":"retirement-catalog","name":"Official fixture","version":"official-v1","uri":"gs://fixture/data","format":"RLDS","license":"CC BY 4.0","docsUrl":"https://example.com/docs","profile":{"readerSpec":{"readers":[{"type":"rlds","options":{"dataset":"fixture"}}]}},"createdAt":"2026-11-01T00:00:00Z"});
    repo.insert(
        "open_dataset_catalog",
        "data",
        "retirement-catalog",
        Some("catalog-fixture"),
        &entry,
    )
    .await
    .unwrap();
    repo.insert("storage_source","data",scope_id,None,&json!({"id":scope_id,"name":"Scope only","storageBackendId":"backend","prefix":"datasets/","candidates":[{"name":"Unverified candidate","uri":"s3://fixture/unverified"}]})).await.unwrap();
    repo.migrate_structured_schema().await.unwrap();
    repo.structured = true;
    (repo, entry)
}

#[tokio::test]
async fn source_retirement_preserves_catalog_archives_scopes_and_is_idempotent() {
    let scope_id = format!("retirement-scope-{}", Uuid::new_v4());
    let (repo, _) = fixture(&scope_id).await;
    repo.retire_data_sources().await.unwrap();
    let item = repo
        .find_in_center("retirement-catalog", "item", "data")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(item["sourceUri"], "gs://fixture/data");
    assert_eq!(item["version"], "official-v1");
    assert_eq!(item["lifecycle"], "registered");
    assert!(item["description"].as_str().unwrap().contains("CC BY 4.0"));
    assert_eq!(item["artifacts"]["reader"]["readers"][0]["type"], "rlds");
    let snapshot: String = sqlx::query_scalar("SELECT metadata_json FROM dataset_versions")
        .fetch_one(&repo.pool)
        .await
        .unwrap();
    repo.retire_data_sources().await.unwrap();
    assert_eq!(
        snapshot,
        sqlx::query_scalar::<_, String>("SELECT metadata_json FROM dataset_versions")
            .fetch_one(&repo.pool)
            .await
            .unwrap()
    );
    assert_eq!(repo.list_center("item", "data").await.unwrap().len(), 1);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sqlite_master WHERE type='table'")
            .fetch_one(&repo.pool)
            .await
            .unwrap(),
        15
    );
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM entity_records WHERE kind IN ('storage_source','open_dataset_catalog')").fetch_one(&repo.pool).await.unwrap(),0);
    let mut found = false;
    for file in std::fs::read_dir("var/backups/schema-v3").unwrap() {
        let path = file.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        let rows: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
        if rows.iter().any(|r| r["id"] == scope_id) {
            use sha2::{Digest, Sha256};
            assert_eq!(
                path.file_name().unwrap().to_str().unwrap(),
                format!("data-sources-{:x}.json", Sha256::digest(&bytes))
            );
            let row = rows.iter().find(|r| r["id"] == scope_id).unwrap();
            let details: Value =
                serde_json::from_str(row["details_json"].as_str().unwrap()).unwrap();
            assert_eq!(details["candidates"][0]["uri"], "s3://fixture/unverified");
            found = true;
        }
    }
    assert!(found);
}

#[tokio::test]
async fn source_retirement_conflict_rolls_back_schema_and_dataset_writes() {
    let (repo, _) = fixture("retirement-scope").await;
    repo.insert("item","data","existing",None,&json!({"id":"existing","name":"Official fixture","version":"official-v1","sourceUri":"s3://fixture/different"})).await.unwrap();
    assert!(repo.retire_data_sources().await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM data_sources")
            .fetch_one(&repo.pool)
            .await
            .unwrap(),
        2
    );
    assert_eq!(repo.list_center("item", "data").await.unwrap().len(), 1);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM entity_records WHERE kind='open_dataset_catalog'"
        )
        .fetch_one(&repo.pool)
        .await
        .unwrap(),
        1
    );
}

#[tokio::test]
async fn source_retirement_keeps_existing_import_user_edits() {
    let (repo, _) = fixture("retirement-scope").await;
    repo.insert("item","data","already-imported",Some("open-dataset:retirement-catalog"),&json!({"id":"already-imported","name":"User renamed","version":"official-v1","sourceUri":"gs://fixture/data","description":"User instructions","tags":["user"]})).await.unwrap();
    let before = repo
        .find_in_center("already-imported", "item", "data")
        .await
        .unwrap();
    repo.retire_data_sources().await.unwrap();
    assert_eq!(
        before,
        repo.find_in_center("already-imported", "item", "data")
            .await
            .unwrap()
    );
    assert_eq!(repo.list_center("item", "data").await.unwrap().len(), 1);
}
