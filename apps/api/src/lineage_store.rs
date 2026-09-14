//! Local dataset relations, run evidence and deletion tombstones.
use crate::{lineage, repository::MetadataRepository};
use serde_json::{Value, json};
use sqlx::Row;

impl MetadataRepository {
    pub(crate) async fn lineage_children(
        &self,
        id: &str,
        limit: i64,
    ) -> anyhow::Result<Vec<Value>> {
        if let Some(services) = &self.record_services {
            let relations = services.lineage()?.relations(false).await?;
            let mut children = Vec::new();
            for relation in relations
                .values()
                .filter(|record| record["provenance"]["parentDatasetId"] == id)
                .take(limit as usize)
            {
                let key = relation["datasetRef"].as_str().unwrap_or_default();
                let child = if let Some(dataset) = self.find_in_center(key, "item", "data").await? {
                    Some(dataset)
                } else {
                    self.deleted_dataset(key).await?
                };
                if let Some(mut child) = child {
                    child["provenance"] = relation["provenance"].clone();
                    children.push(child);
                }
            }
            return Ok(children);
        }
        let sqlite = "SELECT payload_json FROM entities WHERE kind='dataset_lineage' AND json_extract(payload_json,'$.provenance.parentDatasetId')=? ORDER BY id LIMIT ?";
        let postgres = "SELECT payload_json FROM entities WHERE kind='dataset_lineage' AND payload_json::jsonb #>> '{provenance,parentDatasetId}'=$1 ORDER BY id LIMIT $2";
        let query = if self.structured {
            self.sql("SELECT v.payload_json FROM dataset_records r JOIN v2_dataset_records_records v ON v.id=r.id WHERE r.kind='dataset_lineage' AND r.parent_dataset_id=? ORDER BY r.id LIMIT ?","SELECT v.payload_json FROM dataset_records r JOIN v2_dataset_records_records v ON v.id=r.id WHERE r.kind='dataset_lineage' AND r.parent_dataset_id=$1 ORDER BY r.id LIMIT $2").to_owned()
        } else {
            self.record_sql("dataset_lineage", "data", sqlite, postgres)?
        };
        let rows = sqlx::query(&query)
            .bind(id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        let mut children = Vec::new();
        for row in rows {
            let relation: Value = serde_json::from_str(row.try_get("payload_json")?)?;
            let key = relation["datasetRef"].as_str().unwrap_or_default();
            let mut child = if let Some(dataset) = self.find_in_center(key, "item", "data").await? {
                dataset
            } else if let Some(tombstone) = self
                .find_in_center(&format!("tombstone:{key}"), "dataset_tombstone", "lineage")
                .await?
            {
                tombstone
            } else {
                continue;
            };
            child["provenance"] = relation["provenance"].clone();
            children.push(child);
        }
        Ok(children)
    }

    pub(crate) async fn lineage_runs(
        &self,
        id: &str,
        limit: i64,
        offset: i64,
    ) -> anyhow::Result<Vec<Value>> {
        let sqlite = "SELECT payload_json FROM entities WHERE kind='run' AND (json_extract(payload_json,'$.config.datasetId') = ? OR json_extract(payload_json,'$.config.sourceDatasetId') = ? OR json_extract(payload_json,'$.config.outputDatasetId') = ?) ORDER BY created_at DESC,id LIMIT ? OFFSET ?";
        let postgres = "SELECT payload_json FROM entities WHERE kind='run' AND (payload_json::jsonb #>> '{config,datasetId}' = $1 OR payload_json::jsonb #>> '{config,sourceDatasetId}' = $2 OR payload_json::jsonb #>> '{config,outputDatasetId}' = $3) ORDER BY created_at DESC,id LIMIT $4 OFFSET $5";
        let query = if self.structured {
            self.sql("SELECT v.payload_json FROM task_runs r JOIN v2_task_runs_records v ON v.id=r.id WHERE r.kind='run' AND (r.dataset_id=? OR r.source_dataset_id=? OR r.output_dataset_id=?) ORDER BY r.created_at DESC,r.id LIMIT ? OFFSET ?","SELECT v.payload_json FROM task_runs r JOIN v2_task_runs_records v ON v.id=r.id WHERE r.kind='run' AND (r.dataset_id=$1 OR r.source_dataset_id=$2 OR r.output_dataset_id=$3) ORDER BY r.created_at DESC,r.id LIMIT $4 OFFSET $5").to_owned()
        } else {
            self.record_sql("run", "data", sqlite, postgres)?
        };
        sqlx::query(&query)
            .bind(id)
            .bind(id)
            .bind(id)
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|r| Ok(serde_json::from_str(r.try_get("payload_json")?)?))
            .collect()
    }

    pub(crate) async fn deleted_dataset(&self, id: &str) -> anyhow::Result<Option<Value>> {
        if self.record_services.is_none() {
            return self
                .find_in_center(&format!("tombstone:{id}"), "dataset_tombstone", "lineage")
                .await;
        }
        let columns = "SELECT COALESCE(legacy_deleted_ref,id) AS ref,name,version,deleted_at FROM dataset_versions";
        let (key, version) = crate::dataset_model::split_reference(id)?;
        let exact = self.sql(
            "((legacy_deleted_ref IS NULL AND id=?1) OR legacy_deleted_ref=?1)",
            "((legacy_deleted_ref IS NULL AND id=$1) OR legacy_deleted_ref=$1)",
        );
        let alias = self.sql(
            "substr(ref,1,instr(ref || '@','@')-1)=?1 AND (?2 IS NULL OR version=?2)",
            "split_part(ref,'@',1)=$1 AND ($2::text IS NULL OR version=$2)",
        );
        let by_ref = format!("{columns} WHERE deleted_at IS NOT NULL AND {exact}");
        let row = if let Some(row) = sqlx::query(&by_ref)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
        {
            Some(row)
        } else {
            let by_alias = format!(
                "SELECT * FROM ({columns} WHERE deleted_at IS NOT NULL) AS deleted WHERE {alias} LIMIT 2"
            );
            let mut rows = sqlx::query(&by_alias)
                .bind(key)
                .bind(version.as_deref())
                .fetch_all(&self.pool)
                .await?;
            anyhow::ensure!(
                rows.len() <= 1,
                "Datat_reference: This data set has several historical versions, specify id + version"
            );
            rows.pop()
        };
        Ok(row
            .map(|r| -> anyhow::Result<Value> {
                let reference: String = r.try_get("ref")?;
                let (dataset_id, _) = crate::dataset_model::split_reference(&reference)?;
                Ok(json!({"id":reference,
                "datasetId":dataset_id,
                "name":r.try_get::<String,_>("name")?,"version":r.try_get::<String,_>("version")?,
                "kind":"dataset","deleted":true,"deletedAt":r.try_get::<String,_>("deleted_at")?,
                "contentIdentity":"not_verified","provenance":{}}))
            })
            .transpose()?)
    }

    pub(crate) async fn delete_dataset_with_tombstone(&self, id: &str) -> anyhow::Result<bool> {
        let Some(value) = self.find_in_center(id, "item", "data").await? else {
            return Ok(false);
        };
        let key = crate::dataset_model::reference(&value);
        if self.record_services.is_some() {
            let sql = self.sql("UPDATE dataset_versions SET deleted_at=?,legacy_deleted_ref=?,external_key=NULL WHERE id=? AND version=? AND deleted_at IS NULL",
                "UPDATE dataset_versions SET deleted_at=$1,legacy_deleted_ref=$2,external_key=NULL WHERE id=$3 AND version=$4 AND deleted_at IS NULL");
            let changed = sqlx::query(sql)
                .bind(chrono::Utc::now().to_rfc3339())
                .bind(
                    Some(key.as_str()).filter(|reference| Some(*reference) != value["id"].as_str()),
                )
                .bind(value["id"].as_str())
                .bind(value["version"].as_str())
                .execute(&self.pool)
                .await?;
            return Ok(changed.rows_affected() == 1);
        }
        let mut enriched = value.clone();
        enriched["provenance"] = self.dataset_provenance(&value).await?;
        let mut snapshot = lineage::dataset_node(&enriched);
        let mut tx = self.pool.begin().await?;
        snapshot["deleted"] = json!(true);
        snapshot["deletedAt"] = json!(chrono::Utc::now().to_rfc3339());
        if self.structured {
            self.write_record_tx(
                &mut tx,
                "dataset_tombstone",
                "lineage",
                &format!("tombstone:{key}"),
                None,
                &snapshot,
                "ignore",
                None,
                None,
            )
            .await?;
        } else {
            let sql = self.record_sql("dataset_tombstone", "lineage", "INSERT INTO entities (id,kind,center_id,payload_json,created_at,updated_at) VALUES (?,'dataset_tombstone','lineage',?,?,?) ON CONFLICT(id) DO NOTHING", "INSERT INTO entities (id,kind,center_id,payload_json,created_at,updated_at) VALUES ($1,'dataset_tombstone','lineage',$2,$3,$4) ON CONFLICT(id) DO NOTHING")?;
            sqlx::query(&sql)
                .bind(format!("tombstone:{key}"))
                .bind(snapshot.to_string())
                .bind(snapshot["deletedAt"].as_str())
                .bind(snapshot["deletedAt"].as_str())
                .execute(&mut *tx)
                .await?;
        }
        let sql = self.sql(
            "DELETE FROM dataset_versions WHERE id=? AND version=?",
            "DELETE FROM dataset_versions WHERE id=$1 AND version=$2",
        );
        let changed = sqlx::query(&sql)
            .bind(value["id"].as_str())
            .bind(value["version"].as_str())
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok(changed == 1)
    }
}
