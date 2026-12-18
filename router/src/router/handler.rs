use super::Router;
use crate::{CapturesNewType, RouteSpecNewType};
use std::{borrow::Cow, mem};
use trillium::{Conn, Handler, Info, KnownHeaderName, Method, Upgrade};

impl Handler for Router {
    async fn run(&self, mut conn: Conn) -> Conn {
        let method = conn.method();
        let original_captures = conn.take_state();
        let path = conn.path();
        let mut has_path = false;

        if let Some(m) = self.best_match(conn.method(), path) {
            let mut captures = m.captures().into_owned();

            let route = m.route().clone();

            if let Some(CapturesNewType(mut original_captures)) = original_captures {
                original_captures.append(captures);
                captures = original_captures;
            }

            log::debug!("running {}: {}", m.route(), m.1.name());
            let mut new_conn = m
                .handler()
                .1
                .run({
                    if let Some(wildcard) = captures.wildcard() {
                        conn.push_path(String::from(wildcard));
                        has_path = true;
                    }

                    conn.with_state(CapturesNewType(captures))
                        .with_state(RouteSpecNewType(route))
                })
                .await;

            if has_path {
                new_conn.pop_path();
            }
            new_conn
        } else if method == Method::Options && self.handle_options {
            let allow = self
                .routefinder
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
            .then(|| self.routefinder.methods_matching(path))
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
        let Some((handler, wildcard)) = self
            .best_match(conn.method(), conn.path())
            .map(|m| (&m.handler().1, m.captures().wildcard().map(String::from)))
        else {
            return conn;
        };

        // Mirror `run`'s path push so a nested router's `before_send` re-matches against the
        // same path form its routes are registered in.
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
        let Some(m) = self.best_match(upgrade.method(), upgrade.path()) else {
            return false;
        };

        match m.captures().wildcard() {
            Some(wildcard) => {
                upgrade.push_path(String::from(wildcard));
                let has_upgrade = m.1.has_upgrade(upgrade);
                upgrade.pop_path();
                has_upgrade
            }
            None => m.1.has_upgrade(upgrade),
        }
    }

    async fn upgrade(&self, upgrade: Upgrade) {
        let (handler, wildcard) = {
            let m = self
                .best_match(upgrade.method(), upgrade.path())
                .expect("upgrade called without has_upgrade");
            (&m.handler().1, m.captures().wildcard().map(String::from))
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
        // This code is not what a reader would expect, so here's a
        // brief explanation:
        //
        // Mutable map iterators are not Send, and because we need to hold that data across await
        // boundaries in a Send future, we cannot mutate in place.
        //
        // However, because this is only called once at app boot, and because we have &mut self, it
        // is safe to move the router contents into this future and then replace it, and the
        // performance impacts of doing so are unimportant as it is part of app boot.
        let routefinder = mem::take(&mut self.routefinder);
        for (route, (methods, mut handler)) in routefinder.0 {
            handler.init(info).await;
            // `MethodRoutefinder::add` boxes its handler, and this one is already boxed
            let Ok(()) = self.routefinder.0.add(route, (methods, handler));
        }
    }
}
