use super::Router;
use crate::state::{RouteMatch, RouterState};
use routefinder::Captures;
use std::borrow::Cow;
use trillium::{Conn, Handler, Info, KnownHeaderName, Method, Upgrade};

impl Handler for Router {
    async fn run(&self, mut conn: Conn) -> Conn {
        let method = conn.method();
        let path = conn.path();

        if let Some(m) = self.routes.best_match(method, path) {
            let index = *m.handler();
            let route = &self.routes[index];
            let captures = if route.has_captures {
                m.captures().into_owned()
            } else {
                Captures::default()
            };
            let wildcard = captures.wildcard().map(String::from);
            log::debug!("running {}: {}", m.route(), route.handler.name());

            let source = route.source.clone();
            let route_match = RouteMatch::new(self.id, index, wildcard.clone());
            match conn.state_mut::<RouterState>() {
                Some(state) => state.push(captures, source, route_match),
                None => {
                    conn.insert_state(RouterState::new(captures, source, route_match));
                }
            }

            let has_path = wildcard.is_some();
            if let Some(wildcard) = wildcard {
                conn.push_path(wildcard);
            }
            let mut conn = route.handler.run(conn).await;
            if has_path {
                conn.pop_path();
            }
            conn
        } else if method == Method::Options && self.handle_options {
            let allow = self
                .routes
                .methods_matching(path)
                .iter()
                .map(|m| m.as_ref())
                .collect::<Vec<_>>()
                .join(", ");

            conn.with_response_header(KnownHeaderName::Allow, allow)
                .with_status(204)
                .halt()
        } else if let Some(allow) = self
            .handle_method_not_allowed
            .then(|| self.routes.methods_matching(path))
            .filter(|methods| !methods.is_empty())
            .map(|methods| {
                methods
                    .iter()
                    .map(|m| m.as_ref())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
        {
            // Soft default: set the status without halting, so a later handler can replace the
            // 405. If nothing does, it stands as the fall-through response.
            conn.with_response_header(KnownHeaderName::Allow, allow)
                .with_status(405)
        } else {
            log::debug!("{} did not match any route", conn.path());
            conn
        }
    }

    async fn before_send(&self, mut conn: Conn) -> Conn {
        let recorded = conn
            .state_mut::<RouterState>()
            .and_then(|state| state.take_route_match(self.id))
            .and_then(|(index, wildcard)| Some((&self.routes.get(index)?.handler, wildcard)));

        let (handler, wildcard) = match recorded {
            Some(recorded) => recorded,
            // `run` recorded no match: it found none, or was never called because an earlier
            // handler halted the conn
            None => {
                let Some(m) = self.routes.best_match(conn.method(), conn.path()) else {
                    return conn;
                };
                (
                    &self.routes[*m.handler()].handler,
                    m.captures().wildcard().map(String::from),
                )
            }
        };

        // Mirror `run`'s path push, so a nested handler's `before_send` sees the path it saw in
        // `run`, and a nested router that has to match again does so against the path form its
        // routes are registered in.
        if let Some(wildcard) = wildcard {
            conn.push_path(wildcard);
            let mut conn = handler.before_send(conn).await;
            conn.pop_path();
            conn
        } else {
            handler.before_send(conn).await
        }
    }

    fn has_upgrade(&self, upgrade: &Upgrade) -> bool {
        let Some(m) = self.routes.best_match(upgrade.method(), upgrade.path()) else {
            return false;
        };
        let handler = &self.routes[*m.handler()].handler;

        match m.captures().wildcard() {
            Some(wildcard) => {
                upgrade.push_path(String::from(wildcard));
                let has_upgrade = handler.has_upgrade(upgrade);
                upgrade.pop_path();
                has_upgrade
            }
            None => handler.has_upgrade(upgrade),
        }
    }

    async fn upgrade(&self, upgrade: Upgrade) {
        let (handler, wildcard) = {
            let m = self
                .routes
                .best_match(upgrade.method(), upgrade.path())
                .expect("upgrade called without has_upgrade");
            (
                &self.routes[*m.handler()].handler,
                m.captures().wildcard().map(String::from),
            )
        };

        if let Some(wildcard) = wildcard {
            upgrade.push_path(wildcard);
        }

        handler.upgrade(upgrade).await
    }

    fn name(&self) -> Cow<'static, str> {
        "Router".into()
    }

    async fn init(&mut self, info: &mut Info) {
        for index in self.routes.indexes() {
            self.routes.handler_mut(index).init(info).await;
        }
    }
}
