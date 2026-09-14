//! Physical storage for reports, transient storage checks, and lineage delivery.
use crate::{
    lineage,
    object_storage::ObjectStorageConfig,
    openlineage::{self, OpenLineage},
    repository::MetadataRepository,
    storage_access::request_json,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Any, Row, Transaction};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};

const REPORT_LIMIT: usize = 512 * 1024;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Configuration {
    open_lineage_base: Option<String>,
    namespace: Option<String>,
    report_backend_id: Option<String>,
    report_prefix: Option<String>,
}

#[derive(Debug)]
pub(crate) enum UnconfiguredService {
    Reports,
    Lineage,
}

impl std::fmt::Display for UnconfiguredService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Reports => "Dataset report storage is not configured. Register a report backend with a valid storage binding and credentials.",
            Self::Lineage => "OpenLineage is not configured. Set the service address and namespace.",
        })
    }
}

impl std::error::Error for UnconfiguredService {}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportRef {
    pub backend_id: String,
    pub object_key: String,
    pub sha256: String,
}

#[derive(Default)]
pub(crate) struct DatasetReports {
    pub items: Vec<Value>,
    pub unavailable_ids: Vec<String>,
    pub storage_unconfigured: bool,
}

pub struct RecordServices {
    lineage: Option<OpenLineage>,
    output: Option<ReportOutput>,
    spool: PathBuf,
    fallback: ObjectStorageConfig,
    probes: Mutex<HashMap<String, Value>>,
}

#[derive(Clone)]
pub(crate) struct ReportOutput {
    backend_id: String,
    report_prefix: String,
    initial_output: ObjectStorageConfig,
}

impl RecordServices {
    pub async fn configure(
        repo: &MetadataRepository,
        fallback: ObjectStorageConfig,
        database_url: &str,
    ) -> Result<Option<Arc<Self>>> {
        let legacy = repo.has_dataset_records_table().await?;
        let explicit_path = std::env::var_os("OPENPHYSICALAI_RECORD_SERVICES_FILE");
        if legacy && database_url.contains(":memory:") && explicit_path.is_none() {
            return Ok(None);
        }
        let explicit = explicit_path.is_some();
        let path = explicit_path
            .map(PathBuf::from)
            .unwrap_or_else(|| "var/config/dataset-records.json".into());
        let config: Configuration = match fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && (!legacy || !explicit) => {
                if legacy {
                    return Ok(None);
                }
                Configuration::default()
            }
            Err(e) => return Err(e).with_context(|| format!("Reading {}", path.display())),
        };
        let lineage = match (
            config.open_lineage_base.as_deref(),
            config.namespace.as_deref(),
        ) {
            (Some(base), Some(namespace)) => Some(OpenLineage::new(
                base,
                namespace,
                std::env::var("OPENPHYSICALAI_OPENLINEAGE_TOKEN").ok(),
            )?),
            (None, None) => None,
            _ => anyhow::bail!("OpenLineage configuration requires openLineageBase and namespace"),
        };
        let output = if let Some(id) = config.report_backend_id {
            let prefix = config
                .report_prefix
                .as_deref()
                .unwrap_or("dataset-records/v1/reports")
                .trim_matches('/');
            ensure!(
                !prefix.is_empty()
                    && prefix.split('/').all(|part| !part.is_empty()
                        && part != "."
                        && part != ".."
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))),
                "Invalid report object prefix"
            );
            repo.find_in_center(&id, "storage_backend", "settings")
                .await?
                .map(|backend| fallback.with_backend(&backend))
                .filter(|storage| storage.configured)
                .map(|storage| ReportOutput {
                    backend_id: id,
                    report_prefix: prefix.to_owned(),
                    initial_output: storage,
                })
        } else {
            None
        };
        if legacy {
            ensure!(
                lineage.is_some() && output.is_some(),
                "Migrating dataset_records requires configured OpenLineage and report storage"
            );
        }
        let (spool, _) = crate::local_files::storage_root(
            database_url,
            "OPENPHYSICALAI_LINEAGE_SPOOL_DIR",
            "lineage-pending",
        )?;
        Ok(Some(Arc::new(Self {
            lineage,
            output,
            spool,
            fallback,
            probes: Mutex::new(HashMap::new()),
        })))
    }

    pub(crate) fn lineage(&self) -> Result<&OpenLineage> {
        self.lineage
            .as_ref()
            .ok_or_else(|| UnconfiguredService::Lineage.into())
    }

    pub(crate) fn report_output(&self) -> Result<&ReportOutput> {
        self.output
            .as_ref()
            .ok_or_else(|| UnconfiguredService::Reports.into())
    }

    pub fn probe(&self, id: &str) -> Option<Value> {
        let mut cache = self.probes.lock().expect("probe cache mutex");
        let now = chrono::Utc::now().timestamp();
        cache.retain(|_, report| {
            report["expiresAt"]
                .as_i64()
                .is_some_and(|expires| expires > now)
        });
        cache.get(id).cloned()
    }

    pub fn save_probe(&self, id: &str, value: &Value) {
        let mut cache = self.probes.lock().expect("probe cache mutex");
        let now = chrono::Utc::now().timestamp();
        cache.retain(|_, report| {
            report["expiresAt"]
                .as_i64()
                .is_some_and(|expires| expires > now)
        });
        if cache.len() >= 256 && !cache.contains_key(id) {
            if let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, v)| v["expiresAt"].as_i64())
                .map(|(k, _)| k.clone())
            {
                cache.remove(&oldest);
            }
        }
        cache.insert(id.to_owned(), value.clone());
    }

    pub(crate) async fn reports(
        &self,
        repo: &MetadataRepository,
        id: &str,
        dataset_ref: &str,
    ) -> Result<DatasetReports> {
        let sql = repo.sql(
            "SELECT CAST(report_refs_json AS TEXT) FROM dataset_versions WHERE id=?",
            "SELECT CAST(report_refs_json AS TEXT) FROM dataset_versions WHERE id=$1",
        );
        let raw: Option<String> = sqlx::query_scalar(sql)
            .bind(id)
            .fetch_optional(&repo.pool)
            .await?;
        let mut reports = DatasetReports {
            storage_unconfigured: self.output.is_none(),
            ..Default::default()
        };
        let Some(raw) = raw else { return Ok(reports) };
        let refs: BTreeMap<String, Value> = serde_json::from_str(&raw)?;
        for (id, reference) in refs {
            match self.read_report(repo, reference, &id, dataset_ref).await {
                Ok(report) => reports.items.push(report),
                Err(_) => reports.unavailable_ids.push(id),
            }
        }
        Ok(reports)
    }

    async fn read_report(
        &self,
        repo: &MetadataRepository,
        reference: Value,
        id: &str,
        dataset_ref: &str,
    ) -> Result<Value> {
        let reference: ReportRef = serde_json::from_value(reference)?;
        let backend = repo
            .find_in_center(&reference.backend_id, "storage_backend", "settings")
            .await?
            .context("Dataset report storage backend is missing")?;
        let storage = self.fallback.with_backend(&backend);
        let url = storage.presign("GET", &reference.object_key, 60)?;
        let (status, bytes) = request_json(url, "GET", None, REPORT_LIMIT, None).await?;
        ensure!(
            status == 200 && hash(&bytes) == reference.sha256,
            "Dataset report object unavailable or invalid"
        );
        let value: Value = serde_json::from_slice(&bytes)?;
        ensure!(
            value["id"] == id && value["datasetRef"] == dataset_ref,
            "Dataset report identity mismatch"
        );
        Ok(value)
    }

    pub fn output_backend_id(&self) -> Option<&str> {
        self.output
            .as_ref()
            .map(|output| output.backend_id.as_str())
    }
}

impl ReportOutput {
    pub async fn upload(&self, report: &Value) -> Result<ReportRef> {
        let bytes = serde_json::to_string(report)?;
        ensure!(
            bytes.len() <= REPORT_LIMIT,
            "Dataset report exceeds 512 KiB"
        );
        let sha = hash(bytes.as_bytes());
        let key = format!("{}/{sha}.json", self.report_prefix);
        let key = if self.initial_output.prefix.is_empty() {
            key
        } else {
            format!("{}/{key}", self.initial_output.prefix)
        };
        let uri = self.initial_output.presign("GET", &key, 60)?;
        let (status, mut read) = request_json(uri, "GET", None, REPORT_LIMIT, None).await?;
        if status == 404 {
            let uri = self.initial_output.presign("PUT", &key, 60)?;
            let (status, _) = request_json(uri, "PUT", Some(&bytes), REPORT_LIMIT, None).await?;
            ensure!(
                (200..300).contains(&status),
                "Report object PUT returned HTTP {status}"
            );
            let uri = self.initial_output.presign("GET", &key, 60)?;
            let (status, content) = request_json(uri, "GET", None, REPORT_LIMIT, None).await?;
            ensure!(
                status == 200,
                "Report object readback returned HTTP {status}"
            );
            read = content;
        } else {
            ensure!(status == 200, "Report object returned HTTP {status}");
        }
        ensure!(
            read == bytes.as_bytes(),
            "Report object integrity check failed"
        );
        Ok(ReportRef {
            backend_id: self.backend_id.clone(),
            object_key: key,
            sha256: sha,
        })
    }
}

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

impl MetadataRepository {
    pub async fn has_dataset_records_table(&self) -> Result<bool> {
        let count: i64 = sqlx::query_scalar(self.sql(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='dataset_records'",
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema=current_schema() AND table_name='dataset_records'"
        )).fetch_one(&self.pool).await?;
        Ok(count == 1)
    }

    pub async fn report_backend_referenced(&self, id: &str) -> Result<bool> {
        let Some(services) = &self.record_services else {
            return Ok(false);
        };
        if services.output_backend_id() == Some(id) {
            return Ok(true);
        }
        let sql = self.sql("SELECT COUNT(*) FROM dataset_versions d,json_each(d.report_refs_json) r WHERE json_extract(r.value,'$.backendId')=?",
            "SELECT COUNT(*) FROM dataset_versions d,jsonb_each(d.report_refs_json) r WHERE r.value->>'backendId'=$1");
        Ok(sqlx::query_scalar::<_, i64>(sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await?
            > 0)
    }

    pub async fn save_report_tx(
        &self,
        tx: &mut Transaction<'_, Any>,
        report: &Value,
    ) -> Result<()> {
        let id = report["id"]
            .as_str()
            .context("Missing dataset report identity")?;
        if let Some(services) = &self.record_services {
            let dataset_id = report["datasetId"]
                .as_str()
                .context("Missing dataset report owner")?;
            let stored = services.report_output()?.upload(report).await?;
            return self.attach_report_tx(tx, dataset_id, id, &stored).await;
        }
        if self.structured {
            self.write_record_tx(
                tx,
                "dataset_report",
                "data",
                id,
                None,
                report,
                "upsert",
                None,
                None,
            )
            .await?;
            return Ok(());
        }
        let sql=self.record_sql("dataset_report", "data","INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES (?,'dataset_report','data',?,?,?) ON CONFLICT(id) DO UPDATE SET payload_json=excluded.payload_json,updated_at=excluded.updated_at","INSERT INTO entities(id,kind,center_id,payload_json,created_at,updated_at) VALUES ($1,'dataset_report','data',$2,$3,$4) ON CONFLICT(id) DO UPDATE SET payload_json=excluded.payload_json,updated_at=excluded.updated_at")?;
        let now = chrono::Utc::now().to_rfc3339();
        sqlx::query(&sql)
            .bind(id)
            .bind(report.to_string())
            .bind(&now)
            .bind(&now)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub(crate) async fn attach_report_tx(
        &self,
        tx: &mut Transaction<'_, Any>,
        id: &str,
        report_id: &str,
        reference: &ReportRef,
    ) -> Result<()> {
        let sql = self.sql(
            "SELECT CAST(report_refs_json AS TEXT) FROM dataset_versions WHERE id=?",
            "SELECT CAST(report_refs_json AS TEXT) FROM dataset_versions WHERE id=$1 FOR UPDATE",
        );
        let refs: String = sqlx::query_scalar(sql)
            .bind(id)
            .fetch_one(&mut **tx)
            .await?;
        let mut refs: BTreeMap<String, ReportRef> = serde_json::from_str(&refs)?;
        refs.insert(report_id.to_owned(), reference.clone());
        let sql = self.sql(
            "UPDATE dataset_versions SET report_refs_json=? WHERE id=?",
            "UPDATE dataset_versions SET report_refs_json=$1::jsonb WHERE id=$2",
        );
        sqlx::query(sql)
            .bind(serde_json::to_string(&refs)?)
            .bind(id)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub async fn queue_lineage_tx(
        &self,
        tx: &mut Transaction<'_, Any>,
        dataset_id: &str,
        relation: &Value,
    ) -> Result<()> {
        let services = self
            .record_services
            .as_ref()
            .context("OpenLineage services unavailable")?;
        let provenance = &relation["provenance"];
        let producer = provenance["simulationRunId"]
            .as_str()
            .or(provenance["pipelineRunId"].as_str());
        let mut verified_run_id = None;
        if let Some(id) = producer {
            let sql = self.sql(
                "SELECT payload_json FROM v2_task_runs_records WHERE id=?",
                "SELECT payload_json FROM v2_task_runs_records WHERE id=$1",
            );
            if let Some(raw) = sqlx::query_scalar::<_, String>(sql)
                .bind(id)
                .fetch_optional(&mut **tx)
                .await?
            {
                let run: Value = serde_json::from_str(&raw)?;
                if lineage::is_publication_verified(&run)
                    && run["publication"]["datasetRef"] == relation["datasetRef"]
                {
                    verified_run_id = run["id"].as_str().map(str::to_owned);
                }
            }
        }
        let now = chrono::Utc::now().to_rfc3339();
        let time = relation["createdAt"].as_str().unwrap_or(&now);
        chrono::DateTime::parse_from_rfc3339(time)?;
        ensure!(
            relation["datasetRef"].is_string() && provenance.is_object(),
            "Invalid pending dataset lineage"
        );
        let staged = json!({"relation":relation,"eventTime":time,"verifiedRunId":verified_run_id});
        let key = openlineage::stage(&services.spool, &staged)?;
        let sql = self.sql("UPDATE dataset_versions SET lineage_pending=? WHERE id=? AND lineage_pending IS NULL",
            "UPDATE dataset_versions SET lineage_pending=$1 WHERE id=$2 AND lineage_pending IS NULL");
        let result = sqlx::query(sql)
            .bind(&key)
            .bind(dataset_id)
            .execute(&mut **tx)
            .await?;
        ensure!(
            result.rows_affected() == 1,
            "Dataset lineage already queued"
        );
        Ok(())
    }

    pub(crate) async fn queued_dataset_provenance(
        &self,
        services: &RecordServices,
        dataset_id: &str,
    ) -> Result<Value> {
        let sql = self.sql("SELECT lineage_pending FROM dataset_versions WHERE id=? AND lineage_pending IS NOT NULL",
                           "SELECT lineage_pending FROM dataset_versions WHERE id=$1 AND lineage_pending IS NOT NULL");
        let digest: Option<String> = sqlx::query_scalar(sql)
            .bind(dataset_id)
            .fetch_optional(&self.pool)
            .await?;
        match digest {
            Some(digest) => Ok(
                pending_relation(&openlineage::staged(&services.spool, &digest)?)["provenance"]
                    .clone(),
            ),
            None => Ok(json!({})),
        }
    }

    pub async fn dispatch_dataset_lineage(&self) -> Result<()> {
        let Some(services) = &self.record_services else {
            return Ok(());
        };
        let Some(lineage) = &services.lineage else {
            return Ok(());
        };
        let _guard = lineage.dispatch.lock().await;
        let rows = sqlx::query("SELECT id,lineage_pending FROM dataset_versions WHERE lineage_pending IS NOT NULL ORDER BY id LIMIT 100")
            .fetch_all(&self.pool).await?;
        if rows.is_empty() {
            return Ok(());
        }
        let mut known = lineage.relations(true).await?;
        let mut pending = Vec::new();
        for row in rows {
            let id: String = row.try_get("id")?;
            let digest: String = row.try_get("lineage_pending")?;
            let staged = openlineage::staged(&services.spool, &digest)?;
            let relation = pending_relation(&staged);
            let reference = relation["datasetRef"]
                .as_str()
                .context("Missing staged dataset reference")?;
            if !lineage_relation_matches(known.get(reference), relation) {
                let event = if staged["job"].is_object() {
                    // Older pending files already contain a serialized OpenLineage event.
                    staged.clone()
                } else {
                    lineage.event(
                        relation,
                        staged["eventTime"]
                            .as_str()
                            .context("Missing staged event time")?,
                        staged["verifiedRunId"].as_str(),
                    )?
                };
                lineage.send(&event).await?;
            }
            pending.push((id, digest, reference.to_owned(), relation.clone()));
        }
        known = lineage.relations(true).await?;
        for (id, digest, reference, relation) in pending {
            ensure!(
                lineage_relation_matches(known.get(&reference), &relation),
                "OpenLineage delivery was not confirmed"
            );
            let sql=self.sql("UPDATE dataset_versions SET lineage_pending=NULL WHERE id=? AND lineage_pending=?",
                "UPDATE dataset_versions SET lineage_pending=NULL WHERE id=$1 AND lineage_pending=$2");
            sqlx::query(sql)
                .bind(&id)
                .bind(&digest)
                .execute(&self.pool)
                .await?;
            openlineage::remove_staged(&services.spool, &digest);
        }
        Ok(())
    }
}

fn pending_relation(staged: &Value) -> &Value {
    if let Some(relation) = staged.get("relation") {
        relation
    } else {
        &staged["job"]["facets"]["openphysicalai_provenance"]["relation"]
    }
}

// Marquez omits null object members when reading a custom facet back.
fn lineage_relation_matches(remote: Option<&Value>, local: &Value) -> bool {
    let Some(remote) = remote else { return false };
    if remote == local {
        return true;
    }
    let mut remote = remote.clone();
    let mut local = local.clone();
    strip_null_object_fields(&mut remote);
    strip_null_object_fields(&mut local);
    remote == local
}

fn strip_null_object_fields(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.retain(|_, value| !value.is_null());
            for value in fields.values_mut() {
                strip_null_object_fields(value);
            }
        }
        Value::Array(items) => {
            for value in items {
                strip_null_object_fields(value);
            }
        }
        _ => {}
    }
}
