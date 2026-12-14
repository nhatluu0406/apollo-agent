use std::path::Path;

use crate::error::ClientError;

pub fn validate_profile_root(path: &Path) -> Result<(), ClientError> {
    if !path.exists() {
        return Err(ClientError::Message(format!(
            "profile path missing: {}",
            path.display()
        )));
    }
    #[cfg(windows)]
    windows_check(path)?;
    Ok(())
}

#[cfg(windows)]
fn windows_check(path: &Path) -> Result<(), ClientError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_NONE, OPEN_EXISTING,
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let handle = CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
        .map_err(|e| ClientError::Message(format!("profile open failed: {e}")))?;

        let mut info = windows::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION::default();
        windows::Win32::Storage::FileSystem::GetFileInformationByHandle(handle, &mut info)
            .map_err(|e| ClientError::Message(format!("profile info failed: {e}")))?;
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            return Err(ClientError::Message("profile_path_reparse_point".into()));
        }

        super::win::verify_owner_and_dacl(handle)?;
        let _ = windows::Win32::Foundation::CloseHandle(handle);
    }
    Ok(())
}

#[cfg(windows)]
pub mod win {
    use crate::error::ClientError;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, GetSecurityInfo, SE_FILE_OBJECT,
    };
    use windows::Win32::Security::{
        EqualSid, GetSecurityDescriptorControl, GetTokenInformation, TokenUser,
        DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        SE_DACL_PROTECTED, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const SE_DACL_PRESENT: u16 = 0x0004;

    pub fn verify_owner_and_dacl(handle: HANDLE) -> Result<(), ClientError> {
        unsafe {
            let mut owner = PSID(std::ptr::null_mut());
            let mut dacl: *mut windows::Win32::Security::ACL = std::ptr::null_mut();
            let mut sd = PSECURITY_DESCRIPTOR(std::ptr::null_mut());
            let security_rc = GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                Some(&mut owner as *mut _ as *mut _),
                None,
                Some(&mut dacl as *mut _),
                None,
                Some(&mut sd as *mut _),
            );
            if security_rc.is_err() {
                return Err(ClientError::Message(format!(
                    "acl read failed: {}",
                    security_rc.0
                )));
            }

            let current = current_user_sid()?;
            if owner.0.is_null() || EqualSid(owner, current).is_err() {
                return Err(ClientError::Message("profile_acl_unsafe".into()));
            }

            let control = security_descriptor_control(sd)?;
            if control & SE_DACL_PROTECTED.0 == 0 || control & SE_DACL_PRESENT == 0 {
                return Err(ClientError::Message("profile_acl_unsafe".into()));
            }
            if dacl.is_null() {
                return Err(ClientError::Message("profile_acl_unsafe".into()));
            }
        }
        Ok(())
    }

    pub fn current_user_sid() -> Result<PSID, ClientError> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
                .map_err(|e| ClientError::Message(format!("token open failed: {e}")))?;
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
            .map_err(|e| ClientError::Message(format!("token user failed: {e}")))?;
            let user = &*(buf.as_ptr() as *const windows::Win32::Security::TOKEN_USER);
            Ok(user.User.Sid)
        }
    }

    pub fn current_user_sid_string() -> Result<String, ClientError> {
        sid_to_string(current_user_sid()?)
    }

    pub fn sid_to_string(sid: PSID) -> Result<String, ClientError> {
        unsafe {
            let mut out = PWSTR::null();
            ConvertSidToStringSidW(sid, &mut out)
                .map_err(|e| ClientError::Message(format!("sid stringify failed: {e}")))?;
            let s = out
                .to_string()
                .map_err(|e| ClientError::Message(e.to_string()))?;
            let _ = windows::Win32::Foundation::LocalFree(windows::Win32::Foundation::HLOCAL(
                out.0 as _,
            ));
            Ok(s)
        }
    }

    unsafe fn security_descriptor_control(sd: PSECURITY_DESCRIPTOR) -> Result<u16, ClientError> {
        let mut control = 0u16;
        let mut revision = 0u32;
        GetSecurityDescriptorControl(sd, &mut control, &mut revision)
            .map_err(|e| ClientError::Message(format!("sd control failed: {e}")))?;
        Ok(control)
    }
}
