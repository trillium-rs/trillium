use super::{BoxedFuture, QuicConnection, QuicEndpoint};
use std::{borrow::Cow, fmt::Debug, io, net::SocketAddr, sync::Arc};

trait ObjectSafeQuicEndpoint: Send + Sync {
    fn accept(&self) -> BoxedFuture<'_, Option<QuicConnection>>;
    fn connect<'a>(
        &'a self,
        addr: SocketAddr,
        server_name: &'a str,
    ) -> BoxedFuture<'a, io::Result<QuicConnection>>;
    fn connect_with_alpn<'a>(
        &'a self,
        addr: SocketAddr,
        server_name: &'a str,
        alpn: &'a [Cow<'static, [u8]>],
    ) -> BoxedFuture<'a, io::Result<QuicConnection>>;
    fn local_addr(&self) -> io::Result<SocketAddr>;
}

impl<T: QuicEndpoint> ObjectSafeQuicEndpoint for T {
    fn accept(&self) -> BoxedFuture<'_, Option<QuicConnection>> {
        Box::pin(async { QuicEndpoint::accept(self).await.map(QuicConnection::from) })
    }

    fn connect<'a>(
        &'a self,
        addr: SocketAddr,
        server_name: &'a str,
    ) -> BoxedFuture<'a, io::Result<QuicConnection>> {
        Box::pin(async move {
            QuicEndpoint::connect(self, addr, server_name)
                .await
                .map(QuicConnection::from)
        })
    }

    fn connect_with_alpn<'a>(
        &'a self,
        addr: SocketAddr,
        server_name: &'a str,
        alpn: &'a [Cow<'static, [u8]>],
    ) -> BoxedFuture<'a, io::Result<QuicConnection>> {
        Box::pin(async move {
            QuicEndpoint::connect_with_alpn(self, addr, server_name, alpn)
                .await
                .map(QuicConnection::from)
        })
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        QuicEndpoint::local_addr(self)
    }
}

/// A type-erased QUIC endpoint, equivalent to `Arc<dyn QuicEndpoint>`.
/// Cheaply cloneable.
#[derive(Clone)]
pub struct ArcedQuicEndpoint(Arc<dyn ObjectSafeQuicEndpoint>);

impl Debug for ArcedQuicEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ArcedQuicEndpoint").finish()
    }
}

impl<T: QuicEndpoint> From<T> for ArcedQuicEndpoint {
    fn from(endpoint: T) -> Self {
        Self(Arc::new(endpoint))
    }
}

impl ArcedQuicEndpoint {
    /// Accept the next inbound QUIC connection.
    pub async fn accept(&self) -> Option<QuicConnection> {
        self.0.accept().await
    }

    /// Initiate a QUIC connection to the given address.
    pub async fn connect(&self, addr: SocketAddr, server_name: &str) -> io::Result<QuicConnection> {
        self.0.connect(addr, server_name).await
    }

    /// Initiate a QUIC connection advertising `alpn` for this connection only, overriding the
    /// endpoint's configured default ALPN. An empty list uses the default.
    pub async fn connect_with_alpn(
        &self,
        addr: SocketAddr,
        server_name: &str,
        alpn: &[Cow<'static, [u8]>],
    ) -> io::Result<QuicConnection> {
        self.0.connect_with_alpn(addr, server_name, alpn).await
    }

    /// The local address this endpoint is bound to, if the adapter supports reporting it.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }
}
