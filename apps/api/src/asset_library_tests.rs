use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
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
    let code = r.status();
    let bytes = r.into_body().collect().await.unwrap().to_bytes();
    (code, serde_json::from_slice(&bytes).unwrap())
}
async fn old(repo: &MetadataRepository, id: &str, center: &str, v: &Value) {
    sqlx::query("INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES(?,'item',?,?,'2020','2021')").bind(id).bind(center).bind(v.to_string()).execute(&repo.pool).await.unwrap();
}
#[tokio::test]
async fn migration_preserves_sources_references_and_backup_without_duplicate_profiles() {
    let repo = MetadataRepository::connect_legacy("sqlite::memory:", false)
        .await
        .unwrap();
    let robot = json!({"id":"robot-old","name":"Robot","version":"v1","assetType":"robot","nativeFormat":"URDF","sourceUri":"s3://bucket/robot.urdf","packageRootUri":"s3://bucket/pkg/","detail":"description","profile":{"summary":"duplicate"},"algorithm":"PPO","rewardSpec":"irrelevant","license":"license"});
    let scene = json!({"id":"scene-old","name":"Scene","version":"v1","robotAssetId":"robot-old","rewardSpec":"reach goal","simulatorId":"mujoco","algorithm":"PPO"});
    old(&repo, "robot-old", "asset", &robot).await;
    old(&repo, "scene-old", "scenario", &scene).await;
    repo.migrate_assets().await.unwrap();
    repo.migrate_assets().await.unwrap();
    let a = repo.asset("robot-old").await.unwrap().unwrap();
    assert_eq!(a["sourceUri"], robot["sourceUri"]);
    assert_eq!(a["createdAt"], "2020");
    assert!(a["metadata"]["profile"].is_null());
    assert!(a["metadata"]["algorithm"].is_null());
    assert!(a["metadata"]["rewardSpec"].is_null());
    assert!(a["metadata"].get("composition").is_none());
    let s = repo.asset("scene-old").await.unwrap().unwrap();
    assert_eq!(s["metadata"]["task"]["rewardSpec"], "reach goal");
    assert_eq!(
        s["metadata"]["composition"]["instances"][0]["version"],
        "v1"
    );
    assert!(s["metadata"]["composition"]["instances"][0]["position"].is_null());
    let backups = repo.list("asset_migration_backup").await.unwrap();
    assert_eq!(backups.len(), 2);
    assert!(backups.contains(&robot));
    assert_eq!(repo.assets().await.unwrap().len(), 2);
    assert!(
        repo.delete_in_center("scene-old", "item", "scenario")
            .await
            .unwrap()
    );
    repo.migrate_assets().await.unwrap();
    assert!(repo.find("scene-old").await.unwrap().is_none());
}
#[tokio::test]
async fn conflicting_legacy_names_abort_migration_without_losing_rows() {
    let repo = MetadataRepository::connect_legacy("sqlite::memory:", false)
        .await
        .unwrap();
    for id in ["a", "b"] {
        old(
            &repo,
            id,
            "asset",
            &json!({"id":id,"name":"same","version":"v1","assetType":"object"}),
        )
        .await;
    }
    assert!(repo.migrate_assets().await.is_err());
    assert!(repo.assets().await.unwrap().is_empty());
    assert!(
        repo.list("asset_migration_backup")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(repo.list("item").await.unwrap().len(), 2);
}
#[tokio::test]
async fn scene_editing_is_version_bound_and_optimistic() {
    let mut config = AppConfig::for_test();
    config.demo_mode = false;
    let app = build_app(config).await.unwrap();
    let (code,a)=call(&app,"POST","/api/library",json!({"name":"cube","version":"v1","type":"object","sourceUri":"s3://test/cube.usdz","nativeFormat":"USDZ"})).await;
    assert_eq!(code, StatusCode::OK);
    let a = &a["item"];
    assert!(Uuid::parse_str(a["id"].as_str().unwrap()).is_ok());
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/library",
            json!({"name":"cube","version":"v1","type":"object"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let node = json!({"instanceId":"cube0","label":"cube0","kind":"asset","assetId":a["id"],"version":"v1","position":[0,0,0.7825],"quaternionWxyz":[1,0,0,0],"scale":[1,1,1]});
    let mut body = json!({"name":"scene","version":"v1","type":"scene","metadata":{"schemaVersion":1,"description":"test","composition":{"instances":[node],"environment":{}}}});
    body["metadata"]["composition"]["instances"][0]["version"] = json!("v2");
    assert_eq!(
        call(&app, "POST", "/api/library", body.clone()).await.0,
        StatusCode::CONFLICT
    );
    body["metadata"]["composition"]["instances"][0]["version"] = json!("v1");
    let (code, s) = call(&app, "POST", "/api/library", body).await;
    assert_eq!(code, StatusCode::OK);
    let mut s = s["item"].clone();
    let path = format!("/api/library/{}", s["id"].as_str().unwrap());
    s["metadata"]["composition"]["instances"][0]["position"][0] = json!(0.1);
    let (code, updated) = call(&app, "PATCH", &path, s.clone()).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(updated["item"]["revision"], 2);
    assert_eq!(
        updated["item"]["metadata"]["composition"]["instances"][0]["position"][0],
        0.1
    );
    assert_eq!(call(&app, "PATCH", &path, s).await.0, StatusCode::CONFLICT);
    let (code, refs) = call(
        &app,
        "GET",
        &format!("/api/library/{}", a["id"].as_str().unwrap()),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(refs["references"]["blocking"].as_array().unwrap().len(), 1);
    assert_eq!(
        call(
            &app,
            "DELETE",
            &format!("/api/centers/asset/items/{}", a["id"].as_str().unwrap()),
            Value::Null
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let mut altered = a.clone();
    altered["sourceUri"] = json!("s3://test/changed.usdz");
    assert_eq!(
        call(
            &app,
            "PATCH",
            &format!("/api/library/{}", a["id"].as_str().unwrap()),
            altered
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let mut bad = updated["item"].clone();
    bad["metadata"]["composition"]["instances"][0]["quaternionWxyz"] = json!([0, 0, 0, 0]);
    assert_eq!(
        call(&app, "PATCH", &path, bad).await.0,
        StatusCode::BAD_REQUEST
    );
}
#[tokio::test]
async fn procedural_scene_preview_and_missing_reference_publication_gate() {
    let mut config = AppConfig::for_test();
    config.demo_mode = false;
    let app = build_app(config).await.unwrap();
    let body = json!({"name":"table","type":"scene","metadata":{"composition":{"instances":[{"instanceId":"table","kind":"box","position":[0,0,0.74],"quaternionWxyz":[1,0,0,0],"scale":[1.4,1.1,0.05]}]}}});
    let (code, s) = call(&app, "POST", "/api/library", body).await;
    assert_eq!(code, StatusCode::OK);
    let s = &s["item"];
    let (code, preview) = call(
        &app,
        "GET",
        &format!("/api/scenes/{}/preview", s["id"].as_str().unwrap()),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(preview["entry"]["format"], "scene-composition");
    assert_eq!(preview["entry"]["nodes"][0]["position"][2], 0.74);
    let mut body = s.clone();
    body["lifecycle"] = json!("published");
    body["metadata"]["composition"]["instances"][0]["kind"] = json!("unresolved");
    assert_eq!(
        call(
            &app,
            "PATCH",
            &format!("/api/library/{}", s["id"].as_str().unwrap()),
            body
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
}
