use super::shared::{H1_ONLY_HEADERS, ValidatedRequest, initial_response_headers};
use crate::{
    BufWriter, Buffer, Conn, KnownHeaderName, Method, PeerGone, ProtocolSession, Status, TypeSet,
    Version,
    after_send::AfterSend,
    body::BodyFraming,
    conn::ConnInner,
    h3::{Frame, FrameStream, H3Connection, H3Error, H3ErrorCode},
    headers::{
        date::current_date_header,
        qpack::{FieldSection, PseudoHeaders},
    },
    received_body::ReceivedBodyState,
};
use futures_lite::{AsyncRead, AsyncWrite, AsyncWriteExt};
use std::{io, sync::Arc, time::Instant};

/// Resolution of an H3 bidi stream's first frame. Returned before `Conn`
/// construction so the caller can issue a stream RST on the error path.
pub(crate) enum H3FirstFrame {
    /// First frame was HEADERS, decoded and validated.
    Request {
        validated: ValidatedRequest,
        start_time: Instant,
    },
    /// First "frame" was the WebTransport 0x41 bidi-stream signal.
    WebTransport { session_id: u64 },
}

impl<Transport> Conn<Transport>
where
    Transport: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
{
    /// Read and classify the first frame on an H3 bidi stream.
    ///
    /// Any first frame other than HEADERS or the WebTransport signal — including a
    /// HEADERS frame that fails to decode — is `H3_FRAME_UNEXPECTED`. I/O errors pass
    /// through.
    pub(crate) async fn process_first_frame_h3(
        h3_connection: &H3Connection,
        transport: &mut Transport,
        buffer: &mut Buffer,
        stream_id: u64,
    ) -> Result<H3FirstFrame, H3Error> {
        log::trace!("H3 bidi stream {stream_id}: started");
        let start_time = Instant::now();
        log::trace!("H3 bidi stream {stream_id}: waiting for first frame");

        let field_section = {
            let mut frame_stream = FrameStream::new(transport, buffer);
            let mut frame = frame_stream
                .next()
                .await
                .map_err(|e| match e {
                    H3Error::Protocol(_) => H3ErrorCode::FrameUnexpected.into(),
                    io @ H3Error::Io(_) => io,
                })?
                .ok_or(H3ErrorCode::RequestIncomplete)?;

            match frame.frame() {
                Frame::Headers(_) => {
                    log::trace!("H3 bidi stream {stream_id}: decoding HEADERS frame");
                    let encoded = frame.buffer_payload().await?;
                    let result = h3_connection
                        .decode_field_section(encoded, stream_id)
                        .await
                        .inspect_err(|e| {
                            log::debug!("H3 bidi stream {stream_id}: HEADERS decode error: {e:?}");
                        })?;
                    log::trace!("H3 bidi stream {stream_id}: HEADERS decoded:\n{result}");
                    result
                }

                Frame::WebTransport(session_id) => {
                    let session_id = *session_id;
                    return Ok(H3FirstFrame::WebTransport { session_id });
                }

                other => {
                    log::trace!("H3 bidi stream {stream_id}: unexpected first frame {other:?}");
                    return Err(H3ErrorCode::FrameUnexpected.into());
                }
            }
        };

        log::trace!("received:\n{field_section}");
        let validated = ValidatedRequest::new(field_section).ok_or(H3ErrorCode::MessageError)?;
        Ok(H3FirstFrame::Request {
            validated,
            start_time,
        })
    }

    pub(crate) async fn send_h3(mut self) -> io::Result<Self> {
        self.finalize_response_headers_h3();
        let mut output_buffer = Vec::with_capacity(self.inner.context.config.response_buffer_len);

        self.encode_headers_h3(&mut output_buffer)?;

        // Read before the bufwriter borrows `self.transport`. On an upgrade the response
        // body is a prelude on the still-open stream, so its trailers belong at the eventual
        // close (carried via `Upgrade`), not inline.
        let upgrading = self.should_upgrade();

        let max_buf = self.inner.context.config.response_buffer_max_len;
        let mut bufwriter = BufWriter::new_with_buffer(output_buffer, &mut self.transport, max_buf);

        if self.inner.method != Method::Head
            && !matches!(
                self.inner.status,
                Some(Status::NotModified | Status::NoContent)
            )
            && let Some(body) = self.inner.response_body.take()
        {
            let trailers = body
                .write_into(
                    &mut bufwriter,
                    BodyFraming::H3Data,
                    &self.inner.context.config,
                )
                .await?;

            if !upgrading && let Some(trailers) = trailers {
                let Some((h3, stream_id)) = self.inner.protocol_session.as_h3() else {
                    return Err(io::ErrorKind::NotConnected.into());
                };

                log::trace!("sending trailers: {trailers}");
                h3.encode_field_section_framed(
                    &FieldSection::new(PseudoHeaders::default(), &trailers),
                    bufwriter.buffer_mut(),
                    stream_id,
                )?;
            }
        }

        // Closing finishes the stream: the transport's signal that the response is complete, as
        // opposed to abandoned. An upgrade keeps the stream open for its handler.
        if upgrading {
            bufwriter.flush().await?;
        } else {
            bufwriter.close().await?;
        }
        self.inner.after_send.call(true.into());
        Ok(self)
    }

    fn encode_headers_h3(&mut self, buffer: &mut Vec<u8>) -> io::Result<()> {
        let pseudo_headers = PseudoHeaders::default().with_status(self.response_status());

        let field_section = FieldSection::new(pseudo_headers, &self.inner.response_headers);
        log::trace!("sending:\n{field_section}");
        let Some((h3, stream_id)) = self.inner.protocol_session.as_h3() else {
            return Err(io::ErrorKind::NotConnected.into());
        };

        h3.encode_field_section_framed(&field_section, buffer, stream_id)
    }

    pub(crate) fn build_h3(
        h3_connection: Arc<H3Connection>,
        transport: Transport,
        buffer: Buffer,
        validated: ValidatedRequest,
        start_time: Instant,
        stream_id: u64,
        peer_gone: Option<PeerGone>,
    ) -> Self {
        let ValidatedRequest {
            method,
            path,
            authority,
            scheme,
            protocol,
            request_headers,
        } = validated;

        let context = h3_connection.connection_context();
        let response_headers = initial_response_headers(&context);

        let request_body_state = ReceivedBodyState::new_h3();

        Conn {
            inner: Box::new(ConnInner {
                peer_gone,
                spare_request_headers: None,
                context,
                request_headers,
                method,
                version: Version::Http3,
                path,
                buffer,
                response_buffer: Vec::new(),
                response_headers,
                status: None,
                state: TypeSet::new(),
                response_body: None,
                request_body_state,
                secure: true,
                after_send: AfterSend::default(),
                start_time,
                peer_ip: None,
                authority,
                scheme,
                protocol,
                protocol_session: ProtocolSession::Http3 {
                    connection: h3_connection,
                    stream_id,
                },
                h2_stream: None,
                request_trailers: None,
                upgrade: false,
            }),
            transport,
        }
    }

    /// Apply h3-flavored finalizations to the response headers: insert a Date header if absent,
    /// surface content-length if known, strip h1-only connection-management headers (forbidden
    /// in h3 per RFC 9114).
    ///
    /// Skips Content-Length insertion on the extended-CONNECT upgrade path: the response is
    /// HEADERS-only with the QUIC stream staying open as a bidi byte channel.
    ///
    /// Parallel to `finalize_response_headers_1x` (h1) and `finalize_response_headers_h2`
    /// (h2); keep the three in sync when changing universal policy.
    pub(super) fn finalize_response_headers_h3(&mut self) {
        self.inner
            .response_headers
            .try_insert_with(KnownHeaderName::Date, current_date_header);

        if !self.should_upgrade()
            && !matches!(
                self.inner.status,
                Some(Status::NotModified | Status::NoContent)
            )
            && let Some(len) = self.body_len()
        {
            self.inner
                .response_headers
                .try_insert(KnownHeaderName::ContentLength, len);
        }

        self.inner.response_headers.remove_all(H1_ONLY_HEADERS);
    }
}
