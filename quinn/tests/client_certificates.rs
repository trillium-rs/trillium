#![cfg(quinn_testing)]
//! A QUIC server whose rustls configuration asks for client certificates exposes the chain a
//! client presented as `Conn::peer_certificates` on its HTTP/3 conns.

use rcgen::{CertifiedKey, KeyPair, generate_simple_self_signed};
use std::sync::Arc;
use trillium::Conn;
use trillium_client::{Client, Version};
use trillium_quinn::{ClientQuicConfig, QuicConfig};
use trillium_rustls::{
    RustlsAcceptor, RustlsConfig,
    rustls::{
        ClientConfig, RootCertStore, ServerConfig,
        crypto::{CryptoProvider, aws_lc_rs},
        pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
        server::WebPkiClientVerifier,
    },
};
use trillium_testing::{TestResult, client_config, config, harness, test};

fn provider() -> Arc<CryptoProvider> {
    aws_lc_rs::default_provider().into()
}

fn self_signed(name: &str) -> CertifiedKey<KeyPair> {
    generate_simple_self_signed([name.to_string()]).unwrap()
}

fn private_key(identity: &CertifiedKey<KeyPair>) -> PrivateKeyDer<'static> {
    PrivatePkcs8KeyDer::from(identity.signing_key.serialize_der()).into()
}

fn trusting(certificate: &CertificateDer<'static>) -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.add(certificate.clone()).unwrap();
    roots
}

/// Serves as `server`, accepting but not requiring a client certificate that is exactly
/// `trusted_client`.
fn server_config(
    server: &CertifiedKey<KeyPair>,
    trusted_client: &CertificateDer<'static>,
) -> ServerConfig {
    let verifier =
        WebPkiClientVerifier::builder_with_provider(trusting(trusted_client).into(), provider())
            .allow_unauthenticated()
            .build()
            .unwrap();

    ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![server.cert.der().clone()], private_key(server))
        .unwrap()
}

fn client(server: &CertifiedKey<KeyPair>, identity: Option<&CertifiedKey<KeyPair>>) -> Client {
    let builder = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(trusting(server.cert.der()));

    let tls_config = match identity {
        Some(identity) => builder
            .with_client_auth_cert(vec![identity.cert.der().clone()], private_key(identity))
            .unwrap(),
        None => builder.with_no_client_auth(),
    };

    Client::new_with_quic(
        RustlsConfig::new(tls_config.clone(), client_config()),
        ClientQuicConfig::from_rustls_client_config(tls_config),
    )
}

/// Responds with whose certificate the conn carries: `expected`'s, someone else's, or none.
fn report_peer(expected: CertificateDer<'static>) -> impl trillium::Handler {
    move |conn: Conn| {
        let report = match conn.peer_certificates() {
            None => "none",
            Some(chain) if chain.chain().eq([&*expected]) => "expected",
            Some(_) => "unexpected",
        };
        async move { conn.ok(report) }
    }
}

#[test(harness)]
async fn a_presented_client_certificate_reaches_the_h3_handler() -> TestResult {
    let server = self_signed("localhost");
    let client_identity = self_signed("client.example");
    let tls_config = server_config(&server, client_identity.cert.der());

    let handle = config()
        .with_port(0)
        .with_host("localhost")
        .without_signals()
        .with_acceptor(RustlsAcceptor::from(tls_config.clone()))
        .with_quic(QuicConfig::from_rustls_server_config(tls_config))
        .spawn(report_peer(client_identity.cert.der().clone()));
    let port = handle.info().await.tcp_socket_addr().unwrap().port();

    for (identity, expected) in [(Some(&client_identity), "expected"), (None, "none")] {
        let mut conn = client(&server, identity)
            .get(format!("https://localhost:{port}/"))
            .with_http_version(Version::Http3)
            .await?;
        assert_eq!(conn.http_version(), Version::Http3);
        assert_eq!(
            conn.response_body().read_string().await?,
            expected,
            "client certificate presented: {}",
            identity.is_some()
        );
    }

    handle.shut_down().await;
    Ok(())
}
