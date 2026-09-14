//! Engine capabilities are declarations. Only a matching successful run is execution evidence.
use super::*;
use crate::locales::zh_cn;
use sha2::{Digest, Sha256};

pub const ENGINE_SOURCE: &str = include_str!("simulation_engines.json");

pub fn engines() -> Vec<Value> {
    serde_json::from_str::<Value>(ENGINE_SOURCE).expect("engine catalog")["engines"]
        .as_array()
        .unwrap()
        .clone()
}

pub fn engine(id: &str) -> Option<Value> {
    engines().into_iter().find(|e| e["id"] == id)
}

pub fn infer_engine(message: &str) -> &'static str {
    let text = message.to_lowercase();
    if text.contains("genesis") {
        "genesis"
    } else if text.contains("mujoco") || text.contains("mjcf") {
        "mujoco"
    } else {
        "isaac-sim"
    }
}

pub async fn assistant_context(
    state: &AppState,
    message: &str,
    answer: &mut Value,
) -> Result<(), ApiError> {
    let runtimes = runtime_cards(state).await?;
    answer["simulationContext"] = json!({"engines":engines(),"runtimes":runtimes,"trustBoundary":"Capabilities and installed versions are declarations until a matching physics smoke report passes. Smoke tests do not render, replay datasets, train policies or publish datasets."});
    let lower = message.to_lowercase();
    if [zh_cn::HUMANOID, "humanoid", "h1"]
        .iter()
        .any(|w| lower.contains(w))
        && [
            zh_cn::VIDEO,
            zh_cn::CAPTURE,
            zh_cn::GENERATE,
            "video",
            "capture",
        ]
        .iter()
        .any(|w| lower.contains(w))
    {
        answer.as_object_mut().unwrap().remove("operationDraft");
        let candidates: Vec<_> = runtimes
            .iter()
            .filter(|r| r["engineId"] == "isaac-sim" && r["engineVersion"] == "5.1.0")
            .collect();
        let named: Vec<_> = candidates
            .iter()
            .copied()
            .filter(|r| {
                r["name"]
                    .as_str()
                    .is_some_and(|n| lower.contains(&n.to_lowercase()))
            })
            .collect();
        let choices = if named.is_empty() { candidates } else { named };
        if choices.len() != 1 || choices[0]["prerequisites"]["blocked"] == true {
            answer["summary"] = json!(
                "Please specify an Isaac Sim 5.1.0 operating environment and confirm RT Core GPU and operating licences; no automatic licence or other engine selection will be accepted."
            );
            return Ok(());
        }
        let rt = choices[0];
        answer["summary"] = json!(
            "A draft H1 human robotic collection has been produced: official walking strategy, built-in indoor scenes, 5 seconds RGB-D and joint status. Once created, it must be submitted again; only real collection and object rereading can be published."
        );
        answer["operationDraft"] = json!({"id":format!("draft-{}",short_id()),"kind":"execution_run","centerId":"simulation","objectType":"Run","title":"H1 Man-shaped Robot Collection","requiresConfirmation":true,"persisted":false,"payload":{"type":"simulation","name":"Isaac H1 humanoid capture","resourceId":rt["resourceId"],"config":{"simulationRuntimeId":rt["id"],"humanoidCapture":{"durationSeconds":5},"executor":{"task":"isaac-humanoid-capture","timeoutSeconds":600}}}});
        return Ok(());
    }
    let asks_capture = (lower.contains(zh_cn::INDOOR) || lower.contains("indoor"))
        && [
            zh_cn::VIDEO,
            zh_cn::CAPTURE,
            zh_cn::GENERATE,
            "video",
            "capture",
        ]
        .iter()
        .any(|v| lower.contains(v));
    if asks_capture {
        answer.as_object_mut().unwrap().remove("operationDraft");
        let named: Vec<&Value> = runtimes
            .iter()
            .filter(|r| {
                r["name"]
                    .as_str()
                    .is_some_and(|n| !n.is_empty() && lower.contains(&n.to_lowercase()))
            })
            .collect();
        let candidates: Vec<&Value> = if named.is_empty() {
            runtimes
                .iter()
                .filter(|r| r["engineId"] == "mujoco")
                .collect()
        } else {
            named
        };
        if lower.contains("isaac")
            || lower.contains("genesis")
            || candidates.iter().any(|r| r["engineId"] != "mujoco")
        {
            answer["summary"] = json!(
                "The selected engine does not support this capture. The platform will not switch engines automatically."
            );
            answer["proposedAction"] = json!("Select a MuJoCo runtime");
        } else if candidates.len() != 1 {
            answer["summary"] = json!(
                "Configure a MuJoCo runtime or specify its name. The runtime needs MuJoCo, imageio, imageio-ffmpeg, and a supported offscreen renderer."
            );
            answer["proposedAction"] = json!("Select a MuJoCo runtime");
        } else {
            let r = candidates[0];
            answer["summary"] = json!(
                "A draft of the built-in indoor vehicle collection has been generated: 12 seconds, 15 FPS, 0.6 m/s; the differential controller drives the physical vehicle to collect RGB, depth and state. The current template parameters are fixed for this default value and can be adjusted for the collection form. Once created, they need to be submitted again; preview is completed and posted to the data centre."
            );
            answer["proposedAction"] =
                json!("Confirm the creation of an indoor vehicle collection mission");
            answer["operationDraft"] = json!({"id":format!("draft-{}",short_id()),"kind":"execution_run","centerId":"simulation","objectType":"Run","title":"Indoor vehicle video collection","description":r["name"],"requiresConfirmation":true,"persisted":false,"payload":{"type":"simulation","name":"Indoor driving capture","resourceId":r["resourceId"],"config":{"simulationRuntimeId":r["id"],"indoorCapture":{"durationSeconds":12,"speedMps":0.6},"executor":{"task":"indoor-driving-capture","timeoutSeconds":600}}}});
        }
        return Ok(());
    }
    let asks_check = [
        zh_cn::SMOKE,
        "\u{68c0}\u{67e5}\u{73af}\u{5883}",
        "\u{9a8c}\u{8bc1}\u{73af}\u{5883}",
        "\u{7269}\u{7406}\u{68c0}\u{67e5}",
        "smoke",
        "check runtime",
        "verify runtime",
    ]
    .iter()
    .any(|k| lower.contains(k));
    if !asks_check {
        return Ok(());
    }
    let explicitly_named: Vec<&Value> = runtimes
        .iter()
        .filter(|r| {
            r["name"]
                .as_str()
                .is_some_and(|n| !n.is_empty() && lower.contains(&n.to_lowercase()))
        })
        .collect();
    let engine_id = infer_engine(message);
    let explicit_engine = ["isaac", "mujoco", "genesis"]
        .iter()
        .any(|k| lower.contains(k));
    let candidates: Vec<&Value> = if !explicitly_named.is_empty() {
        explicitly_named
    } else {
        runtimes
            .iter()
            .filter(|r| !explicit_engine || r["engineId"] == engine_id)
            .collect()
    };
    answer.as_object_mut().unwrap().remove("operationDraft");
    if candidates.len() != 1 {
        answer["summary"] = json!(
            "Please configure the simulation operating environment and specify an environmental name during the dialogue; no guess will be made about the running target or automatically install the emulator."
        );
        answer["proposedAction"] = json!("Select or Configure a Simulation Operating Environment");
        return Ok(());
    }
    let r = candidates[0];
    answer["summary"] = json!(
        "A draft of a physical smoke test has been generated: an internal free fall scene is executed 120 steps, with a maximum of 600 seconds. No data sets, no rendering, no training data are produced; it is necessary to confirm the creation and re-confirm submission."
    );
    answer["proposedAction"] = json!("Confirm the creation of a physical inspection mission");
    answer["operationDraft"] = json!({"id":format!("draft-{}",short_id()),"kind":"execution_run","centerId":"simulation","objectType":"Run","title":"Physical smoke testing",
        "description":format!("{} · {} {} · {}",r["name"].as_str().unwrap(),r["engineId"].as_str().unwrap(),r["engineVersion"].as_str().unwrap(),r["backend"].as_str().unwrap()),
        "requiresConfirmation":true,"persisted":false,"payload":{"type":"simulation","name":format!("{} · physics smoke",r["name"].as_str().unwrap()),"resourceId":r["resourceId"],"config":{"simulationRuntimeId":r["id"],"executor":{"task":"simulation-smoke","timeoutSeconds":600}}}});
    Ok(())
}

pub fn fingerprint(runtime: &Value) -> String {
    let fields: Map<String, Value> = [
        "engineId",
        "engineVersion",
        "resourceId",
        "backend",
        "pythonExecutable",
        "containerImage",
        "cpu",
        "memoryGiB",
        "gpuCount",
        "acceptIsaacLicense",
    ]
    .into_iter()
    .map(|k| (k.into(), runtime[k].clone()))
    .collect();
    hex::encode(Sha256::digest(Value::Object(fields).to_string()))
}

pub fn executable_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 256
        && !path.split('/').any(|p| p == "..")
        && path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/_.-".contains(&c))
        && path.rsplit('/').next().is_some_and(|p| {
            p == "python.sh" || p == "python" || p == "python3" || p.starts_with("python3.")
        })
}

fn input(body: &Value) -> Result<Value, ApiError> {
    let allowed = [
        "name",
        "engineId",
        "engineVersion",
        "resourceId",
        "backend",
        "pythonExecutable",
        "containerImage",
        "cpu",
        "memoryGiB",
        "gpuCount",
        "acceptIsaacLicense",
        "expectedRevision",
    ];
    if body
        .as_object()
        .is_none_or(|o| o.keys().any(|k| !allowed.contains(&k.as_str())))
    {
        return Err(ApiError::bad_request(
            "Operating environment only accepts declaration fields and does not accept commands, environment variables or vouchers",
        ));
    }
    for k in [
        "name",
        "engineId",
        "engineVersion",
        "resourceId",
        "backend",
        "pythonExecutable",
    ] {
        if body[k]
            .as_str()
            .is_none_or(|v| v.trim().is_empty() || v.len() > 256 || v.chars().any(char::is_control))
        {
            return Err(ApiError::bad_request(format!(
                "{k} must be a non-empty string"
            )));
        }
    }
    let e = engine(body["engineId"].as_str().unwrap())
        .ok_or_else(|| ApiError::bad_request("Unsupported Simulator Engine"))?;
    if !e["backends"].as_array().unwrap().contains(&body["backend"]) {
        return Err(ApiError::bad_request(
            "The adaptor does not support the selected calculation backend",
        ));
    }
    let version = body["engineVersion"].as_str().unwrap();
    let parts: Vec<&str> = version.split('.').collect();
    if !version
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c))
        || parts.len() < 3
        || !parts
            .iter()
            .take(2)
            .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
        || !parts
            .get(2)
            .is_some_and(|p| p.as_bytes().first().is_some_and(u8::is_ascii_digit))
        || (e["id"] == "isaac-sim" && !(version.starts_with("4.5.") || version.starts_with("5.")))
        || (e["id"] == "mujoco" && !version.starts_with("3."))
    {
        return Err(ApiError::bad_request(
            "Please fill in the exact version supported by the adaptor, not accept the last or the range of the version",
        ));
    }
    if !executable_path(body["pythonExecutable"].as_str().unwrap()) {
        return Err(ApiError::bad_request(
            "Python path must be absolute, e. g. /opt/ sim/ bin/ python or /isaac-sim/ python.sh; not carrying parameters",
        ));
    }
    let mut value = body.clone();
    value.as_object_mut().unwrap().remove("expectedRevision");
    if body
        .get("acceptIsaacLicense")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err(ApiError::bad_request(
            "acceptIsaacLicense must have a boolean value",
        ));
    }
    value["acceptIsaacLicense"] = json!(body["acceptIsaacLicense"] == true);
    for (key, default, max) in [("cpu", 2, 64), ("memoryGiB", 8, 256), ("gpuCount", 0, 1)] {
        let n = match value.get(key) {
            Some(v) => v
                .as_u64()
                .ok_or_else(|| ApiError::bad_request(format!("{key} must be integer")))?,
            None => default,
        };
        if n > max || (key != "gpuCount" && n == 0) {
            return Err(ApiError::bad_request(format!("{key} Beyond allowed")));
        }
        value[key] = json!(n);
    }
    let needs_gpu = e["requiresGpu"] == true || body["backend"] == "cuda";
    if needs_gpu && value["gpuCount"] != 1 {
        return Err(ApiError::bad_request(
            "This configuration requires 1 NVIDIA GPU; Isaac Sim even CPU physical progress requires a GPU operating environment",
        ));
    }
    if !needs_gpu && value["gpuCount"] != 0 {
        return Err(ApiError::bad_request(
            "CPU adapter does not need to allocate GPU",
        ));
    }
    if let Some(v) = value.get("containerImage") {
        if !v.is_string() {
            return Err(ApiError::bad_request("containerImage must be stringed"));
        }
    }
    value["containerImage"] = json!(value["containerImage"].as_str().unwrap_or_default());
    Ok(value)
}

async fn resource(state: &AppState, runtime: &Value) -> Result<Value, ApiError> {
    let r = state
        .repository
        .find_in_center(
            runtime["resourceId"].as_str().unwrap_or_default(),
            "item",
            "resource",
        )
        .await?
        .ok_or_else(|| ApiError::bad_request("The bound computing resources do not exist"))?;
    match r["resourceType"].as_str() {
        Some("kubernetes_cluster")
            if !execution_runtime::pinned_image(
                runtime["containerImage"].as_str().unwrap_or_default(),
            ) =>
        {
            return Err(ApiError::bad_request(
                "K8s Operating Environment must configure mirrors containing a genuine dependence and lock @sha256 Summary",
            ));
        }
        Some("ssh_machine")
            if runtime["containerImage"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && !immutable_ssh_image(s)) =>
        {
            return Err(ApiError::bad_request(
                "SSH packagings are required to use the existing fixed summary mirror (registry/image@sha256 or sha256 mirror ID)",
            ));
        }
        Some("ssh_machine" | "kubernetes_cluster") => (),
        _ => {
            return Err(ApiError::bad_request(
                "Simulation operating environment only supports SSH developers or K8s clusters",
            ));
        }
    }
    Ok(r)
}

fn immutable_ssh_image(image: &str) -> bool {
    execution_runtime::pinned_image(image)
        || image
            .strip_prefix("sha256:")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

// A model name is only an eligibility hint; actual rendering is verified by execution.
pub(crate) fn prerequisites(runtime: &Value, target: &Value) -> Value {
    if runtime["engineId"] != "isaac-sim" {
        return json!({"blocked":false,"checks":[]});
    }
    let models = target["capacity"]["gpuModels"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let unsupported = !models.is_empty()
        && models.iter().all(|m| {
            let s = m.as_str().unwrap_or_default().to_uppercase();
            s.split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| ["A30", "A100", "H100", "H200", "V100", "P100"].contains(&word))
        });
    let license = runtime["acceptIsaacLicense"] == true;
    let count_missing =
        target["capacity"]["source"] == "system_probe" && target["capacity"]["gpuCount"] == 0;
    json!({"blocked":unsupported || count_missing || !license,"gpuModels":models,"observedAt":target["discovery"]["lastProbedAt"],"remoteChecked":false,
        "checks":[{"id":"isaac_gpu","status":if unsupported || count_missing {"blocked"} else {"unverified"},"reason":if unsupported {"gpu_without_rt_cores"} else if count_missing {"gpu_not_detected"} else {"actual_rendering_required"}},
        {"id":"isaac_license","status":if license {"passed"} else {"blocked"},"reason":if license {"license_confirmed_telemetry_off"} else {"license_confirmation_required"}}]})
}

pub async fn find_runtime(state: &AppState, id: &str) -> Result<Value, ApiError> {
    state
        .repository
        .find_in_center(id, "simulation_runtime", "simulation")
        .await?
        .ok_or_else(|| ApiError::not_found("Simulation Operating Environment does not exist"))
}

pub(crate) fn evidence_matches(
    runtime: &Value,
    target: &Value,
    gateway: &Value,
    run: &Value,
) -> bool {
    run["config"]["simulationRuntimeId"] == runtime["id"]
        && run["config"]["runtimeFingerprint"] == fingerprint(runtime)
        && target.is_object()
        && run["execution"]["resourceSnapshot"]["connection"] == target["connection"]
        && run["execution"]["resourceSnapshot"]["credentialRef"] == target["credentialRef"]
        && run["execution"]["gatewaySnapshot"]["connection"] == gateway["connection"]
        && run["execution"]["gatewaySnapshot"]["credentialRef"] == gateway["credentialRef"]
        && run["execution"]["spec"]["bundleDigest"] == executor::bundle_digest()
}

pub async fn runtime_cards(state: &AppState) -> Result<Vec<Value>, ApiError> {
    let mut values = state.repository.list("simulation_runtime").await?;
    let runs = state.repository.list_center("run", "simulation").await?;
    for v in &mut values {
        let target = state
            .repository
            .find_in_center(
                v["resourceId"].as_str().unwrap_or_default(),
                "item",
                "resource",
            )
            .await?
            .unwrap_or(Value::Null);
        let gateway = resolve_gateway(
            state,
            target["connection"]["sshGatewayResourceId"]
                .as_str()
                .unwrap_or_default(),
        )
        .await?
        .unwrap_or(Value::Null);
        let matching: Vec<_> = runs
            .iter()
            .filter(|r| evidence_matches(v, &target, &gateway, r))
            .collect();
        v["prerequisites"] = prerequisites(v, &target);
        let last = matching
            .iter()
            .copied()
            .filter(|r| r["config"]["executor"]["task"] == "simulation-smoke")
            .max_by_key(|r| r["createdAt"].as_str().unwrap_or_default());
        v["verification"] = last.map(|r| json!({"runId":r["id"],"status":r["status"],"checkedAt":r["finishedAt"],
            "passed":r["status"] == "completed" && r.pointer("/execution/resultValidation/passed") == Some(&json!(true)),
            "scope":"headless_physics_smoke","report":r.pointer("/execution/result/simulation")}))
            .unwrap_or_else(|| json!({"status":"not_verified","passed":false,"scope":"headless_physics_smoke"}));
        let capture = matching
            .iter()
            .copied()
            .filter(|r| indoor::is_capture_task(&r["config"]["executor"]["task"]))
            .max_by_key(|r| r["createdAt"].as_str().unwrap_or_default());
        v["captureVerification"] = capture.map(|r| {
            let passed = r["status"] == "completed" && r["execution"]["resultValidation"]["passed"] == true
                && indoor::verify_report(&r["execution"]["spec"], &r["execution"]["result"]).is_ok();
            json!({"runId":r["id"],"status":r["status"],"checkedAt":r["finishedAt"],"passed":passed,
                "scope":r["config"]["executor"]["task"],"published":passed && r["publication"]["sha256Verified"] == true,
                "frameCount":r.pointer("/execution/result/capture/manifest/frameCount")})
        }).unwrap_or_else(|| json!({"status":"not_verified","passed":false,"scope":"indoor_driving_capture"}));
    }
    Ok(values)
}

// Read-only configuration checks. Never claim connectivity or install dependencies.
pub async fn readiness(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let runtime = find_runtime(&state, &id).await?;
    let mut checks = vec![
        json!({"id":"engine","status":if runtime["engineId"] == "mujoco" || (runtime["engineId"]=="isaac-sim" && runtime["engineVersion"]=="5.1.0") {"passed"} else {"blocked"}}),
    ];
    let mut route = json!({"driver":"unavailable"});
    match resource(&state, &runtime).await {
        Ok(target) => {
            checks.extend(
                prerequisites(&runtime, &target)["checks"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            );
            checks.push(json!({"id":"resource","status":"passed"}));
            let k8s = target["resourceType"] == "kubernetes_cluster";
            let credential = if k8s {
                resource_probe::resolve_kubeconfig(&target, &state.credential_dir).map(|_| ())
            } else {
                resource_probe::resolve_ssh_credential(&target).map(|_| ())
            };
            checks.push(json!({"id":"credential","status":if credential.is_ok() {"passed"} else {"blocked"}}));
            let gateway_id = target["connection"]["sshGatewayResourceId"]
                .as_str()
                .unwrap_or_default();
            let mut gateway_name = Value::Null;
            if !gateway_id.is_empty() {
                let gateway = resolve_gateway(&state, gateway_id).await?;
                let configured = gateway
                    .as_ref()
                    .is_some_and(|g| resource_probe::resolve_ssh_credential(g).is_ok());
                gateway_name = gateway
                    .as_ref()
                    .map(|g| g["name"].clone())
                    .unwrap_or(Value::Null);
                checks.push(
                    json!({"id":"gateway","status":if configured {"passed"} else {"blocked"}}),
                );
            }
            route = json!({"driver":if k8s {"kubernetes"} else {"ssh"},"resourceName":target["name"],
                "namespace":target["connection"]["namespace"],"gatewayName":gateway_name,
                "image":runtime["containerImage"],"pythonExecutable":runtime["pythonExecutable"],
                "cpu":runtime["cpu"],"memoryGiB":runtime["memoryGiB"],"gpuCount":runtime["gpuCount"]});
        }
        Err(error) if error.status.is_client_error() => {
            checks.push(json!({"id":"resource","status":"blocked"}))
        }
        Err(error) => return Err(error),
    }
    let (storage, backend) = active_object_storage(&state).await?;
    let storage_configured = storage.configured && backend.is_some();
    checks.push(json!({"id":"storage","status":if storage_configured {"passed"} else {"blocked"}}));
    checks.push(json!({"id":"remote","status":"unverified"}));
    let registration_ready = !checks.iter().any(|c| c["status"] == "blocked");
    Ok(Json(
        json!({"runtimeId":id,"registrationReady":registration_ready,"remoteChecked":false,
        "checkedAt":Utc::now().to_rfc3339(),"checks":checks,"route":route,
        "storageName":backend.as_ref().map(|b|b["name"].clone())}),
    ))
}

pub async fn list(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"engines":engines(),"runtimes":runtime_cards(&state).await?}),
    ))
}

pub async fn create(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let mut value = input(&body)?;
    resource(&state, &value).await?;
    let id = format!("simrt-{}", short_id());
    value["id"] = json!(id);
    value["createdAt"] = json!(Utc::now().to_rfc3339());
    value["updatedAt"] = value["createdAt"].clone();
    value["fingerprint"] = json!(fingerprint(&value));
    state
        .repository
        .insert("simulation_runtime", "simulation", &id, None, &value)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"runtime":find_runtime(&state, &id).await?})),
    ))
}

pub async fn update(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let previous = find_runtime(&state, &id).await?;
    let mut value = input(&body)?;
    resource(&state, &value).await?;
    value["id"] = json!(id);
    value["createdAt"] = previous["createdAt"].clone();
    value["updatedAt"] = json!(Utc::now().to_rfc3339());
    // Older MuJoCo/Genesis files omit this Isaac-only field. Preserve their evidence fingerprint.
    if previous.get("acceptIsaacLicense").is_none()
        && value["engineId"] != "isaac-sim"
        && value["acceptIsaacLicense"] == false
    {
        value.as_object_mut().unwrap().remove("acceptIsaacLicense");
    }
    let next_fingerprint = fingerprint(&value);
    // A metadata edit must preserve the recorded legacy evidence identity.
    value["fingerprint"] =
        if previous["fingerprint"].is_string() && fingerprint(&previous) == next_fingerprint {
            previous["fingerprint"].clone()
        } else {
            json!(next_fingerprint)
        };
    let revision = previous["revision"].as_i64();
    if body.get("expectedRevision").is_some() && body["expectedRevision"].as_i64() != revision {
        return Err(ApiError::conflict("Entity changed; refresh before editing"));
    }
    value["revision"] = previous["revision"].clone();
    state.repository.update(&id, &value).await?;
    Ok(Json(json!({"runtime":find_runtime(&state, &id).await?})))
}

pub async fn delete(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    find_runtime(&state, &id).await?;
    for r in state.repository.list("run").await? {
        if r["config"]["simulationRuntimeId"] == id
            && !matches!(
                r["status"].as_str(),
                Some("completed" | "failed" | "cancelled")
            )
        {
            return Err(ApiError::conflict(format!(
                "The running environment is still quoted in the uncompleted task {}. Cancel the task first",
                r["name"]
            )));
        }
    }
    for d in state.repository.list_center("item", "simulation").await? {
        if d["runtimeId"] == id {
            return Err(ApiError::conflict(format!(
                "Simulation definition {} still refers to this operating environment",
                d["name"]
            )));
        }
    }
    state
        .repository
        .delete_in_center(&id, "simulation_runtime", "simulation")
        .await?;
    Ok(Json(
        json!({"deleted":true,"remoteEnvironmentDeleted":false}),
    ))
}

pub async fn freeze_runtime(
    state: &AppState,
    run: &mut Value,
    resource_id: Option<&str>,
    retry: bool,
) -> Result<(), ApiError> {
    if run["type"] != "simulation" {
        return Err(ApiError::bad_request(
            "Physical simulation must belong to the simulation center.",
        ));
    }
    let id = run["config"]["simulationRuntimeId"]
        .as_str()
        .ok_or_else(|| ApiError::bad_request("We have to bind the simulation environment."))?;
    let scope = module_files::scope("simulation_runtime", "simulation").unwrap();
    let files = state
        .repository
        .module_files
        .as_ref()
        .context("Module files unavailable")?;
    let (runtime, reference) = if retry && run["config"]["runtimeRef"].is_object() {
        let reference = run["config"]["runtimeRef"].clone();
        (files.resolve(scope, id, &reference)?, Some(reference))
    } else if retry && run["config"]["simulationRuntimeSnapshot"]["id"] == id {
        (run["config"]["simulationRuntimeSnapshot"].clone(), None)
    } else {
        let runtime = find_runtime(state, id).await?;
        let reference = files.pin(scope, &runtime)?;
        (runtime, Some(reference))
    };
    let target = resource(state, &runtime).await?;
    if prerequisites(&runtime, &target)["blocked"] == true {
        return Err(ApiError::conflict(
            "Isaac has not met the performance conditions: RT Core is required to have a GPU and clearly confirm the operating licence; see the environment check",
        ));
    }
    if runtime["resourceId"].as_str() != resource_id {
        return Err(ApiError::bad_request(
            "Mission resources must be consistent with the simulation operating environment",
        ));
    }
    if let Some(reference) = reference {
        run["config"]["runtimeRef"] = reference;
    }
    run["config"]["runtimeFingerprint"] = json!(fingerprint(&runtime));
    run["config"]["simulationRuntimeSnapshot"] = runtime;
    // Simulation smoke tests have no dataset input; ignore any forged client snapshot.
    run["config"]
        .as_object_mut()
        .unwrap()
        .remove("sourceSnapshot");
    if run["config"]["sourceDatasetId"].is_string() || run["config"]["datasetId"].is_string() {
        return Err(ApiError::bad_request(
            "Physical smoke tests do not read data sets, do not bind data entry",
        ));
    }
    Ok(())
}

pub async fn check_runtime(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    // Serialize creation for this runtime; task submission remains a separate explicit action.
    let lock = state
        .run_locks
        .lock()
        .await
        .entry(format!("simulation-check:{id}"))
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone();
    let _guard = lock.lock().await;
    let runtime = find_runtime(&state, &id).await?;
    let resource = state
        .repository
        .find_in_center(
            runtime["resourceId"].as_str().unwrap_or_default(),
            "item",
            "resource",
        )
        .await?
        .unwrap_or(Value::Null);
    for run in state.repository.list_center("run", "simulation").await? {
        if run["config"]["simulationRuntimeId"] == id
            && run["config"]["executor"]["task"] == "simulation-smoke"
            && run["config"]["runtimeFingerprint"] == fingerprint(&runtime)
            && run["execution"]["spec"]["bundleDigest"] == executor::bundle_digest()
            && resource.is_object()
            && run["execution"]["resourceSnapshot"]["connection"] == resource["connection"]
            && !matches!(
                run["status"].as_str(),
                Some("completed" | "failed" | "cancelled")
            )
        {
            return Ok(Json(json!({"run":run,"reused":true})));
        }
    }
    let run = create_run_record(&state, &json!({"type":"simulation","name":format!("{} · physics smoke",runtime["name"].as_str().unwrap()),"resourceId":runtime["resourceId"],
        "config":{"simulationRuntimeId":id,"executor":{"task":"simulation-smoke","timeoutSeconds":600}}})).await?;
    Ok(Json(json!({"run":run,"reused":false})))
}

pub async fn definition_checks(state: &AppState, item: &Value) -> Result<Vec<Value>, ApiError> {
    let mut checks = Vec::new();
    let mut add = |id: &str, passed: bool, severity: &str, message: &str| {
        checks
            .push(json!({"id":id,"label":id,"passed":passed,"severity":severity,"message":message}))
    };
    let e = engine(item["simulatorId"].as_str().unwrap_or_default());
    if let Some(e) = e {
        let outputs = string_list(item.get("outputModalities"));
        add(
            "engine_modalities",
            outputs.iter().all(|m| {
                ["State", "Action"].contains(&m.as_str())
                    || e["capabilities"]
                        .as_array()
                        .unwrap()
                        .contains(&json!(m.to_lowercase()))
            }),
            "error",
            "The output mode must meet the engine ' s stated capability; the statement does not represent the platform ' s achieved output",
        );
        if let Some(id) = item["scenarioId"].as_str() {
            if let Some(s) = state
                .repository
                .find_in_center(id, "item", "scenario")
                .await?
            {
                add(
                    "scenario_engine",
                    s["simulatorId"] == item["simulatorId"],
                    "error",
                    "The target engine of the scene has to be consistent with the definition of simulation.",
                );
                for key in ["robotAssetId", "environmentAssetId"] {
                    if let Some(a) = state
                        .repository
                        .find_in_center(s[key].as_str().unwrap_or_default(), "item", "asset")
                        .await?
                    {
                        let format = a["nativeFormat"]
                            .as_str()
                            .unwrap_or_default()
                            .to_uppercase();
                        add(
                            &format!("{key}_format"),
                            e["formats"].as_array().unwrap().contains(&json!(format)),
                            "error",
                            "The original format of the asset is not supported by the target adaptor and is subject to conversion; 3 DGS is not automatically equivalent to the physical collision scene",
                        );
                        let compat = string_list(a.get("compatibility"));
                        add(
                            &format!("{key}_compatibility"),
                            compat.contains(
                                &item["simulatorId"].as_str().unwrap_or_default().to_string(),
                            ),
                            "warning",
                            "Confirm asset coordinates, units, joints, collisions and engine compatibility.",
                        );
                    } else {
                        add(
                            key,
                            false,
                            "error",
                            "The scenario bound asset version does not exist",
                        );
                    }
                }
            }
        }
    }
    add(
        "parallel_envs",
        item["parallelEnvs"]
            .as_u64()
            .is_some_and(|n| (1..=100000).contains(&n)),
        "error",
        "The number of parallel environments must be 1.10,000000 integers",
    );
    if let Some(id) = item["runtimeId"].as_str().filter(|s| !s.is_empty()) {
        if let Ok(runtime) = find_runtime(state, id).await {
            add(
                "runtime_engine",
                runtime["engineId"] == item["simulatorId"],
                "error",
                "Operating an environmental engine must match the simulation definition",
            );
            add(
                "runtime_resource",
                runtime["resourceId"] == item["resourceId"],
                "error",
                "Operating environment must be consistent with computing resources",
            );
        } else {
            add(
                "runtime_exists",
                false,
                "error",
                "Operating environments do not exist",
            );
        }
    } else {
        add(
            "runtime_exists",
            false,
            "warning",
            "Operating environment not bound; plan can still be saved, but scene simulation cannot be executed",
        );
    }
    add(
        "scene_executor",
        false,
        "warning",
        "Only physical smoke testing is currently achieved; scene replaying, rendering collection and data release have not been achieved and registration plans will not operate these capabilities",
    );
    Ok(checks)
}
