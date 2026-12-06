//! Idempotency keys.

use core::{fmt, str::FromStr};

use crate::Error;

/// The idempotency key of one attempt at a search.
///
/// Every `POST /search` sends one. Store it with the job before the call, and pass the same key
/// with the same terms in the same order to get the search back without paying twice: a resend
/// within 24 hours returns the search the key created. A key reused for a different search fails
/// with [`ErrorKind::IdempotencyKeyMismatch`](crate::ErrorKind::IdempotencyKeyMismatch).
///
/// Create one with [`Client::new_idempotency_key`](crate::Client::new_idempotency_key), or parse a
/// stored one with [`str::parse`]: 1 to 255 visible ASCII characters, without a space, `"`, `,` or
/// `\`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    /// Generates a random UUID v4 from the operating system's random number generator.
    pub(crate) fn generate() -> Self {
        unimplemented!()
    }

    /// Returns the key as sent in the `Idempotency-Key` header.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for IdempotencyKey {
    type Err = Error;

    fn from_str(key: &str) -> Result<Self, Self::Err> {
        let _ = key;
        unimplemented!()
    }
}

impl fmt::Debug for IdempotencyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("IdempotencyKey").field(&self.0).finish()
    }
}

impl fmt::Display for IdempotencyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
