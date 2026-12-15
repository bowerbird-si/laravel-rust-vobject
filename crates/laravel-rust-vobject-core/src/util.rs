//! String UTF-8 validation/conversion and UUID utilities matching `StringUtil` and `UUIDUtil`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::error::VObjectError;
use crate::model::{Child, Component, Property, PropertyValue};

/// Upstream `sabre/vobject` version string emitted in default `PRODID` values.
pub const UPSTREAM_VERSION: &str = "5.0.0";

/// Default `PRODID` string matching `sabre/vobject` 5.0.0.
pub const DEFAULT_PRODID: &str = "-//Sabre//Sabre VObject 5.0.0//EN";

/// Checks whether a byte slice is valid UTF-8 and contains no disallowed control characters.
///
/// Mirrors PHP's `Sabre\VObject\StringUtil::isUTF8`.
#[must_use]
pub fn is_utf8(bytes: &[u8]) -> bool {
    // Matches sabre/vobject regex: `[\x00-\x08\x0B-\x0C\x0E-\x0F]`
    if bytes
        .iter()
        .any(|&b| b <= 0x08 || b == 0x0B || b == 0x0C || b == 0x0E || b == 0x0F)
    {
        return false;
    }
    std::str::from_utf8(bytes).is_ok()
}

/// Converts a byte slice (UTF-8 or ISO-8859-1) to clean UTF-8, stripping disallowed control
/// characters (`0x00..=0x08`, `0x0B..=0x0C`, `0x0E..=0x1F`, `0x7F`).
///
/// Mirrors PHP's `Sabre\VObject\StringUtil::convertToUTF8`.
#[must_use]
pub fn convert_to_utf8(bytes: &[u8]) -> String {
    let s = match std::str::from_utf8(bytes) {
        Ok(valid) => valid.to_owned(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    };
    s.chars()
        .filter(|&c| {
            let code = c as u32;
            !(code <= 0x08 || code == 0x0B || code == 0x0C || (0x0E..=0x1F).contains(&code) || code == 0x7F)
        })
        .collect()
}

/// Decodes a Windows-1252 byte slice into UTF-8.
#[must_use]
pub(crate) fn decode_windows_1252(bytes: &[u8]) -> String {
    const CP1252_80_9F: [char; 32] = [
        '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
        '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
        '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
        '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
    ];
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if (0x80..=0x9F).contains(&b) {
            out.push(CP1252_80_9F[(b - 0x80) as usize]);
        } else {
            out.push(b as char);
        }
    }
    out
}

/// Decodes an ISO-8859-1 byte slice into UTF-8.
#[must_use]
pub(crate) fn decode_iso_8859_1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

/// Decodes base64 text under an explicit decoded byte cap, checking encoded length before
/// allocating the decoded buffer.
///
/// When `strict` is `true`, malformed base64 returns [`VObjectError::InvalidData`]. When `false`,
/// malformed base64 falls back to an empty byte vector (matching PHP `base64_decode` lenient
/// handling while still enforcing `max_decoded_bytes`).
pub(crate) fn decode_base64_bounded(
    raw: &str,
    max_decoded_bytes: usize,
    strict: bool,
) -> Result<Vec<u8>, VObjectError> {
    let cleaned_len = raw
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .count();
    let max_encoded = (max_decoded_bytes / 3).saturating_add(2).saturating_mul(4);
    if cleaned_len > max_encoded {
        return Err(VObjectError::LimitExceeded {
            limit: "max_binary_decoded_bytes",
            detail: format!("binary value exceeded {max_decoded_bytes} decoded bytes"),
        });
    }
    let mut cleaned = Vec::with_capacity(cleaned_len);
    for b in raw.bytes() {
        if !matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            cleaned.push(b);
        }
    }
    match BASE64.decode(&cleaned) {
        Ok(decoded) => {
            if decoded.len() > max_decoded_bytes {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_binary_decoded_bytes",
                    detail: format!("binary value exceeded {max_decoded_bytes} decoded bytes"),
                });
            }
            Ok(decoded)
        }
        Err(_) if !strict => Ok(Vec::new()),
        Err(err) => Err(VObjectError::InvalidData(format!(
            "invalid base64 binary value: {err}"
        ))),
    }
}

/// Estimates the in-memory serialized byte footprint of a [`Component`] subtree.
#[must_use]
pub(crate) fn estimate_component_bytes(comp: &Component) -> usize {
    let mut total = comp.name.len().saturating_add(32);
    for child in comp.children() {
        match child {
            Child::Property(p) => total = total.saturating_add(estimate_property_bytes(p)),
            Child::Component(c) => total = total.saturating_add(estimate_component_bytes(c)),
        }
    }
    total
}

/// Estimates the in-memory byte footprint of a single [`Property`].
#[must_use]
pub(crate) fn estimate_property_bytes(prop: &Property) -> usize {
    let mut total = prop.name.len().saturating_add(16);
    if let Some(g) = &prop.group {
        total = total.saturating_add(g.len());
    }
    if let Some(ls) = &prop.line_string {
        total = total.saturating_add(ls.len());
    }
    for param in &prop.parameters {
        total = total.saturating_add(param.name.len().saturating_add(4));
        for v in &param.values {
            total = total.saturating_add(v.len());
        }
    }
    let val_bytes = match &prop.value {
        PropertyValue::Parts(parts) => parts.iter().map(String::len).sum(),
        PropertyValue::Binary(b) => b.len(),
        PropertyValue::RawBytes(b) => b.len(),
        PropertyValue::Recur(pairs) => pairs
            .iter()
            .map(|(k, vs)| k.len() + vs.iter().map(String::len).sum::<usize>())
            .sum(),
        PropertyValue::Floats(fs) => fs.len().saturating_mul(16),
        PropertyValue::Boolean(_) | PropertyValue::Integer(_) => 16,
    };
    total.saturating_add(val_bytes)
}

/// Counts all properties in a [`Component`] subtree recursively.
#[must_use]
pub(crate) fn count_component_properties(comp: &Component) -> usize {
    let mut count = 0usize;
    for child in comp.children() {
        match child {
            Child::Property(_) => count = count.saturating_add(1),
            Child::Component(c) => count = count.saturating_add(count_component_properties(c)),
        }
    }
    count
}

/// Generates a random version-4 UUID string (`xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx`).
///
/// Mirrors PHP's `Sabre\VObject\UUIDUtil::getUUID`.
#[must_use]
pub fn generate_uuid() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0u128, |d| d.as_nanos());
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut s1 = (nanos as u64) ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut s2 = ((nanos >> 64) as u64) ^ seq.wrapping_mul(0xBF58_476D_1CE4_E5B9);

    // SplitMix64 mixing for non-cryptographic UUIDv4 generation (matches PHP mt_rand usage).
    let mix = |x: &mut u64| -> u64 {
        *x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *x;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    let hi = mix(&mut s1);
    let lo = mix(&mut s2);

    let time_low = (hi >> 32) as u32;
    let time_mid = ((hi >> 16) & 0xFFFF) as u16;
    let time_hi_and_version = ((hi & 0x0FFF) as u16) | 0x4000;
    let clk_seq = (((lo >> 48) & 0x3FFF) as u16) | 0x8000;
    let node = lo & 0xFFFF_FFFF_FFFF;

    format!("{time_low:08x}-{time_mid:04x}-{time_hi_and_version:04x}-{clk_seq:04x}-{node:012x}")
}

/// Validates whether a string is formatted as a standard 36-character hyphenated UUID.
///
/// Mirrors PHP's `Sabre\VObject\UUIDUtil::validateUUID`.
#[must_use]
pub fn validate_uuid(uuid: &str) -> bool {
    let bytes = uuid.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (idx, &b) in bytes.iter().enumerate() {
        match idx {
            8 | 13 | 18 | 23 => {
                if b != b'-' {
                    return false;
                }
            }
            _ => {
                if !b.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    true
}

/// Formats the current UTC timestamp as `YYYYMMDDTHHMMSSZ`.
#[must_use]
pub(crate) fn now_utc_ical() -> String {
    let ts = jiff::Timestamp::now();
    let z = ts.to_zoned_datetime(jiff::tz::TimeZone::UTC);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        z.year(),
        z.month(),
        z.day(),
        z.hour(),
        z.minute(),
        z.second()
    )
}
