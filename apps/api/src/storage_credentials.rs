//! Local-mode credential storage: opaque references in SQL, private files outside source control.
use super::*;
use std::{io::Write, path::Path as FsPath};

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StorageCredential {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
}

pub(crate) fn read(dir: &FsPath, reference: &str) -> Option<StorageCredential> {
    let id = reference.strip_prefix("managed-storage://")?;
    let id = Uuid::parse_str(id).ok()?;
    let path = dir.join(format!("storage-{id}.json"));
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 16384 {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub(crate) async fn configure(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(mut credential): Json<StorageCredential>,
) -> Result<Json<Value>, ApiError> {
    let mut backend = state
        .repository
        .find(&id)
        .await?
        .filter(|b| {
            b["provider"].is_string()
                && b["bucket"].is_string()
                && id.starts_with("storage-backend-")
        })
        .ok_or_else(|| ApiError::not_found("Backend does not exist"))?;
    credential.access_key_id = credential.access_key_id.trim().into();
    credential.secret_access_key = credential.secret_access_key.trim().into();
    if credential.access_key_id.is_empty()
        || credential.secret_access_key.is_empty()
        || credential.access_key_id.len() > 1024
        || credential.secret_access_key.len() > 4096
        || credential
            .session_token
            .as_ref()
            .is_some_and(|s| s.len() > 8192)
    {
        return Err(ApiError::bad_request(
            "Storage vouchers are empty or beyond limit",
        ));
    }
    std::fs::create_dir_all(&state.credential_dir)
        .map_err(|_| ApiError::internal("Cannot create voucher directory"))?;
    let credential_id = Uuid::new_v4();
    let path = state
        .credential_dir
        .join(format!("storage-{credential_id}.json"));
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&path)
        .map_err(|_| ApiError::internal("Could not close temporary folder: %s"))?;
    let bytes = serde_json::to_vec(&credential)
        .map_err(|_| ApiError::internal("Cannot encode the voucher"))?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| ApiError::internal("Could not close temporary folder:"))?;
    backend["credentialRef"] = json!(format!("managed-storage://{credential_id}"));
    backend["updatedAt"] = json!(Utc::now().to_rfc3339());
    backend["status"] = json!("unchecked");
    sync_storage_resource_profile(&mut backend);
    if let Err(error) = state.repository.update(&id, &backend).await {
        let _ = std::fs::remove_file(path);
        return Err(error.into());
    }
    Ok(Json(
        json!({"storageBackendId":id,"credentialRef":backend["credentialRef"],"stored":true,"contentReturned":false,"verified":false}),
    ))
}
