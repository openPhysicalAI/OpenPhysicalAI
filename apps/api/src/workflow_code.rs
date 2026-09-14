//! Executable, bounded DAG language. Descriptions are documentation, never instructions.
use super::*;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pipeline {
    pub api_version: String,
    pub name: String,
    pub input: Input,
    pub max_parallelism: usize,
    pub nodes: Vec<Node>,
    pub outputs: BTreeMap<String, String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub dataset: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: String,
    pub operator: String,
    pub needs: Vec<String>,
    pub parameters: BTreeMap<String, Value>,
}

pub fn digest(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

pub fn template() -> Value {
    json!({"apiVersion":"openphysicalai.pipeline/v1","name":"Operation Environment Validation",
        "input":{"dataset":"DatasetVersion"},"maxParallelism":1,
        "nodes":[{"id":"environment","operator":"runtime-check@1","needs":[],"parameters":{"timeoutSeconds":30}}],
        "outputs":{"environment":"environment.report"}})
}

/// A bounded, audited compound operator. Its constituent stages are not arbitrary DAG nodes.
pub fn preparation_template() -> Value {
    json!({"apiVersion":"openphysicalai.pipeline/v1","name":"LeRobot training-set preparation",
        "input":{"dataset":"DatasetVersion"},"maxParallelism":1,
        "nodes":[{"id":"prepare","operator":"lerobot-prepare@1","needs":[],
            "parameters":{"episodeIndices":[10,11,12,13],"excludeEpisodes":[],"seed":42}}],
        "outputs":{"trainingSet":"prepare.report"}})
}

pub fn is_preparation(code: &Pipeline) -> bool {
    code.nodes
        .iter()
        .any(|node| node.operator == "lerobot-prepare@1")
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn config(node: &Node) -> Value {
    let mut config = serde_json::to_value(&node.parameters).expect("JSON parameters");
    config["task"] = json!(node.operator.split('@').next().unwrap_or_default());
    config
}

pub fn compile(value: &Value) -> Result<(Pipeline, Value), ApiError> {
    if value.to_string().len() > 64 * 1024 {
        return Err(ApiError::bad_request("Pipeline code maximum 64 KiB"));
    }
    let code: Pipeline = serde_json::from_value(value.clone()).map_err(|error| {
        ApiError::bad_request(format!(
            "Pipeline must be complete with JSON DAG code: {error}"
        ))
    })?;
    if code.api_version != "openphysicalai.pipeline/v1"
        || code.name.trim().is_empty()
        || code.name.chars().count() > 120
        || code.input.dataset != "DatasetVersion"
        || !(1..=4).contains(&code.max_parallelism)
        || !(1..=16).contains(&code.nodes.len())
        || code.outputs.is_empty()
        || code.outputs.len() > 16
    {
        return Err(ApiError::bad_request(
            "Requires valid name, v1 language, DatasetVersion input, 1-16 nodes, 1-4 parallelity and report output",
        ));
    }
    let mut ids = HashSet::new();
    for node in &code.nodes {
        if !identifier(&node.id) || !ids.insert(node.id.as_str()) {
            return Err(ApiError::bad_request(
                "Node ID must be unique and can only contain letters, numbers, underlineds or short lines",
            ));
        }
        let (id, version) = node.operator.split_once('@').ok_or_else(|| {
            ApiError::bad_request(
                "The algorithm must specify the exact version, e. g. runtime-check@1",
            )
        })?;
        let operator = operators::find(id).map_err(|_| {
            ApiError::bad_request(format!(
                "Algorithm {} has not been achieved; language description cannot replace executable code",
                node.operator
            ))
        })?;
        if operator["version"] != version {
            return Err(ApiError::bad_request(format!(
                "Algorithm {} version not available",
                node.operator
            )));
        }
        if operator["domain"] == "simulation" {
            return Err(ApiError::bad_request(
                "Simulation algorithms need to run environment binding, please create from the emulation centre; current data DAG does not support this type of input",
            ));
        }
        if operator["domain"] == "data_preparation" {
            if node.operator != "lerobot-prepare@1"
                || code.nodes.len() != 1
                || code.max_parallelism != 1
                || !node.needs.is_empty()
            {
                return Err(ApiError::bad_request(
                    "LeRobot is prepared to be a single node compound Pipeline; it is not supported to be combined with other conversion nodes at this time",
                ));
            }
            dataset_preparation::validate_parameters(
                &serde_json::to_value(&node.parameters).unwrap(),
            )?;
            continue;
        }
        if node
            .parameters
            .keys()
            .any(|k| !["timeoutSeconds", "delaySeconds"].contains(&k.as_str()))
        {
            return Err(ApiError::bad_request(
                "Parameters can only be timeoutSeconds / delaySeconds; any scripts, commands and mirrors are not enforceable",
            ));
        }
        executor::validate_config(&config(node))
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
    }
    for node in &code.nodes {
        let unique: HashSet<_> = node.needs.iter().collect();
        if unique.len() != node.needs.len()
            || node
                .needs
                .iter()
                .any(|dep| !ids.contains(dep.as_str()) || dep == &node.id)
        {
            return Err(ApiError::bad_request(
                "Reliance on the existence of duplicates, self-references or non-existent nodes",
            ));
        }
    }
    let mut order = Vec::new();
    while order.len() < code.nodes.len() {
        let ready: Vec<_> = code
            .nodes
            .iter()
            .filter(|node| {
                !order.contains(&node.id) && node.needs.iter().all(|dep| order.contains(dep))
            })
            .map(|node| node.id.clone())
            .collect();
        if ready.is_empty() {
            return Err(ApiError::bad_request(
                "Pipeline relies on rings and cannot be executed",
            ));
        }
        order.extend(ready);
    }
    for (name, reference) in &code.outputs {
        let id = reference.strip_suffix(".report").unwrap_or_default();
        if !identifier(name) || !ids.contains(id) {
            return Err(ApiError::bad_request(
                "Output can only refer to a report with a defined node: nodeId.report",
            ));
        }
    }
    let canonical = serde_json::to_value(&code).expect("serializable code");
    let prepares = is_preparation(&code);
    let result = json!({"valid":true,"code":canonical,"codeSha256":digest(&canonical),
        "bundleDigest":executor::bundle_digest(),"order":order,"nodeCount":code.nodes.len(),
        "outputKind":if prepares {"training_dataset"} else {"diagnostic"},"publishesDataset":false,
        "supportsDatasetPublication":prepares,
        "notice":if prepares {"Code validation is passed; the source object, operating environment and output contract are frozen while running. The quality check, cleansing, splitting, exporting and official Loader validation still requires a visible release of the data set."} else {"The code contract is validated; the resource, input access and mirror are verified when the operation is created, and the remote success is based on the report. The diagnostic algorithm only generates the report."}});
    Ok((code, result))
}
