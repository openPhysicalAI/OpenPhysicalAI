//! Persist approved built-in runtime images; never accept commands from chat or datasets.
use super::*;
use crate::platform_settings::Setting;
const ID: &str = "setting-execution-runtime";

pub(crate) fn pinned_image(image: &str) -> bool {
    let Some((repository, digest)) = image.split_once("@sha256:") else {
        return false;
    };
    image.len() <= 512
        && repository
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && repository
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
        && digest.len() == 64
        && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) async fn current(state: &AppState) -> Result<Value, ApiError> {
    if let Some(mut value) = state
        .repository
        .platform_setting(Setting::ExecutionRuntime)
        .await?
    {
        value["source"] = json!("platform_configuration");
        return Ok(value);
    }
    Ok(
        json!({"workerImage":std::env::var("OPA_EXECUTOR_IMAGE").unwrap_or_else(|_|"python:3.11-slim".into()),
        "haworImage":std::env::var("OPA_HAWOR_IMAGE").unwrap_or_default(),"source":"environment_or_default",
        "verified":false,"inferenceImplemented":false}),
    )
}

pub(crate) async fn get(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(current(&state).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RuntimeInput {
    worker_image: String,
    hawor_image: String,
}

pub(crate) async fn configure(
    State(state): State<Arc<AppState>>,
    Json(input): Json<RuntimeInput>,
) -> Result<Json<Value>, ApiError> {
    if !pinned_image(&input.worker_image)
        || (!input.hawor_image.is_empty() && !pinned_image(&input.hawor_image))
    {
        return Err(ApiError::bad_request(
            "The mirror must be a complete repository address @sha256:64 bit summary; HaWoR mirror can be left empty. No vouchers or commands can be filled in here",
        ));
    }
    let value = json!({"id":ID,"workerImage":input.worker_image,"haworImage":input.hawor_image,
        "updatedAt":Utc::now().to_rfc3339(),"verified":false,"inferenceImplemented":false});
    state
        .repository
        .save_platform_setting(Setting::ExecutionRuntime, &value)
        .await?;
    Ok(Json(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_immutable_image_and_never_accepts_commands() {
        assert!(pinned_image(&format!(
            "registry/team/image@sha256:{}",
            "a".repeat(64)
        )));
        for image in [
            "python:latest",
            "$(command)@sha256:a",
            "-image@sha256:a",
            "image@sha256:short",
        ] {
            assert!(!pinned_image(image));
        }
    }
}
