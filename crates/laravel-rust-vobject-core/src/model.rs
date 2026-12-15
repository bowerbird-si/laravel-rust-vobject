//! Core VObject DOM types: `Document`, `Component`, `Property`, `Parameter`, `DocumentType`,
//! and `ValueType`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use jiff::ZonedDateTime;
use jiff::tz::TimeZone;

use crate::datetime::{DateTimeParser, Duration, ParsedDateOrDuration};
use crate::error::VObjectError;
use crate::timezone::TimeZoneUtil;
use crate::util::{DEFAULT_PRODID, generate_uuid, now_utc_ical};

/// Document type constant matching `Sabre\VObject\Document::*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[repr(u8)]
pub enum DocumentType {
    /// Unknown document type (`Document::UNKNOWN = 1`).
    Unknown = 1,
    /// vCalendar 1.0 (`Document::VCALENDAR10 = 2`).
    VCalendar10 = 2,
    /// iCalendar 2.0 (`Document::ICALENDAR20 = 3`).
    ICalendar20 = 3,
    /// vCard 2.1 (`Document::VCARD21 = 4`).
    VCard21 = 4,
    /// vCard 3.0 (`Document::VCARD30 = 5`).
    VCard30 = 5,
    /// vCard 4.0 (`Document::VCARD40 = 6`).
    VCard40 = 6,
}

impl DocumentType {
    /// Returns the numeric code matching `Sabre\VObject\Document::*`.
    #[must_use]
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// Converts a PHP `Document::*` constant into a `DocumentType`.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Unknown),
            2 => Some(Self::VCalendar10),
            3 => Some(Self::ICalendar20),
            4 => Some(Self::VCard21),
            5 => Some(Self::VCard30),
            6 => Some(Self::VCard40),
            _ => None,
        }
    }
}

/// Property value type matching `Sabre\VObject\Property\*::getValueType()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValueType {
    /// `BINARY` (base64-encoded bytes).
    Binary,
    /// `BOOLEAN` (`TRUE` / `FALSE`).
    Boolean,
    /// `CAL-ADDRESS` (RFC 5545 calendar user address).
    CalAddress,
    /// `DATE` (iCalendar `YYYYMMDD`).
    Date,
    /// `DATE-TIME` (iCalendar `YYYYMMDDTHHMMSS[Z]`).
    DateTime,
    /// `DURATION` (iCalendar duration).
    Duration,
    /// `FLOAT` (semicolon-separated floats such as `GEO`).
    Float,
    /// `INTEGER` (signed integer).
    Integer,
    /// `PERIOD` (`start/end` or `start/duration`).
    Period,
    /// `RECUR` (key=value recurrence rule parts).
    Recur,
    /// `TEXT` (multi-value or structured text).
    Text,
    /// `TEXT` single flat text (no semicolon split on QP).
    FlatText,
    /// `TIME` (vCard/iCalendar time).
    Time,
    /// `UNKNOWN` (unmapped property value).
    Unknown,
    /// `URI` (URI / URL).
    Uri,
    /// `UTC-OFFSET` (`+HHMM` / `-HHMM`).
    UtcOffset,
    /// vCard `DATE`.
    VCardDate,
    /// vCard `DATE-TIME`.
    VCardDateTime,
    /// vCard `DATE-AND-OR-TIME`.
    VCardDateAndOrTime,
    /// vCard `TIMESTAMP`.
    VCardTimeStamp,
    /// vCard `LANGUAGE-TAG`.
    VCardLanguageTag,
    /// vCard `PHONE-NUMBER` (vCard 3.0).
    VCardPhoneNumber,
}

impl ValueType {
    /// Returns the uppercase RFC/sabre value type token (`"TEXT"`, `"DATE-TIME"`, etc.).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Binary => "BINARY",
            Self::Boolean => "BOOLEAN",
            Self::CalAddress => "CAL-ADDRESS",
            Self::Date | Self::VCardDate => "DATE",
            Self::DateTime | Self::VCardDateTime => "DATE-TIME",
            Self::Duration => "DURATION",
            Self::Float => "FLOAT",
            Self::Integer => "INTEGER",
            Self::Period => "PERIOD",
            Self::Recur => "RECUR",
            Self::Text | Self::FlatText => "TEXT",
            Self::Time => "TIME",
            Self::Unknown => "UNKNOWN",
            Self::Uri => "URI",
            Self::UtcOffset => "UTC-OFFSET",
            Self::VCardDateAndOrTime => "DATE-AND-OR-TIME",
            Self::VCardTimeStamp => "TIMESTAMP",
            Self::VCardLanguageTag => "LANGUAGE-TAG",
            Self::VCardPhoneNumber => "PHONE-NUMBER",
        }
    }

    /// Resolves a `VALUE=` parameter string in an iCalendar document.
    #[must_use]
    pub fn from_ical_value_param(param: &str) -> Option<Self> {
        match param.to_ascii_uppercase().as_str() {
            "BINARY" => Some(Self::Binary),
            "BOOLEAN" => Some(Self::Boolean),
            "CAL-ADDRESS" => Some(Self::CalAddress),
            "DATE" => Some(Self::Date),
            "DATE-TIME" => Some(Self::DateTime),
            "DURATION" => Some(Self::Duration),
            "FLOAT" => Some(Self::Float),
            "INTEGER" => Some(Self::Integer),
            "PERIOD" => Some(Self::Period),
            "RECUR" => Some(Self::Recur),
            "TEXT" => Some(Self::Text),
            "TIME" => Some(Self::Time),
            "UNKNOWN" => Some(Self::Unknown),
            "URI" => Some(Self::Uri),
            "UTC-OFFSET" => Some(Self::UtcOffset),
            _ => None,
        }
    }

    /// Resolves a `VALUE=` parameter string in a vCard document.
    #[must_use]
    pub fn from_vcard_value_param(param: &str) -> Option<Self> {
        match param.to_ascii_uppercase().as_str() {
            "BINARY" => Some(Self::Binary),
            "BOOLEAN" => Some(Self::Boolean),
            "CONTENT-ID" => Some(Self::FlatText),
            "DATE" => Some(Self::VCardDate),
            "DATE-TIME" => Some(Self::VCardDateTime),
            "DATE-AND-OR-TIME" => Some(Self::VCardDateAndOrTime),
            "FLOAT" => Some(Self::Float),
            "INTEGER" => Some(Self::Integer),
            "LANGUAGE-TAG" => Some(Self::VCardLanguageTag),
            "PHONE-NUMBER" => Some(Self::VCardPhoneNumber),
            "TIMESTAMP" => Some(Self::VCardTimeStamp),
            "TEXT" => Some(Self::Text),
            "TIME" => Some(Self::Time),
            "UNKNOWN" => Some(Self::Unknown),
            "URI" | "URL" => Some(Self::Uri),
            "UTC-OFFSET" => Some(Self::UtcOffset),
            _ => None,
        }
    }

    /// Returns the default `ValueType` for a property name in an iCalendar document.
    #[must_use]
    pub fn default_for_ical_property(name: &str) -> Self {
        match name {
            "CALSCALE" | "METHOD" | "PRODID" | "VERSION" | "CLASS" | "COMMENT" | "DESCRIPTION"
            | "LOCATION" | "STATUS" | "SUMMARY" | "TRANSP" | "TZID" | "TZNAME" | "CONTACT" | "RELATED-TO"
            | "UID" | "ACTION" => Self::FlatText,
            "ATTACH" | "TZURL" | "URL" => Self::Uri,
            "CATEGORIES" | "RESOURCES" | "REQUEST-STATUS" | "ALARM-AGENT" | "PROXIMITY" | "BUSYTYPE" => {
                Self::Text
            }
            "GEO" => Self::Float,
            "PERCENT-COMPLETE" | "PRIORITY" | "REPEAT" | "SEQUENCE" => Self::Integer,
            "COMPLETED" | "DTEND" | "DUE" | "DTSTART" | "RECURRENCE-ID" | "EXDATE" | "RDATE" | "CREATED"
            | "DTSTAMP" | "LAST-MODIFIED" | "ACKNOWLEDGED" => Self::DateTime,
            "DURATION" | "TRIGGER" => Self::Duration,
            "FREEBUSY" => Self::Period,
            "TZOFFSETFROM" | "TZOFFSETTO" => Self::UtcOffset,
            "ATTENDEE" | "ORGANIZER" => Self::CalAddress,
            "RRULE" | "EXRULE" => Self::Recur,
            "DEFAULT-ALARM" => Self::Boolean,
            _ => Self::Unknown,
        }
    }

    /// Returns the default `ValueType` for a property name in a vCard document.
    #[must_use]
    pub fn default_for_vcard_property(name: &str, doc_type: DocumentType) -> Self {
        let base = match name {
            "N" | "ADR" | "ORG" | "TZ" | "CATEGORIES" | "NICKNAME" | "CLIENTPIDMAP" | "GENDER" => Self::Text,
            "FN" | "LABEL" | "TEL" | "EMAIL" | "MAILER" | "GEO" | "TITLE" | "ROLE" | "NOTE" | "SOUND"
            | "UID" | "VERSION" | "KEY" | "SORT-STRING" | "PRODID" | "CLASS" | "XML" | "KIND"
            | "BIRTHPLACE" | "DEATHPLACE" | "EXPERTISE" | "HOBBY" | "INTEREST" | "ORG-DIRECTORY" => {
                Self::FlatText
            }
            "PHOTO" | "LOGO" => Self::Binary,
            "BDAY" | "ANNIVERSARY" | "DEATHDATE" => Self::VCardDateAndOrTime,
            "REV" => Self::VCardTimeStamp,
            "URL" | "FBURL" | "CAPURI" | "CALURI" | "CALADRURI" | "IMPP" | "SOURCE" | "MEMBER"
            | "RELATED" => Self::Uri,
            "LANG" => Self::VCardLanguageTag,
            _ => Self::Unknown,
        };
        if base == Self::Binary && doc_type == DocumentType::VCard40 {
            Self::Uri
        } else {
            base
        }
    }
}

/// Property parameter (`KEY=VAL1,VAL2`), matching `Sabre\VObject\Parameter`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    /// Uppercase parameter name (e.g. `"TYPE"`, `"TZID"`, `"VALUE"`).
    pub name: String,
    /// Parameter values (multiple values separated by `,` when serialized).
    pub values: Vec<String>,
    /// True when parsed as a vCard 2.1 nameless parameter (e.g. `;WORK;PREF`).
    pub no_name: bool,
}

impl Parameter {
    /// Creates a new parameter with a single value (or empty if `value` is `None`).
    #[must_use]
    pub fn new(name: impl Into<String>, value: Option<String>) -> Self {
        let values = match value {
            Some(v) => vec![v],
            None => Vec::new(),
        };
        Self {
            name: name.into().to_ascii_uppercase(),
            values,
            no_name: false,
        }
    }

    /// Creates a new parameter from multiple parts.
    #[must_use]
    pub fn from_parts(name: impl Into<String>, values: Vec<String>) -> Self {
        Self {
            name: name.into().to_ascii_uppercase(),
            values,
            no_name: false,
        }
    }

    /// Creates a parameter from a vCard 2.1 nameless token using [`Self::guess_parameter_name_by_value`].
    #[must_use]
    pub fn from_nameless(token: &str) -> Self {
        let guessed = Self::guess_parameter_name_by_value(token);
        if guessed.is_empty() {
            Self {
                name: token.to_ascii_uppercase(),
                values: Vec::new(),
                no_name: false,
            }
        } else {
            Self {
                name: guessed.to_owned(),
                values: vec![token.to_owned()],
                no_name: true,
            }
        }
    }

    /// Deduces the parameter name for a vCard 2.1 nameless parameter value.
    ///
    /// Mirrors PHP's `Parameter::guessParameterNameByValue`.
    #[must_use]
    pub fn guess_parameter_name_by_value(value: &str) -> &'static str {
        match value.to_ascii_uppercase().as_str() {
            "7-BIT" | "QUOTED-PRINTABLE" | "BASE64" => "ENCODING",
            "WORK" | "HOME" | "PREF" | "DOM" | "INTL" | "POSTAL" | "PARCEL" | "VOICE" | "FAX" | "MSG"
            | "CELL" | "PAGER" | "BBS" | "MODEM" | "CAR" | "ISDN" | "VIDEO" | "AOL" | "APPLELINK"
            | "ATTMAIL" | "CIS" | "EWORLD" | "INTERNET" | "IBMMAIL" | "MCIMAIL" | "POWERSHARE"
            | "PRODIGY" | "TLX" | "X400" | "GIF" | "CGM" | "WMF" | "BMP" | "DIB" | "PICT" | "TIFF"
            | "PDF" | "PS" | "JPEG" | "MPEG" | "MPEG2" | "AVI" | "QTIME" | "WAVE" | "PCM" | "AIFF"
            | "X509" | "PGP" => "TYPE",
            "INLINE" | "URL" | "CONTENT-ID" | "CID" => "VALUE",
            _ => "",
        }
    }

    /// Returns the joined value (`"VAL1,VAL2"`), or `None` if no values exist.
    #[must_use]
    pub fn value(&self) -> Option<String> {
        if self.values.is_empty() {
            None
        } else {
            Some(self.values.join(","))
        }
    }

    /// Returns all parts of this parameter.
    #[must_use]
    pub fn parts(&self) -> &[String] {
        &self.values
    }

    /// Replaces the parameter's value with a single value.
    pub fn set_value(&mut self, value: impl Into<String>) {
        self.values = vec![value.into()];
    }

    /// Replaces all values of this parameter.
    pub fn set_parts(&mut self, parts: Vec<String>) {
        self.values = parts;
    }

    /// Appends a single value to this parameter.
    pub fn add_value(&mut self, value: impl Into<String>) {
        self.values.push(value.into());
    }

    /// Case-insensitive membership check matching PHP's `Parameter::has`.
    #[must_use]
    pub fn has(&self, needle: &str) -> bool {
        self.values.iter().any(|v| v.eq_ignore_ascii_case(needle))
    }

    /// Serializes this parameter to MimeDir format (`NAME=VAL` or vCard 2.1 nameless).
    ///
    /// Mirrors PHP's `Parameter::serialize` including RFC 6868 quoting.
    #[must_use]
    pub fn serialize(&self, doc_type: DocumentType) -> String {
        if self.values.is_empty() {
            return format!("{}=", self.name);
        }
        if doc_type == DocumentType::VCard21 && self.no_name {
            return self.values.join(";");
        }
        let mut out = String::with_capacity(self.name.len() + 16);
        out.push_str(&self.name);
        out.push('=');
        for (idx, item) in self.values.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let needs_quote = item
                .bytes()
                .any(|b| matches!(b, b'\n' | b'"' | b':' | b';' | b'^' | b',' | b'+'));
            if !needs_quote {
                out.push_str(item);
            } else {
                out.push('"');
                for ch in item.chars() {
                    match ch {
                        '^' => out.push_str("^^"),
                        '\n' => out.push_str("^n"),
                        '"' => out.push_str("^'"),
                        other => out.push(other),
                    }
                }
                out.push('"');
            }
        }
        out
    }
}

/// Stored property value representation.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValue {
    /// One or more text/string parts (used by Text, FlatText, DateTime, Period, Duration, Uri,
    /// Time, UtcOffset, Unknown, VCard date/time/language/phone).
    Parts(Vec<String>),
    /// Raw decoded bytes (used by `BINARY`).
    Binary(Vec<u8>),
    /// Boolean value (used by `BOOLEAN`).
    Boolean(bool),
    /// Floating-point parts (used by `FLOAT` such as `GEO`).
    Floats(Vec<f64>),
    /// Integer value (used by `INTEGER`).
    Integer(i64),
    /// Ordered key-value recurrence parts (used by `RECUR`: `RRULE`, `EXRULE`).
    Recur(Vec<(String, Vec<String>)>),
    /// Raw unvalidated bytes preserved when MimeDir input contained non-UTF-8 bytes so
    /// `validate()` / `validate(REPAIR)` can inspect and repair them cleanly.
    RawBytes(Vec<u8>),
}

/// Structured text properties separated by `;` (matching `Property\Text::$structuredValues`).
pub(crate) fn is_structured_text_property(name: &str) -> bool {
    matches!(
        name,
        "N" | "ADR" | "ORG" | "GENDER" | "CLIENTPIDMAP" | "REQUEST-STATUS"
    )
}

/// Minimum part counts for structured vCard properties (matching `Property\Text::$minimumPropertyValues`).
pub(crate) fn minimum_property_values(name: &str) -> Option<usize> {
    match name {
        "N" => Some(5),
        "ADR" => Some(7),
        _ => None,
    }
}

/// A VObject property (`[GROUP.]NAME[;PARAM=VAL]:VALUE`), matching `Sabre\VObject\Property`.
#[derive(Debug, Clone, PartialEq)]
pub struct Property {
    /// Uppercase property name (e.g. `"DTSTART"`, `"SUMMARY"`, `"FN"`).
    pub name: String,
    /// Optional vCard property group prefix (original case preserved, e.g. `"ITEM1"`).
    pub group: Option<String>,
    /// Value type determining escaping, serialization, JSON, XML, and validation behavior.
    pub value_type: ValueType,
    /// Stored value.
    pub value: PropertyValue,
    /// Insertion-ordered parameters (case-insensitive names).
    pub parameters: Vec<Parameter>,
    /// 1-based line number from the source MimeDir file, when parsed.
    pub line_index: Option<usize>,
    /// Original unfolded line string from the source MimeDir file, when parsed.
    pub line_string: Option<String>,
}

impl Property {
    /// Creates a new property with a string value.
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>, value_type: ValueType) -> Self {
        let (group, clean_name) = split_group_name(&name.into());
        let mut prop = Self {
            name: clean_name,
            group,
            value_type,
            value: PropertyValue::Parts(Vec::new()),
            parameters: Vec::new(),
            line_index: None,
            line_string: None,
        };
        prop.set_text_value(value.into());
        prop
    }

    /// Creates a new property from multiple string parts.
    #[must_use]
    pub fn from_parts(name: impl Into<String>, parts: Vec<String>, value_type: ValueType) -> Self {
        let (group, clean_name) = split_group_name(&name.into());
        Self {
            name: clean_name,
            group,
            value_type,
            value: PropertyValue::Parts(parts),
            parameters: Vec::new(),
            line_index: None,
            line_string: None,
        }
    }

    /// Sets the value from a single string, parsing typed representations when applicable.
    pub fn set_text_value(&mut self, val: String) {
        match self.value_type {
            ValueType::Binary => {
                self.value = PropertyValue::Binary(val.into_bytes());
            }
            ValueType::Boolean => {
                self.value = PropertyValue::Boolean(val.eq_ignore_ascii_case("TRUE"));
            }
            ValueType::Integer => {
                self.value = PropertyValue::Integer(val.trim().parse::<i64>().unwrap_or(0));
            }
            ValueType::Float => {
                let floats = val
                    .split(';')
                    .map(|p| p.trim().parse::<f64>().unwrap_or(0.0))
                    .collect();
                self.value = PropertyValue::Floats(floats);
            }
            ValueType::Recur => {
                if let Ok(parts) = parse_recur_string(&val) {
                    self.value = PropertyValue::Recur(parts);
                } else {
                    self.value = PropertyValue::Parts(vec![val]);
                }
            }
            _ => {
                self.value = PropertyValue::Parts(vec![val]);
            }
        }
    }

    /// Returns the effective value type string (`"DATE"`, `"DATE-TIME"`, `"TEXT"`, etc.),
    /// respecting `VALUE=DATE` on iCalendar `DateTime` properties.
    #[must_use]
    pub fn effective_value_type(&self) -> ValueType {
        if self.value_type == ValueType::DateTime
            && self
                .param_value("VALUE")
                .is_some_and(|v| v.eq_ignore_ascii_case("DATE"))
        {
            ValueType::Date
        } else {
            self.value_type
        }
    }

    /// Returns the RFC value type name (`"TEXT"`, `"DATE-TIME"`, `"DATE"`, etc.).
    #[must_use]
    pub fn value_type_name(&self) -> &'static str {
        self.effective_value_type().as_str()
    }

    /// Returns the delimiter used for multi-value MimeDir serialization.
    #[must_use]
    pub fn delimiter(&self) -> &'static str {
        match self.value_type {
            ValueType::Text => {
                if is_structured_text_property(&self.name) {
                    ";"
                } else {
                    ","
                }
            }
            ValueType::FlatText
            | ValueType::DateTime
            | ValueType::Date
            | ValueType::Duration
            | ValueType::Period => ",",
            ValueType::Float => ";",
            ValueType::Binary
            | ValueType::Boolean
            | ValueType::CalAddress
            | ValueType::Integer
            | ValueType::Recur
            | ValueType::Time
            | ValueType::Unknown
            | ValueType::Uri
            | ValueType::UtcOffset
            | ValueType::VCardDate
            | ValueType::VCardDateTime
            | ValueType::VCardDateAndOrTime
            | ValueType::VCardTimeStamp
            | ValueType::VCardLanguageTag
            | ValueType::VCardPhoneNumber => "",
        }
    }

    /// Looks up a parameter by name (case-insensitive).
    #[must_use]
    pub fn param(&self, name: &str) -> Option<&Parameter> {
        self.parameters.iter().find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Looks up a parameter mutably by name (case-insensitive).
    pub fn param_mut(&mut self, name: &str) -> Option<&mut Parameter> {
        self.parameters
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Returns the joined string value of a parameter, if present.
    #[must_use]
    pub fn param_value(&self, name: &str) -> Option<String> {
        self.param(name).and_then(Parameter::value)
    }

    /// Sets (replaces or inserts) a named parameter with a single value.
    pub fn set_param(&mut self, name: impl Into<String>, value: impl Into<String>) {
        let upper = name.into().to_ascii_uppercase();
        if let Some(existing) = self.param_mut(&upper) {
            existing.set_value(value);
            existing.no_name = false;
        } else {
            self.parameters.push(Parameter::new(upper, Some(value.into())));
        }
    }

    /// Sets (replaces or inserts) a named parameter with multiple values.
    pub fn set_param_parts(&mut self, name: impl Into<String>, values: Vec<String>) {
        let upper = name.into().to_ascii_uppercase();
        if let Some(existing) = self.param_mut(&upper) {
            existing.set_parts(values);
            existing.no_name = false;
        } else {
            self.parameters.push(Parameter::from_parts(upper, values));
        }
    }

    /// Adds a parameter value (merging if the parameter already exists, matching PHP `Property::add`).
    pub fn add_param(&mut self, name: Option<&str>, value: &str) {
        match name {
            None => {
                let param = Parameter::from_nameless(value);
                if let Some(existing) = self.param_mut(&param.name) {
                    for v in param.values {
                        existing.add_value(v);
                    }
                } else {
                    self.parameters.push(param);
                }
            }
            Some(n) => {
                let upper = n.to_ascii_uppercase();
                if let Some(existing) = self.param_mut(&upper) {
                    existing.add_value(value);
                } else {
                    self.parameters
                        .push(Parameter::new(upper, Some(value.to_owned())));
                }
            }
        }
    }

    /// Removes a parameter by name (case-insensitive).
    pub fn remove_param(&mut self, name: &str) {
        self.parameters.retain(|p| !p.name.eq_ignore_ascii_case(name));
    }

    /// Returns the singular string value of this property (matching PHP `Property::getValue()`).
    #[must_use]
    pub fn value_string(&self) -> String {
        match &self.value {
            PropertyValue::Parts(parts) => match parts.len() {
                0 => String::new(),
                1 => parts[0].clone(),
                _ => self.raw_mime_dir_value(),
            },
            PropertyValue::Binary(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            PropertyValue::Boolean(b) => {
                if *b {
                    "TRUE".to_owned()
                } else {
                    "FALSE".to_owned()
                }
            }
            PropertyValue::Floats(fs) => {
                if fs.len() == 1 {
                    format_php_float(fs[0])
                } else {
                    self.raw_mime_dir_value()
                }
            }
            PropertyValue::Integer(n) => n.to_string(),
            PropertyValue::Recur(_) => self.raw_mime_dir_value(),
            PropertyValue::RawBytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        }
    }

    /// Returns the string parts of this property (matching PHP `Property::getParts()`).
    #[must_use]
    pub fn parts(&self) -> Vec<String> {
        match &self.value {
            PropertyValue::Parts(p) => p.clone(),
            PropertyValue::Binary(b) => vec![String::from_utf8_lossy(b).into_owned()],
            PropertyValue::Boolean(b) => vec![if *b { "TRUE" } else { "FALSE" }.to_owned()],
            PropertyValue::Floats(fs) => fs.iter().map(|&f| format_php_float(f)).collect(),
            PropertyValue::Integer(n) => vec![n.to_string()],
            PropertyValue::Recur(pairs) => pairs
                .iter()
                .map(|(k, vs)| format!("{k}={}", vs.join(",")))
                .collect(),
            PropertyValue::RawBytes(b) => vec![String::from_utf8_lossy(b).into_owned()],
        }
    }

    /// Returns the raw binary bytes if this is a `BINARY` property.
    #[must_use]
    pub fn as_binary(&self) -> Option<&[u8]> {
        match &self.value {
            PropertyValue::Binary(b) => Some(b),
            _ => None,
        }
    }

    /// Returns the structured RRULE key-value pairs if this is a `RECUR` property.
    #[must_use]
    pub fn as_recur_parts(&self) -> Option<&[(String, Vec<String>)]> {
        match &self.value {
            PropertyValue::Recur(r) => Some(r),
            _ => None,
        }
    }

    /// Returns the normalized calendar user address (matching PHP `CalAddress::getNormalizedValue()`).
    #[must_use]
    pub fn normalized_cal_address(&self) -> String {
        let input = self.value_string();
        let Some((scheme, rest)) = input.split_once(':') else {
            return input;
        };
        if scheme.is_empty() {
            return input;
        }
        let scheme_lower = scheme.to_ascii_lowercase();
        if scheme_lower == "mailto" {
            format!("{scheme_lower}:{}", rest.to_ascii_lowercase())
        } else {
            format!("{scheme_lower}:{rest}")
        }
    }

    /// Returns `true` if this iCalendar date/time property includes a time component
    /// (matching PHP `ICalendar\DateTime::hasTime()`).
    #[must_use]
    pub fn has_time(&self) -> bool {
        self.effective_value_type() != ValueType::Date
    }

    /// Returns `true` if this iCalendar date/time property is floating (no `TZID` and no `Z`,
    /// or `VALUE=DATE`). Matches PHP `ICalendar\DateTime::isFloating()`.
    #[must_use]
    pub fn is_floating(&self) -> bool {
        !self.has_time() || (self.param("TZID").is_none() && !self.value_string().contains('Z'))
    }

    /// Parses all date-time values of an iCalendar `DATE-TIME` / `DATE` property.
    ///
    /// Mirrors PHP's `ICalendar\DateTime::getDateTimes($timeZone)`.
    pub fn get_datetimes(
        &self,
        reference_tz: Option<&TimeZone>,
        vcalendar: Option<&Component>,
    ) -> Result<Vec<ZonedDateTime>, VObjectError> {
        let resolved_tz = if let Some(tzid) = self.param_value("TZID") {
            Some(TimeZoneUtil::get_timezone(&tzid, vcalendar, false)?.zone)
        } else {
            reference_tz.cloned()
        };
        let tz_ref = resolved_tz.as_ref();
        let mut out = Vec::new();
        for part in self.parts() {
            match DateTimeParser::parse(&part, tz_ref)? {
                ParsedDateOrDuration::DateTime(z) => out.push(z),
                ParsedDateOrDuration::Duration(_) => {
                    return Err(VObjectError::InvalidData(format!(
                        "expected date/time, got duration: {part}"
                    )));
                }
            }
        }
        Ok(out)
    }

    /// Parses the first date-time value of an iCalendar `DATE-TIME` / `DATE` property.
    pub fn get_datetime(
        &self,
        reference_tz: Option<&TimeZone>,
        vcalendar: Option<&Component>,
    ) -> Result<Option<ZonedDateTime>, VObjectError> {
        let dts = self.get_datetimes(reference_tz, vcalendar)?;
        Ok(dts.into_iter().next())
    }

    /// Sets an iCalendar `DATE-TIME` / `DATE` property from a slice of `ZonedDateTime` values.
    ///
    /// Mirrors PHP's `ICalendar\DateTime::setDateTimes($dt, $isFloating)`.
    pub fn set_datetimes(&mut self, dts: &[ZonedDateTime], is_floating: bool) {
        let mut values = Vec::with_capacity(dts.len());
        if self.has_time() {
            let mut ref_tz: Option<TimeZone> = None;
            let mut is_utc = false;
            for dt in dts {
                if is_floating {
                    values.push(format!(
                        "{:04}{:02}{:02}T{:02}{:02}{:02}",
                        dt.year(),
                        dt.month(),
                        dt.day(),
                        dt.hour(),
                        dt.minute(),
                        dt.second()
                    ));
                    continue;
                }
                let adjusted = match &ref_tz {
                    None => {
                        let tz = dt.time_zone().clone();
                        let tz_name = tz.iana_name().unwrap_or("");
                        is_utc = tz == TimeZone::UTC || matches!(tz_name, "UTC" | "GMT" | "Z" | "Etc/UTC");
                        if !is_utc && !tz_name.is_empty() {
                            self.set_param("TZID", tz_name);
                        }
                        ref_tz = Some(tz);
                        dt.clone()
                    }
                    Some(tz) => dt.with_time_zone(tz.clone()),
                };
                if is_utc {
                    values.push(format!(
                        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
                        adjusted.year(),
                        adjusted.month(),
                        adjusted.day(),
                        adjusted.hour(),
                        adjusted.minute(),
                        adjusted.second()
                    ));
                } else {
                    values.push(format!(
                        "{:04}{:02}{:02}T{:02}{:02}{:02}",
                        adjusted.year(),
                        adjusted.month(),
                        adjusted.day(),
                        adjusted.hour(),
                        adjusted.minute(),
                        adjusted.second()
                    ));
                }
            }
            if is_utc || is_floating {
                self.remove_param("TZID");
            }
        } else {
            for dt in dts {
                values.push(format!("{:04}{:02}{:02}", dt.year(), dt.month(), dt.day()));
            }
            self.remove_param("TZID");
        }
        self.value = PropertyValue::Parts(values);
    }

    /// Parses an iCalendar `DURATION` property into a [`Duration`].
    pub fn get_duration(&self) -> Result<Duration, VObjectError> {
        DateTimeParser::parse_duration(&self.value_string())
    }

    /// Returns the raw MimeDir-encoded property value (escaped, unfolded).
    ///
    /// Mirrors PHP's `Property::getRawMimeDirValue()`.
    #[must_use]
    pub fn raw_mime_dir_value(&self) -> String {
        match (&self.value_type, &self.value) {
            (_, PropertyValue::RawBytes(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
            (ValueType::Binary, PropertyValue::Binary(bytes)) => BASE64.encode(bytes),
            (ValueType::Boolean, PropertyValue::Boolean(b)) => if *b { "TRUE" } else { "FALSE" }.to_owned(),
            (ValueType::Integer, PropertyValue::Integer(n)) => n.to_string(),
            (ValueType::Float, PropertyValue::Floats(fs)) => fs
                .iter()
                .map(|&f| format_php_float(f))
                .collect::<Vec<_>>()
                .join(";"),
            (ValueType::Recur, PropertyValue::Recur(pairs)) => pairs
                .iter()
                .map(|(k, vs)| format!("{}={}", k.to_ascii_uppercase(), vs.join(",").to_ascii_uppercase()))
                .collect::<Vec<_>>()
                .join(";"),
            (ValueType::Uri, PropertyValue::Parts(parts)) => {
                let v = parts.first().map_or("", String::as_str);
                v.replace(',', "\\,")
            }
            (ValueType::Text | ValueType::FlatText, PropertyValue::Parts(parts)) => {
                let mut padded = parts.clone();
                if let Some(min) = minimum_property_values(&self.name)
                    && padded.len() < min
                {
                    padded.resize(min, String::new());
                }
                let escaped: Vec<String> = padded.iter().map(|item| escape_text_value(item)).collect();
                escaped.join(self.delimiter())
            }
            (ValueType::Unknown, PropertyValue::Parts(parts)) => {
                let escaped: Vec<String> = parts.iter().map(|p| escape_text_value(p)).collect();
                escaped.join(",")
            }
            (_, PropertyValue::Parts(parts)) => parts.join(self.delimiter()),
            _ => self.value_string(),
        }
    }

    /// Returns the effective parameters for serialization (adding `VALUE=URI` for `URL`/`PHOTO`
    /// URI properties when absent, matching `Property\Uri::parameters()`).
    #[must_use]
    pub fn effective_parameters(&self) -> Vec<Parameter> {
        let mut params = self.parameters.clone();
        if self.value_type == ValueType::Uri
            && matches!(self.name.as_str(), "URL" | "PHOTO")
            && !params.iter().any(|p| p.name.eq_ignore_ascii_case("VALUE"))
        {
            params.push(Parameter::new("VALUE", Some("URI".to_owned())));
        }
        params
    }

    /// Serializes this property to MimeDir format with 75-octet UTF-8-safe folding.
    ///
    /// Mirrors PHP's `Property::serialize()` and `Property\Text::serialize()` (including vCard 2.1
    /// `QUOTED-PRINTABLE` encoding).
    #[must_use]
    pub fn serialize(&self, doc_type: DocumentType) -> String {
        if doc_type == DocumentType::VCard21
            && matches!(
                self.value_type,
                ValueType::Text | ValueType::FlatText | ValueType::Unknown
            )
        {
            return self.serialize_vcard21_text(doc_type);
        }

        let mut line = String::new();
        if let Some(g) = &self.group
            && !g.is_empty()
        {
            line.push_str(g);
            line.push('.');
        }
        line.push_str(&self.name);
        for param in self.effective_parameters() {
            line.push(';');
            line.push_str(&param.serialize(doc_type));
        }
        line.push(':');
        line.push_str(&self.raw_mime_dir_value());
        // Defense in depth: prevent raw CR/LF in non-text values or parameters from injecting
        // spoofed MimeDir lines when serializing cross-format (JSON/XML) or programmatic docs.
        if line.contains(['\r', '\n']) {
            line = line.replace('\r', "").replace('\n', "\\n");
        }
        fold_line(&line)
    }

    fn serialize_vcard21_text(&self, doc_type: DocumentType) -> String {
        let mut vals = self.parts();
        if let Some(min) = minimum_property_values(&self.name)
            && vals.len() < min
        {
            vals.resize(min, String::new());
        }
        let val = if vals.len() > 1 {
            vals.iter()
                .map(|v| v.replace(';', "\\;"))
                .collect::<Vec<_>>()
                .join(";")
        } else {
            vals.into_iter().next().unwrap_or_default()
        };

        let mut header = String::new();
        if let Some(g) = &self.group
            && !g.is_empty()
        {
            header.push_str(g);
            header.push('.');
        }
        header.push_str(&self.name);
        for param in &self.parameters {
            if param.value().as_deref() == Some("QUOTED-PRINTABLE") {
                continue;
            }
            header.push(';');
            header.push_str(&param.serialize(doc_type));
        }
        // Sanitize any raw CR/LF in vCard 2.1 property headers (group, name, parameters).
        if header.contains(['\r', '\n']) {
            header = header.replace(['\r', '\n'], "");
        }

        if val.contains('\n') || val.contains('\r') {
            header.push_str(";ENCODING=QUOTED-PRINTABLE:");
            let mut last_line = Some(header);
            let mut out = String::new();
            for &b in val.as_bytes() {
                let buf = last_line.get_or_insert_with(String::new);
                if (32..=126).contains(&b) && b != b'=' {
                    buf.push(b as char);
                } else {
                    buf.push_str(&format!("={b:02X}"));
                }
                if buf.len() >= 75 {
                    out.push_str(buf);
                    out.push_str("=\r\n ");
                    last_line = None;
                }
            }
            if let Some(rem) = last_line {
                out.push_str(&rem);
                out.push_str("\r\n");
            }
            return out;
        }

        header.push(':');
        header.push_str(&val);
        fold_line(&header)
    }
}

/// Splits an optional `GROUP.NAME` into `(Some(group), UPPERCASE_NAME)`.
#[must_use]
pub(crate) fn split_group_name(raw: &str) -> (Option<String>, String) {
    if let Some((g, n)) = raw.split_once('.') {
        (Some(g.to_owned()), n.to_ascii_uppercase())
    } else {
        (None, raw.to_ascii_uppercase())
    }
}

/// Escapes a text property part for MimeDir serialization.
#[must_use]
pub(crate) fn escape_text_value(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            other => out.push(other),
        }
    }
    out
}

/// Folds a single unfolded MimeDir line at 75 octets without splitting UTF-8 codepoints,
/// matching PHP `Property::serialize()`.
#[must_use]
pub(crate) fn fold_line(line: &str) -> String {
    let bytes = line.as_bytes();
    if bytes.is_empty() {
        return "\r\n".to_owned();
    }
    let mut out = String::with_capacity(bytes.len() + 8);
    let mut pos = 0usize;
    let mut is_first = true;

    while pos < bytes.len() {
        let max_chunk = if is_first { 75 } else { 74 };
        let mut end = (pos + max_chunk).min(bytes.len());
        // Never split inside a UTF-8 continuation byte (0x80..=0xBF).
        while end > pos && end < bytes.len() && (bytes[end] & 0xC0) == 0x80 {
            end -= 1;
        }
        if end == pos {
            // Single character wider than chunk (unreachable for max_chunk >= 74).
            end = (pos + 1).min(bytes.len());
            while end < bytes.len() && (bytes[end] & 0xC0) == 0x80 {
                end += 1;
            }
        }
        if !is_first {
            out.push(' ');
        }
        out.push_str(&line[pos..end]);
        out.push_str("\r\n");
        pos = end;
        is_first = false;
    }

    out
}

/// Formats an `f64` matching PHP's default float-to-string output (no trailing `.0` on integers).
#[must_use]
pub(crate) fn format_php_float(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{:.0}", v)
    } else {
        format!("{v}")
    }
}

/// Parses an RFC 5545 `RRULE` string into ordered `(KEY, Vec<VAL>)` pairs.
///
/// Mirrors PHP's `Property\ICalendar\Recur::stringToArray()`.
pub fn parse_recur_string(value: &str) -> Result<Vec<(String, Vec<String>)>, VObjectError> {
    let upper = value.to_ascii_uppercase();
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    const MAX_RRULE_PARTS: usize = 64;
    for part in upper.split(';') {
        if part.is_empty() {
            continue;
        }
        let mut split = part.split('=');
        let key = split.next().unwrap_or("");
        let val = split.next();
        if val.is_none() || split.next().is_some() {
            return Err(VObjectError::InvalidData(format!(
                "The supplied iCalendar RRULE part is incorrect: {part}"
            )));
        }
        let val = val.unwrap_or("");
        let items: Vec<String> = if val.contains(',') {
            val.split(',').map(str::to_owned).collect()
        } else {
            vec![val.to_owned()]
        };
        if let Some(&idx) = index.get(key) {
            out[idx].1 = items;
        } else {
            if out.len() >= MAX_RRULE_PARTS {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_parameters_per_property",
                    detail: format!("RRULE exceeded {MAX_RRULE_PARTS} distinct parts"),
                });
            }
            let idx = out.len();
            index.insert(key.to_owned(), idx);
            out.push((key.to_owned(), items));
        }
    }
    Ok(out)
}

/// A child node inside a [`Component`]: either a [`Property`] or a nested [`Component`].
#[derive(Debug, Clone, PartialEq)]
pub enum Child {
    /// A property child.
    Property(Property),
    /// A nested sub-component child.
    Component(Component),
}

impl Child {
    /// Returns the uppercase name of the child property or component.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Property(p) => &p.name,
            Self::Component(c) => &c.name,
        }
    }

    /// Returns `Some(&Property)` if this child is a property.
    #[must_use]
    pub fn as_property(&self) -> Option<&Property> {
        match self {
            Self::Property(p) => Some(p),
            Self::Component(_) => None,
        }
    }

    /// Returns `Some(&mut Property)` if this child is a property.
    pub fn as_property_mut(&mut self) -> Option<&mut Property> {
        match self {
            Self::Property(p) => Some(p),
            Self::Component(_) => None,
        }
    }

    /// Returns `Some(&Component)` if this child is a component.
    #[must_use]
    pub fn as_component(&self) -> Option<&Component> {
        match self {
            Self::Component(c) => Some(c),
            Self::Property(_) => None,
        }
    }

    /// Returns `Some(&mut Component)` if this child is a component.
    pub fn as_component_mut(&mut self) -> Option<&mut Component> {
        match self {
            Self::Component(c) => Some(c),
            Self::Property(_) => None,
        }
    }
}

/// A VObject component (`VCALENDAR`, `VEVENT`, `VTODO`, `VJOURNAL`, `VALARM`, `VTIMEZONE`,
/// `VFREEBUSY`, `VAVAILABILITY`, `AVAILABLE`, `VCARD`, etc.).
///
/// Mirrors PHP's `Sabre\VObject\Component`.
#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    /// Uppercase component name.
    pub name: String,
    /// Children stored in insertion order.
    pub children: Vec<Child>,
}

impl Component {
    /// Creates an empty component with the given name (normalized to uppercase).
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into().to_ascii_uppercase(),
            children: Vec::new(),
        }
    }

    /// Adds a property child.
    pub fn add_property(&mut self, prop: Property) {
        self.children.push(Child::Property(prop));
    }

    /// Adds a sub-component child.
    pub fn add_component(&mut self, comp: Component) {
        self.children.push(Child::Component(comp));
    }

    /// Adds a child (property or component).
    pub fn add_child(&mut self, child: Child) {
        self.children.push(child);
    }

    /// Replaces all properties matching `prop.name` (and group if any) with `prop`.
    pub fn set_property(&mut self, prop: Property) {
        self.remove(&prop.name);
        self.add_property(prop);
    }

    /// Removes all children matching `selector` (supports `"EMAIL"`, `"ITEM1.EMAIL"`, `".EMAIL"`,
    /// `"ITEM1."`). Mirrors PHP's `Component::remove(string)`.
    pub fn remove(&mut self, selector: &str) {
        let upper = selector.to_ascii_uppercase();
        if let Some((group_filter, name_filter)) = upper.split_once('.') {
            self.children.retain(|child| {
                let Child::Property(p) = child else {
                    return true;
                };
                let group_matches = p
                    .group
                    .as_deref()
                    .map(str::to_ascii_uppercase)
                    .unwrap_or_default()
                    == group_filter;
                let name_matches = name_filter.is_empty() || p.name == name_filter;
                !(group_matches && name_matches)
            });
        } else {
            self.children.retain(|c| c.name() != upper);
        }
    }

    /// Returns all children in insertion order.
    #[must_use]
    pub fn children(&self) -> &[Child] {
        &self.children
    }

    /// Returns an iterator over all direct properties in this component.
    pub fn properties(&self) -> impl Iterator<Item = &Property> {
        self.children.iter().filter_map(Child::as_property)
    }

    /// Returns an iterator over all direct sub-components in this component.
    pub fn components(&self) -> impl Iterator<Item = &Component> {
        self.children.iter().filter_map(Child::as_component)
    }

    /// Selects children matching `selector` (case-insensitive, group-aware: `"EMAIL"`,
    /// `"ITEM1.EMAIL"`, `".EMAIL"`, `"ITEM1."`).
    ///
    /// Mirrors PHP's `Component::select($name)`.
    #[must_use]
    pub fn select(&self, selector: &str) -> Vec<&Child> {
        let upper = selector.to_ascii_uppercase();
        let (group_filter, name_filter) = if let Some((g, n)) = upper.split_once('.') {
            (Some(g), if n.is_empty() { None } else { Some(n) })
        } else {
            (None, Some(upper.as_str()))
        };

        // Match sabre/vobject ordering: grouped by first appearance of each name!
        let mut out = Vec::new();
        for child in self.children_grouped_order() {
            if let Some(nf) = name_filter {
                if child.name() != nf {
                    continue;
                }
                if let Some(gf) = group_filter {
                    let Child::Property(p) = child else {
                        continue;
                    };
                    let pg = p
                        .group
                        .as_deref()
                        .map(str::to_ascii_uppercase)
                        .unwrap_or_default();
                    if pg != gf {
                        continue;
                    }
                }
                out.push(child);
            } else if let Some(gf) = group_filter
                && let Child::Property(p) = child
            {
                let pg = p
                    .group
                    .as_deref()
                    .map(str::to_ascii_uppercase)
                    .unwrap_or_default();
                if pg == gf {
                    out.push(child);
                }
            }
        }
        out
    }

    /// Selects matching direct properties by selector.
    #[must_use]
    pub fn select_properties(&self, selector: &str) -> Vec<&Property> {
        self.select(selector)
            .into_iter()
            .filter_map(Child::as_property)
            .collect()
    }

    /// Selects matching direct sub-components by uppercase name.
    #[must_use]
    pub fn select_components(&self, name: &str) -> Vec<&Component> {
        let upper = name.to_ascii_uppercase();
        self.components().filter(|c| c.name == upper).collect()
    }

    /// Returns the first property matching `name`.
    #[must_use]
    pub fn first_property(&self, name: &str) -> Option<&Property> {
        let upper = name.to_ascii_uppercase();
        self.properties().find(|p| p.name == upper)
    }

    /// Returns the first property mutably matching `name`.
    pub fn first_property_mut(&mut self, name: &str) -> Option<&mut Property> {
        let upper = name.to_ascii_uppercase();
        self.children
            .iter_mut()
            .filter_map(Child::as_property_mut)
            .find(|p| p.name == upper)
    }

    /// Returns the singular value of the first property matching `name`.
    #[must_use]
    pub fn first_property_value(&self, name: &str) -> Option<&str> {
        let prop = self.first_property(name)?;
        match &prop.value {
            PropertyValue::Parts(p) if p.len() == 1 => Some(&p[0]),
            _ => None,
        }
    }

    /// Returns the first sub-component matching `name`.
    #[must_use]
    pub fn first_component(&self, name: &str) -> Option<&Component> {
        let upper = name.to_ascii_uppercase();
        self.components().find(|c| c.name == upper)
    }

    /// Returns children ordered the same way PHP's `$this->children[$name][]` map iterates them:
    /// grouped by first-seen child name, preserving relative order within each group, in `O(N)`.
    pub(crate) fn children_grouped_order(&self) -> Vec<&Child> {
        let mut buckets: Vec<Vec<&Child>> = Vec::new();
        let mut index: HashMap<&str, usize> = HashMap::new();
        for child in &self.children {
            let n = child.name();
            if let Some(&bucket) = index.get(n) {
                buckets[bucket].push(child);
            } else {
                let bucket = buckets.len();
                index.insert(n, bucket);
                buckets.push(vec![child]);
            }
        }
        let mut ordered = Vec::with_capacity(self.children.len());
        for bucket in buckets {
            ordered.extend(bucket);
        }
        ordered
    }

    /// Serializes this component and its children to MimeDir format using `sabre/vobject`'s
    /// canonical ordering (`VERSION`, other properties, `VTIMEZONE`, other components).
    ///
    /// Mirrors PHP's `Component::serialize()`.
    #[must_use]
    pub fn serialize(&self, doc_type: DocumentType) -> String {
        let safe_name: String = self.name.chars().filter(|&c| !matches!(c, '\r' | '\n')).collect();
        let mut out = String::new();
        out.push_str("BEGIN:");
        out.push_str(&safe_name);
        out.push_str("\r\n");

        let grouped = self.children_grouped_order();
        let mut indexed: Vec<(usize, u64, &Child)> = grouped
            .into_iter()
            .enumerate()
            .map(|(idx, child)| {
                let category: u64 = match child {
                    Child::Property(p) if p.name == "VERSION" => 100_000_000,
                    Child::Property(_) => 200_000_000,
                    Child::Component(c) if c.name == "VTIMEZONE" => 300_000_000,
                    Child::Component(_) => 400_000_000,
                };
                (idx, category + idx as u64, child)
            })
            .collect();
        indexed.sort_by_key(|&(_, score, _)| score);

        for (_, _, child) in indexed {
            match child {
                Child::Property(p) => out.push_str(&p.serialize(doc_type)),
                Child::Component(c) => out.push_str(&c.serialize(doc_type)),
            }
        }

        out.push_str("END:");
        out.push_str(&safe_name);
        out.push_str("\r\n");
        out
    }

    /// Resolves the timezone for a `VTIMEZONE` component.
    ///
    /// Mirrors PHP's `Component\VTimeZone::getTimeZone()`.
    pub fn vtimezone_timezone(&self, root: Option<&Component>) -> Result<TimeZone, VObjectError> {
        let tzid = self
            .first_property("TZID")
            .map(Property::value_string)
            .unwrap_or_default();
        Ok(TimeZoneUtil::get_timezone(&tzid, root, false)?.zone)
    }

    /// Returns the effective start and end of a `VAVAILABILITY` or `AVAILABLE` component.
    ///
    /// Mirrors PHP's `VAvailability::getEffectiveStartEnd()` and `Available::getEffectiveStartEnd()`.
    pub fn effective_start_end(
        &self,
        root: Option<&Component>,
    ) -> Result<(Option<ZonedDateTime>, Option<ZonedDateTime>), VObjectError> {
        let effective_start = match self.first_property("DTSTART") {
            Some(p) => p.get_datetime(None, root)?,
            None => None,
        };
        let effective_end = if let Some(dtend) = self.first_property("DTEND") {
            dtend.get_datetime(None, root)?
        } else if let (Some(start), Some(dur_prop)) = (&effective_start, self.first_property("DURATION")) {
            let dur = dur_prop.get_duration()?;
            Some(dur.add_to_zoned(start)?)
        } else {
            None
        };
        Ok((effective_start, effective_end))
    }

    /// Computes the first effective trigger time for a `VALARM` component given its parent
    /// (`VEVENT` or `VTODO`).
    ///
    /// Mirrors PHP's `Component\VAlarm::getEffectiveTriggerTime()`.
    pub fn effective_trigger_time(
        &self,
        parent: Option<&Component>,
        root: Option<&Component>,
    ) -> Result<ZonedDateTime, VObjectError> {
        let trigger = self
            .first_property("TRIGGER")
            .ok_or_else(|| VObjectError::InvalidData("VALARM is missing TRIGGER property".to_owned()))?;
        let is_duration = trigger
            .param_value("VALUE")
            .is_none_or(|v| v.eq_ignore_ascii_case("DURATION"));
        if is_duration {
            let trigger_dur = DateTimeParser::parse_duration(&trigger.value_string())?;
            let related_end = trigger
                .param_value("RELATED")
                .is_some_and(|v| v.eq_ignore_ascii_case("END"));
            let parent_comp = parent.ok_or_else(|| {
                VObjectError::InvalidData(
                    "VALARM relative trigger requires a parent VEVENT or VTODO".to_owned(),
                )
            })?;
            let base = if !related_end {
                parent_comp
                    .first_property("DTSTART")
                    .ok_or_else(|| VObjectError::InvalidData("parent missing DTSTART".to_owned()))?
                    .get_datetime(None, root)?
                    .ok_or_else(|| VObjectError::InvalidData("empty DTSTART".to_owned()))?
            } else {
                let end_prop = match parent_comp.name.as_str() {
                    "VTODO" => "DUE",
                    "VEVENT" => "DTEND",
                    _ => {
                        return Err(VObjectError::InvalidData(
                            "time-range filters on VALARM components are only supported when they are a child of VTODO or VEVENT".to_owned(),
                        ));
                    }
                };
                if let Some(ep) = parent_comp.first_property(end_prop) {
                    ep.get_datetime(None, root)?
                        .ok_or_else(|| VObjectError::InvalidData(format!("empty {end_prop}")))?
                } else if let Some(dur_prop) = parent_comp.first_property("DURATION") {
                    let start = parent_comp
                        .first_property("DTSTART")
                        .ok_or_else(|| VObjectError::InvalidData("parent missing DTSTART".to_owned()))?
                        .get_datetime(None, root)?
                        .ok_or_else(|| VObjectError::InvalidData("empty DTSTART".to_owned()))?;
                    let dur = dur_prop.get_duration()?;
                    dur.add_to_zoned(&start)?
                } else {
                    parent_comp
                        .first_property("DTSTART")
                        .ok_or_else(|| VObjectError::InvalidData("parent missing DTSTART".to_owned()))?
                        .get_datetime(None, root)?
                        .ok_or_else(|| VObjectError::InvalidData("empty DTSTART".to_owned()))?
                }
            };
            trigger_dur.add_to_zoned(&base)
        } else {
            trigger
                .get_datetime(None, root)?
                .ok_or_else(|| VObjectError::InvalidData("empty TRIGGER date-time".to_owned()))
        }
    }

    /// Checks whether a `VFREEBUSY` component is free during `[start, end)`.
    ///
    /// Mirrors PHP's `Component\VFreeBusy::isFree($start, $end)`.
    pub fn is_free(&self, start: &ZonedDateTime, end: &ZonedDateTime) -> Result<bool, VObjectError> {
        for fb in self.select_properties("FREEBUSY") {
            if let Some(fbtype) = fb.param_value("FBTYPE")
                && !fbtype.to_ascii_uppercase().starts_with("BUSY")
            {
                continue;
            }
            for period in fb.parts() {
                let Some((s_str, e_str)) = period.split_once('/') else {
                    return Err(VObjectError::InvalidData(format!(
                        "invalid FREEBUSY period: {period}"
                    )));
                };
                let busy_start = match DateTimeParser::parse(s_str, None)? {
                    ParsedDateOrDuration::DateTime(z) => z,
                    ParsedDateOrDuration::Duration(_) => {
                        return Err(VObjectError::InvalidData(format!(
                            "invalid FREEBUSY period start: {s_str}"
                        )));
                    }
                };
                let busy_end = match DateTimeParser::parse(e_str, None)? {
                    ParsedDateOrDuration::DateTime(z) => z,
                    ParsedDateOrDuration::Duration(d) => d.add_to_zoned(&busy_start)?,
                };
                if start.timestamp() < busy_end.timestamp() && end.timestamp() > busy_start.timestamp() {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

/// Top-level VObject document (`VCALENDAR` or `VCARD`).
///
/// Mirrors PHP's `Sabre\VObject\Document`, `Component\VCalendar`, and `Component\VCard`.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    /// Root component (`VCALENDAR` or `VCARD`).
    pub root: Component,
}

impl Document {
    /// Creates a new `VCALENDAR` document with default `VERSION`, `PRODID`, and `CALSCALE`.
    #[must_use]
    pub fn new_vcalendar() -> Self {
        let mut doc = Self::new_vcalendar_empty();
        doc.root
            .add_property(Property::new("VERSION", "2.0", ValueType::FlatText));
        doc.root
            .add_property(Property::new("PRODID", DEFAULT_PRODID, ValueType::FlatText));
        doc.root
            .add_property(Property::new("CALSCALE", "GREGORIAN", ValueType::FlatText));
        doc
    }

    /// Creates an empty `VCALENDAR` document without default properties.
    #[must_use]
    pub fn new_vcalendar_empty() -> Self {
        Self {
            root: Component::new("VCALENDAR"),
        }
    }

    /// Creates a new vCard 4.0 document with default `VERSION`, `PRODID`, and generated `UID`.
    #[must_use]
    pub fn new_vcard() -> Self {
        let mut doc = Self::new_vcard_empty();
        doc.root
            .add_property(Property::new("VERSION", "4.0", ValueType::FlatText));
        doc.root
            .add_property(Property::new("PRODID", DEFAULT_PRODID, ValueType::FlatText));
        doc.root.add_property(Property::new(
            "UID",
            format!("sabre-vobject-{}", generate_uuid()),
            ValueType::FlatText,
        ));
        doc
    }

    /// Creates an empty `VCARD` document without default properties.
    #[must_use]
    pub fn new_vcard_empty() -> Self {
        Self {
            root: Component::new("VCARD"),
        }
    }

    /// Creates a new `VEVENT` component with default `UID` and UTC `DTSTAMP`.
    #[must_use]
    pub fn new_vevent_with_defaults() -> Component {
        let mut c = Component::new("VEVENT");
        c.add_property(Property::new(
            "UID",
            format!("sabre-vobject-{}", generate_uuid()),
            ValueType::FlatText,
        ));
        c.add_property(Property::new("DTSTAMP", now_utc_ical(), ValueType::DateTime));
        c
    }

    /// Returns `true` if this document is a `VCALENDAR`.
    #[must_use]
    pub fn is_vcalendar(&self) -> bool {
        self.root.name == "VCALENDAR"
    }

    /// Returns `true` if this document is a `VCARD`.
    #[must_use]
    pub fn is_vcard(&self) -> bool {
        self.root.name == "VCARD"
    }

    /// Returns the detected [`DocumentType`] (`ICALENDAR20`, `VCARD21`, `VCARD30`, `VCARD40`, or `UNKNOWN`).
    ///
    /// Mirrors PHP's `Document::getDocumentType()`.
    #[must_use]
    pub fn document_type(&self) -> DocumentType {
        if self.is_vcalendar() {
            return DocumentType::ICalendar20;
        }
        if self.is_vcard() {
            return match self
                .root
                .first_property("VERSION")
                .map(Property::value_string)
                .as_deref()
            {
                Some("2.1") => DocumentType::VCard21,
                Some("3.0") => DocumentType::VCard30,
                Some("4.0") => DocumentType::VCard40,
                _ => DocumentType::Unknown,
            };
        }
        DocumentType::Unknown
    }

    /// Resolves the [`ValueType`] for a property in this document, considering an optional
    /// explicit `value_type_override` or `VALUE=` parameter.
    ///
    /// Mirrors PHP's `Document::createProperty` type resolution.
    #[must_use]
    pub fn resolve_value_type(&self, prop_name: &str, value_param: Option<&str>) -> ValueType {
        let (_, upper_name) = split_group_name(prop_name);
        if self.is_vcalendar() {
            if let Some(vp) = value_param
                && let Some(vt) = ValueType::from_ical_value_param(vp)
            {
                return vt;
            }
            ValueType::default_for_ical_property(&upper_name)
        } else if self.is_vcard() {
            if let Some(vp) = value_param
                && let Some(vt) = ValueType::from_vcard_value_param(vp)
            {
                return vt;
            }
            ValueType::default_for_vcard_property(&upper_name, self.document_type())
        } else {
            ValueType::Unknown
        }
    }

    /// Creates a typed property belonging to this document's schema.
    #[must_use]
    pub fn create_property(
        &self,
        name: &str,
        value: Option<&str>,
        parameters: Vec<Parameter>,
        value_type_override: Option<&str>,
    ) -> Property {
        let vp = value_type_override.map(str::to_owned).or_else(|| {
            parameters
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case("VALUE"))
                .and_then(Parameter::value)
        });
        let vt = self.resolve_value_type(name, vp.as_deref());
        let (group, clean_name) = split_group_name(name);
        let mut prop = Property {
            name: clean_name,
            group,
            value_type: vt,
            value: PropertyValue::Parts(Vec::new()),
            parameters,
            line_index: None,
            line_string: None,
        };
        if let Some(v) = value {
            prop.set_text_value(v.to_owned());
        }
        prop
    }

    /// Serializes this document to MimeDir format (`BEGIN:...END:...`).
    #[must_use]
    pub fn serialize(&self) -> String {
        self.root.serialize(self.document_type())
    }

    /// Returns all base components of a `VCALENDAR` (excluding `VTIMEZONE` and components with
    /// `RECURRENCE-ID`).
    ///
    /// Mirrors PHP's `VCalendar::getBaseComponents($componentName)`.
    #[must_use]
    pub fn get_base_components(&self, component_name: Option<&str>) -> Vec<&Component> {
        let filter_upper = component_name.map(str::to_ascii_uppercase);
        self.root
            .children_grouped_order()
            .into_iter()
            .filter_map(Child::as_component)
            .filter(|c| {
                if c.name == "VTIMEZONE" {
                    return false;
                }
                if c.first_property("RECURRENCE-ID").is_some() {
                    return false;
                }
                if let Some(ref f) = filter_upper
                    && &c.name != f
                {
                    return false;
                }
                true
            })
            .collect()
    }

    /// Returns the first base component of a `VCALENDAR`, optionally filtered by name.
    ///
    /// Mirrors PHP's `VCalendar::getBaseComponent($componentName)`.
    #[must_use]
    pub fn get_base_component(&self, component_name: Option<&str>) -> Option<&Component> {
        self.get_base_components(component_name).into_iter().next()
    }

    /// Returns all sub-components in a `VCALENDAR` whose `UID` equals `uid`.
    ///
    /// Mirrors PHP's `VCalendar::getByUID($uid)`.
    #[must_use]
    pub fn get_by_uid(&self, uid: &str) -> Vec<&Component> {
        self.root
            .children_grouped_order()
            .into_iter()
            .filter_map(Child::as_component)
            .filter(|c| c.first_property("UID").is_some_and(|p| p.value_string() == uid))
            .collect()
    }

    /// Returns the preferred property of a `VCARD` (`TYPE=PREF` or lowest `PREF=n`, falling back
    /// to the first matching property).
    ///
    /// Mirrors PHP's `VCard::preferred($propertyName)`.
    #[must_use]
    pub fn preferred(&self, property_name: &str) -> Option<&Property> {
        let mut preferred: Option<&Property> = None;
        let mut last_pref: i64 = 101;
        for prop in self.root.select_properties(property_name) {
            let pref = if prop.param("TYPE").is_some_and(|t| t.has("PREF")) {
                1
            } else if let Some(p) = prop.param_value("PREF") {
                p.trim().parse::<i64>().unwrap_or(101)
            } else {
                101
            };
            if pref < last_pref || preferred.is_none() {
                preferred = Some(prop);
                last_pref = pref;
            }
        }
        preferred
    }

    /// Returns the first property matching `property_name` whose `TYPE` parameter contains `ty`
    /// (case-insensitive).
    ///
    /// Mirrors PHP's `VCard::getByType($propertyName, $type)`.
    #[must_use]
    pub fn get_by_type(&self, property_name: &str, ty: &str) -> Option<&Property> {
        self.root
            .select_properties(property_name)
            .into_iter()
            .find(|p| p.param("TYPE").is_some_and(|t| t.has(ty)))
    }

    /// Returns the first property matching `property_name` whose `TYPE` parameter contains the
    /// exact set of types `types` (case-insensitive, order-independent).
    ///
    /// Mirrors PHP's `VCard::getByTypes($propertyName, $types)`.
    #[must_use]
    pub fn get_by_types(&self, property_name: &str, types: &[&str]) -> Option<&Property> {
        let wanted: Vec<String> = types.iter().map(|s| s.to_ascii_lowercase()).collect();
        self.root.select_properties(property_name).into_iter().find(|p| {
            let Some(tp) = p.param("TYPE") else {
                return false;
            };
            let parts: Vec<String> = tp.parts().iter().map(|s| s.to_ascii_lowercase()).collect();
            wanted.iter().all(|w| parts.contains(w)) && parts.iter().all(|pt| wanted.contains(pt))
        })
    }
}
