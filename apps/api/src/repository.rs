use anyhow::Context;
use serde_json::Value;
use sqlx::{AnyPool, Row, any::AnyPoolOptions};

use crate::{
    assistant_agent::AssistantAgent,
    dataset_record_services::RecordServices,
    domain,
    module_files::{self, ModuleFiles},
};
use std::sync::Arc;

#[derive(Clone)]
pub struct MetadataRepository {
    pub(crate) pool: AnyPool,
    flavor: DatabaseFlavor,
    pub(crate) partitioned: bool,
    pub(crate) structured: bool,
    pub(crate) module_files: Option<Arc<ModuleFiles>>,
    pub(crate) assistant_agent: Option<Arc<AssistantAgent>>,
    pub(crate) record_services: Option<Arc<RecordServices>>,
}

#[derive(Clone, Copy)]
enum DatabaseFlavor {
    Sqlite,
    Postgres,
}

impl MetadataRepository {
    /// Bounded paging for SQL-owned business records.
    pub async fn page_center(
        &self,
        kind: &str,
        center: &str,
        limit: i64,
        offset: i64,
    ) -> anyhow::Result<Vec<Value>> {
        let sql = self.record_sql(kind, center,
            "SELECT payload_json FROM entities WHERE kind = ? AND center_id = ? ORDER BY updated_at DESC, id LIMIT ? OFFSET ?",
            "SELECT payload_json FROM entities WHERE kind = $1 AND center_id = $2 ORDER BY updated_at DESC, id LIMIT $3 OFFSET $4",
        )?;
        sqlx::query(&sql)
            .bind(kind)
            .bind(center)
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|row| Ok(serde_json::from_str(row.try_get("payload_json")?)?))
            .collect()
    }

    /// Draft edits use compare-and-swap for both human and assistant clients.
    pub async fn compare_and_swap_workflow_draft(
        &self,
        previous: &Value,
        next: &Value,
    ) -> anyhow::Result<bool> {
        if self.structured {
            let mut tx = self.pool.begin().await?;
            let changed = self
                .structured_cas_tx(&mut tx, "workflow_draft", "workflows", previous, next)
                .await?;
            tx.commit().await?;
            return Ok(changed);
        }
        let sql = self.record_sql("workflow_draft", "workflows",
            "UPDATE entities SET payload_json = ?, updated_at = ? WHERE id = ? AND kind = 'workflow_draft' AND center_id = 'workflows' AND payload_json = ?",
            "UPDATE entities SET payload_json = $1, updated_at = $2 WHERE id = $3 AND kind = 'workflow_draft' AND center_id = 'workflows' AND payload_json = $4",
        )?;
        Ok(sqlx::query(&sql)
            .bind(next.to_string())
            .bind(chrono::Utc::now().to_rfc3339())
            .bind(previous["id"].as_str())
            .bind(previous.to_string())
            .execute(&self.pool)
            .await?
            .rows_affected()
            == 1)
    }

    /// Filter before paging so a dataset's older runs are not hidden behind unrelated runs.
    pub async fn page_dataset_workflow_runs(
        &self,
        dataset_id: &str,
        limit: i64,
        offset: i64,
    ) -> anyhow::Result<Vec<Value>> {
        if self.structured {
            return sqlx::query(self.sql("SELECT v.payload_json FROM task_runs r JOIN v2_task_runs_records v ON v.id=r.id WHERE r.kind='workflow_run' AND r.workflow_source_id=? ORDER BY r.updated_at DESC,r.id LIMIT ? OFFSET ?","SELECT v.payload_json FROM task_runs r JOIN v2_task_runs_records v ON v.id=r.id WHERE r.kind='workflow_run' AND r.workflow_source_id=$1 ORDER BY r.updated_at DESC,r.id LIMIT $2 OFFSET $3")).bind(dataset_id).bind(limit).bind(offset).fetch_all(&self.pool).await?.into_iter().map(|r|Ok(serde_json::from_str(r.try_get("payload_json")?)?)).collect();
        }

        let sql = self.record_sql("workflow_run", "workflows",
            "SELECT payload_json FROM entities WHERE kind = 'workflow_run' AND center_id = 'workflows' AND json_extract(payload_json, '$.binding.sourceDatasetId') = ? ORDER BY updated_at DESC, id LIMIT ? OFFSET ?",
            "SELECT payload_json FROM entities WHERE kind = 'workflow_run' AND center_id = 'workflows' AND payload_json::jsonb #>> '{binding,sourceDatasetId}' = $1 ORDER BY updated_at DESC, id LIMIT $2 OFFSET $3",
        )?;
        sqlx::query(&sql)
            .bind(dataset_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|row| Ok(serde_json::from_str(row.try_get("payload_json")?)?))
            .collect()
    }

    #[cfg(test)]
    pub(crate) async fn save_setting(&self, id: &str, value: &Value) -> anyhow::Result<()> {
        if self.structured {
            self.write_record("setting", "settings", id, None, value, "upsert", None)
                .await?;
            return Ok(());
        }
        let sql = self.record_sql("setting", "settings",
            "INSERT INTO entities (id, kind, center_id, payload_json, created_at, updated_at) VALUES (?, 'setting', 'settings', ?, ?, ?) ON CONFLICT(id) DO UPDATE SET payload_json = excluded.payload_json, updated_at = excluded.updated_at",
            "INSERT INTO entities (id, kind, center_id, payload_json, created_at, updated_at) VALUES ($1, 'setting', 'settings', $2, $3, $4) ON CONFLICT(id) DO UPDATE SET payload_json = excluded.payload_json, updated_at = excluded.updated_at",
        )?;
        let now = chrono::Utc::now().to_rfc3339();
        sqlx::query(&sql)
            .bind(id)
            .bind(value.to_string())
            .bind(&now)
            .bind(&now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    /// One bounded observation per dataset version. Never creates file/frame rows.
    pub(crate) async fn save_dataset_probe(&self, id: &str, value: &Value) -> anyhow::Result<()> {
        if let Some(services) = &self.record_services {
            services.save_probe(id, value);
            return Ok(());
        }
        if self.structured {
            self.write_record(
                "dataset_probe",
                "data",
                &format!("probe-{id}"),
                None,
                value,
                "upsert",
                None,
            )
            .await?;
            return Ok(());
        }
        let sql = self.record_sql("dataset_probe", "data",
            "INSERT INTO entities (id, kind, center_id, payload_json, created_at, updated_at) VALUES (?, 'dataset_probe', 'data', ?, ?, ?) ON CONFLICT(id) DO UPDATE SET payload_json = excluded.payload_json, updated_at = excluded.updated_at",
            "INSERT INTO entities (id, kind, center_id, payload_json, created_at, updated_at) VALUES ($1, 'dataset_probe', 'data', $2, $3, $4) ON CONFLICT(id) DO UPDATE SET payload_json = excluded.payload_json, updated_at = excluded.updated_at",
        )?;
        let now = chrono::Utc::now().to_rfc3339();
        sqlx::query(&sql)
            .bind(format!("probe-{id}"))
            .bind(value.to_string())
            .bind(&now)
            .bind(&now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    /// Claim/update one Run only if no concurrent request changed its snapshot.
    pub async fn compare_and_swap_run(
        &self,
        previous: &Value,
        next: &Value,
    ) -> anyhow::Result<bool> {
        if self.structured {
            let mut tx = self.pool.begin().await?;
            let changed = self
                .structured_cas_tx(
                    &mut tx,
                    "run",
                    previous["type"].as_str().unwrap_or("data"),
                    previous,
                    next,
                )
                .await?;
            tx.commit().await?;
            return Ok(changed);
        }
        let sql = self.record_sql("run", "data",
            "UPDATE entities SET payload_json = ?, updated_at = ? WHERE id = ? AND kind = 'run' AND payload_json = ?",
            "UPDATE entities SET payload_json = $1, updated_at = $2 WHERE id = $3 AND kind = 'run' AND payload_json = $4",
        )?;
        let mut transaction = self.pool.begin().await?;
        let changed = sqlx::query(&sql)
            .bind(next.to_string())
            .bind(chrono::Utc::now().to_rfc3339())
            .bind(previous["id"].as_str())
            .bind(previous.to_string())
            .execute(&mut *transaction)
            .await?
            .rows_affected()
            == 1;
        transaction.commit().await?;
        Ok(changed)
    }
    pub async fn publish_simulation_dataset(
        &self,
        previous: &Value,
        next: &Value,
        dataset: &Value,
    ) -> anyhow::Result<bool> {
        if self.structured {
            let mut tx = self.pool.begin().await?;
            if !self
                .structured_cas_tx(
                    &mut tx,
                    "run",
                    previous["type"].as_str().unwrap_or("simulation"),
                    previous,
                    next,
                )
                .await?
            {
                return Ok(false);
            }
            let normalized = crate::dataset_model::normalize(dataset.clone());
            self.insert_dataset_tx(&mut tx, &normalized, None).await?;
            self.save_dataset_relations_tx(&mut tx, dataset, &normalized)
                .await?;
            tx.commit().await?;
            return Ok(true);
        }

        let mut tx = self.pool.begin().await?;
        let sql=self.record_sql("run", "simulation", "UPDATE entities SET payload_json=?,updated_at=? WHERE id=? AND kind='run' AND payload_json=?", "UPDATE entities SET payload_json=$1,updated_at=$2 WHERE id=$3 AND kind='run' AND payload_json=$4")?;
        let changed = sqlx::query(&sql)
            .bind(next.to_string())
            .bind(chrono::Utc::now().to_rfc3339())
            .bind(previous["id"].as_str())
            .bind(previous.to_string())
            .execute(&mut *tx)
            .await?
            .rows_affected()
            == 1;
        if !changed {
            return Ok(false);
        }
        let normalized = crate::dataset_model::normalize(dataset.clone());
        self.insert_dataset_tx(&mut tx, &normalized, None).await?;
        self.save_dataset_relations_tx(&mut tx, dataset, &normalized)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Publish one logical operation atomically, preserving run/output consistency.
    pub async fn insert_bundle(&self, records: &[(&str, &str, &Value)]) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.module_files.is_none()
                || records
                    .iter()
                    .all(|(kind, center, _)| module_files::scope(kind, center).is_none()),
            "Module definitions must be saved individually"
        );
        let mut transaction = self.pool.begin().await?;
        let now = chrono::Utc::now().to_rfc3339();
        for (kind, center, payload) in records {
            let id = payload["id"]
                .as_str()
                .context("Bundle record requires an ID")?;
            if *kind == "item" && matches!(*center, "asset" | "scenario") {
                self.insert_asset_tx(
                    &mut transaction,
                    &crate::asset_store::canonical(payload, center),
                    None,
                )
                .await?;
            } else if *kind == "item" && *center == "data" {
                let value = crate::dataset_model::normalize((*payload).clone());
                self.insert_dataset_tx(&mut transaction, &value, None)
                    .await?;
                self.save_dataset_relations_tx(&mut transaction, payload, &value)
                    .await?;
            } else if *kind == "dataset_lineage" && self.record_services.is_some() {
                let reference = payload["datasetRef"]
                    .as_str()
                    .context("Missing lineage dataset reference")?;
                let (dataset_id, _) = crate::dataset_model::split_reference(reference)?;
                self.queue_lineage_tx(&mut transaction, dataset_id, payload)
                    .await?;
            } else if self.structured {
                self.write_record_tx(
                    &mut transaction,
                    kind,
                    center,
                    id,
                    None,
                    payload,
                    "insert",
                    None,
                    None,
                )
                .await?;
            } else {
                let sql = self.record_sql(kind, center,
                    "INSERT INTO entities (id, kind, center_id, payload_json, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
                    "INSERT INTO entities (id, kind, center_id, payload_json, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6)",
                )?;
                sqlx::query(&sql)
                    .bind(id)
                    .bind(*kind)
                    .bind(*center)
                    .bind(crate::entity_model::stored(kind, center, payload).to_string())
                    .bind(&now)
                    .bind(&now)
                    .execute(&mut *transaction)
                    .await?;
            }
        }
        transaction.commit().await?;
        Ok(())
    }

    #[cfg(test)]
    pub async fn connect(database_url: &str, seed_demo: bool) -> anyhow::Result<Self> {
        Self::connect_schema(database_url, seed_demo, true, true, false).await
    }

    pub(crate) async fn connect_app(database_url: &str, seed_demo: bool) -> anyhow::Result<Self> {
        // Historical in-memory API fixtures exercise the pre-OpenLineage store.
        let initialize_final = !(cfg!(test) && database_url.contains(":memory:"));
        Self::connect_schema(database_url, seed_demo, true, true, initialize_final).await
    }
    #[cfg(test)]
    pub(crate) async fn connect_legacy(
        database_url: &str,
        seed_demo: bool,
    ) -> anyhow::Result<Self> {
        Self::connect_schema(database_url, seed_demo, false, false, false).await
    }
    #[cfg(test)]
    pub(crate) async fn connect_business_v1(
        database_url: &str,
        seed_demo: bool,
    ) -> anyhow::Result<Self> {
        Self::connect_schema(database_url, seed_demo, true, false, false).await
    }
    async fn connect_schema(
        database_url: &str,
        seed_demo: bool,
        split: bool,
        structure: bool,
        initialize_final: bool,
    ) -> anyhow::Result<Self> {
        sqlx::any::install_default_drivers();
        let flavor = if database_url.starts_with("postgres") {
            DatabaseFlavor::Postgres
        } else {
            DatabaseFlavor::Sqlite
        };
        let database_label = if database_url.starts_with("postgres") {
            "PostgreSQL"
        } else {
            "SQLite"
        };
        let max_connections = if database_url.contains(":memory:") {
            1
        } else {
            8
        };
        let pool = AnyPoolOptions::new()
            .max_connections(max_connections)
            .connect(database_url)
            .await
            .with_context(|| format!("Could not connect {database_label} metadata database"))?;
        let mut repository = Self {
            pool,
            flavor,
            partitioned: false,
            structured: false,
            module_files: None,
            assistant_agent: None,
            record_services: None,
        };
        if initialize_final && repository.empty_schema().await? {
            repository.initialize_empty(database_url).await?;
            if seed_demo {
                repository.insert_demo_records().await?;
            }
            return Ok(repository);
        }
        if repository.has_business_schema().await? {
            repository.partitioned = true;
            if structure {
                repository
                    .finish_schema(database_url, max_connections)
                    .await?;
            }
            return Ok(repository);
        }
        repository.migrate().await?;
        repository.migrate_assets().await?;
        if seed_demo {
            repository.seed().await?;
        }
        repository.backfill_dataset_versions().await?;
        repository.migrate_dataset_identity().await?;
        repository.migrate_dataset_card().await?;
        repository.migrate_entity_model().await?;
        repository.migrate_sources().await?;
        repository.migrate_constraints().await?;
        if split {
            repository.migrate_business_schema().await?;
            repository.partitioned = true;
            if structure {
                repository
                    .finish_schema(database_url, max_connections)
                    .await?;
            }
        }
        Ok(repository)
    }

    async fn empty_schema(&self) -> anyhow::Result<bool> {
        let sql = self.sql(
            "SELECT COUNT(*) FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%'",
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema=current_schema()",
        );
        Ok(sqlx::query_scalar::<_, i64>(sql)
            .fetch_one(&self.pool)
            .await?
            == 0)
    }

    async fn initialize_empty(&mut self, database_url: &str) -> anyhow::Result<()> {
        let files = ModuleFiles::open(database_url)?;
        let agent = AssistantAgent::open(database_url)?;
        files.initialize_empty()?;
        agent.initialize_empty()?;
        let schema = self.sql(
            include_str!("../../../docs/database-schema-sqlite.sql"),
            include_str!("../../../docs/database-schema-postgresql.sql"),
        );
        let mut tx = self.pool.begin().await?;
        sqlx::raw_sql(schema).execute(&mut *tx).await?;
        tx.commit().await?;
        self.partitioned = true;
        self.structured = true;
        self.module_files = Some(Arc::new(files));
        self.assistant_agent = Some(Arc::new(agent));
        Ok(())
    }

    async fn finish_schema(
        &mut self,
        database_url: &str,
        max_connections: u32,
    ) -> anyhow::Result<()> {
        let files = ModuleFiles::open(database_url)?;
        let agent = AssistantAgent::open(database_url)?;
        self.migrate_structured_schema().await?;
        self.structured = true;
        self.retire_data_sources().await?;
        self.move_module_files(&files).await?;
        self.move_agent_sessions(&agent).await?;
        self.assistant_agent = Some(Arc::new(agent));
        self.module_files = Some(Arc::new(files));
        // Reopen pooled connections after schema changes.
        if !database_url.contains(":memory:") {
            self.pool.close().await;
            self.pool = AnyPoolOptions::new()
                .max_connections(max_connections)
                .connect(database_url)
                .await?;
        }
        Ok(())
    }

    pub(crate) async fn reopen_after_dataset_migration(&mut self, url: &str) -> anyhow::Result<()> {
        if !url.contains(":memory:") {
            self.pool.close().await;
            self.pool = AnyPoolOptions::new()
                .max_connections(8)
                .connect(url)
                .await?;
        }
        Ok(())
    }

    pub(crate) fn active_dataset_filter(&self) -> &'static str {
        if self.record_services.is_some() {
            " AND deleted_at IS NULL"
        } else {
            ""
        }
    }

    async fn file_record(&self, id: &str) -> anyhow::Result<Option<(module_files::Scope, Value)>> {
        let Some(files) = self.module_files.as_ref() else {
            return Ok(None);
        };
        let mut matches = files.matches(id)?;
        if matches.is_empty() {
            return Ok(None);
        }
        let count: i64 = sqlx::query_scalar(self.sql(
            "SELECT COUNT(*) FROM entity_records WHERE id=?",
            "SELECT COUNT(*) FROM entity_records WHERE id=$1",
        ))
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        anyhow::ensure!(
            matches.len() == 1 && count == 0,
            "Ambiguous record ID; use a module-scoped lookup"
        );
        Ok(matches.pop())
    }

    async fn migrate(&self) -> anyhow::Result<()> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS entities (\
             id TEXT PRIMARY KEY, kind TEXT NOT NULL, center_id TEXT NOT NULL, \
             external_key TEXT UNIQUE, payload_json TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)"
        ).execute(&self.pool).await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_entities_kind_center ON entities(kind, center_id, updated_at)")
            .execute(&self.pool).await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS dataset_versions (\
             id TEXT NOT NULL, name TEXT NOT NULL, version TEXT NOT NULL, \
             lifecycle TEXT NOT NULL, external_key TEXT UNIQUE, source_uri TEXT, metadata_json TEXT NOT NULL, \
             created_at TEXT NOT NULL, updated_at TEXT NOT NULL, PRIMARY KEY(id, version))"
        ).execute(&self.pool).await?;
        self.migrate_dataset_v2().await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_dataset_versions_updated ON dataset_versions(updated_at)")
            .execute(&self.pool).await?;
        Ok(())
    }

    async fn backfill_dataset_versions(&self) -> anyhow::Result<()> {
        let rows = sqlx::query(
            "SELECT id, external_key, payload_json, created_at, updated_at FROM entities WHERE kind = 'item' AND center_id = 'data'",
        )
        .fetch_all(&self.pool)
        .await?;
        for row in rows {
            let id: String = row.try_get("id")?;
            if self
                .find(&format!("dataset-v1-archive:{id}"))
                .await?
                .is_some()
            {
                continue;
            }
            let payload: Value = serde_json::from_str(row.try_get("payload_json")?)?;
            let reference = crate::dataset_model::reference(&payload);
            if payload["availability"] == "reserved" {
                continue;
            }
            // Legacy copies must never resurrect a version deleted from the catalog.
            if self
                .find_in_center(&format!("tombstone:{id}"), "dataset_tombstone", "lineage")
                .await?
                .is_some()
            {
                continue;
            }
            if self
                .find_in_center(
                    &format!("tombstone:{reference}"),
                    "dataset_tombstone",
                    "lineage",
                )
                .await?
                .is_some()
            {
                continue;
            }
            if self.find_dataset_version(&reference).await?.is_some() {
                continue;
            }
            let external_key: Option<String> = row.try_get("external_key")?;
            let created_at: String = row.try_get("created_at")?;
            let updated_at: String = row.try_get("updated_at")?;
            self.insert_dataset_version(
                &id,
                external_key.as_deref(),
                &payload,
                Some(&created_at),
                Some(&updated_at),
            )
            .await?;
        }
        Ok(())
    }

    async fn seed(&self) -> anyhow::Result<()> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM entities")
            .fetch_one(&self.pool)
            .await?;
        if count > 0 {
            return Ok(());
        }
        self.insert_demo_records().await
    }

    async fn insert_demo_records(&self) -> anyhow::Result<()> {
        for (kind, center_id, id, mut payload) in domain::seed_entities() {
            payload["demo"] = serde_json::json!(true);
            self.insert(kind, center_id, id, None, &payload).await?;
        }
        Ok(())
    }

    pub async fn insert(
        &self,
        kind: &str,
        center_id: &str,
        id: &str,
        external_key: Option<&str>,
        payload: &Value,
    ) -> anyhow::Result<()> {
        if let (Some(files), Some(scope)) =
            (&self.module_files, module_files::scope(kind, center_id))
        {
            return files.insert(scope, id, external_key, payload);
        }
        if kind == "item" && matches!(center_id, "asset" | "scenario") {
            let c = crate::asset_store::canonical(payload, center_id);
            let mut tx = self.pool.begin().await?;
            self.insert_asset_tx(&mut tx, &c, external_key).await?;
            tx.commit().await?;
            return Ok(());
        }
        if kind == "item" && center_id == "data" {
            return self
                .insert_dataset_version(id, external_key, payload, None, None)
                .await;
        }
        if kind == "run" && external_key.is_none() {
            return self.insert_bundle(&[(kind, center_id, payload)]).await;
        }
        if self.structured {
            self.write_record(kind, center_id, id, external_key, payload, "insert", None)
                .await?;
            return Ok(());
        }
        let now = chrono::Utc::now().to_rfc3339();
        let sql = self.record_sql(kind, center_id,
            "INSERT INTO entities (id, kind, center_id, external_key, payload_json, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
            "INSERT INTO entities (id, kind, center_id, external_key, payload_json, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6, $7)"
        )?;
        sqlx::query(&sql)
            .bind(id)
            .bind(kind)
            .bind(center_id)
            .bind(external_key)
            .bind(crate::entity_model::stored(kind, center_id, payload).to_string())
            .bind(&now)
            .bind(&now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update(&self, id: &str, payload: &Value) -> anyhow::Result<()> {
        if let Some((scope, _)) = self.file_record(id).await? {
            return self
                .module_files
                .as_ref()
                .unwrap()
                .update(scope, id, payload, None);
        }
        if self.structured {
            self.ensure_unambiguous_id(id).await?;
        }
        if self.update_managed_entity(id, payload, None).await? {
            return Ok(());
        }
        if let Some(previous) = self.asset(id).await? {
            let mut c = crate::asset_store::canonical(
                payload,
                if previous["type"] == "scene" {
                    "scenario"
                } else {
                    "asset"
                },
            );
            let mut metadata = previous["metadata"].clone();
            for (k, v) in c["metadata"].as_object().unwrap() {
                // Legacy projections do not carry generated artifacts. Do not erase them.
                if k == "artifacts" && !payload["metadata"].is_object() {
                    continue;
                }
                metadata[k] = v.clone();
            }
            c["metadata"] = metadata;
            c["type"] = previous["type"].clone();
            anyhow::ensure!(
                self.save_asset(&c, previous["revision"].as_i64().unwrap())
                    .await?,
                "Asset changed; refresh before editing"
            );
            return Ok(());
        }
        let previous_run: Option<String> = sqlx::query_scalar(&self.record_sql(
            "run",
            "data",
            "SELECT payload_json FROM entities WHERE id=? AND kind='run'",
            "SELECT payload_json FROM entities WHERE id=$1 AND kind='run'",
        )?)
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(previous) = previous_run {
            let previous: Value = serde_json::from_str(&previous)?;
            anyhow::ensure!(
                self.compare_and_swap_run(&previous, payload).await?,
                "Run status has changed. Refresh and try again."
            );
            return Ok(());
        }
        let identity = sqlx::query(&self.records_sql(
            "SELECT kind,center_id FROM entities WHERE id=?",
            "SELECT kind,center_id FROM entities WHERE id=$1",
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let persisted = if let Some(ref r) = identity {
            crate::entity_model::stored(r.try_get("kind")?, r.try_get("center_id")?, payload)
        } else {
            payload.clone()
        };
        let (kind, center) = if let Some(ref r) = identity {
            (
                r.try_get::<&str, _>("kind")?,
                r.try_get::<&str, _>("center_id")?,
            )
        } else {
            if self.find_dataset_version(id).await?.is_some() {
                self.update_dataset_version(id, payload).await?;
            }
            return Ok(());
        };
        anyhow::ensure!(
            !self.partitioned || crate::business_store::owner(kind, center)? != "metadata_archives",
            "Historical archives are read-only"
        );
        if self.structured {
            self.write_record(kind, center, id, None, &persisted, "update", None)
                .await?;
            return Ok(());
        }
        let sql = self.record_sql(
            kind,
            center,
            "UPDATE entities SET payload_json = ?, updated_at = ? WHERE id = ?",
            "UPDATE entities SET payload_json = $1, updated_at = $2 WHERE id = $3",
        )?;
        let result = sqlx::query(&sql)
            .bind(persisted.to_string())
            .bind(chrono::Utc::now().to_rfc3339())
            .bind(id)
            .execute(&self.pool)
            .await?;
        if result.rows_affected() == 0 && self.find_dataset_version(id).await?.is_some() {
            self.update_dataset_version(id, payload).await?;
        }
        Ok(())
    }

    pub async fn update_with_external_key(
        &self,
        id: &str,
        external_key: &str,
        payload: &Value,
    ) -> anyhow::Result<()> {
        if let Some((scope, _)) = self.file_record(id).await? {
            return self.module_files.as_ref().unwrap().update(
                scope,
                id,
                payload,
                Some(external_key),
            );
        }
        if self.structured {
            self.ensure_unambiguous_id(id).await?;
        }
        if self
            .update_managed_entity(id, payload, Some(external_key))
            .await?
        {
            return Ok(());
        }
        let identity = sqlx::query(&self.records_sql(
            "SELECT kind,center_id FROM entities WHERE id=?",
            "SELECT kind,center_id FROM entities WHERE id=$1",
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let persisted = if let Some(ref r) = identity {
            crate::entity_model::stored(r.try_get("kind")?, r.try_get("center_id")?, payload)
        } else {
            payload.clone()
        };
        let (kind, center) = if let Some(ref r) = identity {
            (
                r.try_get::<&str, _>("kind")?,
                r.try_get::<&str, _>("center_id")?,
            )
        } else {
            if self.find_dataset_version(id).await?.is_some() {
                self.update_dataset_version(id, payload).await?;
            }
            return Ok(());
        };
        anyhow::ensure!(
            !self.partitioned || crate::business_store::owner(kind, center)? != "metadata_archives",
            "Historical archives are read-only"
        );
        if self.structured {
            self.write_record(
                kind,
                center,
                id,
                Some(external_key),
                &persisted,
                "update",
                None,
            )
            .await?;
            return Ok(());
        }
        let sql = self.record_sql(kind, center,
            "UPDATE entities SET external_key = ?, payload_json = ?, updated_at = ? WHERE id = ?",
            "UPDATE entities SET external_key = $1, payload_json = $2, updated_at = $3 WHERE id = $4",
        )?;
        sqlx::query(&sql)
            .bind(external_key)
            .bind(persisted.to_string())
            .bind(chrono::Utc::now().to_rfc3339())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn delete_in_center(
        &self,
        id: &str,
        kind: &str,
        center_id: &str,
    ) -> anyhow::Result<bool> {
        if let (Some(files), Some(scope)) =
            (&self.module_files, module_files::scope(kind, center_id))
        {
            return files.delete(scope, id);
        }
        if kind == "item" && matches!(center_id, "asset" | "scenario") {
            let predicate = if center_id == "scenario" {
                "asset_type='scene'"
            } else {
                "asset_type<>'scene'"
            };
            let query = format!(
                "DELETE FROM asset_versions WHERE id={} AND {predicate}",
                self.sql("?", "$1")
            );
            return Ok(sqlx::query(&query)
                .bind(id)
                .execute(&self.pool)
                .await?
                .rows_affected()
                > 0);
        }
        if kind == "item" && center_id == "data" {
            return self.delete_dataset_with_tombstone(id).await;
        }
        anyhow::ensure!(
            !self.partitioned
                || crate::business_store::owner(kind, center_id)? != "metadata_archives",
            "Historical archives are read-only"
        );
        if self.structured {
            let table = crate::structured_store::owner(kind, center_id)?;
            let query = if table == "activity_log" {
                format!(
                    "DELETE FROM {table} WHERE id={} AND domain={} AND {}='activity'",
                    self.sql("?", "$1"),
                    self.sql("?", "$2"),
                    self.sql("?", "$3")
                )
            } else {
                format!(
                    "DELETE FROM {table} WHERE id={} AND center_id={} AND kind={}",
                    self.sql("?", "$1"),
                    self.sql("?", "$2"),
                    self.sql("?", "$3")
                )
            };
            return Ok(sqlx::query(&query)
                .bind(id)
                .bind(center_id)
                .bind(kind)
                .execute(&self.pool)
                .await?
                .rows_affected()
                > 0);
        }
        let sql = self.record_sql(
            kind,
            center_id,
            "DELETE FROM entities WHERE id = ? AND kind = ? AND center_id = ?",
            "DELETE FROM entities WHERE id = $1 AND kind = $2 AND center_id = $3",
        )?;
        let result = sqlx::query(&sql)
            .bind(id)
            .bind(kind)
            .bind(center_id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn list(&self, kind: &str) -> anyhow::Result<Vec<Value>> {
        if self.module_files.is_some() && matches!(kind, "simulation_runtime" | "simulator") {
            return self.list_center(kind, "simulation").await;
        }
        let sql = self.kind_sql(kind,
            "SELECT kind,center_id,payload_json FROM entities WHERE kind = ? ORDER BY updated_at DESC",
            "SELECT kind,center_id,payload_json FROM entities WHERE kind = $1 ORDER BY updated_at DESC",
        );
        let rows = sqlx::query(&sql).bind(kind).fetch_all(&self.pool).await?;
        let mut values = Vec::new();
        for r in rows {
            let k: String = r.try_get("kind")?;
            let c: String = r.try_get("center_id")?;
            values.push(
                self.project_execution(&k, &c, crate::entity_model::row(r)?)
                    .await?,
            );
        }
        if let Some(files) = &self.module_files {
            for (scope, value) in files.list(kind, None)? {
                values.push(
                    self.project_execution(scope.kind, scope.center, value)
                        .await?,
                );
            }
            if kind == "item" {
                values.sort_by(|a, b| b["updatedAt"].as_str().cmp(&a["updatedAt"].as_str()));
            }
        }
        if kind == "item" {
            values.extend(
                self.assets()
                    .await?
                    .iter()
                    .map(crate::asset_store::projection),
            );
        }
        if kind == "storage_source" {
            for v in &mut values {
                *v = self.hydrate_source(v.clone()).await?;
            }
        }
        Ok(values)
    }

    pub async fn list_center(&self, kind: &str, center_id: &str) -> anyhow::Result<Vec<Value>> {
        if let (Some(files), Some(_)) = (&self.module_files, module_files::scope(kind, center_id)) {
            let mut values = vec![];
            for (_, value) in files.list(kind, Some(center_id))? {
                values.push(self.project_execution(kind, center_id, value).await?);
            }
            values.sort_by(|a, b| {
                b["updatedAt"]
                    .as_str()
                    .cmp(&a["updatedAt"].as_str())
                    .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
            });
            return Ok(values);
        }
        if kind == "item" && matches!(center_id, "asset" | "scenario") {
            return Ok(self
                .assets()
                .await?
                .iter()
                .filter(|a| (a["type"] == "scene") == (center_id == "scenario"))
                .map(crate::asset_store::projection)
                .collect());
        }
        if kind == "item" && center_id == "data" {
            return self.list_dataset_versions().await;
        }
        let sql = self.record_sql(kind, center_id,
            "SELECT kind,center_id,payload_json FROM entities WHERE kind = ? AND center_id = ? ORDER BY updated_at DESC",
            "SELECT kind,center_id,payload_json FROM entities WHERE kind = $1 AND center_id = $2 ORDER BY updated_at DESC",
        )?;
        let rows = sqlx::query(&sql)
            .bind(kind)
            .bind(center_id)
            .fetch_all(&self.pool)
            .await?;
        let mut values = Vec::new();
        for r in rows {
            values.push(
                self.project_execution(kind, center_id, crate::entity_model::row(r)?)
                    .await?,
            );
        }
        Ok(values)
    }

    pub async fn find(&self, id: &str) -> anyhow::Result<Option<Value>> {
        if let Some((scope, value)) = self.file_record(id).await? {
            return Ok(Some(
                self.project_execution(scope.kind, scope.center, value)
                    .await?,
            ));
        }
        if self.structured {
            self.ensure_unambiguous_id(id).await?;
        }
        if let Some(c) = self.asset(id).await? {
            return Ok(Some(crate::asset_store::projection(&c)));
        }
        let sql = self.records_sql(
            "SELECT kind,center_id,payload_json FROM entities WHERE id = ? AND kind <> 'asset_migration_backup'",
            "SELECT kind,center_id,payload_json FROM entities WHERE id = $1 AND kind <> 'asset_migration_backup'",
        );
        let row = sqlx::query(&sql)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        let value = if let Some(r) = row {
            let k: String = r.try_get("kind")?;
            let c: String = r.try_get("center_id")?;
            Some(
                self.project_execution(&k, &c, crate::entity_model::row(r)?)
                    .await?,
            )
        } else {
            None
        };
        if let Some(v) = value {
            if v["storageBackendId"].is_string() && v.get("managedMode").is_some() {
                return Ok(Some(self.hydrate_source(v).await?));
            }
            return Ok(Some(v));
        }
        Ok(None)
    }

    pub async fn find_in_center(
        &self,
        id: &str,
        kind: &str,
        center_id: &str,
    ) -> anyhow::Result<Option<Value>> {
        if let (Some(files), Some(scope)) =
            (&self.module_files, module_files::scope(kind, center_id))
        {
            return match files.find(scope, id)? {
                Some(value) => Ok(Some(self.project_execution(kind, center_id, value).await?)),
                None => Ok(None),
            };
        }
        if kind == "item" && matches!(center_id, "asset" | "scenario") {
            return Ok(self
                .asset(id)
                .await?
                .filter(|c| (c["type"] == "scene") == (center_id == "scenario"))
                .map(|c| crate::asset_store::projection(&c)));
        }
        if kind == "item" && center_id == "data" {
            return self.find_dataset_version(id).await;
        }
        let sql = self.record_sql(kind, center_id,
            "SELECT kind,center_id,payload_json FROM entities WHERE id = ? AND kind = ? AND center_id = ?",
            "SELECT kind,center_id,payload_json FROM entities WHERE id = $1 AND kind = $2 AND center_id = $3",
        )?;
        let row = sqlx::query(&sql)
            .bind(id)
            .bind(kind)
            .bind(center_id)
            .fetch_optional(&self.pool)
            .await?;
        let value = if let Some(r) = row {
            let k: String = r.try_get("kind")?;
            let c: String = r.try_get("center_id")?;
            Some(
                self.project_execution(&k, &c, crate::entity_model::row(r)?)
                    .await?,
            )
        } else {
            None
        };
        if let Some(v) = value {
            if v["storageBackendId"].is_string() && v.get("managedMode").is_some() {
                return Ok(Some(self.hydrate_source(v).await?));
            }
            return Ok(Some(v));
        }
        Ok(None)
    }

    pub async fn external_exists(&self, external_key: &str) -> anyhow::Result<bool> {
        if let Some(files) = &self.module_files {
            if files.external_exists(external_key, None)? {
                return Ok(true);
            }
        }
        let sql = self.records_sql(
            "SELECT COUNT(*) FROM entities WHERE external_key = ?",
            "SELECT COUNT(*) FROM entities WHERE external_key = $1",
        );
        let count: i64 = sqlx::query_scalar(&sql)
            .bind(external_key)
            .fetch_one(&self.pool)
            .await?;
        if count > 0 {
            return Ok(true);
        }
        let sql = self.sql(
            "SELECT COUNT(*) FROM dataset_versions WHERE external_key = ?",
            "SELECT COUNT(*) FROM dataset_versions WHERE external_key = $1",
        );
        let count: i64 = sqlx::query_scalar(&sql)
            .bind(external_key)
            .fetch_one(&self.pool)
            .await?;
        Ok(count > 0)
    }

    pub async fn external_exists_except(
        &self,
        external_key: &str,
        id: &str,
    ) -> anyhow::Result<bool> {
        if let Some(files) = &self.module_files {
            if files.external_exists(external_key, Some(id))? {
                return Ok(true);
            }
        }
        let sql = self.records_sql(
            "SELECT COUNT(*) FROM entities WHERE external_key = ? AND id <> ?",
            "SELECT COUNT(*) FROM entities WHERE external_key = $1 AND id <> $2",
        );
        let count: i64 = sqlx::query_scalar(&sql)
            .bind(external_key)
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
        Ok(count > 0)
    }

    async fn insert_dataset_version(
        &self,
        _id: &str,
        external_key: Option<&str>,
        payload: &Value,
        created_at: Option<&str>,
        updated_at: Option<&str>,
    ) -> anyhow::Result<()> {
        let mut value = crate::dataset_model::normalize(payload.clone());
        if let Some(at) = created_at {
            value["createdAt"] = serde_json::json!(at);
        }
        if let Some(at) = updated_at {
            value["updatedAt"] = serde_json::json!(at);
        }
        let mut tx = self.pool.begin().await?;
        self.insert_dataset_tx(&mut tx, &value, external_key)
            .await?;
        self.save_dataset_relations_tx(&mut tx, payload, &value)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn update_dataset_version(&self, reference: &str, payload: &Value) -> anyhow::Result<()> {
        let previous = self
            .find_dataset_version(reference)
            .await?
            .context("Dataset does not exist")?;
        let value = crate::dataset_model::normalize(payload.clone());
        anyhow::ensure!(
            !self
                .dataset_name_exists(
                    value["name"].as_str().unwrap_or_default(),
                    value["version"].as_str().unwrap_or_default(),
                    value["id"].as_str().unwrap_or_default()
                )
                .await?,
            "dataset_conflict: This dataset name and version already exist."
        );
        anyhow::ensure!(
            value["id"] == previous["id"] && value["version"] == previous["version"],
            "Dataset identity is immutable; create a version"
        );
        if self.has_card_columns().await? {
            anyhow::ensure!(
                payload
                    .get("revision")
                    .is_none_or(|v| *v == previous["revision"]),
                "dataset_conflict: Metadata has changed. Reload before editing."
            );
            let mut tx = self.pool.begin().await?;
            self.update_card_tx(&mut tx, &previous, &value).await?;
            tx.commit().await?;
            return Ok(());
        }
        let sql = self.sql(
            "UPDATE dataset_versions SET name=?, lifecycle=?, source_uri=?, metadata_json=?, updated_at=?, external_key=CASE WHEN ? THEN NULL ELSE external_key END WHERE id=? AND version=?",
            "UPDATE dataset_versions SET name=$1, lifecycle=$2, source_uri=$3, metadata_json=$4, updated_at=$5, external_key=CASE WHEN $6 THEN NULL ELSE external_key END WHERE id=$7 AND version=$8");
        sqlx::query(&sql)
            .bind(value["name"].as_str())
            .bind(value["lifecycle"].as_str())
            .bind(value["sourceUri"].as_str())
            .bind(value.to_string())
            .bind(value["updatedAt"].as_str())
            .bind(
                ["name", "sourceUri", "storageBackendId"]
                    .iter()
                    .any(|key| value[*key] != previous[*key]),
            )
            .bind(value["id"].as_str())
            .bind(value["version"].as_str())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn list_dataset_versions(&self) -> anyhow::Result<Vec<Value>> {
        let rows = sqlx::query(&format!(
            "SELECT {} FROM dataset_versions WHERE 1=1{} ORDER BY updated_at DESC",
            self.card_columns().await?,
            self.active_dataset_filter()
        ))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| crate::dataset_card::decode(&row))
            .collect()
    }

    async fn find_dataset_version(&self, reference: &str) -> anyhow::Result<Option<Value>> {
        let (id, version) = crate::dataset_model::split_reference(reference)?;
        let columns = self.card_columns().await?;
        let active = self.active_dataset_filter();
        let sqlite = format!(
            "SELECT {columns} FROM dataset_versions WHERE id=? AND (? IS NULL OR version=?) {active} LIMIT 2"
        );
        let pg = format!(
            "SELECT {columns} FROM dataset_versions WHERE id=$1 AND ($2::text IS NULL OR version=$3) {active} LIMIT 2"
        );
        let rows = sqlx::query(self.sql(&sqlite, &pg))
            .bind(id)
            .bind(version.as_deref())
            .bind(version.as_deref())
            .fetch_all(&self.pool)
            .await?;
        anyhow::ensure!(
            rows.len() <= 1,
            "dataset_reference: Specify the dataset ID and version explicitly."
        );
        rows.first().map(crate::dataset_card::decode).transpose()
    }

    pub async fn find_dataset_by_external_key(
        &self,
        external_key: &str,
    ) -> anyhow::Result<Option<Value>> {
        let columns = self.card_columns().await?;
        let active = self.active_dataset_filter();
        let sqlite = format!("SELECT {columns} FROM dataset_versions WHERE external_key=?{active}");
        let pg = format!("SELECT {columns} FROM dataset_versions WHERE external_key=$1{active}");
        let row = sqlx::query(self.sql(&sqlite, &pg))
            .bind(external_key)
            .fetch_optional(&self.pool)
            .await?;
        row.map(|entry| crate::dataset_card::decode(&entry))
            .transpose()
    }

    pub(crate) fn sql<'a>(&self, sqlite: &'a str, postgres: &'a str) -> &'a str {
        match self.flavor {
            DatabaseFlavor::Sqlite => sqlite,
            DatabaseFlavor::Postgres => postgres,
        }
    }
}
