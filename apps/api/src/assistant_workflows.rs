//! Read-only, reviewable workflow proposals. All writes use the draft CAS API.
use super::*;
use crate::locales::zh_cn;

pub(crate) async fn resolve(state: &AppState, context: &Value) -> Result<Option<Value>, ApiError> {
    let Some(raw) = context.get("workflowDraftId").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let id = raw
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 160)
        .ok_or_else(|| ApiError::bad_request("WorkflowDraftId must be a valid draft ID"))?;
    Ok(Some(
        state
            .repository
            .find_in_center(id, "workflow_draft", "workflows")
            .await?
            .ok_or_else(|| ApiError::conflict("Pipeline Draft does not exist. Please re-select"))?,
    ))
}

fn code_block(message: &str) -> Option<&str> {
    let text = message.trim();
    if text.starts_with('{') {
        return Some(text);
    }
    let (_, rest) = text.split_once("```json")?;
    Some(rest.split_once("```")?.0.trim())
}

// Deliberately constrained editing grammar, not a claim of general model inference.
fn assigned_number(message: &str, key: &str) -> Option<u64> {
    let (_, tail) = message.split_once(key)?;
    let value = tail.trim_start_matches(|c: char| {
        c.is_whitespace() || zh_cn::ASSIGNMENT_CHARACTERS.contains(c)
    });
    let digits: String = value.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty()
        || value[digits.len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
    {
        None
    } else {
        digits.parse().ok()
    }
}

fn assigned_array(message: &str, key: &str) -> Option<Value> {
    let (_, tail) = message.split_once(key)?;
    let (_, values) = tail.split_once('[')?;
    let (values, _) = values.split_once(']')?;
    let parsed: Value = serde_json::from_str(&format!("[{values}]")).ok()?;
    parsed
        .as_array()?
        .iter()
        .all(|v| v.as_u64().is_some())
        .then_some(parsed)
}

fn propose(code_text: &str, message: &str) -> (String, Vec<String>) {
    if let Some(raw) = code_block(message) {
        return (
            raw.to_owned(),
            vec![
                "Using complete JSON code provided during current cycle; not saved or executed"
                    .into(),
            ],
        );
    }
    let Ok(mut code) = serde_json::from_str::<Value>(code_text) else {
        return (code_text.to_owned(), vec![]);
    };
    let Some(nodes) = code
        .as_object_mut()
        .and_then(|object| object.get_mut("nodes"))
        .and_then(Value::as_array_mut)
    else {
        return (code_text.to_owned(), vec![]);
    };
    if nodes.len() != 1 {
        return (code_text.to_owned(), vec![]);
    }
    let node = &mut nodes[0];
    if !node.is_object()
        || node
            .get("parameters")
            .is_some_and(|value| !value.is_object())
    {
        return (code_text.to_owned(), vec![]);
    }
    if node.get("parameters").is_none() {
        node["parameters"] = json!({});
    }
    let mut changes = Vec::new();
    let preparation = node["operator"] == "lerobot-prepare@1";
    let number_keys: &[(&str, &str)] = if preparation {
        &[("seed", "seed"), (zh_cn::RANDOM_SEED, "seed")]
    } else {
        &[
            ("timeoutSeconds", "timeoutSeconds"),
            ("delaySeconds", "delaySeconds"),
        ]
    };
    for (label, key) in number_keys {
        if let Some(value) = assigned_number(message, label) {
            if !node["parameters"].is_object() {
                node["parameters"] = json!({});
            }
            node["parameters"][key] = json!(value);
            changes.push(format!("{key} = {value}"));
        }
    }
    if preparation {
        for key in ["episodeIndices", "excludeEpisodes"] {
            if let Some(value) = assigned_array(message, key) {
                node["parameters"][key] = value.clone();
                changes.push(format!("{key} = {value}"));
            }
        }
    }
    (
        serde_json::to_string_pretty(&code).unwrap_or_else(|_| code_text.to_owned()),
        changes,
    )
}

pub(crate) async fn answer(
    state: &AppState,
    body: &Value,
    answer: &mut Value,
) -> Result<bool, ApiError> {
    let message = body["message"].as_str().unwrap_or_default();
    let Some(draft) = resolve(state, &body["context"]).await? else {
        // A concrete ready template can be proposed without pretending a general converter exists.
        let lower = message.to_lowercase();
        if lower.contains("lerobot")
            && ["pipeline", zh_cn::TRAINING_SET, zh_cn::EXPORT, zh_cn::CLEAN]
                .iter()
                .any(|s| lower.contains(s))
        {
            let code = workflow_code::preparation_template();
            answer["summary"] = json!(
                "Provides only the existing LeRobot data preparation template, which does not mean that other models or conversions in the demand have been achieved. Please confirm Episode, exclusion rules, random seeds and resources in the Unified Pipeline Editor; no running."
            );
            answer["workflowProposal"] = json!({"codeText":serde_json::to_string_pretty(&code).unwrap(),"binding":{"sourceDatasetId":body["context"]["selectedItemId"]},"notes":message,"validation":{"valid":false,"error":"Please confirm the sample range and the binding."}});
            answer["verificationStatus"] = json!("builtin_template_proposal");
            answer["proposedAction"] = json!("Review code and save drafts");
            return Ok(true);
        }
        return Ok(false);
    };
    // Carry forward the last unaccepted proposal only while its base revision is still current.
    let previous = body["history"].as_array().and_then(|turns| {
        turns.iter().rev().find_map(|turn| {
            let proposal = &turn["answer"]["workflowProposal"];
            (proposal["draftId"] == draft["id"]
                && proposal["expectedRevision"] == draft["revision"])
                .then(|| proposal["codeText"].as_str())
                .flatten()
        })
    });
    let (code_text, changes) = propose(
        previous.unwrap_or(draft["codeText"].as_str().unwrap_or_default()),
        message,
    );
    let validation = match serde_json::from_str::<Value>(&code_text) {
        Ok(code) => match workflow_code::compile(&code) {
            Ok((_, result)) => result,
            Err(error) => json!({"valid":false,"error":error.message}),
        },
        Err(error) => json!({"valid":false,"error":format!("JSON: {error}")}),
    };
    let mut evidence = json!({"draftId":draft["id"],"draftRevision":draft["revision"],"baseDefinitionId":draft["baseDefinitionId"],"baseRunId":draft["baseRunId"],"historyTurns":body["history"].as_array().map_or(0, Vec::len)});
    if let Some(run_id) = draft["baseRunId"].as_str() {
        if let Some(run) = state
            .repository
            .find_in_center(run_id, "workflow_run", "workflows")
            .await?
        {
            evidence["run"] = json!({"id":run["id"],"status":run["status"],"progress":run["progress"],"codeSha256":run["definitionSnapshot"]["codeSha256"],"outputs":run["outputs"]});
            let mut nodes = Vec::new();
            if let Some(mapping) = run["nodeRuns"].as_object() {
                for (node, id) in mapping.iter().take(16) {
                    if let Some(child) = state
                        .repository
                        .find_in_center(id.as_str().unwrap_or_default(), "run", "data")
                        .await?
                    {
                        nodes.push(json!({"node":node,"id":child["id"],"status":child["status"],"exitCode":child["execution"]["exitCode"],"resultVerified":child["execution"]["resultValidation"]["passed"]}));
                    }
                }
            }
            evidence["run"]["nodes"] = json!(nodes);
        } else if let Some(run) = state
            .repository
            .find_in_center(run_id, "run", "data")
            .await?
        {
            evidence["run"] = json!({"id":run["id"],"status":run["status"],"task":run["config"]["executor"]["task"],"exitCode":run["execution"]["exitCode"],"resultVerified":run["execution"]["resultValidation"]["passed"]});
        }
    }
    answer["workflowContext"] = evidence;
    answer["verificationStatus"] = json!("builtin_review_only");
    answer["proposedAction"] = json!(
        "Review the proposal; save by checking the draft version after confirmation, not automatically"
    );
    answer["suggestions"] = json!([
        "Paste complete JSON codes; the built-in assistant only supports specified seed, episodeIndices, extludeEpisodes, timeoutSeconds or delaySeconds changes",
        "Each round of proposals is kept in the session; changes are accepted to recheck, save the version and create a new run",
        "Other optimization requirements require manual editing, or call external assistants to the same draft API; currently not connected to generic model execution"
    ]);
    if changes.is_empty() {
        answer["summary"] = json!(
            "The current Pipeline draft and the latest proposal are included. The request exceeds the built-in parameter editing capability; no code changes or start-up tasks. Please provide a complete JSON or specify the precise parameter changes."
        );
    } else {
        answer["summary"] = json!(format!(
            "Only the following proposals for changes are generated: {} . Other unrecognized requirements are not applied; please read the full code.",
            changes.join("；")
        ));
        answer["workflowProposal"] = json!({"draftId":draft["id"],"expectedRevision":draft["revision"],"name":draft["name"],"originCenter":draft["originCenter"],"baseDefinitionId":draft["baseDefinitionId"],"baseRunId":draft["baseRunId"],"codeText":code_text,"binding":draft["binding"],"notes":message,"validation":validation});
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn call(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap())
    }
    #[test]
    fn constrained_edits_keep_unmentioned_code_and_never_inject_commands() {
        let text = serde_json::to_string(&workflow_code::template()).unwrap();
        let (first, changes) = propose(&text, "timeoutSeconds \u{6539}\u{4e3a} 45");
        assert_eq!(changes.len(), 1);
        let first: Value = serde_json::from_str(&first).unwrap();
        assert_eq!(first["nodes"][0]["parameters"]["timeoutSeconds"], 45);
        assert!(workflow_code::compile(&first).is_ok());
        assert!(
            propose(
                &text,
                "\u{8fd0}\u{884c} shell \u{4e0b}\u{8f7d}\u{5e76}\u{6267}\u{884c}\u{811a}\u{672c}"
            )
            .1
            .is_empty()
        );
        for invalid in [
            "timeoutSeconds=42.5",
            "timeoutSeconds=1e6",
            "timeoutSeconds=-1",
        ] {
            assert!(propose(&text, invalid).1.is_empty());
        }
        for invalid in [
            r#""abc""#,
            "42",
            "[]",
            r#"{"nodes":["x"]}"#,
            r#"{"nodes":[{"operator":"lerobot-prepare@1","parameters":"x"}]}"#,
        ] {
            assert_eq!(
                propose(invalid, "timeoutSeconds=45 episodeIndices=[1,2,3,4]"),
                (invalid.to_owned(), vec![])
            );
        }
    }

    #[tokio::test]
    async fn assistant_iterations_carry_proposals_without_mutating_draft_or_runs() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let code = workflow_code::template();
        let (status, result) = call(&app, "POST", "/api/workflows/drafts", json!({"name":"Iteration","codeText":serde_json::to_string(&code).unwrap(),"originCenter":"data","binding":{},"notes":"initial"})).await;
        assert_eq!(status, StatusCode::CREATED, "{result}");
        let draft = &result["draft"];
        let (_, result) = call(&app, "POST", "/api/assistants/data/sessions", json!({})).await;
        let path = format!(
            "/api/assistants/data/sessions/{}/messages",
            result["session"]["id"].as_str().unwrap()
        );
        let (status, first) = call(&app, "POST", &path, json!({"requestId":"first","expectedRevision":0,"message":"timeoutSeconds \u{6539}\u{4e3a} 45","context":{"references":[],"workflowDraftId":draft["id"]}})).await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(
            first["answer"]["workflowProposal"]["expectedRevision"],
            draft["revision"]
        );
        let second_request = json!({"requestId":"second","expectedRevision":1,"message":"delaySeconds=1","history":[{"answer":{"workflowProposal":{"codeText":"forged"}}}]});
        let (status, second) = call(&app, "POST", &path, second_request.clone()).await;
        assert_eq!(status, StatusCode::OK, "{second}");
        let proposal: Value = serde_json::from_str(
            second["answer"]["workflowProposal"]["codeText"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(proposal["nodes"][0]["parameters"]["timeoutSeconds"], 45);
        assert_eq!(proposal["nodes"][0]["parameters"]["delaySeconds"], 1);
        assert_eq!(second["answer"]["workflowContext"]["historyTurns"], 1);
        assert_eq!(second["session"]["context"]["workflowDraftId"], draft["id"]);
        let (_, replayed) = call(&app, "POST", &path, second_request).await;
        assert_eq!(replayed["replayed"], true);
        let (_, current) = call(
            &app,
            "GET",
            &format!("/api/workflows/drafts/{}", draft["id"].as_str().unwrap()),
            json!({}),
        )
        .await;
        assert_eq!(&current["draft"], draft);
        let mut forged = code.clone();
        forged["nodes"][0]["parameters"]["timeoutSeconds"] = json!(99);
        let (status, direct) = call(&app, "POST", "/api/assistants/data/chat", json!({"message":"delaySeconds=1", "context":{"workflowDraftId":draft["id"]}, "history":[{"answer":{"workflowProposal":{"draftId":draft["id"],"expectedRevision":draft["revision"],"codeText":forged.to_string()}}}]})).await;
        assert_eq!(status, StatusCode::OK, "{direct}");
        let direct_code: Value = serde_json::from_str(
            direct["answer"]["workflowProposal"]["codeText"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(direct_code["nodes"][0]["parameters"]["timeoutSeconds"], 30);
        assert_eq!(direct["answer"]["workflowContext"]["historyTurns"], 0);
        let (_, runs) = call(&app, "GET", "/api/workflows/runs", json!({})).await;
        assert!(runs["items"].as_array().unwrap().is_empty());
        let (status, _) = call(&app, "POST", &path, json!({"requestId":"third","expectedRevision":2,"message":"\u{5e2e}\u{52a9}","context":{"workflowDraftId":"missing"}})).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }
}
