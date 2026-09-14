//! Business-owned records. The union view is read-only; writes always target an owner table.
use crate::repository::MetadataRepository;
use serde_json::{Value, json};
use sqlx::Row;

pub(crate) const SCOPES: &[(&str, &str)] = &[
    ("policy_versions", "kind='policy' AND center_id='training'"),
    (
        "entities",
        "(kind IN ('setting','metadata_backend') AND center_id='settings') OR (kind='open_dataset_catalog' AND center_id='data')",
    ),
    (
        "resources",
        "(kind='item' AND center_id='resource') OR (kind='storage_backend' AND center_id='settings') OR (kind='storage_source' AND center_id='data') OR (kind IN ('simulation_runtime','simulator') AND center_id='simulation')",
    ),
    (
        "task_definitions",
        "kind='item' AND center_id IN ('simulation','training','evaluation')",
    ),
    (
        "task_runs",
        "(kind='run' AND center_id IN ('data','simulation','training','evaluation')) OR (kind='workflow_run' AND center_id='workflows')",
    ),
    (
        "workflows",
        "(kind IN ('workflow_draft','workflow_definition') AND center_id='workflows') OR (kind='data_pipeline' AND center_id='data')",
    ),
    ("assistant_sessions", "kind='assistant_session'"),
    (
        "dataset_records",
        "kind IN ('dataset_lineage','dataset_report','dataset_probe','dataset_tombstone') AND center_id IN ('data','lineage')",
    ),
    ("activity_log", "kind='activity'"),
    (
        "metadata_archives",
        "kind IN ('asset_migration_backup','dataset_migration_archive','entity_migration_archive','legacy_dataset_archive','planned_dataset','retired_lineage_event','retired_file_object','retired_upload_intent','retired_lineage_setting')",
    ),
];
pub(crate) fn owner(kind: &str, center: &str) -> anyhow::Result<&'static str> {
    Ok(match (kind, center) {
        ("policy", "training") => "policy_versions",
        ("setting" | "metadata_backend", "settings") | ("open_dataset_catalog", "data") => {
            "entities"
        }
        ("item", "resource")
        | ("storage_backend", "settings")
        | ("storage_source", "data")
        | ("simulation_runtime" | "simulator", "simulation") => "resources",
        ("item", "simulation" | "training" | "evaluation") => "task_definitions",
        ("run", "data" | "simulation" | "training" | "evaluation")
        | ("workflow_run", "workflows") => "task_runs",
        ("workflow_draft" | "workflow_definition", "workflows") | ("data_pipeline", "data") => {
            "workflows"
        }
        ("assistant_session", _) => "assistant_sessions",
        (
            "dataset_lineage" | "dataset_report" | "dataset_probe" | "dataset_tombstone",
            "data" | "lineage",
        ) => "dataset_records",
        ("activity", _) => "activity_log",
        (
            "asset_migration_backup"
            | "dataset_migration_archive"
            | "entity_migration_archive"
            | "legacy_dataset_archive"
            | "planned_dataset"
            | "retired_lineage_event"
            | "retired_file_object"
            | "retired_upload_intent"
            | "retired_lineage_setting",
            _,
        ) => "metadata_archives",
        _ => anyhow::bail!("Unsupported record scope: {kind}/{center}"),
    })
}
impl MetadataRepository {
    pub(crate) fn record_sql(
        &self,
        kind: &str,
        center: &str,
        sqlite: &str,
        pg: &str,
    ) -> anyhow::Result<String> {
        if self.structured {
            let table = self.structured_read_table(kind, center)?;
            anyhow::ensure!(
                self.sql(sqlite, pg).trim_start().starts_with("SELECT"),
                "Structured records must use typed writes"
            );
            return Ok(self.sql(sqlite, pg).replace("entities", &table));
        }
        let table = if self.partitioned {
            owner(kind, center)?
        } else {
            "entities"
        };
        Ok(self.sql(sqlite, pg).replace("entities", table))
    }
    pub(crate) fn kind_sql(&self, kind: &str, sqlite: &str, pg: &str) -> String {
        if self.structured {
            let center = match kind {
                "setting" | "metadata_backend" | "storage_backend" => "settings",
                "workflow_run" | "workflow_definition" | "workflow_draft" => "workflows",
                "policy" => "training",
                "simulation_runtime" | "simulator" => "simulation",
                "dataset_tombstone" => "lineage",
                _ => "data",
            };
            let table = self
                .structured_read_table(kind, center)
                .unwrap_or_else(|_| "entity_records".into());
            return self.sql(sqlite, pg).replace("entities", &table);
        }
        let table = if !self.partitioned {
            "entities"
        } else {
            match kind {
                "run" | "workflow_run" => "task_runs",
                "workflow_definition" | "workflow_draft" | "data_pipeline" => "workflows",
                "storage_backend" | "storage_source" | "simulation_runtime" | "simulator" => {
                    "resources"
                }
                "policy" => "policy_versions",
                "assistant_session" => "assistant_sessions",
                "dataset_lineage" | "dataset_report" | "dataset_probe" | "dataset_tombstone" => {
                    "dataset_records"
                }
                "activity" => "activity_log",
                "setting" | "metadata_backend" | "open_dataset_catalog" => "entities",
                // item spans definitions and resources; diagnostics may query archive kinds.
                _ => "entity_records",
            }
        };
        self.sql(sqlite, pg).replace("entities", table)
    }
    pub(crate) fn records_sql(&self, sqlite: &str, pg: &str) -> String {
        self.sql(sqlite, pg).replace(
            "entities",
            if self.partitioned {
                "entity_records"
            } else {
                "entities"
            },
        )
    }
    pub(crate) async fn has_business_schema(&self) -> anyhow::Result<bool> {
        let count:i64=sqlx::query_scalar(self.sql("SELECT COUNT(*) FROM sqlite_master WHERE type='view' AND name='entity_records'", "SELECT COUNT(*) FROM information_schema.views WHERE table_schema=current_schema() AND table_name='entity_records'")).fetch_one(&self.pool).await?;
        Ok(count == 1)
    }
    pub(crate) async fn migrate_business_schema(&self) -> anyhow::Result<()> {
        let mut tx = self.pool.begin().await?;
        // All table movement and retirement is atomic. Unknown kinds abort rather than disappear.
        let rows = sqlx::query("SELECT * FROM entities ORDER BY id")
            .fetch_all(&mut *tx)
            .await?;
        sqlx::query("ALTER TABLE entities RENAME TO entities_before_business_split")
            .execute(&mut *tx)
            .await?;
        for (table, scope) in SCOPES {
            let valid = self.sql(
                "json_valid(payload_json) AND json_type(payload_json)='object'",
                "jsonb_typeof(payload_json::jsonb)='object'",
            );
            sqlx::query(&format!("CREATE TABLE {table} (id TEXT NOT NULL CONSTRAINT business_{table}_pk PRIMARY KEY, kind TEXT NOT NULL, center_id TEXT NOT NULL, external_key TEXT CONSTRAINT business_{table}_external UNIQUE, payload_json TEXT NOT NULL CHECK({valid}), created_at TEXT NOT NULL, updated_at TEXT NOT NULL, CHECK({scope}))")).execute(&mut *tx).await?;
        }
        for r in rows {
            let mut kind: String = r.try_get("kind")?;
            let id: String = r.try_get("id")?;
            if id == "setting-lineage" {
                kind = "retired_lineage_setting".into();
            }
            if kind == "upload_intent" {
                kind = "retired_upload_intent".into();
            }
            let center: &str = r.try_get("center_id")?;
            // Canonical dataset rows/tombstones were handled by earlier migrations.
            if kind == "item" && center == "data" {
                kind = "legacy_dataset_archive".into();
            }
            let table = owner(&kind, center)?;
            let placeholders = self.sql("?,?,?,?,?,?,?", "$1,$2,$3,$4,$5,$6,$7");
            sqlx::query(&format!("INSERT INTO {table} (id,kind,center_id,external_key,payload_json,created_at,updated_at) VALUES ({placeholders})"))
                .bind(&id).bind(&kind).bind(center).bind(r.try_get::<Option<String>,_>("external_key")?)
                .bind(r.try_get::<String,_>("payload_json")?).bind(r.try_get::<String,_>("created_at")?).bind(r.try_get::<String,_>("updated_at")?).execute(&mut *tx).await?;
        }
        for (table, kind) in [
            ("lineage_events", "retired_lineage_event"),
            ("file_objects", "retired_file_object"),
        ] {
            let exists:i64=sqlx::query_scalar(self.sql("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?", "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema=current_schema() AND table_name=$1")).bind(table).fetch_one(&mut *tx).await?;
            if exists == 0 {
                continue;
            }
            let query = if self.sql("sqlite", "pg") == "sqlite" {
                let cols = sqlx::query(&format!("PRAGMA table_info({table})"))
                    .fetch_all(&mut *tx)
                    .await?;
                let mut fields = Vec::new();
                for col in cols {
                    let name: String = col.try_get("name")?;
                    fields.push(format!(
                        "'{}',\"{}\"",
                        name.replace('\'', "''"),
                        name.replace('"', "\"\"")
                    ));
                }
                format!(
                    "SELECT json_object({}) AS payload FROM {table}",
                    fields.join(",")
                )
            } else {
                format!("SELECT row_to_json(t)::text AS payload FROM {table} t")
            };
            for r in sqlx::query(&query).fetch_all(&mut *tx).await? {
                let raw: String = r.try_get("payload")?;
                let v: Value = serde_json::from_str(&raw)?;
                let now = chrono::Utc::now().to_rfc3339();
                let at = v["created_at"].as_str().unwrap_or(&now);
                sqlx::query(self.sql("INSERT INTO metadata_archives(id,kind,center_id,payload_json,created_at,updated_at) VALUES (?,?,'retired',?,?,?)", "INSERT INTO metadata_archives(id,kind,center_id,payload_json,created_at,updated_at) VALUES ($1,$2,'retired',$3,$4,$5)"))
                    .bind(format!("{table}:{}",v["id"].as_str().ok_or_else(||anyhow::anyhow!("Retired row missing ID"))?)).bind(kind).bind(&raw).bind(at).bind(at).execute(&mut *tx).await?;
            }
            sqlx::query(&format!("DROP TABLE {table}"))
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("DROP TABLE entities_before_business_split")
            .execute(&mut *tx)
            .await?;
        for (table, _) in SCOPES {
            sqlx::query(&format!(
                "CREATE INDEX idx_{table}_scope ON {table}(kind,center_id,updated_at,id)"
            ))
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(self.sql("CREATE INDEX idx_run_poll ON task_runs(kind,json_extract(payload_json,'$.status'),json_extract(payload_json,'$.execution.nextPollAt'))", "CREATE INDEX idx_run_poll ON task_runs(kind,(payload_json::jsonb->>'status'),((payload_json::jsonb #>> '{execution,nextPollAt}')::bigint))")).execute(&mut *tx).await?;
        sqlx::query(self.sql("CREATE UNIQUE INDEX idx_single_default_storage ON resources(kind) WHERE kind='storage_backend' AND json_extract(payload_json,'$.isDefault')=1", "CREATE UNIQUE INDEX idx_single_default_storage ON resources(kind) WHERE kind='storage_backend' AND payload_json::jsonb->>'isDefault'='true'")).execute(&mut *tx).await?;
        sqlx::query(self.sql("CREATE INDEX idx_dataset_parent ON dataset_records(kind,json_extract(payload_json,'$.provenance.parentDatasetId'))", "CREATE INDEX idx_dataset_parent ON dataset_records(kind,(payload_json::jsonb #>> '{provenance,parentDatasetId}'))")).execute(&mut *tx).await?;
        sqlx::query(self.sql("CREATE INDEX idx_workflow_run_source ON task_runs(kind,json_extract(payload_json,'$.binding.sourceDatasetId'),updated_at,id)", "CREATE INDEX idx_workflow_run_source ON task_runs(kind,(payload_json::jsonb #>> '{binding,sourceDatasetId}'),updated_at,id)")).execute(&mut *tx).await?;
        let union=SCOPES.iter().map(|(t,_)|format!("SELECT id,kind,center_id,external_key,payload_json,created_at,updated_at FROM {t}")).collect::<Vec<_>>().join(" UNION ALL ");
        sqlx::query(&format!("CREATE VIEW entity_records AS {union}"))
            .execute(&mut *tx)
            .await?;
        let now = chrono::Utc::now().to_rfc3339();
        sqlx::query(self.sql("INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ('schema-business-v1','setting','settings',?,?,?)", "INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ('schema-business-v1','setting','settings',$1,$2,$3)"))
            .bind(json!({"version":1}).to_string()).bind(&now).bind(&now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}
