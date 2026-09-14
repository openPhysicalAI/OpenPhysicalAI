//! Bounded, versioned training-data recipe. Source objects are read-only; a successful
//! worker is not publication: every output is independently read back before registration.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const TASK: &str = "lerobot-prepare";
pub(crate) const SCHEMA: &str = "openphysicalai.lerobot-preparation/v1";
const MANIFEST_SCHEMA: &str = "openphysicalai.lerobot-training-set/v1";
const FIXED_FILES: [&str; 10] = [
    "data/chunk-000/file-000.parquet",
    "meta/info.json",
    "meta/stats.json",
    "meta/tasks.parquet",
    "meta/episodes/chunk-000/file-000.parquet",
    "quality.json",
    "splits.json",
    "provenance.json",
    "loader-report.json",
    "manifest.json",
];
const MAX_OUTPUT_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    #[serde(default)]
    request_id: Option<String>,
    name: String,
    source_dataset_ref: String,
    episode_indices: Vec<u64>,
    resource_id: String,
    seed: u32,
    #[serde(default)]
    excluded_episode_indices: Vec<u64>,
    python_executable: String,
    #[serde(default)]
    container_image: Option<String>,
    #[serde(default)]
    cpu: Option<u64>,
    #[serde(default)]
    memory_gi_b: Option<u64>,
}

fn validate_selection(selected: &[u64], excluded: &[u64]) -> Result<(), ApiError> {
    let all: BTreeSet<_> = selected.iter().copied().collect();
    let removed: BTreeSet<_> = excluded.iter().copied().collect();
    if !(4..=8).contains(&selected.len())
        || all.len() != selected.len()
        || removed.len() != excluded.len()
        || !removed.is_subset(&all)
        || all.len() - removed.len() < 3
    {
        return Err(ApiError::bad_request(
            "Select 4-8 non-duplicate Episodes; exclusions must be in the range of options and at least 3 for training, validation and testing",
        ));
    }
    Ok(())
}

/// Pure code validation, reused before saving Pipeline definitions and when freezing runs.
pub(crate) fn validate_parameters(request: &Value) -> Result<(), ApiError> {
    if request.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !["episodeIndices", "excludeEpisodes", "seed"].contains(&k.as_str()))
    }) {
        return Err(ApiError::bad_request(
            "LeRobot parameters can only contain episodeIndices / extludeEpisodes / seed",
        ));
    }
    let selected: Vec<u64> = serde_json::from_value(request["episodeIndices"].clone())
        .map_err(|_| ApiError::bad_request("Invalid Episode list"))?;
    let excluded: Vec<u64> = serde_json::from_value(request["excludeEpisodes"].clone())
        .map_err(|_| ApiError::bad_request("Invalid Exclude List"))?;
    validate_selection(&selected, &excluded)?;
    request["seed"]
        .as_u64()
        .filter(|n| *n <= u32::MAX as u64)
        .ok_or_else(|| ApiError::bad_request("♪ seed must be uint32"))?;
    Ok(())
}

fn validate_python(path: &str) -> Result<(), ApiError> {
    if !path.starts_with('/')
        || path.len() > 512
        || path.contains("..")
        || !path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/_-.".contains(&c))
        || !path
            .rsplit('/')
            .next()
            .is_some_and(|n| n == "python" || n == "python3" || n.starts_with("python3."))
    {
        return Err(ApiError::bad_request(
            "Please provide the Python absolute path, which is installed in the operating environment of LeRobot 0.4.4, and does not accept commands or parameters",
        ));
    }
    Ok(())
}

fn pinned_container_image(image: &str) -> bool {
    let Some((repository, digest)) = image.split_once("@sha256:") else {
        return false;
    };
    if image.len() > 512
        || digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return false;
    }
    let Some((registry, path)) = repository.split_once('/') else {
        return false;
    };
    let (host, port) = registry
        .split_once(':')
        .map_or((registry, None), |(host, port)| (host, Some(port)));
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-".contains(&b))
        || !host.as_bytes()[0].is_ascii_alphanumeric()
        || !host.as_bytes()[host.len() - 1].is_ascii_alphanumeric()
        || host.contains("..")
        || port.is_some_and(|p| {
            !p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u16>().ok().is_none_or(|n| n == 0)
        })
    {
        return false;
    }
    path.split('/').all(|part| {
        !part.is_empty()
            && part.len() <= 128
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
            && part.as_bytes()[0].is_ascii_alphanumeric()
            && part.as_bytes()[part.len() - 1].is_ascii_alphanumeric()
            && !part.contains("..")
    })
}

/// One runtime contract is shared by request creation, freezing and the executor.
/// No shell, environment variables or arbitrary Kubernetes fields are accepted.
pub(crate) fn validate_runtime(resource_type: &str, runtime: &Value) -> Result<Value, ApiError> {
    let fields = runtime.as_object().ok_or_else(|| {
        ApiError::bad_request("Preparing to run environment must be a JSON object")
    })?;
    let allowed: &[&str] = match resource_type {
        "ssh_machine" => &["pythonExecutable"],
        "kubernetes_cluster" => &["pythonExecutable", "containerImage", "cpu", "memoryGiB"],
        _ => {
            return Err(ApiError::bad_request(
                "Training pack preparation only supports SSH developers or K8s clusters",
            ));
        }
    };
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(ApiError::bad_request(
            "Run environments contain unsupported fields; SSH accepts Python path only, K8s accepts fixed mirrors and CPU/RAM limitations",
        ));
    }
    let executable = runtime["pythonExecutable"].as_str().unwrap_or_default();
    validate_python(executable)?;
    if resource_type == "ssh_machine" {
        return Ok(json!({"pythonExecutable":executable}));
    }
    let image = runtime["containerImage"].as_str().unwrap_or_default();
    if !pinned_container_image(image) {
        return Err(ApiError::bad_request(
            "K8s mirrors must be registry/path@sha256:64 lowercase summaries, not accept variable labels or commands",
        ));
    }
    let integer = |key: &str, default: u64, minimum: u64, maximum: u64| {
        fields
            .get(key)
            .map_or(Some(default), Value::as_u64)
            .filter(|n| (minimum..=maximum).contains(n))
            .ok_or_else(|| {
                ApiError::bad_request(format!(
                    "{key} must have the integer number of {minimum} – {maximum}"
                ))
            })
    };
    Ok(json!({"pythonExecutable":executable,"containerImage":image,
        "cpu":integer("cpu", 2, 1, 8)?,"memoryGiB":integer("memoryGiB", 8, 4, 32)?}))
}

fn request_runtime(body: &Request, resource_type: &str) -> Result<Value, ApiError> {
    let mut runtime = json!({"pythonExecutable":body.python_executable});
    for (key, value) in [
        (
            "containerImage",
            body.container_image.as_ref().map(|v| json!(v)),
        ),
        ("cpu", body.cpu.map(|v| json!(v))),
        ("memoryGiB", body.memory_gi_b.map(|v| json!(v))),
    ] {
        if let Some(value) = value {
            runtime[key] = value;
        }
    }
    validate_runtime(resource_type, &runtime)
}

fn client_fingerprint(body: &Request, resource_type: &str, runtime: &Value) -> String {
    indoor::hash(json!({"name":body.name.trim(),"sourceDatasetRef":body.source_dataset_ref,
        "episodeIndices":body.episode_indices,"excludedEpisodeIndices":body.excluded_episode_indices,
        "resourceId":body.resource_id,"resourceType":resource_type,"seed":body.seed,"runtime":runtime}).to_string())
}

fn video_keys(info: &Value) -> Result<Vec<String>, ApiError> {
    if info["codebase_version"] != "v3.0" {
        return Err(ApiError::bad_request(
            "This version of the training set formula only supports native LeRobot v3 data",
        ));
    }
    let features = info["features"]
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Missing features"))?;
    for name in ["observation.state", "action"] {
        let f = &info["features"][name];
        if !matches!(f["dtype"].as_str(), Some("float32" | "float64"))
            || f["shape"].as_array().is_none_or(|s| {
                s.len() != 1 || s[0].as_u64().is_none_or(|n| !(1..=64).contains(&n))
            })
        {
            return Err(ApiError::bad_request(format!(
                "{name} must be 1-64-dimensional float vector"
            )));
        }
    }
    if info["fps"]
        .as_f64()
        .is_none_or(|n| !n.is_finite() || !(1.0..=120.0).contains(&n))
    {
        return Err(ApiError::bad_request("FPS must be 1-120."));
    }
    let keys: Vec<String> = features
        .iter()
        .filter(|(_, v)| v["dtype"] == "video")
        .map(|(k, _)| k.clone())
        .collect();
    if !(1..=6).contains(&keys.len())
        || keys.iter().any(|key| {
            key.is_empty()
                || key.len() > 120
                || !key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
    {
        return Err(ApiError::bad_request(
            "Current 1-6 securely named video channels supported by a boundary formulation",
        ));
    }
    Ok(keys)
}

fn output_files(cameras: &[String], count: usize) -> Vec<String> {
    let mut paths: Vec<String> = FIXED_FILES.iter().map(|v| (*v).into()).collect();
    for index in 0..count {
        for camera in cameras {
            paths.push(format!("videos/{camera}/chunk-000/file-{index:03}.mp4"));
        }
    }
    paths
}

pub(crate) async fn capability(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let reader = dataset_reader::read_info(&state, &id).await?;
    let check = video_keys(&reader.info);
    let mut reasons = Vec::new();
    if let Err(error) = &check {
        reasons.push(error.message.clone());
    }
    if reader.description["status"] != "ready" {
        reasons.push("LeRobot reader not ready".into());
    }
    let (storage, _) = active_object_storage(&state).await?;
    if !storage.configured {
        reasons.push(
            "Please configure a written, written, storage backend for the default object".into(),
        );
    }
    let defaults = if reader.info["total_episodes"]
        .as_u64()
        .is_some_and(|n| n >= 14)
    {
        json!([10, 11, 12, 13])
    } else {
        json!([0, 1, 2, 3])
    };
    Ok(Json(
        json!({"recipeId":"lerobot-native-v3","recipeVersion":"1","label":"LeRobot training-set preparation",
        "available":reasons.is_empty(),"reasons":reasons,"sourceDatasetRef":dataset_model::reference(&reader.dataset),
        "minEpisodes":4,"maxEpisodes":8,"defaultEpisodeIndices":defaults,"resourceTypes":["ssh_machine","kubernetes_cluster"],
        "defaultPythonExecutable":"/opt/workspace/.openphysicalai/runtimes/lerobot-0.4.4/bin/python","format":"lerobot","formatVersion":"v3.0",
        "defaultK8sPythonExecutable":"/usr/local/bin/python3","defaultContainerImage":"","defaultK8sCpu":2,"defaultK8sMemoryGiB":8,
        "videoKeys":check.ok(),"summary":reader.description["summary"],
        "splitPolicy":"SHA-256(seed:sourceEpisodeIndex), first test, second validation, remaining train; full episodes only",
        "limits":{"maxSelectedEpisodes":8,"indexWindowRows":50,"maxVideoStreams":6,"maxOutputObjectBytes":MAX_OUTPUT_BYTES,"maxWorkerReadBytes":805306368},
        "boundaries":["Only selected episodes are checked; not whole-source certification","State/action semantics are preserved, not retargeted or reinterpreted","Episode isolation does not establish session or subject isolation","Source files are never overwritten; publication is explicit after output and official Loader verification"]}),
    ))
}

pub(crate) async fn create(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Request>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    validate_selection(&body.episode_indices, &body.excluded_episode_indices)?;
    if body.name.trim().is_empty() || body.name.len() > 180 {
        return Err(ApiError::bad_request(
            "Please fill in the name of the training set of up to 180 bytes.",
        ));
    }
    if body
        .request_id
        .as_ref()
        .is_some_and(|id| Uuid::parse_str(id).is_err())
    {
        return Err(ApiError::bad_request("ReQestId must be UUID"));
    }
    let resource = state
        .repository
        .find_in_center(&body.resource_id, "item", "resource")
        .await?
        .ok_or_else(|| ApiError::not_found("Calculate resource does not exist"))?;
    let resource_type = resource["resourceType"].as_str().unwrap_or_default();
    let runtime = request_runtime(&body, resource_type)?;
    let client_fingerprint = client_fingerprint(&body, resource_type, &runtime);
    if let Some(request_id) = &body.request_id {
        for existing in state.repository.list("run").await? {
            if existing["config"]["executor"]["task"] == TASK
                && existing["config"]["preparationRequestId"] == *request_id
            {
                if existing["config"]["preparationClientFingerprint"] != client_fingerprint {
                    return Err(ApiError::conflict(
                        "ReQuestId has been used for different parameters, please reconfirm the task",
                    ));
                }
                return Ok((StatusCode::OK, Json(json!({"run":existing,"reused":true}))));
            }
        }
    }
    let run = create_run_record(&state, &json!({"type":"data","name":body.name.trim(),"resourceId":body.resource_id,
        "config":{"sourceDatasetId":body.source_dataset_ref,"preparationRequestId":body.request_id,"preparationClientFingerprint":client_fingerprint,"preparationRequest":{"episodeIndices":body.episode_indices,"excludeEpisodes":body.excluded_episode_indices,"seed":body.seed},
        "preparationRuntime":runtime,"executor":{"task":TASK,"timeoutSeconds":1800}}})).await?;
    Ok((StatusCode::CREATED, Json(json!({"run":run}))))
}

pub(crate) async fn freeze(state: &AppState, run: &mut Value) -> Result<(), ApiError> {
    let request = &run["config"]["preparationRequest"];
    validate_parameters(request)?;
    if request.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !["episodeIndices", "excludeEpisodes", "seed"].contains(&k.as_str()))
    }) {
        return Err(ApiError::bad_request(
            "Invalid training set preparation parameters",
        ));
    }
    let selected: Vec<u64> = serde_json::from_value(request["episodeIndices"].clone())
        .map_err(|_| ApiError::bad_request("Invalid Episode list"))?;
    let excluded: Vec<u64> = serde_json::from_value(request["excludeEpisodes"].clone())
        .map_err(|_| ApiError::bad_request("Invalid Exclude List"))?;
    validate_selection(&selected, &excluded)?;
    let seed = request["seed"]
        .as_u64()
        .filter(|n| *n <= u32::MAX as u64)
        .ok_or_else(|| ApiError::bad_request("♪ seed must be uint32"))?;
    let resource_id = run["resourceId"]
        .as_str()
        .ok_or_else(|| {
            ApiError::bad_request(
                "The training set must be prepared with a choice of computing resources.",
            )
        })?
        .to_owned();
    let resource = state
        .repository
        .find_in_center(&resource_id, "item", "resource")
        .await?
        .ok_or_else(|| ApiError::not_found("Calculate resource does not exist"))?;
    let resource_type = resource["resourceType"].as_str().unwrap_or_default();
    let runtime = validate_runtime(resource_type, &run["config"]["preparationRuntime"])?;
    run["config"]["preparationRuntime"] = runtime.clone();
    let reference = run["config"]["sourceDatasetId"]
        .as_str()
        .ok_or_else(|| ApiError::bad_request("Missing source data set"))?
        .to_owned();
    let reader = dataset_reader::read_info(state, &reference).await?;
    let cameras = video_keys(&reader.info)?;
    let (_, source_storage, _) = dataset_preview::context(state, &reference).await?;
    let mut episodes = Vec::new();
    let mut identities = BTreeMap::<String, Option<String>>::new();
    identities.insert("meta/info.json".into(), None);
    let mut frames = 0;
    for sample in dataset_reader::preparation_samples(state, &reference, &reader, &selected).await?
    {
        let episode_index = sample["episodeIndex"]
            .as_u64()
            .ok_or_else(|| ApiError::conflict("Missing Episode ID"))?;
        let length = sample["length"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= 10000)
            .ok_or_else(|| {
                ApiError::bad_request("Individual Episode length must be 1 / 10,000 frames")
            })?;
        frames += length;
        let data_key = sample["dataPath"]
            .as_str()
            .ok_or_else(|| ApiError::conflict("Parquet Path Missing"))?;
        identities.insert(data_key.into(), None);
        let index_path = sample["indexKey"].as_str().unwrap_or_default().to_string();
        let index_etag = sample["indexEtag"].as_str().map(str::to_owned);
        if identities
            .get(&index_path)
            .is_some_and(|previous| previous != &index_etag)
        {
            return Err(ApiError::conflict(
                "Episode index changes during freeze, recreate task",
            ));
        }
        identities.insert(index_path, index_etag);
        for stream in sample["streams"].as_array().into_iter().flatten() {
            identities.insert(stream["key"].as_str().unwrap_or_default().into(), None);
        }
        episodes.push(json!({"episodeIndex":episode_index,"length":length,"indexStart":sample["datasetRowRange"]["from"],
            "indexEnd":sample["datasetRowRange"]["toExclusive"],"dataKey":data_key,"tasks":sample["tasks"],"streams":sample["streams"],
            "indexKey":sample["indexKey"],"indexEtag":sample["indexEtag"]}));
    }
    if frames > 30000 {
        return Err(ApiError::bad_request(
            "Current trial processing up to 3000 frames",
        ));
    }
    let mut objects = Map::new();
    for (path, etag) in identities {
        let (_, _, file) = dataset_preview::resolve_object(
            state,
            &reference,
            &dataset_preview::ObjectRequest {
                key: path.clone(),
                etag,
            },
        )
        .await?;
        let size = file["Size"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= 8 * 1024 * 1024 * 1024)
            .ok_or_else(|| {
                ApiError::bad_request(
                    "Source object size must be 1 byte-8 GiB; actually read by bound Renge",
                )
            })?;
        let etag = file["ETag"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ApiError::conflict("Source without ETTag, cannot freeze content identity")
            })?;
        objects.insert(path, json!({"sizeBytes":size,"etag":etag}));
    }
    let (output, backend) = active_object_storage(state).await?;
    let backend = backend.filter(|_| output.configured).ok_or_else(|| {
        ApiError::conflict("Please configure and select the writeable default object storage")
    })?;
    let output_uri = output.uri_for(
        "datasets",
        &format!("preparation/{}", run["id"].as_str().unwrap_or_default()),
    );
    let snapshot = json!({"schema":SCHEMA,"source":{"datasetId":reader.dataset["id"],"version":reader.dataset["version"],
        "sourceUri":reader.dataset["sourceUri"],"metadataDigest":reader.digest,"info":reader.info,"episodes":episodes,"objects":objects},
        "sourceDatasetRef":reference,"recipe":{"id":"lerobot-native-v3","version":"1","episodeIndices":selected,"excludeEpisodes":excluded,
        "seed":seed,"splitBy":"episode","videoKeys":cameras,"profile":"lerobot-native-v3"},
        "runtime":{"resourceType":resource_type,"resourceId":resource_id,"configuration":runtime},
        "outputFiles":output_files(&cameras, selected.len())});
    run["config"]["preparationFingerprint"] = json!(indoor::hash(snapshot.to_string()));
    run["config"]["preparationSnapshot"] = snapshot;
    run["config"]["preparationStorage"] = json!({"backendId":backend["id"],"identity":output.evidence_fingerprint(),"outputUri":output_uri,
        "sourceIdentity":dataset_evidence::source_identity(&reader.dataset, Some(&source_storage))});
    run["outputUri"] = json!(output_uri);
    run["storageBackendId"] = backend["id"].clone();
    run["config"]
        .as_object_mut()
        .unwrap()
        .remove("outputDatasetId");
    Ok(())
}

/// Retry may use a new worker bundle/output directory, but must not silently
/// substitute new source content or a different recipe under the same version.
pub(crate) fn verify_retry(previous: &Value, next: &Value) -> Result<(), ApiError> {
    let before = &previous["config"]["preparationSnapshot"];
    let after = &next["config"]["preparationSnapshot"];
    if !before["source"].is_object()
        || !before["recipe"].is_object()
        || before["source"] != after["source"]
        || before["recipe"] != after["recipe"]
        || !before["runtime"].is_object()
        || before["runtime"] != after["runtime"]
        || previous["config"]["preparationRuntime"] != next["config"]["preparationRuntime"]
        || previous["resourceId"] != next["resourceId"]
        || previous["config"]["sourceDatasetId"] != next["config"]["sourceDatasetId"]
        || previous["config"]["preparationStorage"]["sourceIdentity"]
            != next["config"]["preparationStorage"]["sourceIdentity"]
    {
        return Err(ApiError::conflict(
            "Source object, index, metadata, formulae or freeze the operating environment has changed and cannot be retried with old tasks; please recreate and confirm new tasks. No new operations are created.",
        ));
    }
    Ok(())
}

async fn output_storage(state: &AppState, run: &Value) -> Result<ObjectStorageConfig, ApiError> {
    let binding = &run["config"]["preparationStorage"];
    let backend = state
        .repository
        .find(binding["backendId"].as_str().unwrap_or_default())
        .await?
        .ok_or_else(|| ApiError::conflict("Output storage deleted"))?;
    let storage = state.object_storage.with_backend(&backend);
    if !storage.configured || binding["identity"] != storage.evidence_fingerprint() {
        return Err(ApiError::conflict(
            "The frozen output storage configuration has been changed. Please create a new task",
        ));
    }
    Ok(storage)
}

fn output_key(run: &Value, path: &str) -> Result<String, ApiError> {
    dataset_preview::safe_relative(path)?;
    if !run["config"]["preparationSnapshot"]["outputFiles"]
        .as_array()
        .is_some_and(|p| p.contains(&json!(path)))
    {
        return Err(ApiError::bad_request(
            "The products are not on the freeze list.",
        ));
    }
    let uri = Url::parse(run["outputUri"].as_str().unwrap_or_default())
        .map_err(|_| ApiError::conflict("Invalid output path"))?;
    let prefix = percent_encoding::percent_decode_str(uri.path().trim_start_matches('/'))
        .decode_utf8()
        .map_err(|_| ApiError::conflict("Invalid output path encoding"))?;
    Ok(format!("{}{path}", prefix))
}

pub(crate) async fn grant(state: &AppState, run: &Value) -> Result<Value, ApiError> {
    let reference = run["config"]["sourceDatasetId"]
        .as_str()
        .unwrap_or_default();
    let (source, storage, root) = dataset_preview::context(state, reference).await?;
    if run["config"]["preparationStorage"]["sourceIdentity"]
        != dataset_evidence::source_identity(&source, Some(&storage))
    {
        return Err(ApiError::conflict(
            "Source dataset or storage configuration changed, recreate the task",
        ));
    }
    let output = output_storage(state, run).await?;
    let mut execution = run["execution"].clone();
    let frozen = &run["config"]["preparationSnapshot"];
    for (path, object) in frozen["source"]["objects"]
        .as_object()
        .ok_or_else(|| ApiError::conflict("Synchronising folder"))?
    {
        let (_, _, current) = dataset_preview::resolve_object(
            state,
            reference,
            &dataset_preview::ObjectRequest {
                key: path.clone(),
                etag: object["etag"].as_str().map(str::to_owned),
            },
        )
        .await?;
        if current["Size"] != object["sizeBytes"] {
            return Err(ApiError::conflict("Source object size changed"));
        }
        execution["spec"]["preparation"]["source"]["objects"][path]["readUrl"] =
            json!(storage.presign("GET", &format!("{root}{path}"), 3600)?);
    }
    let mut grants = Map::new();
    for path in frozen["outputFiles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let key = output_key(run, path)?;
        grants.insert(path.into(), json!({"putUrl":output.presign("PUT",&key,3600)?,"getUrl":output.presign("GET",&key,3600)?}));
    }
    execution["spec"]["preparation"]["output"] = json!({"grants":grants});
    executor::validate_kubernetes_payload(&execution)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    Ok(execution)
}

fn ids(value: &Value) -> anyhow::Result<BTreeSet<u64>> {
    let values: Vec<u64> = serde_json::from_value(value.clone())?;
    let set: BTreeSet<u64> = values.iter().copied().collect();
    anyhow::ensure!(set.len() == values.len(), "Episode list cannot be repeated");
    Ok(set)
}

pub(crate) fn verify(spec: &Value, report: &Value) -> anyhow::Result<()> {
    let prep = &report["preparation"];
    let manifest = &prep["manifest"];
    let plan = &spec["preparation"];
    anyhow::ensure!(
        prep["passed"] == true && prep["uploaded"] == true && prep["datasetPublished"] == false,
        "Preparation or upload failed"
    );
    anyhow::ensure!(
        manifest["schema"] == MANIFEST_SCHEMA
            && manifest["runId"] == spec["runId"]
            && manifest["bundleDigest"] == spec["bundleDigest"]
            && manifest["preparationFingerprint"] == spec["preparationFingerprint"]
            && manifest["sourceDatasetRef"]
                == json!({"id":plan["source"]["datasetId"],"version":plan["source"]["version"]})
            && manifest["format"] == "lerobot"
            && manifest["formatVersion"] == "v3.0",
        "The origin or version of the product does not match the freezing plan"
    );
    let selected = ids(&plan["recipe"]["episodeIndices"])?;
    let retained = ids(&manifest["retainedEpisodeIndices"])?;
    let excluded = ids(&manifest["excludedEpisodeIndices"])?;
    anyhow::ensure!(
        ids(&manifest["selectedEpisodeIndices"])? == selected
            && retained.len() >= 3
            && retained.is_disjoint(&excluded)
            && retained.union(&excluded).copied().collect::<BTreeSet<_>>() == selected
            && ids(&plan["recipe"]["excludeEpisodes"])?.is_subset(&excluded),
        "Inconsistencies between Episode Quantity and Episode or exclusion rules"
    );
    anyhow::ensure!(
        manifest["episodeCount"].as_u64() == Some(retained.len() as u64),
        "Episode does not match"
    );
    let frames: u64 = plan["source"]["episodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| {
            e["episodeIndex"]
                .as_u64()
                .is_some_and(|id| retained.contains(&id))
        })
        .filter_map(|e| e["length"].as_u64())
        .sum();
    anyhow::ensure!(
        frames > 0 && manifest["frameCount"].as_u64() == Some(frames),
        "The full Episode frame does not match"
    );
    let split = &prep["split"];
    let train = ids(&split["sourceEpisodeIndices"]["train"])?;
    let validation = ids(&split["sourceEpisodeIndices"]["validation"])?;
    let test = ids(&split["sourceEpisodeIndices"]["test"])?;
    anyhow::ensure!(
        !train.is_empty()
            && validation.len() == 1
            && test.len() == 1
            && train.is_disjoint(&validation)
            && train.is_disjoint(&test)
            && validation.is_disjoint(&test)
            && train
                .union(&validation)
                .copied()
                .chain(test.iter().copied())
                .collect::<BTreeSet<_>>()
                == retained,
        "Train/validation/test must be non-empty, mutually exclusive and cover all remaining Episode"
    );
    let mut ranked: Vec<_> = retained.iter().copied().collect();
    ranked.sort_by_key(|id| indoor::hash(format!("{}:{id}", plan["recipe"]["seed"])));
    anyhow::ensure!(
        test.contains(&ranked[0]) && validation.contains(&ranked[1]),
        "Inconsistencies between classification and freezing seeds"
    );
    let source_order: Vec<u64> =
        serde_json::from_value(manifest["retainedEpisodeIndices"].clone())?;
    for name in ["train", "validation", "test"] {
        let source_split = ids(&split["sourceEpisodeIndices"][name])?;
        let expected: BTreeSet<u64> = source_order
            .iter()
            .enumerate()
            .filter(|(_, id)| source_split.contains(id))
            .map(|(index, _)| index as u64)
            .collect();
        anyhow::ensure!(
            ids(&split["episodeIndices"][name])? == expected,
            "Export Episode renumbering inconsistent with division"
        );
    }
    anyhow::ensure!(
        split["splitIsolationVerified"] == true
            && split["normalizationTrainOnly"] == true
            && split["sessionIsolationVerified"] == false
            && split["seed"] == plan["recipe"]["seed"],
        "Segregation, statistical sources or seed mismatches"
    );
    let loader = &prep["loader"];
    anyhow::ensure!(
        loader["package"] == "lerobot"
            && loader["version"] == "0.4.4"
            && loader["class"] == "LeRobotDataset"
            && loader["passed"] == true
            && loader["batchValidated"] == true
            && loader["splitIsolationVerified"] == true
            && loader["normalizationTrainOnly"] == true,
        "Official LeRobot Loader, training watch, division or training statistics not validated"
    );
    let checks = prep["quality"]["episodes"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Lack of Episode quality decision"))?;
    let checked_ids = ids(&json!(
        checks
            .iter()
            .map(|e| e["episodeIndex"].clone())
            .collect::<Vec<_>>()
    ))?;
    anyhow::ensure!(
        checked_ids == selected,
        "Episode must be checked for each option, without missing or duplicates"
    );
    let explicit_excluded = ids(&plan["recipe"]["excludeEpisodes"])?;
    let mut scanned_frames = 0u64;
    for check in checks {
        let id = check["episodeIndex"].as_u64().unwrap();
        let scanned = check["framesChecked"]
            .as_u64()
            .filter(|n| *n <= 12000)
            .ok_or_else(|| anyhow::anyhow!("Invalid mass scan frames"))?;
        scanned_frames += scanned;
        let issues = check["issues"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Synchronising folder"))?;
        if retained.contains(&id) {
            let declared = plan["source"]["episodes"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|e| e["episodeIndex"] == id)
                .and_then(|e| e["length"].as_u64());
            anyhow::ensure!(
                check["decision"] == "retained" && issues.is_empty() && Some(scanned) == declared,
                "Keep Episode must have a complete and unblocked frame"
            );
        } else if explicit_excluded.contains(&id) {
            anyhow::ensure!(
                check["decision"] == "excluded_by_user",
                "Manual exclusion of decision-making and formulation mismatch"
            );
        } else {
            anyhow::ensure!(
                check["decision"] == "quarantined" && !issues.is_empty(),
                "Auto-separation must be based on a medical examination."
            );
        }
    }
    anyhow::ensure!(
        prep["quality"]["passed"] == true
            && prep["quality"]["coverage"] == "selected_episodes_all_frames"
            && prep["quality"]["checkedFrameCount"].as_u64() == Some(scanned_frames)
            && prep["quality"]["retainedFrameCount"].as_u64() == Some(frames)
            && prep["quality"]["datasetWide"] == false,
        "The quality control coverage is incomplete"
    );
    let cameras: Vec<String> = serde_json::from_value(plan["recipe"]["videoKeys"].clone())?;
    let expected: BTreeSet<String> = output_files(&cameras, retained.len()).into_iter().collect();
    let objects = prep["objects"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("Missing list of uploadees"))?;
    anyhow::ensure!(
        objects
            .values()
            .filter_map(|o| o["sizeBytes"].as_u64())
            .try_fold(0u64, |sum, size| sum.checked_add(size))
            .is_some_and(|sum| sum <= 512 * 1024 * 1024),
        "Total output exceeding 512 MiB published budget"
    );
    anyhow::ensure!(
        objects.keys().cloned().collect::<BTreeSet<_>>() == expected,
        "Output object collection is incomplete or contains an unauthorized path"
    );
    let files = manifest["files"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Missing best files"))?;
    let file_paths: BTreeSet<_> = files.iter().filter_map(|o| o["path"].as_str()).collect();
    anyhow::ensure!(
        files.len() == expected.len() - 1
            && file_paths.len() == files.len()
            && file_paths
                .iter()
                .all(|p| **p != *"manifest.json" && expected.contains(*p)),
        "Invalid collection of files"
    );
    for (path, object) in objects {
        anyhow::ensure!(
            object["sizeBytes"]
                .as_u64()
                .is_some_and(|n| n > 0 && n <= MAX_OUTPUT_BYTES)
                && object["sha256"]
                    .as_str()
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
            "Invalid product summary: {path}"
        );
        if path != "manifest.json" {
            let file = files
                .iter()
                .find(|f| f["path"] == *path)
                .ok_or_else(|| anyhow::anyhow!("Missing object"))?;
            anyhow::ensure!(
                file["sizeBytes"] == object["sizeBytes"] && file["sha256"] == object["sha256"],
                "Not in conformity with the summary of the report"
            );
        }
    }
    Ok(())
}

pub(crate) async fn publish(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let run = state
        .repository
        .find_in_center(&id, "run", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Mission does not exist."))?;
    if run["config"]["executor"]["task"] != TASK
        || run["status"] != "completed"
        || run["execution"]["resultValidation"]["passed"] != true
    {
        return Err(ApiError::conflict(
            "Only completed tasks and products, quality checks, official training, Loader certifications, can be published.",
        ));
    }
    verify(&run["execution"]["spec"], &run["execution"]["result"])
        .map_err(|e| ApiError::conflict(e.to_string()))?;
    if run["publication"]["datasetRef"].is_string() {
        return Ok(Json(json!({"run":run,"reused":true})));
    }
    let storage = output_storage(&state, &run).await?;
    let prep = &run["execution"]["result"]["preparation"];
    for (path, expected) in prep["objects"].as_object().unwrap() {
        let limit = expected["sizeBytes"].as_u64().unwrap() as usize;
        let (status, bytes) = storage_access::request_bounded(
            storage.presign("GET", &output_key(&run, path)?, 300)?,
            "GET",
            None,
            None,
            limit + 1,
        )
        .await
        .map_err(|_| ApiError::conflict(format!("Failed to read the product back: {path}")))?;
        if status != 200
            || bytes.len() != limit
            || indoor::hash(&bytes) != expected["sha256"].as_str().unwrap_or_default()
        {
            return Err(ApiError::conflict(format!(
                "Missing products or SHA-256 inconsistent: {path}, unpublished"
            )));
        }
        let matched = match path.as_str() {
            "manifest.json" => Some(&prep["manifest"]),
            "quality.json" => Some(&prep["quality"]),
            "splits.json" => Some(&prep["split"]),
            "loader-report.json" => Some(&prep["loader"]),
            _ => None,
        };
        if matched.is_some_and(|expected| {
            serde_json::from_slice::<Value>(&bytes).ok().as_ref() != Some(expected)
        }) {
            return Err(ApiError::conflict(format!(
                "Remote reporting is inconsistent with implementation evidence: {path}"
            )));
        }
        if path.ends_with(".parquet")
            && (bytes.get(..4) != Some(b"PAR1")
                || bytes.get(bytes.len().saturating_sub(4)..) != Some(b"PAR1"))
        {
            return Err(ApiError::conflict("Parquet is invalid"));
        }
        if path.ends_with(".mp4") && bytes.get(4..8) != Some(b"ftyp") {
            return Err(ApiError::conflict("MP4 product invalid"));
        }
    }
    let now = Utc::now().to_rfc3339();
    let uri = run["outputUri"].as_str().unwrap_or_default();
    let source_ref = run["config"]["sourceDatasetId"]
        .as_str()
        .unwrap_or_default();
    let artifact =
        |path: &str| json!({"uri":format!("{uri}{path}"),"sha256":prep["objects"][path]["sha256"]});
    let mut dataset = dataset_model::normalize(
        json!({"id":Uuid::new_v4().to_string(),"version":"v1",
        "name":run["name"],"lifecycle":"published","sourceUri":uri,"storageBackendId":run["storageBackendId"],"tags":["training-ready","lerobot-v3","quality-checked","derived"],
        "description":format!("# {}\n\nBounded LeRobot v3 training dataset derived from `{source_ref}`.\n\n- {} complete episodes / {} frames; all selected frames were checked. Invalid or explicitly excluded episodes are isolated; source objects are unchanged.\n- Native observation.state / action values, units and embodiment semantics are preserved, not retargeted or certified for an arbitrary policy.\n- Deterministic episode-level train/validation/test split; normalization statistics use training episodes only. Session/subject isolation is NOT established.\n- Official lerobot==0.4.4 LeRobotDataset and a real training DataLoader batch were exercised for each split.\n- Read meta/info.json and splits.json; provenance.json preserves source mapping.\n- Publication independently read all output objects and checked SHA-256. Run: `{id}`.",run["name"].as_str().unwrap_or("Prepared training set"),prep["manifest"]["episodeCount"],prep["manifest"]["frameCount"]),
        "artifacts":{"manifest":artifact("manifest.json"),"quality":artifact("quality.json"),"splits":artifact("splits.json"),"provenance":artifact("provenance.json"),"loaderValidation":artifact("loader-report.json"),"trainingProfile":{"id":"lerobot-native-v3","version":"1","semantics":"preserved_native","runId":id}},"createdAt":now,"updatedAt":now}),
    );
    dataset_model::validate(&dataset)?;
    dataset["sourceDatasetId"] = json!(source_ref);
    dataset["provenance"] = json!({"operation":"lerobot_training_preparation","parentDatasetId":source_ref,"sourceDatasetId":source_ref,"pipelineRunId":id,"runId":id,"recipeFingerprint":run["config"]["preparationFingerprint"],"verified":true});
    let mut next = run.clone();
    next["config"]["outputDatasetId"] = json!(dataset_model::reference(&dataset));
    next["publication"] = json!({"datasetRef":dataset_model::reference(&dataset),"datasetVersion":dataset["version"],"verifiedAt":now,"objectCount":prep["objects"].as_object().unwrap().len(),"sha256Verified":true,"officialLoaderVerified":true});
    if !state
        .repository
        .publish_simulation_dataset(&run, &next, &dataset)
        .await?
    {
        return Err(ApiError::conflict(
            "Run records changed, please refresh and try again; no duplicate training set will be created",
        ));
    }
    Ok(Json(
        json!({"run":next,"dataset":dataset_model::normalize(dataset),"reused":false}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_allows_new_output_and_bundle_but_rejects_source_or_recipe_changes() {
        let runtime = json!({"pythonExecutable":"/usr/local/bin/python3","containerImage":format!("registry.example/roco@sha256:{}","a".repeat(64)),"cpu":2,"memoryGiB":8});
        let previous = json!({"id":"run-old","resourceId":"k8s-1","config":{"sourceDatasetId":"roco@7631",
            "preparationRuntime":runtime,
            "preparationStorage":{"sourceIdentity":"source-storage","outputUri":"s3://test/old/"},
            "preparationSnapshot":{"source":{"metadataDigest":"abc","info":{"fps":30},"objects":{"data.parquet":{"etag":"etag1","sizeBytes":20}},"episodes":[{"episodeIndex":10}]},"recipe":{"seed":42,"episodeIndices":[10,11,12,13]},
                "runtime":{"resourceId":"k8s-1","resourceType":"kubernetes_cluster","configuration":runtime}}},
            "execution":{"spec":{"bundleDigest":"old"}}});
        let mut next = previous.clone();
        next["id"] = json!("run-new");
        next["config"]["preparationStorage"]["outputUri"] = json!("s3://test/new/");
        next["execution"]["spec"]["bundleDigest"] = json!("new-bugfix");
        verify_retry(&previous, &next).unwrap();
        for (path, value) in [
            (
                "/config/preparationSnapshot/source/metadataDigest",
                json!("changed"),
            ),
            (
                "/config/preparationSnapshot/source/objects/data.parquet/etag",
                json!("etag2"),
            ),
            (
                "/config/preparationSnapshot/source/objects/data.parquet/sizeBytes",
                json!(21),
            ),
            (
                "/config/preparationSnapshot/source/episodes/0/episodeIndex",
                json!(14),
            ),
            ("/config/preparationSnapshot/recipe/seed", json!(43)),
            (
                "/config/preparationStorage/sourceIdentity",
                json!("different-credentials"),
            ),
            ("/config/sourceDatasetId", json!("roco@7632")),
            ("/resourceId", json!("k8s-2")),
            ("/config/preparationRuntime/cpu", json!(4)),
            (
                "/config/preparationSnapshot/runtime/resourceId",
                json!("k8s-2"),
            ),
            (
                "/config/preparationSnapshot/runtime/resourceType",
                json!("ssh_machine"),
            ),
            (
                "/config/preparationSnapshot/runtime/configuration/containerImage",
                json!(format!("registry.example/roco@sha256:{}", "b".repeat(64))),
            ),
            (
                "/config/preparationSnapshot/runtime/configuration/pythonExecutable",
                json!("/other/bin/python3"),
            ),
            (
                "/config/preparationSnapshot/runtime/configuration/memoryGiB",
                json!(16),
            ),
            ("/config/preparationSnapshot/runtime", Value::Null),
        ] {
            let mut bad = next.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(verify_retry(&previous, &bad).is_err(), "{path}");
        }
    }

    fn request_fixture() -> Request {
        serde_json::from_value(json!({"name":"ROCO test","sourceDatasetRef":"roco@7631",
            "resourceId":"k8s-1","seed":42,"episodeIndices":[10,11,12,13],"excludedEpisodeIndices":[13],
            "pythonExecutable":"/usr/local/bin/python3","containerImage":format!("registry.example/team/roco@sha256:{}", "a".repeat(64))})).unwrap()
    }

    #[test]
    fn k8s_runtime_requires_immutable_image_and_bounded_integer_resources() {
        let mut request = request_fixture();
        let defaults = request_runtime(&request, "kubernetes_cluster").unwrap();
        assert_eq!(defaults["cpu"], 2);
        assert_eq!(defaults["memoryGiB"], 8);
        for (cpu, memory) in [(1, 4), (8, 32)] {
            request.cpu = Some(cpu);
            request.memory_gi_b = Some(memory);
            let runtime = request_runtime(&request, "kubernetes_cluster").unwrap();
            assert_eq!(runtime["cpu"], cpu);
            assert_eq!(runtime["memoryGiB"], memory);
        }
        for (field, values) in [
            (
                "cpu",
                vec![
                    json!(0),
                    json!(9),
                    json!(-1),
                    json!(2.5),
                    json!("2"),
                    Value::Null,
                ],
            ),
            (
                "memoryGiB",
                vec![
                    json!(3),
                    json!(33),
                    json!(-1),
                    json!(8.5),
                    json!("8Gi"),
                    Value::Null,
                ],
            ),
            (
                "pythonExecutable",
                vec![
                    json!("python3"),
                    json!("/bin/sh"),
                    json!("/usr/bin/python3 -c x"),
                    Value::Null,
                ],
            ),
        ] {
            for value in values {
                let mut invalid = defaults.clone();
                invalid[field] = value;
                assert!(
                    validate_runtime("kubernetes_cluster", &invalid).is_err(),
                    "{field}"
                );
            }
        }
        for field in [
            "command",
            "args",
            "env",
            "securityContext",
            "nodeSelector",
            "volumes",
            "imagePullSecrets",
        ] {
            let mut invalid = defaults.clone();
            invalid[field] = json!({});
            assert!(
                validate_runtime("kubernetes_cluster", &invalid).is_err(),
                "{field}"
            );
        }
        assert!(validate_runtime("unknown", &defaults).is_err());
        assert!(validate_runtime("kubernetes_cluster", &Value::Null).is_err());
    }

    #[test]
    fn pinned_image_rejects_tags_commands_missing_registry_and_traversal() {
        let hash = "a".repeat(64);
        for repository in [
            "registry.example/lerobot",
            "registry:5000/team/lerobot-0.4.4",
            "localhost/roco",
        ] {
            assert!(pinned_container_image(&format!(
                "{repository}@sha256:{hash}"
            )));
        }
        for image in [
            "registry.example/roco:latest".into(),
            format!("roco@sha256:{hash}"),
            format!("https://registry.example/roco@sha256:{hash}"),
            format!("registry.example/roco:latest@sha256:{hash}"),
            format!("registry.example/../roco@sha256:{hash}"),
            format!("registry.example//roco@sha256:{hash}"),
            format!("registry.example:0/roco@sha256:{hash}"),
            format!("registry.example:+80/roco@sha256:{hash}"),
            format!("registry.example:65536/roco@sha256:{hash}"),
            format!("registry.example/roco@sha256:{}", "a".repeat(63)),
            format!("registry.example/roco@sha256:{}", "G".repeat(64)),
            format!("registry.example/roco@sha256:{hash};env"),
            format!("registry.example/roco@sha256:{hash}\n"),
            format!("registry.example/roco@sha256:{hash}@sha256:{hash}"),
        ] {
            assert!(!pinned_container_image(&image), "{image}");
        }
    }

    #[test]
    fn ssh_runtime_rejects_container_fields_and_request_schema_is_closed() {
        let mut request = request_fixture();
        assert!(request_runtime(&request, "ssh_machine").is_err());
        request.container_image = None;
        assert_eq!(
            request_runtime(&request, "ssh_machine").unwrap(),
            json!({"pythonExecutable":"/usr/local/bin/python3"})
        );
        request.cpu = Some(2);
        assert!(request_runtime(&request, "ssh_machine").is_err());
        request.cpu = None;
        request.memory_gi_b = Some(8);
        assert!(request_runtime(&request, "ssh_machine").is_err());
        let mut body = json!({"name":"ROCO","sourceDatasetRef":"roco@7631","resourceId":"k8s-1","seed":42,
            "episodeIndices":[10,11,12,13],"pythonExecutable":"/usr/local/bin/python3","cpu":2,"memoryGiB":8});
        let decoded: Request = serde_json::from_value(body.clone()).unwrap();
        assert_eq!(decoded.memory_gi_b, Some(8));
        body["command"] = json!("sh");
        assert!(serde_json::from_value::<Request>(body).is_err());
    }

    #[test]
    fn idempotency_and_snapshot_fingerprints_cover_runtime_and_target() {
        let mut request = request_fixture();
        let runtime = request_runtime(&request, "kubernetes_cluster").unwrap();
        let original = client_fingerprint(&request, "kubernetes_cluster", &runtime);
        request.cpu = Some(2);
        request.memory_gi_b = Some(8);
        assert_eq!(
            original,
            client_fingerprint(
                &request,
                "kubernetes_cluster",
                &request_runtime(&request, "kubernetes_cluster").unwrap()
            )
        );
        for (field, value) in [
            ("cpu", json!(4)),
            ("memoryGiB", json!(16)),
            ("pythonExecutable", json!("/opt/venv/bin/python")),
            (
                "containerImage",
                json!(format!("registry.example/roco@sha256:{}", "b".repeat(64))),
            ),
        ] {
            let mut changed = runtime.clone();
            changed[field] = value;
            assert_ne!(
                original,
                client_fingerprint(&request, "kubernetes_cluster", &changed),
                "{field}"
            );
        }
        assert_ne!(
            original,
            client_fingerprint(&request, "ssh_machine", &runtime)
        );
        request.resource_id = "k8s-2".into();
        assert_ne!(
            original,
            client_fingerprint(&request, "kubernetes_cluster", &runtime)
        );
    }

    fn fixture() -> (Value, Value) {
        let retained = vec![10, 11, 13];
        let episodes: Vec<Value> = [10, 11, 12, 13]
            .into_iter()
            .map(|id| json!({"episodeIndex":id,"length":8}))
            .collect();
        let spec = json!({"runId":"run-prepare","bundleDigest":"bundle","preparationFingerprint":"recipe",
            "preparation":{"source":{"datasetId":"roco","version":"v1","episodes":episodes},
            "recipe":{"episodeIndices":[10,11,12,13],"excludeEpisodes":[12],"seed":42,"videoKeys":["camera"]}}});
        let mut ranked = retained.clone();
        ranked.sort_by_key(|id| indoor::hash(format!("42:{id}")));
        let source_split = json!({"test":[ranked[0]],"validation":[ranked[1]],"train":[ranked[2]]});
        let mut output_split = json!({});
        for name in ["train", "validation", "test"] {
            output_split[name] = json!([retained
                .iter()
                .position(|id| json!(id) == source_split[name][0])
                .unwrap()]);
        }
        let mut files = Vec::new();
        let mut objects = Map::new();
        for path in output_files(&["camera".into()], retained.len()) {
            let object = json!({"sizeBytes":12,"sha256":"a".repeat(64)});
            if path != "manifest.json" {
                files.push(json!({"path":path,"sizeBytes":12,"sha256":"a".repeat(64)}));
            }
            objects.insert(path, object);
        }
        let report = json!({"preparation":{"passed":true,"uploaded":true,"datasetPublished":false,
            "manifest":{"schema":MANIFEST_SCHEMA,"runId":"run-prepare","bundleDigest":"bundle","preparationFingerprint":"recipe",
            "sourceDatasetRef":{"id":"roco","version":"v1"},"format":"lerobot","formatVersion":"v3.0",
            "selectedEpisodeIndices":[10,11,12,13],"retainedEpisodeIndices":retained,"excludedEpisodeIndices":[12],"frameCount":24,"episodeCount":3,"files":files},
            "objects":objects,"quality":{"passed":true,"datasetWide":false,"checkedFrameCount":32,"retainedFrameCount":24,"coverage":"selected_episodes_all_frames",
                "episodes":[{"episodeIndex":10,"framesChecked":8,"issues":[],"decision":"retained"},{"episodeIndex":11,"framesChecked":8,"issues":[],"decision":"retained"},{"episodeIndex":12,"framesChecked":8,"issues":[],"decision":"excluded_by_user"},{"episodeIndex":13,"framesChecked":8,"issues":[],"decision":"retained"}]},
            "split":{"seed":42,"sourceEpisodeIndices":source_split,"episodeIndices":output_split,"splitIsolationVerified":true,"normalizationTrainOnly":true,"sessionIsolationVerified":false},
            "loader":{"package":"lerobot","version":"0.4.4","class":"LeRobotDataset","passed":true,"batchValidated":true,"splitIsolationVerified":true,"normalizationTrainOnly":true}}});
        (spec, report)
    }

    #[test]
    fn report_gate_binds_snapshot_cleaning_splits_loader_and_artifacts() {
        let (spec, report) = fixture();
        verify(&spec, &report).unwrap();
        for (path, value) in [
            ("/preparation/manifest/runId", json!("other")),
            (
                "/preparation/manifest/sourceDatasetRef/version",
                json!("v2"),
            ),
            (
                "/preparation/manifest/preparationFingerprint",
                json!("other"),
            ),
            (
                "/preparation/manifest/retainedEpisodeIndices",
                json!([10, 11, 12]),
            ),
            ("/preparation/manifest/frameCount", json!(23)),
            ("/preparation/manifest/files", json!([])),
            (
                "/preparation/split/sourceEpisodeIndices/train",
                json!([10, 11, 13]),
            ),
            ("/preparation/split/episodeIndices/train", json!([999])),
            ("/preparation/split/sessionIsolationVerified", json!(true)),
            ("/preparation/split/seed", json!(13)),
            ("/preparation/quality/checkedFrameCount", json!(16)),
            ("/preparation/quality/coverage", json!("sampled")),
            ("/preparation/loader/batchValidated", json!(false)),
            ("/preparation/loader/normalizationTrainOnly", json!(false)),
            ("/preparation/loader/package", json!("custom-json-reader")),
            ("/preparation/objects/manifest.json/sha256", json!("bad")),
            ("/preparation/uploaded", json!(false)),
            ("/preparation/datasetPublished", json!(true)),
        ] {
            let mut bad = report.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(verify(&spec, &bad).is_err(), "{path}");
        }
    }

    #[test]
    fn missing_frames_can_be_quarantined_but_never_silently_retained() {
        let (mut spec, mut report) = fixture();
        spec["preparation"]["recipe"]["excludeEpisodes"] = json!([]);
        report["preparation"]["quality"]["episodes"][2] = json!({"episodeIndex":12,"framesChecked":6,"issues":[{"code":"frame_count_mismatch"}],"decision":"quarantined"});
        report["preparation"]["quality"]["checkedFrameCount"] = json!(30);
        verify(&spec, &report).unwrap();
        report["preparation"]["quality"]["episodes"][2]["issues"] = json!([]);
        assert!(verify(&spec, &report).is_err());
        let (spec, mut report) = fixture();
        report["preparation"]["quality"]["episodes"][0]["framesChecked"] = json!(6);
        report["preparation"]["quality"]["checkedFrameCount"] = json!(30);
        assert!(verify(&spec, &report).is_err());
    }

    #[tokio::test]
    async fn verified_preparation_publication_has_input_output_lineage_and_no_duplicates() {
        let repo = MetadataRepository::connect("sqlite::memory:", false)
            .await
            .unwrap();
        let source = dataset_model::normalize(
            json!({"id":"roco","version":"v1","name":"ROCO","sourceUri":"s3://test/roco/"}),
        );
        let source_ref = dataset_model::reference(&source);
        let previous = json!({"id":"run-training-publication","type":"data","status":"completed",
            "config":{"executor":{"task":TASK},"sourceDatasetId":source_ref,"sourceSnapshot":source},
            "execution":{"mode":"remote","resultValidation":{"passed":true}}});
        repo.insert("run", "data", "run-training-publication", None, &previous)
            .await
            .unwrap();
        let mut dataset = dataset_model::normalize(
            json!({"id":"prepared","version":"v1","name":"Prepared","lifecycle":"published","sourceUri":"s3://test/prepared/"}),
        );
        dataset["provenance"] =
            json!({"parentDatasetId":source_ref,"operation":"lerobot_training_preparation"});
        let reference = dataset_model::reference(&dataset);
        let mut next = previous.clone();
        next["config"]["outputDatasetId"] = json!(reference);
        next["publication"] =
            json!({"datasetRef":reference,"sha256Verified":true,"officialLoaderVerified":true});
        assert!(
            repo.publish_simulation_dataset(&previous, &next, &dataset)
                .await
                .unwrap()
        );
        assert!(
            !repo
                .publish_simulation_dataset(&previous, &next, &dataset)
                .await
                .unwrap()
        );
        let saved = repo
            .find(previous["id"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert!(lineage::is_publication_verified(&saved));
        assert_eq!(repo.list_center("item", "data").await.unwrap().len(), 1);
    }
    #[test]
    fn bounded_selection_and_runtime_path_reject_expansion() {
        validate_selection(&[0, 1, 2, 3], &[1]).unwrap();
        for (selected, excluded) in [
            (vec![0, 1, 2], vec![]),
            (vec![0, 0, 1, 2], vec![]),
            (vec![0, 1, 2, 3], vec![9]),
            (vec![0, 1, 2, 3], vec![0, 1]),
        ] {
            assert!(validate_selection(&selected, &excluded).is_err());
        }
        validate_python("/opt/opa/venv/bin/python3.11").unwrap();
        for path in [
            "python",
            "/bin/python -c x",
            "/bin/../python",
            "/bin/sh",
            "/bin/python;env",
        ] {
            assert!(validate_python(path).is_err());
        }
    }
    #[test]
    fn output_paths_are_bounded_and_deterministic() {
        let files = output_files(&["observation.images.left".into()], 3);
        assert_eq!(files.len(), 13);
        assert!(files.contains(&"videos/observation.images.left/chunk-000/file-002.mp4".into()));
        assert!(
            files
                .iter()
                .all(|p| dataset_preview::safe_relative(p).is_ok())
        );
    }
}
