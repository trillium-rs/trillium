use crate::{Body, Conn, HeaderName, HeaderValues, Headers, Status};

impl Conn {
    /// `Conn::ok` is a convenience function for the common pattern of
    /// setting a body and a 200 status in one call. It is exactly
    /// identical to `conn.with_status(200).with_body(body).halt()`
    ///
    /// See [`Body::new_streaming`] and [`Body::new_with_trailers`] to construct a body from an
    /// [`AsyncRead`](futures_lite::AsyncRead) or [`BodySource`](crate::BodySource)
    ///
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |conn: Conn| async move { conn.ok("hello") };
    /// let app = TestServer::new(handler).await;
    /// app.get("/").await.assert_ok().assert_body("hello");
    /// # });
    /// ```
    #[must_use]
    pub fn ok(self, body: impl Into<Body>) -> Self {
        self.with_status(200).with_body(body).halt()
    }

    /// returns the response status for this `Conn`, if it has been set.
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |mut conn: Conn| async move {
    ///     assert!(conn.status().is_none());
    ///     conn.set_status(200);
    ///     assert_eq!(conn.status().unwrap(), trillium_http::Status::Ok);
    ///     conn.ok("pass")
    /// };
    /// let app = TestServer::new(handler).await;
    /// app.get("/").await.assert_ok();
    /// # });
    /// ```
    pub fn status(&self) -> Option<Status> {
        self.inner.status()
    }

    /// assigns a status to this response. see [`Conn::status`] for example usage
    pub fn set_status(&mut self, status: impl TryInto<Status>) -> &mut Self {
        self.inner.set_status(status);
        self
    }

    /// sets the response status for this `Conn` and returns it. note that
    /// this does not set the halted status.
    ///
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |conn: Conn| async move { conn.with_status(418) };
    /// let app = TestServer::new(handler).await;
    /// app.get("/").await.assert_status(418);
    /// # });
    /// ```
    #[must_use]
    pub fn with_status(mut self, status: impl TryInto<Status>) -> Self {
        self.set_status(status);
        self
    }

    /// Sets the response body from any `impl Into<Body>` and returns the
    /// `Conn` for fluent chaining. Note that this does not set the response
    /// status or halted. See [`Conn::ok`] for a function that does both
    /// of those.
    ///
    /// See [`Body::new_streaming`] and [`Body::new_with_trailers`] to construct a body from an
    /// [`AsyncRead`](futures_lite::AsyncRead) or [`BodySource`](crate::BodySource)
    ///
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |conn: Conn| async move { conn.with_body("hello") };
    /// let app = TestServer::new(handler).await;
    /// app.get("/").await.assert_body_contains("hello");
    /// # });
    /// ```
    #[must_use]
    pub fn with_body(mut self, body: impl Into<Body>) -> Self {
        self.set_body(body);
        self
    }

    /// Sets the response body from any `impl Into<Body>`. Note that this does not set the response
    /// status or halted.
    ///
    /// See [`Body::new_streaming`] and [`Body::new_with_trailers`] to construct a body from an
    /// [`AsyncRead`](futures_lite::AsyncRead) or [`BodySource`](crate::BodySource)
    ///
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |mut conn: Conn| async move {
    ///     conn.set_body("hello");
    ///     assert_eq!(conn.response_len(), Some(5));
    ///     conn.ok("pass")
    /// };
    /// let app = TestServer::new(handler).await;
    /// app.get("/").await.assert_ok();
    /// # });
    /// ```
    pub fn set_body(&mut self, body: impl Into<Body>) -> &mut Self {
        self.inner.set_response_body(body);
        self
    }

    /// Removes the response body from the `Conn`
    ///
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |mut conn: Conn| async move {
    ///     conn.set_body("hello");
    ///     let body = conn.take_response_body().unwrap();
    ///     assert_eq!(body.len(), Some(5));
    ///     assert_eq!(conn.response_len(), None);
    ///     conn.ok("pass")
    /// };
    /// let app = TestServer::new(handler).await;
    /// app.get("/").await.assert_ok();
    /// # });
    /// ```
    pub fn take_response_body(&mut self) -> Option<Body> {
        self.inner.take_response_body()
    }

    /// Borrows the response body from the `Conn`
    ///
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |mut conn: Conn| async move {
    ///     conn.set_body("hello");
    ///     let body = conn.response_body().unwrap();
    ///     assert_eq!(body.len(), Some(5));
    ///     assert!(body.is_static());
    ///     assert_eq!(body.static_bytes(), Some(&b"hello"[..]));
    ///     conn.ok("pass")
    /// };
    /// let app = TestServer::new(handler).await;
    /// app.get("/").await.assert_ok();
    /// # });
    /// ```
    pub fn response_body(&self) -> Option<&Body> {
        self.inner.response_body()
    }

    /// if there is a response body for this conn and it has a known
    /// fixed length, it is returned from this function
    ///
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |mut conn: Conn| async move {
    ///     assert_eq!(conn.response_len(), None); // no body set yet
    ///     conn.set_body("hello");
    ///     assert_eq!(conn.response_len(), Some(5));
    ///     conn.ok("pass")
    /// };
    /// let app = TestServer::new(handler).await;
    /// app.get("/").await.assert_ok();
    /// # });
    /// ```
    pub fn response_len(&self) -> Option<u64> {
        self.inner.response_body().and_then(Body::len)
    }

    /// Borrow the response headers
    pub fn response_headers(&self) -> &Headers {
        self.inner.response_headers()
    }

    /// Mutably borrow the response headers
    pub fn response_headers_mut(&mut self) -> &mut Headers {
        self.inner.response_headers_mut()
    }

    /// Insert a header name and value/values into the response headers and return the conn.
    ///
    /// See also [`Headers::insert`] and [`Headers::append`]
    ///
    /// For a slight performance improvement, use a [`KnownHeaderName`](crate::KnownHeaderName) as
    /// the first argument instead of a str.
    #[must_use]
    pub fn with_response_header(
        mut self,
        header_name: impl Into<HeaderName<'static>>,
        header_value: impl Into<HeaderValues>,
    ) -> Self {
        self.insert_response_header(header_name, header_value);
        self
    }

    /// Insert a header name and value/values into the response headers.
    ///
    /// See also [`Headers::insert`] and [`Headers::append`]
    ///
    /// For a slight performance improvement, use a [`KnownHeaderName`](crate::KnownHeaderName).
    pub fn insert_response_header(
        &mut self,
        header_name: impl Into<HeaderName<'static>>,
        header_value: impl Into<HeaderValues>,
    ) {
        self.response_headers_mut()
            .insert(header_name, header_value);
    }
}
