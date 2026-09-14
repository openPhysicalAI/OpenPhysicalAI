//! Assistant-runtime policy is configuration, not a credential store or an
//! arbitrary remote-code bridge. Domain assistants resolve their effective
//! policy from this single platform setting.
use super::*;
use crate::platform_settings::Setting;

const ID: &str = "setting-assistant-runtime";
const CENTERS: [&str; 8] = [
    "data",
    "asset",
    "scenario",
    "simulation",
    "training",
    "evaluation",
    "resource",
    "settings",
];

fn default_profiles() -> Value {
    json!({
        "data":{"systemPrompt":"Understands the dataset card, object storage evidence, Episode structure and processing blood; no time synchronization or coordinate synonyms should be assumed. Use /api/workflows/catalog real templates and algorithms. Manuals and assistants share /api/workflows/drafts: update the draft variable code with an external review, save unmovable versions after validation, create and confirm a test run again; preserve old snapshots, logs and results from failure or from completing the new revise draft, and keep old snapshots, logs and results.","skills":["dataset-card","episode-preview","pipeline-code-review","pipeline-iteration"],"contextScopes":["dataset_card","storage_evidence","selected_version","workflow_code","operator_catalog","workflow_draft","run_evidence","recent_turns"]},
        "asset":{"systemPrompt":"The robots, scenes and three-dimensional asset versions are analysed to check the compatibility of formats, coordinates, units and simulators.","skills":["asset-inspection","dependency-review"],"contextScopes":["asset_version","dependencies","simulator_catalog"]},
        "scenario":{"systemPrompt":"The portfolio has locked the asset version, clearly observing, moving, rewarding, terminating conditions and randomizing borders.","skills":["scene-composition","task-spec-review"],"contextScopes":["scenario_version","asset_versions","dataset_reference"]},
        "simulation":{"systemPrompt":"Planning for auditable simulation definitions and synthetic data outputs; small-scale validation before expansion in parallel.","skills":["simulator-selection","synthetic-data-planning"],"contextScopes":["simulation_definition","scenario_version","resource_summary"]},
        "training":{"systemPrompt":"Lock input, code, mirror and resource version, first creating a replicable baseline.","skills":["experiment-planning","resource-matching"],"contextScopes":["training_definition","dataset_versions","resource_summary"]},
        "evaluation":{"systemPrompt":"Coverage criteria, disturbance and regression assessment, retroactive loss attribution of output and access recommendations.","skills":["evaluation-design","failure-analysis"],"contextScopes":["evaluation_definition","policy_versions","dataset_versions"]},
        "resource":{"systemPrompt":"Only the latest detection and clear specifications match the calculation and storage of the resource, without speculation on capacity or voucher status.","skills":["resource-matching","capacity-review"],"contextScopes":["resource_inventory","resource_observations","task_requirements"]},
        "settings":{"systemPrompt":"Planning storage, metadata and running-time configuration of assistants; vouchers only appear as references.","skills":["configuration-review"],"contextScopes":["storage_backends","metadata_database","runtime_configuration"]}
    })
}

fn defaults() -> Value {
    json!({
        "id":ID,
        "provider":"builtin",
        "runtimeName":"Built-in assistant",
        "endpoint":"",
        "credentialRef":"",
        "model":"",
        "profiles":default_profiles(),
        "source":"default",
        "remoteExecutionImplemented":false,
        "sessionProvider":"builtin"
    })
}

pub(crate) async fn current(state: &AppState) -> Result<Value, ApiError> {
    let mut value = state
        .repository
        .platform_setting(Setting::AssistantRuntime)
        .await?
        .unwrap_or_else(defaults);
    if !value["profiles"].is_object() {
        value["profiles"] = default_profiles();
    }
    value["sessionProvider"] = json!("builtin");
    value["source"] = json!(if value["updatedAt"].is_string() {
        "platform_configuration"
    } else {
        "default"
    });
    Ok(value)
}

pub(crate) fn effective(config: &Value, center_id: &str) -> Value {
    let profile = config
        .pointer(&format!("/profiles/{center_id}"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    json!({
        "provider":config["provider"], "runtimeName":config["runtimeName"], "model":config["model"],
        "systemPrompt":profile["systemPrompt"], "skills":profile["skills"], "contextScopes":profile["contextScopes"],
        "remoteExecutionImplemented":config["remoteExecutionImplemented"], "sessionProvider":config["sessionProvider"]
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AssistantRuntimeInput {
    provider: String,
    runtime_name: String,
    endpoint: String,
    credential_ref: String,
    model: String,
    profiles: Value,
}

fn valid_text(value: &str, max: usize) -> bool {
    !value.contains(['\0', '\r']) && value.chars().count() <= max
}

fn validate_profiles(profiles: &Value) -> Result<(), ApiError> {
    let Some(map) = profiles.as_object() else {
        return Err(ApiError::bad_request(
            "Field Assistant must be configured to the object",
        ));
    };
    for center in CENTERS {
        let Some(profile) = map.get(center) else {
            return Err(ApiError::bad_request(
                "Each field assistant must be configured",
            ));
        };
        if !valid_text(profile["systemPrompt"].as_str().unwrap_or_default(), 4000)
            || !profile["skills"].as_array().is_some_and(|values| {
                values.len() <= 16
                    && values
                        .iter()
                        .all(|v| valid_text(v.as_str().unwrap_or_default(), 120))
            })
            || !profile["contextScopes"].as_array().is_some_and(|values| {
                values.len() <= 16
                    && values
                        .iter()
                        .all(|v| valid_text(v.as_str().unwrap_or_default(), 120))
            })
        {
            return Err(ApiError::bad_request(
                "Field hint, Skills, or context range does not match the limit",
            ));
        }
    }
    Ok(())
}

pub(crate) async fn get(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(current(&state).await?))
}

pub(crate) async fn configure(
    State(state): State<Arc<AppState>>,
    Json(input): Json<AssistantRuntimeInput>,
) -> Result<Json<Value>, ApiError> {
    if !matches!(
        input.provider.as_str(),
        "builtin" | "codex" | "online_openai_compatible"
    ) || !valid_text(&input.runtime_name, 80)
        || !valid_text(&input.model, 160)
        || !valid_text(&input.endpoint, 512)
        || !valid_text(&input.credential_ref, 160)
    {
        return Err(ApiError::bad_request(
            "Parameters for assistant running do not match limit",
        ));
    }
    if input.provider == "online_openai_compatible" {
        let parsed = Url::parse(&input.endpoint).map_err(|_| {
            ApiError::bad_request("Online assistant needs effective HTTPS Endpoint")
        })?;
        if parsed.scheme() != "https"
            || input.credential_ref.is_empty()
            || !input.credential_ref.starts_with("env://")
        {
            return Err(ApiError::bad_request(
                "Online assistant only accepts HTTPS Endpoint and env:// voucher references; API Key cannot be submitted",
            ));
        }
    } else if !input.endpoint.is_empty() || !input.credential_ref.is_empty() {
        return Err(ApiError::bad_request(
            "Endpoint or voucher references are not accepted while running either the built-in or the Codex",
        ));
    }
    validate_profiles(&input.profiles)?;
    let value = json!({"id":ID,"provider":input.provider,"runtimeName":input.runtime_name,"endpoint":input.endpoint,"credentialRef":input.credential_ref,"model":input.model,"profiles":input.profiles,"updatedAt":Utc::now().to_rfc3339(),"remoteExecutionImplemented":false});
    state
        .repository
        .save_platform_setting(Setting::AssistantRuntime, &value)
        .await?;
    Ok(Json(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_domain_has_a_constrained_default_profile() {
        let value = defaults();
        validate_profiles(&value["profiles"]).unwrap();
        assert_eq!(value["provider"], "builtin");
        assert_eq!(effective(&value, "data")["skills"][0], "dataset-card");
    }

    #[test]
    fn profile_validation_rejects_missing_domain() {
        assert!(validate_profiles(&json!({"data":{}})).is_err());
    }
}
