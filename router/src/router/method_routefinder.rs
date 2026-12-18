use super::method_selection::{ALL_METHODS, MethodSelection};
use routefinder::{Match, RouteSpec, Router as Routefinder};
use std::{collections::BTreeSet, fmt::Debug};
use trillium::{BoxedHandler, Handler, Method};

#[derive(Debug, Default)]
pub(super) struct MethodRoutefinder(
    pub(super) Routefinder<(MethodSelection, BoxedHandler)>,
);
impl MethodRoutefinder {
    pub(super) fn add<R>(
        &mut self,
        method_selection: impl Into<MethodSelection>,
        path: R,
        handler: impl Handler,
    ) where
        R: TryInto<RouteSpec>,
        R::Error: Debug,
    {
        self.0
            .add(path, (method_selection.into(), BoxedHandler::new(handler)))
            .expect("could not add route")
    }

    pub(super) fn methods_matching(&self, path: &str) -> BTreeSet<Method> {
        let mut set = BTreeSet::new();

        fn extend(ms: &MethodSelection, set: &mut BTreeSet<Method>) {
            match ms {
                MethodSelection::All => {
                    set.extend(ALL_METHODS);
                }
                MethodSelection::Just(method) => {
                    set.insert(*method);
                }
                MethodSelection::Any(methods) => {
                    set.extend(methods);
                }
            }
        }

        if path == "*" {
            for ms in self.0.iter().map(|(_, (m, _))| m) {
                extend(ms, &mut set);
            }
        } else {
            for m in self.0.match_iter(path) {
                extend(&m.0, &mut set);
            }
        };

        set.remove(&Method::Options);
        set
    }

    pub(super) fn best_match<'a, 'b>(
        &'a self,
        method: Method,
        path: &'b str,
    ) -> Option<Match<'a, 'b, (MethodSelection, BoxedHandler)>> {
        self.0.match_iter(path).find(|m| m.0 == method)
    }
}
