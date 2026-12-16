//! The README webhook handler, for axum.
//!
//! Run it from `examples/` with `ALSOASKED_API_KEY` and `ALSOASKED_WEBHOOK_SIGNING_KEY` set: `cargo
//! run --bin webhooks-axum`. It listens on 127.0.0.1:3000.

// snippet:start webhooks_axum helper.verifyWebhook
use alsoasked::{Client, Environment, ErrorKind, verify_webhook};
use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use tokio::sync::mpsc;

#[derive(Clone)]
struct App {
    environment: Option<Environment>,
    signing_key: String,
    queue: mpsc::UnboundedSender<String>,
}

fn verify_and_queue(app: &App, headers: &HeaderMap, body: &[u8]) -> StatusCode {
    match verify_webhook(body, headers, &app.signing_key) {
        Ok(event) => {
            // One signing key signs live and sandbox: ignore the other environment's events.
            // A v1 body has no environment; accept it only for a search ID this app made.
            if let Some(event_environment) = event.environment
                && app
                    .environment
                    .as_ref()
                    .is_some_and(|ours| event_environment != *ours)
            {
                return StatusCode::OK;
            }
            // Queue the search ID and answer at once; the job deduplicates on event.event_id.
            match app.queue.send(event.search.id) {
                Ok(()) => StatusCode::OK,
                Err(_) => StatusCode::SERVICE_UNAVAILABLE,
            }
        }
        Err(error) => match error.kind() {
            ErrorKind::WebhookVerification => StatusCode::UNAUTHORIZED,
            ErrorKind::WebhookMalformedBody => {
                eprintln!("ignoring a malformed webhook body: {error}");
                StatusCode::OK
            }
            ErrorKind::WebhookBodyTooLarge => {
                eprintln!("webhook body too large: {error}");
                StatusCode::PAYLOAD_TOO_LARGE
            }
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        },
    }
}

async fn webhook(State(app): State<App>, headers: HeaderMap, body: Bytes) -> StatusCode {
    verify_and_queue(&app, &headers, &body)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (queue, mut jobs) = mpsc::unbounded_channel();
    let app = App {
        environment: Client::from_env()?.environment(),
        signing_key: std::env::var("ALSOASKED_WEBHOOK_SIGNING_KEY")?,
        queue,
    };
    tokio::spawn(async move {
        while let Some(search_id) = jobs.recv().await {
            println!("Queued search {search_id}");
        }
    });
    // axum's default body limit is 2 MB; a large depth-3 search is far bigger.
    let router = Router::new()
        .route("/webhooks/alsoasked", post(webhook))
        .layer(DefaultBodyLimit::max(1 << 30))
        .with_state(app);
    let port = std::env::var("PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(3000);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    axum::serve(listener, router).await?;
    Ok(())
}
// snippet:end

#[cfg(test)]
mod tests {
    use super::*;
    use alsoasked::testing::{SAMPLE_WEBHOOK_BODY, sign_webhook_for_testing};
    use jiff::Timestamp;

    fn state() -> (App, mpsc::UnboundedReceiver<String>) {
        let (queue, jobs) = mpsc::unbounded_channel();
        (
            App {
                environment: Some(Environment::LIVE),
                signing_key: "0".repeat(96),
                queue,
            },
            jobs,
        )
    }

    #[test]
    fn handler_checks_deliveries() {
        let (app, mut jobs) = state();
        let body = SAMPLE_WEBHOOK_BODY.as_bytes();
        let now = Timestamp::now();
        let headers = sign_webhook_for_testing(body, &app.signing_key, now);
        assert_eq!(verify_and_queue(&app, &headers, body), StatusCode::OK);
        assert!(matches!(jobs.try_recv(), Ok(id) if id == "k3N8y7xBDvJMlXgY6JpzKr14jGZamoQg"));

        let mut tampered = body.to_vec();
        tampered.push(b' ');
        assert_eq!(
            verify_and_queue(&app, &headers, &tampered),
            StatusCode::UNAUTHORIZED
        );
        let stale =
            sign_webhook_for_testing(body, &app.signing_key, now - jiff::Span::new().seconds(301));
        assert_eq!(
            verify_and_queue(&app, &stale, body),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            verify_and_queue(&app, &HeaderMap::new(), body),
            StatusCode::UNAUTHORIZED
        );
        let empty_headers = sign_webhook_for_testing(b"", &app.signing_key, now);
        assert_eq!(verify_and_queue(&app, &empty_headers, b""), StatusCode::OK);
        let (sandbox, mut sandbox_jobs) = state();
        let sandbox_app = App {
            environment: Some(Environment::SANDBOX),
            ..sandbox
        };
        assert_eq!(
            verify_and_queue(&sandbox_app, &headers, body),
            StatusCode::OK
        );
        assert!(sandbox_jobs.try_recv().is_err());
        assert!(jobs.try_recv().is_err());
    }
}
