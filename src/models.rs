//! The response models. Every model is `#[non_exhaustive]`, so new fields are minor releases.

use core::fmt;

use jiff::Timestamp;
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};

use crate::{
    Environment, IdempotencyKey, Language, PlanType, QueryStatus, Region, SearchStatus,
    WebhookEventType, WebhookFormat,
};

/// A search with its queries and results, as `get_search`, `perform_search`, `start_search` and
/// `wait_for_search` return it and as a webhook event carries it.
///
/// A timestamp decodes only from an RFC 3339 date-time with `Z` or an offset, any fraction
/// truncated; any other form counts as missing: `None`, or the Unix epoch where the field isn't
/// an `Option`.
#[non_exhaustive]
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "serde_json::Value")]
#[expect(
    clippy::partial_pub_fields,
    reason = "queries_present records whether the wire queries field was non-null, which the public fields can't express"
)]
pub struct Search {
    /// The search ID: 32 letters and digits.
    pub id: String,
    /// The search language; `None` on a deleted search.
    pub language: Option<Language>,
    /// The search region; `None` on a deleted search.
    pub region: Option<Region>,
    /// The search coordinates, when the search was made with both `latitude` and `longitude`.
    pub coordinates: Option<Coordinates>,
    /// The search status, kept as the server sent it; `None` on a deleted search.
    pub status: Option<SearchStatus>,
    /// Whether the search was deleted from the search history.
    pub deleted: bool,
    /// How many levels of questions the search fetched; `None` on a deleted search.
    pub depth: Option<i32>,
    /// Whether the results came from stored results.
    pub cached: Option<bool>,
    /// When the search was created.
    pub created_at: Timestamp,
    /// When the search last changed; on a deleted search, when it was deleted.
    pub updated_at: Timestamp,
    /// When the stored results were fetched, for a cached search.
    pub cached_at: Option<Timestamp>,
    /// One query per unique term after the server's trimming, which merges terms that become equal;
    /// match them to terms by `Query::term`, not by position. Empty while the search runs and on a
    /// deleted search. Identical terms are refused instead, with
    /// [`ErrorKind::Validation`](crate::ErrorKind::Validation).
    pub queries: Vec<Query>,
    /// The metadata of the response this search came from; `None` on a search parsed from a webhook
    /// event.
    pub meta: Option<ResponseMeta>,
    /// Whether the wire `queries` was non-null, which `is_complete` needs for an unknown status.
    pub(crate) queries_present: bool,
}

impl Search {
    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Search;
    /// # fn main() -> Result<(), serde_json::Error> {
    /// let search: Search = serde_json::from_str(r#"{"id":"x","status":"success"}"#)?;
    /// assert!(search.is_complete());
    /// # Ok(())
    /// # }
    /// ```
    /// Returns whether the search has finished: its status is `success`, `no_results` or `error`,
    /// or a status this SDK version doesn't know arrived with its queries. `queueing`, `pending`,
    /// `running` and `fetching` are never complete, even with queries.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        match self.status.as_ref().map(SearchStatus::as_str) {
            Some("success" | "no_results" | "error") => true,
            Some("queueing" | "pending" | "running" | "fetching") => false,
            _ => self.queries_present,
        }
    }

    /// Returns whether the search was deleted from the search history.
    #[must_use]
    pub fn is_deleted(&self) -> bool {
        self.deleted
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Search;
    /// # fn main() -> Result<(), serde_json::Error> {
    /// let search: Search = serde_json::from_str(r#"{"id":"x"}"#)?;
    /// for result in search.results_depth_first() {
    ///     println!("{}", result.question);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    /// Returns every result of every query in pre-order: each question, then its child questions.
    #[must_use]
    pub fn results_depth_first(&self) -> Vec<&SearchResult> {
        self.queries
            .iter()
            .flat_map(Query::results_depth_first)
            .collect()
    }
}

fn serialize_search_fields<S: SerializeMap>(map: &mut S, search: &Search) -> Result<(), S::Error> {
    map.serialize_entry("id", &search.id)?;
    map.serialize_entry("language", &search.language)?;
    map.serialize_entry("region", &search.region)?;
    if let Some(coordinates) = &search.coordinates {
        map.serialize_entry("latitude", &coordinates.latitude)?;
        map.serialize_entry("longitude", &coordinates.longitude)?;
    }
    map.serialize_entry("status", &search.status)?;
    map.serialize_entry("deleted", &search.deleted)?;
    map.serialize_entry("depth", &search.depth)?;
    map.serialize_entry("cached", &search.cached)?;
    map.serialize_entry("created_at", &search.created_at)?;
    map.serialize_entry("updated_at", &search.updated_at)?;
    map.serialize_entry("cached_at", &search.cached_at)?;
    if search.queries_present || !search.queries.is_empty() {
        map.serialize_entry("queries", &search.queries)?;
    } else {
        map.serialize_entry("queries", &Option::<Vec<Query>>::None)?;
    }
    Ok(())
}

fn serialize_summary_fields<S: SerializeMap>(
    map: &mut S,
    summary: &SearchSummary,
) -> Result<(), S::Error> {
    map.serialize_entry("id", &summary.id)?;
    map.serialize_entry("language", &summary.language)?;
    map.serialize_entry("region", &summary.region)?;
    if let Some(coordinates) = &summary.coordinates {
        map.serialize_entry("latitude", &coordinates.latitude)?;
        map.serialize_entry("longitude", &coordinates.longitude)?;
    }
    map.serialize_entry("status", &summary.status)?;
    map.serialize_entry("deleted", &summary.deleted)?;
    map.serialize_entry("depth", &summary.depth)?;
    map.serialize_entry("cached", &summary.cached)?;
    map.serialize_entry("created_at", &summary.created_at)?;
    map.serialize_entry("updated_at", &summary.updated_at)?;
    map.serialize_entry("cached_at", &summary.cached_at)?;
    map.serialize_entry("terms", &summary.terms)?;
    Ok(())
}

impl Serialize for Search {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        serialize_search_fields(&mut map, self)?;
        map.end()
    }
}

impl Serialize for SearchSummary {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        serialize_summary_fields(&mut map, self)?;
        map.end()
    }
}

impl Serialize for WebhookEvent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        if let Some(event_id) = &self.event_id {
            map.serialize_entry("event_id", event_id)?;
        }
        if let Some(event_type) = &self.event_type {
            map.serialize_entry("event_type", event_type)?;
        }
        if let Some(environment) = &self.environment {
            map.serialize_entry("environment", environment)?;
        }
        serialize_search_fields(&mut map, &self.search)?;
        map.end()
    }
}

/// A search in the search history, without its queries. The API reference calls this schema
/// `Search`.
#[non_exhaustive]
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "serde_json::Value")]
pub struct SearchSummary {
    /// The search ID: 32 letters and digits.
    pub id: String,
    /// The search language; `None` on a deleted search.
    pub language: Option<Language>,
    /// The search region; `None` on a deleted search.
    pub region: Option<Region>,
    /// The search coordinates, when the search was made with both `latitude` and `longitude`.
    pub coordinates: Option<Coordinates>,
    /// The search status, kept as the server sent it; `None` on a deleted search.
    pub status: Option<SearchStatus>,
    /// Whether the search was deleted from the search history.
    pub deleted: bool,
    /// How many levels of questions the search fetched; `None` on a deleted search.
    pub depth: Option<i32>,
    /// Whether the results came from stored results.
    pub cached: Option<bool>,
    /// When the search was created.
    pub created_at: Timestamp,
    /// When the search last changed; on a deleted search, when it was deleted.
    pub updated_at: Timestamp,
    /// When the stored results were fetched, for a cached search.
    pub cached_at: Option<Timestamp>,
    /// The terms, as the server stored them after trimming.
    pub terms: Vec<String>,
}

impl SearchSummary {
    /// Returns whether the search was deleted from the search history.
    #[must_use]
    pub fn is_deleted(&self) -> bool {
        self.deleted
    }
}

/// One page of the search history, newest first.
#[non_exhaustive]
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(try_from = "serde_json::Value")]
pub struct SearchPage {
    /// The searches on this page.
    pub results: Vec<SearchSummary>,
    /// How many searches the search history holds.
    pub total: i64,
    /// The page number, from 1.
    pub page: i64,
    /// The response metadata; `meta.rate_limit` lets a long walk pace itself.
    #[serde(skip)]
    pub meta: ResponseMeta,
}

/// The questions for one term.
#[non_exhaustive]
#[derive(Clone, Debug, Serialize)]
pub struct Query {
    /// The term as the server stored it: whitespace and invisible characters at either end are
    /// removed.
    pub term: String,
    /// The query status, kept as the server sent it; empty when the server sent none, as a v1
    /// webhook body does for a query without results. With `results`, the only signal of why
    /// `results` is empty.
    pub status: QueryStatus,
    /// Whether the server fell back to another language for this term.
    pub language_fallback: Option<bool>,
    /// Whether the server fell back to another region for this term.
    pub region_fallback: Option<bool>,
    /// The top-level questions. Can be empty even when the status is `success`.
    pub results: Vec<SearchResult>,
}

impl Query {
    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::QueryStatus;
    /// let status = QueryStatus::from("success");
    /// # let _ = status;
    /// ```
    /// Returns whether the term was searched successfully. Its `results` can still be empty.
    #[must_use]
    pub fn is_success(&self) -> bool {
        self.status == QueryStatus::SUCCESS
    }

    /// Returns every result in pre-order: each question, then its child questions.
    #[must_use]
    pub fn results_depth_first(&self) -> Vec<&SearchResult> {
        self.results
            .iter()
            .flat_map(SearchResult::subtree_depth_first)
            .collect()
    }
}

/// One question and its child questions. The API reference calls this schema `Result`.
#[non_exhaustive]
#[derive(Clone, Debug, Serialize)]
pub struct SearchResult {
    /// The question Google showed.
    pub question: String,
    /// The question's position in the tree, one index per level.
    pub position: Vec<i32>,
    /// The answer's excerpt, when Google showed one.
    pub answer_excerpt: Option<String>,
    /// The URL of the answer's page.
    pub answer_href: Option<String>,
    /// The title of the answer's page.
    pub answer_page_title: Option<String>,
    /// Whether the answer is an AI overview.
    pub ai_overview: bool,
    /// The URLs an AI overview cites.
    pub ai_overview_hrefs: Vec<String>,
    /// The page titles an AI overview cites.
    pub ai_overview_page_titles: Vec<String>,
    /// The child questions.
    pub results: Vec<SearchResult>,
}

impl SearchResult {
    /// Returns this result's descendants in pre-order, without the result itself.
    #[must_use]
    pub fn results_depth_first(&self) -> Vec<&SearchResult> {
        let mut results = Vec::new();
        for child in &self.results {
            child.push_subtree(&mut results);
        }
        results
    }

    /// Returns this result and its descendants in pre-order.
    pub(crate) fn subtree_depth_first(&self) -> Vec<&SearchResult> {
        let mut results = Vec::new();
        self.push_subtree(&mut results);
        results
    }

    fn push_subtree<'a>(&'a self, results: &mut Vec<&'a SearchResult>) {
        results.push(self);
        for child in &self.results {
            child.push_subtree(results);
        }
    }
}

/// The account the API key belongs to. Its `Debug` form leaves out `email` and `name`.
#[non_exhaustive]
#[derive(Clone, Deserialize, Serialize)]
#[serde(try_from = "serde_json::Value")]
pub struct Account {
    /// The account ID.
    pub id: String,
    /// The account holder's name.
    pub name: String,
    /// The account's email address.
    pub email: String,
    /// The account's plan, kept as the server sent it.
    pub plan_type: PlanType,
    /// The spendable total: `plan_credits` plus `pay_as_you_go_credits`.
    pub credits: i64,
    /// The plan's credits (wire name `web_credits`).
    #[serde(rename = "web_credits")]
    pub plan_credits: i64,
    /// The pay-as-you-go credits (wire name `api_credits`).
    #[serde(rename = "api_credits")]
    pub pay_as_you_go_credits: i64,
    /// When the plan's credits next reset.
    pub credits_reset_at: Timestamp,
    /// When the account was registered.
    pub registered_at: Timestamp,
    /// The response metadata.
    #[serde(skip)]
    pub meta: ResponseMeta,
}

impl fmt::Debug for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Account")
            .field("id", &self.id)
            .field("plan_type", &self.plan_type)
            .field("credits", &self.credits)
            .field("plan_credits", &self.plan_credits)
            .field("pay_as_you_go_credits", &self.pay_as_you_go_credits)
            .field("credits_reset_at", &self.credits_reset_at)
            .field("registered_at", &self.registered_at)
            .field("meta", &self.meta)
            .finish_non_exhaustive()
    }
}

/// A verified webhook event, from [`verify_webhook`](crate::verify_webhook).
#[non_exhaustive]
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "serde_json::Value")]
pub struct WebhookEvent {
    /// The event ID, the same on every retry of one delivery; deduplicate on it.
    pub event_id: Option<String>,
    /// The body's format: always `v1.1`; bodies without an `event_id` (API v1) fail verification.
    pub format: WebhookFormat,
    /// The event type from the signed body (wire `event_type`); `None` when absent. Branch on
    /// `search.status` instead.
    pub event_type: Option<WebhookEventType>,
    /// Live or sandbox, from the signed body; `None` when absent. Ignore an event from the other
    /// environment.
    pub environment: Option<Environment>,
    /// The search, in the same form `get_search` returns, without `meta`.
    pub search: Search,
}

/// A latitude and longitude pair, in degrees. The server checks the ranges.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Coordinates {
    /// Degrees north; negative is south.
    pub latitude: f64,
    /// Degrees east; negative is west.
    pub longitude: f64,
}

impl Coordinates {
    /// Creates a coordinate pair. A search with a value that isn't finite fails with
    /// [`ErrorKind::InvalidArgument`](crate::ErrorKind::InvalidArgument) before anything is sent.
    #[must_use]
    pub const fn new(latitude: f64, longitude: f64) -> Self {
        Self {
            latitude,
            longitude,
        }
    }
}

/// The rate limit from a response's `X-RateLimit-*` headers.
#[non_exhaustive]
#[derive(Clone, Debug, Serialize)]
pub struct RateLimit {
    /// Requests allowed per window.
    pub limit: i64,
    /// Requests left in the window.
    pub remaining: i64,
    /// When the window ends. This isn't a time to retry at.
    pub reset_at: Timestamp,
}

/// One field's problem in a validation error.
#[non_exhaustive]
#[derive(Clone, Debug, Serialize)]
pub struct FieldError {
    /// The wire field name, such as `terms.0`; `None` for a problem with the whole body.
    pub field: Option<String>,
    /// The server's message.
    pub message: String,
}

/// The metadata of the response a value came from. A header that is missing, sent more than once
/// or unusable counts as absent.
#[non_exhaustive]
#[derive(Clone, Debug, Default, Serialize)]
pub struct ResponseMeta {
    /// The `X-Request-Id`; give it to support.
    pub request_id: Option<String>,
    /// The `CF-Ray` ID.
    pub ray_id: Option<String>,
    /// The spendable credits after the request (`X-AlsoAsked-Credits`).
    pub credits: Option<i64>,
    /// The rate limit; `None` when any of its headers is missing.
    pub rate_limit: Option<RateLimit>,
    /// The idempotency key the search was sent with.
    pub idempotency_key: Option<IdempotencyKey>,
    /// Whether the server returned an existing search for the idempotency key instead of creating
    /// one: the `Idempotent-Replayed` header, trimmed, is `true` in any case. False for any other
    /// value and on calls that sent no `POST /search`.
    pub replayed: bool,
}
