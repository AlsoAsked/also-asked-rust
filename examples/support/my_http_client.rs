// Included by examples/custom_transport.rs, the conformance runner and the sandbox smoke test.
// The including module brings Transport and PartialFailure into scope and `alsoasked` (or crate)
// is the SDK. TLS, proxies and connection pooling belong to reqwest; redirects are off, the
// header phase is bounded by `timeout`, and each body chunk by the inactivity limit.

use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

const BODY_INACTIVITY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub(crate) struct MyHttpClient {
    client: reqwest::Client,
    requests: Arc<AtomicUsize>,
    version: Option<Arc<Mutex<Option<http::Version>>>>,
}

impl MyHttpClient {
    pub(crate) fn new(
        requests: Arc<AtomicUsize>,
        follow_redirects: bool,
        version: Option<Arc<Mutex<Option<http::Version>>>>,
    ) -> Result<Self, reqwest::Error> {
        let client = if follow_redirects {
            reqwest::Client::new()
        } else {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()?
        };
        Ok(Self {
            client,
            requests,
            version,
        })
    }
}

impl Transport for MyHttpClient {
    fn send(
        &self,
        request: http::Request<Bytes>,
        timeout: Duration,
    ) -> std::pin::Pin<
        Box<
            dyn Future<
                    Output = Result<
                        http::Response<Bytes>,
                        Box<dyn std::error::Error + Send + Sync>,
                    >,
                > + Send
                + '_,
        >,
    > {
        Box::pin(async move {
            let run = async {
            self.requests.fetch_add(1, Ordering::Relaxed);
            let (parts, body) = request.into_parts();
            let url = reqwest::Url::parse(&parts.uri.to_string())
                .map_err(|error| -> BoxError { Box::new(error) })?;
            let mut built = reqwest::Request::new(parts.method, url);
            *built.headers_mut() = parts.headers;
            *built.body_mut() = Some(reqwest::Body::from(body));
            let mut response = match tokio::time::timeout(timeout, self.client.execute(built))
                .await
            {
                Ok(Ok(response)) => response,
                Ok(Err(error)) => {
                    let kind = if error.is_timeout() {
                        std::io::ErrorKind::TimedOut
                    } else {
                        std::io::ErrorKind::Other
                    };
                    let error: BoxError = Box::new(std::io::Error::new(kind, error));
                    return Err(error);
                }
                Err(_) => {
                    let error: BoxError = Box::new(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "headers timed out",
                    ));
                    return Err(error);
                }
            };
            let status = response.status();
            let version = response.version();
            if let Some(record) = &self.version
                && let Ok(mut slot) = record.lock()
            {
                *slot = Some(version);
            }
            let headers = response.headers().clone();
            let mut body = Vec::new();
            loop {
                match tokio::time::timeout(BODY_INACTIVITY, response.chunk()).await {
                    Ok(Ok(Some(chunk))) => body.extend_from_slice(&chunk),
                    Ok(Ok(None)) => break,
                    Ok(Err(error)) => {
                        let timed_out = error.is_timeout();
                        let failure: BoxError = Box::new(PartialFailure::new(
                            status.as_u16(),
                            headers,
                            timed_out,
                            Box::new(std::io::Error::other(error)),
                        ));
                        return Err(failure);
                    }
                    Err(_) => {
                        let failure: BoxError = Box::new(PartialFailure::new(
                            status.as_u16(),
                            headers,
                            true,
                            Box::new(std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "body timed out",
                            )),
                        ));
                        return Err(failure);
                    }
                }
            }
            let mut out = http::Response::new(Bytes::from(body));
            *out.status_mut() = status;
            *out.version_mut() = version;
            *out.headers_mut() = headers;
            Ok::<_, BoxError>(out)
            };
            run.await
        })
    }
}
