use crate::{Server, Transport};
use futures_lite::{AsyncRead, AsyncWrite};
use std::{borrow::Cow, future::Future, io, net::SocketAddr, pin::Pin};
use trillium::{Info, PeerCertificates};
use trillium_http::PeerGone;

mod boxed_streams;
mod connection;
mod endpoint;
mod no_quic;

pub use boxed_streams::{BoxedBidiStream, BoxedRecvStream, BoxedSendStream};
pub use connection::QuicConnection;
pub use endpoint::ArcedQuicEndpoint;

/// Abstraction over the inbound half of a QUIC stream (both bidi and inbound uni)
pub trait QuicTransportReceive: AsyncRead {
    /// Stop a receive stream, signaling an error code to the peer.
    fn stop(&mut self, code: u64);
}

/// Abstraction over the outbound half of a QUIC stream (both bidi and outbound uni)
pub trait QuicTransportSend: AsyncWrite {
    /// Close the send stream immediately with the provided error code.
    fn reset(&mut self, code: u64);

    /// A future that resolves when the peer abandons this send stream — `STOP_SENDING`,
    /// stream reset, or connection loss.
    ///
    /// QUIC signals departure out-of-band rather than through the byte stream, so nothing in
    /// the `AsyncRead` / `AsyncWrite` seam can observe it: writes to an abandoned stream are
    /// buffered rather than refused, and the recv half is at end-of-file for the whole life of
    /// a healthy request. This is the only way the layers above can tell.
    ///
    /// The default returns `None`, for transports that cannot report abandonment.
    fn stopped(&self) -> Option<PeerGone> {
        None
    }

    /// Set this stream's transmission priority relative to other streams on the same
    /// connection. Higher values are sent first when the connection is send-constrained.
    ///
    /// The default does nothing, for transports without per-stream prioritization.
    fn set_priority(&mut self, _priority: i32) {}
}

/// Abstraction over a QUIC bidirectional stream
pub trait QuicTransportBidi: QuicTransportReceive + QuicTransportSend + Transport {}

/// Abstraction over a single QUIC connection.
///
/// QUIC library adapters (e.g. trillium-quinn) implement this trait. The generic HTTP/3 connection
/// handler in server-common consumes it to manage streams without knowing about the underlying QUIC
/// implementation.
///
/// Implementations should be cheaply cloneable (typically wrapping an `Arc`-based connection
/// handle) since the connection handler clones this into spawned tasks.
pub trait QuicConnectionTrait: Clone + Send + Sync + 'static {
    /// A bidirectional stream
    type BidiStream: QuicTransportBidi + Unpin + Send + Sync + 'static;

    /// A unidirectional receive stream from the peer
    type RecvStream: QuicTransportReceive + Unpin + Send + Sync + 'static;

    /// A unidirectional send stream to the peer
    type SendStream: QuicTransportSend + Unpin + Send + Sync + 'static;

    /// Accept the next bidirectional stream opened by the peer.
    ///
    /// Returns the QUIC stream ID and a combined read/write transport.
    fn accept_bidi(&self) -> impl Future<Output = io::Result<(u64, Self::BidiStream)>> + Send;

    /// Accept the next unidirectional stream opened by the peer.
    ///
    /// Returns the QUIC stream ID and a receive-only stream.
    fn accept_uni(&self) -> impl Future<Output = io::Result<(u64, Self::RecvStream)>> + Send;

    /// Open a new unidirectional stream to the peer.
    ///
    /// Returns the QUIC stream ID and a send-only stream.
    fn open_uni(&self) -> impl Future<Output = io::Result<(u64, Self::SendStream)>> + Send;

    /// Open a new bidirectional stream to the peer.
    ///
    /// Returns the QUIC stream ID and a combined read/write transport.
    fn open_bidi(&self) -> impl Future<Output = io::Result<(u64, Self::BidiStream)>> + Send;

    /// The peer's address.
    fn remote_address(&self) -> SocketAddr;

    /// Close the entire QUIC connection with an error code and reason.
    fn close(&self, error_code: u64, reason: &[u8]);

    /// Send an unreliable datagram over the QUIC connection.
    ///
    /// Datagrams are atomic and unordered. The data must fit in a single QUIC packet
    /// (typically ~1200 bytes). Returns an error if datagrams are not supported by the
    /// peer or the data is too large.
    fn send_datagram(&self, data: &[u8]) -> io::Result<()>;

    /// Receive the next unreliable datagram from the peer, passing the raw bytes to `callback`.
    fn recv_datagram<F: FnOnce(&[u8]) + Send>(
        &self,
        callback: F,
    ) -> impl Future<Output = io::Result<()>> + Send;

    /// The maximum datagram payload size the peer will accept, if datagrams are supported.
    ///
    /// Returns `None` if the peer does not support datagrams.
    fn max_datagram_size(&self) -> Option<usize>;

    /// The certificate chain the peer presented during the handshake, if any.
    ///
    /// The default returns `None`.
    fn peer_certificates(&self) -> Option<PeerCertificates> {
        None
    }
}

/// Configuration for a QUIC endpoint, provided by the user at server setup time.
///
/// QUIC library adapters implement this (e.g. `trillium_quinn::QuicConfig`). The `()`
/// implementation produces no binding (HTTP/3 disabled).
///
/// The generic flow is:
/// 1. User provides a `QuicConfig` via [`Config::with_quic`](crate::Config)
/// 2. During server startup, `bind` is called with the TCP listener's address and runtime
/// 3. The resulting [`QuicEndpoint`] is stored on `RunningConfig` and drives the H3 accept loop
pub trait QuicConfig<S: Server>: Send + 'static {
    /// The bound endpoint type produced by [`bind`](QuicConfig::bind).
    type Endpoint: QuicEndpoint;

    /// Bind a QUIC endpoint to the given address.
    ///
    /// The runtime is provided so that QUIC library adapters can bridge
    /// to the active async runtime for timers, spawning, and UDP I/O.
    ///
    /// Returns `None` if QUIC is not configured (the `()` case), `Some(Ok(binding))` on success,
    /// or `Some(Err(..))` if binding fails.
    fn bind(
        self,
        addr: SocketAddr,
        runtime: S::Runtime,
        info: &mut Info,
    ) -> Option<io::Result<Self::Endpoint>>;

    /// Whether this is a real QUIC configuration (`true`) rather than the no-op `()` (`false`).
    ///
    /// Lets a caller decide whether to set up a QUIC listener at all without consuming `self` by
    /// calling [`bind`](Self::bind). The default returns `true`; only the `()` implementation
    /// overrides it.
    fn is_configured(&self) -> bool {
        true
    }

    /// Bind a QUIC endpoint over a pre-claimed [`std::net::UdpSocket`].
    ///
    /// The multi-listener server builder claims the UDP socket eagerly (fail-fast at
    /// `bind_quic` time) and hands it through to the adapter when the runtime is available.
    /// The default implementation reads the socket's local address and delegates to
    /// [`bind`](Self::bind), which is correct but rebinds the address; adapters should override
    /// to consume the pre-claimed socket directly (e.g. quinn accepts a `std::net::UdpSocket`
    /// in `Endpoint::new`).
    fn bind_with_socket(
        self,
        socket: std::net::UdpSocket,
        runtime: S::Runtime,
        info: &mut Info,
    ) -> io::Result<Self::Endpoint>
    where
        Self: Sized,
    {
        let addr = socket.local_addr()?;
        drop(socket);
        self.bind(addr, runtime, info).unwrap_or_else(|| {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "QuicConfig::bind returned None; this QuicConfig is a no-op and cannot be bound \
                 with bind_with_socket",
            ))
        })
    }
}

/// A bound QUIC endpoint that accepts and initiates connections.
///
/// Analogous to [`Server`](crate::Server) for TCP. QUIC library adapters implement this to provide
/// the connection accept loop (server) and outbound connections (client).
///
/// The `()` implementation is a no-op (HTTP/3 disabled). Server-only implementations may return
/// an error from [`connect`](QuicEndpoint::connect); client-only implementations may return
/// `None` from [`accept`](QuicEndpoint::accept).
pub trait QuicEndpoint: Send + Sync + 'static {
    /// The connection type yielded by this endpoint.
    type Connection: QuicConnectionTrait;

    /// Accept the next inbound QUIC connection, or return `None` if the endpoint is done.
    fn accept(&self) -> impl Future<Output = Option<Self::Connection>> + Send;

    /// Initiate a QUIC connection to the given address.
    ///
    /// `server_name` is the SNI hostname used for TLS verification.
    fn connect(
        &self,
        addr: SocketAddr,
        server_name: &str,
    ) -> impl Future<Output = io::Result<Self::Connection>> + Send;

    /// Initiate a QUIC connection advertising `alpn` for this connection only, overriding the
    /// endpoint's configured default ALPN. An empty list uses the default.
    ///
    /// Lets one bound endpoint negotiate different application protocols per connection (e.g. `h3`
    /// for HTTP/3 origins and `doq` for a DNS-over-QUIC resolver) over the same UDP socket. The
    /// default implementation ignores `alpn` and calls [`connect`](QuicEndpoint::connect); adapters
    /// that can vary ALPN per connection override it.
    fn connect_with_alpn(
        &self,
        addr: SocketAddr,
        server_name: &str,
        alpn: &[Cow<'static, [u8]>],
    ) -> impl Future<Output = io::Result<Self::Connection>> + Send {
        let _ = alpn;
        self.connect(addr, server_name)
    }

    /// The local address this endpoint is bound to. The default impl returns
    /// `Unsupported`; adapters override when a bound UDP socket is available.
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "QuicEndpoint::local_addr not implemented for this adapter",
        ))
    }
}

type BoxedFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
