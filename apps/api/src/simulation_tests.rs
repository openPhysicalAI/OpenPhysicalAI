use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use tower::ServiceExt;

#[test]
fn isaac_gpu_and_license_checks_never_equate_gpu_count_with_rendering() {
    let rt = json!({"engineId":"isaac-sim","acceptIsaacLicense":true});
    for model in ["NVIDIA-A30", "NVIDIA H100 80GB", "A100-SXM4"] {
        assert_eq!(
            simulation::prerequisites(&rt, &json!({"capacity":{"gpuModels":[model],"gpuCount":1}}))
                ["blocked"],
            true
        );
    }
    for model in ["NVIDIA L4", "X3C", "NVIDIA RTX 6000"] {
        let p =
            simulation::prerequisites(&rt, &json!({"capacity":{"gpuModels":[model],"gpuCount":1}}));
        assert_eq!(p["blocked"], false);
        assert_eq!(p["checks"][0]["status"], "unverified");
    }
    assert_eq!(
        simulation::prerequisites(&json!({"engineId":"isaac-sim"}), &json!({}))["blocked"],
        true
    );
}

#[tokio::test]
async fn humanoid_runtime_requires_explicit_license_and_preserves_frozen_container() {
    let (app, mut input) = setup().await;
    input["engineId"] = json!("isaac-sim");
    input["engineVersion"] = json!("5.1.0");
    input["gpuCount"] = json!(1);
    input["containerImage"] = json!(format!("sha256:{}", "a".repeat(64)));
    input["pythonExecutable"] = json!("/isaac-sim/python.sh");
    let (s, rt) = call(&app, "POST", "/api/simulation-runtimes", input.clone()).await;
    assert_eq!(s, StatusCode::CREATED, "{rt}");
    let path = format!(
        "/api/simulation-runtimes/{}",
        rt["runtime"]["id"].as_str().unwrap()
    );
    let (s, _) = call(&app, "POST", &format!("{path}/checks"), json!({})).await;
    assert_eq!(s, StatusCode::CONFLICT);
    input["acceptIsaacLicense"] = json!(true);
    call(&app, "PATCH", &path, input.clone()).await;
    call(&app,"POST","/api/settings/storage-backends",json!({"name":"capture fixture","provider":"s3-compatible","endpoint":"http://127.0.0.1:9000","region":"us-east-1","bucket":"test","prefix":"h1-tests","setDefault":true})).await;
    let (_, before) = call(&app, "GET", "/api/centers/data", json!({})).await;
    let (s, result) = call(
        &app,
        "POST",
        "/api/simulation/humanoid-captures",
        json!({"name":"H1 test","runtimeId":rt["runtime"]["id"],"durationSeconds":5}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{result}");
    assert_eq!(
        result["run"]["execution"]["spec"]["simulationRuntime"]["containerImage"],
        input["containerImage"]
    );
    assert_eq!(result["run"]["execution"]["submitted"], false);
    assert_eq!(result["run"]["execution"]["spec"]["capture"]["fps"], 25);
    assert!(result["run"]["publication"].is_null());
    let id = result["run"]["id"].as_str().unwrap();
    let (s, _) = call(
        &app,
        "POST",
        &format!("/api/simulation/captures/{id}/publish"),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (_, after) = call(&app, "GET", "/api/centers/data", json!({})).await;
    assert_eq!(before, after);
    let (_, answer) = call(
        &app,
        "POST",
        "/api/assistants/simulation/chat",
        json!({"message":"\u{751f}\u{6210} H1 \u{4eba}\u{5f62}\u{673a}\u{5668}\u{4eba}\u{89c6}\u{9891}"}),
    )
    .await;
    assert_eq!(
        answer["answer"]["operationDraft"]["payload"]["config"]["executor"]["task"],
        "isaac-humanoid-capture"
    );
}

#[test]
fn runtime_evidence_is_invalidated_by_connection_credentials_gateway_and_code_changes() {
    let runtime = json!({"id":"runtime-test","engineId":"mujoco","engineVersion":"3.3.7"});
    let target =
        json!({"connection":{"namespace":"test"},"credentialRef":"file:///test-kubeconfig"});
    let gateway =
        json!({"connection":{"host":"gateway.test"},"credentialRef":"ssh-config://default"});
    let run = json!({"config":{"simulationRuntimeId":runtime["id"],"runtimeFingerprint":simulation::fingerprint(&runtime)},"execution":{"resourceSnapshot":target,"gatewaySnapshot":gateway,"spec":{"bundleDigest":executor::bundle_digest()}}});
    assert!(simulation::evidence_matches(
        &runtime, &target, &gateway, &run
    ));
    for pointer in [
        "/execution/resourceSnapshot/connection/namespace",
        "/execution/resourceSnapshot/credentialRef",
        "/execution/gatewaySnapshot/connection/host",
        "/execution/gatewaySnapshot/credentialRef",
        "/execution/spec/bundleDigest",
        "/config/runtimeFingerprint",
    ] {
        let mut stale = run.clone();
        *stale.pointer_mut(pointer).unwrap() = json!("changed");
        assert!(
            !simulation::evidence_matches(&runtime, &target, &gateway, &stale),
            "{pointer}"
        );
    }
    assert!(!simulation::evidence_matches(
        &runtime,
        &Value::Null,
        &gateway,
        &run
    ));
    assert!(!simulation::evidence_matches(
        &runtime,
        &target,
        &Value::Null,
        &run
    ));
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
    (
        status,
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap(),
    )
}
async fn setup() -> (Router, Value) {
    let app = build_app(AppConfig::for_test()).await.unwrap();
    let (s, r) = call(&app,"POST","/api/resources",json!({"name":"sim test SSH","resourceType":"ssh_machine","host":"example.invalid","username":"test"})).await;
    assert_eq!(s, StatusCode::CREATED, "{r}");
    let input = json!({"name":"MuJoCo CPU","engineId":"mujoco","engineVersion":"3.3.7","resourceId":r["resource"]["id"],"backend":"cpu","pythonExecutable":"/opt/mujoco/bin/python","cpu":2,"memoryGiB":8,"gpuCount":0});
    (app, input)
}

#[tokio::test]
async fn capture_readiness_is_configuration_only_and_does_not_create_runs() {
    let (app, input) = setup().await;
    let (_, runtime) = call(&app, "POST", "/api/simulation-runtimes", input).await;
    let id = runtime["runtime"]["id"].as_str().unwrap();
    let (_, before) = call(&app, "GET", "/api/bootstrap", json!({})).await;
    let (s, ready) = call(
        &app,
        "GET",
        &format!("/api/simulation-runtimes/{id}/readiness"),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{ready}");
    assert_eq!(ready["registrationReady"], false);
    assert_eq!(ready["remoteChecked"], false);
    assert_eq!(ready["route"]["driver"], "ssh");
    assert!(
        ready["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "storage" && c["status"] == "blocked")
    );
    let (_, storage) = call(&app,"POST","/api/settings/storage-backends",json!({"name":"capture readiness fixture","provider":"s3-compatible","endpoint":"http://127.0.0.1:9000","region":"us-east-1","bucket":"test","prefix":"indoor-tests","setDefault":true})).await;
    assert!(storage["backend"]["id"].is_string(), "{storage}");
    let (_, ready) = call(
        &app,
        "GET",
        &format!("/api/simulation-runtimes/{id}/readiness"),
        json!({}),
    )
    .await;
    assert_eq!(ready["registrationReady"], true, "{ready}");
    assert_eq!(ready["remoteChecked"], false);
    assert!(
        ready["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "remote" && c["status"] == "unverified")
    );
    assert!(!ready.to_string().contains("credentialRef"));
    let (_, after) = call(&app, "GET", "/api/bootstrap", json!({})).await;
    assert_eq!(before["runs"], after["runs"]);
    assert_eq!(
        after["simulationRuntimes"][0]["captureVerification"]["passed"],
        false
    );
    assert_eq!(
        after["simulationRuntimes"][0]["verification"]["passed"],
        false
    );
}

#[tokio::test]
async fn k8s_capture_readiness_requires_local_credentials_and_exposes_no_secret_reference() {
    let (app, mut input) = setup().await;
    let (s, resource) = call(&app, "POST", "/api/resources", json!({"name":"K8s readiness fixture","resourceType":"kubernetes_cluster","apiServer":"https://example.invalid:6443","namespace":"openphysicalai","authMethod":"kubeconfig","credentialRef":"file:///nonexistent-opa-test-kubeconfig"})).await;
    assert_eq!(s, StatusCode::CREATED, "{resource}");
    input["resourceId"] = resource["resource"]["id"].clone();
    input["containerImage"] = json!(format!(
        "example.invalid/simulation@sha256:{}",
        "a".repeat(64)
    ));
    let (s, runtime) = call(&app, "POST", "/api/simulation-runtimes", input).await;
    assert_eq!(s, StatusCode::CREATED, "{runtime}");
    let id = runtime["runtime"]["id"].as_str().unwrap();
    let (s, ready) = call(
        &app,
        "GET",
        &format!("/api/simulation-runtimes/{id}/readiness"),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{ready}");
    assert_eq!(ready["registrationReady"], false);
    assert_eq!(ready["route"]["driver"], "kubernetes");
    assert_eq!(ready["route"]["namespace"], "openphysicalai");
    assert!(
        ready["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "credential" && c["status"] == "blocked")
    );
    assert!(
        !ready
            .to_string()
            .contains("nonexistent-opa-test-kubeconfig")
    );
}

#[tokio::test]
async fn indoor_capture_freezes_recipe_but_never_publishes_before_verified_completion() {
    let (app, input) = setup().await;
    let (s, storage) = call(&app,"POST","/api/settings/storage-backends",json!({"name":"capture fixture","provider":"s3-compatible","endpoint":"http://127.0.0.1:9000","region":"us-east-1","bucket":"test","prefix":"indoor-tests","setDefault":true})).await;
    assert_eq!(s, StatusCode::CREATED, "{storage}");
    let (_, rt) = call(&app, "POST", "/api/simulation-runtimes", input).await;
    let body = json!({"name":"Indoor acceptance","runtimeId":rt["runtime"]["id"],"durationSeconds":12,"speedMps":0.6});
    let (_, before) = call(&app, "GET", "/api/centers/data", json!({})).await;
    let (s, result) = call(
        &app,
        "POST",
        "/api/simulation/indoor-captures",
        body.clone(),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{result}");
    let r = &result["run"];
    assert_eq!(r["execution"]["spec"]["capture"]["scene"]["version"], "1");
    assert_eq!(r["execution"]["spec"]["capture"]["fps"], 15);
    assert_eq!(r["execution"]["submitted"], false);
    assert!(
        r["outputUri"]
            .as_str()
            .unwrap()
            .contains(r["id"].as_str().unwrap())
    );
    assert!(r["execution"]["spec"]["captureGrants"].is_null());
    assert!(r["publication"].is_null());
    for action in ["preview", "publish"] {
        let (s, _) = call(
            &app,
            if action == "preview" { "GET" } else { "POST" },
            &format!(
                "/api/simulation/indoor-captures/{}/{action}",
                r["id"].as_str().unwrap()
            ),
            json!({}),
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT);
    }
    let (_, check) = call(
        &app,
        "POST",
        &format!(
            "/api/simulation-runtimes/{}/checks",
            rt["runtime"]["id"].as_str().unwrap()
        ),
        json!({}),
    )
    .await;
    assert_ne!(check["run"]["id"], r["id"]);
    for (field, value) in [
        ("durationSeconds", json!(31)),
        ("durationSeconds", json!(4)),
        ("speedMps", json!(0)),
        ("speedMps", json!(1)),
        ("command", json!("arbitrary")),
    ] {
        let mut bad = body.clone();
        bad[field] = value;
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/simulation/indoor-captures")
                    .header("content-type", "application/json")
                    .body(Body::from(bad.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(response.status().is_client_error(), "{field}");
    }
    let (_, after) = call(&app, "GET", "/api/centers/data", json!({})).await;
    assert_eq!(before["items"], after["items"]);
}

#[tokio::test]
async fn indoor_assistant_creates_only_explicit_confirmable_draft() {
    let (app, input) = setup().await;
    call(&app, "POST", "/api/simulation-runtimes", input).await;
    let (_, r) = call(
        &app,
        "POST",
        "/api/assistants/simulation/chat",
        json!({"message":"\u{751f}\u{6210}\u{5ba4}\u{5185}\u{884c}\u{8f66}\u{89c6}\u{9891}"}),
    )
    .await;
    let draft = &r["answer"]["operationDraft"];
    assert_eq!(
        draft["payload"]["config"]["executor"]["task"],
        "indoor-driving-capture"
    );
    assert_eq!(draft["requiresConfirmation"], true);
    assert_eq!(draft["persisted"], false);
    let (_, bad) = call(
        &app,
        "POST",
        "/api/assistants/simulation/chat",
        json!({"message":"\u{7528} Genesis \u{751f}\u{6210}\u{5ba4}\u{5185}\u{884c}\u{8f66}\u{89c6}\u{9891}"}),
    )
    .await;
    assert!(bad["answer"]["operationDraft"].is_null());
}

#[test]
fn capture_publication_lineage_requires_verified_matching_output() {
    for task in ["indoor-driving-capture", "isaac-humanoid-capture"] {
        let mut run = json!({"status":"completed","config":{"executor":{"task":task},"outputDatasetId":"published"},"execution":{"resultValidation":{"passed":true}},"publication":{"datasetRef":"published","sha256Verified":true}});
        assert!(lineage::is_publication_verified(&run));
        run["publication"]["datasetRef"] = json!("wrong-output");
        assert!(!lineage::is_publication_verified(&run));
        run["publication"]["datasetRef"] = json!("published");
        run["publication"]["sha256Verified"] = json!(false);
        assert!(!lineage::is_publication_verified(&run));
    }
}

#[tokio::test]
async fn runtime_crud_and_checks_preserve_snapshots_without_dataset_placeholders() {
    let (app, mut input) = setup().await;
    let (_, before) = call(&app, "GET", "/api/centers/data", json!({})).await;
    let (s, r) = call(&app, "POST", "/api/simulation-runtimes", input.clone()).await;
    assert_eq!(s, StatusCode::CREATED, "{r}");
    let id = r["runtime"]["id"].as_str().unwrap();
    let path = format!("/api/simulation-runtimes/{id}");
    let (s, check) = call(&app, "POST", &format!("{path}/checks"), json!({})).await;
    assert_eq!(s, StatusCode::OK, "{check}");
    assert_eq!(check["run"]["execution"]["mode"], "ready");
    assert_eq!(check["run"]["execution"]["submitted"], false);
    assert_eq!(
        check["run"]["execution"]["spec"]["dataset"]["id"],
        Value::Null
    );
    assert!(check["run"]["config"]["sourceSnapshot"].is_null());
    assert!(check["run"]["outputUri"].is_null());
    let (_, repeated) = call(&app, "POST", &format!("{path}/checks"), json!({})).await;
    assert_eq!(repeated["run"]["id"], check["run"]["id"]);
    assert_eq!(repeated["reused"], true);
    let (s, _) = call(&app, "DELETE", &path, json!({})).await;
    assert_eq!(s, StatusCode::CONFLICT);
    input["engineVersion"] = json!("3.3.6");
    let (s, _) = call(&app, "PATCH", &path, input).await;
    assert_eq!(s, StatusCode::OK);
    let (_, frozen) = call(
        &app,
        "GET",
        &format!("/api/runs/{}", check["run"]["id"].as_str().unwrap()),
        json!({}),
    )
    .await;
    assert_eq!(
        frozen["run"]["execution"]["spec"]["simulationRuntime"]["engineVersion"],
        "3.3.7"
    );
    let (_, list) = call(&app, "GET", "/api/simulation-runtimes", json!({})).await;
    assert_eq!(
        list["runtimes"][0]["verification"]["status"],
        "not_verified"
    );
    let (s, cancelled) = call(
        &app,
        "POST",
        &format!(
            "/api/runs/{}/actions/cancel",
            check["run"]["id"].as_str().unwrap()
        ),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{cancelled}");
    assert_eq!(cancelled["run"]["status"], "cancelled");
    let (s, _) = call(&app, "DELETE", &path, json!({})).await;
    assert_eq!(s, StatusCode::OK);
    let (_, after) = call(&app, "GET", "/api/centers/data", json!({})).await;
    assert_eq!(before["items"], after["items"]);
}

#[tokio::test]
async fn runtime_rejects_unsafe_or_inconsistent_configuration() {
    let (app, input) = setup().await;
    for (key, value) in [
        ("command", json!("curl evil")),
        ("pythonExecutable", json!("/bin/sh")),
        ("pythonExecutable", json!("/opt/python;curl")),
        ("engineId", json!("unknown")),
        ("backend", json!("cuda")),
        ("engineVersion", json!("latest")),
        ("engineVersion", json!("3.x.y")),
        ("engineVersion", json!("3.3.x")),
        ("engineVersion", json!("3.3")),
        ("gpuCount", json!(1)),
        ("cpu", json!(0)),
        ("containerImage", json!("image:latest")),
        ("resourceId", json!("missing")),
    ] {
        let mut body = input.clone();
        body[key] = value;
        let (s, _) = call(&app, "POST", "/api/simulation-runtimes", body).await;
        assert!(s.is_client_error(), "{key}: {s}");
    }
    let (_, r) = call(&app, "POST", "/api/simulation-runtimes", input.clone()).await;
    let (s, _) = call(&app,"POST","/api/runs",json!({"type":"simulation","resourceId":"cluster-sim","config":{"simulationRuntimeId":r["runtime"]["id"],"executor":{"task":"simulation-smoke"},"simulationRuntimeSnapshot":{"pythonExecutable":"evil"}}})).await;
    assert!(s.is_client_error());
}

#[tokio::test]
async fn k8s_smoke_pins_image_gpu_command_and_retains_security() {
    let (app, mut input) = setup().await;
    let (_, r) = call(&app,"POST","/api/resources",json!({"name":"sim K8s","resourceType":"kubernetes_cluster","namespace":"test","credentialRef":"env://TEST_KUBE"})).await;
    input["resourceId"] = r["resource"]["id"].clone();
    input["engineId"] = json!("genesis");
    input["engineVersion"] = json!("0.3.3");
    input["backend"] = json!("cuda");
    input["gpuCount"] = json!(1);
    let (s, _) = call(&app, "POST", "/api/simulation-runtimes", input.clone()).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    input["containerImage"] = json!(format!("registry/sim@sha256:{}", "a".repeat(64)));
    let (s, created) = call(&app, "POST", "/api/simulation-runtimes", input.clone()).await;
    assert_eq!(s, StatusCode::CREATED, "{created}");
    let (_, check) = call(
        &app,
        "POST",
        &format!(
            "/api/simulation-runtimes/{}/checks",
            created["runtime"]["id"].as_str().unwrap()
        ),
        json!({}),
    )
    .await;
    let manifest = executor::job_manifest(&check["run"]["execution"]);
    let pod = &manifest["spec"]["template"]["spec"];
    assert_eq!(pod["containers"][0]["image"], input["containerImage"]);
    assert_eq!(
        pod["containers"][0]["command"][0],
        input["pythonExecutable"]
    );
    assert_eq!(
        pod["containers"][0]["resources"]["limits"]["nvidia.com/gpu"],
        1
    );
    assert_eq!(pod["automountServiceAccountToken"], false);
    assert_eq!(
        pod["containers"][0]["securityContext"]["allowPrivilegeEscalation"],
        false
    );
    assert_eq!(
        pod["containers"][0]["securityContext"]["readOnlyRootFilesystem"],
        true
    );
    assert_eq!(manifest["spec"]["activeDeadlineSeconds"], 600);
}

#[test]
fn simulation_report_cannot_claim_rendering_or_other_engine_version() {
    let runtime =
        json!({"id":"simrt-test","engineId":"mujoco","engineVersion":"3.3.7","backend":"cpu"});
    let spec = json!({"simulationRuntime":runtime,"runtimeFingerprint":"fixed","operator":operators::find("simulation-smoke").unwrap()});
    let mut r = json!({"python":"3.11","system":"Linux","inferenceExecuted":false,"datasetRead":false,"datasetId":null,
        "simulation":{"schema":"openphysicalai.simulation-smoke/v1","engineId":"mujoco","engineVersion":"3.3.7","runtimeId":"simrt-test","runtimeFingerprint":"fixed","backend":"cpu","steps":120,"timeStepSeconds":1.0/120.0,"simulatedSeconds":1.0,"scope":"headless_physics_smoke","scene":"builtin_falling_cube","initialPosition":[0,0,1],"finalPosition":[0,0,0.1],"finiteState":true,"passed":true,"renderingVerified":false,"datasetGenerated":false,"policyExecuted":false}});
    r["simulation"]["observedSimulatedSeconds"] = json!(1.0);
    assert!(operators::verify_success(&spec, &r).is_ok());
    for (key, value) in [
        ("engineVersion", json!("other")),
        ("renderingVerified", json!(true)),
        ("steps", json!(0)),
        ("runtimeFingerprint", json!("changed")),
        ("finalPosition", json!([0, 0, 1])),
        ("observedSimulatedSeconds", json!(0)),
        ("observedSimulatedSeconds", Value::Null),
    ] {
        let mut bad = r.clone();
        bad["simulation"][key] = value;
        assert!(operators::verify_success(&spec, &bad).is_err(), "{key}");
    }
}

#[tokio::test]
async fn catalogs_distinguish_adapter_from_verified_environment() {
    let (app, _) = setup().await;
    let (_, result) = call(&app, "GET", "/api/simulation-runtimes", json!({})).await;
    assert_eq!(result["engines"].as_array().unwrap().len(), 3);
    assert_eq!(result["runtimes"], json!([]));
    for e in result["engines"].as_array().unwrap() {
        assert_eq!(e["status"], "adapter_available");
        assert_eq!(
            e["implementedOperations"],
            if e["id"] == "mujoco" {
                json!(["physics_smoke", "indoor_driving_capture"])
            } else if e["id"] == "isaac-sim" {
                json!(["physics_smoke", "humanoid_capture"])
            } else {
                json!(["physics_smoke"])
            }
        );
    }
}

#[tokio::test]
async fn simultaneous_runtime_checks_reuse_one_unsubmitted_run() {
    let (app, input) = setup().await;
    let (_, created) = call(&app, "POST", "/api/simulation-runtimes", input).await;
    let path = format!(
        "/api/simulation-runtimes/{}/checks",
        created["runtime"]["id"].as_str().unwrap()
    );
    let ((status_a, a), (status_b, b)) = tokio::join!(
        call(&app, "POST", &path, json!({})),
        call(&app, "POST", &path, json!({}))
    );
    assert_eq!(status_a, StatusCode::OK);
    assert_eq!(status_b, StatusCode::OK);
    assert_eq!(a["run"]["id"], b["run"]["id"]);
    assert_eq!(a["run"]["execution"]["submitted"], false);
}

#[tokio::test]
async fn assistant_respects_engine_choice_and_requires_unique_runtime() {
    let (app, input) = setup().await;
    let (_, before) = call(&app, "GET", "/api/runs", json!({})).await;
    let (_, answer) = call(
        &app,
        "POST",
        "/api/assistants/simulation/chat",
        json!({"message":"\u{4f7f}\u{7528} Genesis \u{751f}\u{6210}\u{5ba4}\u{5185}\u{884c}\u{8f66}\u{6570}\u{636e}"}),
    )
    .await;
    assert!(answer["answer"]["operationDraft"].is_null());
    assert!(
        answer["answer"]["summary"]
            .as_str()
            .unwrap()
            .contains("will not switch engines automatically")
    );
    let (_, created) = call(&app, "POST", "/api/simulation-runtimes", input.clone()).await;
    let (_, answer) = call(
        &app,
        "POST",
        "/api/assistants/simulation/chat",
        json!({"message":"\u{5bf9} MuJoCo CPU \u{505a}\u{7269}\u{7406}\u{5192}\u{70df}\u{6d4b}\u{8bd5}"}),
    )
    .await;
    assert_eq!(answer["answer"]["operationDraft"]["kind"], "execution_run");
    assert_eq!(
        answer["answer"]["operationDraft"]["payload"]["config"]["simulationRuntimeId"],
        created["runtime"]["id"]
    );
    let (_, after) = call(&app, "GET", "/api/runs", json!({})).await;
    assert_eq!(before, after, "chat must not persist or submit runs");
    let mut other = input.clone();
    other["name"] = json!("Other MuJoCo");
    call(&app, "POST", "/api/simulation-runtimes", other).await;
    let (_, answer) = call(
        &app,
        "POST",
        "/api/assistants/simulation/chat",
        json!({"message":"check runtime mujoco smoke"}),
    )
    .await;
    assert!(
        answer["answer"]["operationDraft"].is_null(),
        "multiple matching runtimes require a choice"
    );
    let (status, _) = call(
        &app,
        "DELETE",
        &format!("/api/resources/{}", input["resourceId"].as_str().unwrap()),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn scenario_compatibility_validation_is_not_execution_evidence() {
    let (app, _) = setup().await;
    let (_, asset) = call(&app,"POST","/api/centers/asset/items",json!({"name":"Gaussian scene","assetType":"3dgs","nativeFormat":"3DGS","sourceUri":"s3://test/scene.ply"})).await;
    let (_, scenario) = call(&app,"POST","/api/centers/scenario/items",json!({"name":"Mismatched scene","simulatorId":"isaac-sim","robotAssetId":asset["item"]["id"],"environmentAssetId":asset["item"]["id"]})).await;
    let (_, definition) = call(&app,"POST","/api/centers/simulation/items",json!({"name":"Invalid MuJoCo plan","simulatorId":"mujoco","scenarioId":scenario["item"]["id"],"episodes":1,"parallelEnvs":1,"outputModalities":["LiDAR"]})).await;
    let path = format!(
        "/api/centers/simulation/items/{}/actions",
        definition["item"]["id"].as_str().unwrap()
    );
    let (_, validated) = call(&app, "POST", &format!("{path}/validate"), json!({})).await;
    assert_eq!(validated["report"]["valid"], false);
    for id in [
        "engine_modalities",
        "scenario_engine",
        "robotAssetId_format",
        "environmentAssetId_format",
    ] {
        assert!(
            validated["report"]["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["id"] == id && c["passed"] == false),
            "{id}"
        );
    }
    let (s, _) = call(&app, "POST", &format!("{path}/launch"), json!({})).await;
    assert_eq!(s, StatusCode::CONFLICT);
}
