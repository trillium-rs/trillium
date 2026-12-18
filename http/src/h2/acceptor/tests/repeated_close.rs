//! A handler that ends an upgraded stream and then lets go of it asks for the close twice: once
//! explicitly (`poll_close`, or trailers) and once from [`H2Transport`]'s `Drop`. The second
//! request can only be recognized as a repeat while the first is still where the handler can see
//! it. Once the driver has picked the first one up but not yet framed it, the stream still reads
//! as open with nothing queued, so the repeat is queued behind it.
//!
//! These tests put the handler's second request in exactly that gap by running the driver's
//! pickup and its send pump as separate steps. `END_STREAM` must reach the wire once.

use super::fixture::*;
use crate::{
    Conn, Headers, Method, Status,
    h2::{H2Transport, frame::Frame},
    headers::hpack::PseudoHeaders,
};
use futures_lite::AsyncWrite;
use std::{
    pin::Pin,
    task::{Context, Poll},
};

/// A server fixture with stream 1 upgraded and its response HEADERS already on the wire. The
/// peer's half is left open, so the server's `END_STREAM` half-closes the stream rather than
/// finishing it.
fn open_upgrade() -> (DriverFixture, Conn<H2Transport>) {
    let mut fx = DriverFixture::new_server();
    fx.complete_handshake();
    fx.peer_open_stream(1, Method::Post, "/", false);
    let conn = match fx.tick() {
        Poll::Ready(Some(Ok(conn))) => conn,
        other => panic!("expected Conn yielded for stream 1, got {other:?}"),
    };
    let pseudos = PseudoHeaders::default().with_status(Status::Ok);
    let _submit = fx
        .connection
        .submit_upgrade(1, pseudos, Headers::new(), None);
    let _ = fx.tick();
    let _ = fx.next_outbound_frames();
    (fx, conn)
}

/// The driver picks up what the handler has queued, `between` runs, and only then does the send
/// pump frame it. Returns every frame emitted from there until the driver settles.
fn frames_with_handler_acting_after_pickup(
    fx: &mut DriverFixture,
    between: impl FnOnce(),
) -> Vec<Frame> {
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    fx.driver.service_handler_signals();
    between();
    fx.driver.advance_outbound_sends(&mut cx);

    let mut frames = Vec::new();
    for _ in 0..4 {
        let _ = fx.tick();
        frames.extend(fx.next_outbound_frames());
    }
    frames
}

fn end_stream_count(frames: &[Frame]) -> usize {
    frames
        .iter()
        .filter(|frame| {
            matches!(
                frame,
                Frame::Data {
                    stream_id: 1,
                    end_stream: true,
                    ..
                } | Frame::Headers {
                    stream_id: 1,
                    end_stream: true,
                    ..
                }
            )
        })
        .count()
}

#[test]
fn drop_after_close_is_picked_up_frames_one_end_stream() {
    let (mut fx, mut conn) = open_upgrade();

    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    assert!(Pin::new(&mut conn.transport).poll_close(&mut cx).is_ready());

    let frames = frames_with_handler_acting_after_pickup(&mut fx, || drop(conn));

    assert_eq!(
        end_stream_count(&frames),
        1,
        "the stream must end exactly once; got {frames:?}"
    );
}

#[test]
fn drop_after_trailers_are_picked_up_frames_one_end_stream() {
    let (mut fx, conn) = open_upgrade();

    let mut trailers = Headers::new();
    trailers.insert("grpc-status", "0");
    fx.connection
        .submit_trailers(1, trailers)
        .expect("submit_trailers on a live stream");

    let frames = frames_with_handler_acting_after_pickup(&mut fx, || drop(conn));

    assert_eq!(
        end_stream_count(&frames),
        1,
        "the stream must end exactly once; got {frames:?}"
    );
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
fn second_close_after_first_is_picked_up_frames_one_end_stream() {
    let (mut fx, mut conn) = open_upgrade();

    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    assert!(Pin::new(&mut conn.transport).poll_close(&mut cx).is_ready());

    let frames = frames_with_handler_acting_after_pickup(&mut fx, || {
        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);
        assert!(Pin::new(&mut conn.transport).poll_close(&mut cx).is_ready());
    });

    assert_eq!(
        end_stream_count(&frames),
        1,
        "the stream must end exactly once; got {frames:?}"
    );
}
