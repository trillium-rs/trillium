//! HTTP/3 specific exports

mod priority;
mod request_stream;
#[cfg(test)]
mod tests;
mod uni_streams;
pub mod web_transport;
use crate::{
    ArcHandler, ArcedQuicEndpoint, BoxedBidiStream, QuicConnection, QuicTransportReceive,
    QuicTransportSend, RuntimeTrait, unmap_ipv4,
};
use priority::{PrioritizedStream, PriorityRegistry, transport_priority};
use request_stream::RequestStream;
use std::{any::Any, sync::Arc};
use trillium::{Handler, KnownHeaderName, Listener, PeerCertificates, Transport, Upgrade};
use trillium_http::{
    HttpContext,
    h3::{H3Connection, H3Error, H3ErrorCode, H3StreamResult},
};
use uni_streams::{
    spawn_inbound_uni_streams, spawn_outbound_control_stream, spawn_qpack_decoder_stream,
    spawn_qpack_encoder_stream,
};
use web_transport::{WebTransportDispatcher, WebTransportStream};

/// A QUIC stream identifier
#[derive(Clone, Copy, Debug)]
pub struct StreamId(u64);
impl From<StreamId> for u64 {
    fn from(val: StreamId) -> Self {
        val.0
    }
}

impl From<u64> for StreamId {
    fn from(value: u64) -> Self {
        Self(value)
    }
}

pub(crate) async fn run_h3(
    quic_binding: ArcedQuicEndpoint,
    context: Arc<HttpContext>,
    handler: ArcHandler<impl Handler>,
    runtime: impl RuntimeTrait,
    listener: Option<Listener>,
    local_alt_svc: Option<&'static str>,
) {
    let swansong = context.swansong();
    while let Some(connection) = swansong.interrupt(quic_binding.accept()).await.flatten() {
        let h3 = H3Connection::new(context.clone());
        let handler = handler.clone();
        let runtime = runtime.clone();
        runtime.clone().spawn_detached(run_h3_connection(
            connection,
            h3,
            handler,
            runtime,
            listener.as_ref().map(Listener::unshared_clone),
            local_alt_svc,
        ));
    }
}

async fn run_h3_connection(
    connection: QuicConnection,
    h3: Arc<H3Connection>,
    handler: ArcHandler<impl Handler>,
    runtime: impl RuntimeTrait,
    listener: Option<Listener>,
    local_alt_svc: Option<&'static str>,
) {
    let wt_dispatcher = h3
        .context()
        .config()
        .webtransport_enabled()
        .then(WebTransportDispatcher::new);

    log::trace!("new quic connection from {}", connection.remote_address());
    let peer_certificates = connection.peer_certificates();

    let priorities = PriorityRegistry::default();
    h3.register_priority_callback({
        let priorities = priorities.clone();
        move |stream_id, priority, is_update| {
            priorities.apply(stream_id, transport_priority(priority), is_update)
        }
    });

    spawn_outbound_control_stream(&connection, &h3, &runtime);
    spawn_qpack_encoder_stream(&connection, &h3, &runtime);
    spawn_qpack_decoder_stream(&connection, &h3, &runtime);
    spawn_inbound_uni_streams(&connection, &h3, &runtime, &wt_dispatcher);

    InboundBidiStreams {
        connection,
        h3,
        // Each stream task holds the handler. Cloning a connection-local `Arc` for each keeps
        // that refcount traffic on this connection, rather than on the one count every core's
        // streams would otherwise share.
        handler: ArcHandler::new(handler),
        runtime,
        wt_dispatcher,
        listener,
        peer_certificates,
        local_alt_svc,
        priorities,
    }
    .run()
    .await;
}

/// Accepts the request streams of one QUIC connection and runs the handler for each on its own
/// task.
struct InboundBidiStreams<H, R> {
    connection: QuicConnection,
    h3: Arc<H3Connection>,
    handler: ArcHandler<H>,
    runtime: R,
    wt_dispatcher: Option<WebTransportDispatcher>,
    listener: Option<Listener>,
    peer_certificates: Option<PeerCertificates>,
    local_alt_svc: Option<&'static str>,
    priorities: PriorityRegistry,
}

impl<H: Handler, R: RuntimeTrait> InboundBidiStreams<H, R> {
    async fn run(self) {
        loop {
            match self
                .h3
                .swansong()
                .interrupt(self.connection.accept_bidi())
                .await
            {
                None => {
                    log::trace!("H3 bidi accept loop: interrupted by swansong shutdown");
                    break;
                }
                Some(Err(e)) => {
                    log::debug!("H3 bidi accept loop: accept_bidi error: {e}");
                    break;
                }
                Some(Ok((stream_id, transport))) => self.spawn_handler_task(stream_id, transport),
            }
        }

        self.h3.shut_down();
    }

    fn spawn_handler_task(&self, stream_id: u64, transport: BoxedBidiStream) {
        log::trace!("H3 bidi stream {stream_id}: spawning handler task");
        let (h3, handler, connection, wt_dispatcher, priorities) = (
            self.h3.clone(),
            self.handler.clone(),
            self.connection.clone(),
            self.wt_dispatcher.clone(),
            self.priorities.clone(),
        );
        let listener = self.listener.clone();
        let peer_certificates = self.peer_certificates.clone();
        let local_alt_svc = self.local_alt_svc;

        // Wrap the stream so RFC 9218 priority signals routed to its slot are applied to the QUIC
        // send stream as it writes. trillium-http emits the initial priority and any
        // PRIORITY_UPDATE to the connection callback, which stores into this slot.
        let slot = priorities.register(stream_id);

        // Taken before the stream is handed off, while the send half is still reachable: this is
        // the only channel through which the layers above can observe a QUIC peer's departure.
        let peer_gone = transport.stopped();

        // Erased once, as the `Box<dyn Transport>` that `trillium::Conn` holds, so the conn moves
        // into and out of trillium without being boxed again. The paths that need QUIC stream
        // operations downcast back to `RequestStream`.
        let transport: Box<dyn Transport> = Box::new(RequestStream::new(PrioritizedStream::new(
            transport, slot, stream_id,
        )));

        self.runtime.spawn_detached(async move {
            // Unmapped for the same reason the TCP accept loop unmaps: the QUIC listener is bound
            // dual-stack too, so an IPv4 client over HTTP/3 arrives as `::ffff:a.b.c.d`. Without
            // this the same client would key and log differently over h3 than over h1/h2.
            let peer_ip = unmap_ipv4(connection.remote_address().ip());
            let quic_connection = connection.clone();
            let wt_dispatcher = wt_dispatcher.clone();

            let handler_fn = {
                let handler = handler.clone();
                let wt_dispatcher = wt_dispatcher.clone();
                move |mut conn: trillium_http::Conn<_>| async move {
                    conn.set_peer_ip(Some(peer_ip));
                    conn.set_secure(true);

                    let state = conn.state_mut();
                    state.insert(quic_connection);
                    state.insert(StreamId(stream_id));
                    if let Some(listener) = listener {
                        if let Some(addr) = listener.socket_addr() {
                            state.insert(addr);
                        }
                        state.insert(listener);
                    }
                    if let Some(peer_certificates) = peer_certificates {
                        state.insert(peer_certificates);
                    }
                    if let Some(dispatcher) = wt_dispatcher {
                        state.insert(dispatcher);
                    }
                    if let Some(alt_svc) = local_alt_svc {
                        conn.response_headers_mut()
                            .try_insert(KnownHeaderName::AltSvc, alt_svc);
                    }

                    let conn = handler.run(conn.into()).await;
                    let conn = handler.before_send(conn).await;

                    conn.into_inner()
                }
            };

            let result = h3
                .clone()
                .process_inbound_bidi(transport, handler_fn, stream_id)
                .with_reset(|transport, code| {
                    // RFC 9114 §4.1.2: stream-level protocol errors (notably H3_MESSAGE_ERROR)
                    // MUST RST the stream. We stop the recv side and reset the send side with
                    // the same code so the peer sees the error on whichever direction it's
                    // listening on.
                    if let Some(stream) = request_stream(transport) {
                        let raw = u64::from(code);
                        stream.stop(raw);
                        stream.reset(raw);
                    }
                });

            let result = match peer_gone {
                Some(peer_gone) => result.with_peer_gone(peer_gone).await,
                None => result.await,
            };

            match result {
                Ok(H3StreamResult::Request(conn)) if conn.should_upgrade() => {
                    let mut upgrade = Upgrade::from(conn);
                    if handler.has_upgrade(&upgrade) {
                        log::debug!("upgrading h3 stream");
                        if let Some(stream) =
                            RequestStream::from_transport(upgrade.transport_mut().1)
                        {
                            stream.hand_off();
                        }
                        handler.upgrade(upgrade).await;
                    } else {
                        log::error!("h3 upgrade specified but no upgrade handler provided");
                    }
                }

                Ok(H3StreamResult::Request(_)) => {}

                Ok(H3StreamResult::WebTransport {
                    session_id,
                    transport,
                    buffer,
                }) => {
                    if let Some(mut stream) = into_request_stream(transport) {
                        if let Some(dispatcher) = &wt_dispatcher {
                            stream.hand_off();
                            dispatcher.dispatch(WebTransportStream::Bidi {
                                session_id,
                                stream,
                                buffer: buffer.into(),
                            });
                        } else {
                            stream.stop(H3ErrorCode::StreamCreationError.into());
                            stream.reset(H3ErrorCode::StreamCreationError.into());
                        }
                    }
                }

                Err(error) => {
                    log::debug!("H3 bidi stream {stream_id}: error: {error}");
                    handle_h3_error(error, &connection, &h3);
                }
            }

            priorities.deregister(stream_id);
        });
    }
}

fn request_stream(transport: &mut Box<dyn Transport>) -> Option<&mut RequestStream> {
    RequestStream::from_transport(&mut **transport)
}

fn into_request_stream(transport: Box<dyn Transport>) -> Option<Box<RequestStream>> {
    (transport as Box<dyn Any>).downcast().ok()
}

fn handle_h3_error(error: H3Error, connection: &QuicConnection, h3: &H3Connection) {
    log::debug!("H3 error: {error}");
    if let H3Error::Protocol(code) = error
        && code.is_connection_error()
    {
        connection.close(code.into(), code.reason().as_bytes());
        h3.shut_down();
    }
}
