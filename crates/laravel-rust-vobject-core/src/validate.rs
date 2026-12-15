//! Document, component, and property validation and repair matching `Sabre\VObject\*\validate`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use std::collections::{HashMap, HashSet};

use crate::datetime::DateTimeParser;
use crate::limits::ValidateOptions;
use crate::model::{
    Child, Component, Document, DocumentType, Property, PropertyValue, ValueType, minimum_property_values,
};
use crate::parser_mimedir::set_raw_mimedir_value;
use crate::util::{DEFAULT_PRODID, convert_to_utf8, generate_uuid, is_utf8, now_utc_ical};

/// A validation finding returned by [`validate_document`].
///
/// Mirrors each entry of PHP `Node::validate()` (`level`, `message`, `node`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationMessage {
    /// Severity level: `1` = repaired, `2` = warning, `3` = error.
    pub level: u8,
    /// Human-readable description matching `sabre/vobject`'s exact message text.
    pub message: String,
    /// Uppercase name of the component or property where the issue occurred.
    pub node_name: String,
}

#[derive(Debug, Clone, Copy)]
enum Cardinality {
    One,
    Any,
    Optional,
}

/// Validates a [`Document`] (and optionally repairs issues in place when `ValidateOptions::REPAIR`
/// is set).
///
/// Mirrors PHP's `VCalendar::validate($options)` and `VCard::validate($options)`.
pub fn validate_document(doc: &mut Document, options: ValidateOptions) -> Vec<ValidationMessage> {
    if doc.is_vcalendar() {
        validate_vcalendar(doc, options)
    } else if doc.is_vcard() {
        validate_vcard(doc, options)
    } else {
        let doc_type = doc.document_type();
        validate_component(&mut doc.root, doc_type, false, options)
    }
}

fn validate_vcalendar(doc: &mut Document, options: ValidateOptions) -> Vec<ValidationMessage> {
    let doc_type = doc.document_type();
    let has_method = doc.root.first_property("METHOD").is_some();
    let mut warnings = validate_component(&mut doc.root, doc_type, has_method, options);

    if let Some(ver) = doc.root.first_property("VERSION")
        && ver.value_string() != "2.0"
    {
        warnings.push(ValidationMessage {
            level: 3,
            message: "Only iCalendar version 2.0 as defined in rfc5545 is supported.".to_owned(),
            node_name: doc.root.name.clone(),
        });
    }

    let mut uid_list: HashMap<String, (usize, usize)> = HashMap::new();
    let mut components_found = 0usize;
    let mut component_types: Vec<String> = Vec::new();

    for child in doc.root.children_grouped_order() {
        if let Child::Component(comp) = child {
            components_found += 1;
            if !matches!(comp.name.as_str(), "VEVENT" | "VTODO" | "VJOURNAL") {
                continue;
            }
            component_types.push(comp.name.clone());
            let uid = comp
                .first_property("UID")
                .map(Property::value_string)
                .unwrap_or_default();
            let is_master = usize::from(comp.first_property("RECURRENCE-ID").is_none());
            if let Some((count, has_master)) = uid_list.get_mut(&uid) {
                *count += 1;
                if is_master == 1 && *has_master > 0 {
                    warnings.push(ValidationMessage {
                        level: 3,
                        message: format!(
                            "More than one master object was found for the object with UID {uid}"
                        ),
                        node_name: doc.root.name.clone(),
                    });
                }
                *has_master += is_master;
            } else {
                uid_list.insert(uid, (1, is_master));
            }
        }
    }

    if components_found == 0 {
        warnings.push(ValidationMessage {
            level: 3,
            message: "An iCalendar object must have at least 1 component.".to_owned(),
            node_name: doc.root.name.clone(),
        });
    }

    if options.contains(ValidateOptions::PROFILE_CALDAV) {
        if uid_list.len() > 1 {
            warnings.push(ValidationMessage {
                level: 3,
                message: "A calendar object on a CalDAV server may only have components with the same UID."
                    .to_owned(),
                node_name: doc.root.name.clone(),
            });
        }
        if component_types.is_empty() {
            warnings.push(ValidationMessage {
                level: 3,
                message: "A calendar object on a CalDAV server must have at least 1 component (VTODO, VEVENT, VJOURNAL).".to_owned(),
                node_name: doc.root.name.clone(),
            });
        }
        let unique_types: HashSet<&str> = component_types.iter().map(String::as_str).collect();
        if unique_types.len() > 1 {
            warnings.push(ValidationMessage {
                level: 3,
                message: "A calendar object on a CalDAV server may only have 1 type of component (VEVENT, VTODO or VJOURNAL).".to_owned(),
                node_name: doc.root.name.clone(),
            });
        }
        if doc.root.first_property("METHOD").is_some() {
            warnings.push(ValidationMessage {
                level: 3,
                message: "A calendar object on a CalDAV server MUST NOT have a METHOD property.".to_owned(),
                node_name: doc.root.name.clone(),
            });
        }
    }

    warnings
}

fn validate_vcard(doc: &mut Document, options: ValidateOptions) -> Vec<ValidationMessage> {
    let repair = options.contains(ValidateOptions::REPAIR);
    let carddav = options.contains(ValidateOptions::PROFILE_CARDDAV);
    let mut warnings = Vec::new();

    let versions = doc.root.select_properties("VERSION");
    if versions.len() == 1 {
        let ver_str = versions[0].value_string();
        if !matches!(ver_str.as_str(), "2.1" | "3.0" | "4.0") {
            warnings.push(ValidationMessage {
                level: 3,
                message: "Only vcard version 4.0 (RFC6350), version 3.0 (RFC2426) or version 2.1 (icm-vcard-2.1) are supported.".to_owned(),
                node_name: doc.root.name.clone(),
            });
            if repair {
                doc.root
                    .set_property(Property::new("VERSION", "2.1", ValueType::FlatText));
            }
        }
        if ver_str == "2.1" && carddav {
            warnings.push(ValidationMessage {
                level: 3,
                message: "CardDAV servers are not allowed to accept vCard 2.1.".to_owned(),
                node_name: doc.root.name.clone(),
            });
        }
    }

    let uids = doc.root.select_properties("UID");
    if uids.is_empty() {
        let (mut level, msg) = if carddav {
            (3u8, "vCards on CardDAV servers MUST have a UID property.")
        } else {
            (2u8, "Adding a UID to a vCard property is recommended.")
        };
        if repair {
            doc.root
                .set_property(Property::new("UID", generate_uuid(), ValueType::FlatText));
            level = 1;
        }
        warnings.push(ValidationMessage {
            level,
            message: msg.to_owned(),
            node_name: doc.root.name.clone(),
        });
    }

    let fns = doc.root.select_properties("FN");
    if fns.len() != 1 {
        let mut repaired = false;
        if repair && fns.is_empty() {
            if let Some(n_prop) = doc.root.first_property("N") {
                let raw = n_prop.value_string();
                let parts: Vec<&str> = raw.split(';').collect();
                let fn_val = if let Some(&given) = parts.get(1)
                    && !given.is_empty()
                {
                    format!("{given} {}", parts[0])
                } else {
                    parts.first().copied().unwrap_or("").to_owned()
                };
                doc.root
                    .set_property(Property::new("FN", fn_val, ValueType::FlatText));
                repaired = true;
            } else if let Some(org) = doc.root.first_property("ORG") {
                let val = org.value_string();
                doc.root
                    .set_property(Property::new("FN", val, ValueType::FlatText));
                repaired = true;
            } else if let Some(nick) = doc.root.first_property("NICKNAME") {
                let val = nick.value_string();
                doc.root
                    .set_property(Property::new("FN", val, ValueType::FlatText));
                repaired = true;
            } else if let Some(email) = doc.root.first_property("EMAIL") {
                let val = email.value_string();
                doc.root
                    .set_property(Property::new("FN", val, ValueType::FlatText));
                repaired = true;
            }
        }
        warnings.push(ValidationMessage {
            level: if repaired { 1 } else { 3 },
            message: "The FN property must appear in the VCARD component exactly 1 time".to_owned(),
            node_name: doc.root.name.clone(),
        });
    }

    let doc_type = doc.document_type();
    let mut parent_warnings = validate_component(&mut doc.root, doc_type, false, options);
    parent_warnings.extend(warnings);
    parent_warnings
}

fn validate_component(
    comp: &mut Component,
    doc_type: DocumentType,
    parent_has_method: bool,
    options: ValidateOptions,
) -> Vec<ValidationMessage> {
    let repair = options.contains(ValidateOptions::REPAIR);
    let mut messages = Vec::new();
    let mut counters: HashMap<String, usize> = HashMap::new();

    // Validate children in grouped order (matching PHP Component::children()) in O(N).
    let mut group_order: Vec<Vec<usize>> = Vec::new();
    let mut group_map: HashMap<String, usize> = HashMap::new();
    for (idx, ch) in comp.children.iter().enumerate() {
        let n = ch.name().to_ascii_uppercase();
        if let Some(&bucket) = group_map.get(&n) {
            group_order[bucket].push(idx);
        } else {
            let bucket = group_order.len();
            group_map.insert(n, bucket);
            group_order.push(vec![idx]);
        }
    }

    let mut remove_indices: Vec<usize> = Vec::new();
    let comp_has_method = comp.first_property("METHOD").is_some();

    for indices in group_order {
        for idx in indices {
            let child_name = comp.children[idx].name().to_ascii_uppercase();
            *counters.entry(child_name).or_insert(0) += 1;
            match &mut comp.children[idx] {
                Child::Property(prop) => {
                    let (p_msgs, should_remove) = validate_property(prop, doc_type, options);
                    messages.extend(p_msgs);
                    if should_remove {
                        remove_indices.push(idx);
                    }
                }
                Child::Component(sub) => {
                    let sub_msgs = validate_component(sub, doc_type, comp_has_method, options);
                    messages.extend(sub_msgs);
                }
            }
        }
    }

    // Remove properties marked for removal during repair (e.g. RRULE without FREQ) in one O(N) pass.
    if !remove_indices.is_empty() {
        let remove_set: HashSet<usize> = remove_indices.into_iter().collect();
        let mut idx = 0usize;
        comp.children.retain(|_| {
            let keep = !remove_set.contains(&idx);
            idx += 1;
            keep
        });
    }

    // Cardinality rules.
    let rules = validation_rules_for(&comp.name, parent_has_method);
    let defaults = defaults_for(&comp.name);

    for (prop_name, rule) in rules {
        let count = counters.get(prop_name).copied().unwrap_or(0);
        match rule {
            Cardinality::One => {
                if count != 1 {
                    let mut repaired = false;
                    if repair
                        && let Some((_, default_val, default_vt)) =
                            defaults.iter().find(|(k, _, _)| *k == prop_name)
                    {
                        comp.add_property(Property::new(prop_name, default_val.clone(), *default_vt));
                        repaired = true;
                    }
                    messages.push(ValidationMessage {
                        level: if repaired { 1 } else { 3 },
                        message: format!(
                            "{prop_name} MUST appear exactly once in a {} component",
                            comp.name
                        ),
                        node_name: comp.name.clone(),
                    });
                }
            }
            Cardinality::Any => {}
            Cardinality::Optional => {
                if count > 1 {
                    let mut level = 3u8;
                    if repair {
                        let matching: Vec<Property> =
                            comp.select_properties(prop_name).into_iter().cloned().collect();
                        if let Some(first) = matching.first()
                            && matching.iter().all(|p| {
                                p.name == first.name
                                    && p.group == first.group
                                    && p.value_type == first.value_type
                                    && p.value == first.value
                                    && p.parameters == first.parameters
                            })
                        {
                            let kept = first.clone();
                            comp.remove(prop_name);
                            comp.add_property(kept);
                            level = 1;
                        }
                    }
                    messages.push(ValidationMessage {
                        level,
                        message: format!(
                            "{prop_name} MUST NOT appear more than once in a {} component",
                            comp.name
                        ),
                        node_name: comp.name.clone(),
                    });
                }
            }
        }
    }

    // Component-specific post-checks.
    if comp.name == "VTODO"
        && let (Some(due), Some(dtstart)) = (comp.first_property("DUE"), comp.first_property("DTSTART"))
    {
        if due.value_type_name() != dtstart.value_type_name() {
            messages.push(ValidationMessage {
                level: 3,
                message: "The value type (DATE or DATE-TIME) must be identical for DUE and DTSTART"
                    .to_owned(),
                node_name: due.name.clone(),
            });
        } else if let (Ok(Some(due_dt)), Ok(Some(start_dt))) =
            (due.get_datetime(None, None), dtstart.get_datetime(None, None))
            && due_dt.timestamp() < start_dt.timestamp()
        {
            messages.push(ValidationMessage {
                level: 3,
                message: "DUE must occur after DTSTART".to_owned(),
                node_name: due.name.clone(),
            });
        }
    }

    if matches!(comp.name.as_str(), "VAVAILABILITY" | "AVAILABLE")
        && comp.first_property("DTEND").is_some()
        && comp.first_property("DURATION").is_some()
    {
        messages.push(ValidationMessage {
            level: 3,
            message: "DTEND and DURATION cannot both be present".to_owned(),
            node_name: comp.name.clone(),
        });
    }

    messages
}

fn validate_property(
    prop: &mut Property,
    doc_type: DocumentType,
    options: ValidateOptions,
) -> (Vec<ValidationMessage>, bool) {
    let repair = options.contains(ValidateOptions::REPAIR);
    let mut warnings = Vec::new();
    let mut remove_self = false;

    // 1. UTF-8 and control character check.
    let raw_bytes: Vec<u8> = match &prop.value {
        PropertyValue::RawBytes(b) => b.clone(),
        _ => prop.raw_mime_dir_value().into_bytes(),
    };
    if !is_utf8(&raw_bytes) {
        let level = if repair {
            let cleaned = convert_to_utf8(&raw_bytes);
            let _ = set_raw_mimedir_value(prop, &cleaned, usize::MAX);
            1
        } else {
            3
        };
        let message = if let Some(&ctrl) = raw_bytes
            .iter()
            .find(|&&b| b <= 0x08 || b == 0x0B || b == 0x0C || (0x0E..=0x1F).contains(&b) || b == 0x7F)
        {
            format!("Property contained a control character (0x{ctrl:02x})")
        } else {
            format!(
                "Property is not valid UTF-8! {}",
                String::from_utf8_lossy(&raw_bytes)
            )
        };
        warnings.push(ValidationMessage {
            level,
            message,
            node_name: prop.name.clone(),
        });
    }

    // 2. Property name character check (`^[A-Z0-9-]+$`).
    if !prop
        .name
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
    {
        let old_name = prop.name.clone();
        if repair {
            let fixed: String = prop
                .name
                .replace('_', "-")
                .to_ascii_uppercase()
                .chars()
                .filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '-')
                .collect();
            prop.name = fixed;
        }
        warnings.push(ValidationMessage {
            level: if repair { 1 } else { 3 },
            message: format!(
                "The property name: {old_name} contains invalid characters. Only A-Z, 0-9 and - are allowed"
            ),
            node_name: prop.name.clone(),
        });
    }

    // 3. ENCODING parameter validation.
    if let Some(enc_val) = prop.param_value("ENCODING") {
        if doc_type == DocumentType::VCard40 {
            warnings.push(ValidationMessage {
                level: 3,
                message: "ENCODING parameter is not valid in vCard 4.".to_owned(),
                node_name: prop.name.clone(),
            });
        } else {
            let mut enc_upper = enc_val.to_ascii_uppercase();
            let allowed: &[&str] = match doc_type {
                DocumentType::ICalendar20 => &["8BIT", "BASE64"],
                DocumentType::VCard21 => &["QUOTED-PRINTABLE", "BASE64", "8BIT"],
                DocumentType::VCard30 => {
                    if repair && enc_upper == "BASE64" {
                        prop.set_param("ENCODING", "B");
                        enc_upper = "B".to_owned();
                        warnings.push(ValidationMessage {
                            level: 1,
                            message: "ENCODING=BASE64 has been transformed to ENCODING=B.".to_owned(),
                            node_name: prop.name.clone(),
                        });
                    }
                    &["B"]
                }
                _ => &[],
            };
            if !allowed.is_empty() && !allowed.contains(&enc_upper.as_str()) {
                warnings.push(ValidationMessage {
                    level: 3,
                    message: format!("ENCODING={enc_upper} is not valid for this document type."),
                    node_name: prop.name.clone(),
                });
            }
        }
    }

    // 4. Value-type-specific checks.
    match prop.effective_value_type() {
        ValueType::Text | ValueType::FlatText => {
            if let Some(min) = minimum_property_values(&prop.name) {
                let mut parts = prop.parts();
                if parts.len() < min {
                    warnings.push(ValidationMessage {
                        level: if repair { 1 } else { 3 },
                        message: format!(
                            "The {} property must have at least {min} values. It only has {}",
                            prop.name,
                            parts.len()
                        ),
                        node_name: prop.name.clone(),
                    });
                    if repair {
                        parts.resize(min, String::new());
                        prop.value = PropertyValue::Parts(parts);
                    }
                }
            }
        }
        ValueType::DateTime | ValueType::Date => {
            let vtype = prop.value_type_name();
            for v in prop.parts() {
                let res = if vtype == "DATE" {
                    DateTimeParser::parse_date(&v, None)
                } else {
                    DateTimeParser::parse_datetime(&v, None)
                };
                if res.is_err() {
                    warnings.push(ValidationMessage {
                        level: 3,
                        message: format!("The supplied value ({v}) is not a correct {vtype}"),
                        node_name: prop.name.clone(),
                    });
                    break;
                }
            }
        }
        ValueType::VCardDateAndOrTime | ValueType::VCardDate | ValueType::VCardDateTime => {
            let v = prop.value_string();
            if DateTimeParser::parse_vcard_datetime(&v).is_err() {
                warnings.push(ValidationMessage {
                    level: 3,
                    message: format!("The supplied value ({v}) is not a correct DATE-AND-OR-TIME property"),
                    node_name: prop.name.clone(),
                });
            }
        }
        ValueType::Recur => {
            if let PropertyValue::Recur(pairs) = &mut prop.value {
                let mut has_freq = false;
                let mut kept_pairs: Vec<(String, Vec<String>)> = Vec::with_capacity(pairs.len());
                for (key, vals) in pairs.iter() {
                    if key == "FREQ" {
                        has_freq = true;
                    }
                    if vals.len() == 1 && vals[0].is_empty() {
                        warnings.push(ValidationMessage {
                            level: if repair { 1 } else { 3 },
                            message: format!("Invalid value for {key} in {}", prop.name),
                            node_name: prop.name.clone(),
                        });
                        if !repair {
                            kept_pairs.push((key.clone(), vals.clone()));
                        }
                    } else if key == "BYMONTH" {
                        let mut valid_vals = Vec::new();
                        for v in vals {
                            let parsed = v.parse::<i32>();
                            if parsed.is_err() || !(1..=12).contains(&parsed.unwrap_or(0)) {
                                warnings.push(ValidationMessage {
                                    level: if repair { 1 } else { 3 },
                                    message: "BYMONTH in RRULE must have value(s) between 1 and 12!"
                                        .to_owned(),
                                    node_name: prop.name.clone(),
                                });
                                if !repair {
                                    valid_vals.push(v.clone());
                                }
                            } else {
                                valid_vals.push(v.clone());
                            }
                        }
                        if !valid_vals.is_empty() {
                            kept_pairs.push((key.clone(), valid_vals));
                        }
                    } else if key == "BYWEEKNO" {
                        let mut valid_vals = Vec::new();
                        for v in vals {
                            let n = v.parse::<i32>();
                            if !matches!(n, Ok(-53..=-1 | 1..=53)) {
                                warnings.push(ValidationMessage {
                                    level: if repair { 1 } else { 3 },
                                    message:
                                        "BYWEEKNO in RRULE must have value(s) from -53 to -1, or 1 to 53!"
                                            .to_owned(),
                                    node_name: prop.name.clone(),
                                });
                                if !repair {
                                    valid_vals.push(v.clone());
                                }
                            } else {
                                valid_vals.push(v.clone());
                            }
                        }
                        if !valid_vals.is_empty() {
                            kept_pairs.push((key.clone(), valid_vals));
                        }
                    } else if key == "BYYEARDAY" {
                        let mut valid_vals = Vec::new();
                        for v in vals {
                            let n = v.parse::<i32>();
                            if !matches!(n, Ok(-366..=-1 | 1..=366)) {
                                warnings.push(ValidationMessage {
                                    level: if repair { 1 } else { 3 },
                                    message:
                                        "BYYEARDAY in RRULE must have value(s) from -366 to -1, or 1 to 366!"
                                            .to_owned(),
                                    node_name: prop.name.clone(),
                                });
                                if !repair {
                                    valid_vals.push(v.clone());
                                }
                            } else {
                                valid_vals.push(v.clone());
                            }
                        }
                        if !valid_vals.is_empty() {
                            kept_pairs.push((key.clone(), valid_vals));
                        }
                    } else {
                        kept_pairs.push((key.clone(), vals.clone()));
                    }
                }
                if !has_freq {
                    warnings.push(ValidationMessage {
                        level: if repair { 1 } else { 3 },
                        message: format!("FREQ is required in {}", prop.name),
                        node_name: prop.name.clone(),
                    });
                    if repair {
                        remove_self = true;
                    }
                }
                if repair {
                    *pairs = kept_pairs;
                }
            }
        }
        _ => {}
    }

    (warnings, remove_self)
}

fn defaults_for(comp_name: &str) -> Vec<(&'static str, String, ValueType)> {
    match comp_name {
        "VCALENDAR" => vec![
            ("VERSION", "2.0".to_owned(), ValueType::FlatText),
            ("PRODID", DEFAULT_PRODID.to_owned(), ValueType::FlatText),
            ("CALSCALE", "GREGORIAN".to_owned(), ValueType::FlatText),
        ],
        "VCARD" => vec![
            ("VERSION", "4.0".to_owned(), ValueType::FlatText),
            ("PRODID", DEFAULT_PRODID.to_owned(), ValueType::FlatText),
            (
                "UID",
                format!("sabre-vobject-{}", generate_uuid()),
                ValueType::FlatText,
            ),
        ],
        "VEVENT" | "VTODO" | "VJOURNAL" => vec![
            (
                "UID",
                format!("sabre-vobject-{}", generate_uuid()),
                ValueType::FlatText,
            ),
            ("DTSTAMP", now_utc_ical(), ValueType::DateTime),
        ],
        _ => Vec::new(),
    }
}

fn validation_rules_for(comp_name: &str, parent_has_method: bool) -> Vec<(&'static str, Cardinality)> {
    use Cardinality::*;
    match comp_name {
        "VCALENDAR" => vec![
            ("PRODID", One),
            ("VERSION", One),
            ("CALSCALE", Optional),
            ("METHOD", Optional),
        ],
        "VEVENT" => vec![
            ("UID", One),
            ("DTSTAMP", One),
            ("DTSTART", if parent_has_method { Optional } else { One }),
            ("CLASS", Optional),
            ("CREATED", Optional),
            ("DESCRIPTION", Optional),
            ("GEO", Optional),
            ("LAST-MODIFIED", Optional),
            ("LOCATION", Optional),
            ("ORGANIZER", Optional),
            ("PRIORITY", Optional),
            ("SEQUENCE", Optional),
            ("STATUS", Optional),
            ("SUMMARY", Optional),
            ("TRANSP", Optional),
            ("URL", Optional),
            ("RECURRENCE-ID", Optional),
            ("RRULE", Optional),
            ("DTEND", Optional),
            ("DURATION", Optional),
            ("ATTACH", Any),
            ("ATTENDEE", Any),
            ("CATEGORIES", Any),
            ("COMMENT", Any),
            ("CONTACT", Any),
            ("EXDATE", Any),
            ("REQUEST-STATUS", Any),
            ("RELATED-TO", Any),
            ("RESOURCES", Any),
            ("RDATE", Any),
        ],
        "VTODO" => vec![
            ("UID", One),
            ("DTSTAMP", One),
            ("CLASS", Optional),
            ("COMPLETED", Optional),
            ("CREATED", Optional),
            ("DESCRIPTION", Optional),
            ("DTSTART", Optional),
            ("GEO", Optional),
            ("LAST-MODIFIED", Optional),
            ("LOCATION", Optional),
            ("ORGANIZER", Optional),
            ("PERCENT-COMPLETE", Optional),
            ("PRIORITY", Optional),
            ("RECURRENCE-ID", Optional),
            ("SEQUENCE", Optional),
            ("STATUS", Optional),
            ("SUMMARY", Optional),
            ("URL", Optional),
            ("RRULE", Optional),
            ("DUE", Optional),
            ("DURATION", Optional),
            ("ATTACH", Any),
            ("ATTENDEE", Any),
            ("CATEGORIES", Any),
            ("COMMENT", Any),
            ("CONTACT", Any),
            ("EXDATE", Any),
            ("REQUEST-STATUS", Any),
            ("RELATED-TO", Any),
            ("RESOURCES", Any),
            ("RDATE", Any),
        ],
        "VJOURNAL" => vec![
            ("UID", One),
            ("DTSTAMP", One),
            ("CLASS", Optional),
            ("CREATED", Optional),
            ("DTSTART", Optional),
            ("LAST-MODIFIED", Optional),
            ("ORGANIZER", Optional),
            ("RECURRENCE-ID", Optional),
            ("SEQUENCE", Optional),
            ("STATUS", Optional),
            ("SUMMARY", Optional),
            ("URL", Optional),
            ("RRULE", Optional),
            ("ATTACH", Any),
            ("ATTENDEE", Any),
            ("CATEGORIES", Any),
            ("COMMENT", Any),
            ("CONTACT", Any),
            ("DESCRIPTION", Any),
            ("EXDATE", Any),
            ("RELATED-TO", Any),
            ("RDATE", Any),
        ],
        "VALARM" => vec![
            ("ACTION", One),
            ("TRIGGER", One),
            ("DURATION", Optional),
            ("REPEAT", Optional),
            ("ATTACH", Optional),
        ],
        "VFREEBUSY" => vec![
            ("UID", One),
            ("DTSTAMP", One),
            ("CONTACT", Optional),
            ("DTSTART", Optional),
            ("DTEND", Optional),
            ("ORGANIZER", Optional),
            ("URL", Optional),
            ("ATTENDEE", Any),
            ("COMMENT", Any),
            ("FREEBUSY", Any),
            ("REQUEST-STATUS", Any),
        ],
        "VTIMEZONE" => vec![
            ("TZID", One),
            ("LAST-MODIFIED", Optional),
            ("TZURL", Optional),
            ("STANDARD", Any),
            ("DAYLIGHT", Any),
        ],
        "VAVAILABILITY" => vec![
            ("UID", One),
            ("DTSTAMP", One),
            ("BUSYTYPE", Optional),
            ("CLASS", Optional),
            ("CREATED", Optional),
            ("DESCRIPTION", Optional),
            ("DTSTART", Optional),
            ("LAST-MODIFIED", Optional),
            ("ORGANIZER", Optional),
            ("PRIORITY", Optional),
            ("SEQUENCE", Optional),
            ("SUMMARY", Optional),
            ("URL", Optional),
            ("DTEND", Optional),
            ("DURATION", Optional),
            ("CATEGORIES", Any),
            ("COMMENT", Any),
            ("CONTACT", Any),
        ],
        "AVAILABLE" => vec![
            ("UID", One),
            ("DTSTART", One),
            ("DTSTAMP", One),
            ("DTEND", Optional),
            ("DURATION", Optional),
            ("CREATED", Optional),
            ("DESCRIPTION", Optional),
            ("LAST-MODIFIED", Optional),
            ("RECURRENCE-ID", Optional),
            ("RRULE", Optional),
            ("SUMMARY", Optional),
            ("CATEGORIES", Any),
            ("COMMENT", Any),
            ("CONTACT", Any),
            ("EXDATE", Any),
            ("RDATE", Any),
            ("AVAILABLE", Any),
        ],
        "VCARD" => vec![
            ("ADR", Any),
            ("ANNIVERSARY", Optional),
            ("BDAY", Optional),
            ("CALADRURI", Any),
            ("CALURI", Any),
            ("CATEGORIES", Any),
            ("CLIENTPIDMAP", Any),
            ("EMAIL", Any),
            ("FBURL", Any),
            ("IMPP", Any),
            ("GENDER", Optional),
            ("GEO", Any),
            ("KEY", Any),
            ("KIND", Optional),
            ("LANG", Any),
            ("LOGO", Any),
            ("MEMBER", Any),
            ("N", Optional),
            ("NICKNAME", Any),
            ("NOTE", Any),
            ("ORG", Any),
            ("PHOTO", Any),
            ("PRODID", Optional),
            ("RELATED", Any),
            ("REV", Optional),
            ("ROLE", Any),
            ("SOUND", Any),
            ("SOURCE", Any),
            ("TEL", Any),
            ("TITLE", Any),
            ("TZ", Any),
            ("URL", Any),
            ("VERSION", One),
            ("XML", Any),
            ("UID", Optional),
        ],
        _ => Vec::new(),
    }
}
