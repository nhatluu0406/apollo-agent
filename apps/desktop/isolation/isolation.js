// Tauri encrypts each message in this frame. Rust checks the sender, the command permission and the
// typed arguments, so this hook forwards the message unchanged.
window.__TAURI_ISOLATION_HOOK__ = (payload) => payload;
