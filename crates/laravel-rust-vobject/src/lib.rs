//! Rust port of `sabre/vobject` 5.0.0 for Laravel for Rust.
//!
//! Re-exports the framework-free [`laravel_rust_vobject_core`] parser, validator,
//! recurrence engine, and converters alongside Laravel for Rust validation rules
//! ([`VObjectRule`]), HTTP responses ([`VObjectResponse`]), and mail attachment helpers.
//!
//! ```
//! use laravel_rust_vobject::{
//!     Charset, DocumentLaravelExt, ReadOptions, Reader, ValidateOptions,
//! };
//!
//! let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//Test//EN\r\n\
//! BEGIN:VEVENT\r\nUID:evt-1@example.test\r\nDTSTAMP:20260101T000000Z\r\n\
//! DTSTART:20260115T090000Z\r\nSUMMARY:Planning\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
//!
//! let mut doc = Reader::read(ics, ReadOptions::NONE, Charset::Utf8)?;
//! assert!(doc.validate(ValidateOptions::NONE).is_empty());
//!
//! let response = doc.to_download_response("planning.ics")?;
//! assert_eq!(response.headers()["content-type"], "text/calendar; charset=utf-8");
//! # Ok::<(), laravel_rust_vobject::AdapterError>(())
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

use laravel::{http::Response, mail::Attachment as MailAttachment};

pub mod http;
pub mod mail;
pub mod rule;

pub use http::{
    VObjectResponse, ical_download, ical_response, jcal_response, jcard_response, vcard_download,
    vcard_response, xcal_response, xcard_response,
};
pub use laravel_rust_vobject_core as core;
pub use laravel_rust_vobject_core::*;
pub use mail::{ical_attachment, vcard_attachment};
pub use rule::{VObjectFormat, VObjectKind, VObjectRule};

/// Error returned when adapting a vObject document to a Laravel HTTP response or mail attachment.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AdapterError {
    /// Underlying error from `laravel-rust-vobject-core`.
    #[error(transparent)]
    VObject(#[from] VObjectError),

    /// The supplied filename was blank or contained a disallowed character (control characters,
    /// path separators, double quotes, or semicolons).
    #[error("invalid vObject filename {0:?}")]
    InvalidFilename(String),

    /// A calendar-only or vCard-only helper received the wrong document type.
    #[error("expected {expected} document, got {actual:?}")]
    WrongDocumentType {
        /// Expected document kind (`"VCALENDAR"` or `"VCARD"`).
        expected: &'static str,
        /// Actual document type passed by the caller.
        actual: DocumentType,
    },
}

/// Laravel HTTP and mail helper methods on [`Document`].
pub trait DocumentLaravelExt {
    /// Serializes the document as an inline HTTP response with the matching MIME type
    /// (`text/calendar` for iCalendar or `text/vcard` for vCard).
    fn to_inline_response(&self) -> Result<Response, AdapterError>;

    /// Serializes the document as an HTTP file download with a validated filename.
    fn to_download_response(&self, filename: impl Into<String>) -> Result<Response, AdapterError>;

    /// Serializes the document as a jCal (`application/calendar+json`) or jCard
    /// (`application/vcard+json`) HTTP response.
    fn to_json_response(&self) -> Result<Response, AdapterError>;

    /// Serializes the document as an xCal (`application/calendar+xml`) or xCard
    /// (`application/vcard+xml`) HTTP response.
    fn to_xml_response(&self) -> Result<Response, AdapterError>;

    /// Serializes the document into a Laravel mail attachment with a validated filename.
    fn to_mail_attachment(&self, filename: impl Into<String>) -> Result<MailAttachment, AdapterError>;
}

impl DocumentLaravelExt for Document {
    fn to_inline_response(&self) -> Result<Response, AdapterError> {
        if self.is_vcalendar() {
            ical_response(self)
        } else if self.is_vcard() {
            vcard_response(self)
        } else {
            Err(AdapterError::WrongDocumentType {
                expected: "VCALENDAR or VCARD",
                actual: self.document_type(),
            })
        }
    }

    fn to_download_response(&self, filename: impl Into<String>) -> Result<Response, AdapterError> {
        if self.is_vcalendar() {
            ical_download(self, filename)
        } else if self.is_vcard() {
            vcard_download(self, filename)
        } else {
            Err(AdapterError::WrongDocumentType {
                expected: "VCALENDAR or VCARD",
                actual: self.document_type(),
            })
        }
    }

    fn to_json_response(&self) -> Result<Response, AdapterError> {
        if self.is_vcalendar() {
            jcal_response(self)
        } else if self.is_vcard() {
            jcard_response(self)
        } else {
            Err(AdapterError::WrongDocumentType {
                expected: "VCALENDAR or VCARD",
                actual: self.document_type(),
            })
        }
    }

    fn to_xml_response(&self) -> Result<Response, AdapterError> {
        if self.is_vcalendar() {
            xcal_response(self)
        } else if self.is_vcard() {
            xcard_response(self)
        } else {
            Err(AdapterError::WrongDocumentType {
                expected: "VCALENDAR or VCARD",
                actual: self.document_type(),
            })
        }
    }

    fn to_mail_attachment(&self, filename: impl Into<String>) -> Result<MailAttachment, AdapterError> {
        if self.is_vcalendar() {
            ical_attachment(self, filename)
        } else if self.is_vcard() {
            vcard_attachment(self, filename)
        } else {
            Err(AdapterError::WrongDocumentType {
                expected: "VCALENDAR or VCARD",
                actual: self.document_type(),
            })
        }
    }
}

/// The version of this crate.
///
/// ```
/// assert!(!laravel_rust_vobject::version().is_empty());
/// ```
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub(crate) fn validate_filename(filename: String) -> Result<String, AdapterError> {
    if filename.trim().is_empty()
        || filename
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '/' | '\\' | '"' | ';'))
    {
        return Err(AdapterError::InvalidFilename(filename));
    }
    Ok(filename)
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_is_set() {
        assert!(!version().is_empty());
    }
}
