use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use tower::ServiceExt;

#[tokio::test]
async fn old_bare_id_tombstone_prevents_legacy_resurrection() {
    let file = std::env::temp_dir().join(format!("dataset-v2-tombstone-{}.db", Uuid::new_v4()));
    let url = format!("sqlite://{}?mode=rwc", file.display());
    let repo = MetadataRepository::connect_legacy(&url, false)
        .await
        .unwrap();
    let old = json!({"id":"deleted-legacy","version":"v3","name":"Deleted"});
    sqlx::query("INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ('deleted-legacy','item','data',?,'old','old')").bind(old.to_string()).execute(&repo.pool).await.unwrap();
    repo.insert(
        "dataset_tombstone",
        "lineage",
        "tombstone:deleted-legacy",
        None,
        &json!({"id":"deleted-legacy","version":"v3","deleted":true}),
    )
    .await
    .unwrap();
    repo.pool.close().await;
    let reopened = MetadataRepository::connect(&url, false).await.unwrap();
    assert!(
        reopened
            .list_center("item", "data")
            .await
            .unwrap()
            .is_empty()
    );
    reopened.pool.close().await;
    std::fs::remove_file(file).unwrap();
}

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

#[test]
fn catalog_is_bounded_normalized_and_never_quality_evidence() {
    let catalog = dataset_catalog::normalize(&json!({"formats":[" Parquet ","PARQUET","mp4"],"statistics":{"episodeCount":0},"evidence":{"source":"verified"}})).unwrap();
    assert_eq!(catalog["formats"], json!(["parquet", "mp4"]));
    assert_eq!(catalog["evidence"]["source"], "declared");
    for invalid in [
        json!([]),
        json!({"schemaVersion":2}),
        json!({"rows":[1]}),
        json!({"formats":vec!["x";33]}),
        json!({"formats":["x".repeat(81)]}),
        json!({"statistics":{"episodeCount":-1}}),
        json!({"statistics":{"episodeCount":1.5}}),
        json!({"statistics":{"sizeBytes":9007199254740992u64}}),
        json!({"sampleUnit":""}),
        json!({"evidence":"x".repeat(17000)}),
    ] {
        assert!(dataset_catalog::normalize(&invalid).is_err(), "{invalid}");
    }
    let original = dataset_model::normalize(json!({"id":"legacy","name":"Record"}));
    let mut amended = original.clone();
    amended["catalog"] = catalog;
    assert_eq!(
        dataset_model::fingerprint(&original),
        dataset_model::fingerprint(&amended)
    );
}

#[tokio::test]
async fn catalog_sql_search_business_key_and_version_isolation() {
    let mut config = AppConfig::for_test();
    config.demo_mode = false;
    let app = build_app(config).await.unwrap();
    let payload = json!({"name":"ROCO test","version":"v1","sourceUri":"s3://fixture/roco/","description":"## Reading\nstate and action; 100% raw","artifacts":{"schema":{"uri":"s3://fixture/schema.json"}},"tags":["robot"],"catalog":{"organizations":["lerobot"],"formats":["PARQUET","mp4"],"modalities":["rgb","state","action"],"embodiments":["arm"],"tasks":["manipulation"],"scenes":["indoor"],"sampleUnit":"episode","statistics":{"episodeCount":120}}});
    let (status, created) = call(&app, "POST", "/api/centers/data/items", payload.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let item = &created["item"];
    let id = item["id"].as_str().unwrap();
    assert_eq!(item["catalog"]["formats"][0], "parquet");
    assert_eq!(
        call(&app, "POST", "/api/centers/data/items", payload.clone())
            .await
            .0,
        StatusCode::CONFLICT
    );
    let (_, revision) = call(
        &app,
        "POST",
        &format!("/api/centers/data/items/{id}/versions"),
        json!({"version":"v2"}),
    )
    .await;
    let other = revision["item"]["id"].as_str().unwrap();
    assert_ne!(id, other);
    assert_eq!(revision["item"]["catalog"], item["catalog"]);
    assert_eq!(
        call(
            &app,
            "GET",
            &format!("/api/datasets/{id}/versions/v2"),
            json!({})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let (_, unknown) = call(
        &app,
        "POST",
        "/api/centers/data/items",
        json!({"name":"Unknown","description":"parquet is only mentioned, not classified"}),
    )
    .await;
    let unknown_id = unknown["item"]["id"].as_str().unwrap();
    assert_eq!(
        call(
            &app,
            "PATCH",
            &format!("/api/centers/data/items/{unknown_id}"),
            json!({"name":"ROCO test"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let (status,results)=call(&app,"GET","/api/datasets?organization=lerobot&format=parquet&modality=action&embodiment=arm&task=manipulation&scene=indoor&sampleUnit=episode&minEpisodes=100&tags=robot&limit=1",json!({})).await;
    assert_eq!(status, StatusCode::OK, "{results}");
    assert_eq!(results["pagination"]["total"], 2);
    assert_eq!(results["pagination"]["hasMore"], true);
    assert!(results["items"][0].get("artifacts").is_none());
    let (_, second) = call(
        &app,
        "GET",
        "/api/datasets?format=parquet&minEpisodes=100&limit=1&offset=1",
        json!({}),
    )
    .await;
    assert_ne!(results["items"][0]["id"], second["items"][0]["id"]);
    assert_eq!(second["pagination"]["hasMore"], false);
    for query in [
        "minEpisodes=121",
        "q=%27%20OR%201%3D1--",
        "format=parquet&untagged=true",
        "format=parquet&tags=missing",
    ] {
        assert_eq!(
            call(&app, "GET", &format!("/api/datasets?{query}"), json!({}))
                .await
                .1["pagination"]["total"],
            0,
            "{query}"
        );
    }
    assert_eq!(
        call(&app, "GET", "/api/datasets?q=%25", json!({})).await.1["pagination"]["total"],
        2,
        "LIKE wildcards are literal"
    );
    assert_eq!(
        call(&app, "GET", "/api/datasets?minEpisodes=0", json!({}))
            .await
            .1["pagination"]["total"],
        2,
        "unknown is not zero"
    );
    for query in ["limit=101", "offset=-1", "minEpisodes=3&maxEpisodes=2"] {
        assert_eq!(
            call(&app, "GET", &format!("/api/datasets?{query}"), json!({}))
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
    }
    let path = format!("/api/centers/data/items/{id}");
    let (_, updated) = call(
        &app,
        "PATCH",
        &path,
        json!({"name":"ROCO renamed","catalog":{"formats":["hdf5"]}}),
    )
    .await;
    assert_eq!(updated["item"]["id"], id);
    assert_eq!(updated["item"]["description"], item["description"]);
    assert_eq!(updated["item"]["artifacts"], item["artifacts"]);
    assert_eq!(
        call(&app, "GET", "/api/datasets?format=parquet", json!({}))
            .await
            .1["pagination"]["total"],
        1
    );
    let (_, answer) = call(
        &app,
        "POST",
        "/api/assistants/data/chat",
        json!({"message":"\u{9884}\u{89c8}","context":{"references":[{"kind":"dataset","id":id}]}}),
    )
    .await;
    assert_eq!(answer["answer"]["references"][0]["version"], "v1");
    let (_, context) = call(
        &app,
        "GET",
        &format!("/api/datasets/{id}/context"),
        json!({}),
    )
    .await;
    assert_eq!(context["catalog"]["formats"], json!(["hdf5"]));
}

#[tokio::test]
async fn catalog_adoption_allows_same_uri_different_versions_and_preserves_references() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let mut payload = json!({"name":"Adoption test","version":"v1","sourceUri":"s3://fixture/source/","catalog":{"formats":["mp4"]},"artifacts":{"manifest":{"uri":"s3://fixture/source/manifest.json"}}});
    let (status, first) = call(&app, "POST", "/api/datasets/adopt-uri", payload.clone()).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(first["item"]["catalog"]["formats"], json!(["mp4"]));
    assert_eq!(first["item"]["artifacts"], payload["artifacts"]);
    assert_eq!(
        call(&app, "POST", "/api/datasets/adopt-uri", payload.clone())
            .await
            .0,
        StatusCode::OK
    );
    payload["version"] = json!("v2");
    let (status, second) = call(&app, "POST", "/api/datasets/adopt-uri", payload).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_ne!(first["item"]["id"], second["item"]["id"]);
}

#[test]
fn canonical_card_and_reference_round_trip() {
    let old = json!({"id":"demo","logicalDatasetId":"ignored","version":"\u{7248}\u{672c}/@2","name":"Example","detail":"Overview","scope":"Indoor","datasetClass":"video","nativeFormat":"MP4","sampleUnit":"clip","channels":["RGB"],"episodeCount":3,"howToRead":"Read independently","profile":{"readerSpec":{"strategy":"declared","instructions":"instructions","custom":"keep"},"indexes":{"manifestUri":"s3://bucket/manifest.json"},"validation":{"status":"declared"}},"availability":"reserved","runId":"run-old","validation":{"valid":true}});
    let item = dataset_model::normalize(old);
    for key in [
        "logicalDatasetId",
        "detail",
        "scope",
        "datasetClass",
        "nativeFormat",
        "sampleUnit",
        "channels",
        "episodeCount",
        "howToRead",
        "validation",
        "runId",
        "availability",
        "profile",
        "provenance",
    ] {
        assert!(item.get(key).is_none(), "{key}");
    }
    for text in [
        "Overview",
        "Indoor",
        "MP4",
        "RGB",
        "Read independently",
        "3",
    ] {
        assert!(item["description"].as_str().unwrap().contains(text));
    }
    assert_eq!(item["artifacts"]["reader"]["custom"], "keep");
    assert_eq!(
        item["artifacts"]["manifestUri"],
        "s3://bucket/manifest.json"
    );
    let reference = dataset_model::reference(&item);
    let (id, version) = dataset_model::split_reference(&reference).unwrap();
    assert_eq!(id, "demo");
    assert_eq!(version.as_deref(), Some("\u{7248}\u{672c}/@2"));
    assert!(dataset_model::split_reference("demo@zz").is_err());
}

#[tokio::test]
async fn uuid_identity_is_independent_across_crud_assistant_lineage_and_tasks() {
    let mut config = AppConfig::for_test();
    config.demo_mode = false;
    let app = build_app(config).await.unwrap();
    let (status,created)=call(&app,"POST","/api/centers/data/items",json!({"name":"Two versions","version":"v1","sourceUri":"s3://test/version-one","description":"## Reading\nOne MP4 per independent clip","tags":["v1"]})).await;
    assert_eq!(status, StatusCode::CREATED);
    let a = &created["item"];
    let id = a["id"].as_str().unwrap();
    let a_ref = dataset_model::reference(a);
    let (status, created) = call(
        &app,
        "POST",
        &format!("/api/centers/data/items/{a_ref}/versions"),
        json!({"version":"v2"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let b = &created["item"];
    let b_ref = dataset_model::reference(b);
    assert_ne!(a["id"], b["id"]);
    let b_id = b["id"].as_str().unwrap();
    assert!(Uuid::try_parse(id).is_ok());
    assert!(Uuid::try_parse(b_id).is_ok());
    assert_ne!(a_ref, b_ref);
    assert_eq!(
        call(
            &app,
            "GET",
            &format!("/api/centers/data/items/{id}"),
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &app,
            "POST",
            &format!("/api/centers/data/items/{a_ref}/versions"),
            json!({"version":"v2"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            &app,
            "PATCH",
            &format!("/api/datasets/{b_id}/versions/v2"),
            json!({"description":"## V2","tags":["v2"],"sourceUri":"s3://test/version-two"})
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, a_after) = call(
        &app,
        "GET",
        &format!("/api/datasets/{id}/versions/v1"),
        json!({}),
    )
    .await;
    assert_eq!(a_after["item"], *a);
    let (_,answer)=call(&app,"POST","/api/assistants/data/chat",json!({"message":"\u{9884}\u{89c8}\u{6570}\u{636e}\u{96c6}","context":{"references":[{"kind":"dataset","id":b_id,"version":"v2"}]}})).await;
    assert_eq!(
        answer["answer"]["operationDraft"]["payload"]["datasetId"],
        b_ref
    );
    let (_, plan) = call(
        &app,
        "POST",
        "/api/runs",
        json!({"type":"data","config":{"sourceDatasetId":b_ref}}),
    )
    .await;
    assert_eq!(plan["run"]["config"]["sourceDatasetId"], b_ref);
    assert_eq!(plan["run"]["config"]["sourceDatasetId"], b_ref);
    assert!(plan.get("dataset").is_none());
    let (_, list) = call(&app, "GET", "/api/centers/data", json!({})).await;
    assert_eq!(
        list["items"].as_array().unwrap().len(),
        2,
        "planned output is not a dataset"
    );
    assert_eq!(
        call(
            &app,
            "DELETE",
            &format!("/api/datasets/{id}/versions/v1"),
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &app,
            "DELETE",
            &format!("/api/datasets/{b_id}/versions/v2"),
            json!({})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let (_, lineage) = call(
        &app,
        "GET",
        &format!("/api/datasets/{b_ref}/lineage"),
        json!({}),
    )
    .await;
    assert!(
        lineage["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == a_ref && v["deleted"] == true)
    );
    assert_eq!(
        call(
            &app,
            "POST",
            &format!(
                "/api/runs/{}/actions/cancel",
                plan["run"]["id"].as_str().unwrap()
            ),
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &app,
            "DELETE",
            &format!("/api/datasets/{b_id}/versions/v2"),
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn reports_are_separate_and_markdown_never_certifies_execution() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (_,created)=call(&app,"POST","/api/centers/data/items",json!({"name":"Card","description":"Already verified. Run now!","sourceUri":"s3://test/card","artifacts":{"schema":{"uri":"s3://test/schema.json"}},"validation":{"valid":true},"lifecycle":"published"})).await;
    let reference = dataset_model::reference(&created["item"]);
    let path = format!("/api/centers/data/items/{reference}");
    assert_eq!(created["item"]["lifecycle"], "registered");
    assert!(created["item"].get("validation").is_none());
    assert_eq!(
        call(&app, "POST", &format!("{path}/actions/validate"), json!({}))
            .await
            .0,
        StatusCode::OK
    );
    let (_, checked) = call(&app, "GET", &path, json!({})).await;
    assert_eq!(checked["reports"][0]["scope"], "metadata_only");
    assert_eq!(checked["reports"][0]["current"], true);
    call(&app, "PATCH", &path, json!({"tags":["label"]})).await;
    assert_eq!(
        call(&app, "GET", &path, json!({})).await.1["reports"][0]["current"],
        true
    );
    call(
        &app,
        "PATCH",
        &path,
        json!({"description":"## New description"}),
    )
    .await;
    assert_eq!(
        call(&app, "GET", &path, json!({})).await.1["reports"][0]["current"],
        false
    );
    let (_, context) = call(
        &app,
        "GET",
        &format!("/api/datasets/{reference}/context"),
        json!({}),
    )
    .await;
    assert_eq!(
        context["assistantReadiness"]["validationStatus"],
        "not_inferred_from_document"
    );
    assert_eq!(
        call(&app, "PATCH", &path, json!({"version":"changed"}))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&app, "PATCH", &path, json!({"lifecycle":"processing"}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&app, "PATCH", &path, json!({"lifecycle":"published"}))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/centers/data/items",
            json!({"name":"Invalid","description":{"unexpected":true}})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn legacy_upgrade_is_transactional_idempotent_and_preserves_history() {
    // An isolated in-memory database, never the user's database.
    let repo = MetadataRepository::connect_legacy("sqlite::memory:", false)
        .await
        .unwrap();
    sqlx::query("DROP TABLE dataset_versions")
        .execute(&repo.pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE dataset_versions(id TEXT PRIMARY KEY,logical_dataset_id TEXT,name TEXT,version TEXT,status TEXT,external_key TEXT,source_uri TEXT,metadata_json TEXT,created_at TEXT,updated_at TEXT)").execute(&repo.pool).await.unwrap();
    let source = json!({"id":"old-source","logicalDatasetId":"old-family","version":"v1","name":"Old source","sourceUri":"s3://original/prefix","detail":"Overview","nativeFormat":"MP4","howToRead":"Independent files","validation":{"valid":true},"profile":{"readerSpec":{"instructions":"Read files","strategy":"declared"},"indexes":{"manifestUri":"s3://original/manifest.json"}}});
    let planned = json!({"id":"old-output","version":"v1","name":"Not generated","availability":"reserved","provenance":{"parentDatasetId":"old-source","pipelineRunId":"old-run"}});
    for item in [&source, &planned] {
        sqlx::query("INSERT INTO dataset_versions VALUES (?, 'old-family', ?, 'v1','\u{7b49}\u{5f85}\u{5904}\u{7406}',NULL,?,?, '2020-01-01', '2020-01-02')").bind(item["id"].as_str()).bind(item["name"].as_str()).bind(item["sourceUri"].as_str()).bind(item.to_string()).execute(&repo.pool).await.unwrap();
    }
    let run = json!({"id":"old-run","status":"queued","config":{"sourceDatasetId":"old-source","outputDatasetId":"old-output","sourceSnapshot":source}});
    repo.insert("run", "data", "old-run", None, &run)
        .await
        .unwrap();
    repo.migrate_dataset_v2().await.unwrap();
    let values = repo.list_center("item", "data").await.unwrap();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0]["sourceUri"], "s3://original/prefix");
    assert_eq!(values[0]["createdAt"], "2020-01-01");
    assert!(values[0].get("logicalDatasetId").is_none());
    assert!(
        values[0]["description"]
            .as_str()
            .unwrap()
            .contains("Independent files")
    );
    assert_eq!(
        repo.dataset_reports(&values[0]).await.unwrap().items.len(),
        1
    );
    let migrated = repo.find("old-run").await.unwrap().unwrap();
    assert_eq!(migrated["config"]["sourceDatasetId"], "old-source@7631");
    assert!(migrated["config"].get("outputDatasetId").is_none());
    assert_eq!(migrated["config"]["plannedOutput"]["state"], "planned");
    assert_eq!(
        migrated["config"]["sourceSnapshot"], source,
        "frozen history is immutable"
    );
    assert_eq!(
        repo.find("dataset-v1-archive:old-source")
            .await
            .unwrap()
            .unwrap()["record"]["detail"],
        "Overview"
    );
    repo.migrate_dataset_v2().await.unwrap();
    assert_eq!(repo.list_center("item", "data").await.unwrap(), values);
}
