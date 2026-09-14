//! Saved RoboDojo layouts, not arbitrary JSON programs. No sampling or execution.
use super::*;
pub(super) const PLUGIN: &str = "builtin.robodojo-layout";

pub(super) fn identity(asset: &Value, bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(format!(
        "{}:{}",
        usd_identity(asset),
        hex::encode(Sha256::digest(bytes))
    )))
}

pub(super) fn package_root(asset: &Value, key: &str) -> Result<String, ApiError> {
    if asset["packageRootUri"]
        .as_str()
        .is_some_and(|s| !s.is_empty())
    {
        return usd_package_root(asset, key);
    }
    key.split_once("/Assets/Eval_Layout/")
        .map(|(prefix, _)| format!("{prefix}/Assets/"))
        .ok_or_else(|| {
            ApiError::bad_request(
                "RoboDojo layout requires an Assets/Eval_Layout path or explicit packageRootUri",
            )
        })
}

fn segment(v: &Value) -> Result<&str, ApiError> {
    v.as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_- .".contains(&c))
                && !s.contains("..")
                && *s != "."
        })
        .ok_or_else(|| ApiError::bad_request("Invalid RoboDojo reference name"))
}
fn vector(v: &Value, n: usize) -> Result<Vec<f64>, ApiError> {
    let a = v
        .as_array()
        .filter(|a| a.len() == n)
        .ok_or_else(|| ApiError::bad_request("Missing or invalid saved transform"))?;
    a.iter()
        .map(|v| {
            v.as_f64()
                .filter(|f| f.is_finite() && f.abs() < 10000.0)
                .ok_or_else(|| ApiError::bad_request("Invalid transform number"))
        })
        .collect()
}
fn node(id: &str, kind: &str, v: &Value) -> Result<Value, ApiError> {
    let position = vector(&v["default_pos"], 3)?;
    let q = vector(
        v.get("default_ori")
            .or_else(|| v.get("default_rot"))
            .unwrap_or(&json!([1, 0, 0, 0])),
        4,
    )?;
    let norm = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    if norm < 1e-8 {
        return Err(ApiError::bad_request("Zero quaternion"));
    }
    let scale = vector(v.get("scale").unwrap_or(&json!([1, 1, 1])), 3)?;
    if scale.iter().any(|x| *x <= 0.0) {
        return Err(ApiError::bad_request("Scale must be positive"));
    }
    Ok(
        json!({"id":id,"label":v["label"].as_str().unwrap_or(id),"kind":kind,"position":position,"quaternionWxyz":q.iter().map(|x|x/norm).collect::<Vec<_>>(),"scale":scale,"poseSource":"saved default_pos/default_ori (world, meters, Z-up)","status":"pending"}),
    )
}

pub(super) fn compile(bytes: &[u8]) -> Result<Value, ApiError> {
    if bytes.len() > XML_LIMIT {
        return Err(ApiError::bad_request("Layout exceeds 1 MiB"));
    }
    let layout: Value =
        serde_json::from_slice(bytes).map_err(|_| ApiError::bad_request("Invalid layout JSON"))?;
    if !layout["Rigid"].is_object() || !layout["Table"].is_object() {
        return Err(ApiError::bad_request(
            "No matching layout plugin: expected a saved RoboDojo Rigid/Table layout",
        ));
    }
    let mut nodes = Vec::new();
    let mut warnings = vec!["Read-only saved poses; no physics, resampling or robot insertion. No robot placement is declared by this layout.".to_string()];
    for section in ["Rigid", "Geometry"] {
        if let Some(groups) = layout[section].as_object() {
            for instances in groups.values() {
                for v in instances
                    .as_array()
                    .ok_or_else(|| ApiError::bad_request("Expected instance array"))?
                {
                    if nodes.len() >= 64 {
                        return Err(ApiError::bad_request("Layout instance limit (64) exceeded"));
                    }
                    let category = segment(&v["category"])?;
                    let index = v["category_idx"]
                        .as_u64()
                        .filter(|i| *i <= 99999)
                        .ok_or_else(|| ApiError::bad_request("Invalid category index"))?;
                    let mut n = node(&format!("{section}-{}", nodes.len()), "usd", v)?;
                    n["directory"] =
                        json!(format!("Object/RoboDojo/{section}/{category}/{index:05}"));
                    n["selection"] = json!("object");
                    if v["visual"].as_object().is_some_and(|o| !o.is_empty()) {
                        warnings.push(format!("{}: visual overrides are not applied", n["label"]));
                    }
                    nodes.push(n);
                }
            }
        }
    }
    let mut table = node("Table", "box", &layout["Table"])?;
    table["status"] = json!("procedural");
    nodes.push(table);
    if layout["Ground"].is_object() {
        let g = &layout["Ground"];
        if g["geometry"] == "cube" && g["axis"] == "Z" {
            let mut ground = node("Ground", "box", g)?;
            let thickness = g["thickness"]
                .as_f64()
                .filter(|f| *f > 0.0 && *f < 10.0)
                .ok_or_else(|| ApiError::bad_request("Invalid ground thickness"))?;
            ground["scale"] = json!([4, 4, thickness]);
            ground["position"][2] =
                json!(ground["position"][2].as_f64().unwrap() - thickness / 2.0);
            ground["status"] = json!("illustrative");
            ground["poseSource"] = json!(
                "Ground top from default_pos; 4m preview extent, runtime env_spacing is absent"
            );
            nodes.push(ground);
            warnings.push("Ground horizontal extent is illustrative (4m): runtime env_spacing is not stored in the layout.".into());
        } else {
            warnings.push("Ground geometry/axis is unsupported and omitted.".into());
        }
    }
    if layout["Room"].is_object() {
        let name = segment(&layout["Room"]["default"])?;
        let mut room = node("Room", "usd", &layout["Room"])?;
        room["directory"] = json!(format!("Room/{name}"));
        room["selection"] = json!("single_usd");
        nodes.push(room);
    }
    let mut references = Vec::new();
    for (role, value) in [
        ("Table material", &layout["Table"]["default"]),
        ("Ground material", &layout["Ground"]["materials"]["default"]),
    ] {
        if !value.is_null() {
            references.push(json!({"role":role,"directory":format!("Material/{}",segment(value)?),"selection":"mdl","status":"pending"}));
        }
    }
    if !layout["Background"]["category_name"].is_null() {
        references.push(json!({"role":"Background HDR","directory":"Background","filename":segment(&layout["Background"]["category_name"])? ,"selection":"exact","status":"pending"}));
    }
    for key in layout.as_object().unwrap().keys() {
        if !["Rigid", "Geometry", "Room", "Table", "Ground", "Background"].contains(&key.as_str()) {
            warnings.push(format!("Unsupported layout section omitted: {key}"));
        }
    }
    warnings.push("MDL materials and HDR illumination are not rendered; neutral preview lighting and materials are used.".into());
    Ok(
        json!({"format":"robodojo-layout","pluginId":PLUGIN,"nodes":nodes,"references":references,"warnings":warnings,"xml":String::from_utf8_lossy(bytes),"digest":hex::encode(Sha256::digest(bytes)),"readOnly":true,"physicsVerified":false,"sceneComplete":false,"summary":{"joints":0,"dependencies":0}}),
    )
}

async fn resolve(storage: &ObjectStorageConfig, root: &str, reference: &mut Value) {
    let dir = reference["directory"].as_str().unwrap_or("");
    let listing = match dataset_preview::list(storage, root, dir, "", 50).await {
        Ok(v) => v,
        Err(_) => {
            reference["status"] = json!("read_error");
            return;
        }
    };
    if listing["isTruncated"] == true {
        reference["status"] = json!("ambiguous_listing");
        return;
    }
    let files = listing["files"].as_array().cloned().unwrap_or_default();
    let selection = reference["selection"].as_str().unwrap_or("");
    let candidates: Vec<_> = files
        .iter()
        .filter(|f| {
            let n = f["name"].as_str().unwrap_or("");
            match selection {
                "object" => n == "object.usdz" || n == "object.usd",
                "single_usd" => is_usd(n),
                "mdl" => n.ends_with(".mdl"),
                "exact" => f["name"] == reference["filename"],
                _ => false,
            }
        })
        .collect();
    let chosen = if selection == "object" {
        candidates
            .iter()
            .find(|f| f["name"] == "object.usdz")
            .or_else(|| candidates.first())
            .copied()
    } else if candidates.len() == 1 {
        Some(candidates[0])
    } else {
        None
    };
    if let Some(f) = chosen {
        let path = format!("{dir}/{}", f["name"].as_str().unwrap());
        reference["path"] = json!(path);
        reference["status"] = json!("resolved");
        reference["sizeBytes"] = f["sizeBytes"].clone();
    } else {
        reference["status"] = json!(if candidates.is_empty() {
            "missing"
        } else {
            "ambiguous"
        });
    }
}

pub(super) async fn manifest(
    asset: &Value,
    storage: &ObjectStorageConfig,
    key: &str,
) -> Result<Value, ApiError> {
    let bytes = load(storage, key, XML_LIMIT).await?;
    let mut result = compile(&bytes)?;
    let root = package_root(asset, key)?;
    let uri = Url::parse(asset["sourceUri"].as_str().unwrap()).unwrap();
    let package_uri = format!("{}://{}/{root}", uri.scheme(), uri.host_str().unwrap());
    let mut cache = std::collections::BTreeMap::<String, Value>::new();
    for field in ["nodes", "references"] {
        for item in result[field].as_array_mut().unwrap() {
            if item["directory"].is_null() {
                continue;
            }
            let cache_key = format!(
                "{}:{}:{}",
                item["directory"], item["selection"], item["filename"]
            );
            if let Some(resolved) = cache.get(&cache_key) {
                for key in ["path", "status", "sizeBytes"] {
                    item[key] = resolved[key].clone();
                }
            } else {
                resolve(storage, &root, item).await;
                cache.insert(cache_key, item.clone());
            }
            item["sourceUri"] = json!(format!(
                "{package_uri}{}",
                item["path"]
                    .as_str()
                    .unwrap_or(item["directory"].as_str().unwrap())
            ));
            if item["kind"] == "usd" && item["status"] == "resolved" {
                item["rootPath"] = json!(format!(
                    "/api/assets/{}/preview/usd-files/{}/{}",
                    asset["id"].as_str().unwrap(),
                    identity(asset, &bytes),
                    item["path"].as_str().unwrap()
                ));
            }
        }
    }
    let deps: Vec<_> = result["nodes"].as_array().unwrap().iter().chain(result["references"].as_array().unwrap().iter()).filter(|n| !n["directory"].is_null()).map(|n| json!({"reference":n["sourceUri"],"path":n["path"],"status":n["status"],"previewSupported":n["kind"] == "usd" && n["status"] == "resolved"})).collect();
    result["summary"]["dependencies"] = json!(deps.len());
    result["dependencies"] = json!(deps);
    result["asset"] = json!({"id":asset["id"],"name":asset["name"],"version":asset["version"],"sourceUri":asset["sourceUri"]});
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Value {
        json!({"Rigid":{"cube":[{"category":"cube","category_idx":0,"default_pos":[0,0,0.7825],"default_ori":[2,0,0,0],"scale":[1,1,1]}]},"Table":{"default_pos":[0,0,0.74],"default_ori":[1,0,0,0],"scale":[1.4,1.1,0.05]}})
    }
    #[test]
    fn saved_world_pose_and_reference() {
        assert_ne!(
            identity(&json!({"id":"a"}), b"layout-v1"),
            identity(&json!({"id":"a"}), b"layout-v2")
        );
        let r = compile(fixture().to_string().as_bytes()).unwrap();
        assert_eq!(
            r["nodes"][0]["directory"],
            "Object/RoboDojo/Rigid/cube/00000"
        );
        assert_eq!(r["nodes"][0]["quaternionWxyz"], json!([1.0, 0.0, 0.0, 0.0]));
        let cube_bottom = r["nodes"][0]["position"][2].as_f64().unwrap() - 0.035 / 2.0;
        let table_top = r["nodes"][1]["position"][2].as_f64().unwrap() + 0.05 / 2.0;
        assert!((cube_bottom - table_top).abs() < 1e-10);
        assert_eq!(r["sceneComplete"], false);
    }
    #[test]
    fn rejects_unsafe_or_incomplete_layout() {
        for value in [json!("../cube"), json!("https://bad"), json!("a%2fb")] {
            let mut v = fixture();
            v["Rigid"]["cube"][0]["category"] = value;
            assert!(compile(v.to_string().as_bytes()).is_err());
        }
        let mut v = fixture();
        v["Rigid"]["cube"][0]["default_pos"] = Value::Null;
        assert!(compile(v.to_string().as_bytes()).is_err());
        let mut v = fixture();
        v["Rigid"]["cube"][0]["default_ori"] = json!([0, 0, 0, 0]);
        assert!(compile(v.to_string().as_bytes()).is_err());
        assert!(compile(b"{}").is_err());
        assert!(package_root(&json!({}), "a/layout.json").is_err());
        assert_eq!(
            package_root(&json!({}), "a/Assets/Eval_Layout/x.json").unwrap(),
            "a/Assets/"
        );
    }
}
