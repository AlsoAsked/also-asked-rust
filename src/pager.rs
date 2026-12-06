//! The search history iterator.

use core::fmt;

use crate::{Client, Error, SearchSummary};

/// Iterates over the whole search history, from [`Client::iterate_searches`]. Advance it with
/// [`SearchPager::try_next`].
///
/// With the `futures-03` feature it is also a `futures_core::Stream` of `Result<SearchSummary,
/// Error>`.
#[must_use = "a pager does nothing until it is advanced"]
pub struct SearchPager {
    client: Client,
    page: Option<i64>,
    count: Option<i64>,
}

impl SearchPager {
    pub(crate) const fn new(client: Client, page: Option<i64>, count: Option<i64>) -> Self {
        Self {
            client,
            page,
            count,
        }
    }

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
        unimplemented!()
    }
}

impl fmt::Debug for SearchPager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchPager")
            .field("client", &self.client)
            .field("page", &self.page)
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "futures-03")]
impl futures_core::Stream for SearchPager {
    type Item = Result<SearchSummary, Error>;

    fn poll_next(
        self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<Option<Self::Item>> {
        let _ = (self, cx);
        unimplemented!()
    }
}
