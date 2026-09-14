//! Conservative catalog completion for the built-in data assistant.
//! Reads only explicit card declarations, never fetches artifact URIs or executes documentation.
use crate::locales::zh_cn;
use crate::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub fn requested(message: &str) -> bool {
    let text = message.to_lowercase();
    [
        "catalog",
        zh_cn::CATALOG_SUMMARY,
        zh_cn::CATALOG_ATTRIBUTES,
        "attributes",
        zh_cn::CARD_ATTRIBUTES,
    ]
    .iter()
    .any(|s| text.contains(s))
        && [
            zh_cn::SUPPLEMENT,
            zh_cn::COMPLETE,
            zh_cn::GENERATE,
            zh_cn::IMPROVE,
            zh_cn::EXTRACT,
            zh_cn::FILL_IN,
            "complete",
            "enrich",
            "extract",
            "generate",
        ]
        .iter()
        .any(|s| text.contains(s))
}

fn fingerprint(item: &Value) -> String {
    hex::encode(Sha256::digest(
        json!({"content":dataset_model::fingerprint(item),"catalog":item["catalog"],"revision":item["revision"]}).to_string(),
    ))
}

// Explicit sections only. Ignore code fences (especially migrated historical boilerplate).
fn sections(text: &str) -> BTreeMap<String, String> {
    let mut sections = BTreeMap::<String, String>::new();
    let mut title = String::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        if line.starts_with('#') {
            title = line.trim_start_matches('#').trim().to_lowercase();
        } else if !title.is_empty() {
            sections
                .entry(title.clone())
                .or_default()
                .push_str(&format!("{}\n", line.trim()));
        }
    }
    sections
}

fn section<'a>(
    sections: &'a BTreeMap<String, String>,
    names: &[&str],
) -> Option<(&'a str, &'a str)> {
    sections
        .iter()
        .find(|(title, _)| names.contains(&title.as_str()))
        .map(|(title, text)| (title.as_str(), text.trim()))
}

fn uncertain(text: &str) -> bool {
    let text = text.to_lowercase();
    [
        zh_cn::UNKNOWN,
        zh_cn::TO_BE_CONFIRMED,
        zh_cn::TO_BE_IDENTIFIED,
        zh_cn::TO_BE_VERIFIED,
        zh_cn::UNCONFIRMED,
        zh_cn::NOT_FOUND,
        zh_cn::DOES_NOT_INCLUDE,
        zh_cn::ABSENT,
        zh_cn::UNSUPPORTED,
        "unknown",
        "uncertain",
        "not available",
        "not present",
        "not supported",
        "possibly",
        "maybe",
        zh_cn::POSSIBLE,
        zh_cn::GUESS,
    ]
    .iter()
    .any(|s| text.contains(s))
}

fn concise_tokens(text: &str) -> Option<Vec<String>> {
    if text.len() > 1024 || uncertain(text) {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Vec<String>>(text) {
        return (!value.is_empty()
            && value.len() <= 32
            && value
                .iter()
                .all(|s| !s.is_empty() && s.chars().count() <= 80))
        .then_some(value);
    }
    let values = text
        .split([',', '，', '、', '+', '/', '\n', ';', '；', '·'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    (!values.is_empty()
        && values.len() <= 32
        && values.iter().all(|s| {
            s.chars().count() <= 80
                && !s.contains(['。', ':', '：'])
                && s.split_whitespace().count() <= 4
        }))
    .then_some(values)
}

fn organization(text: &str) -> Option<&'static str> {
    let text = text.trim().to_lowercase();
    // These are organization conventions, not a per-dataset adapter registry.
    ["lerobot", "rlds"]
        .into_iter()
        .find(|prefix| text == *prefix || text.starts_with(&format!("{prefix} v")))
}

fn put(
    candidate: &mut Value,
    evidence: &mut Vec<Value>,
    field: &str,
    value: Value,
    source: &str,
    quote: &str,
) {
    candidate[field] = value.clone();
    evidence.push(json!({"field":field,"value":value,"source":source,"quote":quote.chars().take(360).collect::<String>(),"basis":"explicit_declaration"}));
}

fn declared_episodes(text: &str) -> Option<(u64, String)> {
    let mut found = Vec::new();
    for sentence in text.split(['。', ';', '；', '\n']) {
        if uncertain(sentence)
            || [
                zh_cn::APPROXIMATELY,
                zh_cn::ABOUT,
                zh_cn::MORE_THAN,
                zh_cn::AT_LEAST,
                zh_cn::LESS_THAN,
                "approximately",
                "about",
                "at least",
                "at most",
                "more than",
                "less than",
                ">",
                "<",
                "~",
                "≈",
            ]
            .iter()
            .any(|w| sentence.to_lowercase().contains(w))
        {
            continue;
        }
        let lower = sentence.to_lowercase();
        for (pos, _) in lower.match_indices("episode") {
            let tail = &lower[pos + "episode".len()..];
            let tail = tail.strip_prefix('s').unwrap_or(tail);
            if tail
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                continue;
            }
            let before = &lower[..pos];
            let raw = before
                .trim_end()
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit() || *c == ',')
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>();
            let prefix = before.trim_end().strip_suffix(&raw).unwrap_or_default();
            if raw.is_empty()
                || prefix.ends_with(['.', '-', '–', '—', '+', '/'])
                || prefix.trim_end().ends_with(" to")
            {
                continue;
            }
            if !raw.contains(',')
                || (raw
                    .split(',')
                    .next()
                    .is_some_and(|s| (1..=3).contains(&s.len()))
                    && raw.split(',').skip(1).all(|s| s.len() == 3))
            {
                if let Ok(count) = raw.replace(',', "").parse::<u64>() {
                    if count <= 9_007_199_254_740_991 {
                        found.push((count, sentence.to_string()));
                    }
                }
            }
        }
    }
    let first = found.first()?;
    found
        .iter()
        .all(|(n, _)| *n == first.0)
        .then(|| first.clone())
}

pub fn proposal(item: &Value) -> Result<Value, ApiError> {
    let sections = sections(item["description"].as_str().unwrap_or_default());
    let mut candidate = json!({});
    let mut evidence = Vec::new();
    if let Some((title, text)) = section(
        &sections,
        &[
            zh_cn::NATIVE_FORMAT,
            "native format",
            "formats",
            "\u{6587}\u{4ef6}\u{683c}\u{5f0f}",
        ],
    ) {
        if let Some(tokens) = concise_tokens(text) {
            let organizations = tokens
                .iter()
                .filter_map(|s| organization(s))
                .collect::<Vec<_>>();
            let formats = tokens
                .iter()
                .filter(|s| organization(s).is_none())
                .cloned()
                .collect::<Vec<_>>();
            if !organizations.is_empty() {
                put(
                    &mut candidate,
                    &mut evidence,
                    "organizations",
                    json!(organizations),
                    &format!("description / {title}"),
                    text,
                );
            }
            if !formats.is_empty() {
                put(
                    &mut candidate,
                    &mut evidence,
                    "formats",
                    json!(formats),
                    &format!("description / {title}"),
                    text,
                );
            }
        }
    }
    if candidate.get("organizations").is_none() {
        let types = item
            .pointer("/artifacts/reader/readers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|reader| reader["type"].as_str())
            .filter_map(organization)
            .collect::<Vec<_>>();
        if !types.is_empty() {
            put(
                &mut candidate,
                &mut evidence,
                "organizations",
                json!(types),
                "artifacts / reader.readers[].type",
                "Reader type explicitly declares the organization; no artifact content was fetched.",
            );
        }
    }
    for (field, titles) in [
        ("modalities", vec![zh_cn::MODALITIES, "modalities"]),
        (
            "embodiments",
            vec![zh_cn::EMBODIMENT, "embodiments", "embodiment"],
        ),
        ("tasks", vec![zh_cn::TASK_TYPE, "tasks", "task types"]),
        ("scenes", vec![zh_cn::SCENE_TYPE, "scenes", "scene types"]),
    ] {
        if let Some((title, text)) = section(&sections, &titles) {
            if let Some(tokens) = concise_tokens(text) {
                put(
                    &mut candidate,
                    &mut evidence,
                    field,
                    json!(tokens),
                    &format!("description / {title}"),
                    text,
                );
            }
        }
    }
    if let Some((title, text)) = section(
        &sections,
        &[
            zh_cn::SAMPLE_ORGANIZATION,
            zh_cn::SAMPLE_UNIT,
            "sample unit",
            "sampleunit",
        ],
    ) {
        if !uncertain(text)
            && !text.is_empty()
            && text.len() <= 80
            && !text.chars().any(char::is_whitespace)
        {
            put(
                &mut candidate,
                &mut evidence,
                "sampleUnit",
                json!(text),
                &format!("description / {title}"),
                text,
            );
        }
    }
    if let Some((title, text)) = section(
        &sections,
        &[
            zh_cn::OVERVIEW,
            "overview",
            "\u{89c4}\u{6a21}",
            "statistics",
        ],
    ) {
        if let Some((count, quote)) = declared_episodes(text) {
            put(
                &mut candidate,
                &mut evidence,
                "statistics",
                json!({"episodeCount":count}),
                &format!("description / {title}"),
                &quote,
            );
        }
    }
    let candidate = dataset_catalog::normalize(&candidate)?;
    let mut catalog = dataset_catalog::normalize(&item["catalog"])?;
    let mut added = Vec::new();
    let mut preserved = Vec::new();
    for (field, value) in candidate.as_object().unwrap() {
        if ["schemaVersion", "evidence"].contains(&field.as_str()) {
            continue;
        }
        if field == "statistics" {
            if catalog.pointer("/statistics/episodeCount").is_none() {
                if !catalog["statistics"].is_object() {
                    catalog["statistics"] = json!({});
                }
                catalog["statistics"]["episodeCount"] = value["episodeCount"].clone();
                added.push(field.clone());
            } else {
                preserved.push(field.clone());
            }
        } else if catalog
            .get(field)
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
        {
            catalog[field] = value.clone();
            added.push(field.clone());
        } else {
            preserved.push(field.clone());
        }
    }
    evidence.retain(|e| added.iter().any(|field| e["field"] == *field));
    let catalog = dataset_catalog::normalize(&catalog)?;
    let mut omitted = Vec::new();
    for field in [
        "organizations",
        "formats",
        "modalities",
        "embodiments",
        "tasks",
        "scenes",
        "sampleUnit",
    ] {
        if catalog
            .get(field)
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
        {
            omitted.push(json!({"field":field,"reason":"No stand-alone, clear, securely extracted field declaration; not extrapolated from data set name or hybrid scope description"}));
        }
    }
    for field in dataset_catalog::COUNTS {
        if catalog["statistics"].get(field).is_none() {
            omitted.push(json!({"field":format!("statistics.{field}"),"reason":"No clear aggregate statement; not converting directories, sample numbers or FPS to total size"}));
        }
    }
    Ok(
        json!({"datasetId":dataset_model::reference(item),"datasetName":item["name"],"version":item["version"],"sourceFingerprint":fingerprint(item),"before":item["catalog"],"catalog":catalog,"evidence":evidence,"omitted":omitted,"preservedFields":preserved,"changed":!added.is_empty(),"method":"builtin_explicit_metadata_extractor/v1","notice":"Only extracts a clear metadata statement, without reading a remote product or verifying integrity; it is not a generic model reasoning. Unknown and mixed semantics are left blank and already existing fields are not covered."}),
    )
}

pub fn answer(source: &Value, answer: &mut Value) -> Result<(), ApiError> {
    let proposal = proposal(source)?;
    answer["summary"] = json!(format!(
        "A draft of the description properties has been generated for {}. Only clear statements from existing readme and resource references are used, and data are not modified; please check the line-by-line confirmation.",
        source["name"].as_str().unwrap_or("Datasets")
    ));
    answer["verificationStatus"] = json!("metadata_declaration_only");
    answer["proposedAction"] = json!("Update only instructions after confirmation");
    answer["suggestions"] = json!([
        "Check field based on unfilled reasons",
        "Scaled source statement, not integrity authentication",
        "Retain completed properties, not automatically overwrite"
    ]);
    answer["operationDraft"] = json!({"id":format!("catalog-proposal-{}",Uuid::new_v4()),"kind":"dataset_catalog_enrichment","centerId":"data","objectType":"Dataset Card","title":"Complete card attributes","description":proposal["notice"],"requiresConfirmation":true,"proposal":proposal,"payload":{"datasetId":dataset_model::reference(source),"sourceFingerprint":fingerprint(source)}});
    Ok(())
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let item = state
        .repository
        .find_in_center(&id, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Dataset version does not exist"))?;
    Ok(Json(json!({"proposal":proposal(&item)?})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Apply {
    source_fingerprint: String,
    confirmed: bool,
}

pub async fn apply(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<Apply>,
) -> Result<Json<Value>, ApiError> {
    if !body.confirmed {
        return Err(ApiError::bad_request("Need to confirm the Catalog draft"));
    }
    let before = state
        .repository
        .find_in_center(&id, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Dataset version does not exist"))?;
    if fingerprint(&before) != body.source_fingerprint {
        return Err(ApiError::conflict(
            "Note or editorial revision changed, please recreate draft; no changes are covered",
        ));
    }
    let proposal = proposal(&before)?;
    if proposal["changed"] != true {
        return Ok(Json(
            json!({"item":before,"applied":false,"proposal":proposal}),
        ));
    }
    let mut item = before.clone();
    item["catalog"] = proposal["catalog"].clone();
    item["updatedAt"] = json!(Utc::now().to_rfc3339());
    dataset_model::validate(&item)?;
    let reference = dataset_model::reference(&item);
    let report = json!({"id":format!("report:{reference}:catalog-enrichment"),"datasetRef":reference,"datasetId":item["id"],"version":item["version"],"kind":"catalog_enrichment","scope":"metadata_declaration_only","verified":false,"contentFingerprint":dataset_model::fingerprint(&item),"validatedAt":item["updatedAt"],"proposal":proposal});
    let mut tx = state
        .repository
        .pool
        .begin()
        .await
        .map_err(anyhow::Error::from)?;
    state
        .repository
        .update_card_tx(&mut tx, &before, &item)
        .await?;
    item["revision"] = json!(before["revision"].as_i64().unwrap_or(1) + 1);
    state.repository.save_report_tx(&mut tx, &report).await?;
    tx.commit().await.map_err(anyhow::Error::from)?;
    Ok(Json(json!({"item":item,"applied":true,"report":report})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn card(description: &str) -> Value {
        dataset_model::normalize(
            json!({"id":"test-card","version":"v1","name":"Unrelated name","description":description,"artifacts":{"reader":{"readers":[{"type":"lerobot"}]}}}),
        )
    }

    #[test]
    fn extracts_explicit_declarations_without_guessing_robot_or_scene() {
        let item = card(zh_cn::ROBOT_DATASET_CARD);
        let p = proposal(&item).unwrap();
        assert_eq!(p["catalog"]["organizations"], json!(["lerobot"]));
        assert_eq!(p["catalog"]["formats"], json!(["parquet", "mp4"]));
        assert_eq!(
            p["catalog"]["modalities"],
            json!(["rgb", "state", "action"])
        );
        assert_eq!(p["catalog"]["statistics"]["episodeCount"], 4928);
        assert!(p["catalog"].get("embodiments").is_none());
        assert!(p["catalog"].get("scenes").is_none());
        assert_eq!(p["catalog"]["evidence"]["source"], "declared");
        assert!(
            p["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["source"].is_string() && e["quote"].is_string())
        );
    }

    #[test]
    fn task_directories_boilerplate_and_estimates_are_not_episode_or_action_evidence() {
        let mut item = card(zh_cn::TASK_DIRECTORY_DATASET_CARD);
        item["artifacts"]["reader"]["readers"][0]["type"] = json!("directory");
        let p = proposal(&item).unwrap();
        assert!(p["catalog"].get("statistics").is_none());
        assert!(p["catalog"].get("organizations").is_none());
        assert_eq!(
            p["catalog"]["modalities"],
            json!(["rgb", "cameracalibration", "taskmetadata"])
        );
        for text in [
            zh_cn::APPROXIMATE_EPISODE_COUNT,
            "1.5 episodes",
            "5–10 episodes",
            "5 to 10 episodes",
            "10 episode_ids",
            "100 episodes; 200 episodes",
            zh_cn::MINIMUM_EPISODE_COUNT,
            "unknown 5 episodes",
        ] {
            assert!(declared_episodes(text).is_none(), "{text}");
        }
        assert!(
            proposal(&card(zh_cn::UNCERTAIN_MODALITIES_CARD)).unwrap()["catalog"]
                .get("modalities")
                .is_none()
        );
    }

    #[test]
    fn preserves_existing_values_and_reports_only_new_evidence() {
        let mut item = card(zh_cn::CATALOG_COMPLETION_REQUEST);
        item["catalog"] = dataset_catalog::normalize(
            &json!({"formats":["mp4"],"statistics":{"episodeCount":80,"frameCount":900}}),
        )
        .unwrap();
        let p = proposal(&item).unwrap();
        assert_eq!(p["catalog"]["formats"], json!(["mp4"]));
        assert_eq!(p["catalog"]["statistics"], item["catalog"]["statistics"]);
        assert!(
            p["preservedFields"]
                .as_array()
                .unwrap()
                .contains(&json!("formats"))
        );
        assert!(
            !p["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["field"] == "formats")
        );
        item["catalog"] = p["catalog"].clone();
        assert_eq!(proposal(&item).unwrap()["changed"], false);
    }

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
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn assistant_preview_confirmation_stale_guards_and_bounded_audit() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let (_, created) = call(
            &app,
            "POST",
            "/api/centers/data/items",
            card(zh_cn::VIDEO_DATASET_CARD),
        )
        .await;
        let item = &created["item"];
        let id = item["id"].as_str().unwrap();
        let path = format!("/api/datasets/{id}/catalog/apply");
        let (_, runs) = call(&app, "GET", "/api/runs", json!({})).await;
        let (s,answer)=call(&app,"POST","/api/assistants/data/chat",json!({"message":zh_cn::CATALOG_COMPLETION_WITHOUT_EXECUTION,"context":{"references":[{"kind":"dataset","id":id}]}})).await;
        assert_eq!(s, StatusCode::OK);
        assert!(answer["answer"].get("pipelineDraft").is_none());
        let proposal = &answer["answer"]["operationDraft"]["proposal"];
        assert_eq!(
            call(
                &app,
                "GET",
                &format!("/api/centers/data/items/{id}"),
                json!({})
            )
            .await
            .1["item"],
            *item
        );
        assert_eq!(
            call(
                &app,
                "POST",
                &path,
                json!({"sourceFingerprint":proposal["sourceFingerprint"],"confirmed":false})
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
        let (s, applied) = call(
            &app,
            "POST",
            &path,
            json!({"sourceFingerprint":proposal["sourceFingerprint"],"confirmed":true}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{applied}");
        assert_eq!(applied["applied"], true);
        let mut after = applied["item"].clone();
        after["catalog"] = item["catalog"].clone();
        after["updatedAt"] = item["updatedAt"].clone();
        after["revision"] = item["revision"].clone();
        assert_eq!(after, *item);
        assert_eq!(
            call(
                &app,
                "POST",
                &path,
                json!({"sourceFingerprint":proposal["sourceFingerprint"],"confirmed":true})
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
        let (_, detail) = call(
            &app,
            "GET",
            &format!("/api/centers/data/items/{id}"),
            json!({}),
        )
        .await;
        assert_eq!(detail["reports"].as_array().unwrap().len(), 1);
        assert_eq!(detail["reports"][0]["current"], true);
        assert_eq!(detail["reports"][0]["verified"], false);
        call(
            &app,
            "PATCH",
            &format!("/api/centers/data/items/{id}"),
            json!({"catalog":{"formats":["hdf5"]}}),
        )
        .await;
        assert_eq!(
            call(
                &app,
                "GET",
                &format!("/api/centers/data/items/{id}"),
                json!({})
            )
            .await
            .1["reports"][0]["current"],
            false
        );
        let (_, p) = call(
            &app,
            "GET",
            &format!("/api/datasets/{id}/catalog/proposal"),
            json!({}),
        )
        .await;
        call(
            &app,
            "PATCH",
            &format!("/api/centers/data/items/{id}"),
            json!({"description":"changed"}),
        )
        .await;
        assert_eq!(
            call(
                &app,
                "POST",
                &path,
                json!({"sourceFingerprint":p["proposal"]["sourceFingerprint"],"confirmed":true})
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
        assert_eq!(call(&app, "GET", "/api/runs", json!({})).await.1, runs);
    }
}
