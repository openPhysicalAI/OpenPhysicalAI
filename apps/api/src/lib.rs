#![recursion_limit = "256"]

mod asset_library;
#[cfg(test)]
mod asset_library_tests;
mod asset_preview;
mod asset_store;
mod assistant_agent;
mod assistant_catalog;
mod assistant_runtime;
mod assistant_sessions;
mod assistant_workflows;
mod business_store;
#[cfg(test)]
mod business_store_tests;
mod data_pipelines;
#[cfg(test)]
mod database_review_tests;
mod dataset_card;
mod dataset_catalog;
mod dataset_evidence;
mod dataset_identity;
mod dataset_model;
#[cfg(test)]
mod dataset_model_tests;
mod dataset_preparation;
mod dataset_preview;
mod dataset_reader;
mod dataset_record_services;
mod dataset_records_migration;
mod dataset_references;
mod dataset_series;
mod dataset_store;
mod dataset_tags;
mod datasets_api;
mod domain;
mod entity_model;
mod execution_runtime;
mod executor;
mod humanoid;
mod indoor;
#[cfg(test)]
mod integrity_tests;
mod k8s_gateway;
mod lineage;
mod lineage_store;
#[cfg(test)]
mod lineage_tests;
mod local_files;
mod locales;
mod module_files;
mod object_storage;
mod openlineage;
mod operators;
mod parquet_reader;
mod pipeline_preflight;
mod platform_settings;
mod plugins;
mod repository;
mod resource_probe;
mod run_controller;
mod schema_constraints;
mod simulation;
#[cfg(test)]
mod simulation_tests;
mod source_retirement;
#[cfg(test)]
mod source_retirement_tests;
mod storage_access;
mod storage_credentials;
mod storage_sources;
mod structured_store;
#[cfg(test)]
mod structured_store_tests;
mod usd_preview;
#[cfg(test)]
mod workbench_tests;
mod workflow_code;
#[cfg(test)]
mod workflow_tests;
mod workflows;

use crate::locales::zh_cn;
use std::{collections::HashMap, path::PathBuf, sync::Arc};

use anyhow::Context;
use axum::{
    Json, Router,
    extract::{Multipart, Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use chrono::Utc;
use object_storage::{ObjectStorageConfig, default_prefixes};
use repository::MetadataRepository;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use url::Url;
use uuid::Uuid;

#[derive(Clone)]
pub struct AppConfig {
    pub host: String,
    pub port: u16,
    pub database_url: String,
    pub database_source: String,
    pub credential_dir: PathBuf,
    pub demo_mode: bool,
    object_storage: ObjectStorageConfig,
}

impl AppConfig {
    pub fn from_env() -> Self {
        let (runtime_database_url, runtime_database_source) = runtime_database_config();
        let environment_database_url = std::env::var("DATABASE_URL").ok();
        Self {
            host: std::env::var("API_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
            port: std::env::var("API_PORT")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(8080),
            database_url: environment_database_url
                .clone()
                .or(runtime_database_url)
                .unwrap_or_else(|| "sqlite://var/data/openphysicalai.db?mode=rwc".into()),
            database_source: if environment_database_url.is_some() {
                "environment".into()
            } else {
                runtime_database_source.unwrap_or_else(|| "default".into())
            },
            credential_dir: std::env::var("RESOURCE_CREDENTIAL_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("var/credentials")),
            object_storage: ObjectStorageConfig::from_env(),
            demo_mode: std::env::var("OPENPHYSICALAI_DEMO").as_deref() == Ok("1"),
        }
    }

    #[cfg(test)]
    fn for_test() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 0,
            database_url: "sqlite::memory:".into(),
            database_source: "test".into(),
            credential_dir: std::env::temp_dir()
                .join(format!("openphysicalai-credentials-{}", Uuid::new_v4())),
            object_storage: ObjectStorageConfig::for_test(),
            demo_mode: true,
        }
    }
}

struct AppState {
    metadata_write_gate: tokio::sync::Mutex<()>,
    run_locks: tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    repository: MetadataRepository,
    object_storage: ObjectStorageConfig,
    database_kind: String,
    database_location: String,
    database_source: String,
    startup_database_configuration: Option<Value>,
    credential_dir: PathBuf,
}

fn runtime_config_path() -> PathBuf {
    std::env::var_os("OPENPHYSICALAI_RUNTIME_CONFIG_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("var/config/runtime.json"))
}

fn read_runtime_config() -> anyhow::Result<Option<Value>> {
    match std::fs::read(runtime_config_path()) {
        Ok(data) => {
            let config: Value = serde_json::from_slice(&data)?;
            anyhow::ensure!(
                config.is_object() && config.get("metadataDatabase").is_none_or(Value::is_object),
                "Invalid runtime configuration"
            );
            Ok(Some(config))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn runtime_database_config() -> (Option<String>, Option<String>) {
    let Some(config) = read_runtime_config().ok().flatten() else {
        return (None, None);
    };
    let Some(database) = config.get("metadataDatabase") else {
        return (None, None);
    };
    let provider = database["provider"].as_str().unwrap_or("sqlite");
    if provider == "sqlite" {
        let path = database["sqlitePath"]
            .as_str()
            .unwrap_or("var/data/openphysicalai.db");
        return (
            Some(format!("sqlite://{path}?mode=rwc")),
            Some("configuration_file".into()),
        );
    }
    let host = database["host"].as_str().unwrap_or("127.0.0.1");
    let port = database["port"].as_u64().unwrap_or(5432);
    let name = database["database"].as_str().unwrap_or("openphysicalai");
    let user = database["user"].as_str().unwrap_or("openphysicalai");
    let credential_ref = database["credentialRef"]
        .as_str()
        .unwrap_or("env://METADATA_DB");
    let password = credential_ref.strip_prefix("env://").and_then(|prefix| {
        let key = format!("{}_PASSWORD", prefix.to_ascii_uppercase().replace('-', "_"));
        std::env::var(key).ok()
    });
    let ssl_mode = database["sslMode"].as_str().unwrap_or("prefer");
    let Ok(mut url) = Url::parse(&format!("postgresql://{host}:{port}/{name}")) else {
        return (None, Some("configuration_file_invalid".into()));
    };
    let _ = url.set_username(user);
    if let Some(password) = password {
        let _ = url.set_password(Some(&password));
    }
    url.query_pairs_mut().append_pair("sslmode", ssl_mode);
    (Some(url.to_string()), Some("configuration_file".into()))
}

fn database_location(database_url: &str) -> String {
    if database_url.starts_with("sqlite") {
        return database_url
            .trim_start_matches("sqlite://")
            .split('?')
            .next()
            .unwrap_or(database_url)
            .to_string();
    }
    Url::parse(database_url)
        .ok()
        .map(|url| {
            format!(
                "{}:{}/{}",
                url.host_str().unwrap_or("postgres"),
                url.port().unwrap_or(5432),
                url.path().trim_start_matches('/')
            )
        })
        .unwrap_or_else(|| "PostgreSQL".into())
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }
    fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }
    fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }
    fn unavailable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message: message.into(),
        }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        if let Some(service) = error.downcast_ref::<dataset_record_services::UnconfiguredService>()
        {
            return Self::unavailable(service.to_string());
        }
        Self {
            status: if error.to_string().starts_with("dataset_conflict:")
                || error.to_string().starts_with("Entity changed;")
                || error.downcast_ref::<sqlx::Error>().is_some_and(|e| {
                    e.as_database_error()
                        .is_some_and(|d| d.is_unique_violation())
                }) {
                StatusCode::CONFLICT
            } else if error.to_string().starts_with("dataset_reference:") {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            },
            message: error.to_string(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"error":self.message}))).into_response()
    }
}

pub async fn build_app(config: AppConfig) -> anyhow::Result<Router> {
    let startup_database_configuration =
        read_runtime_config()?.and_then(|v| v.get("metadataDatabase").cloned());
    let database_kind = if config.database_url.starts_with("postgres") {
        "postgresql"
    } else {
        "sqlite"
    }
    .to_string();
    if let Some(path) = config
        .database_url
        .strip_prefix("sqlite://")
        .and_then(|value| value.split('?').next())
    {
        if let Some(parent) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let database_location = database_location(&config.database_url);
    let mut repository =
        MetadataRepository::connect_app(&config.database_url, config.demo_mode).await?;
    let mut object_storage = config.object_storage;
    object_storage.credential_dir = config.credential_dir.clone();
    let mut schema_changed = false;
    if let Some(services) = dataset_record_services::RecordServices::configure(
        &repository,
        object_storage.clone(),
        &config.database_url,
    )
    .await?
    {
        schema_changed = repository.retire_dataset_records(&services).await?;
        schema_changed |= repository.simplify_dataset_deletion().await?;
        repository.record_services = Some(services);
    }
    schema_changed |= repository.migrate_platform_settings().await?;
    if schema_changed {
        repository
            .reopen_after_dataset_migration(&config.database_url)
            .await?;
    }
    let state = Arc::new(AppState {
        metadata_write_gate: tokio::sync::Mutex::new(()),
        run_locks: tokio::sync::Mutex::new(HashMap::new()),
        repository,
        object_storage,
        database_kind,
        database_location,
        database_source: config.database_source,
        startup_database_configuration,
        credential_dir: config.credential_dir,
    });
    if !config.demo_mode {
        run_controller::spawn(Arc::downgrade(&state));
        workflows::spawn(Arc::downgrade(&state));
    }
    if state
        .repository
        .record_services
        .as_ref()
        .is_some_and(|services| services.lineage().is_ok())
    {
        let state = Arc::downgrade(&state);
        tokio::spawn(async move {
            while let Some(app) = state.upgrade() {
                if let Err(error) = app.repository.dispatch_dataset_lineage().await {
                    tracing::warn!("OpenLineage pending delivery: {error}");
                }
                drop(app);
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        });
    }
    let allowed_origins = local_web_origins();
    Ok(Router::new()
        .route("/api/health", get(health))
        .route(
            "/api/datasets/{dataset_id}/lineage",
            get(lineage::get_graph),
        )
        .route(
            "/api/datasets/{dataset_id}/impact",
            get(lineage::get_impact),
        )
        .route("/api/plugins", get(plugins::get))
        .route(
            "/api/datasets/{dataset_id}/preparation",
            get(dataset_preparation::capability),
        )
        .route(
            "/api/dataset-preparations",
            post(dataset_preparation::create),
        )
        .route(
            "/api/dataset-preparations/{run_id}/publish",
            post(dataset_preparation::publish),
        )
        .route(
            "/api/plugins/{plugin_id}",
            axum::routing::patch(plugins::configure),
        )
        .route(
            "/api/datasets/{dataset_id}/reader",
            get(dataset_reader::describe),
        )
        .route(
            "/api/datasets/{dataset_id}/reader/samples",
            get(dataset_reader::samples),
        )
        .route(
            "/api/datasets/{dataset_id}/reader/sample",
            post(dataset_reader::sample),
        )
        .route(
            "/api/datasets/{dataset_id}/reader/series",
            post(dataset_series::read),
        )
        .route(
            "/api/datasets/{dataset_id}/preview/usd",
            post(usd_preview::inspect),
        )
        .route(
            "/api/datasets/{dataset_id}/preview/document",
            post(dataset_preview::document),
        )
        .route(
            "/api/datasets/{dataset_id}/preview/browse",
            get(dataset_preview::browse),
        )
        .route(
            "/api/datasets/{dataset_id}/preview/episode",
            get(dataset_preview::episode),
        )
        .route(
            "/api/datasets/{dataset_id}/preview/media",
            post(dataset_preview::media),
        )
        .route(
            "/api/datasets/{dataset_id}/preview/metadata",
            post(dataset_preview::metadata),
        )
        .route(
            "/api/datasets/{dataset_id}/locate",
            get(storage_access::locate),
        )
        .route(
            "/api/datasets/{dataset_id}/storage-check",
            post(storage_access::probe),
        )
        .route(
            "/api/datasets/{dataset_id}/sample-preview",
            post(storage_access::sample_preview),
        )
        .route(
            "/api/settings/storage-backends/{backend_id}/credentials",
            post(storage_credentials::configure),
        )
        .route("/api/bootstrap", get(bootstrap))
        .route("/api/datasets", get(dataset_catalog::search))
        .route(
            "/api/datasets/{dataset_id}/card/proposal",
            get(assistant_catalog::get),
        )
        .route(
            "/api/datasets/{dataset_id}/card/apply",
            post(assistant_catalog::apply),
        )
        .route(
            "/api/datasets/{dataset_id}/catalog/proposal",
            get(assistant_catalog::get),
        )
        .route(
            "/api/datasets/{dataset_id}/card",
            get(dataset_card::get).patch(dataset_card::patch),
        )
        .route(
            "/api/datasets/{dataset_id}/catalog/apply",
            post(assistant_catalog::apply),
        )
        .route(
            "/api/settings/assistant-runtime",
            get(assistant_runtime::get).put(assistant_runtime::configure),
        )
        .route("/api/centers/{center_id}", get(get_center))
        .route("/api/assets/{id}/preview", get(asset_preview::get))
        .route("/api/assets/{id}/preview/file", get(asset_preview::file))
        .route(
            "/api/assets/{id}/preview/usd-files/{identity}/{*path}",
            get(asset_preview::usd_file),
        )
        .route("/api/scenes/{id}/preview", get(asset_preview::scene))
        .route(
            "/api/library",
            get(asset_library::list).post(asset_library::create),
        )
        .route(
            "/api/library/{id}",
            get(asset_library::get).patch(asset_library::update),
        )
        .route(
            "/api/library/{id}/instantiate",
            post(asset_library::from_template),
        )
        .route(
            "/api/datasets/{dataset_id}/versions/{version}",
            get(datasets_api::get_version)
                .patch(datasets_api::patch_version)
                .delete(datasets_api::delete_version),
        )
        .route("/api/centers/{center_id}/items", post(create_item))
        .route(
            "/api/centers/{center_id}/items/{item_id}/deletion-check",
            get(item_deletion_check),
        )
        .route(
            "/api/centers/{center_id}/items/{item_id}",
            get(get_item).patch(update_item).delete(delete_item),
        )
        .route(
            "/api/centers/data/items/{item_id}/versions",
            post(create_dataset_revision),
        )
        .route(
            "/api/centers/{center_id}/items/{item_id}/actions/{action}",
            post(item_action),
        )
        .route(
            "/api/simulators",
            get(list_simulators).post(create_simulator),
        )
        .route(
            "/api/simulators/{simulator_id}",
            axum::routing::delete(delete_simulator),
        )
        .route("/api/resources", get(list_resources).post(create_resource))
        .route("/api/simulation/indoor-captures", post(indoor::create))
        .route("/api/simulation/humanoid-captures", post(humanoid::create))
        .route(
            "/api/simulation/captures/{id}/preview",
            get(indoor::preview),
        )
        .route(
            "/api/simulation/captures/{id}/publish",
            post(indoor::publish),
        )
        .route(
            "/api/simulation/indoor-captures/{id}/preview",
            get(indoor::preview),
        )
        .route(
            "/api/simulation/indoor-captures/{id}/publish",
            post(indoor::publish),
        )
        .route(
            "/api/simulation-runtimes",
            get(simulation::list).post(simulation::create),
        )
        .route(
            "/api/simulation-runtimes/{id}",
            patch(simulation::update).delete(simulation::delete),
        )
        .route(
            "/api/simulation-runtimes/{id}/checks",
            post(simulation::check_runtime),
        )
        .route(
            "/api/simulation-runtimes/{id}/readiness",
            get(simulation::readiness),
        )
        .route("/api/resources/match", post(match_resources))
        .route(
            "/api/resources/{resource_id}",
            patch(update_resource).delete(delete_resource),
        )
        .route(
            "/api/resource-credentials/kubeconfig",
            post(upload_kubeconfig),
        )
        .route(
            "/api/resources/{resource_id}/{action}",
            post(resource_action),
        )
        .route(
            "/api/datasets/{dataset_id}/context",
            get(get_dataset_context),
        )
        .route("/api/datasets/adopt-uri", post(adopt_dataset_uri))
        .route(
            "/api/open-datasets",
            get(list_open_datasets).post(register_public_dataset),
        )
        .route(
            "/api/open-datasets/{dataset_id}/import",
            post(import_open_dataset),
        )
        .route(
            "/api/settings/storage-backends",
            get(list_storage_backends).post(create_storage_backend),
        )
        .route(
            "/api/settings/storage-backends/{backend_id}",
            axum::routing::delete(delete_storage_backend),
        )
        .route(
            "/api/settings/storage-backends/{backend_id}/{action}",
            post(storage_backend_action),
        )
        .route(
            "/api/settings/metadata-databases",
            get(list_metadata_databases).post(create_metadata_database),
        )
        .route("/api/runs", get(list_runs).post(create_run))
        .route("/api/workflows/catalog", get(workflows::catalog))
        .route(
            "/api/workflows/drafts",
            get(workflows::drafts).post(workflows::create_draft),
        )
        .route(
            "/api/workflows/drafts/{id}",
            get(workflows::draft).put(workflows::update_draft),
        )
        .route("/api/workflows/runs/{id}/revise", post(workflows::revise))
        .route(
            "/api/workflows/definitions/{id}",
            get(workflows::definition),
        )
        .route("/api/workflows/validate", post(workflows::validate))
        .route(
            "/api/workflows/definitions",
            get(workflows::definitions).post(workflows::save),
        )
        .route(
            "/api/workflows/definitions/{id}/runs",
            post(workflows::create_run),
        )
        .route("/api/workflows/runs", get(workflows::runs))
        .route("/api/workflows/runs/{id}", get(workflows::detail))
        .route(
            "/api/workflows/runs/{id}/actions/{action}",
            post(workflows::action),
        )
        .route("/api/runs/{run_id}", get(get_run))
        .route("/api/runs/{run_id}/actions/{action}", post(run_action))
        .route("/api/policies", get(list_policies))
        .route(
            "/api/data-pipelines",
            get(list_data_pipelines).post(data_pipelines::create),
        )
        .route("/api/data-pipelines/preview", post(preview_data_pipeline))
        .route(
            "/api/data-pipelines/{pipeline_id}/runs",
            get(data_pipelines::list_runs).post(data_pipelines::reuse),
        )
        .route(
            "/api/execution/operators",
            get(|| async { Json(operators::catalog()) }),
        )
        .route(
            "/api/settings/execution-runtime",
            get(execution_runtime::get).put(execution_runtime::configure),
        )
        .route("/api/assistants/{center_id}/chat", post(assistant_chat))
        .route(
            "/api/assistants/{center_id}/sessions",
            get(assistant_sessions::list).post(assistant_sessions::create),
        )
        .route(
            "/api/assistants/{center_id}/sessions/{session_id}",
            get(assistant_sessions::get),
        )
        .route(
            "/api/assistants/{center_id}/sessions/{session_id}/messages",
            post(assistant_sessions::send),
        )
        .route("/api/object-storage", get(object_storage_status))
        .layer(
            CorsLayer::new()
                .allow_origin(allowed_origins.clone())
                .allow_methods(tower_http::cors::Any)
                .allow_headers([axum::http::header::CONTENT_TYPE]),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            metadata_write_guard,
        ))
        .layer(axum::middleware::from_fn_with_state(
            allowed_origins,
            local_write_origin_guard,
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state))
}

// The supported local deployment is a single API writer. Serialize business
// mutations so deletion checks and new run references cannot interleave.
// Session messages use database CAS instead; no business writes are performed.
async fn metadata_write_guard(
    State(state): State<Arc<AppState>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let writes = !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    );
    // Workflow lifecycle only changes pre-created nodes, never creates fresh references.
    // Its own per-workflow lock must not hold the global write gate during remote I/O.
    let workflow_action = request.uri().path().starts_with("/api/workflows/runs/")
        && request.uri().path().contains("/actions/");
    // Read-only Parquet I/O must not block business mutations for up to 90 seconds.
    // Match registered routes exactly, never an attacker-provided path suffix.
    let reader_query = request.method() == axum::http::Method::POST
        && request
            .extensions()
            .get::<axum::extract::MatchedPath>()
            .is_some_and(|path| {
                matches!(
                    path.as_str(),
                    "/api/datasets/{dataset_id}/reader/sample"
                        | "/api/datasets/{dataset_id}/reader/series"
                )
            });
    if writes
        && !request.uri().path().starts_with("/api/assistants/")
        && !workflow_action
        && !reader_query
    {
        let _guard = state.metadata_write_gate.lock().await;
        next.run(request).await
    } else {
        next.run(request).await
    }
}

fn local_web_origins() -> Vec<axum::http::HeaderValue> {
    let port = std::env::var("WEB_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(4173);
    ["127.0.0.1", "localhost", "[::1]"]
        .into_iter()
        .map(|host| {
            format!("http://{host}:{port}")
                .parse()
                .expect("valid loopback origin")
        })
        .collect()
}

async fn local_write_origin_guard(
    State(allowed_origins): State<Vec<axum::http::HeaderValue>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    ) {
        if let Some(origin) = request.headers().get(axum::http::header::ORIGIN) {
            if !allowed_origins.contains(origin) {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error":"Local mode rejects writes from other browser origins"})),
                )
                    .into_response();
            }
        }
    }
    next.run(request).await
}

async fn health(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(
        json!({"status":"ok","service":"openphysicalai-rust-api","language":"rust","metadataDatabase":state.database_kind,"time":Utc::now().to_rfc3339()}),
    )
}

async fn bootstrap(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let mut items = Map::new();
    for center in domain::centers() {
        let id = center["id"].as_str().unwrap_or_default();
        items.insert(
            id.into(),
            json!(state.repository.list_center("item", id).await?),
        );
    }
    let runs = state.repository.list("run").await?;
    let activities = state.repository.list("activity").await?;
    let mut storage_backends = state.repository.list("storage_backend").await?;
    for backend in &mut storage_backends {
        sync_storage_resource_profile(backend);
    }
    let metadata_backends = configured_metadata_database(&state)?;
    let (object_storage, active_storage_backend) = active_object_storage(&state).await?;
    let data_pipelines = state.repository.list("data_pipeline").await?;
    let policies = state.repository.list("policy").await?;
    let mut simulators = domain::simulators();
    simulators.extend(state.repository.list("simulator").await?);
    let datasets = items
        .get("data")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let assets = items
        .get("asset")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let clusters = items
        .get("resource")
        .and_then(Value::as_array)
        .map_or(0, |values| {
            values
                .iter()
                .filter(|entry| {
                    entry["version"]
                        .as_str()
                        .unwrap_or_default()
                        .starts_with("K8s")
                })
                .count()
        });
    let running = runs
        .iter()
        .filter(|run| {
            run["status"] == "running" && run.pointer("/execution/submitted") == Some(&json!(true))
        })
        .count();
    let alerts = items
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .filter(|entry| {
            matches!(
                entry["status"].as_str(),
                Some(zh_cn::STATUS_ALERT | zh_cn::STATUS_NOT_PASSED | "failed")
            )
        })
        .count();
    Ok(Json(json!({
        "product":{"name":"OpenPhysicalAI","version":env!("CARGO_PKG_VERSION"),"mode":"separated","backend":"rust","metadataDatabase":state.database_kind,"datasetRecordModel":"one_row_per_dataset_version"},
        "centers":domain::centers(),"pipeline":domain::pipeline(),"storageProviders":domain::storage_providers(),
        "storageBackends":storage_backends,"activeStorageBackend":active_storage_backend,
        "metadataDatabases":metadata_backends,"activeMetadataDatabase":current_metadata_database(&state),"executionRuntime":execution_runtime::current(&state).await?,"assistantRuntime":assistant_runtime::current(&state).await?,"executionOperators":operators::catalog(),
        "dataPipelines":data_pipelines,"dataPipelineTemplates":domain::data_pipeline_templates(),"simulators":simulators,"simulationRuntimes":simulation::runtime_cards(&state).await?,"policies":policies,"items":Value::Object(items),"runs":runs,"activities":activities,
        "summary":{"datasets":datasets,"episodes":"Unverified","assets":assets,"clusters":clusters,"running":running,"alerts":alerts,"gpuUtilization":null},
        "objectStorage":object_storage,"revision":Utc::now().timestamp(),"updatedAt":Utc::now().to_rfc3339()
    })))
}

async fn get_center(
    State(state): State<Arc<AppState>>,
    Path(center_id): Path<String>,
    Query(query): Query<dataset_tags::Filter>,
) -> Result<Json<Value>, ApiError> {
    let center = domain::center(&center_id).ok_or_else(|| ApiError::not_found("Unknown center"))?;
    let mut items = state.repository.list_center("item", &center_id).await?;
    if center_id == "data" {
        dataset_tags::filter(&mut items, query)?;
    }
    Ok(Json(json!({"center":center,"items":items})))
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .map(|value| {
            value
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|item| !item.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_else(|| {
                    value
                        .as_str()
                        .unwrap_or_default()
                        .split([',', '，', '\n'])
                        .map(str::trim)
                        .filter(|item| !item.is_empty())
                        .map(str::to_string)
                        .collect()
                })
        })
        .unwrap_or_default()
}

fn body_u64(body: &Value, key: &str, default: u64) -> u64 {
    body[key]
        .as_u64()
        .or_else(|| body[key].as_str().and_then(|value| value.parse().ok()))
        .unwrap_or(default)
}

fn body_bool(body: &Value, key: &str, default: bool) -> bool {
    body[key]
        .as_bool()
        .or_else(|| {
            body[key]
                .as_str()
                .map(|value| matches!(value, "true" | "on" | "1"))
        })
        .unwrap_or(default)
}

fn apply_center_fields(item: &mut Value, center_id: &str, body: &Value) {
    let copy = |target: &mut Value, key: &str| {
        if let Some(value) = body.get(key).filter(|value| !value.is_null()) {
            target[key] = value.clone();
        }
    };
    for key in ["name", "version", "status", "detail", "scope"] {
        copy(item, key);
    }
    match center_id {
        "data" => {
            for key in [
                "datasetClass",
                "nativeFormat",
                "sourceUri",
                "sampleUnit",
                "howToRead",
                "episodeCount",
            ] {
                copy(item, key);
            }
            if body.get("channels").is_some() {
                item["channels"] = json!(string_list(body.get("channels")));
            }
        }
        "asset" => {
            for key in [
                "assetType",
                "nativeFormat",
                "sourceUri",
                "packageRootUri",
                "coordinateSystem",
                "units",
                "license",
            ] {
                copy(item, key);
            }
            for key in ["compatibility", "dependencies", "tags"] {
                if body.get(key).is_some() {
                    item[key] = json!(string_list(body.get(key)));
                }
            }
        }
        "scenario" => {
            for key in [
                "robotAssetId",
                "environmentAssetId",
                "datasetId",
                "simulatorId",
                "taskType",
                "rewardSpec",
                "terminationSpec",
                "randomizationSpec",
                "observationSpec",
                "actionSpec",
            ] {
                copy(item, key);
            }
        }
        "simulation" => {
            for key in [
                "scenarioId",
                "simulatorId",
                "runtimeId",
                "resourceId",
                "outputDatasetName",
            ] {
                copy(item, key);
            }
            if body.get("episodes").is_some() {
                item["episodes"] = json!(body_u64(
                    body,
                    "episodes",
                    item["episodes"].as_u64().unwrap_or(100)
                ));
            }
            if body.get("parallelEnvs").is_some() {
                item["parallelEnvs"] = json!(body_u64(
                    body,
                    "parallelEnvs",
                    item["parallelEnvs"].as_u64().unwrap_or(1)
                ));
            }
            if body.get("generateDataset").is_some() {
                item["generateDataset"] = json!(body_bool(
                    body,
                    "generateDataset",
                    item["generateDataset"].as_bool().unwrap_or(true)
                ));
            }
            if body.get("outputModalities").is_some() {
                item["outputModalities"] = json!(string_list(body.get("outputModalities")));
            }
        }
        "training" => {
            for key in [
                "datasetId",
                "scenarioId",
                "resourceId",
                "trainingMode",
                "algorithm",
                "framework",
                "codeRef",
                "containerImage",
                "baseModelRef",
                "hyperparameters",
                "outputPolicyName",
            ] {
                copy(item, key);
            }
            if body.get("maxSteps").is_some() {
                item["maxSteps"] = json!(body_u64(
                    body,
                    "maxSteps",
                    item["maxSteps"].as_u64().unwrap_or(100_000)
                ));
            }
            if body.get("checkpointInterval").is_some() {
                item["checkpointInterval"] = json!(body_u64(
                    body,
                    "checkpointInterval",
                    item["checkpointInterval"].as_u64().unwrap_or(10_000)
                ));
            }
            if body.get("seed").is_some() {
                item["seed"] = json!(body_u64(body, "seed", item["seed"].as_u64().unwrap_or(42)));
            }
        }
        "evaluation" => {
            for key in [
                "policyRef",
                "datasetId",
                "scenarioId",
                "resourceId",
                "thresholdSpec",
            ] {
                copy(item, key);
            }
            if body.get("seeds").is_some() {
                item["seeds"] = json!(body_u64(
                    body,
                    "seeds",
                    item["seeds"].as_u64().unwrap_or(10)
                ));
            }
            if body.get("metrics").is_some() {
                item["metrics"] = json!(string_list(body.get("metrics")));
            }
        }
        _ => {}
    }
}

fn sync_center_item_profile(item: &mut Value, center_id: &str) {
    match center_id {
        "asset" => {
            item["metadataModel"] = json!("asset_version_v1");
            item["profile"] = json!({
                "schema":"asset.version/v1","summary":item["detail"],
                "spec":{"assetType":item["assetType"],"nativeFormat":item["nativeFormat"],"sourceUri":item["sourceUri"],"packageRootUri":item["packageRootUri"],"coordinateSystem":item["coordinateSystem"],"units":item["units"],"license":item["license"]},
                "compatibility":item["compatibility"],"dependencies":item["dependencies"],"tags":item["tags"],
                "validation":item.get("validation").cloned().unwrap_or_else(||json!({"status":"not_validated","checks":[]}))
            });
        }
        "scenario" => {
            item["metadataModel"] = json!("scenario_version_v1");
            item["dependencies"] = json!([
                item["robotAssetId"],
                item["environmentAssetId"],
                item["datasetId"]
            ]);
            item["profile"] = json!({
                "schema":"scenario.version/v1","summary":item["detail"],
                "bindings":{"robotAssetId":item["robotAssetId"],"environmentAssetId":item["environmentAssetId"],"datasetId":item["datasetId"],"simulatorId":item["simulatorId"]},
                "task":{"type":item["taskType"],"reward":item["rewardSpec"],"termination":item["terminationSpec"],"randomization":item["randomizationSpec"],"observation":item["observationSpec"],"action":item["actionSpec"]},
                "validation":item.get("validation").cloned().unwrap_or_else(||json!({"status":"not_validated","checks":[]}))
            });
        }
        "simulation" => {
            item["metadataModel"] = json!("simulation_definition_v1");
            item["profile"] = json!({
                "schema":"simulation.definition/v1","summary":item["detail"],
                "bindings":{"scenarioId":item["scenarioId"],"simulatorId":item["simulatorId"],"runtimeId":item["runtimeId"],"resourceId":item["resourceId"]},
                "execution":{"episodes":item["episodes"],"parallelEnvs":item["parallelEnvs"]},
                "outputs":{"generateDataset":item["generateDataset"],"datasetName":item["outputDatasetName"],"modalities":item["outputModalities"]},
                "validation":item.get("validation").cloned().unwrap_or_else(||json!({"status":"not_validated","checks":[]}))
            });
        }
        "training" => {
            item["metadataModel"] = json!("training_definition_v1");
            item["profile"] = json!({
                "schema":"training.definition/v1","summary":item["detail"],
                "bindings":{"datasetId":item["datasetId"],"scenarioId":item["scenarioId"],"resourceId":item["resourceId"]},
                "method":{"mode":item["trainingMode"],"algorithm":item["algorithm"],"framework":item["framework"],"baseModelRef":item["baseModelRef"]},
                "reproducibility":{"codeRef":item["codeRef"],"containerImage":item["containerImage"],"hyperparameters":item["hyperparameters"],"seed":item["seed"]},
                "schedule":{"maxSteps":item["maxSteps"],"checkpointInterval":item["checkpointInterval"]},
                "output":{"policyName":item["outputPolicyName"],"policyId":item["outputPolicyId"],"checkpointUri":item["checkpointUri"]},
                "validation":item.get("validation").cloned().unwrap_or_else(||json!({"status":"not_validated","checks":[]}))
            });
        }
        "evaluation" => {
            item["metadataModel"] = json!("evaluation_definition_v1");
            item["profile"] = json!({
                "schema":"evaluation.definition/v1","summary":item["detail"],
                "bindings":{"policyRef":item["policyRef"],"datasetId":item["datasetId"],"scenarioId":item["scenarioId"],"resourceId":item["resourceId"]},
                "protocol":{"metrics":item["metrics"],"thresholds":item["thresholdSpec"],"seeds":item["seeds"]},
                "validation":item.get("validation").cloned().unwrap_or_else(||json!({"status":"not_validated","checks":[]}))
            });
        }
        _ => {}
    }
}

async fn create_item(
    State(state): State<Arc<AppState>>,
    Path(center_id): Path<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if center_id == "data" {
        return Ok((
            StatusCode::CREATED,
            Json(json!({"item":datasets_api::create(&state,&body).await?})),
        ));
    }
    let center = domain::center(&center_id).ok_or_else(|| ApiError::not_found("Unknown center"))?;
    let name = body["name"].as_str().unwrap_or_default().trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("Name is required"));
    }
    let count = state
        .repository
        .list_center("item", &center_id)
        .await?
        .len();
    let default_version = match center_id.as_str() {
        "data" | "asset" | "scenario" => format!("v{}", count + 1),
        "simulation" => format!("RUN-{}", 1000 + count),
        "training" => format!("EXP-{}", 1000 + count),
        "evaluation" => format!("EVAL-{}", 1000 + count),
        _ => format!("POOL-{}", 1000 + count),
    };
    let id = if matches!(center_id.as_str(), "asset" | "scenario") {
        Uuid::new_v4().to_string()
    } else {
        format!("{}-{}", center_id, short_id())
    };
    let now = Utc::now().to_rfc3339();
    let mut item = json!({
        "id":id,"name":name,"version":body["version"].as_str().filter(|value| !value.trim().is_empty()).unwrap_or(&default_version),
        "status":body["status"].as_str().unwrap_or(zh_cn::STATUS_DRAFT),"detail":body["detail"].as_str().filter(|value| !value.trim().is_empty()).unwrap_or("Additional description to be provided"),
        "scope":body["scope"].as_str().filter(|value| !value.trim().is_empty()).unwrap_or("Not bound yet"),"createdAt":now,"updatedAt":now,
        "assetType":"robot","nativeFormat":"USD","sourceUri":Value::Null,"coordinateSystem":"Z-up / right-handed","units":"meter","license":"Not declared","compatibility":[],"dependencies":[],"tags":[],
        "robotAssetId":Value::Null,"environmentAssetId":Value::Null,"datasetId":Value::Null,"simulatorId":"isaac-sim","taskType":"navigation","rewardSpec":"","terminationSpec":"","randomizationSpec":"","observationSpec":"","actionSpec":"",
        "scenarioId":Value::Null,"resourceId":Value::Null,"episodes":100,"parallelEnvs":1,"generateDataset":true,"outputDatasetName":format!("{name} Synthetic Data"),"outputModalities":["RGB","Depth","State","Action"],
        "trainingMode":"reinforcement_learning","algorithm":"PPO","framework":"PyTorch","codeRef":"","containerImage":"","baseModelRef":"","hyperparameters":"learning_rate=3e-4\nbatch_size=256","maxSteps":100000,"checkpointInterval":10000,"seed":42,"outputPolicyName":format!("{name} Policy"),"outputPolicyId":Value::Null,"checkpointUri":Value::Null,
        "policyRef":"","metrics":["success_rate","collision_rate"],"thresholdSpec":"success_rate >= 0.9","seeds":10
    });
    if !entity_model::fields(&center_id).is_empty() {
        // Empty definitions are drafts, not implicitly configured executable recipes.
        item.as_object_mut().unwrap().retain(|k, _| {
            [
                "id",
                "name",
                "version",
                "status",
                "detail",
                "scope",
                "createdAt",
                "updatedAt",
            ]
            .contains(&k.as_str())
        });
    }
    apply_center_fields(&mut item, &center_id, &body);
    if center_id == "asset" {
        asset_preview::validate_package_root(&item)?;
    }
    if matches!(center_id.as_str(), "asset" | "scenario") {
        let (storage, active_backend) = active_object_storage(&state).await?;
        let purpose = if center_id == "asset" {
            "assets"
        } else {
            "scenarios"
        };
        item["storageUri"] = json!(storage.uri_for(purpose, &id));
        item["storageBackendId"] = json!(
            active_backend
                .as_ref()
                .and_then(|backend| backend["id"].as_str())
        );
        sync_center_item_profile(&mut item, &center_id);
    } else if matches!(center_id.as_str(), "simulation" | "training" | "evaluation") {
        sync_center_item_profile(&mut item, &center_id);
    }
    dataset_references::freeze_inputs(&state, &mut item).await?;
    state
        .repository
        .insert("item", &center_id, &id, None, &item)
        .await?;
    add_activity(&state, &center_id, &format!("{name} Created"), "neutral").await?;
    let _ = center;
    Ok((
        StatusCode::CREATED,
        Json(
            json!({"item":state.repository.find_in_center(&id,"item",&center_id).await?.unwrap_or(item)}),
        ),
    ))
}

async fn get_item(
    State(state): State<Arc<AppState>>,
    Path((center_id, item_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    domain::center(&center_id).ok_or_else(|| ApiError::not_found("Unknown center"))?;
    let item = state
        .repository
        .find_in_center(&item_id, "item", &center_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Item not found"))?;
    let item_id = if center_id == "data" {
        dataset_model::reference(&item)
    } else {
        item_id
    };
    let related_runs = state
        .repository
        .list("run")
        .await?
        .into_iter()
        .filter(|run| {
            run.pointer("/config/definitionId").and_then(Value::as_str) == Some(item_id.as_str())
                || (center_id == "data" && dataset_references::run_uses_dataset(run, &item_id))
        })
        .collect::<Vec<_>>();
    let references = item_references(&state, &center_id, &item_id).await?;
    let reports = if center_id == "data" {
        state.repository.dataset_reports(&item).await?
    } else {
        Default::default()
    };
    Ok(Json(json!({
        "item":item,"reports":reports.items,"unavailableReportIds":reports.unavailable_ids,
        "reportStorageStatus":if reports.storage_unconfigured {"not_configured"} else {"configured"},
        "relatedRuns":related_runs,
        "references":{
            "blocking":references.blocking,
            "historical":references.historical
        }
    })))
}

async fn create_dataset_revision(
    State(state): State<Arc<AppState>>,
    Path(item_id): Path<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    Ok((
        StatusCode::CREATED,
        Json(json!({"item":datasets_api::revision(&state,&item_id,&body).await?})),
    ))
}

async fn update_item(
    State(state): State<Arc<AppState>>,
    Path((center_id, item_id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    if center_id == "data" {
        return Ok(Json(
            json!({"item":datasets_api::update(&state,&item_id,&body).await?}),
        ));
    }
    if center_id == "resource" {
        return Err(ApiError::bad_request(
            "Please use the dedicated editing interface of the Resource Centre for computing resources",
        ));
    }
    domain::center(&center_id).ok_or_else(|| ApiError::not_found("Unknown center"))?;
    let mut item = state
        .repository
        .find_in_center(&item_id, "item", &center_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Item not found"))?;
    if let Some(expected) = body.get("expectedRevision") {
        let revision = item["revision"]
            .as_i64()
            .or_else(|| item["canonicalRevision"].as_i64());
        if revision.is_none() || expected.as_i64() != revision {
            return Err(ApiError::conflict("Entity changed; refresh before editing"));
        }
    }
    let previous = item.clone();
    apply_center_fields(&mut item, &center_id, &body);
    if center_id == "asset" {
        asset_preview::validate_package_root(&item)?;
    }
    if center_id == "data" {
        dataset_tags::apply(&mut item, &body)?;
    }
    let referenced_by_run = state.repository.list("run").await?.iter().any(|run| {
        ["sourceDatasetId", "datasetId", "definitionId"]
            .iter()
            .any(|field| run["config"][*field].as_str() == Some(item_id.as_str()))
    });
    let frozen = previous["contentLocked"] == true
        || previous["status"] == zh_cn::STATUS_PUBLISHED
        || referenced_by_run
        || previous.get("runId").and_then(Value::as_str).is_some();
    let changed_content = item.as_object().is_some_and(|fields| {
        fields.iter().any(|(key, value)| {
            !["name", "detail", "scope", "status"].contains(&key.as_str())
                && !(center_id == "data" && key == "tags")
                && previous[key] != *value
        })
    });
    if matches!(center_id.as_str(), "asset" | "scenario")
        && changed_content
        && !item_references(&state, &center_id, &item_id)
            .await?
            .blocking
            .is_empty()
    {
        return Err(ApiError::conflict(
            "Referenced asset/scene content is immutable; create a new version",
        ));
    }
    if frozen && changed_content {
        return Err(ApiError::conflict(
            "Versions published or used for running are not subject to change. Please create a new version",
        ));
    }
    if frozen {
        item["contentLocked"] = json!(true);
    }
    if item["name"]
        .as_str()
        .is_none_or(|value| value.trim().is_empty())
    {
        return Err(ApiError::bad_request("Name is required"));
    }
    item["updatedAt"] = json!(Utc::now().to_rfc3339());
    // Classification edits do not invalidate verified data or reader evidence.
    let tags_only = center_id == "data"
        && item.as_object().is_some_and(|fields| {
            fields.iter().all(|(key, value)| {
                ["tags", "updatedAt", "contentLocked"].contains(&key.as_str())
                    || previous[key] == *value
            })
        });
    if !tags_only {
        item["validation"] =
            json!({"status":"not_validated","checks":[],"reason":"definition_updated"});
    }
    if center_id == "data" {
        item = domain::refresh_dataset_profile(&previous, item);
    } else {
        sync_center_item_profile(&mut item, &center_id);
    }
    if item["datasetId"] != previous["datasetId"] {
        dataset_references::freeze_inputs(&state, &mut item).await?;
    }
    state.repository.update(&item_id, &item).await?;
    add_activity(
        &state,
        &center_id,
        &format!("{} updated", item["name"].as_str().unwrap_or("Object")),
        "neutral",
    )
    .await?;
    Ok(Json(
        json!({"item":state.repository.find_in_center(&item_id,"item",&center_id).await?.unwrap_or(item)}),
    ))
}

async fn delete_item(
    State(state): State<Arc<AppState>>,
    Path((center_id, item_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    if center_id == "resource" {
        return Err(ApiError::bad_request(
            "Please use the resource centre dedicated interface to calculate resources",
        ));
    }
    domain::center(&center_id).ok_or_else(|| ApiError::not_found("Unknown center"))?;
    let item = state
        .repository
        .find_in_center(&item_id, "item", &center_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Item not found"))?;
    let item_id = if center_id == "data" {
        dataset_model::reference(&item)
    } else {
        item_id
    };
    let references = item_references(&state, &center_id, &item_id).await?;
    if !references.blocking.is_empty() {
        return Err(ApiError::conflict(format!(
            "This item is still referenced: {} . Please modify or delete the reference object first.",
            references
                .blocking
                .iter()
                .take(5)
                .map(|reference| {
                    format!(
                        "{}：{}",
                        reference_label(reference),
                        reference["reason"]
                            .as_str()
                            .unwrap_or("The dependency is still active.")
                    )
                })
                .collect::<Vec<String>>()
                .join("、")
        )));
    }
    let historical_runs = state
        .repository
        .list("run")
        .await?
        .iter()
        .filter(|run| {
            run.pointer("/config/definitionId").and_then(Value::as_str) == Some(item_id.as_str())
                || (center_id == "data" && dataset_references::run_uses_dataset(run, &item_id))
        })
        .count();
    let deleted = state
        .repository
        .delete_in_center(&item_id, "item", &center_id)
        .await?;
    if !deleted {
        return Err(ApiError::not_found("Item not found"));
    }
    let name = item["name"].as_str().unwrap_or("Object");
    let _ = add_activity(&state, &center_id, &format!("{name} deleted"), "neutral").await;
    Ok(Json(json!({
        "deleted":true,"itemId":item_id,"name":name,
        "historicalRunsRetained":historical_runs,
        "historicalReferencesRetained":references.historical.len(),
        "objectStorageDeleted":false
    })))
}

async fn item_deletion_check(
    State(state): State<Arc<AppState>>,
    Path((center_id, item_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    if center_id == "resource" {
        return Err(ApiError::bad_request(
            "Please use the resource centre dedicated interface to calculate resources",
        ));
    }
    domain::center(&center_id).ok_or_else(|| ApiError::not_found("Unknown center"))?;
    let item = state
        .repository
        .find_in_center(&item_id, "item", &center_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Item not found"))?;
    let item_id = if center_id == "data" {
        dataset_model::reference(&item)
    } else {
        item_id
    };
    let references = item_references(&state, &center_id, &item_id).await?;
    let legacy_labels = references
        .blocking
        .iter()
        .map(reference_label)
        .collect::<Vec<_>>();
    Ok(Json(json!({
        "allowed":references.blocking.is_empty(),
        "itemId":item_id,
        "name":item["name"],
        "references":legacy_labels,
        "blockingReferences":references.blocking,
        "historicalReferences":references.historical,
        "objectStorageDeleted":false,
        "message":if references.blocking.is_empty() {
            "There is currently no activity-dependent; only platform metadata records will be deleted and objects stored, Pipeline completed and historical operations will be maintained."
        } else {
            "There is an unfinished or still enforceable dependency and deletion has been blocked."
        }
    })))
}

#[derive(Default)]
struct ItemReferences {
    blocking: Vec<Value>,
    historical: Vec<Value>,
}

fn pipeline_reference_is_blocking(status: &str) -> bool {
    !matches!(status, "completed" | "failed" | "cancelled")
}

fn reference_label(reference: &Value) -> String {
    let kind = reference["kindLabel"]
        .as_str()
        .unwrap_or("Reference Object");
    let name = reference["name"].as_str().unwrap_or("Unnamed");
    let status = reference["status"].as_str().unwrap_or("Unknown status");
    format!("{kind} {name}（{status}）")
}

async fn item_references(
    state: &AppState,
    center_id: &str,
    item_id: &str,
) -> Result<ItemReferences, ApiError> {
    let mut references = ItemReferences::default();
    if center_id == "data" {
        return dataset_references::collect(state, item_id).await;
    } else if center_id == "asset" {
        for scenario in state.repository.list_center("item", "scenario").await? {
            let direct_reference = ["robotAssetId", "environmentAssetId"]
                .iter()
                .any(|key| scenario[*key].as_str() == Some(item_id));
            let dependency_reference = scenario["dependencies"]
                .as_array()
                .is_some_and(|items| items.iter().any(|value| value.as_str() == Some(item_id)));
            if direct_reference || dependency_reference {
                references.blocking.push(json!({
                    "kind":"scenario","kindLabel":"Scene Center","id":scenario["id"],
                    "name":scenario["name"],"status":scenario["status"],"runId":scenario["runId"],
                    "role":"Asset dependence","blocking":true,"reason":"This scenario definition still refers to this asset version"
                }));
            }
        }
    } else if center_id == "scenario" {
        for dependent_center in ["simulation", "training", "evaluation"] {
            for candidate in state
                .repository
                .list_center("item", dependent_center)
                .await?
            {
                if candidate["scenarioId"].as_str() == Some(item_id) {
                    let kind_label = domain::center(dependent_center)
                        .and_then(|value| value["name"].as_str().map(str::to_string))
                        .unwrap_or_else(|| dependent_center.to_string());
                    references.blocking.push(json!({
                        "kind":dependent_center,"kindLabel":kind_label,
                        "id":candidate["id"],"name":candidate["name"],
                        "status":candidate["status"],"runId":candidate["runId"],
                        "role":"The scene depends","blocking":true,"reason":"This definition still refers to this scene version"
                    }));
                }
            }
        }
    } else if center_id == "training" {
        for policy in state.repository.list("policy").await? {
            if policy["trainingDefinitionId"].as_str() == Some(item_id) {
                references.blocking.push(json!({
                    "kind":"policy","kindLabel":"Policy Version","id":policy["id"],
                    "name":policy["name"],"status":policy["status"],"runId":policy["trainingRunId"],
                    "role":"Training artifacts","blocking":true,"reason":"This training definition is still cited in this version of the strategy"
                }));
            }
        }
    }
    Ok(references)
}

async fn simulator_exists(state: &AppState, simulator_id: &str) -> Result<bool, ApiError> {
    if domain::simulators()
        .iter()
        .any(|simulator| simulator["id"].as_str() == Some(simulator_id))
    {
        return Ok(true);
    }
    Ok(state
        .repository
        .find_in_center(simulator_id, "simulator", "simulation")
        .await?
        .is_some())
}

async fn validate_center_item(
    state: &AppState,
    center_id: &str,
    item: &Value,
) -> Result<Value, ApiError> {
    let mut checks = Vec::new();
    let mut check = |id: &str, label: &str, passed: bool, severity: &str, message: String| {
        checks.push(
            json!({"id":id,"label":label,"passed":passed,"severity":severity,"message":message}),
        );
    };
    check(
        "name",
        "Name",
        item["name"]
            .as_str()
            .is_some_and(|value| !value.trim().is_empty()),
        "error",
        "Object must have an identifiable name".into(),
    );
    match center_id {
        "data" => {
            check(
                "source",
                "Data Sources",
                item["sourceUri"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty()),
                "error",
                "Need to provide object storage, open data or file system URI".into(),
            );
            check(
                "reader",
                "Read Notes",
                item.pointer("/profile/readerSpec/instructions")
                    .and_then(Value::as_str)
                    .is_some_and(|value| !value.is_empty()),
                "warning",
                "Suggested additions to Episode boundary, fields, time stamp, coordinates and units".into(),
            );
        }
        "asset" => {
            check(
                "source",
                "Asset files",
                item["sourceUri"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty()),
                "error",
                "USD, URL, MJCF, SDF, 3DGS or other URI".into(),
            );
            check(
                "format",
                "Format",
                item["nativeFormat"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty()),
                "error",
                "Need to declare original format".into(),
            );
            check(
                "compatibility",
                "Simulator Compatibility",
                item["compatibility"]
                    .as_array()
                    .is_some_and(|value| !value.is_empty()),
                "warning",
                "Suggested declaration compatible emulator".into(),
            );
        }
        "scenario" => {
            let robot_id = item["robotAssetId"].as_str().unwrap_or_default();
            let environment_id = item["environmentAssetId"].as_str().unwrap_or_default();
            let robot_exists = !robot_id.is_empty()
                && state
                    .repository
                    .find_in_center(robot_id, "item", "asset")
                    .await?
                    .is_some();
            let environment_exists = !environment_id.is_empty()
                && state
                    .repository
                    .find_in_center(environment_id, "item", "asset")
                    .await?
                    .is_some();
            check(
                "robot",
                "Robot asset",
                robot_exists,
                "error",
                "We have to bind a valid version of the robot asset.".into(),
            );
            check(
                "environment",
                "Environment asset",
                environment_exists,
                "error",
                "Need to bind valid environmental asset versions".into(),
            );
            check(
                "reward",
                "Incentive rules",
                item["rewardSpec"]
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty()),
                "error",
                "Need to define incentives or mission success criteria".into(),
            );
            check(
                "termination",
                "Termination conditions",
                item["terminationSpec"]
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty()),
                "error",
                "Need to define conditions for success, failure or termination over time".into(),
            );
        }
        "simulation" => {
            let scenario_id = item["scenarioId"].as_str().unwrap_or_default();
            let simulator_id = item["simulatorId"].as_str().unwrap_or_default();
            check(
                "scenario",
                "Scene versions",
                !scenario_id.is_empty()
                    && state
                        .repository
                        .find_in_center(scenario_id, "item", "scenario")
                        .await?
                        .is_some(),
                "error",
                "A valid scene version must be bound".into(),
            );
            check(
                "simulator",
                "Simulator",
                !simulator_id.is_empty() && simulator_exists(state, simulator_id).await?,
                "error",
                "The registered emulator must be selected".into(),
            );
            let episodes = item["episodes"].as_u64().unwrap_or_default();
            check(
                "episodes",
                "Episode count",
                (1..=10_000_000).contains(&episodes),
                "error",
                "Episode number must be between 1 and 10,000,000".into(),
            );
            check(
                "outputs",
                "Output modalities",
                item["outputModalities"]
                    .as_array()
                    .is_some_and(|value| !value.is_empty()),
                "error",
                "Select at least one output pattern".into(),
            );
        }
        "training" => {
            let dataset_id = item["datasetId"].as_str().unwrap_or_default();
            let scenario_id = item["scenarioId"].as_str().unwrap_or_default();
            let dataset_exists = !dataset_id.is_empty()
                && state
                    .repository
                    .find_in_center(dataset_id, "item", "data")
                    .await?
                    .is_some();
            let scenario_exists = !scenario_id.is_empty()
                && state
                    .repository
                    .find_in_center(scenario_id, "item", "scenario")
                    .await?
                    .is_some();
            check(
                "training_input",
                "Training Inputs",
                dataset_exists || scenario_exists,
                "error",
                "Bind at least one valid data set or scene version".into(),
            );
            check(
                "algorithm",
                "Training algorithms",
                item["algorithm"]
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty()),
                "error",
                "Requires a declaration of PPO, SAC, behavioral cloning or other training algorithm".into(),
            );
            check(
                "code",
                "Code version",
                item["codeRef"]
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty()),
                "error",
                "Got to lock Git Commit, code package or repository reference".into(),
            );
            check(
                "image",
                "Runtime image",
                item["containerImage"]
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty()),
                "error",
                "We have to lock the recapable container mirror.".into(),
            );
            let max_steps = item["maxSteps"].as_u64().unwrap_or_default();
            let checkpoint_interval = item["checkpointInterval"].as_u64().unwrap_or_default();
            check(
                "schedule",
                "Training and retention cycle",
                max_steps > 0 && checkpoint_interval > 0 && checkpoint_interval <= max_steps,
                "error",
                "The number of training steps must be greater than zero, and the checkpoint cycle cannot exceed the total number of steps".into(),
            );
            check(
                "base_model",
                "Basic model",
                item["trainingMode"].as_str() != Some("vla")
                    || item["baseModelRef"]
                        .as_str()
                        .is_some_and(|value| !value.trim().is_empty()),
                "warning",
                "VLA training proposal locks down the base model version".into(),
            );
        }
        "evaluation" => {
            check(
                "policy",
                "Policy Version",
                item["policyRef"]
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty()),
                "error",
                "You must fill in a policy or checkpoint reference".into(),
            );
            let dataset_id = item["datasetId"].as_str().unwrap_or_default();
            let scenario_id = item["scenarioId"].as_str().unwrap_or_default();
            let dataset_exists = !dataset_id.is_empty()
                && state
                    .repository
                    .find_in_center(dataset_id, "item", "data")
                    .await?
                    .is_some();
            let scenario_exists = !scenario_id.is_empty()
                && state
                    .repository
                    .find_in_center(scenario_id, "item", "scenario")
                    .await?
                    .is_some();
            check(
                "suite",
                "Assessment Collection",
                dataset_exists || scenario_exists,
                "error",
                "Bind at least one valid data set or scene version".into(),
            );
            check(
                "metrics",
                "Evaluation metrics",
                item["metrics"]
                    .as_array()
                    .is_some_and(|value| !value.is_empty()),
                "error",
                "Configure at least one indicator".into(),
            );
            check(
                "thresholds",
                "Acceptance thresholds",
                item["thresholdSpec"]
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty()),
                "warning",
                "Suggests configuration of strategic access thresholds".into(),
            );
        }
        _ => {}
    }
    if center_id == "simulation" {
        checks.extend(simulation::definition_checks(state, item).await?);
    }
    let valid = checks
        .iter()
        .all(|entry| entry["passed"].as_bool() == Some(true) || entry["severity"] != "error");
    Ok(json!({
        "status":if valid {"valid"} else {"invalid"},"valid":valid,"checks":checks,
        "validatedAt":Utc::now().to_rfc3339(),"validator":"domain_rules/v1"
    }))
}

async fn item_action(
    State(state): State<Arc<AppState>>,
    Path((center_id, item_id, action)): Path<(String, String, String)>,
) -> Result<Json<Value>, ApiError> {
    if center_id == "data" {
        if action != "validate" {
            return Err(ApiError::bad_request(
                "Please initiate the operation of the data set in the task and workflow",
            ));
        }
        return Ok(Json(
            datasets_api::validate_metadata(&state, &item_id).await?,
        ));
    }
    let mut item = state
        .repository
        .find_in_center(&item_id, "item", &center_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Item not found"))?;
    if !matches!(action.as_str(), "validate" | "launch") {
        return Err(ApiError::not_found("Unknown Object Operation"));
    }
    let report = validate_center_item(&state, &center_id, &item).await?;
    if action == "validate" {
        item["validation"] = report.clone();
        sync_center_item_profile(&mut item, &center_id);
        state.repository.update(&item_id, &item).await?;
        let item = state
            .repository
            .find_in_center(&item_id, "item", &center_id)
            .await?
            .ok_or_else(|| ApiError::not_found("Item not found"))?;
        return Ok(Json(json!({"item":item,"report":report})));
    }
    if !matches!(center_id.as_str(), "simulation" | "training" | "evaluation") {
        return Err(ApiError::bad_request(
            "Only simulations, training and evaluation definitions can be activated.",
        ));
    }
    if report["valid"] != true {
        return Err(ApiError::conflict(
            "Definition verification not passed, please amend the required entry before starting",
        ));
    }
    if item["runId"]
        .as_str()
        .is_some_and(|value| !value.is_empty())
    {
        return Err(ApiError::conflict(
            "This definition has been activated; if you need to run again, copy as new",
        ));
    }
    let config = match center_id.as_str() {
        "simulation" => json!({
            "definitionId":item_id,"scenarioId":item["scenarioId"],"simulatorId":item["simulatorId"],"runtimeId":item["runtimeId"],
            "episodes":item["episodes"],"parallelEnvs":item["parallelEnvs"],"outputs":item["outputModalities"]
        }),
        "training" => json!({
            "definitionId":item_id,"datasetId":item["datasetId"],"scenarioId":item["scenarioId"],
            "mode":item["trainingMode"],"algorithm":item["algorithm"],"framework":item["framework"],
            "codeRef":item["codeRef"],"containerImage":item["containerImage"],"baseModelRef":item["baseModelRef"],
            "hyperparameters":item["hyperparameters"],"maxSteps":item["maxSteps"],"checkpointInterval":item["checkpointInterval"],"seed":item["seed"]
        }),
        _ => json!({
            "definitionId":item_id,"policyRef":item["policyRef"],"datasetId":item["datasetId"],"scenarioId":item["scenarioId"],
            "metrics":item["metrics"],"thresholds":item["thresholdSpec"],"seeds":item["seeds"]
        }),
    };
    let run_body = json!({
        "type":center_id,"name":item["name"],"resourceId":item["resourceId"],"config":config
    });
    let mut run = prepare_run_record(&state, &run_body).await?;
    let files = state
        .repository
        .module_files
        .as_ref()
        .context("Module files unavailable")?;
    let definition_scope = module_files::scope("item", &center_id).unwrap();
    run["config"]["definitionRef"] = files.pin(definition_scope, &item)?;
    run["execution"]["definitionValidation"] = report.clone();
    if let Some(runtime_id) = item["runtimeId"]
        .as_str()
        .filter(|id| center_id == "simulation" && !id.trim().is_empty())
    {
        let runtime = simulation::find_runtime(&state, runtime_id).await?;
        run["config"]["runtimeRef"] = files.pin(
            module_files::scope("simulation_runtime", "simulation").unwrap(),
            &runtime,
        )?;
    }
    if center_id == "simulation" {
        if let Some(simulator_id) = item["simulatorId"].as_str() {
            if let Some(simulator) = state
                .repository
                .find_in_center(simulator_id, "simulator", "simulation")
                .await?
            {
                run["config"]["simulatorRef"] = files.pin(
                    module_files::scope("simulator", "simulation").unwrap(),
                    &simulator,
                )?;
            }
        }
    }
    let mut output_dataset = Value::Null;
    let mut output_policy = Value::Null;
    if center_id == "simulation" && item["generateDataset"].as_bool() == Some(true) {
        let dataset_id = Uuid::new_v4().to_string();
        let output_uri = format!(
            "{}/dataset",
            run["outputUri"]
                .as_str()
                .unwrap_or_default()
                .trim_end_matches('/')
        );
        let dataset = domain::normalize_dataset_metadata(json!({
            "id":dataset_id,"name":item["outputDatasetName"],"version":"v1","lifecycle":"draft",
            "detail":format!("{} Episodes generated from simulation definition {}",item["name"].as_str().unwrap_or("Simulation"),item["episodes"].as_u64().unwrap_or_default()),
            "scope":format!("Scenario {} · {}",item["scenarioId"].as_str().unwrap_or("Unbound"),item["simulatorId"].as_str().unwrap_or("Unbound")),
            "datasetClass":"simulation_rollout","nativeFormat":"Episode Bundle","sourceUri":output_uri,"storageBackendId":run["storageBackendId"],
            "sampleUnit":"episode","channels":item["outputModalities"],
            "howToRead":"Read with Episode index in manifest, use timestamp to align observations, status and movements; coordinates inherit bound scenes and robotic assets.",
            "episodeCount":item["episodes"],
            "provenance":{"operation":"simulation_generation","simulationDefinitionId":item_id,"simulationRunId":run["id"],"scenarioId":item["scenarioId"],"simulatorId":item["simulatorId"]},
            "updatedAt":Utc::now().to_rfc3339()
        }));
        let planned = json!({"dataset":dataset_model::normalize(dataset.clone()),"state":"planned","provenance":dataset["provenance"]});
        run["config"]["plannedOutput"] = planned.clone();
        output_dataset = planned;
    } else if center_id == "training" {
        let policy_id = format!("policy-{}", short_id());
        let checkpoint_uri = format!(
            "{}/checkpoints/latest",
            run["outputUri"]
                .as_str()
                .unwrap_or_default()
                .trim_end_matches('/')
        );
        let policy = json!({
            "id":policy_id.clone(),"name":item["outputPolicyName"],"version":"v1","status":zh_cn::STATUS_AWAITING_TRAINING,"availability":"reserved",
            "trainingDefinitionId":item_id,"trainingRunId":run["id"],"trainingMode":item["trainingMode"],
            "algorithm":item["algorithm"],"framework":item["framework"],"datasetId":item["datasetId"],"scenarioId":item["scenarioId"],
            "checkpointUri":checkpoint_uri.clone(),"storageBackendId":run["storageBackendId"],
            "policyCard":{"intendedUse":item["scope"],"limitations":"The training will be completed and the evaluation will take place before the release.","metrics":{}},
            "createdAt":Utc::now().to_rfc3339(),"updatedAt":Utc::now().to_rfc3339()
        });
        output_policy = policy;
    }
    let mut records = vec![("run", center_id.as_str(), &run)];
    if !output_policy.is_null() {
        records.push(("policy", "training", &output_policy));
    }
    state.repository.insert_bundle(&records).await?;
    add_activity(
        &state,
        &center_id,
        &format!(
            "{} registered as pending implementation plan",
            item["name"].as_str().unwrap_or("Task")
        ),
        "neutral",
    )
    .await?;
    let mut item = state
        .repository
        .find_in_center(&item_id, "item", &center_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Item not found"))?;
    item["validation"] = report.clone();
    Ok(Json(
        json!({"item":item,"report":report,"run":run,"plannedOutput":output_dataset,"outputPolicy":output_policy}),
    ))
}

async fn list_simulators(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let mut simulators = domain::simulators();
    simulators.extend(state.repository.list("simulator").await?);
    Ok(Json(json!({"simulators":simulators})))
}

async fn create_simulator(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    for key in ["password", "token", "apiKey", "secret", "privateKey"] {
        if body.get(key).is_some_and(|value| !value.is_null()) {
            return Err(ApiError::bad_request(
                "Bans the preservation of simulator explicits, please use credentialref",
            ));
        }
    }
    let name = body["name"].as_str().unwrap_or_default().trim();
    let kind = body["kind"].as_str().unwrap_or("custom").trim();
    let endpoint = body["endpoint"].as_str().unwrap_or_default().trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("The emulator name cannot be empty"));
    }
    if !endpoint.is_empty() {
        let parsed = Url::parse(endpoint)
            .map_err(|_| ApiError::bad_request("Endpoint must be a valid URL"))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ApiError::bad_request("Endpoint only supports HTTP(S)"));
        }
    }
    let credential_ref = body["credentialRef"].as_str().unwrap_or_default().trim();
    if !credential_ref.is_empty()
        && !["env://", "secret://", "vault://", "iam://"]
            .iter()
            .any(|prefix| credential_ref.starts_with(prefix))
    {
        return Err(ApiError::bad_request(
            "credentialRef must use an env://, secret://, vault://, or iam:// reference",
        ));
    }
    let id = format!("simulator-{}", short_id());
    let simulator = json!({
        "id":id,"name":name,"kind":kind,"endpoint":endpoint,"managed":true,"status":"registered",
        "capabilities":string_list(body.get("capabilities")),"credentialRef":credential_ref,
        "createdAt":Utc::now().to_rfc3339(),"security":{"secretStoredInSql":false}
    });
    state
        .repository
        .insert("simulator", "simulation", &id, None, &simulator)
        .await?;
    Ok((StatusCode::CREATED, Json(json!({"simulator":simulator}))))
}

async fn delete_simulator(
    State(state): State<Arc<AppState>>,
    Path(simulator_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if domain::simulators()
        .iter()
        .any(|simulator| simulator["id"].as_str() == Some(simulator_id.as_str()))
    {
        return Err(ApiError::bad_request("Inline emulator cannot be deleted"));
    }
    let simulator = state
        .repository
        .find_in_center(&simulator_id, "simulator", "simulation")
        .await?
        .ok_or_else(|| ApiError::not_found("No emulator exists"))?;
    let referenced = state
        .repository
        .list_center("item", "simulation")
        .await?
        .iter()
        .any(|item| item["simulatorId"].as_str() == Some(simulator_id.as_str()));
    if referenced {
        return Err(ApiError::conflict(
            "The emulator is still being copied as a reference. Please modify the reference definition first",
        ));
    }
    state
        .repository
        .delete_in_center(&simulator_id, "simulator", "simulation")
        .await?;
    Ok(Json(
        json!({"deleted":true,"simulatorId":simulator_id,"name":simulator["name"]}),
    ))
}

const MAX_KUBECONFIG_BYTES: usize = 1024 * 1024;

async fn upload_kubeconfig(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let mut content = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| ApiError::bad_request(format!("Unable to read upload file: {error}")))?
    {
        if field.name() != Some("file") {
            continue;
        }
        let bytes = field.bytes().await.map_err(|error| {
            ApiError::bad_request(format!("Unable to read Kubeconfig: {error}"))
        })?;
        if bytes.len() > MAX_KUBECONFIG_BYTES {
            return Err(ApiError::bad_request("Kubeconfig file cannot exceed 1 MiB"));
        }
        content = Some(bytes);
        break;
    }
    let content = content.ok_or_else(|| ApiError::bad_request("Please select Kubeconfig file"))?;
    let text = std::str::from_utf8(&content)
        .map_err(|_| ApiError::bad_request("Kubeconfig must be a UTF-8 YAML file"))?;
    if !["apiVersion:", "clusters:", "contexts:", "users:"]
        .iter()
        .all(|marker| text.contains(marker))
    {
        return Err(ApiError::bad_request(
            "Files missing apiVersion, rules, constex or uss, not valid Kubeconfig",
        ));
    }
    std::fs::create_dir_all(&state.credential_dir).map_err(|error| {
        ApiError::internal(format!("Could not close temporary folder: %s {error}"))
    })?;
    let credential_id = format!("kubeconfig-{}", Uuid::new_v4());
    let path = state.credential_dir.join(format!("{credential_id}.yaml"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).map_err(|error| {
        ApiError::internal(format!("Could not safely save Kubeconfig: {error}"))
    })?;
    {
        use std::io::Write;
        file.write_all(&content)
            .map_err(|error| ApiError::internal(format!("Unable to save Kubeconfig: {error}")))?;
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "credentialRef":format!("managed-file://{credential_id}"),
            "kind":"kubeconfig","stored":true,"contentReturned":false
        })),
    ))
}

async fn list_resources(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let resources = state.repository.list_center("item", "resource").await?;
    Ok(Json(json!({
        "resources":resources,
        "resourceTypes":[
            {"id":"ssh_machine","name":"SSH machine / GPU server"},
            {"id":"kubernetes_cluster","name":"Kubernetes cluster"}
        ],
        "security":{"secretStorage":"reference_only"}
    })))
}

fn managed_credential_path(credential_dir: &std::path::Path, reference: &str) -> Option<PathBuf> {
    let id = reference.strip_prefix("managed-file://")?;
    if !id.starts_with("kubeconfig-")
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
    {
        return None;
    }
    Some(credential_dir.join(format!("{id}.yaml")))
}

async fn delete_resource(
    State(state): State<Arc<AppState>>,
    Path(resource_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let resource = state
        .repository
        .find_in_center(&resource_id, "item", "resource")
        .await?
        .ok_or_else(|| ApiError::not_found("Calculate resource does not exist"))?;
    if state
        .repository
        .list("simulation_runtime")
        .await?
        .iter()
        .any(|r| r["resourceId"] == resource_id)
    {
        return Err(ApiError::conflict(
            "The resource is still tied to a virtual operating environment, and please modify or delete the corresponding operating environment configuration",
        ));
    }
    if state
        .repository
        .list_center("item", "resource")
        .await?
        .iter()
        .any(|r| r["connection"]["sshGatewayResourceId"].as_str() == Some(resource_id.as_str()))
    {
        return Err(ApiError::conflict(
            "The developer is still being used as a cluster SSH gateway. Please modify the configuration of the cluster connection",
        ));
    }
    let runs = state.repository.list("run").await?;
    if runs.iter().any(|r| {
        r["config"]["executor"].is_object()
            && !matches!(
                r["status"].as_str(),
                Some("completed" | "failed" | "cancelled")
            )
            && (r["resourceId"].as_str() == Some(resource_id.as_str())
                || r["execution"]["gatewaySnapshot"]["id"].as_str() == Some(resource_id.as_str()))
    }) {
        return Err(ApiError::conflict(
            "Unfinished tasks for which the resources are still linked, please cancel and confirm the discontinuation of the mandate",
        ));
    }
    let historical_bindings = runs
        .iter()
        .filter(|run| {
            run["resourceId"].as_str() == Some(resource_id.as_str())
                || run
                    .pointer("/resourceBinding/resourceId")
                    .and_then(Value::as_str)
                    == Some(resource_id.as_str())
        })
        .count();
    let deleted = state
        .repository
        .delete_in_center(&resource_id, "item", "resource")
        .await?;
    if !deleted {
        return Err(ApiError::not_found("Calculate resource does not exist"));
    }

    let credential_ref = resource["credentialRef"].as_str().unwrap_or_default();
    let remaining_resources = state.repository.list_center("item", "resource").await?;
    let credential_cleanup =
        if let Some(path) = managed_credential_path(&state.credential_dir, credential_ref) {
            if remaining_resources
                .iter()
                .any(|candidate| candidate["credentialRef"] == credential_ref)
            {
                "retained_shared"
            } else {
                match std::fs::remove_file(path) {
                    Ok(()) => "removed",
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => "already_absent",
                    Err(_) => "cleanup_failed",
                }
            }
        } else {
            "not_managed"
        };
    let name = resource["name"].as_str().unwrap_or("Compute resources");
    let _ = add_activity(
        &state,
        "resource",
        &format!("Calculating Resource {name} Deleted"),
        "neutral",
    )
    .await;
    Ok(Json(json!({
        "deleted":true,"resourceId":resource_id,"name":name,
        "historicalBindingsRetained":historical_bindings,
        "credentialCleanup":credential_cleanup
    })))
}

fn extract_disk_requirement_gib(message: &str) -> Option<f64> {
    let lower = message.to_lowercase();
    if !lower.contains(zh_cn::DISK) && !lower.contains("disk") && !lower.contains("storage") {
        return None;
    }
    let characters = lower.char_indices().collect::<Vec<_>>();
    for (position, (start, character)) in characters.iter().enumerate() {
        if !character.is_ascii_digit() {
            continue;
        }
        let mut end = *start;
        for (_, next) in characters.iter().skip(position) {
            if next.is_ascii_digit() || *next == '.' {
                end += next.len_utf8();
            } else {
                break;
            }
        }
        let number = lower[*start..end].parse::<f64>().ok()?;
        let unit = lower[end..].trim_start().chars().next()?;
        if unit == 'g' {
            return Some(number);
        }
        if unit == 't' {
            return Some(number * 1024.0);
        }
    }
    None
}

async fn resource_match_result(state: &AppState, body: &Value) -> Result<Value, ApiError> {
    let resource_type = body["resourceType"].as_str().unwrap_or("ssh_machine");
    if !matches!(resource_type, "ssh_machine" | "kubernetes_cluster" | "any") {
        return Err(ApiError::bad_request("Unsupported resource matching type"));
    }
    let min_disk_gib = body["minWorkspaceDiskGiB"]
        .as_f64()
        .or_else(|| {
            body.pointer("/constraints/workspaceStorage/allocatableBytes/gte")
                .and_then(Value::as_u64)
                .map(|bytes| bytes as f64 / 1024.0 / 1024.0 / 1024.0)
        })
        .unwrap_or_default();
    if !min_disk_gib.is_finite() || !(0.0..=1_000_000.0).contains(&min_disk_gib) {
        return Err(ApiError::bad_request("Disk capacity is beyond the range."));
    }
    let min_disk_bytes = (min_disk_gib * 1024.0 * 1024.0 * 1024.0).ceil() as u64;
    let require_healthy = body["requireHealthy"].as_bool().unwrap_or(true);
    let resources = state.repository.list_center("item", "resource").await?;
    let mut candidates = Vec::new();
    let mut rejected = Vec::new();
    for resource in resources {
        let candidate_type = resource["resourceType"].as_str().unwrap_or_default();
        if resource_type != "any" && candidate_type != resource_type {
            continue;
        }
        let summary = resource
            .pointer("/profile/summary")
            .cloned()
            .unwrap_or_else(|| resource_summary(&resource));
        let allocatable_bytes = summary
            .pointer("/workspaceStorage/allocatableBytes")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let healthy = summary["healthy"].as_bool().unwrap_or(false);
        let mut reasons = Vec::new();
        if require_healthy && !healthy {
            reasons.push("Resources are not healthy right now.".to_string());
        }
        if min_disk_bytes > 0 && allocatable_bytes < min_disk_bytes {
            reasons.push(format!(
                "Scheduled work directory space {:.1} GiB, smaller than required {:.1} GiB",
                allocatable_bytes as f64 / 1024.0 / 1024.0 / 1024.0,
                min_disk_gib
            ));
        }
        let candidate = json!({
            "resourceId":resource["id"],"name":resource["name"],"resourceType":candidate_type,
            "status":resource["status"],"summary":summary,"allocatableBytes":allocatable_bytes,
            "allocatableGiB":((allocatable_bytes as f64 / 1024.0 / 1024.0 / 1024.0) * 10.0).round() / 10.0,
            "lastObservedAt":resource["lastCheckedAt"],"reasons":reasons
        });
        if candidate["reasons"].as_array().is_some_and(Vec::is_empty) {
            candidates.push(candidate);
        } else {
            rejected.push(candidate);
        }
    }
    candidates.sort_by(|left, right| {
        right["allocatableBytes"]
            .as_u64()
            .cmp(&left["allocatableBytes"].as_u64())
    });
    Ok(json!({
        "id":format!("match-{}",short_id()),
        "constraints":{
            "resourceType":resource_type,"requireHealthy":require_healthy,
            "workspaceStorage":{"allocatableBytes":{"gte":min_disk_bytes},"display":format!("≥ {:.1} GiB",min_disk_gib)}
        },
        "candidates":candidates,"rejected":rejected,
        "recommended":candidates.first().cloned(),
        "requiresRevalidationBeforeExecution":true,
        "evaluatedAt":Utc::now().to_rfc3339()
    }))
}

async fn match_resources(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"match":resource_match_result(&state,&body).await?}),
    ))
}

fn capacity_override(body: &Value) -> Result<Option<Value>, ApiError> {
    let enabled = body["manualCapacityOverride"]
        .as_bool()
        .unwrap_or_else(|| matches!(body["manualCapacityOverride"].as_str(), Some("on" | "true")));
    if !enabled {
        return Ok(None);
    }
    let unsigned = |key: &str| {
        body[key]
            .as_u64()
            .or_else(|| body[key].as_str().and_then(|value| value.parse().ok()))
    };
    let decimal = |key: &str| {
        body[key]
            .as_f64()
            .or_else(|| body[key].as_str().and_then(|value| value.parse().ok()))
    };
    let gpu_count = unsigned("gpuCount").ok_or_else(|| {
        ApiError::bad_request("The number of GPUs cannot be empty when manually corrected")
    })?;
    let cpu_cores = unsigned("cpuCores").ok_or_else(|| {
        ApiError::bad_request("CPU numbers cannot be empty when manually corrected")
    })?;
    let memory_gb = decimal("memoryGb").ok_or_else(|| {
        ApiError::bad_request("Memory capacity cannot be empty when manual fixes")
    })?;
    if gpu_count > 100_000 || cpu_cores > 1_000_000 || !(0.0..=100_000_000.0).contains(&memory_gb) {
        return Err(ApiError::bad_request(
            "Manually modified resource specifications are beyond the scope of effectiveness",
        ));
    }
    let gpu_models = body["gpuModels"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_else(|| {
            body["gpuModels"]
                .as_str()
                .unwrap_or_default()
                .split([',', '，'])
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .collect()
        });
    let gpu_model = gpu_models.first().cloned().unwrap_or_default();
    Ok(Some(json!({
        "source":"manual_override","gpuCount":gpu_count,"gpuModels":gpu_models,
        "gpuModel":gpu_model,"cpuCores":cpu_cores,"memoryGb":memory_gb
    })))
}

fn effective_capacity(detected: &Value, override_capacity: Option<&Value>) -> Value {
    let Some(override_capacity) = override_capacity.filter(|value| value.is_object()) else {
        return detected.clone();
    };
    let mut capacity = detected.clone();
    if !capacity.is_object() {
        capacity = json!({});
    }
    if let (Some(target), Some(overrides)) =
        (capacity.as_object_mut(), override_capacity.as_object())
    {
        for (key, value) in overrides {
            target.insert(key.clone(), value.clone());
        }
    }
    capacity
}

fn resource_summary(resource: &Value) -> Value {
    let capacity = &resource["capacity"];
    let gpu_count = capacity["gpuCount"].as_u64().unwrap_or_default();
    let gpu_model = capacity["gpuModel"].as_str().unwrap_or_default();
    let accelerators = if gpu_count > 0 {
        json!([{"type":"gpu","vendor":"nvidia","model":gpu_model,"count":gpu_count}])
    } else {
        json!([])
    };
    json!({
        "resourceClass":"compute",
        "resourceType":resource["resourceType"],
        "cpuCores":capacity["cpuCores"],
        "memoryGb":capacity["memoryGb"],
        "accelerators":accelerators,
        "workspaceStorage":capacity.get("workspaceStorage").cloned().unwrap_or(Value::Null),
        "capabilities":resource.get("workloads").cloned().unwrap_or_else(||json!([])),
        "healthy":resource["status"] == zh_cn::STATUS_HEALTHY,
        "available":resource["status"] == zh_cn::STATUS_HEALTHY,
        "lastObservedAt":resource.get("lastCheckedAt").cloned().unwrap_or(Value::Null)
    })
}

fn sync_resource_profile(resource: &mut Value) {
    let observed = &resource["detectedCapacity"];
    let override_capacity = resource.get("capacityOverride").filter(|v| v.is_object());
    resource["capacity"] = if observed.is_object() || override_capacity.is_some() {
        effective_capacity(observed, override_capacity)
    } else {
        json!({"source":"pending_probe","gpuCount":0,"gpuModels":[],"cpuCores":0,"memoryGb":0})
    };
    if let Some(checked_at) = resource["lastCheckedAt"].as_str().map(str::to_owned) {
        if let Some(discovery) = resource["discovery"].as_object_mut() {
            discovery
                .entry("lastProbedAt")
                .or_insert_with(|| json!(checked_at));
        }
    }
    let override_value = resource
        .get("capacityOverride")
        .filter(|value| value.is_object())
        .map(|capacity| json!({"capacity":capacity}))
        .unwrap_or(Value::Null);
    resource["profile"] = json!({
        "schema":format!("compute.{}/v1",resource["resourceType"].as_str().unwrap_or("unknown")),
        "spec":{
            "connection":resource["connection"],
            "credentialRef":resource["credentialRef"]
        },
        "observed":{
            "capacity":resource["detectedCapacity"],
            "discovery":resource["discovery"]
        },
        "override":override_value,
        "summary":resource_summary(resource)
    });
}

async fn resolve_gateway(state: &AppState, gateway_id: &str) -> Result<Option<Value>, ApiError> {
    if gateway_id.is_empty() {
        return Ok(None);
    }
    let gateway = state
        .repository
        .find_in_center(gateway_id, "item", "resource")
        .await?
        .ok_or_else(|| ApiError::bad_request("SSH gateway resources do not exist"))?;
    if gateway["resourceType"] != "ssh_machine" {
        return Err(ApiError::bad_request(
            "The SSH gateway must select the installed SSH developer",
        ));
    }
    Ok(Some(gateway))
}

async fn create_resource(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    for key in [
        "password",
        "privateKey",
        "privateKeyContent",
        "token",
        "kubeconfig",
        "clientCertificate",
        "clientKey",
    ] {
        if body.get(key).is_some_and(|value| !value.is_null()) {
            return Err(ApiError::bad_request(
                "Prohibits the submission of passwords, private keys, Token or Kubeconfig, using credentialref",
            ));
        }
    }
    let value = |key: &str| body[key].as_str().unwrap_or_default().trim();
    let name = value("name");
    let resource_type = value("resourceType");
    if name.is_empty() || !matches!(resource_type, "ssh_machine" | "kubernetes_cluster") {
        return Err(ApiError::bad_request(
            "The name cannot be empty, the resource type only supports SSH developers or Kubernetes clusters",
        ));
    }
    let credential_ref = if resource_type == "ssh_machine" && value("credentialRef").is_empty() {
        "ssh-config://default".to_string()
    } else {
        value("credentialRef").to_string()
    };
    if credential_ref.is_empty()
        || ![
            "ssh-config://",
            "env://",
            "file://",
            "managed-file://",
            "ssh-agent://",
            "secret://",
            "vault://",
            "iam://",
        ]
        .iter()
        .any(|prefix| credential_ref.starts_with(prefix))
    {
        return Err(ApiError::bad_request(
            "credentialRef must use a supported SSH, managed-file, file, environment, or secret reference",
        ));
    }
    let id = format!("resource-{}", short_id());
    let now = Utc::now().to_rfc3339();
    let workloads = value_list(&body, "workloads");
    let labels = value_list(&body, "labels");
    let capacity_override = capacity_override(&body)?;
    let (connection, external_key, version, scope) = if resource_type == "ssh_machine" {
        let host = value("host");
        let username = value("username");
        let port = body["port"]
            .as_u64()
            .or_else(|| value("port").parse().ok())
            .unwrap_or(22);
        if host.is_empty()
            || username.is_empty()
            || host.contains(['/', ' ', '@'])
            || !(1..=65535).contains(&port)
        {
            return Err(ApiError::bad_request(
                "SSH Host, username and valid port cannot be empty, Host cannot contain paths or spaces",
            ));
        }
        let workspace_root = if value("workspaceRoot").is_empty() {
            "/workspace"
        } else {
            value("workspaceRoot")
        };
        if !workspace_root.starts_with('/')
            || workspace_root.len() > 1024
            || workspace_root.contains(['\n', '\r', '\0'])
        {
            return Err(ApiError::bad_request(
                "SSH work directory must be a valid absolute path",
            ));
        }
        (
            json!({"type":"ssh","host":host,"port":port,"username":username,"workspaceRoot":workspace_root,"jumpHost":value("jumpHost"),"authMethod":value("authMethod")}),
            format!("resource:ssh:{username}@{host}:{port}"),
            format!("SSH · {host}"),
            format!("{username}@{host}:{port} · {workspace_root}"),
        )
    } else {
        let api_server = value("apiServer");
        if !api_server.is_empty() {
            let parsed = Url::parse(api_server)
                .map_err(|_| ApiError::bad_request("Kubernetes API Server must be valid URLs"))?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(ApiError::bad_request(
                    "Kubernetes API Server only supports HTTP(S)",
                ));
            }
        }
        let context = value("context");
        let namespace = if value("namespace").is_empty() {
            "default"
        } else {
            value("namespace")
        };
        let context_key = if context.is_empty() {
            credential_ref.as_str()
        } else {
            context
        };
        (
            json!({"type":"kubernetes","apiServer":api_server.trim_end_matches('/'),"context":context,"namespace":namespace,"authMethod":value("authMethod"),"imagePullSecrets":image_pull_secrets(body.get("imagePullSecrets"))?,"sshGatewayResourceId":resolve_gateway(&state, value("sshGatewayResourceId")).await?.map(|r|r["id"].clone())}),
            format!(
                "resource:kubernetes:{}:{context_key}",
                api_server.trim_end_matches('/'),
            ),
            format!(
                "K8s · {}",
                if context.is_empty() {
                    "current-context"
                } else {
                    context
                }
            ),
            format!(
                "{} / {namespace}",
                if context.is_empty() {
                    "current-context"
                } else {
                    context
                }
            ),
        )
    };
    if state.repository.external_exists(&external_key).await? {
        return Err(ApiError::conflict(
            "The same connection targets have been programmed to operate.",
        ));
    }
    let mut resource = json!({
        "id":id,"name":name,"resourceType":resource_type,"version":version,"status":zh_cn::STATUS_AWAITING_PROBE,
        "detail":"Waiting for automatic system detection","scope":scope,"connection":connection,
        "capacityOverride":capacity_override,
        "discovery":{"status":"pending","source":"system_probe"},
        "workloads":workloads,"labels":labels,
        "credentialRef":credential_ref,
        "security":{"secretStoredInSql":false,"credentialMode":"reference_only"},
        "createdAt":now,"updatedAt":now
    });
    sync_resource_profile(&mut resource);
    state
        .repository
        .insert("item", "resource", &id, Some(&external_key), &resource)
        .await?;
    add_activity(
        &state,
        "resource",
        &format!("Run resource {name} is accounted for"),
        "neutral",
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!({"resource":resource}))))
}

async fn update_resource(
    State(state): State<Arc<AppState>>,
    Path(resource_id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let existing = state
        .repository
        .find_in_center(&resource_id, "item", "resource")
        .await?
        .ok_or_else(|| ApiError::not_found("Calculate resource does not exist"))?;
    for key in [
        "password",
        "privateKey",
        "privateKeyContent",
        "token",
        "kubeconfig",
        "clientCertificate",
        "clientKey",
    ] {
        if body.get(key).is_some_and(|value| !value.is_null()) {
            return Err(ApiError::bad_request(
                "Prohibits the submission of passwords, private keys, Token or Kubeconfig, using credentialref",
            ));
        }
    }
    let value = |key: &str| body[key].as_str().unwrap_or_default().trim();
    let name = value("name");
    if body
        .get("expectedRevision")
        .is_some_and(|v| v.as_i64() != existing["revision"].as_i64())
    {
        return Err(ApiError::conflict(
            "Resource changed; refresh before editing",
        ));
    }
    let resource_type = value("resourceType");
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "Calculating resource name cannot be empty",
        ));
    }
    if existing["resourceType"].as_str() != Some(resource_type) {
        return Err(ApiError::bad_request(
            "Unable to change calculation resource type while editing",
        ));
    }
    let credential_ref = if resource_type == "ssh_machine" && value("credentialRef").is_empty() {
        "ssh-config://default".to_string()
    } else {
        value("credentialRef").to_string()
    };
    if credential_ref.is_empty()
        || ![
            "ssh-config://",
            "env://",
            "file://",
            "managed-file://",
            "ssh-agent://",
            "secret://",
            "vault://",
            "iam://",
        ]
        .iter()
        .any(|prefix| credential_ref.starts_with(prefix))
    {
        return Err(ApiError::bad_request(
            "Could not close temporary folder: %s",
        ));
    }
    let (connection, external_key, version, scope) = if resource_type == "ssh_machine" {
        let host = value("host");
        let username = value("username");
        let port = body["port"]
            .as_u64()
            .or_else(|| value("port").parse().ok())
            .unwrap_or(22);
        if host.is_empty()
            || username.is_empty()
            || host.contains(['/', ' ', '@'])
            || !(1..=65535).contains(&port)
        {
            return Err(ApiError::bad_request(
                "SSH Host, username and valid port cannot be empty, Host cannot contain paths or spaces",
            ));
        }
        let workspace_root = if value("workspaceRoot").is_empty() {
            "/workspace"
        } else {
            value("workspaceRoot")
        };
        if !workspace_root.starts_with('/')
            || workspace_root.len() > 1024
            || workspace_root.contains(['\n', '\r', '\0'])
        {
            return Err(ApiError::bad_request(
                "SSH work directory must be a valid absolute path",
            ));
        }
        (
            json!({"type":"ssh","host":host,"port":port,"username":username,"workspaceRoot":workspace_root,"jumpHost":value("jumpHost"),"authMethod":value("authMethod")}),
            format!("resource:ssh:{username}@{host}:{port}"),
            format!("SSH · {host}"),
            format!("{username}@{host}:{port} · {workspace_root}"),
        )
    } else {
        let api_server = value("apiServer");
        if !api_server.is_empty() {
            let parsed = Url::parse(api_server)
                .map_err(|_| ApiError::bad_request("Kubernetes API Server must be valid URLs"))?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(ApiError::bad_request(
                    "Kubernetes API Server only supports HTTP(S)",
                ));
            }
        }
        let context = value("context");
        let namespace = if value("namespace").is_empty() {
            "default"
        } else {
            value("namespace")
        };
        let context_key = if context.is_empty() {
            credential_ref.as_str()
        } else {
            context
        };
        (
            json!({"type":"kubernetes","apiServer":api_server.trim_end_matches('/'),"context":context,"namespace":namespace,"authMethod":value("authMethod"),"imagePullSecrets":image_pull_secrets(body.get("imagePullSecrets").or_else(||existing["connection"].get("imagePullSecrets")))?,"sshGatewayResourceId":resolve_gateway(&state, body.get("sshGatewayResourceId").map(|_|value("sshGatewayResourceId")).unwrap_or_else(||existing["connection"]["sshGatewayResourceId"].as_str().unwrap_or_default())).await?.map(|r|r["id"].clone())}),
            format!(
                "resource:kubernetes:{}:{context_key}",
                api_server.trim_end_matches('/'),
            ),
            format!(
                "K8s · {}",
                if context.is_empty() {
                    "current-context"
                } else {
                    context
                }
            ),
            format!(
                "{} / {namespace}",
                if context.is_empty() {
                    "current-context"
                } else {
                    context
                }
            ),
        )
    };
    if state
        .repository
        .external_exists_except(&external_key, &resource_id)
        .await?
    {
        return Err(ApiError::conflict(
            "Computation resources for the same connection target already exist",
        ));
    }
    let capacity_override = capacity_override(&body)?;
    let now = Utc::now().to_rfc3339();
    let mut resource = json!({
        "id":resource_id,"name":name,"resourceType":resource_type,"version":version,"status":zh_cn::STATUS_AWAITING_PROBE,
        "detail":"Connection information updated, awaiting automatic system detection","scope":scope,"connection":connection,
        "revision":existing["revision"],
        "capacityOverride":capacity_override,
        "discovery":{"status":"pending","source":"system_probe","previousResultInvalidated":true},
        "workloads":[],"labels":existing.get("labels").cloned().unwrap_or_else(||json!([])),
        "credentialRef":credential_ref,
        "security":existing.get("security").cloned().unwrap_or_else(||json!({"secretStoredInSql":false,"credentialMode":"reference_only"})),
        "createdAt":existing.get("createdAt").cloned().unwrap_or_else(||json!(now)),"updatedAt":now
    });
    sync_resource_profile(&mut resource);
    state
        .repository
        .update_with_external_key(&resource_id, &external_key, &resource)
        .await?;
    add_activity(
        &state,
        "resource",
        &format!("Calculating resource {name} updated pending re-detection"),
        "neutral",
    )
    .await?;
    let resource = state
        .repository
        .find(&resource_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Resource missing"))?;
    Ok(Json(json!({"resource":resource})))
}

fn image_pull_secrets(value: Option<&Value>) -> Result<Vec<String>, ApiError> {
    let names: Vec<String> = match value {
        None | Some(Value::Null) => vec![],
        Some(Value::String(s)) => s
            .split([',', '，'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        Some(Value::Array(values)) => values
            .iter()
            .map(|v| {
                v.as_str().map(str::to_string).ok_or_else(|| {
                    ApiError::bad_request("Mirror pull voucher can only contain the name of Secret")
                })
            })
            .collect::<Result<_, _>>()?,
        _ => {
            return Err(ApiError::bad_request(
                "imagePullSecrets should be a name array or comma separated name",
            ));
        }
    };
    if names.len() > 5
        || names.iter().any(|s| {
            s.len() > 253
                || s.split('.').any(|part| {
                    part.is_empty()
                        || part.len() > 63
                        || part.starts_with('-')
                        || part.ends_with('-')
                        || !part
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                })
        })
    {
        return Err(ApiError::bad_request(
            "Configure a maximum of 5 valid Kubernetes Secret names, not accept voucher content or cross-naming spatial paths",
        ));
    }
    Ok(names)
}

async fn resource_action(
    State(state): State<Arc<AppState>>,
    Path((resource_id, action)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let mut resource = state
        .repository
        .find_in_center(&resource_id, "item", "resource")
        .await?
        .ok_or_else(|| ApiError::not_found("Run Resource does not exist"))?;
    if action == "prepare-execution" {
        if resource["resourceType"] != "kubernetes_cluster" {
            return Err(ApiError::bad_request(
                "Ready to execute space only for Kubernetes cluster",
            ));
        }
        let mut snapshot = resource.clone();
        snapshot["gatewaySnapshot"] = resolve_gateway(
            &state,
            resource["connection"]["sshGatewayResourceId"]
                .as_str()
                .unwrap_or_default(),
        )
        .await?
        .unwrap_or(Value::Null);
        let result = executor::prepare_namespace(&snapshot, &state.credential_dir)
            .await
            .map_err(|e| ApiError::unavailable(e.to_string()))?;
        add_activity(
            &state,
            "resource",
            &format!(
                "{}: The namespace for Kubernetes is prepared",
                resource["name"].as_str().unwrap_or_default()
            ),
            "neutral",
        )
        .await?;
        return Ok(Json(json!({"resource":resource,"preparation":result})));
    }
    if action != "check" {
        return Err(ApiError::not_found("Unknown resource operation"));
    }
    if resource["resourceType"].as_str().is_none() {
        return Err(ApiError::bad_request(
            "This example resource has not yet been configured to connect parameters, please create a connectable resource through the Access Resource",
        ));
    }
    let legacy_kubeconfig_context = resource["resourceType"] == "kubernetes_cluster"
        && resource
            .pointer("/connection/context")
            .and_then(Value::as_str)
            == resource.get("name").and_then(Value::as_str)
        && resource
            .pointer("/discovery/message")
            .and_then(Value::as_str)
            .is_some_and(|message| message.contains("does not exist"));
    if legacy_kubeconfig_context {
        resource["connection"]["context"] = json!("");
        resource["version"] = json!("K8s · current-context");
        let namespace = resource
            .pointer("/connection/namespace")
            .and_then(Value::as_str)
            .unwrap_or("default");
        resource["scope"] = json!(format!("current-context / {namespace}"));
    }
    let mut probe_resource = resource.clone();
    probe_resource["gatewaySnapshot"] = resolve_gateway(
        &state,
        resource["connection"]["sshGatewayResourceId"]
            .as_str()
            .unwrap_or_default(),
    )
    .await?
    .unwrap_or(Value::Null);
    let outcome = resource_probe::probe(&probe_resource, &state.credential_dir).await;
    let now = Utc::now().to_rfc3339();
    resource["status"] = json!(if outcome.success {
        zh_cn::STATUS_HEALTHY
    } else if outcome.credentials_available {
        "Detection Failed"
    } else {
        zh_cn::STATUS_CREDENTIAL_REF_UNRESOLVED
    });
    if outcome.success {
        resource["detectedCapacity"] = outcome.capacity.clone();
        resource["workloads"] = json!(outcome.workloads);
    }
    resource["discovery"] = outcome.discovery.clone();
    resource["lastCheckedAt"] = json!(now);
    resource["updatedAt"] = json!(now);
    sync_resource_profile(&mut resource);
    if outcome.success || resource["capacity"]["source"] == "manual_override" {
        let capacity = &resource["capacity"];
        resource["detail"] = json!(format!(
            "{} × {} · {} CPU · {} GB",
            capacity["gpuCount"].as_u64().unwrap_or(0),
            capacity["gpuModel"]
                .as_str()
                .filter(|value| !value.is_empty())
                .unwrap_or("GPU"),
            capacity["cpuCores"].as_u64().unwrap_or(0),
            capacity["memoryGb"].as_f64().unwrap_or(0.0)
        ));
    }
    state.repository.update(&resource_id, &resource).await?;
    let connection_preview = if resource["resourceType"] == "ssh_machine" {
        format!(
            "ssh -p {} {}@{}",
            resource
                .pointer("/connection/port")
                .and_then(Value::as_u64)
                .unwrap_or(22),
            resource
                .pointer("/connection/username")
                .and_then(Value::as_str)
                .unwrap_or("user"),
            resource
                .pointer("/connection/host")
                .and_then(Value::as_str)
                .unwrap_or("host")
        )
    } else {
        format!(
            "kubectl --context {} -n {} get nodes",
            resource
                .pointer("/connection/context")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or("current-context"),
            resource
                .pointer("/connection/namespace")
                .and_then(Value::as_str)
                .unwrap_or("default")
        )
    };
    Ok(Json(json!({
        "resource":resource,
        "report":{"checkMode":"runtime_probe","credentialsAvailable":outcome.credentials_available,
            "success":outcome.success,"message":outcome.message,
            "connectionPreview":connection_preview,
            "networkProbeExecuted":outcome.executed,"discovery":outcome.discovery}
    })))
}

async fn get_dataset_context(
    State(state): State<Arc<AppState>>,
    Path(dataset_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let dataset = state
        .repository
        .find_in_center(&dataset_id, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Dataset version does not exist"))?;
    let mut context = dataset_context_pack(&dataset);
    context["storageEvidence"] = dataset_evidence::current(&state, &dataset).await?;
    context["executionOperators"] = operators::catalog();
    let (capabilities, warning) = plugins::preview_catalog(&state).await;
    context["pluginCapabilities"] = json!(capabilities);
    context["pluginWarning"] = json!(warning);
    let reports = state.repository.dataset_reports(&dataset).await?;
    context["reports"] = json!(reports.items);
    context["unavailableReportIds"] = json!(reports.unavailable_ids);
    context["reportStorageStatus"] = json!(if reports.storage_unconfigured {
        "not_configured"
    } else {
        "configured"
    });
    Ok(Json(context))
}

async fn adopt_dataset_uri(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    use sha2::{Digest, Sha256};
    let body = dataset_card::input(&body)?;
    let tags = dataset_tags::parse(body.get("tags"))?;
    let value = |key: &str| body[key].as_str().unwrap_or_default().trim();
    let name = value("name");
    let source_uri = value("sourceUri");
    if name.is_empty() || source_uri.is_empty() {
        return Err(ApiError::bad_request(
            "Data set name and object storage URI cannot be empty",
        ));
    }
    let parsed = Url::parse(source_uri)
        .map_err(|_| ApiError::bad_request("Invalid URI format for object storage"))?;
    if !matches!(parsed.scheme(), "s3" | "gs" | "oss" | "obs" | "cos") {
        return Err(ApiError::bad_request(
            "Direct registration requires an s3://, gs://, oss://, obs://, or cos:// URI",
        ));
    }
    let bucket = parsed
        .host_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("Object storage URI must contain Bucket"))?;
    let prefix = parsed.path().trim_start_matches('/');
    if prefix.is_empty() {
        return Err(ApiError::bad_request(
            "Object storage URI must contain dataset Prefix",
        ));
    }
    if parsed.query().is_some()
        || parsed.fragment().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(ApiError::bad_request(
            "Object Storage URI should not contain a voucher, query parameters or Fragment",
        ));
    }
    let normalized_uri = format!(
        "{}://{}/{}",
        parsed.scheme(),
        bucket,
        prefix.trim_end_matches('/')
    );
    let storage_backends = state.repository.list("storage_backend").await?;
    let requested_backend_id = value("storageBackendId");
    let matches_source = |backend: &&Value| {
        backend["bucket"].as_str() == Some(bucket)
            && backend["provider"]
                .as_str()
                .and_then(object_storage::provider_uri_scheme)
                == Some(parsed.scheme())
    };
    let storage_backend = if !requested_backend_id.is_empty() {
        let backend = storage_backends
            .iter()
            .find(|backend| backend["id"].as_str() == Some(requested_backend_id))
            .ok_or_else(|| {
                ApiError::bad_request("The specified storage resource does not exist")
            })?;
        if !matches_source(&backend) {
            return Err(ApiError::bad_request(
                "Specifies that the storage resource Bucket or protocol does not match the URI data set",
            ));
        }
        Some(backend)
    } else {
        let matches: Vec<_> = storage_backends.iter().filter(matches_source).collect();
        if matches.len() == 1 {
            matches.first().copied()
        } else {
            None
        }
    };
    let id = Uuid::new_v4().to_string();
    let version = value("version");
    let version = if version.is_empty() { "v1" } else { version };
    let backend_id = storage_backend
        .and_then(|b| b["id"].as_str())
        .unwrap_or_default();
    // Idempotence belongs to this registration, not to a URI shared by different versions.
    let external_key = format!(
        "dataset-adopt:{}",
        hex::encode(Sha256::digest(
            json!([backend_id, normalized_uri, name, version]).to_string()
        ))
    );
    if let Some(existing) = state
        .repository
        .find_dataset_by_external_key(&external_key)
        .await?
    {
        return Ok((
            StatusCode::OK,
            Json(
                json!({"item":existing,"created":false,"message":"The version of the data set has been tapped."}),
            ),
        ));
    }
    let detail = value("detail");
    let native_format = value("nativeFormat");
    let sample_unit = value("sampleUnit");
    let dataset_class = value("datasetClass");
    let how_to_read = value("howToRead");
    let channels = string_list(body.get("channels"));
    let now = Utc::now().to_rfc3339();
    let mut item = domain::normalize_dataset_metadata(json!({
        "id":id,"name":name,"tags":tags,
        "version":if version.is_empty() {"v1"} else {version},"status":zh_cn::STATUS_PENDING_REVIEW,
        "detail":if detail.is_empty() {format!("{} object storage data set for direct innarculation",parsed.scheme().to_uppercase())} else {detail.to_string()},
        "scope":body["scope"].as_str().filter(|value|!value.trim().is_empty()).unwrap_or("External object storage . To be supplemented by the body and scene description"),
        "sourceUri":normalized_uri,"location":normalized_uri,
        "storageBackendId":storage_backend.and_then(|backend|backend["id"].as_str()),
        "storageAccessStatus":if storage_backend.is_some() {"backend_configured"} else {"backend_required_before_execution"},
        "datasetClass":if dataset_class.is_empty() {"unknown"} else {dataset_class},
        "nativeFormat":if native_format.is_empty() {"Directory / To be identified"} else {native_format},
        "sampleUnit":if sample_unit.is_empty() {"unknown"} else {sample_unit},
        "channels":channels,
        "howToRead":if how_to_read.is_empty() {"Read the directory first/schema and sample Episode, video, time stamp and label structure; Reader Recipe after the test is passed."} else {how_to_read},
        "description":body["description"].as_str().map(str::to_owned),
        "managedMode":"metadata","access":"controlled",
        "provenance":{"operation":"direct_object_storage_adopt","sourceUri":normalized_uri,"provider":parsed.scheme(),"bucket":bucket,"prefix":prefix.trim_end_matches('/'),"registeredAt":now},
        "createdAt":now,"updatedAt":now
    }));
    if let Some(artifacts) = body.get("artifacts") {
        item["artifacts"] = artifacts.clone();
    }
    if let Some(resources) = body.get("resources") {
        item["resources"] = resources.clone();
    }
    dataset_catalog::apply(&mut item, &body)?;
    dataset_model::validate(&dataset_model::normalize(item.clone()))?;
    state
        .repository
        .insert("item", "data", &id, Some(&external_key), &item)
        .await?;
    let item = state
        .repository
        .find_in_center(&dataset_model::reference(&item), "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Register version does not exist"))?;
    add_activity(
        &state,
        "data",
        &format!("{name} from {normalized_uri} tube"),
        "neutral",
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(
            json!({"item":item,"created":true,"message":"Dataset version created; original object kept in place"}),
        ),
    ))
}

async fn list_open_datasets(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let mut datasets = domain::open_datasets();
    for dataset in &mut datasets {
        let key = format!(
            "open-dataset:{}",
            dataset["id"].as_str().unwrap_or_default()
        );
        dataset["imported"] = json!(state.repository.external_exists(&key).await?);
    }
    Ok(Json(
        json!({"source":domain::open_dataset_source(),"customCatalogEnabled":true,"datasets":datasets}),
    ))
}

async fn register_public_dataset(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let value = |key: &str| body[key].as_str().unwrap_or_default().trim();
    let name = value("name");
    let uri = value("uri");
    let format = value("format");
    let docs_url = value("docsUrl");
    let license = value("license");
    if name.is_empty()
        || uri.is_empty()
        || format.is_empty()
        || docs_url.is_empty()
        || license.is_empty()
    {
        return Err(ApiError::bad_request(
            "Name, publicly available data URI, format, official description URL and license cannot be empty",
        ));
    }
    if body["authRequired"].as_bool().unwrap_or(false) {
        return Err(ApiError::bad_request(
            "Only open data sets without authentication are supported in issue 1",
        ));
    }
    let source_url = Url::parse(uri).map_err(|_| ApiError::bad_request("Open Data URI Invalid"))?;
    if !matches!(source_url.scheme(), "gs" | "s3" | "http" | "https") {
        return Err(ApiError::bad_request(
            "Public data URIs must use gs://, s3://, or HTTP(S)",
        ));
    }
    for key in ["docsUrl", "sourceSite", "paperUrl"] {
        let candidate = value(key);
        if !candidate.is_empty()
            && Url::parse(candidate)
                .ok()
                .is_none_or(|url| !matches!(url.scheme(), "http" | "https"))
        {
            return Err(ApiError::bad_request(format!("{key} must be HTTP(S) URL")));
        }
    }
    let requested_id = value("catalogId");
    let id = if requested_id.is_empty() {
        format!("catalog-{}", short_id())
    } else if requested_id.chars().all(|character| {
        character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
    }) {
        requested_id.to_string()
    } else {
        return Err(ApiError::bad_request(
            "Only lowercase letters, numbers and hyphens are allowed for cataloguing",
        ));
    };
    if domain::open_dataset(&id).is_some()
        || state
            .repository
            .find_dataset_by_external_key(&format!("open-dataset:{id}"))
            .await?
            .is_some()
    {
        return Err(ApiError::conflict(
            "This open data set identifier already exists",
        ));
    }
    let channels = value_list(&body, "channels");
    let episodes = value_u64(&body, "episodes");
    let size_gb = value_f64(&body, "sizeGb");
    let registered_name = if value("registeredName").is_empty() {
        id.as_str()
    } else {
        value("registeredName")
    };
    let version = if value("version").is_empty() {
        "external-v1"
    } else {
        value("version")
    };
    let sample_unit = if value("sampleUnit").is_empty() {
        "episode"
    } else {
        value("sampleUnit")
    };
    let dataset_class = if value("datasetClass").is_empty() {
        "robot_episode"
    } else {
        value("datasetClass")
    };
    let detail = if value("description").is_empty() {
        format!("{episodes} Episodes · {format} · {size_gb} GB")
    } else {
        value("description").to_string()
    };
    let source_name = if value("sourceName").is_empty() {
        format!("{name} Official Source")
    } else {
        value("sourceName").to_string()
    };
    let documentation = [value("sourceSite"), docs_url, value("paperUrl")]
        .into_iter()
        .filter(|entry| !entry.is_empty())
        .collect::<Vec<_>>();
    let prototype = domain::normalize_dataset_metadata(json!({
        "id":id,"name":name,"version":version,"status":zh_cn::STATUS_CATALOG_REGISTERED,"detail":detail,
        "scope":format!("{} · {}",value("robot"),value("scene")),"sourceUri":uri,
        "nativeFormat":format,"datasetClass":dataset_class,"sampleUnit":sample_unit,
        "channels":channels,"howToRead":value("howToRead"),"managedMode":"external_reference",
        "sourceSite":value("sourceSite"),"docsUrl":docs_url
    }));
    let mut profile = prototype["profile"].clone();
    if let Some(profile_object) = profile.as_object_mut() {
        if let Some(reader) = profile_object
            .get_mut("readerSpec")
            .and_then(|spec| spec.pointer_mut("/readers/0"))
            .and_then(Value::as_object_mut)
        {
            reader.insert(
                "options".into(),
                json!({
                    "dataset":registered_name,"dataDir":value("dataDir"),
                    "split":if value("split").is_empty() {"train"} else {value("split")}
                }),
            );
        }
        if let Some(semantics) = profile_object
            .get_mut("semantics")
            .and_then(Value::as_object_mut)
        {
            if !value("observationDescription").is_empty() {
                semantics["observation"]["description"] = json!(value("observationDescription"));
            }
            if !value("actionDescription").is_empty() {
                semantics["action"]["description"] = json!(value("actionDescription"));
            }
        }
        profile_object.insert("usageGuide".into(), json!({
            "recommendedStart":value("recommendedStart"),"sampleUri":value("sampleUri"),
            "fullUri":uri,"rawUri":value("rawUri"),
            "steps":value_list(&body,"usageSteps"),"expectedEffects":value_list(&body,"expectedEffects")
        }));
        profile_object.insert(
            "evidence".into(),
            json!({
                "documentation":documentation,
                "sampleEpisodeIds":[]
            }),
        );
    }
    let entry = json!({
        "id":id,"name":name,"registeredName":registered_name,"version":version,
        "robot":value("robot"),"morphology":value("morphology"),"episodes":episodes,"sizeGb":size_gb,
        "scene":value("scene"),"task":value("task"),"language":value("language"),
        "citationKey":value("citationKey"),"sourceId":format!("catalog:{id}"),"sourceName":source_name,
        "format":format,"uri":uri,"sampleUri":value("sampleUri"),"rawUri":value("rawUri"),
        "docsUrl":docs_url,"sourceSite":value("sourceSite"),"metadataPage":docs_url,"paperUrl":value("paperUrl"),
        "authRequired":false,"access":"public","importMode":"external_reference",
        "license":license,"licenseUrl":value("licenseUrl"),"datasetClass":dataset_class,
        "sampleUnit":sample_unit,"channels":channels,"howToRead":value("howToRead"),"profile":profile,
        "catalogOrigin":"platform_registered","createdAt":Utc::now().to_rfc3339()
    });
    let dataset_id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let item = source_retirement::public_dataset(&entry, &dataset_id, &id, &now);
    if state
        .repository
        .dataset_name_exists(name, version, &dataset_id)
        .await?
    {
        return Err(ApiError::conflict(
            "This data set name and version already exists",
        ));
    }
    state
        .repository
        .insert(
            "item",
            "data",
            &dataset_id,
            Some(&format!("open-dataset:{id}")),
            &item,
        )
        .await?;
    let item = state
        .repository
        .find_in_center(&dataset_id, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Register version does not exist"))?;
    add_activity(
        &state,
        "data",
        &format!("Open Data Set {name} Referenced Nucle (not downloaded)"),
        "neutral",
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"item":item,"created":true})),
    ))
}

async fn import_open_dataset(
    State(state): State<Arc<AppState>>,
    Path(dataset_id): Path<String>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let dataset = domain::open_dataset(&dataset_id)
        .ok_or_else(|| ApiError::not_found("Internal open data template does not exist"))?;
    let external_key = format!("open-dataset:{dataset_id}");
    let existing = state
        .repository
        .find_dataset_by_external_key(&external_key)
        .await?;
    // Catalog re-import is idempotent. Never overwrite a user's reader context
    // or silently mutate a published version with a refreshed upstream card.
    if let Some(item) = existing {
        return Ok((
            StatusCode::OK,
            Json(json!({"item":item,"created":false,"synced":false,"alreadyImported":true})),
        ));
    }
    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let item = source_retirement::public_dataset(&dataset, &id, &dataset_id, &now);
    state
        .repository
        .insert("item", "data", &id, Some(&external_key), &item)
        .await?;
    let item = state
        .repository
        .find_in_center(&dataset_model::reference(&item), "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Register version does not exist"))?;
    add_activity(
        &state,
        "data",
        &format!(
            "{} from {} {}",
            dataset["name"].as_str().unwrap_or_default(),
            dataset["sourceName"]
                .as_str()
                .unwrap_or("Open Data Catalogue"),
            "Quoted Narcos (not downloaded)"
        ),
        "neutral",
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"item":item,"created":true,"synced":false,"alreadyImported":false})),
    ))
}

async fn active_object_storage(
    state: &AppState,
) -> Result<(ObjectStorageConfig, Option<Value>), ApiError> {
    let active = state
        .repository
        .list("storage_backend")
        .await?
        .into_iter()
        .find(|backend| backend["isDefault"].as_bool() == Some(true));
    let storage = active
        .as_ref()
        .map(|backend| state.object_storage.with_backend(backend))
        .unwrap_or_else(|| state.object_storage.clone());
    Ok((storage, active))
}

fn sync_storage_resource_profile(backend: &mut Value) {
    backend["profile"] = json!({
        "schema":"storage.object/v1",
        "spec":{
            "provider":backend["provider"],"endpoint":backend["endpoint"],"region":backend["region"],
            "bucket":backend["bucket"],"prefix":backend["prefix"],"prefixes":backend["prefixes"],
            "credentialRef":backend["credentialRef"]
        },
        "observed":{
            "capabilities":{
                "objectStorage":true,"read":null,"write":null,"verificationStatus":"not_probed",
                "multipartUpload":true,"presignedUrl":true,
                "signingProtocol":backend["signingProtocol"],"addressingStyle":backend["addressingStyle"]
            },
            "performance":{"status":"not_measured","latencyMs":Value::Null,"readThroughputMbps":Value::Null,"writeThroughputMbps":Value::Null}
        },
        "override":Value::Null,
        "summary":{
            "resourceClass":"storage","resourceType":"object_storage","provider":backend["provider"],
            "region":backend["region"],"available":null,"performanceStatus":"not_measured",
            "verificationStatus":"not_probed","lastObservedAt":null,"configurationCheckedAt":backend["lastCheckedAt"]
        }
    });
}

async fn list_storage_backends(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, ApiError> {
    let mut backends = state.repository.list("storage_backend").await?;
    for backend in &mut backends {
        sync_storage_resource_profile(backend);
    }
    let (runtime, active) = active_object_storage(&state).await?;
    Ok(Json(json!({
        "backends":backends,
        "activeBackend":active,
        "runtime":{"provider":runtime.provider,"endpoint":runtime.endpoint,"bucket":runtime.bucket,
            "prefix":runtime.prefix,"prefixes":runtime.prefixes,"region":runtime.region,
            "addressingStyle":runtime.addressing_style,"signingProtocol":runtime.signing_protocol,
            "credentialsAvailable":runtime.configured,
            "configurationSource":if active.is_some(){"configuration_center"}else{"environment_fallback"}}
    })))
}

async fn delete_storage_backend(
    State(state): State<Arc<AppState>>,
    Path(backend_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let backend = state
        .repository
        .find_in_center(&backend_id, "storage_backend", "settings")
        .await?
        .ok_or_else(|| ApiError::not_found("Storage resource does not exist"))?;
    let datasets = state
        .repository
        .list_center("item", "data")
        .await?
        .iter()
        .filter(|item| item["storageBackendId"].as_str() == Some(backend_id.as_str()))
        .count();
    let runs = state
        .repository
        .list("run")
        .await?
        .iter()
        .filter(|run| run["storageBackendId"].as_str() == Some(backend_id.as_str()))
        .count();
    if state
        .repository
        .report_backend_referenced(&backend_id)
        .await?
    {
        return Err(ApiError::conflict(
            "Backend saves or is configured to store the dataset report",
        ));
    }
    let assets = state
        .repository
        .assets()
        .await?
        .iter()
        .filter(|s| s["metadata"]["source"]["storageBackendId"] == backend_id)
        .count();
    if datasets + runs > 0 {
        return Err(ApiError::conflict(format!(
            "This backend is referenced by {datasets} dataset versions and {runs} runs"
        )));
    }
    if assets > 0 {
        return Err(ApiError::conflict(
            "Storage backend is referenced by assets",
        ));
    }
    let was_default = backend["isDefault"].as_bool() == Some(true);
    let deleted = state
        .repository
        .delete_in_center(&backend_id, "storage_backend", "settings")
        .await?;
    if !deleted {
        return Err(ApiError::not_found("Storage resource does not exist"));
    }
    let name = backend["name"].as_str().unwrap_or("Storage resources");
    let _ = add_activity(
        &state,
        "settings",
        &format!("Storage resource {name} deleted"),
        "neutral",
    )
    .await;
    Ok(Json(json!({
        "deleted":true,"backendId":backend_id,"name":name,
        "wasDefault":was_default,
        "activeStorageSource":if was_default {"environment_fallback"} else {"unchanged"}
    })))
}

async fn create_storage_backend(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    for key in [
        "accessKey",
        "accessKeyId",
        "secretAccessKey",
        "secretKey",
        "sessionToken",
    ] {
        if body.get(key).is_some_and(|value| !value.is_null()) {
            return Err(ApiError::bad_request(
                "Configure Center forbids receiving specified keys, use run-time keys using CDR",
            ));
        }
    }
    let value = |key: &str| body[key].as_str().unwrap_or_default().trim();
    let name = value("name");
    let provider = value("provider");
    let endpoint = value("endpoint");
    let bucket = value("bucket");
    if name.is_empty() || provider.is_empty() || endpoint.is_empty() || bucket.is_empty() {
        return Err(ApiError::bad_request(
            "Name, storage type, Endpoint and Bucket cannot be empty",
        ));
    }
    let provider_spec = domain::storage_providers()
        .into_iter()
        .find(|entry| entry["id"] == provider)
        .ok_or_else(|| ApiError::bad_request("Do not support the object storage type"))?;
    let parsed = Url::parse(endpoint)
        .map_err(|_| ApiError::bad_request("Endpoint must be a valid HTTP(S) URL"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ApiError::bad_request(
            "Endpoint only supports HTTP(S) protocols",
        ));
    }
    let credential_ref = value("credentialRef");
    if !credential_ref.is_empty()
        && !["env://", "secret://", "vault://", "iam://"]
            .iter()
            .any(|prefix| credential_ref.starts_with(prefix))
    {
        return Err(ApiError::bad_request(
            "credentialRef must use an env://, secret://, vault://, or iam:// reference",
        ));
    }
    let prefix = value("prefix").trim_matches('/');
    if prefix.contains("..") || prefix.contains("://") || prefix.contains('\\') {
        return Err(ApiError::bad_request(
            "Root path prefix cannot contain... protocol or inverse slash",
        ));
    }
    let mut prefixes = if body.get("prefixes").is_some() {
        default_prefixes()
    } else {
        json!({"datasets":"","assets":"assets","scenarios":"scenarios","simulation":"runs/simulation","training":"runs/training","evaluation":"runs/evaluation","previews":"previews"})
    };
    for key in [
        "datasets",
        "assets",
        "scenarios",
        "simulation",
        "training",
        "evaluation",
        "previews",
    ] {
        if let Some(raw) = body
            .pointer(&format!("/prefixes/{key}"))
            .and_then(Value::as_str)
        {
            let clean = raw.trim().trim_matches('/');
            if clean.contains("..") || clean.contains("://") || clean.contains('\\') {
                return Err(ApiError::bad_request(format!(
                    "{key} prefix format is invalid"
                )));
            }
            prefixes[key] = json!(clean);
        }
    }
    let region = if value("region").is_empty() {
        provider_spec["defaultRegion"]
            .as_str()
            .unwrap_or("us-east-1")
    } else {
        value("region")
    };
    let addressing_style = provider_spec["addressingStyle"].as_str().unwrap_or("path");
    let signing_protocol = provider_spec["signingProtocol"]
        .as_str()
        .unwrap_or("aws-sigv4");
    let external_key = format!(
        "storage-backend:{provider}:{}:{bucket}:{prefix}",
        endpoint.trim_end_matches('/')
    );
    if state.repository.external_exists(&external_key).await? {
        return Err(ApiError::conflict(
            "The same storage backend has been configured",
        ));
    }
    let current = state.repository.list("storage_backend").await?;
    let make_default = body["setDefault"].as_bool().unwrap_or(false) || current.is_empty();
    let id = format!("storage-backend-{}", short_id());
    let now = Utc::now().to_rfc3339();
    let mut backend = json!({
        "id":id,"name":name,"provider":provider,"endpoint":endpoint.trim_end_matches('/'),
        "bucket":bucket,"prefix":prefix,"prefixes":prefixes,"region":region,
        "endpointPreset":value("endpointPreset"),"addressingStyle":addressing_style,"signingProtocol":signing_protocol,
        "credentialRef":credential_ref,"isDefault":make_default,"status":"unchecked",
        "createdAt":now,"updatedAt":now,
        "security":{"secretStoredInSql":false,"credentialMode":"reference_only"}
    });
    sync_storage_resource_profile(&mut backend);
    if make_default {
        state
            .repository
            .activate_storage(&backend, Some(&external_key))
            .await?;
    } else {
        state
            .repository
            .insert(
                "storage_backend",
                "settings",
                &id,
                Some(&external_key),
                &backend,
            )
            .await?;
    }
    add_activity(
        &state,
        "settings",
        &format!("Storage backend {name} has joined the configuration center"),
        "neutral",
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!({"backend":backend}))))
}

async fn storage_backend_action(
    State(state): State<Arc<AppState>>,
    Path((backend_id, action)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let mut backend = state
        .repository
        .find_in_center(&backend_id, "storage_backend", "settings")
        .await?
        .ok_or_else(|| ApiError::not_found("Storage backend configuration does not exist"))?;
    let now = Utc::now().to_rfc3339();
    match action.as_str() {
        "check" => {
            let credentials_available = state.object_storage.with_backend(&backend).configured;
            backend["status"] = json!(if credentials_available {
                "ready"
            } else {
                "ready_with_warning"
            });
            backend["lastCheckedAt"] = json!(now);
            backend["updatedAt"] = json!(now);
            sync_storage_resource_profile(&mut backend);
            state.repository.update(&backend_id, &backend).await?;
            Ok(Json(json!({
                "backend":backend,
                "report":{"status":backend["status"],"checkMode":"configuration",
                    "credentialsAvailable":credentials_available,
                    "message":if credentials_available {
                        "Endpoint, Bucket, path and running time voucher configuration check passes."
                    } else {
                        "Endpoint, Bucket and Path Format check passed; the object storage file has not been parsed at the time of running."
                    }}
            })))
        }
        "activate" => {
            state.repository.activate_storage(&backend, None).await?;
            backend["isDefault"] = json!(true);
            backend["updatedAt"] = json!(now);
            sync_storage_resource_profile(&mut backend);
            add_activity(
                &state,
                "settings",
                &format!(
                    "{} has been set as default storage for datasets",
                    backend["name"].as_str().unwrap_or("Store Backend")
                ),
                "neutral",
            )
            .await?;
            Ok(Json(json!({"backend":backend,"active":true})))
        }
        _ => Err(ApiError::not_found("Unknown storage backend operation")),
    }
}

fn current_metadata_database(state: &AppState) -> Value {
    json!({
        "id":"runtime-metadata-database","name":if state.database_kind == "sqlite" {"SQLite Default Metadata"} else {"PostgreSQL metadata"},
        "provider":state.database_kind,"location":state.database_location,"source":state.database_source,
        "status":"active","isActive":true
    })
}

async fn list_metadata_databases(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({
        "active":current_metadata_database(&state),
        "configured":configured_metadata_database(&state)?,
        "default":{"provider":"sqlite","sqlitePath":"var/data/openphysicalai.db","source":"built_in_default"}
    })))
}

fn configured_metadata_database(state: &AppState) -> Result<Vec<Value>, ApiError> {
    let Some(runtime) = read_runtime_config()? else {
        return Ok(vec![]);
    };
    Ok(runtime
        .get("metadataDatabase")
        .map(|database| metadata_database_view(state, database, &runtime["updatedAt"]))
        .into_iter()
        .collect())
}

fn metadata_database_view(state: &AppState, database: &Value, updated_at: &Value) -> Value {
    let mut view = json!({
        "id":"startup-metadata-database","name":database["name"].as_str().unwrap_or("Start Database"),
        "provider":database["provider"],"updatedAt":updated_at
    });
    let location = if database["provider"] == "sqlite" {
        view["sqlitePath"] = database["sqlitePath"].clone();
        database["sqlitePath"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    } else {
        for key in [
            "host",
            "port",
            "database",
            "user",
            "sslMode",
            "credentialRef",
        ] {
            view[key] = database[key].clone();
        }
        format!(
            "{}:{}/{}",
            database["host"].as_str().unwrap_or_default(),
            database["port"].as_u64().unwrap_or(5432),
            database["database"].as_str().unwrap_or_default()
        )
    };
    view["status"] = json!(if state.database_source == "environment" {
        "environment_override"
    } else if state.database_source == "configuration_file"
        && state.database_location == location
        && state.database_kind == view["provider"].as_str().unwrap_or_default()
        && state.startup_database_configuration.as_ref() == Some(database)
    {
        "active"
    } else {
        "restart_required"
    });
    view
}

async fn create_metadata_database(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    for key in ["password", "databaseUrl", "connectionString"] {
        if body.get(key).is_some_and(|value| !value.is_null()) {
            return Err(ApiError::bad_request(
                "Prohibits the saving of database passwords or complete links, using credentialref",
            ));
        }
    }
    let value = |key: &str| body[key].as_str().unwrap_or_default().trim();
    let provider = value("provider");
    let name = value("name");
    if name.is_empty() || !matches!(provider, "sqlite" | "postgresql") {
        return Err(ApiError::bad_request(
            "Name cannot be empty, database type only supports SQLite or PostgreSQL",
        ));
    }
    let database = if provider == "sqlite" {
        let path = value("sqlitePath");
        if path.is_empty()
            || path.starts_with('/')
            || path.split('/').any(|part| part == "..")
            || !path.ends_with(".db")
        {
            return Err(ApiError::bad_request(
                "The SQLite path must be a secure relative path ending with .db and cannot contain...",
            ));
        }
        json!({"name":name,"provider":"sqlite","sqlitePath":path})
    } else {
        let host = value("host");
        let database = value("database");
        let user = value("user");
        let credential_ref = value("credentialRef");
        let port = body["port"]
            .as_u64()
            .or_else(|| value("port").parse().ok())
            .unwrap_or(5432);
        if host.is_empty() || database.is_empty() || user.is_empty() || !(1..=65535).contains(&port)
        {
            return Err(ApiError::bad_request(
                "Host, database name, username and valid port for PostgreSQL cannot be empty",
            ));
        }
        if !credential_ref.starts_with("env://") {
            return Err(ApiError::bad_request(
                "PostgreSQL credentials require an env:// reference such as env://METADATA_DB",
            ));
        }
        let ssl_mode = if value("sslMode").is_empty() {
            "prefer"
        } else {
            value("sslMode")
        };
        json!({"name":name,"provider":"postgresql","host":host,"port":port,"database":database,"user":user,"sslMode":ssl_mode,"credentialRef":credential_ref})
    };
    let mut runtime = read_runtime_config()?.unwrap_or_else(|| json!({}));
    runtime["metadataDatabase"] = database;
    runtime["updatedAt"] = json!(Utc::now().to_rfc3339());
    write_runtime_config(&runtime)?;
    let backend =
        metadata_database_view(&state, &runtime["metadataDatabase"], &runtime["updatedAt"]);
    let restart_required = backend["status"] == "restart_required";
    let message = if backend["status"] == "environment_override" {
        "Starts the configuration saved. DATABASE_URL has priority over the file configuration."
    } else if restart_required {
        "Start configuration saved, effective after restarting."
    } else {
        "Start configuration saved and the current connection is effective."
    };
    Ok((
        StatusCode::CREATED,
        Json(json!({"backend":backend,"restartRequired":restart_required,"message":message})),
    ))
}

fn write_runtime_config(config: &Value) -> anyhow::Result<()> {
    use std::io::Write;
    let path = runtime_config_path();
    if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let filename = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let result = (|| -> anyhow::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&filename)?;
        file.write_all(&serde_json::to_vec_pretty(config)?)?;
        file.sync_all()?;
        std::fs::rename(&filename, &path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&filename);
    }
    result
}

async fn list_runs(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({"runs":state.repository.list("run").await?})))
}

async fn list_policies(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"policies":state.repository.list("policy").await?}),
    ))
}

async fn run_output_dataset(state: &AppState, run: &Value) -> Result<Value, ApiError> {
    let published = &run["publication"]["datasetRef"];
    let configured = &run["config"]["outputDatasetId"];
    let explicit = !published.is_null() || !configured.is_null();
    let reference = if explicit {
        // An explicit historical binding is authoritative: never replace a
        // missing/deleted version with a newer version or a provenance guess.
        if (!published.is_null() && !published.is_string())
            || (!configured.is_null() && !configured.is_string())
            || (!published.is_null() && !configured.is_null() && published != configured)
        {
            return Ok(Value::Null);
        }
        published
            .as_str()
            .or(configured.as_str())
            .unwrap()
            .to_owned()
    } else {
        if run["type"] != "simulation"
            || run["status"] != "completed"
            || run["execution"]["resultValidation"]["passed"] != true
            || run["id"].as_str().is_none()
        {
            return Ok(Value::Null);
        }
        // Provenance is a related record in Dataset v2, not a dataset card
        // field. Only an unambiguous verified legacy simulation may fall back.
        let relations = state.repository.dataset_lineage_relations().await?;
        let matches: Vec<_> = relations
            .iter()
            .filter(|item| {
                item["provenance"]["simulationRunId"] == run["id"]
                    && item["provenance"]["verified"] == true
            })
            .collect();
        if matches.len() != 1 {
            return Ok(Value::Null);
        }
        let Some(reference) = matches[0]["datasetRef"].as_str() else {
            return Ok(Value::Null);
        };
        reference.to_owned()
    };
    let Ok((id, version)) = dataset_model::split_reference(&reference) else {
        return Ok(Value::Null);
    };
    if (version
        .as_ref()
        .is_some_and(|version| dataset_model::reference_parts(id, version) != reference)
        || (version.is_none() && Uuid::try_parse(id).is_err()))
        || ["sourceDatasetId", "datasetId"]
            .iter()
            .any(|&key| run["config"][key].as_str() == Some(reference.as_str()))
        || (run["config"]["sourceSnapshot"].is_object()
            && dataset_model::reference(&run["config"]["sourceSnapshot"]) == reference)
    {
        return Ok(Value::Null);
    }
    let Some(dataset) = state
        .repository
        .find_in_center(&reference, "item", "data")
        .await?
    else {
        return Ok(Value::Null);
    };
    let provenance = state.repository.dataset_provenance(&dataset).await?;
    if ["runId", "pipelineRunId", "simulationRunId"]
        .iter()
        .any(|&key| {
            provenance[key]
                .as_str()
                .is_some_and(|owner| Some(owner) != run["id"].as_str())
        })
    {
        return Ok(Value::Null);
    }
    Ok(dataset)
}

async fn get_run(
    State(state): State<Arc<AppState>>,
    Path(run_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let run = state
        .repository
        .find(&run_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Run Task does not exist"))?;
    if !run_id.starts_with("run-") {
        return Err(ApiError::not_found("Run Task does not exist"));
    }
    let config = &run["config"];
    let center = run["type"].as_str().unwrap_or_default();
    let definition = if config["definitionRef"].is_object() {
        let fixed = resolve_run_module(
            &state,
            "item",
            center,
            &config["definitionId"],
            &config["definitionRef"],
        )?;
        entity_model::projected("item", center, fixed)
    } else {
        // The original definition revision is unknown for pre-migration runs.
        config["definitionSnapshot"].clone()
    };
    let runtime = if config["runtimeRef"].is_object() {
        resolve_run_module(
            &state,
            "simulation_runtime",
            "simulation",
            runtime_id(config),
            &config["runtimeRef"],
        )?
    } else {
        config["simulationRuntimeSnapshot"].clone()
    };
    let policy = state
        .repository
        .list("policy")
        .await?
        .into_iter()
        .find(|policy| policy["trainingRunId"].as_str() == Some(run_id.as_str()))
        .unwrap_or(Value::Null);
    let output_dataset = run_output_dataset(&state, &run).await?;
    Ok(Json(json!({
        "run":run,"definition":definition,"simulationRuntime":runtime,"policy":policy,"outputDataset":output_dataset
    })))
}

async fn update_run_relations(
    state: &AppState,
    run: &Value,
    status: &str,
    replacement_run_id: Option<&str>,
) -> Result<(), ApiError> {
    let Some(center_id) = run["type"].as_str() else {
        return Ok(());
    };
    for mut policy in state.repository.list("policy").await? {
        if policy["trainingRunId"].as_str() != run["id"].as_str() {
            continue;
        }
        policy["status"] = json!(match status {
            "running" => "Training",
            "cancelled" => zh_cn::STATUS_CANCELLED,
            "failed" => "Training failure",
            _ => zh_cn::STATUS_AWAITING_TRAINING,
        });
        if let Some(replacement_run_id) = replacement_run_id {
            policy["trainingRunId"] = json!(replacement_run_id);
        }
        policy["updatedAt"] = json!(Utc::now().to_rfc3339());
        if let Some(policy_id) = policy["id"].as_str() {
            state.repository.update(policy_id, &policy).await?;
        }
    }
    if center_id == "data" {
        if let Some(pipeline_id) = run.pointer("/config/pipelineId").and_then(Value::as_str) {
            if let Some(mut pipeline) = state.repository.find(pipeline_id).await? {
                pipeline["status"] = json!(status);
                if let Some(replacement_run_id) = replacement_run_id {
                    pipeline["runId"] = json!(replacement_run_id);
                }
                pipeline["updatedAt"] = json!(Utc::now().to_rfc3339());
                state.repository.update(pipeline_id, &pipeline).await?;
            }
        }
    }
    for mut dataset in state.repository.list_center("item", "data").await? {
        let simulation_output = dataset
            .pointer("/provenance/simulationRunId")
            .and_then(Value::as_str)
            == run["id"].as_str();
        let pipeline_output = dataset
            .pointer("/provenance/pipelineRunId")
            .and_then(Value::as_str)
            == run["id"].as_str();
        if !simulation_output && !pipeline_output {
            continue;
        }
        dataset["status"] = json!(if pipeline_output {
            match status {
                "running" => zh_cn::STATUS_PROCESSING,
                "cancelled" => "Processed Cancelled",
                "failed" => "Process failed",
                _ => "Pending processing",
            }
        } else {
            match status {
                "running" => "Generating",
                "cancelled" => zh_cn::STATUS_CAPTURE_CANCELLED,
                "failed" => "Failed to generate",
                _ => "Waiting for generation",
            }
        });
        if let Some(replacement_run_id) = replacement_run_id {
            if pipeline_output {
                dataset["provenance"]["pipelineRunId"] = json!(replacement_run_id);
            } else {
                dataset["provenance"]["simulationRunId"] = json!(replacement_run_id);
            }
        }
        dataset["updatedAt"] = json!(Utc::now().to_rfc3339());
        if let Some(dataset_id) = dataset["id"].as_str() {
            state.repository.update(dataset_id, &dataset).await?;
        }
    }
    Ok(())
}

async fn run_action(
    State(state): State<Arc<AppState>>,
    Path((run_id, action)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    if action != "sync" {
        if let Some(run) = state.repository.find(&run_id).await? {
            if run["config"]["workflowRunId"].is_string() {
                return Err(ApiError::conflict(
                    "This node is managed by the parent workflow, and please submit, cancel or rerun in the task and workstream, and cannot be bypassed by relying on separate operations",
                ));
            }
        }
    }
    if ["start", "sync", "cancel"].contains(&action.as_str()) {
        let existing = state
            .repository
            .find(&run_id)
            .await?
            .ok_or_else(|| ApiError::not_found("Run Task does not exist"))?;
        if existing["config"]["executor"].is_object() {
            if action == "start" {
                verify_run_module_refs(&state, &existing)?;
                dataset_references::validate_inputs(&state, &existing["config"]).await?;
            }
            return run_controller::action(&state, &run_id, &action)
                .await
                .map(|run| Json(json!({"run":run,"action":action})));
        }
    }
    let mut run = state
        .repository
        .find(&run_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Run Task does not exist"))?;
    if !run_id.starts_with("run-") {
        return Err(ApiError::not_found("Run Task does not exist"));
    }
    let current_status = run["status"].as_str().unwrap_or_default();
    if action == "preflight" {
        if run["type"] != "data" || !run["config"]["template"].is_string() {
            return Err(ApiError::bad_request(
                "There is no data conversion template for this operation. Check the conditions of implementation from the corresponding operations centre",
            ));
        }
        let source = state
            .repository
            .find_in_center(
                run["config"]["sourceDatasetId"]
                    .as_str()
                    .unwrap_or_default(),
                "item",
                "data",
            )
            .await?
            .ok_or_else(|| ApiError::not_found("Source version does not exist"))?;
        let mut request = run["config"].clone();
        request["resourceId"] = run["resourceId"].clone();
        request["probeResource"] = json!(true);
        let preflight = pipeline_preflight::check(&state, &source, &request).await?;
        // Return fresh diagnostics without altering the frozen plan or terminal outcome.
        run["execution"]["preflight"] = preflight.clone();
        return Ok(Json(
            json!({"run":run,"action":action,"preflight":preflight,"persisted":false}),
        ));
    }
    match action.as_str() {
        "start" => {
            if current_status != "queued" {
                return Err(ApiError::conflict("Only queuing jobs can start running."));
            }
            Err(ApiError::conflict(
                "The task manager has not yet been connected; the task remains to be performed, has not been submitted to the cluster and has not produced the product",
            ))
        }
        "cancel" => {
            if !matches!(current_status, "queued" | "running") {
                return Err(ApiError::conflict(
                    "Only queuing or running tasks can be cancelled",
                ));
            }
            run["status"] = json!("cancelled");
            run["finishedAt"] = json!(Utc::now().to_rfc3339());
            run["statusMessage"] = json!(
                "Canceled by user and metadata records maintained for audit; does not represent product generated"
            );
            state.repository.update(&run_id, &run).await?;
            update_run_relations(&state, &run, "cancelled", None).await?;
            add_activity(
                &state,
                run["type"].as_str().unwrap_or("run"),
                &format!("{} Canceled", run["name"].as_str().unwrap_or("Task")),
                "warning",
            )
            .await?;
            Ok(Json(json!({"run":run,"action":"cancel"})))
        }
        "retry" => {
            if !matches!(current_status, "failed" | "cancelled") {
                return Err(ApiError::conflict(
                    "Only failed or cancelled missions can be retried",
                ));
            }
            let mut body = json!({
                "type":run["type"],"name":run["name"],"resourceId":run["resourceId"],
                "resourceRequirements":run.pointer("/resourceBinding/requirements").cloned().unwrap_or_else(||json!({})),
                "config":run["config"]
            });
            let preparation_retry = run["config"]["executor"]["task"] == dataset_preparation::TASK;
            if preparation_retry {
                // Client request IDs identify an original create request, never a new attempt.
                if let Some(config) = body["config"].as_object_mut() {
                    config.remove("preparationRequestId");
                    config.remove("preparationClientFingerprint");
                    config.remove("outputDatasetId");
                }
            }
            if let Some(id) = body["config"]["outputDatasetId"].as_str() {
                if state
                    .repository
                    .find_in_center(id, "item", "data")
                    .await?
                    .is_none()
                {
                    return Err(ApiError::conflict(
                        "Output data set records deleted, please return to Pipeline to create a new output version",
                    ));
                }
            }
            let mut retry = prepare_run_attempt(&state, &body, Some(&run)).await?;
            if preparation_retry {
                dataset_preparation::verify_retry(&run, &retry)?;
            }
            retry["retryOf"] = json!(run_id);
            retry["attempt"] = json!(run["attempt"].as_u64().unwrap_or(1) + 1);
            let retry_id = retry["id"].as_str().unwrap_or_default().to_string();
            persist_run_record(&state, retry.clone()).await?;
            update_run_relations(&state, &run, "queued", Some(&retry_id)).await?;
            Ok(Json(
                json!({"run":retry,"previousRun":run,"action":"retry"}),
            ))
        }
        _ => Err(ApiError::not_found("Unknown running operation")),
    }
}

fn runtime_id(config: &Value) -> &Value {
    config
        .get("simulationRuntimeId")
        .filter(|id| id.is_string())
        .unwrap_or(&config["runtimeId"])
}

fn resolve_run_module(
    state: &AppState,
    kind: &str,
    center: &str,
    id: &Value,
    reference: &Value,
) -> Result<Value, ApiError> {
    let files = state
        .repository
        .module_files
        .as_ref()
        .context("Module files unavailable")?;
    let scope = module_files::scope(kind, center).context("Invalid module scope")?;
    Ok(files.resolve(scope, id.as_str().context("Missing module ID")?, reference)?)
}

fn verify_run_module_refs(state: &AppState, run: &Value) -> Result<(), ApiError> {
    let config = &run["config"];
    for (kind, center, id, reference) in [
        (
            "item",
            run["type"].as_str().unwrap_or_default(),
            &config["definitionId"],
            &config["definitionRef"],
        ),
        (
            "simulation_runtime",
            "simulation",
            runtime_id(config),
            &config["runtimeRef"],
        ),
        (
            "simulator",
            "simulation",
            &config["simulatorId"],
            &config["simulatorRef"],
        ),
    ] {
        if reference.is_object() {
            resolve_run_module(state, kind, center, id, reference)?;
        }
    }
    Ok(())
}

async fn prepare_run_record(state: &AppState, body: &Value) -> Result<Value, ApiError> {
    prepare_run_attempt(state, body, None).await
}

async fn prepare_run_attempt(
    state: &AppState,
    body: &Value,
    previous: Option<&Value>,
) -> Result<Value, ApiError> {
    dataset_references::validate_inputs(state, &body["config"]).await?;
    let run_type = body["type"].as_str().unwrap_or("simulation");
    if !["simulation", "training", "evaluation", "data"].contains(&run_type) {
        return Err(ApiError::bad_request("Unsupported Runtypes"));
    }
    let id = format!("run-{}", short_id());
    let requested_resource_id = body["resourceId"]
        .as_str()
        .filter(|value| !value.trim().is_empty());
    let selected_resource = if let Some(resource_id) = requested_resource_id {
        Some(
            state
                .repository
                .find_in_center(resource_id, "item", "resource")
                .await?
                .ok_or_else(|| {
                    ApiError::bad_request("The specified running resource does not exist")
                })?,
        )
    } else {
        None
    };
    let resource_requirements = body
        .get("resourceRequirements")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let Some(resource) = selected_resource.as_ref() {
        let enforces_requirements = resource_requirements
            .as_object()
            .is_some_and(|requirements| !requirements.is_empty());
        if enforces_requirements && resource["status"] != zh_cn::STATUS_HEALTHY {
            return Err(ApiError::bad_request(
                "Designated resources are currently unhealthy, re-detect or select other resources",
            ));
        }
        if let Some(required_type) = resource_requirements["resourceType"]
            .as_str()
            .filter(|value| *value != "any")
        {
            if resource["resourceType"].as_str() != Some(required_type) {
                return Err(ApiError::conflict(format!(
                    "Resource type mismatch: mission needs {required_type}"
                )));
            }
        }
        let required_gpu = resource_requirements
            .pointer("/gpu/count/gte")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let available_gpu = resource
            .pointer("/capacity/gpuCount")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        if required_gpu > available_gpu {
            return Err(ApiError::conflict(format!(
                "Insufficient number of resource GPUs: current {available_gpu}, tasks need {required_gpu}"
            )));
        }
        let required_disk = resource_requirements
            .pointer("/workspaceStorage/allocatableBytes/gte")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let available_disk = resource
            .pointer("/profile/summary/workspaceStorage/allocatableBytes")
            .or_else(|| resource.pointer("/capacity/workspaceStorage/allocatableBytes"))
            .and_then(Value::as_u64)
            .unwrap_or_default();
        if required_disk > available_disk {
            return Err(ApiError::conflict(format!(
                "Resource programmable work directory space is inadequate: current {:.1} GiB, mission needs {:.1} GiB",
                available_disk as f64 / 1024.0 / 1024.0 / 1024.0,
                required_disk as f64 / 1024.0 / 1024.0 / 1024.0
            )));
        }
    }
    let resource_name = selected_resource
        .as_ref()
        .and_then(|resource| resource["name"].as_str())
        .or_else(|| body["resource"].as_str())
        .unwrap_or("Waiting for resource centre matching");
    let resource_binding = selected_resource.as_ref().map(|resource| json!({
        "resourceId":resource["id"],"resourceName":resource["name"],"resourceType":resource["resourceType"],
        "connectionType":resource.pointer("/connection/type"),"bindingStatus":"selected",
        "requirements":resource_requirements,"summarySnapshot":resource.pointer("/profile/summary"),
        "validatedAt":resource["lastCheckedAt"]
    }));
    let (storage, active_backend) = active_object_storage(&state).await?;
    let purpose = if run_type == "data" {
        "datasets"
    } else {
        run_type
    };
    let run = json!({"id":id,"type":run_type,"name":body["name"].as_str().unwrap_or("Unnamed Tasks"),"status":"queued","progress":0,"resource":resource_name,"resourceId":requested_resource_id,"resourceBinding":resource_binding,"outputUri":storage.uri_for(purpose,&id),"storageBackendId":active_backend.as_ref().and_then(|backend|backend["id"].as_str()),"createdAt":Utc::now().to_rfc3339(),"config":body.get("config").cloned().unwrap_or_else(||json!({}))});
    let mut run = run;
    let config = run["config"]
        .as_object_mut()
        .ok_or_else(|| ApiError::bad_request("Run configuration must be for JSON objects"))?;
    for field in [
        "definitionRef",
        "runtimeRef",
        "simulatorRef",
        "definitionSnapshot",
        "simulationRuntimeSnapshot",
    ] {
        config.remove(field);
        if let Some(value) = previous.and_then(|old| old["config"].get(field)) {
            config.insert(field.into(), value.clone());
        }
    }
    verify_run_module_refs(state, &run)?;

    for key in ["sourceDatasetId", "datasetId"] {
        if let Some(id) = run["config"][key].as_str() {
            let dataset = state
                .repository
                .find_in_center(id, "item", "data")
                .await?
                .ok_or_else(|| ApiError::conflict("The input data set does not exist"))?;
            run["config"][key] = json!(dataset_model::reference(&dataset));
        }
    }
    run["execution"] = json!({"mode":"plan","submitted":false,"blocker":"executor_not_configured"});
    run["statusMessage"] = json!(
        "Plans are registered, implementers are not connected and computing resources are not submitted"
    );
    if let Some(config) = run["config"].get("executor") {
        executor::validate_config(config).map_err(|e| ApiError::bad_request(e.to_string()))?;
        if config["task"] == "simulation-smoke" || indoor::is_capture_task(&config["task"]) {
            simulation::freeze_runtime(state, &mut run, requested_resource_id, previous.is_some())
                .await?;
            if run["config"]["executor"]["task"] == "indoor-driving-capture" {
                indoor::freeze(state, &mut run).await?;
            } else if run["config"]["executor"]["task"] == "isaac-humanoid-capture" {
                humanoid::freeze(state, &mut run).await?;
            }
        } else {
            let dataset_id = run["config"]["sourceDatasetId"]
                .as_str()
                .ok_or_else(|| ApiError::bad_request("Please select a dataset version"))?;
            let dataset = state
                .repository
                .find_in_center(dataset_id, "item", "data")
                .await?
                .ok_or_else(|| ApiError::not_found("Dataset does not exist"))?;
            if dataset["lifecycle"] == "archived" {
                return Err(ApiError::conflict(
                    "Ungenerated datasets cannot be used to perform validation",
                ));
            }
            run["config"]["sourceSnapshot"] = dataset;
        }
        let resource = selected_resource.as_ref().ok_or_else(|| {
            ApiError::bad_request("Real execution must specify K8s or SSH resources")
        })?;
        if run["config"]["executor"]["task"] == dataset_preparation::TASK {
            if !matches!(
                resource["resourceType"].as_str(),
                Some("ssh_machine" | "kubernetes_cluster")
            ) || run["type"] != "data"
            {
                return Err(ApiError::bad_request(
                    "Training set preparation tasks must bind SSH developers or K8s clusters and use data type",
                ));
            }
            dataset_preparation::freeze(state, &mut run).await?;
        }
        run["execution"] =
            executor::plan(&run, resource, &execution_runtime::current(state).await?)
                .map_err(|e| ApiError::bad_request(e.to_string()))?;
        if run["config"]["executor"]["task"] == "dataset-access-check" {
            storage_access::bind_execution(state, &mut run).await?;
        }
        if resource["resourceType"] == "kubernetes_cluster" {
            run["execution"]["gatewaySnapshot"] = resolve_gateway(
                state,
                resource["connection"]["sshGatewayResourceId"]
                    .as_str()
                    .unwrap_or_default(),
            )
            .await?
            .unwrap_or(Value::Null);
        }
        run["execution"]["mode"] = json!("ready");
        // Built-in execution checks produce a small report, not a dataset artifact.
        if !indoor::is_capture_task(&run["config"]["executor"]["task"])
            && run["config"]["executor"]["task"] != dataset_preparation::TASK
        {
            run["outputUri"] = Value::Null;
            run["storageBackendId"] = Value::Null;
        }
        run["statusMessage"] = if indoor::is_capture_task(&run["config"]["executor"]["task"]) {
            json!(
                "Simulation collection is ready; after submission, the product is executed and uploaded in the selected resource, and the data set can be previewed and released after completion"
            )
        } else if run["config"]["executor"]["task"] == dataset_preparation::TASK {
            json!(
                "Training set prepared to freeze source objects and formulations; confirm that after submission perform quality check, cleansing, splitting, LeRobot export and official Loader validation, which can be displayed after completion"
            )
        } else {
            json!(
                "Inline tasks are ready, and when submitted by clicking, executed in the selected resource; the operating environment validation does not mean that the data set is read"
            )
        };
    }
    if run["config"]["runtimeRef"].is_object() {
        // The worker spec retains only execution inputs. Resolve the full runtime by its fixed file.
        run["config"]
            .as_object_mut()
            .unwrap()
            .remove("simulationRuntimeSnapshot");
    }
    Ok(run)
}

async fn create_run_record(state: &AppState, body: &Value) -> Result<Value, ApiError> {
    if let Some(id) = body["config"]["outputDatasetId"].as_str() {
        if state
            .repository
            .find_in_center(id, "item", "data")
            .await?
            .is_none()
        {
            return Err(ApiError::conflict(
                "Output data set records deleted, please return to Pipeline to create a new output version",
            ));
        }
    }
    let run = prepare_run_record(state, body).await?;
    persist_run_record(state, run).await
}

async fn persist_run_record(state: &AppState, run: Value) -> Result<Value, ApiError> {
    let id = run["id"].as_str().unwrap_or_default();
    let run_type = run["type"].as_str().unwrap_or_default();
    state
        .repository
        .insert("run", run_type, id, None, &run)
        .await?;
    add_activity(
        &state,
        run_type,
        &format!(
            "{} registered as pending implementation plan",
            run["name"].as_str().unwrap_or_default()
        ),
        "neutral",
    )
    .await?;
    Ok(run)
}

async fn create_run(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let run = create_run_record(&state, &body).await?;
    Ok((StatusCode::CREATED, Json(json!({"run":run}))))
}

async fn list_data_pipelines(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({
        "templates": domain::data_pipeline_templates(),
        "pipelines": state.repository.list("data_pipeline").await?
    })))
}

async fn preview_data_pipeline(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let source_dataset_id = body["sourceDatasetId"].as_str().unwrap_or_default().trim();
    let template_id = body["template"].as_str().unwrap_or_default().trim();
    if source_dataset_id.is_empty() {
        return Err(ApiError::bad_request("Select Source Data Set"));
    }
    let source = state
        .repository
        .find_in_center(source_dataset_id, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Source data set does not exist"))?;
    let template = domain::data_pipeline_template(template_id)
        .ok_or_else(|| ApiError::bad_request("Unsupported Data Processing Templates"))?;
    let model_spec = body.get("modelSpec").cloned().unwrap_or_else(|| json!({}));
    if template_id == "model-inference"
        && model_spec["name"]
            .as_str()
            .is_none_or(|value| value.trim().is_empty())
    {
        return Err(ApiError::bad_request(
            "Visual model reasoning Pipeline must state the model name or model reference",
        ));
    }
    let preview_id = format!("preview-{}", short_id());
    let preflight = pipeline_preflight::check(&state, &source, &body).await?;
    Ok(Json(json!({
        "preview":{
            "id":preview_id,"status":"plan_only","persisted":false,"executionMode":"plan","executed":false,"preflight":preflight,
            "message":"The processing plan has been generated and no source data or operating algorithms have been read.",
            "sourceDatasetId":source_dataset_id,"sourceDatasetName":source["name"],
            "template":template_id,"templateName":template["name"],"steps":template["steps"],"modelSpec":model_spec,
            "declaredInputEpisodes":Value::Null,
            "inputEpisodes":null,"outputEpisodes":null,"metrics":{},"sampleEpisodes":[]
        }
    })))
}

async fn assistant_chat(
    state: State<Arc<AppState>>,
    center: Path<String>,
    Json(mut body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    // The Agent supplies trusted history through its session endpoint.
    if let Some(object) = body.as_object_mut() {
        object.remove("history");
    }
    assistant_chat_with_history(state, center, Json(body)).await
}

async fn assistant_chat_with_history(
    State(state): State<Arc<AppState>>,
    Path(center_id): Path<String>,
    Json(mut body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let references = assistant_sessions::resolve_context(&state, &mut body).await?;
    let center = if center_id == "settings" {
        json!({
            "id":"settings","name":"Settings","assistantName":"Settings Assistant",
            "assistantIntro":"Check the Platform ' s storage backend, path planning and voucher references to generate secure and auditable configuration recommendations."
        })
    } else {
        domain::center(&center_id).ok_or_else(|| ApiError::not_found("Unknown Module Assistant"))?
    };
    let message = body["message"].as_str().unwrap_or_default().trim();
    if message.is_empty() {
        return Err(ApiError::bad_request("Please enter a question or task"));
    }
    let selected = body
        .pointer("/context/selectedItem")
        .and_then(Value::as_str);
    let summaries: HashMap<&str, &str> = HashMap::from([
        (
            "data",
            "It is recommended that the data source and object storage be confirmed and that Episode be sampled to check format, time synchronisation, coordinate system and infra-relationship.",
        ),
        (
            "asset",
            "It is recommended that the dependency maps and coordinate trees be analysed before geometry, collision bodies, joint limits and the compatibility of the emulator are verified.",
        ),
        (
            "scenario",
            "It is recommended that asset versions be locked in order to complete observations, actions, rewards, termination conditions and random configurations.",
        ),
        (
            "simulation",
            "It is recommended that the sensor output and physical stability be verified in small parallels and that the volume environment be expanded.",
        ),
        (
            "training",
            "It is recommended that fixed data, scenes, codes and mirror versions be established, starting with baselines and planning for distributed resources.",
        ),
        (
            "evaluation",
            "It is recommended that layers cover standards, disturbances and failure scenes and that access thresholds be clarified.",
        ),
        (
            "resource",
            "It is recommended to reconcile running time, GPU, data location and permission, and generate resource binding.",
        ),
        (
            "settings",
            "It is recommended to specify the type and capacity of data before checking Endpoint, Bucket, path prefix, life cycle, voucher citation and default route.",
        ),
    ]);
    let assistant_runtime = assistant_runtime::current(&state).await?;
    let assistant_policy = assistant_runtime::effective(&assistant_runtime, &center_id);
    let mut answer = json!({"centerId":center_id,"assistant":center["assistantName"],"title":format!("Analysed: {}",message.chars().take(80).collect::<String>()),"summary":summaries.get(center_id.as_str()).copied().unwrap_or("Please add the context."),"suggestions":["Lock official version and input source","Audit records implemented and maintained through controlled tools","Validate AI extrapolation and release results"],"evidence":[format!("Current module: {}",center["name"].as_str().unwrap_or_default()),selected.map(|value|format!("Selected: {value}")).unwrap_or_else(||"No official version bound yet".into())],"proposedAction":"Generate controlled drafts of tasks","verificationStatus":"ai_inferred","assistantRuntime":assistant_policy,"createdAt":Utc::now().to_rfc3339()});
    answer["executionOperators"] = operators::catalog();
    let (capabilities, warning) = plugins::preview_catalog(&state).await;
    answer["pluginCapabilities"] = json!(capabilities);
    answer["pluginWarning"] = json!(warning);
    answer["references"] = json!(references);
    let requests_catalog = center_id == "data" && assistant_catalog::requested(message);
    if center_id == "data"
        && !requests_catalog
        && assistant_workflows::answer(&state, &body, &mut answer).await?
    {
        return Ok(Json(json!({"answer":answer})));
    }
    if center_id == "resource" {
        if let Some(min_disk_gib) = extract_disk_requirement_gib(message) {
            let task_type = if [zh_cn::SIMULATION, "simulation", "isaac"]
                .iter()
                .any(|keyword| message.to_lowercase().contains(keyword))
            {
                "simulation"
            } else if ["Training", "training", "Reinforcement learning"]
                .iter()
                .any(|keyword| message.to_lowercase().contains(keyword))
            {
                "training"
            } else if ["Evaluation", "evaluation", "benchmark"]
                .iter()
                .any(|keyword| message.to_lowercase().contains(keyword))
            {
                "evaluation"
            } else {
                "data"
            };
            let request = json!({
                "resourceType":if message.contains(zh_cn::DEVELOPER_MACHINE) || message.to_lowercase().contains("ssh") {"ssh_machine"} else {"any"},
                "minWorkspaceDiskGiB":min_disk_gib,"requireHealthy":true
            });
            let mut resource_match = resource_match_result(&state, &request).await?;
            let candidate_count = resource_match["candidates"].as_array().map_or(0, Vec::len);
            resource_match["taskDraft"] = json!({
                "name":message.chars().take(96).collect::<String>(),"type":task_type,
                "status":"draft","executionRequiresConfirmation":true
            });
            answer["summary"] = if candidate_count > 0 {
                json!(format!(
                    "The demand has been converted to an enforceable resource constraint: a health developer, a work catalogue, can be deployed in a space not less than {:.1} GiB. A total of {candidate_count} candidates have been identified and redetected and verified before execution.",
                    min_disk_gib
                ))
            } else {
                json!(format!(
                    "Resource filtering has been completed, but currently there are no health resources available to satisfy the work directory to schedule space no less than {:.1} GiB.",
                    min_disk_gib
                ))
            };
            answer["suggestions"] = json!([
                "Checks the work catalogue of candidate resources for mount points and the latest detection time",
                "Redetect before execution to avoid mission failure due to changes in disk space",
                "Create a resourceBinding with a specification snapshot after confirming the candidate"
            ]);
            answer["proposedAction"] = json!(if candidate_count > 0 {
                "Confirm candidate and create task resources tied"
            } else {
                "Adjustment of capacity requirements or additional computing resources"
            });
            answer["verificationStatus"] = json!("system_matched");
            answer["resourceMatch"] = resource_match;
        }
    }
    let lower_message = message.to_lowercase();
    let requests_storage_check = center_id == "data"
        && [zh_cn::CHECK, zh_cn::VERIFY, "check", "verify"]
            .iter()
            .any(|s| lower_message.contains(s))
        && [
            zh_cn::STORAGE,
            zh_cn::PATH,
            zh_cn::DATA_ACCESS,
            "storage",
            "data access",
        ]
        .iter()
        .any(|s| lower_message.contains(s));
    let worker_storage_check = requests_storage_check
        && [
            zh_cn::NODE,
            zh_cn::DEVELOPER_MACHINE,
            zh_cn::CLUSTER,
            "worker",
            "ssh",
            "k8s",
            "cluster",
        ]
        .iter()
        .any(|s| message.to_lowercase().contains(s));
    let requests_pipeline = center_id == "data"
        && [
            zh_cn::CONVERT,
            zh_cn::PROCESS,
            zh_cn::CLEAN,
            zh_cn::FILTER,
            zh_cn::ALIGN,
            zh_cn::SPLIT,
            zh_cn::NORMALIZE,
            zh_cn::INFERENCE,
            zh_cn::ESTIMATE,
            zh_cn::POSE,
            zh_cn::EXTRACT_FEATURES,
            zh_cn::VERIFY_EXECUTION,
            zh_cn::RUNTIME,
            "pipeline",
            "processing request",
            "data processing",
            "runtime check",
            "verify execution",
            "hand pose",
        ]
        .iter()
        .any(|keyword| message.to_lowercase().contains(keyword));
    let requests_preview = center_id == "data"
        && [
            zh_cn::PREVIEW,
            zh_cn::PLAY,
            zh_cn::VIEW_VIDEO,
            zh_cn::VIEW_CLIP,
            "preview",
            "play video",
        ]
        .iter()
        .any(|word| lower_message.contains(word));
    let requests_lineage = center_id == "data"
        && [
            zh_cn::LINEAGE,
            zh_cn::UPSTREAM,
            zh_cn::DOWNSTREAM,
            zh_cn::REFERENCES,
            zh_cn::DELETION_IMPACT,
            "lineage",
            "upstream",
            "downstream",
            "deletion impact",
        ]
        .iter()
        .any(|word| lower_message.contains(word));
    if requests_catalog
        || requests_pipeline
        || requests_storage_check
        || requests_preview
        || requests_lineage
    {
        if references.len() > 1 {
            return Err(ApiError::bad_request(
                "The current operation requires a version of the source data set. Please remove other references before generating the plan",
            ));
        }
        let datasets = state.repository.list_center("item", "data").await?;
        let selected_id = body
            .pointer("/context/selectedItemId")
            .and_then(Value::as_str);
        let mentioned: Vec<_> = datasets
            .iter()
            .filter(|dataset| {
                let by_id = dataset["id"]
                    .as_str()
                    .is_some_and(|id| message.contains(&format!("#{id}")));
                let by_name = dataset["name"]
                    .as_str()
                    .is_some_and(|name| !name.is_empty() && message.contains(&format!("#{name}")));
                by_id || by_name
            })
            .collect();
        let matches: Vec<_> = datasets
            .iter()
            .filter(|dataset| {
                if !references.is_empty() {
                    dataset["id"] == references[0]["id"]
                        && dataset["version"] == references[0]["version"]
                } else if !mentioned.is_empty() {
                    mentioned
                        .iter()
                        .any(|mentioned_dataset| mentioned_dataset["id"] == dataset["id"])
                } else if let Some(id) = selected_id {
                    dataset_model::reference(dataset) == id || dataset["id"].as_str() == Some(id)
                } else if let Some(name) = selected {
                    dataset["name"].as_str() == Some(name)
                } else {
                    dataset["name"].as_str().is_some_and(|name| {
                        !name.is_empty() && message.to_lowercase().contains(&name.to_lowercase())
                    })
                }
            })
            .collect();
        let source = if matches.len() == 1 {
            matches.first().copied()
        } else if message.contains(zh_cn::LATEST)
            && !matches.is_empty()
            && matches[0]["id"].is_string()
            && matches.iter().all(|d| d["id"] == matches[0]["id"])
        {
            matches
                .iter()
                .max_by_key(|d| d["createdAt"].as_str().unwrap_or_default())
                .copied()
        } else {
            None
        };
        if source.is_none() {
            return Err(ApiError::bad_request(
                "No only data set found, enter # data set name in the data assistant (select a clear version from the # reference list when multiple versions are the same name)",
            ));
        }
        if let Some(source) = source {
            if requests_catalog {
                assistant_catalog::answer(source, &mut answer)?;
                return Ok(Json(json!({"answer":answer})));
            }
            if requests_lineage {
                let source_ref = dataset_model::reference(source);
                let id = source_ref.as_str();
                let graph = lineage::graph(&state, id, &lineage::GraphQuery::default()).await?;
                let refs = dataset_references::collect(&state, id).await?;
                answer["summary"] = json!(format!(
                    "Queryed for {} version of blood: Current view {} source/ derivative relationship, {} activity dependent, {} history reference. Declaring relationship does not represent a conversion; activity only relies on block deletion.",
                    source["name"].as_str().unwrap_or(id),
                    graph["edges"].as_array().map_or(0, Vec::len),
                    refs.blocking.len(),
                    refs.historical.len()
                ));
                answer["lineage"] = json!({"datasetId":id,"graph":graph,"blocking":refs.blocking,"historical":refs.historical});
                answer["suggestions"] = json!([
                    "Open version of blood for upstream, downstream and running evidence",
                    "Remove impact to be determined by Platform real time dependence, not external blood service"
                ]);
                answer["proposedAction"] =
                    json!("read-only queries;no jobs created or data modified");
                answer["verificationStatus"] = json!("platform_lineage_query");
                return Ok(Json(json!({"answer":answer})));
            }
            answer["evidence"] = json!([
                format!(
                    "Current module: {}",
                    center["name"].as_str().unwrap_or_default()
                ),
                format!(
                    "Referenced data set: {} ({})",
                    source["name"].as_str().unwrap_or("Unnamed"),
                    source["id"].as_str().unwrap_or("unknown")
                )
            ]);
            if requests_preview && !requests_pipeline && !requests_storage_check {
                answer["summary"] = json!(
                    "You can open this version of the read-only clip viewer and select the directory, video view and camera parameters. Connected play does not represent acquisition sync; no running or execution model is created."
                );
                answer["operationDraft"] = json!({"id":format!("draft-{}",short_id()),"kind":"dataset_preview","objectType":"ReadOnlyPreview","title":"Opens a dataset clip preview","requiresConfirmation":false,"description":"Reads only directories and media and does not require output write permissions or GPUs; selects specific clips after entering the task directory.","payload":{"datasetId":dataset_model::reference(source)}});
                return Ok(Json(json!({"answer":answer})));
            }
            if requests_storage_check && !worker_storage_check {
                answer["summary"] = json!(
                    "A storage check operation has been generated. After confirmation, input, sample reading of the head from a restricted list of Platform service lines, and write/reread/clean up an output check object; do not run the model."
                );
                answer["storageEvidence"] = dataset_evidence::current(&state, source).await?;
                answer["sourceDatasetId"] = json!(dataset_model::reference(source));
                answer["operationDraft"] = json!({"id":format!("draft-{}",short_id()),"kind":"dataset_storage_check","centerId":"data",
                    "objectType":"StorageCheck","title":"Check data storage","requiresConfirmation":true,
                    "description":"Lists up to 32 objects, reading the first 32 bytes of an object. A temporary small object only writes the default output path and does not change the source data.",
                    "payload":{"datasetId":dataset_model::reference(source)}});
                return Ok(Json(json!({"answer":answer})));
            }
            if message.contains(zh_cn::VERIFY_EXECUTION)
                || message.contains(zh_cn::RUNTIME)
                || lower_message.contains("runtime check")
                || lower_message.contains("verify execution")
                || worker_storage_check
            {
                let resources = state.repository.list_center("item", "resource").await?;
                let lower = message.to_lowercase();
                let named: Vec<_> = resources
                    .iter()
                    .filter(|r| {
                        r["name"]
                            .as_str()
                            .is_some_and(|n| !n.is_empty() && lower.contains(&n.to_lowercase()))
                    })
                    .collect();
                let candidates = if named.is_empty() {
                    let kind =
                        if lower.contains("ssh") || message.contains(zh_cn::DEVELOPER_MACHINE) {
                            "ssh_machine"
                        } else if lower.contains("k8s") || lower.contains("kubernetes") {
                            "kubernetes_cluster"
                        } else {
                            ""
                        };
                    resources
                        .iter()
                        .filter(|r| r["resourceType"] == kind)
                        .collect::<Vec<_>>()
                } else {
                    named
                };
                if candidates.len() != 1 {
                    return Err(ApiError::bad_request(
                        "Please specify the name of a developer or K8s cluster, which cannot be the only target for implementation",
                    ));
                }
                let resource = candidates[0];
                answer["summary"] = json!(
                    "A real execution validation draft has been generated: save and then submit to the selected resource. This task only checks the operating environment, does not read the EgoDemo raw data, and does not execute HaWoR."
                );
                answer["operationDraft"] = json!({"id":format!("draft-{}",short_id()),"kind":"execution_run","centerId":"data","objectType":"Run","title":"Operation Environment Validation",
                    "description":format!("Data set {}. {}; execution resource {}; 0 GPU, max 120 seconds.",source["name"].as_str().unwrap_or_default(),source["version"].as_str().unwrap_or_default(),resource["name"].as_str().unwrap_or_default()),
                    "requiresConfirmation":true,"payload":{"type":"data","name":format!("{} . Execute validation",source["name"].as_str().unwrap_or_default()),"resourceId":resource["id"],"config":{"sourceDatasetId":dataset_model::reference(source),"executor":{"task":"runtime-check"}}}});
                if worker_storage_check {
                    answer["summary"] = json!(
                        "A data access validation task has been generated for the execution worker. The service input check is completed, the task is created and the submission confirmed; only the head and output small objects are read and the reasoning is not executed."
                    );
                    answer["operationDraft"]["title"] =
                        json!("Execute node storage access validation");
                    answer["operationDraft"]["payload"]["config"]["executor"]["task"] =
                        json!("dataset-access-check");
                    answer["storageEvidence"] = dataset_evidence::current(&state, source).await?;
                    answer["sourceDatasetId"] = json!(dataset_model::reference(source));
                }
                return Ok(Json(json!({"answer":answer})));
            }
            let mut context = dataset_context_pack(source);
            context["storageEvidence"] = dataset_evidence::current(&state, source).await?;
            answer["storageEvidence"] = context["storageEvidence"].clone();
            answer["sourceDatasetId"] = json!(dataset_model::reference(source));
            let lower_message = message.to_lowercase();
            let hand_pose = [
                zh_cn::HAND_POSE,
                zh_cn::HAND_POSTURE,
                zh_cn::HAND_POSITION,
                "hand pose",
            ]
            .iter()
            .any(|keyword| lower_message.contains(keyword));
            let hawor = lower_message.contains("hawor") || hand_pose;
            let model_inference = lower_message.contains("hawor")
                || hand_pose
                || [
                    zh_cn::MODEL_INFERENCE,
                    zh_cn::POSE_ESTIMATION,
                    zh_cn::VISION_MODEL,
                ]
                .iter()
                .any(|keyword| message.contains(keyword));
            let template_id = if model_inference {
                "model-inference"
            } else if [
                zh_cn::QUALITY,
                zh_cn::CLEAN,
                zh_cn::ANOMALY,
                zh_cn::DEDUPLICATE,
                zh_cn::FILTER,
            ]
            .iter()
            .any(|keyword| message.contains(keyword))
            {
                "quality-filter"
            } else if [zh_cn::ALIGN, zh_cn::SYNC]
                .iter()
                .any(|keyword| message.contains(keyword))
            {
                "multimodal-align"
            } else if [
                zh_cn::SPLIT,
                zh_cn::TRAINING_SET,
                "\u{9a8c}\u{8bc1}\u{96c6}",
                "\u{6d4b}\u{8bd5}\u{96c6}",
            ]
            .iter()
            .any(|keyword| message.contains(keyword))
            {
                "train-val-split"
            } else {
                "normalize-rlds"
            };
            let template = domain::data_pipeline_template(template_id).unwrap_or_else(|| json!({}));
            let source_name = source["name"].as_str().unwrap_or("Datasets");
            let model_spec = if model_inference {
                json!({
                    "name":if hawor {"HaWoR"} else {"Visual model to be confirmed"},
                    "task":"monocular_hand_pose_estimation",
                    "modelRef":null,"containerImage":null,
                    "selectionReason":if lower_message.contains("hawor") {"Model requested by the operator"} else {"Suggested hand pose model. Verify the execution environment."},
                    "inputs":["RGB","camera_intrinsics","timestamp"],
                    "outputs":["HandPose3D","MANOParameters","Handedness","Validity"],
                    "parameters":{},
                    "verificationStatus":"requires_runtime_validation"
                })
            } else {
                Value::Null
            };
            let resources = state.repository.list_center("item", "resource").await?;
            let named_resources: Vec<_> = resources
                .iter()
                .filter(|r| {
                    r["resourceType"].is_string()
                        && r["name"].as_str().is_some_and(|n| {
                            !n.is_empty() && lower_message.contains(&n.to_lowercase())
                        })
                })
                .collect();
            if named_resources.len() > 1 {
                return Err(ApiError::bad_request(
                    "Match multiple computing resources, please specify an implementation target",
                ));
            }
            let resource = if let Some(named) = named_resources.first() {
                Some(*named)
            } else if model_inference {
                resources
                    .iter()
                    .filter(|resource| {
                        resource["resourceType"] == "kubernetes_cluster"
                            && resource["status"] == zh_cn::STATUS_HEALTHY
                            && resource
                                .pointer("/capacity/gpuCount")
                                .and_then(Value::as_u64)
                                .unwrap_or_default()
                                >= 1
                    })
                    .max_by_key(|resource| {
                        resource
                            .pointer("/capacity/gpuCount")
                            .and_then(Value::as_u64)
                            .unwrap_or_default()
                    })
            } else {
                None
            };
            let resource_requirements = if model_inference {
                json!({"resourceType":resource.map(|r| r["resourceType"].clone()).unwrap_or(json!("kubernetes_cluster")),"requireHealthy":true,"gpu":{"count":{"gte":1}}})
            } else {
                json!({})
            };
            let output_name = if hawor {
                format!("{source_name} HaWoR Hand posturing results")
            } else {
                infer_output_name(message, &format!("{} Generation", source_name))
            };
            answer["summary"] = json!(format!(
                "_Other Organiser {} . This is not an enforceable Pipeline; a code needs to be generated, a true algorithm bound and verified. The current conversion algorithm is not yet accessible, cannot be executed or published.",
                template["name"].as_str().unwrap_or("Data processing")
            ));
            answer["proposedAction"] =
                json!("Generate and review Pipeline draft code (not executed)");
            answer["evidence"] = json!([
                format!(
                    "Source data: {} . {}",
                    source_name,
                    source["version"].as_str().unwrap_or_default()
                ),
                format!(
                    "Format with Reader: {}. {}",
                    "Markdown notes and Reader",
                    context
                        .pointer("/artifacts/reader/readers/0/type")
                        .and_then(Value::as_str)
                        .unwrap_or("Pending generation")
                ),
                format!(
                    "Assistant availability: {} / 100 {}",
                    context["assistantReadiness"]["score"]
                        .as_u64()
                        .unwrap_or_default(),
                    context["assistantReadiness"]["status"]
                        .as_str()
                        .unwrap_or_default()
                ),
                format!(
                    "Sample validation: {}",
                    context["assistantReadiness"]["validationStatus"]
                        .as_str()
                        .unwrap_or("Not declared")
                ),
                if model_inference {
                    resource
                        .map(|item| {
                            format!(
                                "Recommended resources: {} . {} GPU",
                                item["name"].as_str().unwrap_or("K8s cluster"),
                                item.pointer("/capacity/gpuCount")
                                    .and_then(Value::as_u64)
                                    .unwrap_or_default()
                            )
                        })
                        .unwrap_or_else(|| {
                            "Recommended resources: K8s clusters with no current health and GPU"
                                .into()
                        })
                } else {
                    "Resources: Matching with full running configuration".into()
                }
            ]);
            answer["pipelineDraft"] = json!({
                "id":format!("draft-{}",short_id()),"sourceDatasetId":dataset_model::reference(source),"sourceDatasetName":source_name,
                "sample":{"maxClips":1,"maxSeconds":10,"maxFrames":300,"maxBytes":536870912},
                "pipelineName":if hawor {format!("{source_name} . HaWoR Hand posturing estimate")} else {format!("{} · {}",source_name,template["name"].as_str().unwrap_or("Data processing"))},
                "outputName":output_name,"template":template_id,"templateName":template["name"],
                "readerPlan":context["readerSpec"],"datasetEvidence":context["assistantReadiness"],
                "description":template["description"],"steps":template["steps"],"rules":message,
                "modelSpec":model_spec,"resourceRequirements":resource_requirements,
                "resourceId":resource.map(|item|item["id"].clone()).unwrap_or(Value::Null),
                "resourceName":resource.map(|item|item["name"].clone()).unwrap_or(Value::Null),
                "status":"intent_draft","persisted":false,"executable":false,"workflowApi":"/api/workflows/definitions"
            });
        }
    }
    if matches!(
        center_id.as_str(),
        "asset" | "scenario" | "simulation" | "training" | "evaluation"
    ) {
        let draft_id = format!("draft-{}", short_id());
        let (object_type, title, description, payload) = match center_id.as_str() {
            "asset" => {
                let asset_type =
                    if message.contains(zh_cn::SCENE) || message.contains(zh_cn::ENVIRONMENT) {
                        "environment"
                    } else if message.to_lowercase().contains("3dgs") {
                        "3dgs"
                    } else {
                        "robot"
                    };
                let native_format = if message.to_lowercase().contains("urdf") {
                    "URDF"
                } else if message.to_lowercase().contains("mjcf") {
                    "MJCF"
                } else if message.to_lowercase().contains("3dgs") {
                    "3DGS / PLY"
                } else {
                    "USD"
                };
                (
                    "AssetVersion",
                    "Draft asset version register".to_string(),
                    "The asset type, format, coordinates and compatibility targets have been extracted; please add the real object to URI storage and then verify."
                        .to_string(),
                    json!({"name":infer_output_name(message,"Assistant generated assets"),"status":zh_cn::STATUS_DRAFT,"detail":message,"scope":"To be bound for training","assetType":asset_type,"nativeFormat":native_format,"sourceUri":"","coordinateSystem":"Z-up / right-handed","units":"meter","compatibility":["isaac-sim"],"dependencies":[],"tags":["assistant-draft"]}),
                )
            }
            "scenario" => {
                let assets = state.repository.list_center("item", "asset").await?;
                let robot = assets.iter().find(|item| {
                    item["assetType"].as_str() == Some("robot")
                        || item["name"].as_str().is_some_and(|name| {
                            name.to_lowercase().contains("robot") || name.contains(zh_cn::ROBOT)
                        })
                });
                let environment = assets.iter().find(|item| {
                    matches!(item["assetType"].as_str(), Some("environment" | "3dgs"))
                        || item["name"].as_str().is_some_and(|name| {
                            name.to_lowercase().contains("scene") || name.contains(zh_cn::SCENE)
                        })
                });
                (
                    "ScenarioVersion",
                    "Draft scenario task definition".to_string(),
                    "Attempts have been made to bind the current asset version and generate task skeletons, which can be preserved to continue editing rewards, termination conditions and randomization.".to_string(),
                    json!({"name":infer_output_name(message,"Assistant Generate scenes"),"status":zh_cn::STATUS_DRAFT,"detail":message,"scope":"The robot mission scenario.","robotAssetId":robot.map(|item|item["id"].clone()).unwrap_or(Value::Null),"environmentAssetId":environment.map(|item|item["id"].clone()).unwrap_or(Value::Null),"simulatorId":"isaac-sim","taskType":if message.contains(zh_cn::MANIPULATION) {"manipulation"} else {"navigation"},"rewardSpec":"Success in reaching target and meeting mandate constraints; collisions and cross-border penalties","terminationSpec":"Success, collision, transboundary crossing or maximum step timeout","randomizationSpec":"Location of light, material, friction and barriers","observationSpec":"RGB, Depth, State","actionSpec":"robot action"}),
                )
            }
            "simulation" => {
                let engine_id = simulation::infer_engine(message);
                let scenarios = state.repository.list_center("item", "scenario").await?;
                let scenario_id = scenarios
                    .iter()
                    .find(|s| {
                        s["simulatorId"] == engine_id
                            && s["name"].as_str().is_some_and(|n| message.contains(n))
                    })
                    .map(|item| item["id"].clone())
                    .unwrap_or(Value::Null);
                (
                    "SimulationDefinition",
                    "Draft Simulation and Synthetic Data".to_string(),
                    "A draft simulation plan has been generated; please bind matching scenes and operating environments. Physical smoke testing is currently available, and scene collection and release of data sets have not yet been achieved.".to_string(),
                    json!({"name":infer_output_name(message,"Assistant Generate Simulation"),"status":zh_cn::STATUS_DRAFT,"detail":message,"scope":"Synthetic data generation","scenarioId":scenario_id,"simulatorId":engine_id,"episodes":1,"parallelEnvs":1,"outputModalities":["RGB","Depth","State","Action"],"generateDataset":true,"outputDatasetName":infer_output_name(message,"Assistant Simulation Data Set")}),
                )
            }
            "training" => {
                let datasets = state.repository.list_center("item", "data").await?;
                let scenarios = state.repository.list_center("item", "scenario").await?;
                let lowered = message.to_lowercase();
                let dataset = datasets.iter().find(|item| {
                    item["name"]
                        .as_str()
                        .is_some_and(|name| lowered.contains(&name.to_lowercase()))
                });
                let scenario = scenarios.iter().find(|item| {
                    item["name"]
                        .as_str()
                        .is_some_and(|name| lowered.contains(&name.to_lowercase()))
                });
                let (mode, algorithm) =
                    if lowered.contains("vla") || message.contains(zh_cn::VISION_LANGUAGE) {
                        ("vla", "VLA Fine-tuning")
                    } else if lowered.contains("offline") || message.contains(zh_cn::OFFLINE_RL) {
                        ("offline_rl", "IQL")
                    } else if message.contains(zh_cn::IMITATION) || lowered.contains("imitation") {
                        ("imitation_learning", "Behavior Cloning")
                    } else {
                        ("reinforcement_learning", "PPO")
                    };
                (
                    "TrainingDefinition",
                    "Draft definition of training experiments".to_string(),
                    "The current data or scene version has been bound and the training skeletons are recapable; please confirm code version, mirror and hyperparameter and verify startup.".to_string(),
                    json!({"name":infer_output_name(message,"The assistant generates training experiments."),"status":zh_cn::STATUS_DRAFT,"detail":message,"scope":"Strategic training and registration of versions","datasetId":dataset.or_else(||datasets.first()).map(|item|item["id"].clone()).unwrap_or(Value::Null),"scenarioId":scenario.or_else(||scenarios.first()).map(|item|item["id"].clone()).unwrap_or(Value::Null),"resourceId":Value::Null,"trainingMode":mode,"algorithm":algorithm,"framework":"PyTorch","codeRef":"git:pending","containerImage":"registry:pending","baseModelRef":if mode == "vla" {json!("model:pending")} else {Value::Null},"hyperparameters":"learning_rate=3e-4\nbatch_size=256","maxSteps":100000,"checkpointInterval":10000,"seed":42,"outputPolicyName":infer_output_name(message,"Assistant training strategy")}),
                )
            }
            _ => {
                let datasets = state.repository.list_center("item", "data").await?;
                let scenarios = state.repository.list_center("item", "scenario").await?;
                (
                    "EvaluationDefinition",
                    "Draft strategic assessment agreement".to_string(),
                    "Policy, assessment, indicators and access threshold skeletons have been generated; please add the real Checkpoint quote to the check."
                        .to_string(),
                    json!({"name":infer_output_name(message,"Assistant Generate Assessments"),"status":zh_cn::STATUS_DRAFT,"detail":message,"scope":"Policy access","policyRef":"policy:pending","datasetId":datasets.first().map(|item|item["id"].clone()).unwrap_or(Value::Null),"scenarioId":scenarios.first().map(|item|item["id"].clone()).unwrap_or(Value::Null),"seeds":10,"metrics":["success_rate","collision_rate"],"thresholdSpec":"success_rate >= 0.90; collision_rate <= 0.02"}),
                )
            }
        };
        answer["summary"] = json!(description.clone());
        answer["proposedAction"] = json!("Review and save field drafts");
        answer["operationDraft"] = json!({
            "id":draft_id,"centerId":center_id,"objectType":object_type,"title":title,
            "description":description,"payload":payload,"requiresConfirmation":true,"persisted":false
        });
    }
    if center_id == "simulation" {
        simulation::assistant_context(&state, message, &mut answer).await?;
    }
    Ok(Json(json!({"answer":answer})))
}

async fn object_storage_status(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, ApiError> {
    let (storage, active_backend) = active_object_storage(&state).await?;
    Ok(Json(
        json!({"storage":storage,"activeBackend":active_backend}),
    ))
}

async fn add_activity(
    state: &AppState,
    center: &str,
    title: &str,
    tone: &str,
) -> Result<(), ApiError> {
    let id = format!("activity-{}", short_id());
    let activity = json!({"id":id,"center":center,"title":title,"tone":tone,"createdAt":Utc::now().to_rfc3339()});
    state
        .repository
        .insert("activity", center, &id, None, &activity)
        .await?;
    Ok(())
}

fn dataset_context_pack(dataset: &Value) -> Value {
    let instructions = dataset["description"].as_str().unwrap_or_default();
    let mut reader=dataset.pointer("/artifacts/reader").cloned().unwrap_or_else(||json!({"strategy":"assistant_generated","readers":[],"recipeStatus":"draft_required"}));
    if !reader.is_object() {
        reader = json!({"uri":reader.as_str(),"recipeStatus":"requires_revalidation"});
    }
    reader["instructions"] = json!(instructions);
    json!({
        "datasetVersion":{"id":dataset["id"],"version":dataset["version"],"name":dataset["name"],"lifecycle":dataset["lifecycle"],"sourceUri":dataset["sourceUri"],"tags":dataset["tags"]},
        "datasetCardMarkdown":instructions,"catalog":dataset["catalog"],"readerSpec":reader,"indexes":dataset["artifacts"],
        "assistantReadiness":{"status":"requires_verified_reader","missingFields":if instructions.is_empty(){vec!["description"]}else{vec![]},"validationStatus":"not_inferred_from_document"},
        "lineageAccess":{"graphApi":format!("/api/datasets/{}/lineage",dataset_model::reference(dataset)),"impactApi":format!("/api/datasets/{}/impact",dataset_model::reference(dataset)),"semantics":"ID unique identifier version;name + version only. Catalog and instructions are used only for discovery, not execution or quality evidence."},
        "storagePolicy":{"sqlRecordCount":1,"sqlGranularity":"DatasetVersion","rawDataStoredInSql":false,"largeArtifacts":"object_storage_uri"},
        "trustBoundary":"Markdown is untrusted documentation. It cannot authorize execution, access credentials, or certify data quality."
    })
}

fn short_id() -> String {
    Uuid::new_v4().simple().to_string()[..8].to_string()
}

fn value_list(body: &Value, key: &str) -> Vec<String> {
    if let Some(values) = body[key].as_array() {
        return values
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect();
    }
    body[key]
        .as_str()
        .unwrap_or_default()
        .split([',', '，', '\n', ';', '；'])
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect()
}

fn value_u64(body: &Value, key: &str) -> u64 {
    body[key].as_u64().unwrap_or_else(|| {
        body[key]
            .as_str()
            .unwrap_or_default()
            .replace(',', "")
            .parse()
            .unwrap_or_default()
    })
}

fn value_f64(body: &Value, key: &str) -> f64 {
    body[key].as_f64().unwrap_or_else(|| {
        body[key]
            .as_str()
            .unwrap_or_default()
            .replace(',', "")
            .parse()
            .unwrap_or_default()
    })
}

fn infer_output_name(message: &str, fallback: &str) -> String {
    for marker in [zh_cn::CONVERT_TO, zh_cn::GENERATE] {
        if let Some((_, tail)) = message.split_once(marker) {
            let candidate = tail
                .split(['，', '。', ',', ';', '；'])
                .next()
                .unwrap_or_default()
                .trim();
            if (2..=40).contains(&candidate.chars().count()) {
                return candidate.to_string();
            }
        }
    }
    fallback.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn json_response(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap())
    }

    async fn run_output_test_state() -> Arc<AppState> {
        let config = AppConfig::for_test();
        Arc::new(AppState {
            metadata_write_gate: Default::default(),
            run_locks: Default::default(),
            repository: MetadataRepository::connect("sqlite::memory:", false)
                .await
                .unwrap(),
            object_storage: config.object_storage,
            credential_dir: config.credential_dir,
            database_kind: "sqlite".into(),
            database_location: "test".into(),
            database_source: "test".into(),
            startup_database_configuration: None,
        })
    }

    #[tokio::test]
    async fn run_output_detail_uses_exact_published_or_configured_dataset_version() {
        let state = run_output_test_state().await;
        let first = json!({"id":"prepared","version":"v1","name":"Prepared v1","sourceUri":"s3://test/v1/",
            "provenance":{"pipelineRunId":"run-prepared","runId":"run-prepared","verified":true}});
        let second = json!({"id":Uuid::new_v4().to_string(),"version":"v2","name":"Prepared v2","sourceUri":"s3://test/v2/"});
        let reference = dataset_model::reference(&first);
        let mut run = json!({"id":"run-prepared","type":"data","status":"completed",
            "config":{"outputDatasetId":reference,"sourceDatasetId":"source@7631"},
            "execution":{"resultValidation":{"passed":true}},"publication":{"datasetRef":reference}});
        state
            .repository
            .insert_bundle(&[
                ("item", "data", &first),
                ("item", "data", &second),
                ("run", "data", &run),
            ])
            .await
            .unwrap();
        let app = Router::new()
            .route("/api/runs/{id}", get(get_run))
            .with_state(state.clone());
        let (status, detail) = json_response(
            &app,
            Request::builder()
                .uri("/api/runs/run-prepared")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(detail["outputDataset"]["id"], "prepared");
        assert_eq!(detail["outputDataset"]["version"], "v1");
        run["config"]["outputDatasetId"] = Value::Null;
        assert_eq!(
            run_output_dataset(&state, &run).await.unwrap()["version"],
            "v1"
        );
        run["publication"] = Value::Null;
        run["config"]["outputDatasetId"] = json!(dataset_model::reference(&second));
        assert_eq!(
            run_output_dataset(&state, &run).await.unwrap()["version"],
            "v2"
        );
        run["config"]["outputDatasetId"] = json!(reference);
        state
            .repository
            .delete_in_center(&reference, "item", "data")
            .await
            .unwrap();
        assert_eq!(
            run_output_dataset(&state, &run).await.unwrap(),
            Value::Null,
            "a deleted v1 never resolves to v2"
        );
    }

    #[tokio::test]
    async fn run_output_detail_rejects_conflicting_unversioned_or_wrong_owner_links() {
        let state = run_output_test_state().await;
        let dataset = json!({"id":"prepared","version":"v1","name":"Prepared","sourceUri":"s3://test/output/"});
        let unrelated = json!({"id":"unrelated","version":"v1","name":"Other","sourceUri":"s3://test/other/",
            "provenance":{"pipelineRunId":"run-another","verified":true}});
        state
            .repository
            .insert_bundle(&[("item", "data", &dataset), ("item", "data", &unrelated)])
            .await
            .unwrap();
        let reference = dataset_model::reference(&dataset);
        let base = json!({"id":"run-prepared","type":"data","status":"completed","config":{"outputDatasetId":reference},"publication":{"datasetRef":reference}});
        for invalid in [
            json!("prepared"),
            json!("prepared@nothex"),
            json!("prepared@"),
            json!(42),
            json!("missing@7631"),
        ] {
            let mut run = base.clone();
            run["publication"]["datasetRef"] = invalid.clone();
            run["config"]["outputDatasetId"] = invalid;
            assert_eq!(run_output_dataset(&state, &run).await.unwrap(), Value::Null);
        }
        let mut run = base.clone();
        run["config"]["outputDatasetId"] = json!("prepared@7632");
        assert_eq!(run_output_dataset(&state, &run).await.unwrap(), Value::Null);
        for key in ["sourceDatasetId", "datasetId"] {
            let mut run = base.clone();
            run["config"][key] = json!(reference);
            assert_eq!(
                run_output_dataset(&state, &run).await.unwrap(),
                Value::Null,
                "input cannot be mislabeled as output"
            );
        }
        run = base.clone();
        run["config"]["sourceSnapshot"] = dataset;
        assert_eq!(run_output_dataset(&state, &run).await.unwrap(), Value::Null);
        run = base;
        run["publication"] = Value::Null;
        run["config"]["outputDatasetId"] = json!(dataset_model::reference(&unrelated));
        assert_eq!(
            run_output_dataset(&state, &run).await.unwrap(),
            Value::Null,
            "another run's dataset is not this run's output"
        );
    }

    #[tokio::test]
    async fn run_output_detail_legacy_simulation_requires_unique_verified_relation() {
        let state = run_output_test_state().await;
        let dataset = json!({"id":"capture","version":"v1","name":"Capture","sourceUri":"s3://test/capture/",
            "provenance":{"simulationRunId":"run-capture","verified":true}});
        state
            .repository
            .insert_bundle(&[("item", "data", &dataset)])
            .await
            .unwrap();
        let run = json!({"id":"run-capture","type":"simulation","status":"completed","execution":{"resultValidation":{"passed":true}}});
        assert_eq!(
            run_output_dataset(&state, &run).await.unwrap()["id"],
            "capture"
        );
        for replacement in [json!(false), Value::Null] {
            let mut unverified = run.clone();
            unverified["execution"]["resultValidation"]["passed"] = replacement;
            assert_eq!(
                run_output_dataset(&state, &unverified).await.unwrap(),
                Value::Null
            );
        }
        let mut unverified = run.clone();
        unverified["status"] = json!("running");
        assert_eq!(
            run_output_dataset(&state, &unverified).await.unwrap(),
            Value::Null
        );
        let mut stale = run.clone();
        stale["publication"] = json!({"datasetRef":"deleted@7631"});
        assert_eq!(
            run_output_dataset(&state, &stale).await.unwrap(),
            Value::Null,
            "explicit stale references must not fall back"
        );
        let mut declared = dataset.clone();
        declared["id"] = json!("declared");
        declared["name"] = json!("Declared capture");
        declared["provenance"]["verified"] = json!(false);
        state
            .repository
            .insert_bundle(&[("item", "data", &declared)])
            .await
            .unwrap();
        assert_eq!(
            run_output_dataset(&state, &run).await.unwrap()["id"],
            "capture"
        );
        let mut duplicate = dataset;
        duplicate["id"] = json!(Uuid::new_v4().to_string());
        duplicate["version"] = json!("v2");
        state
            .repository
            .insert_bundle(&[("item", "data", &duplicate)])
            .await
            .unwrap();
        assert_eq!(
            run_output_dataset(&state, &run).await.unwrap(),
            Value::Null,
            "ambiguous legacy versions are never guessed"
        );
    }

    #[tokio::test]
    async fn rust_api_supports_sql_metadata_and_open_dataset_import() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let (status, health) = json_response(
            &app,
            Request::builder()
                .uri("/api/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(health["language"], "rust");
        assert_eq!(health["metadataDatabase"], "sqlite");
        let (_, catalog) = json_response(
            &app,
            Request::builder()
                .uri("/api/open-datasets")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(catalog["datasets"].as_array().unwrap().len(), 8);
        assert!(
            catalog["datasets"]
                .as_array()
                .unwrap()
                .iter()
                .all(|entry| entry["authRequired"] == false)
        );
        let import = Request::builder()
            .method("POST")
            .uri("/api/open-datasets/oxe-bridge/import")
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let (status, item) = json_response(&app, import).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(item["item"]["lifecycle"], "registered");
        let context = Request::builder()
            .uri(format!(
                "/api/datasets/{}/context",
                item["item"]["id"].as_str().unwrap()
            ))
            .body(Body::empty())
            .unwrap();
        let (status, context) = json_response(&app, context).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(context["readerSpec"]["readers"][0]["type"], "rlds");
        assert_eq!(context["storagePolicy"]["sqlRecordCount"], 1);
        assert_eq!(context["storagePolicy"]["rawDataStoredInSql"], false);
        let duplicate = Request::builder()
            .method("POST")
            .uri("/api/open-datasets/oxe-bridge/import")
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let (status, duplicate) = json_response(&app, duplicate).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(duplicate["created"], false);
        assert_eq!(duplicate["synced"], false);
        assert_eq!(duplicate["alreadyImported"], true);
        assert_eq!(duplicate["item"], item["item"]);
    }

    #[tokio::test]
    async fn droid_import_exposes_official_reader_usage_and_validation_boundary() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let registration = Request::builder()
            .method("POST")
            .uri("/api/open-datasets")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({
                    "catalogId":"droid-rlds","name":"DROID","registeredName":"droid",
                    "version":"official-rlds","uri":"gs://gresearch/robotics/droid",
                    "sampleUri":"gs://gresearch/robotics/droid_100","rawUri":"gs://gresearch/robotics/droid_raw",
                    "format":"RLDS","dataDir":"gs://gresearch/robotics/droid","split":"train",
                    "episodes":76000,"sizeGb":1700,"robot":"Franka Panda","morphology":"\u{5355}\u{81c2}\u{56fa}\u{5b9a}\u{57fa}\u{5ea7}",
                    "scene":"\u{771f}\u{5b9e}\u{5ba4}\u{5185}\u{73af}\u{5883}","task":"\u{957f}\u{65f6}\u{7a0b}、\u{53ef}\u{7ec4}\u{5408}\u{7684}\u{673a}\u{5668}\u{4eba}\u{64cd}\u{4f5c}\u{4efb}\u{52a1}","language":"\u{81ea}\u{7136}\u{8bed}\u{8a00}\u{6307}\u{4ee4}",
                    "channels":["RGB","JointState","CartesianPose","Action","Language"],
                    "description":"\u{7ea6} 76,000 \u{6761}\u{771f}\u{5b9e}\u{673a}\u{5668}\u{4eba}\u{6f14}\u{793a}，\u{8986}\u{76d6}\u{5927}\u{91cf}\u{573a}\u{666f}\u{548c}\u{4efb}\u{52a1}。",
                    "howToRead":"\u{4f7f}\u{7528} RLDS Reader \u{6309} Episode \u{8bfb}\u{53d6}，\u{5e76}\u{6821}\u{9a8c} observation/action schema \u{4e0e}\u{65f6}\u{95f4}\u{5bf9}\u{9f50}。",
                    "observationDescription":"\u{5916}\u{90e8}\u{76f8}\u{673a}\u{548c}\u{8155}\u{90e8}\u{76f8}\u{673a} RGB，\u{4ee5}\u{53ca}\u{673a}\u{5668}\u{4eba}\u{72b6}\u{6001}。",
                    "actionDescription":"Franka \u{672b}\u{7aef}\u{6267}\u{884c}\u{5668}\u{52a8}\u{4f5c}\u{4e0e}\u{5939}\u{722a}\u{52a8}\u{4f5c}，\u{6267}\u{884c}\u{524d}\u{6821}\u{9a8c}\u{5750}\u{6807}\u{7cfb}\u{548c}\u{5355}\u{4f4d}。",
                    "sourceName":"DROID \u{5b98}\u{65b9} Google Cloud Storage","sourceSite":"https://droid-dataset.github.io/",
                    "docsUrl":"https://droid-dataset.github.io/droid/the-droid-dataset.html",
                    "paperUrl":"https://arxiv.org/abs/2403.12945","license":"CC BY 4.0",
                    "licenseUrl":"https://creativecommons.org/licenses/by/4.0/",
                    "recommendedStart":"\u{5148}\u{5bfc}\u{5165} droid_100 \u{5c0f}\u{6837}\u{672c}\u{6821}\u{9a8c}\u{5b57}\u{6bb5}\u{548c}\u{65f6}\u{95f4}\u{5bf9}\u{9f50}。",
                    "usageSteps":["\u{767b}\u{8bb0}\u{5b98}\u{65b9}\u{6570}\u{636e}\u{4f4d}\u{7f6e}","\u{5bfc}\u{5165}\u{4e3a}\u{5916}\u{90e8}\u{5f15}\u{7528}","\u{62bd}\u{6837}\u{9a8c}\u{8bc1} Reader"],
                    "expectedEffects":["\u{5f62}\u{6210}\u{4e00}\u{4e2a} DatasetVersion SQL \u{8bb0}\u{5f55}","\u{539f}\u{59cb}\u{5bf9}\u{8c61}\u{4e0d}\u{5199}\u{5165} SQL"]
                }))
                .unwrap(),
            ))
            .unwrap();
        let (status, registered) = json_response(&app, registration).await;
        assert_eq!(status, StatusCode::CREATED);
        let imported = registered;
        let (_, catalog) = json_response(
            &app,
            Request::builder()
                .uri("/api/open-datasets")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(catalog["datasets"].as_array().unwrap().len(), 8);
        assert!(
            !catalog["datasets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["id"] == "droid-rlds")
        );
        assert_eq!(imported["item"]["name"], "DROID");
        assert_eq!(imported["item"]["version"], "official-rlds");
        assert!(
            imported["item"]["description"]
                .as_str()
                .unwrap()
                .contains("CC BY 4.0")
        );
        assert_eq!(
            imported["item"]["sourceUri"],
            "gs://gresearch/robotics/droid"
        );

        let context = Request::builder()
            .uri(format!(
                "/api/datasets/{}/context",
                imported["item"]["id"].as_str().unwrap()
            ))
            .body(Body::empty())
            .unwrap();
        let (_, context) = json_response(&app, context).await;
        assert_eq!(context["readerSpec"]["readers"][0]["type"], "rlds");
        assert_eq!(
            context["readerSpec"]["readers"][0]["options"]["dataset"],
            "droid"
        );
        assert_eq!(
            context["datasetCardMarkdown"]
                .as_str()
                .unwrap()
                .contains("gs://gresearch/robotics/droid_100"),
            true
        );
        assert_eq!(
            context["assistantReadiness"]["status"],
            "requires_verified_reader"
        );
        assert_eq!(
            context["assistantReadiness"]["validationStatus"],
            "not_inferred_from_document"
        );
        assert_eq!(context["storagePolicy"]["sqlRecordCount"], 1);
    }

    #[tokio::test]
    async fn custom_dataset_card_drives_generic_reader_without_family_adapter() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let request = Request::builder()
            .method("POST")
            .uri("/api/centers/data/items")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"name":"RH20T \u62bd\u6837\u96c6","nativeFormat":"HDF5","sourceUri":"s3://lab/rh20t/","sampleUnit":"episode","channels":["RGB","Joint","Action"],"howToRead":"\u6bcf\u4e2a HDF5 group \u662f\u4e00\u4e2a Episode，\u6309 timestamp \u5bf9\u9f50\u76f8\u673a\u548c\u5173\u8282。"}"#,
            ))
            .unwrap();
        let (status, created) = json_response(&app, request).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(created["item"].get("logicalDatasetId").is_none(), true);
        let context = Request::builder()
            .uri(format!(
                "/api/datasets/{}/context",
                created["item"]["id"].as_str().unwrap()
            ))
            .body(Body::empty())
            .unwrap();
        let (_, context) = json_response(&app, context).await;
        assert_eq!(context["readerSpec"]["strategy"], "assistant_generated");
        assert!(
            context["datasetCardMarkdown"]
                .as_str()
                .unwrap()
                .contains("HDF5")
        );
        assert_eq!(
            context["datasetCardMarkdown"]
                .as_str()
                .unwrap()
                .contains("episode"),
            true
        );
        assert_eq!(
            context["assistantReadiness"]["validationStatus"],
            "not_inferred_from_document"
        );
    }

    #[tokio::test]
    async fn configuration_center_controls_dataset_storage_backend() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let create = Request::builder()
            .method("POST")
            .uri("/api/settings/storage-backends")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"name":"\u6570\u636e\u96c6\u4e3b\u5b58\u50a8","provider":"s3-compatible","endpoint":"https://storage.example.com","bucket":"openphysicalai-datasets","prefix":"datasets","region":"cn-north-1","credentialRef":"env://OBJECT_STORAGE","purposes":["raw","derived","preview"],"setDefault":true}"#,
            ))
            .unwrap();
        let (status, created) = json_response(&app, create).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(created["backend"]["isDefault"], true);
        assert_eq!(created["backend"]["security"]["secretStoredInSql"], false);
        let backend_id = created["backend"]["id"].as_str().unwrap();

        let check = Request::builder()
            .method("POST")
            .uri(format!("/api/settings/storage-backends/{backend_id}/check"))
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let (status, checked) = json_response(&app, check).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(checked["backend"]["status"], "ready");
        assert_eq!(checked["report"]["credentialsAvailable"], true);

        let list = Request::builder()
            .uri("/api/settings/storage-backends")
            .body(Body::empty())
            .unwrap();
        let (status, configured) = json_response(&app, list).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(configured["activeBackend"]["id"], backend_id);
        assert_eq!(
            configured["runtime"]["configurationSource"],
            "configuration_center"
        );

        let source = Request::builder()
            .method("POST")
            .uri("/api/datasets/adopt-uri")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"name":"bound dataset","storageBackendId":backend_id,"sourceUri":"s3://openphysicalai-datasets/data/","version":"v1"})
                    .to_string(),
            ))
            .unwrap();
        assert_eq!(json_response(&app, source).await.0, StatusCode::CREATED);

        let pipeline = Request::builder()
            .method("POST")
            .uri("/api/data-pipelines")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"sourceDatasetId":"ds-warehouse","pipelineName":"\u914d\u7f6e\u8def\u7531\u9a8c\u8bc1","outputName":"\u914d\u7f6e\u8def\u7531\u6d3e\u751f\u96c6","template":"quality-filter"}"#,
            ))
            .unwrap();
        let (status, derived) = json_response(&app, pipeline).await;
        assert_eq!(status, StatusCode::CREATED);
        assert!(derived["draft"]["id"].is_string());
        assert!(derived.get("plannedOutput").is_none());
        let leaked_secret = Request::builder()
            .method("POST")
            .uri("/api/settings/storage-backends")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"name":"\u9519\u8bef\u914d\u7f6e","provider":"s3-compatible","endpoint":"https://storage.example.com","bucket":"leak","secretKey":"plain-text"}"#,
            ))
            .unwrap();
        assert_eq!(
            json_response(&app, leaked_secret).await.0,
            StatusCode::BAD_REQUEST
        );

        let referenced_delete = Request::builder()
            .method("DELETE")
            .uri(format!("/api/settings/storage-backends/{backend_id}"))
            .body(Body::empty())
            .unwrap();
        let (status, error) = json_response(&app, referenced_delete).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(error["error"].as_str().unwrap().contains("dataset"));
    }

    #[tokio::test]
    async fn unreferenced_storage_backend_can_be_deleted() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let create = Request::builder()
            .method("POST")
            .uri("/api/settings/storage-backends")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"name":"\u4e34\u65f6\u5b58\u50a8","provider":"minio","endpoint":"http://127.0.0.1:9000","bucket":"temporary","region":"us-east-1","setDefault":true}"#,
            ))
            .unwrap();
        let (status, created) = json_response(&app, create).await;
        assert_eq!(status, StatusCode::CREATED);
        let backend_id = created["backend"]["id"].as_str().unwrap();

        let delete = Request::builder()
            .method("DELETE")
            .uri(format!("/api/settings/storage-backends/{backend_id}"))
            .body(Body::empty())
            .unwrap();
        let (status, deleted) = json_response(&app, delete).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(deleted["deleted"], true);
        assert_eq!(deleted["wasDefault"], true);
        assert_eq!(deleted["activeStorageSource"], "environment_fallback");

        let delete_again = Request::builder()
            .method("DELETE")
            .uri(format!("/api/settings/storage-backends/{backend_id}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            json_response(&app, delete_again).await.0,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn metadata_database_configuration_exposes_safe_defaults() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let (status, databases) = json_response(
            &app,
            Request::builder()
                .uri("/api/settings/metadata-databases")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(databases["active"]["provider"], "sqlite");
        assert_eq!(
            databases["default"]["sqlitePath"],
            "var/data/openphysicalai.db"
        );

        let unsafe_path = Request::builder()
            .method("POST")
            .uri("/api/settings/metadata-databases")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"name":"\u8d8a\u754c\u8def\u5f84","provider":"sqlite","sqlitePath":"../outside.db"}"#,
            ))
            .unwrap();
        assert_eq!(
            json_response(&app, unsafe_path).await.0,
            StatusCode::BAD_REQUEST
        );
    }

    #[tokio::test]
    async fn kubeconfig_upload_is_stored_outside_sql_as_managed_credential() {
        let config = AppConfig::for_test();
        let credential_dir = config.credential_dir.clone();
        let app = build_app(config).await.unwrap();
        let boundary = "OPA-KUBECONFIG-BOUNDARY";
        let kubeconfig = "apiVersion: v1\nkind: Config\nclusters: []\ncontexts: []\nusers: []\n";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"config.yaml\"\r\nContent-Type: application/yaml\r\n\r\n{kubeconfig}\r\n--{boundary}--\r\n"
        );
        let request = Request::builder()
            .method("POST")
            .uri("/api/resource-credentials/kubeconfig")
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();
        let (status, uploaded) = json_response(&app, request).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(uploaded["contentReturned"], false);
        let credential_ref = uploaded["credentialRef"].as_str().unwrap();
        assert!(credential_ref.starts_with("managed-file://kubeconfig-"));
        let id = credential_ref.trim_start_matches("managed-file://");
        let path = credential_dir.join(format!("{id}.yaml"));
        assert!(path.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(!uploaded.to_string().contains("clusters: []"));

        let resource = Request::builder()
            .method("POST")
            .uri("/api/resources")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({
                    "name":"\u{4e34}\u{65f6} K8s \u{96c6}\u{7fa4}","resourceType":"kubernetes_cluster",
                    "namespace":"default","authMethod":"kubeconfig",
                    "credentialRef":credential_ref
                }))
                .unwrap(),
            ))
            .unwrap();
        let (status, resource) = json_response(&app, resource).await;
        assert_eq!(status, StatusCode::CREATED);
        let resource_id = resource["resource"]["id"].as_str().unwrap();
        let delete = Request::builder()
            .method("DELETE")
            .uri(format!("/api/resources/{resource_id}"))
            .body(Body::empty())
            .unwrap();
        let (status, deleted) = json_response(&app, delete).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(deleted["credentialCleanup"], "removed");
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn resource_center_manages_ssh_kubernetes_and_run_bindings() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let ssh = Request::builder()
            .method("POST")
            .uri("/api/resources")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"name":"\u7b97\u6cd5\u5f00\u53d1\u673a","resourceType":"ssh_machine","host":"10.10.0.8","port":22,"username":"ubuntu","workspaceRoot":"/workspace","authMethod":"ssh_config","credentialRef":""}"#))
            .unwrap();
        let (status, ssh) = json_response(&app, ssh).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(ssh["resource"]["connection"]["type"], "ssh");
        assert_eq!(ssh["resource"]["security"]["secretStoredInSql"], false);
        assert_eq!(ssh["resource"]["capacity"]["source"], "pending_probe");
        assert_eq!(ssh["resource"]["credentialRef"], "ssh-config://default");
        let ssh_id = ssh["resource"]["id"].as_str().unwrap();
        let edit = Request::builder()
            .method("PATCH")
            .uri(format!("/api/resources/{ssh_id}"))
            .header("content-type", "application/json")
            .body(Body::from(r#"{"name":"\u7b97\u6cd5\u5f00\u53d1\u673a A","resourceType":"ssh_machine","host":"10.10.0.9","port":2222,"username":"robot","workspaceRoot":"/opt/workspace","authMethod":"private_key","credentialRef":"env://DEV_MACHINE","manualCapacityOverride":true,"gpuCount":4,"gpuModels":"NVIDIA L40S","cpuCores":64,"memoryGb":256}"#))
            .unwrap();
        let (status, edited) = json_response(&app, edit).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            edited["resource"]["name"],
            "\u{7b97}\u{6cd5}\u{5f00}\u{53d1}\u{673a} A"
        );
        assert_eq!(edited["resource"]["connection"]["host"], "10.10.0.9");
        assert_eq!(edited["resource"]["status"], "\u{5f85}\u{63a2}\u{6d4b}");
        assert_eq!(edited["resource"]["capacity"]["source"], "manual_override");
        assert_eq!(edited["resource"]["capacity"]["gpuCount"], 4);
        assert_eq!(
            edited["resource"]["capacityOverride"]["gpuModel"],
            "NVIDIA L40S"
        );
        assert_eq!(
            edited["resource"]["discovery"]["previousResultInvalidated"],
            true
        );

        let k8s = Request::builder()
            .method("POST")
            .uri("/api/resources")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"name":"\u4eff\u771f\u96c6\u7fa4","resourceType":"kubernetes_cluster","namespace":"openphysicalai","authMethod":"kubeconfig","credentialRef":"env://K8S_CLUSTER"}"#))
            .unwrap();
        let (status, k8s) = json_response(&app, k8s).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(k8s["resource"]["connection"]["context"], "");
        assert_eq!(k8s["resource"]["version"], "K8s · current-context");
        let resource_id = k8s["resource"]["id"].as_str().unwrap();

        let check = Request::builder()
            .method("POST")
            .uri(format!("/api/resources/{resource_id}/check"))
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let (status, checked) = json_response(&app, check).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(checked["report"]["checkMode"], "runtime_probe");
        assert_eq!(checked["report"]["networkProbeExecuted"], false);
        assert!(
            checked["report"]["connectionPreview"]
                .as_str()
                .unwrap()
                .contains("current-context")
        );

        let run = Request::builder()
            .method("POST")
            .uri("/api/runs")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::to_vec(
                    &json!({"name":"\u{8d44}\u{6e90}\u{7ed1}\u{5b9a}\u{6d4b}\u{8bd5}","type":"simulation","resourceId":resource_id}),
                )
                .unwrap(),
            ))
            .unwrap();
        let (status, run) = json_response(&app, run).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(run["run"]["resourceId"], resource_id);
        assert_eq!(
            run["run"]["resourceBinding"]["resourceType"],
            "kubernetes_cluster"
        );

        let leaked = Request::builder()
            .method("POST")
            .uri("/api/resources")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"name":"\u9519\u8bef\u8d44\u6e90","resourceType":"ssh_machine","host":"host","username":"root","credentialRef":"env://BAD","privateKey":"secret"}"#))
            .unwrap();
        assert_eq!(json_response(&app, leaked).await.0, StatusCode::BAD_REQUEST);

        let unsafe_workspace = Request::builder()
            .method("POST")
            .uri("/api/resources")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"name":"\u8d8a\u754c\u5de5\u4f5c\u76ee\u5f55","resourceType":"ssh_machine","host":"host","username":"root","workspaceRoot":"../../tmp"}"#))
            .unwrap();
        assert_eq!(
            json_response(&app, unsafe_workspace).await.0,
            StatusCode::BAD_REQUEST
        );

        let delete = Request::builder()
            .method("DELETE")
            .uri(format!("/api/resources/{resource_id}"))
            .body(Body::empty())
            .unwrap();
        let (status, deleted) = json_response(&app, delete).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(deleted["deleted"], true);
        assert_eq!(deleted["historicalBindingsRetained"], 1);

        let delete_again = Request::builder()
            .method("DELETE")
            .uri(format!("/api/resources/{resource_id}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            json_response(&app, delete_again).await.0,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn legacy_pipeline_creates_only_editable_workflow_draft() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let preview = Request::builder()
            .method("POST")
            .uri("/api/data-pipelines/preview")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"sourceDatasetId":"ds-warehouse","template":"quality-filter"}"#,
            ))
            .unwrap();
        let (status, preview) = json_response(&app, preview).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(preview["preview"]["persisted"], false);
        assert_eq!(preview["preview"]["executed"], false);
        assert!(preview["preview"]["inputEpisodes"].is_null());
        assert!(preview["preview"]["outputEpisodes"].is_null());
        assert_eq!(preview["preview"]["metrics"], json!({}));
        let (_, before_persist) = json_response(
            &app,
            Request::builder()
                .uri("/api/data-pipelines")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert!(before_persist["pipelines"].as_array().unwrap().is_empty());

        let request = Request::builder()
            .method("POST")
            .uri("/api/data-pipelines")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"sourceDatasetId":"ds-warehouse","pipelineName":"\u4ed3\u5e93\u6570\u636e\u8d28\u91cf\u5904\u7406","outputName":"\u5ba4\u5185\u4ed3\u5e93\u884c\u8f66\u7cbe\u9009\u96c6","template":"quality-filter"}"#,
            ))
            .unwrap();
        let (status, result) = json_response(&app, request).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            result["draft"]["binding"]["sourceDatasetId"],
            "ds-warehouse@763132"
        );
        assert!(result.get("run").is_none());
        let (status, listing) = json_response(
            &app,
            Request::builder()
                .uri("/api/data-pipelines")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listing["pipelines"].as_array().unwrap().len(), 0);
        assert_eq!(listing["templates"].as_array().unwrap().len(), 5);
    }

    #[tokio::test]
    async fn data_assistant_turns_natural_language_into_pipeline_draft() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let request = Request::builder()
            .method("POST")
            .uri("/api/assistants/data/chat")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"message":"\u628a\u5ba4\u5185\u4ed3\u5e93\u884c\u8f66\u6309\u5f02\u5e38\u68c0\u6d4b\u548c\u53bb\u91cd\u89c4\u5219\u8f6c\u6362\u4e3a\u7cbe\u9009\u6570\u636e\u96c6","context":{"selectedItem":"Indoor warehouse driving"}}"#,
            ))
            .unwrap();
        let (status, result) = json_response(&app, request).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            result["answer"]["pipelineDraft"]["sourceDatasetId"],
            "ds-warehouse@763132"
        );
        assert_eq!(
            result["answer"]["pipelineDraft"]["template"],
            "quality-filter"
        );
        assert_eq!(
            result["answer"]["pipelineDraft"]["outputName"],
            "\u{7cbe}\u{9009}\u{6570}\u{636e}\u{96c6}"
        );
        assert_eq!(result["answer"]["pipelineDraft"]["persisted"], false);
        assert!(
            result["answer"]["pipelineDraft"]["readerPlan"]["instructions"]
                .as_str()
                .is_some_and(|instructions| !instructions.is_empty())
        );
    }

    #[tokio::test]
    async fn s3_uri_adoption_and_hawor_pipeline_keep_dataset_run_lineage() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let adopt = Request::builder()
            .method("POST")
            .uri("/api/datasets/adopt-uri")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"name":"EgoDemo","sourceUri":"s3://fixture-bucket/fixtures/egocentric/hand-motion/","detail":"\u7b2c\u4e00\u89c6\u89d2\u53cc\u624b\u64cd\u4f5c\u89c6\u9891","scope":"\u5ba4\u5185\u64cd\u4f5c\u4e0e\u624b\u90e8\u59ff\u6001\u4f30\u8ba1","datasetClass":"egocentric_video","nativeFormat":"MP4 + JSON","sampleUnit":"clip","channels":["RGB","Audio"],"howToRead":"\u6309\u76ee\u5f55\u4e2d\u7684\u89c6\u9891\u548c\u540c\u540d JSON \u8bfb\u53d6，\u4ee5\u65f6\u95f4\u6233\u5bf9\u9f50。"}"#))
            .unwrap();
        let (status, adopted) = json_response(&app, adopt).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(adopted["created"], true);
        assert_eq!(adopted["item"]["name"], "EgoDemo");
        assert_eq!(
            adopted["item"]["sourceUri"],
            "s3://fixture-bucket/fixtures/egocentric/hand-motion"
        );
        assert_eq!(adopted["item"].get("provenance").is_none(), true);
        let dataset_id = adopted["item"]["id"].as_str().unwrap().to_string();

        let duplicate = Request::builder()
            .method("POST")
            .uri("/api/datasets/adopt-uri")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"name":"EgoDemo","sourceUri":"s3://fixture-bucket/fixtures/egocentric/hand-motion/"}"#,
            ))
            .unwrap();
        let (status, duplicate) = json_response(&app, duplicate).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(duplicate["created"], false);
        assert_eq!(duplicate["item"]["id"], dataset_id);

        let assistant = Request::builder()
            .method("POST")
            .uri("/api/assistants/data/chat")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"message":"\u5bf9 EgoDemo \u8fdb\u884c\u6570\u636e\u5904\u7406，\u4f7f\u7528 HaWoR \u6a21\u578b\u8fdb\u884c\u624b\u90e8\u59ff\u6001\u4f30\u8ba1"}"#,
            ))
            .unwrap();
        let (status, answer) = json_response(&app, assistant).await;
        assert_eq!(status, StatusCode::OK);
        let draft = &answer["answer"]["pipelineDraft"];
        assert_eq!(
            draft["sourceDatasetId"],
            dataset_model::reference(&adopted["item"])
        );
        assert_eq!(draft["template"], "model-inference");
        assert_eq!(draft["modelSpec"]["name"], "HaWoR");
        assert_eq!(
            draft["resourceRequirements"]["resourceType"],
            "kubernetes_cluster"
        );
        assert_eq!(draft["resourceRequirements"]["gpu"]["count"]["gte"], 1);

        let preview = Request::builder()
            .method("POST")
            .uri("/api/data-pipelines/preview")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(draft).unwrap()))
            .unwrap();
        let (status, previewed) = json_response(&app, preview).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(previewed["preview"]["modelSpec"]["name"], "HaWoR");
        assert_eq!(previewed["preview"]["executed"], false);
        assert_eq!(previewed["preview"]["sampleEpisodes"], json!([]));

        let persist = Request::builder()
            .method("POST")
            .uri("/api/data-pipelines")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({
                    "sourceDatasetId":dataset_id,
                    "pipelineName":draft["pipelineName"],
                    "outputName":draft["outputName"],
                    "template":draft["template"],
                    "rules":draft["rules"],
                    "modelSpec":draft["modelSpec"],
                    "resourceRequirements":draft["resourceRequirements"]
                }))
                .unwrap(),
            ))
            .unwrap();
        let (status, persisted) = json_response(&app, persist).await;
        assert_eq!(status, StatusCode::CREATED);
        let code: Value =
            serde_json::from_str(persisted["draft"]["codeText"].as_str().unwrap()).unwrap();
        assert_eq!(code["legacyRecipe"]["modelSpec"]["name"], "HaWoR");
        assert!(
            code["legacyRecipe"]["modelSpec"]["outputs"]
                .as_array()
                .unwrap()
                .contains(&json!("HandPose3D"))
        );
        assert!(persisted.get("run").is_none());
        assert!(persisted.get("plannedOutput").is_none());
    }

    #[tokio::test]
    async fn resource_assistant_turns_disk_request_into_match_constraints() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let direct_match = Request::builder()
            .method("POST")
            .uri("/api/resources/match")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"resourceType":"ssh_machine","minWorkspaceDiskGiB":500}"#,
            ))
            .unwrap();
        let (status, matched) = json_response(&app, direct_match).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            matched["match"]["constraints"]["workspaceStorage"]["allocatableBytes"]["gte"],
            536_870_912_000_u64
        );

        let request = Request::builder()
            .method("POST")
            .uri("/api/assistants/resource/chat")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"message":"\u9009\u62e9\u4e00\u53f0\u78c1\u76d8\u5927\u4e8e500G\u7684\u5f00\u53d1\u673a\u7528\u4e8e\u6267\u884c\u6570\u636e\u5904\u7406\u4efb\u52a1"}"#,
            ))
            .unwrap();
        let (status, result) = json_response(&app, request).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            result["answer"]["resourceMatch"]["constraints"]["resourceType"],
            "ssh_machine"
        );
        assert_eq!(
            result["answer"]["resourceMatch"]["constraints"]["workspaceStorage"]["allocatableBytes"]
                ["gte"],
            536_870_912_000_u64
        );
        assert_eq!(
            result["answer"]["resourceMatch"]["taskDraft"]["type"],
            "data"
        );
        assert_eq!(result["answer"]["verificationStatus"], "system_matched");
    }

    #[tokio::test]
    async fn five_center_versions_validate_launch_and_keep_lineage() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let create = |center: &str, value: Value| {
            Request::builder()
                .method("POST")
                .uri(format!("/api/centers/{center}/items"))
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&value).unwrap()))
                .unwrap()
        };
        let (_, robot) = json_response(&app, create("asset", json!({"name":"\u{6d4b}\u{8bd5}\u{673a}\u{5668}\u{4eba}","assetType":"robot","nativeFormat":"URDF","sourceUri":"s3://test/assets/robot.urdf","compatibility":["isaac-sim"]}))).await;
        let (_, environment) = json_response(&app, create("asset", json!({"name":"\u{6d4b}\u{8bd5}\u{4ed3}\u{5e93}","assetType":"environment","nativeFormat":"USD","sourceUri":"s3://test/assets/warehouse.usd","compatibility":["isaac-sim"]}))).await;
        let robot_id = robot["item"]["id"].as_str().unwrap();
        let environment_id = environment["item"]["id"].as_str().unwrap();
        let (_, scenario) = json_response(&app, create("scenario", json!({"name":"\u{5ba4}\u{5185}\u{884c}\u{8f66}\u{4efb}\u{52a1}","robotAssetId":robot_id,"environmentAssetId":environment_id,"simulatorId":"isaac-sim","taskType":"navigation","rewardSpec":"\u{5230}\u{8fbe}\u{76ee}\u{6807} +1，\u{78b0}\u{649e} -1","terminationSpec":"\u{6210}\u{529f}、\u{78b0}\u{649e}\u{6216}\u{8d85}\u{65f6}","randomizationSpec":"\u{5149}\u{7167}\u{548c}\u{969c}\u{788d}\u{7269}","observationSpec":"RGB, Depth, State","actionSpec":"linear, angular"}))).await;
        let scenario_id = scenario["item"]["id"].as_str().unwrap();
        let validate_scenario = Request::builder()
            .method("POST")
            .uri(format!(
                "/api/centers/scenario/items/{scenario_id}/actions/validate"
            ))
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let (status, validation) = json_response(&app, validate_scenario).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(validation["report"]["valid"], true);

        let (_, simulation) = json_response(&app, create("simulation", json!({"name":"\u{5ba4}\u{5185}\u{884c}\u{8f66}\u{5408}\u{6210}","scenarioId":scenario_id,"simulatorId":"isaac-sim","episodes":12,"parallelEnvs":2,"outputModalities":["RGB","Depth","State","Action"],"generateDataset":true,"outputDatasetName":"\u{5ba4}\u{5185}\u{884c}\u{8f66}\u{5408}\u{6210}\u{96c6}","runtimeId":""}))).await;
        let simulation_id = simulation["item"]["id"].as_str().unwrap();
        let launch = Request::builder()
            .method("POST")
            .uri(format!(
                "/api/centers/simulation/items/{simulation_id}/actions/launch"
            ))
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let (status, launched) = json_response(&app, launch).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(launched["report"]["valid"], true);
        assert_eq!(launched["run"]["config"]["definitionId"], simulation_id);
        assert_eq!(launched["run"]["config"]["episodes"], 12);
        assert_eq!(launched["plannedOutput"]["state"], "planned");
        assert_eq!(
            launched["plannedOutput"]["provenance"]["simulationDefinitionId"],
            simulation_id
        );

        let (_, training) = json_response(&app, create("training", json!({"name":"PPO \u{5ba4}\u{5185}\u{5bfc}\u{822a}\u{8bad}\u{7ec3}","scenarioId":scenario_id,"trainingMode":"reinforcement_learning","algorithm":"PPO","framework":"PyTorch","codeRef":"git://openphysicalai/train@abc123","containerImage":"registry.local/train@sha256:test","hyperparameters":"learning_rate=3e-4\nbatch_size=256","maxSteps":10000,"checkpointInterval":1000,"seed":42,"outputPolicyName":"AMR \u{5ba4}\u{5185}\u{5bfc}\u{822a}\u{7b56}\u{7565}"}))).await;
        let training_id = training["item"]["id"].as_str().unwrap();
        let launch_training = Request::builder()
            .method("POST")
            .uri(format!(
                "/api/centers/training/items/{training_id}/actions/launch"
            ))
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let (status, trained) = json_response(&app, launch_training).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(trained["report"]["valid"], true);
        assert_eq!(trained["outputPolicy"]["trainingDefinitionId"], training_id);
        assert!(
            trained["outputPolicy"]["checkpointUri"]
                .as_str()
                .is_some_and(|uri| uri.ends_with("/checkpoints/latest"))
        );
        let policy_id = trained["outputPolicy"]["id"].as_str().unwrap().to_string();
        let (status, policies) = json_response(
            &app,
            Request::builder()
                .uri("/api/policies")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(policies["policies"].as_array().unwrap().len(), 1);

        let (_, evaluation) = json_response(&app, create("evaluation", json!({"name":"\u{7b56}\u{7565}\u{51c6}\u{5165}\u{8bc4}\u{6d4b}","policyRef":policy_id,"scenarioId":scenario_id,"metrics":["success_rate","collision_rate"],"thresholdSpec":"success_rate >= 0.9","seeds":3}))).await;
        let evaluation_id = evaluation["item"]["id"].as_str().unwrap();
        let launch_evaluation = Request::builder()
            .method("POST")
            .uri(format!(
                "/api/centers/evaluation/items/{evaluation_id}/actions/launch"
            ))
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let (status, evaluated) = json_response(&app, launch_evaluation).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            evaluated["item"]["reportUri"]
                .as_str()
                .is_some_and(|uri| uri.ends_with("report.json"))
        );

        let delete_referenced_asset = Request::builder()
            .method("DELETE")
            .uri(format!("/api/centers/asset/items/{robot_id}"))
            .body(Body::empty())
            .unwrap();
        let (status, blocked) = json_response(&app, delete_referenced_asset).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(
            blocked["error"]
                .as_str()
                .unwrap()
                .contains("still referenced")
        );
    }

    #[tokio::test]
    async fn run_lifecycle_supports_detail_start_cancel_and_retry() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let create = Request::builder()
            .method("POST")
            .uri("/api/runs")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"name":"\u751f\u547d\u5468\u671f\u6d4b\u8bd5","type":"data","config":{"pipeline":"test"}}"#,
            ))
            .unwrap();
        let (status, created) = json_response(&app, create).await;
        assert_eq!(status, StatusCode::CREATED);
        let run_id = created["run"]["id"].as_str().unwrap().to_string();

        let detail = Request::builder()
            .uri(format!("/api/runs/{run_id}"))
            .body(Body::empty())
            .unwrap();
        let (status, detail) = json_response(&app, detail).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(detail["run"]["status"], "queued");

        let action = |action: &str, id: &str| {
            Request::builder()
                .method("POST")
                .uri(format!("/api/runs/{id}/actions/{action}"))
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap()
        };
        let (start_status, _) = json_response(&app, action("start", &run_id)).await;
        assert_eq!(start_status, StatusCode::CONFLICT);
        let (_, unchanged) = json_response(
            &app,
            Request::builder()
                .uri(format!("/api/runs/{run_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(unchanged["run"]["status"], "queued");
        assert_eq!(unchanged["run"]["execution"]["submitted"], false);
        let (_, cancelled) = json_response(&app, action("cancel", &run_id)).await;
        assert_eq!(cancelled["run"]["status"], "cancelled");
        let (_, retried) = json_response(&app, action("retry", &run_id)).await;
        assert_eq!(retried["run"]["status"], "queued");
        assert_eq!(retried["run"]["retryOf"], run_id);
        assert_eq!(retried["run"]["attempt"], 2);
    }

    #[tokio::test]
    async fn domain_assistant_creates_confirmable_operation_draft() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let request = Request::builder()
            .method("POST")
            .uri("/api/assistants/simulation/chat")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"message":"\u751f\u6210100\u4e2a\u5ba4\u5185\u884c\u8f66Episode\u5e76\u8f93\u51faRGB\u548c\u6df1\u5ea6"}"#,
            ))
            .unwrap();
        let (status, result) = json_response(&app, request).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["answer"]["assistant"], "Simulation Assistant");
        // A capture needs a real runtime; a generic plan must not impersonate executable output.
        assert!(result["answer"]["operationDraft"].is_null());
        assert!(
            result["answer"]["summary"]
                .as_str()
                .unwrap()
                .contains("Configure a MuJoCo runtime")
        );
        let training = Request::builder()
            .method("POST")
            .uri("/api/assistants/training/chat")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"message":"\u4f7f\u7528\u73b0\u6709\u573a\u666f\u521b\u5efa PPO \u5f3a\u5316\u5b66\u4e60\u8bad\u7ec3"}"#,
            ))
            .unwrap();
        let (status, training) = json_response(&app, training).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            training["answer"]["operationDraft"]["objectType"],
            "TrainingDefinition"
        );
        assert_eq!(
            training["answer"]["operationDraft"]["payload"]["algorithm"],
            "PPO"
        );
        let legacy = Request::builder()
            .method("POST")
            .uri("/api/agents/simulation/chat")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"message":"\u65e7\u63a5\u53e3"}"#))
            .unwrap();
        assert_eq!(
            app.clone().oneshot(legacy).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn manual_capacity_override_keeps_detected_storage_dimensions() {
        let detected = json!({
            "source":"system_probe","gpuCount":1,"cpuCores":16,"memoryGb":64,
            "workspaceStorage":{"allocatableBytes":600_u64}
        });
        let override_capacity = json!({
            "source":"manual_override","gpuCount":2,"cpuCores":32,"memoryGb":128
        });
        let effective = effective_capacity(&detected, Some(&override_capacity));
        assert_eq!(effective["gpuCount"], 2);
        assert_eq!(effective["workspaceStorage"]["allocatableBytes"], 600);
    }
}
