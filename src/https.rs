//! The HTTPS client setup shared by every outgoing connection (TONE3000,
//! updates, plugin store, openrig.eu): rustls with the aws-lc-rs provider,
//! which offers and prefers the post-quantum hybrid key exchange
//! X25519MLKEM768, falling back to X25519 and the other classical groups
//! when a server does not support it.

use anyhow::{anyhow, Result};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use ureq::config::ConfigBuilder;
use ureq::tls::TlsConfig;
use ureq::typestate::AgentScope;

static PROVIDER: LazyLock<Arc<rustls::crypto::CryptoProvider>> =
    LazyLock::new(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));

/// Agent configuration with the TLS setup above: every `ureq::Agent` of
/// the app starts from here
fn agent_config() -> ConfigBuilder<AgentScope> {
    ureq::Agent::config_builder().tls_config(
        TlsConfig::builder()
            .unversioned_rustls_crypto_provider(Arc::clone(&PROVIDER))
            .build(),
    )
}

/// What the app tells servers it is: "OpenRig/0.25.0 (aarch64-linux)",
/// the form openrig.eu asks for
pub static USER_AGENT: LazyLock<String> = LazyLock::new(|| {
    format!(
        "OpenRig/{} ({}-{})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH,
        std::env::consts::OS
    )
});

/// Time for the body of an answer, unless a request gives its own (see
/// [`body_timeout`])
const BODY_TIMEOUT: Duration = Duration::from_secs(30);

/// The client of the app: built once, so the connections to a server are
/// kept and reused. 10 s to connect, 20 s for the server to answer, 30 s
/// for the body; every status comes back as an answer for the caller to
/// read. `https_only` false allows plain HTTP, for a test server the owner
/// set.
pub fn agent(https_only: bool) -> &'static ureq::Agent {
    fn build(https_only: bool) -> ureq::Agent {
        agent_config()
            .https_only(https_only)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(20)))
            .timeout_recv_body(Some(BODY_TIMEOUT))
            .http_status_as_error(false)
            .user_agent(USER_AGENT.as_str())
            .build()
            .into()
    }
    static SECURE: LazyLock<ureq::Agent> = LazyLock::new(|| build(true));
    static PLAIN: LazyLock<ureq::Agent> = LazyLock::new(|| build(false));
    if https_only {
        &SECURE
    } else {
        &PLAIN
    }
}

/// `request` with `timeout` for its body: a download gets more time than
/// an API answer, as long as data keeps coming
pub fn body_timeout<B>(
    request: ureq::RequestBuilder<B>,
    timeout: Duration,
) -> ureq::RequestBuilder<B> {
    request.config().timeout_recv_body(Some(timeout)).build()
}

/// The whole body of an answer, refused past `max` bytes
pub fn read_bounded(body: &mut ureq::Body, max: u64) -> Result<Vec<u8>> {
    body.with_config()
        .limit(max)
        .read_to_vec()
        .map_err(|e| match e {
            ureq::Error::BodyExceedsLimit(_) => anyhow!("Unexpectedly large answer"),
            e => anyhow!("Download interrupted: {e}"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::NamedGroup;

    #[test]
    fn post_quantum_hybrid_is_offered_first() {
        let groups: Vec<NamedGroup> = PROVIDER.kx_groups.iter().map(|g| g.name()).collect();
        assert_eq!(groups.first(), Some(&NamedGroup::X25519MLKEM768));
        // Classical fallback for servers without it
        assert!(groups.contains(&NamedGroup::X25519));
    }

    /// Real handshake with openrig.eu: run by hand with
    /// `cargo test --lib https -- --ignored --nocapture`
    #[test]
    #[ignore = "needs network access"]
    fn handshake_negotiates_x25519mlkem768() {
        use rustls::pki_types::ServerName;
        use std::io::{Read, Write};
        use std::net::TcpStream;

        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder_with_provider(Arc::clone(&PROVIDER))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = ServerName::try_from("openrig.eu").unwrap();
        let mut conn = rustls::ClientConnection::new(Arc::new(config), name).unwrap();
        let mut sock = TcpStream::connect("openrig.eu:443").unwrap();
        let mut tls = rustls::Stream::new(&mut conn, &mut sock);
        tls.write_all(b"HEAD / HTTP/1.1\r\nHost: openrig.eu\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut reply = Vec::new();
        let _ = tls.read_to_end(&mut reply);
        let group = conn.negotiated_key_exchange_group().map(|g| g.name());
        println!("negotiated {group:?}");
        assert_eq!(group, Some(NamedGroup::X25519MLKEM768));

        // The app's agents work: without ring, ureq has no other provider
        let status = agent_config()
            .http_status_as_error(false)
            .build()
            .new_agent()
            .get("https://openrig.eu/")
            .call()
            .unwrap()
            .status();
        assert!(status.is_success() || status.is_redirection(), "{status}");
    }
}
