//! Retire discovery scopes; explicit public datasets use Dataset Card storage.
use crate::locales::zh_cn;
use crate::*;
use sqlx::Row;

pub(crate) fn public_dataset(dataset: &Value, id: &str, dataset_id: &str, now: &str) -> Value {
    let mut item = domain::normalize_dataset_metadata(json!({
        "id":id,"name":dataset["name"],"version":dataset["version"].as_str().unwrap_or("external-v1"),"status":zh_cn::STATUS_MANAGED,
        "detail":format!("{} Episodes · {} · {} GB", dataset["episodes"], dataset["format"].as_str().unwrap_or("Public data"), dataset["sizeGb"]),
        "scope":format!("{} · {}", dataset["robot"].as_str().unwrap_or_default(), dataset["scene"].as_str().unwrap_or_default()),
        "location":dataset["uri"],"sourceUri":dataset["uri"],"managedMode":"external_reference","sourceType":"open_dataset","sourceId":dataset["sourceId"],"sourceName":dataset["sourceName"],
        "datasetClass":dataset["datasetClass"].as_str().unwrap_or("robot_episode"),"nativeFormat":dataset["format"],"sampleUnit":dataset["sampleUnit"].as_str().unwrap_or("episode"),
        "channels":dataset.get("channels").cloned().unwrap_or_else(||json!(["RGB","RobotState","Action","Language"])),
        "howToRead":dataset["howToRead"].as_str().unwrap_or("Use platform general RLDS reader to load Episode; perform pre-validation/action schema, time and language fields."),
        "sourceSite":dataset["sourceSite"],"docsUrl":dataset["docsUrl"],"paperUrl":dataset["paperUrl"],
        "sampleUri":dataset["sampleUri"],"rawUri":dataset["rawUri"],
        "openDatasetId":dataset_id,"registeredName":dataset["registeredName"],"authRequired":false,
        "license":dataset["license"],"licenseUrl":dataset["licenseUrl"],"citationKey":dataset["citationKey"],
        "profile":dataset.get("profile").cloned().unwrap_or(Value::Null),
        "provenance":{"operation":"open_dataset_import","sourceDataset":dataset["registeredName"],"sourceName":dataset["sourceName"],"sourceUri":dataset["uri"],"metadataPage":dataset["metadataPage"],"importedAt":now},
        "updatedAt":now
    }));
    item["createdAt"] = json!(now);
    item["updatedAt"] = json!(now);
    item
}

impl repository::MetadataRepository {
    pub(crate) async fn retire_data_sources(&self) -> anyhow::Result<()> {
        let exists: i64 = sqlx::query_scalar(self.sql(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='data_sources'",
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema=current_schema() AND table_name='data_sources'",
        )).fetch_one(&self.pool).await?;
        if exists == 0 {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let columns = [
            "id",
            "kind",
            "center_id",
            "external_key",
            "created_at",
            "updated_at",
            "revision",
            "details_json",
            "name",
            "status",
            "storage_backend_id",
            "prefix",
            "source_uri",
            "version",
            "checked_at",
        ];
        let pairs = columns
            .iter()
            .map(|c| format!("'{c}',{c}"))
            .collect::<Vec<_>>()
            .join(",");
        let query = if self.sql("sqlite", "pg") == "pg" {
            "SELECT row_to_json(d)::text AS original FROM data_sources d ORDER BY id".to_owned()
        } else {
            format!("SELECT json_object({pairs}) AS original FROM data_sources ORDER BY id")
        };
        let originals: Vec<String> = sqlx::query_scalar(&query).fetch_all(&mut *tx).await?;
        let before = originals
            .iter()
            .map(|raw| serde_json::from_str::<Value>(raw))
            .collect::<Result<Vec<_>, _>>()?;
        // Preserve complete SQL rows, including unverified historical candidates, before dropping anything.
        let raw = serde_json::to_vec(&before)?;
        use sha2::{Digest, Sha256};
        let digest = format!("{:x}", Sha256::digest(&raw));
        let dir = std::env::var_os("OPENPHYSICALAI_SCHEMA_ARCHIVE_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "var/backups/schema-v3".into());
        let path = dir.join(format!("data-sources-{digest}.json"));
        crate::local_files::publish(&path, &raw)?;
        anyhow::ensure!(
            std::fs::read(&path)? == raw,
            "Data source archive verification failed"
        );
        let restored: Vec<Value> = serde_json::from_slice(&std::fs::read(&path)?)?;
        anyhow::ensure!(restored == before, "Data source archive restoration failed");
        let rows = sqlx::query("SELECT id,kind,payload_json,created_at,updated_at FROM v2_data_sources_records ORDER BY id").fetch_all(&mut *tx).await?;
        for row in rows {
            let kind: String = row.try_get("kind")?;
            if kind == "storage_source" {
                continue;
            }
            anyhow::ensure!(
                kind == "open_dataset_catalog",
                "Unknown source kind: {kind}"
            );
            let id: String = row.try_get("id")?;
            let entry: Value = serde_json::from_str(row.try_get("payload_json")?)?;
            let uri = entry["uri"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("Catalog {id} has no explicit URI"))?;
            let parsed = Url::parse(uri)?;
            anyhow::ensure!(
                matches!(parsed.scheme(), "s3" | "gs" | "http" | "https"),
                "Unsupported catalog URI: {id}"
            );
            anyhow::ensure!(
                entry["name"].as_str().is_some_and(|s| !s.trim().is_empty()),
                "Catalog name missing: {id}"
            );
            let external = format!("open-dataset:{id}");
            let existing: Option<String> = sqlx::query_scalar(self.sql(
                "SELECT source_uri FROM dataset_versions WHERE external_key=?",
                "SELECT source_uri FROM dataset_versions WHERE external_key=$1",
            ))
            .bind(&external)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(existing) = existing {
                // A previously imported version may have user edits: never overwrite its Card.
                anyhow::ensure!(
                    existing == uri,
                    "Catalog {id} conflicts with an existing import"
                );
                continue;
            }
            let created: String = row.try_get("created_at")?;
            let updated: String = row.try_get("updated_at")?;
            let mut original = public_dataset(&entry, &id, &id, &created);
            original["updatedAt"] = json!(updated);
            original["provenance"]["operation"] = json!("public_catalog_registration_migration");
            original["provenance"]["verified"] = json!(false);
            let dataset = dataset_model::normalize(original.clone());
            dataset_model::validate(&dataset).map_err(|e| anyhow::anyhow!(e.message))?;
            self.insert_dataset_tx(&mut tx, &dataset, Some(&external))
                .await?;
            self.save_dataset_relations_tx(&mut tx, &original, &dataset)
                .await?;
        }
        self.replace_entity_view(&mut tx, &["data_sources"]).await?;
        sqlx::query("DROP VIEW v2_data_sources_records")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DROP TABLE data_sources")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}
