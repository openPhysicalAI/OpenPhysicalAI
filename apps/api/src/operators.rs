//! Platform-owned capabilities, not executable instructions supplied by assistants or datasets.
use anyhow::{Context, bail};
use serde_json::Value;
use std::sync::LazyLock;

pub const SOURCE: &str = include_str!("operators.json");
static CATALOG: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(SOURCE).expect("operator catalog"));

pub fn catalog() -> Value {
    CATALOG.clone()
}

pub fn find(id: &str) -> anyhow::Result<Value> {
    CATALOG["operators"]
        .as_array()
        .context("invalid catalog")?
        .iter()
        .find(|o| o["id"] == id)
        .cloned()
        .context("This built-in calculator is not supported; model name does not represent implementation capability already available")
}

pub fn timeout(operator: &Value, config: &Value) -> anyhow::Result<u64> {
    let maximum = operator["timeoutSeconds"]
        .as_u64()
        .context("invalid deadline")?;
    let seconds = match config.get("timeoutSeconds") {
        None => maximum,
        Some(v) => v.as_u64().context("TimeoutSeconds must be integer")?,
    };
    if !(5..=maximum).contains(&seconds) {
        bail!("TimeoutSeconds must be between 5. = {maximum} seconds");
    }
    Ok(seconds)
}

pub fn validate_input(operator: &Value, dataset: &Value) -> anyhow::Result<()> {
    if operator["inputAccess"] == "none" {
        return Ok(());
    }
    let source = dataset["sourceUri"]
        .as_str()
        .context("Missing input path")?;
    let scheme = if source.starts_with('/') {
        "absolute_path".to_string()
    } else {
        let uri = url::Url::parse(source).context("Invalid input URI")?;
        if uri.scheme() == "file" && uri.host_str().is_some_and(|host| !host.is_empty()) {
            bail!("The local directory operator rejects remote file:// hosts");
        }
        uri.scheme().to_string()
    };
    if !operator["inputSchemes"]
        .as_array()
        .is_some_and(|schemes| schemes.contains(&Value::String(scheme)))
    {
        bail!(
            "Type of input path not in conformity with the algorithm; object storage cannot be considered a local directory"
        );
    }
    Ok(())
}

/// Strong success validation is separate from report parsing: failed diagnostics remain inspectable.
pub fn verify_success(spec: &Value, report: &Value) -> anyhow::Result<()> {
    if report["inferenceExecuted"] != (spec["task"] == "isaac-humanoid-capture") {
        bail!("The diagnostic algorithm cannot claim to have implemented model reasoning");
    }
    if !report["python"].as_str().is_some_and(|s| !s.is_empty())
        || !report["system"].as_str().is_some_and(|s| !s.is_empty())
    {
        bail!("Lack of running environment information");
    }
    match spec["operator"]["resultContract"].as_str() {
        Some("lerobot_preparation") => {
            if report["datasetRead"] != true {
                bail!("Training set prepared for unverified access to source data");
            }
            crate::dataset_preparation::verify(spec, report)?;
        }
        Some("humanoid_capture") => {
            if report["datasetRead"] != false || !report["datasetId"].is_null() {
                bail!("H1 Collection without input data set");
            }
            crate::humanoid::verify(spec, report)?;
        }
        Some("indoor_capture") => {
            if report["datasetRead"] != false || !report["datasetId"].is_null() {
                bail!("No data set entered for the collection task");
            }
            crate::indoor::verify(spec, report)?;
        }
        Some("simulation_physics") => {
            let s = &report["simulation"];
            let rt = &spec["simulationRuntime"];
            let position = |key: &str| -> bool {
                s[key].as_array().is_some_and(|a| {
                    a.len() == 3 && a.iter().all(|n| n.as_f64().is_some_and(f64::is_finite))
                })
            };
            if report["datasetRead"] != false
                || !report["datasetId"].is_null()
                || s["schema"] != "openphysicalai.simulation-smoke/v1"
                || s["engineId"] != rt["engineId"]
                || s["engineVersion"] != rt["engineVersion"]
                || s["runtimeId"] != rt["id"]
                || s["runtimeFingerprint"] != spec["runtimeFingerprint"]
                || s["backend"] != rt["backend"]
                || s["steps"] != 120
                || s["passed"] != true
                || s["finiteState"] != true
                || s["scope"] != "headless_physics_smoke"
                || s["scene"] != "builtin_falling_cube"
                || s["timeStepSeconds"]
                    .as_f64()
                    .is_none_or(|t| (t - 1.0 / 120.0).abs() > 1e-9)
                || s["simulatedSeconds"]
                    .as_f64()
                    .is_none_or(|t| (t - 1.0).abs() > 1e-6)
                || (rt["engineId"] != "genesis"
                    && s["observedSimulatedSeconds"]
                        .as_f64()
                        .is_none_or(|t| !t.is_finite() || (t - 1.0).abs() > 0.02))
                || ["renderingVerified", "datasetGenerated", "policyExecuted"]
                    .iter()
                    .any(|k| s[k] != false)
                || !position("initialPosition")
                || !position("finalPosition")
                || s["initialPosition"][2]
                    .as_f64()
                    .is_none_or(|z| (z - 1.0).abs() >= 0.01)
                || s["finalPosition"][2]
                    .as_f64()
                    .is_none_or(|z| !(0.02..0.25).contains(&z))
            {
                bail!(
                    "Simulation reports do not conform to frozen engine versions, operating environment and physical verification contracts"
                );
            }
        }
        Some("runtime") if report["datasetRead"] == false => (),
        Some("directory") => {
            let entries = report["entries"]
                .as_array()
                .context("Synchronising folder")?;
            if report["datasetRead"] != true
                || report["listingLimit"] != 100
                || report["completeListing"] != false
                || entries.len() > 100
                || report["inspection"] != "bounded_directory_listing"
                || entries
                    .iter()
                    .any(|e| !e["name"].as_str().is_some_and(|s| !s.is_empty()))
            {
                bail!("The results of the catalogue check are not in line with the contract.");
            }
        }
        Some("object_access") => {
            let a = &report["dataAccess"];
            if report["datasetRead"] != true
                || a["schema"] != "openphysicalai.dataset-access/v1"
                || a["scope"] != "execution_resource"
                || a["sourceKey"] != spec["accessBinding"]["sourceKey"]
                || !a["sourceKey"].is_string()
                || a["readHttpStatus"] != 206
                || !a["bytesRead"]
                    .as_u64()
                    .is_some_and(|n| (1..=32).contains(&n))
                || !a["headerSha256"]
                    .as_str()
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                || !a["putHttpStatus"]
                    .as_u64()
                    .is_some_and(|n| (200..300).contains(&n))
                || a["getHttpStatus"] != 200
                || a["fullVideoRead"] != false
                || [
                    "inputReadVerified",
                    "outputWriteVerified",
                    "probeObjectRemoved",
                    "passed",
                ]
                .iter()
                .any(|k| a[k] != true)
            {
                bail!(
                    "Storage access report lacks matching input to read, output back or clean up successful evidence"
                );
            }
        }
        Some("hawor_environment") => {
            let h = &report["haworRuntime"];
            let files = h["files"].as_object().context("Lack of model file check")?;
            let modules = h["modules"]
                .as_object()
                .context("Lack of relying inspection")?;
            if report["datasetRead"] != false
                || h["schema"] != "openphysicalai.hawor-runtime/v1"
                || h["inferenceExecuted"] != false
                || h["weightsLoaded"] != false
                || h["cudaAvailable"] != true
                || h["readyForModelValidation"] != true
                || files.len() != 5
                || [
                    "/opt/hawor/app/weights/hawor/checkpoints/hawor.ckpt",
                    "/opt/hawor/app/weights/hawor/checkpoints/infiller.pt",
                    "/opt/hawor/app/_DATA/data/mano/MANO_RIGHT.pkl",
                    "/opt/hawor/app/_DATA/data_left/mano_left/MANO_LEFT.pkl",
                    "/opt/hawor/bin/hawor-native-env",
                ]
                .iter()
                .any(|key| files.get(*key) != Some(&Value::Bool(true)))
                || ["cv2", "numpy", "smplx", "pytorch3d", "boto3"]
                    .iter()
                    .any(|k| modules.get(*k) != Some(&Value::Bool(true)))
            {
                bail!(
                    "HaWoR environment check not passed; unrepresentative reloading or reasoning of documents is successful"
                );
            }
        }
        _ => bail!("Unidentified outcome contract or inconsistent data reading status"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn report() -> Value {
        json!({"python":"3.11", "system":"Linux", "inferenceExecuted":false, "datasetRead":false})
    }

    #[test]
    fn preparation_supports_ssh_and_k8s_without_changing_its_result_contract() {
        let operator = find("lerobot-prepare").unwrap();
        assert_eq!(
            operator["resourceTypes"],
            json!(["ssh_machine", "kubernetes_cluster"])
        );
        assert_eq!(operator["inputAccess"], "scoped_dataset_grants");
        assert_eq!(operator["resultContract"], "lerobot_preparation");
        assert_eq!(operator["domain"], "data_preparation");
        assert_eq!(timeout(&operator, &json!({})).unwrap(), 1800);
    }

    #[test]
    fn runtime_cannot_claim_inference_or_data_access() {
        let spec = json!({"operator":find("runtime-check").unwrap()});
        assert!(verify_success(&spec, &report()).is_ok());
        for field in ["inferenceExecuted", "datasetRead"] {
            let mut result = report();
            result[field] = json!(true);
            assert!(verify_success(&spec, &result).is_err());
        }
        assert!(find("hawor-inference").is_err());
        let directory = find("dataset-inspect").unwrap();
        assert!(validate_input(&directory, &json!({"sourceUri":"s3://bucket/prefix/"})).is_err());
        assert!(validate_input(&directory, &json!({"sourceUri":"file://foreign/data"})).is_err());
        assert!(validate_input(&directory, &json!({"sourceUri":"file:///data/videos"})).is_ok());
        assert!(
            validate_input(
                &find("dataset-access-check").unwrap(),
                &json!({"sourceUri":"s3://bucket/prefix/"})
            )
            .is_ok()
        );
    }

    #[test]
    fn access_success_requires_complete_matching_evidence() {
        let spec = json!({"operator":find("dataset-access-check").unwrap(), "accessBinding":{"sourceKey":"frozen.mp4"}});
        let mut r = report();
        r["datasetRead"] = json!(true);
        r["dataAccess"] = json!({"schema":"openphysicalai.dataset-access/v1", "scope":"execution_resource", "sourceKey":"frozen.mp4", "readHttpStatus":206, "bytesRead":32, "headerSha256":"a".repeat(64), "putHttpStatus":200, "getHttpStatus":200, "fullVideoRead":false, "inputReadVerified":true, "outputWriteVerified":true, "probeObjectRemoved":true, "passed":true});
        assert!(verify_success(&spec, &r).is_ok());
        for (key, invalid) in [
            ("passed", json!(false)),
            ("sourceKey", json!("other.mp4")),
            ("bytesRead", json!(33)),
            ("headerSha256", json!("bad")),
            ("probeObjectRemoved", json!(false)),
            ("readHttpStatus", json!(200)),
            ("outputWriteVerified", json!(false)),
        ] {
            let mut changed = r.clone();
            changed["dataAccess"][key] = invalid;
            assert!(verify_success(&spec, &changed).is_err(), "{key}");
        }
    }

    #[test]
    fn deadlines_and_directory_report_are_bounded() {
        let operator = find("dataset-inspect").unwrap();
        for invalid in [
            json!(0),
            json!(-1),
            json!(121),
            json!(true),
            json!(1.5),
            json!("60"),
        ] {
            assert!(timeout(&operator, &json!({"timeoutSeconds":invalid})).is_err());
        }
        assert_eq!(
            timeout(&operator, &json!({"timeoutSeconds":15})).unwrap(),
            15
        );
        let spec = json!({"operator":operator});
        let mut r = report();
        r["datasetRead"] = json!(true);
        r["entries"] = json!([]);
        r["listingLimit"] = json!(100);
        r["completeListing"] = json!(false);
        r["inspection"] = json!("bounded_directory_listing");
        assert!(verify_success(&spec, &r).is_ok());
        r["entries"] = json!(vec![json!({"name":"file"}); 101]);
        assert!(verify_success(&spec, &r).is_err());
    }
}
