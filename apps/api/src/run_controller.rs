use super::*;
use std::{sync::Weak, time::Duration};

pub fn spawn(weak: Weak<AppState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let Some(state) = weak.upgrade() else {
                break;
            };
            let Ok(runs) = state.repository.pollable_runs(false).await else {
                continue;
            };
            let mut pending = tokio::task::JoinSet::new();
            for run in runs {
                if run["execution"]["nextPollAt"]
                    .as_i64()
                    .is_some_and(|time| time > Utc::now().timestamp())
                {
                    continue;
                }
                if run["execution"]["mode"] == "remote"
                    && [
                        "submitting",
                        "submitted",
                        "running",
                        "cancelling",
                        "unknown",
                    ]
                    .contains(&run["status"].as_str().unwrap_or_default())
                {
                    if let Some(id) = run["id"].as_str() {
                        // Bound fan-out while isolating slow resources from unrelated runs.
                        while pending.len() >= 8 {
                            let _ = pending.join_next().await;
                        }
                        let state = Arc::clone(&state);
                        let id = id.to_string();
                        pending.spawn(async move {
                            let _ = action(&state, &id, "sync").await;
                        });
                    }
                }
            }
            while pending.join_next().await.is_some() {}
        }
    });
}

fn terminal(status: &str) -> bool {
    ["completed", "failed", "cancelled"].contains(&status)
}

fn awaiting_completion_evidence(observed: &Value) -> bool {
    observed["status"] == "completed" && observed["logError"].is_string()
}

// kubectl errors may echo a manifest containing presigned grants. Return only
// allowlisted categories for grant-bearing tasks, never portions of that text.
fn submission_error(error: &anyhow::Error, sensitive: bool) -> String {
    if !sensitive {
        return error.to_string();
    }
    let message = format!("{error:#}");
    let reason = if message.contains("SSH gateway start timeout") {
        "SSH gateway connection timed out"
    } else if message.contains("SSH gateway exit") {
        "SSH gateway connection failed, check authentication, host trust and port forward permissions"
    } else if message.contains("Forbidden") || message.contains("Unauthorized") {
        "Cluster denied access. Check authentication and namespace permissions."
    } else if message.contains("Invalid") || message.contains("invalid") {
        "Cluster rejected the job specification. Check runtime and resource settings."
    } else if message.contains("25 sec") || message.contains("timed out") {
        "Remote submission timed out"
    } else {
        "Remote submission not confirmed"
    };
    format!("{reason}. Synchronize this run to confirm its status.")
}

pub(super) async fn action(
    state: &Arc<AppState>,
    id: &str,
    action: &str,
) -> Result<Value, ApiError> {
    // Serialize local controller/API transitions. The database CAS also protects
    // against stale writes from another API process; remote names are idempotent.
    let lock = state
        .run_locks
        .lock()
        .await
        .entry(id.to_string())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone();
    let _guard = lock.lock().await;
    let previous = state
        .repository
        .find(id)
        .await?
        .ok_or_else(|| ApiError::not_found("Run does not exist"))?;
    if !id.starts_with("run-") || !previous["config"]["executor"].is_object() {
        return Err(ApiError::bad_request("It's not a mission."));
    }
    let mut run = previous.clone();
    let status = run["status"].as_str().unwrap_or_default().to_string();
    match action {
        "start" => {
            if !["queued", "submitting"].contains(&status.as_str())
                || run["execution"]["submitted"] == true
            {
                return Err(ApiError::conflict(
                    "The task has been submitted or is in the final state. Please sync or create a new try",
                ));
            }
            // Short-lived object grants are issued at submission, never stored in SQL/API snapshots.
            executor::verify_dispatch(&run["execution"])
                .map_err(|error| ApiError::conflict(error.to_string()))?;
            let dispatch = storage_access::grant_execution(state, &run).await?;
            run["status"] = json!("submitting");
            run["execution"]["mode"] = json!("remote");
            run["execution"]["submissionAttemptedAt"] = json!(Utc::now().to_rfc3339());
            if !state
                .repository
                .compare_and_swap_run(&previous, &run)
                .await?
            {
                return Err(ApiError::conflict(
                    "Task status has been modified by other requests, please refresh",
                ));
            }
            let claimed = run.clone();
            match executor::submit(&dispatch, &state.credential_dir).await {
                Ok(receipt) => {
                    run["status"] = json!("submitted");
                    run["execution"]["submitted"] = json!(true);
                    run["execution"]["externalUid"] = receipt["uid"].clone();
                    run["execution"]["lastError"] = Value::Null;
                    run["execution"]["submissionError"] = Value::Null;
                    run["statusMessage"] = json!(
                        "Remote resource received tasks, awaiting actual process / Job status"
                    );
                }
                Err(error) => {
                    let sensitive = run["config"]["executor"]["task"] == "dataset-access-check"
                        || run["config"]["executor"]["task"] == "lerobot-prepare"
                        || indoor::is_capture_task(&run["config"]["executor"]["task"]);
                    let safe_error = json!(submission_error(&error, sensitive));
                    run["execution"]["submissionError"] = safe_error.clone();
                    run["execution"]["lastError"] = safe_error;
                    run["execution"]["nextPollAt"] = json!(Utc::now().timestamp() + 30);
                    run["statusMessage"] = json!(
                        "Submit unconfirmed. Keep the same job identifier, synchronized or retryed, and does not represent a successful mission"
                    );
                }
            }
            if !state
                .repository
                .compare_and_swap_run(&claimed, &run)
                .await?
            {
                return Err(ApiError::conflict(
                    "Submission status changed, please sync for a remote task",
                ));
            }
        }
        "sync" | "cancel" => {
            if terminal(&status) {
                if action == "sync" && run["execution"]["mode"] == "remote" {
                    match executor::observe(&run["execution"], &state.credential_dir).await {
                        Ok(observed) => {
                            if let Some(log) = observed["logs"].as_str() {
                                run["execution"]["logs"] = json!(log);
                            }
                            run["execution"]["observation"] = observed;
                            run["execution"]["lastObservedAt"] = json!(Utc::now().to_rfc3339());
                            run["execution"]["lastError"] = Value::Null;
                        }
                        Err(error) => run["execution"]["lastError"] = json!(error.to_string()),
                    }
                    // Refresh diagnostics only; terminal outcome and verified report stay immutable.
                    if !state
                        .repository
                        .compare_and_swap_run(&previous, &run)
                        .await?
                    {
                        return Err(ApiError::conflict(
                            "The mission diagnosis has been updated, please update",
                        ));
                    }
                }
                return Ok(run);
            }
            if action == "cancel" && run["execution"]["mode"] == "ready" {
                run["status"] = json!("cancelled");
                run["statusMessage"] = json!("Unsubmitted tasks cancelled, no remote process");
            } else if run["execution"]["mode"] != "remote" {
                return Ok(run);
            } else {
                let cancelling = action == "cancel" || status == "cancelling";
                if cancelling {
                    run["status"] = json!("cancelling");
                    run["execution"]["cancelRequestedAt"] = json!(Utc::now().to_rfc3339());
                }
                // Persist intent before the remote action, so restart recovery can continue.
                if !state
                    .repository
                    .compare_and_swap_run(&previous, &run)
                    .await?
                {
                    return Err(ApiError::conflict("Mission status changed."));
                }
                let claimed = run.clone();
                let observation = if cancelling {
                    executor::cancel(&run["execution"], &state.credential_dir).await
                } else {
                    executor::observe(&run["execution"], &state.credential_dir).await
                };
                match observation {
                    Ok(observed) => {
                        if let Some(log) = observed["logs"].as_str() {
                            run["execution"]["logs"] = json!(log);
                        }
                        run["execution"]["lastObservedAt"] = json!(Utc::now().to_rfc3339());
                        run["execution"]["lastError"] = Value::Null;
                        run["execution"]["observation"] = observed.clone();
                        if observed["uid"].is_string() {
                            run["execution"]["externalUid"] = observed["uid"].clone();
                        }
                        // A completed Job is not a verified result. A log transport
                        // failure must remain retryable, not become a false terminal failure.
                        let awaiting_evidence = awaiting_completion_evidence(&observed);
                        let remote_status = if awaiting_evidence {
                            "unknown"
                        } else {
                            observed["status"].as_str().unwrap_or("unknown")
                        };
                        if remote_status == "failed" {
                            if let Some(report) = executor::verified_result(
                                &run["execution"],
                                run["execution"]["logs"].as_str().unwrap_or_default(),
                            ) {
                                run["execution"]["result"] = report;
                            }
                        }
                        if remote_status != "submitting" {
                            run["execution"]["submitted"] = json!(true);
                        }
                        run["status"] = json!(if cancelling && !terminal(remote_status) {
                            "cancelling"
                        } else {
                            remote_status
                        });
                        if remote_status == "completed" {
                            if let Some(result) = executor::verified_result(
                                &run["execution"],
                                run["execution"]["logs"].as_str().unwrap_or_default(),
                            ) {
                                let validation =
                                    operators::verify_success(&run["execution"]["spec"], &result);
                                run["execution"]["result"] = result;
                                match validation {
                                    Ok(()) => {
                                        run["execution"]["resultValidation"] = json!({"passed":true,"contract":run["execution"]["spec"]["operator"]["resultContract"]});
                                        run["progress"] = json!(100);
                                        run["statusMessage"] = json!(
                                            if run["config"]["executor"]["task"]
                                                == "lerobot-prepare"
                                            {
                                                "Examination, cleaning, division, export and official Loader read back; report can be viewed and training set published"
                                            } else if indoor::is_capture_task(
                                                &run["config"]["executor"]["task"]
                                            ) {
                                                "Collection and object upload completed, report validated; previewable and published to data centre"
                                            } else {
                                                "Process exits successfully and validates through the algorithm; no derived data sets are published for diagnostic missions"
                                            }
                                        );
                                    }
                                    Err(error) => {
                                        run["status"] = json!("failed");
                                        run["execution"]["resultValidation"] =
                                            json!({"passed":false,"error":error.to_string()});
                                        run["statusMessage"] = json!(format!(
                                            "Process exit successful but result contract validation failed: {error}"
                                        ));
                                    }
                                }
                            } else {
                                run["status"] = json!("failed");
                                run["statusMessage"] = json!(
                                    "Process exits successfully but without matching running reports, not confirmed completed"
                                );
                            }
                        } else if awaiting_evidence {
                            run["execution"]["nextPollAt"] = json!(Utc::now().timestamp() + 30);
                            run["statusMessage"] = json!(
                                "Remote processes are closed but operational reports are not yet available; synchronization will continue without extrapolating success or failure"
                            );
                        } else {
                            run["statusMessage"] = json!(format!(
                                "Remote task actual state: {}",
                                run["status"].as_str().unwrap_or("unknown")
                            ));
                        }
                    }
                    Err(error) => {
                        run["execution"]["lastError"] = json!(error.to_string());
                        run["execution"]["nextPollAt"] = json!(Utc::now().timestamp() + 30);
                        run["statusMessage"] = json!(
                            "Remote status is not confirmed and not presumed successful; see execution error and sync"
                        );
                    }
                }
                if terminal(run["status"].as_str().unwrap_or_default()) {
                    run["finishedAt"] = json!(Utc::now().to_rfc3339());
                }
                if !state
                    .repository
                    .compare_and_swap_run(&claimed, &run)
                    .await?
                {
                    return Err(ApiError::conflict(
                        "Remote status has been updated with other requests, please refresh",
                    ));
                }
                return Ok(run);
            }
            run["finishedAt"] = json!(Utc::now().to_rfc3339());
            if !state
                .repository
                .compare_and_swap_run(&previous, &run)
                .await?
            {
                return Err(ApiError::conflict("Mission status changed."));
            }
        }
        _ => return Err(ApiError::bad_request("Do not support execution")),
    }
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_completion_logs_are_retryable_not_failed_evidence() {
        assert!(awaiting_completion_evidence(
            &json!({"status":"completed","logError":"gateway timeout"})
        ));
        assert!(!awaiting_completion_evidence(
            &json!({"status":"completed","logs":"","logError":null})
        ));
        assert!(!awaiting_completion_evidence(
            &json!({"status":"failed","logError":"gateway timeout"})
        ));
    }
    #[test]
    fn grant_bearing_submission_errors_preserve_only_safe_categories() {
        for (raw, expected) in [
            (
                "SSH gateway start timeout",
                "SSH gateway connection timed out",
            ),
            (
                "SSH gateway exit, status 255",
                "SSH gateway connection failed",
            ),
            ("Error from server (Forbidden)", "Cluster denied access"),
            ("Job Invalid", "Cluster rejected the job specification"),
            (
                "Remote operation in excess of 25 seconds",
                "Remote submission timed out",
            ),
            ("unexpected", "Remote submission not confirmed"),
        ] {
            let error = anyhow::anyhow!("{raw} https://private.test/?X-Amz-Signature=secret-value");
            let safe = submission_error(&error, true);
            assert!(safe.starts_with(expected));
            assert!(!safe.contains("secret-value") && !safe.contains("private.test"));
        }
    }
}
