use super::Conn;
use crate::{Method, Version};
use trillium_testing::HttpTest;

// `trillium_testing` links its own build of this crate, so the conns `HttpTest` hands to a handler
// are `trillium_http::Conn`s, distinct from `super::Conn`. Tests that name those types use the
// `trillium_http` path.

#[test]
fn a_conn_is_one_pointer_plus_its_transport() {
    assert_eq!(size_of::<Conn<()>>(), size_of::<usize>());
}

// Returned by every h1 response on its way back through the keep-alive loop.
#[test]
fn h1_status_is_two_words() {
    assert!(size_of::<super::H1Status<()>>() <= 2 * size_of::<usize>());
}

#[test]
fn method_is_the_request_method() {
    let conn = Conn::new_synthetic(Method::Get, "/some/path?and&a=query", ());
    assert_eq!(conn.method(), Method::Get);
}

#[test]
fn synthetic_conn_is_http1_1() {
    let conn = Conn::new_synthetic(Method::Get, "/", ());
    assert_eq!(conn.http_version(), Version::Http1_1);
}

#[test]
fn response_body_from_str_string_and_bytes() {
    HttpTest::new(|conn| async move { conn.with_response_body("hello") })
        .get("/")
        .block()
        .assert_body("hello");

    HttpTest::new(|conn| async move { conn.with_response_body(String::from("world")) })
        .get("/")
        .block()
        .assert_body("world");

    HttpTest::new(|conn| async move { conn.with_response_body(vec![99, 97, 116]) })
        .get("/")
        .block()
        .assert_body("cat");
}

#[test]
fn set_status_from_u16_or_status() {
    use trillium_http::Status;
    HttpTest::new(|mut conn| async move {
        assert!(conn.status().is_none());

        conn.set_status(200); // a status can be set as a u16
        assert_eq!(conn.status().unwrap(), Status::Ok);

        conn.set_status(Status::ImATeapot); // or as a Status
        assert_eq!(conn.status().unwrap(), Status::ImATeapot);
        conn
    })
    .get("/")
    .block()
    .assert_status(Status::ImATeapot);
}

#[test]
fn path_excludes_query() {
    HttpTest::new(|conn| async move {
        assert_eq!(conn.path(), "/some/path");
        conn.with_status(200)
    })
    .get("/some/path?and&a=query")
    .block()
    .assert_ok();
}

#[test]
fn querystring_is_query_or_empty() {
    let server = HttpTest::new(|conn| async move {
        let querystring = conn.querystring().to_string();
        conn.with_response_body(querystring).with_status(200)
    });

    server
        .get("/some/path?and&a=query")
        .block()
        .assert_body("and&a=query");

    server.get("/some/path").block().assert_body("");
}

#[test]
fn cancel_on_disconnect_completes_for_connected_client() {
    use futures_lite::{AsyncRead, AsyncWrite};
    use trillium_http::Conn;
    async fn something_slow_and_cancel_safe() -> String {
        String::from("this was not actually slow")
    }
    async fn handler<T>(mut conn: Conn<T>) -> Conn<T>
    where
        T: AsyncRead + AsyncWrite + Send + Sync + Unpin + 'static,
    {
        let Some(returned_body) = conn
            .cancel_on_disconnect(async { something_slow_and_cancel_safe().await })
            .await
        else {
            return conn;
        };
        conn.with_response_body(returned_body).with_status(200)
    }

    HttpTest::new(handler)
        .get("/")
        .block()
        .assert_ok()
        .assert_body("this was not actually slow");
}

#[test]
fn is_disconnected_is_false_for_connected_client() {
    use futures_lite::{AsyncRead, AsyncWrite};
    use trillium_http::Conn;
    async fn something_slow_but_not_cancel_safe() {}
    async fn handler<T>(mut conn: Conn<T>) -> Conn<T>
    where
        T: AsyncRead + AsyncWrite + Send + Sync + Unpin + 'static,
    {
        for _ in 0..100 {
            if conn.is_disconnected().await {
                return conn;
            }
            something_slow_but_not_cancel_safe().await;
        }
        conn.with_status(200)
    }

    HttpTest::new(handler).get("/").block().assert_ok();
}

#[test]
fn request_encoding_from_content_type_charset() {
    HttpTest::new(|mut conn| async move {
        assert_eq!(conn.request_encoding(), encoding_rs::UTF_8); // the default

        conn.request_headers_mut()
            .insert("content-type", "text/plain;charset=utf-16");
        assert_eq!(conn.request_encoding(), encoding_rs::UTF_16LE);

        conn.with_status(200)
    })
    .get("/")
    .block()
    .assert_ok();
}

#[test]
fn response_encoding_from_content_type_charset() {
    HttpTest::new(|mut conn| async move {
        assert_eq!(conn.response_encoding(), encoding_rs::UTF_8); // the default
        conn.response_headers_mut()
            .insert("content-type", "text/plain;charset=utf-16");

        assert_eq!(conn.response_encoding(), encoding_rs::UTF_16LE);

        conn.with_status(200)
    })
    .get("/")
    .block()
    .assert_ok();
}

#[test]
fn request_body_reads_content() {
    let server = HttpTest::new(|mut conn| async move {
        let request_body = conn.request_body();
        assert_eq!(request_body.content_length(), Some(5));
        assert_eq!(request_body.read_string().await.unwrap(), "hello");
        conn.with_status(200)
    });

    server.post("/").with_body("hello").block().assert_ok();
}
