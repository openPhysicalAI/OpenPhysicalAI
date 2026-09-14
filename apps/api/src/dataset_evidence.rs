//! Trusted, bounded observations are separate from user-editable dataset descriptions.
use super::*;
use sha2::{Digest, Sha256};

pub(crate) fn source_identity(source: &Value, storage: Option<&ObjectStorageConfig>) -> String {
    hex::encode(Sha256::digest(format!(
        "{}:{}:{}:{}:{}",
        source["id"],
        source["version"],
        source["sourceUri"],
        source["storageBackendId"],
        storage
            .map(|s| s.evidence_fingerprint())
            .unwrap_or_default()
    )))
}

pub(crate) fn classify(report: &Value) -> (&'static str, &'static str) {
    match report["listHttpStatus"].as_u64() {
        Some(401 | 403) => (
            "access_denied",
            "Store denied access;checking vouchers and Prefix privileges",
        ),
        Some(200) => {
            if report["objects"].as_array().is_some_and(Vec::is_empty)
                && report["isTruncated"] == false
            {
                (
                    "empty",
                    "Authenticated, but registered without objects under Prefix; check data path",
                )
            } else if report["sampleRead"]["verified"] == true {
                (
                    "sample_readable",
                    "The API read an object header. Full video decoding and worker access remain unverified.",
                )
            } else {
                (
                    "sample_unverified",
                    "Objects listed but sample access is not yet passed; data cannot be declared capable of processing",
                )
            }
        }
        _ => (
            "unavailable",
            "Storage check not completed; storage binding, configuration and network checked",
        ),
    }
}

pub(crate) fn decorate(
    mut value: Value,
    source_identity: &str,
    output_identity: &str,
    now: i64,
) -> Value {
    let fresh = value["expiresAt"].as_i64().is_some_and(|t| t > now)
        && value["observedAt"].as_i64().is_some_and(|t| t <= now);
    value["sourceFresh"] = json!(fresh && value["sourceIdentity"] == source_identity);
    value["outputFresh"] = json!(fresh && value["outputIdentity"] == output_identity);
    // Fingerprints are internal implementation details, not user assertions.
    value.as_object_mut().unwrap().remove("sourceIdentity");
    value.as_object_mut().unwrap().remove("outputIdentity");
    value
}

pub(crate) async fn current(state: &AppState, source: &Value) -> Result<Value, ApiError> {
    let id = crate::dataset_model::reference(source);
    let observation = if let Some(services) = &state.repository.record_services {
        services.probe(&id)
    } else {
        state
            .repository
            .find_in_center(&format!("probe-{id}"), "dataset_probe", "data")
            .await?
    };
    let Some(value) = observation else {
        return Ok(
            json!({"status":"unverified","sourceFresh":false,"outputFresh":false,
            "message":"Only registered, storage check not yet performed"}),
        );
    };
    let backends = state.repository.list("storage_backend").await?;
    let storage = pipeline_preflight::source_backend(source, &backends)
        .map(|b| state.object_storage.with_backend(b));
    let (output, _) = active_object_storage(state).await?;
    Ok(decorate(
        value,
        &source_identity(source, storage.as_ref()),
        &output.evidence_fingerprint(),
        Utc::now().timestamp(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_and_truncated_are_not_confused() {
        assert_eq!(
            classify(&json!({"listHttpStatus":200,"objects":[],"isTruncated":false})).0,
            "empty"
        );
        assert_eq!(
            classify(&json!({"listHttpStatus":200,"objects":[],"isTruncated":true})).0,
            "sample_unverified"
        );
        assert_eq!(classify(&json!({"listHttpStatus":403})).0, "access_denied");
    }
    #[test]
    fn evidence_expires_and_source_output_invalidate_independently() {
        let value =
            json!({"sourceIdentity":"s1","outputIdentity":"o1","observedAt":100,"expiresAt":200});
        let same = decorate(value.clone(), "s1", "o1", 150);
        assert_eq!(same["sourceFresh"], true);
        assert!(same.get("sourceIdentity").is_none());
        assert_eq!(
            decorate(value.clone(), "s2", "o1", 150)["sourceFresh"],
            false
        );
        assert_eq!(
            decorate(value.clone(), "s2", "o1", 150)["outputFresh"],
            true
        );
        assert_eq!(
            decorate(value.clone(), "s1", "o2", 150)["outputFresh"],
            false
        );
        assert_eq!(
            decorate(value.clone(), "s1", "o1", 201)["sourceFresh"],
            false
        );
        assert_eq!(decorate(value, "s1", "o1", 99)["sourceFresh"], false);
    }
}
