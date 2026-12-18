use trillium::Conn;
use trillium_router::{Router, RouterConnExt};
use trillium_testing::{TestServer, harness, test};

async fn describe(conn: Conn) -> Conn {
    let description = format!(
        "version={:?} id={:?} wildcard={:?} route={:?}",
        conn.param("version"),
        conn.param("id"),
        conn.wildcard(),
        conn.route()
    );
    conn.ok(description)
}

#[test(harness)]
async fn nested_routers_accumulate_params() {
    let app = TestServer::new(
        Router::new().all("/api/:version/*", Router::new().get("/users/:id", describe)),
    )
    .await;

    app.get("/api/v2/users/10")
        .await
        .assert_ok()
        .assert_body(r#"version=Some("v2") id=Some("10") wildcard=None route=Some("/users/:id")"#);
}

#[test(harness)]
async fn a_wildcard_route_exposes_its_wildcard() {
    let app = TestServer::new(Router::new().get("/files/:volume/*", describe)).await;

    app.get("/files/c/path/to/file")
        .await
        .assert_ok()
        .assert_body(
            r#"version=None id=None wildcard=Some("path/to/file") route=Some("/files/:volume/*")"#,
        );
}

#[test(harness)]
async fn params_survive_a_nested_router_that_does_not_match() {
    let app = TestServer::new(Router::new().all(
        "/api/:version/*",
        (Router::new().get("/known", "known"), describe),
    ))
    .await;

    app.get("/api/v2/known")
        .await
        .assert_ok()
        .assert_body("known");

    app.get("/api/v2/unknown").await.assert_ok().assert_body(
        r#"version=Some("v2") id=None wildcard=Some("unknown") route=Some("/api/:version/*")"#,
    );
}

#[test(harness)]
async fn a_route_without_params_clears_nothing_it_did_not_set() {
    let app = TestServer::new(Router::new().get("/plain", describe)).await;

    app.get("/plain")
        .await
        .assert_ok()
        .assert_body(r#"version=None id=None wildcard=None route=Some("/plain")"#);
}
