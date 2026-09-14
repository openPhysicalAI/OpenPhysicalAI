use super::*;
use sha2::{Digest, Sha256};

fn database_error(e: anyhow::Error) -> ApiError {
    if e.to_string().to_lowercase().contains("unique") {
        ApiError::conflict("Asset name + version already exists")
    } else {
        e.into()
    }
}
pub(crate) async fn list(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({"items":state.repository.assets().await?})))
}
pub(crate) async fn get(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let c = state
        .repository
        .asset(&id)
        .await?
        .ok_or_else(|| ApiError::not_found("Asset or scene not found"))?;
    let refs = item_references(
        &state,
        if c["type"] == "scene" {
            "scenario"
        } else {
            "asset"
        },
        &id,
    )
    .await?;
    Ok(Json(
        json!({"item":c,"references":{"blocking":refs.blocking,"historical":refs.historical}}),
    ))
}
fn vector(v: &Value, n: usize, positive: bool) -> bool {
    v.as_array().is_some_and(|a| {
        a.len() == n
            && a.iter().all(|x| {
                x.as_f64()
                    .is_some_and(|x| x.is_finite() && x.abs() < 10000.0 && (!positive || x > 0.0))
            })
    })
}
pub(crate) async fn validate(state: &AppState, c: &Value) -> Result<(), ApiError> {
    if c.to_string().len() > 1024 * 1024 {
        return Err(ApiError::bad_request("Asset definition exceeds 1 MiB"));
    }
    for key in ["name", "version"] {
        if !c[key]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.len() <= 256)
        {
            return Err(ApiError::bad_request(format!("Invalid {key}")));
        }
    }
    if ![
        "robot",
        "object",
        "sensor",
        "environment",
        "scene",
        "material",
        "other",
    ]
    .contains(&c["type"].as_str().unwrap_or(""))
    {
        return Err(ApiError::bad_request("Invalid asset type"));
    }
    if !["draft", "published", "archived"].contains(&c["lifecycle"].as_str().unwrap_or("")) {
        return Err(ApiError::bad_request("Invalid lifecycle"));
    }
    if !c["metadata"].is_object() {
        return Err(ApiError::bad_request("metadata must be an object"));
    }
    for key in c["metadata"].as_object().unwrap().keys() {
        if ![
            "schemaVersion",
            "description",
            "tags",
            "source",
            "semantics",
            "composition",
            "artifacts",
            "validation",
            "task",
            "provenance",
            "scope",
            "demo",
            "contentLocked",
            "runId",
        ]
        .contains(&key.as_str())
        {
            return Err(ApiError::bad_request(format!(
                "Unknown metadata field: {key}"
            )));
        }
    }
    if c["metadata"].get("tags").is_some_and(|v| {
        !v.as_array().is_some_and(|a| {
            a.len() <= 64 && a.iter().all(|t| t.as_str().is_some_and(|s| s.len() <= 128))
        })
    }) {
        return Err(ApiError::bad_request(
            "Tags must be a bounded array of strings",
        ));
    }
    if c["type"] != "scene" {
        asset_preview::validate_package_root(&asset_store::projection(c))?;
        return Ok(());
    }
    let nodes = c["metadata"]["composition"]["instances"]
        .as_array()
        .ok_or_else(|| ApiError::bad_request("Scene requires composition.instances"))?;
    if nodes.len() > 64 {
        return Err(ApiError::bad_request("Maximum 64 instances"));
    }
    let mut ids = std::collections::HashSet::new();
    for n in nodes {
        let id = n["instanceId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .ok_or_else(|| ApiError::bad_request("Invalid instanceId"))?;
        if !ids.insert(id) {
            return Err(ApiError::bad_request("Duplicate instanceId"));
        }
        if !n["parentInstanceId"].is_null() {
            return Err(ApiError::bad_request(
                "This scene schema requires world poses; parentInstanceId is not supported",
            ));
        }
        if n["placementStatus"] != "unconfigured" {
            if !vector(&n["position"], 3, false)
                || !vector(&n["scale"], 3, true)
                || !vector(&n["quaternionWxyz"], 4, false)
                || n["quaternionWxyz"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_f64().unwrap().powi(2))
                    .sum::<f64>()
                    < 1e-12
            {
                return Err(ApiError::bad_request(format!("Invalid pose: {id}")));
            }
        }
        match n["kind"].as_str().unwrap_or("") {
            "asset" => {
                let a = state
                    .repository
                    .asset(n["assetId"].as_str().unwrap_or(""))
                    .await?
                    .ok_or_else(|| {
                        ApiError::bad_request(format!("Referenced asset missing: {id}"))
                    })?;
                if a["type"] == "scene" {
                    return Err(ApiError::bad_request(
                        "Nested scenes are not supported by this schema",
                    ));
                }
                if n["version"] != a["version"] {
                    return Err(ApiError::conflict(format!(
                        "Referenced asset version mismatch: {id}"
                    )));
                }
            }
            "box" => {}
            "unresolved" => {}
            _ => return Err(ApiError::bad_request("Unsupported instance kind")),
        }
    }
    if c["lifecycle"] == "published"
        && (nodes.is_empty()
            || nodes.iter().any(|n| {
                n["kind"] == "unresolved"
                    || n["placementStatus"] == "unconfigured"
                    || n["status"] == "illustrative"
            })
            || c["metadata"]["composition"]["references"]
                .as_array()
                .is_some_and(|rs| rs.iter().any(|r| r["status"] != "resolved")))
    {
        return Err(ApiError::conflict(
            "Scene has missing references, unconfigured poses or illustrative geometry; cannot publish",
        ));
    }
    Ok(())
}
fn new_record(body: &Value) -> Value {
    let now = Utc::now().to_rfc3339();
    json!({"id":Uuid::new_v4().to_string(),"name":body["name"],"version":body["version"].as_str().unwrap_or("v1"),"type":body["type"].as_str().unwrap_or("object"),"lifecycle":body["lifecycle"].as_str().unwrap_or("draft"),"sourceUri":body["sourceUri"],"nativeFormat":body["nativeFormat"],"metadata":body.get("metadata").cloned().unwrap_or(json!({"schemaVersion":1,"description":"","tags":[],"source":{},"semantics":{},"artifacts":{}})),"revision":1,"createdAt":now,"updatedAt":now})
}
pub(crate) async fn create(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let c = new_record(&body);
    validate(&state, &c).await?;
    let mut tx = state
        .repository
        .pool
        .begin()
        .await
        .map_err(anyhow::Error::from)?;
    state
        .repository
        .insert_asset_tx(&mut tx, &c, None)
        .await
        .map_err(database_error)?;
    tx.commit().await.map_err(anyhow::Error::from)?;
    Ok(Json(json!({"item":c})))
}
pub(crate) async fn update(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let old = state
        .repository
        .asset(&id)
        .await?
        .ok_or_else(|| ApiError::not_found("Asset not found"))?;
    let expected = body["revision"]
        .as_i64()
        .ok_or_else(|| ApiError::bad_request("revision is required"))?;
    if expected != old["revision"] {
        return Err(ApiError::conflict(
            "Definition changed; reload before saving",
        ));
    }
    let mut c = old.clone();
    for key in [
        "name",
        "version",
        "lifecycle",
        "nativeFormat",
        "sourceUri",
        "metadata",
    ] {
        if let Some(v) = body.get(key) {
            c[key] = v.clone();
        }
    }
    if body.get("type").is_some_and(|v| v != &old["type"]) {
        return Err(ApiError::bad_request(
            "Asset type cannot change across scene/model boundaries; create a new record",
        ));
    }
    let structural = c["sourceUri"] != old["sourceUri"]
        || c["nativeFormat"] != old["nativeFormat"]
        || c["version"] != old["version"]
        || c["metadata"]["composition"] != old["metadata"]["composition"]
        || c["metadata"]["source"] != old["metadata"]["source"]
        || c["metadata"]["semantics"] != old["metadata"]["semantics"];
    if structural {
        let refs = item_references(
            &state,
            if old["type"] == "scene" {
                "scenario"
            } else {
                "asset"
            },
            &id,
        )
        .await?;
        if old["lifecycle"] != "draft"
            || old["metadata"]["contentLocked"] == true
            || !refs.blocking.is_empty()
        {
            return Err(ApiError::conflict(
                "Published or referenced definition is immutable; create a new version",
            ));
        }
        c["metadata"]["validation"] =
            json!({"status":"not_validated","reason":"definition_updated"});
    }
    validate(&state, &c).await?;
    if !state
        .repository
        .save_asset(&c, expected)
        .await
        .map_err(database_error)?
    {
        return Err(ApiError::conflict("Definition changed; reload"));
    }
    Ok(Json(json!({"item":state.repository.asset(&id).await?})))
}

pub(crate) async fn from_template(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    for key in ["name", "version"] {
        if body.get(key).is_some_and(|v| {
            !v.as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.len() <= 256)
        }) {
            return Err(ApiError::bad_request(format!("Invalid {key}")));
        }
    }
    // Resolve before opening a DB transaction; a remote read failure creates nothing.
    let Json(manifest) = asset_preview::get(State(state.clone()), Path(id.clone())).await?;
    if manifest["format"] != "robodojo-layout" {
        return Err(ApiError::bad_request(
            "This template importer supports saved RoboDojo layouts",
        ));
    }
    let source = state
        .repository
        .asset(&id)
        .await?
        .ok_or_else(|| ApiError::not_found("Template missing"))?;
    let catalog = state.repository.assets().await?;
    let mut imported = vec![];
    let mut paths = HashMap::<String, Value>::new();
    let mut nodes = vec![];
    for n in manifest["nodes"].as_array().unwrap() {
        let mut instance = json!({"instanceId":n["id"],"label":n["label"],"kind":n["kind"],"position":n["position"],"quaternionWxyz":n["quaternionWxyz"],"scale":n["scale"],"status":n["status"],"poseSource":n["poseSource"]});
        if n["kind"] == "usd" && n["status"] == "resolved" {
            let uri = n["sourceUri"].as_str().unwrap();
            let a = if let Some(a) = paths.get(uri) {
                a.clone()
            } else if let Some(a) = catalog
                .iter()
                .find(|a| a["sourceUri"] == uri && a["type"] != "scene")
            {
                a.clone()
            } else {
                let digest = hex::encode(Sha256::digest(uri));
                let a = new_record(
                    &json!({"name":format!("RoboDojo · {} · {}",n["directory"].as_str().unwrap_or("Object").split('/').rev().nth(1).unwrap_or("Object"),&digest[..8]),"version":"source-v1","type":"object","sourceUri":uri,"nativeFormat":if uri.ends_with("usdz"){"USDZ"}else{"USD"},"metadata":{"schemaVersion":1,"description":"Referenced by an imported RoboDojo saved layout. Geometry preview is not physics validation.","tags":["robodojo","scene-dependency"],"source":{},"semantics":{},"artifacts":{},"provenance":{"templateId":id}}}),
                );
                imported.push(a.clone());
                a
            };
            paths.insert(uri.into(), a.clone());
            instance["kind"] = json!("asset");
            instance["assetId"] = a["id"].clone();
            instance["version"] = a["version"].clone();
        } else if n["kind"] == "usd" {
            instance["kind"] = json!("unresolved");
            instance["sourceUri"] = n["sourceUri"].clone();
        }
        nodes.push(instance);
    }
    let c = new_record(
        &json!({"name":body["name"].as_str().unwrap_or("Align Blocks scene"),"version":body["version"].as_str().unwrap_or("v1"),"type":"scene","metadata":{"schemaVersion":1,"description":"Instantiated from saved RoboDojo layout. Missing references retained; no room replacement or simulation validation.","tags":["robodojo"],"source":{},"semantics":{"units":"meter","coordinateSystem":"Z-up / right-handed"},"artifacts":{},"composition":{"schemaVersion":1,"instances":nodes,"environment":{},"sourceLayout":{"assetId":id,"version":source["version"],"digest":manifest["digest"]},"references":manifest["references"],"warnings":manifest["warnings"]}}}),
    );
    let mut tx = state
        .repository
        .pool
        .begin()
        .await
        .map_err(anyhow::Error::from)?;
    for a in &imported {
        state
            .repository
            .insert_asset_tx(&mut tx, a, None)
            .await
            .map_err(database_error)?;
    }
    state
        .repository
        .insert_asset_tx(&mut tx, &c, None)
        .await
        .map_err(database_error)?;
    tx.commit().await.map_err(anyhow::Error::from)?;
    Ok(Json(
        json!({"item":c,"importedAssets":imported.iter().map(|a|json!({"id":a["id"],"name":a["name"]})).collect::<Vec<_>>()}),
    ))
}

pub(crate) async fn scene_manifest(state: Arc<AppState>, id: String) -> Result<Value, ApiError> {
    let c = state
        .repository
        .asset(&id)
        .await?
        .ok_or_else(|| ApiError::not_found("Scene not found"))?;
    if c["type"] != "scene" {
        return Err(ApiError::bad_request("Not a scene"));
    }
    let comp = &c["metadata"]["composition"];
    let mut nodes = vec![];
    let mut warnings = comp["warnings"].as_array().cloned().unwrap_or_default();
    let mut dependencies = vec![];
    let mut cache = HashMap::<String, Value>::new();
    for n in comp["instances"]
        .as_array()
        .ok_or_else(|| ApiError::bad_request("No scene instances"))?
    {
        let mut node = n.clone();
        node["id"] = n["instanceId"].clone();
        node["label"] = json!(
            n["label"]
                .as_str()
                .unwrap_or(n["instanceId"].as_str().unwrap_or("instance"))
        );
        if n["placementStatus"] == "unconfigured" {
            node["kind"] = json!("unresolved");
            node["status"] = json!("pose_unconfigured");
            warnings.push(json!(format!("{}: placement not configured", n["label"])));
        } else if n["kind"] == "asset" {
            let asset_id = n["assetId"].as_str().unwrap_or("");
            let asset = state.repository.asset(asset_id).await?;
            if asset.as_ref().is_none_or(|a| a["version"] != n["version"]) {
                node["kind"] = json!("unresolved");
                node["status"] = json!("reference_missing_or_changed");
            } else {
                let result = if let Some(v) = cache.get(asset_id) {
                    v.clone()
                } else {
                    match asset_preview::get(State(state.clone()), Path(asset_id.into())).await {
                        Ok(Json(v)) => {
                            cache.insert(asset_id.to_string(), v.clone());
                            v
                        }
                        Err(_) => json!({"error":"Reference could not be inspected"}),
                    }
                };
                node["sourceUri"] = asset.as_ref().unwrap()["sourceUri"].clone();
                if result["format"] == "usd" {
                    node["kind"] = json!("usd");
                    node["rootPath"] = result["rootPath"].clone();
                    node["status"] = json!("resolved");
                } else if matches!(result["format"].as_str(), Some("urdf" | "mjcf")) {
                    node["kind"] = json!("model");
                    node["entry"] = result;
                    node["status"] = json!("resolved");
                } else {
                    node["kind"] = json!("unresolved");
                    node["status"] = json!("preview_unavailable");
                }
            }
        }
        if n["kind"] != "box" {
            dependencies.push(json!({"reference":node["sourceUri"].as_str().unwrap_or(n["assetId"].as_str().unwrap_or("unresolved")),"path":n["instanceId"],"status":node["status"],"previewSupported":node["status"]=="resolved"}));
        }
        nodes.push(node);
    }
    Ok(
        json!({"format":"scene-composition","pluginId":"builtin.scene-composition","asset":{"id":id,"name":c["name"],"version":c["version"]},"nodes":nodes,"references":comp["references"].as_array().cloned().unwrap_or_default(),"dependencies":dependencies,"warnings":warnings,"xml":serde_json::to_string_pretty(comp).unwrap(),"summary":{"joints":0,"dependencies":dependencies.len()},"readOnly":true,"physicsVerified":false}),
    )
}
