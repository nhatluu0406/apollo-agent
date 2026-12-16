use std::path::PathBuf;

use openai_smoke_setup::{provision_profile, ProvisionLimits, PROJECT, SRC_V1};
use tempfile::tempdir;

#[tokio::test]
async fn provision_with_fixture_scope_registers_project_and_sources() {
    let dir = tempdir().unwrap();
    let root: PathBuf = dir.path().join("data");
    let scope = dir.path().join("scope");
    std::fs::create_dir_all(&scope).unwrap();
    std::fs::write(scope.join("v1.md"), "# one\n").unwrap();
    std::fs::write(scope.join("v2.md"), "# two\n").unwrap();

    provision_profile(&root, None, ProvisionLimits::default(), Some(&scope))
        .await
        .expect("provision");

    let svc = apollo_service::bootstrap::start_service(&root)
        .await
        .expect("reopen");
    let db = root.join("state.sqlite");
    let conn = rusqlite::Connection::open(&db).unwrap();
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM fixture_sources WHERE project_id = ?1",
            [PROJECT],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 2);
    let v1: String = conn
        .query_row(
            "SELECT source_id FROM fixture_sources WHERE project_id = ?1 AND source_id = ?2",
            rusqlite::params![PROJECT, SRC_V1],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(v1, SRC_V1);
    svc.shutdown().await.unwrap();
}
