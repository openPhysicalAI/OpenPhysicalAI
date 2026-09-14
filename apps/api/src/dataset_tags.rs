//! Dataset classification lives in the existing version payload, not per-object rows.
use crate::{ApiError, Value, json};
use serde::Deserialize;

pub fn parse(value: Option<&Value>) -> Result<Vec<String>, ApiError> {
    let values: Vec<&str> = match value {
        None => return Ok(vec![]),
        Some(Value::String(text)) => text.split([',', '，', '\n']).collect(),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| ApiError::bad_request("Tags must be strings."))
            })
            .collect::<Result<_, _>>()?,
        _ => {
            return Err(ApiError::bad_request(
                "Tags must be an array of strings or comma-separated text. Use [] to clear tags.",
            ));
        }
    };
    let mut tags: Vec<String> = vec![];
    for value in values {
        let tag = value.trim();
        if tag.is_empty() {
            continue;
        }
        if tag.chars().count() > 40
            || tag
                .chars()
                .any(|c| c.is_control() || matches!(c, ',' | '，'))
        {
            return Err(ApiError::bad_request(
                "Each tag allows up to 40 characters, without commas or control characters.",
            ));
        }
        if !tags
            .iter()
            .any(|existing| existing.to_lowercase() == tag.to_lowercase())
        {
            tags.push(tag.to_owned());
            if tags.len() > 20 {
                return Err(ApiError::bad_request("A dataset can have up to 20 tags."));
            }
        }
    }
    Ok(tags)
}

pub fn apply(item: &mut Value, body: &Value) -> Result<(), ApiError> {
    if let Some(value) = body.get("tags") {
        item["tags"] = json!(parse(Some(value))?);
    }
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    pub tags: Option<String>,
    pub tag_match: Option<String>,
    pub untagged: Option<bool>,
}

pub fn filter(items: &mut Vec<Value>, query: Filter) -> Result<(), ApiError> {
    let mode = query.tag_match.as_deref().unwrap_or("all");
    if !matches!(mode, "all" | "any") {
        return Err(ApiError::bad_request("TagMatch only supports all or any"));
    }
    let requested = parse(query.tags.map(Value::String).as_ref())?;
    if query.untagged == Some(true) && !requested.is_empty() {
        return Err(ApiError::bad_request(
            "Untagged and tags cannot be used at the same time",
        ));
    }
    items.retain(|item| {
        let tags = parse(item.get("tags")).unwrap_or_default();
        if query.untagged == Some(true) {
            return tags.is_empty();
        }
        let matches = |tag: &String| {
            tags.iter()
                .any(|existing| existing.to_lowercase() == tag.to_lowercase())
        };
        requested.is_empty()
            || if mode == "any" {
                requested.iter().any(matches)
            } else {
                requested.iter().all(matches)
            }
    });
    Ok(())
}
