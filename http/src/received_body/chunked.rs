use super::{
    AsyncRead, AsyncWrite, Buffer, Chunked, Context, End, ErrorKind, Headers, PartialChunkSize,
    Pin, Ready, ReceivedBody, ReceivedBodyState, StateOutput, io, ready, slice_from,
};
use crate::util::{CRLF, CRLF_CRLF, is_tchar};
use std::io::{ErrorKind::InvalidData, Write};

/// Append `payload` to `out` framed as a single chunk (`{len:X}\r\n<payload>\r\n`). No
/// last-chunk marker — callers handle stream termination separately.
pub(crate) fn write_chunk(out: &mut Vec<u8>, payload: &[u8]) {
    let _ = write!(out, "{:X}\r\n", payload.len());
    out.extend_from_slice(payload);
    out.extend_from_slice(b"\r\n");
}

fn parse_chunk_size(buf: &[u8]) -> Result<Option<(usize, u64)>, ()> {
    use std::str;

    // A u64 chunk-size is at most 16 hex digits, so the size token + its `;`/CR
    // delimiter must appear within 17 bytes; anything longer is a bad size token.
    let Some(index) = memchr::memchr2(b';', b'\r', &buf[..buf.len().min(17)]) else {
        return if buf.len() < 17 { Ok(None) } else { Err(()) };
    };

    let size_token = &buf[..index];
    if size_token.is_empty() || !size_token.iter().all(u8::is_ascii_hexdigit) {
        return Err(());
    }
    // hex digits are ASCII, so the utf8 step cannot fail and the value cannot overflow u64
    let chunk_size =
        u64::from_str_radix(str::from_utf8(size_token).map_err(|_| ())?, 16).map_err(|_| ())?;

    // The size token plus its framing allowance must not wrap: a `remaining` that
    // wrapped into a small number would silently truncate this chunk and reframe
    // attacker-chosen bytes as the next chunk-size line.
    let remaining = chunk_size.checked_add(2).ok_or(())?;

    let Some(end) = CRLF.find(&buf[index..]) else {
        return Ok(None);
    };

    let ext = &buf[index..index + end];
    // The chunk-ext region (size token's delimiter through the terminating CRLF) must not carry a
    // bare CR/LF or NUL — those are framing-desync vectors...
    if memchr::memchr3(b'\r', b'\n', 0, ext).is_some() {
        return Err(());
    }
    // ...and each `;`-delimited extension must be well-formed.
    if !valid_chunk_ext(ext) {
        return Err(());
    }

    Ok(Some((index + end + 2, remaining)))
}

/// `ext` is the chunk-ext region from the size token's `;` delimiter to the terminating CRLF, or
/// empty when there's no extension. Each `;`-delimited segment must carry a non-empty token
/// ext-name; ext-values are accepted permissively, since a quoted-string value may legitimately
/// hold non-token bytes.
fn valid_chunk_ext(ext: &[u8]) -> bool {
    ext.split(|&b| b == b';').skip(1).all(|segment| {
        // Whitespace is allowed around the `;` and `=` delimiters, so trim before checking the
        // name.
        let segment = segment.trim_ascii();
        let name = segment
            .split(|&b| b == b'=')
            .next()
            .unwrap_or(segment)
            .trim_ascii();
        !name.is_empty() && name.iter().all(|&b| is_tchar(b))
    })
}

impl<Transport> ReceivedBody<'_, Transport>
where
    Transport: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
{
    #[inline]
    pub(super) fn handle_chunked(
        &mut self,
        cx: &mut Context<'_>,
        buf: &mut [u8],
        remaining: u64,
        total: u64,
    ) -> StateOutput {
        let bytes = ready!(self.read_raw(cx, buf)?);

        Ready(chunk_decode(
            &mut self.buffer,
            remaining,
            total,
            &mut buf[..bytes],
            self.max_len,
            &mut self.trailers,
            self.max_header_list_size,
        ))
    }

    #[inline]
    pub(super) fn handle_partial(
        &mut self,
        cx: &mut Context<'_>,
        buf: &mut [u8],
        total: u64,
    ) -> StateOutput {
        // Try the buffer first: if the transport is already exhausted but the buffer
        // has enough bytes to complete the header, polling would incorrectly surface
        // `ConnectionAborted`.
        let parse_result = parse_chunk_size(&self.buffer);
        if !matches!(parse_result, Ok(None)) {
            return Ready(interpret_parse_result(
                &mut self.buffer,
                &mut self.trailers,
                parse_result,
                total,
                self.max_header_list_size,
            ));
        }

        let transport = self
            .transport
            .as_deref_mut()
            .ok_or_else(|| io::Error::from(ErrorKind::NotConnected))?;
        let bytes = ready!(Pin::new(transport).poll_read(cx, buf))?;

        if bytes == 0 {
            return Ready(Err(io::Error::from(ErrorKind::ConnectionAborted)));
        }

        self.buffer.extend_live(&buf[..bytes]);

        // The 256-byte cap bounds the chunk-size header line; once parsing succeeds,
        // bytes past the header are legitimate post-header data drained on the next
        // `handle_chunked` pass.
        let parse_result = parse_chunk_size(&self.buffer);
        if matches!(parse_result, Ok(None)) && self.buffer.len() > 256 {
            return Ready(Err(io::Error::new(InvalidData, "chunk header too long")));
        }

        Ready(interpret_parse_result(
            &mut self.buffer,
            &mut self.trailers,
            parse_result,
            total,
            self.max_header_list_size,
        ))
    }
}

/// Translate a `parse_chunk_size` result into the next [`ReceivedBodyState`],
/// advancing `buffer` past the chunk-size header bytes.
fn interpret_parse_result(
    buffer: &mut Buffer,
    trailers: &mut Option<Headers>,
    parse_result: Result<Option<(usize, u64)>, ()>,
    total: u64,
    max_trailer_len: u64,
) -> io::Result<(ReceivedBodyState, usize)> {
    match parse_result {
        Ok(Some((used, remaining))) => {
            buffer.ignore_front(used);
            if remaining == 2 {
                // terminal chunk — trailer section begins here (in `buffer`)
                finish_terminal_chunk(buffer, &[], total, trailers, max_trailer_len)
            } else {
                Ok((Chunked { remaining, total }, 0))
            }
        }
        Ok(None) => Ok((PartialChunkSize { total }, 0)),
        Err(()) => Err(io::Error::new(InvalidData, "invalid chunk size")),
    }
}

impl<Transport> ReceivedBody<'_, Transport>
where
    Transport: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
{
    /// Handler for [`ReceivedBodyState::ReadingH1Trailers`].
    ///
    /// We're past the terminal `0\r\n` and need to collect the trailer-section + final CRLF.
    /// Partial bytes accumulate in `self.buffer`; once a complete trailer terminator is found the
    /// trailers are decoded and we transition to `End`.
    #[inline]
    pub(super) fn handle_reading_h1_trailers(
        &mut self,
        cx: &mut Context<'_>,
        buf: &mut [u8],
        total: u64,
    ) -> StateOutput {
        let transport = self
            .transport
            .as_deref_mut()
            .ok_or_else(|| io::Error::from(ErrorKind::NotConnected))?;
        let bytes = ready!(Pin::new(transport).poll_read(cx, buf))?;

        if bytes == 0 {
            return Ready(Err(io::Error::from(ErrorKind::UnexpectedEof)));
        }

        Ready(finish_terminal_chunk(
            &mut self.buffer,
            &buf[..bytes],
            total,
            &mut self.trailers,
            self.max_header_list_size,
        ))
    }
}

pub(super) fn chunk_decode(
    self_buffer: &mut Buffer,
    remaining: u64,
    mut total: u64,
    buf: &mut [u8],
    max_len: u64,
    trailers: &mut Option<Headers>,
    max_trailer_len: u64,
) -> io::Result<(ReceivedBodyState, usize)> {
    if buf.is_empty() {
        return Err(io::Error::from(ErrorKind::ConnectionAborted));
    }
    let mut bytes = 0;
    let mut chunk_start = 0u64;
    let mut chunk_end = remaining;
    let request_body_state = loop {
        if chunk_end > 2 {
            let keep_start = usize::try_from(chunk_start).unwrap_or(usize::MAX);
            let keep_end = buf
                .len()
                .min(usize::try_from(chunk_end - 2).unwrap_or(usize::MAX));
            total += (keep_end - keep_start) as u64;
            if total > max_len {
                return Err(io::Error::new(ErrorKind::Unsupported, "content too long"));
            }
            // Compact in place as each payload range completes: the write cursor
            // (`bytes`) can't exceed `keep_start` because kept bytes are a subset of
            // already-parsed bytes, and everything not yet parsed lies at or beyond
            // `chunk_end` — so this slide never clobbers unparsed input.
            if keep_start != bytes {
                buf.copy_within(keep_start..keep_end, bytes);
            }
            bytes += keep_end - keep_start;
        }
        chunk_start = chunk_end;

        let Some(buf_to_read) = slice_from(chunk_start, buf) else {
            break Chunked {
                remaining: (chunk_start - buf.len() as u64),
                total,
            };
        };

        if buf_to_read.is_empty() {
            break Chunked {
                remaining: (chunk_start - buf.len() as u64),
                total,
            };
        }

        match parse_chunk_size(buf_to_read) {
            Ok(Some((framing_bytes, chunk_size))) => {
                chunk_start += framing_bytes as u64;
                chunk_end = chunk_start
                    .checked_add(chunk_size)
                    .ok_or_else(|| io::Error::new(InvalidData, "chunk size too long"))?;

                if chunk_size == 2 {
                    // Terminal chunk — the 2 "consumed" bytes may be real trailer data,
                    // so scan from chunk_start. The remaining buf bytes are earlier in
                    // stream than any residual self_buffer (read_buffered drained
                    // self_buffer's head into buf), so prepend rather than extend.
                    let trailer_start = usize::try_from(chunk_start)
                        .unwrap_or(buf.len())
                        .min(buf.len());
                    self_buffer.prepend(&buf[trailer_start..]);
                    let (state, _) =
                        finish_terminal_chunk(self_buffer, &[], total, trailers, max_trailer_len)?;
                    break state;
                }
            }

            Ok(None) => {
                // Partial bytes here are earlier in stream than any residual self_buffer
                // (read_buffered drained the head into buf). Prepend, not extend.
                self_buffer.prepend(buf_to_read);
                break PartialChunkSize { total };
            }

            Err(()) => {
                return Err(io::Error::new(InvalidData, "invalid chunk size"));
            }
        }
    };

    Ok((request_body_state, bytes))
}

/// Called when we've just read the terminal last-chunk (`0\r\n`). `trailer_bytes` contains
/// whatever bytes from the current read buffer follow the `0\r\n`.
///
/// Looks for the end of the trailer-section (a bare `\r\n` for no trailers, or `\r\n\r\n`
/// after one or more header fields). Returns `(End, 0)` when complete, or
/// `(ReadingH1Trailers { total }, 0)` when we need more bytes.
///
/// Bytes that belong to the next request (after the trailer terminator) are placed in
/// `self_buffer`.
fn finish_terminal_chunk(
    self_buffer: &mut Buffer,
    trailer_bytes: &[u8],
    total: u64,
    trailers: &mut Option<Headers>,
    max_trailer_len: u64,
) -> io::Result<(ReceivedBodyState, usize)> {
    let combined: Vec<u8> = if self_buffer.is_empty() {
        trailer_bytes.to_vec()
    } else {
        let mut v = self_buffer.to_vec();
        v.extend_from_slice(trailer_bytes);
        self_buffer.clear();
        v
    };

    if let Some((trailer_header_end, consumed)) = find_trailer_end(&combined) {
        if trailer_header_end as u64 > max_trailer_len {
            return Err(io::Error::new(InvalidData, "trailer section too long"));
        }
        if trailer_header_end > 0 {
            *trailers = Some(parse_h1_trailers(&combined[..trailer_header_end])?);
        }
        // anything after the trailer terminator is the start of the next request
        let leftover = &combined[consumed..];
        if !leftover.is_empty() {
            self_buffer.extend_live(leftover);
        }
        Ok((End, 0))
    } else {
        // The trailer-section is bounded like every other header surface (h2/h3
        // field-sections are capped at the same setting): without a cap, a peer
        // that streams trailer bytes without ever sending the terminator grows
        // `self_buffer` without bound on an otherwise valid connection.
        if combined.len() as u64 > max_trailer_len {
            return Err(io::Error::new(InvalidData, "trailer section too long"));
        }
        self_buffer.extend_live(&combined);
        Ok((ReceivedBodyState::ReadingH1Trailers { total }, 0))
    }
}

/// Returns `Some((trailer_header_end, consumed))` when the end of the trailer-section is found
/// in `bytes` (bytes starting right after the terminal `0\r\n`):
///
/// - `trailer_header_end`: how many bytes of actual trailer headers are present (0 = no trailers)
/// - `consumed`: how many total bytes to consume (includes the terminating CRLF)
///
/// Returns `None` if more bytes are needed.
fn find_trailer_end(bytes: &[u8]) -> Option<(usize, usize)> {
    if bytes.starts_with(b"\r\n") {
        // No trailers — just the empty-line terminator
        Some((0, 2))
    } else if bytes.starts_with(b"\n") {
        // No trailers, terminated by a bare LF. Accepted leniently (as trillium does for bare LF in
        // the request line and chunk-size lines) rather than blocking forever waiting for a CRLF.
        Some((0, 1))
    } else {
        // Trailers present — look for \r\n\r\n (last header's CRLF + empty line)
        CRLF_CRLF.find(bytes).map(|pos| (pos + 2, pos + 4))
    }
}

/// Parse HTTP/1.1 trailer header bytes into a [`Headers`] value.
///
/// `bytes` must contain only the header fields, each terminated with `\r\n`, with no leading
/// or trailing empty line (e.g. `"Name: Value\r\nOther: X\r\n"`).
fn parse_h1_trailers(bytes: &[u8]) -> io::Result<Headers> {
    // `Headers::parse` validates each field line as it parses, so a malformed trailer is
    // rejected here.
    Headers::parse(bytes).map_err(|_| io::Error::new(InvalidData, "invalid trailer headers"))
}

#[cfg(test)]
mod tests;
