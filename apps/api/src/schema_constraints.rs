//! Small relational invariants; historical references intentionally do not cascade-delete.
use crate::repository::MetadataRepository;
impl MetadataRepository {
    pub(crate) async fn migrate_constraints(&self) -> anyhow::Result<()> {
        let rules = [
            (
                "asset_versions",
                "asset_shape",
                "revision > 0 AND asset_type IN ('robot','object','sensor','environment','scene','material','other') AND lifecycle IN ('draft','published','archived') AND json_valid(metadata_json) AND json_type(metadata_json)='object'",
                "revision > 0 AND asset_type IN ('robot','object','sensor','environment','scene','material','other') AND lifecycle IN ('draft','published','archived') AND jsonb_typeof(metadata_json::jsonb)='object'",
            ),
            (
                "dataset_versions",
                "dataset_shape",
                "lifecycle IN ('draft','registered','published','archived') AND json_valid(metadata_json) AND json_type(metadata_json)='object' AND json_type(tags_json)='array'",
                "lifecycle IN ('draft','registered','published','archived') AND jsonb_typeof(metadata_json)='object' AND jsonb_typeof(tags_json)='array'",
            ),
        ];
        let mut tx = self.pool.begin().await?;
        for (table, name, sqlite, pg) in rules {
            let predicate = self.sql(sqlite, pg);
            let invalid: i64 = sqlx::query_scalar(&format!(
                "SELECT COUNT(*) FROM {table} WHERE NOT ({predicate})"
            ))
            .fetch_one(&mut *tx)
            .await?;
            anyhow::ensure!(
                invalid == 0,
                "{table} has invalid rows; migration requires explicit repair"
            );
            if self.sql("sqlite", "pg") == "sqlite" {
                for action in ["INSERT", "UPDATE"] {
                    let condition = sqlite
                        .replace("revision", "NEW.revision")
                        .replace("asset_type", "NEW.asset_type")
                        .replace("lifecycle", "NEW.lifecycle")
                        .replace("metadata_json", "NEW.metadata_json")
                        .replace("tags_json", "NEW.tags_json");
                    sqlx::query(&format!("CREATE TRIGGER IF NOT EXISTS {name}_{action} BEFORE {action} ON {table} WHEN NOT ({condition}) BEGIN SELECT RAISE(ABORT,'invalid version shape'); END")).execute(&mut *tx).await?;
                }
            } else {
                let exists:i64=sqlx::query_scalar("SELECT COUNT(*) FROM pg_constraint WHERE conname=$1 AND conrelid=to_regclass($2)").bind(name).bind(table).fetch_one(&mut *tx).await?;
                if exists == 0 {
                    sqlx::query(&format!(
                        "ALTER TABLE {table} ADD CONSTRAINT {name} CHECK ({pg})"
                    ))
                    .execute(&mut *tx)
                    .await?;
                }
            }
        }
        tx.commit().await?;
        Ok(())
    }
}
