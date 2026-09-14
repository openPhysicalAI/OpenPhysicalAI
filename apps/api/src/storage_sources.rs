//! Legacy upgrade helpers only. Live discovery routes and data_sources are retired.
use crate::*;
use sqlx::Row;
pub(crate) const CONNECTION: &[&str] =
    &["provider", "endpoint", "bucket", "region", "credentialRef"];
impl repository::MetadataRepository {
    pub(crate) async fn hydrate_source(&self, mut source: Value) -> anyhow::Result<Value> {
        if let Some(id) = source["storageBackendId"].as_str() {
            let raw: Option<String> = sqlx::query_scalar(&self.record_sql(
                "storage_backend",
                "settings",
                "SELECT payload_json FROM entities WHERE id=? AND kind='storage_backend'",
                "SELECT payload_json FROM entities WHERE id=$1 AND kind='storage_backend'",
            )?)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
            if let Some(raw) = raw {
                let b: Value = serde_json::from_str(&raw)?;
                for k in CONNECTION {
                    source[*k] = b[*k].clone();
                }
            } else {
                anyhow::bail!("Storage source backend missing");
            }
        }
        Ok(source)
    }
    pub(crate) async fn bind_source(
        &self,
        mut source: Value,
        external: Option<&str>,
        existing: bool,
    ) -> anyhow::Result<Value> {
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query(&self.record_sql(
            "storage_backend",
            "settings",
            "SELECT id,payload_json FROM entities WHERE kind='storage_backend'",
            "SELECT id,payload_json FROM entities WHERE kind='storage_backend'",
        )?)
        .fetch_all(&mut *tx)
        .await?;
        let requested = source["storageBackendId"].as_str();
        let mut matched = None;
        for r in rows {
            let b: Value = serde_json::from_str(r.try_get("payload_json")?)?;
            if requested.map(|id| b["id"] == id).unwrap_or_else(|| {
                CONNECTION.iter().all(|k| {
                    let left = b[*k].as_str().unwrap_or("");
                    let right = source[*k].as_str().unwrap_or("");
                    if *k == "endpoint" {
                        left.trim_end_matches('/') == right.trim_end_matches('/')
                    } else {
                        left == right
                    }
                })
            }) {
                matched = Some(b);
                break;
            }
        }
        anyhow::ensure!(
            requested.is_none() || matched.is_some(),
            "Storage backend does not exist"
        );
        let backend = if let Some(b) = matched {
            b
        } else {
            let id = format!(
                "source-backend-{}",
                source["id"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Source ID required"))?
            );
            let mut b = json!({"id":id,"name":source["name"],"prefix":"","isDefault":false,"status":"unchecked","createdAt":source["createdAt"],"updatedAt":source["createdAt"],"schemaVersion":1,"revision":1});
            for k in CONNECTION {
                b[*k] = source[*k].clone();
            }
            if self.structured {
                self.write_record_tx(
                    &mut tx,
                    "storage_backend",
                    "settings",
                    &id,
                    None,
                    &b,
                    "insert",
                    None,
                    None,
                )
                .await?;
            } else {
                sqlx::query(&self.record_sql("storage_backend","settings","INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES (?,'storage_backend','settings',?,?,?)","INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ($1,'storage_backend','settings',$2,$3,$4)" )?).bind(&id).bind(b.to_string()).bind(b["createdAt"].as_str()).bind(b["updatedAt"].as_str()).execute(&mut *tx).await?;
            }

            b
        };
        source["storageBackendId"] = backend["id"].clone();
        source["schemaVersion"] = json!(1);
        for k in CONNECTION {
            source.as_object_mut().unwrap().remove(*k);
        }
        let now = Utc::now().to_rfc3339();
        if self.structured {
            self.write_record_tx(
                &mut tx,
                "storage_source",
                "data",
                source["id"].as_str().unwrap(),
                external,
                &source,
                if existing { "update" } else { "insert" },
                None,
                None,
            )
            .await?;
            tx.commit().await?;
            return self.hydrate_source(source).await;
        }
        if existing {
            let old: String = sqlx::query_scalar(&self.record_sql(
                "storage_source",
                "data",
                "SELECT payload_json FROM entities WHERE id=?",
                "SELECT payload_json FROM entities WHERE id=$1",
            )?)
            .bind(source["id"].as_str())
            .fetch_one(&mut *tx)
            .await?;
            sqlx::query(&self.record_sql("entity_migration_archive","data","INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES (?,'entity_migration_archive','data',?,?,?) ON CONFLICT(id) DO NOTHING","INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ($1,'entity_migration_archive','data',$2,$3,$4) ON CONFLICT(id) DO NOTHING" )?).bind(format!("source-v1-archive:{}",source["id"].as_str().unwrap())).bind(old).bind(&now).bind(&now).execute(&mut *tx).await?;
        }
        if existing {
            sqlx::query(&self.record_sql(
                "storage_source",
                "data",
                "UPDATE entities SET payload_json=? WHERE id=? AND kind='storage_source'",
                "UPDATE entities SET payload_json=$1 WHERE id=$2 AND kind='storage_source'",
            )?)
            .bind(source.to_string())
            .bind(source["id"].as_str())
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query(&self.record_sql("storage_source","data","INSERT INTO entities(id,kind,center_id,external_key,payload_json,created_at,updated_at) VALUES (?,'storage_source','data',?,?,?,?)","INSERT INTO entities(id,kind,center_id,external_key,payload_json,created_at,updated_at) VALUES ($1,'storage_source','data',$2,$3,$4,$5)" )?).bind(source["id"].as_str()).bind(external).bind(source.to_string()).bind(&now).bind(&now).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        self.hydrate_source(source).await
    }
    pub(crate) async fn migrate_sources(&self) -> anyhow::Result<()> {
        let rows = sqlx::query(&self.record_sql(
            "storage_source",
            "data",
            "SELECT payload_json FROM entities WHERE kind='storage_source'",
            "SELECT payload_json FROM entities WHERE kind='storage_source'",
        )?)
        .fetch_all(&self.pool)
        .await?;
        for r in rows {
            let v: Value = serde_json::from_str(r.try_get("payload_json")?)?;
            if !v["storageBackendId"].is_string() {
                self.bind_source(v, None, true).await?;
            }
        }
        Ok(())
    }
}
