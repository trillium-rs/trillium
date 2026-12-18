use crate::{
    Buffer, Headers, HttpContext, Method, PeerGone, ProtocolSession, ReceivedBody, Status, TypeSet,
    Version,
    h2::{H2Connection, H2Stream},
    h3::H3Connection,
    received_body::{H3TrailerFuture, ReceivedBodyState},
};
use encoding_rs::Encoding;
use fieldwork::Fieldwork;
use futures_lite::io::{AsyncRead, AsyncWrite};
use std::{
    borrow::Cow,
    fmt::{self, Debug, Formatter},
    io,
    net::IpAddr,
    pin::Pin,
    str,
    sync::Arc,
    task::{Context, Poll},
    time::Instant,
};

mod construct;
#[cfg(test)]
mod tests;
mod write;

use write::WriteState;

/// An HTTP upgrade — owns the underlying transport along with all the data from the
/// originating [`Conn`][crate::Conn].
///
/// **Reading the transport directly**: drain `buffer` first if it has bytes in it. Reading
/// via the [`AsyncRead`] impl on `Upgrade` handles this automatically.
#[derive(Fieldwork)]
#[fieldwork(get, get_mut, set, with, take, into_field, rename_predicates)]
pub struct Upgrade<Transport> {
    /// Everything but the transport, boxed so that an `Upgrade`, and anything that might hold
    /// one, is cheap to move.
    #[field(delegate, skip)]
    pub(crate) inner: Box<UpgradeInner>,

    /// The underlying io (often a `TcpStream` or similar)
    pub(crate) transport: Transport,
}

/// Everything in an [`Upgrade`] but its transport.
#[derive(Fieldwork)]
#[fieldwork(
    get,
    get_mut,
    set,
    with,
    take,
    into_field,
    rename_predicates,
    delegatable
)]
pub(crate) struct UpgradeInner {
    /// The http headers the peer sent to us
    #[field(deprecate(was = "request_headers", since = "1.3.0"))]
    pub(crate) received_headers: Headers,

    /// The http headers as set before the upgrade was negotiated and sent
    /// to the peer.
    #[field(deprecate(was = "response_headers", since = "1.3.0"))]
    pub(crate) sent_headers: Headers,

    /// The request path
    #[field(get = false)]
    pub(crate) path: Cow<'static, str>,

    /// The http request method
    #[field(copy)]
    pub(crate) method: Method,

    /// Any state that has been accumulated on the Conn before negotiating the upgrade
    pub(crate) state: TypeSet,

    /// Any bytes that have been read from the underlying transport already.
    ///
    /// It is your responsibility to process these bytes before reading directly from the
    /// transport.
    #[field(
        deref = "[u8]",
        into_field = false,
        set = false,
        with = false,
        get_mut = false
    )]
    pub(crate) buffer: Buffer,

    /// The [`HttpContext`] shared for this server
    #[field(deref = false)]
    pub(crate) context: Arc<HttpContext>,

    /// the ip address of the connection, if available
    #[field(copy)]
    pub(crate) peer_ip: Option<IpAddr>,

    /// the wall-clock time at which the underlying [`Conn`][crate::Conn] was constructed
    #[field(copy)]
    pub(crate) start_time: Instant,

    /// the :authority http/3 pseudo-header
    pub(crate) authority: Option<Cow<'static, str>>,

    /// the :scheme http/3 pseudo-header
    pub(crate) scheme: Option<Cow<'static, str>>,

    /// the [`ProtocolSession`] for this upgrade — h2/h3 connection driver + stream id
    /// where applicable; `Http1` for upgrades from h1 or synthetic conns.
    #[field = false]
    pub(crate) protocol_session: ProtocolSession,

    /// The HTTP/2 stream this upgrade rides on. Reaches the peer's trailers even after the driver
    /// has forgotten the stream, which `protocol_session`'s stream id can't.
    #[field = false]
    pub(crate) h2_stream: Option<H2Stream>,

    /// the :protocol http/3 pseudo-header
    pub(crate) protocol: Option<Cow<'static, str>>,

    /// the http version
    #[field = "http_version"]
    pub(crate) version: Version,

    /// the http response status set on the underlying [`Conn`][crate::Conn] before the upgrade
    /// (typically `101 Switching Protocols`, or `200 OK` for CONNECT). `None` if unset.
    #[field(copy)]
    pub(crate) status: Option<Status>,

    /// whether this connection was deemed secure by the handler stack
    pub(crate) secure: bool,

    /// Inbound framing state carried across the upgrade so the inbound state machine
    /// resumes where the pre-upgrade handler left off. Request-body state on server
    /// upgrades; response-body state on client upgrades.
    #[field = false]
    pub(crate) received_body_state: ReceivedBodyState,

    /// Inbound trailers, populated either by a fully-consumed pre-upgrade body or by
    /// the post-upgrade inbound state machine. `Some` only when non-empty.
    #[field(get, get_mut, take, set = false, with = false, into_field = false)]
    pub(crate) received_trailers: Option<Headers>,

    /// Pre-parsed inbound `Content-Length`. `None` for chunked, missing, or malformed.
    #[field = false]
    pub(crate) content_length_in: Option<u64>,

    /// Per-protocol outbound framing state. Decided at the upgrade transition.
    #[field = false]
    pub(crate) write_state: WriteState,

    /// Charset of the inbound body, parsed from the inbound `Content-Type`'s `charset`
    /// parameter at the upgrade transition.
    #[field = false]
    pub(crate) inbound_encoding: &'static Encoding,

    /// In-flight QPACK trailer-decode future for inbound h3 trailing HEADERS. Held here
    /// so its registered waker survives across `poll_read` calls — dropping the future
    /// would drop the waker the QPACK decoder is parked on, hanging the reader.
    #[field = false]
    pub(crate) h3_trailer_decode_in: Option<H3TrailerFuture>,

    /// Accumulator for inbound h3 trailing-HEADERS payload bytes pre-QPACK-decode.
    /// Separate from [`Self::buffer`] so the inbound state machine doesn't recycle
    /// accumulated trailer bytes back through the frame decoder and double-count them.
    #[field = false]
    pub(crate) h3_trailer_payload_in: Vec<u8>,

    /// Resolves when the peer abandons this stream. HTTP/3 only; see [`PeerGone`].
    #[field = false]
    pub(crate) peer_gone: Option<PeerGone>,
}

impl<Transport> Upgrade<Transport> {
    /// the [`H2Connection`] driver for this upgrade, if it originated from an HTTP/2 stream
    pub fn h2_connection(&self) -> Option<&Arc<H2Connection>> {
        self.inner.protocol_session.h2_connection()
    }

    /// the h2 stream id for this upgrade, if it originated from an HTTP/2 stream
    pub fn h2_stream_id(&self) -> Option<u32> {
        self.inner.protocol_session.h2_stream_id()
    }

    /// the [`H3Connection`] driver for this upgrade, if it originated from an HTTP/3 stream
    pub fn h3_connection(&self) -> Option<&Arc<H3Connection>> {
        self.inner.protocol_session.h3_connection()
    }

    /// the h3 stream id for this upgrade, if it originated from an HTTP/3 stream
    pub fn h3_stream_id(&self) -> Option<u64> {
        self.inner.protocol_session.h3_stream_id()
    }

    /// Take any buffered bytes
    pub fn take_buffer(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.inner.buffer).into()
    }

    /// Mutably borrow any bytes that have already been read from the underlying transport.
    ///
    /// It is your responsibility to process these bytes before reading directly from the
    /// transport.
    pub fn buffer_mut(&mut self) -> &mut [u8] {
        self.inner.buffer.live_mut()
    }

    #[doc(hidden)]
    pub fn buffer_and_transport_mut(&mut self) -> (&mut Buffer, &mut Transport) {
        (&mut self.inner.buffer, &mut self.transport)
    }

    /// borrow the shared state [`TypeSet`] for this application
    pub fn shared_state(&self) -> &TypeSet {
        self.inner.context.shared_state()
    }

    /// the http request path up to but excluding any query component
    pub fn path(&self) -> &str {
        match self.inner.path.split_once('?') {
            Some((path, _)) => path,
            None => &self.inner.path,
        }
    }

    /// retrieves the query component of the path
    pub fn querystring(&self) -> &str {
        self.inner
            .path
            .split_once('?')
            .map_or_default(|(_, query)| query)
    }

    /// Modify the transport type of this upgrade.
    ///
    /// This is useful for boxing the transport in order to erase the type argument.
    pub fn map_transport<T: AsyncRead + AsyncWrite + Send + Sync + Unpin + 'static>(
        self,
        f: impl Fn(Transport) -> T,
    ) -> Upgrade<T> {
        Upgrade {
            inner: self.inner,
            transport: f(self.transport),
        }
    }
}

impl<Transport: AsyncRead + Unpin> Upgrade<Transport> {
    /// Resolves when the peer has abandoned this upgrade — connection closed, stream
    /// reset, or transport error.
    ///
    /// This is a liveness probe for upgrades the peer is not expected to speak into,
    /// such as a server-sent event stream. If the peer may legitimately send data, read
    /// it instead: on HTTP/1.x this probe detects closure *by reading*, treating inbound
    /// bytes as incidental. Probed bytes accumulate on the internal buffer — where the
    /// [`AsyncRead`] impl yields them before touching the transport — until the buffer
    /// holds `read_allowance` bytes, after which the probe goes dormant, returning
    /// `Poll::Pending` without scheduling a wake until reads drain the buffer.
    ///
    /// Per-protocol behavior:
    /// - HTTP/1.x: reads the transport; end-of-file or a transport error resolves. A half-closed
    ///   peer that shut down its write side but still reads is indistinguishable from a departed
    ///   one and counts as closed.
    /// - HTTP/2: resolves when the stream is reset or fully closed, or the connection is torn down.
    ///   Never reads the transport; `read_allowance` is unused.
    /// - HTTP/3: resolves on `STOP_SENDING`, stream reset, or connection loss. Never reads the
    ///   transport; `read_allowance` is unused. Requires the runtime adapter to have supplied
    ///   [`H3BidiRequest::with_peer_gone`][crate::h3::H3BidiRequest::with_peer_gone]; without it,
    ///   this never resolves.
    ///
    /// A client that vanishes without signalling — a killed process, a severed network — is
    /// only detected once the transport notices. On HTTP/3 that is QUIC's idle timeout, which
    /// is always negotiated and typically under a minute. On HTTP/1.x and HTTP/2 it depends on
    /// the TCP configuration and can be considerably longer.
    pub fn poll_closed(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        read_allowance: usize,
    ) -> Poll<()> {
        let Self { inner, transport } = self.get_mut();

        crate::liveness::poll_peer_gone(
            &inner.protocol_session,
            inner.version,
            &mut inner.buffer,
            transport,
            inner.peer_gone.as_mut(),
            read_allowance,
            cx,
        )
    }
}

impl<Transport> Debug for Upgrade<Transport> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct(&format!("Upgrade<{}>", std::any::type_name::<Transport>()))
            .field("received_headers", &self.inner.received_headers)
            .field("sent_headers", &self.inner.sent_headers)
            .field("path", &self.inner.path)
            .field("method", &self.inner.method)
            .field("buffer", &self.inner.buffer)
            .field("context", &self.inner.context)
            .field("state", &self.inner.state)
            .field("transport", &format_args!(".."))
            .field("peer_ip", &self.inner.peer_ip)
            .field("start_time", &self.inner.start_time)
            .field("authority", &self.inner.authority)
            .field("scheme", &self.inner.scheme)
            .field("protocol_session", &self.inner.protocol_session)
            .field("protocol", &self.inner.protocol)
            .field("version", &self.inner.version)
            .field("status", &self.inner.status)
            .field("secure", &self.inner.secure)
            .field("received_body_state", &self.inner.received_body_state)
            .field("received_trailers", &self.inner.received_trailers)
            .field("content_length_in", &self.inner.content_length_in)
            .field("write_state", &self.inner.write_state)
            .field("inbound_encoding", &self.inner.inbound_encoding.name())
            .field(
                "h3_trailer_decode_in",
                &self
                    .inner
                    .h3_trailer_decode_in
                    .as_ref()
                    .map(|_| format_args!("..")),
            )
            .field(
                "h3_trailer_payload_in_len",
                &self.inner.h3_trailer_payload_in.len(),
            )
            .field(
                "peer_gone",
                &self.inner.peer_gone.as_ref().map(|_| format_args!("..")),
            )
            .finish()
    }
}

impl<Transport> AsyncRead for Upgrade<Transport>
where
    Transport: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
{
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let Self { inner, transport } = &mut *self;
        let UpgradeInner {
            buffer,
            received_body_state,
            content_length_in,
            context,
            protocol_session,
            h2_stream,
            received_trailers,
            h3_trailer_decode_in,
            h3_trailer_payload_in,
            inbound_encoding,
            ..
        } = &mut **inner;

        let protocol_session = protocol_session.clone();
        let mut body: ReceivedBody<'_, Transport> = ReceivedBody::new_with_config(
            *content_length_in,
            buffer,
            transport,
            received_body_state,
            None,
            inbound_encoding,
            &context.config,
        )
        .with_trailers(received_trailers)
        .with_protocol_session(protocol_session)
        .with_h2_stream(h2_stream.clone())
        .with_h3_trailer_future(h3_trailer_decode_in)
        .with_h3_trailer_payload_buffer(h3_trailer_payload_in);

        Pin::new(&mut body).poll_read(cx, buf)
    }
}
