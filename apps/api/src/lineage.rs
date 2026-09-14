//! Version-precise lineage, with local run evidence and deletion protection.
//! Imported provenance is a declaration, never proof of a successful transformation.
use super::*;
use axum::extract::Query;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(crate) fn is_read_verified(run: &Value) -> bool {
    run["status"] == "completed"
        && run["execution"]["mode"] == "remote"
        && run["execution"]["resultValidation"]["passed"] == true
        && run["config"]["sourceSnapshot"]["id"].is_string()
        && run["config"]["sourceSnapshot"]["version"].is_string()
        && run["config"]["sourceDatasetId"]
            == dataset_model::reference(&run["config"]["sourceSnapshot"])
        && matches!(
            run["config"]["executor"]["task"].as_str(),
            Some("dataset-inspect" | "dataset-access-check")
        )
}

fn publishes_dataset(task: &Value) -> bool {
    indoor::is_capture_task(task) || task == dataset_preparation::TASK
}

pub(crate) fn is_publication_verified(run: &Value) -> bool {
    run["status"] == "completed"
        && publishes_dataset(&run["config"]["executor"]["task"])
        && run["execution"]["resultValidation"]["passed"] == true
        && run["publication"]["sha256Verified"] == true
        && run["publication"]["datasetRef"].is_string()
        && run["publication"]["datasetRef"] == run["config"]["outputDatasetId"]
        && (run["config"]["executor"]["task"] != dataset_preparation::TASK
            || run["publication"]["officialLoaderVerified"] == true)
}

pub(crate) fn dataset_node(value: &Value) -> Value {
    let p = value
        .get("provenance")
        .or_else(|| value.get("lineage"))
        .cloned()
        .unwrap_or(json!({}));
    json!({"id":if value["kind"]=="dataset" {value["id"].clone()} else {json!(crate::dataset_model::reference(value))},"datasetId":value["datasetId"].as_str().unwrap_or(value["id"].as_str().unwrap_or_default()),"kind":"dataset","name":value["name"],"version":value["version"],
        "deleted":value["deleted"] == true,
        "deletedAt":value["deletedAt"],"contentIdentity":"not_verified",
        "provenance":{"parentDatasetId":p["parentDatasetId"],"operation":p["operation"],"pipelineRunId":p["pipelineRunId"],"simulationRunId":p["simulationRunId"]}})
}

async fn node(state: &AppState, id: &str, include_provenance: bool) -> Result<Value, ApiError> {
    if let Some(mut value) = state.repository.find_in_center(id, "item", "data").await? {
        if include_provenance {
            value["provenance"] = state.repository.dataset_provenance(&value).await?;
        }
        return Ok(dataset_node(&value));
    }
    if let Some(mut value) = state.repository.deleted_dataset(id).await? {
        if include_provenance {
            if let Some(services) = &state.repository.record_services {
                let key = value["id"].as_str().unwrap_or_default();
                if let Some(relation) = services.lineage()?.relations(false).await?.get(key) {
                    value["provenance"] = relation["provenance"].clone();
                }
            }
        }
        return Ok(value);
    }
    if state.repository.record_services.is_none() && !id.contains('@') {
        let mut matches: Vec<_> = state
            .repository
            .list("dataset_tombstone")
            .await?
            .into_iter()
            .filter(|value| value["datasetId"] == id)
            .collect();
        if matches.len() > 1 {
            return Err(ApiError::bad_request(
                "This data set has several historical versions, please specify id + version",
            ));
        }
        if let Some(value) = matches.pop() {
            return Ok(value);
        }
    }
    Ok(json!({"id":id,"kind":"dataset","name":id,"missing":true,"deleted":false,"provenance":{}}))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphQuery {
    pub depth: Option<usize>,
    pub include_planned: Option<bool>,
    pub run_offset: Option<i64>,
}

pub(crate) async fn graph(
    state: &AppState,
    id: &str,
    query: &GraphQuery,
) -> Result<Value, ApiError> {
    let depth = query.depth.unwrap_or(2);
    let offset = query.run_offset.unwrap_or(0);
    if !(1..=5).contains(&depth) || !(0..=100_000).contains(&offset) {
        return Err(ApiError::bad_request(
            "The depth must be 1 to 5, runofset must be 0 to 100,000.",
        ));
    }
    if let Some(services) = &state.repository.record_services {
        services.lineage()?;
    }
    let root = node(state, id, true).await?;
    let canonical_id = root["id"].as_str().unwrap_or(id).to_owned();
    let id = canonical_id.as_str();
    if root["missing"] == true {
        return Err(ApiError::not_found(
            "No version of the data set or history of blood",
        ));
    }
    let planned = query.include_planned.unwrap_or(true);
    let mut nodes = BTreeMap::from([(id.to_string(), root)]);
    let mut edges = BTreeMap::new();
    let mut queue = VecDeque::from([(id.to_string(), 0)]);
    let mut visited = BTreeSet::new();
    let mut truncated = false;
    while let Some((current, level)) = queue.pop_front() {
        if !visited.insert(current.clone()) || level >= depth {
            continue;
        }
        let current_node = nodes[&current].clone();
        let mut children = state.repository.lineage_children(&current, 101).await?;
        if children.len() > 100 {
            truncated = true;
            children.truncate(100);
        }
        let mut relations: Vec<(String, Value)> = children
            .into_iter()
            .map(|child| (current.clone(), dataset_node(&child)))
            .collect();
        if let Some(parent) = current_node["provenance"]["parentDatasetId"].as_str() {
            relations.push((parent.into(), current_node.clone()));
        }
        for (parent, child) in relations {
            let Some(child_id) = child["id"].as_str() else {
                continue;
            };
            let metadata = child["provenance"]["operation"] == "metadata_revision";
            let producer_id = child["provenance"]["pipelineRunId"]
                .as_str()
                .or(child["provenance"]["simulationRunId"].as_str());
            let verified = if let Some(run_id) = producer_id {
                state.repository.find(run_id).await?.is_some_and(|run| {
                    is_publication_verified(&run)
                        && run["publication"]["datasetRef"] == child_id
                        && run["config"]["sourceDatasetId"] == parent
                        && dataset_model::reference(&run["config"]["sourceSnapshot"]) == parent
                })
            } else {
                false
            };
            let evidence = if metadata {
                "metadata_revision"
            } else if verified {
                "verified_publication"
            } else {
                "planned"
            };
            if !metadata && !verified && !planned {
                continue;
            }
            let needed = usize::from(!nodes.contains_key(&parent))
                + usize::from(!nodes.contains_key(child_id));
            if nodes.len() + needed > 100 {
                truncated = true;
                continue;
            }
            if !nodes.contains_key(&parent) {
                nodes.insert(parent.clone(), node(state, &parent, true).await?);
            }
            nodes.insert(child_id.to_string(), child.clone());
            edges.insert(format!("{parent}:{child_id}"),json!({"from":parent,"to":child_id,"kind":evidence,
                "label":if metadata {"Metadata revision Non-replicate raw data"} else if verified {"Verified transformation & publication"} else {"Statement / Planned outputs"},
                "runId":child["provenance"]["pipelineRunId"].as_str().or(child["provenance"]["simulationRunId"].as_str())}));
            if parent != current {
                queue.push_back((parent, level + 1));
            }
            if child_id != current {
                queue.push_back((child_id.to_string(), level + 1));
            }
        }
    }
    let runs = state.repository.lineage_runs(id, 31, offset).await?;
    let has_more_runs = runs.len() > 30;
    let runs: Vec<_> = runs.into_iter().take(30).map(|run| json!({
        "id":run["id"],"name":run["name"],"status":run["status"],"createdAt":run["createdAt"],
        "sourceVersionId":run["config"]["sourceDatasetId"].as_str().or(run["config"]["sourceSnapshot"]["id"].as_str()),
        "outputVersionId":run["config"]["outputDatasetId"],"workflowRunId":run["config"]["workflowRunId"],
        "definitionId":run["config"]["workflowDefinitionId"].as_str().or(run["config"]["pipelineId"].as_str()),
        "operator":run["config"]["executor"]["task"],"role":if is_publication_verified(&run) {"verified_publication"} else if is_read_verified(&run) {"verified_read"} else {"binding_only"},
        "outputPublished":is_publication_verified(&run),"publicationVerifiedAt":run["publication"]["verifiedAt"],"codeSha256":run["config"]["workflowCodeSha256"],"bundleDigest":run["execution"]["spec"]["bundleDigest"]
    })).collect();
    Ok(
        json!({"rootId":id,"nodes":nodes.into_values().collect::<Vec<_>>(),"edges":edges.into_values().collect::<Vec<_>>(),
        "runs":runs,"nextRunOffset":if has_more_runs {Some(offset+30)} else {None},"truncated":truncated,"depth":depth,"includePlanned":planned,
        "source":if state.repository.record_services.is_some() {"openlineage"} else {"platform_sql"},"generatedAt":Utc::now().to_rfc3339(),
        "notice":"The statement does not represent the real output; the operational evidence is published after a limited reading and validation. The release of the verification is historical evidence, and the object path is the same and does not guarantee that the current content remains the same."}),
    )
}

pub(crate) async fn get_graph(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<GraphQuery>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(graph(&state, &id, &query).await?))
}

pub(crate) async fn get_impact(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let version = node(&state, &id, false).await?;
    if version["missing"] == true {
        return Err(ApiError::not_found("Dataset does not exist"));
    }
    let refs = dataset_references::collect(&state, version["id"].as_str().unwrap_or(&id)).await?;
    Ok(Json(
        json!({"datasetId":id,"deleted":version["deleted"] == true,"canDelete":version["deleted"] != true && refs.blocking.is_empty(),"blocking":refs.blocking,"historical":refs.historical,
        "source":"platform_sql","notice":"Delete the decision to rely on Platform activities only and not Marquez; closed operations and blood history do not block deletion."}),
    ))
}
