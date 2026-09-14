//! Built-in Agent conversation journal. The platform supplies validated business bindings
//! and a planner, while the Agent owns recovery, turn history, and request replay.
use crate::{
    ApiError,
    local_files::{entries, publish, storage_root},
    module_files,
    repository::MetadataRepository,
};
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::{
    collections::BTreeSet,
    fs,
    future::Future,
    io::ErrorKind,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MARKER: &str = ".agent-sessions-v1";
const MAX_TURNS: usize = 60;

pub struct AssistantAgent {
    root: PathBuf,
    temporary: bool,
}

impl Drop for AssistantAgent {
    fn drop(&mut self) {
        if self.temporary {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionCard {
    id: String,
    center_id: String,
    title: String,
    revision: u64,
    updated_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnCard {
    message: String,
    created_at: String,
}

#[derive(Serialize, Deserialize)]
struct ImportedSession {
    id: String,
    center: String,
    sha256: String,
}

fn load<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes).with_context(|| {
            format!("Cannot read Agent record {}", path.display())
        })?)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn encoded(value: &str) -> String {
    hex::encode(value.as_bytes())
}

fn decoded(name: &std::ffi::OsStr) -> Result<String> {
    Ok(String::from_utf8(hex::decode(
        name.to_string_lossy().as_ref(),
    )?)?)
}

fn digest(value: &Value) -> String {
    hex::encode(Sha256::digest(value.to_string().as_bytes()))
}

fn turn_path(dir: &Path, revision: u64) -> PathBuf {
    dir.join(format!("turn-{revision:020}.json"))
}

fn turn_revisions(dir: &Path, baseline: u64) -> Result<Vec<u64>> {
    let mut revisions = Vec::new();
    for entry in entries(dir)? {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if let Some(number) = name
            .strip_prefix("turn-")
            .and_then(|s| s.strip_suffix(".json"))
        {
            ensure!(number.len() == 20, "Invalid Agent turn filename");
            revisions.push(number.parse::<u64>()?);
        }
    }
    revisions.sort_unstable();
    for (actual, offset) in revisions.iter().zip(1..) {
        ensure!(
            Some(*actual) == baseline.checked_add(offset),
            "Agent turn journal has a gap"
        );
    }
    Ok(revisions)
}

fn same_request(session: &Value, key: &str, hash: &str) -> Result<Option<Value>, ApiError> {
    let turns = session["turns"]
        .as_array()
        .context("Invalid Agent session history")?;
    if let Some(turn) = turns.iter().find(|turn| turn["requestId"] == key) {
        if turn["requestHash"] != hash {
            return Err(ApiError::conflict(
                "ReQistID has been used for another message",
            ));
        }
        return Ok(Some(
            json!({"answer":turn["answer"],"session":session,"replayed":true}),
        ));
    }
    Ok(None)
}

impl AssistantAgent {
    pub fn open(database_url: &str) -> Result<Self> {
        let (root, temporary) =
            storage_root(database_url, "OPENPHYSICALAI_AGENT_SESSIONS_DIR", "agent")?;
        Ok(Self { root, temporary })
    }

    pub(crate) fn initialize_empty(&self) -> Result<()> {
        crate::local_files::initialize_empty(&self.root, MARKER)
    }

    fn center_dir(&self, center: &str) -> PathBuf {
        self.root.join("threads").join(encoded(center))
    }

    fn thread(&self, center: &str, id: &str) -> PathBuf {
        self.center_dir(center).join(encoded(id))
    }

    fn baseline(&self, center: &str, id: &str) -> Result<Option<Value>> {
        let value: Option<Value> = load(&self.thread(center, id).join("session.json"))?;
        if let Some(session) = &value {
            ensure!(
                session["id"] == id
                    && session["centerId"] == center
                    && session["revision"].is_u64()
                    && session["turns"].is_array(),
                "Invalid Agent session identity or history"
            );
        }
        Ok(value)
    }

    fn store_baseline(&self, session: &Value) -> Result<bool> {
        let center = session["centerId"]
            .as_str()
            .context("Missing Agent session center")?;
        let id = session["id"].as_str().context("Missing Agent session ID")?;
        publish(
            &self.thread(center, id).join("session.json"),
            &serde_json::to_vec(session)?,
        )
    }

    pub fn create(&self, center: &str) -> Result<Value> {
        let now = Utc::now().to_rfc3339();
        let id = format!("session-{}", Uuid::new_v4());
        let session = json!({"id":id,"centerId":center,"title":"New conversation","revision":0,
            "context":{"references":[]},"turns":[],"createdAt":now,"updatedAt":now});
        ensure!(
            self.store_baseline(&session)?,
            "Agent session ID already exists"
        );
        Ok(session)
    }

    pub fn list(&self, center: &str, offset: usize, limit: usize) -> Result<Value> {
        let mut cards = Vec::new();
        for dir in entries(&self.center_dir(center))? {
            if !dir.file_type()?.is_dir() {
                continue;
            }
            let path = dir.path();
            let Some(mut card) = load::<SessionCard>(&path.join("session.json"))? else {
                continue;
            };
            ensure!(
                card.center_id == center && encoded(&card.id) == dir.file_name().to_string_lossy(),
                "Invalid Agent session card identity"
            );
            let revisions = turn_revisions(&path, card.revision)?;
            if let Some(latest) = revisions.last() {
                if card.revision == 0 {
                    let first: TurnCard =
                        load(&turn_path(&path, 1))?.context("Missing first Agent turn")?;
                    card.title = first.message.chars().take(40).collect();
                }
                let last: TurnCard =
                    load(&turn_path(&path, *latest))?.context("Missing latest Agent turn")?;
                card.updated_at = last.created_at;
                card.revision = *latest;
            }
            cards.push(card);
        }
        cards.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(serde_json::to_value(
            cards
                .into_iter()
                .skip(offset)
                .take(limit)
                .collect::<Vec<_>>(),
        )?)
    }

    pub fn resume(&self, center: &str, id: &str) -> Result<Option<Value>> {
        let Some(mut session) = self.baseline(center, id)? else {
            return Ok(None);
        };
        let dir = self.thread(center, id);
        let baseline = session["revision"]
            .as_u64()
            .context("Missing Agent session revision")?;
        for revision in turn_revisions(&dir, baseline)? {
            let turn: Value = load(&turn_path(&dir, revision))?.context("Missing Agent turn")?;
            ensure!(
                turn["context"].is_object()
                    && turn["createdAt"].is_string()
                    && turn["message"].is_string(),
                "Invalid Agent turn"
            );
            if session["turns"].as_array().unwrap().is_empty() {
                session["title"] = json!(
                    turn["message"]
                        .as_str()
                        .unwrap()
                        .chars()
                        .take(40)
                        .collect::<String>()
                );
            }
            session["revision"] = json!(revision);
            session["context"] = turn["context"].clone();
            session["updatedAt"] = turn["createdAt"].clone();
            session["turns"].as_array_mut().unwrap().push(turn);
        }
        Ok(Some(session))
    }

    pub async fn send<F>(
        &self,
        center: &str,
        id: &str,
        body: Value,
        plan: impl FnOnce(Value) -> F,
    ) -> Result<Value, ApiError>
    where
        F: Future<Output = Result<(Value, Value), ApiError>>,
    {
        let session = self
            .resume(center, id)?
            .ok_or_else(|| ApiError::not_found("Session under this module does not exist"))?;
        let key = body["requestId"]
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 100)
            .ok_or_else(|| {
                ApiError::bad_request("required to fill Id and not exceed 100 characters")
            })?;
        let hash = digest(&body);
        if let Some(replay) = same_request(&session, key, &hash)? {
            return Ok(replay);
        }
        let revision = session["revision"]
            .as_u64()
            .context("Invalid Agent revision")?;
        if body["expectedRevision"].as_u64() != Some(revision) {
            return Err(ApiError::conflict(
                "Session updated, please reload and send; no operations performed",
            ));
        }
        let turns = session["turns"].as_array().unwrap();
        if turns.len() >= MAX_TURNS {
            return Err(ApiError::conflict(
                "This session has reached 60 rounds, please create a new session; history remains",
            ));
        }
        let message = body["message"].as_str().unwrap_or_default().trim();
        if message.is_empty() || message.chars().count() > 8000 {
            return Err(ApiError::bad_request("Message needs 1-8000 characters"));
        }

        // Only the Agent's own transcript supplies preceding messages and proposals.
        let history: Vec<_> = turns
            .iter()
            .skip(turns.len().saturating_sub(6))
            .map(|turn| {
                json!({"message":turn["message"],"answer":{"summary":turn["answer"]["summary"],
                "workflowProposal":turn["answer"]["workflowProposal"]}})
            })
            .collect();
        let context = body.get("context").unwrap_or(&session["context"]);
        let (answer, binding) =
            plan(json!({"message":message,"context":context,"history":history})).await?;
        let turn = json!({"requestId":key,"requestHash":hash,"message":message,"context":binding,
            "answer":answer,"createdAt":Utc::now().to_rfc3339()});
        let next = revision.checked_add(1).context("Agent revision overflow")?;
        let path = turn_path(&self.thread(center, id), next);
        let installed = publish(
            &path,
            &serde_json::to_vec(&turn).map_err(anyhow::Error::from)?,
        )?;
        let current = self
            .resume(center, id)?
            .context("Agent session disappeared")?;
        if !installed {
            if let Some(replay) = same_request(&current, key, &hash)? {
                return Ok(replay);
            }
            return Err(ApiError::conflict(
                "Another message saved first, please reload the session; no operation performed",
            ));
        }
        Ok(json!({"answer":answer,"session":current,"replayed":false}))
    }
}

impl MetadataRepository {
    pub(crate) async fn move_agent_sessions(&self, agent: &AssistantAgent) -> Result<()> {
        let exists: i64 = sqlx::query_scalar(self.sql(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='assistant_sessions'",
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema=current_schema() AND table_name='assistant_sessions'",
        )).fetch_one(&self.pool).await?;
        let marker = agent.root.join(MARKER);
        if exists == 0 {
            let imports: Vec<ImportedSession> = load(&marker)?.with_context(|| {
                format!(
                    "Restore the Agent directory paired with this database ({})",
                    agent.root.display()
                )
            })?;
            for record in imports {
                let base = agent
                    .baseline(&record.center, &record.id)?
                    .context("Imported Agent session missing")?;
                ensure!(
                    digest(&base) == record.sha256,
                    "Imported Agent session digest mismatch"
                );
            }
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query(
            "SELECT id,center_id,payload_json FROM v2_assistant_sessions_records ORDER BY id",
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut imports = Vec::with_capacity(rows.len());
        for row in rows {
            let center: String = row.try_get("center_id")?;
            let id: String = row.try_get("id")?;
            let session: Value = serde_json::from_str(row.try_get("payload_json")?)?;
            ensure!(
                session["id"] == id && session["centerId"] == center,
                "SQL session identity mismatch"
            );
            agent.store_baseline(&session)?;
            ensure!(
                agent.resume(&center, &id)?.as_ref() == Some(&session),
                "Agent session differs from SQL migration input: {center}/{id}"
            );
            imports.push(ImportedSession {
                id,
                center,
                sha256: digest(&session),
            });
        }
        let mut actual = BTreeSet::new();
        for center in entries(&agent.root.join("threads"))? {
            if !center.file_type()?.is_dir() {
                continue;
            }
            let name = decoded(&center.file_name())?;
            for session in entries(&center.path())? {
                if session.file_type()?.is_dir() && session.path().join("session.json").is_file() {
                    actual.insert((name.clone(), decoded(&session.file_name())?));
                }
            }
        }
        ensure!(
            actual
                == imports
                    .iter()
                    .map(|r| (r.center.clone(), r.id.clone()))
                    .collect(),
            "Unexpected sessions in Agent migration directory"
        );
        let manifest = serde_json::to_vec_pretty(&imports)?;
        let _ = publish(&marker, &manifest)?;
        ensure!(
            fs::read(&marker)? == manifest,
            "Agent migration manifest does not match SQL input"
        );

        let mut excluded = module_files::TABLES.to_vec();
        excluded.extend(["data_sources", "assistant_sessions"]);
        self.replace_entity_view(&mut tx, &excluded).await?;
        sqlx::query("DROP VIEW v2_assistant_sessions_records")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DROP TABLE assistant_sessions")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module_files::ModuleFiles;

    #[tokio::test]
    async fn conflicting_import_keeps_sql_and_resume_preserves_original_payload() {
        let mut repo = MetadataRepository::connect_business_v1("sqlite::memory:", false)
            .await
            .unwrap();
        let session = json!({
            "id":"old-session","centerId":"data","title":"Legacy","revision":1,
            "context":{"references":[],"workflowDraftId":"old-draft"},
            "turns":[{"requestId":"old-request","message":"old","answer":{"summary":"old"},
                "context":{"references":[],"workflowDraftId":"old-draft"},"createdAt":"2026-01-01T00:00:00Z"}],
            "createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z"
        });
        repo.insert("assistant_session", "data", "old-session", None, &session)
            .await
            .unwrap();
        repo.migrate_structured_schema().await.unwrap();
        repo.structured = true;
        repo.retire_data_sources().await.unwrap();
        repo.move_module_files(&ModuleFiles::open("sqlite::memory:").unwrap())
            .await
            .unwrap();

        let wrong = AssistantAgent::open("sqlite::memory:").unwrap();
        let mut other = session.clone();
        other["title"] = json!("Different");
        assert!(wrong.store_baseline(&other).unwrap());
        assert!(repo.move_agent_sessions(&wrong).await.is_err());
        let raw: String = sqlx::query_scalar(
            "SELECT payload_json FROM v2_assistant_sessions_records WHERE id='old-session'",
        )
        .fetch_one(&repo.pool)
        .await
        .unwrap();
        let projected: Value = serde_json::from_str(&raw).unwrap();

        let agent = AssistantAgent::open("sqlite::memory:").unwrap();
        repo.move_agent_sessions(&agent).await.unwrap();
        assert_eq!(
            agent.resume("data", "old-session").unwrap(),
            Some(projected)
        );
        assert!(agent.resume("scenario", "old-session").unwrap().is_none());
        repo.move_agent_sessions(&agent).await.unwrap();
        fs::remove_file(agent.thread("data", "old-session").join("session.json")).unwrap();
        assert!(repo.move_agent_sessions(&agent).await.is_err());
    }
}
