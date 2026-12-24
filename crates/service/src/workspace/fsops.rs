//! Filesystem primitives for the FD1.2 workspace: root validation (documents contract 2.5),
//! markers (3.1), the write probe, ACL checks (P2), content-addressed objects and atomic
//! working-file replacement. Every check runs on opened handles; the Win32 calls stay here.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use apollo_core::documents::{CheckReason, MarkerState, UnavailableReason, WorkspaceMarker};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const MARKER_NAME: &str = ".apollo-workspace";
pub const MARKER_FORMAT: &str = "apollo.workspace";
pub const PROBE_PREFIX: &str = ".apollo-probe-";
pub const LAYOUT_DIRS: &[&str] = &[
    ".apollo",
    ".apollo/objects",
    ".apollo/objects/sha256",
    ".apollo/staging",
    "files",
    "files/wiki",
    "files/digest",
    "files/projects",
    "knowledge",
];

/// Normalizes a Windows path to `X:\a\b` with backslashes, no verbatim prefix and no trailing
/// separator (except for a drive root).
pub fn normalize(path: &Path) -> String {
    let mut text = path.to_string_lossy().replace('/', "\\");
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        text = rest.to_string();
    }
    while text.ends_with('\\') && text.len() > 3 {
        text.pop();
    }
    text
}

/// True when `inner` equals `outer` or sits beneath it (case-insensitive, component boundary).
pub fn is_same_or_inside(inner: &str, outer: &str) -> bool {
    let i = inner.to_ascii_lowercase();
    let o = outer.to_ascii_lowercase();
    if i == o {
        return true;
    }
    let prefix = if o.ends_with('\\') {
        o.clone()
    } else {
        format!("{o}\\")
    };
    i.starts_with(&prefix)
}

pub fn overlaps(a: &str, b: &str) -> bool {
    is_same_or_inside(a, b) || is_same_or_inside(b, a)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Lexical rule 1 and rule 3: absolute local drive path, not a drive root.
pub fn classify_lexical(raw: &str) -> Result<String, CheckReason> {
    crate::sources::classify_local_windows_scope_path(raw).map_err(|_| CheckReason::NotLocal)?;
    let norm = normalize(Path::new(raw));
    if norm.len() <= 3 {
        return Err(CheckReason::DriveRoot);
    }
    if norm.split('\\').skip(1).any(|c| c.is_empty() || c == ".") {
        return Err(CheckReason::NotLocal);
    }
    #[cfg(windows)]
    {
        let drive = norm.as_bytes()[0] as char;
        win::drive_is_local(drive).map_err(|_| CheckReason::NotLocal)?;
    }
    Ok(norm)
}

/// The result of opening a candidate root (rules 1 and 2), before the content rules.
#[derive(Debug, Clone)]
pub struct OpenedRoot {
    /// Canonical root: the final path of the root when it exists, otherwise the final path of the
    /// nearest existing ancestor joined with the missing components.
    pub canonical: String,
    pub exists: bool,
    /// Nearest existing directory (the root itself when it exists).
    pub existing_dir: String,
}

/// Rules 1 and 2 on handles: no reparse point on the root or any existing ancestor, and an
/// existing root is a directory.
pub fn open_root(norm: &str) -> Result<OpenedRoot, CheckReason> {
    #[cfg(windows)]
    {
        win::open_root(norm)
    }
    #[cfg(not(windows))]
    {
        let _ = norm;
        Err(CheckReason::NotLocal)
    }
}

/// Rule 7 on an existing root: the owner is the current user and no ACE grants write to a
/// principal other than the current user, `SYSTEM` or `Administrators`.
pub fn acl_safe(root: &str) -> bool {
    #[cfg(windows)]
    {
        win::acl_safe(Path::new(root)).unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        false
    }
}

/// Rule 6: create, write and delete a `CREATE_NEW` probe file.
pub fn probe_writable(dir: &str) -> bool {
    let path = Path::new(dir).join(format!("{PROBE_PREFIX}{}", Uuid::new_v4()));
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path);
    let ok = match created {
        Ok(mut file) => {
            let wrote = file
                .write_all(b"apollo")
                .and_then(|_| file.sync_all())
                .is_ok();
            drop(file);
            let removed = std::fs::remove_file(&path).is_ok();
            wrote && removed
        }
        Err(_) => false,
    };
    if !ok {
        let _ = std::fs::remove_file(&path);
    }
    ok
}

pub fn free_bytes(dir: &str) -> Option<u64> {
    #[cfg(windows)]
    {
        win::free_bytes(Path::new(dir))
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        None
    }
}

/// What a root folder holds, for rule 8 and the check verdict.
#[derive(Debug, Clone)]
pub enum RootContent {
    Absent,
    Empty,
    Marker(WorkspaceMarker),
    /// A marker file that cannot be parsed, or other content without a marker.
    Unrecognized,
}

pub fn read_marker(root: &Path) -> Option<WorkspaceMarker> {
    let path = root.join(MARKER_NAME);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let marker: WorkspaceMarker = serde_json::from_slice(&bytes).ok()?;
    if marker.format != MARKER_FORMAT || marker.format_version != 1 {
        return None;
    }
    if marker.state == MarkerState::Staging && marker.operation_id.is_none() {
        return None;
    }
    Some(marker)
}

pub fn root_content(root: &OpenedRoot) -> RootContent {
    if !root.exists {
        return RootContent::Absent;
    }
    let path = Path::new(&root.canonical);
    let marker_present = std::fs::symlink_metadata(path.join(MARKER_NAME)).is_ok();
    if marker_present {
        return match read_marker(path) {
            Some(marker) => RootContent::Marker(marker),
            None => RootContent::Unrecognized,
        };
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return RootContent::Unrecognized;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(PROBE_PREFIX) {
            continue;
        }
        return RootContent::Unrecognized;
    }
    RootContent::Empty
}

/// True when the folder holds only the marker, probe leftovers and layout folders, with no file
/// inside the layout other than revision objects and staging bytes.
pub fn holds_only_layout(root: &Path) -> bool {
    fn walk(dir: &Path, rel: &str) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let child_rel = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let Ok(ft) = entry.file_type() else {
                return false;
            };
            if ft.is_symlink() {
                return false;
            }
            if rel.is_empty() && (name == MARKER_NAME || name.starts_with(PROBE_PREFIX)) {
                continue;
            }
            if ft.is_dir() {
                if !LAYOUT_DIRS.contains(&child_rel.as_str()) {
                    return false;
                }
                if !walk(&entry.path(), &child_rel) {
                    return false;
                }
            } else {
                return false;
            }
        }
        true
    }
    walk(root, "")
}

/// Creates the root (protected DACL for the current user) when it is absent.
pub fn create_root(root: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        if !Path::new(root).exists() {
            apollo_client::profile::win::create_protected_directory(Path::new(root))
                .map_err(|e| std::io::Error::other(e.to_string()))?;
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::fs::create_dir_all(root)
    }
}

pub fn create_layout(root: &Path) -> std::io::Result<()> {
    for dir in LAYOUT_DIRS {
        let path = root.join(dir.replace('/', "\\"));
        match std::fs::create_dir(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    #[cfg(windows)]
    win::set_hidden(&root.join(".apollo"));
    Ok(())
}

/// Writes `bytes` to a `CREATE_NEW` temporary sibling and replaces `dest` with write-through.
pub fn atomic_replace(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = dest
        .parent()
        .ok_or_else(|| std::io::Error::other("replace target has no parent"))?;
    let tmp = parent.join(format!(".apollo-tmp-{}", Uuid::new_v4()));
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    let result = move_replace(&tmp, dest);
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn move_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        win::move_file(from, to, true)
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(from, to)
    }
}

/// Moves `from` to `to` only when `to` does not exist.
pub fn move_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        win::move_file(from, to, false)
    }
    #[cfg(not(windows))]
    {
        if to.exists() {
            return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
        }
        std::fs::rename(from, to)
    }
}

pub fn write_marker(
    root: &Path,
    workspace_id: Uuid,
    profile_id: Uuid,
    copy_id: Uuid,
    state: MarkerState,
    operation_id: Option<Uuid>,
) -> std::io::Result<()> {
    let marker = WorkspaceMarker {
        format: MARKER_FORMAT.into(),
        format_version: 1,
        workspace_id,
        profile_id,
        copy_id,
        state,
        operation_id,
        written_at: now_rfc3339(),
    };
    let bytes = serde_json::to_vec_pretty(&marker).map_err(std::io::Error::other)?;
    atomic_replace(&root.join(MARKER_NAME), &bytes)
}

/// Rewrites an existing marker with a new state, keeping its identity.
pub fn restate_marker(root: &Path, state: MarkerState) -> std::io::Result<()> {
    let marker = read_marker(root).ok_or_else(|| std::io::Error::other("marker unreadable"))?;
    write_marker(
        root,
        marker.workspace_id,
        marker.profile_id,
        marker.copy_id,
        state,
        marker.operation_id,
    )
}

pub fn object_rel(sha256: &str) -> String {
    format!(".apollo/objects/sha256/{}/{}", &sha256[..2], sha256)
}

pub fn object_path(root: &Path, sha256: &str) -> PathBuf {
    root.join(object_rel(sha256).replace('/', "\\"))
}

/// Reads a revision object and checks its digest. `None` when it is missing or mismatched.
pub fn read_object(root: &Path, sha256: &str) -> Option<Vec<u8>> {
    let path = object_path(root, sha256);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    (sha256_hex(&bytes) == sha256).then_some(bytes)
}

pub fn object_ok(root: &Path, sha256: &str) -> bool {
    let path = object_path(root, sha256);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    hash_file(&path).is_some_and(|d| d == sha256)
}

pub fn hash_file(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// Stages `bytes` under `.apollo/staging/`, checks the digest and places the object without
/// replacing a valid existing object.
pub fn place_object(root: &Path, bytes: &[u8]) -> std::io::Result<String> {
    let sha = sha256_hex(bytes);
    let dest = object_path(root, &sha);
    if object_ok(root, &sha) {
        return Ok(sha);
    }
    let staging = root.join(".apollo\\staging");
    std::fs::create_dir_all(&staging)?;
    let tmp = staging.join(Uuid::new_v4().to_string());
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    if hash_file(&tmp).as_deref() != Some(sha.as_str()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(std::io::Error::other("staged object digest mismatch"));
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let placed = if dest.exists() {
        // A present object that failed its digest is corrupt; content addressing makes the
        // correct bytes the only valid occupant.
        move_replace(&tmp, &dest)
    } else {
        match move_no_replace(&tmp, &dest) {
            Ok(()) => Ok(()),
            Err(_) if object_ok(root, &sha) => {
                let _ = std::fs::remove_file(&tmp);
                Ok(())
            }
            Err(e) => Err(e),
        }
    };
    placed.map(|_| sha)
}

/// Copies a file and returns the SHA-256 of the bytes written.
pub fn copy_file_hashed(from: &Path, to: &Path) -> std::io::Result<String> {
    let mut src = std::fs::File::open(from)?;
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut dst = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(to)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        dst.write_all(&buf[..n])?;
    }
    dst.sync_all()?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Status check of a bound root (rules 1, 2 and 7, then the marker match).
pub fn bound_root_reason(
    root: &str,
    workspace_id: Uuid,
    profile_id: Uuid,
    copy_id: Uuid,
) -> Option<UnavailableReason> {
    let norm = match classify_lexical(root) {
        Ok(norm) => norm,
        Err(_) => return Some(UnavailableReason::NotLocal),
    };
    let opened = match open_root(&norm) {
        Ok(opened) => opened,
        Err(CheckReason::ReparsePoint) => return Some(UnavailableReason::ReparsePoint),
        Err(CheckReason::NotDirectory) => return Some(UnavailableReason::NotDirectory),
        Err(_) => return Some(UnavailableReason::NotLocal),
    };
    if !opened.exists {
        return Some(UnavailableReason::Missing);
    }
    if !acl_safe(&opened.canonical) {
        return Some(UnavailableReason::AclUnsafe);
    }
    let path = Path::new(&opened.canonical);
    if std::fs::symlink_metadata(path.join(MARKER_NAME)).is_err() {
        return Some(UnavailableReason::MarkerMissing);
    }
    match read_marker(path) {
        None => Some(UnavailableReason::MarkerMissing),
        Some(m)
            if m.state == MarkerState::Bound
                && m.workspace_id == workspace_id
                && m.profile_id == profile_id
                && m.copy_id == copy_id =>
        {
            None
        }
        Some(_) => Some(UnavailableReason::MarkerMismatch),
    }
}

/// Marks an open refused because the path is a reparse point.
#[derive(Debug)]
pub struct ReparseRefused;

impl std::fmt::Display for ReparseRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("reparse point")
    }
}

impl std::error::Error for ReparseRefused {}

pub fn reparse_refused() -> std::io::Error {
    std::io::Error::other(ReparseRefused)
}

pub fn is_reparse_refusal(e: &std::io::Error) -> bool {
    e.get_ref()
        .is_some_and(|inner| inner.is::<ReparseRefused>())
}

/// Opens a regular file for reading without following a final reparse point, and refuses
/// one, so a link swapped in after listing is never read through.
pub fn open_regular(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT
        opts.custom_flags(0x0020_0000);
    }
    #[cfg(not(windows))]
    {
        if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
            return Err(reparse_refused());
        }
    }
    let file = match opts.open(path) {
        Ok(file) => file,
        // A folder link at the leaf cannot be opened as a file; name it as the reparse point.
        Err(e) => {
            return Err(match std::fs::symlink_metadata(path) {
                Ok(meta) if meta_is_reparse(&meta) => reparse_refused(),
                _ => e,
            })
        }
    };
    let meta = file.metadata()?;
    if meta_is_reparse(&meta) || !meta.is_file() {
        return Err(reparse_refused());
    }
    Ok(file)
}

fn meta_is_reparse(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Rejects a path whose existing components inside `base` are reparse points or non-directories.
pub fn no_reparse_below(base: &Path, rel_dirs: &[&str]) -> bool {
    let mut cur = base.to_path_buf();
    for part in rel_dirs {
        cur.push(part);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return false;
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if meta.file_attributes() & 0x400 != 0 {
                        return false;
                    }
                }
            }
            Err(_) => return true,
        }
    }
    true
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use apollo_core::documents::CheckReason;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, LocalFree, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, HANDLE, HLOCAL,
    };
    use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
    use windows::Win32::Security::{
        AclSizeInformation, EqualSid, GetAce, GetAclInformation, ACCESS_ALLOWED_ACE, ACE_HEADER,
        ACL, ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, GetDiskFreeSpaceExW, GetDriveTypeW, GetFileAttributesW,
        GetFileInformationByHandle, GetFinalPathNameByHandleW, MoveFileExW, SetFileAttributesW,
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, GETFINALPATHNAMEBYHANDLE_FLAGS, MOVEFILE_REPLACE_EXISTING,
        MOVEFILE_WRITE_THROUGH, MOVE_FILE_FLAGS, OPEN_EXISTING, READ_CONTROL, VOLUME_NAME_DOS,
        WRITE_DAC, WRITE_OWNER,
    };

    struct Guard(HANDLE);
    impl Drop for Guard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    pub fn drive_is_local(drive: char) -> Result<(), ()> {
        const DRIVE_FIXED: u32 = 3;
        const DRIVE_RAMDISK: u32 = 6;
        let root: Vec<u16> = format!("{}:\\", drive.to_ascii_uppercase())
            .encode_utf16()
            .chain([0])
            .collect();
        let kind = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
        if kind == DRIVE_FIXED || kind == DRIVE_RAMDISK {
            Ok(())
        } else {
            Err(())
        }
    }

    enum Opened {
        Missing,
        Info(Guard, BY_HANDLE_FILE_INFORMATION),
    }

    fn open_no_reparse(path: &Path, access: u32) -> Result<Opened, CheckReason> {
        let w = wide(path);
        let handle = unsafe {
            CreateFileW(
                PCWSTR(w.as_ptr()),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
        };
        match handle {
            Ok(h) => {
                let guard = Guard(h);
                let mut info = BY_HANDLE_FILE_INFORMATION::default();
                unsafe { GetFileInformationByHandle(h, &mut info) }
                    .map_err(|_| CheckReason::NotLocal)?;
                Ok(Opened::Info(guard, info))
            }
            Err(e)
                if e.code() == ERROR_FILE_NOT_FOUND.to_hresult()
                    || e.code() == ERROR_PATH_NOT_FOUND.to_hresult() =>
            {
                Ok(Opened::Missing)
            }
            Err(_) => Err(CheckReason::Unwritable),
        }
    }

    fn final_path(handle: HANDLE) -> Option<PathBuf> {
        unsafe {
            let flags = GETFINALPATHNAMEBYHANDLE_FLAGS(VOLUME_NAME_DOS.0);
            let len = GetFinalPathNameByHandleW(handle, &mut [], flags);
            if len == 0 {
                return None;
            }
            let mut buf = vec![0u16; len as usize];
            let written = GetFinalPathNameByHandleW(handle, &mut buf, flags);
            if written == 0 || written as usize >= buf.len() {
                return None;
            }
            Some(PathBuf::from(String::from_utf16_lossy(
                &buf[..written as usize],
            )))
        }
    }

    pub fn open_root(norm: &str) -> Result<super::OpenedRoot, CheckReason> {
        let target = Path::new(norm);
        // Walk from the drive root down so every existing ancestor is opened without following
        // reparse points.
        let mut chain: Vec<PathBuf> = Vec::new();
        let mut cur = Some(target);
        while let Some(p) = cur {
            if p.as_os_str().is_empty() {
                break;
            }
            chain.push(p.to_path_buf());
            cur = p.parent();
        }
        chain.reverse();
        let mut nearest: Option<(PathBuf, PathBuf)> = None;
        let mut missing_from: Option<usize> = None;
        for (i, p) in chain.iter().enumerate() {
            match open_no_reparse(p, FILE_GENERIC_READ.0)? {
                Opened::Missing => {
                    missing_from = Some(i);
                    break;
                }
                Opened::Info(guard, info) => {
                    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                        return Err(CheckReason::ReparsePoint);
                    }
                    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
                        return Err(CheckReason::NotDirectory);
                    }
                    let fp = final_path(guard.0).ok_or(CheckReason::NotLocal)?;
                    nearest = Some((p.clone(), fp));
                }
            }
        }
        let (_, final_existing) = nearest.ok_or(CheckReason::NotLocal)?;
        let existing_norm = super::normalize(&final_existing);
        let eb = existing_norm.as_bytes();
        if existing_norm.to_ascii_uppercase().starts_with(r"UNC\")
            || eb.len() < 3
            || !eb[0].is_ascii_alphabetic()
            || eb[1] != b':'
            || eb[2] != b'\\'
        {
            return Err(CheckReason::NotLocal);
        }
        drive_is_local(eb[0] as char).map_err(|_| CheckReason::NotLocal)?;
        let (canonical, exists) = match missing_from {
            None => (existing_norm.clone(), true),
            Some(i) => {
                let mut c = PathBuf::from(&existing_norm);
                for p in &chain[i..] {
                    if let Some(name) = p.file_name() {
                        c.push(name);
                    }
                }
                (super::normalize(&c), false)
            }
        };
        Ok(super::OpenedRoot {
            canonical,
            exists,
            existing_dir: existing_norm,
        })
    }

    struct SdGuard(PSECURITY_DESCRIPTOR);
    impl Drop for SdGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.0 .0.is_null() {
                    let _ = LocalFree(HLOCAL(self.0 .0 as _));
                }
            }
        }
    }

    const WRITE_MASK: u32 = 0x0002 // FILE_WRITE_DATA / FILE_ADD_FILE
        | 0x0004 // FILE_APPEND_DATA / FILE_ADD_SUBDIRECTORY
        | 0x0010 // FILE_WRITE_EA
        | 0x0040 // FILE_DELETE_CHILD
        | 0x0100 // FILE_WRITE_ATTRIBUTES
        | DELETE.0
        | WRITE_DAC.0
        | WRITE_OWNER.0
        | 0x1000_0000 // GENERIC_ALL
        | 0x4000_0000; // GENERIC_WRITE

    pub fn acl_safe(root: &Path) -> Result<bool, ()> {
        let guard = match open_no_reparse(root, READ_CONTROL.0).map_err(|_| ())? {
            Opened::Info(g, _) => g,
            Opened::Missing => return Err(()),
        };
        unsafe {
            let mut owner = PSID(std::ptr::null_mut());
            let mut dacl: *mut ACL = std::ptr::null_mut();
            let mut sd = PSECURITY_DESCRIPTOR(std::ptr::null_mut());
            GetSecurityInfo(
                guard.0,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                Some(&mut owner as *mut _ as *mut _),
                None,
                Some(&mut dacl as *mut _),
                None,
                Some(&mut sd as *mut _),
            )
            .ok()
            .map_err(|_| ())?;
            let _sd = SdGuard(sd);
            let current = apollo_client::profile::win::current_user_sid_owned().map_err(|_| ())?;
            if owner.0.is_null() || EqualSid(owner, current.as_psid()).is_err() {
                return Ok(false);
            }
            if dacl.is_null() {
                // A null DACL grants everyone full access.
                return Ok(false);
            }
            let mut size = ACL_SIZE_INFORMATION::default();
            GetAclInformation(
                dacl,
                &mut size as *mut _ as *mut c_void,
                std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
            .map_err(|_| ())?;
            for i in 0..size.AceCount {
                let mut ace = std::ptr::null_mut();
                GetAce(dacl, i, &mut ace).map_err(|_| ())?;
                let header = &*(ace as *const ACE_HEADER);
                // Only access-allowed ACEs grant rights; denied and audit ACEs cannot widen access.
                if header.AceType != 0 {
                    continue;
                }
                let allowed = &*(ace as *const ACCESS_ALLOWED_ACE);
                if allowed.Mask & WRITE_MASK == 0 {
                    continue;
                }
                let offset = std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart);
                let sid = PSID((ace as usize + offset) as *mut c_void);
                if EqualSid(sid, current.as_psid()).is_ok() {
                    continue;
                }
                let text = apollo_client::profile::win::sid_to_string(sid).map_err(|_| ())?;
                // SYSTEM, Administrators and CREATOR OWNER (which maps to the creator of each
                // child and therefore to an account that already holds write access).
                if matches!(text.as_str(), "S-1-5-18" | "S-1-5-32-544" | "S-1-3-0") {
                    continue;
                }
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn free_bytes(dir: &Path) -> Option<u64> {
        let w = wide(dir);
        let mut free = 0u64;
        unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut free), None, None) }.ok()?;
        Some(free)
    }

    pub fn set_hidden(path: &Path) {
        let w = wide(path);
        unsafe {
            let attrs = GetFileAttributesW(PCWSTR(w.as_ptr()));
            if attrs != u32::MAX {
                let _ = SetFileAttributesW(
                    PCWSTR(w.as_ptr()),
                    FILE_FLAGS_AND_ATTRIBUTES(attrs | FILE_ATTRIBUTE_HIDDEN.0),
                );
            }
        }
    }

    pub fn move_file(from: &Path, to: &Path, replace: bool) -> std::io::Result<()> {
        let f = wide(from);
        let t = wide(to);
        let flags = if replace {
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
        } else {
            MOVE_FILE_FLAGS(MOVEFILE_WRITE_THROUGH.0)
        };
        unsafe { MoveFileExW(PCWSTR(f.as_ptr()), PCWSTR(t.as_ptr()), flags) }
            .map_err(|e| std::io::Error::other(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containment_is_component_bounded() {
        assert!(is_same_or_inside(r"C:\a\b", r"C:\a"));
        assert!(is_same_or_inside(r"c:\A", r"C:\a"));
        assert!(!is_same_or_inside(r"C:\ab", r"C:\a"));
        assert!(overlaps(r"C:\a", r"C:\a\b\c"));
        assert!(!overlaps(r"C:\a-x", r"C:\a"));
    }

    #[test]
    fn lexical_rules_reject_remote_and_drive_roots() {
        assert_eq!(
            classify_lexical(r"\\server\share\ws"),
            Err(CheckReason::NotLocal)
        );
        assert_eq!(classify_lexical(r"\\?\C:\ws"), Err(CheckReason::NotLocal));
        assert_eq!(classify_lexical(r"relative\ws"), Err(CheckReason::NotLocal));
        assert_eq!(classify_lexical(r"C:\a\..\b"), Err(CheckReason::NotLocal));
        assert_eq!(classify_lexical(r"C:\"), Err(CheckReason::DriveRoot));
    }

    #[cfg(windows)]
    #[test]
    fn open_regular_reads_files_and_refuses_folders_and_junctions() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.md");
        std::fs::write(&file, b"bytes").unwrap();
        assert!(open_regular(&file).is_ok());
        let target = dir.path().join("target");
        std::fs::create_dir(&target).unwrap();
        assert!(open_regular(&target).is_err());
        let link = dir.path().join("link");
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "junction");
        assert!(open_regular(&link).is_err_and(|e| is_reparse_refusal(&e)));
        assert!(!open_regular(&target).is_err_and(|e| is_reparse_refusal(&e)));
        assert!(!no_reparse_below(dir.path(), &["link"]));
        assert!(no_reparse_below(dir.path(), &["target"]));
    }
}
