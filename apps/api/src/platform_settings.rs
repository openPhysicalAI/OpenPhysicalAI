//! Mutable application settings stored independently from bootstrap configuration.
use crate::{module_files, repository::MetadataRepository};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use sqlx::{Any, Row, Transaction};

#[derive(Clone, Copy)]
pub(crate) enum Setting {
    ExecutionRuntime,
    Plugins,
    AssistantRuntime,
}

impl Setting {
    fn key(self) -> &'static str {
        match self {
            Self::ExecutionRuntime => "setting-execution-runtime",
            Self::Plugins => "setting-plugins",
            Self::AssistantRuntime => "setting-assistant-runtime",
        }
    }
}

impl MetadataRepository {
    pub(crate) async fn platform_setting(&self, setting: Setting) -> Result<Option<Value>> {
        let sql = self.sql(
            "SELECT value_json,updated_at FROM platform_settings WHERE key=?",
            "SELECT value_json,updated_at FROM platform_settings WHERE key=$1",
        );
        sqlx::query(sql)
            .bind(setting.key())
            .fetch_optional(&self.pool)
            .await?
            .map(|row| {
                let mut value: Value = serde_json::from_str(row.try_get("value_json")?)?;
                value["id"] = json!(setting.key());
                value["updatedAt"] = json!(row.try_get::<String, _>("updated_at")?);
                Ok(value)
            })
            .transpose()
    }

    pub(crate) async fn save_platform_setting(
        &self,
        setting: Setting,
        value: &Value,
    ) -> Result<()> {
        let mut value = value
            .as_object()
            .context("Expected a settings object")?
            .clone();
        let updated = value.remove("updatedAt");
        value.remove("id");
        let updated_at = updated
            .as_ref()
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
        let sql = self.sql(
            "INSERT INTO platform_settings(key,value_json,updated_at) VALUES(?,?,?) ON CONFLICT(key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at",
            "INSERT INTO platform_settings(key,value_json,updated_at) VALUES($1,$2,$3) ON CONFLICT(key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at",
        );
        sqlx::query(sql)
            .bind(setting.key())
            .bind(Value::Object(value).to_string())
            .bind(updated_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub(crate) async fn has_platform_settings(&self) -> Result<bool> {
        let sql = self.sql(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='platform_settings'",
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema=current_schema() AND table_name='platform_settings'",
        );
        Ok(sqlx::query_scalar::<_, i64>(sql)
            .fetch_one(&self.pool)
            .await?
            == 1)
    }

    pub(crate) async fn migrate_platform_settings(&self) -> Result<bool> {
        if self.has_platform_settings().await? {
            return Ok(false);
        }
        let records_table = self.has_dataset_records_table().await?;
        let mut tx = self.pool.begin().await?;
        let shape = self.sql(
            "json_valid(value_json) AND json_type(value_json)='object' AND json_type(value_json,'$.id') IS NULL AND json_type(value_json,'$.updatedAt') IS NULL",
            "jsonb_typeof(value_json::jsonb)='object' AND value_json::jsonb->'id' IS NULL AND value_json::jsonb->'updatedAt' IS NULL",
        );
        sqlx::query(&format!("CREATE TABLE platform_settings (
            key TEXT NOT NULL PRIMARY KEY CHECK(key IN ('setting-execution-runtime','setting-plugins','setting-assistant-runtime')),
            value_json TEXT NOT NULL CHECK({shape}), updated_at TEXT NOT NULL)"))
            .execute(&mut *tx).await?;
        sqlx::query("INSERT INTO platform_settings(key,value_json,updated_at)
            SELECT id,details_json,updated_at FROM entities WHERE kind='setting'
              AND id IN ('setting-execution-runtime','setting-plugins','setting-assistant-runtime')")
            .execute(&mut *tx).await?;
        self.deduplicate_resource_specs(&mut tx).await?;
        let mut excluded = module_files::TABLES.to_vec();
        excluded.extend(["data_sources", "assistant_sessions", "entities"]);
        if !records_table {
            excluded.push("dataset_records");
        }
        self.replace_entity_view(&mut tx, &excluded).await?;
        sqlx::query("DROP VIEW v2_entities_records")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DROP TABLE entities").execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn deduplicate_resource_specs(&self, tx: &mut Transaction<'_, Any>) -> Result<()> {
        let rows = sqlx::query("SELECT id,details_json,checked_at FROM compute_resources")
            .fetch_all(&mut **tx)
            .await?;
        for row in rows {
            let mut value: Value = serde_json::from_str(row.try_get("details_json")?)?;
            let checked_at: Option<String> = row.try_get("checked_at")?;
            crate::entity_model::canonicalize_resource(&mut value, checked_at.as_deref());
            let sql = self.sql(
                "UPDATE compute_resources SET details_json=? WHERE id=?",
                "UPDATE compute_resources SET details_json=$1 WHERE id=$2",
            );
            sqlx::query(sql)
                .bind(value.to_string())
                .bind(row.try_get::<String, _>("id")?)
                .execute(&mut **tx)
                .await?;
        }
        Ok(())
    }
}
