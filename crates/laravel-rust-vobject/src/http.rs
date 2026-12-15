//! Inline HTTP responses and file downloads for iCalendar, vCard, jCal/jCard, and xCal/xCard.

use laravel::http::{IntoResponse, Response};
use laravel_rust_vobject_core::{Document, Writer};

use crate::{AdapterError, validate_filename};

const CT_ICAL: &str = "text/calendar; charset=utf-8";
const CT_VCARD: &str = "text/vcard; charset=utf-8";
const CT_JCAL: &str = "application/calendar+json; charset=utf-8";
const CT_JCARD: &str = "application/vcard+json; charset=utf-8";
const CT_XCAL: &str = "application/calendar+xml; charset=utf-8";
const CT_XCARD: &str = "application/vcard+xml; charset=utf-8";

/// A serialized vObject HTTP response that a Laravel handler can return directly.
///
/// Sets the appropriate RFC media type (`text/calendar`, `text/vcard`, `application/calendar+json`,
/// `application/vcard+json`, `application/calendar+xml`, or `application/vcard+xml`) and a safe
/// `Content-Disposition` header with RFC 5987 UTF-8 encoding for non-ASCII filenames.
#[derive(Debug)]
#[must_use]
pub struct VObjectResponse {
    body: String,
    content_type: &'static str,
    attachment: bool,
    filename: Option<String>,
}

impl VObjectResponse {
    /// Creates an inline iCalendar (`text/calendar; charset=utf-8`) response.
    pub fn ical_inline(doc: &Document) -> Result<Self, AdapterError> {
        ensure_vcalendar(doc)?;
        Ok(Self {
            body: Writer::write(doc),
            content_type: CT_ICAL,
            attachment: false,
            filename: None,
        })
    }

    /// Creates an iCalendar file download response with a validated filename.
    pub fn ical_download(doc: &Document, filename: impl Into<String>) -> Result<Self, AdapterError> {
        Self::ical_inline(doc)?.into_download(filename)
    }

    /// Creates an inline vCard (`text/vcard; charset=utf-8`) response.
    pub fn vcard_inline(doc: &Document) -> Result<Self, AdapterError> {
        ensure_vcard(doc)?;
        Ok(Self {
            body: Writer::write(doc),
            content_type: CT_VCARD,
            attachment: false,
            filename: None,
        })
    }

    /// Creates a vCard file download response with a validated filename.
    pub fn vcard_download(doc: &Document, filename: impl Into<String>) -> Result<Self, AdapterError> {
        Self::vcard_inline(doc)?.into_download(filename)
    }

    /// Creates an inline jCal (`application/calendar+json; charset=utf-8`) response.
    pub fn jcal(doc: &Document) -> Result<Self, AdapterError> {
        ensure_vcalendar(doc)?;
        Ok(Self {
            body: Writer::write_json(doc)?,
            content_type: CT_JCAL,
            attachment: false,
            filename: None,
        })
    }

    /// Creates an inline jCard (`application/vcard+json; charset=utf-8`) response.
    pub fn jcard(doc: &Document) -> Result<Self, AdapterError> {
        ensure_vcard(doc)?;
        Ok(Self {
            body: Writer::write_json(doc)?,
            content_type: CT_JCARD,
            attachment: false,
            filename: None,
        })
    }

    /// Creates an inline xCal (`application/calendar+xml; charset=utf-8`) response.
    pub fn xcal(doc: &Document) -> Result<Self, AdapterError> {
        ensure_vcalendar(doc)?;
        Ok(Self {
            body: Writer::write_xml(doc)?,
            content_type: CT_XCAL,
            attachment: false,
            filename: None,
        })
    }

    /// Creates an inline xCard (`application/vcard+xml; charset=utf-8`) response.
    pub fn xcard(doc: &Document) -> Result<Self, AdapterError> {
        ensure_vcard(doc)?;
        Ok(Self {
            body: Writer::write_xml(doc)?,
            content_type: CT_XCARD,
            attachment: false,
            filename: None,
        })
    }

    /// Sets the filename while preserving the inline or attachment disposition.
    ///
    /// Rejects blank filenames, control characters, path separators, double quotes, and semicolons.
    pub fn with_filename(mut self, filename: impl Into<String>) -> Result<Self, AdapterError> {
        self.filename = Some(validate_filename(filename.into())?);
        Ok(self)
    }

    /// Returns the `Content-Type` header value.
    #[must_use]
    pub const fn content_type(&self) -> &'static str {
        self.content_type
    }

    /// Returns the `Content-Disposition` header value with RFC 5987 encoding for non-ASCII names.
    #[must_use]
    pub fn content_disposition(&self) -> String {
        let disposition = if self.attachment { "attachment" } else { "inline" };
        let Some(filename) = &self.filename else {
            return disposition.to_owned();
        };

        if filename.is_ascii() {
            return format!("{disposition}; filename=\"{filename}\"");
        }

        let fallback: String = filename
            .chars()
            .map(|ch| if ch.is_ascii() { ch } else { '_' })
            .collect();
        let mut header = format!("{disposition}; filename=\"{fallback}\"; filename*=UTF-8''");
        encode_rfc5987(filename, &mut header);
        header
    }

    /// Borrows the serialized response body.
    #[must_use]
    pub fn body(&self) -> &str {
        &self.body
    }

    /// Converts this vObject response into a Laravel HTTP 200 [`Response`].
    pub fn into_response(self) -> Response {
        let content_type = self.content_type;
        let content_disposition = self.content_disposition();
        Response::new(self.body).with_headers([
            ("content-type", content_type.to_owned()),
            ("content-disposition", content_disposition),
        ])
    }

    fn into_download(mut self, filename: impl Into<String>) -> Result<Self, AdapterError> {
        self.attachment = true;
        self.with_filename(filename)
    }
}

impl IntoResponse for VObjectResponse {
    fn into_response(self) -> Response {
        VObjectResponse::into_response(self)
    }
}

/// Renders a `VCALENDAR` document as an inline `text/calendar` Laravel response.
pub fn ical_response(doc: &Document) -> Result<Response, AdapterError> {
    Ok(VObjectResponse::ical_inline(doc)?.into_response())
}

/// Renders a `VCALENDAR` document as a `text/calendar` Laravel file download response.
pub fn ical_download(doc: &Document, filename: impl Into<String>) -> Result<Response, AdapterError> {
    Ok(VObjectResponse::ical_download(doc, filename)?.into_response())
}

/// Renders a `VCARD` document as an inline `text/vcard` Laravel response.
pub fn vcard_response(doc: &Document) -> Result<Response, AdapterError> {
    Ok(VObjectResponse::vcard_inline(doc)?.into_response())
}

/// Renders a `VCARD` document as a `text/vcard` Laravel file download response.
pub fn vcard_download(doc: &Document, filename: impl Into<String>) -> Result<Response, AdapterError> {
    Ok(VObjectResponse::vcard_download(doc, filename)?.into_response())
}

/// Renders a `VCALENDAR` document as an `application/calendar+json` (jCal) Laravel response.
pub fn jcal_response(doc: &Document) -> Result<Response, AdapterError> {
    Ok(VObjectResponse::jcal(doc)?.into_response())
}

/// Renders a `VCARD` document as an `application/vcard+json` (jCard) Laravel response.
pub fn jcard_response(doc: &Document) -> Result<Response, AdapterError> {
    Ok(VObjectResponse::jcard(doc)?.into_response())
}

/// Renders a `VCALENDAR` document as an `application/calendar+xml` (xCal) Laravel response.
pub fn xcal_response(doc: &Document) -> Result<Response, AdapterError> {
    Ok(VObjectResponse::xcal(doc)?.into_response())
}

/// Renders a `VCARD` document as an `application/vcard+xml` (xCard) Laravel response.
pub fn xcard_response(doc: &Document) -> Result<Response, AdapterError> {
    Ok(VObjectResponse::xcard(doc)?.into_response())
}

pub(crate) fn ensure_vcalendar(doc: &Document) -> Result<(), AdapterError> {
    if doc.is_vcalendar() {
        Ok(())
    } else {
        Err(AdapterError::WrongDocumentType {
            expected: "VCALENDAR",
            actual: doc.document_type(),
        })
    }
}

pub(crate) fn ensure_vcard(doc: &Document) -> Result<(), AdapterError> {
    if doc.is_vcard() {
        Ok(())
    } else {
        Err(AdapterError::WrongDocumentType {
            expected: "VCARD",
            actual: doc.document_type(),
        })
    }
}

fn encode_rfc5987(filename: &str, header: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in filename.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            header.push(char::from(byte));
        } else {
            header.push('%');
            header.push(char::from(HEX[usize::from(byte >> 4)]));
            header.push(char::from(HEX[usize::from(byte & 0x0F)]));
        }
    }
}
