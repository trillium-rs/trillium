use super::transport::StreamState;
use crate::Headers;
use std::sync::Arc;

/// One HTTP/2 stream's shared state, as held by whatever reads the stream's body.
///
/// The driver forgets a stream once it is closed or reset, which can be before the application
/// has read everything the peer sent. A lookup by stream id finds nothing from then on; this
/// handle still reaches what was received.
#[derive(Debug, Clone)]
pub(crate) struct H2Stream(Arc<StreamState>);

impl H2Stream {
    pub(super) fn new(state: Arc<StreamState>) -> Self {
        Self(state)
    }

    /// Remove and return the trailers the peer sent. They are in place by the time a read of the
    /// stream reports end-of-stream.
    pub(crate) fn take_trailers(&self) -> Option<Headers> {
        self.0
            .recv
            .trailers
            .lock()
            .expect("recv trailers mutex poisoned")
            .take()
            .map(|trailers| *trailers)
    }
}
