//! Request trailers the driver has received stay readable for as long as the application holds
//! the stream, whatever has happened to the stream on the wire in the meantime.

use super::fixture::*;
use crate::{
    Conn, Headers, Method, Status, Upgrade,
    h2::{H2ErrorCode, H2Transport},
    headers::hpack::PseudoHeaders,
};
use futures_lite::{AsyncReadExt, AsyncWrite};
use std::{
    future::Future,
    pin::{Pin, pin},
    task::{Context, Poll},
};

const BODY: &[u8] = b"request body";

fn open_post(fx: &mut DriverFixture) -> Conn<H2Transport> {
    fx.peer_open_stream(1, Method::Post, "/", false);
    match fx.tick() {
        Poll::Ready(Some(Ok(conn))) => conn,
        other => panic!("expected Conn for stream 1, got {other:?}"),
    }
}

fn peer_sends_body_and_trailers(fx: &mut DriverFixture) {
    fx.peer_data(1, BODY, false);
    let mut trailers = Headers::new();
    trailers.insert("x-checksum", "abc123");
    fx.peer_trailers(1, &trailers);
    let _ = fx.tick();
}

/// Respond `200` without ending the stream, as an upgrade does, then close our half.
fn respond_and_close(fx: &mut DriverFixture, conn: &mut Conn<H2Transport>) {
    let pseudos = PseudoHeaders::default().with_status(Status::Ok);
    let _submit = fx
        .connection
        .submit_upgrade(1, pseudos, Headers::new(), None);
    let _ = fx.tick();

    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    assert!(matches!(
        Pin::new(&mut conn.transport).poll_close(&mut cx),
        Poll::Ready(Ok(()))
    ));
    let _ = fx.tick();
}

/// Everything these tests read has already arrived, so a read that parks is a failure.
fn read_to_end(reader: &mut (impl AsyncReadExt + Unpin)) -> Vec<u8> {
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    let mut body = Vec::new();
    match pin!(reader.read_to_end(&mut body)).poll(&mut cx) {
        Poll::Ready(Ok(_)) => {}
        other => panic!("expected the whole body to be readable, got {other:?}"),
    }
    body
}

fn assert_request_body_and_trailers(mut conn: Conn<H2Transport>) {
    assert_eq!(read_to_end(&mut conn.request_body()), BODY);
    assert_eq!(
        conn.inner
            .request_trailers
            .as_ref()
            .and_then(|trailers| trailers.get_str("x-checksum")),
        Some("abc123"),
    );
}

fn assert_upgrade_body_and_trailers(conn: Conn<H2Transport>) {
    let mut upgrade = Upgrade::from(conn);
    assert_eq!(read_to_end(&mut upgrade), BODY);
    assert_eq!(
        upgrade
            .received_trailers()
            .and_then(|trailers| trailers.get_str("x-checksum")),
        Some("abc123"),
    );
}

/// A peer that resets the stream after sending its whole request has withdrawn its interest in the
/// response. The request it sent is still complete.
#[test]
fn reset_after_a_complete_request_leaves_its_trailers_readable() {
    let mut fx = DriverFixture::new_server();
    fx.complete_handshake();
    let conn = open_post(&mut fx);
    peer_sends_body_and_trailers(&mut fx);

    fx.peer_rst_stream(1, H2ErrorCode::Cancel);
    let _ = fx.tick();

    assert_request_body_and_trailers(conn);
}

#[test]
fn reset_after_a_complete_request_leaves_its_trailers_readable_through_an_upgrade() {
    let mut fx = DriverFixture::new_server();
    fx.complete_handshake();
    let conn = open_post(&mut fx);
    peer_sends_body_and_trailers(&mut fx);

    fx.peer_rst_stream(1, H2ErrorCode::Cancel);
    let _ = fx.tick();

    assert_upgrade_body_and_trailers(conn);
}

/// An upgrade handler may finish writing before it reads what the peer sent.
#[test]
fn closing_our_half_after_the_request_completes_leaves_its_trailers_readable() {
    let mut fx = DriverFixture::new_server();
    fx.complete_handshake();
    let mut conn = open_post(&mut fx);
    peer_sends_body_and_trailers(&mut fx);

    respond_and_close(&mut fx, &mut conn);

    assert_upgrade_body_and_trailers(conn);
}

#[test]
fn closing_our_half_before_the_request_completes_leaves_its_trailers_readable() {
    let mut fx = DriverFixture::new_server();
    fx.complete_handshake();
    let mut conn = open_post(&mut fx);

    respond_and_close(&mut fx, &mut conn);
    peer_sends_body_and_trailers(&mut fx);

    assert_upgrade_body_and_trailers(conn);
}
