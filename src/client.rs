//! The client and its builder.

use core::{fmt, time::Duration};
use std::sync::Arc;

use crate::config::{Config, ConfigOptions, make_config};
use crate::operations;
use crate::pager::SearchPager;
use crate::request::{
    PerformSearchRequest, SearchInputs, StartSearchRequest, WaitForSearchRequest,
};
use crate::seams::Seams;
use crate::transport::Transport;
use crate::{Account, Environment, Error, IdempotencyKey, ResponseMeta, Search, SearchPage};

/// The parts of a client every operation shares.
pub(crate) struct Inner {
    pub config: Config,
    pub transport: Arc<dyn Transport>,
    pub seams: Seams,
}

impl Inner {
    /// Refuses an invalid per-call override before anything is sent.
    pub(crate) fn validate_call_options(&self) -> Result<(), Error> {
        if self
            .config
            .request_timeout
            .is_some_and(|timeout| timeout.is_zero())
        {
            return Err(Error::invalid_argument(
                "request_timeout",
                "request_timeout must be above zero.",
            ));
        }
        Ok(())
    }

    /// Sends one diagnostics message to the tracing subscriber or the conformance test seam.
    /// Panics from either are caught and dropped.
    pub(crate) fn log(&self, message: fmt::Arguments<'_>) {
        let api_key = &self.config.api_key;
        let _ = api_key;
        let _ = &message;
        #[cfg(test)]
        if let Some(log) = &self.seams.log {
            let text = crate::json::redact(&message.to_string(), api_key);
            drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || {
                    log(&text);
                },
            )));
        }
        #[cfg(feature = "tracing")]
        {
            drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || {
                    if tracing::enabled!(target: "alsoasked", tracing::Level::DEBUG) {
                        let text = crate::json::redact(&message.to_string(), api_key);
                        tracing::debug!(target: "alsoasked", "{text}");
                    }
                },
            )));
        }
    }
}

/// The AlsoAsked API client. Cheap to clone and safe to share across tasks; dropping it closes what
/// it opened.
///
/// Every method needs a Tokio runtime with the time driver. The request builders take a
/// `deadline`; bound any other call with a timeout such as `tokio::time::timeout`, which drops the
/// future and so cancels the call.
#[derive(Clone)]
pub struct Client {
    pub(crate) inner: Arc<Inner>,
}

impl Client {
    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::new("aa-sandbox-...")?;
    /// let account = client.get_account().await?;
    /// # let _ = account;
    /// # Ok(())
    /// # }
    /// ```
    /// Creates a client for an API key. The key's prefix picks the API: `aa-live-` the live API,
    /// `aa-sandbox-` the sandbox.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Configuration`](crate::ErrorKind::Configuration) for an empty key, a key with
    /// whitespace, control characters or any character outside printable ASCII, or an unknown
    /// prefix. The message never contains the key.
    pub fn new(api_key: &str) -> Result<Self, Error> {
        Self::builder(api_key).build()
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::from_env()?;
    /// let account = client.get_account().await?;
    /// # let _ = account;
    /// # Ok(())
    /// # }
    /// ```
    /// Creates a client from `ALSOASKED_API_KEY`, and `ALSOASKED_BASE_URL` when it is set and not
    /// empty. Neither is trimmed: the base URL rules of [`ClientBuilder::base_url`] apply.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Configuration`](crate::ErrorKind::Configuration) when `ALSOASKED_API_KEY` is
    /// missing or the key or base URL is invalid.
    pub fn from_env() -> Result<Self, Error> {
        Self::from_env_with_lookup(|name| std::env::var(name).ok(), None)
    }

    pub(crate) fn from_env_with_lookup<F>(lookup: F, seams: Option<Seams>) -> Result<Self, Error>
    where
        F: Fn(&str) -> Option<String>,
    {
        let api_key = lookup("ALSOASKED_API_KEY")
            .ok_or_else(|| Error::configuration("ALSOASKED_API_KEY is not set."))?;
        let base_url = lookup("ALSOASKED_BASE_URL").filter(|value| !value.is_empty());
        let mut builder = Self::builder(&api_key);
        if let Some(base_url) = base_url {
            builder = builder.base_url(&base_url);
        }
        if let Some(seams) = seams {
            builder = builder.with_seams(seams);
        }
        builder.build()
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::builder("aa-sandbox-...").max_retries(0).build()?;
    /// let account = client.get_account().await?;
    /// # let _ = account;
    /// # Ok(())
    /// # }
    /// ```
    /// Starts a [`ClientBuilder`] for an API key, to set the client options.
    pub fn builder(api_key: &str) -> ClientBuilder {
        ClientBuilder {
            api_key: api_key.to_owned(),
            environment: None,
            base_url: None,
            request_timeout: None,
            max_retries: None,
            max_retry_wait: None,
            transport: None,
            http_client: None,
            user_agent_suffix: None,
            seams: None,
        }
    }

    /// Returns a new client whose calls use `request_timeout` for each attempt, overriding the
    /// client's `request_timeout`. The original client is unchanged.
    ///
    /// A zero timeout fails each call with
    /// [`ErrorKind::InvalidArgument`](crate::ErrorKind::InvalidArgument), naming
    /// `request_timeout`, before anything is sent.
    #[must_use]
    pub fn with_request_timeout(&self, request_timeout: Duration) -> Self {
        self.with_config(|config| config.request_timeout = Some(request_timeout))
    }

    /// Returns a new client whose calls use `max_retries`, overriding the client's `max_retries`.
    /// The original client is unchanged. Zero turns retries off.
    #[must_use]
    pub fn with_max_retries(&self, max_retries: u32) -> Self {
        self.with_config(|config| config.max_retries = max_retries)
    }

    /// Returns a new client whose calls use `max_retry_wait`, overriding the client's
    /// `max_retry_wait`. The original client is unchanged. Zero raises at a non-poll rate limit
    /// at once; poll 429s are bounded by `wait_timeout` instead.
    #[must_use]
    pub fn with_max_retry_wait(&self, max_retry_wait: Duration) -> Self {
        self.with_config(|config| config.max_retry_wait = max_retry_wait)
    }

    fn with_config(&self, update: impl FnOnce(&mut Config)) -> Self {
        let mut config = self.inner.config.clone();
        update(&mut config);
        Self {
            inner: Arc::new(Inner {
                config,
                transport: Arc::clone(&self.inner.transport),
                seams: self.inner.seams.clone(),
            }),
        }
    }

    /// Returns the API this client calls: live or sandbox, or `None` when a custom base URL was
    /// given with a key whose prefix names neither.
    #[must_use]
    pub fn environment(&self) -> Option<Environment> {
        self.inner.config.environment.clone()
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::from_env()?;
    /// let account = client.get_account().await?;
    /// println!("{} credits", account.credits);
    /// # Ok(())
    /// # }
    /// ```
    /// Gets the account the API key belongs to, with its credits.
    ///
    /// # Errors
    ///
    /// Any [`ErrorKind`](crate::ErrorKind) a response or the connection can produce.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime, or in one without the time driver.
    pub async fn get_account(&self) -> Result<Account, Error> {
        operations::get_account(&self.inner).await
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::from_env()?;
    /// let page = client.list_searches(Some(1), Some(10)).await?;
    /// # let _ = page;
    /// # Ok(())
    /// # }
    /// ```
    /// Lists one page of the search history, newest first. Sends only what is set: the server
    /// defaults are page 1 and a count of 10 (1 to 100).
    ///
    /// # Errors
    ///
    /// Any [`ErrorKind`](crate::ErrorKind) a response or the connection can produce.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime, or in one without the time driver.
    pub async fn list_searches(
        &self,
        page: Option<i64>,
        count: Option<i64>,
    ) -> Result<SearchPage, Error> {
        operations::list_page(&self.inner, page, count).await
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::from_env()?;
    /// let search = client.get_search("9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba").await?;
    /// # let _ = search;
    /// # Ok(())
    /// # }
    /// ```
    /// Gets a search by its ID.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`](crate::ErrorKind::NotFound) when the search isn't in the search
    /// history, or any other [`ErrorKind`](crate::ErrorKind) a response or the connection can
    /// produce.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime, or in one without the time driver.
    pub async fn get_search(&self, search_id: &str) -> Result<Search, Error> {
        operations::get_search(&self.inner, search_id).await
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::from_env()?;
    /// let meta = client.delete_search("9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba").await?;
    /// # let _ = meta;
    /// # Ok(())
    /// # }
    /// ```
    /// Deletes a search from the search history and returns the response's metadata.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`](crate::ErrorKind::NotFound) when the search isn't in the search
    /// history, or any other [`ErrorKind`](crate::ErrorKind) a response or the connection can
    /// produce.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime, or in one without the time driver.
    pub async fn delete_search(&self, search_id: &str) -> Result<ResponseMeta, Error> {
        operations::delete_search(&self.inner, search_id).await
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::from_env()?;
    /// let search = client.perform_search(["When to plant out broad beans?"]).await?;
    /// # let _ = search;
    /// # Ok(())
    /// # }
    /// ```
    /// Performs a search and waits until it is complete.
    ///
    /// Costs one credit per unique term without stored results at depth 1 or 2, and four at depth
    /// 3; `fresh` charges every term. On the sandbox every term costs sandbox credits whatever
    /// `fresh` is. Terms that become equal only after the server's trimming count once; identical
    /// terms are sent as given and refused with
    /// [`ErrorKind::Validation`](crate::ErrorKind::Validation).
    ///
    /// Unlike the API's operation of the same name, this waits: one term is sent synchronously (the
    /// server waits up to 90 seconds), more terms asynchronously and then polled. Typically 15 to
    /// 30 seconds; it can take up to `wait_timeout` (20 minutes). In a web request, use
    /// [`Client::start_search`] and a webhook instead. Set the inputs on the returned
    /// [`PerformSearchRequest`], then await it.
    ///
    /// The request generates its idempotency key when created. If the call fails with
    /// [`ErrorKind::SearchOutcomeUnknown`](crate::ErrorKind::SearchOutcomeUnknown), the search may
    /// have been created and charged: to get it without paying twice, call [`Client::resend`] with
    /// the error's [`search_inputs`](Error::search_inputs) and
    /// [`idempotency_key`](Error::idempotency_key) within 24 hours of the first attempt. Dropping
    /// the future neither stops nor refunds the search.
    ///
    /// Once the search exists, any error from a failed poll has [`Error::is_retryable`] false, and
    /// its message tells you to call [`Client::wait_for_search`] with [`Error::search_id`] and not
    /// to perform the search again. A typed `not_found` ([`ErrorKind::NotFound`](crate::ErrorKind::NotFound))
    /// has no such sentence, because the search is gone, and its [`Error::is_retryable`] stays false.
    pub fn perform_search<I, T>(&self, terms: I) -> PerformSearchRequest
    where
        I: IntoIterator<Item = T>,
        T: Into<String>,
    {
        PerformSearchRequest::new(self.clone(), terms.into_iter().map(Into::into).collect())
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::{Client, ErrorKind};
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::from_env()?;
    /// match client.perform_search(["When to plant out broad beans?"]).await {
    ///     Ok(search) => println!("{}", search.id),
    ///     Err(error) if error.kind() == ErrorKind::SearchOutcomeUnknown => {
    ///         let inputs = error.search_inputs().expect("the error carries the inputs");
    ///         let key = error
    ///             .idempotency_key()
    ///             .expect("the error carries the key")
    ///             .clone();
    ///         let search = client.resend(inputs, key).await?;
    ///         println!("{}", search.id);
    ///     }
    ///     Err(error) => return Err(error),
    /// }
    /// # Ok(())
    /// # }
    /// ```
    /// Builds a [`PerformSearchRequest`] that resends the search the given inputs describe with
    /// `idempotency_key`, copying every input so a safe resend can't drop one. Pass
    /// [`Error::search_inputs`] and [`Error::idempotency_key`] from a
    /// [`ErrorKind::SearchOutcomeUnknown`](crate::ErrorKind::SearchOutcomeUnknown) error before
    /// [`Error::retry_before`].
    pub fn resend(
        &self,
        inputs: &SearchInputs,
        idempotency_key: IdempotencyKey,
    ) -> PerformSearchRequest {
        PerformSearchRequest::resend(self.clone(), inputs.clone(), idempotency_key)
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::{Client, ErrorKind};
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::from_env()?;
    /// match client.start_search(["When to plant out broad beans?"]).await {
    ///     Ok(search) => println!("{}", search.id),
    ///     Err(error) if error.kind() == ErrorKind::SearchOutcomeUnknown => {
    ///         let inputs = error.search_inputs().expect("the error carries the inputs");
    ///         let key = error
    ///             .idempotency_key()
    ///             .expect("the error carries the key")
    ///             .clone();
    ///         let search = client.resend_start(inputs, key).await?;
    ///         println!("{}", search.id);
    ///     }
    ///     Err(error) => return Err(error),
    /// }
    /// # Ok(())
    /// # }
    /// ```
    /// Builds a [`StartSearchRequest`] that resends the `start_search` the given inputs describe
    /// with `idempotency_key`, copying every input so a safe resend can't drop one. Pass
    /// [`Error::search_inputs`] and [`Error::idempotency_key`] from a
    /// [`ErrorKind::SearchOutcomeUnknown`](crate::ErrorKind::SearchOutcomeUnknown) error before
    /// [`Error::retry_before`].
    pub fn resend_start(
        &self,
        inputs: &SearchInputs,
        idempotency_key: IdempotencyKey,
    ) -> StartSearchRequest {
        StartSearchRequest::resend(self.clone(), inputs.clone(), idempotency_key)
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::from_env()?;
    /// let search = client.start_search(["When to plant out broad beans?"]).await?;
    /// # let _ = search;
    /// # Ok(())
    /// # }
    /// ```
    /// Starts a search and returns at once, before it is complete; get the outcome from a webhook
    /// or [`Client::wait_for_search`].
    ///
    /// Costs one credit per unique term without stored results at depth 1 or 2, and four at depth
    /// 3; `fresh` charges every term. On the sandbox every term costs sandbox credits whatever
    /// `fresh` is. Terms that become equal only after the server's trimming count once; identical
    /// terms are sent as given and refused with
    /// [`ErrorKind::Validation`](crate::ErrorKind::Validation).
    ///
    /// If the call fails with
    /// [`ErrorKind::SearchOutcomeUnknown`](crate::ErrorKind::SearchOutcomeUnknown), the search may
    /// have been created and charged: to get it without paying twice, call
    /// [`Client::resend_start`] with the error's [`search_inputs`](Error::search_inputs) and
    /// [`idempotency_key`](Error::idempotency_key) within 24 hours.
    ///
    /// Nothing bounds the wait of this call but its own retries: a 429's `Retry-After` is slept up
    /// to `max_retry_wait` and a 409 within the idempotency conflict budget, never by
    /// `wait_timeout`.
    pub fn start_search<I, T>(&self, terms: I) -> StartSearchRequest
    where
        I: IntoIterator<Item = T>,
        T: Into<String>,
    {
        StartSearchRequest::new(self.clone(), terms.into_iter().map(Into::into).collect())
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::from_env()?;
    /// let search = client.wait_for_search("9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba").await?;
    /// # let _ = search;
    /// # Ok(())
    /// # }
    /// ```
    /// Waits for an existing search to complete, polling it.
    ///
    /// Polls 5, 15, 35 and 75 seconds after the call starts, then every 60 seconds, until the
    /// search is complete, deleted or `wait_timeout` (20 minutes) passes. The first `GET` is always
    /// sent and read, even with a `wait_timeout` of zero, unless the deadline has already passed;
    /// then no request is sent and the `SearchWaitTimeout` message ends `No request was sent, GET
    /// /search/{id}.`.
    pub fn wait_for_search(&self, search_id: &str) -> WaitForSearchRequest {
        WaitForSearchRequest::new(self.clone(), search_id.to_owned())
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::from_env()?;
    /// let mut pager = client.iterate_searches(Some(1), Some(100));
    /// while let Some(summary) = pager.try_next().await? {
    ///     println!("{}", summary.id);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    /// Iterates over the whole search history, newest first, including deleted searches.
    ///
    /// Requests `count` searches per page (100 unless set), from `page` (1 unless set), skipping
    /// searches it has already returned. To pace a long walk with `meta.rate_limit`, use
    /// [`Client::list_searches`] instead.
    pub fn iterate_searches(&self, page: Option<i64>, count: Option<i64>) -> SearchPager {
        SearchPager::new(self.clone(), page, count)
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// let client = Client::new("aa-sandbox-...")?;
    /// let key = client.new_idempotency_key();
    /// println!("{}", key.as_str());
    /// # Ok::<(), alsoasked::Error>(())
    /// ```
    /// Creates a new idempotency key (a random UUID v4) to store before calling
    /// [`Client::perform_search`] or [`Client::start_search`].
    #[must_use]
    pub fn new_idempotency_key(&self) -> IdempotencyKey {
        (self.inner.seams.key)()
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("environment", &self.inner.config.environment)
            .finish_non_exhaustive()
    }
}

/// Sets the client options, then [`ClientBuilder::build`] creates the [`Client`].
#[must_use = "a builder does nothing until build() is called"]
pub struct ClientBuilder {
    api_key: String,
    environment: Option<Environment>,
    base_url: Option<String>,
    request_timeout: Option<Duration>,
    max_retries: Option<u32>,
    max_retry_wait: Option<Duration>,
    transport: Option<Arc<dyn Transport>>,
    http_client: Option<reqwest::ClientBuilder>,
    user_agent_suffix: Option<String>,
    seams: Option<Seams>,
}

impl ClientBuilder {
    /// Asserts the API the key belongs to. A key for the other API is a configuration error.
    pub fn environment(mut self, environment: Environment) -> Self {
        self.environment = Some(environment);
        self
    }

    /// Sets the base URL: the origin plus the version path, such as `http://127.0.0.1:8080/v1.1`
    /// for a mock server. Turns off the environment inference and the prefix check. The URL is
    /// parsed with the standard URL parser and must be `https`, or `http` to a host the parser
    /// reports as loopback.
    ///
    /// One trailing slash is removed from its path, and the API's paths are appended to that path
    /// by concatenation. [`ClientBuilder::build`] fails with
    /// [`ErrorKind::Configuration`](crate::ErrorKind::Configuration) for userinfo, a query or a
    /// fragment, an empty path, or a last path segment of `v1` (use `/v1.1`). The message never
    /// includes the API key or userinfo.
    pub fn base_url(mut self, base_url: &str) -> Self {
        self.base_url = Some(base_url.to_owned());
        self
    }

    /// Sets the time limit of each attempt. Defaults to 130 seconds for every operation. Zero is a
    /// configuration error from [`ClientBuilder::build`].
    ///
    /// The limit covers the whole attempt: connect, response headers and body. The SDK maps it to
    /// reqwest's per-request timeout and overrides reqwest's read timeout, so the read timeout
    /// can't cut off a header wait. A separate 30-second body inactivity limit applies only after
    /// the response headers arrive, to each gap between body bytes. An injected
    /// [`reqwest::ClientBuilder`] receives the same per-request timeout, has redirects disabled and
    /// has its read timeout overridden.
    pub fn request_timeout(mut self, request_timeout: Duration) -> Self {
        self.request_timeout = Some(request_timeout);
        self
    }

    /// Sets how many times a request is retried after no response, a 5xx or a 429. Defaults to 2; 0
    /// turns retries off. The 429s of a poll inside `perform_search` or `wait_for_search` don't
    /// count: they back off, growing with each 429 in a row, until `wait_timeout` ends the wait.
    pub fn max_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = Some(max_retries);
        self
    }

    /// Sets the longest 429 `Retry-After` slept before a retry. Defaults to 60 seconds; zero raises
    /// at once. The polls of `perform_search` and `wait_for_search` aren't bounded by it, only by
    /// `wait_timeout`.
    pub fn max_retry_wait(mut self, max_retry_wait: Duration) -> Self {
        self.max_retry_wait = Some(max_retry_wait);
        self
    }

    /// Builds the HTTP client from your own [`reqwest::ClientBuilder`] instead of the built-in one.
    ///
    /// The builder supplies the transport (TLS, proxy, connection pooling and any default headers);
    /// the SDK builds it with redirects disabled ([`reqwest::redirect::Policy::none`]), overrides
    /// reqwest's read timeout, sets the URL and headers on every request, and applies its own
    /// per-request timeout. The 30-second body inactivity limit still applies after the response
    /// headers arrive. A client you inject still needs a reqwest TLS feature to call the API:
    /// enable `rustls` or `native-tls`, or disable the `client` feature and depend on a reqwest
    /// with one of its TLS features.
    ///
    /// Available in every build; `reqwest` is re-exported as [`crate::reqwest`].
    pub fn http_client(mut self, builder: reqwest::ClientBuilder) -> Self {
        self.http_client = Some(builder);
        self
    }

    /// Sets the internal transport seam for conformance and internal tests.
    #[cfg(all(test, feature = "client"))]
    pub(crate) fn with_transport(mut self, transport: Arc<dyn Transport>) -> Self {
        self.transport = Some(transport);
        self
    }

    /// Appends text to the `User-Agent`, after a space. It must be printable ASCII: a control
    /// character (CR and LF included) or a non-ASCII character would split or corrupt the header,
    /// so [`ClientBuilder::build`] fails with a configuration error.
    pub fn user_agent_suffix(mut self, user_agent_suffix: &str) -> Self {
        self.user_agent_suffix = Some(user_agent_suffix.to_owned());
        self
    }

    pub(crate) fn with_seams(mut self, seams: Seams) -> Self {
        self.seams = Some(seams);
        self
    }

    /// Creates the client.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Configuration`](crate::ErrorKind::Configuration) for an invalid key, base URL,
    /// environment, zero `request_timeout` or `user_agent_suffix`, or when the `client` feature is
    /// off and no `http_client` was given.
    pub fn build(self) -> Result<Client, Error> {
        let config = make_config(ConfigOptions {
            api_key: &self.api_key,
            environment: self.environment,
            base_url: self.base_url.as_deref(),
            request_timeout: self.request_timeout,
            max_retries: self.max_retries,
            max_retry_wait: self.max_retry_wait,
            user_agent_suffix: self.user_agent_suffix.as_deref(),
        })?;
        let seams = self.seams.unwrap_or_else(Seams::production);
        let transport: Arc<dyn Transport> = match self.transport {
            Some(transport) => transport,
            None => {
                if let Some(builder) = self.http_client {
                    Arc::new(crate::transport::ReqwestTransport::from_builder(
                        builder,
                        seams.body_inactivity_limit,
                    )?)
                } else {
                    #[cfg(feature = "client")]
                    {
                        Arc::new(crate::transport::ReqwestTransport::new(
                            seams.body_inactivity_limit,
                        )?)
                    }
                    #[cfg(not(feature = "client"))]
                    {
                        return Err(Error::configuration(
                            "The built-in client needs the `client` feature; inject one with http_client.",
                        ));
                    }
                }
            }
        };
        Ok(Client {
            inner: Arc::new(Inner {
                config,
                transport,
                seams,
            }),
        })
    }
}

impl fmt::Debug for ClientBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The API key is left out.
        let has_http_client = self.transport.is_some() || self.http_client.is_some();
        f.debug_struct("ClientBuilder")
            .field("environment", &self.environment)
            .field("base_url", &self.base_url)
            .field("request_timeout", &self.request_timeout)
            .field("max_retries", &self.max_retries)
            .field("max_retry_wait", &self.max_retry_wait)
            .field("http_client", &has_http_client)
            .field("user_agent_suffix", &self.user_agent_suffix)
            .finish_non_exhaustive()
    }
}
