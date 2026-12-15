#![cfg(windows)]

//! C1 Windows acceptance matrix checks (in-process / synthetic where noted).

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_client::profile;
use apollo_core::protocol::{Range, Version};
use apollo_core::wire::{Discovery, ServiceState, Status};
use apollo_service::bootstrap::{start_service, RunningService};
use reqwest::header::{AUTHORIZATION, HOST};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

async fn prepare_mock_discovery_root(name: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempdir().unwrap();
    let root = dir.path().join(name);
    let service = start_service(&root).await.unwrap();
    shutdown_with_deadline(service).await;
    (dir, root)
}

fn profile_id_from_root(root: &std::path::Path) -> Uuid {
    #[derive(serde::Deserialize)]
    struct StoredProfile {
        profile_id: Uuid,
    }
    let bytes = std::fs::read(root.join("profile.json")).expect("profile.json");
    serde_json::from_slice::<StoredProfile>(&bytes)
        .expect("parse profile.json")
        .profile_id
}

fn write_discovery_file(root: &std::path::Path, disc: &Discovery) {
    let bytes = serde_json::to_vec_pretty(disc).expect("serialize discovery");
    apollo_client::profile::win::write_protected_file(
        &root.join("runtime").join("endpoint.json"),
        &bytes,
    )
    .expect("protected discovery write");
}

const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(5);

async fn shutdown_with_deadline(service: RunningService) {
    tokio::time::timeout(SHUTDOWN_DEADLINE, service.shutdown())
        .await
        .expect("shutdown deadline")
        .expect("shutdown ok");
}

async fn raw_get(
    disc: &Discovery,
    ca_pem: &str,
    build: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
) -> (reqwest::StatusCode, String) {
    apollo_client::crypto::ensure_rustls_provider();
    let mut roots = rustls::RootCertStore::empty();
    let mut reader = std::io::Cursor::new(ca_pem.as_bytes());
    for cert in rustls_pemfile::certs(&mut reader) {
        roots.add(cert.unwrap()).unwrap();
    }
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.enable_early_data = false;
    config.resumption = rustls::client::Resumption::disabled();
    let client = reqwest::Client::builder()
        .use_preconfigured_tls(config)
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();

    let url = format!("https://{}:{}/v1/status", disc.host, disc.port);
    let host = format!("{}:{}", disc.host, disc.port);
    let req = build(client.get(&url).header(HOST, &host));
    let resp = req.send().await.unwrap();
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    (status, body)
}

/// Matrix 4a — single-account Windows Authz evaluation against the live `endpoint.json`
/// security descriptor (owner token allowed; synthetic non-owner SID + ordinary groups denied;
/// positive control via in-memory descriptor allowed).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_4a_discovery_acl_authz_single_account() {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        LocalFree, ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE, HLOCAL, LUID,
    };
    use windows::Win32::Security::Authorization::{
        AuthzAccessCheck, AuthzAddSidsToContext, AuthzFreeContext, AuthzFreeResourceManager,
        AuthzInitializeContextFromSid, AuthzInitializeContextFromToken,
        AuthzInitializeResourceManager, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        ConvertStringSidToSidW, GetSecurityInfo, AUTHZ_ACCESS_CHECK_FLAGS, AUTHZ_ACCESS_REPLY,
        AUTHZ_ACCESS_REQUEST, AUTHZ_AUDIT_EVENT_HANDLE, AUTHZ_CLIENT_CONTEXT_HANDLE,
        AUTHZ_RESOURCE_MANAGER_HANDLE, AUTHZ_RM_FLAG_NO_AUDIT, AUTHZ_SKIP_TOKEN_GROUPS,
        SE_FILE_OBJECT,
    };
    use windows::Win32::Security::{
        EqualSid, ACL, DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION,
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SID_AND_ATTRIBUTES, TOKEN_QUERY,
    };
    use windows::Win32::Storage::FileSystem::{FILE_GENERIC_READ, FILE_READ_DATA};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const SE_GROUP_ENABLED: u32 = 0x0000_0004;
    const SYNTHETIC_NON_OWNER_SID: &str = "S-1-5-21-3623811015-3361044348-30300820-1001";
    const ORDINARY_GROUP_SIDS: [&str; 3] = [
        "S-1-1-0",      // Everyone
        "S-1-5-11",     // Authenticated Users
        "S-1-5-32-545", // BUILTIN\Users
    ];

    struct LocalFreeSd(PSECURITY_DESCRIPTOR);
    impl Drop for LocalFreeSd {
        fn drop(&mut self) {
            if !self.0 .0.is_null() {
                unsafe {
                    let _ = LocalFree(HLOCAL(self.0 .0));
                }
            }
        }
    }

    struct LocalFreeSid(PSID);
    impl Drop for LocalFreeSid {
        fn drop(&mut self) {
            if !self.0 .0.is_null() {
                unsafe {
                    let _ = LocalFree(HLOCAL(self.0 .0));
                }
            }
        }
    }

    struct AuthzRmGuard(AUTHZ_RESOURCE_MANAGER_HANDLE);
    impl Drop for AuthzRmGuard {
        fn drop(&mut self) {
            if !self.0 .0.is_null() {
                unsafe {
                    let _ = AuthzFreeResourceManager(self.0);
                }
            }
        }
    }

    struct AuthzCtxGuard(AUTHZ_CLIENT_CONTEXT_HANDLE);
    impl Drop for AuthzCtxGuard {
        fn drop(&mut self) {
            if !self.0 .0.is_null() {
                unsafe {
                    let _ = AuthzFreeContext(self.0);
                }
            }
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum AuthzDecision {
        Allowed(u32),
        Denied,
    }

    fn parse_sid(sddl_sid: &str) -> LocalFreeSid {
        let wide: Vec<u16> = std::ffi::OsStr::new(sddl_sid)
            .encode_wide()
            .chain([0])
            .collect();
        let mut sid = PSID::default();
        unsafe {
            ConvertStringSidToSidW(PCWSTR(wide.as_ptr()), &mut sid)
                .unwrap_or_else(|e| panic!("ConvertStringSidToSidW({sddl_sid}) failed: {e}"));
        }
        assert!(!sid.0.is_null(), "parsed SID must be non-null");
        LocalFreeSid(sid)
    }

    fn evaluate_file_access(
        ctx: AUTHZ_CLIENT_CONTEXT_HANDLE,
        sd: PSECURITY_DESCRIPTOR,
        desired_access: u32,
    ) -> Result<AuthzDecision, String> {
        let request = AUTHZ_ACCESS_REQUEST {
            DesiredAccess: desired_access,
            ..Default::default()
        };
        let mut granted_mask = [0u32; 1];
        let mut error_code = [u32::MAX; 1];
        let mut reply = AUTHZ_ACCESS_REPLY {
            ResultListLength: 1,
            GrantedAccessMask: granted_mask.as_mut_ptr(),
            SaclEvaluationResults: std::ptr::null_mut(),
            Error: error_code.as_mut_ptr(),
        };
        unsafe {
            AuthzAccessCheck(
                AUTHZ_ACCESS_CHECK_FLAGS::default(),
                ctx,
                &request,
                AUTHZ_AUDIT_EVENT_HANDLE::default(),
                sd,
                None,
                &mut reply,
                None,
            )
            .map_err(|e| format!("AuthzAccessCheck API error: {e}"))?;
        }
        match error_code[0] {
            code if code == ERROR_SUCCESS.0
                && (granted_mask[0] & desired_access) == desired_access =>
            {
                Ok(AuthzDecision::Allowed(granted_mask[0]))
            }
            code if code == ERROR_ACCESS_DENIED.0 && granted_mask[0] == 0 => {
                Ok(AuthzDecision::Denied)
            }
            other => Err(format!(
                "unexpected Authz decision: error={other}, granted=0x{:x}, desired=0x{:x}",
                granted_mask[0], desired_access
            )),
        }
    }

    let dir = tempdir().unwrap();
    let root = dir.path().join("authz-4a");
    let service = start_service(&root).await.unwrap();
    let endpoint_path = root.join("runtime").join("endpoint.json");
    assert!(
        endpoint_path.is_file(),
        "published endpoint.json must exist"
    );

    // Open the live discovery file through a handle and verify its owner-only protected DACL.
    let file_handle = profile::win::open_file_read_validate(&endpoint_path)
        .expect("open live endpoint.json handle");
    let _file_guard = profile::win::HandleGuard(file_handle);
    profile::win::verify_regular_file(file_handle).expect("endpoint.json must be a regular file");
    profile::win::verify_owner_and_dacl(file_handle)
        .expect("endpoint.json must have owner-only protected DACL");

    // Extract the live security descriptor (owner + group + DACL) from the same handle.
    let mut live_owner = PSID::default();
    let mut live_dacl: *mut ACL = std::ptr::null_mut();
    let mut live_sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetSecurityInfo(
            file_handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut live_owner),
            None,
            Some(&mut live_dacl),
            None,
            Some(&mut live_sd),
        )
        .ok()
        .expect("GetSecurityInfo on live endpoint.json");
    }
    let _live_sd_guard = LocalFreeSd(live_sd);
    assert!(!live_owner.0.is_null(), "live owner SID must be present");
    assert!(!live_dacl.is_null(), "live DACL must be present");

    let current_owner = profile::win::current_user_sid_owned().expect("current user SID");
    let current_owner_str =
        profile::win::current_user_sid_string().expect("current user SID string");
    unsafe {
        EqualSid(live_owner, current_owner.as_psid())
            .expect("live endpoint.json owner SID must match current user");
    }

    // Initialize Authz resource manager (no SeAuditPrivilege required).
    let mut rm = AUTHZ_RESOURCE_MANAGER_HANDLE::default();
    unsafe {
        AuthzInitializeResourceManager(
            AUTHZ_RM_FLAG_NO_AUDIT.0,
            None,
            None,
            None,
            PCWSTR::null(),
            &mut rm,
        )
        .expect("AuthzInitializeResourceManager");
    }
    let _rm_guard = AuthzRmGuard(rm);

    // Positive subject: current owner's real process token.
    let mut proc_token = HANDLE::default();
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut proc_token)
            .expect("OpenProcessToken");
    }
    let _token_guard = profile::win::HandleGuard(proc_token);
    let mut owner_ctx = AUTHZ_CLIENT_CONTEXT_HANDLE::default();
    unsafe {
        AuthzInitializeContextFromToken(
            0,
            proc_token,
            rm,
            None,
            LUID::default(),
            None,
            &mut owner_ctx,
        )
        .expect("AuthzInitializeContextFromToken");
    }
    let _owner_ctx_guard = AuthzCtxGuard(owner_ctx);

    // Negative subject: distinct synthetic non-owner SID with AUTHZ_SKIP_TOKEN_GROUPS
    // plus explicitly modeled ordinary standard-user groups (Everyone, Authenticated Users, Users).
    let synthetic_sid = parse_sid(SYNTHETIC_NON_OWNER_SID);
    assert!(
        unsafe { EqualSid(synthetic_sid.0, live_owner) }.is_err(),
        "synthetic non-owner SID must differ from live owner SID"
    );
    let mut bare_non_owner_ctx = AUTHZ_CLIENT_CONTEXT_HANDLE::default();
    unsafe {
        AuthzInitializeContextFromSid(
            AUTHZ_SKIP_TOKEN_GROUPS,
            synthetic_sid.0,
            rm,
            None,
            LUID::default(),
            None,
            &mut bare_non_owner_ctx,
        )
        .expect("AuthzInitializeContextFromSid");
    }
    let _bare_non_owner_guard = AuthzCtxGuard(bare_non_owner_ctx);

    let group_sids: Vec<LocalFreeSid> = ORDINARY_GROUP_SIDS.iter().map(|s| parse_sid(s)).collect();
    let group_attrs: Vec<SID_AND_ATTRIBUTES> = group_sids
        .iter()
        .map(|sid| SID_AND_ATTRIBUTES {
            Sid: sid.0,
            Attributes: SE_GROUP_ENABLED,
        })
        .collect();
    let mut modeled_non_owner_ctx = AUTHZ_CLIENT_CONTEXT_HANDLE::default();
    unsafe {
        AuthzAddSidsToContext(
            bare_non_owner_ctx,
            Some(group_attrs.as_ptr()),
            group_attrs.len() as u32,
            None,
            0,
            &mut modeled_non_owner_ctx,
        )
        .expect("AuthzAddSidsToContext with ordinary standard-user groups");
    }
    let _modeled_non_owner_guard = AuthzCtxGuard(modeled_non_owner_ctx);

    // Evaluate live endpoint.json descriptor for both FILE_GENERIC_READ and FILE_READ_DATA.
    for desired in [FILE_GENERIC_READ.0, FILE_READ_DATA.0] {
        let owner_decision =
            evaluate_file_access(owner_ctx, live_sd, desired).expect("owner authz check");
        assert!(
            matches!(owner_decision, AuthzDecision::Allowed(_)),
            "owner must be allowed read access (mask=0x{desired:x}), got {owner_decision:?}"
        );

        let bare_decision = evaluate_file_access(bare_non_owner_ctx, live_sd, desired)
            .expect("bare non-owner authz check");
        assert_eq!(
            bare_decision,
            AuthzDecision::Denied,
            "bare synthetic non-owner must be denied read access (mask=0x{desired:x})"
        );

        let modeled_decision = evaluate_file_access(modeled_non_owner_ctx, live_sd, desired)
            .expect("modeled non-owner authz check");
        assert_eq!(
            modeled_decision,
            AuthzDecision::Denied,
            "modeled non-owner with ordinary groups must be denied read access (mask=0x{desired:x})"
        );
    }

    // Positive control: in-memory security descriptor granting the synthetic non-owner FR.
    // The live endpoint.json ACL is never modified.
    let control_sddl = format!(
        "O:{current_owner_str}G:{current_owner_str}D:P(A;;FA;;;{current_owner_str})(A;;FR;;;{SYNTHETIC_NON_OWNER_SID})"
    );
    let control_sddl_w: Vec<u16> = control_sddl.encode_utf16().chain([0]).collect();
    let mut control_sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(control_sddl_w.as_ptr()),
            1,
            &mut control_sd,
            None,
        )
        .expect("ConvertStringSecurityDescriptorToSecurityDescriptorW for positive control");
    }
    let _control_sd_guard = LocalFreeSd(control_sd);

    for desired in [FILE_GENERIC_READ.0, FILE_READ_DATA.0] {
        let control_decision = evaluate_file_access(modeled_non_owner_ctx, control_sd, desired)
            .expect("positive control authz check");
        assert!(
            matches!(control_decision, AuthzDecision::Allowed(_)),
            "in-memory positive control must allow synthetic non-owner read (mask=0x{desired:x}), got {control_decision:?}"
        );
    }

    // Re-verify live endpoint.json ACL remains strictly owner-only.
    profile::win::verify_owner_and_dacl(file_handle)
        .expect("live endpoint.json ACL must remain untouched");

    shutdown_with_deadline(service).await;
}

/// Matrix 4b — same user; API rejection (not cross-user).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_4b_api_rejections_same_user() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("api-neg");
    let service = start_service(&root).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let disc = profile::read_discovery(&root).unwrap();
    let ca = disc.tls_ca_cert_pem.clone();
    let bearer = disc.bearer_token.clone();
    let instance = disc.instance_id;

    let profile_id_str = disc.profile_id.to_string();
    let assert_no_disclosure = |body: &str| {
        assert!(
            !body.contains(&bearer),
            "response must not disclose bearer token"
        );
        assert!(
            !body.contains(&profile_id_str),
            "response must not disclose profile_id"
        );
        assert!(
            !body.contains("\"state\""),
            "response must not disclose status payload"
        );
    };

    let (code, body) = raw_get(&disc, &ca, |r| {
        r.header(AUTHORIZATION, "Bearer wrong-token")
            .header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::UNAUTHORIZED);
    assert!(body.contains("invalid_credential"));
    assert_no_disclosure(&body);

    let (code, body) = raw_get(&disc, &ca, |r| {
        r.header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::UNAUTHORIZED);
    assert!(body.contains("invalid_credential"));
    assert_no_disclosure(&body);

    let (code, body) = raw_get(&disc, &ca, |r| {
        r.header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
            .header(HOST, "evil.local:1")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::FORBIDDEN);
    assert!(body.contains("invalid_host"));
    assert_no_disclosure(&body);

    let (code, body) = raw_get(&disc, &ca, |r| {
        r.header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
            .header("Origin", "http://evil.local")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::FORBIDDEN);
    assert!(body.contains("origin_not_allowed"));
    assert_no_disclosure(&body);

    let (code, body) = raw_get(&disc, &ca, |r| {
        r.header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
            .header("Sec-Fetch-Site", "cross-site")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::FORBIDDEN);
    assert!(body.contains("origin_not_allowed"));
    assert_no_disclosure(&body);

    // Confirm a valid authenticated request still succeeds after all rejections.
    let valid_status = ApiClient::connect(&root)
        .await
        .expect("valid client after rejections")
        .status()
        .await
        .expect("valid status after rejections");
    assert_eq!(valid_status.data.profile_id, disc.profile_id);
    assert_eq!(valid_status.data.instance_id, instance);

    shutdown_with_deadline(service).await;
}

/// Matrix 7 — negative protocol negotiation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_7_protocol_negotiation_rejects() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("proto-neg");
    let service = start_service(&root).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let disc = profile::read_discovery(&root).unwrap();
    let ca = disc.tls_ca_cert_pem.clone();
    let bearer = disc.bearer_token.clone();
    let instance = disc.instance_id;

    let (code, body) = raw_get(&disc, &ca, |r| {
        r.header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "9.0")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::BAD_REQUEST);
    assert!(body.contains("protocol_major_incompatible"));

    let (code, body) = raw_get(&disc, &ca, |r| {
        r.header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "1.99")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::BAD_REQUEST);
    assert!(body.contains("protocol_minor_unsupported"));

    shutdown_with_deadline(service).await;
}

/// Matrix 2 — ancestor junction into profile path rejected at start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_2_ancestor_junction_rejected() {
    let dir = tempdir().unwrap();
    let parent = dir.path().join("parent");
    let root = parent.join("profile");
    let service = start_service(&root).await.unwrap();
    shutdown_with_deadline(service).await;

    let junction = dir.path().join("via");
    let out = Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &junction.to_string_lossy(),
            &parent.to_string_lossy(),
        ])
        .output()
        .expect("mklink ancestor");
    assert!(out.status.success(), "mklink failed: {:?}", out.stderr);

    let via_root = junction.join("profile");
    match start_service(&via_root).await {
        Err(e) => assert!(e.to_string().contains("profile_path_reparse_point")),
        Ok(_) => panic!("ancestor junction start must fail"),
    }
}

/// Matrix 2 — leaf junction rejected at start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_2_leaf_junction_rejected() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("real");
    let service = start_service(&root).await.unwrap();
    shutdown_with_deadline(service).await;

    let link = dir.path().join("leaf-link");
    let out = Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &link.to_string_lossy(),
            &root.to_string_lossy(),
        ])
        .output()
        .expect("mklink");
    assert!(out.status.success(), "mklink failed: {:?}", out.stderr);

    match start_service(&link).await {
        Err(e) => assert!(e.to_string().contains("profile_path_reparse_point")),
        Ok(_) => panic!("junction start must fail"),
    }
}

/// Matrix 2 — case alias hits same lock while owner holds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_2_case_alias_profile_locked() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("CaseAlias");
    let service = start_service(&root).await.unwrap();
    let alias = std::path::PathBuf::from(root.to_string_lossy().to_ascii_lowercase());
    match start_service(&alias).await {
        Err(e) => assert!(e.to_string().contains("profile_locked")),
        Ok(_) => panic!("expected profile_locked"),
    }
    shutdown_with_deadline(service).await;
}

/// Matrix 3 — ACL drift on runtime/ and endpoint.json.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_3_acl_drift_runtime_and_endpoint() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("acl-sub");
    let service = start_service(&root).await.unwrap();
    shutdown_with_deadline(service).await;

    let runtime = root.join("runtime");
    assert!(Command::new("icacls")
        .arg(&runtime)
        .args(["/grant", "Users:(OI)(CI)M"])
        .status()
        .unwrap()
        .success());
    match start_service(&root).await {
        Err(e) => assert!(e.to_string().contains("profile_acl_unsafe")),
        Ok(_) => panic!("runtime drift must fail"),
    }
    let after = Command::new("icacls")
        .arg(&runtime)
        .output()
        .expect("icacls after rejection");
    assert!(after.status.success());
    let mark = String::from_utf8_lossy(&after.stdout);
    assert!(
        mark.contains("Users") && mark.contains("(M)"),
        "runtime ACL was rewritten: {mark}"
    );

    let dir2 = tempdir().unwrap();
    let root2 = dir2.path().join("acl-ep");
    let service2 = start_service(&root2).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let endpoint = root2.join("runtime").join("endpoint.json");
    assert!(endpoint.exists());
    assert!(Command::new("icacls")
        .arg(&endpoint)
        .args(["/grant", "Users:M"])
        .status()
        .unwrap()
        .success());
    let err = profile::read_discovery(&root2).expect_err("endpoint drift");
    assert_eq!(err.code(), "profile_acl_unsafe");
    shutdown_with_deadline(service2).await;
}

/// Matrix 6b — warm client rediscovers after clean restart (same profile, new instance).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_6b_pooled_client_rediscovery_after_restart() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("rediscover");
    let service = start_service(&root).await.unwrap();
    let client = ApiClient::connect(&root).await.unwrap();
    client.status().await.unwrap();
    let profile_id = client.discovery().profile_id;
    let old_instance = client.discovery().instance_id;

    shutdown_with_deadline(service).await;
    let service2 = start_service(&root).await.unwrap();
    assert_eq!(service2.profile_id, profile_id);
    assert_ne!(service2.instance_id, old_instance);

    let status = client.status().await.expect("rediscovery after restart");
    assert_eq!(status.data.profile_id, profile_id);
    assert_eq!(status.data.instance_id, service2.instance_id);

    shutdown_with_deadline(service2).await;
}

/// Matrix 11 — HTTP_PROXY set; ApiClient still reaches loopback (no_proxy).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_11_proxy_env_ignored_by_client() {
    use std::net::Ipv4Addr;
    use tokio::net::TcpListener;

    let proxy_hits = Arc::new(AtomicUsize::new(0));
    let proxy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("proxy trap");
    let proxy_port = proxy.local_addr().unwrap().port();
    let hits = Arc::clone(&proxy_hits);
    let proxy_task = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Ok((_, _)) = proxy.accept().await {
                hits.fetch_add(1, Ordering::SeqCst);
            }
        })
        .await
        .ok();
    });

    std::env::set_var("HTTP_PROXY", format!("http://127.0.0.1:{proxy_port}"));
    std::env::set_var("HTTPS_PROXY", format!("http://127.0.0.1:{proxy_port}"));
    let dir = tempdir().unwrap();
    let root = dir.path().join("no-proxy");
    let service = start_service(&root).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let client = ApiClient::connect(&root)
        .await
        .expect("connect despite proxy env");
    client.status().await.expect("status");
    shutdown_with_deadline(service).await;
    std::env::remove_var("HTTP_PROXY");
    std::env::remove_var("HTTPS_PROXY");
    proxy_task.abort();
    assert_eq!(
        proxy_hits.load(Ordering::SeqCst),
        0,
        "client must not open proxy connections"
    );
}

/// Matrix 11 — authenticated fixture redirect; zero connections to redirect target.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_11_redirect_target_not_contacted() {
    use std::net::Ipv4Addr;
    use std::sync::Arc;
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    let redirect_hits = Arc::new(AtomicUsize::new(0));
    let trap = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("redirect trap");
    let trap_port = trap.local_addr().unwrap().port();
    let hits = Arc::clone(&redirect_hits);
    let trap_task = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Ok((_, _)) = trap.accept().await {
                hits.fetch_add(1, Ordering::SeqCst);
            }
        })
        .await
        .ok();
    });

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("mock bind");
    let mock_port = listener.local_addr().unwrap().port();
    let mut params = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "redirect-fixture");
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap();
    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    let cert_der = rustls::pki_types::CertificateDer::from(cert.der().to_vec());
    let ca_pem = cert.pem();
    apollo_client::crypto::ensure_rustls_provider();
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let cfg = rustls::ServerConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(cfg));
    let redirect_to = format!("http://127.0.0.1:{trap_port}/trap");
    let server = tokio::spawn(async move {
        if let Ok((tcp, _)) = listener.accept().await {
            if let Ok(mut tls) = acceptor.accept(tcp).await {
                let mut buf = [0u8; 2048];
                let n = tls.read(&mut buf).await.unwrap_or(0);
                assert!(
                    std::str::from_utf8(&buf[..n])
                        .unwrap_or("")
                        .contains("GET /v1/status"),
                    "expected single status request, got {n} bytes"
                );
                let body = r#"{"data":{"profile_id":"00000000-0000-0000-0000-000000000000","instance_id":"00000000-0000-0000-0000-000000000000"}}"#;
                let response = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {redirect_to}\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = tls.write_all(response.as_bytes()).await;
            }
        }
    });

    let (_dir, root) = prepare_mock_discovery_root("redirect").await;
    let profile_id = profile_id_from_root(&root);
    let bearer = "fixture-bearer";
    let disc = Discovery {
        discovery_version: 1,
        scheme: "https".into(),
        host: "127.0.0.1".into(),
        port: mock_port,
        profile_id,
        instance_id: Uuid::new_v4(),
        tls_ca_cert_pem: ca_pem,
        bearer_token: bearer.into(),
        protocol_version: Version { major: 1, minor: 0 },
        started_at: chrono::Utc::now().to_rfc3339(),
        pid: std::process::id(),
    };
    write_discovery_file(&root, &disc);
    let err = match ApiClient::connect(&root).await {
        Err(e) => e,
        Ok(_) => panic!("redirect must not be followed"),
    };
    assert!(
        err.code() == "transport_interrupted"
            || err.code() == "invalid_request"
            || err.code().contains("redirect"),
        "code={}",
        err.code()
    );
    server.await.expect("mock server");
    trap_task.abort();
    assert_eq!(
        redirect_hits.load(Ordering::SeqCst),
        0,
        "redirect target must see zero connections"
    );
}

/// Matrix 7 — client bootstrap rejects disjoint server protocol range (mock fixture).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_7_client_bootstrap_disjoint_range_rejected() {
    use std::net::Ipv4Addr;
    use std::sync::Arc;
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("mock bind");
    let mock_port = listener.local_addr().unwrap().port();
    let (_dir, root) = prepare_mock_discovery_root("proto-client").await;
    let profile_id = profile_id_from_root(&root);
    let instance_id = Uuid::new_v4();
    let params = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap();
    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    let cert_der = rustls::pki_types::CertificateDer::from(cert.der().to_vec());
    let ca_pem = cert.pem();
    apollo_client::crypto::ensure_rustls_provider();
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let cfg = rustls::ServerConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(cfg));
    let status = Status {
        profile_id,
        instance_id,
        service_version: "test".into(),
        protocol_range: Range {
            major: 2,
            min_minor: 0,
            max_minor: 0,
        },
        schema_version: 1,
        started_at: chrono::Utc::now().to_rfc3339(),
        state: ServiceState::Ready,
        extra: Default::default(),
    };
    let status_json =
        serde_json::to_string(&apollo_core::wire::DataEnvelope { data: status }).unwrap();
    let server = tokio::spawn(async move {
        if let Ok((tcp, _)) = listener.accept().await {
            if let Ok(mut tls) = acceptor.accept(tcp).await {
                let mut buf = [0u8; 2048];
                let _ = tls.read(&mut buf).await;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    status_json.len(),
                    status_json
                );
                let _ = tls.write_all(response.as_bytes()).await;
            }
        }
    });

    let disc = Discovery {
        discovery_version: 1,
        scheme: "https".into(),
        host: "127.0.0.1".into(),
        port: mock_port,
        profile_id,
        instance_id,
        tls_ca_cert_pem: ca_pem,
        bearer_token: "fixture-bearer".into(),
        protocol_version: Version { major: 1, minor: 0 },
        started_at: chrono::Utc::now().to_rfc3339(),
        pid: std::process::id(),
    };
    write_discovery_file(&root, &disc);
    let connect = ApiClient::connect(&root).await;
    let err = match connect {
        Err(e) => e,
        Ok(_) => panic!("disjoint protocol range"),
    };
    assert_eq!(err.code(), "protocol_major_incompatible");
    server.await.expect("mock server");
}

/// Matrix 9 — concurrent readers see only complete discovery JSON across replace.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_9_discovery_concurrent_reads_complete_records() {
    use std::sync::atomic::AtomicBool;

    let dir = tempdir().unwrap();
    let root = dir.path().join("disc-read");
    let service = start_service(&root).await.unwrap();
    let path = root.join("runtime").join("endpoint.json");
    let stop = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let path = path.clone();
        let stop = Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Ok(bytes) = std::fs::read(&path) {
                    serde_json::from_slice::<Discovery>(&bytes)
                        .expect("discovery JSON must always be complete");
                }
            }
        }));
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    shutdown_with_deadline(service).await;
    let service2 = start_service(&root).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    stop.store(true, Ordering::Relaxed);
    for handle in handles {
        handle.join().expect("reader thread");
    }
    shutdown_with_deadline(service2).await;
}

/// Holds `endpoint.json` open without `FILE_SHARE_DELETE` so real Windows
/// `MoveFileExW(..., MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`
/// fails with `ERROR_SHARING_VIOLATION` while concurrent readers can still read.
fn open_replace_blocker(path: &std::path::Path) -> apollo_client::profile::win::HandleGuard {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .expect("open discovery replace blocker");
    apollo_client::profile::win::HandleGuard(handle)
}

/// Matrix 9 — real Windows replace refusal keeps the prior published discovery record,
/// cleans up the failed staging temp file, keeps concurrent reads complete, and allows
/// a later publication to succeed once the blocker clears.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_9_discovery_replace_failure_keeps_prior_record() {
    use apollo_service::discovery;
    use std::sync::atomic::AtomicBool;

    let dir = tempdir().unwrap();
    let root = dir.path().join("disc-fail");
    let service = start_service(&root).await.unwrap();
    let before = profile::read_discovery(&root).unwrap();
    let endpoint_path = root.join("runtime").join("endpoint.json");

    let existing_instance = Uuid::new_v4();
    let existing_tmp = root
        .join("runtime")
        .join(format!("endpoint.{existing_instance}.tmp"));
    std::fs::write(&existing_tmp, b"existing staging file").unwrap();
    assert!(discovery::publish(
        &root,
        before.profile_id,
        existing_instance,
        before.port,
        &before.tls_ca_cert_pem,
        "collision-bearer",
    )
    .is_err());
    assert_eq!(
        std::fs::read(&existing_tmp).unwrap(),
        b"existing staging file"
    );

    let failed_instance = Uuid::new_v4();
    let later_instance = Uuid::new_v4();
    let stop = Arc::new(AtomicBool::new(false));
    let reads = Arc::new(AtomicUsize::new(0));
    let blocker = open_replace_blocker(&endpoint_path);
    let mut reader_handles = Vec::new();
    for _ in 0..4 {
        let root_clone = root.clone();
        let stop = Arc::clone(&stop);
        let reads = Arc::clone(&reads);
        let expected_profile = before.profile_id;
        let prior_instance = before.instance_id;
        reader_handles.push(std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !stop.load(Ordering::Relaxed) && std::time::Instant::now() < deadline {
                if let Ok(disc) = profile::read_discovery(&root_clone) {
                    assert_eq!(disc.profile_id, expected_profile);
                    assert_ne!(
                        disc.instance_id, failed_instance,
                        "failed publication must never be exposed to readers"
                    );
                    assert!(
                        disc.instance_id == prior_instance || disc.instance_id == later_instance,
                        "unexpected instance_id observed: {}",
                        disc.instance_id
                    );
                    reads.fetch_add(1, Ordering::Relaxed);
                }
            }
        }));
    }

    let ready = std::time::Instant::now();
    while reads.load(Ordering::Relaxed) == 0 {
        assert!(
            ready.elapsed() < Duration::from_secs(2),
            "concurrent readers must continue reading while replace blocker is held"
        );
        std::thread::sleep(Duration::from_millis(1));
    }

    let publish_err = discovery::publish(
        &root,
        before.profile_id,
        failed_instance,
        before.port,
        &before.tls_ca_cert_pem,
        "failed-replacement-bearer",
    )
    .expect_err("real Windows replace refusal must fail closed");
    assert!(
        format!("{publish_err:#}").contains("atomic discovery replace"),
        "original replace error must be preserved: {publish_err:#}"
    );

    let failed_tmp = root
        .join("runtime")
        .join(format!("endpoint.{failed_instance}.tmp"));
    assert!(
        !failed_tmp.exists(),
        "failed staging temp file must be cleaned up: {}",
        failed_tmp.display()
    );

    let after_fail = profile::read_discovery(&root).expect("prior discovery remains readable");
    assert_eq!(after_fail.instance_id, before.instance_id);
    assert_eq!(after_fail.profile_id, before.profile_id);
    assert_eq!(after_fail.bearer_token, before.bearer_token);
    assert_eq!(after_fail.port, before.port);

    drop(blocker);

    discovery::publish(
        &root,
        before.profile_id,
        later_instance,
        before.port,
        &before.tls_ca_cert_pem,
        "later-replacement-bearer",
    )
    .expect("subsequent discovery publication must succeed once blocker clears");

    let later_tmp = root
        .join("runtime")
        .join(format!("endpoint.{later_instance}.tmp"));
    assert!(
        !later_tmp.exists(),
        "successful publication must leave no staging temp file"
    );

    let after_later = profile::read_discovery(&root).expect("updated discovery readable");
    assert_eq!(after_later.instance_id, later_instance);
    assert_eq!(after_later.profile_id, before.profile_id);
    assert_eq!(after_later.bearer_token, "later-replacement-bearer");

    stop.store(true, Ordering::Relaxed);
    for handle in reader_handles {
        handle.join().expect("reader thread");
    }
    assert!(
        reads.load(Ordering::Relaxed) > 0,
        "concurrent readers must observe complete discovery records"
    );

    shutdown_with_deadline(service).await;
}
