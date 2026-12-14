use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use apollo_client::profile;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use apollo_core::{DB_SCHEMA_VERSION, SERVICE_VERSION};

const PROFILE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
pub struct ProfileDocument {
    pub profile_id: Uuid,
    pub owner_sid: String,
    pub profile_schema_version: u32,
}

pub struct ProfileSession {
    pub data_root: PathBuf,
    pub profile_id: Uuid,
    pub owner_sid: String,
    _lock: File,
    pub db: Connection,
}

pub fn prepare_data_root(path: &Path) -> Result<PathBuf> {
    let root = path.to_path_buf();
    if !root.exists() {
        std::fs::create_dir_all(&root).with_context(|| format!("create {}", root.display()))?;
    }
    #[cfg(windows)]
    protect_tree(&root)?;
    profile::validate_profile_root(&root).map_err(|e| anyhow!(e.to_string()))?;
    let runtime = root.join("runtime");
    if !runtime.exists() {
        std::fs::create_dir_all(&runtime)?;
    }
    #[cfg(windows)]
    protect_tree(&runtime)?;
    profile::validate_profile_root(&runtime).map_err(|e| anyhow!(e.to_string()))?;
    Ok(root)
}

pub fn acquire_session(data_root: PathBuf) -> Result<ProfileSession> {
    let lock_path = data_root.join("runtime").join("owner.lock");
    let lock = acquire_owner_lock(&lock_path)?;
    let profile_path = data_root.join("profile.json");
    let db_path = data_root.join("state.sqlite");

    let (profile_id, owner_sid) = if profile_path.exists() {
        load_profile(&profile_path)?
    } else {
        if db_path.exists() {
            bail!("profile_identity_missing");
        }
        init_profile(&profile_path)?
    };

    let db = Connection::open(&db_path).context("open sqlite")?;
    migrate(&db, profile_id)?;

    Ok(ProfileSession {
        data_root,
        profile_id,
        owner_sid,
        _lock: lock,
        db,
    })
}

fn acquire_owner_lock(path: &Path) -> Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(path);
        match file {
            Ok(f) => Ok(f),
            Err(e) if e.raw_os_error() == Some(32) => bail!("profile_locked"),
            Err(e) => Err(e.into()),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        bail!("unsupported platform")
    }
}

fn init_profile(path: &Path) -> Result<(Uuid, String)> {
    #[cfg(windows)]
    let owner_sid = apollo_client::profile::win::current_user_sid_string()?;
    #[cfg(not(windows))]
    let owner_sid = "unknown".to_string();
    let doc = ProfileDocument {
        profile_id: Uuid::new_v4(),
        owner_sid: owner_sid.clone(),
        profile_schema_version: PROFILE_SCHEMA_VERSION,
    };
    let tmp = path.with_extension("tmp");
    write_json_atomic(&tmp, path, &doc)?;
    Ok((doc.profile_id, owner_sid))
}

fn load_profile(path: &Path) -> Result<(Uuid, String)> {
    let bytes = std::fs::read(path)?;
    let doc: ProfileDocument = serde_json::from_slice(&bytes)?;
    #[cfg(windows)]
    {
        let current = apollo_client::profile::win::current_user_sid_string()?;
        if doc.owner_sid != current {
            bail!("profile_owner_mismatch");
        }
    }
    if doc.profile_schema_version != PROFILE_SCHEMA_VERSION {
        bail!("profile_identity_missing");
    }
    Ok((doc.profile_id, doc.owner_sid))
}

fn migrate(db: &Connection, profile_id: Uuid) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )?;
    let stored: Option<String> = db
        .query_row(
            "SELECT value FROM meta WHERE key = 'profile_id'",
            [],
            |row| row.get(0),
        )
        .ok();
    match stored {
        Some(value) => {
            if value != profile_id.to_string() {
                bail!("profile_identity_missing");
            }
        }
        None => {
            db.execute(
                "INSERT INTO meta (key, value) VALUES ('profile_id', ?1)",
                [profile_id.to_string()],
            )?;
        }
    }
    db.execute(
        "INSERT INTO meta (key, value) VALUES ('db_schema_version', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [DB_SCHEMA_VERSION.to_string()],
    )?;
    Ok(())
}

fn write_json_atomic(tmp: &Path, dest: &Path, doc: &ProfileDocument) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(doc)?;
    std::fs::write(tmp, &bytes)?;
    std::fs::rename(tmp, dest)?;
    Ok(())
}

#[cfg(windows)]
fn protect_tree(path: &Path) -> Result<()> {
    let user = std::env::var("USERNAME").context("USERNAME")?;
    let grant = format!("{user}:(OI)(CI)F");
    let status = std::process::Command::new("icacls")
        .arg(path)
        .args(["/inheritance:r", "/grant:r", &grant])
        .status()
        .context("icacls")?;
    if !status.success() {
        bail!("icacls failed");
    }
    Ok(())
}

pub fn service_version() -> &'static str {
    SERVICE_VERSION
}
