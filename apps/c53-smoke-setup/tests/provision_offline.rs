use std::path::PathBuf;

use c53_smoke_setup::{provision_profile, ProvisionLimits, BUDGET_SCOPE, CONNECTION};
use tempfile::tempdir;

#[tokio::test]
async fn provision_profile_creates_budget_connection_without_fixture() {
    let dir = tempdir().unwrap();
    let root: PathBuf = dir.path().join("data");
    let key = dir.path().join("secret.txt");
    std::fs::write(&key, "sk-apollo-c53-provision-test-key").unwrap();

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
    svc.shutdown().await.unwrap();
}
