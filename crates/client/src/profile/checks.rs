use std::path::Path;

use crate::error::ClientError;

pub fn validate_profile_root(path: &Path) -> Result<(), ClientError> {
    if !validate_existing_profile_root(path)? {
        return Err(ClientError::api(
            "profile_path_missing",
            format!("profile path missing: {}", path.display()),
        ));
    }
    Ok(())
}

pub fn validate_existing_profile_root(path: &Path) -> Result<bool, ClientError> {
    use std::io::ErrorKind;

    for component in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match std::fs::symlink_metadata(component) {
            Ok(metadata) => {
                #[cfg(windows)]
                if component == path {
                    windows_check(path)?;
                }
                if !metadata.is_dir() {
                    return Err(ClientError::api(
                        "profile_acl_unsafe",
                        format!(
                            "profile path component is not a directory: {}",
                            component.display()
                        ),
                    ));
                }
                return Ok(component == path);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(ClientError::api(
                    "profile_acl_unsafe",
                    format!(
                        "cannot inspect profile path {}: {error}",
                        component.display()
                    ),
                ));
            }
        }
    }
    Ok(false)
}

#[cfg(windows)]
fn windows_check(path: &Path) -> Result<(), ClientError> {
    check_ancestors_no_reparse(path)?;
    let handle = win::open_directory_reparse_aware(path)?;
    let _g = win::HandleGuard(handle);
    win::reject_reparse_point(handle)?;
    win::verify_owner_and_dacl(handle)?;
    let final_path = win::final_path_by_handle(handle)?;
    let expected = win::long_path(path)?;
    if !paths_same_identity(&expected, &final_path) {
        return Err(ClientError::api(
            "profile_path_reparse_point",
            "canonical path mismatch",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn paths_same_identity(expected: &Path, canonical: &Path) -> bool {
    let a = normalize_path(expected);
    let b = normalize_path(canonical);
    a.eq_ignore_ascii_case(&b)
}

fn normalize_path(path: &Path) -> String {
    let mut text = path.to_string_lossy().replace('/', "\\");
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        text = rest.to_string();
    }
    while text.ends_with('\\') && text.len() > 3 {
        text.pop();
    }
    text
}

#[cfg(windows)]
fn check_ancestors_no_reparse(path: &Path) -> Result<(), ClientError> {
    let mut current = path.parent();
    while let Some(dir) = current {
        if dir.as_os_str().is_empty() {
            break;
        }
        if dir.exists() {
            let handle = win::open_directory_reparse_aware(dir)?;
            let _g = win::HandleGuard(handle);
            win::reject_reparse_point(handle)?;
        }
        current = dir.parent();
    }
    if let Some(parent) = path.parent() {
        if parent.exists() {
            let handle = win::open_directory_reparse_aware(parent)?;
            let _g = win::HandleGuard(handle);
            win::verify_ancestor_not_replaceable(handle)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
pub mod win {
    use std::ffi::c_void;
    use std::path::Path;

    use crate::error::ClientError;
    use std::os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    };

    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, LocalFree, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND,
        ERROR_SHARING_VIOLATION, HANDLE, HLOCAL,
    };
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetSecurityInfo, SetSecurityInfo, SE_FILE_OBJECT,
    };
    use windows::Win32::Security::SECURITY_ATTRIBUTES;
    use windows::Win32::Security::{
        AclSizeInformation, EqualSid, GetAce, GetAclInformation, GetLengthSid,
        GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
        GetTokenInformation, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION,
        DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED, TOKEN_QUERY,
    };
    use windows::Win32::Storage::FileSystem::FILE_SHARE_MODE;
    use windows::Win32::Storage::FileSystem::{
        CreateDirectoryW, CreateFileW, GetFinalPathNameByHandleW, CREATE_NEW, DELETE,
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, GETFINALPATHNAMEBYHANDLE_FLAGS, OPEN_EXISTING,
        VOLUME_NAME_DOS, WRITE_DAC, WRITE_OWNER,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const SE_DACL_PRESENT: u16 = 0x0004;
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACCESS_DENIED_ACE_TYPE: u8 = 1;

    pub struct OwnedSid(Vec<u8>);

    impl OwnedSid {
        /// # Safety
        /// `psid` must be a valid SID pointer.
        pub unsafe fn from_psid(psid: PSID) -> Result<Self, ClientError> {
            let len = GetLengthSid(psid);
            if len == 0 {
                return Err(ClientError::api("profile_acl_unsafe", "invalid sid length"));
            }
            let mut buf = vec![0u8; len as usize];
            let dst = PSID(buf.as_mut_ptr() as *mut c_void);
            windows::Win32::Security::CopySid(len, dst, psid)
                .map_err(|e| ClientError::api("profile_acl_unsafe", format!("copy sid: {e}")))?;
            Ok(Self(buf))
        }

        pub fn as_psid(&self) -> PSID {
            PSID(self.0.as_ptr() as *mut c_void)
        }
    }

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

    struct SecurityDescriptorGuard(PSECURITY_DESCRIPTOR);

    impl Drop for SecurityDescriptorGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.0 .0.is_null() {
                    let _ = LocalFree(HLOCAL(self.0 .0 as _));
                }
            }
        }
    }

    struct TokenGuard(HANDLE);

    impl Drop for TokenGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    pub fn open_directory_reparse_aware(path: &Path) -> Result<HANDLE, ClientError> {
        open_path(path, true, None)
    }

    pub fn open_file_read_validate(path: &Path) -> Result<HANDLE, ClientError> {
        open_path(path, false, None)
    }

    pub fn open_file_read_validate_or_missing(
        path: &Path,
        missing_code: &'static str,
    ) -> Result<HANDLE, ClientError> {
        open_path(path, false, Some(missing_code))
    }

    fn win32_file_not_found(err: &windows::core::Error) -> bool {
        err.code() == ERROR_FILE_NOT_FOUND.to_hresult()
            || err.code() == ERROR_PATH_NOT_FOUND.to_hresult()
    }

    fn open_path(
        path: &Path,
        directory: bool,
        missing_code: Option<&'static str>,
    ) -> Result<HANDLE, ClientError> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                if directory {
                    FILE_FLAG_BACKUP_SEMANTICS
                } else {
                    Default::default()
                } | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
            .map_err(|e| {
                if !directory {
                    if let Some(code) = missing_code {
                        if win32_file_not_found(&e) {
                            return ClientError::api(code, format!("open failed: {e}"));
                        }
                    }
                }
                ClientError::api("profile_acl_unsafe", format!("open failed: {e}"))
            })
        }
    }

    pub fn reject_reparse_point(handle: HANDLE) -> Result<(), ClientError> {
        unsafe {
            let mut info =
                windows::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION::default();
            windows::Win32::Storage::FileSystem::GetFileInformationByHandle(handle, &mut info)
                .map_err(|e| {
                    ClientError::api("profile_acl_unsafe", format!("file info failed: {e}"))
                })?;
            if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                return Err(ClientError::api(
                    "profile_path_reparse_point",
                    "reparse point",
                ));
            }
            Ok(())
        }
    }

    pub fn verify_regular_file(handle: HANDLE) -> Result<(), ClientError> {
        unsafe {
            let mut info =
                windows::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION::default();
            windows::Win32::Storage::FileSystem::GetFileInformationByHandle(handle, &mut info)
                .map_err(|e| {
                    ClientError::api("profile_acl_unsafe", format!("file info failed: {e}"))
                })?;
            if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
                return Err(ClientError::api("profile_acl_unsafe", "not a regular file"));
            }
            reject_reparse_point(handle)
        }
    }

    pub fn verify_link_count_one(handle: HANDLE) -> Result<(), ClientError> {
        unsafe {
            let mut info =
                windows::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION::default();
            windows::Win32::Storage::FileSystem::GetFileInformationByHandle(handle, &mut info)
                .map_err(|e| ClientError::api("log_slot_unsafe", format!("file info: {e}")))?;
            if info.nNumberOfLinks != 1 {
                return Err(ClientError::api("log_slot_unsafe", "link count not one"));
            }
            Ok(())
        }
    }

    pub fn verify_owner_and_dacl(handle: HANDLE) -> Result<(), ClientError> {
        unsafe {
            let mut owner = PSID(std::ptr::null_mut());
            let mut dacl: *mut ACL = std::ptr::null_mut();
            let mut sd = PSECURITY_DESCRIPTOR(std::ptr::null_mut());
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                Some(&mut owner as *mut _ as *mut _),
                None,
                Some(&mut dacl as *mut _),
                None,
                Some(&mut sd as *mut _),
            )
            .ok()
            .map_err(|e| ClientError::api("profile_acl_unsafe", format!("acl read failed: {e}")))?;
            let _guard = SecurityDescriptorGuard(sd);

            let current = current_user_sid_owned()?;
            if owner.0.is_null() || EqualSid(owner, current.as_psid()).is_err() {
                return Err(ClientError::api("profile_acl_unsafe", "owner mismatch"));
            }

            let control = security_descriptor_control(sd)?;
            if control & SE_DACL_PROTECTED.0 == 0 || control & SE_DACL_PRESENT == 0 {
                return Err(ClientError::api("profile_acl_unsafe", "dacl not protected"));
            }
            if dacl.is_null() {
                return Err(ClientError::api("profile_acl_unsafe", "null dacl"));
            }
            verify_dacl_aces_only_current_user(dacl, current.as_psid())?;
        }
        Ok(())
    }

    /// Ancestors must not let other standard users replace the profile path (contract Windows path identity).
    pub fn verify_ancestor_not_replaceable(handle: HANDLE) -> Result<(), ClientError> {
        unsafe {
            let mut dacl: *mut ACL = std::ptr::null_mut();
            let mut sd = PSECURITY_DESCRIPTOR(std::ptr::null_mut());
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut dacl as *mut _),
                None,
                Some(&mut sd as *mut _),
            )
            .ok()
            .map_err(|e| ClientError::api("profile_acl_unsafe", format!("acl read failed: {e}")))?;
            let _guard = SecurityDescriptorGuard(sd);
            if dacl.is_null() {
                return Err(ClientError::api(
                    "profile_acl_unsafe",
                    "unsafe parent: null dacl",
                ));
            }
            let current = current_user_sid_owned()?;
            verify_ancestor_dacl(dacl, current.as_psid())?;
        }
        Ok(())
    }

    const ANCESTOR_REPLACE_MASK: u32 =
        FILE_GENERIC_WRITE.0 | DELETE.0 | WRITE_DAC.0 | WRITE_OWNER.0;

    fn is_broad_standard_principal(sid: PSID) -> Result<bool, ClientError> {
        let s = sid_to_string(sid)?;
        Ok(matches!(
            s.as_str(),
            "S-1-1-0" | "S-1-5-11" | "S-1-5-32-545"
        ))
    }

    unsafe fn verify_ancestor_dacl(dacl: *mut ACL, current: PSID) -> Result<(), ClientError> {
        let mut size_info = ACL_SIZE_INFORMATION::default();
        GetAclInformation(
            dacl,
            &mut size_info as *mut _ as *mut c_void,
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
        .map_err(|e| ClientError::api("profile_acl_unsafe", format!("acl size: {e}")))?;
        for i in 0..size_info.AceCount {
            let mut ace_ptr = std::ptr::null_mut();
            GetAce(dacl, i, &mut ace_ptr)
                .map_err(|e| ClientError::api("profile_acl_unsafe", format!("get ace: {e}")))?;
            let header = &*(ace_ptr as *const ACE_HEADER);
            if header.AceType != ACCESS_ALLOWED_ACE_TYPE {
                continue;
            }
            let offset = std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart);
            let sid = PSID((ace_ptr as usize + offset) as *mut c_void);
            if EqualSid(sid, current).is_ok() || !is_broad_standard_principal(sid)? {
                continue;
            }
            let ace = &*(ace_ptr as *const ACCESS_ALLOWED_ACE);
            let mask = ace.Mask;
            if mask & ANCESTOR_REPLACE_MASK != 0 {
                return Err(ClientError::api("profile_acl_unsafe", "unsafe parent acl"));
            }
        }
        Ok(())
    }

    unsafe fn verify_dacl_aces_only_current_user(
        dacl: *mut ACL,
        current: PSID,
    ) -> Result<(), ClientError> {
        let mut size_info = ACL_SIZE_INFORMATION::default();
        GetAclInformation(
            dacl,
            &mut size_info as *mut _ as *mut c_void,
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
        .map_err(|e| ClientError::api("profile_acl_unsafe", format!("acl size: {e}")))?;
        if size_info.AceCount == 0 {
            return Err(ClientError::api("profile_acl_unsafe", "empty dacl"));
        }
        let mut allowed_current = false;
        for i in 0..size_info.AceCount {
            let mut ace_ptr = std::ptr::null_mut();
            GetAce(dacl, i, &mut ace_ptr)
                .map_err(|e| ClientError::api("profile_acl_unsafe", format!("get ace: {e}")))?;
            let header = &*(ace_ptr as *const ACE_HEADER);
            let sid = match header.AceType {
                ACCESS_DENIED_ACE_TYPE => continue,
                ACCESS_ALLOWED_ACE_TYPE => {
                    let offset = std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart);
                    PSID((ace_ptr as usize + offset) as *mut c_void)
                }
                _ => {
                    return Err(ClientError::api(
                        "profile_acl_unsafe",
                        "unexpected ace type",
                    ));
                }
            };
            if EqualSid(sid, current).is_ok() {
                allowed_current = true;
            } else {
                return Err(ClientError::api(
                    "profile_acl_unsafe",
                    "foreign ace principal",
                ));
            }
        }
        if !allowed_current {
            return Err(ClientError::api(
                "profile_acl_unsafe",
                "no allow ace for current user",
            ));
        }
        Ok(())
    }

    pub fn current_user_sid_owned() -> Result<OwnedSid, ClientError> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
                .map_err(|e| ClientError::api("profile_acl_unsafe", format!("token open: {e}")))?;
            let _tg = TokenGuard(token);
            let mut needed = 0u32;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
            let mut buf = vec![0u8; needed as usize];
            GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                needed,
                &mut needed,
            )
            .map_err(|e| ClientError::api("profile_acl_unsafe", format!("token user: {e}")))?;
            let user = &*(buf.as_ptr() as *const windows::Win32::Security::TOKEN_USER);
            OwnedSid::from_psid(user.User.Sid)
        }
    }

    pub fn current_user_sid_string() -> Result<String, ClientError> {
        sid_to_string(current_user_sid_owned()?.as_psid())
    }

    pub fn sid_to_string(sid: PSID) -> Result<String, ClientError> {
        unsafe {
            let mut out = PWSTR::null();
            ConvertSidToStringSidW(sid, &mut out).map_err(|e| {
                ClientError::api("profile_acl_unsafe", format!("sid stringify: {e}"))
            })?;
            let s = out
                .to_string()
                .map_err(|e| ClientError::api("profile_acl_unsafe", e.to_string()))?;
            let _ = LocalFree(HLOCAL(out.0 as _));
            Ok(s)
        }
    }

    pub fn long_path(path: &Path) -> Result<std::path::PathBuf, ClientError> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            let len =
                windows::Win32::Storage::FileSystem::GetLongPathNameW(PCWSTR(wide.as_ptr()), None);
            if len == 0 {
                return Ok(path.to_path_buf());
            }
            let mut buf = vec![0u16; len as usize];
            let written = windows::Win32::Storage::FileSystem::GetLongPathNameW(
                PCWSTR(wide.as_ptr()),
                Some(buf.as_mut_slice()),
            );
            if written == 0 {
                return Ok(path.to_path_buf());
            }
            let s = String::from_utf16_lossy(&buf[..written as usize]);
            Ok(Path::new(&s).to_path_buf())
        }
    }

    pub fn final_path_by_handle(handle: HANDLE) -> Result<std::path::PathBuf, ClientError> {
        unsafe {
            let mut buf = vec![0u16; 512];
            for _ in 0..8 {
                let len = GetFinalPathNameByHandleW(
                    handle,
                    &mut buf,
                    GETFINALPATHNAMEBYHANDLE_FLAGS(VOLUME_NAME_DOS.0),
                );
                if len == 0 {
                    return Err(ClientError::api("profile_acl_unsafe", "final path failed"));
                }
                let len = len as usize;
                if len < buf.len() {
                    let path = String::from_utf16_lossy(&buf[..len]);
                    let stripped = path
                        .strip_prefix(r"\\?\")
                        .or_else(|| path.strip_prefix(r"\\.\UNC\"))
                        .unwrap_or(&path);
                    return Ok(std::path::PathBuf::from(stripped));
                }
                buf.resize(len + 1, 0);
            }
            Err(ClientError::api(
                "profile_acl_unsafe",
                "final path buffer overflow",
            ))
        }
    }

    pub fn apply_protected_dacl_current_user(handle: HANDLE) -> Result<(), ClientError> {
        let sid = current_user_sid_string()?;
        let sddl = format!("O:{sid}D:P(A;OICI;FA;;;{sid})");
        let wide: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
        unsafe {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide.as_ptr()),
                1,
                &mut sd,
                None,
            )
            .map_err(|e| ClientError::api("profile_acl_unsafe", format!("sddl: {e}")))?;
            let _guard = SecurityDescriptorGuard(sd);
            let mut owner = PSID::default();
            let mut owner_defaulted = windows::Win32::Foundation::BOOL::default();
            let mut dacl_present = windows::Win32::Foundation::BOOL::default();
            let mut dacl: *mut ACL = std::ptr::null_mut();
            GetSecurityDescriptorOwner(sd, &mut owner, &mut owner_defaulted)
                .map_err(|e| ClientError::api("profile_acl_unsafe", format!("sd owner: {e}")))?;
            let mut dacl_defaulted = windows::Win32::Foundation::BOOL::default();
            GetSecurityDescriptorDacl(sd, &mut dacl_present, &mut dacl, &mut dacl_defaulted)
                .map_err(|e| ClientError::api("profile_acl_unsafe", format!("sd dacl: {e}")))?;
            SetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION
                    | DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION,
                owner,
                PSID::default(),
                Some(dacl),
                None,
            )
            .ok()
            .map_err(|e| ClientError::api("profile_acl_unsafe", format!("set security: {e}")))?;
        }
        Ok(())
    }

    pub fn create_protected_directory(path: &Path) -> Result<(), ClientError> {
        if path.exists() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            create_protected_directory(parent)?;
        }
        let sid = current_user_sid_string()?;
        let sddl = format!("O:{sid}D:P(A;OICI;FA;;;{sid})");
        let wide_sddl: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
        let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide_sddl.as_ptr()),
                1,
                &mut sd,
                None,
            )
            .map_err(|e| ClientError::api("profile_acl_unsafe", format!("sddl: {e}")))?;
            let _guard = SecurityDescriptorGuard(sd);
            let attrs = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: false.into(),
            };
            // A concurrent starter may create the directory first. The caller still verifies it.
            if let Err(error) = CreateDirectoryW(PCWSTR(wide_path.as_ptr()), Some(&attrs)) {
                if error.code() != ERROR_ALREADY_EXISTS.to_hresult() {
                    return Err(ClientError::api(
                        "profile_acl_unsafe",
                        format!("create dir failed: {error}"),
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn write_protected_file(path: &Path, bytes: &[u8]) -> Result<(), ClientError> {
        use std::io::Write;

        if path.exists() {
            std::fs::remove_file(path)
                .map_err(|e| ClientError::api("profile_acl_unsafe", format!("remove file: {e}")))?;
        }
        if let Some(parent) = path.parent() {
            if !parent.exists() {
                create_protected_directory(parent)?;
            }
        }
        let mut file = create_new_protected_file(path)?;
        file.write_all(bytes)
            .map_err(|e| ClientError::api("profile_acl_unsafe", format!("write file: {e}")))?;
        file.sync_all()
            .map_err(|e| ClientError::api("profile_acl_unsafe", format!("flush file: {e}")))
    }

    pub fn create_new_protected_file(path: &Path) -> Result<std::fs::File, ClientError> {
        create_protected_file_handle(path, CREATE_NEW)
    }

    pub fn open_protected_owner_lock(path: &Path) -> Result<std::fs::File, ClientError> {
        let file =
            create_protected_file_handle(path, windows::Win32::Storage::FileSystem::OPEN_ALWAYS)?;
        let handle = HANDLE(file.as_raw_handle());
        verify_regular_file(handle)?;
        verify_owner_and_dacl(handle)?;
        Ok(file)
    }

    fn create_protected_file_handle(
        path: &Path,
        disposition: windows::Win32::Storage::FileSystem::FILE_CREATION_DISPOSITION,
    ) -> Result<std::fs::File, ClientError> {
        let sid = current_user_sid_string()?;
        let sddl = format!("O:{sid}D:P(A;;FA;;;{sid})");
        let wide_sddl: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
        let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide_sddl.as_ptr()),
                1,
                &mut sd,
                None,
            )
            .map_err(|e| ClientError::api("profile_acl_unsafe", format!("sddl: {e}")))?;
            let _guard = SecurityDescriptorGuard(sd);
            let attrs = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: false.into(),
            };
            let handle = CreateFileW(
                PCWSTR(wide_path.as_ptr()),
                (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                FILE_SHARE_MODE(0),
                Some(&attrs),
                disposition,
                FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
            .map_err(|e| {
                if disposition == windows::Win32::Storage::FileSystem::OPEN_ALWAYS
                    && e.code() == ERROR_SHARING_VIOLATION.to_hresult()
                {
                    ClientError::api("profile_locked", "profile already has an owner")
                } else {
                    ClientError::api("profile_acl_unsafe", format!("create file failed: {e}"))
                }
            })?;
            Ok(std::fs::File::from_raw_handle(handle.0))
        }
    }

    unsafe fn security_descriptor_control(sd: PSECURITY_DESCRIPTOR) -> Result<u16, ClientError> {
        let mut control = 0u16;
        let mut revision = 0u32;
        GetSecurityDescriptorControl(sd, &mut control, &mut revision).map_err(|e| {
            ClientError::api("profile_acl_unsafe", format!("sd control failed: {e}"))
        })?;
        Ok(control)
    }
}
