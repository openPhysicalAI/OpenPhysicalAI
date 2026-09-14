use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use tower::ServiceExt;

#[test]
fn dataset_tags_validate_and_normalize_bounded_metadata() {
    assert_eq!(
        dataset_tags::parse(Some(&json!(" RGB, rgb，\u{5ba4}\u{5185}\n hand pose , "))).unwrap(),
        vec!["RGB", "\u{5ba4}\u{5185}", "hand pose"]
    );
    assert_eq!(
        dataset_tags::parse(Some(&json!([" ", "Depth", "depth"]))).unwrap(),
        vec!["Depth"]
    );
    for invalid in [
        json!(null),
        json!({}),
        json!([1]),
        json!(["RGB,Depth"]),
        json!(["a\nb"]),
        json!(["\u{5b57}".repeat(41)]),
        json!((0..21).map(|i| format!("tag-{i}")).collect::<Vec<_>>()),
    ] {
        assert!(dataset_tags::parse(Some(&invalid)).is_err(), "{invalid}");
    }
    assert_eq!(
        dataset_tags::parse(Some(&json!(["\u{5b57}".repeat(40)])))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        domain::normalize_dataset_metadata(json!({"id":"legacy"}))["tags"],
        json!([])
    );
}

#[tokio::test]
async fn dataset_tags_create_filter_edit_clear_and_context() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (status, first) = call(
        &app,
        "POST",
        "/api/centers/data/items",
        json!({"name":"Tagged A","tags":[" qa-vision ","QA-VISION","qa-indoor"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(first["item"]["tags"], json!(["qa-vision", "qa-indoor"]));
    let (status, second) = call(
        &app,
        "POST",
        "/api/datasets/adopt-uri",
        json!({"name":"Tagged B","sourceUri":"s3://qa-tags-only/dataset/b/","tags":"qa-vision"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(second["item"]["tags"], json!(["qa-vision"]));
    for (query, count) in [
        ("tags=QA-VISION", 2),
        ("tags=qa-vision,qa-indoor", 1),
        ("tags=qa-vision,qa-indoor&tagMatch=any", 2),
        ("tags=vision", 0),
        ("tags=qa-missing", 0),
    ] {
        let (status, filtered) = call(
            &app,
            "GET",
            &format!("/api/centers/data?{query}"),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            filtered["items"].as_array().unwrap().len(),
            count,
            "{query}"
        );
    }
    for query in ["tags=qa-vision&untagged=true", "tagMatch=unknown"] {
        assert_eq!(
            call(
                &app,
                "GET",
                &format!("/api/centers/data?{query}"),
                json!({})
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
    }
    let id = first["item"]["id"].as_str().unwrap();
    let path = format!("/api/centers/data/items/{id}");
    let (_, edited) = call(
        &app,
        "PATCH",
        &path,
        json!({"tags":["qa-updated","\u{5ba4}\u{5185}"]}),
    )
    .await;
    assert_eq!(
        edited["item"]["tags"],
        json!(["qa-updated", "\u{5ba4}\u{5185}"])
    );
    let (_, stored) = call(&app, "GET", &path, json!({})).await;
    assert_eq!(stored["item"]["tags"], edited["item"]["tags"]);
    let (_, context) = call(
        &app,
        "GET",
        &format!("/api/datasets/{id}/context"),
        json!({}),
    )
    .await;
    assert_eq!(context["datasetVersion"]["tags"], edited["item"]["tags"]);
    let (_, unchanged) = call(
        &app,
        "PATCH",
        &path,
        json!({"detail":"updated description"}),
    )
    .await;
    assert_eq!(unchanged["item"]["tags"], edited["item"]["tags"]);
    let (status, _) = call(&app, "PATCH", &path, json!({"tags":[false]})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, still_stored) = call(&app, "GET", &path, json!({})).await;
    assert_eq!(still_stored["item"]["tags"], edited["item"]["tags"]);
    let (_, cleared) = call(&app, "PATCH", &path, json!({"tags":[]})).await;
    assert_eq!(cleared["item"]["tags"], json!([]));
    let (_, untagged) = call(&app, "GET", "/api/centers/data?untagged=true", json!({})).await;
    assert!(
        untagged["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == id)
    );
    assert!(
        !untagged["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == second["item"]["id"])
    );
}

#[tokio::test]
async fn dataset_tags_edit_locked_version_without_invalidating_evidence() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (_, created) = call(&app,"POST","/api/centers/data/items",json!({"name":"Published tags","status":"\u{5df2}\u{53d1}\u{5e03}","nativeFormat":"MP4","sourceUri":"s3://qa-tags-only/published/","tags":["original"]})).await;
    let id = created["item"]["id"].as_str().unwrap();
    let path = format!("/api/centers/data/items/{id}");
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/runs",
            json!({"type":"data","config":{"sourceDatasetId":id}})
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let (status, _) = call(&app, "POST", &format!("{path}/actions/validate"), json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let (_, before) = call(&app, "GET", &path, json!({})).await;
    assert!(before["item"].get("validation").is_none());
    assert_eq!(before["reports"].as_array().unwrap().len(), 1);
    assert_eq!(before["reports"][0]["current"], true);
    let (status, edited) = call(
        &app,
        "PATCH",
        &path,
        json!({"tags":"new, \u{5ba4}\u{5185}"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    assert_eq!(edited["item"]["lifecycle"], "registered");
    for key in ["description", "artifacts", "sourceUri", "version", "id"] {
        assert_eq!(
            edited["item"][key], before["item"][key],
            "{key} must remain unchanged"
        );
    }
    assert_eq!(
        call(
            &app,
            "PATCH",
            &path,
            json!({"sourceUri":"s3://qa-tags-only/changed/","tags":["bad-change"]})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let (_, stored) = call(&app, "GET", &path, json!({})).await;
    assert_eq!(stored["item"]["tags"], json!(["new", "\u{5ba4}\u{5185}"]));
    let (status, _) = call(
        &app,
        "POST",
        "/api/centers/data/items",
        json!({"name":"Invalid tags","tags":{"bad":true}}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/datasets/adopt-uri",
            json!({"name":"Invalid tags","sourceUri":"s3://qa-tags-only/invalid/","tags":[42]})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn preview_rejects_path_escape_and_chat_is_navigation_only() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (_, before) = call(&app, "GET", "/api/bootstrap", json!({})).await;
    for (url, body) in [
        (
            "/api/datasets/ds-warehouse/preview/media",
            json!({"key":"../secret.mp4"}),
        ),
        (
            "/api/datasets/ds-warehouse/preview/metadata",
            json!({"key":"../secret.json"}),
        ),
    ] {
        let (status, _) = call(&app, "POST", url, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let (status, _) = call(
        &app,
        "GET",
        "/api/datasets/ds-warehouse/preview/browse?path=..%2Fprivate",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, answer) = call(
        &app,
        "POST",
        "/api/assistants/data/chat",
        json!({"message":"\u{9884}\u{89c8}\u{6570}\u{636e}\u{96c6}\u{89c6}\u{9891}", "context":{"selectedItemId":"ds-warehouse"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        answer["answer"]["operationDraft"]["kind"],
        "dataset_preview"
    );
    assert_eq!(
        answer["answer"]["operationDraft"]["requiresConfirmation"],
        false
    );
    let (_, after) = call(&app, "GET", "/api/bootstrap", json!({})).await;
    assert_eq!(before["runs"], after["runs"]);
    assert_eq!(before["items"]["data"], after["items"]["data"]);
}

#[tokio::test]
async fn operator_catalog_is_shared_by_api_bootstrap_and_assistant() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (status, catalog) = call(&app, "GET", "/api/execution/operators", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(catalog["operators"].as_array().unwrap().len(), 8);
    let preparation = catalog["operators"]
        .as_array()
        .unwrap()
        .iter()
        .find(|operator| operator["id"] == "lerobot-prepare")
        .unwrap();
    assert_eq!(
        preparation["resourceTypes"],
        json!(["ssh_machine", "kubernetes_cluster"])
    );
    assert_eq!(preparation["resultContract"], "lerobot_preparation");
    let (_, bootstrap) = call(&app, "GET", "/api/bootstrap", json!({})).await;
    assert_eq!(bootstrap["executionOperators"], catalog);
    let (_, context) = call(&app, "GET", "/api/datasets/ds-warehouse/context", json!({})).await;
    assert_eq!(context["executionOperators"], catalog);
    let (_, response) = call(
        &app,
        "POST",
        "/api/assistants/data/chat",
        json!({"message":"\u{68c0}\u{67e5}\u{6570}\u{636e}\u{96c6}\u{5b58}\u{50a8}\u{8def}\u{5f84}", "context":{"selectedItemId":"ds-warehouse"}}),
    )
    .await;
    assert_eq!(response["answer"]["executionOperators"], catalog);
}

#[tokio::test]
async fn preparation_api_rejects_unsafe_runtime_without_creating_runs_or_datasets() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (status, cluster) = call(
        &app,
        "POST",
        "/api/resources",
        json!({
            "name":"Preparation K8s fixture","resourceType":"kubernetes_cluster",
            "namespace":"test","credentialRef":"env://NO_REAL_PREPARATION_CLUSTER"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, ssh) = call(
        &app,
        "POST",
        "/api/resources",
        json!({
            "name":"Preparation SSH fixture","resourceType":"ssh_machine",
            "host":"preparation.invalid","username":"qa"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, before) = call(&app, "GET", "/api/bootstrap", json!({})).await;
    let base = json!({"name":"Rejected preparation","sourceDatasetRef":"not-read-by-runtime-validation",
        "resourceId":cluster["resource"]["id"],"seed":42,"episodeIndices":[10,11,12,13],"excludedEpisodeIndices":[13],
        "pythonExecutable":"/usr/local/bin/python3","containerImage":format!("registry.example/roco@sha256:{}", "a".repeat(64)),
        "cpu":2,"memoryGiB":8});
    for (field, value, reason) in [
        (
            "containerImage",
            json!("registry.example/roco:latest"),
            "sha256",
        ),
        ("containerImage", Value::Null, "sha256"),
        ("cpu", json!(9), "cpu"),
        ("memoryGiB", json!(33), "memoryGiB"),
        (
            "pythonExecutable",
            json!("/bin/python3 -c unsafe"),
            "Python",
        ),
        ("resourceId", ssh["resource"]["id"].clone(), "SSH"),
    ] {
        let mut body = base.clone();
        body[field] = value;
        let (status, rejected) = call(&app, "POST", "/api/dataset-preparations", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {rejected}");
        assert!(rejected.to_string().contains(reason), "{field}: {rejected}");
    }
    // A closed request schema rejects attempted command/environment injection
    // before the handler. Axum returns text for JSON extraction failures.
    for (field, value) in [
        ("command", json!("sh")),
        ("env", json!({"KEY":"value"})),
        ("cpu", json!(1.5)),
    ] {
        let mut body = base.clone();
        body[field] = value;
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/dataset-preparations")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{field}"
        );
    }
    let (_, after) = call(&app, "GET", "/api/bootstrap", json!({})).await;
    assert_eq!(before["runs"], after["runs"]);
    assert_eq!(before["items"]["data"], after["items"]["data"]);
}

#[test]
fn preparation_plan_rejects_resource_switches_and_valid_but_unfrozen_runtime_changes() {
    let runtime = json!({"pythonExecutable":"/usr/local/bin/python3",
        "containerImage":format!("registry.example/roco@sha256:{}", "a".repeat(64)),"cpu":2,"memoryGiB":8});
    let resource = json!({"id":"preparation-cluster","resourceType":"kubernetes_cluster","connection":{"namespace":"test"}});
    let run = json!({"id":"run-binding","resourceId":resource["id"],"config":{
        "sourceSnapshot":{"id":"roco","version":"v1","sourceUri":"s3://fixture/roco/"},
        "executor":{"task":"lerobot-prepare","timeoutSeconds":1800},"preparationFingerprint":"frozen",
        "preparationRuntime":runtime,"preparationSnapshot":{"schema":dataset_preparation::SCHEMA,
            "runtime":{"resourceId":resource["id"],"resourceType":resource["resourceType"],"configuration":runtime}}}});
    assert!(executor::plan(&run, &resource, &json!({})).is_ok());
    for (field, value) in [
        ("id", json!("different-cluster")),
        ("resourceType", json!("ssh_machine")),
    ] {
        let mut altered = resource.clone();
        altered[field] = value;
        assert!(
            executor::plan(&run, &altered, &json!({})).is_err(),
            "{field}"
        );
    }
    for (field, value) in [
        ("cpu", json!(4)),
        ("memoryGiB", json!(16)),
        ("pythonExecutable", json!("/opt/venv/bin/python3")),
        (
            "containerImage",
            json!(format!("registry.example/roco@sha256:{}", "b".repeat(64))),
        ),
    ] {
        let mut altered = run.clone();
        altered["config"]["preparationRuntime"][field] = value.clone();
        assert!(
            executor::plan(&altered, &resource, &json!({})).is_err(),
            "config/{field}"
        );
        let mut altered = run.clone();
        altered["config"]["preparationSnapshot"]["runtime"]["configuration"][field] = value;
        assert!(
            executor::plan(&altered, &resource, &json!({})).is_err(),
            "snapshot/{field}"
        );
    }
}

#[tokio::test]
async fn assistant_runtime_is_durable_per_domain_and_never_accepts_a_raw_key() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (_, initial) = call(&app, "GET", "/api/settings/assistant-runtime", json!({})).await;
    let mut profiles = initial["profiles"].clone();
    profiles["data"]["systemPrompt"] = json!(
        "\u{53ea}\u{57fa}\u{4e8e}\u{6570}\u{636e}\u{96c6}\u{5361}\u{7247}\u{548c}\u{5df2}\u{9a8c}\u{8bc1}\u{8bc1}\u{636e}\u{751f}\u{6210}\u{53ef}\u{5ba1}\u{8ba1}\u{8349}\u{6848}。"
    );
    profiles["data"]["skills"] = json!(["dataset-card", "pipeline-planning"]);
    let (status, configured) = call(&app, "PUT", "/api/settings/assistant-runtime", json!({
        "provider":"codex", "runtimeName":"\u{56e2}\u{961f} Codex", "endpoint":"", "credentialRef":"", "model":"gpt-5.6-codex", "profiles":profiles
    })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(configured["runtimeName"], "\u{56e2}\u{961f} Codex");
    let (_, chat) = call(
        &app,
        "POST",
        "/api/assistants/data/chat",
        json!({"message":"\u{68c0}\u{67e5}\u{6570}\u{636e}\u{96c6}", "context":{}}),
    )
    .await;
    assert_eq!(
        chat["answer"]["assistantRuntime"]["runtimeName"],
        "\u{56e2}\u{961f} Codex"
    );
    assert_eq!(
        chat["answer"]["assistantRuntime"]["skills"][1],
        "pipeline-planning"
    );
    let (bad_status, _) = call(&app, "PUT", "/api/settings/assistant-runtime", json!({
        "provider":"online_openai_compatible", "runtimeName":"remote", "endpoint":"https://agent.example/v1", "credentialRef":"sk-not-allowed", "model":"test", "profiles":configured["profiles"]
    })).await;
    assert_eq!(bad_status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn unreferenced_dataset_can_be_removed_without_touching_object_storage() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (created_status, created) = call(
        &app,
        "POST",
        "/api/centers/data/items",
        json!({"name":"\u{53ef}\u{5220}\u{9664}\u{7684}\u{4e34}\u{65f6}\u{6570}\u{636e}\u{96c6}","sourceUri":"s3://fixture/raw/","datasetClass":"robot_episode","nativeFormat":"Directory","sampleUnit":"episode"}),
    )
    .await;
    assert_eq!(created_status, StatusCode::CREATED);
    let id = created["item"]["id"].as_str().unwrap();
    let (check_status, check) = call(
        &app,
        "GET",
        &format!("/api/centers/data/items/{id}/deletion-check"),
        json!({}),
    )
    .await;
    assert_eq!(check_status, StatusCode::OK);
    assert_eq!(check["allowed"], true);
    assert_eq!(check["objectStorageDeleted"], false);
    assert!(check["blockingReferences"].as_array().unwrap().is_empty());
    assert!(check["historicalReferences"].as_array().unwrap().is_empty());
    let (deleted_status, deleted) = call(
        &app,
        "DELETE",
        &format!("/api/centers/data/items/{id}"),
        json!({}),
    )
    .await;
    assert_eq!(deleted_status, StatusCode::OK);
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["objectStorageDeleted"], false);
    let (missing_status, _) = call(
        &app,
        "GET",
        &format!("/api/centers/data/items/{id}"),
        json!({}),
    )
    .await;
    assert_eq!(missing_status, StatusCode::NOT_FOUND);
}

#[test]
fn completed_pipeline_is_historical_while_active_pipeline_blocks_deletion() {
    for status in ["completed", "failed", "cancelled"] {
        assert!(!pipeline_reference_is_blocking(status), "{status}");
    }
    for status in [
        "queued",
        "submitting",
        "submitted",
        "running",
        "cancelling",
        "unknown",
        "",
    ] {
        assert!(pipeline_reference_is_blocking(status), "{status}");
    }
}

#[tokio::test]
async fn data_assistant_resolves_hash_mentioned_dataset_without_row_context() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (status, response) = call(
        &app,
        "POST",
        "/api/assistants/data/chat",
        json!({"message":"\u{8bf7}\u{9884}\u{89c8} #Indoor warehouse driving \u{7684}\u{89c6}\u{9891}\u{7247}\u{6bb5}", "context":{}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        response["answer"]["operationDraft"]["payload"]["datasetId"],
        "ds-warehouse@763132"
    );
    assert!(
        response["answer"]["evidence"][1]
            .as_str()
            .unwrap()
            .contains("ds-warehouse")
    );
}

#[tokio::test]
async fn queued_run_reports_a_structured_blocking_reason() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (created_status, created) = call(
        &app,
        "POST",
        "/api/centers/data/items",
        json!({"name":"\u{6d3b}\u{52a8}\u{4f9d}\u{8d56}\u{6e90}\u{6570}\u{636e}\u{96c6}","sourceUri":"s3://fixture/active-source/","datasetClass":"robot_episode","nativeFormat":"Directory","sampleUnit":"episode"}),
    )
    .await;
    assert_eq!(created_status, StatusCode::CREATED);
    let dataset_id = created["item"]["id"].as_str().unwrap();
    let (pipeline_status, _) = call(
        &app,
        "POST",
        "/api/runs",
        json!({"type":"data","config":{"sourceDatasetId":dataset_id}}),
    )
    .await;
    assert_eq!(pipeline_status, StatusCode::CREATED);
    let (check_status, check) = call(
        &app,
        "GET",
        &format!("/api/centers/data/items/{dataset_id}/deletion-check"),
        json!({}),
    )
    .await;
    assert_eq!(check_status, StatusCode::OK);
    assert_eq!(check["allowed"], false);
    assert_eq!(check["blockingReferences"][0]["status"], "queued");
    assert!(
        check["blockingReferences"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("may still read or write")
    );
    let (delete_status, error) = call(
        &app,
        "DELETE",
        &format!("/api/centers/data/items/{dataset_id}"),
        json!({}),
    )
    .await;
    assert_eq!(delete_status, StatusCode::CONFLICT);
    assert!(error["error"].as_str().unwrap().contains("queued"));
}

#[tokio::test]
async fn assistant_storage_checks_are_explicit_drafts_not_inference() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (status, response) = call(
        &app,
        "POST",
        "/api/assistants/data/chat",
        json!({
            "message":"\u{68c0}\u{67e5}\u{6570}\u{636e}\u{96c6}\u{7684}\u{5b58}\u{50a8}\u{8def}\u{5f84}", "context":{"selectedItemId":"ds-warehouse"}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let draft = &response["answer"]["operationDraft"];
    assert_eq!(draft["kind"], "dataset_storage_check");
    assert_eq!(draft["requiresConfirmation"], true);
    assert_eq!(draft["payload"]["datasetId"], "ds-warehouse@763132");
    assert!(response["answer"].get("pipelineDraft").is_none());
    let (status, created) = call(&app, "POST", "/api/resources", json!({
        "name":"\u{5b58}\u{50a8}\u{9a8c}\u{6536}\u{5f00}\u{53d1}\u{673a}", "resourceType":"ssh_machine", "host":"example.invalid", "username":"test"
    })).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, response) = call(
        &app,
        "POST",
        "/api/assistants/data/chat",
        json!({
            "message":"\u{5728}\u{5b58}\u{50a8}\u{9a8c}\u{6536}\u{5f00}\u{53d1}\u{673a}\u{4e0a}\u{9a8c}\u{8bc1}\u{6570}\u{636e}\u{8bbf}\u{95ee}", "context":{"selectedItemId":"ds-warehouse"}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let draft = &response["answer"]["operationDraft"];
    assert_eq!(draft["kind"], "execution_run");
    assert_eq!(draft["requiresConfirmation"], true);
    assert_eq!(draft["payload"]["resourceId"], created["resource"]["id"]);
    assert_eq!(
        draft["payload"]["config"]["executor"]["task"],
        "dataset-access-check"
    );
    let (_, context) = call(&app, "GET", "/api/datasets/ds-warehouse/context", json!({})).await;
    assert_eq!(context["storageEvidence"]["sourceFresh"], false);
}

#[tokio::test]
async fn storage_checks_are_server_owned_and_missing_evidence_blocks_remote_access() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (_, context) = call(&app, "GET", "/api/datasets/ds-warehouse/context", json!({})).await;
    assert_eq!(context["storageEvidence"]["sourceFresh"], false);
    let (status, evidence) = call(
        &app,
        "POST",
        "/api/datasets/ds-warehouse/storage-check",
        json!({"status":"sample_readable","sampleRead":{"verified":true}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(evidence["status"], "unavailable");
    assert_eq!(evidence["sampleRead"]["verified"], false);
    assert!(evidence.get("sourceIdentity").is_none());
    let (_, context) = call(&app, "GET", "/api/datasets/ds-warehouse/context", json!({})).await;
    assert_eq!(context["storageEvidence"]["status"], "unavailable");
    let (status, _) = call(
        &app,
        "POST",
        "/api/datasets/ds-warehouse/sample-preview",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (_, resource) = call(&app,"POST","/api/resources",json!({"name":"Access check test","resourceType":"ssh_machine","host":"example.invalid","username":"test"})).await;
    let (status, _) = call(&app,"POST","/api/runs",json!({"type":"data","name":"Must not submit","resourceId":resource["resource"]["id"],"config":{"sourceDatasetId":"ds-warehouse","executor":{"task":"dataset-access-check"}}})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, source) = call(
        &app,
        "POST",
        "/api/datasets/adopt-uri",
        json!({"name":"Unverified source", "sourceUri":"s3://example/egodemo/"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{source}");
    let (status, _) = call(&app,"POST","/api/runs",json!({"type":"data","name":"Must not submit unverified source","resourceId":resource["resource"]["id"],"config":{"sourceDatasetId":source["item"]["id"],"executor":{"task":"dataset-access-check"}}})).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn runtime_settings_are_durable_and_existing_runs_keep_their_image() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let image1 = format!("registry.example/worker@sha256:{}", "a".repeat(64));
    let image2 = format!("registry.example/worker@sha256:{}", "b".repeat(64));
    let (status, _) = call(
        &app,
        "PUT",
        "/api/settings/execution-runtime",
        json!({"workerImage":"python:latest","haworImage":""}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(
        &app,
        "PUT",
        "/api/settings/execution-runtime",
        json!({"workerImage":image1,"haworImage":""}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (resource_status, resource) = call(
        &app,
        "POST",
        "/api/resources",
        json!({"name":"Runtime test","resourceType":"kubernetes_cluster","namespace":"test","credentialRef":"env://K8S_TEST"}),
    )
    .await;
    assert_eq!(resource_status, StatusCode::CREATED);
    let (status, created) = call(&app,"POST","/api/runs",json!({"type":"data","name":"Frozen image","resourceId":resource["resource"]["id"],"config":{"sourceDatasetId":"ds-warehouse","executor":{"task":"runtime-check"}}})).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["run"]["execution"]["image"], image1);
    let (status, _) = call(
        &app,
        "PUT",
        "/api/settings/execution-runtime",
        json!({"workerImage":image2,"haworImage":""}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, current) = call(&app, "GET", "/api/settings/execution-runtime", json!({})).await;
    assert_eq!(current["workerImage"], image2);
    assert_eq!(current["source"], "platform_configuration");
    let (_, old) = call(
        &app,
        "GET",
        &format!("/api/runs/{}", created["run"]["id"].as_str().unwrap()),
        json!({}),
    )
    .await;
    assert_eq!(old["run"]["execution"]["image"], image1);
}

#[tokio::test]
async fn repeated_dataset_probe_uses_one_bounded_record() {
    let repository = MetadataRepository::connect("sqlite::memory:", false)
        .await
        .unwrap();
    for n in 0..4 {
        repository
            .save_dataset_probe("ds-test", &json!({"id":"probe-ds-test","n":n}))
            .await
            .unwrap();
    }
    let records = repository.list("dataset_probe").await.unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["n"], 3);
}

#[tokio::test]
async fn storage_credentials_stay_out_of_sql_responses_and_use_private_files() {
    let config = AppConfig::for_test();
    let dir = config.credential_dir.clone();
    let app = build_app(config).await.unwrap();
    let (status, created) = call(&app,"POST","/api/settings/storage-backends",json!({"name":"private credential fixture","provider":"s3-compatible","endpoint":"https://storage.example.com","region":"us-east-1","bucket":"credential-test-bucket","prefix":"test","credentialRef":"env://MISSING_FIXTURE"})).await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["backend"]["id"].as_str().unwrap();
    let (status, stored) = call(
        &app,
        "POST",
        &format!("/api/settings/storage-backends/{id}/credentials"),
        json!({"accessKeyId":"fixture-access-only", "secretAccessKey":"fixture-private-only"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stored["contentReturned"], false);
    assert!(!stored.to_string().contains("fixture-private-only"));
    let reference = stored["credentialRef"].as_str().unwrap();
    let credential = storage_credentials::read(&dir, reference).unwrap();
    assert_eq!(credential.secret_access_key, "fixture-private-only");
    let (_, bootstrap) = call(&app, "GET", "/api/bootstrap", json!({})).await;
    assert!(!bootstrap.to_string().contains("fixture-private-only"));
    assert!(!bootstrap.to_string().contains("fixture-access-only"));
    assert!(storage_credentials::read(&dir, "managed-storage://../../bad").is_none());
}

#[test]
fn s3_listing_parameters_are_part_of_the_signed_query() {
    let mut storage = ObjectStorageConfig::for_test();
    storage.provider = "s3-compatible".into();
    storage.endpoint = "https://storage.example.com".into();
    let signed = storage
        .presign_list("Camera clips/", 32, &[("continuation-token", "a+/=")])
        .unwrap();
    let url = Url::parse(&signed).unwrap();
    assert_eq!(url.path(), "/test/");
    let params: HashMap<_, _> = url.query_pairs().collect();
    assert_eq!(params["prefix"], "Camera clips/");
    assert_eq!(params["list-type"], "2");
    assert_eq!(params["encoding-type"], "url");
    assert_eq!(params["max-keys"], "32");
    assert_eq!(params["continuation-token"], "a+/=");
    let changed = storage
        .presign_list("Different clips/", 32, &[("continuation-token", "a+/=")])
        .unwrap();
    let changed = Url::parse(&changed).unwrap();
    assert_ne!(
        params["X-Amz-Signature"],
        changed
            .query_pairs()
            .find(|(k, _)| k == "X-Amz-Signature")
            .unwrap()
            .1
    );
    assert!(params.contains_key("X-Amz-Signature"));
    assert!(!signed.contains("test-secret"));
}

#[test]
fn image_pull_credentials_are_names_only() {
    assert_eq!(
        image_pull_secrets(Some(&json!("private-registry, team.registry"))).unwrap(),
        vec!["private-registry", "team.registry"]
    );
    for value in [
        json!(["../other/secret"]),
        json!({"token":"secret"}),
        json!(["UpperCase"]),
        json!([null]),
    ] {
        assert!(image_pull_secrets(Some(&value)).is_err());
    }
}

async fn call(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn hand_pose_case_uses_explicit_resource_and_preserves_honest_preflight() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (resource_status, resource) = call(&app, "POST", "/api/resources", json!({"name":"\u{5317}\u{4eac}\u{6267}\u{884c}\u{96c6}\u{7fa4}","resourceType":"kubernetes_cluster","namespace":"openphysicalai","credentialRef":"env://K8S_TEST"})).await;
    assert_eq!(resource_status, StatusCode::CREATED);
    let (status, answer) = call(&app, "POST", "/api/assistants/data/chat", json!({"message":"\u{5728}\u{5317}\u{4eac}\u{6267}\u{884c}\u{96c6}\u{7fa4}\u{4e0a}\u{505a}\u{624b}\u{90e8}\u{4f4d}\u{59ff}\u{62bd}\u{53d6}", "context":{"selectedItemId":"ds-warehouse"}})).await;
    assert_eq!(status, StatusCode::OK);
    let mut draft = answer["answer"]["pipelineDraft"].clone();
    assert_eq!(draft["template"], "model-inference");
    assert_eq!(draft["modelSpec"]["name"], "HaWoR");
    assert_eq!(draft["modelSpec"]["containerImage"], Value::Null);
    assert_eq!(draft["resourceId"], resource["resource"]["id"]);
    let (status, preview) = call(&app, "POST", "/api/data-pipelines/preview", draft.clone()).await;
    assert_eq!(status, StatusCode::OK);
    let preflight = &preview["preview"]["preflight"];
    assert_eq!(preflight["ready"], false);
    assert_eq!(preflight["executed"], false);
    assert_eq!(preflight["sample"]["maxClips"], 1);
    assert!(
        preflight["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["code"] == "model_runtime" && c["status"] == "blocked")
    );
    // Plans can be saved without satisfying live execution requirements; no remote work occurs.
    draft["resourceRequirements"] = json!({});
    let (status, result) = call(&app, "POST", "/api/data-pipelines", draft).await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(result["draft"]["id"].is_string());
    assert!(result.get("run").is_none());
    assert!(result.get("dataset").is_none());
    assert!(
        result["draft"]["codeText"]
            .as_str()
            .unwrap()
            .contains("HaWoR")
    );
    let (_, denied) = call(
        &app,
        "POST",
        "/api/data-pipelines",
        json!({"sourceDatasetId":"missing-output","pipelineName":"invalid","outputName":"invalid"}),
    )
    .await;
    assert!(
        denied["error"]
            .as_str()
            .unwrap()
            .contains("Source dataset not found")
    );
}

#[tokio::test]
async fn namespace_preparation_rejects_wrong_resource_type_without_remote_commands() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (_, resource) = call(&app, "POST", "/api/resources", json!({"name":"SSH fixture","resourceType":"ssh_machine","host":"test.invalid","username":"qa"})).await;
    let (status, _) = call(
        &app,
        "POST",
        &format!(
            "/api/resources/{}/prepare-execution",
            resource["resource"]["id"].as_str().unwrap()
        ),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn production_database_does_not_seed_demonstration_records() {
    let repository = MetadataRepository::connect("sqlite::memory:", false)
        .await
        .unwrap();
    for kind in ["item", "run", "resource", "policy"] {
        assert!(repository.list(kind).await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn local_mode_rejects_cross_site_simple_post_before_execution() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/runs/run-unknown/actions/start")
                .header("Origin", "https://untrusted.example")
                .header("content-type", "text/plain")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn compare_and_swap_prevents_stale_run_transitions() {
    let repository = MetadataRepository::connect("sqlite::memory:", false)
        .await
        .unwrap();
    let original = json!({"id":"run-cas","status":"queued"});
    repository
        .insert("run", "data", "run-cas", None, &original)
        .await
        .unwrap();
    let next = json!({"id":"run-cas","status":"submitting"});
    assert!(
        repository
            .compare_and_swap_run(&original, &next)
            .await
            .unwrap()
    );
    assert!(
        !repository
            .compare_and_swap_run(&original, &json!({"id":"run-cas","status":"cancelled"}))
            .await
            .unwrap()
    );
    assert_eq!(
        repository.find("run-cas").await.unwrap().unwrap()["status"],
        "submitting"
    );
}

#[tokio::test]
async fn executor_run_is_ready_without_running_and_cancel_is_local_before_submission() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (_,resource)=call(&app,"POST","/api/resources",json!({"name":"No network fixture","resourceType":"ssh_machine","host":"not-a-real-host.invalid","username":"qa"})).await;
    let (status,result)=call(&app,"POST","/api/runs",json!({"type":"data","resourceId":resource["resource"]["id"],"config":{"sourceDatasetId":"ds-warehouse","executor":{"task":"runtime-check"},"sourceSnapshot":{"id":"injected"}}})).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(result["run"]["execution"]["mode"], "ready");
    assert_eq!(
        result["run"]["config"]["sourceSnapshot"]["id"],
        "ds-warehouse"
    );
    let path = format!(
        "/api/runs/{}/actions/cancel",
        result["run"]["id"].as_str().unwrap()
    );
    let (status, cancelled) = call(&app, "POST", &path, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cancelled["run"]["status"], "cancelled");
    assert_eq!(cancelled["run"]["execution"]["submitted"], false);
}

#[tokio::test]
async fn gateway_configuration_is_explicit_validated_and_frozen_per_run() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (_, ssh) = call(&app, "POST", "/api/resources", json!({"name":"\u{7f51}\u{5173}\u{6d4b}\u{8bd5}\u{673a}","resourceType":"ssh_machine","host":"gateway.invalid","username":"qa"})).await;
    let gateway_id = ssh["resource"]["id"].as_str().unwrap();
    let mut cluster_body = json!({"name":"\u{6d4b}\u{8bd5}\u{96c6}\u{7fa4}","resourceType":"kubernetes_cluster","credentialRef":"file:///no-live-kubeconfig","namespace":"default"});
    let (_, direct) = call(&app, "POST", "/api/resources", cluster_body.clone()).await;
    let cluster_id = direct["resource"]["id"].as_str().unwrap();
    assert!(direct["resource"]["connection"]["sshGatewayResourceId"].is_null());
    let resource_path = format!("/api/resources/{cluster_id}");
    for invalid in ["resource-absent", cluster_id] {
        cluster_body["sshGatewayResourceId"] = json!(invalid);
        assert_eq!(
            call(&app, "PATCH", &resource_path, cluster_body.clone())
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
    }
    cluster_body["sshGatewayResourceId"] = json!(gateway_id);
    assert_eq!(
        call(&app, "PATCH", &resource_path, cluster_body.clone())
            .await
            .0,
        StatusCode::OK
    );
    let gateway_path = format!("/api/resources/{gateway_id}");
    assert_eq!(
        call(&app, "DELETE", &gateway_path, json!({})).await.0,
        StatusCode::CONFLICT
    );
    // Omission in an edit preserves the user's explicit gateway selection.
    cluster_body
        .as_object_mut()
        .unwrap()
        .remove("sshGatewayResourceId");
    let (_, unchanged) = call(&app, "PATCH", &resource_path, cluster_body.clone()).await;
    assert_eq!(
        unchanged["resource"]["connection"]["sshGatewayResourceId"],
        gateway_id
    );
    let (status, created) = call(&app, "POST", "/api/runs", json!({"type":"data","resourceId":cluster_id,"config":{"sourceDatasetId":"ds-warehouse","executor":{"task":"runtime-check"}}})).await;
    assert_eq!(status, StatusCode::CREATED);
    let run = &created["run"];
    assert_eq!(run["execution"]["gatewaySnapshot"]["id"], gateway_id);
    assert_eq!(
        run["execution"]["gatewaySnapshot"]["credentialRef"],
        "ssh-config://default"
    );
    assert_eq!(run["execution"]["submitted"], false);
    cluster_body["sshGatewayResourceId"] = json!("");
    let (_, cleared) = call(&app, "PATCH", &resource_path, cluster_body).await;
    assert!(cleared["resource"]["connection"]["sshGatewayResourceId"].is_null());
    assert_eq!(
        call(&app, "DELETE", &gateway_path, json!({})).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&app, "DELETE", &resource_path, json!({})).await.0,
        StatusCode::CONFLICT
    );
    let run_id = run["id"].as_str().unwrap();
    let (_, detail) = call(&app, "GET", &format!("/api/runs/{run_id}"), json!({})).await;
    assert_eq!(
        detail["run"]["execution"]["gatewaySnapshot"]["id"],
        gateway_id
    );
    assert_eq!(
        call(
            &app,
            "POST",
            &format!("/api/runs/{run_id}/actions/cancel"),
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, "DELETE", &gateway_path, json!({})).await.0,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, "DELETE", &resource_path, json!({})).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn assistant_execution_draft_requires_a_unique_resource_and_never_submits() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let message = json!({"message":"\u{5bf9}\u{5ba4}\u{5185}\u{4ed3}\u{5e93}\u{884c}\u{8f66}\u{8fdb}\u{884c}\u{8fd0}\u{884c}\u{73af}\u{5883}\u{9a8c}\u{8bc1}"});
    assert_eq!(
        call(&app, "POST", "/api/assistants/data/chat", message)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (_,resource)=call(&app,"POST","/api/resources",json!({"name":"\u{552f}\u{4e00}\u{9a8c}\u{6536}\u{5f00}\u{53d1}\u{673a}","resourceType":"ssh_machine","host":"qa.invalid","username":"qa"})).await;
    let before = call(&app, "GET", "/api/runs", json!({})).await.1;
    let (status, result) = call(
        &app,
        "POST",
        "/api/assistants/data/chat",
        json!({"message":"For Indoor warehouse driving \u{5728}\u{552f}\u{4e00}\u{9a8c}\u{6536}\u{5f00}\u{53d1}\u{673a}\u{8fdb}\u{884c}\u{8fd0}\u{884c}\u{73af}\u{5883}\u{9a8c}\u{8bc1}"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["answer"]["operationDraft"]["kind"], "execution_run");
    assert_eq!(
        result["answer"]["operationDraft"]["payload"]["resourceId"],
        resource["resource"]["id"]
    );
    assert_eq!(call(&app, "GET", "/api/runs", json!({})).await.1, before);
}

#[tokio::test]
async fn bundle_failure_rolls_back_across_dataset_and_entity_tables() {
    let repository = MetadataRepository::connect("sqlite::memory:", false)
        .await
        .unwrap();
    let original = json!({"id":"ds-existing","name":"Original","version":"v1"});
    repository
        .insert("item", "data", "ds-existing", None, &original)
        .await
        .unwrap();
    let run = json!({"id":"run-rollback","status":"queued"});
    let new_dataset = json!({"id":"ds-rollback","name":"Must roll back","version":"v1"});
    assert!(
        repository
            .insert_bundle(&[
                ("run", "data", &run),
                ("item", "data", &new_dataset),
                ("item", "data", &original),
            ])
            .await
            .is_err()
    );
    assert!(repository.find("run-rollback").await.unwrap().is_none());
    assert!(
        repository
            .find_in_center("ds-rollback", "item", "data")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        repository.list_center("item", "data").await.unwrap().len(),
        1
    );
}

#[test]
fn metadata_edits_preserve_reader_extensions_and_invalidate_changed_content() {
    let original = domain::normalize_dataset_metadata(json!({
        "id":"ds-custom","name":"Custom","sourceUri":"s3://bucket/original/",
        "nativeFormat":"HDF5","howToRead":"Read timestamps in microseconds",
        "profile":{
            "readerSpec":{"instructions":"Read timestamps in microseconds","readers":[{"type":"hdf5","options":{"timestampKey":"t_us"}}]},
            "indexes":{"sampleIndexUri":"s3://bucket/index.parquet"},
            "validation":{"status":"validated","evidence":[{"runId":"run-previous"}]},
            "evidence":{"documentation":["https://example.org/spec"]}
        }
    }));
    let mut renamed = original.clone();
    renamed["name"] = json!("Renamed");
    let renamed = domain::refresh_dataset_profile(&original, renamed);
    assert_eq!(renamed["profile"], original["profile"]);
    let mut moved = renamed.clone();
    moved["sourceUri"] = json!("s3://bucket/new/");
    let moved = domain::refresh_dataset_profile(&renamed, moved);
    assert_eq!(moved["profile"]["validation"]["status"], "not_validated");
    assert_eq!(
        moved["profile"]["validation"]["evidence"],
        original["profile"]["validation"]["evidence"]
    );
    assert_eq!(moved["profile"]["indexes"], original["profile"]["indexes"]);
    assert_eq!(moved["profile"]["readerSpec"]["readers"], json!([]));
    assert_eq!(moved["profile"]["source"]["uri"], "s3://bucket/new/");
    assert_eq!(moved["profile"]["indexesStale"], true);
}

#[tokio::test]
async fn run_bound_dataset_requires_revision_and_revision_preserves_context() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (_, original)=call(&app,"POST","/api/centers/data/items",json!({"name":"Revision QA","sourceUri":"s3://bucket/source/","description":"## Read\n\nRead synchronized HDF5 episodes."})).await;
    let id = original["item"]["id"].as_str().unwrap();
    let key = dataset_model::reference(&original["item"]);
    let path = format!("/api/centers/data/items/{key}");
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/runs",
            json!({"type":"data","config":{"sourceDatasetId":key}})
        )
        .await
        .0,
        StatusCode::CREATED
    );
    assert_eq!(
        call(
            &app,
            "PATCH",
            &path,
            json!({"sourceUri":"s3://bucket/changed/"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&app, "PATCH", &path, json!({"lifecycle":"draft"}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &app,
            "PATCH",
            &path,
            json!({"sourceUri":"s3://bucket/changed/"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let (status, revision) = call(
        &app,
        "POST",
        &format!("{path}/versions"),
        json!({"version":"v2"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_ne!(revision["item"]["id"], id);
    assert_eq!(revision["item"]["version"], "v2");
    assert_eq!(
        revision["item"]["description"],
        original["item"]["description"]
    );
    assert!(revision["item"].get("logicalDatasetId").is_none());
    let revision_key = dataset_model::reference(&revision["item"]);
    let (_, graph) = call(
        &app,
        "GET",
        &format!("/api/datasets/{revision_key}/lineage"),
        json!({}),
    )
    .await;
    assert!(graph.to_string().contains(&key));
    assert_eq!(
        call(
            &app,
            "PATCH",
            &format!("/api/centers/data/items/{revision_key}"),
            json!({"sourceUri":"s3://bucket/changed/"})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, "GET", &path, json!({})).await.1["item"]["sourceUri"],
        "s3://bucket/source/"
    );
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
}

#[tokio::test]
async fn plan_checks_do_not_fabricate_results_or_accept_unverified_preview_ids() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    for template in domain::data_pipeline_templates() {
        let (status, response) = call(&app,"POST", "/api/data-pipelines/preview", json!({
            "sourceDatasetId":"ds-warehouse", "template":template["id"], "modelSpec":{"name":"hawor"}
        })).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(response["preview"]["executed"], false);
        assert_eq!(response["preview"]["metrics"], json!({}));
        assert_eq!(response["preview"]["sampleEpisodes"], json!([]));
        assert!(response["preview"]["outputEpisodes"].is_null());
    }
    let before = call(&app, "GET", "/api/data-pipelines", json!({})).await.1;
    let (status, _) = call(&app,"POST", "/api/data-pipelines", json!({
        "sourceDatasetId":"ds-warehouse", "template":"quality-filter", "pipelineName":"QA", "outputName":"QA output", "previewId":"forged"
    })).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        call(&app, "GET", "/api/data-pipelines", json!({})).await.1,
        before
    );
}

#[tokio::test]
async fn assistant_requires_unambiguous_dataset_or_explicit_version_id() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/assistants/data/chat",
            json!({"message":"\u{5904}\u{7406}\u{4e0d}\u{5b58}\u{5728}\u{7684}\u{6570}\u{636e}\u{96c6}"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let mut id = String::new();
    for version in ["v1", "v2"] {
        let (_, response) = call(
            &app,
            "POST",
            "/api/centers/data/items",
            json!({"name":"Duplicate QA","version":version}),
        )
        .await;
        id = response["item"]["id"].as_str().unwrap().to_string();
    }
    for context in [json!({}), json!({"selectedItem":"Duplicate QA"})] {
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/assistants/data/chat",
                json!({"message":"\u{5904}\u{7406} Duplicate QA", "context":context})
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/assistants/data/chat",
            json!({"message":"\u{5904}\u{7406} Duplicate QA", "context":{"selectedItemId":id}})
        )
        .await
        .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn legacy_pipeline_draft_does_not_allocate_output_or_execution() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let before = call(&app, "GET", "/api/bootstrap", json!({})).await.1;
    let (status,response)=call(&app,"POST","/api/data-pipelines",json!({"sourceDatasetId":"ds-warehouse","template":"quality-filter","pipelineName":"QA plan","outputName":"QA result"})).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        response["draft"]["binding"]["sourceDatasetId"],
        "ds-warehouse@763132"
    );
    assert!(response.get("run").is_none());
    assert!(response.get("plannedOutput").is_none());
    let after = call(&app, "GET", "/api/bootstrap", json!({})).await.1;
    assert_eq!(before["items"]["data"], after["items"]["data"]);
    assert_eq!(before["runs"], after["runs"]);
}

#[tokio::test]
async fn repeat_catalog_import_never_overwrites_user_metadata() {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (_, initial) = call(
        &app,
        "POST",
        "/api/open-datasets/oxe-bridge/import",
        json!({}),
    )
    .await;
    let path = format!(
        "/api/centers/data/items/{}",
        initial["item"]["id"].as_str().unwrap()
    );
    let (status, edited) = call(
        &app,
        "PATCH",
        &path,
        json!({"howToRead":"Custom reader recipe with verified timestamps", "status":"\u{5df2}\u{53d1}\u{5e03}"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, repeated) = call(
        &app,
        "POST",
        "/api/open-datasets/oxe-bridge/import",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(repeated["alreadyImported"], true);
    assert_eq!(repeated["item"], edited["item"]);
}

#[test]
fn storage_configuration_does_not_imply_verified_access() {
    let mut backend =
        json!({"id":"storage-qa", "status":"ready", "lastCheckedAt":"2026-09-06T00:00:00Z"});
    sync_storage_resource_profile(&mut backend);
    assert!(backend["profile"]["summary"]["available"].is_null());
    assert!(backend["profile"]["observed"]["capabilities"]["read"].is_null());
    assert_eq!(
        backend["profile"]["observed"]["capabilities"]["verificationStatus"],
        "not_probed"
    );
}
