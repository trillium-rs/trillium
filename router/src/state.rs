use routefinder::{Captures, Text};
use std::mem;

/// What a routed request carries in conn state. Every router the request passes through shares
/// the one entry.
pub(crate) struct RouterState {
    /// Params from each matched route, outermost first, and the latest route's wildcard.
    pub(crate) captures: Captures<'static, 'static>,
    /// The latest matched route, as it was registered.
    pub(crate) route: Option<Text>,
    latest: RouteMatch,
    earlier: Vec<RouteMatch>,
}

/// One router's match for a request.
pub(crate) struct RouteMatch {
    router: usize,
    route: usize,
    /// The wildcard the route captured, to push onto the path again in `before_send`.
    wildcard: Option<String>,
    taken: bool,
}

impl RouteMatch {
    pub(crate) fn new(router: usize, route: usize, wildcard: Option<String>) -> Self {
        Self {
            router,
            route,
            wildcard,
            taken: false,
        }
    }
}

impl RouterState {
    pub(crate) fn new(
        captures: Captures<'static, 'static>,
        route: Option<Text>,
        route_match: RouteMatch,
    ) -> Self {
        Self {
            captures,
            route,
            latest: route_match,
            earlier: Vec::new(),
        }
    }

    /// Records a match made by a router the request reached after those already recorded.
    pub(crate) fn push(
        &mut self,
        captures: Captures<'static, 'static>,
        route: Option<Text>,
        route_match: RouteMatch,
    ) {
        self.captures.append(captures);
        self.route = route;
        self.earlier
            .push(mem::replace(&mut self.latest, route_match));
    }

    /// The index of the route `router` most recently matched for this request, and the wildcard
    /// it captured. Each recorded match is handed out once, so a router the request passed
    /// through twice gets its matches back latest first.
    pub(crate) fn take_route_match(&mut self, router: usize) -> Option<(usize, Option<String>)> {
        let route_match = std::iter::once(&mut self.latest)
            .chain(self.earlier.iter_mut().rev())
            .find(|route_match| route_match.router == router && !route_match.taken)?;
        route_match.taken = true;
        Some((route_match.route, route_match.wildcard.take()))
    }
}
