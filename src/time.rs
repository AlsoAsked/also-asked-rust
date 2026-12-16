//! Timestamp parsing and formatting, and the HTTP date forms the contract accepts.

use jiff::Timestamp;

/// An instant as Unix seconds, used by the HTTP-date and Retry-After parsers.
pub(crate) type EpochSeconds = i64;

/// Parses an RFC 3339 date-time with `Z` or a numeric offset, truncating its fraction to
/// nanoseconds and requiring its UTC conversion to stay in years 0001 through 9999.
pub(crate) fn parse_rfc3339(value: &str) -> Option<Timestamp> {
    let bytes = value.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    let year = digits(bytes.get(0..4)?)?;
    if bytes.get(4) != Some(&b'-') {
        return None;
    }
    let month = digits(bytes.get(5..7)?)?;
    if bytes.get(7) != Some(&b'-') {
        return None;
    }
    let day = digits(bytes.get(8..10)?)?;
    if !matches!(bytes.get(10), Some(b'T' | b't')) {
        return None;
    }
    let hour = digits(bytes.get(11..13)?)?;
    if bytes.get(13) != Some(&b':') {
        return None;
    }
    let minute = digits(bytes.get(14..16)?)?;
    if bytes.get(16) != Some(&b':') {
        return None;
    }
    let second = digits(bytes.get(17..19)?)?;
    let mut index = 19;
    let mut nanosecond: i32 = 0;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == start {
            return None;
        }
        let fraction = bytes.get(start..index)?;
        let mut value: i32 = 0;
        for position in 0..9 {
            let byte = fraction.get(position).copied().unwrap_or(b'0');
            if !byte.is_ascii_digit() {
                // Note: the fraction scan consumed only ASCII digits
                // coverage: unreachable: the fraction scan consumed only ASCII digits
                return None;
            }
            value = value * 10 + i32::from(byte - b'0');
        }
        nanosecond = value;
    }
    let offset_seconds = match bytes.get(index) {
        Some(b'Z' | b'z') if index + 1 == bytes.len() => 0_i64,
        Some(sign @ (b'+' | b'-')) => {
            if index + 6 != bytes.len() || bytes.get(index + 3) != Some(&b':') {
                return None;
            }
            let offset_hours = digits(bytes.get(index + 1..index + 3)?)?;
            let offset_minutes = digits(bytes.get(index + 4..index + 6)?)?;
            if offset_hours > 23 || offset_minutes > 59 {
                return None;
            }
            let magnitude = i64::from(offset_hours) * 3600 + i64::from(offset_minutes) * 60;
            if *sign == b'+' { magnitude } else { -magnitude }
        }
        _ => return None,
    };
    if year < 1 || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    if day < 1 || day > days_in_month(i64::from(year), i64::from(month)) {
        return None;
    }
    let days = days_from_civil(i64::from(year), i64::from(month), i64::from(day));
    let local = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))?;
    let utc = local.checked_sub(offset_seconds)?;
    let civil = civil_from_days(utc.div_euclid(86_400));
    if !(1..=9999).contains(&civil.0) {
        return None;
    }
    Timestamp::new(utc, nanosecond).ok()
}

/// Formats a timestamp as RFC 3339 in UTC, to the second.
pub(crate) fn format_timestamp_seconds(timestamp: Timestamp) -> String {
    format_rfc3339(timestamp.as_second(), 0)
}

/// Formats an instant in UTC, optionally with a millisecond fraction, without trailing zeros.
pub(crate) fn format_rfc3339(seconds: EpochSeconds, millisecond: u32) -> String {
    let days = seconds.div_euclid(86_400);
    let within = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = within / 3600;
    let minute = (within % 3600) / 60;
    let second = within % 60;
    let mut text = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
    if millisecond > 0 {
        let fraction = format!("{millisecond:03}");
        text.push('.');
        text.push_str(fraction.trim_end_matches('0'));
    }
    text.push('Z');
    text
}

/// Parses an IMF-fixdate (the exact HTTP date form), validating its date and weekday.
pub(crate) fn parse_imf_fixdate(value: &str) -> Option<EpochSeconds> {
    const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let bytes = value.as_bytes();
    if bytes.len() != 29 {
        return None;
    }
    if bytes.get(3) != Some(&b',') || bytes.get(4) != Some(&b' ') {
        return None;
    }
    let weekday = value.get(0..3)?;
    let day = digits(bytes.get(5..7)?)?;
    if bytes.get(7) != Some(&b' ') {
        return None;
    }
    let month_name = value.get(8..11)?;
    let month = i64::try_from(MONTHS.iter().position(|name| *name == month_name)? + 1).ok()?;
    if bytes.get(11) != Some(&b' ') || bytes.get(16) != Some(&b' ') {
        return None;
    }
    let year = i64::from(digits(bytes.get(12..16)?)?);
    if bytes.get(19) != Some(&b':') || bytes.get(22) != Some(&b':') {
        return None;
    }
    let hour = digits(bytes.get(17..19)?)?;
    let minute = digits(bytes.get(20..22)?)?;
    let second = digits(bytes.get(23..25)?)?;
    if value.get(25..29) != Some(" GMT") {
        return None;
    }
    if year < 1 || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let days = days_from_civil(year, month, i64::from(day));
    let weekday_index = usize::try_from((days + 4).rem_euclid(7)).ok()?;
    let actual = WEEKDAYS.get(weekday_index)?;
    if weekday != *actual {
        return None;
    }
    Some(days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))
}

/// Parses exactly `length` ASCII digits into a `u32`.
pub(crate) fn digits(slice: &[u8]) -> Option<u32> {
    let mut value: u32 = 0;
    for byte in slice {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))?;
    }
    Some(value)
}

/// Whether `year` is a leap year.
const fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Days in a month, or 0 for an invalid month.
fn days_in_month(year: i64, month: i64) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The Gregorian date for days since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// Formats a timestamp as RFC 3339 in UTC with milliseconds, trimming trailing zeros.
#[cfg(test)]
pub(crate) fn format_timestamp_millis(timestamp: Timestamp) -> String {
    format_rfc3339(
        timestamp.as_second(),
        u32::try_from(timestamp.subsec_millisecond()).unwrap_or(0),
    )
}

/// Formats a Unix instant as an HTTP IMF-fixdate.
#[cfg(test)]
pub(crate) fn format_imf_fixdate(seconds: EpochSeconds) -> String {
    const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = seconds.div_euclid(86_400);
    let within = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let weekday_index = usize::try_from((days + 4).rem_euclid(7)).unwrap_or(0);
    let weekday = WEEKDAYS.get(weekday_index).copied().unwrap_or("Sun");
    let month_index = usize::try_from(month - 1).unwrap_or(0);
    let month_name = MONTHS.get(month_index).copied().unwrap_or("Jan");
    format!(
        "{weekday}, {day:02} {month_name} {year:04} {:02}:{:02}:{:02} GMT",
        within / 3600,
        (within % 3600) / 60,
        within % 60
    )
}
