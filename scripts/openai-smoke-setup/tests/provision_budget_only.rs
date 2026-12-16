use std::path::PathBuf;

use openai_smoke_setup::{provision_profile, ProvisionLimits, BUDGET_SCOPE, CONNECTION};
use tempfile::tempdir;

#[tokio::test]
async fn provision_without_fixture_registers_budget_and_connection_only() {
    let dir = tempdir().unwrap();
    let root: PathBuf = dir.path().join("data");
    let key = dir.path().join("secret.txt");
    std::fs::write(&key, "sk-apollo-openai-smoke-provision-test-key").unwrap();

    provision_profile(&root, Some(&key), ProvisionLimits::default(), None)
        .await
        .expect("provision");

    let svc = apollo_service::bootstrap::start_service(&root)
        .await
        .expect("reopen");
    let store = svc.store.clone();
    let connection = store
        .exec_get_connection(CONNECTION)
        .unwrap()
        .expect("connection");
    assert_eq!(connection.budget_scope, BUDGET_SCOPE);
    assert!(connection.credential_configured);
    let db = root.join("state.sqlite");
    let conn = rusqlite::Connection::open(&db).unwrap();
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM fixture_sources WHERE project_id = ?1",
            [openai_smoke_setup::PROJECT],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    svc.shutdown().await.unwrap();
}
