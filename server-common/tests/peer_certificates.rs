//! The certificate chain a transport reports for its peer reaches handlers as conn state, whichever
//! HTTP version the connection speaks and whether or not the acceptor is type-erased.

use std::{
    convert::Infallible,
    io,
    net::{Ipv4Addr, SocketAddr},
    pin::Pin,
    task::{Context, Poll},
};
use trillium::{Conn, PeerCertificates};
use trillium_client::{Client, Version};
use trillium_server_common::{Acceptor, AsyncRead, AsyncWrite, Transport};
use trillium_smol::{ClientConfig, async_global_executor::block_on, config};

/// Passes bytes through untouched while reporting a fixed chain, standing in for a TLS transport
/// whose peer authenticated with a certificate.
struct Certified<T>(T);

impl<T: AsyncRead + Unpin> AsyncRead for Certified<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Certified<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_close(cx)
    }
}

impl<T: Transport> Transport for Certified<T> {
    fn peer_certificates(&self) -> Option<PeerCertificates> {
        PeerCertificates::new([b"leaf".as_slice(), b"intermediate"])
    }
}

#[derive(Clone)]
struct CertifyingAcceptor;

impl<T: Transport> Acceptor<T> for CertifyingAcceptor {
    type Error = Infallible;
    type Output = Certified<T>;

    async fn accept(&self, input: T) -> Result<Certified<T>, Infallible> {
        Ok(Certified(input))
    }
}

async fn report_chain(conn: Conn) -> Conn {
    let body = conn.peer_certificates().map_or_else(
        || String::from("none"),
        |certificates| {
            certificates
                .chain()
                .map(String::from_utf8_lossy)
                .collect::<Vec<_>>()
                .join(",")
        },
    );
    conn.ok(body)
}

fn localhost() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

async fn reported_chain(addr: SocketAddr, version: Version) -> String {
    let mut conn = Client::new(ClientConfig::default())
        .get(format!("http://{addr}/"))
        .with_http_version(version)
        .await
        .unwrap();
    assert_eq!(conn.http_version(), version);
    conn.response_body().read_string().await.unwrap()
}

#[test]
fn handlers_see_the_chain_the_transport_reports() {
    block_on(async {
        let handle = config()
            .without_signals()
            .with_host("127.0.0.1")
            .with_port(0)
            .with_acceptor(CertifyingAcceptor)
            .spawn(report_chain);
        let addr = *handle.info().await.tcp_socket_addr().unwrap();

        for version in [Version::Http1_1, Version::Http2] {
            assert_eq!(
                reported_chain(addr, version).await,
                "leaf,intermediate",
                "{version}"
            );
        }

        handle.shut_down().await;
    });
}

#[test]
fn a_type_erased_acceptor_still_reports_the_chain() {
    block_on(async {
        let handle = config()
            .without_signals()
            .listeners()
            .bind_tcp(localhost())
            .unwrap()
            .bind_tls(localhost(), CertifyingAcceptor)
            .unwrap()
            .spawn(report_chain);
        let info = handle.info().await;
        let [plain, certified] = info.listeners() else {
            panic!("expected two listeners, got {:?}", info.listeners());
        };
        let (plain, certified) = (
            plain.socket_addr().unwrap(),
            certified.socket_addr().unwrap(),
        );

        for version in [Version::Http1_1, Version::Http2] {
            assert_eq!(reported_chain(plain, version).await, "none", "{version}");
            assert_eq!(
                reported_chain(certified, version).await,
                "leaf,intermediate",
                "{version}"
            );
        }

        handle.shut_down().await;
    });
}
