//! Versioned H1 rollout, separate from the MuJoCo driving contract.
use super::*;
pub const WORKER: &str = include_str!("isaac_humanoid.py");
pub const FILES: [&str; 6] = [
    "rgb.mp4",
    "depth.npz",
    "telemetry.jsonl",
    "scene.usda",
    "config.json",
    "manifest.json",
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    name: String,
    runtime_id: String,
    duration_seconds: u64,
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
    let run = create_run_record(&state, &json!({"type":"simulation","name":body.name,"resourceId":runtime["resourceId"],"config":{"simulationRuntimeId":body.runtime_id,"humanoidCapture":{"durationSeconds":body.duration_seconds},"executor":{"task":"isaac-humanoid-capture","timeoutSeconds":600}}})).await?;
    Ok(Json(json!({"run":run})))
}

pub async fn freeze(state: &AppState, run: &mut Value) -> Result<(), ApiError> {
    let input = &run["config"]["humanoidCapture"];
    let duration = input["durationSeconds"]
        .as_u64()
        .filter(|v| (5..=10).contains(v))
        .ok_or_else(|| ApiError::bad_request("H1 video duration must be 5-10 seconds"))?;
    if input.as_object().is_none_or(|o| o.len() != 1) {
        return Err(ApiError::bad_request(
            "H1 only accept the internal formula for the length of time",
        ));
    }
    let rt = &run["config"]["simulationRuntimeSnapshot"];
    if rt["engineId"] != "isaac-sim"
        || rt["engineVersion"] != "5.1.0"
        || rt["acceptIsaacLicense"] != true
    {
        return Err(ApiError::bad_request(
            "H1 Collection requires Isaac Sim 5.1.0 and explicit authorization to confirm",
        ));
    }
    let config = json!({"schema":"openphysicalai.humanoid-recipe/v1","scene":{"id":"h1-indoor-walk","version":"1"},"durationSeconds":duration,"fps":25,"physicsHz":200,"width":640,"height":480,"velocityCommand":[0.4,0,0],"robot":"Unitree H1","controller":"H1FlatTerrainPolicy","controllerVersion":"1"});
    run["config"]["captureFingerprint"] = json!(indoor::hash(config.to_string()));
    run["config"]["captureSnapshot"] = config;
    indoor::freeze_storage(state, run).await
}

pub fn verify(spec: &Value, result: &Value) -> anyhow::Result<()> {
    let c = &result["capture"];
    let m = &c["manifest"];
    anyhow::ensure!(
        c["passed"] == true
            && c["uploaded"] == true
            && c["renderingVerified"] == true
            && c["policyExecuted"] == true
            && c["datasetPublished"] == false,
        "H1 Collection report not adopted"
    );
    anyhow::ensure!(
        m["schema"] == "openphysicalai.humanoid-capture/v1"
            && m["runId"] == spec["runId"]
            && m["bundleDigest"] == spec["bundleDigest"]
            && m["captureFingerprint"] == spec["captureFingerprint"]
            && m["engineId"] == "isaac-sim"
            && m["engineVersion"] == "5.1.0"
            && m["engineVersion"] == spec["simulationRuntime"]["engineVersion"],
        "H1 Run source mismatch"
    );
    anyhow::ensure!(
        m["durationSeconds"] == spec["capture"]["durationSeconds"]
            && m["fps"] == 25
            && m["physicsHz"] == 200
            && m["width"] == 640
            && m["height"] == 480
            && m["frameCount"].as_u64()
                == spec["capture"]["durationSeconds"].as_u64().map(|v| v * 25)
            && m["decodedFrameCount"] == m["frameCount"],
        "H1 Video time series mismatch"
    );
    anyhow::ensure!(
        m["sceneId"] == "h1-indoor-walk"
            && m["sceneVersion"] == "1"
            && m["robot"] == "Unitree H1"
            && m["driver"] == "H1FlatTerrainPolicy"
            && m["controllerVersion"] == "1"
            && m["policyExecuted"] == true
            && m["depthUnit"] == "millimeter"
            && m["sceneDependenciesBundled"] == false
            && m["jointNames"].as_array().is_some_and(|v| v.len() == 19),
        "H1 scene or controller mismatch"
    );
    for (key, min) in [
        ("distanceMeters", 0.5),
        ("minFrameStd", 5.0),
        ("minimumBaseHeight", 0.65),
    ] {
        anyhow::ensure!(
            m[key].as_f64().is_some_and(|v| v.is_finite() && v >= min),
            "H1 Movement, standing or image quality not passed"
        );
    }
    let assets = m["policyAssets"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Missing policy source"))?;
    anyhow::ensure!(
        assets.len() == 2
            && assets.iter().all(|a| a["sha256"]
                .as_str()
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|v| v.is_ascii_hexdigit()))
                && a["uri"]
                    .as_str()
                    .is_some_and(|u| u.starts_with("https://omniverse-content-production.s3-us-west-2.amazonaws.com/Assets/Isaac/5.1/Isaac/Samples/Policies/H1_Policies/"))),
        "Policy summary missing"
    );
    indoor::verify_objects(c, &FILES)
}

pub fn verify_telemetry(bytes: &[u8], count: u64) -> anyhow::Result<()> {
    let text = std::str::from_utf8(bytes)?;
    let rows: Vec<_> = text.lines().collect();
    anyhow::ensure!(rows.len() as u64 == count, "H1 Status Frame Error");
    anyhow::ensure!(!rows.is_empty(), "H1 status empty");
    let first: Value = serde_json::from_str(rows[0])?;
    // World.reset() advances the engine before capture begins. Video/relative
    // clocks start at zero; the engine must preserve one nonnegative offset.
    let origin = first["engineTimeSeconds"].as_f64().unwrap_or(f64::NAN)
        - first["timeSeconds"].as_f64().unwrap_or(f64::NAN);
    anyhow::ensure!(
        origin.is_finite() && origin >= 0.,
        "H1 clock starting point invalid"
    );
    for (index, row) in rows.iter().enumerate() {
        let r: Value = serde_json::from_str(row)?;
        anyhow::ensure!(
            r["frame"].as_u64() == Some(index as u64),
            "H1 Status Frame Error"
        );
        for (key, expected) in [
            ("videoPtsSeconds", index as f64 / 25.),
            ("timeSeconds", (index + 1) as f64 / 25.),
            ("engineTimeSeconds", origin + (index + 1) as f64 / 25.),
        ] {
            anyhow::ensure!(
                r[key]
                    .as_f64()
                    .is_some_and(|v| v.is_finite() && (v - expected).abs() < 1e-6),
                "H1 Time does not sync: frame= {index}, field= {key}"
            );
        }
        for (key, len) in [
            ("position", 3),
            ("quaternionWxyz", 4),
            ("jointPositions", 19),
            ("jointVelocities", 19),
            ("jointTargets", 19),
            ("velocityCommand", 3),
        ] {
            anyhow::ensure!(
                r[key]
                    .as_array()
                    .is_some_and(|v| v.len() == len
                        && v.iter().all(|n| n.as_f64().is_some_and(f64::is_finite))),
                "The H1 status is invalid"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn humanoid_report_requires_actual_policy_video_and_complete_objects() {
        let spec = json!({"runId":"run-h1","bundleDigest":"code","captureFingerprint":"recipe","simulationRuntime":{"engineVersion":"5.1.0"},"capture":{"durationSeconds":5}});
        let objects: Map<String, Value> = FILES
            .iter()
            .map(|name| {
                (
                    name.to_string(),
                    json!({"sha256":"a".repeat(64),"sizeBytes":12}),
                )
            })
            .collect();
        let files: Vec<Value> = FILES[..5]
            .iter()
            .map(|name| json!({"path":name,"sha256":"a".repeat(64),"sizeBytes":12}))
            .collect();
        let assets: Vec<Value> = ["h1_policy.pt","h1_env.yaml"].iter().map(|name| json!({"uri":format!("https://omniverse-content-production.s3-us-west-2.amazonaws.com/Assets/Isaac/5.1/Isaac/Samples/Policies/H1_Policies/{name}"),"sha256":"b".repeat(64)})).collect();
        let report = json!({"capture":{"passed":true,"uploaded":true,"renderingVerified":true,"policyExecuted":true,"datasetPublished":false,"objects":objects,"manifest":{
            "schema":"openphysicalai.humanoid-capture/v1","runId":"run-h1","bundleDigest":"code","captureFingerprint":"recipe","engineId":"isaac-sim","engineVersion":"5.1.0",
            "durationSeconds":5,"fps":25,"physicsHz":200,"width":640,"height":480,"frameCount":125,"decodedFrameCount":125,
            "sceneId":"h1-indoor-walk","sceneVersion":"1","robot":"Unitree H1","driver":"H1FlatTerrainPolicy","controllerVersion":"1","policyExecuted":true,"depthUnit":"millimeter","sceneDependenciesBundled":false,"jointNames":vec!["joint";19],"distanceMeters":1.5,"minFrameStd":20,"minimumBaseHeight":1.0,"policyAssets":assets,"files":files}}});
        verify(&spec, &report).unwrap();
        for (path, value) in [
            ("/capture/policyExecuted", json!(false)),
            ("/capture/datasetPublished", json!(true)),
            ("/capture/manifest/engineVersion", json!("6.0.1")),
            ("/capture/manifest/runId", json!("another")),
            ("/capture/manifest/decodedFrameCount", json!(0)),
            ("/capture/manifest/distanceMeters", json!(0)),
            ("/capture/manifest/minimumBaseHeight", json!(0.3)),
            ("/capture/manifest/policyAssets", json!([])),
            ("/capture/objects/scene.usda/sha256", json!("invalid")),
        ] {
            let mut bad = report.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(verify(&spec, &bad).is_err(), "{path}");
        }
    }

    #[test]
    fn humanoid_telemetry_requires_19_joints_and_aligned_clocks() {
        let row = json!({"frame":0,"videoPtsSeconds":0,"timeSeconds":0.04,"engineTimeSeconds":0.04,"position":[0,0,1],"quaternionWxyz":[1,0,0,0],"jointPositions":vec![0;19],"jointVelocities":vec![0;19],"jointTargets":vec![0;19],"velocityCommand":[0.4,0,0]});
        verify_telemetry(row.to_string().as_bytes(), 1).unwrap();
        let mut offset = row.clone();
        offset["engineTimeSeconds"] = json!(0.05);
        verify_telemetry(offset.to_string().as_bytes(), 1).unwrap();
        let mut second = offset.clone();
        second["frame"] = json!(1);
        second["videoPtsSeconds"] = json!(0.04);
        second["timeSeconds"] = json!(0.08);
        second["engineTimeSeconds"] = json!(0.09);
        verify_telemetry(format!("{offset}\n{second}\n").as_bytes(), 2).unwrap();
        second["engineTimeSeconds"] = json!(0.10);
        assert!(verify_telemetry(format!("{offset}\n{second}\n").as_bytes(), 2).is_err());
        assert!(verify_telemetry(row.to_string().as_bytes(), 2).is_err());
        for (field, value) in [
            ("jointPositions", json!([0])),
            ("jointTargets", json!(vec![Value::Null; 19])),
            ("engineTimeSeconds", json!(0)),
            ("videoPtsSeconds", json!(0.04)),
        ] {
            let mut bad = row.clone();
            bad[field] = value;
            assert!(
                verify_telemetry(bad.to_string().as_bytes(), 1).is_err(),
                "{field}"
            );
        }
    }
}
