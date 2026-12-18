//! Writer rotation configuration for gated diagnostics I/O.

#[derive(Debug, Clone, Copy)]
pub struct FileWriterConfig {
    pub prefix: &'static str,
    pub slots: u32,
}
