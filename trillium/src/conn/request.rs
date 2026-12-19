use crate::{Conn, Headers, Method, Version, request_body::RequestBody};

impl Conn {
    /// Returns a [`RequestBody`] that references this `Conn`. The `Conn`
    /// retains all data and holds the singular transport, but the
    /// [`RequestBody`] provides an interface to read body content.
    ///
    /// If the request included an `Expect: 100-continue` header, the 100 Continue response is sent
    /// lazily on the first read from the returned [`RequestBody`].
    ///
    /// See also: [`Conn::request_body_string`] for a convenience function
    /// when the content is expected to be utf8.
    ///
    /// # Examples
    ///
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |mut conn: Conn| async move {
    ///     let request_body = conn.request_body();
    ///     assert_eq!(request_body.content_length(), Some(12));
    ///     assert_eq!(request_body.read_string().await.unwrap(), "request body");
    ///     conn.ok("pass")
    /// };
    /// let app = TestServer::new(handler).await;
    /// app.post("/").with_body("request body").await.assert_ok();
    /// # });
    /// ```
    pub fn request_body(&mut self) -> RequestBody<'_> {
        self.inner.request_body().into()
    }

    /// Convenience function to read the content of a request body as a `String`.
    ///
    /// # Errors
    ///
    /// This will return an error variant if either there is an IO failure
    /// on the underlying transport or if the body content is not a utf8
    /// string.
    ///
    /// # Examples
    ///
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |mut conn: Conn| async move {
    ///     assert_eq!(conn.request_body_string().await.unwrap(), "request body");
    ///     conn.ok("pass")
    /// };
    /// let app = TestServer::new(handler).await;
    /// app.post("/").with_body("request body").await.assert_ok();
    /// # });
    /// ```
    #[allow(clippy::missing_errors_doc)] // this is a false positive
    pub async fn request_body_string(&mut self) -> trillium_http::Result<String> {
        self.request_body().read_string().await
    }

    /// returns the request method for this conn.
    /// ```
    /// use trillium::Conn;
    /// use trillium_http::Method;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |conn: Conn| async move {
    ///     assert_eq!(conn.method(), Method::Get);
    ///     conn.ok("pass")
    /// };
    /// let app = TestServer::new(handler).await;
    /// app.get("/").await.assert_ok();
    /// # });
    /// ```
    pub fn method(&self) -> Method {
        self.inner.method()
    }

    /// Borrow the request headers
    pub fn request_headers(&self) -> &Headers {
        self.inner.request_headers()
    }

    /// Mutably borrow request headers
    pub fn request_headers_mut(&mut self) -> &mut Headers {
        self.inner.request_headers_mut()
    }

    /// Borrow the request trailers, if any
    ///
    /// Trailers are only populated after reading a request body that includes trailers to
    /// completion.
    pub fn request_trailers(&self) -> Option<&Headers> {
        self.inner.request_trailers()
    }

    /// returns the path for this request. note that this may not
    /// represent the entire http request path if running nested
    /// routers.
    pub fn path(&self) -> &str {
        self.path.last().map_or_else(|| self.inner.path(), |p| &**p)
    }

    /// returns query part of the request path
    ///
    /// ```
    /// use trillium::Conn;
    /// use trillium_testing::TestServer;
    ///
    /// # trillium_testing::block_on(async {
    /// let handler = |conn: Conn| async move {
    ///     let querystring = conn.querystring();
    ///     if querystring == "c&d=e" {
    ///         conn.ok("has query")
    ///     } else {
    ///         conn.ok("no query")
    ///     }
    /// };
    /// let app = TestServer::new(handler).await;
    /// app.get("/a/b?c&d=e").await.assert_body("has query");
    /// app.get("/a/b").await.assert_body("no query");
    /// # });
    /// ```
    ///
    ///
    /// # Parsing
    ///
    /// Trillium does not include a querystring parsing library, as there is no universal standard
    /// for querystring encodings of arrays, but several library options exist, inluding:
    ///
    /// [`QueryStrong`](https://docs.rs/querystrong/) (by the author of trillium)
    /// [`serde_qs`](https://docs.rs/serde_qs/)
    /// [`querystring`](https://docs.rs/querystring/)
    /// [`serde_querystring`](https://docs.rs/serde-querystring/latest/serde_querystring/)
    pub fn querystring(&self) -> &str {
        self.inner.querystring()
    }

    /// Returns the http version over which this Conn is being communicated
    pub fn http_version(&self) -> Version {
        self.inner.http_version()
    }

    /// get the host for this conn, if it exists
    pub fn host(&self) -> Option<&str> {
        self.inner.host()
    }

    /// retrieves the combined path and any query
    pub fn path_and_query(&self) -> &str {
        self.inner.path_and_query()
    }
}
