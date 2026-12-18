use super::{
    Upgrade, UpgradeInner,
    write::{H1ChunkedState, H3FramedState, WriteState},
};
use crate::{
    Buffer, Conn, Headers, KnownHeaderName, Method, ProtocolSession, TypeSet, Version,
    conn::ConnInner, received_body::ReceivedBodyState, util::encoding,
};
#[cfg(feature = "unstable")]
use crate::{HttpContext, Status};
#[cfg(feature = "unstable")]
use std::net::IpAddr;
use std::{borrow::Cow, sync::Arc, time::Instant};

/// Pick outbound framing from http version and the outbound headers' `Transfer-Encoding`.
/// h3 is always DATA-framed; h1 chunks only when the headers request it; h2 is framed by
/// the connection driver, so the `AsyncWrite` path stays raw.
fn compute_write_state(version: Version, outbound_headers: &Headers) -> WriteState {
    match version {
        Version::Http1_0 | Version::Http1_1 if has_chunked_encoding(outbound_headers) => {
            WriteState::H1Chunked(H1ChunkedState::default())
        }
        Version::Http3 => WriteState::H3Framed(H3FramedState::default()),
        _ => WriteState::Raw,
    }
}

/// True if `Transfer-Encoding` includes `chunked`. Tolerant of multi-codings like
/// `gzip, chunked`; no ordering enforcement.
fn has_chunked_encoding(headers: &Headers) -> bool {
    headers
        .token_iter(KnownHeaderName::TransferEncoding)
        .any(|coding| coding.eq_ignore_ascii_case("chunked"))
}

/// Parse the inbound `Content-Length`. `None` for chunked, missing, or malformed.
fn parse_content_length(inbound_headers: &Headers) -> Option<u64> {
    if inbound_headers.has_header(KnownHeaderName::TransferEncoding) {
        return None;
    }
    inbound_headers.content_length()
}

impl<Transport> Upgrade<Transport> {
    #[doc(hidden)]
    pub fn new(
        received_headers: Headers,
        path: impl Into<Cow<'static, str>>,
        method: Method,
        transport: Transport,
        buffer: Buffer,
        version: Version,
    ) -> Self {
        Self {
            inner: Box::new(UpgradeInner {
                received_headers,
                sent_headers: Headers::new(),
                path: path.into(),
                method,
                buffer,
                state: TypeSet::new(),
                context: Arc::default(),
                peer_ip: None,
                start_time: Instant::now(),
                authority: None,
                scheme: None,
                protocol_session: ProtocolSession::Http1,
                h2_stream: None,
                protocol: None,
                secure: false,
                version,
                status: None,
                received_body_state: ReceivedBodyState::Raw { total: 0 },
                received_trailers: None,
                content_length_in: None,
                write_state: WriteState::Raw,
                inbound_encoding: encoding_rs::UTF_8,
                h3_trailer_decode_in: None,
                h3_trailer_payload_in: Vec::new(),
                peer_gone: None,
            }),
            transport,
        }
    }

    #[cfg(feature = "unstable")]
    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        received_headers: Headers,
        sent_headers: Headers,
        path: Cow<'static, str>,
        method: Method,
        transport: Transport,
        buffer: Buffer,
        state: TypeSet,
        context: Arc<HttpContext>,
        peer_ip: Option<IpAddr>,
        authority: Option<Cow<'static, str>>,
        scheme: Option<Cow<'static, str>>,
        protocol_session: ProtocolSession,
        protocol: Option<Cow<'static, str>>,
        version: Version,
        status: Option<Status>,
        secure: bool,
        received_body_state: ReceivedBodyState,
        received_trailers: Option<Headers>,
    ) -> Self {
        let write_state = compute_write_state(version, &sent_headers);
        let content_length_in = parse_content_length(&received_headers);
        let inbound_encoding = encoding(&received_headers);

        Self {
            inner: Box::new(UpgradeInner {
                // Client-side upgrades have no peer-departure hook; on h3 that leaves
                // `poll_closed` permanently pending. Client h3 resets surface as read errors.
                peer_gone: None,
                received_headers,
                sent_headers,
                path,
                method,
                state,
                buffer,
                context,
                peer_ip,
                start_time: Instant::now(),
                authority,
                scheme,
                protocol_session,
                h2_stream: None,
                protocol,
                version,
                status,
                secure,
                received_body_state,
                received_trailers,
                content_length_in,
                write_state,
                inbound_encoding,
                h3_trailer_decode_in: None,
                h3_trailer_payload_in: Vec::new(),
            }),
            transport,
        }
    }
}

impl<Transport> From<Conn<Transport>> for Upgrade<Transport> {
    fn from(conn: Conn<Transport>) -> Self {
        let Conn { inner, transport } = conn;
        // Exhaustive destructure so new fields on `ConnInner` force a deliberate carry-vs-drop
        // decision.
        let ConnInner {
            request_headers,
            response_headers,
            path,
            method,
            state,
            buffer,
            context,
            peer_ip,
            start_time,
            authority,
            scheme,
            protocol_session,
            h2_stream,
            protocol,
            version,
            status,
            secure,
            request_body_state,
            request_trailers,
            response_body,
            // post-send hooks no longer apply; `upgrade` is the marker that brought us here
            after_send: _,
            upgrade: _,
            // only meaningful to the h1 keepalive loop, which an upgrade leaves for good
            spare_request_headers: _,
            response_buffer: _,
            peer_gone,
        } = *inner;

        if let Some(body) = &response_body
            && !body.is_empty()
        {
            log::warn!(
                "Conn::upgrade() and a non-empty response body are both set; body is being \
                 discarded. The upgrade path is mutually exclusive with serving a response body."
            );
        }

        // Server-side roles: outbound = response_headers, inbound = request_headers.
        let write_state = compute_write_state(version, &response_headers);
        let content_length_in = parse_content_length(&request_headers);
        let inbound_encoding = encoding(&request_headers);
        // An h1 request with no framing headers parses to `End` — correct for the request
        // body, but inherited across the upgrade it would EOF the first read of a live raw
        // stream (a browser websocket handshake is exactly this shape). Declared framing
        // does carry over: a chunked request keeps chunked inbound framing.
        let received_body_state = if matches!(version, Version::Http1_0 | Version::Http1_1)
            && !request_headers.has_header(KnownHeaderName::TransferEncoding)
            && !request_headers.has_header(KnownHeaderName::ContentLength)
        {
            ReceivedBodyState::Raw { total: 0 }
        } else {
            request_body_state
        };
        let received_trailers = request_trailers.filter(|t| !t.is_empty());

        Self {
            inner: Box::new(UpgradeInner {
                received_headers: request_headers,
                sent_headers: response_headers,
                path,
                method,
                state,
                buffer,
                context: Arc::unwrap_or_clone(context),
                peer_ip,
                start_time,
                authority,
                scheme,
                protocol_session,
                h2_stream,
                protocol,
                version,
                status,
                secure,
                received_body_state,
                received_trailers,
                content_length_in,
                write_state,
                inbound_encoding,
                h3_trailer_decode_in: None,
                h3_trailer_payload_in: Vec::new(),
                peer_gone,
            }),
            transport,
        }
    }
}
