//! The transport trait, the one way to bring your own HTTP client.

use core::{fmt, pin::Pin, time::Duration};
use std::error::Error as StdError;

use bytes::Bytes;

/// Sends one HTTP request for the client; set it with
/// [`ClientBuilder::http_client`](crate::ClientBuilder::http_client).
///
/// The client sets the absolute URL and every header on each request, and handles retries, so an
/// implementation only moves bytes: TLS, proxies and connection pooling are its business. It must
/// not follow redirects (a redirect-following client sends `X-Api-Key` to the new host), must
/// answer within `timeout` from sending the request to receiving the response headers, and returns
/// a [`std::io::Error`] of kind [`TimedOut`](std::io::ErrorKind::TimedOut) when that runs out. Any
/// other error means no response arrived. A Tokio runtime is still needed.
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
