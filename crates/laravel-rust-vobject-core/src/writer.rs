//! High-level document writer matching `Sabre\VObject\Writer`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use crate::error::VObjectError;
use crate::model::Document;
use crate::parser_json::{document_to_json_value, write_json};
use crate::parser_xml::write_xml;

/// Convenience serializer for iCalendar, vCard, jCal, jCard, xCal, and xCard documents.
///
/// Mirrors PHP's `Sabre\VObject\Writer`.
pub struct Writer;

impl Writer {
    /// Serializes a document to MimeDir format (`.ics` / `.vcf`).
    ///
    /// Mirrors PHP's `Writer::write($component)`.
    #[must_use]
    pub fn write(doc: &Document) -> String {
        doc.serialize()
    }

    /// Serializes a document to compact jCal or jCard JSON.
    ///
    /// Mirrors PHP's `Writer::writeJson($component)`.
    pub fn write_json(doc: &Document) -> Result<String, VObjectError> {
        write_json(doc)
    }

    /// Serializes a document to a `serde_json::Value` representing jCal or jCard.
    pub fn to_json_value(doc: &Document) -> Result<serde_json::Value, VObjectError> {
        document_to_json_value(doc)
    }

    /// Serializes a document to xCal or xCard XML.
    ///
    /// Mirrors PHP's `Writer::writeXml($component)`.
    pub fn write_xml(doc: &Document) -> Result<String, VObjectError> {
        write_xml(doc)
    }
}
