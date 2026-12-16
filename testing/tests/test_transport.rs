use std::{
    io::{self, ErrorKind},
    net::Shutdown,
};
use trillium_testing::{
    TestTransport,
    futures_lite::{AsyncReadExt, AsyncWriteExt},
    harness, test,
};

#[test(harness)]
async fn a_write_after_the_peer_closes_is_accepted() {
    let (mut client, server) = TestTransport::new();
    server.write_all("response");
    drop(server);

    AsyncWriteExt::write_all(&mut client, b"request body")
        .await
        .unwrap();

    let mut response = String::new();
    client.read_to_string(&mut response).await.unwrap();
    assert_eq!(response, "response");
}

#[test(harness)]
async fn sustained_writes_after_the_peer_closes_fail() {
    let (mut client, server) = TestTransport::new();
    drop(server);

    let error = async {
        for _ in 0..1024 {
            AsyncWriteExt::write_all(&mut client, &[0; 1024]).await?;
        }
        io::Result::Ok(())
    }
    .await
    .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::BrokenPipe);
}

#[test(harness)]
async fn a_write_after_shutting_down_the_write_half_fails() {
    let (mut client, _server) = TestTransport::new();
    client.shutdown(Shutdown::Write);

    let error = AsyncWriteExt::write_all(&mut client, b"late")
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::BrokenPipe);
}
