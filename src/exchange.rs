//! One logical request's state, and the search state shared across its POST and its polls.

use core::time::Duration;
use std::sync::{Arc, Mutex, MutexGuard};

use jiff::Timestamp;

use crate::IdempotencyKey;
use crate::config::Config;
use crate::messages::RequestIdentity;
use crate::models::{ResponseMeta, Search};
use crate::reply::Reply;
use crate::request::SearchInputs;
use crate::retry::Bound;

/// Which operation created a search state, for safe-resend advice.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchKind {
    PerformSearch,
    StartSearch,
}

/// The state one search call keeps across its POST and its wait.
pub(crate) struct SearchState {
    pub key: Option<IdempotencyKey>,
    pub inputs: SearchInputs,
    pub first_sent_at: Timestamp,
    pub async_first: bool,
    pub kind: SearchKind,
    pub search_id: Option<String>,
    pub ambiguous: bool,
    pub replayed: bool,
    pub last_search: Option<Search>,
    pub last_meta: Option<ResponseMeta>,
    pub last_identity: Option<RequestIdentity>,
    pub last_retry_after: Option<Duration>,
}

impl SearchState {
    pub(crate) fn start(
        key: IdempotencyKey,
        inputs: SearchInputs,
        first_sent_at: Timestamp,
        async_first: bool,
        start_search: bool,
    ) -> Self {
        Self {
            key: Some(key),
            inputs,
            first_sent_at,
            async_first,
            kind: if start_search {
                SearchKind::StartSearch
            } else {
                SearchKind::PerformSearch
            },
            search_id: None,
            ambiguous: false,
            replayed: false,
            last_search: None,
            last_meta: None,
            last_identity: None,
            last_retry_after: None,
        }
    }

    pub(crate) fn resume(search_id: &str, first_sent_at: Timestamp) -> Self {
        Self {
            key: None,
            inputs: SearchInputs::from_terms(Vec::new()),
            first_sent_at,
            async_first: false,
            kind: SearchKind::PerformSearch,
            search_id: Some(search_id.to_owned()),
            ambiguous: false,
            replayed: false,
            last_search: None,
            last_meta: None,
            last_identity: None,
            last_retry_after: None,
        }
    }

    pub(crate) fn mark_ambiguous(&mut self) {
        self.ambiguous = true;
    }

    pub(crate) fn is_start_search(&self) -> bool {
        self.kind == SearchKind::StartSearch
    }

    pub(crate) fn remember(&mut self, identity: RequestIdentity) {
        self.last_identity = Some(identity);
    }

    pub(crate) fn remember_response(&mut self, meta: ResponseMeta, identity: RequestIdentity) {
        self.last_meta = Some(meta);
        self.last_identity = Some(identity);
    }

    pub(crate) fn started(
        &mut self,
        search: Search,
        meta: ResponseMeta,
        retry_after: Option<Duration>,
    ) {
        self.search_id = Some(search.id.clone());
        self.last_search = Some(search);
        self.last_meta = Some(meta);
        self.last_retry_after = retry_after;
        self.replayed = self.last_meta.as_ref().is_some_and(|meta| meta.replayed);
    }

    pub(crate) fn polled(
        &mut self,
        search: Search,
        meta: ResponseMeta,
        retry_after: Option<Duration>,
    ) {
        self.last_search = Some(search);
        self.last_meta = Some(meta);
        self.last_retry_after = retry_after;
    }
}

/// Shared access to a search's state.
pub(crate) type SharedSearch = Arc<Mutex<SearchState>>;

/// Locks a shared search state.
pub(crate) fn lock_state(state: &SharedSearch) -> MutexGuard<'_, SearchState> {
    match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// What only a search's POST or poll needs on top of a plain request.
#[derive(Clone)]
pub(crate) struct SearchCall {
    pub state: SharedSearch,
    pub poll: bool,
    /// The budget for 409 responses to a `start_search` POST.
    pub conflict_bound: Option<Bound>,
    /// Whether this is a `perform_search` POST, whose `async` flag is re-checked per attempt.
    pub perform_search_post: bool,
}

/// The bounds of one call.
#[derive(Clone)]
pub(crate) struct CallBounds {
    pub wait: Option<Bound>,
    pub deadline: Option<Bound>,
}

impl CallBounds {
    pub(crate) fn none() -> Self {
        Self {
            wait: None,
            deadline: None,
        }
    }
}

/// The search inputs a `POST /search` serialises on each attempt.
#[derive(Clone)]
pub(crate) struct SearchPayload {
    pub inputs: SearchInputs,
}

/// What a caller asks the transport to send.
#[derive(Clone)]
pub(crate) struct Request {
    pub method: http::Method,
    pub path: String,
    pub query: String,
    pub payload: Option<SearchPayload>,
    pub idempotency_key: Option<IdempotencyKey>,
    pub max_retries: u32,
    pub max_retry_wait: Duration,
    pub bounds: CallBounds,
    pub first_attempt_unbounded: bool,
    pub search: Option<SearchCall>,
}

impl Request {
    fn base(config: &Config, method: http::Method, path: String, query: String) -> Self {
        Self {
            method,
            path,
            query,
            payload: None,
            idempotency_key: None,
            max_retries: config.max_retries,
            max_retry_wait: config.max_retry_wait,
            bounds: CallBounds::none(),
            first_attempt_unbounded: false,
            search: None,
        }
    }

    pub(crate) fn get_account(config: &Config) -> Self {
        Self::base(
            config,
            http::Method::GET,
            "/account".to_owned(),
            String::new(),
        )
    }

    pub(crate) fn list_searches(config: &Config, page: Option<i64>, count: Option<i64>) -> Self {
        let mut query = Vec::new();
        if let Some(page) = page {
            query.push(format!("page={page}"));
        }
        if let Some(count) = count {
            query.push(format!("count={count}"));
        }
        Self::base(
            config,
            http::Method::GET,
            "/search".to_owned(),
            query.join("&"),
        )
    }

    pub(crate) fn get_search(config: &Config, search_id: &str) -> Self {
        Self::base(
            config,
            http::Method::GET,
            format!("/search/{search_id}"),
            String::new(),
        )
    }

    pub(crate) fn delete_search(config: &Config, search_id: &str) -> Self {
        Self::base(
            config,
            http::Method::DELETE,
            format!("/search/{search_id}"),
            String::new(),
        )
    }

    pub(crate) fn search_post(
        config: &Config,
        state: SharedSearch,
        key: &IdempotencyKey,
        inputs: &SearchInputs,
        bounds: CallBounds,
        perform_search_post: bool,
        conflict_bound: Option<Bound>,
    ) -> Self {
        let mut request = Self::base(
            config,
            http::Method::POST,
            "/search".to_owned(),
            String::new(),
        );
        request.payload = Some(SearchPayload {
            inputs: inputs.clone(),
        });
        request.idempotency_key = Some(key.clone());
        request.bounds = bounds;
        request.search = Some(SearchCall {
            state,
            poll: false,
            conflict_bound,
            perform_search_post,
        });
        request
    }

    pub(crate) fn search_poll(
        config: &Config,
        state: SharedSearch,
        search_id: &str,
        key: Option<IdempotencyKey>,
        bounds: CallBounds,
        first_attempt_unbounded: bool,
    ) -> Self {
        let mut request = Self::base(
            config,
            http::Method::GET,
            format!("/search/{search_id}"),
            String::new(),
        );
        request.idempotency_key = key;
        request.bounds = bounds;
        request.first_attempt_unbounded = first_attempt_unbounded;
        request.search = Some(SearchCall {
            state,
            poll: true,
            conflict_bound: None,
            perform_search_post: false,
        });
        request
    }
}

/// The search POST of an exchange whose outcome is unknown: its state and the key it sent.
#[derive(Clone)]
pub(crate) struct PendingPost {
    pub state: SharedSearch,
    pub key: IdempotencyKey,
}

/// The last attempt's result, kept as the cause of an error a bound or the outcome rule raises.
pub(crate) enum LastSent {
    Whole(Box<Reply>),
    Partial { timed_out: bool },
    None { timed_out: bool },
}

/// One logical request's retry state.
pub(crate) struct Exchange {
    pub spec: Request,
    pub request_ids: Vec<String>,
    pub ray_ids: Vec<String>,
    pub attempt_number: u32,
    pub retry_number: u32,
    /// The 429s in a row this request has had, for a poll's backoff.
    pub rate_limit_run: u32,
    pub conflict_attempt: u32,
    pub saw_uncertain_failure: bool,
    pub last_attempt_at: Option<Timestamp>,
    pub last_response_at: Option<Timestamp>,
    pub last_reply: Option<Reply>,
    pub last_sent: Option<LastSent>,
    pub last_timeout: Duration,
}

impl Exchange {
    pub(crate) fn new(spec: Request) -> Self {
        Self {
            spec,
            request_ids: Vec::new(),
            ray_ids: Vec::new(),
            attempt_number: 0,
            retry_number: 0,
            rate_limit_run: 0,
            conflict_attempt: 0,
            saw_uncertain_failure: false,
            last_attempt_at: None,
            last_response_at: None,
            last_reply: None,
            last_sent: None,
            last_timeout: Duration::ZERO,
        }
    }

    pub(crate) fn is_post(&self) -> bool {
        self.spec.method == http::Method::POST
    }

    pub(crate) fn is_poll(&self) -> bool {
        self.spec.search.as_ref().is_some_and(|search| search.poll)
    }

    pub(crate) fn search_state(&self) -> Option<SharedSearch> {
        self.spec.search.as_ref().map(|search| search.state.clone())
    }

    pub(crate) fn search_id(&self) -> Option<String> {
        let state = self.search_state()?;
        lock_state(&state).search_id.clone()
    }

    pub(crate) fn performed_search_id(&self) -> Option<String> {
        if !self.is_poll() {
            return None;
        }
        let state = self.search_state()?;
        let guard = lock_state(&state);
        guard.key.as_ref().and_then(|_| guard.search_id.clone())
    }

    pub(crate) fn ambiguous_post(&self) -> Option<PendingPost> {
        if !self.is_post() {
            return None;
        }
        let state = self.search_state()?;
        let key = self.spec.idempotency_key.clone()?;
        let guard = lock_state(&state);
        if !guard.ambiguous {
            return None;
        }
        drop(guard);
        Some(PendingPost {
            state: state.clone(),
            key,
        })
    }

    pub(crate) fn last_response_is_conflict(&self) -> bool {
        self.last_reply.as_ref().is_some_and(|reply| {
            reply.status == 409
                && reply.typed().error_type.as_deref() == Some("idempotency_key_in_progress")
        })
    }

    pub(crate) fn identity(&self) -> RequestIdentity {
        RequestIdentity {
            request_ids: self.request_ids.clone(),
            ray_ids: self.ray_ids.clone(),
            method: self.spec.method.as_str().to_owned(),
            path: self.spec.path.clone(),
            last_response_at: self.last_response_at,
            last_attempt_at: self.last_attempt_at,
        }
    }

    pub(crate) fn record(&mut self, reply: &Reply) {
        self.rate_limit_run = if reply.status == 429 {
            self.rate_limit_run.saturating_add(1)
        } else {
            0
        };
        if let Some(request_id) = reply.identifier("X-Request-Id") {
            self.request_ids.push(request_id.to_owned());
        }
        if let Some(ray_id) = reply.observed_ray_id() {
            self.ray_ids.push(ray_id);
        }
        self.last_reply = Some(reply.clone());
    }

    pub(crate) fn use_retry(&mut self) -> bool {
        if self.retry_number >= self.spec.max_retries {
            return false;
        }
        self.retry_number = self.retry_number.saturating_add(1);
        true
    }

    pub(crate) fn mark_ambiguous(&mut self) {
        if let Some(state) = self.search_state() {
            lock_state(&state).mark_ambiguous();
        }
    }

    pub(crate) fn snapshot(&self) -> Self {
        Self {
            spec: self.spec.clone(),
            request_ids: self.request_ids.clone(),
            ray_ids: self.ray_ids.clone(),
            attempt_number: self.attempt_number,
            retry_number: self.retry_number,
            rate_limit_run: self.rate_limit_run,
            conflict_attempt: self.conflict_attempt,
            saw_uncertain_failure: self.saw_uncertain_failure,
            last_attempt_at: self.last_attempt_at,
            last_response_at: self.last_response_at,
            last_reply: self.last_reply.clone(),
            last_sent: None,
            last_timeout: self.last_timeout,
        }
    }
}

/// A successful response, its metadata and the exchange that got it.
pub(crate) struct Outcome {
    pub reply: Reply,
    pub meta: ResponseMeta,
    pub exchange: Exchange,
}

/// What one attempt produced.
pub(crate) enum Sent {
    Whole(Reply),
    Partial {
        reply: Reply,
        timed_out: bool,
        cause: Box<dyn std::error::Error + Send + Sync>,
    },
    None {
        timed_out: bool,
        cause: Box<dyn std::error::Error + Send + Sync>,
    },
}
