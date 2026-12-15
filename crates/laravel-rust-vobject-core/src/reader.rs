//! High-level document reader matching `Sabre\VObject\Reader`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use crate::error::VObjectError;
use crate::limits::{Limits, ReadOptions};
use crate::model::Document;
use crate::parser_json::{parse_json, parse_json_strict};
use crate::parser_mimedir::{Charset, MimeDirParser};
use crate::parser_xml::{parse_xml, parse_xml_strict};

/// Convenience reader for iCalendar, vCard, jCal, jCard, xCal, and xCard documents.
///
/// Mirrors PHP's `Sabre\VObject\Reader`.
pub struct Reader;

impl Reader {
    /// Parses a MimeDir iCalendar (`.ics`) or vCard (`.vcf`) document using default [`Limits`].
    ///
    /// Mirrors PHP's `Reader::read($data, $options, $charset)`.
    pub fn read(
        data: impl AsRef<[u8]>,
        options: ReadOptions,
        charset: Charset,
    ) -> Result<Document, VObjectError> {
        Self::read_with_limits(data, options, charset, Limits::default())
    }

    /// Parses a MimeDir iCalendar or vCard document with explicit resource [`Limits`].
    pub fn read_with_limits(
        data: impl AsRef<[u8]>,
        options: ReadOptions,
        charset: Charset,
        limits: Limits,
    ) -> Result<Document, VObjectError> {
        let mut parser = MimeDirParser::new(data.as_ref(), options, charset, limits);
        parser.parse_next()
    }

    /// Parses exactly one MimeDir document strictly: requires an explicit root `END:` line,
    /// rejects trailing non-whitespace bytes, and rejects malformed base64 binary payloads.
    pub fn read_single_strict(
        data: impl AsRef<[u8]>,
        options: ReadOptions,
        charset: Charset,
        limits: Limits,
    ) -> Result<Document, VObjectError> {
        let mut parser = MimeDirParser::new(data.as_ref(), options, charset, limits);
        parser.parse_single_strict()
    }

    /// Parses a jCal or jCard JSON document using default [`Limits`].
    ///
    /// Mirrors PHP's `Reader::readJson($data)`.
    pub fn read_json(data: &str) -> Result<Document, VObjectError> {
        Self::read_json_with_limits(data, Limits::default())
    }

    /// Parses a jCal or jCard JSON document with explicit resource [`Limits`].
    pub fn read_json_with_limits(data: &str, limits: Limits) -> Result<Document, VObjectError> {
        parse_json(data, limits)
    }

    /// Parses a jCal or jCard JSON document strictly (rejecting malformed base64 binary payloads).
    pub fn read_json_strict(data: &str, limits: Limits) -> Result<Document, VObjectError> {
        parse_json_strict(data, limits)
    }

    /// Parses an xCal or xCard XML document without external entities using default [`Limits`].
    ///
    /// Mirrors PHP's `Reader::readXML($data)`.
    pub fn read_xml(data: &str) -> Result<Document, VObjectError> {
        Self::read_xml_with_limits(data, Limits::default())
    }

    /// Parses an xCal or xCard XML document with explicit resource [`Limits`].
    pub fn read_xml_with_limits(data: &str, limits: Limits) -> Result<Document, VObjectError> {
        parse_xml(data, limits)
    }

    /// Parses a single xCal or xCard XML document strictly (rejecting empty or multi-child
    /// wrappers, multiple root elements, and malformed base64 binary payloads).
    pub fn read_xml_strict(data: &str, limits: Limits) -> Result<Document, VObjectError> {
        parse_xml_strict(data, limits)
    }
}
