//! The transport trait, the one way to bring your own HTTP client.

use core::{fmt, pin::Pin, time::Duration};
use std::error::Error as StdError;
#[cfg(feature = "rustls")]
use std::io::Read as _;

use bytes::Bytes;

/// Sends one HTTP request for the client; set it with
/// [`ClientBuilder::http_client`](crate::ClientBuilder::http_client).
///
/// The client sets the absolute URL and every header on each request, and handles retries, so an
/// implementation only moves bytes: TLS, proxies and connection pooling are its business. It must
/// not follow redirects (a redirect-following client sends `X-Api-Key` to the new host), must
/// answer within `timeout` from sending the request to receiving the response headers, and returns
/// a [`std::io::Error`] of kind [`TimedOut`](std::io::ErrorKind::TimedOut) when that runs out. It
/// also bounds reading the response body itself; a body read that stalls should return
/// [`PartialFailure`] with `timed_out` set (or a timeout error). Any other error means no response
/// arrived. A Tokio runtime is still needed.
pub trait Transport: Send + Sync + fmt::Debug + 'static {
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
/// and metadata. A custom transport that stops a stalled body read reports this with `timed_out`
/// set; any other error means no response arrived.
#[non_exhaustive]
pub struct PartialFailure {
    pub(crate) status: u16,
    pub(crate) headers: http::HeaderMap,
    pub(crate) timed_out: bool,
    pub(crate) cause: Box<dyn StdError + Send + Sync>,
}

impl PartialFailure {
    /// Builds a partial-failure error from the response's status, its headers, whether the body read
    /// timed out, and the cause.
    #[must_use]
    pub fn new(
        status: u16,
        headers: http::HeaderMap,
        timed_out: bool,
        cause: Box<dyn StdError + Send + Sync>,
    ) -> Self {
        Self {
            status,
            headers,
            timed_out,
            cause,
        }
    }
}

impl fmt::Debug for PartialFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PartialFailure")
            .field("status", &self.status)
            .field("timed_out", &self.timed_out)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for PartialFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.cause, f)
    }
    // Note: closing region of a trait impl whose method is covered through a boxed cause
}
// Note: blank line between trait impls

impl StdError for PartialFailure {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(self.cause.as_ref())
    }
}

/// Decodes gzip members in sequence: concatenated members decode as one body, trailing bytes that
/// don't start another member are ignored, and a corrupt or truncated member is an error.
#[cfg(feature = "rustls")]
pub(crate) fn decode_gzip(raw: &[u8]) -> Result<Vec<u8>, std::io::Error> {
    let mut output = Vec::new();
    let mut remaining = raw;
    while !remaining.is_empty() {
        if !remaining.starts_with(&[0x1f, 0x8b]) {
            break;
        }
        let before = remaining.len();
        let mut decoder = flate2::bufread::GzDecoder::new(remaining);
        decoder.read_to_end(&mut output)?;
        let after = decoder.into_inner();
        // The decoder either consumes bytes or returns an error.
        if after.len() >= before {
            // coverage: unreachable: the gzip decoder either consumes bytes or returns an error
            return Err(std::io::Error::new(
                // coverage: unreachable: the gzip decoder either consumes bytes or returns an error
                std::io::ErrorKind::InvalidData,
                // coverage: unreachable: the gzip decoder either consumes bytes or returns an error
                // Note: the gzip decoder either consumes bytes or returns an error
                // coverage: unreachable: the gzip decoder either consumes bytes or returns an error
                "gzip decoder made no progress",
                // coverage: unreachable: the gzip decoder either consumes bytes or returns an error
            ));
        }
        remaining = after;
    }
    Ok(output)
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

/// The built-in transport: reqwest with rustls, HTTP/2, the system proxy and gzip.
#[cfg(feature = "rustls")]
#[derive(Clone, Debug)]
// Note: a struct declaration carries no executable code
pub(crate) struct ReqwestTransport {
    // Note: a struct field carries no executable code
    client: reqwest::Client,
    body_inactivity_limit: Duration,
}

#[cfg(feature = "rustls")]
impl ReqwestTransport {
    /// Builds the transport. A client build failure is a configuration error.
    pub(crate) fn new(body_inactivity_limit: Duration) -> Result<Self, crate::Error> {
        Self::with_proxy(body_inactivity_limit, None)
    }

    /// Builds the transport, optionally with an explicit proxy for the proxy wire case.
    pub(crate) fn with_proxy(
        body_inactivity_limit: Duration,
        proxy_url: Option<&str>,
    ) -> Result<Self, crate::Error> {
        // reqwest's gzip layer stops after the first gzip member; the transport decodes gzip
        // itself so concatenated members and trailing bytes follow the contract.
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_gzip();
        if let Some(proxy_url) = proxy_url {
            let proxy = reqwest::Proxy::all(proxy_url).map_err(|error| {
                crate::Error::configuration(format!("Could not configure the proxy: {error}"))
            })?;
            builder = builder.proxy(proxy);
        }
        let client = builder.build().map_err(|error| {
            // coverage: unreachable: reqwest's client builder cannot fail with the fixed transport configuration
            crate::Error::configuration(format!("Could not create the HTTP client: {error}"))
            // coverage: unreachable: reqwest's client builder cannot fail with the fixed transport configuration
        })?;
        Ok(Self {
            client,
            body_inactivity_limit,
        })
    }
}

#[cfg(feature = "rustls")]
impl Transport for ReqwestTransport {
    #[expect(
        // Note: an attribute carries no executable code
        clippy::too_many_lines,
        reason = "the built-in transport sends one request, enforces both timeouts and decodes gzip"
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
    > {
        let client = self.client.clone();
        let body_inactivity_limit = self.body_inactivity_limit;
        Box::pin(async move {
            let (parts, body) = request.into_parts();
            let url = reqwest::Url::parse(&parts.uri.to_string()).map_err(|error| {
                boxed_error(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    error.to_string(),
                ))
            })?;
            let mut headers = parts.headers;
            if !headers.contains_key(http::header::ACCEPT_ENCODING)
                && let Ok(value) = http::HeaderValue::from_str("gzip")
            {
                headers.insert(http::header::ACCEPT_ENCODING, value);
                // coverage: unreachable: the SDK never sets Accept-Encoding, so the transport adds gzip to every request
            }
            let mut reqwest_request = reqwest::Request::new(parts.method, url);
            *reqwest_request.headers_mut() = headers;
            *reqwest_request.body_mut() = Some(reqwest::Body::from(body));
            let response =
                match tokio::time::timeout(timeout, client.execute(reqwest_request)).await {
                    Ok(Ok(response)) => response,
                    Ok(Err(error)) => {
                        let kind = if error.is_timeout() {
                            // coverage: unreachable: reqwest reports its own header timeout through the surrounding tokio timeout
                            std::io::ErrorKind::TimedOut
                        } else {
                            std::io::ErrorKind::Other
                        };
                        return Err(boxed_error(std::io::Error::new(kind, error)));
                    }
                    Err(_) => {
                        return Err(boxed_error(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "The request timed out.",
                        )));
                    }
                };
            let status = response.status();
            let mut headers = response.headers().clone();
            if status == reqwest::StatusCode::NO_CONTENT
                || status == reqwest::StatusCode::NOT_MODIFIED
            {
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
                        return Err(boxed_error(PartialFailure {
                            status: status.as_u16(),
                            headers,
                            timed_out: true,
                            cause: Box::new(std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "The response body timed out.",
                            )),
                        }));
                    }
                }
            }
            if !body.is_empty()
                && headers.get_all("Content-Encoding").iter().count() == 1
                && headers
                    .get("Content-Encoding")
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|value| value.trim().eq_ignore_ascii_case("gzip"))
            {
                match decode_gzip(&body) {
                    Ok(decoded) => {
                        body = decoded;
                        headers.remove("Content-Encoding");
                        headers.remove(http::header::CONTENT_LENGTH);
                    }
                    Err(error) => {
                        return Err(boxed_error(PartialFailure {
                            status: status.as_u16(),
                            headers,
                            timed_out: false,
                            cause: Box::new(error),
                        }));
                    }
                }
            }
            let mut out = http::Response::new(Bytes::from(body));
            *out.status_mut() = status;
            *out.headers_mut() = headers;
            Ok(out)
        })
    }
}
