//! What a stream gets when the application lets go of it, which must not depend on when the drop
//! lands relative to the driver's own progress.
//!
//! The case with the most ways to go wrong is a server that has finished its response while the
//! client is still sending. Nothing will read the rest of the request, so the client is asked to
//! stop with `RST_STREAM(NO_ERROR)`, which leaves the response it already has intact.

use super::{fixture::*, repeated_close::open_upgrade};
use crate::{
    Headers, Method, Status,
    h2::{H2ErrorCode, frame::Frame},
    headers::hpack::PseudoHeaders,
};
use futures_lite::AsyncWrite;
use std::{
    pin::Pin,
    task::{Context, Poll},
};

/// Tick until the driver settles, collecting what it emits.
fn drain(fx: &mut DriverFixture) -> Vec<Frame> {
    let mut frames = Vec::new();
    for _ in 0..4 {
        let _ = fx.tick();
        frames.extend(fx.next_outbound_frames());
    }
    frames
}

/// How stream `id` was ended and reset, in wire order, ignoring everything else.
#[derive(Debug, PartialEq, Eq)]
enum Ending {
    EndStream,
    Reset(H2ErrorCode),
}

fn endings(frames: &[Frame], id: u32) -> Vec<Ending> {
    frames
        .iter()
        .filter_map(|frame| match *frame {
            Frame::Data {
                stream_id,
                end_stream: true,
                ..
            }
            | Frame::Headers {
                stream_id,
                end_stream: true,
                ..
            } if stream_id == id => Some(Ending::EndStream),
            Frame::RstStream {
                stream_id,
                error_code,
            } if stream_id == id => Some(Ending::Reset(error_code)),
            _ => None,
        })
        .collect()
}

fn close(conn: &mut crate::Conn<crate::h2::H2Transport>) {
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    assert!(Pin::new(&mut conn.transport).poll_close(&mut cx).is_ready());
}

const STOPPED_WITHOUT_ERROR: [Ending; 2] = [Ending::EndStream, Ending::Reset(H2ErrorCode::NoError)];

#[test]
fn response_sent_before_the_request_ends_asks_the_client_to_stop() {
    let mut fx = DriverFixture::new_server();
    fx.complete_handshake();
    fx.peer_open_stream(1, Method::Post, "/", false);
    let conn = match fx.tick() {
        Poll::Ready(Some(Ok(conn))) => conn,
        other => panic!("expected Conn yielded for stream 1, got {other:?}"),
    };
    let pseudos = PseudoHeaders::default().with_status(Status::Ok);
    let _submit = fx.connection.submit_send(1, pseudos, Headers::new(), None);
    let mut frames = drain(&mut fx);

    drop(conn);
    frames.extend(drain(&mut fx));

    assert_eq!(endings(&frames, 1), STOPPED_WITHOUT_ERROR, "{frames:?}");
    assert!(!fx.connection.streams_lock().contains_key(&1));
}

#[test]
fn tunnel_closed_then_dropped_before_the_close_is_framed() {
    let (mut fx, mut conn) = open_upgrade();
    close(&mut conn);
    drop(conn);

    let frames = drain(&mut fx);

    assert_eq!(endings(&frames, 1), STOPPED_WITHOUT_ERROR, "{frames:?}");
    assert!(!fx.connection.streams_lock().contains_key(&1));
}

#[test]
fn tunnel_closed_then_dropped_after_the_close_is_framed() {
    let (mut fx, mut conn) = open_upgrade();
    close(&mut conn);
    let mut frames = drain(&mut fx);
    drop(conn);

    frames.extend(drain(&mut fx));

    assert_eq!(endings(&frames, 1), STOPPED_WITHOUT_ERROR, "{frames:?}");
    assert!(!fx.connection.streams_lock().contains_key(&1));
}

#[test]
fn tunnel_closed_then_dropped_while_the_driver_holds_the_close() {
    let (mut fx, mut conn) = open_upgrade();
    close(&mut conn);

    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    fx.driver.service_handler_signals();
    drop(conn);
    fx.driver.advance_outbound_sends(&mut cx);
    let frames = drain(&mut fx);

    assert_eq!(endings(&frames, 1), STOPPED_WITHOUT_ERROR, "{frames:?}");
    assert!(!fx.connection.streams_lock().contains_key(&1));
}

#[test]
fn tunnel_dropped_with_trailers_staged() {
    let (mut fx, conn) = open_upgrade();
    let mut trailers = Headers::new();
    trailers.insert("grpc-status", "0");
    fx.connection
        .submit_trailers(1, trailers)
        .expect("submit_trailers on a live stream");
    drop(conn);

    let frames = drain(&mut fx);

    assert_eq!(endings(&frames, 1), STOPPED_WITHOUT_ERROR, "{frames:?}");
    assert!(
        frames.iter().any(|frame| matches!(
            frame,
            Frame::Headers {
                stream_id: 1,
                end_stream: true,
                ..
            }
        )),
        "the trailers are what ends the stream; got {frames:?}"
    );
}

#[test]
fn tunnel_dropped_open_sends_what_was_written_then_ends() {
    let (mut fx, mut conn) = open_upgrade();
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    assert!(matches!(
        Pin::new(&mut conn.transport).poll_write(&mut cx, b"last words"),
        Poll::Ready(Ok(10))
    ));
    drop(conn);

    let frames = drain(&mut fx);

    let written = frames.iter().position(|frame| {
        matches!(
            frame,
            Frame::Data {
                stream_id: 1,
                end_stream: false,
                data_length: 10,
                ..
            }
        )
    });
    let ended = frames.iter().position(|frame| {
        matches!(
            frame,
            Frame::Data {
                stream_id: 1,
                end_stream: true,
                ..
            }
        )
    });
    assert!(
        written.is_some() && written < ended,
        "buffered bytes go out before the stream ends; got {frames:?}"
    );
    assert_eq!(endings(&frames, 1), STOPPED_WITHOUT_ERROR, "{frames:?}");
    assert!(!fx.connection.streams_lock().contains_key(&1));
}

#[test]
fn tunnel_dropped_after_the_peer_ended_needs_no_reset() {
    let (mut fx, conn) = open_upgrade();
    fx.peer_data(1, &[], true);
    let _ = fx.tick();
    drop(conn);

    let frames = drain(&mut fx);

    assert_eq!(endings(&frames, 1), [Ending::EndStream], "{frames:?}");
    assert!(!fx.connection.streams_lock().contains_key(&1));
}

#[test]
fn data_the_client_sent_before_seeing_the_reset_is_ignored() {
    let (mut fx, mut conn) = open_upgrade();
    close(&mut conn);
    drop(conn);
    let _ = drain(&mut fx);

    fx.peer_data(1, &[7; 1000], false);
    fx.peer_data(1, &[], true);
    let frames = drain(&mut fx);

    assert_eq!(endings(&frames, 1), [], "{frames:?}");
    assert!(
        !frames
            .iter()
            .any(|frame| matches!(frame, Frame::Goaway { .. })),
        "late frames on a stream we reset are not a connection error; got {frames:?}"
    );
}

#[test]
fn a_reset_the_application_asked_for_keeps_its_code() {
    let (mut fx, conn) = open_upgrade();
    fx.connection.stream_error(1, H2ErrorCode::EnhanceYourCalm);
    drop(conn);

    let frames = drain(&mut fx);

    assert_eq!(
        endings(&frames, 1),
        [Ending::Reset(H2ErrorCode::EnhanceYourCalm)],
        "{frames:?}"
    );
}

#[test]
fn client_tunnel_dropped_open_is_ended_canceled_and_forgotten() {
    let mut fx = DriverFixture::new_client();
    fx.complete_handshake_client();
    let pseudos = PseudoHeaders::default()
        .with_method(Method::Connect)
        .with_authority("test")
        .with_path("/")
        .with_scheme("https");
    let (id, _submit, transport) = fx
        .connection
        .open_connect_stream(pseudos, Headers::new(), None)
        .expect("open tunnel");
    let _ = drain(&mut fx);
    fx.peer_response_headers(id, Status::Ok, false);
    let _ = drain(&mut fx);

    drop(transport);
    let frames = drain(&mut fx);

    assert_eq!(
        endings(&frames, id),
        [Ending::EndStream, Ending::Reset(H2ErrorCode::Cancel)],
        "{frames:?}"
    );
    assert!(!fx.connection.streams_lock().contains_key(&id));
    assert!(!fx.driver.streams.contains_key(&id));
}
