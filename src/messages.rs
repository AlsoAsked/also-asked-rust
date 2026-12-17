//! Error message text: each error's own wording, request-ID sentence and safe-resend advice.

use jiff::Timestamp;

use crate::defaults::{IDEMPOTENCY_KEY_CLAIM_TIMEOUT, IDEMPOTENCY_KEY_RETENTION};
use crate::reply::message_time;

/// The facts that identify the request an error belongs to.
#[derive(Clone)]
pub(crate) struct RequestIdentity {
    pub request_ids: Vec<String>,
    pub ray_ids: Vec<String>,
    pub method: String,
    pub path: String,
    pub last_response_at: Option<Timestamp>,
    pub last_attempt_at: Option<Timestamp>,
}

/// The safe-resend call, in this SDK's spelling, for the call that sent the POST.
pub(crate) fn safe_resend_call(key: &str, start_search: bool) -> String {
    let method = if start_search {
        "resend_start"
    } else {
        "resend"
    };
    let operation = if start_search {
        "start_search"
    } else {
        "perform_search"
    };
    format!(
        "client.{method}(inputs, key) to repeat {operation}, with error.search_inputs() and error.idempotency_key() (key \"{key}\")"
    )
}

/// The call that keeps waiting, in this SDK's spelling.
pub(crate) fn wait_for_search_call(search_id: &str) -> String {
    format!("wait_for_search(\"{search_id}\")")
}

/// The request's identity sentence, beginning with a space.
pub(crate) fn request_suffix(identity: &RequestIdentity) -> String {
    let where_ = format!("{} {}", identity.method, identity.path);
    if !identity.request_ids.is_empty() {
        return format!(" Request IDs: {}.", identity.request_ids.join(", "));
    }
    let last_response_at = identity.last_response_at.or(identity.last_attempt_at);
    if let Some(ray_id) = identity.ray_ids.last() {
        let when = last_response_at.map_or_else(String::new, message_time);
        return format!(" No request ID; Ray ID {ray_id}, last response at {when}, {where_}.");
    }
    if let Some(at) = identity.last_response_at {
        return format!(
            " No request ID; last response at {}, {where_}.",
            message_time(at)
        );
    }
    if let Some(at) = identity.last_attempt_at {
        return format!(
            " No response; last attempt sent at {}, {where_}.",
            message_time(at)
        );
    }
    format!(" No request was sent, {where_}.")
}

/// The sentence an error of `perform_search` gets once the search exists.
pub(crate) fn search_known_suffix(search_id: Option<&str>) -> String {
    match search_id {
        None => String::new(),
        Some(search_id) => format!(
            " Search {search_id} was created. To keep waiting for it, call {}; don't perform it again.",
            wait_for_search_call(search_id)
        ),
    }
}

fn attempts_phrase(attempts: u32) -> String {
    if attempts == 1 {
        "1 attempt".to_owned()
    } else {
        format!("{attempts} attempts")
    }
}

/// The instant 24 hours after a search's first attempt.
pub(crate) fn retry_before(first_sent_at: Timestamp) -> Timestamp {
    first_sent_at
        .checked_add(IDEMPOTENCY_KEY_RETENTION)
        .unwrap_or(first_sent_at)
}

/// The outcome-unknown message with the safe-resend instruction.
pub(crate) fn outcome_unknown_message(
    key: &str,
    first_sent_at: Timestamp,
    conflict: bool,
    attempts: u32,
    start_search: bool,
    identity: &RequestIdentity,
) -> String {
    let retry_before = message_time(retry_before(first_sent_at));
    let lead = format!(
        "No usable response from POST /search after {}",
        attempts_phrase(attempts)
    );
    let detail = if conflict {
        format!(
            ": another request is still using the idempotency key. The search may have been created and charged. The key becomes usable again within {} minutes.",
            IDEMPOTENCY_KEY_CLAIM_TIMEOUT.as_secs() / 60
        )
    } else {
        ". The search may have been created and charged.".to_owned()
    };
    let ask = if conflict {
        "To get the search without paying twice, call"
    } else {
        "To get it without paying twice, call"
    };
    format!(
        "{lead}{detail} {ask} {} again before {retry_before}, with the same terms in the same order and the same options.{}",
        safe_resend_call(key, start_search),
        request_suffix(identity)
    )
}

/// The message of a call whose time limit passed before a response arrived.
pub(crate) fn deadline_message(identity: &RequestIdentity) -> String {
    format!(
        "The call's time limit passed before a response arrived.{}",
        request_suffix(identity)
    )
}

/// The message of an attempt that got no whole response.
pub(crate) fn connection_message(
    timed_out: bool,
    identity: &RequestIdentity,
    search_id: Option<&str>,
) -> String {
    let lead = if timed_out {
        "The request timed out."
    } else {
        "No response from the AlsoAsked API."
    };
    format!(
        "{lead}{}{}",
        search_known_suffix(search_id),
        request_suffix(identity)
    )
}

/// The message of a 3xx response, which the SDK never follows.
pub(crate) fn redirect_message(
    location: Option<&str>,
    identity: &RequestIdentity,
    search_id: Option<&str>,
) -> String {
    let lead = match location {
        None => {
            "The API redirected without a Location header; redirects are never followed.".to_owned()
        }
        Some(location) => {
            format!("The API redirected to {location}; redirects are never followed.")
        }
    };
    format!(
        "{lead}{}{}",
        search_known_suffix(search_id),
        request_suffix(identity)
    )
}

/// The message of a wait that outlived its bound.
pub(crate) fn wait_timeout_message(search_id: &str, identity: Option<&RequestIdentity>) -> String {
    let lead = format!(
        "Search {search_id} is still running. Call {} to keep waiting; don't perform it again.",
        wait_for_search_call(search_id)
    );
    match identity {
        Some(identity) => format!("{lead}{}", request_suffix(identity)),
        None => lead,
    }
}

/// The message of a search that was deleted.
pub(crate) fn deleted_message(
    search_id: &str,
    identity: Option<&RequestIdentity>,
    while_waiting: bool,
) -> String {
    let text = if while_waiting {
        format!(
            "Search {search_id} was deleted while waiting for it. Perform a new search to get results."
        )
    } else {
        format!("Search {search_id} was deleted. Perform a new search with a new idempotency_key.")
    };
    match identity {
        Some(identity) => format!("{text}{}", request_suffix(identity)),
        None => text,
    }
}

/// The message of a response whose body doesn't decode, or of a redirect.
pub(crate) fn decode_failure_message(
    status: u16,
    identity: &RequestIdentity,
    resend_key: Option<&str>,
    start_search: bool,
    encoding: Option<&str>,
    search_id: Option<&str>,
) -> String {
    let body = match encoding {
        None => "a body that doesn't decode".to_owned(),
        Some(encoding) => {
            format!("a body with Content-Encoding {encoding}, which can't be decoded")
        }
    };
    match resend_key {
        Some(key) => format!(
            "POST /search returned {status} with {body}, after an attempt whose outcome was unknown. The search may have been created and charged. To get it without paying twice, call {} again within 24 hours of the first attempt, with the same terms in the same order and the same options.{}",
            safe_resend_call(key, start_search),
            request_suffix(identity)
        ),
        None => format!(
            "The AlsoAsked API returned HTTP {status} with {body}.{}{}",
            search_known_suffix(search_id),
            request_suffix(identity)
        ),
    }
}
