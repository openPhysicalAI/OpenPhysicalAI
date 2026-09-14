//! Durable local storage shared by the module registry and the built-in Agent.
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub fn storage_root(database_url: &str, env: &str, suffix: &str) -> Result<(PathBuf, bool)> {
    let temporary = database_url.starts_with("sqlite:") && database_url.contains(":memory:");
    let root = if temporary {
        std::env::temp_dir().join(format!("openphysicalai-{suffix}-{}", Uuid::new_v4()))
    } else if let Some(path) = std::env::var_os(env) {
        let path = PathBuf::from(path);
        ensure!(!path.as_os_str().is_empty(), "{env} requires a directory");
        path
    } else {
        let path = database_url
            .strip_prefix("sqlite:")
            .with_context(|| format!("Set {env} to a dedicated directory for this database"))?;
        let path = path.strip_prefix("//").unwrap_or(path);
        let path = path.split('?').next().unwrap_or_default();
        ensure!(!path.is_empty(), "Missing SQLite database path");
        let path = percent_encoding::percent_decode_str(path).decode_utf8()?;
        PathBuf::from(format!("{path}.{suffix}"))
    };
    Ok((root, temporary))
}

fn ensure_dir(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty() {
        return Ok(());
    }
    if path.is_dir() {
        return Ok(());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure_dir(parent)?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => File::open(parent)?.sync_all()?,
        Err(e) if e.kind() == ErrorKind::AlreadyExists && path.is_dir() => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

// Linking a fully written file publishes the revision atomically and never overwrites it.
pub fn publish(path: &Path, bytes: &[u8]) -> Result<bool> {
    let parent = path.parent().context("Missing configuration directory")?;
    ensure_dir(parent)?;
    let temporary = parent.join(format!(".{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| -> Result<bool> {
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        match fs::hard_link(&temporary, path) {
            Ok(()) => {
                File::open(parent)?.sync_all()?;
                Ok(true)
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e.into()),
        }
    })();
    let _ = fs::remove_file(&temporary);
    result
}

pub(crate) fn initialize_empty(root: &Path, marker: &str) -> Result<()> {
    let path = root.join(marker);
    ensure!(
        entries(root)?.iter().all(|entry| entry.path() == path),
        "New database requires an empty store directory: {}",
        root.display()
    );
    publish(&path, b"[]")?;
    ensure!(
        fs::read(path)? == b"[]",
        "New database cannot reuse an existing store: {}",
        root.display()
    );
    Ok(())
}

pub fn entries(dir: &Path) -> Result<Vec<fs::DirEntry>> {
    match fs::read_dir(dir) {
        Ok(entries) => Ok(entries.collect::<std::io::Result<Vec<_>>>()?),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}
