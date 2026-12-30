//! Blocking HTTPS client (ureq + rustls on ring), shared by the updater and the
//! session-server check. Call it from a plain thread or `spawn_blocking`.

use std::time::Duration;

pub fn agent(connect: Duration, total: Duration) -> ureq::Agent {
    // ureq is built without its own crypto backend; use ring. Fails only if a provider
    // is already installed, which is fine. rustls deprecates ring for lacking
    // post-quantum key exchange; acceptable for these short, public requests.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    ureq::Agent::config_builder()
        .timeout_connect(Some(connect))
        .timeout_global(Some(total))
        .user_agent(format!("kilocore/{}", env!("CARGO_PKG_VERSION")))
        // 204 from the session server is an answer, not an error; statuses are checked by callers.
        .http_status_as_error(false)
        .build()
        .into()
}
