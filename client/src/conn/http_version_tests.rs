//! The version hint a freshly built conn carries, read from the raw field because the public
//! accessor reports both "unset" and an `Http1_1` pin as `Http1_1`.

use crate::{Client, Version};

fn client() -> Client {
    Client::new(trillium_testing::client_config())
}

#[test]
fn unset_client_default_leaves_conn_unhinted() {
    let client = client();
    assert_eq!(client.http_version(), None);
    assert_eq!(client.get("http://example.test/").http_version, None);
}

#[test]
fn client_default_is_the_conn_hint() {
    let client = client().with_http_version(Version::Http2);
    assert_eq!(client.http_version(), Some(Version::Http2));
    assert_eq!(
        client.get("http://example.test/").http_version,
        Some(Version::Http2)
    );

    let mut client = client.without_http_version();
    assert_eq!(client.get("http://example.test/").http_version, None);

    client.set_http_version(Version::Http3);
    assert_eq!(
        client.get("http://example.test/").http_version,
        Some(Version::Http3)
    );
}

#[test]
fn conn_hint_overrides_client_default() {
    let h1_client = client().with_http_version(Version::Http1_1);
    let conn = h1_client
        .get("http://example.test/")
        .with_http_version(Version::Http2);
    assert_eq!(conn.http_version, Some(Version::Http2));

    let h2_client = client().with_http_version(Version::Http2);
    let mut conn = h2_client.get("http://example.test/");
    conn.set_http_version(Version::Http1_1);
    assert_eq!(conn.http_version, Some(Version::Http1_1));

    let conn = h2_client.get("http://example.test/").without_http_version();
    assert_eq!(conn.http_version, None);
}

#[test]
fn client_default_is_per_clone() {
    let original = client();
    let pinned = original.clone().with_http_version(Version::Http2);
    assert_eq!(original.http_version(), None);
    assert_eq!(pinned.http_version(), Some(Version::Http2));
    assert_eq!(
        pinned.get("http://example.test/").client().http_version(),
        Some(Version::Http2)
    );
}
