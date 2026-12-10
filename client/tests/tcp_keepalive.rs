use std::{
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use trillium_client::{Client, Connector, TcpKeepalive, Url};
use trillium_macros::{AsyncRead, AsyncWrite};
use trillium_rustls::{
    RustlsAcceptor, RustlsConfig,
    rustls::{ClientConfig, RootCertStore},
};
use trillium_server_common::{AsyncRead, AsyncWrite, Destination, Transport};
use trillium_testing::{TestResult, harness, test};

type Applied = Arc<Mutex<Vec<Option<TcpKeepalive>>>>;

/// Wraps a connector so that every keepalive setting applied to one of its transports is recorded.
#[derive(Debug, Clone)]
struct Recording<C> {
    connector: C,
    applied: Applied,
}

impl<C> Recording<C> {
    fn new(connector: C) -> (Self, Applied) {
        let applied = Applied::default();
        (
            Self {
                connector,
                applied: applied.clone(),
            },
            applied,
        )
    }
}

#[derive(Debug, AsyncRead, AsyncWrite)]
struct RecordingTransport<T> {
    #[async_io]
    transport: T,
    applied: Applied,
}

impl<T: Transport> Transport for RecordingTransport<T> {
    fn set_tcp_keepalive(&mut self, keepalive: Option<TcpKeepalive>) -> io::Result<()> {
        self.applied.lock().unwrap().push(keepalive);
        Ok(())
    }

    fn peer_addr(&self) -> io::Result<Option<SocketAddr>> {
        self.transport.peer_addr()
    }
}

impl<C: Connector> Connector for Recording<C> {
    type Runtime = C::Runtime;
    type Transport = RecordingTransport<C::Transport>;
    type Udp = C::Udp;

    async fn connect(&self, url: &Url) -> io::Result<Self::Transport> {
        Ok(RecordingTransport {
            transport: self.connector.connect(url).await?,
            applied: self.applied.clone(),
        })
    }

    async fn connect_to(&self, destination: Destination) -> io::Result<Self::Transport> {
        Ok(RecordingTransport {
            transport: self.connector.connect_to(destination).await?,
            applied: self.applied.clone(),
        })
    }

    fn runtime(&self) -> Self::Runtime {
        self.connector.runtime()
    }

    async fn resolve(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        self.connector.resolve(host, port).await
    }
}

fn keepalive() -> TcpKeepalive {
    TcpKeepalive::new()
        .with_idle(Duration::from_secs(42))
        .with_interval(Duration::from_secs(7))
        .with_retries(5)
}

#[test(harness)]
async fn off_by_default() -> TestResult {
    let (connector, applied) = Recording::new(trillium_testing::connector("ok"));
    let client = Client::new(connector);
    assert_eq!(client.tcp_keepalive(), None);

    let _conn = client.get("http://example.com/").await?.success()?;
    assert!(applied.lock().unwrap().is_empty());
    Ok(())
}

#[test(harness)]
async fn applied_to_new_connections() -> TestResult {
    let (connector, applied) = Recording::new(trillium_testing::connector("ok"));
    let client = Client::new(connector).with_tcp_keepalive(keepalive());

    let _conn = client.get("http://example.com/").await?.success()?;
    assert_eq!(*applied.lock().unwrap(), [Some(keepalive())]);

    let client = client.without_tcp_keepalive().without_keepalive();
    let _conn = client.get("http://example.com/").await?.success()?;
    assert_eq!(*applied.lock().unwrap(), [Some(keepalive())]);
    Ok(())
}

#[test(harness)]
async fn applied_beneath_tls() -> TestResult {
    let rcgen::CertifiedKey {
        cert, signing_key, ..
    } = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();

    let server = trillium_smol::config()
        .with_host("localhost")
        .with_port(0)
        .with_acceptor(RustlsAcceptor::from_single_cert(
            cert.pem().as_bytes(),
            signing_key.serialize_pem().as_bytes(),
        ))
        .spawn("ok");
    let port = server.info().await.tcp_socket_addr().unwrap().port();

    let mut roots = RootCertStore::empty();
    roots.add(cert.der().clone()).unwrap();
    let tls = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();

    let (connector, applied) = Recording::new(trillium_smol::ClientConfig::default());
    let client =
        Client::new(RustlsConfig::new(Arc::new(tls), connector)).with_tcp_keepalive(keepalive());

    let _conn = client
        .get(format!("https://localhost:{port}/"))
        .await?
        .success()?;
    assert_eq!(*applied.lock().unwrap(), [Some(keepalive())]);

    server.shut_down().await;
    Ok(())
}
