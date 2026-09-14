//! Read-only readiness checks. A plan is never evidence of data access or inference.
use super::*;

pub(crate) fn sample_limits(body: &Value) -> Result<Value, ApiError> {
    let sample = body.get("sample").cloned().unwrap_or_else(|| json!({}));
    if !sample.is_object() {
        return Err(ApiError::bad_request("sample must be an object"));
    }
    let mut limits = json!({});
    for (key, default, max) in [
        ("maxClips", 1, 10),
        ("maxSeconds", 10, 60),
        ("maxFrames", 300, 1800),
        ("maxBytes", 536870912, 2147483648),
    ] {
        let number = match sample.get(key) {
            None => default,
            Some(value) => value
                .as_u64()
                .filter(|n| *n > 0 && *n <= max)
                .ok_or_else(|| ApiError::bad_request(format!("{key} shall be 1. {max} integer")))?,
        };
        limits[key] = json!(number);
    }
    if sample
        .as_object()
        .unwrap()
        .keys()
        .any(|key| limits.get(key).is_none())
    {
        return Err(ApiError::bad_request("sample contains unknown fields"));
    }
    Ok(limits)
}

pub(crate) fn hand_pose_contract() -> Value {
    json!({
        "schema":"openphysicalai.hand-pose/v1", "format":"JSONL + manifest.json",
        "sampleUnit":"video_frame_hand", "requiredFields":["source_object","frame_index","timestamp_ns","handedness","valid","coordinate_frame"],
        "poseFields":["translation","root_rotation_axis_angle","mano_pose_axis_angle","mano_betas"],
        "rules":["Keep the original video PTS, prohibiting the presumed FPS generation time stamp", "left/right separate records; valid = false not available to fill zero attitude impersonations", "Indicates the camera or the world coordinates, axle definition and unit; the measure unknown must be visible", "HaWoR Valid is a valid tag, not a confidence.", "Manual records input version, model version, parameter, object path, bytes and SHA-256; product validation is not released until the derivative collection is validated"],
        "executed":false
    })
}

// A missing explicit binding must not silently switch to the default output bucket.
pub(crate) fn source_backend<'a>(source: &Value, backends: &'a [Value]) -> Option<&'a Value> {
    let uri = url::Url::parse(source["sourceUri"].as_str()?).ok()?;
    if uri.scheme() != "s3" || uri.host_str().is_none() {
        return None;
    }
    let candidates: Vec<_> = backends
        .iter()
        .filter(|b| {
            b["bucket"].as_str() == uri.host_str()
                && b["provider"]
                    .as_str()
                    .and_then(object_storage::provider_uri_scheme)
                    == Some("s3")
                && source["storageBackendId"]
                    .as_str()
                    .is_none_or(|id| b["id"] == id)
        })
        .collect();
    (candidates.len() == 1).then(|| candidates[0])
}

pub(crate) async fn check(
    state: &AppState,
    source: &Value,
    body: &Value,
) -> Result<Value, ApiError> {
    let sample = sample_limits(body)?;
    let evidence = dataset_evidence::current(state, source).await?;
    let mut checks = vec![];
    let mut add = |code: &str, status: &str, message: &str| {
        checks.push(json!({"code":code,"status":status,"message":message}))
    };
    let available = source["lifecycle"] != "archived";
    add(
        "source_version",
        if available { "passed" } else { "blocked" },
        if available {
            "Source version bound (not representing readable data)"
        } else {
            "Source version archived, not as input"
        },
    );
    let backends = state.repository.list("storage_backend").await?;
    let backend = source_backend(source, &backends);
    match backend {
        Some(backend) => {
            add(
                "source_storage",
                "passed",
                "Repository storage backend by source URI protocol, Bucket and binding",
            );
            let configured = state.object_storage.with_backend(backend).configured;
            add(
                "source_credentials",
                if configured { "passed" } else { "blocked" },
                if configured {
                    "run environment parsed voucher; read permissions not yet validated"
                } else {
                    "Could not parse the source storage file; please configure the document reference for this storage backend in the service environment"
                },
            );
        }
        None => add(
            "source_storage",
            "blocked",
            "Source URI does not have a single matching storage backend, please bind the right Bucket with protocol",
        ),
    }
    add(
        "source_read",
        if evidence["sourceFresh"] != true {
            "unverified"
        } else if evidence["status"] == "sample_readable" {
            "passed"
        } else {
            "blocked"
        },
        if evidence["sourceFresh"] != true {
            "No valid read evidence available under current configuration; please perform storage check in the data set preview (valid 15 minutes)"
        } else {
            evidence["message"]
                .as_str()
                .unwrap_or("Input check not passed")
        },
    );
    let (output_storage, output_backend) = active_object_storage(state).await?;
    add(
        "output_credentials",
        if output_storage.configured {
            "passed"
        } else {
            "blocked"
        },
        if output_storage.configured {
            "The output memory file has been decrypted and write permissions still need to be measured"
        } else {
            "Default output memory file not configured"
        },
    );
    add(
        "output_write",
        if evidence["outputFresh"] != true {
            "unverified"
        } else if evidence["outputWrite"]["verified"] == true {
            "passed"
        } else {
            "blocked"
        },
        if evidence["outputFresh"] != true {
            "Output configuration lacks valid written evidence; please perform dataset storage check"
        } else if evidence["outputWrite"]["verified"] == true {
            "Service completed write-and-readback of the default output path small objects; not access certificates for executing nodes"
        } else {
            "Output written or readback failed; check output backend and permissions"
        },
    );
    let resource = if let Some(id) = body["resourceId"].as_str().filter(|s| !s.is_empty()) {
        state
            .repository
            .find_in_center(id, "item", "resource")
            .await?
    } else {
        None
    };
    if let Some(resource) = &resource {
        let source_storage = backend.map(|b| state.object_storage.with_backend(b));
        let source_identity = dataset_evidence::source_identity(source, source_storage.as_ref());
        let output_identity = output_storage.evidence_fingerprint();
        let verified = state.repository.list("run").await?.into_iter().any(|run| {
            let binding = &run["execution"]["spec"]["accessBinding"];
            run["status"] == "completed"
                && run["config"]["executor"]["task"] == "dataset-access-check"
                && run["resourceId"] == resource["id"]
                && run["execution"]["resourceSnapshot"]["connection"] == resource["connection"]
                && binding["sourceIdentity"] == source_identity
                && binding["outputIdentity"] == output_identity
                && run["execution"]["result"]["dataAccess"]["passed"] == true
                && run["finishedAt"]
                    .as_str()
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                    .is_some_and(|t| (0..900).contains(&(Utc::now().timestamp() - t.timestamp())))
        });
        add(
            "worker_data_access",
            if verified { "passed" } else { "unverified" },
            if verified {
                "Implementation node access certificate for the same source version, storage configuration and resource connection (within 15 minutes); only sample header read, no reasoning executed"
            } else {
                "Please create a task of \" Performing nodal memory access validation \" ; service-end checks cannot replace working node access certificates"
            },
        );
        add(
            "resource_binding",
            "passed",
            resource["name"].as_str().unwrap_or("Resource bound"),
        );
        if body["probeResource"] == true && resource["resourceType"] == "kubernetes_cluster" {
            let namespace = resource["connection"]["namespace"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("default");
            let mut snapshot = resource.clone();
            snapshot["gatewaySnapshot"] = resolve_gateway(
                state,
                resource["connection"]["sshGatewayResourceId"]
                    .as_str()
                    .unwrap_or_default(),
            )
            .await?
            .unwrap_or(Value::Null);
            let execution = json!({"resourceSnapshot":snapshot,"namespace":namespace});
            match executor::kube_output(
                &execution,
                &state.credential_dir,
                &["get", "namespace", namespace, "-o", "name"],
                None,
            )
            .await
            {
                Ok(_) => add(
                    "k8s_namespace",
                    "passed",
                    "Clusters are connected. Target namespace exists.",
                ),
                Err(_) => add(
                    "k8s_namespace",
                    "blocked",
                    "Unable to read target naming space; check naming space, connection to RBAC, ready for implementation in resource centres",
                ),
            }
            match executor::kube_output(
                &execution,
                &state.credential_dir,
                &["auth", "can-i", "create", "jobs.batch"],
                None,
            )
            .await
            {
                Ok(output) if output.trim() == "yes" => add(
                    "k8s_job_permission",
                    "passed",
                    "Allows the creation of Job in the target naming space",
                ),
                _ => add(
                    "k8s_job_permission",
                    "blocked",
                    "Could not close temporary folder: %s",
                ),
            }
        } else {
            add(
                "resource_live",
                "unverified",
                "Target resources have not been validated in real time; resource registration status is not evidence of mission operations",
            );
        }
    } else {
        add(
            "resource_binding",
            "blocked",
            "Please select the calculation resources that exist",
        );
        add(
            "worker_data_access",
            "unverified",
            "Data access for implementation nodes has not been bound and validated",
        );
    }
    if body["template"] == "model-inference" {
        add(
            "model_runtime",
            "blocked",
            "Model reasoning implementer not yet connected; need to provide and complete GPU validation of HaWoR mirrors, weights, and MANO files and fill in model names cannot be considered enforceable",
        );
        add(
            "camera_calibration",
            "unverified",
            "Video intuitive and timetamps need to be confirmed; strategy and scale limits must be clearly estimated when not involved",
        );
    } else {
        add(
            "operator_runtime",
            "blocked",
            "The conversion algorithm has not yet reached the remote implementer",
        );
    }
    Ok(
        json!({"status":"blocked","ready":false,"executed":false,"checkedAt":Utc::now().to_rfc3339(),
            "sourceDatasetId":source["id"],"sourceVersion":source["version"],"sourceUri":source["sourceUri"],
            "sourceStorageBackendId":backend.map(|b| &b["id"]),"outputStorageBackendId":output_backend.map(|b| b["id"].clone()),
            "resourceId":resource.map(|r| r["id"].clone()),"sample":sample,"checks":checks,"storageEvidence":evidence,
            "artifactContract": if body["modelSpec"]["name"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("hawor")) {hand_pose_contract()} else {Value::Null}
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sample_is_bounded_and_strict() {
        assert_eq!(sample_limits(&json!({})).unwrap()["maxClips"], 1);
        for sample in [
            json!({"maxClips":0}),
            json!({"maxSeconds":61}),
            json!({"maxBytes":-1}),
            json!({"command":"x"}),
            json!([]),
        ] {
            assert!(sample_limits(&json!({"sample":sample})).is_err());
        }
    }
    #[test]
    fn source_storage_never_falls_back_to_unrelated_default() {
        let source = json!({"sourceUri":"s3://fixture-bucket/fixtures/egocentric/hand-motion"});
        let backend = json!({"id":"b","bucket":"fixture-bucket","provider":"s3-compatible"});
        assert!(source_backend(&source, &[backend.clone()]).is_some());
        assert!(source_backend(&source, &[backend.clone(), backend.clone()]).is_none());
        assert!(
            source_backend(
                &json!({"storageBackendId":"missing", "sourceUri":source["sourceUri"]}),
                &[backend]
            )
            .is_none()
        );
        assert!(
            source_backend(
                &source,
                &[json!({"bucket":"fixture-bucket", "provider":"aliyun-oss"})]
            )
            .is_none()
        );
    }
}
