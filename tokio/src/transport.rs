use async_compat::Compat;
use socket2::SockRef;
use std::{io::Result, net::SocketAddr};
use tokio::net::{TcpStream, ToSocketAddrs};
use trillium::TcpKeepalive;
use trillium_macros::{AsyncRead, AsyncWrite};
use trillium_server_common::{AsyncRead, AsyncWrite, Transport};

/// A transport newtype for tokio
#[derive(Debug, Clone, AsyncRead, AsyncWrite)]
pub struct TokioTransport<T>(pub(crate) T);

impl<T> TokioTransport<T> {
    /// returns the contained type
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl TokioTransport<Compat<TcpStream>> {
    /// initiates an outbound http connection
    pub async fn connect(socket: impl ToSocketAddrs) -> Result<Self> {
        TcpStream::connect(socket)
            .await
            .map(|t| Self(Compat::new(t)))
    }
}

impl<T> From<T> for TokioTransport<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

impl Transport for TokioTransport<Compat<TcpStream>> {
    fn peer_addr(&self) -> Result<Option<SocketAddr>> {
        self.0.get_ref().peer_addr().map(Some)
    }

    fn set_ip_ttl(&mut self, ttl: u32) -> Result<()> {
        self.0.get_mut().set_ttl(ttl)
    }

    fn set_nodelay(&mut self, nodelay: bool) -> Result<()> {
        self.0.get_mut().set_nodelay(nodelay)
    }

    fn set_tcp_keepalive(&mut self, keepalive: Option<TcpKeepalive>) -> Result<()> {
        let socket = SockRef::from(self.0.get_ref());
        match keepalive {
            Some(keepalive) => socket.set_tcp_keepalive(&socket2_keepalive(keepalive)),
            None => socket.set_keepalive(false),
        }
    }
}

fn socket2_keepalive(keepalive: TcpKeepalive) -> socket2::TcpKeepalive {
    let params = socket2::TcpKeepalive::new().with_time(keepalive.idle());

    // A subset of the platforms on which socket2 can set the probe interval and count.
    #[cfg(any(
        target_os = "android",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "illumos",
        target_os = "ios",
        target_os = "linux",
        target_os = "macos",
        target_os = "netbsd",
        target_os = "windows",
    ))]
    let params = params
        .with_interval(keepalive.interval())
        .with_retries(keepalive.retries());

    params
}

#[cfg(unix)]
impl Transport for TokioTransport<Compat<tokio::net::UnixStream>> {}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn set_tcp_keepalive_configures_the_socket() {
        {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut transport = TokioTransport::connect(listener.local_addr().unwrap())
                .await
                .unwrap();

            let keepalive = TcpKeepalive::new()
                .with_idle(Duration::from_secs(42))
                .with_interval(Duration::from_secs(7))
                .with_retries(5);
            transport.set_tcp_keepalive(Some(keepalive)).unwrap();

            let socket = SockRef::from(transport.0.get_ref());
            assert!(socket.keepalive().unwrap());
            assert_eq!(socket.tcp_keepalive_time().unwrap(), keepalive.idle());
            assert_eq!(
                socket.tcp_keepalive_interval().unwrap(),
                keepalive.interval()
            );
            assert_eq!(socket.tcp_keepalive_retries().unwrap(), keepalive.retries());

            transport.set_tcp_keepalive(None).unwrap();
            assert!(!SockRef::from(transport.0.get_ref()).keepalive().unwrap());
        }
    }
}
