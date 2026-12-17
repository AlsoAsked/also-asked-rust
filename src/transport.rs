//! The internal HTTP transport and its reqwest implementation.

use core::{fmt, pin::Pin, time::Duration};
use std::error::Error as StdError;
#[cfg(all(test, feature = "rustls"))]
use std::sync::OnceLock;

use bytes::Bytes;

/// Sends one HTTP request for the client: the internal transport seam.
///
/// The client sets the absolute URL and every header on each request, and handles retries, so an
/// implementation only moves bytes: TLS, proxies and connection pooling are its business. It must
/// not follow redirects (a redirect-following client sends `X-Api-Key` to the new host), apply
/// `timeout` to the attempt as its HTTP stack allows, and return a [`std::io::Error`] of kind
/// [`TimedOut`](std::io::ErrorKind::TimedOut) when it runs out. The built-in transport maps it to
/// reqwest's total request timeout (connect, headers and body); a test transport may apply it to
/// the headers or the whole attempt. A body read that stalls should return [`PartialFailure`] with
/// `timed_out` set (or a timeout error). Any other error means no response arrived. A Tokio runtime
/// is still needed.
pub(crate) trait Transport: Send + Sync + fmt::Debug + 'static {
    /// Sends `request` and returns the whole response, its body buffered.
    #[expect(
        clippy::type_complexity,
        reason = "the signature names only std, http and bytes types (plan section 3)"
    )]
    fn send(
        &self,
        request: http::Request<Bytes>,
        timeout: Duration,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<http::Response<Bytes>, Box<dyn StdError + Send + Sync>>>
                + Send
                + '_,
        >,
    >;
}

/// A transport error for a response whose headers arrived but whose body couldn't be read whole.
///
/// Return it from [`Transport::send`] as the error, so the SDK keeps the response's status, headers
/// and metadata. A transport that stops a stalled body read reports this with `timed_out` set; any
/// other error means no response arrived.
#[derive(Debug)]
pub(crate) struct PartialFailure {
    pub(crate) status: u16,
    pub(crate) headers: http::HeaderMap,
    pub(crate) timed_out: bool,
    pub(crate) cause: Box<dyn StdError + Send + Sync>,
}

impl fmt::Display for PartialFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.cause, f)
    }
}

impl StdError for PartialFailure {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(self.cause.as_ref())
    }
}

#[cfg(feature = "rustls")]
fn boxed_error<E: StdError + Send + Sync + 'static>(error: E) -> Box<dyn StdError + Send + Sync> {
    Box::new(error)
}

/// Whether a transport error is the timeout of this attempt.
pub(crate) fn is_timeout(error: &(dyn StdError + 'static)) -> bool {
    let mut current: Option<&(dyn StdError + 'static)> = Some(error);
    while let Some(error) = current {
        if let Some(io) = error.downcast_ref::<std::io::Error>()
            && io.kind() == std::io::ErrorKind::TimedOut
        {
            return true;
        }
        current = error.source();
    }
    false
}

/// The reqwest transport: the built-in one, or an injected [`reqwest::Client`].
#[cfg(feature = "rustls")]
#[derive(Clone, Debug)]
pub(crate) struct ReqwestTransport {
    client: reqwest::Client,
    #[cfg(test)]
    blocking: bool,
}

#[cfg(feature = "rustls")]
impl ReqwestTransport {
    /// Wraps an injected reqwest client without changing its redirects or timeouts.
    pub(crate) fn from_client(client: reqwest::Client) -> Self {
        Self {
            client,
            #[cfg(test)]
            blocking: false,
        }
    }

    /// Wraps an injected reqwest client for conformance's socket pass, where requests run on a
    /// real-time runtime while the SDK runs under Tokio paused time.
    #[cfg(test)]
    pub(crate) fn blocking(client: reqwest::Client) -> Self {
        Self {
            client,
            blocking: true,
        }
    }

    /// Builds the built-in transport. A client build failure is a configuration error.
    pub(crate) fn new(body_inactivity_limit: Duration) -> Result<Self, crate::Error> {
        Self::with_proxy(body_inactivity_limit, None)
    }

    /// Builds the built-in transport, optionally with an explicit proxy for the proxy wire case.
    pub(crate) fn with_proxy(
        body_inactivity_limit: Duration,
        proxy_url: Option<&str>,
    ) -> Result<Self, crate::Error> {
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .read_timeout(body_inactivity_limit);
        if let Some(proxy_url) = proxy_url {
            let proxy = reqwest::Proxy::all(proxy_url).map_err(|error| {
                crate::Error::configuration(format!("Could not configure the proxy: {error}"))
            })?;
            builder = builder.proxy(proxy);
        }
        let client = builder.build().map_err(|error| {
            crate::Error::configuration(format!("Could not create the HTTP client: {error}"))
        })?;
        Ok(Self::from_client(client))
    }
}

#[cfg(feature = "rustls")]
impl Transport for ReqwestTransport {
    fn send(
        &self,
        request: http::Request<Bytes>,
        timeout: Duration,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<http::Response<Bytes>, Box<dyn StdError + Send + Sync>>>
                + Send
                + '_,
        >,
    > {
        let client = self.client.clone();
        #[cfg(test)]
        let blocking = self.blocking;
        Box::pin(async move {
            #[cfg(test)]
            if blocking {
                return socket_block_on(execute_reqwest(client, request, timeout));
            }
            execute_reqwest(client, request, timeout).await
        })
    }
}

/// Executes one reqwest request, applying the attempt timeout per request.
#[cfg(feature = "rustls")]
pub(crate) async fn execute_reqwest(
    client: reqwest::Client,
    request: http::Request<Bytes>,
    timeout: Duration,
) -> Result<http::Response<Bytes>, Box<dyn StdError + Send + Sync>> {
    let (parts, body) = request.into_parts();
    let url = reqwest::Url::parse(&parts.uri.to_string()).map_err(|error| {
        boxed_error(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            error.to_string(),
        ))
    })?;
    let headers = parts.headers;
    let mut reqwest_request = reqwest::Request::new(parts.method, url);
    *reqwest_request.headers_mut() = headers;
    *reqwest_request.body_mut() = Some(reqwest::Body::from(body));
    *reqwest_request.timeout_mut() = Some(timeout);
    let response = match client.execute(reqwest_request).await {
        Ok(response) => response,
        Err(error) => {
            let kind = if error.is_timeout() {
                std::io::ErrorKind::TimedOut
            } else {
                std::io::ErrorKind::Other
            };
            return Err(boxed_error(std::io::Error::new(kind, error)));
        }
    };
    let status = response.status();
    let headers = response.headers().clone();
    if status == reqwest::StatusCode::NO_CONTENT || status == reqwest::StatusCode::NOT_MODIFIED {
        let mut out = http::Response::new(Bytes::new());
        *out.status_mut() = status;
        *out.headers_mut() = headers;
        return Ok(out);
    }
    let mut response = response;
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            Ok(None) => break,
            Err(error) => {
                let timed_out = error.is_timeout();
                return Err(boxed_error(PartialFailure {
                    status: status.as_u16(),
                    headers,
                    timed_out,
                    cause: Box::new(error),
                }));
            }
        }
    }
    let mut out = http::Response::new(Bytes::from(body));
    *out.status_mut() = status;
    *out.headers_mut() = headers;
    Ok(out)
}

/// Runs a future on a real-time runtime, blocking the caller: conformance only.
#[cfg(all(test, feature = "rustls"))]
#[expect(
    clippy::expect_used,
    reason = "the conformance socket runtime and its worker are infallible"
)]
pub(crate) fn socket_block_on<F>(future: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    let runtime = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("alsoasked-socket")
            .build()
            .expect("the conformance socket runtime")
    });
    std::thread::spawn(move || runtime.block_on(future))
        .join()
        .expect("the conformance socket worker")
}
