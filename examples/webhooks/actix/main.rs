//! The README webhook handler, for actix-web.
//!
//! Run it from `examples/` with `ALSOASKED_API_KEY` and `ALSOASKED_WEBHOOK_SIGNING_KEY` set:
//! `cargo run --bin webhooks-actix`. It listens on 127.0.0.1:${PORT:-3000}.

// snippet:start webhooks_actix helper.verifyWebhook
use actix_web::http::StatusCode;
use actix_web::http::header::HeaderMap as ActixHeaderMap;
use actix_web::web;
use actix_web::{App as ActixApp, HttpRequest, HttpResponse, HttpServer};
use alsoasked::{Client, Environment, ErrorKind, verify_webhook};
use tokio::sync::mpsc;

#[derive(Clone)]
struct App {
    environment: Option<Environment>,
    signing_key: String,
    queue: mpsc::UnboundedSender<String>,
}

fn verify_and_queue(app: &App, headers: &http::HeaderMap, body: &[u8]) -> StatusCode {
    match verify_webhook(body, headers, &app.signing_key) {
        Ok(event) => {
            // One signing key signs live and sandbox: ignore the other environment's events.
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

fn to_http_headers(headers: &ActixHeaderMap) -> http::HeaderMap {
    let mut out = http::HeaderMap::new();
    for (name, value) in headers {
        if let (Ok(name), Ok(value)) = (
            http::HeaderName::from_bytes(name.as_str().as_bytes()),
            http::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            out.append(name, value);
        }
    }
    out
}

async fn webhook(state: web::Data<App>, request: HttpRequest, body: web::Bytes) -> HttpResponse {
    let headers = to_http_headers(request.headers());
    HttpResponse::build(verify_and_queue(&state, &headers, &body)).finish()
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    let (queue, mut jobs) = mpsc::unbounded_channel();
    let app = App {
        environment: Client::from_env()
            .map_err(std::io::Error::other)?
            .environment(),
        signing_key: std::env::var("ALSOASKED_WEBHOOK_SIGNING_KEY")
            .map_err(std::io::Error::other)?,
        queue,
    };
    tokio::spawn(async move {
        while let Some(search_id) = jobs.recv().await {
            println!("Queued search {search_id}");
        }
    });
    let port = std::env::var("PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(3000);
    HttpServer::new(move || {
        ActixApp::new()
            .app_data(web::Data::new(app.clone()))
            // The default payload limit is 256 KB; a large depth-3 search is far bigger.
            .app_data(web::PayloadConfig::new(1 << 30))
            .route("/webhooks/alsoasked", web::post().to(webhook))
    })
    .bind(("127.0.0.1", port))?
    .run()
    .await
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
            verify_and_queue(&app, &http::HeaderMap::new(), body),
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
