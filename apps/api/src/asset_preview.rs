//! Read-only package inspection. Never execute XML, follow external URIs or write storage.
use super::*;
use axum::{extract::Query, http::header, response::IntoResponse};
use sha2::{Digest, Sha256};

const PLUGIN: &str = "builtin.robot-model";
const USD_PLUGIN: &str = "builtin.usd-asset";
#[path = "robodojo_preview.rs"]
mod robodojo;
const XML_LIMIT: usize = 1024 * 1024;
const FILE_LIMIT: usize = 32 * 1024 * 1024;
static USD_READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

fn relative(value: &str) -> Result<String, ApiError> {
    let value = value.strip_prefix("package://").unwrap_or(value);
    let value = value.trim_start_matches("./");
    if value.is_empty()
        || value.len() > 2048
        || value.starts_with('/')
        || value.contains(['\\', ':', '%', '?', '#'])
        || value.chars().any(char::is_control)
        || value
            .split('/')
            .any(|s| s.is_empty() || s == ".." || s == ".")
    {
        return Err(ApiError::bad_request(
            "Asset dependency must stay inside its package",
        ));
    }
    Ok(value.into())
}

fn inspect(xml: &str) -> Result<Value, ApiError> {
    if xml.len() > XML_LIMIT || xml.contains("<!DOCTYPE") || xml.contains("<!ENTITY") {
        return Err(ApiError::bad_request(
            "XML exceeds limit or contains forbidden DTD/entities",
        ));
    }
    let doc =
        roxmltree::Document::parse(xml).map_err(|_| ApiError::bad_request("Invalid asset XML"))?;
    if doc.descendants().count() > 20_000
        || doc
            .descendants()
            .any(|n| n.ancestors().take(130).count() > 128)
    {
        return Err(ApiError::bad_request("XML structural limit exceeded"));
    }
    let format = match doc.root_element().tag_name().name() {
        "robot" => "urdf",
        "mujoco" => "mjcf",
        _ => {
            return Err(ApiError::bad_request(
                "Expected URDF robot or MJCF mujoco root",
            ));
        }
    };
    let compiler = doc.descendants().find(|n| n.has_tag_name("compiler"));
    let mut dependencies = Vec::new();
    let mut warnings =
        vec!["Geometry preview only; not physics validation or simulation.".to_string()];
    for node in doc.descendants().filter(|n| n.is_element()) {
        if let Some(raw) = node
            .attribute("filename")
            .or_else(|| node.attribute("file"))
        {
            let dir = if format == "mjcf" {
                compiler
                    .and_then(|c| {
                        c.attribute(if node.has_tag_name("mesh") {
                            "meshdir"
                        } else {
                            "texturedir"
                        })
                        .or_else(|| c.attribute("assetdir"))
                    })
                    .unwrap_or("")
            } else {
                ""
            };
            let authored = if dir.is_empty() {
                raw.to_string()
            } else {
                format!("{}/{raw}", dir.trim_end_matches('/'))
            };
            let resolved = relative(&authored);
            let supported = resolved.as_ref().is_ok_and(|p| {
                matches!(
                    p.rsplit('.')
                        .next()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .as_str(),
                    "obj" | "glb" | "stl" | "dae" | "png" | "jpg" | "jpeg"
                )
            });
            let d = json!({"reference":raw,"path":resolved.ok(),"previewSupported":supported,"existence":"not_checked"});
            if !dependencies.contains(&d) {
                dependencies.push(d);
            }
        }
    }
    if dependencies.len() > 256 {
        return Err(ApiError::bad_request(
            "Too many asset dependencies (maximum 256)",
        ));
    }
    if format == "urdf" && !doc.descendants().any(|n| n.has_tag_name("inertial")) {
        warnings.push("No inertial elements declared; preview does not establish dynamic simulation readiness.".into());
    }
    for feature in [
        "include",
        "plugin",
        "composite",
        "flex",
        "replicate",
        "mimic",
    ] {
        if doc.descendants().any(|n| n.has_tag_name(feature)) {
            warnings.push(format!("{feature} is not expanded by this preview."));
        }
    }
    if dependencies.iter().any(|d| d["previewSupported"] != true) {
        warnings.push(
            "Some dependencies have unsupported formats or blocked paths and will not load.".into(),
        );
    }
    let joints: Vec<_> = doc.descendants().filter(|n| n.has_tag_name("joint")).take(256).map(|n| {
        json!({"name":n.attribute("name"),"type":n.attribute("type").unwrap_or("hinge"),"axis":n.attribute("axis").or_else(|| n.children().find(|c|c.has_tag_name("axis")).and_then(|c|c.attribute("xyz")))})
    }).collect();
    Ok(
        json!({"format":format,"xml":xml,"digest":hex::encode(Sha256::digest(xml.as_bytes())),"dependencies":dependencies,"joints":joints,
        "warnings":warnings,"readOnly":true,"physicsVerified":false,"limits":{"entryBytes":XML_LIMIT,"fileBytes":FILE_LIMIT,"dependencies":256},
        "summary":{"links":doc.descendants().filter(|n| n.has_tag_name("link")).count(),"bodies":doc.descendants().filter(|n| n.has_tag_name("body")).count(),"joints":joints.len(),"dependencies":dependencies.len()}}),
    )
}

async fn context(
    state: &AppState,
    id: &str,
) -> Result<(Value, ObjectStorageConfig, String), ApiError> {
    let asset = state
        .repository
        .find_in_center(id, "item", "asset")
        .await?
        .ok_or_else(|| ApiError::not_found("Asset not found"))?;
    let uri = Url::parse(asset["sourceUri"].as_str().unwrap_or(""))
        .map_err(|_| ApiError::bad_request("Asset source URI is missing or invalid"))?;
    if uri.scheme() != "s3" || uri.query().is_some() || uri.fragment().is_some() {
        return Err(ApiError::bad_request(
            "Only configured object storage asset URIs are supported",
        ));
    }
    let key = percent_encoding::percent_decode_str(uri.path().trim_start_matches('/'))
        .decode_utf8()
        .map_err(|_| ApiError::bad_request("Invalid source encoding"))?;
    let key = relative(&key)?;
    let extension = key.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    plugins::ensure_enabled(
        state,
        if matches!(extension.as_str(), "usd" | "usda" | "usdc" | "usdz") {
            USD_PLUGIN
        } else if extension == "json" {
            robodojo::PLUGIN
        } else {
            PLUGIN
        },
    )
    .await?;
    if !matches!(
        key.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "urdf" | "xml" | "mjcf" | "usd" | "usda" | "usdc" | "usdz" | "json"
    ) {
        return Err(ApiError::bad_request(
            "No 3D preview plugin supports this asset format (supported: URDF, MJCF, USD)",
        ));
    }
    let backends = state.repository.list("storage_backend").await?;
    let backend = pipeline_preflight::source_backend(&asset, &backends)
        .ok_or_else(|| ApiError::conflict("No unique storage backend matches this asset"))?;
    Ok((asset, state.object_storage.with_backend(backend), key))
}

async fn load(storage: &ObjectStorageConfig, key: &str, limit: usize) -> Result<Vec<u8>, ApiError> {
    let (code, bytes) = storage_access::request_bounded(
        storage.presign("GET", key, 120)?,
        "GET",
        None,
        None,
        limit,
    )
    .await
    .map_err(|_| ApiError::unavailable("Asset read failed, timed out or exceeded size limit"))?;
    if code != 200 || bytes.len() > limit {
        return Err(ApiError::unavailable(format!(
            "Asset read failed (HTTP {code})"
        )));
    }
    Ok(bytes)
}

pub(crate) async fn get(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (asset, storage, key) = context(&state, &id).await?;
    if key.ends_with(".json") {
        plugins::ensure_enabled(&state, USD_PLUGIN).await?;
        return Ok(Json(robodojo::manifest(&asset, &storage, &key).await?));
    }
    if is_usd(&key) {
        let identity = usd_identity(&asset);
        let package = usd_package_root(&asset, &key)?;
        let name = key.strip_prefix(&package).unwrap();
        return Ok(Json(
            json!({"format":"usd","pluginId":USD_PLUGIN,"asset":{"id":id,"name":asset["name"],"version":asset["version"],"sourceUri":asset["sourceUri"]},
          "rootPath":format!("/api/assets/{id}/preview/usd-files/{identity}/{name}"),
          "summary":{"joints":0,"dependencies":0},"dependencies":[],"warnings":[],"readOnly":true,"physicsVerified":false,
          "xml":"USD composition and geometry are decoded in an isolated browser Worker. The original asset is not modified. External references outside this package are blocked. This is not physics validation."}),
        ));
    }
    let bytes = load(&storage, &key, XML_LIMIT).await?;
    let xml =
        std::str::from_utf8(&bytes).map_err(|_| ApiError::bad_request("Asset XML is not UTF-8"))?;
    let mut result = inspect(xml)?;
    result["asset"] = json!({"id":id,"name":asset["name"],"version":asset["version"],"sourceUri":asset["sourceUri"]});
    result["pluginId"] = json!(PLUGIN);
    Ok(Json(result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileQuery {
    path: String,
    digest: String,
}

pub(crate) async fn file(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<FileQuery>,
) -> Result<axum::response::Response, ApiError> {
    let (_, storage, key) = context(&state, &id).await?;
    if is_usd(&key) {
        return Err(ApiError::bad_request(
            "Use the USD package preview endpoint",
        ));
    }
    let bytes = load(&storage, &key, XML_LIMIT).await?;
    let xml =
        std::str::from_utf8(&bytes).map_err(|_| ApiError::bad_request("Invalid XML encoding"))?;
    let inspected = inspect(xml)?;
    if inspected["digest"] != query.digest {
        return Err(ApiError::conflict("Asset entry changed; reopen preview"));
    }
    let requested = relative(&query.path)?;
    if !inspected["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["path"] == requested && d["previewSupported"] == true)
    {
        return Err(ApiError::bad_request(
            "File is not an allowed dependency of this asset entry",
        ));
    }
    let base = key
        .rsplit_once('/')
        .ok_or_else(|| ApiError::bad_request("Asset requires a package directory"))?
        .0;
    let bytes = load(&storage, &format!("{base}/{requested}"), FILE_LIMIT).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response())
}

fn is_usd(key: &str) -> bool {
    matches!(
        key.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "usd" | "usda" | "usdc" | "usdz"
    )
}

fn usd_identity(asset: &Value) -> String {
    hex::encode(Sha256::digest(format!(
        "{}:{}:{}:{}",
        asset["id"], asset["version"], asset["sourceUri"], asset["packageRootUri"]
    )))
}

pub(crate) fn validate_package_root(asset: &Value) -> Result<(), ApiError> {
    if asset["packageRootUri"]
        .as_str()
        .unwrap_or("")
        .trim()
        .is_empty()
    {
        return Ok(());
    }
    let source = Url::parse(asset["sourceUri"].as_str().unwrap_or(""))
        .map_err(|_| ApiError::bad_request("Invalid asset source URI"))?;
    let key = percent_encoding::percent_decode_str(source.path().trim_start_matches('/'))
        .decode_utf8()
        .map_err(|_| ApiError::bad_request("Invalid asset path"))?;
    usd_package_root(asset, &key).map(|_| ())
}

fn usd_package_root(asset: &Value, entry: &str) -> Result<String, ApiError> {
    let Some(raw) = asset["packageRootUri"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    else {
        return entry
            .rsplit_once('/')
            .map(|(parent, _)| format!("{parent}/"))
            .ok_or_else(|| ApiError::bad_request("USD requires a package directory"));
    };
    let source = Url::parse(asset["sourceUri"].as_str().unwrap_or(""))
        .map_err(|_| ApiError::bad_request("Invalid source URI"))?;
    // Check raw segments before URL normalization can erase traversal.
    let path = raw
        .split_once("://")
        .and_then(|(_, s)| s.split_once('/'))
        .map(|(_, p)| p)
        .ok_or_else(|| ApiError::bad_request("Package root must be a directory URI"))?;
    let path = relative(path.trim_end_matches('/'))?;
    let root = Url::parse(raw).map_err(|_| ApiError::bad_request("Invalid package root URI"))?;
    if root.scheme() != "s3"
        || root.scheme() != source.scheme()
        || root.host_str() != source.host_str()
        || root.port().is_some()
        || !root.username().is_empty()
        || root.password().is_some()
        || root.query().is_some()
        || root.fragment().is_some()
        || !raw.ends_with('/')
        || !entry.starts_with(&format!("{path}/"))
    {
        return Err(ApiError::bad_request(
            "Package root must be a non-root ancestor directory in the same asset bucket",
        ));
    }
    Ok(format!("{path}/"))
}

fn usd_package_key(package: &str, path: &str) -> Result<String, ApiError> {
    let path = relative(path)?;
    if !matches!(
        path.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "usd" | "usda" | "usdc" | "usdz" | "png" | "jpg" | "jpeg" | "webp"
    ) {
        return Err(ApiError::bad_request(
            "Unsupported USD package dependency type",
        ));
    }
    Ok(format!("{package}{path}"))
}

/// Package-scoped read broker: no remote URLs or credentials reach the worker.
/// Only geometry layers and raster textures beneath the registered entry directory.
pub(crate) async fn usd_file(
    State(state): State<Arc<AppState>>,
    Path((id, identity, path)): Path<(String, String, String)>,
) -> Result<axum::response::Response, ApiError> {
    let (asset, storage, key) = context(&state, &id).await?;
    if (!is_usd(&key) && !key.ends_with(".json"))
        || (is_usd(&key) && identity != usd_identity(&asset))
    {
        return Err(ApiError::conflict(
            "Asset definition changed; reopen preview",
        ));
    }
    let package = if key.ends_with(".json") {
        plugins::ensure_enabled(&state, USD_PLUGIN).await?;
        // Validate the saved layout before granting access to its bounded package.
        let bytes = load(&storage, &key, XML_LIMIT).await?;
        if identity != robodojo::identity(&asset, &bytes) {
            return Err(ApiError::conflict("Layout changed; reopen preview"));
        }
        robodojo::compile(&bytes)?;
        robodojo::package_root(&asset, &key)?
    } else {
        usd_package_root(&asset, &key)?
    };
    let key = usd_package_key(&package, &path)?;
    let _permit = USD_READS
        .try_acquire()
        .map_err(|_| ApiError::unavailable("USD preview read limit reached; retry shortly"))?;
    let bytes = load(&storage, &key, 64 * 1024 * 1024).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response())
}

pub(crate) async fn scene(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if state
        .repository
        .asset(&id)
        .await?
        .is_some_and(|c| c["type"] == "scene")
    {
        plugins::ensure_enabled(&state, "builtin.scene-composition").await?;
        return Ok(Json(
            json!({"entry":super::asset_library::scene_manifest(state,id).await?,"layoutAvailable":true,"physicsVerified":false}),
        ));
    }
    plugins::ensure_enabled(&state, PLUGIN).await?;
    let scene = state
        .repository
        .find_in_center(&id, "item", "scenario")
        .await?
        .ok_or_else(|| ApiError::not_found("Scene not found"))?;
    let mut bindings = Vec::new();
    for (role, field) in [
        ("robot", "robotAssetId"),
        ("environment", "environmentAssetId"),
    ] {
        if let Some(asset_id) = scene[field].as_str().filter(|s| !s.is_empty()) {
            let a = state
                .repository
                .find_in_center(asset_id, "item", "asset")
                .await?;
            bindings.push(json!({"role":role,"assetId":asset_id,"asset":a.map(|a|json!({"name":a["name"],"version":a["version"],"nativeFormat":a["nativeFormat"]})),"placement":null}));
        }
    }
    Ok(Json(
        json!({"sceneId":id,"name":scene["name"],"version":scene["version"],"bindings":bindings,"layoutAvailable":false,"physicsVerified":false,
        "warning":"This scene stores asset bindings, not instance transforms. Inspect each bound asset; no assembled layout or physics result is implied."}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usd_broker_is_package_scoped_and_definition_bound() {
        assert_eq!(
            usd_package_key("assets/H1/", "payloads/base.usda").unwrap(),
            "assets/H1/payloads/base.usda"
        );
        for path in [
            "../secret.usd",
            "%2e%2e/x.usd",
            "/x.usd",
            "https://evil/a.usd",
            "file:///etc/passwd",
            "script.py",
            "a.usd?token=x",
        ] {
            assert!(usd_package_key("assets/H1/", path).is_err());
        }
        let a = json!({"id":"a","version":"v1","sourceUri":"s3://b/a.usd"});
        let mut b = a.clone();
        b["sourceUri"] = json!("s3://b/other.usd");
        assert_ne!(usd_identity(&a), usd_identity(&b));
        let mut a = json!({"sourceUri":"s3://b/assets/Isaac/Environments/w.usd"});
        assert_eq!(
            usd_package_root(&a, "assets/Isaac/Environments/w.usd").unwrap(),
            "assets/Isaac/Environments/"
        );
        a["packageRootUri"] = json!("s3://b/assets/Isaac/");
        assert_eq!(
            usd_package_root(&a, "assets/Isaac/Environments/w.usd").unwrap(),
            "assets/Isaac/"
        );
        for root in [
            "s3://b/",
            "s3://other/assets/",
            "s3://b/assets/Other/",
            "s3://b/assets/../",
            "https://b/assets/",
            "s3://b/assets/%2e%2e/",
            "s3://b/assets/?x/",
        ] {
            a["packageRootUri"] = json!(root);
            assert!(validate_package_root(&a).is_err(), "{root}");
        }
    }
    #[test]
    fn blocks_unsafe_dependencies_and_entities() {
        for p in [
            "../a.obj",
            "/a.obj",
            "../../a.obj",
            "https://x/a.obj",
            "a%2f.obj",
            "a\\x.obj",
            "a//x.obj",
        ] {
            assert!(relative(p).is_err(), "{p}");
        }
        assert!(
            inspect("<!DOCTYPE robot [<!ENTITY x SYSTEM 'file:///etc/passwd'>]><robot/>").is_err()
        );
        assert!(inspect("<robot>").is_err());
        assert_eq!(relative("./meshes/a.obj").unwrap(), "meshes/a.obj");
    }
    #[test]
    fn parses_direct_dependencies_without_claiming_existence() {
        let r=inspect(r#"<robot name="r"><link name="base"><visual><geometry><mesh filename="package://meshes/a.glb"/></geometry></visual></link><joint name="a" type="fixed"/></robot>"#).unwrap();
        assert_eq!(r["format"], "urdf");
        assert_eq!(r["dependencies"][0]["path"], "meshes/a.glb");
        assert_eq!(r["physicsVerified"], false);
        let m=inspect(r#"<mujoco><compiler meshdir="meshes"/><asset><mesh file="x.obj"/><mesh file="../bad.obj"/></asset><worldbody><body/></worldbody></mujoco>"#).unwrap();
        assert_eq!(m["dependencies"][0]["path"], "meshes/x.obj");
        assert_eq!(m["dependencies"][1]["previewSupported"], false);
    }

    #[test]
    fn bounds_xml_and_dependency_work() {
        assert!(inspect(&format!("<robot>{}</robot>", " ".repeat(XML_LIMIT))).is_err());
        assert!(
            inspect(&format!(
                "<robot>{}{}</robot>",
                "<link>".repeat(130),
                "</link>".repeat(130)
            ))
            .is_err()
        );
        let meshes = (0..257)
            .map(|i| format!("<mesh filename='mesh{i}.obj'/>"))
            .collect::<String>();
        assert!(inspect(&format!("<robot>{meshes}</robot>")).is_err());
        assert!(inspect("<html/>").is_err());
        let m = inspect(r#"<mujoco><compiler assetdir="shared" texturedir="images"/><asset><mesh file="a.obj"/><texture file="a.png"/></asset><include file="external.xml"/></mujoco>"#).unwrap();
        assert_eq!(m["dependencies"][0]["path"], "shared/a.obj");
        assert_eq!(m["dependencies"][1]["path"], "images/a.png");
        assert_eq!(m["dependencies"][2]["previewSupported"], false);
        assert!(
            m["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w.as_str().unwrap().contains("include"))
        );
    }
}
