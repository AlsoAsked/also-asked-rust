//! Idempotency keys.

use core::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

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
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    /// Generates a random UUID v4 from the operating system's random number generator.
    pub(crate) fn generate() -> Self {
        let mut bytes = [0_u8; 16];
        assert!(
            getrandom::fill(&mut bytes).is_ok(),
            "the operating system random source failed"
        );
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let mut text = String::with_capacity(36);
        for (index, byte) in bytes.iter().enumerate() {
            if matches!(index, 4 | 6 | 8 | 10) {
                text.push('-');
            }
            let high = byte >> 4;
            let low = byte & 0x0f;
            for nibble in [high, low] {
                let digit = if nibble < 10 {
                    b'0' + nibble
                } else {
                    b'a' + (nibble - 10)
                };
                text.push(char::from(digit));
            }
        }
        Self(text)
    }

    /// Returns the key as sent in the `Idempotency-Key` header.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Builds a key from a value already known to have the right format.
    #[cfg(test)]
    pub(crate) fn from_validated(value: String) -> Self {
        Self(value)
    }

    /// Whether `value` has the key format the SDK accepts.
    pub(crate) fn is_valid_format(value: &str) -> bool {
        let bytes = value.as_bytes();
        if bytes.is_empty() || bytes.len() > 255 {
            return false;
        }
        bytes
            .iter()
            .all(|byte| (0x21..=0x7e).contains(byte) && !matches!(byte, b'"' | b',' | b'\\'))
    }
}

impl FromStr for IdempotencyKey {
    type Err = Error;

    fn from_str(key: &str) -> Result<Self, Self::Err> {
        if !Self::is_valid_format(key) {
            return Err(Error::invalid_argument(
                "idempotency_key",
                "idempotency_key must be 1 to 255 visible ASCII characters, with no space, double quote, comma, backslash, CR or LF.",
            ));
        }
        Ok(Self(key.to_owned()))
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

#[cfg(test)]
mod tests {
    #[test]
    fn idempotency_key_round_trips() {
        let key: crate::IdempotencyKey = "smoke-key".parse().unwrap_or_else(|_| unreachable!());
        assert_eq!(key.as_str(), "smoke-key");
    }
}
