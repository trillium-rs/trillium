/// The type of H3 frame currently being processed in [`ReceivedBodyState::H3Data`].
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default)]
#[allow(missing_docs)]
#[doc(hidden)]
pub enum H3BodyFrameType {
    /// Initial state — no frame decoded yet.
    #[default]
    Start,
    /// Inside a DATA frame — body bytes to keep.
    Data,
    /// Inside an unknown frame — payload bytes to discard.
    Unknown,
    /// Inside a trailing HEADERS frame — accumulate into buffer for parsing.
    Trailers,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Default)]
#[allow(missing_docs)]
#[doc(hidden)]
pub enum ReceivedBodyState {
    /// read state for a chunked-encoded body. the number of bytes that have been read from the
    /// current chunk is the difference between remaining and total.
    Chunked {
        /// remaining indicates the bytes left _in the current
        /// chunk_. initial state is zero.
        remaining: u64,

        /// total indicates the absolute number of bytes read from all chunks
        total: u64,
    },

    /// read state when we have buffered content between subsequent polls because chunk framing
    /// overlapped a buffer boundary
    PartialChunkSize { total: u64 },

    /// Plain payload bytes from the transport, with optional content-length bound. No
    /// framing happens here, just `max_len` / content-length enforcement against a
    /// running total. With a declared length, reads are clamped to the remaining
    /// declared bytes and the state ends at the boundary; without one, ends on EOF.
    ///
    /// Used for HTTP/1.x bodies declared via `Content-Length`, HTTP/2 bodies (the h2
    /// driver demuxes DATA frames into a per-stream receive ring upstream of this),
    /// HTTP/1.0 read-to-close response bodies, and raw upgrade transports (CONNECT,
    /// websockets-over-h1).
    Raw {
        /// total body bytes read.
        total: u64,
    },

    /// read state for an H3 body framed as DATA frames.
    H3Data {
        /// bytes remaining in the current frame (DATA, Unknown, or Trailers). zero means we need
        /// to read the next frame header.
        remaining_in_frame: u64,

        /// total body bytes read across all DATA frames.
        total: u64,

        /// what kind of frame we're currently inside.
        frame_type: H3BodyFrameType,

        /// when true, a partial frame header is sitting in `self.buffer` and needs more bytes
        /// before we can decode it.
        partial_frame_header: bool,
    },

    /// accumulating the HTTP/1.1 chunked trailer-section after the last-chunk (`0\r\n`).
    ///
    /// The trailer bytes (including any partially-received trailer headers) live in
    /// `ReceivedBody::buffer` until a final empty line (`\r\n\r\n` or bare `\r\n`) is found.
    /// Accumulation is capped at `HttpConfig::max_header_list_size` — the same bound the
    /// h2/h3 field-section decoders apply — and errors out past it.
    ReadingH1Trailers {
        /// total body bytes read across all chunks (for bounds-checking)
        total: u64,
    },

    /// the terminal read state
    #[default]
    End,
}

impl ReceivedBodyState {
    /// Initial state for an HTTP/1.x body framed via `Content-Length` and/or
    /// `Transfer-Encoding: chunked`. Chunked encoding produces [`Self::Chunked`];
    /// `Some(0)` collapses to [`Self::End`]; everything else — including `None` for
    /// HTTP/1.0 read-to-close — produces [`Self::Raw`], whose handler clamps reads to
    /// the declared length when one is present.
    pub fn new_h1(content_length: Option<u64>, transfer_encoding_chunked: bool) -> Self {
        if transfer_encoding_chunked {
            Self::Chunked {
                remaining: 0,
                total: 0,
            }
        } else if let Some(0) = content_length {
            Self::End
        } else {
            Self::Raw { total: 0 }
        }
    }

    /// Initial state for an HTTP/2 body — [`Self::Raw`] with a zero running total,
    /// since the h2 transport already yields plain payload bytes.
    pub fn new_h2() -> Self {
        Self::Raw { total: 0 }
    }

    /// Initial state for an HTTP/3 body framed as DATA frames.
    pub fn new_h3() -> Self {
        Self::H3Data {
            remaining_in_frame: 0,
            total: 0,
            frame_type: H3BodyFrameType::Start,
            partial_frame_header: false,
        }
    }

    /// Whether the body's read state is one whose first poll has not yet produced any
    /// bytes. False for [`Self::End`] (terminal) and for the intermediate states
    /// [`Self::PartialChunkSize`] / [`Self::ReadingH1Trailers`] that are only reached
    /// after some reading has occurred.
    pub fn is_unread(&self) -> bool {
        matches!(
            self,
            Self::Chunked {
                total: 0,
                remaining: 0
            } | Self::Raw { total: 0 }
                | Self::H3Data { total: 0, .. }
        )
    }
}
