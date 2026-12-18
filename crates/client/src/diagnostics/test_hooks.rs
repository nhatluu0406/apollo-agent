//! Test-only diagnostics I/O hooks (enabled with `diag-io-test-hooks`).

#![cfg(feature = "diag-io-test-hooks")]

use std::sync::atomic::{AtomicBool, Ordering};

pub const DIAG_TEST_PIPE_NAME: &str = r"\\.\pipe\apollo-diag-test-block";

pub static BLOCKING_PIPE: AtomicBool = AtomicBool::new(false);
pub static PIPE_IO_PENDING: AtomicBool = AtomicBool::new(false);