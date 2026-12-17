//! Test your own code with an injected reqwest client and a signed webhook.
//!
//! Run it with `cargo run --example testing`.

// snippet:start testing option.httpClient helper.verifyWebhook helper.signWebhookForTesting helper.sampleWebhookBody
use std::io::{Read, Write};
use std::net::TcpListener;

use alsoasked::testing::{SAMPLE_WEBHOOK_BODY, sign_webhook_for_testing};
use alsoasked::{Client, ErrorKind, verify_webhook};
use jiff::Timestamp;

const ACCOUNT_BODY: &str = r#"{"id":"6G8QgoK9ar0E1pB7Rl0LN5mxljdAvBWb","name":"Example","email":"example@example.com","plan_type":"pro","credits":110,"web_credits":100,"api_credits":10,"credits_reset_at":"2023-02-01T00:00:00+00:00","registered_at":"2023-01-01T00:00:00+00:00"}"#;

fn serve_account() -> std::io::Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut request = [0_u8; 4096];
            drop(stream.read(&mut request));
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                ACCOUNT_BODY.len()
            );
            drop(stream.write_all(headers.as_bytes()));
            drop(stream.write_all(ACCOUNT_BODY.as_bytes()));
            drop(stream.flush());
        }
    });
    Ok(format!("http://{address}/v1.1"))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let base_url = serve_account()?;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let client = Client::builder("aa-sandbox-0000000000000000")
        .base_url(&base_url)
        .http_client(http)
        .build()?;
    println!("Credits: {}", client.get_account().await?.credits);

    let signing_key = "0".repeat(96);
    let body = SAMPLE_WEBHOOK_BODY.as_bytes();
    let tampered = [body, b" "].concat();
    let now = Timestamp::now();
    let stale = Timestamp::now() - jiff::Span::new().seconds(301);

    for (label, sent, at) in [
        ("valid", body.to_vec(), now),
        ("tampered", tampered, now),
        ("stale", body.to_vec(), stale),
    ] {
        let headers = sign_webhook_for_testing(body, &signing_key, at);
        match verify_webhook(&sent, &headers, &signing_key) {
            Ok(event) => println!(
                "{label}: {} from {}",
                event.event_id.as_deref().unwrap_or("none"),
                event.environment.as_ref().map_or("unknown", |e| e.as_str())
            ),
            Err(error) if error.kind() == ErrorKind::WebhookVerification => {
                println!("{label}: WebhookVerificationError");
            }
            Err(error) => return Err(error.into()),
        }
    }
    // The other environment's event is authentic but not for this handler.
    let other = sign_webhook_for_testing(body, &signing_key, now);
    if let Ok(event) = verify_webhook(body, &other, &signing_key)
        && event.environment != Some(alsoasked::Environment::SANDBOX)
    {
        println!("other environment: ignored");
    }
    Ok(())
}
// snippet:end
