//! Property tests for the wire round trips, webhook signing and idempotency keys.

use alsoasked::testing::{SAMPLE_WEBHOOK_BODY, sign_webhook_for_testing};
use alsoasked::{
    Account, ErrorKind, IdempotencyKey, Search, SearchPage, SearchSummary, WebhookEvent,
    verify_webhook,
};
use jiff::Timestamp;
use proptest::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn assert_round_trip<T>(wire: &str)
where
    T: Serialize + DeserializeOwned,
{
    let first: T = serde_json::from_str(wire).unwrap_or_else(|error| panic!("{wire}: {error}"));
    let text = serde_json::to_string(&first).unwrap_or_else(|error| panic!("{error}"));
    let second: T = serde_json::from_str(&text).unwrap_or_else(|error| panic!("{text}: {error}"));
    let first_value = serde_json::to_value(&first).unwrap_or(Value::Null);
    let second_value = serde_json::to_value(&second).unwrap_or(Value::Null);
    assert_eq!(first_value, second_value, "wire: {wire}");
}

fn base_search() -> Value {
    json!({
        "id": "9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba",
        "language": "en",
        "region": "gb",
        "status": "success",
        "deleted": false,
        "depth": 2,
        "cached": true,
        "created_at": "2026-12-01T12:00:00Z",
        "updated_at": "2026-12-01T12:00:01Z",
        "cached_at": null,
        "queries": []
    })
}

proptest! {
    #[test]
    fn search_round_trip(id in "[A-Za-z0-9]{1,32}", status in prop_oneof![Just(None), Just(Some("success")), Just(Some("archived")), Just(Some("pending"))], queries in prop_oneof![Just(None), Just(Some(Vec::<Value>::new())), Just(Some(vec![json!({"term": "a", "results": []})]))], latitude in prop::option::of(-90.0f64..=90.0), longitude in prop::option::of(-180.0f64..=180.0)) {
        let mut value = base_search();
        value["id"] = json!(id);
        value["status"] = status.map_or(Value::Null, |status| json!(status));
        value["queries"] = queries.map_or(Value::Null, Value::Array);
        if let (Some(latitude), Some(longitude)) = (latitude, longitude) {
            value["latitude"] = json!(latitude);
            value["longitude"] = json!(longitude);
        }
        assert_round_trip::<Search>(&value.to_string());
    }

    #[test]
    fn summary_round_trip(id in "[A-Za-z0-9]{1,32}", deleted in any::<bool>(), terms in prop::collection::vec("[a-z ]{1,20}", 0..3)) {
        let value = json!({
            "id": id,
            "language": "en",
            "region": "gb",
            "deleted": deleted,
            "status": "success",
            "created_at": "2026-12-01T12:00:00Z",
            "updated_at": "2026-12-01T12:00:01Z",
            "terms": terms
        });
        assert_round_trip::<SearchSummary>(&value.to_string());
    }

    #[test]
    fn page_and_account_round_trip(id in "[A-Za-z0-9]{1,32}", credits in -1000_i64..100_000, page in -10_i64..100) {
        let summary = json!({"id": id, "status": "success", "terms": []});
        let page_value = json!({"results": [summary], "total": 1, "page": page});
        assert_round_trip::<SearchPage>(&page_value.to_string());
        let account_value = json!({
            "id": id,
            "name": "Example",
            "email": "example@example.com",
            "plan_type": "pro",
            "credits": credits,
            "web_credits": 100,
            "api_credits": 10,
            "credits_reset_at": "2023-02-01T00:00:00+00:00",
            "registered_at": "2023-01-01T00:00:00+00:00"
        });
        assert_round_trip::<Account>(&account_value.to_string());
    }

    #[test]
    fn webhook_round_trip(event_id in "[A-Za-z0-9]{1,32}", environment in prop_oneof![Just("live"), Just("sandbox")], status in prop_oneof![Just("success"), Just("no_results"), Just("error"), Just("archived")]) {
        let mut value: Value = serde_json::from_str(SAMPLE_WEBHOOK_BODY).unwrap_or(Value::Null);
        value["event_id"] = json!(event_id);
        value["environment"] = json!(environment);
        value["status"] = json!(status);
        if status != "success" {
            value["queries"] = Value::Null;
        }
        assert_round_trip::<WebhookEvent>(&value.to_string());
    }

    #[test]
    fn webhook_signature_properties(body in prop::collection::vec(any::<u8>(), 0..512), key in "[A-Za-z0-9]{1,64}") {
        let headers = sign_webhook_for_testing(&body, &key, Timestamp::now());
        if let Err(error) = verify_webhook(&body, &headers, &key) {
            prop_assert_eq!(error.kind(), ErrorKind::WebhookMalformedBody);
        }
        let mut tampered = body.clone();
        tampered.push(b' ');
        let error = verify_webhook(&tampered, &headers, &key);
        prop_assert!(matches!(error.err().map(|error| error.kind()), Some(ErrorKind::WebhookVerification)));
        let stale = Timestamp::now() - jiff::Span::new().seconds(301);
        let stale_headers = sign_webhook_for_testing(&body, &key, stale);
        let error = verify_webhook(&body, &stale_headers, &key);
        prop_assert!(matches!(error.err().map(|error| error.kind()), Some(ErrorKind::WebhookVerification)));
    }

    #[test]
    fn idempotency_key_round_trip(key in "[A-Za-z0-9._-]{1,64}") {
        let parsed: IdempotencyKey = key.parse().unwrap_or_else(|_| panic!("valid key"));
        prop_assert_eq!(parsed.as_str(), key.as_str());
        let rendered = parsed.to_string();
        prop_assert_eq!(rendered.as_str(), key.as_str());
    }
}
