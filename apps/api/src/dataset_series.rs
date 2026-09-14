//! Dataset-scoped, read-only curves; SQL never receives frame records.
use super::*;
use dataset_reader::{SampleRequest, read_info, selected_sample};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SeriesRequest {
    episode_index: u64,
    #[serde(default)]
    cursor: String,
    max_points: Option<usize>,
    #[serde(default)]
    columns: Vec<String>,
}

fn invalid(message: &str) -> ApiError {
    ApiError::bad_request(format!("LeRobot curves: {message}"))
}

fn numeric_dtype(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "float"
            | "float16"
            | "float32"
            | "float64"
            | "double"
            | "int"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
    )
}

fn feature(key: &str, value: &Value) -> Option<Value> {
    if !(key == "observation.state"
        || key.starts_with("observation.state.")
        || key == "action"
        || key.starts_with("action."))
        || key.len() > 256
        || key.chars().any(char::is_control)
    {
        return None;
    }
    let dtype = value["dtype"].as_str()?;
    if !numeric_dtype(dtype) {
        return None;
    }
    let shape = value["shape"].as_array()?;
    let dimensions = match shape.as_slice() {
        [] => 1,
        [size] => size.as_u64().filter(|n| (1..=64).contains(n))? as usize,
        _ => return None,
    };
    let names: Vec<_> = (0..dimensions)
        .map(|i| {
            value["names"]
                .as_array()
                .and_then(|names| names.get(i))
                .and_then(Value::as_str)
                .filter(|n| !n.is_empty() && n.len() <= 256 && !n.chars().any(char::is_control))
                .map(String::from)
                .unwrap_or_else(|| format!("{key}[{i}]"))
        })
        .collect();
    let unit = value["unit"]
        .as_str()
        .filter(|s| s.len() <= 64 && !s.chars().any(char::is_control));
    Some(
        json!({"key":key,"label":key,"dtype":dtype,"dimensions":dimensions,"names":names,"unit":unit,"scalar":shape.is_empty()}),
    )
}

fn select_features(info: &Value, columns: &[String]) -> Result<Vec<Value>, ApiError> {
    if columns.len() > 2 || columns.iter().any(|s| s.len() > 256) {
        return Err(invalid("select at most two state/action features"));
    }
    let candidates: Vec<_> = info["features"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| feature(k, v))
        .collect();
    let selected = if columns.is_empty() {
        candidates.into_iter().take(2).collect::<Vec<_>>()
    } else {
        if columns.len() == 2 && columns[0] == columns[1] {
            return Err(invalid("feature selections must be distinct"));
        }
        columns.iter().map(|key| candidates.iter().find(|f| f["key"] == *key).cloned()
            .ok_or_else(|| invalid("only declared numeric scalar or vector state/action features are supported"))).collect::<Result<Vec<_>,_>>()?
    };
    if selected.is_empty()
        || selected
            .iter()
            .map(|f| f["dimensions"].as_u64().unwrap_or(0))
            .sum::<u64>()
            > 64
    {
        return Err(invalid(
            "select between 1 and 64 declared state/action dimensions",
        ));
    }
    Ok(selected)
}

fn shape_curves(
    decoded: &Value,
    features: &[Value],
    sample: &Value,
    max_points: usize,
) -> Result<Value, ApiError> {
    let length = sample["length"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= 200_000)
        .ok_or_else(|| invalid("episode exceeds the 200,000-frame preview limit"))?;
    let episode = sample["episodeIndex"]
        .as_u64()
        .ok_or_else(|| invalid("episode identity missing"))?;
    if decoded["matchedRows"].as_u64() != Some(length) {
        return Err(ApiError::conflict(
            "Decoded episode frame count differs from its metadata; curves were not presented as complete",
        ));
    }
    let rows = decoded["rows"]
        .as_array()
        .filter(|rows| !rows.is_empty() && rows.len() <= max_points)
        .ok_or_else(|| invalid("invalid decoded curve window"))?;
    if rows.len() != (length as usize).min(max_points) {
        return Err(invalid("unexpected curve sampling size"));
    }
    let mut points = Vec::with_capacity(rows.len());
    let mut previous: Option<(u64, f64)> = None;
    let range = sample.get("datasetRowRange");
    let mut nulls = 0usize;
    let mut series: Vec<Value> = features.iter().flat_map(|f| (0..f["dimensions"].as_u64().unwrap()).map(move |dimension| {
        json!({"key":f["key"],"dimension":dimension,"label":f["names"][dimension as usize],"unit":f["unit"],"values":[]})
    })).collect();
    for row in rows {
        if row["episode_index"].as_u64() != Some(episode) {
            return Err(invalid("decoded row belongs to a different episode"));
        }
        let frame = row["frame_index"]
            .as_u64()
            .filter(|n| *n < length)
            .ok_or_else(|| invalid("invalid episode frame index"))?;
        let timestamp = row["timestamp"]
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .ok_or_else(|| {
                invalid("actual finite timestamps are required; FPS is not used to fabricate time")
            })?;
        if previous.is_some_and(|(f, t)| frame <= f || timestamp <= t) {
            return Err(invalid(
                "frame indexes and timestamps must strictly increase",
            ));
        }
        previous = Some((frame, timestamp));
        if let (Some(range), Some(index)) = (range, row["index"].as_u64()) {
            if index < range["from"].as_u64().unwrap_or(u64::MAX)
                || index >= range["toExclusive"].as_u64().unwrap_or(0)
            {
                return Err(invalid(
                    "global frame index does not match episode metadata",
                ));
            }
        }
        points.push(json!({"frameIndex":frame,"timestamp":timestamp}));
        let mut offset = 0;
        for f in features {
            let key = f["key"].as_str().unwrap();
            let dims = f["dimensions"].as_u64().unwrap() as usize;
            let values = if f["scalar"] == true {
                vec![
                    row.get(key)
                        .cloned()
                        .ok_or_else(|| invalid("selected scalar column missing"))?,
                ]
            } else {
                row.get(key)
                    .and_then(Value::as_array)
                    .filter(|v| v.len() == dims)
                    .cloned()
                    .ok_or_else(|| {
                        invalid("decoded vector shape differs from declared feature dimensions")
                    })?
            };
            for (i, value) in values.iter().enumerate() {
                let value = match value {
                    Value::Null => {
                        nulls += 1;
                        Value::Null
                    }
                    Value::Number(n)
                        if n.as_i64()
                            .is_some_and(|v| v.unsigned_abs() > 9_007_199_254_740_991)
                            || n.as_u64().is_some_and(|v| v > 9_007_199_254_740_991) =>
                    {
                        return Err(invalid(
                            "integer curve values exceed the browser's exact numeric range",
                        ));
                    }
                    Value::Number(n) if n.as_f64().is_some_and(f64::is_finite) => value.clone(),
                    _ => return Err(invalid("curve values must be numbers or explicit gaps")),
                };
                series[offset + i]["values"]
                    .as_array_mut()
                    .unwrap()
                    .push(value);
            }
            offset += dims;
        }
    }
    if points[0]["frameIndex"] != 0 || points.last().unwrap()["frameIndex"] != length - 1 {
        return Err(invalid("preview sampling must preserve episode endpoints"));
    }
    let mut warnings = vec![json!(
        "Values and timestamps are decoded from the source Parquet. Uniform preview sampling can omit short transients. Playback alignment uses validated episode timestamps and declared video offsets, not verified media PTS or hardware synchronization; physical units are not inferred."
    )];
    if nulls > 0 {
        warnings.push(json!(format!(
            "{nulls} unavailable values are shown as curve gaps, not zeros."
        )));
    }
    Ok(
        json!({"episodeIndex":episode,"features":features,"series":series,"points":points,
        "sampling":{"method":if length as usize > rows.len() {"uniform"} else {"full"},"matchedRows":length,"returnedPoints":rows.len(),"partial":false,"scannedRows":decoded["scannedRows"]},
        "warnings":warnings,"readOnly":true,"synchronizationVerified":false}),
    )
}

/// Validate a shared *episode* clock without claiming video PTS/hardware sync.
/// Unsupported mappings leave independent curves and video previews available.
fn playback_timeline(decoded: &Value, sample: &Value, points: &Value) -> Value {
    let unsupported = |code: &str, reason: &str| {
        json!({"status":"unsupported","basis":"lerobot_episode_timestamps",
            "reasonCode":code,"reason":reason,"synchronizationVerified":false,"streams":[]})
    };
    let Some(fps) = sample["fps"]
        .as_f64()
        .filter(|n| n.is_finite() && *n > 0.0 && *n <= 10000.0)
    else {
        return unsupported(
            "invalid_fps",
            "A finite positive declared frame rate is required for linked playback.",
        );
    };
    let Some(length) = sample["length"].as_u64().filter(|n| *n > 0) else {
        return unsupported("invalid_length", "The episode has no valid frame count.");
    };
    let clock = &decoded["clock"];
    let finite = |value: &Value| value.as_f64().filter(|n| n.is_finite());
    let (Some(first), Some(last), Some(error)) = (
        finite(&clock["firstTimestamp"]),
        finite(&clock["lastTimestamp"]),
        finite(&clock["maxFrameTimeErrorSeconds"]),
    ) else {
        return unsupported(
            "missing_clock_evidence",
            "Every source frame timestamp must be validated before linked playback.",
        );
    };
    if clock["validatedFrames"].as_u64() != Some(length)
        || finite(&clock["fps"]) != Some(fps)
        || points
            .as_array()
            .and_then(|p| p.first())
            .and_then(|p| finite(&p["timestamp"]))
            != Some(first)
        || points
            .as_array()
            .and_then(|p| p.last())
            .and_then(|p| finite(&p["timestamp"]))
            != Some(last)
    {
        return unsupported(
            "inconsistent_clock_evidence",
            "The validated clock does not match this episode's curve endpoints.",
        );
    }
    // At most 1 ms, or 5% of a frame at high frame rates. This accommodates
    // float timestamp representation, not arbitrary clock shifts or drift.
    let tolerance = (0.05 / fps).clamp(0.000_001, 0.001);
    if first != 0.0 {
        return unsupported(
            "nonzero_episode_origin",
            "Episode timestamps do not start at zero; an explicit clock mapping is required. No automatic offset was applied.",
        );
    }
    if last <= 0.0 || error < 0.0 || error > tolerance {
        return unsupported(
            "unsupported_episode_clock",
            "Source frame timestamps do not match the declared episode-relative frame clock within the allowed tolerance.",
        );
    }
    let Some(streams) = sample["streams"]
        .as_array()
        .filter(|s| !s.is_empty() && s.len() <= 32)
    else {
        return unsupported(
            "missing_video_streams",
            "No declared episode video streams are available for linked playback.",
        );
    };
    let expected_duration = length as f64 / fps;
    let mut names = std::collections::HashSet::new();
    let mut validated = Vec::with_capacity(streams.len());
    for stream in streams {
        let (Some(start), Some(end), Some(name), Some(key)) = (
            finite(&stream["startSeconds"]),
            finite(&stream["endSeconds"]),
            stream["name"].as_str(),
            stream["key"].as_str(),
        ) else {
            return unsupported(
                "invalid_video_bounds",
                "A video stream has incomplete or invalid metadata bounds.",
            );
        };
        if start < 0.0 || end <= start || name.is_empty() || key.is_empty() || !names.insert(name) {
            return unsupported(
                "invalid_video_bounds",
                "Video stream names and finite increasing bounds are required.",
            );
        }
        if !matches!(
            stream["boundsSource"].as_str(),
            Some("v3_episode_metadata" | "episode_metadata")
        ) {
            return unsupported(
                "unsupported_bounds_source",
                "Video offsets must come from this episode's LeRobot metadata.",
            );
        }
        if (end - start - expected_duration).abs() > tolerance {
            return unsupported(
                "inconsistent_video_duration",
                "A declared video segment duration does not match the episode frame count and frame rate.",
            );
        }
        if start + first < start || start + last >= end {
            return unsupported(
                "timestamp_outside_video",
                "Actual episode timestamps fall outside a declared video segment.",
            );
        }
        validated.push(json!({"name":name,"key":key,"startSeconds":start,"endSeconds":end,"boundsSource":stream["boundsSource"]}));
    }
    json!({"status":"ready","basis":"lerobot_episode_timestamps","startSeconds":0.0,
        "endSeconds":last,"fps":fps,"streams":validated,"synchronizationVerified":false,
        "validation":{"allFrameTimestamps":true,"validatedFrames":length,
            "maxFrameTimeErrorSeconds":error,"toleranceSeconds":tolerance},
        "mapping":"video_time = stream.startSeconds + episode_time"})
}

pub(crate) async fn read(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(request): Json<SeriesRequest>,
) -> Result<Json<Value>, ApiError> {
    // Check enablement before any source I/O, including malformed user requests.
    plugins::ensure_enabled(&state, "builtin.lerobot").await?;
    let max_points = request.max_points.unwrap_or(256);
    if !(2..=512).contains(&max_points) || request.cursor.len() > 8192 || request.columns.len() > 2
    {
        return Err(invalid(
            "maxPoints must be 2..512 with at most two selected features",
        ));
    }
    let reader = read_info(&state, &id).await?;
    if reader.description["capabilities"]["readFrameValues"] != true {
        return Err(ApiError::conflict(
            "State/action curves require the trusted PyArrow reader runtime",
        ));
    }
    let features = select_features(&reader.info, &request.columns)?;
    let sample = selected_sample(
        &state,
        &id,
        &reader,
        &SampleRequest {
            episode_index: request.episode_index,
            cursor: request.cursor,
        },
    )
    .await?;
    if sample["length"]
        .as_u64()
        .is_none_or(|n| n == 0 || n > 200_000)
    {
        return Err(invalid("episode exceeds the 200,000-frame preview limit"));
    }
    let path = sample["dataPath"]
        .as_str()
        .filter(|p| p.ends_with(".parquet"))
        .ok_or_else(|| invalid("episode has no declared Parquet data path"))?;
    let (storage, key, file) = dataset_preview::resolve_object(
        &state,
        &id,
        &dataset_preview::ObjectRequest {
            key: path.into(),
            etag: None,
        },
    )
    .await?;
    let size = file["Size"]
        .as_u64()
        .ok_or_else(|| invalid("data object size missing"))?;
    let etag = file["ETag"]
        .as_str()
        .filter(|e| !e.is_empty())
        .ok_or_else(|| invalid("data object revision missing"))?;
    let mut operation = json!({"operation":"series","columns":features.iter().map(|f| f["key"].clone()).collect::<Vec<_>>(),"episodeIndex":request.episode_index,"maxPoints":max_points,"fps":sample["fps"]});
    if let Some(range) = sample.get("datasetRowRange") {
        operation["indexStart"] = range["from"].clone();
        operation["indexEnd"] = range["toExclusive"].clone();
    }
    let decoded = parquet_reader::decode(&storage, &key, size, etag, operation).await?;
    dataset_preview::resolve_object(
        &state,
        &id,
        &dataset_preview::ObjectRequest {
            key: path.into(),
            etag: Some(etag.into()),
        },
    )
    .await?;
    dataset_preview::resolve_object(
        &state,
        &id,
        &dataset_preview::ObjectRequest {
            key: sample["indexKey"].as_str().unwrap_or_default().into(),
            etag: sample["indexEtag"].as_str().map(String::from),
        },
    )
    .await?;
    let current = read_info(&state, &id).await?;
    if current.digest != reader.digest
        || current.dataset["sourceUri"] != reader.dataset["sourceUri"]
    {
        return Err(ApiError::conflict(
            "Dataset metadata changed during curve reading; refresh the episode list",
        ));
    }
    let mut result = shape_curves(&decoded, &features, &sample, max_points)?;
    result["timeline"] = playback_timeline(&decoded, &sample, &result["points"]);
    result["datasetId"] = json!(id);
    result["plugin"] = json!({"id":reader.plugin["id"],"version":reader.plugin["version"],"digest":reader.plugin["digest"]});
    result["source"] = json!({"key":path,"etag":etag,"objectBytes":size,"bytesRead":decoded["bytesRead"],"rangeRequests":decoded["rangeRequests"],"rowGroupsRead":decoded["selectedRowGroups"],"indexKey":sample["indexKey"],"indexEtag":sample["indexEtag"],"metadataDigest":reader.digest});
    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn info() -> Value {
        json!({"features":{"observation.state":{"dtype":"float32","shape":[2],"names":["x","quaternion_x"]},"action":{"dtype":"float32","shape":[2]},"image":{"dtype":"uint8","shape":[480,640,3]}}})
    }
    fn sample() -> Value {
        json!({"episodeIndex":42,"length":2,"datasetRowRange":{"from":1000,"toExclusive":1002}})
    }
    fn decoded() -> Value {
        json!({"matchedRows":2,"scannedRows":100,"rows":[{"episode_index":42,"frame_index":0,"timestamp":0.0,"index":1000,"observation.state":[1.0,null]}, {"episode_index":42,"frame_index":1,"timestamp":0.033,"index":1001,"observation.state":[2.0,0.2]}]})
    }
    #[test]
    fn only_declared_bounded_numeric_features() {
        assert!(select_features(&info(), &["image".into()]).is_err());
        assert!(select_features(&info(), &["action".into(), "action".into()]).is_err());
        assert!(feature("action", &json!({"dtype":"float32","shape":[65]})).is_none());
        assert!(feature("action", &json!({"dtype":"float32","shape":[2,2]})).is_none());
        assert!(feature("action", &json!({"dtype":"string","shape":[2]})).is_none());
        assert_eq!(
            select_features(&info(), &["observation.state".into()]).unwrap()[0]["unit"],
            Value::Null
        );
    }
    #[test]
    fn real_timestamps_global_indexes_and_gaps_are_preserved() {
        let result = shape_curves(
            &decoded(),
            &select_features(&info(), &["observation.state".into()]).unwrap(),
            &sample(),
            256,
        )
        .unwrap();
        assert_eq!(result["points"][1]["timestamp"], 0.033);
        assert_eq!(result["series"][1]["values"][0], Value::Null);
        assert_eq!(result["series"][1]["label"], "quaternion_x");
        assert_eq!(result["sampling"]["method"], "full");
        assert_eq!(result["synchronizationVerified"], false);
    }
    #[test]
    fn incorrect_episode_shape_time_and_incomplete_data_fail_closed() {
        let features = select_features(&info(), &["observation.state".into()]).unwrap();
        for (pointer, value) in [
            (
                "/rows/0/observation.state/0",
                json!(9_007_199_254_740_992u64),
            ),
            ("/matchedRows", json!(1)),
            ("/rows/1/episode_index", json!(1)),
            ("/rows/1/timestamp", json!(0)),
            ("/rows/1/index", json!(1)),
            ("/rows/1/observation.state", json!([1])),
            ("/rows/0/frame_index", json!(1)),
        ] {
            let mut broken = decoded();
            *broken.pointer_mut(pointer).unwrap() = value;
            assert!(
                shape_curves(&broken, &features, &sample(), 256).is_err(),
                "{pointer}"
            );
        }
    }

    fn timeline_fixture() -> (Value, Value, Value) {
        let length = 971;
        let last = 970.0 / 30.0;
        let decoded = json!({"clock":{"validatedFrames":length,"firstTimestamp":0.0,
            "lastTimestamp":last,"fps":30.0,"maxFrameTimeErrorSeconds":0.000_001}});
        let sample = json!({"length":length,"fps":30.0,"streams":[
            {"name":"camera.left","key":"videos/left.mp4","startSeconds":370.7333333333333,
                "endSeconds":403.1,"boundsSource":"v3_episode_metadata"},
            {"name":"camera.right","key":"videos/right.mp4","startSeconds":5.0,
                "endSeconds":5.0 + length as f64 / 30.0,"boundsSource":"v3_episode_metadata"}]});
        let points = json!([{"timestamp":0.0},{"timestamp":last}]);
        (decoded, sample, points)
    }

    #[test]
    fn episode_timeline_preserves_actual_time_and_distinct_stream_offsets() {
        let (decoded, sample, points) = timeline_fixture();
        let result = playback_timeline(&decoded, &sample, &points);
        assert_eq!(result["status"], "ready");
        assert_eq!(result["endSeconds"], points[1]["timestamp"]);
        assert_eq!(result["streams"][0]["startSeconds"], 370.7333333333333);
        assert_eq!(result["streams"][1]["startSeconds"], 5.0);
        assert_eq!(result["synchronizationVerified"], false);
        assert_eq!(result["validation"]["validatedFrames"], 971);
    }

    #[test]
    fn nonzero_or_inconsistent_episode_clocks_disable_linking_without_hiding_curves() {
        let (decoded, sample, points) = timeline_fixture();
        for (pointer, value, reason) in [
            (
                "/clock/validatedFrames",
                json!(970),
                "inconsistent_clock_evidence",
            ),
            ("/clock/fps", json!(29.0), "inconsistent_clock_evidence"),
            (
                "/clock/maxFrameTimeErrorSeconds",
                json!(0.002),
                "unsupported_episode_clock",
            ),
        ] {
            let mut broken = decoded.clone();
            *broken.pointer_mut(pointer).unwrap() = value;
            assert_eq!(
                playback_timeline(&broken, &sample, &points)["reasonCode"],
                reason
            );
        }
        let mut shifted = decoded.clone();
        let mut shifted_points = points.clone();
        shifted["clock"]["firstTimestamp"] = json!(0.000_000_1);
        shifted_points[0]["timestamp"] = json!(0.000_000_1);
        assert_eq!(
            playback_timeline(&shifted, &sample, &shifted_points)["reasonCode"],
            "nonzero_episode_origin"
        );
        assert_eq!(
            playback_timeline(&json!({}), &sample, &points)["status"],
            "unsupported"
        );
    }

    #[test]
    fn invalid_fps_duration_bounds_and_timestamp_overrun_disable_linking() {
        let (decoded, sample, points) = timeline_fixture();
        for (pointer, value) in [
            ("/fps", json!(0)),
            ("/fps", json!("30")),
            ("/fps", Value::Null),
            ("/streams/0/startSeconds", json!(-1)),
            ("/streams/0/endSeconds", json!(402.0)),
            ("/streams/1/endSeconds", json!(38.0)),
            ("/streams/1/name", json!("camera.left")),
            ("/streams/0/boundsSource", json!("guess")),
            ("/streams", json!([])),
        ] {
            let mut broken = sample.clone();
            *broken.pointer_mut(pointer).unwrap() = value;
            assert_eq!(
                playback_timeline(&decoded, &broken, &points)["status"],
                "unsupported",
                "{pointer}"
            );
        }
        let mut overrun = decoded.clone();
        let mut overrun_points = points.clone();
        overrun["clock"]["lastTimestamp"] = json!(40.0);
        overrun_points[1]["timestamp"] = json!(40.0);
        assert_eq!(
            playback_timeline(&overrun, &sample, &overrun_points)["reasonCode"],
            "timestamp_outside_video"
        );
    }
}
