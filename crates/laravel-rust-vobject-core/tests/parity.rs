//! PHP parity conformance tests against the committed fixtures in `conformance/fixtures/`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use jiff::ZonedDateTime;
use jiff::tz::TimeZone;
use laravel_rust_vobject_core::*;
use serde_json::{Map, Value, json};

fn conformance_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("conformance")
}

fn load_group(group: &str) -> (Vec<Value>, Map<String, Value>) {
    let cases_path = conformance_dir().join("cases").join(format!("{group}.json"));
    let fixtures_path = conformance_dir().join("fixtures").join(format!("{group}.json"));
    let cases_json: Value = serde_json::from_str(&std::fs::read_to_string(&cases_path).unwrap()).unwrap();
    let fixtures_json: Value =
        serde_json::from_str(&std::fs::read_to_string(&fixtures_path).unwrap()).unwrap();
    let cases = cases_json["cases"].as_array().unwrap().clone();
    let fixtures = fixtures_json["cases"].as_object().unwrap().clone();
    (cases, fixtures)
}

fn decode_hex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn decode_case_input(case: &Value) -> Vec<u8> {
    if let Some(hex) = case.get("input_hex").and_then(Value::as_str) {
        return decode_hex(hex);
    }
    let mut bytes = Vec::new();
    if case
        .get("input_utf8_bom")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    if let Some(s) = case.get("input").and_then(Value::as_str) {
        bytes.extend_from_slice(s.as_bytes());
    }
    bytes
}

fn normalize_dynamic(s: &str, norm_dtstamp: bool, norm_uid: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for line in s.split_inclusive("\r\n") {
        if norm_dtstamp
            && line.starts_with("DTSTAMP:")
            && line.len() == "DTSTAMP:20260101T000000Z\r\n".len()
            && line.ends_with("Z\r\n")
        {
            out.push_str("DTSTAMP:<DYNAMIC_DTSTAMP>\r\n");
            continue;
        }
        if norm_uid && let Some(rest) = line.strip_prefix("UID:") {
            let trimmed = rest.trim_end_matches("\r\n");
            let stripped = trimmed.strip_prefix("sabre-vobject-").unwrap_or(trimmed);
            if validate_uuid(stripped) {
                out.push_str("UID:<DYNAMIC_UID>\r\n");
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

fn format_dt_php(dt: &ZonedDateTime) -> String {
    let off = dt.offset().seconds();
    let sign = if off >= 0 { '+' } else { '-' };
    let abs = off.abs();
    let h = abs / 3600;
    let m = (abs % 3600) / 60;
    let tz_name = if dt.time_zone() == &TimeZone::UTC {
        "UTC"
    } else {
        dt.time_zone().iana_name().unwrap_or("UTC")
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{sign}{h:02}:{m:02}[{tz_name}]",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second()
    )
}

fn parse_iso_zoned(s: &str, tz_name: &str) -> ZonedDateTime {
    let tz = TimeZoneUtil::get_timezone(tz_name, None, true).unwrap().zone;
    if let Some(stripped) = s.strip_suffix('Z') {
        let civil: jiff::civil::DateTime = stripped.parse().unwrap();
        civil.to_zoned_datetime(TimeZone::UTC).unwrap()
    } else {
        let civil: jiff::civil::DateTime = s.parse().unwrap();
        civil.to_zoned_datetime(tz).unwrap()
    }
}

fn run_case(case: &Value) -> Value {
    let op = case["op"].as_str().unwrap();
    match op {
        "read_serialize" => {
            let input = decode_case_input(case);
            let opts =
                ReadOptions::from_bits(case.get("options").and_then(Value::as_u64).unwrap_or(0) as u32);
            let doc = Reader::read(&input, opts, Charset::Utf8).unwrap();
            json!({
                "document_type": doc.document_type().code(),
                "serialized": Writer::write(&doc),
            })
        }
        "read_serialize_inspect" => {
            let input = decode_case_input(case);
            let opts =
                ReadOptions::from_bits(case.get("options").and_then(Value::as_u64).unwrap_or(0) as u32);
            let doc = Reader::read(&input, opts, Charset::Utf8).unwrap();
            let target = match case.get("inspect_component").and_then(Value::as_str) {
                Some(c) => doc.root.first_component(c).unwrap(),
                None => &doc.root,
            };
            let prop = target
                .first_property(case["inspect_property"].as_str().unwrap())
                .unwrap();
            let mut params = Map::new();
            for p in &prop.parameters {
                params.insert(
                    p.name.clone(),
                    json!({
                        "value": p.value(),
                        "parts": p.parts(),
                        "no_name": p.no_name,
                    }),
                );
            }
            json!({
                "document_type": doc.document_type().code(),
                "serialized": Writer::write(&doc),
                "property_value": prop.value_string(),
                "property_parts": prop.parts(),
                "property_value_type": prop.value_type_name(),
                "parameters": params,
            })
        }
        "select_test" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            let mut select_map = Map::new();
            for q in case["queries"].as_array().unwrap() {
                let qs = q.as_str().unwrap();
                let matches: Vec<Value> = doc
                    .root
                    .select_properties(qs)
                    .into_iter()
                    .map(|p| {
                        let prefix = p.group.as_deref().map(|g| format!("{g}.")).unwrap_or_default();
                        Value::String(format!("{prefix}{}:{}", p.name, p.value_string()))
                    })
                    .collect();
                select_map.insert(qs.to_owned(), Value::Array(matches));
            }
            json!({
                "serialized": Writer::write(&doc),
                "select": select_map,
            })
        }
        "read_error" => {
            let opts =
                ReadOptions::from_bits(case.get("options").and_then(Value::as_u64).unwrap_or(0) as u32);
            let err = Reader::read(decode_case_input(case), opts, Charset::Utf8).is_err();
            json!({ "error": err })
        }
        "unescape_value" => {
            let input = case["input"].as_str().unwrap();
            let delim = case["delimiter"].as_str().unwrap();
            if delim.is_empty() {
                json!({ "result": unescape_value_single(input) })
            } else {
                let ch = delim.chars().next().unwrap();
                json!({ "result": unescape_value_parts(input, ch) })
            }
        }
        "inspect_value_types" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            let ev = doc.root.first_component("VEVENT").unwrap();
            let mut out = Vec::new();
            for child in ev.children() {
                let Child::Property(p) = child else { continue };
                let mut entry = Map::new();
                entry.insert("name".to_owned(), json!(p.name));
                entry.insert("value_type".to_owned(), json!(p.value_type_name()));
                entry.insert("raw".to_owned(), json!(p.raw_mime_dir_value()));
                if p.name == "ATTACH" {
                    entry.insert("value".to_owned(), json!("<binary>"));
                    entry.insert("binary_hex".to_owned(), json!(encode_hex(p.as_binary().unwrap())));
                } else if p.value_type == ValueType::Boolean {
                    let b = matches!(p.value, PropertyValue::Boolean(true));
                    entry.insert("value".to_owned(), json!(b));
                } else if p.value_type == ValueType::Integer {
                    if let PropertyValue::Integer(n) = p.value {
                        entry.insert("value".to_owned(), json!(n));
                    } else {
                        entry.insert("value".to_owned(), json!(p.value_string()));
                    }
                } else {
                    entry.insert("value".to_owned(), json!(p.value_string()));
                }
                if p.name == "ORGANIZER" {
                    entry.insert("normalized".to_owned(), json!(p.normalized_cal_address()));
                }
                if p.name == "RRULE" {
                    let mut rmap = Map::new();
                    for (k, vs) in p.as_recur_parts().unwrap() {
                        if vs.len() == 1 {
                            rmap.insert(k.clone(), json!(vs[0]));
                        } else {
                            rmap.insert(k.clone(), json!(vs));
                        }
                    }
                    entry.insert("parts".to_owned(), Value::Object(rmap));
                }
                out.push(Value::Object(entry));
            }
            json!({
                "event_props": out,
                "serialized": Writer::write(&doc),
            })
        }
        "inspect_vcard_types" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            let mut props = Vec::new();
            for child in doc.root.children() {
                let Child::Property(p) = child else { continue };
                props.push(json!({
                    "name": p.name,
                    "value_type": p.value_type_name(),
                    "raw": p.raw_mime_dir_value(),
                }));
            }
            json!({
                "document_type": doc.document_type().code(),
                "props": props,
                "serialized": Writer::write(&doc),
            })
        }
        "guess_param_names" => {
            let mut map = Map::new();
            for v in case["values"].as_array().unwrap() {
                let vs = v.as_str().unwrap();
                map.insert(vs.to_owned(), json!(Parameter::guess_parameter_name_by_value(vs)));
            }
            json!({ "guessed": map })
        }
        "mimedir_to_json" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            json!({ "json": Writer::to_json_value(&doc).unwrap() })
        }
        "json_to_mimedir" => {
            let doc = Reader::read_json(case["input"].as_str().unwrap()).unwrap();
            json!({
                "document_type": doc.document_type().code(),
                "serialized": Writer::write(&doc),
                "json": Writer::to_json_value(&doc).unwrap(),
            })
        }
        "json_read_error" => {
            let err = Reader::read_json(case["input"].as_str().unwrap()).is_err();
            json!({ "error": err })
        }
        "mimedir_to_xml" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            json!({ "xml": Writer::write_xml(&doc).unwrap() })
        }
        "xml_to_mimedir" => {
            let doc = Reader::read_xml(case["input"].as_str().unwrap()).unwrap();
            json!({
                "document_type": doc.document_type().code(),
                "serialized": Writer::write(&doc),
            })
        }
        "xml_read_error" => {
            let err = Reader::read_xml(case["input"].as_str().unwrap()).is_err();
            json!({ "error": err })
        }
        "validate" => {
            let read_opts =
                ReadOptions::from_bits(case.get("read_options").and_then(Value::as_u64).unwrap_or(0) as u32);
            let val_opts = ValidateOptions::from_bits(case["options"].as_u64().unwrap() as u32);
            let mut doc = Reader::read(decode_case_input(case), read_opts, Charset::Utf8).unwrap();
            let msgs = doc.validate(val_opts);
            let warnings: Vec<Value> = msgs
                .into_iter()
                .map(|m| {
                    json!({
                        "level": m.level,
                        "message": m.message,
                        "node_name": m.node_name,
                    })
                })
                .collect();
            let is_repair = val_opts.contains(ValidateOptions::REPAIR);
            json!({
                "warnings": warnings,
                "serialized": normalize_dynamic(&Writer::write(&doc), is_repair, is_repair),
            })
        }
        "vcard_convert" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            let target = DocumentType::from_code(case["target"].as_u64().unwrap() as u8).unwrap();
            let conv = doc.convert(target).unwrap();
            json!({
                "document_type": conv.document_type().code(),
                "serialized": Writer::write(&conv),
            })
        }
        "vcard_convert_error" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            let target = DocumentType::from_code(case["target"].as_u64().unwrap() as u8).unwrap();
            json!({ "error": doc.convert(target).is_err() })
        }
        "vcard_lookup" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            let mut pref = Map::new();
            for p in case["preferred"].as_array().unwrap() {
                let ps = p.as_str().unwrap();
                pref.insert(
                    ps.to_owned(),
                    doc.preferred(ps).map_or(Value::Null, |n| json!(n.value_string())),
                );
            }
            let mut by_type = Map::new();
            for pair in case["by_type"].as_array().unwrap() {
                let p = pair[0].as_str().unwrap();
                let t = pair[1].as_str().unwrap();
                by_type.insert(
                    format!("{p}:{t}"),
                    doc.get_by_type(p, t)
                        .map_or(Value::Null, |n| json!(n.value_string())),
                );
            }
            let mut by_types = Map::new();
            for pair in case["by_types"].as_array().unwrap() {
                let p = pair[0].as_str().unwrap();
                let ts: Vec<&str> = pair[1]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_str().unwrap())
                    .collect();
                by_types.insert(
                    format!("{p}:{}", ts.join(",")),
                    doc.get_by_types(p, &ts)
                        .map_or(Value::Null, |n| json!(n.value_string())),
                );
            }
            json!({
                "preferred": pref,
                "by_type": by_type,
                "by_types": by_types,
            })
        }
        "dt_parse_datetime" => {
            let tz = case["tz"]
                .as_str()
                .map(|s| TimeZoneUtil::get_timezone(s, None, true).unwrap().zone);
            let dt = DateTimeParser::parse_datetime(case["input"].as_str().unwrap(), tz.as_ref()).unwrap();
            json!({ "formatted": format_dt_php(&dt), "timestamp": dt.timestamp().as_second() })
        }
        "dt_parse_date" => {
            let tz = case["tz"]
                .as_str()
                .map(|s| TimeZoneUtil::get_timezone(s, None, true).unwrap().zone);
            let dt = DateTimeParser::parse_date(case["input"].as_str().unwrap(), tz.as_ref()).unwrap();
            json!({ "formatted": format_dt_php(&dt), "timestamp": dt.timestamp().as_second() })
        }
        "dt_parse_duration" => {
            let input = case["input"].as_str().unwrap();
            let d = DateTimeParser::parse_duration(input).unwrap();
            let s = DateTimeParser::parse_duration_as_string(input).unwrap();
            json!({
                "days": d.days,
                "hours": d.hours,
                "minutes": d.minutes,
                "seconds": d.seconds,
                "invert": d.invert,
                "as_string": s,
            })
        }
        "dt_parse_error" => {
            let input = case["input"].as_str().unwrap();
            let res = DateTimeParser::parse_datetime(input, None);
            json!({ "error": res.is_err() })
        }
        "dt_parse_vcard_datetime" => {
            let mut out = Map::new();
            for inp in case["inputs"].as_array().unwrap() {
                let s = inp.as_str().unwrap();
                let p = DateTimeParser::parse_vcard_datetime(s).unwrap();
                out.insert(
                    s.to_owned(),
                    json!({
                        "year": p.year, "month": p.month, "date": p.date,
                        "hour": p.hour, "minute": p.minute, "second": p.second,
                        "timezone": p.timezone,
                    }),
                );
            }
            json!({ "parsed": out })
        }
        "dt_parse_vcard_time" => {
            let mut out = Map::new();
            for inp in case["inputs"].as_array().unwrap() {
                let s = inp.as_str().unwrap();
                let p = DateTimeParser::parse_vcard_time(s).unwrap();
                out.insert(
                    s.to_owned(),
                    json!({
                        "hour": p.hour, "minute": p.minute, "second": p.second,
                        "timezone": p.timezone,
                    }),
                );
            }
            json!({ "parsed": out })
        }
        "dt_parse_vcard_date_and_or_time" => {
            let mut out = Map::new();
            for inp in case["inputs"].as_array().unwrap() {
                let s = inp.as_str().unwrap();
                let p = DateTimeParser::parse_vcard_date_and_or_time(s).unwrap();
                out.insert(
                    s.to_owned(),
                    json!({
                        "year": p.year, "month": p.month, "date": p.date,
                        "hour": p.hour, "minute": p.minute, "second": p.second,
                        "timezone": p.timezone,
                    }),
                );
            }
            json!({ "parsed": out })
        }
        "tz_resolve" => {
            let mut out = Map::new();
            for c in case["cases"].as_array().unwrap() {
                let tzid = c["tzid"].as_str().unwrap();
                let fail = c["fail"].as_bool().unwrap();
                let res = TimeZoneUtil::get_timezone(tzid, None, fail).unwrap();
                out.insert(tzid.to_owned(), json!(res.name));
            }
            json!({ "resolved": out })
        }
        "tz_resolve_vcal" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            let mut out = Map::new();
            for tzid in case["tzids"].as_array().unwrap() {
                let t = tzid.as_str().unwrap();
                let res = TimeZoneUtil::get_timezone(t, Some(&doc.root), true).unwrap();
                out.insert(t.to_owned(), json!(res.name));
            }
            json!({ "resolved": out })
        }
        "tz_resolve_error" => {
            let err = TimeZoneUtil::get_timezone(case["tzid"].as_str().unwrap(), None, true).is_err();
            json!({ "error": err })
        }
        "rrule_iter" => {
            let tz_name = case["tz"].as_str().unwrap();
            let start = parse_iso_zoned(case["start"].as_str().unwrap(), tz_name);
            let mut it =
                RRuleIterator::from_str(case["rrule"].as_str().unwrap(), start, Limits::default()).unwrap();
            if let Some(ff) = case.get("fast_forward").and_then(Value::as_str) {
                it.fast_forward(&parse_iso_zoned(ff, tz_name)).unwrap();
            }
            let limit = case["limit"].as_u64().unwrap() as usize;
            let mut dates = Vec::new();
            while it.valid() && dates.len() < limit {
                dates.push(format_dt_php(&it.current().unwrap()));
                it.advance().unwrap();
            }
            json!({
                "is_infinite": it.is_infinite(),
                "occurrences": dates,
            })
        }
        "rrule_errors" => {
            let start = parse_iso_zoned("2026-01-01T00:00:00Z", "UTC");
            let mut out = Map::new();
            for rr in case["rrules"].as_array().unwrap() {
                let s = rr.as_str().unwrap();
                let is_err = RRuleIterator::from_str(s, start.clone(), Limits::default()).is_err();
                out.insert(s.to_owned(), json!(is_err));
            }
            json!({ "errors": out })
        }
        "rdate_iter" => {
            let tz_name = case["tz"].as_str().unwrap();
            let start = parse_iso_zoned(case["start"].as_str().unwrap(), tz_name);
            let rdates: Vec<String> = case["rdates"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_owned())
                .collect();
            let mut it = RDateIterator::new(rdates, start);
            let mut all = Vec::new();
            while it.valid() {
                all.push(format_dt_php(&it.current().unwrap()));
                it.advance().unwrap();
            }
            it.rewind();
            it.fast_forward(&parse_iso_zoned(case["fast_forward"].as_str().unwrap(), tz_name))
                .unwrap();
            let mut after_ff = Vec::new();
            while it.valid() {
                after_ff.push(format_dt_php(&it.current().unwrap()));
                it.advance().unwrap();
            }
            json!({
                "is_infinite": it.is_infinite(),
                "all": all,
                "after_fast_forward": after_ff,
            })
        }
        "event_iter" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            let tz = TimeZoneUtil::get_timezone(case["tz"].as_str().unwrap(), None, true)
                .unwrap()
                .zone;
            let mut it = EventIterator::from_calendar(
                &doc,
                case["uid"].as_str().unwrap(),
                Some(&tz),
                Limits::default(),
            )
            .unwrap();
            let limit = case["limit"].as_u64().unwrap() as usize;
            let mut items = Vec::new();
            while it.valid().unwrap() && items.len() < limit {
                let ev = it.event_object(Some(&doc.root)).unwrap();
                items.push(json!({
                    "start": format_dt_php(&it.dt_start().unwrap()),
                    "end": format_dt_php(&it.dt_end(Some(&doc.root)).unwrap().unwrap()),
                    "summary": ev.first_property("SUMMARY").map(Property::value_string).unwrap_or_default(),
                    "recurrence_id": ev.first_property("RECURRENCE-ID").map(Property::value_string),
                }));
                it.advance(Some(&doc.root)).unwrap();
            }
            json!({
                "is_infinite": it.is_infinite(),
                "instances": items,
            })
        }
        "event_iter_error" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            let err =
                EventIterator::from_calendar(&doc, case["uid"].as_str().unwrap(), None, Limits::default())
                    .is_err();
            json!({ "error": err })
        }
        "vcalendar_expand" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            let tz_name = case["tz"].as_str().unwrap();
            let tz = TimeZoneUtil::get_timezone(tz_name, None, true).unwrap().zone;
            let start = parse_iso_zoned(case["start"].as_str().unwrap(), tz_name);
            let end = parse_iso_zoned(case["end"].as_str().unwrap(), tz_name);
            let expanded = doc.expand(&start, &end, Some(&tz), Limits::default()).unwrap();
            json!({ "serialized": Writer::write(&expanded) })
        }
        "component_queries" => {
            let doc = Reader::read(decode_case_input(case), ReadOptions::NONE, Charset::Utf8).unwrap();
            let start = parse_iso_zoned(case["range_start"].as_str().unwrap(), "UTC");
            let end = parse_iso_zoned(case["range_end"].as_str().unwrap(), "UTC");
            let base_names: Vec<String> = doc
                .get_base_components(None)
                .into_iter()
                .map(|c| {
                    format!(
                        "{}:{}",
                        c.name,
                        c.first_property("UID")
                            .map(Property::value_string)
                            .unwrap_or_default()
                    )
                })
                .collect();
            let by_uid_count = doc.get_by_uid("q-evt@example.test").len();
            let vevent = doc.get_base_component(Some("VEVENT")).unwrap();
            let valarm = vevent.first_component("VALARM").unwrap();
            let vtodo = doc.get_base_component(Some("VTODO")).unwrap();
            let vjournal = doc.get_base_component(Some("VJOURNAL")).unwrap();
            let vfb = doc.get_base_component(Some("VFREEBUSY")).unwrap();
            let vavail = doc.get_base_component(Some("VAVAILABILITY")).unwrap();
            let avail = vavail.first_component("AVAILABLE").unwrap();
            let (va_s, va_e) = vavail.effective_start_end(Some(&doc.root)).unwrap();
            let (a_s, a_e) = avail.effective_start_end(Some(&doc.root)).unwrap();
            json!({
                "base_components": base_names,
                "by_uid_count": by_uid_count,
                "vevent_in_range": vevent_is_in_time_range(vevent, Some(&doc.root), &start, &end, Limits::default()).unwrap(),
                "valarm_trigger": format_dt_php(&valarm.effective_trigger_time(Some(vevent), Some(&doc.root)).unwrap()),
                "valarm_in_range": valarm_is_in_time_range(valarm, Some(vevent), Some(&doc.root), &start, &end, Limits::default()).unwrap(),
                "vtodo_in_range": vtodo_is_in_time_range(vtodo, Some(&doc.root), &start, &end).unwrap(),
                "vjournal_in_range": vjournal_is_in_time_range(vjournal, Some(&doc.root), &start, &end).unwrap(),
                "vfb_free_busy_slot": vfb.is_free(&parse_iso_zoned("2026-01-10T10:00:00Z", "UTC"), &parse_iso_zoned("2026-01-10T11:00:00Z", "UTC")).unwrap(),
                "vfb_free_open_slot": vfb.is_free(&parse_iso_zoned("2026-01-10T13:00:00Z", "UTC"), &parse_iso_zoned("2026-01-10T14:00:00Z", "UTC")).unwrap(),
                "vavail_in_range": vavailability_is_in_time_range(vavail, Some(&doc.root), &start, &end).unwrap(),
                "vavail_effective": [format_dt_php(&va_s.unwrap()), format_dt_php(&va_e.unwrap())],
                "avail_effective": [format_dt_php(&a_s.unwrap()), format_dt_php(&a_e.unwrap())],
            })
        }
        "freebusy_data" => {
            let mut fb = FreeBusyData::new(case["start"].as_i64().unwrap(), case["end"].as_i64().unwrap());
            for add in case["adds"].as_array().unwrap() {
                fb.add(
                    add[0].as_i64().unwrap(),
                    add[1].as_i64().unwrap(),
                    add[2].as_str().unwrap(),
                );
            }
            let data: Vec<Value> = fb
                .data()
                .iter()
                .map(|s| json!({ "start": s.start, "end": s.end, "type": s.fb_type }))
                .collect();
            json!({ "data": data })
        }
        "freebusy_generate" => {
            let tz_name = case["tz"].as_str().unwrap();
            let tz = TimeZoneUtil::get_timezone(tz_name, None, true).unwrap().zone;
            let start = parse_iso_zoned(case["start"].as_str().unwrap(), tz_name);
            let end = parse_iso_zoned(case["end"].as_str().unwrap(), tz_name);
            let objs: Vec<Document> = case["objects"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| Reader::read(o.as_str().unwrap(), ReadOptions::NONE, Charset::Utf8).unwrap())
                .collect();
            let mut generator =
                FreeBusyGenerator::new(Some(start), Some(end), objs, Some(tz), Limits::default()).unwrap();
            if let Some(va) = case.get("vavailability").and_then(Value::as_str) {
                generator.set_vavailability(Reader::read(va, ReadOptions::NONE, Charset::Utf8).unwrap());
            }
            let res = generator.get_result().unwrap();
            json!({ "serialized": normalize_dynamic(&Writer::write(&res), true, false) })
        }
        "birthday_generate" => {
            let cards: Vec<Document> = case["cards"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| Reader::read(c.as_str().unwrap(), ReadOptions::NONE, Charset::Utf8).unwrap())
                .collect();
            let mut generator = BirthdayCalendarGenerator::new(cards);
            if let Some(fmt) = case.get("format").and_then(Value::as_str) {
                generator.set_format(fmt);
            }
            let res = generator.get_result().unwrap();
            json!({ "serialized": normalize_dynamic(&Writer::write(&res), true, true) })
        }
        "split_ical" => {
            let mut sp = ICalendarSplitter::new(
                case["input"].as_str().unwrap().as_bytes(),
                ReadOptions::NONE,
                Limits::default(),
            )
            .unwrap();
            let mut parts = Vec::new();
            while let Some(doc) = sp.next_document() {
                parts.push(Writer::write(&doc));
            }
            json!({ "parts": parts })
        }
        "split_vcard" => {
            let mut sp = VCardSplitter::new(
                case["input"].as_str().unwrap().as_bytes(),
                ReadOptions::NONE,
                Limits::default(),
            );
            let mut parts = Vec::new();
            while let Some(doc) = sp.next_document().unwrap() {
                parts.push(Writer::write(&doc));
            }
            json!({ "parts": parts })
        }
        "string_uuid" => {
            let mut utf8 = Map::new();
            for h in case["utf8_hex_inputs"].as_array().unwrap() {
                let hs = h.as_str().unwrap();
                let raw = decode_hex(hs);
                utf8.insert(
                    hs.to_owned(),
                    json!({
                        "is_utf8": is_utf8(&raw),
                        "converted": convert_to_utf8(&raw),
                    }),
                );
            }
            let mut uuids = Map::new();
            for u in case["uuids"].as_array().unwrap() {
                let us = u.as_str().unwrap();
                uuids.insert(us.to_owned(), json!(validate_uuid(us)));
            }
            json!({ "utf8": utf8, "uuids": uuids })
        }
        "itip_parse_event" => {
            let broker = Broker::new();
            let new_cal = case["new_calendar"]
                .as_str()
                .map(|s| Reader::read(s, ReadOptions::NONE, Charset::Utf8).unwrap());
            let old_cal = case["old_calendar"]
                .as_str()
                .map(|s| Reader::read(s, ReadOptions::NONE, Charset::Utf8).unwrap());
            let msgs = broker
                .parse_event(
                    new_cal.as_ref(),
                    &[case["user"].as_str().unwrap()],
                    old_cal.as_ref(),
                )
                .unwrap();
            let out: Vec<Value> = msgs
                .into_iter()
                .map(|m| {
                    json!({
                        "uid": m.uid,
                        "component": m.component,
                        "method": m.method,
                        "sequence": m.sequence,
                        "sender": m.sender,
                        "sender_name": m.sender_name,
                        "recipient": m.recipient,
                        "recipient_name": m.recipient_name,
                        "significant_change": m.significant_change,
                        "serialized": normalize_dynamic(&Writer::write(&m.message), true, false),
                    })
                })
                .collect();
            json!({ "messages": out })
        }
        "itip_process_message" => {
            let broker = Broker::new();
            let invite =
                Reader::read(case["invite"].as_str().unwrap(), ReadOptions::NONE, Charset::Utf8).unwrap();
            let reply =
                Reader::read(case["reply"].as_str().unwrap(), ReadOptions::NONE, Charset::Utf8).unwrap();
            let org = case["organizer"].as_str().unwrap().to_owned();
            let att = case["attendee"].as_str().unwrap().to_owned();

            let req_msg = ITipMessage {
                uid: "itip-proc@example.test".to_owned(),
                component: "VEVENT".to_owned(),
                method: Some("REQUEST".to_owned()),
                sequence: Some(1),
                sender: org.clone(),
                sender_name: None,
                recipient: att.clone(),
                recipient_name: None,
                schedule_status: Some("1.2;Delivered".to_owned()),
                message: invite,
                significant_change: true,
            };
            let after_req = broker.process_message(&req_msg, None).unwrap().unwrap();

            let rep_msg = ITipMessage {
                uid: "itip-proc@example.test".to_owned(),
                component: "VEVENT".to_owned(),
                method: Some("REPLY".to_owned()),
                sequence: Some(1),
                sender: att.clone(),
                sender_name: None,
                recipient: org.clone(),
                recipient_name: None,
                schedule_status: None,
                message: reply,
                significant_change: true,
            };
            let after_rep = broker
                .process_message(&rep_msg, Some(after_req.clone()))
                .unwrap()
                .unwrap();

            let cancel_msg = ITipMessage {
                uid: "itip-proc@example.test".to_owned(),
                component: "VEVENT".to_owned(),
                method: Some("CANCEL".to_owned()),
                sequence: Some(2),
                sender: org,
                sender_name: None,
                recipient: att,
                recipient_name: None,
                schedule_status: None,
                message: Document::new_vcalendar(),
                significant_change: true,
            };
            let after_cancel = broker
                .process_message(&cancel_msg, Some(after_req.clone()))
                .unwrap()
                .unwrap();

            json!({
                "schedule_status_code": req_msg.schedule_status_code(),
                "after_request": Writer::write(&after_req),
                "after_reply": Writer::write(&after_rep),
                "after_cancel": Writer::write(&after_cancel),
            })
        }
        other => panic!("unhandled op {other}"),
    }
}

fn assert_group(group: &str) {
    let (cases, fixtures) = load_group(group);
    assert!(!cases.is_empty());
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let expected = &fixtures[id]["expected"];
        let actual = run_case(&case);
        // For error cases, compare the boolean `error` field (Rust uses typed VObjectError
        // rather than PHP class names).
        if expected.get("error").and_then(Value::as_bool) == Some(true) {
            assert_eq!(
                actual.get("error").and_then(Value::as_bool),
                Some(true),
                "case {id} should have errored"
            );
        } else {
            assert_eq!(
                actual, *expected,
                "parity mismatch in group '{group}', case '{id}'"
            );
        }
    }
}

#[test]
fn parity_mimedir() {
    assert_group("mimedir");
}

#[test]
fn parity_jcal_jcard() {
    assert_group("jcal_jcard");
}

#[test]
fn parity_xcal_xcard() {
    assert_group("xcal_xcard");
}

#[test]
fn parity_validate() {
    assert_group("validate");
}

#[test]
fn parity_vcard_convert() {
    assert_group("vcard_convert");
}

#[test]
fn parity_datetime_tz() {
    assert_group("datetime_tz");
}

#[test]
fn parity_recur() {
    assert_group("recur");
}

#[test]
fn parity_generators_splitters_itip() {
    assert_group("generators_splitters_itip");
}

#[test]
fn security_limits_enforced() {
    // 1. Oversized input rejected.
    let mut tiny = Limits::default();
    tiny.max_input_bytes = 32;
    let big = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Jane Van Placeholder\r\nEND:VCARD\r\n";
    assert!(matches!(
        Reader::read_with_limits(big, ReadOptions::NONE, Charset::Utf8, tiny),
        Err(VObjectError::LimitExceeded {
            limit: "max_input_bytes",
            ..
        })
    ));

    // 2. Oversized line rejected.
    let mut line_lim = Limits::default();
    line_lim.max_line_bytes = 20;
    assert!(matches!(
        Reader::read_with_limits(big, ReadOptions::NONE, Charset::Utf8, line_lim),
        Err(VObjectError::LimitExceeded {
            limit: "max_line_bytes",
            ..
        })
    ));

    // 3. Oversized unfolded property rejected.
    let folded = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:1234567890\r\n 1234567890\r\n 1234567890\r\nEND:VCARD\r\n";
    let mut unf_lim = Limits::default();
    unf_lim.max_unfolded_property_bytes = 20;
    assert!(matches!(
        Reader::read_with_limits(folded, ReadOptions::NONE, Charset::Utf8, unf_lim),
        Err(VObjectError::LimitExceeded {
            limit: "max_unfolded_property_bytes",
            ..
        })
    ));

    // 4. Component nesting depth rejected.
    let nested = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut depth_lim = Limits::default();
    depth_lim.max_component_depth = 2;
    assert!(matches!(
        Reader::read_with_limits(nested, ReadOptions::NONE, Charset::Utf8, depth_lim),
        Err(VObjectError::LimitExceeded {
            limit: "max_component_depth",
            ..
        })
    ));

    // 5. XXE / DOCTYPE rejected in XML parser.
    let xxe = r#"<?xml version="1.0"?>
<!DOCTYPE foo [ <!ENTITY xxe SYSTEM "file:///etc/passwd"> ]>
<icalendar xmlns="urn:ietf:params:xml:ns:icalendar-2.0"><vcalendar/></icalendar>"#;
    assert!(matches!(Reader::read_xml(xxe), Err(VObjectError::Xml(_))));

    // 6. Infinite RRULE bounded by max_recurrences in EventIterator.
    let inf_ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//Test//EN\r\n\
        BEGIN:VEVENT\r\nUID:inf@example.test\r\nDTSTART:20260101T000000Z\r\n\
        RRULE:FREQ=DAILY\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let doc = Reader::read(inf_ics, ReadOptions::NONE, Charset::Utf8).unwrap();
    let mut rec_lim = Limits::default();
    rec_lim.max_recurrences = 5;
    let mut it = EventIterator::from_calendar(&doc, "inf@example.test", None, rec_lim).unwrap();
    let mut exceeded = false;
    for _ in 0..20 {
        match it.valid() {
            Ok(true) => it.advance(Some(&doc.root)).unwrap(),
            Ok(false) => break,
            Err(VObjectError::MaxInstancesExceeded(5)) => {
                exceeded = true;
                break;
            }
            Err(e) => panic!("unexpected error: {e}"),
        }
    }
    assert!(exceeded, "expected MaxInstancesExceeded(5)");

    // 7. Unsatisfiable RRULE (Feb 30) bounded by max_rrule_steps.
    let start = parse_iso_zoned("2026-01-01T00:00:00Z", "UTC");
    let mut step_lim = Limits::default();
    step_lim.max_rrule_steps = 50;
    let mut rr =
        RRuleIterator::from_str("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30", start.clone(), step_lim).unwrap();
    assert!(matches!(
        rr.advance(),
        Err(VObjectError::LimitExceeded {
            limit: "max_rrule_steps",
            ..
        })
    ));

    // 8. Non-ASCII UTF-8 bytes in RRULE BYDAY and vCard date/time parsers return errors without panicking.
    assert!(
        RRuleIterator::from_str(
            "FREQ=MONTHLY;BYDAY=2MO,-\u{03f7}R",
            start.clone(),
            Limits::strict()
        )
        .is_err()
    );
    assert!(DateTimeParser::parse_vcard_datetime("+\u{00e9}\u{00e9}").is_err());
    assert!(DateTimeParser::parse_vcard_time("-\u{00e9}\u{00e9}").is_err());
    assert!(DateTimeParser::parse_vcard_date_and_or_time("T\u{00e9}\u{00e9}").is_err());

    // 9. Cross-format token injection, nested xCard groups, host-local tz aliases, and SECONDLY/MINUTELY progress.
    assert!(Reader::read_json(r#"["vcalendar",[["bad>name",{},"text","v"]],[]]"#).is_err());
    assert!(Reader::read_json(r#"["vcalendar",[["summary",{"bad:param":"1"},"text","v"]],[]]"#).is_err());
    assert!(Reader::read_xml(
        r#"<?xml version="1.0"?><vcards xmlns="urn:ietf:params:xml:ns:vcard-4.0"><vcard><group name="a"><group name="b"><fn><text>X</text></fn></group></group></vcard></vcards>"#
    ).is_err());
    assert!(TimeZoneUtil::get_timezone("localtime", None, true).is_err());
    assert!(TimeZoneUtil::get_timezone("Local", None, true).is_err());

    // Non-text CRLF injection prevented in MimeDir serialization.
    let mut injected_doc = Document::new_vcalendar();
    injected_doc.root.add_property(Property::new(
        "URL",
        "https://example.test/a\r\nBEGIN:VEVENT",
        ValueType::Uri,
    ));
    let ser = Writer::write(&injected_doc);
    assert!(!ser.contains("\r\nBEGIN:VEVENT"));

    // SECONDLY/MINUTELY advance monotonically instead of stalling.
    let mut sec_it =
        RRuleIterator::from_str("FREQ=SECONDLY;INTERVAL=30;COUNT=2", start, Limits::strict()).unwrap();
    let t0 = sec_it.current().unwrap();
    sec_it.advance().unwrap();
    let t1 = sec_it.current().unwrap();
    assert_eq!(t1.timestamp().as_second() - t0.timestamp().as_second(), 30);
    sec_it.advance().unwrap();
    assert!(!sec_it.valid());
}

#[test]
fn model_and_parameter_api_parity() {
    // Document::new_vcalendar and Document::new_vcard defaults (vCard 4.0 + VERSION/PRODID).
    let mut cal = Document::new_vcalendar();
    assert_eq!(cal.document_type(), DocumentType::ICalendar20);
    assert_eq!(
        cal.root
            .first_property("VERSION")
            .map(Property::value_string)
            .as_deref(),
        Some("2.0")
    );
    assert!(cal.root.first_property("PRODID").is_some());

    let mut card = Document::new_vcard();
    assert_eq!(card.document_type(), DocumentType::VCard40);
    assert_eq!(
        card.root
            .first_property("VERSION")
            .map(Property::value_string)
            .as_deref(),
        Some("4.0")
    );
    assert!(card.root.first_property("PRODID").is_some());

    // Component tree: add_component, add_property, remove, children, select.
    let mut ev = Component::new("VEVENT");
    ev.add_property(Property::new("UID", "m-1@example.test", ValueType::FlatText));
    ev.add_property(Property::new("SUMMARY", "Draft", ValueType::FlatText));
    cal.root.add_component(ev);
    assert_eq!(cal.root.select("VEVENT").len(), 1);
    cal.root.remove("VEVENT");
    assert!(cal.root.select("VEVENT").is_empty());

    // Parameter operations: set_value, set_parts, add_value, has.
    let mut p = Parameter::new("TYPE", Some("WORK".to_owned()));
    assert!(p.has("work"));
    p.add_value("VOICE");
    assert!(p.has("VOICE"));
    assert_eq!(p.parts(), &["WORK".to_owned(), "VOICE".to_owned()]);
    p.set_value("HOME");
    assert!(p.has("home"));
    assert!(!p.has("work"));
    p.set_parts(vec!["CELL".to_owned(), "PREF".to_owned()]);
    assert!(p.has("cell"));
    assert!(p.has("pref"));

    // create_property + remove on vCard.
    let email = card.create_property("EMAIL", Some("jane@example.test"), vec![p], None);
    card.root.add_property(email);
    assert_eq!(card.root.select("EMAIL").len(), 1);
    card.root.remove("EMAIL");
    assert!(card.root.select("EMAIL").is_empty());

    // UUID generator produces valid RFC 4122 v4 UUIDs accepted by validate_uuid.
    let u1 = generate_uuid();
    let u2 = generate_uuid();
    assert!(validate_uuid(&u1));
    assert!(validate_uuid(&u2));
    assert_ne!(u1, u2);
}

#[test]
fn security_remediation_regressions() {
    // 1. XML namespace interning + retained budget + multiple root rejection + unknown entity rejection.
    let multi_root = r#"<?xml version="1.0"?><icalendar xmlns="urn:ietf:params:xml:ns:icalendar-2.0"/><icalendar xmlns="urn:ietf:params:xml:ns:icalendar-2.0"/>"#;
    assert!(Reader::read_xml(multi_root).is_err());
    let custom_ent = r#"<?xml version="1.0"?><vcards xmlns="urn:ietf:params:xml:ns:vcard-4.0"><vcard><fn><text>&custom;</text></fn></vcard></vcards>"#;
    assert!(Reader::read_xml(custom_ent).is_err());

    // 2. Linear-time validation on many distinct extension properties + RRULE key cap.
    let mut many_props = String::from(
        "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:urn:uuid:11111111-2222-4333-8444-555555555555\r\nFN:Jane\r\n",
    );
    for i in 0..1000 {
        many_props.push_str(&format!("X-EXT-{i}:val\r\n"));
    }
    many_props.push_str("END:VCARD\r\n");
    let mut big_card = Reader::read(&many_props, ReadOptions::NONE, Charset::Utf8).unwrap();
    assert!(big_card.validate(ValidateOptions::NONE).is_empty());
    let mut many_rrule_keys = String::from("FREQ=DAILY");
    for i in 0..70 {
        many_rrule_keys.push_str(&format!(";X{i}=1"));
    }
    assert!(
        RRuleIterator::from_str(
            &many_rrule_keys,
            parse_iso_zoned("2026-01-01T00:00:00Z", "UTC"),
            Limits::strict()
        )
        .is_err()
    );

    // 3. Overflowing INTERVAL rejected without panic; RRuleIterator::valid enforces max_recurrences & max_year.
    let start = parse_iso_zoned("2026-01-01T00:00:00Z", "UTC");
    assert!(
        RRuleIterator::from_str(
            "FREQ=DAILY;INTERVAL=999999999999",
            start.clone(),
            Limits::strict()
        )
        .is_err()
    );
    let mut lim_rec = Limits::strict();
    lim_rec.max_recurrences = 3;
    let mut rr = RRuleIterator::from_str("FREQ=DAILY", start, lim_rec).unwrap();
    for _ in 0..3 {
        assert!(rr.valid());
        rr.advance().unwrap();
    }
    assert!(!rr.valid());

    // 4. Calendar expansion enforces global total instance/byte budget across multiple UIDs.
    let multi_uid_ics = "\
BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//Test//EN\r\n\
BEGIN:VEVENT\r\nUID:u1@example.test\r\nDTSTART:20260101T090000Z\r\nDTEND:20260101T100000Z\r\nRRULE:FREQ=DAILY;COUNT=4\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:u2@example.test\r\nDTSTART:20260101T090000Z\r\nDTEND:20260101T100000Z\r\nRRULE:FREQ=DAILY;COUNT=4\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";
    let multi_doc = Reader::read(multi_uid_ics, ReadOptions::NONE, Charset::Utf8).unwrap();
    let mut tight_exp = Limits::strict();
    tight_exp.max_recurrences = 5;
    let w_start = parse_iso_zoned("2026-01-01T00:00:00Z", "UTC");
    let w_end = parse_iso_zoned("2026-02-01T00:00:00Z", "UTC");
    assert!(matches!(
        multi_doc.expand(&w_start, &w_end, None, tight_exp),
        Err(VObjectError::MaxInstancesExceeded(5))
    ));

    // 5. Birthday generator single-pass placeholder substitution (no quadratic re-expansion).
    let tricky_card = Reader::read(
        "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:%s %1$s\r\nBDAY:19900407\r\nEND:VCARD\r\n",
        ReadOptions::NONE,
        Charset::Utf8,
    )
    .unwrap();
    let bgen = BirthdayCalendarGenerator::new(vec![tricky_card]);
    let bcal = bgen.get_result().unwrap();
    let summary = bcal
        .root
        .first_component("VEVENT")
        .unwrap()
        .first_property("SUMMARY")
        .unwrap()
        .value_string();
    assert_eq!(summary, "%s %1$s's Birthday");

    // 6. FreeBusyGenerator enforces total interval budget across FREEBUSY periods.
    let mut fb_ics =
        String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Ex//T//EN\r\nBEGIN:VFREEBUSY\r\n");
    for d in 1..=70 {
        let day = ((d - 1) % 28) + 1;
        let hour = (d - 1) / 28;
        fb_ics.push_str(&format!("FREEBUSY:202601{day:02}T{hour:02}0000Z/PT15M\r\n"));
    }
    fb_ics.push_str("END:VFREEBUSY\r\nEND:VCALENDAR\r\n");
    let fb_doc = Reader::read(&fb_ics, ReadOptions::NONE, Charset::Utf8).unwrap();
    let mut fb_lim = Limits::strict();
    fb_lim.max_recurrences = 10;
    fb_lim.max_properties = 64;
    let fb_gen = FreeBusyGenerator::new(Some(w_start), Some(w_end), vec![fb_doc], None, fb_lim).unwrap();
    assert!(matches!(
        fb_gen.get_result(),
        Err(VObjectError::LimitExceeded { .. })
    ));

    // 7. Reserved BEGIN/END property names rejected in JSON and XML; vCard 2.1 bare CR sanitized.
    assert!(Reader::read_json(r#"["vcalendar",[["begin",{},"text","VEVENT"]],[]]"#).is_err());
    assert!(Reader::read_json(r#"["vcalendar",[["end",{},"text","VCALENDAR"]],[]]"#).is_err());
    assert!(Reader::read_xml(
        r#"<?xml version="1.0"?><vcards xmlns="urn:ietf:params:xml:ns:vcard-4.0"><vcard><begin><text>VCARD</text></begin></vcard></vcards>"#
    ).is_err());
    let mut v21 = Document::new_vcard_empty();
    v21.root
        .add_property(Property::new("VERSION", "2.1", ValueType::FlatText));
    v21.root
        .add_property(Property::new("NOTE", "hello\rBEGIN:VCARD", ValueType::Text));
    let v21_ser = Writer::write(&v21);
    assert!(!v21_ser.contains("\rBEGIN:VCARD"));
    assert!(v21_ser.contains("=0D"));

    // 8. Strict whole-input parsers reject missing END, trailing content, and bad base64.
    let no_end = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Ex//T//EN\r\n";
    assert!(Reader::read_single_strict(no_end, ReadOptions::NONE, Charset::Utf8, Limits::strict()).is_err());
    let trailing = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Ex//T//EN\r\nEND:VCALENDAR\r\nGARBAGE\r\n";
    assert!(
        Reader::read_single_strict(trailing, ReadOptions::NONE, Charset::Utf8, Limits::strict()).is_err()
    );
    let bad_b64 = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Ex//T//EN\r\nBEGIN:VEVENT\r\nUID:1\r\nDTSTART:20260101T000000Z\r\nATTACH;ENCODING=BASE64;VALUE=BINARY:!!!not-base64!!!\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    assert!(Reader::read_single_strict(bad_b64, ReadOptions::NONE, Charset::Utf8, Limits::strict()).is_err());

    // 9. Bounded data: URI decoding during vCard 4.0 -> 3.0 conversion.
    let data_uri_card = Reader::read(
        "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Jane\r\nPHOTO:data:image/png;base64,QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo=\r\nEND:VCARD\r\n",
        ReadOptions::NONE,
        Charset::Utf8,
    )
    .unwrap();
    let mut tiny_bin = Limits::strict();
    tiny_bin.max_binary_decoded_bytes = 4;
    assert!(matches!(
        data_uri_card.convert_with_limits(DocumentType::VCard30, tiny_bin),
        Err(VObjectError::LimitExceeded {
            limit: "max_binary_decoded_bytes",
            ..
        })
    ));

    // 10. Final audit regressions: trailing XML text/entity, strict JSON binary shape, vCard 2.1 exact 75-byte QP fold, atomic FreeBusyData capacity, and zero-duration no-op.
    assert!(Reader::read_xml_strict(
        r#"<?xml version="1.0"?><vcards xmlns="urn:ietf:params:xml:ns:vcard-4.0"><vcard><fn><text>A</text></fn></vcard></vcards>TRAILING"#,
        Limits::strict()
    ).is_err());
    assert!(Reader::read_xml_strict(
        r#"<?xml version="1.0"?><vcards xmlns="urn:ietf:params:xml:ns:vcard-4.0"><vcard><fn><text>A</text></fn></vcard></vcards>&unknown;"#,
        Limits::strict()
    ).is_err());
    assert!(
        Reader::read_json_strict(
            r#"["vcalendar",[["attach",{},"binary",123]],[]]"#,
            Limits::strict()
        )
        .is_err()
    );
    assert!(
        Reader::read_json_strict(
            r#"["vcalendar",[["attach",{},"binary","SGVsbG8=","extra"]],[]]"#,
            Limits::strict()
        )
        .is_err()
    );

    // vCard 2.1 quoted-printable exact 75-byte fold boundary terminates cleanly before next property.
    let mut v21_fold = Document::new_vcard_empty();
    v21_fold
        .root
        .add_property(Property::new("VERSION", "2.1", ValueType::FlatText));
    // "NOTE;ENCODING=QUOTED-PRINTABLE:" is 31 bytes -> 43 'a's + "\n" (=0A, 3 bytes) hits fold boundary.
    let note_val = format!("{}\n", "a".repeat(44));
    v21_fold
        .root
        .add_property(Property::new("NOTE", note_val.clone(), ValueType::Text));
    v21_fold
        .root
        .add_property(Property::new("FN", "Jane", ValueType::FlatText));
    let ser_v21 = Writer::write(&v21_fold);
    assert!(!ser_v21.contains("=\r\n FN:"));
    let reparsed_v21 = Reader::read(&ser_v21, ReadOptions::NONE, Charset::Utf8).unwrap();
    assert_eq!(
        reparsed_v21
            .root
            .first_property("FN")
            .map(Property::value_string)
            .as_deref(),
        Some("Jane")
    );
    assert_eq!(
        reparsed_v21
            .root
            .first_property("NOTE")
            .map(Property::value_string)
            .as_deref(),
        Some(note_val.as_str())
    );

    // FreeBusyData zero-duration no-op + atomic capacity failure.
    let mut fb = FreeBusyData::new(0, 100);
    fb.add_bounded(50, 50, "BUSY", 2).unwrap();
    assert_eq!(fb.data().len(), 1);
    assert!(fb.add_bounded(20, 40, "BUSY", 2).is_err());
    assert_eq!(fb.data().len(), 1);
    assert_eq!(fb.data()[0].start, 0);
    assert_eq!(fb.data()[0].end, 100);
}
