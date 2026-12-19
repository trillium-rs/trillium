//! A server whose openssl configuration asks for client certificates exposes the chain a client
//! presented as `Conn::peer_certificates`.

use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, CertifiedKey, DnType, IsCa, KeyPair,
    generate_simple_self_signed,
};
use std::error::Error;
use test_harness::test;
use trillium::Conn;
use trillium_client::{Client, Version};
use trillium_openssl::{
    OpenSslAcceptor, OpenSslConfig,
    openssl::{
        pkey::{PKey, Private},
        ssl::{AlpnError, SslAcceptor, SslConnector, SslMethod, SslVerifyMode, select_next_proto},
        x509::X509,
    },
};
use trillium_server_common::Url;
use trillium_testing::{client_config, config, harness};

type TestResult = Result<(), Box<dyn Error>>;

const ALPN_WIRE: &[u8] = b"\x02h2\x08http/1.1";

/// A client certificate issued by an intermediate authority, which a root authority issued in
/// turn. The client presents the first two; the server trusts only the root.
struct ClientIdentity {
    root: X509,
    intermediate: X509,
    certificate: X509,
    key: PKey<Private>,
}

fn authority(name: &str) -> CertificateParams {
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.distinguished_name.push(DnType::CommonName, name);
    params
}

fn x509(der: &[u8]) -> X509 {
    X509::from_der(der).unwrap()
}

fn private_key(key: &KeyPair) -> PKey<Private> {
    PKey::private_key_from_pem(key.serialize_pem().as_bytes()).unwrap()
}

fn client_identity() -> ClientIdentity {
    let root =
        CertifiedIssuer::self_signed(authority("root"), KeyPair::generate().unwrap()).unwrap();
    let intermediate = CertifiedIssuer::signed_by(
        authority("intermediate"),
        KeyPair::generate().unwrap(),
        &root,
    )
    .unwrap();
    let key = KeyPair::generate().unwrap();
    let certificate = CertificateParams::new(vec!["client.example".to_string()])
        .unwrap()
        .signed_by(&key, &intermediate)
        .unwrap();

    ClientIdentity {
        root: x509(root.der()),
        intermediate: x509(intermediate.der()),
        certificate: x509(certificate.der()),
        key: private_key(&key),
    }
}

/// Serves over TLS as `server`, accepting but not requiring a client certificate that chains to
/// `trusted_root`.
fn acceptor(server: &CertifiedKey<KeyPair>, trusted_root: &X509) -> OpenSslAcceptor {
    let mut builder = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls()).unwrap();
    builder.set_certificate(&x509(server.cert.der())).unwrap();
    builder
        .set_private_key(&private_key(&server.signing_key))
        .unwrap();
    builder
        .cert_store_mut()
        .add_cert(trusted_root.clone())
        .unwrap();
    builder.set_verify(SslVerifyMode::PEER);
    builder
        .set_session_id_context(b"client_certificates")
        .unwrap();
    builder.set_alpn_select_callback(|_, client| {
        select_next_proto(ALPN_WIRE, client).ok_or(AlpnError::NOACK)
    });
    OpenSslAcceptor::new(builder.build())
}

fn client(server: &CertifiedKey<KeyPair>, identity: Option<&ClientIdentity>) -> Client {
    let mut builder = SslConnector::builder(SslMethod::tls_client()).unwrap();
    builder
        .cert_store_mut()
        .add_cert(x509(server.cert.der()))
        .unwrap();
    builder.set_alpn_protos(ALPN_WIRE).unwrap();
    if let Some(identity) = identity {
        builder.set_certificate(&identity.certificate).unwrap();
        builder.set_private_key(&identity.key).unwrap();
        builder
            .add_extra_chain_cert(identity.intermediate.clone())
            .unwrap();
    }
    Client::new(OpenSslConfig::new(builder.build(), client_config()))
}

/// Responds with whose chain the conn carries: `expected`, some other one, or none.
fn report_peer(expected: Vec<Vec<u8>>) -> impl trillium::Handler {
    move |conn: Conn| {
        let report = match conn.peer_certificates() {
            None => "none",
            Some(chain) if chain.chain().eq(expected.iter().map(Vec::as_slice)) => "expected",
            Some(_) => "unexpected",
        };
        async move { conn.ok(report) }
    }
}

#[test(harness)]
async fn a_presented_client_chain_reaches_the_handler() -> TestResult {
    let server = generate_simple_self_signed(["localhost".to_string()])?;
    let identity = client_identity();
    let port = portpicker::pick_unused_port().expect("could not pick a port");
    let url: Url = format!("https://localhost:{port}").parse()?;

    let handle = config()
        .with_host("localhost")
        .with_port(port)
        .with_acceptor(acceptor(&server, &identity.root))
        .spawn(report_peer(vec![
            identity.certificate.to_der()?,
            identity.intermediate.to_der()?,
        ]));
    handle.info().await;

    for version in [Version::Http1_1, Version::Http2] {
        for (identity, expected) in [(Some(&identity), "expected"), (None, "none")] {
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
