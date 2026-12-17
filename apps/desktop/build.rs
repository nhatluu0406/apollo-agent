fn main() {
    // An explicit empty command list keeps the renderer without any app command until the typed
    // bridge adds its allowlist (bridge contract 4.1).
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(&[])),
    )
    .expect("tauri build metadata");
}
