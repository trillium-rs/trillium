use super::{QuicTransportBidi, QuicTransportReceive, QuicTransportSend};
use crate::Transport;
use std::{borrow::Cow, io, net::SocketAddr};
use trillium_http::PeerGone;

/// A type-erased [`QuicTransportReceive`] stream — `Box<dyn QuicTransportReceive + Unpin + Send +
/// Sync>`.
pub type BoxedRecvStream = Box<dyn QuicTransportReceive + Unpin + Send + Sync>;

/// A type-erased [`QuicTransportSend`] stream — `Box<dyn QuicTransportSend + Unpin + Send + Sync>`.
pub type BoxedSendStream = Box<dyn QuicTransportSend + Unpin + Send + Sync>;

/// A type-erased [`QuicTransportBidi`] stream — `Box<dyn QuicTransportBidi + Unpin + Send + Sync>`.
pub type BoxedBidiStream = Box<dyn QuicTransportBidi + Unpin + Send + Sync>;

impl QuicTransportReceive for BoxedRecvStream {
    fn stop(&mut self, code: u64) {
        (**self).stop(code);
    }
}

impl QuicTransportSend for BoxedSendStream {
    fn reset(&mut self, code: u64) {
        (**self).reset(code);
    }

    fn stopped(&self) -> Option<PeerGone> {
        (**self).stopped()
    }

    fn set_priority(&mut self, priority: i32) {
        (**self).set_priority(priority);
    }
}

impl QuicTransportReceive for BoxedBidiStream {
    fn stop(&mut self, code: u64) {
        (**self).stop(code);
    }
}

impl QuicTransportSend for BoxedBidiStream {
    fn reset(&mut self, code: u64) {
        (**self).reset(code);
    }

    fn stopped(&self) -> Option<PeerGone> {
        (**self).stopped()
    }

    fn set_priority(&mut self, priority: i32) {
        (**self).set_priority(priority);
    }
}

impl QuicTransportBidi for BoxedBidiStream {}

impl Transport for BoxedBidiStream {
    fn set_linger(&mut self, linger: Option<std::time::Duration>) -> io::Result<()> {
        (**self).set_linger(linger)
    }

    fn set_nodelay(&mut self, nodelay: bool) -> io::Result<()> {
        (**self).set_nodelay(nodelay)
    }

    fn set_ip_ttl(&mut self, ttl: u32) -> io::Result<()> {
        (**self).set_ip_ttl(ttl)
    }

    fn peer_addr(&self) -> io::Result<Option<SocketAddr>> {
        (**self).peer_addr()
    }

    fn negotiated_alpn(&self) -> Option<Cow<'_, [u8]>> {
        (**self).negotiated_alpn()
    }
}
