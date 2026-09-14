//! OpenLineage delivery and query through the Marquez HTTP API.
use crate::{local_files::publish, storage_access::request_json};
use anyhow::{Context, Result, ensure};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use url::Url;

const PRODUCER: &str = "urn:openphysicalai:platform";
const EVENT_SCHEMA: &str = "https://openlineage.io/spec/2-0-2/OpenLineage.json";
const OPERATION_FACET: &str = "openphysicalai_provenance";
const MAX_PAGE: usize = 100;

pub struct OpenLineage {
    base: String,
    namespace: String,
    token: Option<String>,
    index: Mutex<Option<(Instant, BTreeMap<String, Value>)>>,
    pub(crate) dispatch: Mutex<()>,
}

impl OpenLineage {
    pub fn new(base: &str, namespace: &str, token: Option<String>) -> Result<Self> {
        let url = Url::parse(base)?;
        ensure!(
            url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "Invalid OpenLineage base URL"
        );
        ensure!(
            url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))),
            "OpenLineage HTTP requires a loopback address; use HTTPS for remote endpoints"
        );
        ensure!(
            !namespace.is_empty() && namespace.len() <= 150,
            "Invalid OpenLineage namespace"
        );
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            namespace: namespace.to_owned(),
            token,
            index: Mutex::new(None),
            dispatch: Mutex::new(()),
        })
    }

    pub fn event(
        &self,
        relation: &Value,
        at: &str,
        verified_run_id: Option<&str>,
    ) -> Result<Value> {
        let reference = relation["datasetRef"]
            .as_str()
            .context("Missing lineage dataset reference")?;
        let provenance = &relation["provenance"];
        ensure!(provenance.is_object(), "Invalid lineage provenance");
        let event_time = chrono::DateTime::parse_from_rfc3339(at)?.to_rfc3339();
        let operation = provenance["operation"].as_str().unwrap_or("registered");
        let operation: String = operation
            .chars()
            .take(48)
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let key = hex::encode(Sha256::digest(reference.as_bytes()));
        // The published facet retains exact platform evidence. It describes metadata
        // and never copies raw dataset contents or environment credentials.
        let facet = json!({"_producer":PRODUCER,
            "_schemaURL":"urn:openphysicalai:lineage:dataset-relation:1",
            "relation":relation,"verification":if verified_run_id.is_some(){"verified_publication"}else{"declaration"}});
        let inputs: Vec<_> = provenance["parentDatasetId"]
            .as_str()
            .into_iter()
            .map(|id| json!({"namespace":self.namespace,"name":id}))
            .collect();
        let outputs = json!([{"name":reference,"namespace":self.namespace}]);
        let mut event = json!({"eventTime":event_time,"producer":PRODUCER,
            "job":{"namespace":self.namespace,"name":format!("opa-{operation}-{key}"),"facets":{(OPERATION_FACET):facet}},
            "inputs":inputs,"outputs":outputs,"schemaURL":format!("{EVENT_SCHEMA}#/definitions/JobEvent")});
        if let Some(id) = verified_run_id {
            let mut bytes: [u8; 16] =
                Sha256::digest(format!("{}:{id}", self.namespace))[..16].try_into()?;
            bytes[6] = (bytes[6] & 0x0f) | 0x50;
            bytes[8] = (bytes[8] & 0x3f) | 0x80;
            event["eventType"] = json!("COMPLETE");
            event["run"] = json!({"runId":uuid::Uuid::from_bytes(bytes)});
            event["schemaURL"] = json!(format!("{EVENT_SCHEMA}#/definitions/RunEvent"));
        }
        Ok(event)
    }

    pub async fn send(&self, event: &Value) -> Result<()> {
        let (status, _) = request_json(
            format!("{}/lineage", self.base),
            "POST",
            Some(&event.to_string()),
            64 * 1024,
            self.token.as_deref(),
        )
        .await?;
        ensure!(
            (200..300).contains(&status),
            "OpenLineage returned HTTP {status}"
        );
        *self.index.lock().await = None;
        Ok(())
    }

    pub async fn relations(&self, force: bool) -> Result<BTreeMap<String, Value>> {
        let mut cache = self.index.lock().await;
        if !force {
            if let Some((read, index)) = &*cache {
                if read.elapsed() < Duration::from_secs(5) {
                    return Ok(index.clone());
                }
            }
        }
        let mut index = BTreeMap::new();
        let namespace = utf8_percent_encode(&self.namespace, NON_ALPHANUMERIC);
        let jobs_url = format!("{}/namespaces/{namespace}/jobs", self.base);
        for offset in (0..20_000).step_by(MAX_PAGE) {
            let (status, bytes) = request_json(
                format!("{jobs_url}?limit={MAX_PAGE}&offset={offset}"),
                "GET",
                None,
                2 * 1024 * 1024,
                self.token.as_deref(),
            )
            .await?;
            if status == 404 && offset == 0 {
                *cache = Some((Instant::now(), index.clone()));
                return Ok(index);
            }
            ensure!(
                status == 200,
                "OpenLineage job query returned HTTP {status}"
            );
            let page: Value = serde_json::from_slice(&bytes)?;
            let jobs = page["jobs"]
                .as_array()
                .context("Invalid OpenLineage job listing")?;
            // The listing has no facets on Marquez 0.50. Read each bounded job detail.
            for batch in jobs.chunks(8) {
                let mut tasks = tokio::task::JoinSet::new();
                for job in batch {
                    let Some(name) = job["name"].as_str().filter(|name| name.starts_with("opa-"))
                    else {
                        continue;
                    };
                    let url = format!("{jobs_url}/{}", utf8_percent_encode(name, NON_ALPHANUMERIC));
                    let token = self.token.clone();
                    tasks.spawn(async move {
                        let (status, bytes) =
                            request_json(url, "GET", None, 256 * 1024, token.as_deref()).await?;
                        ensure!(
                            status == 200,
                            "OpenLineage job details returned HTTP {status}"
                        );
                        Ok::<_, anyhow::Error>(serde_json::from_slice::<Value>(&bytes)?)
                    });
                }
                while let Some(result) = tasks.join_next().await {
                    let job = result??;
                    let relation = &job["facets"][OPERATION_FACET]["relation"];
                    if let Some(key) = relation["datasetRef"].as_str() {
                        ensure!(
                            relation["provenance"].is_object()
                                && job["outputs"].as_array().is_some_and(|outputs| outputs
                                    .iter()
                                    .any(|out| out["name"] == key
                                        && out["namespace"] == self.namespace)),
                            "Invalid OpenLineage dataset relation"
                        );
                        index.insert(key.to_owned(), relation.clone());
                    }
                }
            }
            if jobs.len() < MAX_PAGE {
                *cache = Some((Instant::now(), index.clone()));
                return Ok(index);
            }
        }
        anyhow::bail!("OpenLineage history exceeds the bounded namespace scan")
    }
}

pub fn stage(spool: &Path, event: &Value) -> Result<String> {
    let raw = serde_json::to_vec(event)?;
    let sha = hex::encode(Sha256::digest(&raw));
    let file = spool.join(format!("{sha}.json"));
    let _ = publish(&file, &raw)?;
    ensure!(fs::read(file)? == raw, "OpenLineage spool is corrupt");
    Ok(sha)
}

pub fn staged(spool: &Path, sha: &str) -> Result<Value> {
    ensure!(
        sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid lineage digest"
    );
    let raw = fs::read(spool.join(format!("{sha}.json")))?;
    ensure!(
        hex::encode(Sha256::digest(&raw)) == sha,
        "OpenLineage spool digest mismatch"
    );
    Ok(serde_json::from_slice(&raw)?)
}

pub fn remove_staged(spool: &Path, digest: &str) {
    let _ = fs::remove_file(spool.join(format!("{digest}.json")));
}
