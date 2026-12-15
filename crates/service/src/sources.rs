use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use apollo_core::sources::{
    sha256_hex, validate_markdown_bytes, validate_markdown_extension, PinnedSource,
    SourceResolutionError, WindowsFileIdentity, MAX_SOURCE_BYTES, MEDIA_TYPE_MARKDOWN,
};
use uuid::Uuid;

use crate::store::{PinSourceCommit, PinnedEvidenceRecord, StateStore};

/// Optional synchronization hook used by Windows integration tests to inject
/// deterministic file replacement, junction swap, or grant revocation mid-resolution.
/// Not part of any public HTTP or CLI surface.
pub trait ResolutionHook: Send + Sync {
    /// Invoked after the file handle has been opened and verified, before reading bytes.
    fn after_open(&self) {}
    /// Invoked after reading bytes through the verified handle, before final handle/path
    /// identity recheck and SQLite pin commit.
    fn after_read(&self) {}
}

struct NoopHook;
impl ResolutionHook for NoopHook {}

#[derive(Debug, Clone)]
pub struct ResolvedPin {
    pub record: PinnedEvidenceRecord,
    pub pinned: PinnedSource,
}

/// Resolves an opaque registered `source_id` under `(profile_id, project_id)`, verifies
/// Windows file identity and effective scope on an open handle, reads bounded Markdown
/// bytes through that exact handle outside the SQLite write lock, stores immutable bytes
/// under `<data_root>/evidence/<run_id>/<ref_id>.md`, and commits the pin inside the
/// state owner's serialization boundary after rechecking grant and registration consistency.
pub fn resolve_and_pin_source(
    store: &StateStore,
    data_root: &Path,
    run_id: Uuid,
    project_id: &str,
    source_id: &str,
    source_order: i64,
) -> Result<ResolvedPin, SourceResolutionError> {
    resolve_and_pin_source_with_hook(
        store,
        data_root,
        run_id,
        project_id,
        source_id,
        source_order,
        &NoopHook,
    )
}

/// Same as [`resolve_and_pin_source`], with an optional synchronization hook for
/// deterministic concurrency/fault tests.
pub fn resolve_and_pin_source_with_hook(
    store: &StateStore,
    data_root: &Path,
    run_id: Uuid,
    project_id: &str,
    source_id: &str,
    source_order: i64,
    hook: &dyn ResolutionHook,
) -> Result<ResolvedPin, SourceResolutionError> {
    // Step 1: Read active registration and scope binding (no filesystem I/O under SQLite lock).
    let auth = store.lookup_authorized_source(project_id, source_id)?;
    let scope_root = PathBuf::from(&auth.scope_root);
    let registered_path = PathBuf::from(&auth.source_path);

    // Step 2: Verify Windows scope + file identity on open handle and read bounded bytes
    // through that exact handle (completely outside SQLite write lock).
    let (bytes, file_identity) = read_scoped_markdown(&scope_root, &registered_path, hook)?;
    let _ = validate_markdown_bytes(&bytes)?;
    let sha256 = sha256_hex(&bytes);
    let ref_id = Uuid::new_v4();

    // Step 3: Persist immutable bytes to `<data_root>/evidence/<run_id>/<ref_id>.md`
    // using protected no-replace file creation.
    let rel_path = format!("evidence/{run_id}/{ref_id}.md");
    let full_path = data_root
        .join("evidence")
        .join(run_id.to_string())
        .join(format!("{ref_id}.md"));
    write_immutable_evidence_file(&full_path, &bytes)?;

    // Step 4: Recheck grant & registration consistency and commit pin inside SQLite write tx.
    let commit_result = store.commit_pinned_source(PinSourceCommit {
        run_id,
        ref_id,
        project_id: auth.project_id,
        expected_scope_root: auth.scope_root,
        source_id: auth.source_id.clone(),
        expected_source_path: auth.source_path,
        expected_registration_rev: auth.registration_rev,
        source_order,
        sha256: sha256.clone(),
        media_type: MEDIA_TYPE_MARKDOWN.to_string(),
        byte_len: bytes.len() as i64,
        storage_rel_path: rel_path,
        file_identity,
    });

    match commit_result {
        Ok(record) => Ok(ResolvedPin {
            record,
            pinned: PinnedSource {
                ref_id,
                source_id: auth.source_id,
                source_order,
                sha256,
                media_type: MEDIA_TYPE_MARKDOWN.to_string(),
                bytes,
                file_identity,
            },
        }),
        Err(err) => {
            // Best-effort cleanup of the unreferenced evidence file on rejection.
            let _ = std::fs::remove_file(&full_path);
            Err(err)
        }
    }
}

/// Holds a verified, read-shared handle to an owned destination artifact so its
/// bytes and identity cannot be altered while the final receipt transaction commits.
pub struct AttestedArtifact {
    pub byte_len: i64,
    pub identity: Option<WindowsFileIdentity>,
    _held_handle: std::fs::File,
}

/// Verifies that a journaled `artifacts/...` destination path is proven absent on disk
/// (without following symlinks/reparse points). Returns `false` if the path exists,
/// is invalid/outside `artifacts/`, or cannot be conclusively proved absent (fail closed -> ambiguous).
pub fn target_artifact_is_proven_absent(data_root: &Path, storage_rel_path: &str) -> bool {
    let rel = Path::new(storage_rel_path);
    let mut comps = rel.components();
    match comps.next() {
        Some(Component::Normal(first)) if first == "artifacts" => {}
        _ => return false,
    }
    let mut has_tail = false;
    for comp in comps {
        match comp {
            Component::Normal(_) => has_tail = true,
            _ => return false,
        }
    }
    if !has_tail {
        return false;
    }

    // symlink_metadata protects only the last component of each lookup.
    let mut path = data_root.to_path_buf();
    let mut components = rel.components().peekable();
    while let Some(component) = components.next() {
        path.push(component.as_os_str());
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(err) => return err.kind() == std::io::ErrorKind::NotFound,
        };
        if components.peek().is_none() || !metadata.is_dir() || metadata.is_symlink() {
            return false;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & win::FILE_ATTR_REPARSE != 0 {
                return false;
            }
        }
    }
    false
}

/// Re-attests a published destination artifact under `<data_root>/artifacts/`:
/// - Rejects path escapes and reparse points.
/// - On Windows, opens with `FILE_SHARE_READ` only (no write/delete share), verifies the
///   live Windows file identity matches `expected_identity`, verifies canonical path stays
///   under `<data_root>/artifacts/`, and reads exact bytes through that same handle to
///   verify `sha256_hex(bytes) == expected_sha256`.
/// - Returns `AttestedArtifact` holding the handle open until the caller's receipt commit finishes.
pub fn attest_owned_artifact(
    data_root: &Path,
    storage_rel_path: &str,
    expected_identity: Option<WindowsFileIdentity>,
    expected_sha256: &str,
) -> Result<AttestedArtifact, String> {
    let rel = Path::new(storage_rel_path);
    let mut comps = rel.components();
    match comps.next() {
        Some(Component::Normal(first)) if first == "artifacts" => {}
        _ => return Err("artifact relative path must be under artifacts/".into()),
    }
    for comp in comps {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err("invalid artifact relative path component".into());
        }
    }

    let full = data_root.join(rel);
    #[cfg(windows)]
    {
        let expected_id = expected_identity
            .ok_or_else(|| "missing stored Windows file identity for owned artifact".to_string())?;
        let artifacts_dir = data_root.join("artifacts");
        let dir_handle = win::open_dir_no_reparse(&artifacts_dir)
            .map_err(|e| format!("open artifacts dir: {e}"))?;
        let _dir_guard = win::HandleGuard(dir_handle);
        let canonical_artifacts = win::final_path_by_handle(dir_handle)
            .map_err(|e| format!("canonicalize artifacts dir: {e}"))?;

        let (mut file, live_id, final_path) = win::open_owned_artifact_locked(&full)?;
        if live_id != expected_id {
            return Err("published artifact Windows file identity mismatch".into());
        }
        if !is_strictly_inside_scope(&final_path, &canonical_artifacts) {
            return Err("published artifact final path escapes artifacts directory".into());
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|e| format!("read published artifact: {e}"))?;
        if sha256_hex(&bytes) != expected_sha256 {
            return Err("published artifact digest mismatch at attestation".into());
        }
        Ok(AttestedArtifact {
            byte_len: bytes.len() as i64,
            identity: Some(live_id),
            _held_handle: file,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = expected_identity;
        let mut file =
            std::fs::File::open(&full).map_err(|e| format!("open published artifact: {e}"))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|e| format!("read published artifact: {e}"))?;
        if sha256_hex(&bytes) != expected_sha256 {
            return Err("published artifact digest mismatch at attestation".into());
        }
        Ok(AttestedArtifact {
            byte_len: bytes.len() as i64,
            identity: None,
            _held_handle: file,
        })
    }
}

/// Reads immutable retained bytes for an already-committed evidence or artifact relative path
/// under `data_root`, verifying it stays strictly inside `data_root` and is not a reparse point.
pub fn read_retained_blob(
    data_root: &Path,
    storage_rel_path: &str,
) -> Result<Vec<u8>, std::io::Error> {
    let rel = Path::new(storage_rel_path);
    for comp in rel.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "invalid retained blob relative path",
            ));
        }
    }
    let full = data_root.join(rel);
    #[cfg(windows)]
    {
        let file = win::open_retained_regular_file(&full)?;
        let mut reader = file;
        let mut buf = Vec::new();
        reader.read_to_end(&mut buf)?;
        Ok(buf)
    }
    #[cfg(not(windows))]
    {
        std::fs::read(&full)
    }
}

fn write_immutable_evidence_file(path: &Path, bytes: &[u8]) -> Result<(), SourceResolutionError> {
    if let Some(parent) = path.parent() {
        #[cfg(windows)]
        {
            apollo_client::profile::win::create_protected_directory(parent).map_err(|e| {
                SourceResolutionError::Internal(format!("create evidence dir: {e}"))
            })?;
        }
        #[cfg(not(windows))]
        {
            std::fs::create_dir_all(parent).map_err(|e| {
                SourceResolutionError::Internal(format!("create evidence dir: {e}"))
            })?;
        }
    }

    #[cfg(windows)]
    {
        let mut file = apollo_client::profile::win::create_new_protected_file(path)
            .map_err(|e| SourceResolutionError::Internal(format!("create evidence file: {e}")))?;
        file.write_all(bytes)
            .map_err(|e| SourceResolutionError::Internal(format!("write evidence file: {e}")))?;
        file.sync_all()
            .map_err(|e| SourceResolutionError::Internal(format!("sync evidence file: {e}")))?;
    }
    #[cfg(not(windows))]
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| SourceResolutionError::Internal(format!("create evidence file: {e}")))?;
        file.write_all(bytes)
            .map_err(|e| SourceResolutionError::Internal(format!("write evidence file: {e}")))?;
        file.sync_all()
            .map_err(|e| SourceResolutionError::Internal(format!("sync evidence file: {e}")))?;
    }
    Ok(())
}

/// Resolves `registered_path` against `scope_root` without allowing `..` traversal or
/// escaping outside `scope_root`. Returns `(candidate_full_path, relative_components)`.
fn resolve_candidate_path(
    scope_root: &Path,
    registered_path: &Path,
) -> Result<(PathBuf, Vec<std::ffi::OsString>), SourceResolutionError> {
    if !scope_root.is_absolute() {
        return Err(SourceResolutionError::ScopeEscape(
            "project scope_root must be an absolute path".into(),
        ));
    }

    let rel = if registered_path.is_absolute() {
        // Check for any `..` components in an absolute path first.
        for comp in registered_path.components() {
            if matches!(comp, Component::ParentDir) {
                return Err(SourceResolutionError::ScopeEscape(
                    "parent directory traversal '..' is not allowed".into(),
                ));
            }
        }
        // Strip scope_root prefix (case-insensitive on Windows).
        strip_prefix_case_insensitive(registered_path, scope_root).ok_or_else(|| {
            SourceResolutionError::ScopeEscape(
                "registered source path is outside project scope_root".into(),
            )
        })?
    } else {
        let mut parts = Vec::new();
        for comp in registered_path.components() {
            match comp {
                Component::Normal(seg) => parts.push(seg.to_os_string()),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(SourceResolutionError::ScopeEscape(
                        "source path contains disallowed traversal or root component".into(),
                    ));
                }
            }
        }
        parts
    };

    if rel.is_empty() {
        return Err(SourceResolutionError::ScopeEscape(
            "source path must point to a file inside scope_root".into(),
        ));
    }

    let mut full = scope_root.to_path_buf();
    for seg in &rel {
        full.push(seg);
    }
    Ok((full, rel))
}

fn strip_prefix_case_insensitive(path: &Path, prefix: &Path) -> Option<Vec<std::ffi::OsString>> {
    let p_norm = normalize_win_path(path);
    let pre_norm = normalize_win_path(prefix);
    let p_lower = p_norm.to_ascii_lowercase();
    let pre_lower = pre_norm.to_ascii_lowercase();

    let rest = p_lower.strip_prefix(&pre_lower)?;
    let rest_orig = &p_norm[pre_norm.len()..];
    if !rest.starts_with('\\') {
        return None;
    }
    let trimmed = rest_orig.trim_start_matches('\\');
    if trimmed.is_empty() {
        return None;
    }
    Some(
        trimmed
            .split('\\')
            .filter(|s| !s.is_empty())
            .map(std::ffi::OsString::from)
            .collect(),
    )
}

fn normalize_win_path(path: &Path) -> String {
    let mut text = path.to_string_lossy().replace('/', "\\");
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        text = rest.to_string();
    }
    while text.ends_with('\\') && text.len() > 3 {
        text.pop();
    }
    text
}

fn is_strictly_inside_scope(canonical_file: &Path, canonical_scope: &Path) -> bool {
    let file_norm = normalize_win_path(canonical_file).to_ascii_lowercase();
    let scope_norm = normalize_win_path(canonical_scope).to_ascii_lowercase();
    if let Some(rest) = file_norm.strip_prefix(&scope_norm) {
        rest.starts_with('\\') && rest.len() > 1
    } else {
        false
    }
}

#[cfg(windows)]
fn read_scoped_markdown(
    scope_root: &Path,
    registered_path: &Path,
    hook: &dyn ResolutionHook,
) -> Result<(Vec<u8>, Option<WindowsFileIdentity>), SourceResolutionError> {
    let (candidate_path, rel_components) = resolve_candidate_path(scope_root, registered_path)?;
    validate_markdown_extension(&candidate_path)?;

    // 1. Open and verify the trusted scope root directory handle.
    let scope_handle = win::open_dir_no_reparse(scope_root)?;
    let _scope_guard = win::HandleGuard(scope_handle);
    let scope_info = win::get_file_info(scope_handle)?;
    if scope_info.dwFileAttributes & win::FILE_ATTR_REPARSE != 0 {
        return Err(SourceResolutionError::ScopeEscape(
            "scope_root is a reparse point".into(),
        ));
    }
    if scope_info.dwFileAttributes & win::FILE_ATTR_DIR == 0 {
        return Err(SourceResolutionError::ScopeEscape(
            "scope_root is not a directory".into(),
        ));
    }
    let scope_volume = scope_info.dwVolumeSerialNumber;
    let canonical_scope = win::final_path_by_handle(scope_handle)?;

    // 2. Walk every intermediate directory component under scope_root and reject reparse points.
    if rel_components.len() > 1 {
        let mut cursor = scope_root.to_path_buf();
        for dir_seg in &rel_components[..rel_components.len() - 1] {
            cursor.push(dir_seg);
            let dir_handle = win::open_dir_no_reparse(&cursor)?;
            let _dir_guard = win::HandleGuard(dir_handle);
            let dir_info = win::get_file_info(dir_handle)?;
            if dir_info.dwFileAttributes & win::FILE_ATTR_REPARSE != 0 {
                return Err(SourceResolutionError::ScopeEscape(format!(
                    "intermediate directory is a reparse point: {}",
                    cursor.display()
                )));
            }
            if dir_info.dwFileAttributes & win::FILE_ATTR_DIR == 0 {
                return Err(SourceResolutionError::ScopeEscape(format!(
                    "intermediate component is not a directory: {}",
                    cursor.display()
                )));
            }
            if dir_info.dwVolumeSerialNumber != scope_volume {
                return Err(SourceResolutionError::ScopeEscape(
                    "intermediate directory crosses volume boundary".into(),
                ));
            }
            let dir_final = win::final_path_by_handle(dir_handle)?;
            if !is_strictly_inside_scope(&dir_final, &canonical_scope) {
                return Err(SourceResolutionError::ScopeEscape(
                    "intermediate directory escapes trusted scope".into(),
                ));
            }
        }
    }

    // 3. Open the target file with FILE_FLAG_OPEN_REPARSE_POINT and verify identity + scope.
    let file_handle = win::open_file_no_reparse(&candidate_path)?;
    let file_guard = win::HandleGuard(file_handle);
    let file_info = win::get_file_info(file_handle)?;
    if file_info.dwFileAttributes & win::FILE_ATTR_REPARSE != 0 {
        return Err(SourceResolutionError::ScopeEscape(
            "target file is a reparse point".into(),
        ));
    }
    if file_info.dwFileAttributes & win::FILE_ATTR_DIR != 0 {
        return Err(SourceResolutionError::InvalidInput(
            "target source is a directory, not a regular file".into(),
        ));
    }
    if file_info.dwVolumeSerialNumber != scope_volume {
        return Err(SourceResolutionError::ScopeEscape(
            "target file is on a different volume than scope_root".into(),
        ));
    }
    let file_final = win::final_path_by_handle(file_handle)?;
    if !is_strictly_inside_scope(&file_final, &canonical_scope) {
        return Err(SourceResolutionError::ScopeEscape(
            "resolved file final path escapes trusted scope".into(),
        ));
    }
    validate_markdown_extension(&file_final)?;

    let reported_size = ((file_info.nFileSizeHigh as u64) << 32) | (file_info.nFileSizeLow as u64);
    if reported_size == 0 {
        return Err(SourceResolutionError::InvalidInput(
            "markdown source must not be empty".into(),
        ));
    }
    if reported_size > MAX_SOURCE_BYTES as u64 {
        return Err(SourceResolutionError::InvalidInput(format!(
            "markdown source exceeds maximum size of {MAX_SOURCE_BYTES} bytes"
        )));
    }

    let opened_identity = WindowsFileIdentity {
        volume_serial: file_info.dwVolumeSerialNumber,
        file_index_high: file_info.nFileIndexHigh,
        file_index_low: file_info.nFileIndexLow,
    };

    hook.after_open();

    // 4. Read bounded bytes through THIS EXACT open handle.
    let bytes = win::read_bounded_handle(file_handle, MAX_SOURCE_BYTES)?;

    hook.after_read();

    // 5. Re-verify handle final path AND re-open registered path to detect replacement
    //    or directory/junction swap during resolution.
    let post_final = win::final_path_by_handle(file_handle)?;
    if !is_strictly_inside_scope(&post_final, &canonical_scope) {
        return Err(SourceResolutionError::SourceReplaced(
            "source handle moved outside scope during read".into(),
        ));
    }

    // Re-check intermediate components for junction swaps.
    if rel_components.len() > 1 {
        let mut cursor = scope_root.to_path_buf();
        for dir_seg in &rel_components[..rel_components.len() - 1] {
            cursor.push(dir_seg);
            let dir_handle = win::open_dir_no_reparse(&cursor).map_err(|_| {
                SourceResolutionError::SourceReplaced(
                    "intermediate directory disappeared or changed during read".into(),
                )
            })?;
            let _dir_guard = win::HandleGuard(dir_handle);
            let dir_info = win::get_file_info(dir_handle)?;
            if dir_info.dwFileAttributes & win::FILE_ATTR_REPARSE != 0 {
                return Err(SourceResolutionError::ScopeEscape(
                    "intermediate directory replaced with reparse point during read".into(),
                ));
            }
        }
    }

    let check_handle = win::open_file_no_reparse(&candidate_path).map_err(|_| {
        SourceResolutionError::SourceReplaced(
            "registered source path no longer accessible after read".into(),
        )
    })?;
    let _check_guard = win::HandleGuard(check_handle);
    let check_info = win::get_file_info(check_handle)?;
    if check_info.dwFileAttributes & win::FILE_ATTR_REPARSE != 0 {
        return Err(SourceResolutionError::ScopeEscape(
            "registered source replaced with reparse point during read".into(),
        ));
    }
    let check_identity = WindowsFileIdentity {
        volume_serial: check_info.dwVolumeSerialNumber,
        file_index_high: check_info.nFileIndexHigh,
        file_index_low: check_info.nFileIndexLow,
    };
    if check_identity != opened_identity {
        return Err(SourceResolutionError::SourceReplaced(
            "source file identity changed during resolution".into(),
        ));
    }
    let check_final = win::final_path_by_handle(check_handle)?;
    if !is_strictly_inside_scope(&check_final, &canonical_scope) {
        return Err(SourceResolutionError::ScopeEscape(
            "re-verified source path escapes scope".into(),
        ));
    }

    drop(file_guard);
    Ok((bytes, Some(opened_identity)))
}

#[cfg(not(windows))]
fn read_scoped_markdown(
    scope_root: &Path,
    registered_path: &Path,
    hook: &dyn ResolutionHook,
) -> Result<(Vec<u8>, Option<WindowsFileIdentity>), SourceResolutionError> {
    let (candidate_path, _) = resolve_candidate_path(scope_root, registered_path)?;
    validate_markdown_extension(&candidate_path)?;
    hook.after_open();
    let bytes = std::fs::read(&candidate_path)
        .map_err(|e| SourceResolutionError::NotFound(format!("read source: {e}")))?;
    hook.after_read();
    Ok((bytes, None))
}

#[cfg(windows)]
mod win {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::{Path, PathBuf};

    use apollo_core::sources::SourceResolutionError;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, HANDLE,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, GetFinalPathNameByHandleW, ReadFile,
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GETFINALPATHNAMEBYHANDLE_FLAGS,
        OPEN_EXISTING, VOLUME_NAME_DOS,
    };

    pub const FILE_ATTR_REPARSE: u32 = FILE_ATTRIBUTE_REPARSE_POINT.0;
    pub const FILE_ATTR_DIR: u32 = FILE_ATTRIBUTE_DIRECTORY.0;

    pub struct HandleGuard(pub HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    pub fn open_dir_no_reparse(path: &Path) -> Result<HANDLE, SourceResolutionError> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
            .map_err(|e| map_open_error(path, e))
        }
    }

    pub fn open_file_no_reparse(path: &Path) -> Result<HANDLE, SourceResolutionError> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
            .map_err(|e| map_open_error(path, e))
        }
    }

    pub fn open_owned_artifact_locked(
        path: &Path,
    ) -> Result<
        (
            std::fs::File,
            apollo_core::sources::WindowsFileIdentity,
            PathBuf,
        ),
        String,
    > {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            // FILE_SHARE_READ only (no FILE_SHARE_WRITE / FILE_SHARE_DELETE) locks out
            // writers and deleters while the handle is held across receipt commit.
            let handle = CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
            .map_err(|e| format!("open published artifact failed: {e}"))?;
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            if let Err(e) = GetFileInformationByHandle(handle, &mut info) {
                let _ = CloseHandle(handle);
                return Err(format!("stat published artifact failed: {e}"));
            }
            if info.dwFileAttributes & (FILE_ATTR_REPARSE | FILE_ATTR_DIR) != 0 {
                let _ = CloseHandle(handle);
                return Err("published artifact is a reparse point or directory".into());
            }
            let final_path = match final_path_by_handle(handle) {
                Ok(p) => p,
                Err(e) => {
                    let _ = CloseHandle(handle);
                    return Err(format!("final path of published artifact failed: {e}"));
                }
            };
            let identity = apollo_core::sources::WindowsFileIdentity {
                volume_serial: info.dwVolumeSerialNumber,
                file_index_high: info.nFileIndexHigh,
                file_index_low: info.nFileIndexLow,
            };
            Ok((
                std::fs::File::from_raw_handle(handle.0),
                identity,
                final_path,
            ))
        }
    }

    pub fn open_retained_regular_file(path: &Path) -> Result<std::fs::File, std::io::Error> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            let handle = CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::NotFound, e.to_string()))?;
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            if let Err(e) = GetFileInformationByHandle(handle, &mut info) {
                let _ = CloseHandle(handle);
                return Err(std::io::Error::other(e.to_string()));
            }
            if info.dwFileAttributes & (FILE_ATTR_REPARSE | FILE_ATTR_DIR) != 0 {
                let _ = CloseHandle(handle);
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "retained blob is not a regular file",
                ));
            }
            Ok(std::fs::File::from_raw_handle(handle.0))
        }
    }

    fn map_open_error(path: &Path, err: windows::core::Error) -> SourceResolutionError {
        if err.code() == ERROR_FILE_NOT_FOUND.to_hresult()
            || err.code() == ERROR_PATH_NOT_FOUND.to_hresult()
        {
            SourceResolutionError::NotFound(format!("source path not found: {}", path.display()))
        } else {
            SourceResolutionError::ScopeEscape(format!(
                "cannot open source path {}: {err}",
                path.display()
            ))
        }
    }

    pub fn get_file_info(
        handle: HANDLE,
    ) -> Result<BY_HANDLE_FILE_INFORMATION, SourceResolutionError> {
        unsafe {
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            GetFileInformationByHandle(handle, &mut info).map_err(|e| {
                SourceResolutionError::ScopeEscape(format!(
                    "GetFileInformationByHandle failed: {e}"
                ))
            })?;
            Ok(info)
        }
    }

    pub fn final_path_by_handle(handle: HANDLE) -> Result<PathBuf, SourceResolutionError> {
        unsafe {
            let flags = GETFINALPATHNAMEBYHANDLE_FLAGS(VOLUME_NAME_DOS.0);
            let len = GetFinalPathNameByHandleW(handle, &mut [], flags);
            if len == 0 {
                return Err(SourceResolutionError::ScopeEscape(
                    "GetFinalPathNameByHandleW failed".into(),
                ));
            }
            let mut buf = vec![0u16; len as usize];
            let written = GetFinalPathNameByHandleW(handle, &mut buf, flags);
            if written == 0 {
                return Err(SourceResolutionError::ScopeEscape(
                    "GetFinalPathNameByHandleW failed".into(),
                ));
            }
            let text = String::from_utf16_lossy(&buf[..written as usize]);
            Ok(PathBuf::from(text))
        }
    }

    pub fn read_bounded_handle(
        handle: HANDLE,
        max_bytes: usize,
    ) -> Result<Vec<u8>, SourceResolutionError> {
        let mut out = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let mut read: u32 = 0;
            unsafe {
                ReadFile(handle, Some(&mut chunk), Some(&mut read), None).map_err(|e| {
                    SourceResolutionError::Internal(format!("ReadFile on verified handle: {e}"))
                })?;
            }
            if read == 0 {
                break;
            }
            if out.len() + read as usize > max_bytes {
                return Err(SourceResolutionError::InvalidInput(format!(
                    "markdown source exceeds maximum size of {max_bytes} bytes"
                )));
            }
            out.extend_from_slice(&chunk[..read as usize]);
        }
        Ok(out)
    }
}
