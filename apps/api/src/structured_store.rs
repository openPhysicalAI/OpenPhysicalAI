//! Module-owned SQL columns are authoritative. Read views reconstruct the legacy API only.
use crate::locales::zh_cn;
use crate::repository::MetadataRepository;
use serde_json::{Value, json};
use sqlx::{Any, Row, Transaction};
use std::collections::BTreeMap;

#[derive(Clone)]
struct Field {
    column: &'static str,
    path: &'static str,
    integer: bool,
}
struct Table {
    name: &'static str,
    scope: &'static str,
    fields: Vec<Field>,
}
fn fields(spec: &'static str) -> Vec<Field> {
    spec.split_whitespace()
        .map(|s| {
            let (column, path) = s.split_once('=').unwrap();
            Field {
                column: column.trim_end_matches('#'),
                path,
                integer: column.ends_with('#'),
            }
        })
        .collect()
}
fn table(name: &'static str, scope: &'static str, spec: &'static str) -> Table {
    Table {
        name,
        scope,
        fields: fields(spec),
    }
}
// V2 upgrade schema; the following V3 retirement removes data_sources before serving.
fn tables() -> Vec<Table> {
    vec![
        table(
            "entities",
            "kind IN ('setting','metadata_backend') AND center_id='settings'",
            "name=name",
        ),
        table(
            "compute_resources",
            "kind='item' AND center_id='resource'",
            "name=name version=version status=status resource_type=resourceType credential_ref=credentialRef checked_at=lastCheckedAt",
        ),
        table(
            "storage_backends",
            "kind='storage_backend' AND center_id='settings'",
            "name=name status=status is_default#=isDefault provider=provider endpoint=endpoint bucket=bucket region=region credential_ref=credentialRef prefix=prefix checked_at=lastCheckedAt",
        ),
        table(
            "data_sources",
            "kind IN ('storage_source','open_dataset_catalog') AND center_id='data'",
            "name=name status=status storage_backend_id=storageBackendId prefix=prefix source_uri=uri version=version checked_at=lastCheckedAt",
        ),
        table(
            "simulation_runtimes",
            "kind IN ('simulation_runtime','simulator') AND center_id='simulation'",
            "name=name resource_id=resourceId engine_id=engineId engine_version=engineVersion backend=backend container_image=containerImage status=status",
        ),
        table(
            "simulation_definitions",
            "kind='item' AND center_id='simulation'",
            "name=name version=version lifecycle=definitionLifecycle resource_id=resourceId scene_id=scenarioId runtime_id=runtimeId simulator_id=simulatorId",
        ),
        table(
            "training_definitions",
            "kind='item' AND center_id='training'",
            "name=name version=version lifecycle=definitionLifecycle resource_id=resourceId scene_id=scenarioId dataset_id=datasetId algorithm=algorithm framework=framework",
        ),
        table(
            "evaluation_definitions",
            "kind='item' AND center_id='evaluation'",
            "name=name version=version lifecycle=definitionLifecycle resource_id=resourceId scene_id=scenarioId dataset_id=datasetId policy_id=policyRef",
        ),
        table(
            "policy_versions",
            "kind='policy' AND center_id='training'",
            "name=name version=version availability=availability producer_run_id=trainingRunId definition_id=trainingDefinitionId checkpoint_uri=checkpointUri storage_backend_id=storageBackendId dataset_id=datasetId scene_id=scenarioId",
        ),
        table(
            "task_runs",
            "(kind='run' AND center_id IN ('data','simulation','training','evaluation')) OR (kind='workflow_run' AND center_id='workflows')",
            "name=name status=status progress#=progress status_message=statusMessage run_type=type resource_id=resourceId storage_backend_id=storageBackendId output_uri=outputUri definition_id=config.definitionId workflow_definition_id=definitionId parent_run_id=config.workflowRunId node_key=config.workflowNodeId dataset_id=config.datasetId source_dataset_id=config.sourceDatasetId output_dataset_id=config.outputDatasetId workflow_source_id=binding.sourceDatasetId workflow_resource_id=binding.resourceId retry_of=retryOf attempt#=attempt next_poll_at#=execution.nextPollAt started_at=startedAt finished_at=finishedAt request_sha256=requestSha256",
        ),
        table(
            "workflows",
            "(kind IN ('workflow_draft','workflow_definition') AND center_id='workflows') OR (kind='data_pipeline' AND center_id='data')",
            "name=name logical_id=logicalId origin_domain=originCenter version_number#=versionNumber previous_version_id=previousVersionId draft_id=draftId source_draft_revision#=draftRevision code_sha256=codeSha256 bundle_digest=bundleDigest base_definition_id=baseDefinitionId base_run_id=baseRunId source_dataset_id=sourceDatasetId resource_id=resourceId",
        ),
        table(
            "assistant_sessions",
            "kind='assistant_session'",
            "title=title",
        ),
        table(
            "dataset_records",
            "kind IN ('dataset_lineage','dataset_report','dataset_probe','dataset_tombstone') AND center_id IN ('data','lineage')",
            "subject_id=id dataset_ref=datasetRef dataset_id=datasetId version=version parent_dataset_id=provenance.parentDatasetId simulation_run_id=provenance.simulationRunId pipeline_run_id=provenance.pipelineRunId relation_type=provenance.operation report_type=kind fingerprint=contentFingerprint checked_at=checkedAt expires_at#=expiresAt deleted_at=deletedAt",
        ),
    ]
}
pub(crate) fn owner(kind: &str, center: &str) -> anyhow::Result<&'static str> {
    Ok(match (kind, center) {
        ("setting" | "metadata_backend", "settings") => "entities",
        ("item", "resource") => "compute_resources",
        ("storage_backend", "settings") => "storage_backends",
        ("storage_source" | "open_dataset_catalog", "data") => "data_sources",
        ("simulation_runtime" | "simulator", "simulation") => "simulation_runtimes",
        ("item", "simulation") => "simulation_definitions",
        ("item", "training") => "training_definitions",
        ("item", "evaluation") => "evaluation_definitions",
        ("policy", "training") => "policy_versions",
        ("run", "data" | "simulation" | "training" | "evaluation")
        | ("workflow_run", "workflows") => "task_runs",
        ("workflow_draft" | "workflow_definition", "workflows") | ("data_pipeline", "data") => {
            "workflows"
        }
        ("assistant_session", _) => "assistant_sessions",
        ("activity", _) => "activity_log",
        (
            "dataset_lineage" | "dataset_report" | "dataset_probe" | "dataset_tombstone",
            "data" | "lineage",
        ) => "dataset_records",
        _ => anyhow::bail!("Unsupported online record scope: {kind}/{center}"),
    })
}
fn remove(v: &mut Value, path: &str) -> Value {
    let mut parts = path.split('.').collect::<Vec<_>>();
    let key = parts.pop().unwrap();
    let mut node = v;
    for part in parts {
        let Some(child) = node.get_mut(part) else {
            return Value::Null;
        };
        node = child;
    }
    node.as_object_mut()
        .and_then(|m| m.remove(key))
        .unwrap_or(Value::Null)
}
fn json_projection(base: &str, nodes: &BTreeMap<String, String>, pg: bool) -> String {
    let mut roots: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut args = vec![];
    for (path, col) in nodes {
        if let Some((root, rest)) = path.split_once('.') {
            roots
                .entry(root.into())
                .or_default()
                .insert(rest.into(), col.clone());
        } else {
            args.push(format!("'{path}',{col}"));
        }
    }
    // Only scalar columns use merge-patch. Nested objects are assigned, never recursively
    // merged, so nulls inside immutable snapshots retain their original meaning.
    let mut expr = if pg {
        format!(
            "(({base})::jsonb || jsonb_strip_nulls(jsonb_build_object({})))",
            args.join(",")
        )
    } else {
        format!("json_patch({base},json_object({}))", args.join(","))
    };
    for (root, children) in roots {
        let child = if pg {
            format!("COALESCE(({base})::jsonb->'{root}','{{}}'::jsonb)")
        } else {
            format!("COALESCE(json_extract({base},'$.{root}'),'{{}}')")
        };
        let present = if pg {
            format!("jsonb_typeof(({base})::jsonb->'{root}')='object'")
        } else {
            format!("json_type({base},'$.{root}')='object'")
        };
        let columns = children
            .values()
            .map(|c| format!("({c}) IS NOT NULL"))
            .collect::<Vec<_>>()
            .join(" OR ");
        let nested = json_projection(&child, &children, pg);
        expr = if pg {
            format!(
                "CASE WHEN {present} OR {columns} THEN ({expr}) || jsonb_build_object('{root}',({nested})) ELSE ({expr}) END"
            )
        } else {
            format!(
                "CASE WHEN {present} OR {columns} THEN json_set({expr},'$.{root}',json({nested})) ELSE {expr} END"
            )
        };
    }
    expr
}

impl MetadataRepository {
    pub(crate) async fn has_structured_schema(&self) -> anyhow::Result<bool> {
        Ok(sqlx::query_scalar::<_,i64>(self.sql("SELECT COUNT(*) FROM pragma_table_info('compute_resources') WHERE name='details_json'","SELECT COUNT(*) FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='compute_resources' AND column_name='details_json'" )).fetch_one(&self.pool).await?==1)
    }
    pub(crate) fn structured_read_table(&self, kind: &str, center: &str) -> anyhow::Result<String> {
        Ok(format!("v2_{}_records", owner(kind, center)?))
    }
    pub(crate) async fn write_record_tx(
        &self,
        tx: &mut Transaction<'_, Any>,
        kind: &str,
        center: &str,
        id: &str,
        external: Option<&str>,
        value: &Value,
        mode: &str,
        expected: Option<i64>,
        timestamps: Option<(&str, &str)>,
    ) -> anyhow::Result<u64> {
        let name = owner(kind, center)?;
        anyhow::ensure!(
            kind == "dataset_tombstone" || value["id"].is_null() || value["id"] == id,
            "Record identity mismatch"
        );
        anyhow::ensure!(
            value["revision"].is_null() || value["revision"].is_i64(),
            "Revision must be an integer"
        );
        let now = chrono::Utc::now().to_rfc3339();
        let (created, updated) = timestamps.unwrap_or((&now, &now));
        let created = value["createdAt"].as_str().unwrap_or(created);
        let updated = value["updatedAt"].as_str().unwrap_or(updated);
        if name == "activity_log" {
            anyhow::ensure!(mode != "update", "Activity entries are immutable");
            let sql=self.sql("INSERT INTO activity_log(id,domain,title,tone,created_at) VALUES(?,?,?,?,?) ON CONFLICT(id) DO NOTHING","INSERT INTO activity_log(id,domain,title,tone,created_at) VALUES($1,$2,$3,$4,$5) ON CONFLICT(id) DO NOTHING");
            return Ok(sqlx::query(sql)
                .bind(id)
                .bind(center)
                .bind(value["title"].as_str().unwrap_or(""))
                .bind(value["tone"].as_str().unwrap_or("info"))
                .bind(created)
                .execute(&mut **tx)
                .await?
                .rows_affected());
        }
        let t = tables().into_iter().find(|t| t.name == name).unwrap();
        let mut v = crate::entity_model::stored(kind, center, value);
        if kind == "dataset_lineage" {
            remove(&mut v, "dataset");
        }
        if name.ends_with("_definitions") {
            for k in [
                "runId",
                "plannedOutput",
                "outputUri",
                "storageBackendId",
                "checkpointUri",
                "reportUri",
                "outputPolicyId",
            ] {
                remove(&mut v, k);
            }
            // Preserve the definition's own lifecycle even when its display status comes from a Run.
            let lifecycle = value["definitionLifecycle"]
                .as_str()
                .or(value["status"].as_str());
            v["definitionLifecycle"] = match lifecycle {
                Some("draft" | zh_cn::STATUS_DRAFT | "To be configured") => {
                    json!("draft")
                }
                Some("ready" | "Configured") => json!("ready"),
                Some("archived" | "Archived") => json!("archived"),
                _ => Value::Null,
            };
            remove(&mut v, "status");
        }
        if kind == "policy" {
            remove(&mut v, "status");
        }
        if kind == "workflow_definition" {
            v["versionNumber"] = v["revision"].clone();
        }
        let revision = if kind == "workflow_definition" {
            1
        } else {
            value["revision"].as_i64().unwrap_or(1)
        };
        anyhow::ensure!(
            revision >= if kind == "assistant_session" { 0 } else { 1 },
            "Invalid revision"
        );
        if kind != "dataset_tombstone" {
            remove(&mut v, "id");
        }
        if kind == "assistant_session" {
            remove(&mut v, "centerId");
        }
        remove(&mut v, "createdAt");
        remove(&mut v, "updatedAt");
        remove(&mut v, "revision");
        let mut cols = vec![
            "id",
            "kind",
            "center_id",
            "external_key",
            "created_at",
            "updated_at",
            "revision",
        ];
        let mut vals = vec![
            json!(id),
            json!(kind),
            json!(center),
            json!(external),
            json!(created),
            json!(updated),
            json!(revision),
        ];
        for field in &t.fields {
            let x = remove(&mut v, field.path);
            anyhow::ensure!(
                x.is_null()
                    || if field.integer {
                        x.is_i64() || (field.column == "is_default" && x.is_boolean())
                    } else {
                        x.is_string()
                    },
                "Invalid {}.{}",
                name,
                field.column
            );
            cols.push(field.column);
            vals.push(if x.is_boolean() {
                json!(i64::from(x.as_bool().unwrap()))
            } else {
                x
            });
        }
        cols.push("details_json");
        vals.push(json!(v.to_string()));
        let pg = self.sql("sqlite", "pg") == "pg";
        let ph = |i: usize| {
            if pg {
                format!("${}", i + 1)
            } else {
                "?".into()
            }
        };
        let query = if mode == "update" {
            let assignments = cols
                .iter()
                .enumerate()
                .map(|(i, c)| match *c {
                    "created_at" => format!("created_at=COALESCE(created_at,?{})", i + 1),
                    "external_key" => format!("external_key=COALESCE(?{},external_key)", i + 1),
                    _ => format!("{c}=?{}", i + 1),
                })
                .collect::<Vec<_>>()
                .join(",");
            let q = format!(
                "UPDATE {name} SET {assignments} WHERE id=?1 AND kind=?2 AND center_id=?3 AND (?{} IS NULL OR revision=?{})",
                vals.len() + 1,
                vals.len() + 1
            );
            vals.push(json!(expected));
            if pg { q.replace('?', "$") } else { q }
        } else {
            let mut q = format!(
                "INSERT INTO {name}({}) VALUES({})",
                cols.join(","),
                (0..cols.len()).map(ph).collect::<Vec<_>>().join(",")
            );
            if mode == "ignore" {
                q.push_str(" ON CONFLICT(id) DO NOTHING");
            }
            if mode == "upsert" {
                q.push_str(" ON CONFLICT(id) DO UPDATE SET ");
                q.push_str(
                    &cols
                        .iter()
                        .filter(|c| {
                            !["id", "kind", "center_id", "created_at", "external_key"].contains(c)
                        })
                        .map(|c| format!("{c}=excluded.{c}"))
                        .collect::<Vec<_>>()
                        .join(","),
                );
            }
            q
        };
        let mut q = sqlx::query(&query);
        for (i, x) in vals.iter().enumerate() {
            let integer = cols.get(i).is_some_and(|c| {
                *c == "revision" || t.fields.iter().any(|f| f.column == *c && f.integer)
            }) || i >= cols.len();
            q = if integer {
                q.bind(x.as_i64())
            } else {
                q.bind(x.as_str())
            };
        }
        Ok(q.execute(&mut **tx).await?.rows_affected())
    }
    pub(crate) async fn write_record(
        &self,
        kind: &str,
        center: &str,
        id: &str,
        external: Option<&str>,
        v: &Value,
        mode: &str,
        expected: Option<i64>,
    ) -> anyhow::Result<u64> {
        let mut tx = self.pool.begin().await?;
        let n = self
            .write_record_tx(&mut tx, kind, center, id, external, v, mode, expected, None)
            .await?;
        tx.commit().await?;
        Ok(n)
    }
    pub(crate) async fn structured_cas_tx(
        &self,
        tx: &mut Transaction<'_, Any>,
        kind: &str,
        center: &str,
        previous: &Value,
        next: &Value,
    ) -> anyhow::Result<bool> {
        let scope: Option<String> = sqlx::query_scalar(self.sql(
            "SELECT center_id FROM entity_records WHERE id=? AND kind=?",
            "SELECT center_id FROM entity_records WHERE id=$1 AND kind=$2",
        ))
        .bind(previous["id"].as_str())
        .bind(kind)
        .fetch_optional(&mut **tx)
        .await?;
        let center = scope.as_deref().unwrap_or(center);
        let revision = previous["revision"].as_i64().unwrap_or(1);
        let mut next = next.clone();
        next["revision"] = json!(revision + 1);
        Ok(self
            .write_record_tx(
                tx,
                kind,
                center,
                previous["id"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Missing ID"))?,
                None,
                &next,
                "update",
                Some(revision),
                None,
            )
            .await?
            == 1)
    }
    pub(crate) async fn migrate_structured_schema(&self) -> anyhow::Result<()> {
        if self.has_structured_schema().await? {
            return Ok(());
        }
        let pg = self.sql("sqlite", "pg") == "pg";
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query("SELECT * FROM entity_records ORDER BY kind,center_id,id")
            .fetch_all(&mut *tx)
            .await?;
        // Full before-images include retired records and timestamp/derived-field discrepancies.
        let mut before = vec![];
        for r in &rows {
            before.push(json!({"id":r.try_get::<String,_>("id")?,"kind":r.try_get::<String,_>("kind")?,"center_id":r.try_get::<String,_>("center_id")?,"external_key":r.try_get::<Option<String>,_>("external_key")?,"payload_json":r.try_get::<String,_>("payload_json")?,"created_at":r.try_get::<String,_>("created_at")?,"updated_at":r.try_get::<String,_>("updated_at")?}));
        }
        let raw = serde_json::to_vec(&before)?;
        use sha2::{Digest, Sha256};
        let digest = format!("{:x}", Sha256::digest(&raw));
        let dir = std::env::var_os("OPENPHYSICALAI_SCHEMA_ARCHIVE_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("var/backups/schema-v2"));
        let path = dir.join(format!("records-{digest}.json"));
        crate::local_files::publish(&path, &raw)?;
        anyhow::ensure!(std::fs::read(&path)? == raw, "Archive verification failed");
        let restored: Vec<Value> = serde_json::from_slice(&std::fs::read(&path)?)?;
        anyhow::ensure!(restored == before, "Archive restoration failed");
        sqlx::query("DROP VIEW entity_records")
            .execute(&mut *tx)
            .await?;
        for (name, _) in crate::business_store::SCOPES {
            sqlx::query(&format!("ALTER TABLE {name} RENAME TO old_v1_{name}"))
                .execute(&mut *tx)
                .await?;
        }
        for t in tables() {
            let valid = if pg {
                "jsonb_typeof(details_json::jsonb)='object'"
            } else {
                "json_valid(details_json) AND json_type(details_json)='object'"
            };
            let extras = t
                .fields
                .iter()
                .map(|f| {
                    format!(
                        ",{} {}",
                        f.column,
                        if f.integer { "BIGINT" } else { "TEXT" }
                    )
                })
                .collect::<String>();
            let mut checks = String::new();
            for f in &t.fields {
                let absent = if pg {
                    format!(
                        "details_json::jsonb #> '{{{}}}' IS NULL",
                        f.path.replace('.', ",")
                    )
                } else {
                    format!("json_type(details_json,'$.{}') IS NULL", f.path)
                };
                checks.push_str(&format!(",CHECK({absent})"));
            }
            for path in ["createdAt", "updatedAt", "revision"].into_iter().chain(
                if t.name == "dataset_records" {
                    None
                } else {
                    Some("id")
                },
            ) {
                checks.push_str(&format!(
                    ",CHECK({})",
                    if pg {
                        format!("NOT (details_json::jsonb ? '{path}')")
                    } else {
                        format!("json_type(details_json,'$.{path}') IS NULL")
                    }
                ));
            }
            if t.name == "task_runs" {
                checks.push_str(",CHECK(status IS NULL OR status IN ('queued','created','blocked','submitting','submitted','running','cancelling','unknown','completed','succeeded','failed','cancelled','not_submitted')),CHECK(progress IS NULL OR progress BETWEEN 0 AND 100),CHECK(attempt IS NULL OR attempt>=0)");
            }
            if !pg {
                checks.push_str(",CHECK(typeof(revision)='integer')");
                for f in &t.fields {
                    if f.integer {
                        checks.push_str(&format!(
                            ",CHECK({0} IS NULL OR typeof({0})='integer')",
                            f.column
                        ));
                    }
                }
            }
            let forbidden: &[&str] = if t.name.ends_with("_definitions") {
                &[
                    "status",
                    "runId",
                    "plannedOutput",
                    "outputUri",
                    "storageBackendId",
                    "outputPolicyId",
                    "checkpointUri",
                    "reportUri",
                ]
            } else if t.name == "assistant_sessions" {
                &["centerId"]
            } else if t.name == "policy_versions" {
                &["status"]
            } else {
                &[]
            };
            for path in forbidden {
                checks.push_str(&format!(
                    ",CHECK({})",
                    if pg {
                        format!("NOT (details_json::jsonb ? '{path}')")
                    } else {
                        format!("json_type(details_json,'$.{path}') IS NULL")
                    }
                ));
            }
            if t.name.ends_with("_definitions") {
                checks.push_str(
                    ",CHECK(lifecycle IS NULL OR lifecycle IN ('draft','ready','archived'))",
                );
            }
            if t.name == "workflows" {
                checks.push_str(",CHECK(version_number IS NULL OR version_number>=1),CHECK(source_draft_revision IS NULL OR source_draft_revision>=1),CHECK(kind='workflow_definition' OR version_number IS NULL)");
            }
            if t.name == "dataset_records" {
                checks.push_str(",CHECK(kind='dataset_tombstone' OR deleted_at IS NULL),CHECK(kind='dataset_tombstone' OR subject_id IS NULL)");
            }
            if t.name == "storage_backends" {
                checks.push_str(",CHECK(is_default IS NULL OR is_default IN (0,1))");
            }
            let ddl = format!(
                "CREATE TABLE {}(id TEXT NOT NULL PRIMARY KEY,kind TEXT NOT NULL,center_id TEXT NOT NULL,external_key TEXT UNIQUE,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,revision BIGINT NOT NULL CHECK(revision>=0 AND (revision>=1 OR kind='assistant_session')),details_json TEXT NOT NULL CHECK({valid}){extras},CHECK({}){checks})",
                t.name, t.scope
            );
            sqlx::query(&ddl).execute(&mut *tx).await?;
        }
        sqlx::query("CREATE TABLE activity_log(id TEXT NOT NULL PRIMARY KEY,domain TEXT NOT NULL,title TEXT NOT NULL,tone TEXT NOT NULL,created_at TEXT NOT NULL)").execute(&mut *tx).await?;
        for r in &before {
            let kind = r["kind"].as_str().unwrap();
            let center = r["center_id"].as_str().unwrap();
            if crate::business_store::owner(kind, center)? == "metadata_archives" {
                continue;
            }
            let v: Value = serde_json::from_str(r["payload_json"].as_str().unwrap())?;
            self.write_record_tx(
                &mut tx,
                kind,
                center,
                r["id"].as_str().unwrap(),
                r["external_key"].as_str(),
                &v,
                "insert",
                None,
                Some((
                    r["created_at"].as_str().unwrap(),
                    r["updated_at"].as_str().unwrap(),
                )),
            )
            .await?;
        }
        for (name, _) in crate::business_store::SCOPES {
            sqlx::query(&format!("DROP TABLE old_v1_{name}"))
                .execute(&mut *tx)
                .await?;
        }
        // Assets retain their canonical API shape while the backend reference moves out of metadata.
        sqlx::query("ALTER TABLE asset_versions ADD COLUMN storage_backend_id TEXT")
            .execute(&mut *tx)
            .await?;
        sqlx::query(self.sql("UPDATE asset_versions SET storage_backend_id=json_extract(metadata_json,'$.source.storageBackendId'),metadata_json=json_remove(metadata_json,'$.source.storageBackendId')","UPDATE asset_versions SET storage_backend_id=metadata_json::jsonb #>> '{source,storageBackendId}',metadata_json=(metadata_json::jsonb #- '{source,storageBackendId}')::text")).execute(&mut *tx).await?;
        if pg {
            sqlx::query("ALTER TABLE asset_versions ADD CONSTRAINT asset_backend_single_authority CHECK(metadata_json::jsonb #> '{source,storageBackendId}' IS NULL)").execute(&mut *tx).await?;
        } else {
            for action in ["INSERT", "UPDATE"] {
                sqlx::query(&format!("CREATE TRIGGER asset_backend_single_authority_{} BEFORE {action} ON asset_versions WHEN json_type(NEW.metadata_json,'$.source.storageBackendId') IS NOT NULL BEGIN SELECT RAISE(ABORT,'storageBackendId must be stored in its column'); END",action.to_lowercase())).execute(&mut *tx).await?;
            }
        }
        let mut union = vec![];
        for t in tables() {
            let mut nodes = BTreeMap::new();
            nodes.insert("id".into(), "id".into());
            nodes.insert("createdAt".into(), "created_at".into());
            nodes.insert("updatedAt".into(), "updated_at".into());
            nodes.insert(
                "revision".into(),
                if t.name == "workflows" {
                    "CASE WHEN kind='workflow_definition' THEN version_number ELSE revision END"
                        .into()
                } else {
                    "revision".into()
                },
            );
            for f in &t.fields {
                if f.column == "version_number" {
                    continue;
                }
                nodes.insert(f.path.into(),if f.column=="is_default"{if pg{"(is_default=1)".into()}else{"json(CASE is_default WHEN 1 THEN 'true' WHEN 0 THEN 'false' ELSE 'null' END)".into()}}else{f.column.into()});
            }
            if t.name == "dataset_records" {
                nodes.insert(
                    "id".into(),
                    "CASE WHEN kind='dataset_tombstone' THEN subject_id ELSE id END".into(),
                );
            }
            if t.name == "assistant_sessions" {
                nodes.insert("centerId".into(), "center_id".into());
            }
            let projection = json_projection("details_json", &nodes, pg);
            sqlx::query(&format!("CREATE VIEW v2_{}_records AS SELECT id,kind,center_id,external_key,({projection}){} AS payload_json,created_at,updated_at FROM {}",t.name,if pg{"::text"}else{""},t.name)).execute(&mut *tx).await?;
            union.push(format!("SELECT * FROM v2_{}_records", t.name));
            sqlx::query(&format!(
                "CREATE INDEX idx_v2_{}_updated ON {}(center_id,updated_at,id)",
                t.name, t.name
            ))
            .execute(&mut *tx)
            .await?;
        }
        let activity = if pg {
            "jsonb_build_object('id',id,'centerId',domain,'title',title,'tone',tone,'createdAt',created_at)::text"
        } else {
            "json_object('id',id,'centerId',domain,'title',title,'tone',tone,'createdAt',created_at)"
        };
        sqlx::query(&format!("CREATE VIEW v2_activity_log_records AS SELECT id,'activity' AS kind,domain AS center_id,CAST(NULL AS TEXT) AS external_key,{activity} AS payload_json,created_at,created_at AS updated_at FROM activity_log")).execute(&mut *tx).await?;
        union.push("SELECT * FROM v2_activity_log_records".into());
        sqlx::query(&format!(
            "CREATE VIEW entity_records AS {}",
            union.join(" UNION ALL ")
        ))
        .execute(&mut *tx)
        .await?;
        for ddl in [
            "CREATE UNIQUE INDEX idx_single_default_storage ON storage_backends(is_default) WHERE is_default=1",
            "CREATE INDEX idx_run_poll ON task_runs(kind,status,next_poll_at)",
            "CREATE INDEX idx_run_definition ON task_runs(definition_id,created_at)",
            "CREATE INDEX idx_run_parent ON task_runs(parent_run_id,node_key)",
            "CREATE INDEX idx_run_dataset ON task_runs(dataset_id)",
            "CREATE INDEX idx_run_source ON task_runs(source_dataset_id)",
            "CREATE INDEX idx_run_output ON task_runs(output_dataset_id)",
            "CREATE INDEX idx_workflow_run_source ON task_runs(workflow_source_id,updated_at)",
            "CREATE INDEX idx_dataset_parent ON dataset_records(parent_dataset_id)",
            "CREATE INDEX idx_dataset_record_subject ON dataset_records(dataset_ref,kind)",
            "CREATE UNIQUE INDEX idx_workflow_version ON workflows(logical_id,version_number) WHERE kind='workflow_definition'",
            "CREATE UNIQUE INDEX idx_workflow_draft_version ON workflows(draft_id,source_draft_revision) WHERE kind='workflow_definition' AND draft_id IS NOT NULL",
            "CREATE INDEX idx_activity_domain ON activity_log(domain,created_at)",
        ] {
            sqlx::query(ddl).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

impl MetadataRepository {
    pub(crate) async fn ensure_unambiguous_id(&self, id: &str) -> anyhow::Result<()> {
        let sql = self.sql(
            "SELECT COUNT(*) FROM entity_records WHERE id=?",
            "SELECT COUNT(*) FROM entity_records WHERE id=$1",
        );
        let count: i64 = sqlx::query_scalar(sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
        anyhow::ensure!(
            count <= 1,
            "Ambiguous record ID; use a module-scoped lookup"
        );
        Ok(())
    }
    pub(crate) async fn project_execution(
        &self,
        kind: &str,
        center: &str,
        mut v: Value,
    ) -> anyhow::Result<Value> {
        if !self.structured {
            return Ok(v);
        }
        if kind == "item" && matches!(center, "simulation" | "training" | "evaluation") {
            v["status"] = match v["definitionLifecycle"].as_str() {
                Some("draft") => json!(zh_cn::STATUS_DRAFT),
                Some("ready") => json!("Configured"),
                Some("archived") => json!("Archived"),
                _ => Value::Null,
            };
            let sql=self.sql("SELECT payload_json FROM v2_task_runs_records WHERE id IN (SELECT id FROM task_runs WHERE definition_id=? AND center_id=? ORDER BY created_at DESC,id DESC LIMIT 1)","SELECT payload_json FROM v2_task_runs_records WHERE id IN (SELECT id FROM task_runs WHERE definition_id=$1 AND center_id=$2 ORDER BY created_at DESC,id DESC LIMIT 1)");
            let raw: Option<String> = sqlx::query_scalar(sql)
                .bind(v["id"].as_str())
                .bind(center)
                .fetch_optional(&self.pool)
                .await?;
            if let Some(raw) = raw {
                let r: Value = serde_json::from_str(&raw)?;
                v["runId"] = r["id"].clone();
                v["status"] = json!(match r["status"].as_str().unwrap_or("") {
                    "completed" | "succeeded" => zh_cn::STATUS_COMPLETED,
                    "cancelled" => zh_cn::STATUS_CANCELLED,
                    "failed" => "Failed",
                    "running" => zh_cn::STATUS_RUNNING,
                    _ => zh_cn::STATUS_QUEUED,
                });
                for key in ["outputUri", "storageBackendId"] {
                    v[key] = r[key].clone();
                }
                if r["config"]["definitionRef"]["revision"] == v["revision"] {
                    if let Some(validation) = r.pointer("/execution/definitionValidation") {
                        v["validation"] = validation.clone();
                    }
                }
                if let Some(planned) = r.pointer("/config/plannedOutput") {
                    v["plannedOutput"] = planned.clone();
                }
                if center == "evaluation" {
                    v["reportUri"] = json!(format!(
                        "{}/report.json",
                        r["outputUri"].as_str().unwrap_or("").trim_end_matches('/')
                    ));
                }
                if center == "training" {
                    let raw:Option<String>=sqlx::query_scalar(self.sql("SELECT payload_json FROM v2_policy_versions_records WHERE id IN (SELECT id FROM policy_versions WHERE producer_run_id=? LIMIT 1)","SELECT payload_json FROM v2_policy_versions_records WHERE id IN (SELECT id FROM policy_versions WHERE producer_run_id=$1 LIMIT 1)")).bind(r["id"].as_str()).fetch_optional(&self.pool).await?;
                    if let Some(raw) = raw {
                        let p: Value = serde_json::from_str(&raw)?;
                        v["outputPolicyId"] = p["id"].clone();
                        v["checkpointUri"] = p["checkpointUri"].clone();
                    }
                }
            }
            return Ok(crate::entity_model::projected(kind, center, v));
        }
        if kind == "policy" {
            let status: Option<String> = sqlx::query_scalar(self.sql(
                "SELECT status FROM task_runs WHERE id=?",
                "SELECT status FROM task_runs WHERE id=$1",
            ))
            .bind(v["trainingRunId"].as_str())
            .fetch_optional(&self.pool)
            .await?
            .flatten();
            v["status"] = json!(match status.as_deref() {
                Some("completed" | "succeeded") => "Training complete.",
                Some("failed") => "Training failure",
                Some("cancelled") => zh_cn::STATUS_CANCELLED,
                Some("running") => "Training",
                _ => zh_cn::STATUS_AWAITING_TRAINING,
            });
        }
        Ok(v)
    }
}

impl MetadataRepository {
    pub(crate) async fn replace_entity_view(
        &self,
        tx: &mut Transaction<'_, Any>,
        excluded: &[&str],
    ) -> anyhow::Result<()> {
        sqlx::query("DROP VIEW entity_records")
            .execute(&mut **tx)
            .await?;
        let mut union = tables()
            .iter()
            .filter(|t| !excluded.contains(&t.name))
            .map(|t| format!("SELECT * FROM v2_{}_records", t.name))
            .collect::<Vec<_>>();
        union.push("SELECT * FROM v2_activity_log_records".into());
        sqlx::query(&format!(
            "CREATE VIEW entity_records AS {}",
            union.join(" UNION ALL ")
        ))
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}
