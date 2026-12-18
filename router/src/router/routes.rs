use super::method_selection::{ALL_METHODS, MethodSelection};
use routefinder::{Match, RouteSpec, Router as Routefinder, Segment, Text};
use std::{collections::BTreeSet, fmt::Debug, ops::Index};
use trillium::{BoxedHandler, Handler, Method};

pub(super) struct Route {
    pub(super) methods: MethodSelection,
    pub(super) handler: BoxedHandler,
    /// The route as it was registered. `None` for a route built from segments rather than parsed.
    pub(super) source: Option<Text>,
    pub(super) has_captures: bool,
}

/// The registered routes. The routefinder table maps each route to its index in `routes`, so a
/// match can be recorded as a number and looked up again without matching.
#[derive(Default)]
pub(super) struct Routes {
    table: Routefinder<usize>,
    routes: Vec<Route>,
}

impl Routes {
    pub(super) fn add<R>(
        &mut self,
        methods: impl Into<MethodSelection>,
        path: R,
        handler: impl Handler,
    ) where
        R: TryInto<RouteSpec>,
        R::Error: Debug,
    {
        let spec: RouteSpec = path.try_into().expect("could not add route");
        let has_captures = spec
            .segments()
            .iter()
            .any(|segment| matches!(segment, Segment::Param(_) | Segment::Wildcard));
        let source = spec.source().map(Text::from);
        let Ok(()) = self.table.add(spec, self.routes.len());
        self.routes.push(Route {
            methods: methods.into(),
            handler: BoxedHandler::new(handler),
            source,
            has_captures,
        });
    }

    pub(super) fn get(&self, index: usize) -> Option<&Route> {
        self.routes.get(index)
    }

    /// The best match for `path` among the routes registered for `method`. The match's handler
    /// is the route's index.
    pub(super) fn best_match<'routes, 'path>(
        &'routes self,
        method: Method,
        path: &'path str,
    ) -> Option<Match<'routes, 'path, usize>> {
        self.table
            .match_iter(path)
            .find(|m| self.routes[**m].methods == method)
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
            for route in &self.routes {
                extend(&route.methods, &mut set);
            }
        } else {
            for m in self.table.match_iter(path) {
                extend(&self.routes[*m].methods, &mut set);
            }
        };

        set.remove(&Method::Options);
        set
    }

    /// Each route with its spec, best match first.
    pub(super) fn iter(&self) -> impl Iterator<Item = (&RouteSpec, &Route)> {
        self.table
            .iter()
            .map(|(spec, index)| (spec, &self.routes[*index]))
    }

    /// The indexes of the routes, best match first.
    pub(super) fn indexes(&self) -> Vec<usize> {
        self.table.iter().map(|(_, index)| *index).collect()
    }

    pub(super) fn handler_mut(&mut self, index: usize) -> &mut BoxedHandler {
        &mut self.routes[index].handler
    }
}

impl Index<usize> for Routes {
    type Output = Route;

    fn index(&self, index: usize) -> &Route {
        &self.routes[index]
    }
}
