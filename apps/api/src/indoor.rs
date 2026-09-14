//! One bounded, versioned driving recipe. Uploaded objects are not a dataset until publication verifies them.
use super::*;
use sha2::{Digest, Sha256};

pub const SCENE: &str = include_str!("indoor_scene.json");
pub const WORKER: &str = include_str!("indoor_capture.py");
pub const FILES: [&str; 6] = [
    "rgb.mp4",
    "depth.npz",
    "telemetry.jsonl",
    "scene.xml",
    "config.json",
    "manifest.json",
];
pub fn scene() -> Value {
    serde_json::from_str(SCENE).expect("indoor scene")
}
pub fn hash(bytes: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(bytes.as_ref()))
}

pub fn is_capture_task(task: &Value) -> bool {
    matches!(
        task.as_str(),
        Some("indoor-driving-capture" | "isaac-humanoid-capture")
    )
}
pub fn verify_report(spec: &Value, result: &Value) -> anyhow::Result<()> {
    if spec["task"] == "isaac-humanoid-capture" {
        humanoid::verify(spec, result)
    } else {
        verify(spec, result)
    }
}
fn files(run: &Value) -> &'static [&'static str] {
    if run["config"]["executor"]["task"] == "isaac-humanoid-capture" {
        &humanoid::FILES
    } else {
        &FILES
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    name: String,
    runtime_id: String,
    duration_seconds: u64,
    speed_mps: f64,
}

pub async fn create(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Request>,
) -> Result<Json<Value>, ApiError> {
    if body.name.trim().is_empty() || body.name.len() > 120 {
        return Err(ApiError::bad_request(
            "Please fill in the task name for up to 120 bytes",
        ));
    }
    let runtime = simulation::find_runtime(&state, &body.runtime_id).await?;
    let run=create_run_record(&state,&json!({"type":"simulation","name":body.name,"resourceId":runtime["resourceId"],"config":{"simulationRuntimeId":body.runtime_id,"indoorCapture":{"durationSeconds":body.duration_seconds,"speedMps":body.speed_mps},"executor":{"task":"indoor-driving-capture","timeoutSeconds":600}}})).await?;
    Ok(Json(json!({"run":run})))
}

pub async fn freeze(state: &AppState, run: &mut Value) -> Result<(), ApiError> {
    let input = &run["config"]["indoorCapture"];
    let duration = input["durationSeconds"]
        .as_u64()
        .filter(|v| (5..=30).contains(v))
        .ok_or_else(|| ApiError::bad_request("The video must be 5-30 seconds long"))?;
    let speed = input["speedMps"]
        .as_f64()
        .filter(|v| v.is_finite() && (0.2..=0.8).contains(v))
        .ok_or_else(|| ApiError::bad_request("Speed must be 0.2-0.8 m/s"))?;
    if input.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !["durationSeconds", "speedMps"].contains(&k.as_str()))
    }) {
        return Err(ApiError::bad_request(
            "Currently only built-in version scenarios are supported, and scripts or custom paths are not accepted",
        ));
    }
    if run["config"]["simulationRuntimeSnapshot"]["engineId"] != "mujoco" {
        return Err(ApiError::bad_request(
            "Indoor car collection is currently only suitable, MujoCo",
        ));
    }
    let capture = json!({"schema":"openphysicalai.indoor-recipe/v1","scene":scene(),"sceneSha256":hash(SCENE),"durationSeconds":duration,"speedMps":speed,"fps":15,"seed":0,"controller":"differential_drive_waypoint_controller","controllerVersion":"1"});
    run["config"]["captureFingerprint"] = json!(hash(capture.to_string()));
    run["config"]["captureSnapshot"] = capture;
    freeze_storage(state, run).await
}

pub async fn freeze_storage(state: &AppState, run: &mut Value) -> Result<(), ApiError> {
    let (storage, backend) = active_object_storage(state).await?;
    if !storage.configured || backend.is_none() {
        return Err(ApiError::conflict(
            "Please first configure and select the writeable default object storage backend",
        ));
    }
    let uri = storage.uri_for(
        "datasets",
        &format!("simulation/{}", run["id"].as_str().unwrap()),
    );
    run["outputUri"] = json!(uri);
    run["storageBackendId"] = backend.as_ref().unwrap()["id"].clone();
    run["config"]["captureStorage"] = json!({"backendId":run["storageBackendId"],"identity":storage.evidence_fingerprint(),"outputUri":uri});
    Ok(())
}

async fn storage(state: &AppState, run: &Value) -> Result<ObjectStorageConfig, ApiError> {
    let b = &run["config"]["captureStorage"];
    let backend = state
        .repository
        .find(b["backendId"].as_str().unwrap_or_default())
        .await?
        .ok_or_else(|| ApiError::conflict("Output storage deleted"))?;
    let s = state.object_storage.with_backend(&backend);
    if !s.configured || b["identity"] != s.evidence_fingerprint() {
        return Err(ApiError::conflict(
            "The frozen storage configuration or document has changed, create a new task",
        ));
    }
    Ok(s)
}
fn key(run: &Value, name: &str) -> Result<String, ApiError> {
    if !files(run).contains(&name) {
        return Err(ApiError::bad_request("Invalid product name"));
    }
    let uri = Url::parse(
        run["config"]["captureStorage"]["outputUri"]
            .as_str()
            .unwrap_or_default(),
    )
    .map_err(|_| ApiError::bad_request("The product URI is invalid"))?;
    Ok(format!(
        "{}{name}",
        percent_encoding::percent_decode_str(uri.path().trim_start_matches('/'))
            .decode_utf8()
            .map_err(|_| ApiError::bad_request("The product path is invalid."))?
    ))
}
pub async fn grant(state: &AppState, run: &Value) -> Result<Value, ApiError> {
    let s = storage(state, run).await?;
    let mut execution = run["execution"].clone();
    let mut grants = Map::new();
    for &name in files(run) {
        let k = key(run, name)?;
        grants.insert(
            name.into(),
            json!({"putUrl":s.presign("PUT",&k,900)?,"getUrl":s.presign("GET",&k,900)?}),
        );
    }
    execution["spec"]["captureGrants"] = Value::Object(grants);
    Ok(execution)
}

pub fn verify(spec: &Value, result: &Value) -> anyhow::Result<()> {
    let c = &result["capture"];
    let m = &c["manifest"];
    let config = &spec["capture"];
    anyhow::ensure!(
        c["passed"] == true
            && c["uploaded"] == true
            && c["renderingVerified"] == true
            && c["datasetPublished"] == false
            && c["policyExecuted"] == false,
        "Collection report not adopted"
    );
    anyhow::ensure!(
        m["schema"] == "openphysicalai.indoor-capture/v1"
            && m["runId"] == spec["runId"]
            && m["bundleDigest"] == spec["bundleDigest"]
            && m["captureFingerprint"] == spec["captureFingerprint"]
            && m["engineId"] == "mujoco"
            && m["engineVersion"] == spec["simulationRuntime"]["engineVersion"],
        "Collecting reports not matched to freezing tasks"
    );
    anyhow::ensure!(
        m["durationSeconds"] == config["durationSeconds"]
            && m["fps"] == 15
            && m["physicsHz"] == 240
            && m["width"] == 480
            && m["height"] == 320
            && m["frameCount"].as_u64() == config["durationSeconds"].as_u64().map(|v| v * 15)
            && m["decodedFrameCount"] == m["frameCount"],
        "Frames, Video Decoding or Time Order Unmatched"
    );
    anyhow::ensure!(
        m["sceneId"] == config["scene"]["id"]
            && m["sceneVersion"] == config["scene"]["version"]
            && m["driver"] == "differential_drive_waypoint_controller"
            && m["controllerVersion"] == "1"
            && m["depthUnit"] == "millimeter"
            && m["camera"] == config["scene"]["camera"]
            && m["collisionCount"] == 0
            && m["distanceMeters"]
                .as_f64()
                .is_some_and(|v| v.is_finite() && v >= 0.5)
            && m["minFrameStd"]
                .as_f64()
                .is_some_and(|v| v.is_finite() && v >= 5.0),
        "Physical motion, collision or image mass not in conformity with contract"
    );
    verify_objects(c, &FILES)
}

pub fn verify_objects(c: &Value, expected_files: &[&str]) -> anyhow::Result<()> {
    let files = c["manifest"]["files"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Lack of inventory of products"))?;
    anyhow::ensure!(
        files.len() == 5 && c["objects"].as_object().is_some_and(|o| o.len() == 6),
        "Wrong number of products"
    );
    for &name in expected_files {
        let object = &c["objects"][name];
        anyhow::ensure!(
            object["sizeBytes"]
                .as_u64()
                .is_some_and(|v| v > 0 && v <= 64 * 1024 * 1024)
                && object["sha256"]
                    .as_str()
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
            "Summary of invalid products"
        );
        if name != "manifest.json" {
            anyhow::ensure!(
                files
                    .iter()
                    .filter(|f| f["path"] == name
                        && f["sha256"] == object["sha256"]
                        && f["sizeBytes"] == object["sizeBytes"])
                    .count()
                    == 1,
                "Mismatch in product inventory summary"
            );
        }
    }
    Ok(())
}

async fn completed(state: &AppState, id: &str) -> Result<Value, ApiError> {
    let run = state
        .repository
        .find_in_center(id, "run", "simulation")
        .await?
        .ok_or_else(|| ApiError::not_found("Mission does not exist."))?;
    if !is_capture_task(&run["config"]["executor"]["task"])
        || run["status"] != "completed"
        || run["execution"]["resultValidation"]["passed"] != true
    {
        return Err(ApiError::conflict(
            "Only collection tasks completed and reported validated can be previewed or published",
        ));
    }
    verify_report(&run["execution"]["spec"], &run["execution"]["result"])
        .map_err(|e| ApiError::conflict(e.to_string()))?;
    Ok(run)
}

fn verify_telemetry(bytes: &[u8], frame_count: u64) -> anyhow::Result<()> {
    let text = std::str::from_utf8(bytes)?;
    let rows: Vec<&str> = text.lines().collect();
    anyhow::ensure!(rows.len() as u64 == frame_count, "Status frame mismatch");
    for (frame, row) in rows.iter().enumerate() {
        let r: Value = serde_json::from_str(row)?;
        anyhow::ensure!(
            r["frame"].as_u64() == Some(frame as u64),
            "Status frame serial number does not match"
        );
        for (field, expected) in [
            ("videoPtsSeconds", frame as f64 / 15.0),
            ("timeSeconds", (frame + 1) as f64 / 15.0),
            ("engineTimeSeconds", 0.5 + (frame + 1) as f64 / 15.0),
        ] {
            anyhow::ensure!(
                r[field]
                    .as_f64()
                    .is_some_and(|v| v.is_finite() && (v - expected).abs() < 1e-7),
                "Status Timetamp Not Match"
            );
        }
        for (field, size) in [
            ("position", 3),
            ("quaternionWxyz", 4),
            ("wheelVelocityTargets", 2),
            ("cameraPosition", 3),
            ("cameraRotationRowMajor", 9),
        ] {
            anyhow::ensure!(
                r[field]
                    .as_array()
                    .is_some_and(|a| a.len() == size
                        && a.iter().all(|v| v.as_f64().is_some_and(f64::is_finite))),
                "Invalid state dimension or value"
            );
        }
    }
    Ok(())
}

pub async fn preview(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    plugins::ensure_enabled(&state, "builtin.video").await?;
    let run = completed(&state, &id).await?;
    let s = storage(&state, &run).await?;
    Ok(Json(
        json!({"url":s.presign("GET",&key(&run,"rgb.mp4")?,300)?,"expiresIn":300,"manifest":run["execution"]["result"]["capture"]["manifest"],"datasetRef":run["publication"]["datasetRef"]}),
    ))
}

pub async fn publish(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let run = completed(&state, &id).await?;
    if run["publication"]["datasetRef"].is_string() {
        return Ok(Json(json!({"run":run,"reused":true})));
    }
    let s = storage(&state, &run).await?;
    let c = &run["execution"]["result"]["capture"];
    // Read back each bounded object from the frozen backend. Never accept a caller's manifest or URL.
    for &name in files(&run) {
        let expected = &c["objects"][name];
        let (status, bytes) = storage_access::request_bounded(
            s.presign("GET", &key(&run, name)?, 300)?,
            "GET",
            None,
            None,
            64 * 1024 * 1024,
        )
        .await
        .map_err(|_| ApiError::conflict(format!("Failed to read the product back: {name}")))?;
        if status != 200
            || bytes.len() as u64 != expected["sizeBytes"].as_u64().unwrap_or(0)
            || hash(&bytes) != expected["sha256"].as_str().unwrap_or_default()
        {
            return Err(ApiError::conflict(format!(
                "Missing products or inconsistencies in summary: {name}, unpublished data set"
            )));
        }
        if name == "manifest.json"
            && serde_json::from_slice::<Value>(&bytes).ok().as_ref() != Some(&c["manifest"])
        {
            return Err(ApiError::conflict(
                "Remote Manifest does not match running reports",
            ));
        }
        if name == "rgb.mp4" && bytes.get(4..8) != Some(b"ftyp") {
            return Err(ApiError::conflict("Video format invalid"));
        }
        if name == "config.json"
            && serde_json::from_slice::<Value>(&bytes).ok().as_ref()
                != Some(&run["config"]["captureSnapshot"])
        {
            return Err(ApiError::conflict(
                "The configuration of the product is not consistent with the freezing scene.",
            ));
        }
        if name == "telemetry.jsonl" {
            let count = c["manifest"]["frameCount"].as_u64().unwrap_or(0);
            let verification = if run["config"]["executor"]["task"] == "isaac-humanoid-capture" {
                humanoid::verify_telemetry(&bytes, count)
            } else {
                verify_telemetry(&bytes, count)
            };
            verification.map_err(|e| {
                ApiError::conflict(format!("Status product verification failed: {e}"))
            })?;
        }
    }
    let now = Utc::now().to_rfc3339();
    let mut dataset = dataset_model::normalize(
        json!({"id":Uuid::new_v4().to_string(),"version":"v1","name":format!("{} · Indoor driving",run["name"].as_str().unwrap_or("Simulation")),"lifecycle":"published","sourceUri":run["outputUri"],"storageBackendId":run["storageBackendId"],"tags":["simulation","indoor-driving","mujoco","rgb-depth"],"description":format!("# Indoor driving capture \n \n Real MujoCo Physical Simulation Synthesis Data, not real data collection. \n \n - Body: Internal differential chassis v1; scene: indor-drivining-room v1, metre, Z-up. \n - controllers: path point tracking, wheel speed implementers, not learning strategy or only photo-motorization. \n - An Episode, {} sec; RGB 480 x 320 / 15 FPS; depth_mm in Depth NPZ is uint16 mm. \n - telemetry.jsonl, a frame for each line, which consists of a simulation of time, position, four-digit wxyz, wheel speed target, camera position. \n - Read video: Standard MP4 player; read depth: Numpy.load ('depth.npz') [`depth_mm']; index and calibration see section.json. \n - Limitations: Proceduralized and simplified warehouses do not contain SLAM, real sensor noise or tactical training. \n - Run: {} ; all objects return to and verify SHA-256 when they are published.",c["manifest"]["durationSeconds"],id),"artifacts":{"manifest":{"uri":format!("{}manifest.json",run["outputUri"].as_str().unwrap()),"sha256":c["objects"]["manifest.json"]["sha256"]},"simulationCapture":{"runId":id,"sceneId":"indoor-driving-room","sceneVersion":"1","previewPath":"rgb.mp4"}},"createdAt":now,"updatedAt":now}),
    );
    if run["config"]["executor"]["task"] == "isaac-humanoid-capture" {
        dataset["name"] = json!(format!(
            "{} · H1 humanoid",
            run["name"].as_str().unwrap_or("Simulation")
        ));
        dataset["tags"] = json!([
            "simulation",
            "humanoid",
            "isaac-sim",
            "rgb-depth",
            "Unitree-H1"
        ]);
        dataset["description"] = json!(format!(
            "# Isaac Sim H1 humanoid capture\n\nSynthetic data from Isaac Sim 5.1.0, not real-world footage. Unitree H1 is driven by NVIDIA's H1FlatTerrainPolicy (learned locomotion policy), not position-keyframe animation.\n\n- One episode, {} seconds, 640×480 RGB at 25 FPS; physics 200 Hz.\n- depth.npz: uint16 millimeters, zero means invalid/background.\n- telemetry.jsonl: frame ID, simulation time, base pose (quaternion wxyz), 19 joint positions/velocities/targets and velocity command.\n- Fixed observer camera; intrinsics, joint names, policy file hashes and source URLs in manifest.json.\n- scene.usda references official NVIDIA assets; dependencies are NOT bundled. This is a versioned built-in template, not arbitrary scene import or policy training.\n- Run {}. All six published objects were independently read back and SHA-256 checked.",
            c["manifest"]["durationSeconds"], id
        ));
        dataset["artifacts"]["simulationCapture"]["sceneId"] = json!("h1-indoor-walk");
    }
    dataset_model::validate(&dataset)?;
    let mut next = run.clone();
    next["config"]["outputDatasetId"] = json!(dataset_model::reference(&dataset));
    next["publication"] = json!({"datasetRef":dataset_model::reference(&dataset),"datasetVersion":dataset["version"],"verifiedAt":now,"objectCount":6,"sha256Verified":true});
    let mut original = dataset.clone();
    original["provenance"] = json!({"operation":"simulation_capture","simulationRunId":id,"scene":run["config"]["captureSnapshot"]["scene"],"runtimeFingerprint":run["config"]["runtimeFingerprint"],"bundleDigest":run["execution"]["spec"]["bundleDigest"],"verified":true});
    if !state
        .repository
        .publish_simulation_dataset(&run, &next, &original)
        .await?
    {
        return Err(ApiError::conflict(
            "Run log changed, please try again to publish",
        ));
    }
    Ok(Json(json!({"run":next,"dataset":dataset,"reused":false})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Value, Value) {
        let spec = json!({"runId":"run-test","bundleDigest":"bundle","captureFingerprint":"capture","simulationRuntime":{"engineVersion":"3.3.7"},"capture":{"durationSeconds":5,"scene":scene()}});
        let mut objects = Map::new();
        for name in FILES {
            objects.insert(name.into(), json!({"sizeBytes":12,"sha256":"a".repeat(64)}));
        }
        let files: Vec<Value> = FILES[..5]
            .iter()
            .map(|name| json!({"path":name,"sizeBytes":12,"sha256":"a".repeat(64)}))
            .collect();
        let report = json!({"capture":{"passed":true,"uploaded":true,"renderingVerified":true,"datasetPublished":false,"policyExecuted":false,"objects":objects,"manifest":{"schema":"openphysicalai.indoor-capture/v1","runId":"run-test","bundleDigest":"bundle","captureFingerprint":"capture","engineId":"mujoco","engineVersion":"3.3.7","durationSeconds":5,"fps":15,"physicsHz":240,"width":480,"height":320,"frameCount":75,"decodedFrameCount":75,"sceneId":"indoor-driving-room","sceneVersion":"1","driver":"differential_drive_waypoint_controller","controllerVersion":"1","depthUnit":"millimeter","camera":scene()["camera"],"collisionCount":0,"distanceMeters":3,"minFrameStd":20,"files":files}}});
        (spec, report)
    }

    #[test]
    fn capture_report_rejects_wrong_provenance_quality_and_incomplete_objects() {
        let (spec, report) = fixture();
        verify(&spec, &report).unwrap();
        for (path, value) in [
            ("/capture/manifest/runId", json!("run-other")),
            ("/capture/manifest/bundleDigest", json!("other")),
            ("/capture/manifest/engineVersion", json!("3.3.6")),
            ("/capture/manifest/decodedFrameCount", json!(74)),
            ("/capture/manifest/collisionCount", json!(1)),
            ("/capture/manifest/minFrameStd", json!(0)),
            ("/capture/manifest/camera", json!({})),
            ("/capture/objects/rgb.mp4/sha256", json!("invalid")),
            ("/capture/datasetPublished", json!(true)),
            ("/capture/manifest/files", json!([])),
        ] {
            let mut bad = report.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(verify(&spec, &bad).is_err(), "{path}");
        }
    }

    #[test]
    fn telemetry_publication_requires_aligned_clock_and_finite_dimensions() {
        let row = json!({"frame":0,"videoPtsSeconds":0,"timeSeconds":1.0/15.0,"engineTimeSeconds":0.5+1.0/15.0,"position":[0,0,0],"quaternionWxyz":[1,0,0,0],"wheelVelocityTargets":[5,5],"cameraPosition":[0,0,1],"cameraRotationRowMajor":[1,0,0,0,1,0,0,0,1]});
        verify_telemetry(row.to_string().as_bytes(), 1).unwrap();
        assert!(verify_telemetry(row.to_string().as_bytes(), 2).is_err());
        for (key, value) in [
            ("frame", json!(1)),
            ("timeSeconds", json!(0)),
            ("videoPtsSeconds", json!(1)),
            ("position", json!([0, 0])),
            ("cameraRotationRowMajor", json!(vec![Value::Null; 9])),
        ] {
            let mut bad = row.clone();
            bad[key] = value;
            assert!(
                verify_telemetry(bad.to_string().as_bytes(), 1).is_err(),
                "{key}"
            );
        }
    }

    #[tokio::test]
    async fn publication_is_atomic_and_compare_and_swap_prevents_duplicates() {
        let repo = MetadataRepository::connect("sqlite::memory:", false)
            .await
            .unwrap();
        let before = json!({"id":"run-publication","type":"simulation","status":"completed","config":{"executor":{"task":"indoor-driving-capture"}},"execution":{"resultValidation":{"passed":true}}});
        repo.insert("run", "simulation", "run-publication", None, &before)
            .await
            .unwrap();
        let dataset = dataset_model::normalize(
            json!({"id":"data-capture","version":"v1","name":"capture","lifecycle":"published","sourceUri":"s3://test/run/"}),
        );
        let mut next = before.clone();
        next["publication"] =
            json!({"datasetRef":dataset_model::reference(&dataset),"sha256Verified":true});
        assert!(
            repo.publish_simulation_dataset(&before, &next, &dataset)
                .await
                .unwrap()
        );
        assert!(
            !repo
                .publish_simulation_dataset(&before, &next, &dataset)
                .await
                .unwrap()
        );
        assert_eq!(repo.list_center("item", "data").await.unwrap().len(), 1);
        assert_eq!(
            repo.find(before["id"].as_str().unwrap())
                .await
                .unwrap()
                .unwrap()["publication"],
            next["publication"]
        );
        let mut other = before.clone();
        other["id"] = json!("run-other");
        repo.insert("run", "simulation", "run-other", None, &other)
            .await
            .unwrap();
        let mut conflict = other.clone();
        conflict["publication"] = next["publication"].clone();
        assert!(
            repo.publish_simulation_dataset(&other, &conflict, &dataset)
                .await
                .is_err()
        );
        assert!(repo.find("run-other").await.unwrap().unwrap()["publication"].is_null());
    }
}
