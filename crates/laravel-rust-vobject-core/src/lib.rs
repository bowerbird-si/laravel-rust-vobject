//! Rust port of [`sabre/vobject`](https://github.com/sabre-io/vobject) 5.0.0: framework-free
//! iCalendar (RFC 5545), vCard (RFC 6350/2426/2.1), jCal/jCard (RFC 7265/7095), and xCal/xCard
//! (RFC 6321/6351) parser, validator, converter, recurrence expander, free-busy generator, and
//! iTIP broker. Community package, not affiliated with Laravel.
//!
//! # Quick start
//!
//! ```
//! use laravel_rust_vobject_core::{Charset, ReadOptions, Reader, ValidateOptions, Writer};
//!
//! let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//App//EN\r\n\
//! BEGIN:VEVENT\r\nUID:evt-1@example.test\r\nDTSTAMP:20260115T090000Z\r\n\
//! DTSTART:20260120T100000Z\r\nSUMMARY:Planning\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
//!
//! let mut doc = Reader::read(ics, ReadOptions::NONE, Charset::Utf8)?;
//! assert!(doc.validate(ValidateOptions::NONE).is_empty());
//! let jcal = Writer::write_json(&doc)?;
//! assert!(jcal.starts_with("[\"vcalendar\""));
//! # Ok::<(), laravel_rust_vobject_core::VObjectError>(())
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod birthday;
pub mod datetime;
pub mod error;
pub mod freebusy;
pub mod itip;
pub mod limits;
pub mod model;
pub mod parser_json;
pub mod parser_mimedir;
pub mod parser_xml;
pub mod reader;
pub mod recur;
pub mod splitter;
pub mod timezone;
mod timezone_data;
pub mod util;
pub mod validate;
pub mod vcard_converter;
pub mod writer;

pub use birthday::BirthdayCalendarGenerator;
pub use datetime::{DateTimeParser, Duration, ParsedDateOrDuration, VCardDateParts, VCardTimeParts};
pub use error::VObjectError;
pub use freebusy::{FreeBusyData, FreeBusyGenerator, FreeBusySlot};
pub use itip::{Broker, ITipMessage};
pub use limits::{Limits, ReadOptions, ValidateOptions};
pub use model::{
    Child, Component, Document, DocumentType, Parameter, Property, PropertyValue, ValueType,
    parse_recur_string,
};
pub use parser_mimedir::{Charset, MimeDirParser, unescape_value_parts, unescape_value_single};
pub use parser_xml::{XCAL_NAMESPACE, XCARD_NAMESPACE};
pub use reader::Reader;
pub use recur::{
    DATE_UPPER_LIMIT, EventIterator, RDateIterator, RRuleIterator, expand_vcalendar, valarm_is_in_time_range,
    vavailability_is_in_time_range, vevent_is_in_time_range, vjournal_is_in_time_range,
    vtodo_is_in_time_range,
};
pub use splitter::{ICalendarSplitter, VCardSplitter};
pub use timezone::{ResolvedTimeZone, TimeZoneUtil};
pub use util::{DEFAULT_PRODID, UPSTREAM_VERSION, convert_to_utf8, generate_uuid, is_utf8, validate_uuid};
pub use validate::{ValidationMessage, validate_document};
pub use vcard_converter::VCardConverter;
pub use writer::Writer;

impl Document {
    /// Validates this document, optionally repairing fixable issues when `ValidateOptions::REPAIR`
    /// is passed.
    ///
    /// Mirrors PHP's `VCalendar::validate($options)` and `VCard::validate($options)`.
    pub fn validate(&mut self, options: ValidateOptions) -> Vec<ValidationMessage> {
        validate_document(self, options)
    }

    /// Converts a vCard document to `target` (`DocumentType::VCard30` or `DocumentType::VCard40`).
    ///
    /// Mirrors PHP's `VCard::convert($target)`.
    pub fn convert(&self, target: DocumentType) -> Result<Document, VObjectError> {
        VCardConverter::convert(self, target)
    }

    /// Converts a vCard document to `target` (`DocumentType::VCard30` or `DocumentType::VCard40`)
    /// under explicit resource [`Limits`] (for example, bounding `data:` URI binary decoding).
    pub fn convert_with_limits(
        &self,
        target: DocumentType,
        limits: Limits,
    ) -> Result<Document, VObjectError> {
        VCardConverter::convert_with_limits(self, target, limits)
    }

    /// Expands all recurring and non-recurring events in this `VCALENDAR` within `[start, end)`
    /// into a new UTC-normalized `VCALENDAR`.
    ///
    /// Mirrors PHP's `VCalendar::expand($start, $end, $timeZone)`.
    pub fn expand(
        &self,
        start: &jiff::ZonedDateTime,
        end: &jiff::ZonedDateTime,
        reference_tz: Option<&jiff::tz::TimeZone>,
        limits: Limits,
    ) -> Result<Document, VObjectError> {
        expand_vcalendar(self, start, end, reference_tz, limits)
    }
}
