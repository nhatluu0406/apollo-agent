#![cfg(windows)]
//! FD1.2a: workspace selection, locate, relocation, backup and restore, documents and
//! revisions, on disposable profiles (`contracts/v1/documents.md`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use apollo_core::documents::{
    BackupPlanRequest, CheckReason, CollectionRole, CreateBackup, CreateDocument, Creator,
    Existing, LocateWorkspace, MarkerState, OperationKind, OperationState, RelocateWorkspace,
    RestoreRevision, RestoreWorkspace, SelectMode, SelectWorkspace, UnavailableReason, Verdict,
    WorkspaceKind, WorkspaceSetup, WorkspaceState, WorkspaceTarget, WriteRevision,
};
use apollo_service::bootstrap::{
    start_service, start_service_with_metrics, ListenerMetrics, RunningService,
};
use apollo_service::workspace::fsops;
use apollo_service::workspace::{OperationHook, WsError};
use base64::Engine as _;
use uuid::Uuid;

fn canon(p: &Path) -> PathBuf {
    let c = std::fs::canonicalize(p).unwrap();
    PathBuf::from(c.to_string_lossy().trim_start_matches(r"\\?\").to_string())
}

struct Rig {
    _dir: tempfile::TempDir,
    base: PathBuf,
    data: PathBuf,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // A root with a protected current-user DACL, as Apollo creates (policy P2). Shared temp
        // folders may carry inherited write grants for other principals.
        let protected = dir.path().join("root");
        apollo_client::profile::win::create_protected_directory(&protected).unwrap();
        let base = canon(&protected);
        Self {
            data: base.join("data"),
            base,
            _dir: dir,
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.base.join(rel)
    }

    async fn start(&self) -> RunningService {
        start_service(&self.data).await.unwrap()
    }
}

/// A folder the current user owns, as Explorer creates one for a non-elevated user. An elevated
/// administrator on Windows Server (the hosted runner) gets `BUILTIN\Administrators` as the
/// default owner of `std::fs` directories, which the root check (rule 7) rejects before the
/// reason under test. See `test_folders_are_owned_by_the_current_user`.
fn owned_dir(p: &Path) {
    apollo_client::profile::win::create_protected_directory(p).unwrap();
}

fn ext(p: &Path) -> WorkspaceTarget {
    WorkspaceTarget::External {
        root: p.to_string_lossy().into_owned(),
    }
}

fn select(
    svc: &RunningService,
    target: WorkspaceTarget,
    mode: SelectMode,
    rev: u64,
    key: &str,
) -> Result<apollo_core::documents::WorkspaceSelection, WsError> {
    svc.workspaces.select(
        key,
        &SelectWorkspace {
            target,
            mode,
            expected_binding_rev: rev,
        },
    )
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn create_doc(
    svc: &RunningService,
    collection: Uuid,
    path: &str,
    body: &str,
    key: &str,
) -> Result<apollo_core::documents::RevisionReceipt, WsError> {
    svc.workspaces.create_document(
        collection,
        key,
        &CreateDocument {
            path: path.into(),
            slug: None,
            encoding: "base64".into(),
            bytes: b64(body.as_bytes()),
            sha256: fsops::sha256_hex(body.as_bytes()),
        },
    )
}

fn write_doc(
    svc: &RunningService,
    doc: Uuid,
    parent: u64,
    body: &str,
    key: &str,
) -> Result<apollo_core::documents::RevisionReceipt, WsError> {
    svc.workspaces.write_revision(
        doc,
        key,
        &WriteRevision {
            expected_parent: parent,
            encoding: "base64".into(),
            bytes: b64(body.as_bytes()),
            sha256: fsops::sha256_hex(body.as_bytes()),
        },
    )
}

fn content(svc: &RunningService, doc: Uuid, rev: u64) -> Result<String, WsError> {
    let c = svc.workspaces.content(doc, rev, None)?;
    Ok(String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(c.bytes)
            .unwrap(),
    )
    .unwrap())
}

fn wiki(svc: &RunningService) -> Uuid {
    svc.workspaces
        .list_collections()
        .unwrap()
        .items
        .into_iter()
        .find(|c| c.role == CollectionRole::Wiki)
        .unwrap()
        .collection_id
}

fn wait_op(svc: &RunningService, id: Uuid) -> apollo_core::documents::WorkspaceOperation {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let op = svc.workspaces.operation(id).unwrap();
        if op.state != OperationState::Running {
            return op;
        }
        assert!(Instant::now() < deadline, "operation did not finish");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn exec(svc: &RunningService, sql: &str) {
    svc.store
        .with_connection(|c| {
            c.execute_batch(sql)?;
            Ok(())
        })
        .unwrap();
}

fn no_probe_left(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .map(|it| {
            it.flatten().all(|e| {
                !e.file_name()
                    .to_string_lossy()
                    .starts_with(".apollo-probe-")
            })
        })
        .unwrap_or(true)
}

#[tokio::test]
async fn fresh_profile_status_never_creates_the_portable_root() {
    let rig = Rig::new();
    let svc = rig.start().await;
    let status = svc.workspaces.status().unwrap();
    assert_eq!(status.state, WorkspaceState::Unselected);
    assert_eq!(status.setup, WorkspaceSetup::FirstUse);
    assert_eq!(status.binding_rev, 0);
    assert!(status.portable_default_root.ends_with(r"\data\workspace"));
    assert!(!rig.data.join("workspace").exists());

    let check = svc
        .workspaces
        .check(&WorkspaceTarget::PortableDefault)
        .unwrap();
    assert_eq!(check.verdict, Verdict::Create);
    assert_eq!(check.existing, Existing::None);
    assert!(check.free_bytes.is_some());
    assert!(
        !rig.data.join("workspace").exists(),
        "check never creates the root"
    );
    assert!(no_probe_left(&rig.data));

    svc.store.register_fixture_project("p1").unwrap();
    assert_eq!(
        svc.workspaces.status().unwrap().setup,
        WorkspaceSetup::ExistingProfile
    );
    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn check_rejects_each_root_rule() {
    let rig = Rig::new();
    let svc = rig.start().await;
    let reason = |t: WorkspaceTarget| {
        svc.workspaces
            .check(&t)
            .map(|c| (c.verdict, c.existing, c.reason))
    };

    assert_eq!(
        svc.workspaces
            .check(&ext(Path::new(r"\\server\share\ws")))
            .unwrap_err(),
        WsError::RootInvalid(CheckReason::NotLocal)
    );
    assert_eq!(
        reason(ext(Path::new(r"C:\"))).unwrap().2,
        Some(CheckReason::DriveRoot)
    );
    assert_eq!(
        reason(ext(&rig.data.join("inner"))).unwrap().2,
        Some(CheckReason::InsideProfile)
    );
    assert_eq!(
        reason(ext(&rig.base)).unwrap().2,
        Some(CheckReason::ContainsProfile)
    );

    let file = rig.path("a-file");
    std::fs::write(&file, b"x").unwrap();
    assert_eq!(
        reason(ext(&file)).unwrap().2,
        Some(CheckReason::NotDirectory)
    );

    let scope = rig.path("scope");
    std::fs::create_dir_all(scope.join("sub")).unwrap();
    svc.store
        .register_fixture_project_with_scope("p1", &scope)
        .unwrap();
    assert_eq!(
        reason(ext(&scope.join("sub"))).unwrap().2,
        Some(CheckReason::OverlapsProject)
    );
    assert_eq!(
        reason(ext(&rig.path("scope-other"))).unwrap().0,
        Verdict::Create,
        "sibling prefix is not an overlap"
    );

    let full = rig.path("full");
    owned_dir(&full);
    std::fs::write(full.join("notes.txt"), b"x").unwrap();
    assert_eq!(
        reason(ext(&full)).unwrap(),
        (
            Verdict::Rejected,
            Existing::Unrecognized,
            Some(CheckReason::NotEmpty)
        )
    );
    assert!(no_probe_left(&full));

    let real = rig.path("real");
    std::fs::create_dir_all(real.join("ws")).unwrap();
    let junction = rig.path("via");
    let out = Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &junction.to_string_lossy(),
            &real.to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        reason(ext(&junction.join("ws"))).unwrap().2,
        Some(CheckReason::ReparsePoint)
    );
    assert_eq!(
        reason(ext(&junction)).unwrap().2,
        Some(CheckReason::ReparsePoint)
    );

    let unsafe_dir = rig.path("shared");
    owned_dir(&unsafe_dir);
    let out = Command::new("icacls")
        .args([
            &*unsafe_dir.to_string_lossy(),
            "/grant",
            "*S-1-5-32-545:(OI)(CI)M",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        reason(ext(&unsafe_dir)).unwrap().2,
        Some(CheckReason::AclUnsafe)
    );

    // An empty folder and an absent folder are both create targets.
    let empty = rig.path("empty");
    owned_dir(&empty);
    assert_eq!(reason(ext(&empty)).unwrap().0, Verdict::Create);
    assert_eq!(
        reason(ext(&rig.path("absent\\deeper"))).unwrap().0,
        Verdict::Create
    );
    assert!(!rig.path("absent").exists());
    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn select_create_binds_with_receipts_and_conflicts() {
    let rig = Rig::new();
    let svc = rig.start().await;
    let sel = select(
        &svc,
        WorkspaceTarget::PortableDefault,
        SelectMode::Create,
        0,
        "sel-1",
    )
    .unwrap();
    assert!(sel.created && !sel.replayed);
    assert_eq!(sel.binding_rev, 1);
    assert_eq!(sel.kind, WorkspaceKind::PortableDefault);
    let root = PathBuf::from(&sel.root);
    let marker = fsops::read_marker(&root).unwrap();
    assert_eq!(
        (marker.state, marker.copy_id, marker.profile_id),
        (MarkerState::Bound, sel.copy_id, svc.profile_id)
    );
    for d in fsops::LAYOUT_DIRS {
        assert!(root.join(d.replace('/', "\\")).is_dir(), "{d}");
    }
    assert!(fsops::acl_safe(&sel.root));
    let status = svc.workspaces.status().unwrap();
    assert_eq!(
        (status.state, status.setup),
        (WorkspaceState::Ready, WorkspaceSetup::Complete)
    );
    assert_eq!(svc.workspaces.list_collections().unwrap().items.len(), 2);

    let replay = select(
        &svc,
        WorkspaceTarget::PortableDefault,
        SelectMode::Create,
        0,
        "sel-1",
    )
    .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.workspace_id, sel.workspace_id);
    assert_eq!(
        select(&svc, ext(&rig.path("x")), SelectMode::Create, 0, "sel-1").unwrap_err(),
        WsError::IdempotencyConflict
    );
    assert_eq!(
        select(&svc, ext(&rig.path("x")), SelectMode::Create, 0, "sel-2").unwrap_err(),
        WsError::BindingConflict {
            expected: 0,
            current: 1
        }
    );
    assert!(matches!(
        select(&svc, ext(&rig.path("x")), SelectMode::Create, 1, "sel-3"),
        Err(WsError::AlreadySelected { binding_rev: 1, .. })
    ));
    assert_eq!(
        svc.workspaces
            .check(&WorkspaceTarget::PortableDefault)
            .unwrap()
            .verdict,
        Verdict::Reuse
    );
    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn missing_workspace_locate_start_new_and_reuse() {
    let rig = Rig::new();
    let svc = rig.start().await;
    let a = rig.path("ws-a");
    let sel = select(&svc, ext(&a), SelectMode::Create, 0, "k1").unwrap();
    let moved = rig.path("ws-moved");
    std::fs::rename(&a, &moved).unwrap();
    let status = svc.workspaces.status().unwrap();
    assert_eq!(
        (status.state, status.reason),
        (
            WorkspaceState::Unavailable,
            Some(UnavailableReason::Missing)
        )
    );
    assert!(!a.exists(), "status never recreates the bound root");
    assert!(
        svc.workspaces
            .list_documents(wiki(&svc), None, None, None)
            .is_ok(),
        "metadata stays readable"
    );

    // Locate refuses folders that are not the bound copy.
    let empty = rig.path("empty");
    owned_dir(&empty);
    let loc = |root: &Path, rev, key: &str| {
        svc.workspaces.locate(
            key,
            &LocateWorkspace {
                root: root.to_string_lossy().into(),
                expected_binding_rev: rev,
            },
        )
    };
    assert_eq!(loc(&empty, 1, "l0").unwrap_err(), WsError::Mismatch("none"));
    let located = loc(&moved, 1, "l1").unwrap();
    assert_eq!((located.copy_id, located.binding_rev), (sel.copy_id, 2));
    assert_eq!(
        svc.workspaces.status().unwrap().state,
        WorkspaceState::Ready
    );

    // An older copy of the same workspace is never ready.
    let mut m = fsops::read_marker(&moved).unwrap();
    m.copy_id = Uuid::new_v4();
    fsops::write_marker(
        &moved,
        m.workspace_id,
        m.profile_id,
        m.copy_id,
        MarkerState::Bound,
        None,
    )
    .unwrap();
    let status = svc.workspaces.status().unwrap();
    assert_eq!(status.reason, Some(UnavailableReason::MarkerMismatch));
    assert_eq!(
        loc(&moved, 2, "l2").unwrap_err(),
        WsError::Mismatch("other_copy")
    );

    // Start new keeps the old location in previous; reuse reconnects it with a new copy.
    let b = rig.path("ws-b");
    let fresh = select(&svc, ext(&b), SelectMode::Create, 2, "k2").unwrap();
    assert_eq!(fresh.binding_rev, 3);
    let status = svc.workspaces.status().unwrap();
    assert_eq!(status.previous.len(), 1);
    assert_eq!(status.previous[0].root, located.root);
    assert!(
        moved.join(".apollo-workspace").exists(),
        "start new never deletes the old root"
    );
    let check = svc.workspaces.check(&ext(&moved)).unwrap();
    assert_eq!(
        (check.verdict, check.existing, check.workspace_id),
        (Verdict::Reuse, Existing::Own, Some(sel.workspace_id))
    );
    let reused = select(&svc, ext(&moved), SelectMode::Reuse, 3, "k3").unwrap();
    assert_eq!(reused.workspace_id, sel.workspace_id);
    assert_ne!(reused.copy_id, sel.copy_id);
    let status = svc.workspaces.status().unwrap();
    assert_eq!(status.state, WorkspaceState::Ready);
    assert!(status.previous.iter().all(|p| p.copy_id != reused.copy_id));
    assert!(status
        .previous
        .iter()
        .any(|p| p.workspace_id == fresh.workspace_id));
    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn foreign_and_unknown_markers_are_rejected() {
    let rig = Rig::new();
    let svc = rig.start().await;
    let foreign = rig.path("foreign");
    owned_dir(&foreign);
    fsops::write_marker(
        &foreign,
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        MarkerState::Bound,
        None,
    )
    .unwrap();
    let c = svc.workspaces.check(&ext(&foreign)).unwrap();
    assert_eq!(
        (c.verdict, c.existing, c.reason, c.workspace_id),
        (
            Verdict::Rejected,
            Existing::Foreign,
            Some(CheckReason::ForeignProfile),
            None
        )
    );
    let unknown = rig.path("unknown");
    owned_dir(&unknown);
    fsops::write_marker(
        &unknown,
        Uuid::new_v4(),
        svc.profile_id,
        Uuid::new_v4(),
        MarkerState::Bound,
        None,
    )
    .unwrap();
    let c = svc.workspaces.check(&ext(&unknown)).unwrap();
    assert_eq!(
        (c.existing, c.reason),
        (Existing::Own, Some(CheckReason::UnknownWorkspace))
    );
    assert_eq!(
        select(&svc, ext(&unknown), SelectMode::Reuse, 0, "r").unwrap_err(),
        WsError::Mismatch("unknown_workspace")
    );
    assert_eq!(
        select(&svc, ext(&foreign), SelectMode::Reuse, 0, "r2").unwrap_err(),
        WsError::Foreign
    );
    assert_eq!(
        select(&svc, ext(&foreign), SelectMode::Create, 0, "r3").unwrap_err(),
        WsError::RootInvalid(CheckReason::NotEmpty)
    );
    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn registration_refuses_paths_that_overlap_a_workspace() {
    let rig = Rig::new();
    let svc = rig.start().await;
    let ws = rig.path("ws");
    select(&svc, ext(&ws), SelectMode::Create, 0, "k").unwrap();
    let caller = apollo_core::admission::CallerContext {
        profile_id: svc.profile_id,
        can_read_history: true,
    };
    for (i, scope) in [ws.clone(), ws.join("files"), rig.base.clone()]
        .iter()
        .enumerate()
    {
        std::fs::create_dir_all(scope).unwrap();
        let payload = apollo_core::provisioning::SemanticRegisterProjectPayload::from_request(
            &apollo_core::wire::RegisterProject {
                project_id: format!("p{i}"),
                scope_root: scope.to_string_lossy().into(),
                grant_read: true,
            },
        )
        .unwrap();
        let key = apollo_core::admission::IdempotencyKey::parse(&format!("reg-{i}")).unwrap();
        let err = svc
            .store
            .register_project(caller, &key, &payload)
            .unwrap_err();
        assert_eq!(
            err,
            apollo_core::provisioning::ProvisioningError::OverlapsWorkspace,
            "{scope:?}"
        );
    }
    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn documents_revisions_conflicts_and_external_edits() {
    let rig = Rig::new();
    let svc = rig.start().await;
    let sel = select(
        &svc,
        WorkspaceTarget::PortableDefault,
        SelectMode::Create,
        0,
        "k",
    )
    .unwrap();
    let root = PathBuf::from(&sel.root);
    let wiki = wiki(&svc);
    let r1 = create_doc(&svc, wiki, "notes/plan.md", "intro\n# Goals\nship\n", "c1").unwrap();
    assert_eq!((r1.revision, r1.parent_revision), (1, None));
    let doc = r1.document_id;
    let working = root.join(r"files\wiki\notes\plan.md");
    assert_eq!(
        std::fs::read_to_string(&working).unwrap(),
        "intro\n# Goals\nship\n"
    );
    assert!(fsops::object_ok(&root, &r1.sha256));
    assert!(
        create_doc(&svc, wiki, "notes/plan.md", "intro\n# Goals\nship\n", "c1")
            .unwrap()
            .replayed
    );
    assert_eq!(
        create_doc(&svc, wiki, "notes/plan.md", "x", "c1").unwrap_err(),
        WsError::IdempotencyConflict
    );
    assert!(matches!(
        create_doc(&svc, wiki, "Notes/PLAN.md", "x", "c2"),
        Err(WsError::PathOccupied { .. })
    ));
    assert!(matches!(
        create_doc(&svc, wiki, "../escape.md", "x", "c3"),
        Err(WsError::ScopeEscape(_))
    ));
    assert!(matches!(
        create_doc(&svc, wiki, "con.md", "x", "c4"),
        Err(WsError::InvalidRequest(_))
    ));

    let r2 = write_doc(&svc, doc, 1, "intro\n# Goals\nship it\n", "w1").unwrap();
    assert_eq!((r2.revision, r2.parent_revision), (2, Some(1)));
    assert!(
        write_doc(&svc, doc, 1, "intro\n# Goals\nship it\n", "w1")
            .unwrap()
            .replayed
    );
    let err = write_doc(&svc, doc, 1, "stale\n", "w2").unwrap_err();
    assert!(matches!(
        err,
        WsError::RevisionConflict {
            current_revision: 2,
            external_edit_recorded: None,
            ..
        }
    ));

    // External edit: recorded before the write, which then conflicts.
    std::fs::write(&working, "intro\n# Goals\nship it\n# Added\nby hand\n").unwrap();
    let err = write_doc(&svc, doc, 2, "mine\n", "w3").unwrap_err();
    assert!(matches!(
        err,
        WsError::RevisionConflict {
            current_revision: 3,
            external_edit_recorded: Some(3),
            ..
        }
    ));
    let r3 = svc.workspaces.get_revision(doc, 3).unwrap();
    assert!(matches!(r3.creator, Creator::ExternalEdit { .. }));
    let anchors: Vec<_> = r3
        .sections
        .as_ref()
        .unwrap()
        .iter()
        .map(|s| s.anchor.clone())
        .collect();
    assert_eq!(anchors, ["_preamble", "goals", "added"]);
    assert_eq!(
        content(&svc, doc, 3).unwrap(),
        "intro\n# Goals\nship it\n# Added\nby hand\n"
    );

    // Exact references: digest mismatch, unknown revision, restore-as-new.
    assert!(matches!(
        svc.workspaces.content(doc, 1, Some(&r2.sha256)),
        Err(WsError::RevisionMismatch { .. })
    ));
    assert!(matches!(
        svc.workspaces.content(doc, 9, None),
        Err(WsError::NotFound(_))
    ));
    assert!(matches!(
        svc.workspaces.content(Uuid::new_v4(), 1, None),
        Err(WsError::NotFound(_))
    ));
    let restored = svc
        .workspaces
        .restore_revision(
            doc,
            "rs1",
            &RestoreRevision {
                revision: 1,
                expected_parent: 3,
            },
        )
        .unwrap();
    assert_eq!(
        (
            restored.revision,
            restored.restored_from,
            restored.sha256.clone()
        ),
        (4, Some(1), r1.sha256.clone())
    );
    assert_eq!(
        std::fs::read_to_string(&working).unwrap(),
        "intro\n# Goals\nship\n"
    );
    assert!(matches!(
        svc.workspaces.restore_revision(
            doc,
            "rs2",
            &RestoreRevision {
                revision: 4,
                expected_parent: 4
            }
        ),
        Err(WsError::InvalidRequest(_))
    ));
    let history = svc.workspaces.history(doc, None).unwrap();
    assert_eq!(
        history.items.iter().map(|r| r.revision).collect::<Vec<_>>(),
        [4, 3, 2, 1]
    );

    // A missing object reads as revision_unavailable, never as the working file.
    std::fs::remove_file(fsops::object_path(&root, &r2.sha256)).unwrap();
    assert_eq!(
        svc.workspaces.content(doc, 2, None).unwrap_err(),
        WsError::RevisionUnavailable {
            document_id: doc,
            revision: 2
        }
    );

    // A missing working file is not an edit.
    std::fs::remove_file(&working).unwrap();
    let page = svc
        .workspaces
        .list_documents(wiki, None, Some("notes/plan.md"), None)
        .unwrap();
    assert_eq!(page.items[0].extra["working_file"], "missing");
    assert_eq!(svc.workspaces.get_document(doc).unwrap().head.revision, 4);
    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn link_edges_follow_committed_revisions() {
    let rig = Rig::new();
    let svc = rig.start().await;
    select(
        &svc,
        WorkspaceTarget::PortableDefault,
        SelectMode::Create,
        0,
        "k",
    )
    .unwrap();
    let wiki = wiki(&svc);
    let a = create_doc(&svc, wiki, "a.md", "see [[topic-b]]\n", "a").unwrap();
    let out = svc.workspaces.edges(a.document_id, false).unwrap();
    assert!(
        matches!(&out.items[0].to, apollo_core::documents::EdgeTarget::Unresolved { slug } if slug == "topic-b")
    );
    let b = create_doc(&svc, wiki, "topic-b.md", "# B\n", "b").unwrap();
    // The old revision keeps its unresolved edge; the next revision resolves it.
    let a2 = write_doc(
        &svc,
        a.document_id,
        1,
        &format!("see [[topic-b]] and [x](doc:{}@1)\n", b.document_id),
        "a2",
    )
    .unwrap();
    let out = svc.workspaces.edges(a.document_id, false).unwrap();
    assert_eq!(out.items.len(), 2);
    assert!(out.items.iter().all(|e| e.from.revision == a2.revision));
    assert!(out.items.iter().any(|e| matches!(&e.to, apollo_core::documents::EdgeTarget::Document { revision: Some(1), sha256: Some(s), .. } if *s == b.sha256)));
    let inbound = svc.workspaces.edges(b.document_id, true).unwrap();
    assert_eq!(inbound.items.len(), 2);
    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn revoked_project_collections_redact_metadata_and_refuse_content() {
    let rig = Rig::new();
    let svc = rig.start().await;
    select(
        &svc,
        WorkspaceTarget::PortableDefault,
        SelectMode::Create,
        0,
        "k",
    )
    .unwrap();
    let scope = rig.path("scope");
    std::fs::create_dir_all(&scope).unwrap();
    svc.store
        .register_fixture_project_with_scope("proj", &scope)
        .unwrap();
    let reports = svc
        .workspaces
        .ensure_project_collection("proj", CollectionRole::Reports)
        .unwrap();
    assert_eq!(reports.path, "files/projects/proj/reports");
    let r = create_doc(&svc, reports.collection_id, "r.md", "# Report\n", "c").unwrap();
    assert_eq!(content(&svc, r.document_id, 1).unwrap(), "# Report\n");
    svc.store.revoke_fixture_project("proj").unwrap();
    assert!(matches!(
        svc.workspaces.content(r.document_id, 1, None),
        Err(WsError::GrantRevoked(_))
    ));
    assert!(matches!(
        write_doc(&svc, r.document_id, 1, "x", "w"),
        Err(WsError::GrantRevoked(_))
    ));
    let d = svc.workspaces.get_document(r.document_id).unwrap();
    assert!(d.redacted && d.path.is_none() && d.slug.is_none());
    assert_eq!(d.head.sha256, r.sha256, "identity and digests stay");
    let rev = svc.workspaces.get_revision(r.document_id, 1).unwrap();
    assert!(rev.redacted && rev.sections.is_none());
    svc.shutdown().await.unwrap();
}

/// Pauses an operation after its first copied item until released.
#[derive(Default)]
struct Pause {
    entered: AtomicBool,
    released: Mutex<bool>,
    cv: Condvar,
    op: AtomicU64,
}

impl Pause {
    fn wait_entered(&self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.entered.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.cv.notify_all();
    }
}

impl OperationHook for Pause {
    fn after_copy_item(&self, _id: Uuid, done: u64) {
        if done == 1 {
            self.op.store(1, Ordering::SeqCst);
            self.entered.store(true, Ordering::SeqCst);
            let mut g = self.released.lock().unwrap();
            while !*g {
                g = self.cv.wait(g).unwrap();
            }
        }
    }
}

async fn start_with_hook(rig: &Rig, hook: Arc<Pause>) -> RunningService {
    start_service_with_metrics(
        &rig.data,
        ListenerMetrics {
            workspace_hook: Some(hook),
            ..Default::default()
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn relocate_busy_cancel_then_commit() {
    let rig = Rig::new();
    let pause = Arc::new(Pause::default());
    let svc = start_with_hook(&rig, Arc::clone(&pause)).await;
    let src = rig.path("src");
    let sel = select(&svc, ext(&src), SelectMode::Create, 0, "k").unwrap();
    let wiki = wiki(&svc);
    let doc = create_doc(&svc, wiki, "a.md", "alpha\n", "c")
        .unwrap()
        .document_id;

    let t1 = rig.path("t1");
    let op = svc
        .workspaces
        .relocate(
            "rel-1",
            &RelocateWorkspace {
                target: ext(&t1),
                expected_binding_rev: 1,
            },
        )
        .unwrap();
    assert_eq!(
        (op.kind, op.state, op.cancellable),
        (OperationKind::Relocate, OperationState::Running, true)
    );
    pause.wait_entered();
    let status = svc.workspaces.status().unwrap();
    assert_eq!(status.state, WorkspaceState::Busy);
    assert_eq!(
        status.operation.as_ref().unwrap().operation_id,
        op.operation_id
    );
    assert!(matches!(
        write_doc(&svc, doc, 1, "beta\n", "w"),
        Err(WsError::Busy { .. })
    ));
    assert_eq!(
        content(&svc, doc, 1).unwrap(),
        "alpha\n",
        "reads continue from the source"
    );
    let ws = Arc::clone(&svc.workspaces);
    let id = op.operation_id;
    let cancel = std::thread::spawn(move || ws.cancel(id));
    std::thread::sleep(Duration::from_millis(100));
    pause.release();
    let cancelled = cancel.join().unwrap().unwrap();
    assert_eq!(cancelled.state, OperationState::Cancelled);
    let status = svc.workspaces.status().unwrap();
    assert_eq!(
        (status.state, status.binding_rev, status.copy_id),
        (WorkspaceState::Ready, 1, Some(sel.copy_id))
    );
    assert_eq!(
        fsops::read_marker(&t1).unwrap().state,
        MarkerState::Staging,
        "the target keeps its staging marker"
    );

    let t2 = rig.path("t2");
    let op2 = svc
        .workspaces
        .relocate(
            "rel-2",
            &RelocateWorkspace {
                target: ext(&t2),
                expected_binding_rev: 1,
            },
        )
        .unwrap();
    let done = wait_op(&svc, op2.operation_id);
    assert_eq!(done.state, OperationState::Committed);
    assert_eq!(
        svc.workspaces.cancel(op2.operation_id).unwrap_err(),
        WsError::OperationCommitted(op2.operation_id)
    );
    let status = svc.workspaces.status().unwrap();
    assert_eq!(
        (status.state, status.binding_rev),
        (WorkspaceState::Ready, 2)
    );
    assert_eq!(status.root.as_deref(), Some(fsops::normalize(&t2).as_str()));
    assert_eq!(
        fsops::read_marker(&src).unwrap().state,
        MarkerState::Retired
    );
    assert!(
        src.join(r"files\wiki\a.md").exists(),
        "the source is never emptied"
    );
    assert_eq!(
        std::fs::read_to_string(t2.join(r"files\wiki\a.md")).unwrap(),
        "alpha\n"
    );
    assert!(write_doc(&svc, doc, 1, "beta\n", "w2").is_ok());
    assert_eq!(
        svc.workspaces
            .locate(
                "l",
                &LocateWorkspace {
                    root: src.to_string_lossy().into(),
                    expected_binding_rev: 2
                }
            )
            .unwrap_err(),
        WsError::AlreadySelected {
            workspace_id: sel.workspace_id,
            binding_rev: 2
        }
    );
    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn restart_abandons_unfinished_operations_and_completes_committed_markers() {
    let rig = Rig::new();
    let svc = rig.start().await;
    let src = rig.path("src");
    let sel = select(&svc, ext(&src), SelectMode::Create, 0, "k").unwrap();
    // Emulate a crash during copying: a running operation and a staging target.
    let target = rig.path("half");
    owned_dir(&target);
    let op_id = Uuid::new_v4();
    fsops::write_marker(
        &target,
        sel.workspace_id,
        svc.profile_id,
        Uuid::new_v4(),
        MarkerState::Staging,
        Some(op_id),
    )
    .unwrap();
    exec(&svc, &format!(
        "INSERT INTO workspace_operations (operation_id, kind, state, phase, workspace_id, source_root, target_root,
             target_kind, new_copy_id, started_at) VALUES ('{op_id}', 'relocate', 'running', 'copying',
             '{}', '{}', '{}', 'external', '{}', '2026-12-24T00:00:00Z')",
        sel.workspace_id, sel.root, fsops::normalize(&target), Uuid::new_v4()
    ));
    svc.shutdown().await.unwrap();

    let svc = rig.start().await;
    let status = svc.workspaces.status().unwrap();
    let op = status.operation.unwrap();
    assert_eq!(
        (op.operation_id, op.state),
        (op_id, OperationState::Abandoned)
    );
    assert_eq!(op.target_root, fsops::normalize(&target));
    assert_eq!(
        (status.state, status.binding_rev),
        (WorkspaceState::Ready, 1)
    );
    assert_eq!(
        fsops::read_marker(&target).unwrap().state,
        MarkerState::Staging
    );
    // The abandoned target is protected from registration and can be reused by a new relocate.
    let c = svc.workspaces.check(&ext(&target)).unwrap();
    assert_eq!(c.verdict, Verdict::Create);
    let op2 = svc
        .workspaces
        .relocate(
            "r2",
            &RelocateWorkspace {
                target: ext(&target),
                expected_binding_rev: 1,
            },
        )
        .unwrap();
    assert_eq!(
        wait_op(&svc, op2.operation_id).state,
        OperationState::Committed
    );

    // Emulate a crash after the switch transaction but before the marker rewrite.
    let copy: String = svc
        .store
        .with_connection(|c| {
            Ok(c.query_row("SELECT copy_id FROM workspace_binding", [], |r| r.get(0))?)
        })
        .unwrap();
    let pending = format!(
        "UPDATE workspace_operations SET markers_pending = 1 WHERE operation_id = '{}'",
        op2.operation_id
    );
    let stage = || {
        fsops::write_marker(
            &target,
            sel.workspace_id,
            svc.profile_id,
            Uuid::parse_str(&copy).unwrap(),
            MarkerState::Staging,
            Some(op2.operation_id),
        )
        .unwrap();
        exec(&svc, &pending);
    };
    // A reader completes the marker rewrite before it reports state, so `committed` is never
    // observed beside a `staging` target.
    assert_eq!(
        svc.workspaces.operation(op2.operation_id).unwrap().state,
        OperationState::Committed
    );
    assert_eq!(
        fsops::read_marker(&target).unwrap().state,
        MarkerState::Bound
    );
    // An operation read of a staged target settles the marker before it reports `committed`.
    stage();
    assert_eq!(
        svc.workspaces.operation(op2.operation_id).unwrap().state,
        OperationState::Committed
    );
    assert_eq!(
        fsops::read_marker(&target).unwrap().state,
        MarkerState::Bound
    );
    stage();
    assert_eq!(
        svc.workspaces.status().unwrap().state,
        WorkspaceState::Ready
    );
    assert_eq!(
        fsops::read_marker(&target).unwrap().state,
        MarkerState::Bound
    );
    // Start-up recovery completes it when no reader ran before the crash.
    stage();
    svc.shutdown().await.unwrap();
    let svc = rig.start().await;
    let status = svc.workspaces.status().unwrap();
    assert_eq!(status.state, WorkspaceState::Ready);
    assert_eq!(
        fsops::read_marker(&target).unwrap().state,
        MarkerState::Bound
    );
    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn interrupted_working_file_replace_settles_by_digest() {
    let rig = Rig::new();
    let svc = rig.start().await;
    let sel = select(
        &svc,
        WorkspaceTarget::PortableDefault,
        SelectMode::Create,
        0,
        "k",
    )
    .unwrap();
    let wiki = wiki(&svc);
    let root = PathBuf::from(&sel.root);
    let a = create_doc(&svc, wiki, "a.md", "one\n", "a").unwrap();
    let b = create_doc(&svc, wiki, "b.md", "one\n", "b").unwrap();
    let a2 = write_doc(&svc, a.document_id, 1, "two\n", "a2").unwrap();
    let b2 = write_doc(&svc, b.document_id, 1, "two\n", "b2").unwrap();
    // a: the replace never happened (file holds the parent). b: an edit happened in between.
    std::fs::write(root.join(r"files\wiki\a.md"), "one\n").unwrap();
    std::fs::write(root.join(r"files\wiki\b.md"), "edited\n").unwrap();
    exec(&svc, &format!(
        "UPDATE doc_documents SET pending_replace = 2, pending_parent_sha256 = '{}' WHERE document_id IN ('{}', '{}')",
        a.sha256, a.document_id, b.document_id
    ));
    svc.shutdown().await.unwrap();
    let svc = rig.start().await;
    assert_eq!(
        std::fs::read_to_string(root.join(r"files\wiki\a.md")).unwrap(),
        "two\n"
    );
    let da = svc.workspaces.get_document(a.document_id).unwrap();
    assert_eq!(
        (da.head.revision, da.head.sha256),
        (2, a2.sha256),
        "a stale file is never recorded as an edit"
    );
    let db = svc.workspaces.get_document(b.document_id).unwrap();
    assert_eq!(
        db.head.revision, 3,
        "a real edit is recorded on top of the new head"
    );
    assert_ne!(db.head.sha256, b2.sha256);
    assert_eq!(content(&svc, b.document_id, 3).unwrap(), "edited\n");
    svc.shutdown().await.unwrap();
}

fn rewrite_backup(folder: &Path, f: impl FnOnce(&mut serde_json::Value, &mut serde_json::Value)) {
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder.join("manifest.json")).unwrap()).unwrap();
    let mut meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder.join("metadata.json")).unwrap()).unwrap();
    f(&mut manifest, &mut meta);
    let meta_bytes = serde_json::to_vec(&meta).unwrap();
    std::fs::write(folder.join("metadata.json"), &meta_bytes).unwrap();
    manifest["metadata_sha256"] = fsops::sha256_hex(&meta_bytes).into();
    std::fs::write(
        folder.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
}

#[tokio::test]
async fn backup_and_restore_keep_exact_history_without_rollback() {
    let rig = Rig::new();
    let svc = rig.start().await;
    let src = rig.path("src");
    select(&svc, ext(&src), SelectMode::Create, 0, "k").unwrap();
    let wiki = wiki(&svc);
    let a = create_doc(&svc, wiki, "a.md", "v1\n", "a").unwrap();
    write_doc(&svc, a.document_id, 1, "v2\n", "a2").unwrap();

    let dest = rig.path("backups");
    std::fs::create_dir_all(&dest).unwrap();
    assert_eq!(
        svc.workspaces
            .backup_plan(&BackupPlanRequest {
                destination_root: src.join("files").to_string_lossy().into()
            })
            .unwrap_err(),
        WsError::RootInvalid(CheckReason::NotEmpty)
    );
    let plan = svc
        .workspaces
        .backup_plan(&BackupPlanRequest {
            destination_root: dest.to_string_lossy().into(),
        })
        .unwrap();
    assert!(
        plan.requires_review,
        "an external workspace needs size review"
    );
    assert_eq!((plan.documents, plan.revisions, plan.objects), (1, 2, 2));
    assert!(matches!(
        svc.workspaces.backup(
            "b0",
            &CreateBackup {
                plan_id: plan.plan_id,
                reviewed_bytes: None
            }
        ),
        Err(WsError::InvalidRequest(_))
    ));
    let op = svc
        .workspaces
        .backup(
            "b1",
            &CreateBackup {
                plan_id: plan.plan_id,
                reviewed_bytes: Some(plan.bytes),
            },
        )
        .unwrap();
    let done = wait_op(&svc, op.operation_id);
    assert_eq!(done.state, OperationState::Committed);
    let folder = PathBuf::from(&done.target_root);
    assert!(folder
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with(&format!(
            "apollo-workspace-{}",
            &plan.workspace_id.simple().to_string()[..8]
        )));
    assert!(folder.join("manifest.json").is_file());

    // Revisions after the backup, then the workspace disappears.
    write_doc(&svc, a.document_id, 2, "v3\n", "a3").unwrap();
    let b = create_doc(&svc, wiki, "b.md", "late\n", "b").unwrap();
    std::fs::rename(&src, rig.path("src-gone")).unwrap();
    assert_eq!(
        svc.workspaces.status().unwrap().reason,
        Some(UnavailableReason::Missing)
    );

    // Incompatible backups are refused before any change.
    let bad = rig.path("bad-copy");
    copy_dir(&folder, &bad);
    rewrite_backup(&bad, |m, _| m["schema_version"] = 99.into());
    let restore = |backup: &Path, target: &Path, key: &str| {
        svc.workspaces.restore(
            key,
            &RestoreWorkspace {
                backup_root: backup.to_string_lossy().into(),
                target: ext(target),
                expected_binding_rev: 1,
            },
        )
    };
    assert_eq!(
        restore(&bad, &rig.path("t-bad"), "x1").unwrap_err(),
        WsError::Incompatible("newer_schema")
    );
    rewrite_backup(&bad, |m, _| {
        m["schema_version"] = 8.into();
        m["profile_id"] = Uuid::new_v4().to_string().into();
    });
    assert_eq!(
        restore(&bad, &rig.path("t-bad"), "x2").unwrap_err(),
        WsError::Foreign
    );
    rewrite_backup(&bad, |m, meta| {
        m["profile_id"] = svc.profile_id.to_string().into();
        meta["revisions"][0]["sha256"] = "0".repeat(64).into();
    });
    assert_eq!(
        restore(&bad, &rig.path("t-bad"), "x3").unwrap_err(),
        WsError::Incompatible("diverged")
    );
    assert!(!rig.path("t-bad").exists());

    let target = rig.path("restored");
    let op = restore(&folder, &target, "rs").unwrap();
    let done = wait_op(&svc, op.operation_id);
    assert_eq!(done.state, OperationState::Committed, "{done:?}");
    let status = svc.workspaces.status().unwrap();
    assert_eq!(
        (status.state, status.binding_rev),
        (WorkspaceState::Ready, 2)
    );
    // a: r3 keeps its record but is unavailable; r4 restores r2 as new, so the head never rolls back.
    let doc = svc.workspaces.get_document(a.document_id).unwrap();
    assert_eq!(doc.head.revision, 4);
    let r4 = svc.workspaces.get_revision(a.document_id, 4).unwrap();
    assert_eq!(r4.restored_from, Some(2));
    assert!(
        matches!(r4.creator, Creator::BackupRestore { operation_id } if operation_id == op.operation_id)
    );
    assert_eq!(
        svc.workspaces.content(a.document_id, 3, None).unwrap_err(),
        WsError::RevisionUnavailable {
            document_id: a.document_id,
            revision: 3
        }
    );
    assert_eq!(content(&svc, a.document_id, 4).unwrap(), "v2\n");
    assert_eq!(
        std::fs::read_to_string(target.join(r"files\wiki\a.md")).unwrap(),
        "v2\n"
    );
    // A crash after the switch transaction leaves stale working files; the recorded rewrites
    // complete before the restore is reported again (documents 5.3 step 5).
    std::fs::write(target.join(r"files\wiki\a.md"), "stale\n").unwrap();
    let copy: String = svc
        .store
        .with_connection(|c| {
            Ok(c.query_row("SELECT copy_id FROM workspace_binding", [], |r| r.get(0))?)
        })
        .unwrap();
    fsops::write_marker(
        &target,
        status.workspace_id.unwrap(),
        svc.profile_id,
        Uuid::parse_str(&copy).unwrap(),
        MarkerState::Staging,
        Some(op.operation_id),
    )
    .unwrap();
    exec(
        &svc,
        &format!(
            "UPDATE workspace_operations SET markers_pending = 1 WHERE operation_id = '{}'",
            op.operation_id
        ),
    );
    assert_eq!(
        svc.workspaces.status().unwrap().state,
        WorkspaceState::Ready
    );
    assert_eq!(
        std::fs::read_to_string(target.join(r"files\wiki\a.md")).unwrap(),
        "v2\n"
    );
    assert_eq!(
        fsops::read_marker(&target).unwrap().state,
        MarkerState::Bound
    );
    assert_eq!(
        svc.workspaces.content(b.document_id, 1, None).unwrap_err(),
        WsError::RevisionUnavailable {
            document_id: b.document_id,
            revision: 1
        }
    );
    // Restoring the current workspace while ready is refused.
    assert!(matches!(
        svc.workspaces.restore(
            "rs2",
            &RestoreWorkspace {
                backup_root: folder.to_string_lossy().into(),
                target: ext(&rig.path("t3")),
                expected_binding_rev: 2
            }
        ),
        Err(WsError::AlreadySelected { .. })
    ));
    svc.shutdown().await.unwrap();
}

#[tokio::test]
async fn fresh_profile_restores_an_unknown_workspace_of_the_same_profile() {
    let rig = Rig::new();
    let svc = rig.start().await;
    select(
        &svc,
        WorkspaceTarget::PortableDefault,
        SelectMode::Create,
        0,
        "k",
    )
    .unwrap();
    let a = create_doc(&svc, wiki(&svc), "a.md", "keep\n", "a").unwrap();
    let dest = rig.path("backups");
    std::fs::create_dir_all(&dest).unwrap();
    let plan = svc
        .workspaces
        .backup_plan(&BackupPlanRequest {
            destination_root: dest.to_string_lossy().into(),
        })
        .unwrap();
    assert!(
        !plan.requires_review,
        "the portable default needs no size review"
    );
    let op = svc
        .workspaces
        .backup(
            "b",
            &CreateBackup {
                plan_id: plan.plan_id,
                reviewed_bytes: None,
            },
        )
        .unwrap();
    let folder = PathBuf::from(wait_op(&svc, op.operation_id).target_root);
    // Forget the workspace: an older profile store without document rows.
    exec(&svc, "DELETE FROM doc_edges; DELETE FROM doc_revisions; DELETE FROM doc_documents; DELETE FROM doc_collections;
                UPDATE workspace_binding SET binding_rev = 0, workspace_id = NULL, copy_id = NULL, kind = NULL, root = NULL;");
    let op = svc
        .workspaces
        .restore(
            "r",
            &RestoreWorkspace {
                backup_root: folder.to_string_lossy().into(),
                target: ext(&rig.path("t")),
                expected_binding_rev: 0,
            },
        )
        .unwrap();
    assert_eq!(
        wait_op(&svc, op.operation_id).state,
        OperationState::Committed
    );
    assert_eq!(content(&svc, a.document_id, 1).unwrap(), "keep\n");
    svc.shutdown().await.unwrap();
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        let t = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &t);
        } else {
            std::fs::copy(&p, &t).unwrap();
        }
    }
}

#[tokio::test]
async fn http_routes_serve_typed_envelopes_and_advertise_workspace_and_reads() {
    let rig = Rig::new();
    let svc = rig.start().await;
    let client = apollo_client::connect::ApiClient::connect(&rig.data)
        .await
        .unwrap();
    let v = client.negotiated_version();
    let caps = client.capabilities(v).await.unwrap();
    assert_eq!(caps.data.features.get("workspace"), Some(&true));
    assert_eq!(caps.data.features.get("document_reads"), Some(&true));
    assert!(
        !caps.data.features.contains_key("documents"),
        "features.documents stays off until the Desktop document commands"
    );
    let (code, body) = client
        .raw_at_version(reqwest::Method::GET, "/v1/workspace", v, None, None)
        .await
        .unwrap();
    assert_eq!(code, 200);
    assert_eq!(body["data"]["state"], "unselected");
    let (code, body) = client
        .raw_at_version(
            reqwest::Method::POST,
            "/v1/workspace/check",
            v,
            None,
            Some(br#"{"target":{"kind":"external","root":"\\\\srv\\share"}}"#.to_vec()),
        )
        .await
        .unwrap();
    assert_eq!(
        (
            code,
            &body["error"]["code"],
            &body["error"]["details"]["reason"]
        ),
        (400, &"workspace_root_invalid".into(), &"not_local".into())
    );
    let (code, _) = client
        .raw_at_version(
            reqwest::Method::POST,
            "/v1/workspace/check",
            v,
            None,
            Some(br#"{"target":{"kind":"portable_default"},"x":1}"#.to_vec()),
        )
        .await
        .unwrap();
    assert_eq!(code, 400, "unknown keys are refused");
    let body =
        br#"{"target":{"kind":"portable_default"},"mode":"create","expected_binding_rev":0}"#
            .to_vec();
    let (code, _) = client
        .raw_at_version(
            reqwest::Method::POST,
            "/v1/workspace/select",
            v,
            None,
            Some(body.clone()),
        )
        .await
        .unwrap();
    assert_eq!(code, 400, "mutations need an Idempotency-Key");
    let (code, sel) = client
        .raw_at_version(
            reqwest::Method::POST,
            "/v1/workspace/select",
            v,
            Some("http-1"),
            Some(body.clone()),
        )
        .await
        .unwrap();
    assert_eq!(code, 200);
    let body2 =
        br#"{"target":{"kind":"portable_default"},"mode":"create","expected_binding_rev":0}"#
            .to_vec();
    let (code, err) = client
        .raw_at_version(
            reqwest::Method::POST,
            "/v1/workspace/select",
            v,
            Some("http-2"),
            Some(body2),
        )
        .await
        .unwrap();
    assert_eq!(
        (code, &err["error"]["code"]),
        (409, &"binding_conflict".into())
    );
    assert_eq!(err["error"]["details"]["binding_rev"], 1);
    let (code, cols) = client
        .raw_at_version(reqwest::Method::GET, "/v1/collections", v, None, None)
        .await
        .unwrap();
    assert_eq!(
        (code, cols["data"]["items"].as_array().unwrap().len()),
        (200, 2)
    );
    // A document body over the general request limit is accepted up to the document limit.
    let collection = cols["data"]["items"][0]["collection_id"].as_str().unwrap();
    let big = "x".repeat(3 * 1024 * 1024) + "\n";
    let create = serde_json::to_vec(&serde_json::json!({
        "path": "big.md",
        "encoding": "base64",
        "bytes": b64(big.as_bytes()),
        "sha256": fsops::sha256_hex(big.as_bytes()),
    }))
    .unwrap();
    let (code, made) = client
        .raw_at_version(
            reqwest::Method::POST,
            &format!("/v1/collections/{collection}/documents"),
            v,
            Some("http-big"),
            Some(create),
        )
        .await
        .unwrap();
    assert_eq!(code, 200, "{made}");
    assert_eq!(made["data"]["revision"], 1);
    assert_eq!(sel["data"]["binding_rev"], 1);
    let (code, err) = client
        .raw_at_version(
            reqwest::Method::GET,
            &format!("/v1/documents/{}/revisions/1/content", Uuid::new_v4()),
            v,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!((code, &err["error"]["code"]), (404, &"not_found".into()));
    drop(client);
    svc.shutdown().await.unwrap();
}

#[test]
fn status_semantics_hold_for_previous_bindings() {
    // The Core semantic rule is applied to a status the service builds after start new and reuse.
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let rig = Rig::new();
        let svc = rig.start().await;
        select(&svc, ext(&rig.path("a")), SelectMode::Create, 0, "1").unwrap();
        std::fs::rename(rig.path("a"), rig.path("a2")).unwrap();
        select(&svc, ext(&rig.path("b")), SelectMode::Create, 1, "2").unwrap();
        select(&svc, ext(&rig.path("a2")), SelectMode::Reuse, 2, "3").unwrap();
        let value = serde_json::to_value(svc.workspaces.status().unwrap()).unwrap();
        apollo_core::documents::check_semantics("WorkspaceStatus", &value).unwrap();
        apollo_core::documents::round_trip("WorkspaceStatus", &value).unwrap();
        svc.shutdown().await.unwrap();
    });
}

/// Hosted-runner diagnosis for rule 7 (no SID or path is printed). On a non-elevated Windows 11
/// session a `std::fs` folder is owned by the user and passes. An elevated administrator on
/// Windows Server owns new objects through `BUILTIN\Administrators` and the same folder fails
/// on the owner alone, while an [`owned_dir`] folder passes in both cases.
#[test]
fn test_folders_are_owned_by_the_current_user() {
    let rig = Rig::new();
    let plain = rig.path("std-child");
    std::fs::create_dir_all(&plain).unwrap();
    let owned = rig.path("owned-child");
    owned_dir(&owned);

    // The owner SID through the Windows API, or the failing call and its code.
    let owner = |p: &Path| -> Result<String, String> {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::LocalFree;
        use windows::Win32::Foundation::HLOCAL;
        use windows::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
        use windows::Win32::Security::{OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID};
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
        let mut sid = PSID::default();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let rc = unsafe {
            GetNamedSecurityInfoW(
                PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(&mut sid),
                None,
                None,
                None,
                &mut sd,
            )
        };
        if rc.is_err() {
            return Err(format!("GetNamedSecurityInfoW:{}", rc.0));
        }
        let text = if sid.0.is_null() {
            Err("null_sid".to_string())
        } else {
            apollo_client::profile::win::sid_to_string(sid).map_err(|_| "sid_text".to_string())
        };
        // The descriptor is allocated only on success; `sid` points into it.
        if !sd.0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(sd.0));
            }
        }
        text
    };
    // The earlier PowerShell reading, kept as a diagnostic only: its exit code, whether it
    // printed an owner, and a fixed class of its stderr. No stderr text is printed.
    let ps_probe = |p: &Path| {
        let out = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "(Get-Acl -LiteralPath $env:APOLLO_DIAG_PATH).GetOwner([System.Security.Principal.SecurityIdentifier]).Value",
            ])
            .env("APOLLO_DIAG_PATH", p)
            .output();
        match out {
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                let class = if err.trim().is_empty() {
                    "none"
                } else if err.contains("CommandNotFoundException")
                    || err.contains("is not recognized")
                {
                    "command_not_found"
                } else if err.contains("module") || err.contains("Module") {
                    "module_load"
                } else if err.contains("UnauthorizedAccess") || err.contains("PermissionDenied") {
                    "access_denied"
                } else if err.contains("ItemNotFound") || err.contains("PathNotFound") {
                    "path_not_found"
                } else {
                    "other"
                };
                format!(
                    "exit={:?} stdout_empty={} stderr_class={class}",
                    out.status.code(),
                    out.stdout.iter().all(u8::is_ascii_whitespace)
                )
            }
            Err(e) => format!("spawn_error={:?}", e.kind()),
        }
    };
    let user = apollo_client::profile::win::current_user_sid_string().unwrap();
    let groups = Command::new("whoami")
        .args(["/groups", "/fo", "csv", "/nh"])
        .output()
        .unwrap();
    let groups = String::from_utf8_lossy(&groups.stdout);
    let integrity = if groups.contains("S-1-16-16384") {
        "system"
    } else if groups.contains("S-1-16-12288") {
        "high"
    } else if groups.contains("S-1-16-8192") {
        "medium"
    } else {
        "other"
    };
    let class = |sid: Result<String, String>| match sid {
        Ok(s) if s == "S-1-5-32-544" => "administrators".to_string(),
        Ok(s) if s == user => "current_user".to_string(),
        Ok(_) => "other".to_string(),
        Err(e) => format!("unknown({e})"),
    };
    let plain_owner = class(owner(&plain));
    let owned_owner = class(owner(&owned));
    let ps = ps_probe(&plain);
    let plain_safe = fsops::acl_safe(&fsops::normalize(&plain));
    let owned_safe = fsops::acl_safe(&fsops::normalize(&owned));
    let diag = format!(
        "integrity={integrity} std_owner={plain_owner} std_acl_safe={plain_safe} \
         owned_owner={owned_owner} owned_acl_safe={owned_safe} get_acl_probe=[{ps}]"
    );
    eprintln!("rule7 diagnostic: {diag}");

    assert_eq!(owned_owner, "current_user", "{diag}");
    assert!(owned_safe, "{diag}");
    match plain_owner.as_str() {
        // The only difference from `owned_dir` is the owner: rule 7 must reject it.
        "administrators" => assert!(!plain_safe, "{diag}"),
        "current_user" => assert!(plain_safe, "{diag}"),
        // An owner that cannot be read proves nothing either way.
        unread if unread.starts_with("unknown") => panic!("owner not read: {diag}"),
        _ => {}
    }
}
