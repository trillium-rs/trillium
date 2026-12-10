use async_native_tls::{TlsConnector, TlsStream};
use std::{
    fmt::{Debug, Formatter},
    io::{Error, IoSlice, IoSliceMut, Result},
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use trillium_server_common::{
    AsyncRead, AsyncWrite, Connector, Destination, TcpKeepalive, Transport, Url,
};

/// Configuration for the native tls client connector
#[derive(Clone)]
#[deprecated(
    note = "trillium-native-tls is deprecated: on macOS it cannot negotiate TLS 1.3 or \
            post-quantum key exchange, and it never negotiates HTTP/2. Use trillium-rustls or \
            trillium-openssl."
)]
pub struct NativeTlsConfig<Config> {
    /// configuration for the inner Connector (usually tcp)
    pub tcp_config: Config,

    /// native tls configuration
    ///
    /// Although async_native_tls calls this
    /// a TlsConnector, it's actually a builder ¯\_(ツ)_/¯
    pub tls_connector: Arc<TlsConnector>,
}

impl<C: Connector> NativeTlsConfig<C> {
    /// replace the tcp config
    pub fn with_tcp_config(mut self, config: C) -> Self {
        self.tcp_config = config;
        self
    }
}

impl<C: Connector> From<C> for NativeTlsConfig<C> {
    fn from(tcp_config: C) -> Self {
        Self {
            tcp_config,
            tls_connector: Arc::new(TlsConnector::default()),
        }
    }
}

impl<Config: Debug> Debug for NativeTlsConfig<Config> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeTlsConfig")
            .field("tcp_config", &self.tcp_config)
            .field("tls_connector", &format_args!(".."))
            .finish()
    }
}

impl<Config: Default> Default for NativeTlsConfig<Config> {
    fn default() -> Self {
        Self {
            tcp_config: Config::default(),
            tls_connector: Arc::new(TlsConnector::default()),
        }
    }
}

impl<Config> AsRef<Config> for NativeTlsConfig<Config> {
    fn as_ref(&self) -> &Config {
        &self.tcp_config
    }
}

fn destination_host(destination: &Destination) -> Result<String> {
    if let Some(host) = destination.host() {
        Ok(host.to_owned())
    } else {
        Ok(destination
            .addrs()
            .first()
            .ok_or_else(|| {
                Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "bare-ip destination has no socket address",
                )
            })?
            .ip()
            .to_string())
    }
}

impl<T: Connector> Connector for NativeTlsConfig<T> {
    type Runtime = T::Runtime;
    type Transport = NativeTlsClientTransport<T::Transport>;
    type Udp = T::Udp;

    async fn connect(&self, url: &Url) -> Result<Self::Transport> {
        self.connect_to(Destination::from_url(url)?).await
    }

    async fn connect_to(&self, destination: Destination) -> Result<Self::Transport> {
        if !destination.secure() {
            return self
                .tcp_config
                .connect_to(destination)
                .await
                .map(NativeTlsClientTransport::from);
        }

        // The server name comes from the destination, never the dialed address; capture a domain
        // before the dial moves the destination, deferring the host-less (bare-IP) case to the
        // address actually connected to.
        let domain = destination.host().map(str::to_owned);
        let inner_stream = self
            .tcp_config
            .connect_to(destination.with_secure(false))
            .await?;
        let host = match domain {
            Some(domain) => domain,
            None => inner_stream
                .peer_addr()?
                .ok_or_else(|| Error::other("no peer address for bare-ip destination"))?
                .ip()
                .to_string(),
        };

        // `destination.alpn()` is intentionally ignored: `async-native-tls` does not yet expose
        // per-connection ALPN configuration. Honoring the override awaits the upstream ALPN support
        // PR; until then this connector negotiates no ALPN (effectively h1-only).
        self.tls_connector
            .connect(host.as_str(), inner_stream)
            .await
            .map_err(|e| Error::other(e.to_string()))
            .map(NativeTlsClientTransport::from)
    }

    async fn connect_over(
        &self,
        transport: Box<dyn Transport>,
        destination: Destination,
    ) -> Result<Box<dyn Transport>> {
        if !destination.secure() {
            return self.tcp_config.connect_over(transport, destination).await;
        }

        let host = destination_host(&destination)?;
        let stream = self
            .tls_connector
            .connect(host.as_str(), transport)
            .await
            .map_err(|e| Error::other(e.to_string()))?;
        Ok(Box::new(
            NativeTlsClientTransport::<Box<dyn Transport>>::from(stream),
        ))
    }

    fn runtime(&self) -> Self::Runtime {
        self.tcp_config.runtime()
    }

    async fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>> {
        self.tcp_config.resolve(host, port).await
    }
}

/// Client [`Transport`] for the native tls connector
///
/// This may represent either an encrypted tls connection or a plaintext
/// connection

#[derive(Debug)]
pub struct NativeTlsClientTransport<T>(NativeTlsClientTransportInner<T>);

impl<T: AsyncWrite + AsyncRead + Unpin> NativeTlsClientTransport<T> {
    /// Borrow the TlsStream, if this connection is tls.
    ///
    /// Returns None otherwise
    pub fn as_tls(&self) -> Option<&TlsStream<T>> {
        match &self.0 {
            Tcp(_) => None,
            Tls(tls) => Some(tls),
        }
    }
}

impl<T> From<T> for NativeTlsClientTransport<T> {
    fn from(value: T) -> Self {
        Self(Tcp(value))
    }
}

impl<T> From<TlsStream<T>> for NativeTlsClientTransport<T> {
    fn from(value: TlsStream<T>) -> Self {
        Self(Tls(value))
    }
}

impl<T: Transport> AsRef<T> for NativeTlsClientTransport<T> {
    fn as_ref(&self) -> &T {
        match &self.0 {
            Tcp(transport) => transport,
            Tls(tls_stream) => tls_stream.get_ref(),
        }
    }
}

#[derive(Debug)]
enum NativeTlsClientTransportInner<T> {
    Tcp(T),
    Tls(TlsStream<T>),
}
use NativeTlsClientTransportInner::{Tcp, Tls};

impl<T: AsyncRead + AsyncWrite + Unpin> AsyncRead for NativeTlsClientTransport<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<Result<usize>> {
        match &mut self.0 {
            Tcp(t) => Pin::new(t).poll_read(cx, buf),
            Tls(t) => Pin::new(t).poll_read(cx, buf),
        }
    }

    fn poll_read_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
    ) -> Poll<Result<usize>> {
        match &mut self.0 {
            Tcp(t) => Pin::new(t).poll_read_vectored(cx, bufs),
            Tls(t) => Pin::new(t).poll_read_vectored(cx, bufs),
        }
    }
}

impl<T: AsyncRead + AsyncWrite + Unpin> AsyncWrite for NativeTlsClientTransport<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize>> {
        match &mut self.0 {
            Tcp(t) => Pin::new(t).poll_write(cx, buf),
            Tls(t) => Pin::new(t).poll_write(cx, buf),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        match &mut self.0 {
            Tcp(t) => Pin::new(t).poll_flush(cx),
            Tls(t) => Pin::new(t).poll_flush(cx),
        }
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        match &mut self.0 {
            Tcp(t) => Pin::new(t).poll_close(cx),
            Tls(t) => Pin::new(t).poll_close(cx),
        }
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<Result<usize>> {
        match &mut self.0 {
            Tcp(t) => Pin::new(t).poll_write_vectored(cx, bufs),
            Tls(t) => Pin::new(t).poll_write_vectored(cx, bufs),
        }
    }
}

impl<T: Transport> Transport for NativeTlsClientTransport<T> {
    fn set_tcp_keepalive(&mut self, keepalive: Option<TcpKeepalive>) -> Result<()> {
        match &mut self.0 {
            Tcp(transport) => transport.set_tcp_keepalive(keepalive),
            Tls(tls_stream) => tls_stream.get_mut().set_tcp_keepalive(keepalive),
        }
    }

    fn peer_addr(&self) -> Result<Option<SocketAddr>> {
        self.as_ref().peer_addr()
    }

    // `negotiated_alpn` is left at the trait default (`None`). `native-tls` exposes the negotiated
    // ALPN protocol via `TlsStream::negotiated_alpn` (gated on the `alpn` feature), but the
    // `async-native-tls` 0.6 wrapper keeps its inner `native_tls::TlsStream` private and offers no
    // accessor for it, so we cannot reach the value from here. Lift this once async-native-tls
    // exposes the read side.
}
