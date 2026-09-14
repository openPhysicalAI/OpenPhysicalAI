//! Canonical asset/scene storage; legacy API projections are computed, never persisted twice.
use crate::locales::zh_cn;
use crate::{repository::MetadataRepository, *};
use sqlx::Row;

pub(crate) fn canonical(v: &Value, center: &str) -> Value {
    if v["metadata"].is_object() && v["type"].is_string() {
        return v.clone();
    }
    let mut metadata = json!({"schemaVersion":1,"description":v["detail"].as_str().unwrap_or(""),"tags":v.get("tags").cloned().unwrap_or(json!([])),
        "source":{},"semantics":{},"artifacts":{},"validation":v.get("validation").cloned().unwrap_or(json!({"status":"not_validated"}))});
    for key in ["packageRootUri", "storageUri", "storageBackendId"] {
        if !v[key].is_null() {
            metadata["source"][key] = v[key].clone();
        }
    }
    for key in ["scope", "demo", "contentLocked", "runId"] {
        if !v[key].is_null() {
            metadata[key] = v[key].clone();
        }
    }
    if center == "asset" {
        for key in [
            "coordinateSystem",
            "units",
            "license",
            "compatibility",
            "dependencies",
        ] {
            if !v[key].is_null() {
                metadata["semantics"][key] = v[key].clone();
            }
        }
    } else {
        let mut instances = vec![];
        for (role, key) in [
            ("robot", "robotAssetId"),
            ("environment", "environmentAssetId"),
        ] {
            if let Some(id) = v[key].as_str().filter(|s| !s.is_empty()) {
                instances.push(json!({"instanceId":role,"label":role,"kind":"asset","assetId":id,"position":null,"quaternionWxyz":null,"scale":[1,1,1],"placementStatus":"unconfigured"}));
            }
        }
        metadata["composition"]=v.get("composition").cloned().unwrap_or_else(||json!({"schemaVersion":1,"instances":instances,"environment":{},"warnings":["Migrated bindings have no saved instance pose; configure them before composed preview or execution."]}));
        let mut task = json!({});
        for key in [
            "datasetId",
            "datasetVersion",
            "datasetRef",
            "simulatorId",
            "taskType",
            "rewardSpec",
            "terminationSpec",
            "randomizationSpec",
            "observationSpec",
            "actionSpec",
        ] {
            if !v[key].is_null() {
                task[key] = v[key].clone();
            }
        }
        metadata["task"] = task;
    }
    let old_type = v["assetType"].as_str().unwrap_or("object");
    let asset_type = if [
        "robot",
        "object",
        "sensor",
        "environment",
        "material",
        "other",
    ]
    .contains(&old_type)
    {
        old_type
    } else {
        metadata["semantics"]["legacyAssetType"] = json!(old_type);
        "other"
    };
    json!({"id":v["id"],"name":v["name"],"version":v["version"],"type":if center=="scenario" {"scene"} else {asset_type},
        "lifecycle":match v["status"].as_str().unwrap_or("draft") {zh_cn::STATUS_PUBLISHED=>"published","Archived"=>"archived",_=>"draft"},
        "nativeFormat":if center=="scenario" {Value::Null} else {v["nativeFormat"].clone()},"sourceUri":if center=="scenario" {Value::Null} else {v["sourceUri"].clone()},
        "metadata":metadata,"createdAt":v["createdAt"],"updatedAt":v["updatedAt"],"revision":1})
}

pub(crate) fn projection(c: &Value) -> Value {
    let m = &c["metadata"];
    let mut v = json!({"id":c["id"],"name":c["name"],"version":c["version"],"status":match c["lifecycle"].as_str().unwrap_or("draft"){"published"=>zh_cn::STATUS_PUBLISHED,"archived"=>"Archived",_=>zh_cn::STATUS_DRAFT},
        "detail":m["description"],"scope":m["scope"],"nativeFormat":c["nativeFormat"],"sourceUri":c["sourceUri"],"assetType":c["type"],"tags":m["tags"],"validation":m["validation"],"createdAt":c["createdAt"],"updatedAt":c["updatedAt"],"metadataModel":"asset.version/v2","canonicalRevision":c["revision"]});
    for group in ["source", "semantics", "task"] {
        if let Some(o) = m[group].as_object() {
            for (k, value) in o {
                v[k] = value.clone();
            }
        }
    }
    for key in ["demo", "contentLocked", "runId"] {
        if !m[key].is_null() {
            v[key] = m[key].clone();
        }
    }
    if c["type"] == "scene" {
        v["composition"] = m["composition"].clone();
        let mut deps = vec![];
        if let Some(nodes) = m["composition"]["instances"].as_array() {
            for n in nodes {
                if let Some(id) = n["assetId"].as_str() {
                    deps.push(json!(id));
                    if n["instanceId"] == "robot" {
                        v["robotAssetId"] = json!(id);
                    }
                    if n["instanceId"] == "environment" {
                        v["environmentAssetId"] = json!(id);
                    }
                }
            }
        }
        if let Some(id) = m["composition"]["sourceLayout"]["assetId"].as_str() {
            deps.push(json!(id));
        }
        v["dependencies"] = json!(deps);
    }
    v
}

fn row(r: sqlx::any::AnyRow) -> anyhow::Result<Value> {
    let mut metadata: Value = serde_json::from_str(r.try_get("metadata_json")?)?;
    if let Ok(Some(backend)) = r.try_get::<Option<String>, _>("storage_backend_id") {
        metadata["source"]["storageBackendId"] = json!(backend);
    }
    Ok(
        json!({"id":r.try_get::<String,_>("id")?,"name":r.try_get::<String,_>("name")?,"version":r.try_get::<String,_>("version")?,"type":r.try_get::<String,_>("asset_type")?,"lifecycle":r.try_get::<String,_>("lifecycle")?,"nativeFormat":r.try_get::<Option<String>,_>("native_format")?,"sourceUri":r.try_get::<Option<String>,_>("source_uri")?,"metadata":metadata,"createdAt":r.try_get::<String,_>("created_at")?,"updatedAt":r.try_get::<String,_>("updated_at")?,"revision":r.try_get::<i64,_>("revision")?}),
    )
}

impl MetadataRepository {
    pub(crate) async fn migrate_assets(&self) -> anyhow::Result<()> {
        sqlx::query("CREATE TABLE IF NOT EXISTS asset_versions (id TEXT PRIMARY KEY,name TEXT NOT NULL,version TEXT NOT NULL,asset_type TEXT NOT NULL,lifecycle TEXT NOT NULL,native_format TEXT,source_uri TEXT,metadata_json TEXT NOT NULL,external_key TEXT UNIQUE,revision BIGINT NOT NULL DEFAULT 1,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(name,version))").execute(&self.pool).await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_assets_discovery ON asset_versions(asset_type,lifecycle,native_format,updated_at)").execute(&self.pool).await?;
        let mut tx = self.pool.begin().await?;
        let rows=sqlx::query("SELECT id,center_id,external_key,payload_json,created_at,updated_at FROM entities WHERE kind='item' AND center_id IN ('asset','scenario') ORDER BY id").fetch_all(&mut *tx).await?;
        let mut versions = HashMap::new();
        for r in &rows {
            let v: Value = serde_json::from_str(r.try_get("payload_json")?)?;
            versions.insert(r.try_get::<String, _>("id")?, v["version"].clone());
        }
        for r in rows {
            let raw: Value = serde_json::from_str(r.try_get("payload_json")?)?;
            let mut c = canonical(&raw, r.try_get("center_id")?);
            if let Some(nodes) = c
                .get_mut("metadata")
                .and_then(|m| m.get_mut("composition"))
                .and_then(|m| m.get_mut("instances"))
                .and_then(Value::as_array_mut)
            {
                for n in nodes {
                    if let Some(version) = n["assetId"].as_str().and_then(|id| versions.get(id)) {
                        n["version"] = version.clone();
                    }
                }
            }
            c["createdAt"] = json!(r.try_get::<String, _>("created_at")?);
            c["updatedAt"] = json!(r.try_get::<String, _>("updated_at")?);
            // A duplicate name/version aborts the whole migration: never rename/drop user data silently.
            self.insert_asset_tx(
                &mut tx,
                &c,
                r.try_get::<Option<String>, _>("external_key")?.as_deref(),
            )
            .await?;
            sqlx::query(self.sql(
                "UPDATE entities SET kind='asset_migration_backup', external_key=NULL WHERE id=?",
                "UPDATE entities SET kind='asset_migration_backup', external_key=NULL WHERE id=$1",
            ))
            .bind(&c["id"].as_str())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        // Remove the empty composition marker emitted by early v2 builds for non-scenes.
        // This is a schema repair, not a user edit: preserve revision and timestamps.
        for mut c in self.assets().await? {
            if c["type"] != "scene" && c["metadata"]["composition"] == json!({"instances":null}) {
                c["metadata"].as_object_mut().unwrap().remove("composition");
                sqlx::query(self.sql(
                    "UPDATE asset_versions SET metadata_json=? WHERE id=?",
                    "UPDATE asset_versions SET metadata_json=$1 WHERE id=$2",
                ))
                .bind(c["metadata"].to_string())
                .bind(c["id"].as_str())
                .execute(&self.pool)
                .await?;
            }
        }
        Ok(())
    }
    pub(crate) async fn insert_asset_tx(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Any>,
        c: &Value,
        external: Option<&str>,
    ) -> anyhow::Result<()> {
        let now = Utc::now().to_rfc3339();
        let mut c = c.clone();
        if let Some(nodes) = c
            .get_mut("metadata")
            .and_then(|m| m.get_mut("composition"))
            .and_then(|m| m.get_mut("instances"))
            .and_then(Value::as_array_mut)
        {
            for n in nodes {
                if n["kind"] == "asset" && n["version"].is_null() {
                    if let Some(version) = sqlx::query_scalar::<_, String>(self.sql(
                        "SELECT version FROM asset_versions WHERE id=?",
                        "SELECT version FROM asset_versions WHERE id=$1",
                    ))
                    .bind(n["assetId"].as_str())
                    .fetch_optional(&mut **tx)
                    .await?
                    {
                        n["version"] = json!(version);
                    }
                }
            }
        }
        if self.structured {
            let backend = c["metadata"]["source"]["storageBackendId"]
                .as_str()
                .map(str::to_owned);
            if let Some(source) = c["metadata"]["source"].as_object_mut() {
                source.remove("storageBackendId");
            }
            sqlx::query(self.sql("INSERT INTO asset_versions(id,name,version,asset_type,lifecycle,native_format,source_uri,metadata_json,external_key,revision,created_at,updated_at,storage_backend_id) VALUES(?,?,?,?,?,?,?,?,?,1,?,?,?)","INSERT INTO asset_versions(id,name,version,asset_type,lifecycle,native_format,source_uri,metadata_json,external_key,revision,created_at,updated_at,storage_backend_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,1,$10,$11,$12)"))
            .bind(c["id"].as_str()).bind(c["name"].as_str()).bind(c["version"].as_str()).bind(c["type"].as_str()).bind(c["lifecycle"].as_str()).bind(c["nativeFormat"].as_str()).bind(c["sourceUri"].as_str()).bind(c["metadata"].to_string()).bind(external).bind(c["createdAt"].as_str().unwrap_or(&now)).bind(c["updatedAt"].as_str().unwrap_or(&now)).bind(backend).execute(&mut **tx).await?;
            return Ok(());
        }
        sqlx::query(self.sql("INSERT INTO asset_versions(id,name,version,asset_type,lifecycle,native_format,source_uri,metadata_json,external_key,revision,created_at,updated_at) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)","INSERT INTO asset_versions(id,name,version,asset_type,lifecycle,native_format,source_uri,metadata_json,external_key,revision,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"))
            .bind(c["id"].as_str()).bind(c["name"].as_str()).bind(c["version"].as_str()).bind(c["type"].as_str()).bind(c["lifecycle"].as_str()).bind(c["nativeFormat"].as_str()).bind(c["sourceUri"].as_str()).bind(c["metadata"].to_string()).bind(external).bind(1_i64).bind(c["createdAt"].as_str().unwrap_or(&now)).bind(c["updatedAt"].as_str().unwrap_or(&now)).execute(&mut **tx).await?;
        Ok(())
    }
    pub(crate) async fn asset(&self, id: &str) -> anyhow::Result<Option<Value>> {
        sqlx::query(self.sql(
            "SELECT * FROM asset_versions WHERE id=?",
            "SELECT * FROM asset_versions WHERE id=$1",
        ))
        .bind(id)
        .persistent(false)
        .fetch_optional(&self.pool)
        .await?
        .map(row)
        .transpose()
    }
    pub(crate) async fn assets(&self) -> anyhow::Result<Vec<Value>> {
        sqlx::query("SELECT * FROM asset_versions ORDER BY updated_at DESC,id")
            .persistent(false)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(row)
            .collect()
    }
    pub(crate) async fn save_asset(&self, c: &Value, expected: i64) -> anyhow::Result<bool> {
        if self.structured {
            let mut metadata = c["metadata"].clone();
            let backend = metadata["source"]["storageBackendId"]
                .as_str()
                .map(str::to_owned);
            if let Some(source) = metadata["source"].as_object_mut() {
                source.remove("storageBackendId");
            }
            return Ok(sqlx::query(self.sql("UPDATE asset_versions SET name=?,version=?,asset_type=?,lifecycle=?,native_format=?,source_uri=?,metadata_json=?,revision=revision+1,updated_at=?,storage_backend_id=? WHERE id=? AND revision=?","UPDATE asset_versions SET name=$1,version=$2,asset_type=$3,lifecycle=$4,native_format=$5,source_uri=$6,metadata_json=$7,revision=revision+1,updated_at=$8,storage_backend_id=$9 WHERE id=$10 AND revision=$11"))
            .bind(c["name"].as_str()).bind(c["version"].as_str()).bind(c["type"].as_str()).bind(c["lifecycle"].as_str()).bind(c["nativeFormat"].as_str()).bind(c["sourceUri"].as_str()).bind(metadata.to_string()).bind(Utc::now().to_rfc3339()).bind(backend).bind(c["id"].as_str()).bind(expected).execute(&self.pool).await?.rows_affected()==1);
        }
        Ok(sqlx::query(self.sql("UPDATE asset_versions SET name=?,version=?,asset_type=?,lifecycle=?,native_format=?,source_uri=?,metadata_json=?,revision=revision+1,updated_at=? WHERE id=? AND revision=?","UPDATE asset_versions SET name=$1,version=$2,asset_type=$3,lifecycle=$4,native_format=$5,source_uri=$6,metadata_json=$7,revision=revision+1,updated_at=$8 WHERE id=$9 AND revision=$10"))
            .bind(c["name"].as_str()).bind(c["version"].as_str()).bind(c["type"].as_str()).bind(c["lifecycle"].as_str()).bind(c["nativeFormat"].as_str()).bind(c["sourceUri"].as_str()).bind(c["metadata"].to_string()).bind(Utc::now().to_rfc3339()).bind(c["id"].as_str()).bind(expected).execute(&self.pool).await?.rows_affected()==1)
    }
}
