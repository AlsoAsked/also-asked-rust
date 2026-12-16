//! Enumerations: open ones that keep the wire value, and the closed sets the SDK itself produces.

use core::fmt;

use serde::Serialize;

/// The wire value of an open enumeration: a known constant, or a value this SDK version doesn't
/// know.
///
/// The constructors map every known value to `Known`, so derived equality and constant patterns
/// agree.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum Repr {
    Known(&'static str),
    Unknown(Box<str>),
}

impl Repr {
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::Known(value) => value,
            Self::Unknown(value) => value,
        }
    }
}

/// Declares an open enumeration: a newtype over the wire value with one associated constant per
/// known value.
macro_rules! open_enum {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $(#[$const_meta:meta])* $constant:ident = $value:literal, )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, Hash)]
        pub struct $name($crate::enums::Repr);

        impl $name {
            $(
                $(#[$const_meta])*
                pub const $constant: Self = Self($crate::enums::Repr::Known($value));
            )*

            /// Returns the value as the API sends it, including a value this SDK version has no
            /// constant for.
            #[must_use]
            pub fn as_str(&self) -> &str {
                self.0.as_str()
            }

            fn known(value: &str) -> Option<Self> {
                match value {
                    $( $value => Some(Self::$constant), )*
                    _ => None,
                }
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self::known(value)
                    .unwrap_or_else(|| Self($crate::enums::Repr::Unknown(value.into())))
            }
        }

        impl core::fmt::Debug for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_tuple(stringify!($name)).field(&self.as_str()).finish()
            }
        }

        impl core::fmt::Display for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = String::deserialize(deserializer)?;
                Ok(Self::from(value.as_str()))
            }
        }
    };
}

pub(crate) use open_enum;

open_enum! {
    /// The status of a search (`Search::status`, `SearchSummary::status`).
    ///
    /// An open set: the field keeps the value the server sent, so a status this SDK version doesn't
    /// know still reads through [`SearchStatus::as_str`]. Compare with `==` or match on the
    /// constants, always with a default arm:
    ///
    /// ```
    /// use alsoasked::SearchStatus;
    ///
    /// fn describe(status: &SearchStatus) -> &'static str {
    ///     match *status {
    ///         SearchStatus::SUCCESS => "finished with questions",
    ///         SearchStatus::NO_RESULTS => "finished without questions",
    ///         SearchStatus::ERROR => "failed",
    ///         _ => "still running, or a status this SDK version doesn't know",
    ///     }
    /// }
    ///
    /// assert_eq!(describe(&SearchStatus::NO_RESULTS), "finished without questions");
    /// let paused = SearchStatus::from("paused");
    /// assert_eq!(describe(&paused), "still running, or a status this SDK version doesn't know");
    /// assert_eq!(paused.as_str(), "paused");
    /// ```
    SearchStatus {
        /// `queueing`: waiting for a worker.
        QUEUEING = "queueing",
        /// `pending`: accepted, not started.
        PENDING = "pending",
        /// `running`: in progress.
        RUNNING = "running",
        /// `fetching`: fetching results.
        FETCHING = "fetching",
        /// `error`: the search failed; its incomplete terms were refunded.
        ERROR = "error",
        /// `no_results`: the search finished and found no questions.
        NO_RESULTS = "no_results",
        /// `success`: the search finished; individual queries can still have failed.
        SUCCESS = "success",
    }
}

open_enum! {
    /// The status of one term's query (`Query::status`). An open set, like [`SearchStatus`].
    QueryStatus {
        /// `success`: the term was searched; its results can still be empty.
        SUCCESS = "success",
        /// `no_results`: the term was searched and Google showed no questions.
        NO_RESULTS = "no_results",
        /// `error`: the term failed and was refunded.
        ERROR = "error",
    }
}

open_enum! {
    /// The type of a webhook event (`WebhookEvent::event_type`), from the signed body. An open set.
    WebhookEventType {
        /// `search_created`.
        SEARCH_CREATED = "search_created",
        /// `search_started`.
        SEARCH_STARTED = "search_started",
        /// `search_succeeded`.
        SEARCH_SUCCEEDED = "search_succeeded",
        /// `search_failed`.
        SEARCH_FAILED = "search_failed",
    }
}

open_enum! {
    /// Live or sandbox: the API a key belongs to (`Client::environment`,
    /// `WebhookEvent::environment`). An open set.
    Environment {
        /// `live`: `https://alsoaskedapi.com/v1.1`, for keys that start `aa-live-`.
        LIVE = "live",
        /// `sandbox`: `https://sandbox.alsoaskedapi.com/v1.1`, for keys that start `aa-sandbox-`.
        SANDBOX = "sandbox",
    }
}

open_enum! {
    /// The account's plan (`Account::plan_type`). An open set.
    PlanType {
        /// `free`.
        FREE = "free",
        /// `basic`.
        BASIC = "basic",
        /// `lite`.
        LITE = "lite",
        /// `pro`.
        PRO = "pro",
    }
}

/// The format of a webhook body (`WebhookEvent::format`), which the SDK works out from the body.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WebhookFormat {
    /// `v1`: a body from an API v1 search, parsed best-effort; it has no event ID.
    V1,
    /// `v1.1`: a body from an API v1.1 search.
    V1_1,
}

impl WebhookFormat {
    /// Returns the format's name: `v1` or `v1.1`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::V1 => "v1",
            Self::V1_1 => "v1.1",
        }
    }
}

impl fmt::Display for WebhookFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for WebhookFormat {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// Why [`verify_webhook`](crate::verify_webhook) refused a webhook request (`Error::reason`).
///
/// Answer every reason with 401. The checks run in this order: headers, timestamp format, signature
/// format, tolerance, signature, JSON.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WebhookVerificationReason {
    /// `missing_header`: `X-AlsoAsked-Timestamp` or `X-AlsoAsked-Signature` is missing.
    MissingHeader,
    /// `invalid_timestamp`: the timestamp isn't 1 to 12 ASCII digits.
    InvalidTimestamp,
    /// `invalid_signature_format`: the signature isn't 96 hexadecimal characters.
    InvalidSignatureFormat,
    /// `signature_mismatch`: the signature doesn't match; most often the body was parsed and
    /// serialised again.
    SignatureMismatch,
    /// `timestamp_outside_tolerance`: more than 300 seconds from now, in either direction.
    TimestampOutsideTolerance,
}

impl WebhookVerificationReason {
    /// Returns the reason's wire name, such as `signature_mismatch`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingHeader => "missing_header",
            Self::InvalidTimestamp => "invalid_timestamp",
            Self::InvalidSignatureFormat => "invalid_signature_format",
            Self::SignatureMismatch => "signature_mismatch",
            Self::TimestampOutsideTolerance => "timestamp_outside_tolerance",
        }
    }
}

impl fmt::Display for WebhookVerificationReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
