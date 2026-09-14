use crate::{
    dataset_model, dataset_record_services::DatasetReports, repository::MetadataRepository,
};
use serde_json::{Value, json};
use sqlx::{Any, Row, Transaction};
use std::collections::HashMap;

impl MetadataRepository {
    pub(crate) async fn insert_dataset_tx(
        &self,
        tx: &mut Transaction<'_, Any>,
        value: &Value,
        external_key: Option<&str>,
    ) -> anyhow::Result<()> {
        let probe=self.sql("SELECT COUNT(*) FROM pragma_table_info('dataset_versions') WHERE name='revision'","SELECT COUNT(*) FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='dataset_versions' AND column_name='revision'");
        if sqlx::query_scalar::<_, i64>(probe)
            .fetch_one(&mut **tx)
            .await?
            > 0
        {
            let sql=self.sql("INSERT INTO dataset_versions(id,name,version,lifecycle,external_key,source_uri,metadata_json,created_at,updated_at,storage_backend_id,tags_json,readme,revision) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,1)","INSERT INTO dataset_versions(id,name,version,lifecycle,external_key,source_uri,metadata_json,created_at,updated_at,storage_backend_id,tags_json,readme,revision) VALUES($1,$2,$3,$4,$5,$6,$7::jsonb,$8,$9,$10,$11::jsonb,$12,1)");
            sqlx::query(&sql)
                .bind(value["id"].as_str())
                .bind(value["name"].as_str())
                .bind(value["version"].as_str())
                .bind(value["lifecycle"].as_str())
                .bind(external_key)
                .bind(value["sourceUri"].as_str())
                .bind(crate::dataset_card::packed(value).to_string())
                .bind(value["createdAt"].as_str())
                .bind(value["updatedAt"].as_str())
                .bind(value["storageBackendId"].as_str())
                .bind(value["tags"].to_string())
                .bind(value["description"].as_str())
                .execute(&mut **tx)
                .await?;
            return Ok(());
        }
        let sql = self.sql(
            "INSERT INTO dataset_versions (id,name,version,lifecycle,external_key,source_uri,metadata_json,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?)",
            "INSERT INTO dataset_versions (id,name,version,lifecycle,external_key,source_uri,metadata_json,created_at,updated_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)");
        sqlx::query(&sql)
            .bind(value["id"].as_str())
            .bind(value["name"].as_str())
            .bind(value["version"].as_str())
            .bind(value["lifecycle"].as_str())
            .bind(external_key)
            .bind(value["sourceUri"].as_str())
            .bind(value.to_string())
            .bind(value["createdAt"].as_str())
            .bind(value["updatedAt"].as_str())
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    async fn save_related_tx(
        &self,
        tx: &mut Transaction<'_, Any>,
        id: &str,
        kind: &str,
        value: &Value,
    ) -> anyhow::Result<()> {
        if self.structured {
            self.write_record_tx(tx, kind, "data", id, None, value, "ignore", None, None)
                .await?;
            return Ok(());
        }

        let sql = self.record_sql(kind,"data",
            "INSERT INTO entities (id,kind,center_id,payload_json,created_at,updated_at) VALUES (?,?,'data',?,?,?) ON CONFLICT(id) DO NOTHING",
            "INSERT INTO entities (id,kind,center_id,payload_json,created_at,updated_at) VALUES ($1,$2,'data',$3,$4,$5) ON CONFLICT(id) DO NOTHING")?;
        let now = chrono::Utc::now().to_rfc3339();
        sqlx::query(&sql)
            .bind(id)
            .bind(kind)
            .bind(value.to_string())
            .bind(&now)
            .bind(&now)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub(crate) async fn save_dataset_relations_tx(
        &self,
        tx: &mut Transaction<'_, Any>,
        original: &Value,
        dataset: &Value,
    ) -> anyhow::Result<()> {
        let reference = dataset_model::reference(dataset);
        if let Some(provenance) = original.get("provenance").or(original.get("lineage")) {
            let mut provenance = provenance.clone();
            if let Some(parent) = provenance["parentDatasetId"]
                .as_str()
                .filter(|id| !id.contains('@'))
            {
                let sql = self.sql(
                    "SELECT version FROM dataset_versions WHERE id=? LIMIT 2",
                    "SELECT version FROM dataset_versions WHERE id=$1 LIMIT 2",
                );
                let parents: Vec<String> = sqlx::query_scalar(sql)
                    .bind(parent)
                    .fetch_all(&mut **tx)
                    .await?;
                if parents.len() == 1 {
                    provenance["parentDatasetId"] = json!(dataset_model::reference(
                        &json!({"id":parent,"version":parents[0]})
                    ));
                }
                anyhow::ensure!(
                    parents.len() <= 1,
                    "dataset_reference: parent requires an explicit version"
                );
            }
            let id = format!("lineage:{reference}");
            let record = json!({"id":id,"datasetRef":reference,"provenance":provenance});
            if self.record_services.is_some() {
                self.queue_lineage_tx(tx, dataset["id"].as_str().unwrap(), &record)
                    .await?;
            } else {
                self.save_related_tx(tx, &id, "dataset_lineage", &record)
                    .await?;
            }
        }
        for (suffix, report) in [
            ("metadata", original.get("validation")),
            ("reader", original.pointer("/profile/validation")),
        ] {
            if let Some(report) = report {
                let id = format!("report:{reference}:legacy-{suffix}");
                let record = json!({"id":id,"datasetRef":reference,"datasetId":dataset["id"],"version":dataset["version"],"kind":suffix,"scope":"legacy_declaration","report":report,"migrated":true,"verified":false});
                if self.record_services.is_some() {
                    self.save_report_tx(tx, &record).await?;
                } else {
                    self.save_related_tx(tx, &id, "dataset_report", &record)
                        .await?;
                }
            }
        }
        Ok(())
    }

    pub(crate) async fn dataset_reports(&self, dataset: &Value) -> anyhow::Result<DatasetReports> {
        let reference = dataset_model::reference(dataset);
        let mut reports = if let Some(services) = &self.record_services {
            services
                .reports(self, dataset["id"].as_str().unwrap_or_default(), &reference)
                .await?
        } else {
            DatasetReports {
                items: self
                    .list("dataset_report")
                    .await?
                    .into_iter()
                    .filter(|report| report["datasetRef"] == reference)
                    .collect(),
                ..Default::default()
            }
        };
        let fingerprint = dataset_model::fingerprint(dataset);
        for report in &mut reports.items {
            report["current"] = json!(
                report["contentFingerprint"] == fingerprint
                    && (report["kind"] != "catalog_enrichment"
                        || report["proposal"]["catalog"] == dataset["catalog"])
            );
        }
        Ok(reports)
    }

    pub(crate) async fn dataset_provenance(&self, dataset: &Value) -> anyhow::Result<Value> {
        if let Some(services) = &self.record_services {
            let Ok(lineage) = services.lineage() else {
                return self
                    .queued_dataset_provenance(services, dataset["id"].as_str().unwrap_or_default())
                    .await;
            };
            return Ok(lineage
                .relations(false)
                .await?
                .remove(&dataset_model::reference(dataset))
                .map(|value| value["provenance"].clone())
                .unwrap_or_else(|| json!({})));
        }
        Ok(self
            .find(&format!("lineage:{}", dataset_model::reference(dataset)))
            .await?
            .map(|value| value["provenance"].clone())
            .unwrap_or_else(|| json!({})))
    }

    pub(crate) async fn dataset_lineage_relations(&self) -> anyhow::Result<Vec<Value>> {
        if let Some(services) = &self.record_services {
            let Ok(lineage) = services.lineage() else {
                return Ok(vec![]);
            };
            return Ok(lineage.relations(false).await?.into_values().collect());
        }
        self.list("dataset_lineage").await
    }

    /// One transactional upgrade. Original metadata and related records are archived
    /// before replacing the schema; raw object storage is never touched.
    pub(crate) async fn migrate_dataset_v2(&self) -> anyhow::Result<()> {
        let query=self.sql("SELECT COUNT(*) FROM pragma_table_info('dataset_versions') WHERE name='logical_dataset_id'", "SELECT COUNT(*) FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='dataset_versions' AND column_name='logical_dataset_id'");
        let legacy: i64 = sqlx::query_scalar(query).fetch_one(&self.pool).await?;
        if legacy == 0 {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query("SELECT * FROM dataset_versions")
            .persistent(false)
            .fetch_all(&mut *tx)
            .await?;
        let mut values = Vec::new();
        let mut refs = HashMap::new();
        let mut planned = HashMap::new();
        for row in rows {
            let mut original: Value = serde_json::from_str(row.try_get("metadata_json")?)?;
            if !original["createdAt"].is_string() {
                original["createdAt"] = json!(row.try_get::<String, _>("created_at")?);
            }
            if !original["updatedAt"].is_string() {
                original["updatedAt"] = json!(row.try_get::<String, _>("updated_at")?);
            }
            let dataset = dataset_model::normalize(original.clone());
            let old_id: String = row.try_get("id")?;
            let external: Option<String> = row.try_get("external_key")?;
            let reference = dataset_model::reference(&dataset);
            self.save_related_tx(&mut tx,&format!("dataset-v1-archive:{old_id}"),"dataset_migration_archive",&json!({"id":format!("dataset-v1-archive:{old_id}"),"record":original,"externalKey":external})).await?;
            refs.insert(old_id.clone(), reference);
            if original["availability"] == "reserved" {
                planned.insert(old_id, original.clone());
            }
            values.push((original, dataset, external));
        }
        sqlx::query("ALTER TABLE dataset_versions RENAME TO dataset_versions_upgrade_source")
            .execute(&mut *tx)
            .await?;
        sqlx::query("CREATE TABLE dataset_versions (id TEXT NOT NULL,name TEXT NOT NULL,version TEXT NOT NULL,lifecycle TEXT NOT NULL,external_key TEXT UNIQUE,source_uri TEXT,metadata_json TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,PRIMARY KEY(id,version))").execute(&mut *tx).await?;
        for (mut original, dataset, external) in values {
            rewrite_references(&mut original, &refs);
            if original["availability"] == "reserved" {
                let id = format!("planned:{}", dataset_model::reference(&dataset));
                self.save_related_tx(&mut tx,&id,"planned_dataset",&json!({"id":id,"dataset":dataset,"provenance":original["provenance"],"state":"planned","migrated":true})).await?;
            } else {
                self.insert_dataset_tx(&mut tx, &dataset, external.as_deref())
                    .await?;
                self.save_dataset_relations_tx(&mut tx, &original, &dataset)
                    .await?;
            }
        }
        let entities=sqlx::query("SELECT id,kind,payload_json FROM entities WHERE kind NOT IN ('dataset_migration_archive','dataset_lineage','dataset_report','planned_dataset')").fetch_all(&mut *tx).await?;
        for row in entities {
            let id: String = row.try_get("id")?;
            let mut value: Value = serde_json::from_str(row.try_get("payload_json")?)?;
            let original = value.clone();
            for output in ["/config/outputDatasetId", "/outputDatasetId"] {
                if let Some(key) = value
                    .pointer(output)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                {
                    if let Some(p) = planned.get(&key) {
                        let target = if output.starts_with("/config/") {
                            &mut value["config"]
                        } else {
                            &mut value
                        };
                        target["plannedOutput"] = json!({"dataset":dataset_model::normalize(p.clone()),"state":"planned","provenance":p["provenance"]});
                        target.as_object_mut().unwrap().remove("outputDatasetId");
                    }
                }
            }
            rewrite_references(&mut value, &refs);
            if value != original {
                self.save_related_tx(
                    &mut tx,
                    &format!("dataset-v1-reference-archive:{id}"),
                    "dataset_migration_archive",
                    &json!({"id":format!("dataset-v1-reference-archive:{id}"),"record":original}),
                )
                .await?;
                let sql = self.sql(
                    "UPDATE entities SET payload_json=? WHERE id=?",
                    "UPDATE entities SET payload_json=$1 WHERE id=$2",
                );
                sqlx::query(&sql)
                    .bind(value.to_string())
                    .bind(&id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        sqlx::query("DROP TABLE dataset_versions_upgrade_source")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

fn rewrite_references(value: &mut Value, refs: &HashMap<String, String>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                // Frozen snapshots keep their original content. Relations outside snapshots
                // are upgraded from a formerly globally unique ID to an explicit version.
                if key == "sourceSnapshot" || key == "definitionSnapshot" {
                    continue;
                }
                if [
                    "sourceDatasetId",
                    "datasetId",
                    "parentDatasetId",
                    "outputDatasetId",
                    "selectedItemId",
                ]
                .contains(&key.as_str())
                {
                    if let Some(replacement) = value.as_str().and_then(|id| refs.get(id)) {
                        *value = json!(replacement);
                    }
                } else {
                    rewrite_references(value, refs);
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                rewrite_references(value, refs);
            }
        }
        _ => {}
    }
}
