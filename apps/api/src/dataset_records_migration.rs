//! Move dataset evidence to its durable destinations before retiring the old table.
use crate::{
    dataset_card, dataset_model, dataset_record_services::RecordServices, lineage, module_files,
    repository::MetadataRepository,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sqlx::{Any, Row, Transaction};
use std::collections::BTreeMap;

impl MetadataRepository {
    pub async fn retire_dataset_records(&self, services: &RecordServices) -> Result<bool> {
        if !self.has_dataset_records_table().await? {
            return Ok(false);
        }
        let rows = sqlx::query(
            "SELECT kind,payload_json FROM v2_dataset_records_records ORDER BY kind,id",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut tombstones = Vec::new();
        let mut reports = Vec::new();
        let mut lineage_events = Vec::new();
        for row in rows {
            let value: Value = serde_json::from_str(row.try_get("payload_json")?)?;
            match row.try_get::<&str, _>("kind")? {
                "dataset_tombstone" => tombstones.push(value),
                "dataset_report" => reports.push(value),
                "dataset_lineage" => lineage_events.push(value),
                "dataset_probe" => {}
                kind => anyhow::bail!("Unexpected legacy dataset record kind: {kind}"),
            }
        }

        for tombstone in &tombstones {
            let reference = tombstone["id"]
                .as_str()
                .context("Missing tombstone reference")?;
            let has_provenance = tombstone["provenance"]
                .as_object()
                .is_some_and(|p| p.values().any(|v| !v.is_null()));
            if has_provenance
                && !lineage_events
                    .iter()
                    .any(|event| event["datasetRef"] == reference)
            {
                lineage_events.push(
                    json!({"id":format!("tombstone-provenance:{reference}"),"datasetRef":reference,
                    "createdAt":tombstone["deletedAt"],"provenance":tombstone["provenance"]}),
                );
            }
        }

        // Verify the external destinations before altering the SQL schema. Uploads
        // are content addressed, and replay checks the remote event listing first.
        let lineage = services.lineage()?;
        let output = services.report_output()?;
        let mut known = lineage.relations(true).await?;
        for relation in &lineage_events {
            let reference = relation["datasetRef"]
                .as_str()
                .context("Missing lineage reference")?;
            if known.get(reference) == Some(relation) {
                continue;
            }
            ensure!(
                !known.contains_key(reference),
                "Conflicting OpenLineage history for {reference}"
            );
            let producer = relation["provenance"]["simulationRunId"]
                .as_str()
                .or(relation["provenance"]["pipelineRunId"].as_str());
            let run = if let Some(id) = producer {
                self.find(id).await?
            } else {
                None
            };
            let verified = run.as_ref().filter(|run| {
                lineage::is_publication_verified(run)
                    && run["publication"]["datasetRef"] == reference
            });
            let at = relation["createdAt"]
                .as_str()
                .context("Missing legacy lineage timestamp")?;
            lineage
                .send(&lineage.event(relation, at, verified.and_then(|run| run["id"].as_str()))?)
                .await?;
        }
        known = lineage.relations(true).await?;
        for relation in &lineage_events {
            ensure!(
                known.get(relation["datasetRef"].as_str().unwrap()) == Some(relation),
                "OpenLineage round-trip did not preserve a historical relation"
            );
        }

        let mut uploads = tokio::task::JoinSet::new();
        let mut references = Vec::with_capacity(reports.len());
        // Bound concurrent signed requests while avoiding one network round trip at a time.
        for report in reports {
            let store = output.clone();
            uploads.spawn(async move {
                let locator = store.upload(&report).await?;
                Ok::<_, anyhow::Error>((report, locator))
            });
            if uploads.len() >= 6 {
                references.push(uploads.join_next().await.unwrap()??);
            }
        }
        while let Some(result) = uploads.join_next().await {
            references.push(result??);
        }

        let columns = self.card_columns().await?;
        let has_platform_settings = self.has_platform_settings().await?;
        let mut tx = self.pool.begin().await?;
        self.add_dataset_record_columns(&mut tx).await?;
        let rows = sqlx::query(&format!("SELECT {columns} FROM dataset_versions"))
            .fetch_all(&mut *tx)
            .await?;
        let mut owners = BTreeMap::new();
        for row in rows {
            let value = dataset_card::decode(&row)?;
            owners.insert(
                dataset_model::reference(&value),
                value["id"]
                    .as_str()
                    .context("Missing dataset ID")?
                    .to_owned(),
            );
        }
        for value in &tombstones {
            let reference = value["id"]
                .as_str()
                .context("Missing old tombstone identity")?;
            let deleted_at = value["deletedAt"]
                .as_str()
                .context("Missing deleted time")?;
            // Historical aliases and versions can share the old logical ID or
            // display name. Their original transport references remain distinct.
            let dataset_id = value["datasetId"]
                .as_str()
                .unwrap_or(dataset_model::split_reference(reference)?.0);
            let version = value["version"]
                .as_str()
                .context("Missing deleted version label")?;
            let name = value["name"].as_str().context("Missing deleted name")?;
            let source_created = value["createdAt"].as_str().unwrap_or(deleted_at);
            let restore_id = if dataset_id == reference {
                dataset_id
            } else {
                reference
            };
            let card =
                dataset_model::normalize(json!({"id":restore_id,"name":name,"version":version,
                "lifecycle":"archived","createdAt":source_created,"updatedAt":deleted_at}));
            self.insert_dataset_tx(&mut tx, &card, None).await?;
            let sql = self.sql(
                "UPDATE dataset_versions SET deleted_at=?,deleted_ref=?,deleted_dataset_id=? WHERE id=?",
                "UPDATE dataset_versions SET deleted_at=$1,deleted_ref=$2,deleted_dataset_id=$3 WHERE id=$4");
            sqlx::query(sql)
                .bind(deleted_at)
                .bind(reference)
                .bind(dataset_id)
                .bind(restore_id)
                .execute(&mut *tx)
                .await?;
            owners.insert(reference.to_owned(), restore_id.to_owned());
        }
        for (report, locator) in references {
            let reference = report["datasetRef"]
                .as_str()
                .context("Missing report version reference")?;
            let owner = owners
                .get(reference)
                .with_context(|| format!("Dataset report owner not found: {reference}"))?;
            self.attach_report_tx(
                &mut tx,
                owner,
                report["id"].as_str().context("Missing report ID")?,
                &locator,
            )
            .await?;
        }

        let mut excluded = module_files::TABLES.to_vec();
        excluded.extend(["data_sources", "assistant_sessions", "dataset_records"]);
        if has_platform_settings {
            excluded.push("entities");
        }
        self.replace_entity_view(&mut tx, &excluded).await?;
        sqlx::query("DROP VIEW v2_dataset_records_records")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DROP TABLE dataset_records")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn add_dataset_record_columns(&self, tx: &mut Transaction<'_, Any>) -> Result<()> {
        if self.sql("sqlite", "pg") == "sqlite" {
            let side_objects:Vec<String>=sqlx::query_scalar(
                "SELECT sql FROM sqlite_master WHERE tbl_name='dataset_versions' AND type IN ('index','trigger') AND sql IS NOT NULL ORDER BY name")
                .fetch_all(&mut **tx).await?;
            sqlx::query("ALTER TABLE dataset_versions RENAME TO dataset_versions_v10")
                .execute(&mut **tx)
                .await?;
            sqlx::query("CREATE TABLE dataset_versions(
                id TEXT PRIMARY KEY NOT NULL,name TEXT NOT NULL,version TEXT NOT NULL,lifecycle TEXT NOT NULL,
                external_key TEXT UNIQUE,source_uri TEXT,metadata_json TEXT NOT NULL,created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,storage_backend_id TEXT,readme TEXT NOT NULL DEFAULT '',
                revision BIGINT NOT NULL DEFAULT 1 CHECK(revision>0),
                tags_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(tags_json)),
                deleted_at TEXT,deleted_ref TEXT UNIQUE,deleted_dataset_id TEXT,lineage_pending TEXT,
                report_refs_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(report_refs_json) AND json_type(report_refs_json)='object'),
                CHECK((deleted_at IS NULL AND deleted_ref IS NULL AND deleted_dataset_id IS NULL) OR
                      (deleted_at IS NOT NULL AND deleted_ref IS NOT NULL AND deleted_dataset_id IS NOT NULL))
            )").execute(&mut **tx).await?;
            let cols = "id,name,version,lifecycle,external_key,source_uri,metadata_json,created_at,updated_at,storage_backend_id,readme,revision,tags_json";
            sqlx::query(&format!(
                "INSERT INTO dataset_versions({cols}) SELECT {cols} FROM dataset_versions_v10"
            ))
            .execute(&mut **tx)
            .await?;
            sqlx::query("DROP TABLE dataset_versions_v10")
                .execute(&mut **tx)
                .await?;
            for ddl in side_objects {
                sqlx::query(&ddl).execute(&mut **tx).await?;
            }
        } else {
            sqlx::query("ALTER TABLE dataset_versions DROP CONSTRAINT dataset_versions_name_version_key,
                ADD COLUMN deleted_at TEXT, ADD COLUMN deleted_ref TEXT UNIQUE, ADD COLUMN deleted_dataset_id TEXT,
                ADD COLUMN lineage_pending TEXT, ADD COLUMN report_refs_json JSONB NOT NULL DEFAULT '{}'::jsonb,
                ADD CHECK (jsonb_typeof(report_refs_json)='object'),
                ADD CHECK ((deleted_at IS NULL AND deleted_ref IS NULL AND deleted_dataset_id IS NULL) OR
                    (deleted_at IS NOT NULL AND deleted_ref IS NOT NULL AND deleted_dataset_id IS NOT NULL))")
                .execute(&mut **tx).await?;
        }
        for sql in [
            "CREATE UNIQUE INDEX dataset_active_name_version ON dataset_versions(name,version) WHERE deleted_at IS NULL",
            "CREATE INDEX dataset_deleted_identity ON dataset_versions(deleted_dataset_id,version) WHERE deleted_at IS NOT NULL",
            "CREATE INDEX dataset_lineage_pending ON dataset_versions(id) WHERE lineage_pending IS NOT NULL",
        ] {
            sqlx::query(sql).execute(&mut **tx).await?;
        }
        Ok(())
    }
}

impl MetadataRepository {
    pub(crate) async fn simplify_dataset_deletion(&self) -> Result<bool> {
        let probe = self.sql(
            "SELECT COUNT(*) FROM pragma_table_info('dataset_versions') WHERE name='deleted_ref'",
            "SELECT COUNT(*) FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='dataset_versions' AND column_name='deleted_ref'",
        );
        if sqlx::query_scalar::<_, i64>(probe)
            .fetch_one(&self.pool)
            .await?
            == 0
        {
            return Ok(false);
        }
        let mut tx = self.pool.begin().await?;
        let tombstones = sqlx::query("SELECT deleted_ref,deleted_dataset_id,version FROM dataset_versions WHERE deleted_at IS NOT NULL")
            .fetch_all(&mut *tx).await?;
        for row in tombstones {
            let reference: String = row.try_get("deleted_ref")?;
            let dataset_id: String = row.try_get("deleted_dataset_id")?;
            let version: String = row.try_get("version")?;
            let (base, qualified_version) = dataset_model::split_reference(&reference)?;
            ensure!(
                base == dataset_id && qualified_version.as_deref().is_none_or(|v| v == version),
                "Deletion identity cannot be derived from its exact reference: {reference}"
            );
        }
        sqlx::query("DROP INDEX dataset_deleted_identity")
            .execute(&mut *tx)
            .await?;
        if self.sql("sqlite", "pg") == "sqlite" {
            let side_objects: Vec<String> = sqlx::query_scalar("SELECT sql FROM sqlite_master WHERE tbl_name='dataset_versions' AND type IN ('index','trigger') AND sql IS NOT NULL ORDER BY name")
                .fetch_all(&mut *tx).await?;
            sqlx::query(
                "ALTER TABLE dataset_versions RENAME TO dataset_versions_before_deletion_cleanup",
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query("CREATE TABLE dataset_versions (
                id TEXT PRIMARY KEY NOT NULL,name TEXT NOT NULL,version TEXT NOT NULL,lifecycle TEXT NOT NULL,
                external_key TEXT UNIQUE,source_uri TEXT,metadata_json TEXT NOT NULL,created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,storage_backend_id TEXT,readme TEXT NOT NULL DEFAULT '',
                revision BIGINT NOT NULL DEFAULT 1 CHECK(revision>0),tags_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(tags_json)),
                deleted_at TEXT,legacy_deleted_ref TEXT,lineage_pending TEXT,
                report_refs_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(report_refs_json) AND json_type(report_refs_json)='object'),
                CHECK(legacy_deleted_ref IS NULL OR (deleted_at IS NOT NULL AND legacy_deleted_ref<>id))
            )").execute(&mut *tx).await?;
            let columns = "id,name,version,lifecycle,external_key,source_uri,metadata_json,created_at,updated_at,storage_backend_id,readme,revision,tags_json,deleted_at,lineage_pending,report_refs_json";
            sqlx::query(&format!("INSERT INTO dataset_versions({columns},legacy_deleted_ref) SELECT {columns},NULLIF(deleted_ref,id) FROM dataset_versions_before_deletion_cleanup"))
                .execute(&mut *tx).await?;
            sqlx::query("DROP TABLE dataset_versions_before_deletion_cleanup")
                .execute(&mut *tx)
                .await?;
            for ddl in side_objects {
                sqlx::query(&ddl).execute(&mut *tx).await?;
            }
        } else {
            sqlx::query("ALTER TABLE dataset_versions ADD COLUMN legacy_deleted_ref TEXT")
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE dataset_versions SET legacy_deleted_ref=NULLIF(deleted_ref,id) WHERE deleted_at IS NOT NULL").execute(&mut *tx).await?;
            sqlx::query("ALTER TABLE dataset_versions DROP COLUMN deleted_ref, DROP COLUMN deleted_dataset_id, ADD CHECK(legacy_deleted_ref IS NULL OR (deleted_at IS NOT NULL AND legacy_deleted_ref<>id))")
                .execute(&mut *tx).await?;
        }
        sqlx::query("CREATE UNIQUE INDEX dataset_legacy_deleted_ref ON dataset_versions(legacy_deleted_ref) WHERE legacy_deleted_ref IS NOT NULL")
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(true)
    }
}
