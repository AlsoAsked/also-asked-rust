//! The internal HTTP transport and its reqwest implementation.

use core::{fmt, pin::Pin, time::Duration};
use std::error::Error as StdError;
#[cfg(all(test, feature = "client"))]
use std::sync::OnceLock;

use bytes::Bytes;

/// Overrides reqwest's read timeout: far past any practical request timeout, while staying below
/// the duration where tokio's timer arithmetic overflows an `Instant` (as `Duration::MAX` does).
const READ_TIMEOUT: Duration = Duration::from_secs(100 * 365 * 24 * 60 * 60);

/// Sends one HTTP request for the client: the internal transport seam.
///
/// The client sets the absolute URL and every header on each request, and handles retries, so an
/// implementation only moves bytes: TLS, proxies and connection pooling are its business. It must
/// not follow redirects (a redirect-following client sends `X-Api-Key` to the new host), apply
/// `timeout` to the whole attempt (connect, response headers and body), and return a
/// [`std::io::Error`] of kind [`TimedOut`](std::io::ErrorKind::TimedOut) when it runs out. The
/// built-in transport maps `timeout` to reqwest's total request timeout and separately bounds each
/// gap between body bytes after the headers with the body inactivity limit; it also sets reqwest's
/// read timeout so a wait for the response headers can't be cut off early. A body read that
/// stalls should return [`PartialFailure`] with `timed_out` set (or a timeout error). Any other
/// error means no response arrived. A Tokio runtime is still needed.
pub(crate) trait Transport: Send + Sync + fmt::Debug + 'static {
    /// Sends `request` and returns the whole response, its body buffered.
    #[expect(
        clippy::type_complexity,
        reason = "the signature names only std, http and bytes types"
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

/// The reqwest transport: the built-in one, or one built from an injected
/// [`reqwest::ClientBuilder`].
#[derive(Clone, Debug)]
pub(crate) struct ReqwestTransport {
    client: reqwest::Client,
    body_inactivity_limit: Duration,
    #[cfg(all(test, feature = "client"))]
    blocking: bool,
}

impl ReqwestTransport {
    /// Builds the client from a builder, enforcing no redirects and overriding the read timeout.
    fn build(mut builder: reqwest::ClientBuilder) -> Result<reqwest::Client, crate::Error> {
        builder = builder
            .redirect(reqwest::redirect::Policy::none())
            .read_timeout(READ_TIMEOUT);
        builder.build().map_err(|error| {
            crate::Error::configuration(format!("Could not create the HTTP client: {error}"))
        })
    }

    /// Wraps a client builder, enforcing no redirects and overriding the read timeout, and keeping
    /// the body inactivity limit.
    pub(crate) fn from_builder(
        builder: reqwest::ClientBuilder,
        body_inactivity_limit: Duration,
    ) -> Result<Self, crate::Error> {
        Ok(Self {
            client: Self::build(builder)?,
            body_inactivity_limit,
            #[cfg(all(test, feature = "client"))]
            blocking: false,
        })
    }

    /// Builds the built-in transport. A client build failure is a configuration error.
    #[cfg(feature = "client")]
    pub(crate) fn new(body_inactivity_limit: Duration) -> Result<Self, crate::Error> {
        Self::from_builder(reqwest::Client::builder(), body_inactivity_limit)
    }

    /// Wraps a client builder for conformance's socket pass, where requests run on a real-time
    /// runtime while the SDK runs under Tokio paused time.
    #[cfg(all(test, feature = "client"))]
    pub(crate) fn blocking_from_builder(
        builder: reqwest::ClientBuilder,
        body_inactivity_limit: Duration,
    ) -> Result<Self, crate::Error> {
        Ok(Self {
            client: Self::build(builder)?,
            body_inactivity_limit,
            blocking: true,
        })
    }
}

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
        let body_inactivity_limit = self.body_inactivity_limit;
        #[cfg(all(test, feature = "client"))]
        let blocking = self.blocking;
        Box::pin(async move {
            #[cfg(all(test, feature = "client"))]
            if blocking {
                return socket_block_on(execute_reqwest(
                    client,
                    request,
                    timeout,
                    body_inactivity_limit,
                ));
            }
            execute_reqwest(client, request, timeout, body_inactivity_limit).await
        })
    }
}

/// Executes one reqwest request: the attempt timeout covers connect, headers and body, and the
/// body inactivity limit applies only to gaps between body bytes after the headers arrive.
pub(crate) async fn execute_reqwest(
    client: reqwest::Client,
    request: http::Request<Bytes>,
    timeout: Duration,
    body_inactivity_limit: Duration,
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
        match tokio::time::timeout(body_inactivity_limit, response.chunk()).await {
            Ok(Ok(Some(chunk))) => body.extend_from_slice(&chunk),
            Ok(Ok(None)) => break,
            Ok(Err(error)) => {
                let timed_out = error.is_timeout();
                return Err(boxed_error(PartialFailure {
                    status: status.as_u16(),
                    headers,
                    timed_out,
                    cause: Box::new(error),
                }));
            }
            Err(_) => {
                let error =
                    std::io::Error::new(std::io::ErrorKind::TimedOut, "The response body stalled.");
                return Err(boxed_error(PartialFailure {
                    status: status.as_u16(),
                    headers,
                    timed_out: true,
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
#[cfg(all(test, feature = "client"))]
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

#[cfg(all(test, feature = "client"))]
mod tests {
    use super::*;
    use crate::seams::Seams;
    use crate::{Client, ErrorKind};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const ACCOUNT_BODY: &str = r#"{"id":"6G8QgoK9ar0E1pB7Rl0LN5mxljdAvBWb","name":"Example","email":"example@example.com","plan_type":"pro","credits":110,"web_credits":100,"api_credits":10,"credits_reset_at":"2023-02-01T00:00:00+00:00","registered_at":"2023-01-01T00:00:00+00:00"}"#;

    #[expect(
        clippy::panic,
        reason = "test helper failures are reported by panicking"
    )]
    fn serve_once(header_delay: Duration, body_gap: Duration) -> String {
        let listener =
            TcpListener::bind("127.0.0.1:0").unwrap_or_else(|error| panic!("bind: {error}"));
        let address = listener
            .local_addr()
            .unwrap_or_else(|error| panic!("address: {error}"));
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut request = [0_u8; 4096];
            drop(stream.read(&mut request));
            if !header_delay.is_zero() {
                std::thread::sleep(header_delay);
            }
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Request-Id: req_00000000000000000000000000000001\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                ACCOUNT_BODY.len()
            );
            drop(stream.write_all(head.as_bytes()));
            let split = ACCOUNT_BODY.len() / 2;
            let (first, second) = ACCOUNT_BODY.split_at(split);
            drop(stream.write_all(first.as_bytes()));
            drop(stream.flush());
            if !body_gap.is_zero() {
                std::thread::sleep(body_gap);
            }
            drop(stream.write_all(second.as_bytes()));
            drop(stream.flush());
        });
        format!("http://{address}/v1.1")
    }

    #[expect(
        clippy::panic,
        reason = "test helper failures are reported by panicking"
    )]
    fn client_with_body_limit(base_url: &str, limit: Duration) -> Client {
        let mut seams = Seams::production();
        seams.body_inactivity_limit = limit;
        Client::builder("aa-sandbox-key")
            .base_url(base_url)
            .with_seams(seams)
            .http_client(reqwest::Client::builder())
            .max_retries(0)
            .build()
            .unwrap_or_else(|error| panic!("client: {error}"))
    }

    #[tokio::test]
    async fn a_header_wait_longer_than_the_body_inactivity_limit_succeeds() {
        let base_url = serve_once(Duration::from_millis(180), Duration::ZERO);
        let client = client_with_body_limit(&base_url, Duration::from_millis(30));
        let account = client
            .get_account()
            .await
            .unwrap_or_else(|error| panic!("account: {error}"));
        assert_eq!(account.credits, 110);
    }

    #[tokio::test]
    async fn a_body_gap_longer_than_the_inactivity_limit_times_out() {
        let base_url = serve_once(Duration::ZERO, Duration::from_millis(200));
        let client = client_with_body_limit(&base_url, Duration::from_millis(30));
        let Err(error) = client.get_account().await else {
            panic!("the body gap should time out")
        };
        assert_eq!(error.kind(), ErrorKind::ApiTimeout);
        assert_eq!(
            error.request_id(),
            Some("req_00000000000000000000000000000001")
        );
    }
}
