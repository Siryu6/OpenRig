//! The HTTPS client setup shared by every outgoing connection (TONE3000,
//! updates, plugin store, openrig.eu): rustls with the aws-lc-rs provider,
//! which offers and prefers the post-quantum hybrid key exchange
//! X25519MLKEM768, falling back to X25519 and the other classical groups
//! when a server does not support it.

use std::sync::{Arc, LazyLock};
use ureq::config::ConfigBuilder;
use ureq::tls::TlsConfig;
use ureq::typestate::AgentScope;

static PROVIDER: LazyLock<Arc<rustls::crypto::CryptoProvider>> =
    LazyLock::new(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));

/// Agent configuration with the TLS setup above: every `ureq::Agent` of
/// the app starts from here
pub fn agent_config() -> ConfigBuilder<AgentScope> {
    ureq::Agent::config_builder().tls_config(
        TlsConfig::builder()
            .unversioned_rustls_crypto_provider(Arc::clone(&PROVIDER))
            .build(),
    )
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
