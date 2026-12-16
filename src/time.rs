//! Timestamp parsing and formatting, and the HTTP date forms the contract accepts.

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

/// Parses an IMF-fixdate (RFC 9110 HTTP-date): `Sun, 06 Nov 1994 08:49:37 GMT`.
pub(crate) fn parse_imf_fixdate(value: &str) -> Option<EpochSeconds> {
    if value.len() != 29 {
        return None;
    }
    let broken = jiff::fmt::strtime::parse("%a, %d %b %Y %H:%M:%S GMT", value).ok()?;
    let datetime = broken.to_datetime().ok()?;
    let epoch = jiff::civil::date(1970, 1, 1).at(0, 0, 0, 0);
    Some(datetime.duration_since(epoch).as_secs())
}

/// Formats an instant as an IMF-fixdate in GMT.
#[cfg(test)]
pub(crate) fn format_imf_fixdate(seconds: EpochSeconds) -> String {
    let Ok(timestamp) = Timestamp::from_second(seconds) else {
        return String::new();
    };
    jiff::fmt::rfc2822::DateTimePrinter::new()
        .timestamp_to_rfc9110_string(&timestamp)
        .unwrap_or_default()
}
