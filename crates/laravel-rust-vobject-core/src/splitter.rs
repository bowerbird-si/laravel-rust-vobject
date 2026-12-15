//! Multi-object stream splitters matching `Sabre\VObject\Splitter\ICalendar` and `Splitter\VCard`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use std::collections::{HashMap, VecDeque};

use crate::error::VObjectError;
use crate::limits::{Limits, ReadOptions};
use crate::model::{Child, Component, Document, Property, ValueType};
use crate::parser_mimedir::{Charset, MimeDirParser};
use crate::util::{DEFAULT_PRODID, generate_uuid};

/// Splits a multi-event `VCALENDAR` into one `VCALENDAR` per unique `UID`, preserving
/// `VTIMEZONE` components and grouping recurring overrides with their master event.
///
/// Mirrors PHP's `Sabre\VObject\Splitter\ICalendar`.
#[derive(Debug, Clone)]
pub struct ICalendarSplitter {
    vtimezones: Vec<(String, Component)>,
    objects: VecDeque<Document>,
}

impl ICalendarSplitter {
    /// Parses the input `VCALENDAR` bytes and prepares per-UID split calendars.
    pub fn new(input: &[u8], options: ReadOptions, limits: Limits) -> Result<Self, VObjectError> {
        let mut parser = MimeDirParser::new(input, options, Charset::Utf8, limits);
        let doc = parser.parse_next()?;
        if !doc.is_vcalendar() {
            return Err(VObjectError::Parse(
                "Supplied input could not be parsed as VCALENDAR.".to_owned(),
            ));
        }

        let mut vtimezones: Vec<(String, Component)> = Vec::new();
        let mut vtz_index: HashMap<String, usize> = HashMap::new();
        let mut grouped: Vec<Document> = Vec::new();
        let mut uid_index: HashMap<String, usize> = HashMap::new();

        for child in doc.root.children_grouped_order() {
            let Child::Component(comp) = child else {
                continue;
            };
            if comp.name == "VTIMEZONE" {
                let tzid = comp
                    .first_property("TZID")
                    .map(Property::value_string)
                    .unwrap_or_default();
                if let Some(&idx) = vtz_index.get(&tzid) {
                    vtimezones[idx].1 = comp.clone();
                } else {
                    vtz_index.insert(tzid.clone(), vtimezones.len());
                    vtimezones.push((tzid, comp.clone()));
                }
                continue;
            }

            let mut cloned = comp.clone();
            let uid = match cloned.first_property("UID") {
                Some(p) => p.value_string(),
                None => {
                    let generated = format!("{}-vobjectimport", generate_uuid());
                    cloned.add_property(Property::new("UID", generated.clone(), ValueType::FlatText));
                    generated
                }
            };

            if let Some(&idx) = uid_index.get(&uid) {
                grouped[idx].root.add_component(cloned);
            } else {
                uid_index.insert(uid, grouped.len());
                let mut cal = Document::new_vcalendar();
                cal.root.add_component(cloned);
                grouped.push(cal);
            }
        }

        let objects: VecDeque<Document> = grouped.into_iter().collect();
        Ok(Self { vtimezones, objects })
    }

    /// Returns the next per-UID `VCALENDAR` document, or `None` when exhausted.
    pub fn next_document(&mut self) -> Option<Document> {
        let mut cal = self.objects.pop_front()?;
        cal.root
            .set_property(Property::new("VERSION", "2.0", ValueType::FlatText));
        cal.root
            .set_property(Property::new("PRODID", DEFAULT_PRODID, ValueType::FlatText));
        cal.root
            .set_property(Property::new("CALSCALE", "GREGORIAN", ValueType::FlatText));
        for (_, vtz) in &self.vtimezones {
            cal.root.add_component(vtz.clone());
        }
        Some(cal)
    }
}

/// Splits a stream containing one or more concatenated `VCARD` documents.
///
/// Mirrors PHP's `Sabre\VObject\Splitter\VCard`.
pub struct VCardSplitter<'a> {
    parser: MimeDirParser<'a>,
}

impl<'a> VCardSplitter<'a> {
    /// Creates a new vCard stream splitter.
    #[must_use]
    pub fn new(input: &'a [u8], options: ReadOptions, limits: Limits) -> Self {
        Self {
            parser: MimeDirParser::new(input, options, Charset::Utf8, limits),
        }
    }

    /// Parses and returns the next `VCARD` document, or `Ok(None)` at EOF.
    pub fn next_document(&mut self) -> Result<Option<Document>, VObjectError> {
        match self.parser.parse_next() {
            Ok(doc) => {
                if !doc.is_vcard() {
                    return Err(VObjectError::Parse(
                        "The supplied input contained non-VCARD data.".to_owned(),
                    ));
                }
                Ok(Some(doc))
            }
            Err(VObjectError::Eof(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }
}
