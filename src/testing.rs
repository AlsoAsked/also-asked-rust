//! Test helpers: sign a webhook body as AlsoAsked does, to test your own handler.

use jiff::Timestamp;

/// A sample v1.1 webhook body, to sign with [`sign_webhook_for_testing`]: a `search_succeeded`
/// event for a successful live search at depth 3, the exact bytes of the conformance suite's
/// `full-success-depth-3-v1.1.json`.
pub const SAMPLE_WEBHOOK_BODY: &str = r#"{"event_id":"k3N8y7xBDvJMlXgy19pzKr14jGZamoQg","event_type":"search_succeeded","environment":"live","id":"k3N8y7xBDvJMlXgY6JpzKr14jGZamoQg","language":"en","region":"gb","latitude":51.5072,"longitude":-0.1276,"status":"success","deleted":false,"depth":3,"cached":false,"created_at":"2026-12-01T12:00:00+00:00","updated_at":"2026-12-01T12:00:21+00:00","cached_at":null,"queries":[{"term":"When to plant out broad beans?","status":"success","language_fallback":false,"region_fallback":false,"results":[{"question":"When to plant out broad beans?","position":[1],"answer_excerpt":"An answer to the question When to plant out broad beans?","answer_href":"https:\/\/example.com\/broad-beans\/r1","answer_page_title":"When to plant out broad beans? - Example Gardening","ai_overview":true,"ai_overview_hrefs":["https:\/\/example.com\/broad-beans\/r1","https:\/\/example.org\/beans"],"ai_overview_page_titles":["When to plant out broad beans? - Example Gardening","Beans - Example Org"],"results":[{"question":"When can I transplant broad beans?","position":[1,1],"answer_excerpt":"An answer to the question When can I transplant broad beans?","answer_href":"https:\/\/example.com\/broad-beans\/r1-1","answer_page_title":"When can I transplant broad beans? - Example Gardening","ai_overview":false,"ai_overview_hrefs":null,"ai_overview_page_titles":null,"results":[{"question":"Do you get a second crop of broad beans?","position":[1,1,1],"answer_excerpt":"An answer to the question Do you get a second crop of broad beans?","answer_href":"https:\/\/example.com\/broad-beans\/r1-1-1","answer_page_title":"Do you get a second crop of broad beans? - Example Gardening","ai_overview":false,"ai_overview_hrefs":null,"ai_overview_page_titles":null,"results":[]},{"question":"What not to plant with broad beans?","position":[1,1,2],"answer_excerpt":"An answer to the question What not to plant with broad beans?","answer_href":"https:\/\/example.com\/broad-beans\/r1-1-2","answer_page_title":"What not to plant with broad beans? - Example Gardening","ai_overview":false,"ai_overview_hrefs":null,"ai_overview_page_titles":null,"results":[]}]},{"question":"Do broad beans need to be dried before planting?","position":[1,2],"answer_excerpt":"An answer to the question Do broad beans need to be dried before planting?","answer_href":"https:\/\/example.com\/broad-beans\/r1-2","answer_page_title":"Do broad beans need to be dried before planting? - Example Gardening","ai_overview":false,"ai_overview_hrefs":null,"ai_overview_page_titles":null,"results":[]}]},{"question":"How deep do you plant broad beans?","position":[2],"answer_excerpt":"An answer to the question How deep do you plant broad beans?","answer_href":"https:\/\/example.com\/broad-beans\/r2","answer_page_title":"How deep do you plant broad beans? - Example Gardening","ai_overview":false,"ai_overview_hrefs":null,"ai_overview_page_titles":null,"results":[{"question":"Can you plant broad beans too deep?","position":[2,1],"answer_excerpt":"An answer to the question Can you plant broad beans too deep?","answer_href":"https:\/\/example.com\/broad-beans\/r2-1","answer_page_title":"Can you plant broad beans too deep? - Example Gardening","ai_overview":false,"ai_overview_hrefs":null,"ai_overview_page_titles":null,"results":[]}]}]}]}"#;

/// # Examples
///
/// ```no_run
/// use alsoasked::testing::sign_webhook_for_testing;
/// use jiff::Timestamp;
/// let headers = sign_webhook_for_testing(b"{}", "a-test-signing-key", Timestamp::now());
/// # let _ = headers;
/// ```
/// Returns the `X-AlsoAsked-Timestamp` and `X-AlsoAsked-Signature` headers AlsoAsked would send
/// with `raw_body`, signed with `signing_key` at `timestamp`. Use a timestamp more than 300 seconds
/// old to test a stale delivery.
#[must_use]
pub fn sign_webhook_for_testing(
    raw_body: &[u8],
    signing_key: &str,
    timestamp: Timestamp,
) -> http::HeaderMap {
    let timestamp_text = timestamp.as_second().to_string();
    let signature = crate::webhook::signature_hex(raw_body, signing_key, &timestamp_text);
    let mut headers = http::HeaderMap::new();
    if let Ok(value) = http::HeaderValue::from_str(&timestamp_text) {
        headers.insert("X-AlsoAsked-Timestamp", value);
        // Note: the generated timestamp is valid ASCII
        // coverage: unreachable: the generated timestamp and signature are valid ASCII header values
    }
    if let Ok(value) = http::HeaderValue::from_str(&signature) {
        headers.insert("X-AlsoAsked-Signature", value);
        // Note: the generated signature is valid ASCII
        // coverage: unreachable: the generated timestamp and signature are valid ASCII header values
    }
    headers
}
