//! Bounded discovery metadata. Catalog declarations never certify data or authorize execution.
use crate::*;

pub const FACETS: [&str; 6] = [
    "organizations",
    "formats",
    "modalities",
    "embodiments",
    "tasks",
    "scenes",
];
pub const COUNTS: [&str; 4] = ["episodeCount", "frameCount", "durationSeconds", "sizeBytes"];

pub fn empty() -> Value {
    json!({"schemaVersion":1})
}

pub fn normalize(value: &Value) -> Result<Value, ApiError> {
    let object = value
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Catalog must be a JSON object"))?;
    if value.to_string().len() > 16 * 1024 {
        return Err(ApiError::bad_request(
            "catalog maximum 16 KiB; complete Schema, index and report requested in files referenced by artifices",
        ));
    }
    let allowed = ["schemaVersion", "sampleUnit", "statistics", "evidence"];
    if object
        .keys()
        .any(|k| !FACETS.contains(&k.as_str()) && !allowed.contains(&k.as_str()))
    {
        return Err(ApiError::bad_request(
            "Catalog contains unsupported fields; detailed semantics description, file references artifices",
        ));
    }
    if object.get("schemaVersion").is_some_and(|v| *v != 1) {
        return Err(ApiError::bad_request("Catalog.chemaVersion must be 1"));
    }
    let mut result = empty();
    for field in FACETS {
        if let Some(value) = object.get(field) {
            let entries = value.as_array().filter(|v| v.len() <= 32).ok_or_else(|| {
                ApiError::bad_request(format!(
                    "Catalog. {field} must have a string array of up to 32 Divisions"
                ))
            })?;
            let mut values = Vec::new();
            for value in entries {
                let text = value
                    .as_str()
                    .map(str::trim)
                    .filter(|v| {
                        !v.is_empty() && v.chars().count() <= 80 && !v.chars().any(char::is_control)
                    })
                    .ok_or_else(|| {
                        ApiError::bad_request(format!("Catalog. {field} each with 1-80 characters"))
                    })?;
                let text = text.to_lowercase();
                if !values.contains(&text) {
                    values.push(text);
                }
            }
            result[field] = json!(values);
        }
    }
    if let Some(unit) = object.get("sampleUnit") {
        let unit = unit
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 80 && !s.chars().any(char::is_control))
            .ok_or_else(|| {
                ApiError::bad_request(
                    "Catalog. sampleUnit must be a 1-80 byte string; omitted when unknown",
                )
            })?;
        result["sampleUnit"] = json!(unit.to_lowercase());
    }
    if let Some(statistics) = object.get("statistics") {
        let stats = statistics
            .as_object()
            .ok_or_else(|| ApiError::bad_request("Catalog.statistics must be objects"))?;
        if stats.keys().any(|k| !COUNTS.contains(&k.as_str())) {
            return Err(ApiError::bad_request(
                "Statuss only support emisodeCount/ fameCount/duringSeconds/sizeBytes",
            ));
        }
        for (key, value) in stats {
            let valid = if key == "durationSeconds" {
                value
                    .as_f64()
                    .is_some_and(|n| n.is_finite() && (0.0..=9_007_199_254_740_991.0).contains(&n))
            } else {
                value.as_u64().is_some_and(|n| n <= 9_007_199_254_740_991)
            };
            if !valid {
                return Err(ApiError::bad_request(format!(
                    "Catalog.statistics. {key} must be valid and not negative; the number must be integer and omitted when unknown"
                )));
            }
        }
        result["statistics"] = statistics.clone();
    }
    // Public clients cannot claim an observation or a quality certification.
    if !object.is_empty() && result.as_object().unwrap().len() > 1 {
        result["evidence"] = json!({"source":"declared","notice":"Discovery metadata only; not quality or execution evidence."});
    }
    if result.to_string().len() > 16 * 1024 {
        return Err(ApiError::bad_request(
            "Normalized catalog exceeding 16 KiB, shrink summary",
        ));
    }
    Ok(result)
}

pub fn apply(item: &mut Value, body: &Value) -> Result<(), ApiError> {
    if let Some(value) = body.get("catalog") {
        item["catalog"] = normalize(value)?;
    }
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Search {
    pub q: Option<String>,
    pub name: Option<String>,
    pub version: Option<String>,
    pub lifecycle: Option<String>,
    pub storage_backend_id: Option<String>,
    pub organization: Option<String>,
    pub format: Option<String>,
    pub modality: Option<String>,
    pub embodiment: Option<String>,
    pub task: Option<String>,
    pub scene: Option<String>,
    pub sample_unit: Option<String>,
    pub min_episodes: Option<u64>,
    pub max_episodes: Option<u64>,
    pub tags: Option<String>,
    pub tag_match: Option<String>,
    pub untagged: Option<bool>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

impl repository::MetadataRepository {
    pub async fn search_datasets(&self, query: &Search) -> Result<Value, ApiError> {
        let limit = query.limit.unwrap_or(50);
        let offset = query.offset.unwrap_or(0);
        if !(1..=100).contains(&limit) || !(0..=1_000_000).contains(&offset) {
            return Err(ApiError::bad_request(
                "I'm gonna have to be 1-100, offset, 0-100,000.",
            ));
        }
        if query
            .min_episodes
            .zip(query.max_episodes)
            .is_some_and(|(a, b)| a > b)
        {
            return Err(ApiError::bad_request(
                "MinEpisodes cannot be greater than maxEpisodes",
            ));
        }
        let mut conditions = vec!["1=1".to_string()];
        let mut bindings: Vec<String> = vec![];
        let mut bind = |value: String| {
            bindings.push(value);
            self.sql("?", &format!("${}", bindings.len())).to_owned()
        };
        for (field, value) in [
            ("name", &query.name),
            ("version", &query.version),
            ("lifecycle", &query.lifecycle),
        ] {
            if let Some(value) = value {
                conditions.push(format!("{field} = {}", bind(value.trim().into())));
            }
        }
        let extract = |path: &str| {
            self.sql(
                &format!("json_extract(metadata_json, '$.{path}')"),
                &format!("metadata_json::jsonb #>> '{{{}}}'", path.replace('.', ",")),
            )
            .to_owned()
        };
        if let Some(value) = &query.storage_backend_id {
            conditions.push(format!(
                "{} = {}",
                "storage_backend_id",
                bind(value.clone())
            ));
        }
        if let Some(value) = &query.sample_unit {
            conditions.push(format!(
                "{} = {}",
                extract("attributes.sampleUnit"),
                bind(value.trim().to_lowercase())
            ));
        }
        if let Some(value) = query.q.as_deref().filter(|q| !q.trim().is_empty()) {
            if value.len() > 512 {
                return Err(ApiError::bad_request("Search words up to 512 bytes"));
            }
            let pattern = format!(
                "%{}%",
                value
                    .trim()
                    .to_lowercase()
                    .replace('!', "!!")
                    .replace('%', "!%")
                    .replace('_', "!_")
            );
            let fields = [
                "id".to_string(),
                "name".into(),
                "source_uri".into(),
                "readme".into(),
            ];
            conditions.push(format!(
                "({})",
                fields
                    .iter()
                    .map(|f| format!("LOWER({f}) LIKE {} ESCAPE '!'", bind(pattern.clone())))
                    .collect::<Vec<_>>()
                    .join(" OR ")
            ));
        }
        let has = |path: &str, parameter: &str| {
            if path == "tags" {
                return self.sql(&format!("EXISTS (SELECT 1 FROM json_each(tags_json) WHERE LOWER(value) = {parameter})"),&format!("EXISTS (SELECT 1 FROM jsonb_array_elements_text(tags_json) AS facet(value) WHERE LOWER(value) = {parameter})")).to_owned();
            }
            self.sql(
            &format!("EXISTS (SELECT 1 FROM json_each(metadata_json, '$.{path}') WHERE LOWER(value) = {parameter})"),
            &format!("EXISTS (SELECT 1 FROM jsonb_array_elements_text(COALESCE(metadata_json::jsonb #> '{{{}}}', '[]'::jsonb)) AS facet(value) WHERE LOWER(value) = {parameter})",path.replace('.',","))).to_owned()
        };
        for (field, value) in [
            ("organizations", &query.organization),
            ("formats", &query.format),
            ("modalities", &query.modality),
            ("embodiments", &query.embodiment),
            ("tasks", &query.task),
            ("scenes", &query.scene),
        ] {
            if let Some(value) = value {
                conditions.push(has(
                    &format!("attributes.{field}"),
                    &bind(value.trim().to_lowercase()),
                ));
            }
        }
        for (value, op) in [(query.min_episodes, ">="), (query.max_episodes, "<=")] {
            if let Some(value) = value {
                if value > 9_007_199_254_740_991 {
                    return Err(ApiError::bad_request("Episode Exceeded"));
                }
                conditions.push(format!(
                    "CAST({} AS BIGINT) {op} CAST({} AS BIGINT)",
                    extract("attributes.statistics.episodeCount"),
                    bind(value.to_string())
                ));
            }
        }
        let tags = dataset_tags::parse(query.tags.as_ref().map(|s| json!(s)).as_ref())?;
        let mode = query.tag_match.as_deref().unwrap_or("all");
        if !["all", "any"].contains(&mode) || (query.untagged == Some(true) && !tags.is_empty()) {
            return Err(ApiError::bad_request("Tab Filter Group Invalid"));
        }
        if query.untagged == Some(true) {
            conditions.push(
                self.sql(
                    "json_array_length(tags_json)=0",
                    "jsonb_array_length(tags_json)=0",
                )
                .into(),
            );
        }
        if !tags.is_empty() {
            let terms = tags
                .iter()
                .map(|tag| has("tags", &bind(tag.to_lowercase())))
                .collect::<Vec<_>>();
            conditions.push(format!(
                "({})",
                terms.join(if mode == "any" { " OR " } else { " AND " })
            ));
        }
        if self.record_services.is_some() {
            conditions.push("deleted_at IS NULL".into());
        }
        let predicate = conditions.join(" AND ");
        let count_sql = format!("SELECT COUNT(*) FROM dataset_versions WHERE {predicate}");
        let mut count = sqlx::query_scalar::<_, i64>(&count_sql);
        for value in &bindings {
            count = count.bind(value);
        }
        let total = count
            .fetch_one(&self.pool)
            .await
            .map_err(anyhow::Error::from)?;
        let limit_parameter = self
            .sql("?", &format!("${}", bindings.len() + 1))
            .to_owned();
        let offset_parameter = self
            .sql("?", &format!("${}", bindings.len() + 2))
            .to_owned();
        let columns = self.card_columns().await.map_err(anyhow::Error::from)?;
        let sql = format!(
            "SELECT {columns} FROM dataset_versions WHERE {predicate} ORDER BY updated_at DESC,id LIMIT CAST({limit_parameter} AS BIGINT) OFFSET CAST({offset_parameter} AS BIGINT)"
        );
        let mut select = sqlx::query(&sql);
        for value in &bindings {
            select = select.bind(value);
        }
        let rows = select
            .bind(limit.to_string())
            .bind(offset.to_string())
            .fetch_all(&self.pool)
            .await
            .map_err(anyhow::Error::from)?;
        let mut items = Vec::new();
        for row in rows {
            let item = crate::dataset_card::decode(&row)?;
            items.push(json!({"id":item["id"],"version":item["version"],"revision":item["revision"],"name":item["name"],"tags":item["tags"],"sourceUri":item["sourceUri"],"storageBackendId":item["storageBackendId"],"lifecycle":item["lifecycle"],"catalog":item["catalog"],"description":item["description"].as_str().unwrap_or("").chars().take(240).collect::<String>(),"createdAt":item["createdAt"],"updatedAt":item["updatedAt"]}));
        }
        Ok(
            json!({"items":items,"pagination":{"total":total,"limit":limit,"offset":offset,"hasMore":(offset + items.len() as i64) < total},"summaryOnly":true}),
        )
    }

    pub async fn dataset_name_exists(
        &self,
        name: &str,
        version: &str,
        except: &str,
    ) -> anyhow::Result<bool> {
        let active = self.active_dataset_filter();
        let sqlite = format!(
            "SELECT COUNT(*) FROM dataset_versions WHERE name=? AND version=? AND id<>?{active}"
        );
        let pg = format!(
            "SELECT COUNT(*) FROM dataset_versions WHERE name=$1 AND version=$2 AND id<>$3{active}"
        );
        let sql = self.sql(&sqlite, &pg);
        Ok(sqlx::query_scalar::<_, i64>(sql)
            .bind(name)
            .bind(version)
            .bind(except)
            .fetch_one(&self.pool)
            .await?
            > 0)
    }
}

pub async fn search(
    State(state): State<Arc<AppState>>,
    Query(query): Query<Search>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(state.repository.search_datasets(&query).await?))
}
