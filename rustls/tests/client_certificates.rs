//! A server whose rustls configuration asks for client certificates exposes the chain a client
//! presented as `Conn::peer_certificates`.

use rcgen::{CertifiedKey, KeyPair, generate_simple_self_signed};
use std::{error::Error, sync::Arc};
use test_harness::test;
use trillium::Conn;
use trillium_client::{Client, Version};
use trillium_rustls::{
    RustlsAcceptor, RustlsConfig,
    rustls::{
        ClientConfig, RootCertStore, ServerConfig,
        crypto::{CryptoProvider, aws_lc_rs},
        pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
        server::WebPkiClientVerifier,
    },
};
use trillium_server_common::Url;
use trillium_testing::{client_config, config, harness};

type TestResult = Result<(), Box<dyn Error>>;

fn provider() -> Arc<CryptoProvider> {
    aws_lc_rs::default_provider().into()
}

fn alpn() -> Vec<Vec<u8>> {
    vec![b"h2".to_vec(), b"http/1.1".to_vec()]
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

/// Serves over TLS as `server`, accepting but not requiring a client certificate that is exactly
/// `trusted_client`.
fn acceptor(
    server: &CertifiedKey<KeyPair>,
    trusted_client: &CertificateDer<'static>,
) -> RustlsAcceptor {
    let verifier =
        WebPkiClientVerifier::builder_with_provider(trusting(trusted_client).into(), provider())
            .allow_unauthenticated()
            .build()
            .unwrap();

    let mut server_config = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![server.cert.der().clone()], private_key(server))
        .unwrap();
    server_config.alpn_protocols = alpn();
    server_config.into()
}

fn client(server: &CertifiedKey<KeyPair>, identity: Option<&CertifiedKey<KeyPair>>) -> Client {
    let builder = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(trusting(server.cert.der()));

    let mut tls_config = match identity {
        Some(identity) => builder
            .with_client_auth_cert(vec![identity.cert.der().clone()], private_key(identity))
            .unwrap(),
        None => builder.with_no_client_auth(),
    };
    tls_config.alpn_protocols = alpn();

    Client::new(RustlsConfig::new(tls_config, client_config()))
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
async fn a_presented_client_certificate_reaches_the_handler() -> TestResult {
    let server = self_signed("localhost");
    let client_identity = self_signed("client.example");
    let port = portpicker::pick_unused_port().expect("could not pick a port");
    let url: Url = format!("https://localhost:{port}").parse()?;

    let handle = config()
        .with_host("localhost")
        .with_port(port)
        .with_acceptor(acceptor(&server, client_identity.cert.der()))
        .spawn(report_peer(client_identity.cert.der().clone()));
    handle.info().await;

    for version in [Version::Http1_1, Version::Http2] {
        for (identity, expected) in [(Some(&client_identity), "expected"), (None, "none")] {
            let mut conn = client(&server, identity)
                .get(url.clone())
                .with_http_version(version)
                .await?;
            assert_eq!(conn.http_version(), version);
            assert_eq!(
                conn.response_body().read_string().await?,
                expected,
                "{version}, client certificate presented: {}",
                identity.is_some()
            );
        }
    }

    handle.shut_down().await;
    Ok(())
}
