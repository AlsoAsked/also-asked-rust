//! The search history iterator.

use core::fmt;
#[cfg(feature = "futures-03")]
use core::future::Future;
#[cfg(feature = "futures-03")]
use core::pin::Pin;
#[cfg(feature = "futures-03")]
use core::task::{Context, Poll};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use crate::client::Inner;
use crate::operations;
use crate::{Client, Error, ErrorKind, SearchSummary};

/// The pager's state across the pages it reads.
struct PagerState {
    next_page: i64,
    count: i64,
    seen: HashSet<String>,
    buffer: VecDeque<SearchSummary>,
    finished: bool,
}

impl PagerState {
    fn new(page: Option<i64>, count: Option<i64>) -> Self {
        Self {
            next_page: page.unwrap_or(1),
            count: count.unwrap_or(crate::defaults::ITERATE_SEARCHES_COUNT),
            seen: HashSet::new(),
            buffer: VecDeque::new(),
            finished: false,
        }
    }
}

#[cfg(feature = "futures-03")]
type PagerFuture =
    Pin<Box<dyn Future<Output = (Result<Option<SearchSummary>, Error>, PagerState)> + Send>>;

impl Default for PagerState {
    fn default() -> Self {
        Self::new(None, None)
    }
}

/// Iterates over the whole search history, from [`Client::iterate_searches`]. Advance it with
/// [`SearchPager::try_next`].
///
/// With the `futures-03` feature it is also a `futures_core::Stream` of `Result<SearchSummary,
/// Error>`.
#[must_use = "a pager does nothing until it is advanced"]
pub struct SearchPager {
    client: Client,
    state: PagerState,
    #[cfg(feature = "futures-03")]
    in_flight: Option<PagerFuture>,
}

impl SearchPager {
    pub(crate) fn new(client: Client, page: Option<i64>, count: Option<i64>) -> Self {
        Self {
            client,
            state: PagerState::new(page, count),
            #[cfg(feature = "futures-03")]
            in_flight: None,
        }
    }

    /// # Examples
    ///
    /// ```no_run
    /// use alsoasked::Client;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), alsoasked::Error> {
    /// let client = Client::from_env()?;
    /// let mut pager = client.iterate_searches(Some(1), Some(100));
    /// while let Some(summary) = pager.try_next().await? {
    ///     println!("{}", summary.id);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    /// Returns the next search, or `None` after the last page.
    ///
    /// # Errors
    ///
    /// Any [`ErrorKind`](crate::ErrorKind) a response or the connection can produce. A rate limit
    /// that lasts longer than `max_retry_wait` fails with
    /// [`ErrorKind::RateLimit`](crate::ErrorKind::RateLimit), whose [`Error::page`] is the page to
    /// resume from.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime, or in one without the time driver.
    pub async fn try_next(&mut self) -> Result<Option<SearchSummary>, Error> {
        #[cfg(feature = "futures-03")]
        if self.in_flight.is_some() {
            let (result, state) = {
                let future = self
                    .in_flight
                    .as_mut()
                    .unwrap_or_else(|| unreachable!("in_flight is checked above"));
                future.as_mut().await
            };
            self.in_flight = None;
            self.state = state;
            return result;
        }

        next_item(&self.client.inner, &mut self.state).await
    }
}

async fn next_item(
    inner: &Arc<Inner>,
    state: &mut PagerState,
) -> Result<Option<SearchSummary>, Error> {
    loop {
        if let Some(item) = state.buffer.pop_front() {
            return Ok(Some(item));
        }
        if state.finished {
            return Ok(None);
        }
        let page_number = state.next_page;
        let result = operations::list_page(inner, Some(page_number), Some(state.count)).await;
        let page = match result {
            Ok(page) => page,
            Err(mut error) => {
                if error.kind() == ErrorKind::RateLimit {
                    error.set_page(page_number);
                }
                return Err(error);
            }
        };
        let wire_len = page.results.len();
        state.next_page = page_number.saturating_add(1);
        if wire_len == 0 {
            state.finished = true;
            continue;
        }
        for summary in page.results {
            if state.seen.insert(summary.id.clone()) {
                state.buffer.push_back(summary);
            }
        }
        if i64::try_from(wire_len).is_ok_and(|length| length < state.count) {
            state.finished = true;
        }
    }
}

#[cfg(feature = "futures-03")]
async fn next_item_owned(
    inner: Arc<Inner>,
    mut state: PagerState,
) -> (Result<Option<SearchSummary>, Error>, PagerState) {
    let result = next_item(&inner, &mut state).await;
    (result, state)
}

impl fmt::Debug for SearchPager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchPager")
            .field("client", &self.client)
            .field("next_page", &self.state.next_page)
            .field("count", &self.state.count)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "futures-03")]
impl futures_core::Stream for SearchPager {
    type Item = Result<SearchSummary, Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.in_flight.is_none() {
            let state = core::mem::take(&mut this.state);
            let inner = this.client.inner.clone();
            this.in_flight = Some(Box::pin(next_item_owned(inner, state)));
        }
        let Some(future) = this.in_flight.as_mut() else {
            return Poll::Ready(None);
        };
        match future.as_mut().poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready((result, state)) => {
                this.in_flight = None;
                this.state = state;
                match result {
                    Ok(Some(item)) => Poll::Ready(Some(Ok(item))),
                    Ok(None) => Poll::Ready(None),
                    Err(error) => Poll::Ready(Some(Err(error))),
                }
            }
        }
    }
}
