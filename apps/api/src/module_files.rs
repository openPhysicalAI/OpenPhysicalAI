//! Current module configuration and immutable revisions live in JSON files.
use crate::locales::zh_cn;
use crate::{
    local_files::{entries, publish, storage_root},
    repository::MetadataRepository,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::{
    collections::BTreeSet,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub const TABLES: [&str; 4] = [
    "simulation_runtimes",
    "simulation_definitions",
    "training_definitions",
    "evaluation_definitions",
];
const READY: &str = ".module-files-v1";

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub kind: &'static str,
    pub center: &'static str,
    directory: &'static str,
}

const SCOPES: [Scope; 5] = [
    Scope {
        kind: "item",
        center: "simulation",
        directory: "definitions",
    },
    Scope {
        kind: "item",
        center: "training",
        directory: "definitions",
    },
    Scope {
        kind: "item",
        center: "evaluation",
        directory: "definitions",
    },
    Scope {
        kind: "simulation_runtime",
        center: "simulation",
        directory: "runtimes",
    },
    Scope {
        kind: "simulator",
        center: "simulation",
        directory: "simulators",
    },
];

pub fn scope(kind: &str, center: &str) -> Option<Scope> {
    SCOPES
        .into_iter()
        .find(|s| s.kind == kind && s.center == center)
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Revision {
    value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    external_key: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    deleted: bool,
}

#[derive(Serialize, Deserialize)]
struct MigratedRevision {
    center: String,
    kind: String,
    id: String,
    reference: Value,
}

pub struct ModuleFiles {
    root: PathBuf,
    temporary: bool,
}

impl Drop for ModuleFiles {
    fn drop(&mut self) {
        if self.temporary {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

fn read_optional(path: &Path) -> Result<Option<Revision>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes).with_context(|| {
            format!("Invalid module revision {}", path.display())
        })?)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

impl ModuleFiles {
    pub fn open(database_url: &str) -> Result<Self> {
        let (root, temporary) =
            storage_root(database_url, "OPENPHYSICALAI_MODULE_FILES_DIR", "modules")?;
        Ok(Self { root, temporary })
    }

    pub(crate) fn initialize_empty(&self) -> Result<()> {
        crate::local_files::initialize_empty(&self.root, READY)
    }

    fn group(&self, scope: Scope) -> PathBuf {
        self.root.join(scope.center).join(scope.directory)
    }

    fn record_dir(&self, scope: Scope, id: &str) -> PathBuf {
        // Encoded names avoid case-folding collisions and allow all legacy IDs safely.
        self.group(scope).join(hex::encode(id.as_bytes()))
    }

    fn revision_path(&self, scope: Scope, id: &str, revision: u64) -> PathBuf {
        self.record_dir(scope, id)
            .join(format!("{revision:020}.json"))
    }

    fn head(&self, scope: Scope, id: &str) -> Result<Option<Revision>> {
        let mut files = entries(&self.record_dir(scope, id))?;
        files.retain(|f| {
            let name = f.file_name();
            let name = name.to_string_lossy();
            name.strip_suffix(".json")
                .is_some_and(|n| n.len() == 20 && n.bytes().all(|b| b.is_ascii_digit()))
        });
        let Some(file) = files.iter().max_by_key(|f| f.file_name()) else {
            return Ok(None);
        };
        let revision = read_optional(&file.path())?.context("Module revision disappeared")?;
        let seq = revision.value["revision"]
            .as_u64()
            .context("Missing module revision number")?;
        ensure!(
            revision.value["id"] == id && file.path() == self.revision_path(scope, id, seq),
            "Module revision identity mismatch"
        );
        Ok(Some(revision))
    }

    pub fn find(&self, scope: Scope, id: &str) -> Result<Option<Value>> {
        Ok(self
            .head(scope, id)?
            .filter(|r| !r.deleted)
            .map(|r| r.value))
    }

    pub fn matches(&self, id: &str) -> Result<Vec<(Scope, Value)>> {
        let mut matches = Vec::new();
        for scope in SCOPES {
            if let Some(value) = self.find(scope, id)? {
                matches.push((scope, value));
            }
        }
        Ok(matches)
    }

    fn heads(&self, scope: Scope) -> Result<Vec<Revision>> {
        let mut values = Vec::new();
        for entry in entries(&self.group(scope))? {
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let id = String::from_utf8(hex::decode(name.to_string_lossy().as_ref())?)?;
            if let Some(r) = self.head(scope, &id)?.filter(|r| !r.deleted) {
                values.push(r);
            }
        }
        Ok(values)
    }

    pub fn list(&self, kind: &str, center: Option<&str>) -> Result<Vec<(Scope, Value)>> {
        let mut values = Vec::new();
        for scope in SCOPES
            .into_iter()
            .filter(|s| s.kind == kind && center.is_none_or(|c| c == s.center))
        {
            values.extend(self.heads(scope)?.into_iter().map(|r| (scope, r.value)));
        }
        Ok(values)
    }

    pub fn external_exists(&self, key: &str, except: Option<&str>) -> Result<bool> {
        for scope in SCOPES {
            if self
                .heads(scope)?
                .iter()
                .any(|r| r.external_key.as_deref() == Some(key) && r.value["id"].as_str() != except)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn write(&self, scope: Scope, row: &Revision) -> Result<bool> {
        let id = row.value["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .context("Invalid module ID")?;
        let rev = row.value["revision"]
            .as_u64()
            .filter(|r| *r > 0)
            .context("Invalid module revision")?;
        let mut bytes = serde_json::to_vec_pretty(row)?;
        bytes.push(b'\n');
        publish(&self.revision_path(scope, id, rev), &bytes)
    }

    pub fn insert(
        &self,
        scope: Scope,
        id: &str,
        external: Option<&str>,
        value: &Value,
    ) -> Result<()> {
        ensure!(
            self.head(scope, id)?.is_none(),
            "Entity changed; module ID already exists"
        );
        let now = chrono::Utc::now().to_rfc3339();
        let mut value = canonical(scope, value);
        value["id"] = json!(id);
        value["revision"] = json!(1);
        if !value["createdAt"].is_string() {
            value["createdAt"] = json!(now);
        }
        if !value["updatedAt"].is_string() {
            value["updatedAt"] = json!(now);
        }
        ensure!(
            self.write(
                scope,
                &Revision {
                    value,
                    external_key: external.map(str::to_owned),
                    deleted: false
                }
            )?,
            "Entity changed; module ID already exists"
        );
        Ok(())
    }

    pub fn update(
        &self,
        scope: Scope,
        id: &str,
        value: &Value,
        external: Option<&str>,
    ) -> Result<()> {
        let current = self
            .head(scope, id)?
            .filter(|r| !r.deleted)
            .context("Entity changed; module configuration is missing")?;
        let revision = current.value["revision"]
            .as_u64()
            .context("Invalid module revision")?;
        ensure!(
            value["revision"].as_u64().is_none_or(|r| r == revision),
            "Entity changed; refresh before editing"
        );
        let mut next = canonical(scope, value);
        next["id"] = json!(id);
        next["revision"] = json!(
            revision
                .checked_add(1)
                .context("Module revision overflow")?
        );
        next["createdAt"] = current.value["createdAt"].clone();
        next["updatedAt"] = json!(chrono::Utc::now().to_rfc3339());
        ensure!(
            self.write(
                scope,
                &Revision {
                    value: next,
                    external_key: external.map(str::to_owned).or(current.external_key),
                    deleted: false,
                }
            )?,
            "Entity changed; refresh before editing"
        );
        Ok(())
    }

    pub fn delete(&self, scope: Scope, id: &str) -> Result<bool> {
        let Some(current) = self.head(scope, id)?.filter(|r| !r.deleted) else {
            return Ok(false);
        };
        let revision = current.value["revision"]
            .as_u64()
            .and_then(|r| r.checked_add(1))
            .context("Invalid deletion revision")?;
        ensure!(self.write(scope, &Revision {
            value: json!({"id":id,"revision":revision,"updatedAt":chrono::Utc::now().to_rfc3339()}),
            external_key: None,
            deleted: true,
        })?, "Entity changed; refresh before deleting");
        Ok(true)
    }

    pub fn pin(&self, scope: Scope, displayed: &Value) -> Result<Value> {
        let id = displayed["id"].as_str().context("Missing module ID")?;
        let revision = displayed["revision"]
            .as_u64()
            .context("Missing module revision")?;
        let row = read_optional(&self.revision_path(scope, id, revision))?
            .filter(|r| !r.deleted)
            .context("Module revision missing")?;
        ensure!(
            row.value["id"] == id && row.value["revision"] == revision,
            "Module revision identity mismatch"
        );
        ensure!(
            canonical(scope, &row.value) == canonical(scope, displayed),
            "Entity changed; reload the configuration before starting"
        );
        Ok(source_ref(&row.value, revision))
    }

    pub fn resolve(&self, scope: Scope, id: &str, reference: &Value) -> Result<Value> {
        let revision = reference["revision"]
            .as_u64()
            .context("Missing fixed module revision")?;
        let row = read_optional(&self.revision_path(scope, id, revision))?
            .filter(|r| !r.deleted)
            .context("Fixed module revision missing")?;
        ensure!(
            row.value["id"] == id
                && row.value["revision"] == revision
                && source_ref(&row.value, revision) == *reference,
            "Fixed module revision digest mismatch"
        );
        Ok(row.value)
    }
}

fn source_ref(value: &Value, revision: u64) -> Value {
    json!({"revision":revision,"sha256":hex::encode(Sha256::digest(value.to_string().as_bytes()))})
}

fn canonical(scope: Scope, value: &Value) -> Value {
    let mut value = crate::entity_model::stored(scope.kind, scope.center, value);
    if scope.kind == "item" {
        let lifecycle = match value["definitionLifecycle"]
            .as_str()
            .or(value["status"].as_str())
        {
            Some("draft" | zh_cn::STATUS_DRAFT | "To be configured") => {
                json!("draft")
            }
            Some("ready" | "Configured") => json!("ready"),
            Some("archived" | "Archived") => json!("archived"),
            _ => Value::Null,
        };
        value["definitionLifecycle"] = lifecycle;
        let object = value.as_object_mut().unwrap();
        for key in [
            "status",
            "runId",
            "plannedOutput",
            "outputUri",
            "storageBackendId",
            "checkpointUri",
            "reportUri",
            "outputPolicyId",
        ] {
            object.remove(key);
        }
    }
    value
}

impl MetadataRepository {
    pub(crate) async fn move_module_files(&self, files: &ModuleFiles) -> Result<()> {
        let count: i64 = sqlx::query_scalar(self.sql(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('simulation_runtimes','simulation_definitions','training_definitions','evaluation_definitions')",
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema=current_schema() AND table_name IN ('simulation_runtimes','simulation_definitions','training_definitions','evaluation_definitions')",
        )).fetch_one(&self.pool).await?;
        let marker = files.root.join(READY);
        if count == 0 {
            let bytes = fs::read(&marker).with_context(|| {
                format!(
                    "Restore the module configuration directory paired with this database ({})",
                    files.root.display()
                )
            })?;
            let migrated: Vec<MigratedRevision> = serde_json::from_slice(&bytes)?;
            for row in migrated {
                let scope =
                    scope(&row.kind, &row.center).context("Invalid migration manifest scope")?;
                files.resolve(scope, &row.id, &row.reference)?;
            }
            return Ok(());
        }
        ensure!(
            count == TABLES.len() as i64,
            "Incomplete module table layout"
        );
        let mut tx = self.pool.begin().await?;
        let mut expected = BTreeSet::new();
        let mut migrated = Vec::new();
        for table in TABLES {
            let rows = sqlx::query(&format!("SELECT id,kind,center_id,external_key,payload_json FROM v2_{table}_records ORDER BY id"))
                .fetch_all(&mut *tx).await?;
            for row in rows {
                let kind: &str = row.try_get("kind")?;
                let center: &str = row.try_get("center_id")?;
                let id: &str = row.try_get("id")?;
                let scope = scope(kind, center).context("Unexpected module scope in migration")?;
                let revision = Revision {
                    value: serde_json::from_str(row.try_get("payload_json")?)?,
                    external_key: row.try_get("external_key")?,
                    deleted: false,
                };
                expected.insert((scope.center, scope.kind, id.to_owned()));
                files.write(scope, &revision)?;
                ensure!(
                    files.head(scope, id)?.as_ref() == Some(&revision),
                    "Module file differs from SQL migration input: {center}/{id}"
                );
                let number = revision.value["revision"]
                    .as_u64()
                    .context("Invalid module revision")?;
                migrated.push(MigratedRevision {
                    center: center.to_owned(),
                    kind: kind.to_owned(),
                    id: id.to_owned(),
                    reference: source_ref(&revision.value, number),
                });
            }
        }
        let mut actual = BTreeSet::new();
        for scope in SCOPES {
            for row in files.heads(scope)? {
                actual.insert((
                    scope.center,
                    scope.kind,
                    row.value["id"]
                        .as_str()
                        .context("Missing module ID")?
                        .to_owned(),
                ));
            }
        }
        ensure!(
            actual == expected,
            "Unexpected configurations in module migration directory"
        );
        let manifest = serde_json::to_vec_pretty(&migrated)?;
        let _ = publish(&marker, &manifest)?;
        ensure!(
            fs::read(&marker)? == manifest,
            "Module migration manifest does not match SQL input"
        );
        let mut excluded = TABLES.to_vec();
        excluded.push("data_sources");
        self.replace_entity_view(&mut tx, &excluded).await?;
        for table in TABLES {
            sqlx::query(&format!("DROP VIEW v2_{table}_records"))
                .execute(&mut *tx)
                .await?;
            sqlx::query(&format!("DROP TABLE {table}"))
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn incompatible_destination_keeps_the_sql_configuration() {
        let mut repo = MetadataRepository::connect_business_v1("sqlite::memory:", false)
            .await
            .unwrap();
        let training = scope("item", "training").unwrap();
        repo.insert(
            "item",
            "training",
            "fixture",
            None,
            &json!({"id":"fixture","name":"SQL"}),
        )
        .await
        .unwrap();
        repo.migrate_structured_schema().await.unwrap();
        repo.structured = true;
        repo.retire_data_sources().await.unwrap();

        let wrong = ModuleFiles::open("sqlite::memory:").unwrap();
        wrong
            .insert(training, "fixture", None, &json!({"name":"Different file"}))
            .unwrap();
        assert!(repo.move_module_files(&wrong).await.is_err());
        let raw: String = sqlx::query_scalar(
            "SELECT payload_json FROM v2_training_definitions_records WHERE id='fixture'",
        )
        .fetch_one(&repo.pool)
        .await
        .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["name"], "SQL");

        let correct = ModuleFiles::open("sqlite::memory:").unwrap();
        repo.move_module_files(&correct).await.unwrap();
        assert_eq!(
            correct.find(training, "fixture").unwrap().unwrap()["name"],
            "SQL"
        );
        repo.move_module_files(&correct).await.unwrap();
        fs::remove_file(correct.revision_path(training, "fixture", 1)).unwrap();
        assert!(repo.move_module_files(&correct).await.is_err());
    }
}
