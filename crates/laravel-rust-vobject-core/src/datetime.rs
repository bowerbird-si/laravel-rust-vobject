//! Date, time, duration, and vCard date-and-or-time parsing matching `Sabre\VObject\DateTimeParser`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use jiff::civil::{Date, DateTime as CivilDateTime, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, ZonedDateTime};

use crate::error::VObjectError;

/// A parsed RFC 5545 duration (`[+|-]P[nW][nD][T[nH][nM][nS]]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Duration {
    /// Total whole days (weeks converted to `weeks * 7 + days`, matching PHP `DateInterval`).
    pub days: i64,
    /// Hours component.
    pub hours: i64,
    /// Minutes component.
    pub minutes: i64,
    /// Seconds component.
    pub seconds: i64,
    /// True when the duration had a leading `-` sign.
    pub invert: bool,
}

impl Duration {
    /// Converts this duration into a `jiff::SignedDuration`.
    #[must_use]
    pub fn to_signed_duration(self) -> SignedDuration {
        let total_secs = self
            .days
            .saturating_mul(86_400)
            .saturating_add(self.hours.saturating_mul(3_600))
            .saturating_add(self.minutes.saturating_mul(60))
            .saturating_add(self.seconds);
        let signed = if self.invert { -total_secs } else { total_secs };
        SignedDuration::from_secs(signed)
    }

    /// Adds this duration to a `jiff::ZonedDateTime` timestamp using calendar-aware day/time addition
    /// matching PHP's `DateTimeImmutable::add(DateInterval)`.
    pub fn add_to_zoned(self, dt: &ZonedDateTime) -> Result<ZonedDateTime, VObjectError> {
        // Match PHP DateInterval semantics: days are calendar days (keeping wall clock time across
        // DST where valid), while hours/minutes/seconds add elapsed time.
        let sign = if self.invert { -1i64 } else { 1i64 };
        let span_days = jiff::Span::new()
            .try_days(sign.saturating_mul(self.days))
            .map_err(|e| VObjectError::InvalidData(format!("duration day overflow: {e}")))?;
        let after_days = dt
            .checked_add(span_days)
            .map_err(|e| VObjectError::InvalidData(format!("date addition overflow: {e}")))?;
        let secs = sign.saturating_mul(
            self.hours
                .saturating_mul(3_600)
                .saturating_add(self.minutes.saturating_mul(60))
                .saturating_add(self.seconds),
        );
        after_days
            .checked_add(SignedDuration::from_secs(secs))
            .map_err(|e| VObjectError::InvalidData(format!("time addition overflow: {e}")))
    }
}

/// Result of [`DateTimeParser::parse`]: either a zoned date/date-time or a duration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedDateOrDuration {
    /// A parsed iCalendar `DATE` or `DATE-TIME`.
    DateTime(ZonedDateTime),
    /// A parsed iCalendar `DURATION`.
    Duration(Duration),
}

/// Parsed components of a vCard date, date-time, or date-and-or-time value.
///
/// Mirrors the associative array returned by PHP's `DateTimeParser::parseVCardDateTime` and
/// `DateTimeParser::parseVCardDateAndOrTime`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VCardDateParts {
    /// 4-digit year string (e.g. `"2026"`).
    pub year: Option<String>,
    /// 2-digit month string (e.g. `"04"`).
    pub month: Option<String>,
    /// 2-digit day-of-month string (e.g. `"07"`).
    pub date: Option<String>,
    /// 2-digit hour string (e.g. `"14"`).
    pub hour: Option<String>,
    /// 2-digit minute string (e.g. `"30"`).
    pub minute: Option<String>,
    /// 2-digit second string (e.g. `"45"`).
    pub second: Option<String>,
    /// Timezone string (e.g. `"Z"`, `"+0200"`, `"+02:00"`).
    pub timezone: Option<String>,
}

/// Parsed components of a vCard `TIME` value.
///
/// Mirrors PHP's `DateTimeParser::parseVCardTime`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VCardTimeParts {
    /// 2-digit hour string.
    pub hour: Option<String>,
    /// 2-digit minute string.
    pub minute: Option<String>,
    /// 2-digit second string.
    pub second: Option<String>,
    /// Timezone string.
    pub timezone: Option<String>,
}

/// Parser for RFC 5545 and RFC 6350/2426 date, time, and duration strings.
///
/// Mirrors PHP's `Sabre\VObject\DateTimeParser`.
pub struct DateTimeParser;

impl DateTimeParser {
    /// Parses an iCalendar `DATE-TIME` (`YYYYMMDDTHHMMSS[Z]`).
    ///
    /// Mirrors PHP's `DateTimeParser::parseDateTime`.
    pub fn parse_datetime(dt: &str, tz: Option<&TimeZone>) -> Result<ZonedDateTime, VObjectError> {
        let bytes = dt.as_bytes();
        let is_utc = match bytes.len() {
            15 => false,
            16 if bytes[15] == b'Z' => true,
            _ => {
                return Err(VObjectError::InvalidData(format!(
                    "The supplied iCalendar datetime value is incorrect: {dt}"
                )));
            }
        };
        if bytes[8] != b'T' {
            return Err(VObjectError::InvalidData(format!(
                "The supplied iCalendar datetime value is incorrect: {dt}"
            )));
        }

        let year = parse_u16_digits(&bytes[0..4], dt)?;
        let month = parse_u8_digits(&bytes[4..6], dt)?;
        let day = parse_u8_digits(&bytes[6..8], dt)?;
        let hour = parse_u8_digits(&bytes[9..11], dt)?;
        let minute = parse_u8_digits(&bytes[11..13], dt)?;
        let second = parse_u8_digits(&bytes[13..15], dt)?;

        if month > 19 || day > 39 || hour > 29 || minute > 59 || second > 59 {
            return Err(VObjectError::InvalidData(format!(
                "The supplied iCalendar datetime value is incorrect: {dt}"
            )));
        }

        let date = Date::new(year as i16, month as i8, day as i8).map_err(|_| {
            VObjectError::InvalidData(format!(
                "The supplied iCalendar datetime value is incorrect: {dt}"
            ))
        })?;
        let time = Time::new(hour as i8, minute as i8, second as i8, 0).map_err(|_| {
            VObjectError::InvalidData(format!(
                "The supplied iCalendar datetime value is incorrect: {dt}"
            ))
        })?;
        let civil = CivilDateTime::from_parts(date, time);
        let zone = if is_utc {
            TimeZone::UTC
        } else {
            tz.cloned().unwrap_or(TimeZone::UTC)
        };
        civil.to_zoned_datetime(zone).map_err(|_| {
            VObjectError::InvalidData(format!(
                "The supplied iCalendar datetime value is incorrect: {dt}"
            ))
        })
    }

    /// Parses an iCalendar `DATE` (`YYYYMMDD`) at midnight in `tz` (or UTC if `None`).
    ///
    /// Mirrors PHP's `DateTimeParser::parseDate`.
    pub fn parse_date(date_str: &str, tz: Option<&TimeZone>) -> Result<ZonedDateTime, VObjectError> {
        let bytes = date_str.as_bytes();
        if bytes.len() != 8 {
            return Err(VObjectError::InvalidData(format!(
                "The supplied iCalendar date value is incorrect: {date_str}"
            )));
        }
        let year = parse_u16_digits(&bytes[0..4], date_str)?;
        let month = parse_u8_digits(&bytes[4..6], date_str)?;
        let day = parse_u8_digits(&bytes[6..8], date_str)?;
        let date = Date::new(year as i16, month as i8, day as i8).map_err(|_| {
            VObjectError::InvalidData(format!(
                "The supplied iCalendar date value is incorrect: {date_str}"
            ))
        })?;
        let zone = tz.cloned().unwrap_or(TimeZone::UTC);
        date.to_zoned_datetime(zone).map_err(|_| {
            VObjectError::InvalidData(format!(
                "The supplied iCalendar date value is incorrect: {date_str}"
            ))
        })
    }

    /// Parses an RFC 5545 duration string (`[+|-]P[nW][nD][T[nH][nM][nS]]`).
    ///
    /// Mirrors PHP's `DateTimeParser::parseDuration`.
    pub fn parse_duration(duration: &str) -> Result<Duration, VObjectError> {
        let (invert, weeks, days, hours, minutes, seconds) = parse_duration_parts(duration)?;
        let total_days = days.checked_add(weeks.saturating_mul(7)).ok_or_else(|| {
            VObjectError::InvalidData(format!(
                "The supplied iCalendar duration value is incorrect: {duration}"
            ))
        })?;
        Ok(Duration {
            days: total_days,
            hours,
            minutes,
            seconds,
            invert,
        })
    }

    /// Parses an RFC 5545 duration string into PHP's human-readable relative string
    /// (e.g. `"+2 weeks 3 days 4 hours 5 minutes 6 seconds"` or `"-15 minutes"`).
    ///
    /// Mirrors PHP's `DateTimeParser::parseDurationAsString`.
    pub fn parse_duration_as_string(duration: &str) -> Result<String, VObjectError> {
        let (invert, weeks, days, hours, minutes, seconds) = parse_duration_parts(duration)?;
        let mut parts = Vec::new();
        if weeks != 0 {
            parts.push(format!("{weeks} weeks"));
        }
        if days != 0 {
            parts.push(format!("{days} days"));
        }
        if hours != 0 {
            parts.push(format!("{hours} hours"));
        }
        if minutes != 0 {
            parts.push(format!("{minutes} minutes"));
        }
        if seconds != 0 {
            parts.push(format!("{seconds} seconds"));
        }
        let body = parts.join(" ");
        let prefix = if invert { '-' } else { '+' };
        if body.is_empty() && !invert {
            Ok("+0 seconds".to_owned())
        } else {
            Ok(format!("{prefix}{body}"))
        }
    }

    /// Parses an iCalendar `DATE`, `DATE-TIME`, or `DURATION`.
    ///
    /// Mirrors PHP's `DateTimeParser::parse`.
    pub fn parse(input: &str, reference_tz: Option<&TimeZone>) -> Result<ParsedDateOrDuration, VObjectError> {
        if input.starts_with('P') || input.starts_with("-P") {
            return Ok(ParsedDateOrDuration::Duration(Self::parse_duration(input)?));
        }
        if input.len() == 8 {
            return Ok(ParsedDateOrDuration::DateTime(Self::parse_date(
                input,
                reference_tz,
            )?));
        }
        Ok(ParsedDateOrDuration::DateTime(Self::parse_datetime(
            input,
            reference_tz,
        )?))
    }

    /// Parses a vCard `DATE`, `DATE-TIME`, `TIMESTAMP`, or `DATE-AND-OR-TIME` value in basic or
    /// extended ISO 8601 format.
    ///
    /// Mirrors PHP's `DateTimeParser::parseVCardDateTime`.
    pub fn parse_vcard_datetime(input: &str) -> Result<VCardDateParts, VObjectError> {
        if input.is_ascii() {
            if let Some(parts) = parse_vcard_datetime_basic(input) {
                return Ok(parts);
            }
            if let Some(parts) = parse_vcard_datetime_extended(input) {
                return Ok(parts);
            }
        }
        Err(VObjectError::InvalidData(format!(
            "Invalid vCard date-time string: {input}"
        )))
    }

    /// Parses a vCard `TIME` value in basic or extended format.
    ///
    /// Mirrors PHP's `DateTimeParser::parseVCardTime`.
    pub fn parse_vcard_time(input: &str) -> Result<VCardTimeParts, VObjectError> {
        if input.is_ascii() {
            if let Some(parts) = parse_vcard_time_basic(input) {
                return Ok(parts);
            }
            if let Some(parts) = parse_vcard_time_extended(input) {
                return Ok(parts);
            }
        }
        Err(VObjectError::InvalidData(format!(
            "Invalid vCard time string: {input}"
        )))
    }

    /// Parses a strict RFC 6350 `DATE-AND-OR-TIME` value (`date | date-time | time`).
    ///
    /// Mirrors PHP's `DateTimeParser::parseVCardDateAndOrTime`.
    pub fn parse_vcard_date_and_or_time(input: &str) -> Result<VCardDateParts, VObjectError> {
        if input.is_ascii() {
            if let Some(p) = parse_strict_vcard_date(input) {
                return Ok(p);
            }
            if let Some(p) = parse_strict_vcard_datetime(input) {
                return Ok(p);
            }
            if let Some(p) = parse_strict_vcard_time(input) {
                return Ok(p);
            }
        }
        Err(VObjectError::InvalidData(format!(
            "Invalid vCard date-time string: {input}"
        )))
    }
}

fn parse_u16_digits(bytes: &[u8], orig: &str) -> Result<u16, VObjectError> {
    let mut val = 0u16;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return Err(VObjectError::InvalidData(format!(
                "The supplied iCalendar date/time value is incorrect: {orig}"
            )));
        }
        val = val * 10 + u16::from(b - b'0');
    }
    Ok(val)
}

fn parse_u8_digits(bytes: &[u8], orig: &str) -> Result<u8, VObjectError> {
    let mut val = 0u8;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return Err(VObjectError::InvalidData(format!(
                "The supplied iCalendar date/time value is incorrect: {orig}"
            )));
        }
        val = val * 10 + (b - b'0');
    }
    Ok(val)
}

fn parse_duration_parts(duration: &str) -> Result<(bool, i64, i64, i64, i64, i64), VObjectError> {
    let err = || {
        VObjectError::InvalidData(format!(
            "The supplied iCalendar duration value is incorrect: {duration}"
        ))
    };
    let mut s = duration;
    let mut invert = false;
    if let Some(rest) = s.strip_prefix('-') {
        invert = true;
        s = rest;
    } else if let Some(rest) = s.strip_prefix('+') {
        s = rest;
    }
    let Some(mut rest) = s.strip_prefix('P') else {
        return Err(err());
    };

    let mut weeks = 0i64;
    let mut days = 0i64;
    let mut hours = 0i64;
    let mut minutes = 0i64;
    let mut seconds = 0i64;

    let (date_part, time_part) = match rest.split_once('T') {
        Some((d, t)) => (d, Some(t)),
        None => (rest, None),
    };

    // Parse optional `<n>W` then optional `<n>D`
    rest = date_part;
    if let Some((num, after)) = take_digits_then(rest, b'W') {
        weeks = num.parse::<i64>().map_err(|_| err())?;
        rest = after;
    }
    if let Some((num, after)) = take_digits_then(rest, b'D') {
        days = num.parse::<i64>().map_err(|_| err())?;
        rest = after;
    }
    if !rest.is_empty() {
        return Err(err());
    }

    if let Some(mut t) = time_part {
        if let Some((num, after)) = take_digits_then(t, b'H') {
            hours = num.parse::<i64>().map_err(|_| err())?;
            t = after;
        }
        if let Some((num, after)) = take_digits_then(t, b'M') {
            minutes = num.parse::<i64>().map_err(|_| err())?;
            t = after;
        }
        if let Some((num, after)) = take_digits_then(t, b'S') {
            seconds = num.parse::<i64>().map_err(|_| err())?;
            t = after;
        }
        if !t.is_empty() {
            return Err(err());
        }
    }

    Ok((invert, weeks, days, hours, minutes, seconds))
}

fn take_digits_then(s: &str, suffix: u8) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > 0 && i < bytes.len() && bytes[i] == suffix {
        Some((&s[..i], &s[i + 1..]))
    } else {
        None
    }
}

fn is_n_digits(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_vcard_time_basic(s: &str) -> Option<VCardTimeParts> {
    let mut rest = s;
    let mut out = VCardTimeParts::default();

    // hour: \d{2} | -
    if let Some(r) = rest.strip_prefix('-') {
        rest = r;
    } else if rest.len() >= 2 && is_n_digits(&rest[..2], 2) {
        out.hour = Some(rest[..2].to_owned());
        rest = &rest[2..];
    } else {
        return None;
    }

    // optional minute: \d{2} | -
    if !rest.is_empty() && !rest.starts_with('.') && !rest.starts_with('Z') && !rest.starts_with('+') {
        if let Some(r) = rest.strip_prefix('-') {
            // Distinguish `-` minute placeholder from `-HHMM` timezone offset!
            if !(r.len() == 4 && is_n_digits(r, 4)) {
                rest = r;
            }
        } else if rest.len() >= 2 && is_n_digits(&rest[..2], 2) {
            out.minute = Some(rest[..2].to_owned());
            rest = &rest[2..];
        }
    }

    // optional second: \d{2}
    if rest.len() >= 2 && is_n_digits(&rest[..2], 2) {
        out.second = Some(rest[..2].to_owned());
        rest = &rest[2..];
    }

    // optional milliseconds: .\d{3}
    if rest.len() >= 4 && rest.as_bytes()[0] == b'.' && is_n_digits(&rest[1..4], 3) {
        rest = &rest[4..];
    }

    // optional timezone: Z | [+-]\d{4}
    if !rest.is_empty() {
        if rest == "Z"
            || (rest.len() == 5
                && (rest.starts_with('+') || rest.starts_with('-'))
                && is_n_digits(&rest[1..5], 4))
        {
            out.timezone = Some(rest.to_owned());
        } else {
            return None;
        }
    }

    Some(out)
}

fn parse_vcard_time_extended(s: &str) -> Option<VCardTimeParts> {
    let mut rest = s;
    let mut out = VCardTimeParts::default();

    // (?: (?<hour>\d{2}): | - )
    if let Some(r) = rest.strip_prefix('-') {
        rest = r;
    } else if rest.len() >= 3 && is_n_digits(&rest[..2], 2) && rest.as_bytes()[2] == b':' {
        out.hour = Some(rest[..2].to_owned());
        rest = &rest[3..];
    } else {
        return None;
    }

    // (?: (?<minute>\d{2}): | - )?
    if rest.len() >= 3 && is_n_digits(&rest[..2], 2) && rest.as_bytes()[2] == b':' {
        out.minute = Some(rest[..2].to_owned());
        rest = &rest[3..];
    } else if let Some(r) = rest.strip_prefix('-')
        && !(r.len() == 5 && is_n_digits(&r[..2], 2) && r.as_bytes()[2] == b':' && is_n_digits(&r[3..5], 2))
    {
        rest = r;
    }

    // (?<second>\d{2})?
    if rest.len() >= 2 && is_n_digits(&rest[..2], 2) {
        out.second = Some(rest[..2].to_owned());
        rest = &rest[2..];
    }

    // optional milliseconds: .\d{3}
    if rest.len() >= 4 && rest.as_bytes()[0] == b'.' && is_n_digits(&rest[1..4], 3) {
        rest = &rest[4..];
    }

    // optional timezone: Z | [+-]\d{2}:\d{2}
    if !rest.is_empty() {
        if rest == "Z"
            || (rest.len() == 6
                && (rest.starts_with('+') || rest.starts_with('-'))
                && is_n_digits(&rest[1..3], 2)
                && rest.as_bytes()[3] == b':'
                && is_n_digits(&rest[4..6], 2))
        {
            out.timezone = Some(rest.to_owned());
        } else {
            return None;
        }
    }

    Some(out)
}

fn parse_vcard_datetime_basic(input: &str) -> Option<VCardDateParts> {
    let (date_part, time_part) = match input.split_once('T') {
        Some((d, t)) => (d, Some(t)),
        None => (input, None),
    };
    let mut out = VCardDateParts::default();

    if !date_part.is_empty() {
        let mut r = date_part;
        if let Some(after) = r.strip_prefix("---") {
            r = after;
        } else {
            if let Some(after) = r.strip_prefix("--") {
                r = after;
            } else if r.len() >= 4 && is_n_digits(&r[..4], 4) {
                out.year = Some(r[..4].to_owned());
                r = &r[4..];
                if let Some(after) = r.strip_prefix('-') {
                    r = after;
                }
            } else {
                return None;
            }
            if r.len() >= 2 && is_n_digits(&r[..2], 2) {
                out.month = Some(r[..2].to_owned());
                r = &r[2..];
            }
        }
        if r.len() == 2 && is_n_digits(r, 2) {
            out.date = Some(r.to_owned());
            r = "";
        }
        if !r.is_empty() {
            return None;
        }
    }

    if let Some(t) = time_part {
        let tp = parse_vcard_time_basic(t)?;
        out.hour = tp.hour;
        out.minute = tp.minute;
        out.second = tp.second;
        out.timezone = tp.timezone;
    }

    Some(out)
}

fn parse_vcard_datetime_extended(input: &str) -> Option<VCardDateParts> {
    let (date_part, time_part) = match input.split_once('T') {
        Some((d, t)) => (d, Some(t)),
        None => (input, None),
    };
    let mut out = VCardDateParts::default();

    if !date_part.is_empty() {
        let mut r = date_part;
        if let Some(after) = r.strip_prefix("--") {
            r = after;
        } else if r.len() >= 5 && is_n_digits(&r[..4], 4) && r.as_bytes()[4] == b'-' {
            out.year = Some(r[..4].to_owned());
            r = &r[5..];
        } else {
            return None;
        }
        if r.len() == 5 && is_n_digits(&r[..2], 2) && r.as_bytes()[2] == b'-' && is_n_digits(&r[3..5], 2) {
            out.month = Some(r[..2].to_owned());
            out.date = Some(r[3..5].to_owned());
        } else {
            return None;
        }
    }

    if let Some(t) = time_part {
        let tp = parse_vcard_time_extended(t)?;
        out.hour = tp.hour;
        out.minute = tp.minute;
        out.second = tp.second;
        out.timezone = tp.timezone;
    }

    Some(out)
}

fn parse_strict_vcard_date(s: &str) -> Option<VCardDateParts> {
    let mut out = VCardDateParts::default();
    if s.len() == 8 && is_n_digits(s, 8) {
        out.year = Some(s[0..4].to_owned());
        out.month = Some(s[4..6].to_owned());
        out.date = Some(s[6..8].to_owned());
        return Some(out);
    }
    if s.len() == 7 && is_n_digits(&s[0..4], 4) && s.as_bytes()[4] == b'-' && is_n_digits(&s[5..7], 2) {
        out.year = Some(s[0..4].to_owned());
        out.month = Some(s[5..7].to_owned());
        return Some(out);
    }
    if let Some(r) = s.strip_prefix("---") {
        if r.len() == 2 && is_n_digits(r, 2) {
            out.date = Some(r.to_owned());
            return Some(out);
        }
        return None;
    }
    if let Some(r) = s.strip_prefix("--") {
        if r.len() == 2 && is_n_digits(r, 2) {
            out.month = Some(r.to_owned());
            return Some(out);
        }
        if r.len() == 4 && is_n_digits(r, 4) {
            out.month = Some(r[0..2].to_owned());
            out.date = Some(r[2..4].to_owned());
            return Some(out);
        }
    }
    None
}

fn parse_strict_tz(s: &str) -> Option<(&str, Option<String>)> {
    if let Some(prefix) = s.strip_suffix('Z') {
        return Some((prefix, Some("Z".to_owned())));
    }
    if s.len() >= 5 {
        let idx = s.len() - 5;
        let b = s.as_bytes()[idx];
        if (b == b'+' || b == b'-') && is_n_digits(&s[idx + 1..], 4) {
            return Some((&s[..idx], Some(s[idx..].to_owned())));
        }
    }
    if s.len() >= 3 {
        let idx = s.len() - 3;
        let b = s.as_bytes()[idx];
        if (b == b'+' || b == b'-') && is_n_digits(&s[idx + 1..], 2) {
            // Only treat as timezone if prefix is non-empty (avoid matching `-53` or `--01` as tz)
            let prefix = &s[..idx];
            if !prefix.is_empty() && !prefix.ends_with('-') {
                return Some((prefix, Some(s[idx..].to_owned())));
            }
        }
    }
    Some((s, None))
}

fn parse_strict_vcard_time(s: &str) -> Option<VCardDateParts> {
    let (core, tz) = parse_strict_tz(s)?;
    let mut out = VCardDateParts {
        timezone: tz,
        ..VCardDateParts::default()
    };
    if let Some(r) = core.strip_prefix("--") {
        if r.len() == 2 && is_n_digits(r, 2) {
            out.second = Some(r.to_owned());
            return Some(out);
        }
        return None;
    }
    if let Some(r) = core.strip_prefix('-') {
        if r.len() == 2 && is_n_digits(r, 2) {
            out.minute = Some(r.to_owned());
            return Some(out);
        }
        if r.len() == 4 && is_n_digits(r, 4) {
            out.minute = Some(r[0..2].to_owned());
            out.second = Some(r[2..4].to_owned());
            return Some(out);
        }
        return None;
    }
    if core.len() == 2 && is_n_digits(core, 2) {
        out.hour = Some(core.to_owned());
        return Some(out);
    }
    if core.len() == 4 && is_n_digits(core, 4) {
        out.hour = Some(core[0..2].to_owned());
        out.minute = Some(core[2..4].to_owned());
        return Some(out);
    }
    if core.len() == 6 && is_n_digits(core, 6) {
        out.hour = Some(core[0..2].to_owned());
        out.minute = Some(core[2..4].to_owned());
        out.second = Some(core[4..6].to_owned());
        return Some(out);
    }
    None
}

fn parse_strict_vcard_datetime(s: &str) -> Option<VCardDateParts> {
    let (d, t) = s.split_once('T')?;
    let mut out = VCardDateParts::default();
    if d.len() == 8 && is_n_digits(d, 8) {
        out.year = Some(d[0..4].to_owned());
        out.month = Some(d[4..6].to_owned());
        out.date = Some(d[6..8].to_owned());
    } else if let Some(r) = d.strip_prefix("---") {
        if r.len() == 2 && is_n_digits(r, 2) {
            out.date = Some(r.to_owned());
        } else {
            return None;
        }
    } else {
        let r = d.strip_prefix("--")?;
        if r.len() == 4 && is_n_digits(r, 4) {
            out.month = Some(r[0..2].to_owned());
            out.date = Some(r[2..4].to_owned());
        } else {
            return None;
        }
    }

    let (core, tz) = parse_strict_tz(t)?;
    out.timezone = tz;
    if core.len() == 2 && is_n_digits(core, 2) {
        out.hour = Some(core.to_owned());
    } else if core.len() == 4 && is_n_digits(core, 4) {
        out.hour = Some(core[0..2].to_owned());
        out.minute = Some(core[2..4].to_owned());
    } else if core.len() == 6 && is_n_digits(core, 6) {
        out.hour = Some(core[0..2].to_owned());
        out.minute = Some(core[2..4].to_owned());
        out.second = Some(core[4..6].to_owned());
    } else {
        return None;
    }
    Some(out)
}
