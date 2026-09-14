//! Trusted built-in capability registry. Settings can enable/disable installed code,
//! never supply executable paths, URLs, scripts, permissions or a new plugin manifest.
use super::*;
use crate::platform_settings::Setting;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::LazyLock};

const SETTING_ID: &str = "setting-plugins";
const SOURCE: &str = include_str!("plugins.json");

static INSTALLED: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let registry: Value = serde_json::from_str(SOURCE).expect("built-in plugin registry");
    registry["plugins"]
        .as_array()
        .expect("plugins array")
        .iter()
        .map(|manifest| {
            let mut plugin = manifest.clone();
            // The digest binds only this installed capability and its shared preview
            // host, never mutable enablement settings or unrelated execution operators.
            let implementation = match manifest["id"].as_str() {
                Some("builtin.scene-composition") => concat!(
                    include_str!("asset_library.rs"),
                    include_str!("../../web/robodojo-model.js")
                ),
                Some("builtin.robodojo-layout") => concat!(
                    include_str!("robodojo_preview.rs"),
                    include_str!("asset_preview.rs"),
                    include_str!("../../web/robodojo-model.js"),
                    include_str!("../../web/usd-model.js")
                ),
                Some("builtin.lerobot") => include_str!("dataset_reader.rs"),
                Some("builtin.usd") => include_str!("usd_preview.rs"),
                Some("builtin.robot-model") => concat!(
                    include_str!("asset_preview.rs"),
                    include_str!("../../web/asset-preview.js"),
                    include_str!("../../web/asset-model.js")
                ),
                Some("builtin.usd-asset") => concat!(
                    include_str!("asset_preview.rs"),
                    include_str!("../../web/usd-model.js"),
                    include_str!("../../web/usd-worker.js"),
                    include_str!("../../web/asset-preview.js")
                ),
                _ => "", // File renderers are implemented by the shared preview host.
            };
            let helper = if manifest["id"] == "builtin.lerobot" {
                concat!(
                    include_str!("lerobot_parquet.py"),
                    include_str!("parquet_reader.rs"),
                    include_str!("dataset_series.rs")
                )
            } else {
                ""
            };
            plugin["digest"] = json!(format!(
                "sha256:{}",
                hex::encode(Sha256::digest(format!(
                    "{}{}{}{}{}{}",
                    manifest,
                    implementation,
                    helper,
                    include_str!("dataset_preview.rs"),
                    include_str!("plugins.rs"),
                    concat!(
                        include_str!("../../web/asset-viewer.js"),
                        include_str!("../../web/asset-preview-plugins.js")
                    )
                )))
            ));
            plugin
        })
        .collect()
});

fn installed() -> Vec<Value> {
    INSTALLED.clone()
}

async fn enabled_overrides(state: &AppState) -> Result<BTreeMap<String, bool>, ApiError> {
    let setting = state.repository.platform_setting(Setting::Plugins).await?;
    match setting {
        None => Ok(BTreeMap::new()),
        Some(value) => serde_json::from_value(value["enabled"].clone())
            .map_err(|_| ApiError::conflict("Plugin configuration is invalid; preview is not available to avoid circumventing disabled settings")),
    }
}

fn effective(overrides: &BTreeMap<String, bool>) -> Vec<Value> {
    installed()
        .into_iter()
        .map(|mut plugin| {
            if let Some(enabled) = overrides.get(plugin["id"].as_str().unwrap()) {
                plugin["enabled"] = json!(enabled);
            }
            plugin
        })
        .collect()
}

pub(crate) async fn catalog(state: &AppState) -> Result<Vec<Value>, ApiError> {
    Ok(effective(&enabled_overrides(state).await?))
}

/// Raw directories remain usable when plugin settings cannot be loaded. The
/// empty catalog is deliberately fail-closed: no renderer or signed URL is granted.
pub(crate) async fn preview_catalog(state: &AppState) -> (Vec<Value>, Option<&'static str>) {
    match catalog(state).await {
        Ok(plugins) => (plugins, None),
        Err(_) => (
            Vec::new(),
            Some("Preview plugins are unavailable; raw directory browsing is still available."),
        ),
    }
}

pub(crate) async fn ensure_enabled(state: &AppState, id: &str) -> Result<Value, ApiError> {
    let plugin = catalog(state)
        .await?
        .into_iter()
        .find(|p| p["id"] == id)
        .ok_or_else(|| ApiError::not_found("Plugin Not Installed"))?;
    if plugin["enabled"] != true || plugin["availability"] != "available" {
        return Err(ApiError::conflict(format!(
            "Plugin {id} is disabled or not available; continue browsing the original directory"
        )));
    }
    Ok(plugin)
}

/// Candidate routing only. The selected API must still validate bytes and its
/// own bounded contract before creating any URL or returning decoded content.
pub(crate) fn file_preview(plugins: &[Value], key: &str) -> Option<Value> {
    let (_, extension) = key.rsplit_once('.')?;
    let extension = extension.to_ascii_lowercase();
    plugins.iter().find(|plugin| {
        plugin["scope"] == "file" && plugin["enabled"] == true
            && plugin["availability"] == "available"
            && plugin["extensions"].as_array().is_some_and(|v| v.iter().any(|e| e.as_str() == Some(&extension)))
    }).map(|plugin| json!({"pluginId":plugin["id"],"renderer":plugin["renderer"],"pluginVersion":plugin["version"],"pluginDigest":plugin["digest"],"match":"extension_hint"}))
}

pub(crate) async fn get(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"plugins":catalog(&state).await?,"trustPolicy":"builtin_only","installationSupported":false}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PluginInput {
    enabled: bool,
}

pub(crate) async fn configure(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(input): Json<PluginInput>,
) -> Result<Json<Value>, ApiError> {
    if !installed().iter().any(|p| p["id"] == id) {
        return Err(ApiError::not_found(
            "Plugin not installed; cannot register any code by configuration",
        ));
    }
    // API writes already hold metadata_write_gate. Use a separate settings lock
    // instead of re-locking it (which would deadlock), including for direct calls.
    let lock = {
        let mut locks = state.run_locks.lock().await;
        locks
            .entry(SETTING_ID.into())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    let _guard = lock.lock().await;
    let mut overrides = enabled_overrides(&state).await?;
    overrides.insert(id.clone(), input.enabled);
    state
        .repository
        .save_platform_setting(
            Setting::Plugins,
            &json!({
                "id":SETTING_ID,"enabled":overrides,"updatedAt":Utc::now().to_rfc3339()
            }),
        )
        .await?;
    let plugin = catalog(&state)
        .await?
        .into_iter()
        .find(|p| p["id"] == id)
        .unwrap();
    Ok(Json(json!({"plugin":plugin})))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn state() -> Arc<AppState> {
        let config = AppConfig::for_test();
        let repository = MetadataRepository::connect(&config.database_url, false)
            .await
            .unwrap();
        repository.migrate_platform_settings().await.unwrap();
        Arc::new(AppState {
            metadata_write_gate: tokio::sync::Mutex::new(()),
            run_locks: tokio::sync::Mutex::new(HashMap::new()),
            repository,
            object_storage: config.object_storage,
            credential_dir: config.credential_dir,
            database_kind: "sqlite".into(),
            database_location: "memory".into(),
            database_source: "test".into(),
            startup_database_configuration: None,
        })
    }

    #[test]
    fn registry_routes_only_known_enabled_file_plugins() {
        let catalog = effective(&BTreeMap::new());
        assert_eq!(catalog.len(), 9);
        assert_eq!(
            file_preview(&catalog, "camera/RGB.MP4").unwrap()["pluginId"],
            "builtin.video"
        );
        assert_eq!(
            file_preview(&catalog, "scene.usdc").unwrap()["renderer"],
            "usd"
        );
        assert!(file_preview(&catalog, "frames.parquet").is_none());
        assert!(file_preview(&catalog, "evil.html").is_none());
        assert!(file_preview(&catalog, "clip.mp4.exe").is_none());
        let disabled = effective(&BTreeMap::from([("builtin.video".into(), false)]));
        assert!(file_preview(&disabled, "clip.mp4").is_none());
        assert_eq!(catalog[0]["digest"], disabled[0]["digest"]);
        assert!(
            catalog.iter().all(|p| p["runtime"] == "builtin"
                && p["digest"].as_str().is_some_and(|s| s.len() == 71))
        );
    }

    #[test]
    fn settings_cannot_install_code_or_grant_permissions() {
        for body in [
            json!({"enabled":true,"entrypoint":"evil.py"}),
            json!({"enabled":"true"}),
            json!({"enabled":true,"permissions":["*"]}),
        ] {
            assert!(serde_json::from_value::<PluginInput>(body).is_err());
        }
    }

    #[tokio::test]
    async fn enablement_is_persisted_and_preview_routes_enforce_it_before_io() {
        let state = state().await;
        for id in [
            "builtin.video",
            "builtin.json",
            "builtin.text",
            "builtin.lerobot",
            "builtin.usd",
        ] {
            let _ = configure(
                State(state.clone()),
                Path(id.into()),
                Json(PluginInput { enabled: false }),
            )
            .await
            .unwrap();
            assert!(ensure_enabled(&state, id).await.is_err());
        }
        let stored = state
            .repository
            .platform_setting(Setting::Plugins)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored["enabled"]["builtin.video"], false);
        let media = dataset_preview::media(
            State(state.clone()),
            Path("not-loaded".into()),
            Json(dataset_preview::ObjectRequest {
                key: "clip.mp4".into(),
                etag: None,
            }),
        )
        .await;
        let metadata = dataset_preview::metadata(
            State(state.clone()),
            Path("not-loaded".into()),
            Json(dataset_preview::ObjectRequest {
                key: "info.json".into(),
                etag: None,
            }),
        )
        .await;
        let text = dataset_preview::document(
            State(state.clone()),
            Path("not-loaded".into()),
            Json(dataset_preview::ObjectRequest {
                key: "README.md".into(),
                etag: None,
            }),
        )
        .await;
        let reader =
            dataset_reader::describe(State(state.clone()), Path("not-loaded".into())).await;
        let usd = usd_preview::inspect(
            State(state.clone()),
            Path("not-loaded".into()),
            Json(dataset_preview::ObjectRequest {
                key: "scene.usda".into(),
                etag: None,
            }),
        )
        .await;
        let legacy_video =
            storage_access::sample_preview(State(state.clone()), Path("not-loaded".into())).await;
        let capture_video = indoor::preview(State(state.clone()), Path("not-loaded".into())).await;
        let curves = dataset_series::read(
            State(state.clone()),
            Path("not-loaded".into()),
            Json(serde_json::from_value(json!({"episodeIndex":0,"columns":["action"]})).unwrap()),
        )
        .await;
        for (entrypoint, result) in [
            ("file video", media),
            ("file JSON", metadata),
            ("file text", text),
            ("dataset reader", reader),
            ("dataset curves", curves),
            ("USD inspection", usd),
            ("legacy video", legacy_video),
            ("simulation video", capture_video),
        ] {
            assert_eq!(
                result.unwrap_err().into_response().status(),
                StatusCode::CONFLICT,
                "{entrypoint} must enforce plugin enablement before any business lookup or network access"
            );
        }
        let _ = configure(
            State(state.clone()),
            Path("builtin.video".into()),
            Json(PluginInput { enabled: true }),
        )
        .await
        .unwrap();
        assert!(ensure_enabled(&state, "builtin.video").await.is_ok());
        assert!(ensure_enabled(&state, "arbitrary.plugin").await.is_err());
        assert!(
            configure(
                State(state.clone()),
                Path("arbitrary.plugin".into()),
                Json(PluginInput { enabled: true })
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn corrupt_configuration_fails_closed() {
        let state = state().await;
        state
            .repository
            .save_platform_setting(
                Setting::Plugins,
                &json!({"enabled":{"builtin.video":"false"}}),
            )
            .await
            .unwrap();
        assert!(ensure_enabled(&state, "builtin.video").await.is_err());
        let (catalog, warning) = preview_catalog(&state).await;
        assert!(catalog.is_empty());
        assert!(warning.is_some());
        assert!(file_preview(&catalog, "still-visible.mp4").is_none());
    }

    #[tokio::test]
    async fn concurrent_toggles_preserve_both_overrides() {
        let state = state().await;
        let (video, text) = tokio::join!(
            configure(
                State(state.clone()),
                Path("builtin.video".into()),
                Json(PluginInput { enabled: false })
            ),
            configure(
                State(state.clone()),
                Path("builtin.text".into()),
                Json(PluginInput { enabled: false })
            )
        );
        assert!(video.is_ok());
        assert!(text.is_ok());
        assert!(ensure_enabled(&state, "builtin.video").await.is_err());
        assert!(ensure_enabled(&state, "builtin.text").await.is_err());
        assert!(ensure_enabled(&state, "builtin.json").await.is_ok());
    }

    #[tokio::test]
    async fn readonly_reader_routes_do_not_wait_for_the_business_write_gate() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;
        let state = state().await;
        let app = Router::new()
            .route(
                "/api/datasets/{dataset_id}/reader/sample",
                post(|| async { StatusCode::NO_CONTENT }),
            )
            .route(
                "/api/datasets/{dataset_id}/reader/series",
                post(|| async { StatusCode::NO_CONTENT }),
            )
            .route(
                "/api/datasets/{dataset_id}/reader/series/edit",
                post(|| async { StatusCode::NO_CONTENT }),
            )
            .layer(axum::middleware::from_fn_with_state(
                state.clone(),
                metadata_write_guard,
            ))
            .with_state(state.clone());
        let _guard = state.metadata_write_gate.lock().await;
        for path in [
            "/api/datasets/test/reader/sample",
            "/api/datasets/test/reader/series",
        ] {
            let response = tokio::time::timeout(
                std::time::Duration::from_millis(100),
                app.clone().oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                ),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
        }
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(30),
                app.oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/datasets/test/reader/series/edit")
                        .body(Body::empty())
                        .unwrap()
                )
            )
            .await
            .is_err()
        );
    }
}
