//! jCal (RFC 7265) and jCard (RFC 7095) JSON parser and serializer.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Number, Value};

use crate::datetime::DateTimeParser;
use crate::error::VObjectError;
use crate::limits::Limits;
use crate::model::{
    Child, Component, Document, Parameter, Property, PropertyValue, ValueType, is_structured_text_property,
};
use crate::util::decode_base64_bounded;

/// Parses a jCal or jCard JSON string into a [`Document`], enforcing [`Limits`].
///
/// Mirrors PHP's `Reader::readJson` and `Parser\Json::parse`.
pub fn parse_json(input: &str, limits: Limits) -> Result<Document, VObjectError> {
    parse_json_mode(input, limits, false)
}

/// Parses a jCal or jCard JSON document strictly (rejecting malformed base64 binary payloads).
pub fn parse_json_strict(input: &str, limits: Limits) -> Result<Document, VObjectError> {
    parse_json_mode(input, limits, true)
}

fn parse_json_mode(input: &str, limits: Limits, strict_binary: bool) -> Result<Document, VObjectError> {
    if input.len() > limits.max_input_bytes {
        return Err(VObjectError::LimitExceeded {
            limit: "max_input_bytes",
            detail: format!(
                "JSON input size {} exceeds limit {}",
                input.len(),
                limits.max_input_bytes
            ),
        });
    }
    if input.trim().is_empty() {
        return Err(VObjectError::Eof(
            "End of input stream, or no input supplied".to_owned(),
        ));
    }
    prescan_json_depth(input, limits.max_json_depth)?;

    let val: Value = serde_json::from_str(input).map_err(|e| VObjectError::Json(e.to_string()))?;
    check_json_depth(&val, 0, limits.max_json_depth)?;

    let arr = val.as_array().ok_or_else(|| {
        VObjectError::Parse("The root component must either be a vcalendar, or a vcard".to_owned())
    })?;
    let root_name = arr.first().and_then(Value::as_str).unwrap_or("");
    let mut doc = match root_name {
        "vcalendar" => Document::new_vcalendar_empty(),
        "vcard" => Document::new_vcard_empty(),
        _ => {
            return Err(VObjectError::Parse(
                "The root component must either be a vcalendar, or a vcard".to_owned(),
            ));
        }
    };

    let mut comp_count = 1usize;
    let mut prop_count = 0usize;

    let props = arr
        .get(1)
        .and_then(Value::as_array)
        .ok_or_else(|| VObjectError::Parse("Missing properties array in jCal/jCard root".to_owned()))?;
    for jprop in props {
        prop_count += 1;
        if prop_count > limits.max_properties {
            return Err(VObjectError::LimitExceeded {
                limit: "max_properties",
                detail: format!("property count exceeded {}", limits.max_properties),
            });
        }
        let p = parse_json_property(&doc, jprop, limits, strict_binary)?;
        doc.root.add_property(p);
    }

    if let Some(comps) = arr.get(2).and_then(Value::as_array) {
        for jcomp in comps {
            let c = parse_json_component(
                &doc,
                jcomp,
                1,
                &mut comp_count,
                &mut prop_count,
                limits,
                strict_binary,
            )?;
            doc.root.add_component(c);
        }
    }

    Ok(doc)
}

fn prescan_json_depth(input: &str, max_depth: usize) -> Result<(), VObjectError> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for b in input.bytes() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'[' | b'{' => {
                depth += 1;
                if depth > max_depth {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_json_depth",
                        detail: format!("JSON nesting depth exceeded {max_depth}"),
                    });
                }
            }
            b']' | b'}' => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    Ok(())
}

fn check_json_depth(val: &Value, depth: usize, max_depth: usize) -> Result<(), VObjectError> {
    if depth > max_depth {
        return Err(VObjectError::LimitExceeded {
            limit: "max_json_depth",
            detail: format!("JSON nesting depth exceeded {max_depth}"),
        });
    }
    match val {
        Value::Array(items) => {
            for item in items {
                check_json_depth(item, depth + 1, max_depth)?;
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                check_json_depth(v, depth + 1, max_depth)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn parse_json_component(
    doc: &Document,
    jcomp: &Value,
    depth: usize,
    comp_count: &mut usize,
    prop_count: &mut usize,
    limits: Limits,
    strict_binary: bool,
) -> Result<Component, VObjectError> {
    if depth >= limits.max_component_depth {
        return Err(VObjectError::LimitExceeded {
            limit: "max_component_depth",
            detail: format!("component depth exceeded {}", limits.max_component_depth),
        });
    }
    *comp_count += 1;
    if *comp_count > limits.max_components {
        return Err(VObjectError::LimitExceeded {
            limit: "max_components",
            detail: format!("component count exceeded {}", limits.max_components),
        });
    }
    let arr = jcomp
        .as_array()
        .ok_or_else(|| VObjectError::Parse("jCal component must be an array".to_owned()))?;
    let name = arr
        .first()
        .and_then(Value::as_str)
        .ok_or_else(|| VObjectError::Parse("jCal component missing name".to_owned()))?;
    validate_vobject_token(name, "component")?;
    let mut comp = Component::new(name);

    if let Some(props) = arr.get(1).and_then(Value::as_array) {
        for jprop in props {
            *prop_count += 1;
            if *prop_count > limits.max_properties {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_properties",
                    detail: format!("property count exceeded {}", limits.max_properties),
                });
            }
            comp.add_property(parse_json_property(doc, jprop, limits, strict_binary)?);
        }
    }
    if let Some(comps) = arr.get(2).and_then(Value::as_array) {
        for child in comps {
            comp.add_component(parse_json_component(
                doc,
                child,
                depth + 1,
                comp_count,
                prop_count,
                limits,
                strict_binary,
            )?);
        }
    }
    Ok(comp)
}

fn parse_json_property(
    doc: &Document,
    jprop: &Value,
    limits: Limits,
    strict_binary: bool,
) -> Result<Property, VObjectError> {
    let arr = jprop
        .as_array()
        .ok_or_else(|| VObjectError::Parse("jCal/jCard property must be an array".to_owned()))?;
    if arr.len() < 3 {
        return Err(VObjectError::Parse(
            "jCal/jCard property array must have at least 3 elements".to_owned(),
        ));
    }
    let prop_name_upper = arr[0]
        .as_str()
        .ok_or_else(|| VObjectError::Parse("property name must be a string".to_owned()))?
        .to_ascii_uppercase();
    validate_vobject_token(&prop_name_upper, "property")?;
    if matches!(prop_name_upper.as_str(), "BEGIN" | "END") {
        return Err(VObjectError::Parse(format!(
            "reserved MimeDir property name {prop_name_upper:?} is not allowed in jCal/jCard"
        )));
    }
    let params_obj = arr[1]
        .as_object()
        .ok_or_else(|| VObjectError::Parse("property parameters must be an object".to_owned()))?;
    let value_type_str = arr[2]
        .as_str()
        .ok_or_else(|| VObjectError::Parse("property value type must be a string".to_owned()))?
        .to_ascii_uppercase();
    validate_vobject_token(&value_type_str, "value type")?;

    if params_obj.len() > limits.max_parameters_per_property {
        return Err(VObjectError::LimitExceeded {
            limit: "max_parameters_per_property",
            detail: format!("parameter count exceeded {}", limits.max_parameters_per_property),
        });
    }

    let mut group: Option<String> = None;
    let mut parameters = Vec::new();
    for (k, v) in params_obj {
        if k.eq_ignore_ascii_case("group") {
            if let Some(g) = v.as_str() {
                validate_vobject_token(g, "group")?;
                group = Some(g.to_owned());
            }
            continue;
        }
        validate_vobject_token(k, "parameter")?;
        let values = match v {
            Value::Array(items) => items.iter().map(json_scalar_to_string).collect(),
            Value::Null => Vec::new(),
            other => vec![json_scalar_to_string(other)],
        };
        parameters.push(Parameter::from_parts(k.to_ascii_uppercase(), values));
    }

    let full_name = match &group {
        Some(g) => format!("{g}.{prop_name_upper}"),
        None => prop_name_upper.clone(),
    };

    let default_vt = doc.resolve_value_type(&prop_name_upper, None);
    let mut prop = doc.create_property(&full_name, None, parameters, Some(&value_type_str));
    let raw_values = &arr[3..];
    set_json_value(
        &mut prop,
        raw_values,
        limits.max_binary_decoded_bytes,
        strict_binary,
    )?;

    // Match sabre/vobject Json::parseProperty: normalize FlatText == Text when deciding VALUE=.
    let norm_default = if default_vt == ValueType::FlatText {
        ValueType::Text
    } else {
        default_vt
    };
    let norm_actual = if prop.value_type == ValueType::FlatText {
        ValueType::Text
    } else {
        prop.value_type
    };
    if norm_default != norm_actual {
        prop.set_param("VALUE", value_type_str);
    }

    Ok(prop)
}

fn set_json_value(
    prop: &mut Property,
    values: &[Value],
    max_binary_bytes: usize,
    strict_binary: bool,
) -> Result<(), VObjectError> {
    match prop.value_type {
        ValueType::Binary => {
            let s = if strict_binary {
                if values.len() != 1 {
                    return Err(VObjectError::InvalidData(
                        "jCal/jCard binary property must have exactly one string value".to_owned(),
                    ));
                }
                values[0].as_str().ok_or_else(|| {
                    VObjectError::InvalidData("jCal/jCard binary value must be a string".to_owned())
                })?
            } else {
                values.first().and_then(Value::as_str).unwrap_or("")
            };
            let decoded = decode_base64_bounded(s, max_binary_bytes, strict_binary)?;
            prop.value = PropertyValue::Binary(decoded);
        }
        ValueType::Boolean => {
            let b = values
                .first()
                .map(|v| {
                    v.as_bool()
                        .unwrap_or_else(|| json_scalar_to_string(v).eq_ignore_ascii_case("TRUE"))
                })
                .unwrap_or(false);
            prop.value = PropertyValue::Boolean(b);
        }
        ValueType::Integer => {
            let n = values
                .first()
                .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                .unwrap_or(0);
            prop.value = PropertyValue::Integer(n);
        }
        ValueType::Float => {
            let mut floats = Vec::new();
            for v in values {
                if let Some(arr) = v.as_array() {
                    for item in arr {
                        floats.push(item.as_f64().unwrap_or(0.0));
                    }
                } else {
                    floats.push(v.as_f64().unwrap_or(0.0));
                }
            }
            prop.value = PropertyValue::Floats(floats);
        }
        ValueType::DateTime | ValueType::Date => {
            let parts = values
                .iter()
                .map(|v| json_scalar_to_string(v).replace([':', '-'], ""))
                .collect();
            prop.value = PropertyValue::Parts(parts);
        }
        ValueType::Period => {
            let mut parts = Vec::new();
            for v in values {
                if let Some(pair) = v.as_array() {
                    let joined = pair
                        .iter()
                        .map(json_scalar_to_string)
                        .collect::<Vec<_>>()
                        .join("/");
                    parts.push(joined.replace([':', '-'], ""));
                } else {
                    parts.push(json_scalar_to_string(v).replace([':', '-'], ""));
                }
            }
            prop.value = PropertyValue::Parts(parts);
        }
        ValueType::Recur => {
            if let Some(obj) = values.first().and_then(Value::as_object) {
                const MAX_RRULE_PARTS: usize = 64;
                if obj.len() > MAX_RRULE_PARTS {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_parameters_per_property",
                        detail: format!("RRULE exceeded {MAX_RRULE_PARTS} distinct parts"),
                    });
                }
                let mut pairs = Vec::with_capacity(obj.len());
                for (k, v) in obj {
                    let upper_k = k.to_ascii_uppercase();
                    let items = match v {
                        Value::Array(arr) => arr
                            .iter()
                            .map(|x| json_scalar_to_string(x).to_ascii_uppercase())
                            .collect(),
                        other => {
                            let mut s = json_scalar_to_string(other).to_ascii_uppercase();
                            if k == "until" {
                                s = s.replace([':', '-'], "");
                            }
                            if s.contains(',') {
                                s.split(',').map(str::to_owned).collect()
                            } else {
                                vec![s]
                            }
                        }
                    };
                    pairs.push((upper_k, items));
                }
                prop.value = PropertyValue::Recur(pairs);
            }
        }
        ValueType::Time | ValueType::UtcOffset => {
            let parts = values
                .iter()
                .map(|v| json_scalar_to_string(v).replace(':', ""))
                .collect();
            prop.value = PropertyValue::Parts(parts);
        }
        _ => {
            if values.len() == 1
                && let Some(arr) = values[0].as_array()
            {
                let parts = arr.iter().map(json_scalar_to_string).collect();
                prop.value = PropertyValue::Parts(parts);
            } else {
                let parts = values.iter().map(json_scalar_to_string).collect();
                prop.value = PropertyValue::Parts(parts);
            }
        }
    }
    Ok(())
}

/// Converts a [`Document`] into a jCal or jCard `serde_json::Value`.
///
/// Mirrors PHP's `Component::jsonSerialize()` and `VCard::jsonSerialize()`.
pub fn document_to_json_value(doc: &Document) -> Result<Value, VObjectError> {
    if doc.is_vcard() {
        let mut props = Vec::new();
        for child in doc.root.children_grouped_order() {
            if let Child::Property(p) = child {
                props.push(property_to_json_value(p, &doc.root)?);
            }
        }
        Ok(Value::Array(vec![
            Value::String(doc.root.name.to_ascii_lowercase()),
            Value::Array(props),
        ]))
    } else {
        component_to_json_value(&doc.root, &doc.root)
    }
}

/// Serializes a [`Document`] as compact jCal or jCard JSON.
///
/// Mirrors PHP's `Writer::writeJson`.
pub fn write_json(doc: &Document) -> Result<String, VObjectError> {
    let val = document_to_json_value(doc)?;
    serde_json::to_string(&val).map_err(|e| VObjectError::Json(e.to_string()))
}

fn component_to_json_value(comp: &Component, root: &Component) -> Result<Value, VObjectError> {
    let mut props = Vec::new();
    let mut comps = Vec::new();
    for child in comp.children_grouped_order() {
        match child {
            Child::Property(p) => props.push(property_to_json_value(p, root)?),
            Child::Component(c) => comps.push(component_to_json_value(c, root)?),
        }
    }
    Ok(Value::Array(vec![
        Value::String(comp.name.to_ascii_lowercase()),
        Value::Array(props),
        Value::Array(comps),
    ]))
}

pub(crate) fn property_to_json_value(prop: &Property, root: &Component) -> Result<Value, VObjectError> {
    let mut params_map = Map::new();
    for param in &prop.parameters {
        if param.name == "VALUE" {
            continue;
        }
        let val = match param.values.len() {
            0 => Value::Null,
            1 => Value::String(param.values[0].clone()),
            _ => Value::Array(param.values.iter().cloned().map(Value::String).collect()),
        };
        params_map.insert(param.name.to_ascii_lowercase(), val);
    }
    if let Some(g) = &prop.group
        && !g.is_empty()
    {
        params_map.insert("group".to_owned(), Value::String(g.clone()));
    }

    let mut arr = vec![
        Value::String(prop.name.to_ascii_lowercase()),
        Value::Object(params_map),
        Value::String(prop.value_type_name().to_ascii_lowercase()),
    ];
    let json_vals = property_json_values(prop, root)?;
    arr.extend(json_vals);
    Ok(Value::Array(arr))
}

pub(crate) fn format_xml_or_json_until(raw_v: &str, root: &Component) -> String {
    let dt_prop = Property::new("UNTIL", raw_v, ValueType::DateTime);
    if let Ok(vals) = property_json_values(&dt_prop, root)
        && let Some(Value::String(s)) = vals.into_iter().next()
    {
        return s;
    }
    raw_v.to_owned()
}

/// Computes the JSON value elements (from index 3 onward) for a [`Property`].
///
/// Mirrors PHP's `Property::getJsonValue()`.
pub(crate) fn property_json_values(prop: &Property, root: &Component) -> Result<Vec<Value>, VObjectError> {
    match prop.effective_value_type() {
        ValueType::Binary => {
            let bytes = prop.as_binary().unwrap_or(&[]);
            Ok(vec![Value::String(BASE64.encode(bytes))])
        }
        ValueType::Boolean => {
            let b = matches!(prop.value, PropertyValue::Boolean(true));
            Ok(vec![Value::Bool(b)])
        }
        ValueType::Integer => {
            let n = match prop.value {
                PropertyValue::Integer(n) => n,
                _ => prop.value_string().parse::<i64>().unwrap_or(0),
            };
            Ok(vec![Value::Number(Number::from(n))])
        }
        ValueType::Float => {
            let fs = match &prop.value {
                PropertyValue::Floats(v) => v.clone(),
                _ => prop
                    .parts()
                    .iter()
                    .map(|s| s.parse::<f64>().unwrap_or(0.0))
                    .collect(),
            };
            let nums: Vec<Value> = fs
                .into_iter()
                .map(|f| Number::from_f64(f).map_or(Value::Null, Value::Number))
                .collect();
            if prop.name == "GEO" {
                Ok(vec![Value::Array(nums)])
            } else {
                Ok(nums)
            }
        }
        ValueType::DateTime | ValueType::Date => {
            let dts = prop.get_datetimes(None, Some(root))?;
            let has_time = prop.has_time();
            let is_floating = prop.is_floating();
            let is_utc = !is_floating
                && dts.first().is_some_and(|dt| {
                    dt.time_zone() == &jiff::tz::TimeZone::UTC
                        || matches!(dt.time_zone().iana_name(), Some("UTC" | "GMT" | "Z"))
                });
            let mut out = Vec::with_capacity(dts.len());
            for dt in dts {
                if has_time {
                    let suffix = if is_utc { "Z" } else { "" };
                    out.push(Value::String(format!(
                        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{suffix}",
                        dt.year(),
                        dt.month(),
                        dt.day(),
                        dt.hour(),
                        dt.minute(),
                        dt.second()
                    )));
                } else {
                    out.push(Value::String(format!(
                        "{:04}-{:02}-{:02}",
                        dt.year(),
                        dt.month(),
                        dt.day()
                    )));
                }
            }
            Ok(out)
        }
        ValueType::Period => {
            let mut out = Vec::new();
            for item in prop.parts() {
                let Some((start, end)) = item.split_once('/') else {
                    return Err(VObjectError::InvalidData(format!("invalid PERIOD value: {item}")));
                };
                let start_dt = DateTimeParser::parse_datetime(start, None)?;
                let start_utc = if start.ends_with('Z') { "Z" } else { "" };
                let start_fmt = format!(
                    "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{start_utc}",
                    start_dt.year(),
                    start_dt.month(),
                    start_dt.day(),
                    start_dt.hour(),
                    start_dt.minute(),
                    start_dt.second()
                );
                if end.starts_with('P') {
                    out.push(Value::Array(vec![
                        Value::String(start_fmt),
                        Value::String(end.to_owned()),
                    ]));
                } else {
                    let end_dt = DateTimeParser::parse_datetime(end, None)?;
                    let end_utc = if end.ends_with('Z') { "Z" } else { "" };
                    let end_fmt = format!(
                        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{end_utc}",
                        end_dt.year(),
                        end_dt.month(),
                        end_dt.day(),
                        end_dt.hour(),
                        end_dt.minute(),
                        end_dt.second()
                    );
                    out.push(Value::Array(vec![
                        Value::String(start_fmt),
                        Value::String(end_fmt),
                    ]));
                }
            }
            Ok(out)
        }
        ValueType::Recur => {
            let mut map = Map::new();
            if let PropertyValue::Recur(pairs) = &prop.value {
                for (k, vs) in pairs {
                    let key_lower = k.to_ascii_lowercase();
                    if k == "UNTIL" {
                        let raw_v = vs.first().map_or("", String::as_str);
                        let formatted = format_xml_or_json_until(raw_v, root);
                        map.insert(key_lower, Value::String(formatted));
                    } else if k == "COUNT" {
                        let n = vs.first().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
                        map.insert(key_lower, Value::Number(Number::from(n)));
                    } else if vs.len() == 1 {
                        map.insert(key_lower, Value::String(vs[0].clone()));
                    } else {
                        map.insert(
                            key_lower,
                            Value::Array(vs.iter().cloned().map(Value::String).collect()),
                        );
                    }
                }
            }
            Ok(vec![Value::Object(map)])
        }
        ValueType::VCardDateAndOrTime | ValueType::VCardDate | ValueType::VCardDateTime => {
            let parts = DateTimeParser::parse_vcard_datetime(&prop.value_string())?;
            Ok(vec![Value::String(format_vcard_date_json(&parts))])
        }
        ValueType::VCardTimeStamp => {
            let parts = DateTimeParser::parse_vcard_datetime(&prop.value_string())?;
            let mut s = format!(
                "{}-{}-{}T{}:{}:{}",
                parts.year.as_deref().unwrap_or(""),
                parts.month.as_deref().unwrap_or(""),
                parts.date.as_deref().unwrap_or(""),
                parts.hour.as_deref().unwrap_or(""),
                parts.minute.as_deref().unwrap_or(""),
                parts.second.as_deref().unwrap_or("")
            );
            if let Some(tz) = &parts.timezone {
                s.push_str(tz);
            }
            Ok(vec![Value::String(s)])
        }
        ValueType::Time => {
            let parts = DateTimeParser::parse_vcard_time(&prop.value_string())?;
            let mut s = String::new();
            if let Some(h) = &parts.hour {
                s.push_str(h);
                if parts.minute.is_some() {
                    s.push(':');
                }
            } else {
                s.push('-');
            }
            if let Some(m) = &parts.minute {
                s.push_str(m);
                if parts.second.is_some() {
                    s.push(':');
                }
            } else if parts.second.is_some() {
                s.push('-');
            }
            if let Some(sec) = &parts.second {
                s.push_str(sec);
            }
            if let Some(tz) = &parts.timezone {
                s.push_str(tz);
            }
            Ok(vec![Value::String(s)])
        }
        ValueType::UtcOffset => {
            let out = prop
                .parts()
                .into_iter()
                .map(|s| {
                    if s.is_ascii() && s.len() == 5 && (s.starts_with('+') || s.starts_with('-')) {
                        Value::String(format!("{}:{}", &s[..3], &s[3..]))
                    } else {
                        Value::String(s)
                    }
                })
                .collect();
            Ok(out)
        }
        ValueType::Text => {
            if is_structured_text_property(&prop.name) {
                Ok(vec![Value::Array(
                    prop.parts().into_iter().map(Value::String).collect(),
                )])
            } else {
                Ok(prop.parts().into_iter().map(Value::String).collect())
            }
        }
        ValueType::Unknown => Ok(vec![Value::String(prop.raw_mime_dir_value())]),
        _ => Ok(prop.parts().into_iter().map(Value::String).collect()),
    }
}

fn format_vcard_date_json(parts: &crate::datetime::VCardDateParts) -> String {
    let mut s = String::new();
    if let Some(y) = &parts.year {
        s.push_str(y);
        if parts.month.is_some() {
            s.push('-');
        }
    } else if parts.month.is_some() || parts.date.is_some() {
        s.push_str("--");
    }

    if let Some(m) = &parts.month {
        s.push_str(m);
        if parts.date.is_some() {
            s.push('-');
        }
    } else if parts.date.is_some() {
        s.push('-');
    }

    if let Some(d) = &parts.date {
        s.push_str(d);
    }

    if parts.hour.is_none() && parts.minute.is_none() && parts.second.is_none() {
        return s;
    }

    s.push('T');
    if let Some(h) = &parts.hour {
        s.push_str(h);
        if parts.minute.is_some() {
            s.push(':');
        }
    } else {
        s.push('-');
    }
    if let Some(m) = &parts.minute {
        s.push_str(m);
        if parts.second.is_some() {
            s.push(':');
        }
    } else if parts.second.is_some() {
        s.push('-');
    }
    if let Some(sec) = &parts.second {
        s.push_str(sec);
    }
    if let Some(tz) = &parts.timezone {
        s.push_str(tz);
    }
    s
}

fn validate_vobject_token(token: &str, kind: &str) -> Result<(), VObjectError> {
    if token.is_empty() || token.len() > 256 || !token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(VObjectError::Parse(format!(
            "invalid {kind} name in jCal/jCard input"
        )));
    }
    Ok(())
}

fn json_scalar_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}
