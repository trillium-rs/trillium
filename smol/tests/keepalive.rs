#![cfg(any(target_os = "linux", target_os = "macos"))]
use async_net::{TcpStream, unix::UnixStream};
use socket2::SockRef;
use std::{
    convert::Infallible,
    sync::{Arc, Mutex},
    time::Duration,
};
use test_harness::test;
use trillium::TcpKeepalive;
use trillium_client::Client;
use trillium_server_common::{Acceptor, Binding};
use trillium_smol::{ClientConfig, SmolTransport, config};
use trillium_testing::harness;

type Accepted = Binding<SmolTransport<TcpStream>, SmolTransport<UnixStream>>;

/// Records the keepalive options of each accepted socket, as the operating system reports them.
#[derive(Clone, Default)]
struct ObserveKeepalive(Arc<Mutex<Vec<Option<TcpKeepalive>>>>);

impl Acceptor<Accepted> for ObserveKeepalive {
    type Error = Infallible;
    type Output = Accepted;

    async fn accept(&self, input: Accepted) -> Result<Accepted, Infallible> {
        let stream = input.get_tcp().unwrap().clone().into_inner();
        let socket = SockRef::from(&stream);
        let observed = socket.keepalive().unwrap().then(|| {
            TcpKeepalive::new()
                .with_idle(socket.tcp_keepalive_time().unwrap())
                .with_interval(socket.tcp_keepalive_interval().unwrap())
                .with_retries(socket.tcp_keepalive_retries().unwrap())
        });
        self.0.lock().unwrap().push(observed);
        Ok(input)
    }

    fn is_secure(&self) -> bool {
        false
    }
}

async fn keepalive_of_accepted_connection(keepalive: Option<TcpKeepalive>) -> Option<TcpKeepalive> {
    let observer = ObserveKeepalive::default();
    let mut config = config()
        .with_host("127.0.0.1")
        .with_port(0)
        .without_signals()
        .with_acceptor(observer.clone());
    if let Some(keepalive) = keepalive {
        config = config.with_tcp_keepalive(keepalive);
    }

    let handle = config.spawn("ok");
    let info = handle.info().await;
    let url = format!("http://{}/", info.tcp_socket_addr().unwrap());

    let client = Client::new(ClientConfig::default());
    let conn = client.get(url).await.unwrap();
    assert_eq!(conn.status().unwrap(), 200);
    drop(conn);
    handle.shut_down().await;

    let observed = observer.0.lock().unwrap();
    assert_eq!(observed.len(), 1);
    observed[0]
}

#[test(harness)]
async fn configured_keepalive_is_applied_to_accepted_connections() {
    let keepalive = TcpKeepalive::new()
        .with_idle(Duration::from_secs(42))
        .with_interval(Duration::from_secs(7))
        .with_retries(5);

    assert_eq!(
        keepalive_of_accepted_connection(Some(keepalive)).await,
        Some(keepalive)
    );
}

#[test(harness)]
async fn keepalive_is_off_unless_configured() {
    assert_eq!(keepalive_of_accepted_connection(None).await, None);
}
