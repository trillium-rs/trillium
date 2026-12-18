use super::Router;
use trillium::{BoxedHandler, Conn, Method};
use trillium_testing::{harness, test};

#[test(harness)]
async fn init_leaves_each_handler_boxed_once() {
    let mut router = Router::new()
        .get("/get", |conn: Conn| async move { conn.ok("get") })
        .any(&[Method::Post, Method::Put], "/any", "any")
        .all("/all/*", Router::new().get("/nested", "nested"));

    trillium_testing::init(&mut router).await;

    assert_eq!(router.routes.iter().count(), 3);
    for (spec, route) in router.routes.iter() {
        assert!(
            route.handler.downcast_ref::<BoxedHandler>().is_none(),
            "the handler for {spec} is a BoxedHandler inside a BoxedHandler"
        );
    }
}
