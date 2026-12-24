use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use apollo_client::profile;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use apollo_core::SERVICE_VERSION;

use crate::runtime::{Clock, SystemClock};
use crate::store::{migrate, StateStore};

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
    // Drop order matters: SQLite must close before the exclusive owner lock is released.
    pub store: StateStore,
    _lock: File,
}

impl Drop for ProfileSession {
    fn drop(&mut self) {
        self.store.close();
    }
}

pub fn prepare_data_root(path: &Path) -> Result<PathBuf> {
    let root = path.to_path_buf();
    let subdirs = ["runtime", "evidence", "artifacts", "staging"];
    #[cfg(windows)]
    {
        if !profile::validate_existing_profile_root(&root)? {
            apollo_client::profile::win::create_protected_directory(&root)
                .map_err(|e| anyhow!(e.to_string()))?;
            profile::validate_profile_root(&root).map_err(|e| anyhow!(e.to_string()))?;
        }
        for sub in subdirs {
            let dir = root.join(sub);
            if !profile::validate_existing_profile_root(&dir)? {
                apollo_client::profile::win::create_protected_directory(&dir)
                    .map_err(|e| anyhow!(e.to_string()))?;
                profile::validate_profile_root(&dir).map_err(|e| anyhow!(e.to_string()))?;
            }
        }
    }
    #[cfg(not(windows))]
    {
        if !root.exists() {
            std::fs::create_dir_all(&root)?;
        }
        for sub in subdirs {
            let dir = root.join(sub);
            if !dir.exists() {
                std::fs::create_dir_all(&dir)?;
            }
        }
    }
    Ok(root)
}

pub fn acquire_session(data_root: PathBuf) -> Result<ProfileSession> {
    acquire_session_with_clock(data_root, Arc::new(SystemClock))
}

pub fn acquire_session_with_clock(
    data_root: PathBuf,
    clock: Arc<dyn Clock>,
) -> Result<ProfileSession> {
    acquire_session_with_probe(data_root, clock, None)
}

/// Acquires the profile and runs startup recovery; `probe` can prove post-dispatch effects gone.
pub fn acquire_session_with_probe(
    data_root: PathBuf,
    clock: Arc<dyn Clock>,
    probe: Option<Arc<dyn crate::execution::EffectProbe>>,
) -> Result<ProfileSession> {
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

    let mut db = Connection::open(&db_path).context("open sqlite")?;
    migrate(&mut db, profile_id)?;
    let store = StateStore::new_with_root_and_clock(db, profile_id, data_root.clone(), clock);
    store.recover_on_startup_with_probe(probe.as_deref())?;
    if let Some(probe) = probe.as_deref() {
        // Later recovery: held effects the adapter can now prove absent release their slots.
        let _ = store.exec_reconcile_unresolved(probe, None);
    }

    Ok(ProfileSession {
        data_root,
        profile_id,
        owner_sid,
        store,
        _lock: lock,
    })
}

fn acquire_owner_lock(path: &Path) -> Result<File> {
    #[cfg(windows)]
    {
        match apollo_client::profile::win::open_protected_owner_lock(path) {
            Ok(file) => Ok(file),
            Err(error) if error.code() == "profile_locked" => bail!("profile_locked"),
            Err(error) => Err(error.into()),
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

fn write_json_atomic(tmp: &Path, dest: &Path, doc: &ProfileDocument) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(doc)?;
    #[cfg(windows)]
    {
        apollo_client::profile::win::write_protected_file(tmp, &bytes)
            .map_err(|e| anyhow!(e.to_string()))?;
        crate::discovery::commit_atomic_file(tmp, dest)
    }
    #[cfg(not(windows))]
    {
        std::fs::write(tmp, &bytes)?;
        std::fs::rename(tmp, dest)?;
        Ok(())
    }
}

pub fn service_version() -> &'static str {
    SERVICE_VERSION
}

/// Writes `profile.json` for `profile_id` and the current Windows account (R1.0a restore).
pub(crate) fn write_profile_document(data_root: &Path, profile_id: Uuid) -> Result<()> {
    #[cfg(windows)]
    let owner_sid = apollo_client::profile::win::current_user_sid_string()?;
    #[cfg(not(windows))]
    let owner_sid = "unknown".to_string();
    let doc = ProfileDocument {
        profile_id,
        owner_sid,
        profile_schema_version: PROFILE_SCHEMA_VERSION,
    };
    let path = data_root.join("profile.json");
    write_json_atomic(&path.with_extension("tmp"), &path, &doc)
}

/// Opens the profile's exclusive owner lock without starting a session (R1.0a restore).
pub(crate) fn lock_profile_root(data_root: &Path) -> Result<File> {
    acquire_owner_lock(&data_root.join("runtime").join("owner.lock"))
}
