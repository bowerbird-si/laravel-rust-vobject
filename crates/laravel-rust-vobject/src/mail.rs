//! Mail attachment helpers for iCalendar (`.ics`) and vCard (`.vcf`) documents.

use laravel::mail::Attachment;
use laravel_rust_vobject_core::{Document, Writer};

use crate::http::{ensure_vcalendar, ensure_vcard};
use crate::{AdapterError, validate_filename};

/// Renders a `VCALENDAR` document into a Laravel mail attachment (`text/calendar; charset=utf-8`).
///
/// ```
/// use laravel::mail::Message;
/// use laravel_rust_vobject::{Document, ical_attachment};
///
/// let doc = Document::new_vcalendar();
/// let message = Message::new()
///     .subject("Team calendar")
///     .attach(ical_attachment(&doc, "team.ics")?);
/// # Ok::<(), laravel_rust_vobject::AdapterError>(())
/// ```
pub fn ical_attachment(doc: &Document, filename: impl Into<String>) -> Result<Attachment, AdapterError> {
    ensure_vcalendar(doc)?;
    let filename = validate_filename(filename.into())?;
    let body = Writer::write(doc);
    Ok(Attachment::from_bytes(body.into_bytes(), filename).content_type("text/calendar; charset=utf-8"))
}

/// Renders a `VCARD` document into a Laravel mail attachment (`text/vcard; charset=utf-8`).
///
/// ```
/// use laravel::mail::Message;
/// use laravel_rust_vobject::{Document, vcard_attachment};
///
/// let doc = Document::new_vcard();
/// let message = Message::new()
///     .subject("Contact card")
///     .attach(vcard_attachment(&doc, "contact.vcf")?);
/// # Ok::<(), laravel_rust_vobject::AdapterError>(())
/// ```
pub fn vcard_attachment(doc: &Document, filename: impl Into<String>) -> Result<Attachment, AdapterError> {
    ensure_vcard(doc)?;
    let filename = validate_filename(filename.into())?;
    let body = Writer::write(doc);
    Ok(Attachment::from_bytes(body.into_bytes(), filename).content_type("text/vcard; charset=utf-8"))
}
