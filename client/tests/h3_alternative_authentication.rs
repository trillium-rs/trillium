//! An HTTP/3 alternative for an origin can live on a different host, but it only speaks for the
//! origin if its certificate is valid for the origin's hostname.

use trillium::Conn;
use trillium_client::{Client, Error, Version};
use trillium_quinn::{ClientQuicConfig, QuicConfig};
use trillium_rustls::{
    RustlsAcceptor, RustlsConfig,
    rustls::{self, RootCertStore},
};
use trillium_testing::{TestResult, harness, test};

struct TestCert {
    cert_pem: Vec<u8>,
    key_pem: Vec<u8>,
    cert_der: rustls::pki_types::CertificateDer<'static>,
}

fn cert_for(host: &str) -> TestCert {
    let rcgen::CertifiedKey {
        cert, signing_key, ..
    } = rcgen::generate_simple_self_signed(vec![host.to_string()]).unwrap();
    TestCert {
        cert_pem: cert.pem().into_bytes(),
        key_pem: signing_key.serialize_pem().into_bytes(),
        cert_der: cert.der().clone(),
    }
}

fn client_trusting(certs: &[&TestCert]) -> Client {
    let mut roots = RootCertStore::empty();
    for cert in certs {
        roots.add(cert.cert_der.clone()).unwrap();
    }
    let tls = rustls::ClientConfig::builder_with_provider(
        rustls::crypto::aws_lc_rs::default_provider().into(),
    )
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();

    Client::new_with_quic(
        RustlsConfig::new(tls.clone(), trillium_smol::ClientConfig::default()),
        ClientQuicConfig::from_rustls_client_config(tls),
    )
}

/// Request `https://localhost` twice, where the first response advertises an alternative at
/// `127.0.0.1` presenting `alternative_cert`. Returns the second response's body and version.
async fn request_after_alt_svc(
    origin_cert: &TestCert,
    alternative_cert: &TestCert,
) -> Result<(String, Version), Error> {
    let alternative = trillium_smol::config()
        .with_host("127.0.0.1")
        .with_port(0)
        .with_acceptor(RustlsAcceptor::from_single_cert(
            &alternative_cert.cert_pem,
            &alternative_cert.key_pem,
        ))
        .with_quic(QuicConfig::from_single_cert(
            &alternative_cert.cert_pem,
            &alternative_cert.key_pem,
        ))
        .spawn(|conn: Conn| async move { conn.ok("alternative") });
    let alternative_port = alternative.info().await.tcp_socket_addr().unwrap().port();

    let origin = trillium_smol::config()
        .with_host("localhost")
        .with_port(0)
        .with_acceptor(RustlsAcceptor::from_single_cert(
            &origin_cert.cert_pem,
            &origin_cert.key_pem,
        ))
        .spawn(move |conn: Conn| async move {
            conn.with_response_header("alt-svc", format!(r#"h3="127.0.0.1:{alternative_port}""#))
                .ok("origin")
        });
    let origin_port = origin.info().await.tcp_socket_addr().unwrap().port();

    let client = client_trusting(&[origin_cert, alternative_cert]);
    let url = format!("https://localhost:{origin_port}/");

    let mut conn = client.get(url.as_str()).await?;
    assert_eq!(conn.response_body().read_string().await?, "origin");

    let mut conn = client.get(url.as_str()).await?;
    let body = conn.response_body().read_string().await?;
    let version = conn.http_version();

    drop(conn);
    origin.shut_down().await;
    alternative.shut_down().await;
    Ok((body, version))
}

#[test(harness)]
async fn alt_svc_host_with_only_its_own_certificate_is_rejected() -> TestResult {
    let (body, version) =
        request_after_alt_svc(&cert_for("localhost"), &cert_for("127.0.0.1")).await?;
    assert_eq!(body, "origin");
    assert_ne!(version, Version::Http3);
    Ok(())
}

#[test(harness)]
async fn alt_svc_host_with_the_origin_certificate_is_used() -> TestResult {
    let cert = cert_for("localhost");
    let (body, version) = request_after_alt_svc(&cert, &cert).await?;
    assert_eq!(body, "alternative");
    assert_eq!(version, Version::Http3);
    Ok(())
}

#[cfg(feature = "hickory")]
mod https_records {
    use super::{TestCert, cert_for, client_trusting};
    use hickory_proto::{
        op::{Message, MessageType, OpCode},
        rr::{
            Name, RData, Record,
            rdata::{
                A, HTTPS, SVCB,
                svcb::{Alpn, SvcParamKey, SvcParamValue},
            },
        },
    };
    use std::net::Ipv4Addr;
    use trillium::Conn;
    use trillium_client::{Error, Version};
    use trillium_quinn::QuicConfig;
    use trillium_rustls::RustlsAcceptor;
    use trillium_testing::{TestResult, harness, test};

    /// Resolves every name to loopback, with an HTTPS record naming `alternative.test:port` as an
    /// h3 endpoint.
    fn dns_response(port: u16) -> Vec<u8> {
        let name = Name::from_utf8("origin.test.").unwrap();
        let svcb = SVCB::new(
            1,
            Name::from_utf8("alternative.test.").unwrap(),
            vec![
                (
                    SvcParamKey::Alpn,
                    SvcParamValue::Alpn(Alpn(vec!["h3".into()])),
                ),
                (SvcParamKey::Port, SvcParamValue::Port(port)),
            ],
        );
        let mut message = Message::new(0, MessageType::Response, OpCode::Query);
        message.add_answer(Record::from_rdata(
            name.clone(),
            60,
            RData::A(A(Ipv4Addr::LOCALHOST)),
        ));
        message.add_answer(Record::from_rdata(name, 60, RData::HTTPS(HTTPS(svcb))));
        message.to_vec().unwrap()
    }

    /// Request `https://origin.test`, whose HTTPS record targets `alternative.test` presenting
    /// `alternative_cert`. Returns the response's body and version.
    async fn request_with_https_record(
        origin_cert: &TestCert,
        alternative_cert: &TestCert,
    ) -> Result<(String, Version), Error> {
        let alternative = trillium_smol::config()
            .with_host("127.0.0.1")
            .with_port(0)
            .with_acceptor(RustlsAcceptor::from_single_cert(
                &alternative_cert.cert_pem,
                &alternative_cert.key_pem,
            ))
            .with_quic(QuicConfig::from_single_cert(
                &alternative_cert.cert_pem,
                &alternative_cert.key_pem,
            ))
            .spawn(|conn: Conn| async move { conn.ok("alternative") });
        let alternative_port = alternative.info().await.tcp_socket_addr().unwrap().port();

        let origin = trillium_smol::config()
            .with_host("127.0.0.1")
            .with_port(0)
            .with_acceptor(RustlsAcceptor::from_single_cert(
                &origin_cert.cert_pem,
                &origin_cert.key_pem,
            ))
            .spawn(|conn: Conn| async move { conn.ok("origin") });
        let origin_port = origin.info().await.tcp_socket_addr().unwrap().port();

        let resolver = trillium_smol::config()
            .with_host("127.0.0.1")
            .with_port(0)
            .spawn(move |conn: Conn| async move {
                conn.with_response_header("content-type", "application/dns-message")
                    .ok(dns_response(alternative_port))
            });
        let resolver_addr = resolver.info().await.tcp_socket_addr().copied().unwrap();

        let client = client_trusting(&[origin_cert, alternative_cert])
            .with_doh(format!("http://{resolver_addr}/dns-query"));

        let mut conn = client
            .get(format!("https://origin.test:{origin_port}/"))
            .await?;
        let body = conn.response_body().read_string().await?;
        let version = conn.http_version();

        drop(conn);
        origin.shut_down().await;
        alternative.shut_down().await;
        resolver.shut_down().await;
        Ok((body, version))
    }

    #[test(harness)]
    async fn target_with_only_its_own_certificate_is_rejected() -> TestResult {
        let (body, version) =
            request_with_https_record(&cert_for("origin.test"), &cert_for("alternative.test"))
                .await?;
        assert_eq!(body, "origin");
        assert_ne!(version, Version::Http3);
        Ok(())
    }

    #[test(harness)]
    async fn target_with_the_origin_certificate_is_used() -> TestResult {
        let cert = cert_for("origin.test");
        let (body, version) = request_with_https_record(&cert, &cert).await?;
        assert_eq!(body, "alternative");
        assert_eq!(version, Version::Http3);
        Ok(())
    }
}
