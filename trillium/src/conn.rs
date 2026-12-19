use crate::{
    PeerCertificates, Swansong, Transport, TypeSet,
    transport::{box_transport, unbox_transport},
};
use std::{
    fmt::{self, Debug, Formatter},
    future::Future,
    net::IpAddr,
    time::Instant,
};

mod request;
mod response;
mod state;

/// # A Trillium HTTP connection.
///
/// A Conn represents both the request and response of a http connection,
/// as well as any application state that is associated with that
/// connection.
///
/// ## `with_{attribute}` naming convention
///
/// A convention that is used throughout trillium is that any interface
/// that is named `with_{attribute}` will take ownership of the conn, set
/// the attribute and return the conn, enabling chained calls like:
///
/// ```
/// use trillium_testing::TestServer;
///
/// struct MyState(&'static str);
/// async fn handler(mut conn: trillium::Conn) -> trillium::Conn {
///     conn.with_response_header("content-type", "text/plain")
///         .with_state(MyState("hello"))
///         .with_body("hey there")
///         .with_status(418)
/// }
///
/// # trillium_testing::block_on(async {
/// let app = TestServer::new(handler).await;
/// app.get("/")
///     .await
///     .assert_status(418)
///     .assert_body("hey there")
///     .assert_header("content-type", "text/plain");
/// # });
/// ```
///
/// If you need to set a property on the conn without moving it,
/// `set_{attribute}` associated functions will be your huckleberry, as is
/// conventional in other rust projects.
///
/// ## State
///
/// Every trillium Conn contains a state type which is a set that contains at most one element for
/// each type. State is the primary way that handlers attach data to a conn as it passes through a
/// tuple handler. State access should generally be implemented by libraries using a private type
/// and exposed with a `ConnExt` trait. See [library
/// patterns](https://trillium.rs/library_patterns.html#state) for more elaboration and examples.
///
/// ## In relation to [`trillium_http::Conn`]
///
/// `trillium::Conn` is currently implemented as an abstraction on top of a
/// [`trillium_http::Conn`]. In particular, `trillium::Conn` boxes the transport so that application
/// code can be written without transport generics. See
/// [`Transport`] for further reading on this.
pub struct Conn {
    pub(crate) inner: trillium_http::Conn<Box<dyn Transport>>,
    halted: bool,
    path: Vec<String>,
}

impl Debug for Conn {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Conn")
            .field("inner", &self.inner)
            .field("halted", &self.halted)
            .field("path", &self.path)
            .finish()
    }
}

impl<T: Transport + 'static> From<trillium_http::Conn<T>> for Conn {
    fn from(inner: trillium_http::Conn<T>) -> Self {
        Self {
            inner: inner.map_transport(box_transport),
            halted: false,
            path: vec![],
        }
    }
}

impl Conn {
    /// sets the `halted` attribute of this conn, preventing later
    /// processing in a given tuple handler. returns
    /// the conn for fluent chaining
    ///
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |conn: Conn| async move { conn.halt() };
    /// let app = TestServer::new(handler).await;
    /// app.get("/").await.assert_status(404);
    /// # });
    /// ```
    #[must_use]
    pub const fn halt(mut self) -> Self {
        self.set_halted(true);
        self
    }

    /// sets the `halted` attribute of this conn. see [`Conn::halt`].
    ///
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |mut conn: Conn| async move {
    ///     assert!(!conn.is_halted());
    ///     conn.set_halted(true);
    ///     assert!(conn.is_halted());
    ///     conn.ok("pass")
    /// };
    /// let app = TestServer::new(handler).await;
    /// app.get("/").await.assert_ok();
    /// # });
    /// ```
    pub const fn set_halted(&mut self, halted: bool) -> &mut Self {
        self.halted = halted;
        self
    }

    /// retrieves the halted state of this conn.  see [`Conn::halt`].
    pub const fn is_halted(&self) -> bool {
        self.halted
    }

    /// predicate function to indicate whether the connection is
    /// secure. note that this does not necessarily indicate that the
    /// transport itself is secure, as it may indicate that
    /// `trillium_http` is behind a trusted reverse proxy that has
    /// terminated tls and provided appropriate headers to indicate
    /// this.
    pub fn is_secure(&self) -> bool {
        self.inner.is_secure()
    }

    /// The [`Instant`] that the first header bytes for this conn were
    /// received, before any processing or parsing has been performed.
    pub fn start_time(&self) -> Instant {
        self.inner.start_time()
    }

    /// transforms this `trillium::Conn` into a `trillium_http::Conn`
    /// with the specified transport type. Please note that this will
    /// panic if you attempt to downcast from trillium's boxed
    /// transport into the wrong transport type. Also note that this
    /// is a lossy conversion, dropping the halted state and any
    /// nested router path data.
    ///
    /// # Panics
    ///
    /// This will panic if you attempt to downcast to the wrong Transport type.
    pub fn into_inner<T: Transport>(self) -> trillium_http::Conn<T> {
        self.inner.map_transport(unbox_transport)
    }

    /// retrieves the remote ip address for this conn, if available.
    pub fn peer_ip(&self) -> Option<IpAddr> {
        self.inner.peer_ip()
    }

    /// sets the remote ip address for this conn.
    pub fn set_peer_ip(&mut self, peer_ip: Option<IpAddr>) -> &mut Self {
        self.inner.set_peer_ip(peer_ip);
        self
    }

    /// The certificate chain the client presented to authenticate itself, if any.
    ///
    /// This is `None` unless the connection's TLS configuration asked for a client certificate and
    /// the client supplied one. It is read from this conn's [state](Conn::state), so a handler that
    /// learns the client's certificate another way, such as from a trusted proxy that terminates
    /// TLS, can provide it with [`Conn::insert_state`].
    pub fn peer_certificates(&self) -> Option<&PeerCertificates> {
        self.state()
    }

    /// for router implementations. pushes a route segment onto the path
    ///
    /// Pushing a path frame around a child handler call in [`Handler::run`][crate::Handler::run]
    /// takes on a contract that extends beyond `run`: every other hook that dispatches to the
    /// child by path must reproduce the same path context, or nested delegation will silently
    /// misroute. Concretely, mirror the push/pop pair around the child call in
    /// [`Handler::before_send`][crate::Handler::before_send], and use
    /// [`Upgrade::push_path`][crate::Upgrade::push_path] /
    /// [`Upgrade::pop_path`][crate::Upgrade::pop_path] when delegating in
    /// [`Handler::has_upgrade`][crate::Handler::has_upgrade] and
    /// [`Handler::upgrade`][crate::Handler::upgrade].
    pub fn push_path(&mut self, path: String) {
        self.path.push(path);
    }

    /// for router implementations. removes a route segment pushed by
    /// [`push_path`][Conn::push_path]
    pub fn pop_path(&mut self) {
        self.path.pop();
    }

    /// Cancels and drops the future if the peer abandons this request
    ///
    /// If the client disconnects, this function will return None. If the future completes
    /// without disconnection, this future will return Some containing the output of the future.
    ///
    /// See [`is_disconnected`][Self::is_disconnected] for how departure is detected on each
    /// protocol. On HTTP/1.x, where detection is by reading, any bytes the client sends while
    /// the future runs — an unread request body, or pipelined requests — are buffered, up to
    /// 16kb. A client that fills that allowance is considered alive for the remainder of the
    /// future, even if it disconnects afterwards. If the request has a body, read it before
    /// calling this.
    ///
    /// Note that the inner future cannot borrow conn, so you will need to clone or take any
    /// information needed to execute the future prior to executing this method.
    ///
    /// # Example
    ///
    /// ```rust
    /// # use trillium::{Conn, Method};
    /// async fn something_slow_and_cancel_safe() -> String {
    ///     String::from("this was not actually slow")
    /// }
    /// async fn handler(mut conn: Conn) -> Conn {
    ///     match conn
    ///         .cancel_on_disconnect(async { something_slow_and_cancel_safe().await })
    ///         .await
    ///     {
    ///         Some(returned_body) => conn.ok(returned_body),
    ///         None => conn,
    ///     }
    /// }
    /// ```
    pub async fn cancel_on_disconnect<'a, Fut>(&'a mut self, fut: Fut) -> Option<Fut::Output>
    where
        Fut: Future + Send + 'a,
    {
        self.inner.cancel_on_disconnect(fut).await
    }

    /// Check whether the peer has abandoned this request.
    ///
    /// How departure becomes observable is protocol-specific. On HTTP/1.x this reads the
    /// transport: any bytes the client sends — an unread request body, or pipelined requests —
    /// are buffered, up to 16kb, and count as evidence of liveness. A client that fills that
    /// allowance is reported as connected until the buffered bytes are read, so read the request
    /// body before polling this in a long-running handler. On HTTP/2 this observes stream reset
    /// and connection teardown, and on HTTP/3 stream cancellation and connection loss; neither
    /// reads the transport, and neither treats the peer's half-close — which both protocols do
    /// as a matter of course once the request is complete — as a departure.
    ///
    /// A client that vanishes without signalling is only reported once the transport notices,
    /// which on HTTP/3 is QUIC's negotiated idle timeout and on HTTP/1.x and HTTP/2 depends on
    /// the TCP configuration.
    ///
    /// # Example
    ///
    /// This is best to use at appropriate points in a long-running handler, like:
    ///
    /// ```rust
    /// # use trillium::{Conn, Method};
    /// # async fn something_slow_but_not_cancel_safe() {}
    /// async fn handler(mut conn: Conn) -> Conn {
    ///     for _ in 0..100 {
    ///         if conn.is_disconnected().await {
    ///             return conn;
    ///         }
    ///         something_slow_but_not_cancel_safe().await;
    ///     }
    ///     conn.ok("ok!")
    /// }
    /// ```
    pub async fn is_disconnected(&mut self) -> bool {
        self.inner.is_disconnected().await
    }

    /// retrieves a [`Swansong`] graceful shutdown controller
    pub fn swansong(&self) -> Swansong {
        self.inner.swansong()
    }

    #[doc(hidden)]
    #[must_use]
    pub fn upgrade(mut self) -> Self {
        self.inner = self.inner.upgrade();
        self
    }
}

impl AsMut<trillium_http::Conn<Box<dyn Transport>>> for Conn {
    fn as_mut(&mut self) -> &mut trillium_http::Conn<Box<dyn Transport>> {
        &mut self.inner
    }
}

impl AsRef<trillium_http::Conn<Box<dyn Transport>>> for Conn {
    fn as_ref(&self) -> &trillium_http::Conn<Box<dyn Transport>> {
        &self.inner
    }
}

impl AsMut<TypeSet> for Conn {
    fn as_mut(&mut self) -> &mut TypeSet {
        self.inner.state_mut()
    }
}

impl AsRef<TypeSet> for Conn {
    fn as_ref(&self) -> &TypeSet {
        self.inner.state()
    }
}

#[cfg(test)]
mod tests {
    use super::Conn;

    #[test]
    fn conn_is_cheap_to_move() {
        assert!(
            size_of::<Conn>() <= 64,
            "Conn is {} bytes",
            size_of::<Conn>()
        );
    }
}
