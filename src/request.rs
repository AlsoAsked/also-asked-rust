//! The search request builders, awaited through `IntoFuture`.

use core::{fmt, pin::Pin, time::Duration};
use std::time::Instant;

use crate::{Client, Coordinates, Error, IdempotencyKey, Language, Region, Search};

/// The future a request builder turns into.
type SearchFuture = Pin<Box<dyn Future<Output = Result<Search, Error>> + Send>>;

macro_rules! search_inputs {
    ($builder:ident) => {
        impl $builder {
            /// Sets the search language. The server uses `en` when it is left out. Pass a
            /// [`Language`] constant, or another code as a string; codes are case-sensitive.
            pub fn language<L: Into<Language>>(mut self, language: L) -> Self {
                self.inputs.language = Some(language.into());
                self
            }

            /// Sets the search region. The server uses `us` when it is left out. Pass a [`Region`]
            /// constant, or another code as a string; codes are case-sensitive.
            pub fn region<R: Into<Region>>(mut self, region: R) -> Self {
                self.inputs.region = Some(region.into());
                self
            }

            /// Sets how many levels of questions to fetch. The server uses 2 when it is left out.
            /// Depth 1 and 2 cost one credit per term, depth 3 four.
            pub fn depth(mut self, depth: i32) -> Self {
                self.inputs.depth = Some(depth);
                self
            }

            /// Fetches new results instead of stored ones when true, which charges every term. The
            /// server uses false when it is left out.
            pub fn fresh(mut self, fresh: bool) -> Self {
                self.inputs.fresh = Some(fresh);
                self
            }

            /// Sends the account's webhooks for this search when true. The server uses true when it
            /// is left out.
            pub fn notify_webhooks(mut self, notify_webhooks: bool) -> Self {
                self.inputs.notify_webhooks = Some(notify_webhooks);
                self
            }

            /// Searches from a latitude and longitude.
            pub fn coordinates(mut self, coordinates: Coordinates) -> Self {
                self.inputs.coordinates = Some(coordinates);
                self
            }

            /// Sends a stored idempotency key instead of the generated one: for your own retries, a
            /// queue redelivery or a cron re-run. A resend must keep the same terms in the same
            /// order; a key reused for a different search fails with
            /// [`ErrorKind::IdempotencyKeyMismatch`](crate::ErrorKind::IdempotencyKeyMismatch).
            pub fn idempotency_key(mut self, idempotency_key: IdempotencyKey) -> Self {
                self.key = idempotency_key;
                self
            }

            /// Returns the idempotency key this request sends: the generated one, or the one set.
            /// Store it before awaiting, because dropping the future loses it.
            #[must_use]
            pub fn key(&self) -> &IdempotencyKey {
                &self.key
            }

            /// Bounds the whole call, including retries, sleeps and body reads. The error then
            /// still carries the idempotency key, which dropping the future would lose: it is
            /// [`ErrorKind::SearchOutcomeUnknown`](crate::ErrorKind::SearchOutcomeUnknown) after an
            /// ambiguous attempt, [`ErrorKind::SearchWaitTimeout`](crate::ErrorKind::SearchWaitTimeout) once
            /// `perform_search` knows the search ID, and
            /// [`ErrorKind::ApiTimeout`](crate::ErrorKind::ApiTimeout) otherwise.
            pub fn deadline(mut self, deadline: Instant) -> Self {
                self.deadline = Some(deadline);
                self
            }
        }
    };
}

/// The terms and inputs a `POST /search` sent, for a safe resend after
/// [`ErrorKind::SearchOutcomeUnknown`](crate::ErrorKind::SearchOutcomeUnknown). Never the headers.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct SearchInputs {
    /// The terms, in the order sent.
    pub terms: Vec<String>,
    /// The `language` input, if set.
    pub language: Option<Language>,
    /// The `region` input, if set.
    pub region: Option<Region>,
    /// The `depth` input, if set.
    pub depth: Option<i32>,
    /// The `fresh` input, if set.
    pub fresh: Option<bool>,
    /// The `notify_webhooks` input, if set.
    pub notify_webhooks: Option<bool>,
    /// The `coordinates` input, if set.
    pub coordinates: Option<Coordinates>,
}

impl SearchInputs {
    pub(crate) const fn from_terms(terms: Vec<String>) -> Self {
        Self {
            terms,
            language: None,
            region: None,
            depth: None,
            fresh: None,
            notify_webhooks: None,
            coordinates: None,
        }
    }
}

/// Performs a search and waits for it, from [`Client::perform_search`]. Set the inputs, then
/// `.await` it.
#[must_use = "a request does nothing until it is awaited"]
pub struct PerformSearchRequest {
    client: Client,
    inputs: SearchInputs,
    key: IdempotencyKey,
    wait_timeout: Option<Duration>,
    deadline: Option<Instant>,
}

impl PerformSearchRequest {
    pub(crate) fn new(client: Client, terms: Vec<String>) -> Self {
        let key = (client.inner.seams.key)();
        Self {
            client,
            inputs: SearchInputs::from_terms(terms),
            key,
            wait_timeout: None,
            deadline: None,
        }
    }

    pub(crate) fn resend(client: Client, inputs: SearchInputs, key: IdempotencyKey) -> Self {
        Self {
            client,
            inputs,
            key,
            wait_timeout: None,
            deadline: None,
        }
    }

    /// Bounds the wait for the search to complete, from the start of the call, including reading
    /// the final body. Defaults to 20 minutes. Once the search ID is known, a wait that runs out
    /// fails with [`ErrorKind::SearchWaitTimeout`](crate::ErrorKind::SearchWaitTimeout); before
    /// that, with the classes of [`PerformSearchRequest::deadline`].
    pub fn wait_timeout(mut self, wait_timeout: Duration) -> Self {
        self.wait_timeout = Some(wait_timeout);
        self
    }
}

search_inputs!(PerformSearchRequest);

impl IntoFuture for PerformSearchRequest {
    type Output = Result<Search, Error>;
    type IntoFuture = SearchFuture;

    /// # Panics
    ///
    /// Outside a Tokio runtime, or in one without the time driver.
    fn into_future(self) -> Self::IntoFuture {
        let Self {
            client,
            inputs,
            key,
            wait_timeout,
            deadline,
        } = self;
        Box::pin(async move {
            crate::search::perform_search(&client.inner, inputs, key, wait_timeout, deadline).await
        })
    }
}

impl fmt::Debug for PerformSearchRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PerformSearchRequest")
            .field("client", &self.client)
            .field("inputs", &self.inputs)
            .field("key", &self.key)
            .field("wait_timeout", &self.wait_timeout)
            .field("deadline", &self.deadline)
            .finish()
    }
}

/// Starts a search without waiting for it, from [`Client::start_search`]. Set the inputs, then
/// `.await` it.
#[must_use = "a request does nothing until it is awaited"]
pub struct StartSearchRequest {
    client: Client,
    inputs: SearchInputs,
    key: IdempotencyKey,
    deadline: Option<Instant>,
}

impl StartSearchRequest {
    pub(crate) fn new(client: Client, terms: Vec<String>) -> Self {
        let key = (client.inner.seams.key)();
        Self {
            client,
            inputs: SearchInputs::from_terms(terms),
            key,
            deadline: None,
        }
    }

    pub(crate) fn resend(client: Client, inputs: SearchInputs, key: IdempotencyKey) -> Self {
        Self {
            client,
            inputs,
            key,
            deadline: None,
        }
    }
}

search_inputs!(StartSearchRequest);

impl IntoFuture for StartSearchRequest {
    type Output = Result<Search, Error>;
    type IntoFuture = SearchFuture;

    /// # Panics
    ///
    /// Outside a Tokio runtime, or in one without the time driver.
    fn into_future(self) -> Self::IntoFuture {
        let Self {
            client,
            inputs,
            key,
            deadline,
        } = self;
        Box::pin(
            async move { crate::search::start_search(&client.inner, inputs, key, deadline).await },
        )
    }
}

impl fmt::Debug for StartSearchRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StartSearchRequest")
            .field("client", &self.client)
            .field("inputs", &self.inputs)
            .field("key", &self.key)
            .field("deadline", &self.deadline)
            .finish()
    }
}

/// Waits for an existing search, from [`Client::wait_for_search`]. Set the options, then `.await`
/// it.
#[must_use = "a request does nothing until it is awaited"]
pub struct WaitForSearchRequest {
    client: Client,
    search_id: String,
    wait_timeout: Option<Duration>,
    deadline: Option<Instant>,
}

impl WaitForSearchRequest {
    pub(crate) fn new(client: Client, search_id: String) -> Self {
        Self {
            client,
            search_id,
            wait_timeout: None,
            deadline: None,
        }
    }

    /// Bounds the wait, from the start of the call, then fails with
    /// [`ErrorKind::SearchWaitTimeout`](crate::ErrorKind::SearchWaitTimeout). Defaults to 20
    /// minutes. It doesn't cap the first `GET`, so zero is valid: the call reads the search once
    /// and returns it if it is complete, or fails at once.
    pub fn wait_timeout(mut self, wait_timeout: Duration) -> Self {
        self.wait_timeout = Some(wait_timeout);
        self
    }

    /// Bounds the whole call, including polls, sleeps and body reads, then fails with
    /// [`ErrorKind::SearchWaitTimeout`](crate::ErrorKind::SearchWaitTimeout).
    pub fn deadline(mut self, deadline: Instant) -> Self {
        self.deadline = Some(deadline);
        self
    }
}

impl IntoFuture for WaitForSearchRequest {
    type Output = Result<Search, Error>;
    type IntoFuture = SearchFuture;

    /// # Panics
    ///
    /// Outside a Tokio runtime, or in one without the time driver.
    fn into_future(self) -> Self::IntoFuture {
        let Self {
            client,
            search_id,
            wait_timeout,
            deadline,
        } = self;
        Box::pin(async move {
            crate::search::wait_for_search(&client.inner, &search_id, wait_timeout, deadline).await
        })
    }
}

impl fmt::Debug for WaitForSearchRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaitForSearchRequest")
            .field("client", &self.client)
            .field("search_id", &self.search_id)
            .field("wait_timeout", &self.wait_timeout)
            .field("deadline", &self.deadline)
            .finish()
    }
}

#[cfg(all(test, feature = "client"))]
mod tests {
    use super::SearchInputs;
    use crate::{Client, Coordinates, IdempotencyKey, Language, Region};

    #[test]
    fn resend_copies_every_input_and_sets_the_key() {
        let client = Client::builder("aa-sandbox-key")
            .build()
            .unwrap_or_else(|error| panic!("client: {error}"));
        let inputs = SearchInputs {
            terms: vec!["one".to_owned(), "two".to_owned()],
            language: Some(Language::FR),
            region: Some(Region::GB),
            depth: Some(3),
            fresh: Some(true),
            notify_webhooks: Some(false),
            coordinates: Some(Coordinates::new(51.5, -0.12)),
        };
        let key: IdempotencyKey = "resend-key"
            .parse()
            .unwrap_or_else(|_| unreachable!("valid key"));
        let request = client.resend(&inputs, key.clone());
        assert_eq!(request.inputs.terms, inputs.terms);
        assert_eq!(request.inputs.language, inputs.language);
        assert_eq!(request.inputs.region, inputs.region);
        assert_eq!(request.inputs.depth, inputs.depth);
        assert_eq!(request.inputs.fresh, inputs.fresh);
        assert_eq!(request.inputs.notify_webhooks, inputs.notify_webhooks);
        assert_eq!(
            request
                .inputs
                .coordinates
                .map(|coordinates| (coordinates.latitude, coordinates.longitude)),
            Some((51.5, -0.12))
        );
        assert_eq!(request.key, key);
        assert!(request.wait_timeout.is_none());
        assert!(request.deadline.is_none());
    }

    #[test]
    fn resend_start_copies_every_input_and_sets_the_key() {
        let client = Client::builder("aa-sandbox-key")
            .build()
            .unwrap_or_else(|error| panic!("client: {error}"));
        let inputs = SearchInputs {
            terms: vec!["one".to_owned(), "two".to_owned()],
            language: Some(Language::FR),
            region: Some(Region::GB),
            depth: Some(3),
            fresh: Some(true),
            notify_webhooks: Some(false),
            coordinates: Some(Coordinates::new(51.5, -0.12)),
        };
        let key: IdempotencyKey = "resend-key"
            .parse()
            .unwrap_or_else(|_| unreachable!("valid key"));
        let request = client.resend_start(&inputs, key.clone());
        assert_eq!(request.inputs.terms, inputs.terms);
        assert_eq!(request.inputs.language, inputs.language);
        assert_eq!(request.inputs.region, inputs.region);
        assert_eq!(request.inputs.depth, inputs.depth);
        assert_eq!(request.inputs.fresh, inputs.fresh);
        assert_eq!(request.inputs.notify_webhooks, inputs.notify_webhooks);
        assert_eq!(
            request
                .inputs
                .coordinates
                .map(|coordinates| (coordinates.latitude, coordinates.longitude)),
            Some((51.5, -0.12))
        );
        assert_eq!(request.key, key);
        assert!(request.deadline.is_none());
    }
}
