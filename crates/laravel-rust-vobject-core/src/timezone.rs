//! Timezone resolution matching `Sabre\VObject\TimeZoneUtil` and its guessers/finders.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use jiff::tz::{Offset, TimeZone};

use crate::error::VObjectError;
use crate::model::Component;
use crate::timezone_data::{MS_EXCHANGE_TZID_MAP, TIMEZONE_MAP};

/// A resolved timezone along with its canonical name (IANA name or fixed offset like `"+02:00"`).
#[derive(Debug, Clone)]
pub struct ResolvedTimeZone {
    /// Display/canonical name matching PHP `DateTimeZone::getName()`.
    pub name: String,
    /// `jiff::tz::TimeZone` instance for date/time conversions.
    pub zone: TimeZone,
}

/// Timezone resolution helper matching PHP's `Sabre\VObject\TimeZoneUtil`.
pub struct TimeZoneUtil;

impl TimeZoneUtil {
    /// Resolves a `TZID` string (optionally consulting `VTIMEZONE` components inside `vcalendar`)
    /// into a [`ResolvedTimeZone`].
    ///
    /// Mirrors PHP's `TimeZoneUtil::getTimeZone($tzid, $vcalendar, $failIfUncertain)`.
    /// When `fail_if_uncertain` is `false` and resolution fails, falls back to UTC.
    pub fn get_timezone(
        tzid: &str,
        vcalendar: Option<&Component>,
        fail_if_uncertain: bool,
    ) -> Result<ResolvedTimeZone, VObjectError> {
        // 1. Direct IANA identifier or GMT+/-HHMM (skipping strings starting with '(').
        if let Some(found) = find_from_identifier(tzid) {
            return Ok(found);
        }

        // 2. Bundled Windows / Lotus / Exchange / PHP-workaround timezone map
        //    (including stripping `(UTC+HH:MM) ` / `(GMT+HH.MM) ` prefixes).
        if let Some(found) = find_from_map(tzid) {
            return Ok(found);
        }

        // 3. Fallback VTIMEZONE guessers: X-LIC-LOCATION and X-MICROSOFT-CDO-TZID.
        if let Some(vcal) = vcalendar {
            for vtz in vcal.select_components("VTIMEZONE") {
                let Some(comp_tzid) = vtz.first_property_value("TZID") else {
                    continue;
                };
                if comp_tzid != tzid {
                    continue;
                }
                if let Some(found) = guess_from_lic(vtz, fail_if_uncertain)? {
                    return Ok(found);
                }
                if let Some(found) = guess_from_ms_tzid(vtz) {
                    return Ok(found);
                }
            }
        }

        if fail_if_uncertain {
            return Err(VObjectError::InvalidArgument(format!(
                "We were unable to determine the correct timezone for tzid: {tzid}"
            )));
        }

        Ok(ResolvedTimeZone {
            name: "UTC".to_owned(),
            zone: TimeZone::UTC,
        })
    }
}

fn lookup_iana(name: &str) -> Option<ResolvedTimeZone> {
    if name.eq_ignore_ascii_case("local") || name.eq_ignore_ascii_case("localtime") {
        return None;
    }
    if name == "UTC" {
        return Some(ResolvedTimeZone {
            name: "UTC".to_owned(),
            zone: TimeZone::UTC,
        });
    }
    let zone = TimeZone::get(name).ok()?;
    Some(ResolvedTimeZone {
        name: name.to_owned(),
        zone,
    })
}

fn find_from_identifier(tzid: &str) -> Option<ResolvedTimeZone> {
    if tzid.is_empty()
        || tzid.starts_with('(')
        || tzid.eq_ignore_ascii_case("local")
        || tzid.eq_ignore_ascii_case("localtime")
    {
        return None;
    }

    // Check `GMT+HHMM` / `GMT-HHMM` first (matches PHP DateTimeZone("GMT+0200") -> "+02:00").
    if let Some(offset_tz) = parse_gmt_offset(tzid) {
        return Some(offset_tz);
    }

    // Return UTC directly before consulting Windows timezone mappings (where "UTC" -> "Etc/GMT").
    if tzid == "UTC" {
        return lookup_iana("UTC");
    }

    // Check php-workaround / map first for legacy aliases that map to canonical IANA names
    // (such as `Iceland` -> `Atlantic/Reykjavik`, `EST5EDT` -> `America/New_York`) so they
    // resolve identically to PHP 8.5 on Debian bookworm.
    if lookup_map(tzid).is_some() {
        return None;
    }

    // Only accept canonical IANA names containing '/' directly.
    if tzid.contains('/') {
        return lookup_iana(tzid);
    }

    None
}

fn parse_gmt_offset(tzid: &str) -> Option<ResolvedTimeZone> {
    let rest = tzid.strip_prefix("GMT")?;
    let bytes = rest.as_bytes();
    if bytes.len() != 5 {
        return None;
    }
    let sign = match bytes[0] {
        b'+' => 1i32,
        b'-' => -1i32,
        _ => return None,
    };
    if !bytes[1..5].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let hours = ((bytes[1] - b'0') * 10 + (bytes[2] - b'0')) as i32;
    let mins = ((bytes[3] - b'0') * 10 + (bytes[4] - b'0')) as i32;
    let total_secs = sign * (hours * 3600 + mins * 60);
    let offset = Offset::from_seconds(total_secs).ok()?;
    let sign_ch = if sign >= 0 { '+' } else { '-' };
    Some(ResolvedTimeZone {
        name: format!("{sign_ch}{hours:02}:{mins:02}"),
        zone: TimeZone::fixed(offset),
    })
}

fn lookup_map(tzid: &str) -> Option<&'static str> {
    TIMEZONE_MAP
        .binary_search_by_key(&tzid, |&(k, _)| k)
        .ok()
        .map(|idx| TIMEZONE_MAP[idx].1)
}

fn find_from_map(tzid: &str) -> Option<ResolvedTimeZone> {
    if let Some(iana) = lookup_map(tzid) {
        return lookup_iana(iana);
    }
    if let Some(stripped) = strip_ms_offset_prefix(tzid)
        && let Some(iana) = lookup_map(stripped)
    {
        return lookup_iana(iana);
    }
    None
}

fn strip_ms_offset_prefix(tzid: &str) -> Option<&str> {
    // Matches `^\((UTC|GMT)[+-]\d{2}[:.]\d{2}\) (.*)`
    let rest = tzid.strip_prefix('(')?;
    let rest = rest.strip_prefix("UTC").or_else(|| rest.strip_prefix("GMT"))?;
    let bytes = rest.as_bytes();
    if bytes.len() < 8 {
        return None;
    }
    if !matches!(bytes[0], b'+' | b'-')
        || !bytes[1].is_ascii_digit()
        || !bytes[2].is_ascii_digit()
        || !matches!(bytes[3], b':' | b'.')
        || !bytes[4].is_ascii_digit()
        || !bytes[5].is_ascii_digit()
        || bytes[6] != b')'
        || bytes[7] != b' '
    {
        return None;
    }
    Some(&rest[8..])
}

fn guess_from_lic(
    vtz: &Component,
    fail_if_uncertain: bool,
) -> Result<Option<ResolvedTimeZone>, VObjectError> {
    let Some(lic_raw) = vtz.first_property_value("X-LIC-LOCATION") else {
        return Ok(None);
    };
    let lic = lic_raw.strip_prefix("SystemV/").unwrap_or(lic_raw);
    let resolved = TimeZoneUtil::get_timezone(lic, None, fail_if_uncertain)?;
    Ok(Some(resolved))
}

fn guess_from_ms_tzid(vtz: &Component) -> Option<ResolvedTimeZone> {
    let raw = vtz.first_property_value("X-MICROSOFT-CDO-TZID")?;
    let cdo_id = raw.trim().parse::<i32>().ok()?;
    if cdo_id == 2
        && vtz
            .first_property_value("TZID")
            .is_some_and(|t| t.contains("Sarajevo"))
    {
        return lookup_iana("Europe/Sarajevo");
    }
    let idx = MS_EXCHANGE_TZID_MAP
        .binary_search_by_key(&cdo_id, |&(k, _)| k)
        .ok()?;
    lookup_iana(MS_EXCHANGE_TZID_MAP[idx].1)
}
