pub mod admission;
pub mod backup;
pub mod comparison;
pub mod diagnostics;
pub mod documents;
pub mod execution;
pub mod protocol;
pub mod provisioning;
pub mod quota;
pub mod runs;
pub mod sources;
pub mod wire;
pub mod workflows;

pub const SERVICE_VERSION: &str = "1.0.0";
pub const DB_SCHEMA_VERSION: i64 = 9;
