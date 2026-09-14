//! Dataset dependencies use authoritative Runs, not a mutable definition's badge.
use crate::{ApiError, AppState, ItemReferences, pipeline_reference_is_blocking};
use serde_json::{Value, json};

pub fn run_uses_dataset(run: &Value, id: &str) -> bool {
    if let Some(snapshot) = run
        .pointer("/config/sourceSnapshot")
        .filter(|v| v["version"].is_string())
    {
        if crate::dataset_model::reference(snapshot) == id {
            return true;
        }
    }
    [
        "/config/sourceDatasetId",
        "/config/datasetId",
        "/config/outputDatasetId",
        "/config/definitionSnapshot/datasetId",
    ]
    .iter()
    .any(|p| run.pointer(p).and_then(Value::as_str) == Some(id))
}

fn record(kind: &str, object: &Value, linked: &[&Value], fallback_status: &str) -> Value {
    let active = linked
        .iter()
        .find(|run| pipeline_reference_is_blocking(run["status"].as_str().unwrap_or("unknown")));
    let blocking =
        active.is_some() || (linked.is_empty() && pipeline_reference_is_blocking(fallback_status));
    let status = active.map(|r| r["status"].clone()).unwrap_or_else(|| {
        if linked.is_empty() {
            json!(fallback_status)
        } else {
            json!("terminal")
        }
    });
    json!({"kind":kind,"kindLabel":if kind == "pipeline" {"Pipeline"} else {"Run / Define"},
        "id":object["id"],"name":object["name"],"status":status,
        "runId":active.map(|r| r["id"].clone()).unwrap_or_else(|| object["runId"].clone()),
        "runIds":linked.iter().map(|r| r["id"].clone()).collect::<Vec<_>>(),
        "role":"Dataset dependent","blocking":blocking,
        "reason":if active.is_some() {"An active run or retry may still read or write this version"}
            else if blocking {"Definitions are not implemented or associated operations are missing and dependency cannot be confirmed as closed"}
            else {"Association is finished, only historical references are kept; rerun must re-select valid input"}})
}

pub async fn collect(state: &AppState, id: &str) -> Result<ItemReferences, ApiError> {
    let runs = state.repository.list("run").await?;
    let mut refs = Vec::new();
    let mut covered = std::collections::HashSet::new();
    for pipeline in state.repository.list("data_pipeline").await? {
        let related: Vec<_> = runs
            .iter()
            .filter(|r| r["config"]["pipelineId"] == pipeline["id"] || r["id"] == pipeline["runId"])
            .collect();
        let linked: Vec<_> = related
            .iter()
            .copied()
            .filter(|r| run_uses_dataset(r, id))
            .collect();
        let direct = pipeline["sourceDatasetId"] == id || pipeline["outputDatasetId"] == id;
        if direct || !linked.is_empty() {
            covered.extend(
                linked
                    .iter()
                    .filter_map(|r| r["id"].as_str())
                    .map(str::to_owned),
            );
            // A reused recipe can have runs over a different input. Its old input
            // is no longer an active dependency if no run references it.
            let fallback = if !related.is_empty() && linked.is_empty() {
                "completed"
            } else {
                pipeline["status"].as_str().unwrap_or("unknown")
            };
            refs.push(record("pipeline", &pipeline, &linked, fallback));
        }
    }
    for center in ["scenario", "simulation", "training", "evaluation"] {
        for definition in state.repository.list_center("item", center).await? {
            if definition["datasetId"] != id {
                continue;
            }
            let linked: Vec<_> = runs
                .iter()
                .filter(|r| {
                    r["config"]["definitionId"] == definition["id"]
                        || r["id"] == definition["runId"]
                })
                .collect();
            covered.extend(
                linked
                    .iter()
                    .filter_map(|r| r["id"].as_str())
                    .map(str::to_owned),
            );
            refs.push(record(center, &definition, &linked, "unexecuted"));
        }
    }
    for run in &runs {
        if run_uses_dataset(run, id) && !covered.contains(run["id"].as_str().unwrap_or("")) {
            refs.push(record("run", run, &[run], "unknown"));
        }
    }
    let (blocking, historical) = refs.into_iter().partition(|r| r["blocking"] == true);
    Ok(ItemReferences {
        blocking,
        historical,
    })
}

pub async fn validate_inputs(state: &AppState, config: &Value) -> Result<(), ApiError> {
    for key in ["sourceDatasetId", "datasetId"] {
        if let Some(id) = config[key].as_str().filter(|s| !s.is_empty()) {
            let item = state
                .repository
                .find_in_center(id, "item", "data")
                .await?
                .ok_or_else(|| {
                    ApiError::conflict(format!("Enter the data set {id} has been deleted or does not exist. Please re-belt and run"))
                })?;
            if item["lifecycle"] == "archived" {
                return Err(ApiError::conflict("Input data set archived"));
            }
        }
    }
    Ok(())
}

pub async fn freeze_inputs(state: &AppState, config: &mut Value) -> Result<(), ApiError> {
    validate_inputs(state, config).await?;
    for key in ["sourceDatasetId", "datasetId"] {
        if let Some(id) = config[key].as_str().filter(|s| !s.is_empty()) {
            let item = state
                .repository
                .find_in_center(id, "item", "data")
                .await?
                .ok_or_else(|| ApiError::conflict("Input version does not exist"))?;
            config[key] = json!(crate::dataset_model::reference(&item));
        }
    }
    Ok(())
}
