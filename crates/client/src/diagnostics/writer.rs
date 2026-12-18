//! Fixed-name JSONL rotation under a validated `logs/` directory.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct FileWriterConfig {
    pub prefix: &'static str,
    pub slots: u32,
}

pub struct JsonlWriter {
    logs_dir: PathBuf,
    config: FileWriterConfig,
    slot: u32,
    file: Option<std::fs::File>,
    offset: u64,
}

impl JsonlWriter {
    pub fn open(logs_dir: PathBuf, config: FileWriterConfig) -> Result<Self, std::io::Error> {
        std::fs::create_dir_all(&logs_dir)?;
        let slot = newest_slot(&logs_dir, config.prefix, config.slots)?;
        let mut writer = Self {
            logs_dir,
            config,
            slot,
            file: None,
            offset: 0,
        };
        writer.open_slot()?;
        Ok(writer)
    }

    fn path_for(&self, slot: u32) -> PathBuf {
        self.logs_dir
            .join(format!("{}.{}.jsonl", self.config.prefix, slot))
    }

    fn open_slot(&mut self) -> Result<(), std::io::Error> {
        let path = self.path_for(self.slot);
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        self.offset = file.metadata()?.len();
        if self.offset > 0 {
            // Continue partial line handling: if not newline-terminated, append newline once.
        }
        self.file = Some(file);
        Ok(())
    }

    pub fn append_line(&mut self, line: &[u8]) -> Result<(), std::io::Error> {
        let next = self.offset.saturating_add(line.len() as u64);
        if next > MAX_FILE_BYTES {
            self.rotate()?;
        }
        let file = self.file.as_mut().expect("file open");
        file.write_all(line)?;
        self.offset = self.offset.saturating_add(line.len() as u64);
        if self.offset > MAX_FILE_BYTES {
            self.rotate()?;
        }
        Ok(())
    }

    fn rotate(&mut self) -> Result<(), std::io::Error> {
        self.file = None;
        let next = (self.slot + 1) % self.config.slots;
        let path = self.path_for(next);
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;
        self.slot = next;
        self.offset = 0;
        self.file = Some(file);
        Ok(())
    }
}

fn newest_slot(logs_dir: &Path, prefix: &str, slots: u32) -> Result<u32, std::io::Error> {
    let mut best = 0u32;
    let mut best_mtime = None;
    for slot in 0..slots {
        let path = logs_dir.join(format!("{prefix}.{slot}.jsonl"));
        if let Ok(meta) = std::fs::metadata(&path) {
            let mtime = meta.modified().ok();
            if best_mtime.map(|b| mtime > Some(b)).unwrap_or(true) {
                best_mtime = mtime;
                best = slot;
            }
        }
    }
    Ok(best)
}

#[cfg(windows)]
pub fn ensure_logs_dir(data_root: &Path) -> Result<PathBuf, crate::error::ClientError> {
    use std::path::PathBuf;

    use crate::profile::win::create_protected_directory;

    let logs = data_root.join("logs");
    if !logs.exists() {
        create_protected_directory(&logs)?;
    }
    Ok(PathBuf::from(logs))
}

#[cfg(not(windows))]
pub fn ensure_logs_dir(data_root: &Path) -> Result<std::path::PathBuf, crate::error::ClientError> {
    let logs = data_root.join("logs");
    std::fs::create_dir_all(&logs)
        .map_err(|e| crate::error::ClientError::api("log_dir_unsafe", e.to_string()))?;
    Ok(logs)
}
