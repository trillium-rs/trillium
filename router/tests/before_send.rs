use std::sync::Arc;
use trillium::{Conn, Handler};
use trillium_router::Router;
use trillium_testing::{TestServer, harness, test};

struct Probe;
impl Handler for Probe {
    async fn run(&self, conn: Conn) -> Conn {
        conn.ok("run-ok")
    }

    async fn before_send(&self, conn: Conn) -> Conn {
        conn.with_response_header("x-probe", "before-send-ran")
    }
}

#[test(harness)]
async fn flat_router_runs_before_send() {
    let app = TestServer::new(Router::new().get("/hello", Probe)).await;

    app.get("/hello")
        .await
        .assert_ok()
        .assert_body("run-ok")
        .assert_header("x-probe", "before-send-ran");
}

#[test(harness)]
async fn nested_router_runs_before_send() {
    let app =
        TestServer::new(Router::new().all("/api/*", Router::new().get("/hello", Probe))).await;

    app.get("/api/hello")
        .await
        .assert_ok()
        .assert_body("run-ok")
        .assert_header("x-probe", "before-send-ran");
}

#[test(harness)]
async fn doubly_nested_router_runs_before_send() {
    let app = TestServer::new(Router::new().all(
        "/api/*",
        Router::new().all("/v1/*", Router::new().get("/hello", Probe)),
    ))
    .await;

    app.get("/api/v1/hello")
        .await
        .assert_ok()
        .assert_body("run-ok")
        .assert_header("x-probe", "before-send-ran");
}

struct Named(&'static str);
impl Handler for Named {
    async fn run(&self, conn: Conn) -> Conn {
        conn.ok(self.0)
    }

    async fn before_send(&self, conn: Conn) -> Conn {
        conn.with_response_header("x-before-send", self.0)
    }
}

#[test(harness)]
async fn before_send_runs_for_the_route_that_handled_the_request() {
    let leave_a_different_path = |mut conn: Conn| async move {
        conn.push_path("/b".into());
        conn
    };

    let app = TestServer::new(
        Router::new()
            .get("/a", (leave_a_different_path, Named("a")))
            .get("/b", Named("b")),
    )
    .await;

    app.get("/a")
        .await
        .assert_ok()
        .assert_body("a")
        .assert_header("x-before-send", "a");
}

#[test(harness)]
async fn before_send_runs_when_an_earlier_handler_halted() {
    let app = TestServer::new((
        |conn: Conn| async move { conn.ok("halted early") },
        Router::new().get("/hello", Named("hello")),
    ))
    .await;

    app.get("/hello")
        .await
        .assert_ok()
        .assert_body("halted early")
        .assert_header("x-before-send", "hello");
}

#[test(harness)]
async fn chained_routers_each_run_before_send() {
    struct Tag(&'static str, &'static str);
    impl Handler for Tag {
        async fn run(&self, conn: Conn) -> Conn {
            conn
        }

        async fn before_send(&self, conn: Conn) -> Conn {
            conn.with_response_header(self.0, self.1)
        }
    }

    let app = TestServer::new((
        Router::new().get("/hello", Tag("x-first", "ran")),
        Router::new().get("/hello", (Tag("x-second", "ran"), "done")),
    ))
    .await;

    app.get("/hello")
        .await
        .assert_ok()
        .assert_body("done")
        .assert_header("x-first", "ran")
        .assert_header("x-second", "ran");
}

#[test(harness)]
async fn nested_before_send_sees_the_inner_path() {
    struct PathProbe;
    impl Handler for PathProbe {
        async fn run(&self, conn: Conn) -> Conn {
            conn.ok("ok")
        }

        async fn before_send(&self, conn: Conn) -> Conn {
            let path = conn.path().to_string();
            conn.with_response_header("x-path", path)
        }
    }

    let app = TestServer::new(Router::new().all("/api/*", PathProbe)).await;

    app.get("/api/v1/things")
        .await
        .assert_ok()
        .assert_header("x-path", "v1/things");
}

#[test(harness)]
async fn a_router_mounted_twice_runs_before_send_for_each_mount() {
    struct RecordPath;
    impl Handler for RecordPath {
        async fn run(&self, conn: Conn) -> Conn {
            conn
        }

        async fn before_send(&self, mut conn: Conn) -> Conn {
            let path = conn.path().to_string();
            conn.response_headers_mut().append("x-path", path);
            conn
        }
    }

    struct Shared(Arc<Router>);
    impl Handler for Shared {
        async fn run(&self, conn: Conn) -> Conn {
            self.0.run(conn).await
        }

        async fn before_send(&self, conn: Conn) -> Conn {
            self.0.before_send(conn).await
        }
    }

    let router = Arc::new(Router::new().all("/mounted/*", RecordPath));
    let app = TestServer::new((Shared(router.clone()), Shared(router), "done")).await;

    let conn = app.get("/mounted/inner").await;
    conn.assert_ok().assert_body("done");
    let paths: Vec<_> = conn
        .response_headers()
        .get_values("x-path")
        .expect("before_send ran")
        .iter()
        .map(|value| value.to_string())
        .collect();
    assert_eq!(paths, ["inner", "inner"]);
}
