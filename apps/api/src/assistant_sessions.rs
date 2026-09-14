//! Domain HTTP adapter. The Agent owns the transcript; this module resolves business bindings.
use crate::{
    ApiError, AppState, assistant_agent::AssistantAgent, assistant_chat_with_history, domain,
};
use anyhow::Context;
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

fn check_center(center: &str) -> Result<(), ApiError> {
    if center == "settings" || domain::center(center).is_some() {
        Ok(())
    } else {
        Err(ApiError::not_found("Unknown Module Assistant"))
    }
}

/// Names are display-only. Resolve every explicit ID/version, never silently fall back.
pub async fn resolve_context(state: &AppState, body: &mut Value) -> Result<Vec<Value>, ApiError> {
    if !body.is_object() || body.get("context").is_some_and(|c| !c.is_object()) {
        return Err(ApiError::bad_request(
            "Message and context must be a JSON object",
        ));
    }
    let raw = body
        .pointer("/context/references")
        .cloned()
        .unwrap_or(json!([]));
    let refs = raw
        .as_array()
        .ok_or_else(|| ApiError::bad_request("References have to group"))?;
    if refs.len() > 8 {
        return Err(ApiError::bad_request(
            "Maximum 8 data set versions per reference",
        ));
    }
    let mut resolved = Vec::new();
    for reference in refs {
        if reference["kind"] != "dataset" {
            return Err(ApiError::bad_request(
                "Only structured references of the dataset type are supported for the time being",
            ));
        }
        let id = reference["id"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| ApiError::bad_request("Quote missing dataset ID"))?;
        let version = reference["version"].as_str().filter(|v| !v.is_empty());
        let key = version
            .map(|v| crate::dataset_model::reference_parts(id, v))
            .unwrap_or_else(|| id.to_string());
        let dataset = state
            .repository
            .find_in_center(&key, "item", "data")
            .await?
            .ok_or_else(|| {
                ApiError::conflict(format!(
                    "The reference data set {id} has been deleted, re-select the version"
                ))
            })?;
        if version.is_some_and(|v| dataset["version"] != v) {
            return Err(ApiError::conflict(format!(
                "The {id} version of the data set has been changed, rereferenced"
            )));
        }
        let canonical = json!({"kind":"dataset","id":dataset["id"],"version":dataset["version"],"name":dataset["name"]});
        if !resolved.contains(&canonical) {
            resolved.push(canonical);
        }
    }
    if !body["context"].is_object() {
        body["context"] = json!({});
    }
    body["context"]["references"] = json!(resolved);
    if resolved.len() == 1 {
        body["context"]["selectedItemId"] = json!(crate::dataset_model::reference(&resolved[0]));
        body["context"]["selectedItem"] = resolved[0]["name"].clone();
    }
    Ok(resolved)
}

#[derive(Deserialize)]
pub struct Page {
    #[serde(default)]
    offset: u32,
}

fn agent(state: &AppState) -> Result<&AssistantAgent, ApiError> {
    Ok(state
        .repository
        .assistant_agent
        .as_deref()
        .context("Built-in Agent unavailable")?)
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    Path(center): Path<String>,
    Query(page): Query<Page>,
) -> Result<Json<Value>, ApiError> {
    check_center(&center)?;
    let mut rows = agent(&state)?.list(&center, page.offset as usize, 21)?;
    let sessions = rows.as_array_mut().context("Invalid Agent session list")?;
    let next = if sessions.len() > 20 {
        sessions.pop();
        Some(page.offset.saturating_add(20))
    } else {
        None
    };
    Ok(Json(json!({"sessions":sessions,"nextOffset":next})))
}

pub async fn create(
    State(state): State<Arc<AppState>>,
    Path(center): Path<String>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    check_center(&center)?;
    let session = agent(&state)?.create(&center)?;
    Ok((StatusCode::CREATED, Json(json!({"session":session}))))
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    Path((center, id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    check_center(&center)?;
    let session = agent(&state)?
        .resume(&center, &id)?
        .ok_or_else(|| ApiError::not_found("Session under this module does not exist"))?;
    Ok(Json(json!({"session":session})))
}

pub async fn send(
    State(state): State<Arc<AppState>>,
    Path((center, id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    check_center(&center)?;
    let response = agent(&state)?
        .send(&center, &id, body, |request| {
            plan_turn(state.clone(), center.clone(), request)
        })
        .await?;
    Ok(Json(response))
}

async fn plan_turn(
    state: Arc<AppState>,
    center: String,
    mut request: Value,
) -> Result<(Value, Value), ApiError> {
    let selected = if center != "data" {
        if let Some(id) = request["context"]["selectedItemId"].as_str() {
            Some(
                state
                    .repository
                    .find_in_center(id, "item", &center)
                    .await?
                    .ok_or_else(|| {
                        ApiError::conflict(
                            "The context object of the current module has been deleted, re-select",
                        )
                    })?,
            )
        } else {
            None
        }
    } else {
        None
    };
    let references = resolve_context(&state, &mut request).await?;
    let workflow = crate::assistant_workflows::resolve(&state, &request["context"]).await?;
    if workflow.is_some() && center != "data" {
        return Err(ApiError::bad_request("Pipeline. Use DataPilot"));
    }
    let references: Vec<_> = references.into_iter().map(|reference| {
        json!({"kind":"dataset","id":reference["id"],"version":reference["version"]})
    }).collect();
    let mut binding = json!({"references":references});
    if let Some(draft) = workflow {
        binding["workflowDraftId"] = draft["id"].clone();
    }
    request["context"] = binding.clone();
    if let Some(item) = selected {
        binding["selectedItemId"] = item["id"].clone();
        request["context"]["selectedItemId"] = item["id"].clone();
        request["context"]["selectedItem"] = item["name"].clone();
    }
    let Json(result) =
        assistant_chat_with_history(State(state), Path(center), Json(request)).await?;
    Ok((result["answer"].clone(), binding))
}
