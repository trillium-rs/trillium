use super::{
    RequestStream, into_request_stream,
    priority::{PrioritizedStream, PriorityRegistry},
    request_stream,
};
use crate::{BoxedBidiStream, QuicTransportBidi, QuicTransportReceive, QuicTransportSend};
use futures_lite::{AsyncRead, AsyncWrite};
use std::{
    io,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};
use trillium::Transport;

/// A bidi stream that records the stream-level signals sent through it.
struct RecordingBidi(Arc<Mutex<Vec<String>>>);

impl AsyncRead for RecordingBidi {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(Ok(0))
    }
}

impl AsyncWrite for RecordingBidi {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl QuicTransportReceive for RecordingBidi {
    fn stop(&mut self, code: u64) {
        self.0.lock().unwrap().push(format!("stop {code}"));
    }
}

impl QuicTransportSend for RecordingBidi {
    fn reset(&mut self, code: u64) {
        self.0.lock().unwrap().push(format!("reset {code}"));
    }
}

impl Transport for RecordingBidi {}
impl QuicTransportBidi for RecordingBidi {}

#[test]
fn a_request_stream_is_recoverable_from_its_erased_transport() {
    let signals = Arc::new(Mutex::new(Vec::new()));
    let registry = PriorityRegistry::default();
    let quic_stream: BoxedBidiStream = Box::new(RecordingBidi(Arc::clone(&signals)));
    let mut transport: Box<dyn Transport> = Box::new(RequestStream::new(PrioritizedStream::new(
        quic_stream,
        registry.register(0),
        0,
    )));

    let stream = request_stream(&mut transport).expect("erased as a RequestStream");
    stream.stop(1);
    stream.reset(2);
    assert_eq!(*signals.lock().unwrap(), ["stop 1", "reset 2"]);

    assert!(into_request_stream(transport).is_some());
}
