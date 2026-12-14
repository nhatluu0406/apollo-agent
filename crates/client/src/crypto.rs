use std::sync::Once;

static INSTALL: Once = Once::new();

pub fn ensure_rustls_provider() {
    INSTALL.call_once(|| {
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        provider.install_default().expect("rustls crypto provider");
    });
}
