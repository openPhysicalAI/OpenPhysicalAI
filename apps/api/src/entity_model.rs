//! One stored representation per editable definition; legacy profiles are read projections.
use serde_json::{Value, json};
use sqlx::Row;

const COMMON: &[&str] = &[
    "id",
    "name",
    "version",
    "status",
    "definitionLifecycle",
    "detail",
    "scope",
    "createdAt",
    "updatedAt",
    "schemaVersion",
    "revision",
    "demo",
    "contentLocked",
    "runId",
    "outputUri",
    "storageBackendId",
    "plannedOutput",
    "reportUri",
    "validation",
    "datasetVersion",
    "datasetRef",
];
pub fn fields(center: &str) -> &'static [&'static str] {
    match center {
        "simulation" => &[
            "scenarioId",
            "simulatorId",
            "runtimeId",
            "resourceId",
            "episodes",
            "parallelEnvs",
            "generateDataset",
            "outputDatasetName",
            "outputModalities",
        ],
        "training" => &[
            "datasetId",
            "scenarioId",
            "resourceId",
            "trainingMode",
            "algorithm",
            "framework",
            "codeRef",
            "containerImage",
            "baseModelRef",
            "hyperparameters",
            "maxSteps",
            "checkpointInterval",
            "seed",
            "outputPolicyName",
            "outputPolicyId",
            "checkpointUri",
        ],
        "evaluation" => &[
            "policyRef",
            "datasetId",
            "scenarioId",
            "resourceId",
            "metrics",
            "thresholdSpec",
            "seeds",
        ],
        _ => &[],
    }
}
pub fn managed(kind: &str, center: &str) -> bool {
    kind == "storage_backend"
        || (kind == "item"
            && ["resource", "simulation", "training", "evaluation"].contains(&center))
}
pub fn stored(kind: &str, center: &str, value: &Value) -> Value {
    let mut v = value.clone();
    if kind == "storage_source" && v["storageBackendId"].is_string() {
        for k in crate::storage_sources::CONNECTION {
            v.as_object_mut().unwrap().remove(*k);
        }
    }
    if kind == "item" && center == "resource" {
        let checked = v["lastCheckedAt"].as_str().map(str::to_owned);
        canonicalize_resource(&mut v, checked.as_deref());
    }
    if managed(kind, center) {
        if let Some(o) = v.as_object_mut() {
            o.remove("profile");
            o.remove("metadataModel");
            if !fields(center).is_empty() {
                o.retain(|k, _| {
                    COMMON.contains(&k.as_str()) || fields(center).contains(&k.as_str())
                });
            }
        }
        v["schemaVersion"] = json!(1);
        if v["revision"].as_i64().is_none() {
            v["revision"] = json!(1);
        }
    }
    v
}
pub(crate) fn canonicalize_resource(resource: &mut Value, checked_at: Option<&str>) {
    let Some(fields) = resource.as_object_mut() else {
        return;
    };
    if let Some(capacity) = fields.remove("capacity") {
        if !fields.get("detectedCapacity").is_some_and(Value::is_object)
            && !fields.get("capacityOverride").is_some_and(Value::is_object)
            && capacity.is_object()
            && capacity["source"] != "pending_probe"
        {
            fields.insert("detectedCapacity".into(), capacity);
        }
    }
    if let Some(discovery) = fields.get_mut("discovery").and_then(Value::as_object_mut) {
        if let Some(checked_at) = checked_at {
            if discovery.get("lastProbedAt").and_then(Value::as_str) == Some(checked_at) {
                discovery.remove("lastProbedAt");
            }
        }
    }
}
pub fn projected(kind: &str, center: &str, mut v: Value) -> Value {
    if kind == "storage_backend" {
        crate::sync_storage_resource_profile(&mut v);
    } else if kind == "item" && center == "resource" {
        crate::sync_resource_profile(&mut v);
    } else if kind == "item" && !fields(center).is_empty() {
        crate::sync_center_item_profile(&mut v, center);
    }
    v
}
pub fn row(r: sqlx::any::AnyRow) -> anyhow::Result<Value> {
    Ok(projected(
        r.try_get("kind")?,
        r.try_get("center_id")?,
        serde_json::from_str(r.try_get("payload_json")?)?,
    ))
}

impl crate::repository::MetadataRepository {
    pub(crate) async fn migrate_entity_model(&self) -> anyhow::Result<()> {
        let mut tx = self.pool.begin().await?;
        let done: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM entities WHERE id='schema-entity-model-v1'")
                .fetch_one(&mut *tx)
                .await?;
        if done == 0 {
            let rows=sqlx::query("SELECT * FROM entities WHERE kind='storage_backend' OR (kind='item' AND center_id IN ('resource','simulation','training','evaluation'))").fetch_all(&mut *tx).await?;
            for r in rows {
                let id: String = r.try_get("id")?;
                let kind: String = r.try_get("kind")?;
                let center: String = r.try_get("center_id")?;
                let original: Value = serde_json::from_str(r.try_get("payload_json")?)?;
                let clean = stored(&kind, &center, &original);
                // Preserve exact before-images, including prototype-only fields.
                sqlx::query(self.sql("INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES (?,'entity_migration_archive',?,?,?,?)","INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ($1,'entity_migration_archive',$2,$3,$4,$5)"))
                    .bind(format!("entity-v1-archive:{id}")).bind(&center).bind(original.to_string()).bind(r.try_get::<String,_>("created_at")?).bind(r.try_get::<String,_>("updated_at")?).execute(&mut *tx).await?;
                sqlx::query(self.sql(
                    "UPDATE entities SET payload_json=? WHERE id=?",
                    "UPDATE entities SET payload_json=$1 WHERE id=$2",
                ))
                .bind(clean.to_string())
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
            // Tombstoned legacy rows are archives, never active catalog objects.
            sqlx::query("UPDATE entities SET kind='legacy_dataset_archive', external_key=NULL WHERE kind='item' AND center_id='data' AND EXISTS (SELECT 1 FROM entities t WHERE t.kind='dataset_tombstone' AND t.id='tombstone:' || entities.id)").execute(&mut *tx).await?;
            let now = chrono::Utc::now().to_rfc3339();
            sqlx::query(self.sql("INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ('schema-entity-model-v1','setting','settings','{}',?,?)","INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ('schema-entity-model-v1','setting','settings','{}',$1,$2)" )).bind(&now).bind(&now).execute(&mut *tx).await?;
        }
        sqlx::query(self.sql("CREATE INDEX IF NOT EXISTS idx_run_poll ON entities(kind,json_extract(payload_json,'$.status'),json_extract(payload_json,'$.execution.nextPollAt'))","CREATE INDEX IF NOT EXISTS idx_run_poll ON entities(kind,(payload_json::jsonb->>'status'),((payload_json::jsonb #>> '{execution,nextPollAt}')::bigint))")).execute(&mut *tx).await?;
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_assets_updated ON asset_versions(updated_at,id)",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query(self.sql(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_single_default_storage ON entities(kind) WHERE kind='storage_backend' AND json_extract(payload_json,'$.isDefault')=1",
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_single_default_storage ON entities(kind) WHERE kind='storage_backend' AND payload_json::jsonb->>'isDefault'='true'"
        )).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub(crate) async fn pollable_runs(&self, workflow: bool) -> anyhow::Result<Vec<Value>> {
        let (kind, status) = if workflow {
            ("workflow_run", "('running','cancelling')")
        } else {
            (
                "run",
                "('submitting','submitted','running','cancelling','unknown')",
            )
        };
        if self.structured {
            let query = format!(
                "SELECT v.payload_json FROM task_runs r JOIN v2_task_runs_records v ON v.id=r.id WHERE r.kind={} AND r.status IN {status} AND (r.next_poll_at IS NULL OR r.next_poll_at<={})",
                self.sql("?", "$1"),
                self.sql("?", "$2")
            );
            return sqlx::query(&query)
                .bind(kind)
                .bind(chrono::Utc::now().timestamp())
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .map(|r| Ok(serde_json::from_str(r.try_get("payload_json")?)?))
                .collect();
        }
        let sqlite = format!(
            "SELECT payload_json FROM entities WHERE kind=? AND json_extract(payload_json,'$.status') IN {status} AND COALESCE(json_extract(payload_json,'$.execution.nextPollAt'),0)<=?"
        );
        let pg = format!(
            "SELECT payload_json FROM entities WHERE kind=$1 AND payload_json::jsonb->>'status' IN {status} AND COALESCE((payload_json::jsonb #>> '{{execution,nextPollAt}}')::bigint,0)<=$2"
        );
        sqlx::query(&self.record_sql(
            kind,
            if workflow { "workflows" } else { "data" },
            &sqlite,
            &pg,
        )?)
        .bind(kind)
        .bind(chrono::Utc::now().timestamp())
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|r| Ok(serde_json::from_str(r.try_get("payload_json")?)?))
        .collect()
    }
    /// Activation and insertion commit together; a failure cannot clear the old default.
    pub(crate) async fn activate_storage(
        &self,
        backend: &Value,
        external_key: Option<&str>,
    ) -> anyhow::Result<()> {
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query(&self.record_sql("storage_backend", "settings",
            "SELECT id,payload_json FROM entities WHERE kind='storage_backend' ORDER BY CASE WHEN json_extract(payload_json,'$.isDefault')=1 THEN 0 ELSE 1 END",
            "SELECT id,payload_json FROM entities WHERE kind='storage_backend' ORDER BY CASE WHEN payload_json::jsonb->>'isDefault'='true' THEN 0 ELSE 1 END")?)
            .fetch_all(&mut *tx)
            .await?;
        let id = backend["id"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Missing backend ID"))?;
        let mut exists = false;
        for r in rows {
            let rid: String = r.try_get("id")?;
            exists |= rid == id;
            let mut v: Value = serde_json::from_str(r.try_get("payload_json")?)?;
            if v["isDefault"] == true || rid == id {
                v["isDefault"] = json!(rid == id);
                v["revision"] = json!(v["revision"].as_i64().unwrap_or(1) + 1);
                v["updatedAt"] = json!(chrono::Utc::now().to_rfc3339());
                if self.structured {
                    self.write_record_tx(
                        &mut tx,
                        "storage_backend",
                        "settings",
                        &rid,
                        None,
                        &v,
                        "update",
                        None,
                        None,
                    )
                    .await?;
                } else {
                    sqlx::query(&self.record_sql(
                        "storage_backend",
                        "settings",
                        "UPDATE entities SET payload_json=?,updated_at=? WHERE id=?",
                        "UPDATE entities SET payload_json=$1,updated_at=$2 WHERE id=$3",
                    )?)
                    .bind(stored("storage_backend", "settings", &v).to_string())
                    .bind(v["updatedAt"].as_str())
                    .bind(&rid)
                    .execute(&mut *tx)
                    .await?;
                }
            }
        }
        if !exists {
            anyhow::ensure!(external_key.is_some(), "Storage backend does not exist");
            let mut v = stored("storage_backend", "settings", backend);
            v["isDefault"] = json!(true);
            if self.structured {
                self.write_record_tx(
                    &mut tx,
                    "storage_backend",
                    "settings",
                    id,
                    external_key,
                    &v,
                    "insert",
                    None,
                    None,
                )
                .await?;
            } else {
                sqlx::query(&self.record_sql("storage_backend", "settings", "INSERT INTO entities(id,kind,center_id,external_key,payload_json,created_at,updated_at) VALUES (?,'storage_backend','settings',?,?,?,?)","INSERT INTO entities(id,kind,center_id,external_key,payload_json,created_at,updated_at) VALUES ($1,'storage_backend','settings',$2,$3,$4,$5)" )?).bind(id).bind(external_key).bind(v.to_string()).bind(v["createdAt"].as_str()).bind(v["updatedAt"].as_str()).execute(&mut *tx).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

impl crate::repository::MetadataRepository {
    pub(crate) async fn update_managed_entity(
        &self,
        id: &str,
        payload: &Value,
        external: Option<&str>,
    ) -> anyhow::Result<bool> {
        let r = sqlx::query(&self.records_sql(
            "SELECT kind,center_id,payload_json FROM entities WHERE id=?",
            "SELECT kind,center_id,payload_json FROM entities WHERE id=$1",
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(r) = r else { return Ok(false) };
        let kind: &str = r.try_get("kind")?;
        let center: &str = r.try_get("center_id")?;
        if !managed(kind, center) {
            return Ok(false);
        }
        let raw: &str = r.try_get("payload_json")?;
        let prior: Value = serde_json::from_str(raw)?;
        let revision = prior["revision"].as_i64().unwrap_or(1);
        anyhow::ensure!(
            payload["revision"].as_i64().is_none_or(|v| v == revision),
            "Entity changed; refresh before editing"
        );
        let mut next = stored(kind, center, payload);
        next["revision"] = json!(revision + 1);
        let now = chrono::Utc::now().to_rfc3339();
        next["updatedAt"] = json!(now);
        if self.structured {
            let changed = self
                .write_record(kind, center, id, external, &next, "update", Some(revision))
                .await?;
            anyhow::ensure!(changed == 1, "Entity changed; refresh before editing");
            return Ok(true);
        }
        let changed=sqlx::query(&self.record_sql(kind,center,"UPDATE entities SET payload_json=?,updated_at=?,external_key=COALESCE(?,external_key) WHERE id=? AND payload_json=?","UPDATE entities SET payload_json=$1,updated_at=$2,external_key=COALESCE($3,external_key) WHERE id=$4 AND payload_json=$5")?)
            .bind(next.to_string()).bind(&now).bind(external).bind(id).bind(raw).execute(&self.pool).await?.rows_affected();
        anyhow::ensure!(changed == 1, "Entity changed; refresh before editing");
        Ok(true)
    }
}
