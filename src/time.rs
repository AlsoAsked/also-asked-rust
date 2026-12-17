//! Timestamp parsing and formatting, and the HTTP date forms the contract accepts.

use std::time::UNIX_EPOCH;

use jiff::Timestamp;

/// An instant as Unix seconds, used by the HTTP-date and Retry-After parsers.
pub(crate) type EpochSeconds = i64;

/// Parses an RFC 3339 date-time with `Z` or a numeric offset, converted to UTC.
pub(crate) fn parse_rfc3339(value: &str) -> Option<Timestamp> {
    value.parse::<Timestamp>().ok()
}

/// Formats a timestamp as RFC 3339 in UTC, to the second.
pub(crate) fn format_timestamp_seconds(timestamp: Timestamp) -> String {
    format!("{timestamp:.0}")
}

/// Formats a timestamp as RFC 3339 in UTC, truncated to milliseconds, with no trailing zeros.
#[cfg(test)]
pub(crate) fn format_timestamp_millis(timestamp: Timestamp) -> String {
    let text = format!("{timestamp:.3}");
    let body = text.strip_suffix('Z').unwrap_or(&text);
    let body = body.trim_end_matches('0').trim_end_matches('.');
    format!("{body}Z")
}

/// Parses any RFC 9110 HTTP-date: IMF-fixdate, obsolete RFC 850 or asctime.
pub(crate) fn parse_http_date(value: &str) -> Option<EpochSeconds> {
    let parsed = httpdate::parse_http_date(value).ok()?;
    let seconds = match parsed.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).ok()?,
        Err(error) => -i64::try_from(error.duration().as_secs()).ok()?,
    };
    Some(seconds)
}

/// Formats an instant as an IMF-fixdate in GMT.
#[cfg(test)]
pub(crate) fn format_imf_fixdate(seconds: EpochSeconds) -> String {
    let Ok(seconds) = u64::try_from(seconds) else {
        return String::new();
    };
    let Some(time) = UNIX_EPOCH.checked_add(std::time::Duration::from_secs(seconds)) else {
        return String::new();
    };
    httpdate::fmt_http_date(time)
}
