//! Split physical storage; the old in-process DTO is a projection, never a second persisted card.
use crate::*;
use sqlx::Row;

pub fn resources(artifacts: &Value) -> Value {
    json!(
        artifacts
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, value)| json!({"key":key,"role":key,"config":value}))
            .collect::<Vec<_>>()
    )
}
pub fn artifacts(resources: &Value) -> Result<Value, ApiError> {
    if resources.to_string().len() > 96 * 1024 {
        return Err(ApiError::bad_request(
            "Resources exceeding 96 KiB (including reference packaging)",
        ));
    }
    let list = resources
        .as_array()
        .filter(|v| v.len() <= 64)
        .ok_or_else(|| ApiError::bad_request("Resources must be an array of up to 64 items"))?;
    let mut result = serde_json::Map::new();
    for entry in list {
        let key = entry["key"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 120)
            .ok_or_else(|| ApiError::bad_request("You can't be empty."))?;
        if entry["role"].as_str().is_none_or(str::is_empty) || result.contains_key(key) {
            return Err(ApiError::bad_request("♪ You can't repeat ♪"));
        }
        if entry.get("config").is_some()
            && entry.as_object().is_some_and(|o| {
                o.keys()
                    .any(|k| !["key", "role", "config"].contains(&k.as_str()))
            })
        {
            return Err(ApiError::bad_request(
                "config cannot be confused with the direct reference field",
            ));
        }
        let value = if let Some(config) = entry.get("config") {
            config.clone()
        } else {
            let mut value = entry.clone();
            let o = value
                .as_object_mut()
                .ok_or_else(|| ApiError::bad_request("The object must be the object."))?;
            o.remove("key");
            o.remove("role");
            if value.get("path").is_some() == value.get("uri").is_some() {
                return Err(ApiError::bad_request("Resources must provide path or uri"));
            }
            if value
                .get("path")
                .or_else(|| value.get("uri"))
                .and_then(Value::as_str)
                .is_none_or(|v| v.trim().is_empty())
            {
                return Err(ApiError::bad_request(
                    "Resource.path/uri must be a non-empty string",
                ));
            }
            value
        };
        result.insert(key.into(), value);
    }
    let result = Value::Object(result);
    if result.to_string().len() > 65536 {
        return Err(ApiError::bad_request("Resources over 64 KiB"));
    }
    Ok(result)
}
pub fn attributes(catalog: &Value) -> Value {
    let mut value = catalog.clone();
    if let Some(o) = value.as_object_mut() {
        o.remove("schemaVersion");
        o.remove("evidence");
    }
    value
}
pub fn packed(item: &Value) -> Value {
    let bindings = item
        .get("resources")
        .filter(|r| artifacts(r).is_ok_and(|a| a == item["artifacts"]))
        .cloned()
        .unwrap_or_else(|| resources(&item["artifacts"]));
    json!({"schemaVersion":1,"attributes":attributes(&item["catalog"]),"resources":bindings})
}
pub fn public(item: &Value) -> Value {
    let mut out = item.clone();
    let o = out.as_object_mut().unwrap();
    o.remove("description");
    o.remove("catalog");
    o.remove("artifacts");
    o.remove("resources");
    out["card"] = json!({"schemaVersion":1,"attributes":attributes(&item["catalog"]),"readme":item["description"],"resources":packed(item)["resources"]});
    out
}
pub fn decode(row: &sqlx::any::AnyRow) -> anyhow::Result<Value> {
    let metadata: Value = serde_json::from_str(row.try_get("metadata_json")?)?;
    if row.try_get::<String, _>("readme").is_err() {
        return Ok(metadata);
    }
    let catalog = dataset_catalog::normalize(&metadata["attributes"])
        .map_err(|e| anyhow::anyhow!(e.message))?;
    let mut item = json!({"id":row.try_get::<String,_>("id")?,"name":row.try_get::<String,_>("name")?,"version":row.try_get::<String,_>("version")?,"lifecycle":row.try_get::<String,_>("lifecycle")?,"sourceUri":row.try_get::<Option<String>,_>("source_uri")?.unwrap_or_default(),"storageBackendId":row.try_get::<Option<String>,_>("storage_backend_id")?,"tags":serde_json::from_str::<Value>(row.try_get("tags_json")?)?,"description":row.try_get::<String,_>("readme")?,"catalog":catalog,"artifacts":artifacts(&metadata["resources"]).map_err(|e|anyhow::anyhow!(e.message))?,"revision":row.try_get::<i64,_>("revision")?,"createdAt":row.try_get::<String,_>("created_at")?,"updatedAt":row.try_get::<String,_>("updated_at")?});
    if metadata["resources"] != resources(&item["artifacts"]) {
        item["resources"] = metadata["resources"].clone();
    }
    Ok(item)
}
impl MetadataRepository {
    pub(crate) async fn has_card_columns(&self) -> anyhow::Result<bool> {
        let sql=self.sql("SELECT COUNT(*) FROM pragma_table_info('dataset_versions') WHERE name='revision'","SELECT COUNT(*) FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='dataset_versions' AND column_name='revision'");
        Ok(sqlx::query_scalar::<_, i64>(sql)
            .fetch_one(&self.pool)
            .await?
            > 0)
    }
    pub(crate) async fn card_columns(&self) -> anyhow::Result<&'static str> {
        Ok(if self.has_card_columns().await? {
            "id,name,version,lifecycle,external_key,source_uri,CAST(metadata_json AS TEXT) AS metadata_json,storage_backend_id,CAST(tags_json AS TEXT) AS tags_json,readme,revision,created_at,updated_at"
        } else {
            "*"
        })
    }
    pub(crate) async fn migrate_dataset_card(&self) -> anyhow::Result<()> {
        if self.has_card_columns().await? {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query("SELECT * FROM dataset_versions")
            .persistent(false)
            .fetch_all(&mut *tx)
            .await?;
        for sql in ["ALTER TABLE dataset_versions ADD COLUMN storage_backend_id TEXT","ALTER TABLE dataset_versions ADD COLUMN readme TEXT NOT NULL DEFAULT ''","ALTER TABLE dataset_versions ADD COLUMN revision BIGINT NOT NULL DEFAULT 1 CHECK(revision>0)",self.sql("ALTER TABLE dataset_versions ADD COLUMN tags_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(tags_json))","ALTER TABLE dataset_versions ADD COLUMN tags_json JSONB NOT NULL DEFAULT '[]'::jsonb")] {sqlx::query(sql).execute(&mut *tx).await?;}
        sqlx::query("DROP INDEX IF EXISTS idx_dataset_storage")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DROP INDEX IF EXISTS idx_dataset_episode_count")
            .execute(&mut *tx)
            .await?;
        if self.sql("sqlite", "postgres") == "postgres" {
            sqlx::query("ALTER TABLE dataset_versions ALTER COLUMN metadata_json TYPE JSONB USING metadata_json::jsonb").execute(&mut *tx).await?;
        }
        for row in rows {
            let item: Value = serde_json::from_str(row.try_get("metadata_json")?)?;
            dataset_model::validate(&item).map_err(|e| anyhow::anyhow!(e.message))?;
            let metadata = packed(&item);
            // Round-trip all Reader/schema extensions, including legacy scalar references.
            anyhow::ensure!(
                artifacts(&metadata["resources"]).map_err(|e| anyhow::anyhow!(e.message))?
                    == item["artifacts"],
                "Resource migration must be lossless"
            );
            let sql=self.sql("UPDATE dataset_versions SET storage_backend_id=?,tags_json=?,readme=?,metadata_json=? WHERE id=?","UPDATE dataset_versions SET storage_backend_id=$1,tags_json=$2::jsonb,readme=$3,metadata_json=$4::jsonb WHERE id=$5");
            sqlx::query(sql)
                .bind(item["storageBackendId"].as_str())
                .bind(item["tags"].to_string())
                .bind(item["description"].as_str())
                .bind(metadata.to_string())
                .bind(item["id"].as_str())
                .execute(&mut *tx)
                .await?;
        }
        for sql in ["CREATE INDEX idx_dataset_storage ON dataset_versions(storage_backend_id)",self.sql("CREATE INDEX idx_dataset_episode_count ON dataset_versions(CAST(json_extract(metadata_json,'$.attributes.statistics.episodeCount') AS BIGINT))","CREATE INDEX idx_dataset_episode_count ON dataset_versions((CAST(metadata_json #>> '{attributes,statistics,episodeCount}' AS BIGINT)))")] {sqlx::query(sql).execute(&mut *tx).await?;}
        if self.sql("sqlite", "postgres") == "postgres" {
            sqlx::query(
                "CREATE INDEX idx_dataset_tags_gin ON dataset_versions USING GIN(tags_json)",
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
    pub(crate) async fn update_card_tx(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Any>,
        before: &Value,
        item: &Value,
    ) -> anyhow::Result<()> {
        let mut changes: Vec<(&str, Option<String>, bool)> = Vec::new();
        for (key, column) in [
            ("name", "name"),
            ("lifecycle", "lifecycle"),
            ("sourceUri", "source_uri"),
            ("storageBackendId", "storage_backend_id"),
            ("description", "readme"),
        ] {
            if before[key] != item[key] {
                changes.push((column, item[key].as_str().map(str::to_owned), false));
            }
        }
        if before["tags"] != item["tags"] {
            changes.push(("tags_json", Some(item["tags"].to_string()), true));
        }
        if packed(before) != packed(item) {
            changes.push(("metadata_json", Some(packed(item).to_string()), true));
        }
        changes.push((
            "updated_at",
            item["updatedAt"].as_str().map(str::to_owned),
            false,
        ));
        let placeholder = |n| self.sql("?", &format!("${n}")).to_owned();
        let mut sets = changes
            .iter()
            .enumerate()
            .map(|(i, (column, _, json))| {
                format!(
                    "{column}={}{}",
                    placeholder(i + 1),
                    if *json { self.sql("", "::jsonb") } else { "" }
                )
            })
            .collect::<Vec<_>>();
        sets.push("revision=revision+1".into());
        if ["name", "sourceUri", "storageBackendId"]
            .iter()
            .any(|k| before[*k] != item[*k])
        {
            sets.push("external_key=NULL".into());
        }
        let sql = format!(
            "UPDATE dataset_versions SET {} WHERE id={} AND revision={}{}",
            sets.join(","),
            placeholder(changes.len() + 1),
            placeholder(changes.len() + 2),
            self.active_dataset_filter()
        );
        let mut query = sqlx::query(&sql);
        for (_, value, _) in &changes {
            query = query.bind(value);
        }
        let result = query
            .bind(item["id"].as_str())
            .bind(before["revision"].as_i64().unwrap_or(1))
            .execute(&mut **tx)
            .await?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "Datat_conflict: metadata changed, reload"
        );
        Ok(())
    }
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let item = state
        .repository
        .find_in_center(&id, "item", "data")
        .await?
        .ok_or_else(|| ApiError::not_found("Dataset does not exist"))?;
    Ok(Json(json!({"item":public(&item)})))
}
pub fn input(body: &Value) -> Result<Value, ApiError> {
    let mut input = body.clone();
    if let Some(card) = body.get("card") {
        if !card.is_object()
            || card.as_object().unwrap().keys().any(|k| {
                !["schemaVersion", "readme", "attributes", "resources"].contains(&k.as_str())
            })
        {
            return Err(ApiError::bad_request("Card field is invalid"));
        }
        if card.get("schemaVersion").is_some_and(|v| *v != 1) {
            return Err(ApiError::bad_request(
                "I'm sorry, I'm sorry, I'm sorry, but I'm sorry, but I'm sorry, but I'm sorry.",
            ));
        }
        if let Some(v) = card.get("readme") {
            input["description"] = v.clone();
        }
        if let Some(v) = card.get("attributes") {
            input["catalog"] = v.clone();
        }
        if let Some(v) = card.get("resources") {
            input["artifacts"] = artifacts(v)?;
            input["resources"] = v.clone();
        }
    }
    Ok(input)
}
pub async fn patch(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    if !body.is_object()
        || body.as_object().unwrap().keys().any(|k| {
            ![
                "expectedRevision",
                "name",
                "version",
                "lifecycle",
                "sourceUri",
                "storageBackendId",
                "tags",
                "card",
            ]
            .contains(&k.as_str())
        })
    {
        return Err(ApiError::bad_request(
            "Please edit the instructions through card.readme/attributes/resources",
        ));
    }
    if body["expectedRevision"].as_i64().is_none_or(|v| v < 1) {
        return Err(ApiError::bad_request("Excepted Review"));
    }
    let item = datasets_api::update(&state, &id, &input(&body)?).await?;
    Ok(Json(json!({"item":public(&item)})))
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
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn card_api_roundtrip_revision_and_unknown_fields() {
        let app = build_app(AppConfig::for_test()).await.unwrap();
        let resource = json!({"key":"info","role":"source_metadata","path":"meta/info.json","mediaType":"application/json"});
        let (status,result)=call(&app,"POST","/api/centers/data/items",json!({"name":"Card test","card":{"readme":"Original","attributes":{"formats":["MP4"]},"resources":[resource]}})).await;
        assert_eq!(status, StatusCode::CREATED, "{result}");
        let id = result["item"]["id"].as_str().unwrap();
        let path = format!("/api/datasets/{id}/card");
        let (_, before) = call(&app, "GET", &path, json!({})).await;
        assert!(before["item"].get("catalog").is_none());
        assert!(before["item"].get("description").is_none());
        assert_eq!(before["item"]["card"]["resources"], json!([resource]));
        assert_eq!(
            before["item"]["card"]["attributes"]["formats"],
            json!(["mp4"])
        );
        assert_eq!(
            call(&app, "PATCH", &path, json!({"tags":["new"]})).await.0,
            StatusCode::BAD_REQUEST
        );
        let (s, after) = call(
            &app,
            "PATCH",
            &path,
            json!({"expectedRevision":1,"tags":["new"]}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{after}");
        assert_eq!(after["item"]["revision"], 2);
        assert_eq!(after["item"]["card"], before["item"]["card"]);
        assert_eq!(
            call(
                &app,
                "PATCH",
                &path,
                json!({"expectedRevision":1,"card":{"readme":"stale"}})
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            call(
                &app,
                "PATCH",
                &path,
                json!({"expectedRevision":2,"card":{"resources":[resource,resource]}})
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            call(
                &app,
                "PATCH",
                &path,
                json!({"expectedRevision":2,"catalog":{}})
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
        let (s, changed) = call(
            &app,
            "PATCH",
            &path,
            json!({"expectedRevision":2,"card":{"readme":"Updated"}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{changed}");
        assert_eq!(
            changed["item"]["card"]["resources"],
            before["item"]["card"]["resources"]
        );
        let (_, query) = call(&app, "GET", "/api/datasets?format=mp4&tags=new", json!({})).await;
        assert_eq!(query["pagination"]["total"], 1);
        assert_eq!(call(&app,"PATCH",&path,json!({"expectedRevision":3,"card":{"resources":[{"key":"invalid","role":"schema","path":42}]}})).await.0,StatusCode::BAD_REQUEST);
        let (status, fork) = call(
            &app,
            "POST",
            &format!("/api/centers/data/items/{id}/versions"),
            json!({"version":"v2"}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{fork}");
        assert_eq!(fork["item"]["revision"], 1);
        let (_, stored_fork) = call(
            &app,
            "GET",
            &format!(
                "/api/datasets/{}/card",
                fork["item"]["id"].as_str().unwrap()
            ),
            json!({}),
        )
        .await;
        assert_eq!(stored_fork["item"]["revision"], 1);
        assert_eq!(stored_fork["item"]["card"], changed["item"]["card"]);
    }

    #[tokio::test]
    async fn migration_preserves_identity_documents_resources_and_history() {
        let repo = MetadataRepository::connect("sqlite::memory:", false)
            .await
            .unwrap();
        sqlx::query("DROP TABLE dataset_versions")
            .execute(&repo.pool)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE dataset_versions(id TEXT PRIMARY KEY,name TEXT NOT NULL,version TEXT NOT NULL,lifecycle TEXT NOT NULL,external_key TEXT UNIQUE,source_uri TEXT,metadata_json TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(name,version))").execute(&repo.pool).await.unwrap();
        let item = dataset_model::normalize(
            json!({"id":"legacy-card","name":"Original","description":"## \u{9605}\u{8bfb}\nExact text","artifacts":{"reader":{"opaque":{"x":[1,2]}},"schemaUri":"s3://fixture/schema.json"},"tags":["Tag"],"storageBackendId":"storage","catalog":{"schemaVersion":1}}),
        );
        let history = json!({"id":"old-run","inputSnapshot":item});
        repo.insert("run", "data", "old-run", None, &history)
            .await
            .unwrap();
        let history = repo.find("old-run").await.unwrap().unwrap();
        let mut tx = repo.pool.begin().await.unwrap();
        repo.insert_dataset_tx(&mut tx, &item, Some("unique-import"))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        repo.migrate_dataset_card().await.unwrap();
        repo.migrate_dataset_card().await.unwrap();
        assert_eq!(
            repo.find_in_center("legacy-card", "item", "data")
                .await
                .unwrap()
                .unwrap(),
            item
        );
        assert_eq!(repo.find("old-run").await.unwrap().unwrap(), history);
        let row = sqlx::query("SELECT * FROM dataset_versions")
            .persistent(false)
            .fetch_one(&repo.pool)
            .await
            .unwrap();
        let metadata: Value = serde_json::from_str(row.try_get("metadata_json").unwrap()).unwrap();
        assert_eq!(
            metadata
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            vec!["attributes", "resources", "schemaVersion"]
        );
        assert_eq!(
            row.try_get::<String, _>("readme").unwrap(),
            item["description"].as_str().unwrap()
        );
        assert_eq!(
            row.try_get::<String, _>("external_key").unwrap(),
            "unique-import"
        );
    }

    #[tokio::test]
    async fn tags_only_update_does_not_rewrite_large_columns() {
        let repo = MetadataRepository::connect("sqlite::memory:", false)
            .await
            .unwrap();
        let item = dataset_model::normalize(
            json!({"id":"column-test","name":"Column test","description":"keep"}),
        );
        repo.insert("item", "data", "column-test", None, &item)
            .await
            .unwrap();
        sqlx::query("CREATE TRIGGER prevent_document_rewrite BEFORE UPDATE OF readme,metadata_json ON dataset_versions BEGIN SELECT RAISE(ABORT,'unexpected document rewrite'); END").execute(&repo.pool).await.unwrap();
        let mut changed = item.clone();
        changed["tags"] = json!(["new"]);
        repo.update("column-test", &changed).await.unwrap();
        let got = repo
            .find_in_center("column-test", "item", "data")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got["revision"], 2);
        assert_eq!(got["description"], "keep");
        assert!(repo.update("column-test", &changed).await.is_err());
    }
}
