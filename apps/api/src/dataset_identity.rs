//! Transactional, lossless catalog upgrade. Never rewrite immutable Run snapshots or events.
use crate::{dataset_model, repository::MetadataRepository};
use serde_json::{Value, json};
use sqlx::Row;

impl MetadataRepository {
    pub(crate) async fn migrate_dataset_identity(&self) -> anyhow::Result<()> {
        if self
            .find_in_center("dataset-schema-v3", "setting", "settings")
            .await?
            .is_some()
        {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query("SELECT * FROM dataset_versions ORDER BY id,version")
            .persistent(false)
            .fetch_all(&mut *tx)
            .await?;
        let mut ids = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        let mut values = Vec::new();
        for row in rows {
            let original: Value = serde_json::from_str(row.try_get("metadata_json")?)?;
            let mut value = dataset_model::normalize(original.clone());
            value["version"] = json!(value["version"].as_str().unwrap_or("v1").trim());
            let id = value["id"].as_str().unwrap_or_default();
            anyhow::ensure!(
                ids.insert(id.to_owned()),
                "dataset_conflict: Multiple versions share ID {id}. Resolve the historical ID mapping before migrating. No records were changed."
            );
            anyhow::ensure!(
                names.insert((value["name"].to_string(), value["version"].to_string())),
                "dataset_conflict: Dataset name and version pairs are duplicated. Rename the duplicates before migrating. No records were changed."
            );
            let external: Option<String> = row.try_get("external_key")?;
            values.push((original, value, external));
        }
        sqlx::query("ALTER TABLE dataset_versions RENAME TO dataset_versions_v2_source")
            .execute(&mut *tx)
            .await?;
        sqlx::query("CREATE TABLE dataset_versions (id TEXT PRIMARY KEY NOT NULL,name TEXT NOT NULL,version TEXT NOT NULL,lifecycle TEXT NOT NULL,external_key TEXT UNIQUE,source_uri TEXT,metadata_json TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(name,version))").execute(&mut *tx).await?;
        for (original, value, external) in values {
            let sql=self.sql("INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES (?,'dataset_migration_archive','data',?,?,?) ON CONFLICT(id) DO NOTHING", "INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ($1,'dataset_migration_archive','data',$2,$3,$4) ON CONFLICT(id) DO NOTHING");
            let now = chrono::Utc::now().to_rfc3339();
            sqlx::query(sql)
                .bind(format!(
                    "dataset-v2-archive:{}",
                    dataset_model::reference(&original)
                ))
                .bind(json!({"record":original,"externalKey":external}).to_string())
                .bind(&now)
                .bind(&now)
                .execute(&mut *tx)
                .await?;
            self.insert_dataset_tx(&mut tx, &value, external.as_deref())
                .await?;
        }
        sqlx::query("DROP TABLE dataset_versions_v2_source")
            .execute(&mut *tx)
            .await?;
        sqlx::query("CREATE INDEX idx_dataset_versions_updated ON dataset_versions(updated_at,id)")
            .execute(&mut *tx)
            .await?;
        sqlx::query("CREATE INDEX idx_dataset_lifecycle_updated ON dataset_versions(lifecycle,updated_at,id)").execute(&mut *tx).await?;
        let indexes=[
            self.sql("CREATE INDEX idx_dataset_storage ON dataset_versions(json_extract(metadata_json,'$.storageBackendId'))", "CREATE INDEX idx_dataset_storage ON dataset_versions((metadata_json::jsonb->>'storageBackendId'))"),
            self.sql("CREATE INDEX idx_dataset_episode_count ON dataset_versions(CAST(json_extract(metadata_json,'$.catalog.statistics.episodeCount') AS BIGINT))", "CREATE INDEX idx_dataset_episode_count ON dataset_versions((CAST(metadata_json::jsonb #>> '{catalog,statistics,episodeCount}' AS BIGINT)))"),
        ];
        for sql in indexes {
            sqlx::query(sql).execute(&mut *tx).await?;
        }
        let now = chrono::Utc::now().to_rfc3339();
        let sql=self.sql("INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ('dataset-schema-v3','setting','settings',?,?,?)", "INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ('dataset-schema-v3','setting','settings',$1,$2,$3)");
        sqlx::query(sql).bind(json!({"id":"dataset-schema-v3","version":3,"identity":"id","businessKey":["name","version"]}).to_string()).bind(&now).bind(&now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn legacy_repository() -> MetadataRepository {
        let repo = MetadataRepository::connect_legacy("sqlite::memory:", false)
            .await
            .unwrap();
        sqlx::query("DELETE FROM entities WHERE id='dataset-schema-v3'")
            .execute(&repo.pool)
            .await
            .unwrap();
        sqlx::query("DROP TABLE dataset_versions")
            .execute(&repo.pool)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE dataset_versions(id TEXT NOT NULL,name TEXT NOT NULL,version TEXT NOT NULL,lifecycle TEXT NOT NULL,external_key TEXT UNIQUE,source_uri TEXT,metadata_json TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,PRIMARY KEY(id,version))").execute(&repo.pool).await.unwrap();
        sqlx::query("CREATE INDEX idx_dataset_versions_updated ON dataset_versions(updated_at)")
            .execute(&repo.pool)
            .await
            .unwrap();
        repo
    }

    #[tokio::test]
    async fn catalog_upgrade_preserves_ids_history_and_is_idempotent() {
        let repo = legacy_repository().await;
        let card = dataset_model::normalize(
            json!({"id":"old-dataset","name":"Legacy","version":"v1","description":"format is not a verified fact","artifacts":{"schema":{"uri":"s3://fixture/schema.json"}}}),
        );
        repo.insert("item", "data", "old-dataset", None, &card)
            .await
            .unwrap();
        let run = json!({"id":"old-run","config":{"sourceDatasetId":"old-dataset@7631","sourceSnapshot":card}});
        repo.insert("run", "data", "old-run", None, &run)
            .await
            .unwrap();
        repo.migrate_dataset_identity().await.unwrap();
        let after = repo
            .find_in_center("old-dataset", "item", "data")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(after, card);
        assert_eq!(after["catalog"], json!({"schemaVersion":1}));
        assert_eq!(repo.find("old-run").await.unwrap().unwrap(), run);
        assert_eq!(
            repo.find("dataset-v2-archive:old-dataset@7631")
                .await
                .unwrap()
                .unwrap()["record"],
            card
        );
        let primary: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_table_info('dataset_versions') WHERE pk > 0",
        )
        .fetch_all(&repo.pool)
        .await
        .unwrap();
        assert_eq!(primary, vec!["id"]);
        let mut conflict = card.clone();
        conflict["id"] = json!("another-id");
        assert!(
            repo.insert("item", "data", "another-id", None, &conflict)
                .await
                .is_err()
        );
        conflict = card.clone();
        conflict["version"] = json!("v2");
        assert!(
            repo.insert("item", "data", "old-dataset", None, &conflict)
                .await
                .is_err()
        );
        repo.migrate_dataset_identity().await.unwrap();
        assert_eq!(repo.list_center("item", "data").await.unwrap(), vec![card]);
    }

    #[tokio::test]
    async fn catalog_upgrade_conflicts_abort_without_loss_or_guessed_mapping() {
        for repeated_id in [false, true] {
            let repo = legacy_repository().await;
            for n in 1..=2 {
                let id = if repeated_id {
                    "shared".to_string()
                } else {
                    format!("id-{n}")
                };
                let card = dataset_model::normalize(
                    json!({"id":id,"name":"Same name","version":if repeated_id {format!("v{n}")}else{"v1".into()}}),
                );
                repo.insert("item", "data", &id, None, &card).await.unwrap();
            }
            let before = repo.list_center("item", "data").await.unwrap();
            assert!(
                repo.migrate_dataset_identity()
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("dataset_conflict")
            );
            assert_eq!(repo.list_center("item", "data").await.unwrap(), before);
            assert!(repo.find("dataset-schema-v3").await.unwrap().is_none());
            let primary: Vec<String> = sqlx::query_scalar(
                "SELECT name FROM pragma_table_info('dataset_versions') WHERE pk > 0 ORDER BY pk",
            )
            .fetch_all(&repo.pool)
            .await
            .unwrap();
            assert_eq!(primary, vec!["id", "version"]);
        }
    }
}
