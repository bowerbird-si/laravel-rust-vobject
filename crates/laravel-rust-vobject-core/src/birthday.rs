//! Birthday calendar generator matching `Sabre\VObject\BirthdayCalendarGenerator`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use crate::datetime::DateTimeParser;
use crate::error::VObjectError;
use crate::model::{Document, DocumentType, Property, ValueType};
use crate::vcard_converter::VCardConverter;

/// Generates an iCalendar (`VCALENDAR`) of recurring annual birthday events from vCards.
///
/// Mirrors PHP's `Sabre\VObject\BirthdayCalendarGenerator`.
#[derive(Debug, Clone)]
pub struct BirthdayCalendarGenerator {
    objects: Vec<Document>,
    format: String,
}

impl BirthdayCalendarGenerator {
    /// Default year used when a vCard `BDAY` omits the birth year (matches `DEFAULT_YEAR = 2000`).
    pub const DEFAULT_YEAR: u16 = 2000;

    /// Creates a new birthday calendar generator with optional initial vCard documents.
    #[must_use]
    pub fn new(objects: Vec<Document>) -> Self {
        Self {
            objects,
            format: "%1$s's Birthday".to_owned(),
        }
    }

    /// Replaces the input vCard documents.
    pub fn set_objects(&mut self, objects: Vec<Document>) -> Result<(), VObjectError> {
        for doc in &objects {
            if !doc.is_vcard() {
                return Err(VObjectError::InvalidArgument(
                    "BirthdayCalendarGenerator only accepts VCARD documents".to_owned(),
                ));
            }
        }
        self.objects = objects;
        Ok(())
    }

    /// Sets the `SUMMARY` format string (supports `%1$s` and `%s` placeholders).
    pub fn set_format(&mut self, format: impl Into<String>) {
        self.format = format.into();
    }

    /// Generates the birthday `VCALENDAR` document.
    pub fn get_result(&self) -> Result<Document, VObjectError> {
        let mut calendar = Document::new_vcalendar();

        for card in &self.objects {
            if !card.is_vcard() {
                return Err(VObjectError::InvalidArgument(
                    "BirthdayCalendarGenerator only accepts VCARD documents".to_owned(),
                ));
            }
            let Some(bday_prop) = card.root.first_property("BDAY") else {
                continue;
            };
            if bday_prop.value_string().is_empty() {
                continue;
            }
            let converted = VCardConverter::convert(card, DocumentType::VCard40)?;
            let Some(fn_prop) = converted.root.first_property("FN") else {
                continue;
            };
            let Some(conv_bday) = converted.root.first_property("BDAY") else {
                continue;
            };
            if !matches!(
                conv_bday.value_type,
                ValueType::VCardDateAndOrTime | ValueType::VCardDate | ValueType::VCardDateTime
            ) {
                continue;
            }
            let Ok(parts) = DateTimeParser::parse_vcard_datetime(&conv_bday.value_string()) else {
                continue;
            };

            let unknown_year = parts.year.is_none();
            let year = parts.year.as_deref().unwrap_or("2000");
            let month = parts.month.as_deref().unwrap_or("01");
            let day = parts.date.as_deref().unwrap_or("01");
            let dtstart_val = format!("{year}{month}{day}");

            let fn_val = fn_prop.value_string();
            let summary = format_birthday_summary(&self.format, &fn_val);

            let mut event = Document::new_vevent_with_defaults();
            event.add_property(Property::new("SUMMARY", summary, ValueType::FlatText));
            let mut dtstart = Property::new("DTSTART", dtstart_val, ValueType::DateTime);
            dtstart.set_param("VALUE", "DATE");
            event.add_property(dtstart);
            event.add_property(Property::new("RRULE", "FREQ=YEARLY", ValueType::Recur));
            event.add_property(Property::new("TRANSP", "TRANSPARENT", ValueType::FlatText));

            let uid_val = converted
                .root
                .first_property("UID")
                .map(Property::value_string)
                .unwrap_or_default();
            let mut sabre_bday = Property::new("X-SABRE-BDAY", "BDAY", ValueType::Unknown);
            sabre_bday.set_param("X-SABRE-VCARD-UID", uid_val);
            sabre_bday.set_param("X-SABRE-VCARD-FN", fn_val);
            if unknown_year {
                sabre_bday.set_param("X-SABRE-OMIT-YEAR", Self::DEFAULT_YEAR.to_string());
            }
            event.add_property(sabre_bday);

            calendar.root.add_component(event);
        }

        Ok(calendar)
    }
}

/// Substitutes `%1$s` and `%s` placeholders in a single pass over `template` so placeholder
/// sequences inside `name` are emitted verbatim and never re-expanded.
fn format_birthday_summary(template: &str, name: &str) -> String {
    let mut out = String::with_capacity(template.len().saturating_add(name.len()));
    let mut rest = template;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("%1$s") {
            out.push_str(name);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("%s") {
            out.push_str(name);
            rest = after;
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    out
}
