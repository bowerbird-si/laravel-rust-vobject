//! xCal (RFC 6321) and xCard (RFC 6351) XXE-safe XML parser and serializer.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`) and `sabre/xml` 4.1.0 (`BSD-3-Clause`).

use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use quick_xml::{NsReader, Writer as XmlWriter};
use serde_json::Value;

use crate::datetime::DateTimeParser;
use crate::error::VObjectError;
use crate::limits::Limits;
use crate::model::{Child, Component, Document, Parameter, Property, PropertyValue, ValueType};
use crate::parser_json::property_json_values;

/// RFC 6321 xCal XML namespace.
pub const XCAL_NAMESPACE: &str = "urn:ietf:params:xml:ns:icalendar-2.0";

/// RFC 6351 xCard XML namespace.
pub const XCARD_NAMESPACE: &str = "urn:ietf:params:xml:ns:vcard-4.0";

#[derive(Debug, Clone)]
struct XmlNode {
    ns: String,
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<XmlNode>,
    text: String,
}

/// Parses an xCal or xCard XML string into a [`Document`] without external entity resolution.
///
/// Rejects `<!DOCTYPE` declarations and enforces [`Limits`] on input size, XML depth, component
/// nesting, and node counts. Mirrors PHP's `Reader::readXML` and `Parser\XML::parse`.
pub fn parse_xml(input: &str, limits: Limits) -> Result<Document, VObjectError> {
    if input.len() > limits.max_input_bytes {
        return Err(VObjectError::LimitExceeded {
            limit: "max_input_bytes",
            detail: format!(
                "XML input size {} exceeds limit {}",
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

    let root = parse_xml_tree(input, limits)?;
    let mut comp_count = 1usize;
    let mut prop_count = 0usize;

    if root.ns == XCAL_NAMESPACE && root.name == "icalendar" {
        let mut doc = Document::new_vcalendar_empty();
        if let Some(vcal_node) = root.children.first() {
            parse_xcal_children(
                &doc,
                vcal_node,
                &mut doc.root.clone(),
                1,
                &mut comp_count,
                &mut prop_count,
                limits,
            )?;
            // Re-run directly into a Component and assign to doc.root.
            let mut root_comp = Component::new("VCALENDAR");
            comp_count = 1;
            prop_count = 0;
            parse_xcal_children(
                &doc,
                vcal_node,
                &mut root_comp,
                1,
                &mut comp_count,
                &mut prop_count,
                limits,
            )?;
            doc.root = root_comp;
        }
        return Ok(doc);
    }

    if root.ns == XCARD_NAMESPACE && root.name == "vcards" {
        let mut doc = Document::new_vcard_empty();
        if let Some(vcard_node) = root.children.first() {
            doc.root
                .add_property(Property::new("VERSION", "4.0", ValueType::FlatText));
            let mut props_target = doc.root.clone();
            parse_xml_properties(
                &doc,
                &vcard_node.children,
                &mut props_target,
                "",
                &mut prop_count,
                limits,
            )?;
            doc.root = props_target;
        }
        return Ok(doc);
    }

    Err(VObjectError::Parse("Unsupported XML standard".to_owned()))
}

fn parse_xml_tree(input: &str, limits: Limits) -> Result<XmlNode, VObjectError> {
    let mut reader = NsReader::from_str(input);
    reader.config_mut().check_end_names = true;

    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    let mut buf = Vec::new();

    loop {
        buf.clear();
        let (ns_res, event) = reader
            .read_resolved_event_into(&mut buf)
            .map_err(|e| VObjectError::Xml(e.to_string()))?;
        let ns_str = match ns_res {
            quick_xml::name::ResolveResult::Bound(n) => {
                std::str::from_utf8(n.as_ref()).unwrap_or("").to_owned()
            }
            quick_xml::name::ResolveResult::Unbound | quick_xml::name::ResolveResult::Unknown(_) => {
                String::new()
            }
        };

        match event {
            Event::DocType(_) => {
                return Err(VObjectError::Xml(
                    "DOCTYPE declarations are forbidden for security reasons".to_owned(),
                ));
            }
            Event::Start(e) => {
                if stack.len() >= limits.max_xml_depth {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_xml_depth",
                        detail: format!("XML depth exceeded {}", limits.max_xml_depth),
                    });
                }
                let node = start_to_node(ns_str, &e)?;
                stack.push(node);
            }
            Event::Empty(e) => {
                if stack.len() >= limits.max_xml_depth {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_xml_depth",
                        detail: format!("XML depth exceeded {}", limits.max_xml_depth),
                    });
                }
                let node = start_to_node(ns_str, &e)?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else {
                    root = Some(node);
                }
            }
            Event::Text(e) => {
                if let Some(cur) = stack.last_mut() {
                    let decoded = e.decode().map_err(|err| VObjectError::Xml(err.to_string()))?;
                    let unescaped = quick_xml::escape::unescape(&decoded)
                        .map_err(|err| VObjectError::Xml(err.to_string()))?;
                    cur.text.push_str(&unescaped);
                }
            }
            Event::CData(e) => {
                if let Some(cur) = stack.last_mut() {
                    let s =
                        std::str::from_utf8(e.as_ref()).map_err(|err| VObjectError::Xml(err.to_string()))?;
                    cur.text.push_str(s);
                }
            }
            Event::End(_) => {
                let finished = stack
                    .pop()
                    .ok_or_else(|| VObjectError::Xml("unexpected closing XML tag".to_owned()))?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(finished);
                } else {
                    root = Some(finished);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }

    if !stack.is_empty() {
        return Err(VObjectError::Xml("unclosed XML element".to_owned()));
    }

    root.ok_or_else(|| VObjectError::Xml("empty XML document".to_owned()))
}

fn start_to_node(ns: String, e: &BytesStart<'_>) -> Result<XmlNode, VObjectError> {
    let local = e.local_name();
    let name = std::str::from_utf8(local.as_ref())
        .map_err(|err| VObjectError::Xml(err.to_string()))?
        .to_owned();
    let mut attrs = Vec::new();
    for a in e.attributes().with_checks(false) {
        let a = a.map_err(|err| VObjectError::Xml(err.to_string()))?;
        let key = std::str::from_utf8(a.key.as_ref()).map_err(|err| VObjectError::Xml(err.to_string()))?;
        if key == "xmlns" || key.starts_with("xmlns:") {
            continue;
        }
        let val = a
            .normalized_value(quick_xml::XmlVersion::default())
            .map_err(|err| VObjectError::Xml(err.to_string()))?
            .into_owned();
        attrs.push((key.to_owned(), val));
    }
    Ok(XmlNode {
        ns,
        name,
        attrs,
        children: Vec::new(),
        text: String::new(),
    })
}

fn parse_xcal_children(
    doc: &Document,
    node: &XmlNode,
    parent_comp: &mut Component,
    depth: usize,
    comp_count: &mut usize,
    prop_count: &mut usize,
    limits: Limits,
) -> Result<(), VObjectError> {
    for child in &node.children {
        match child.name.as_str() {
            "properties" => {
                parse_xml_properties(doc, &child.children, parent_comp, "", prop_count, limits)?;
            }
            "components" => {
                if depth >= limits.max_component_depth {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_component_depth",
                        detail: format!("component depth exceeded {}", limits.max_component_depth),
                    });
                }
                for comp_node in &child.children {
                    *comp_count += 1;
                    if *comp_count > limits.max_components {
                        return Err(VObjectError::LimitExceeded {
                            limit: "max_components",
                            detail: format!("component count exceeded {}", limits.max_components),
                        });
                    }
                    validate_xml_vobject_token(&comp_node.name, "component")?;
                    let mut sub = Component::new(&comp_node.name);
                    parse_xcal_children(
                        doc,
                        comp_node,
                        &mut sub,
                        depth + 1,
                        comp_count,
                        prop_count,
                        limits,
                    )?;
                    parent_comp.add_component(sub);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn parse_xml_properties(
    doc: &Document,
    nodes: &[XmlNode],
    parent_comp: &mut Component,
    group_prefix: &str,
    prop_count: &mut usize,
    limits: Limits,
) -> Result<(), VObjectError> {
    for xml_prop in nodes {
        // Foreign namespace -> `<xml>` property on xCard/xCal.
        if xml_prop.ns != XCAL_NAMESPACE && xml_prop.ns != XCARD_NAMESPACE {
            *prop_count += 1;
            if *prop_count > limits.max_properties {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_properties",
                    detail: format!("property count exceeded {}", limits.max_properties),
                });
            }
            let mut raw_xml = format!("<{} xmlns=\"{}\"", xml_prop.name, xml_prop.ns);
            for (ak, av) in &xml_prop.attrs {
                raw_xml.push_str(&format!(" {ak}=\"{}\"", av.replace('"', "\\\"")));
                if raw_xml.len() > limits.max_unfolded_property_bytes {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_unfolded_property_bytes",
                        detail: format!(
                            "foreign XML property exceeded {} bytes",
                            limits.max_unfolded_property_bytes
                        ),
                    });
                }
            }
            raw_xml.push('>');
            raw_xml.push_str(&xml_prop.text);
            raw_xml.push_str(&format!("</{}>", xml_prop.name));
            if raw_xml.len() > limits.max_unfolded_property_bytes {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_unfolded_property_bytes",
                    detail: format!(
                        "foreign XML property exceeded {} bytes",
                        limits.max_unfolded_property_bytes
                    ),
                });
            }
            let prop = doc.create_property("XML", Some(&raw_xml), Vec::new(), Some("text"));
            parent_comp.add_property(prop);
            continue;
        }

        // xCard `<group name="...">` (RFC 6351 forbids nested `<group>` elements).
        if xml_prop.name == "group" {
            if !group_prefix.is_empty() {
                return Err(VObjectError::Xml(
                    "nested xCard <group> elements are not allowed".to_owned(),
                ));
            }
            if let Some((_, gname)) = xml_prop.attrs.iter().find(|(k, _)| k == "name") {
                validate_xml_vobject_token(gname, "group")?;
                let prefix = format!("{}.", gname.to_ascii_uppercase());
                parse_xml_properties(doc, &xml_prop.children, parent_comp, &prefix, prop_count, limits)?;
            }
            continue;
        }

        validate_xml_vobject_token(&xml_prop.name, "property")?;

        *prop_count += 1;
        if *prop_count > limits.max_properties {
            return Err(VObjectError::LimitExceeded {
                limit: "max_properties",
                detail: format!("property count exceeded {}", limits.max_properties),
            });
        }

        // Separate `<parameters>` from value elements.
        let mut params = Vec::new();
        let mut value_nodes: Vec<&XmlNode> = Vec::new();
        for ch in &xml_prop.children {
            if ch.name == "parameters" {
                for pnode in &ch.children {
                    if params.len() >= limits.max_parameters_per_property {
                        return Err(VObjectError::LimitExceeded {
                            limit: "max_parameters_per_property",
                            detail: format!(
                                "parameter count exceeded {}",
                                limits.max_parameters_per_property
                            ),
                        });
                    }
                    validate_xml_vobject_token(&pnode.name, "parameter")?;
                    let pvals: Vec<String> = pnode.children.iter().map(|vn| vn.text.clone()).collect();
                    params.push(Parameter::new(
                        pnode.name.to_ascii_uppercase(),
                        Some(pvals.join(",")),
                    ));
                }
            } else {
                value_nodes.push(ch);
            }
        }

        let extended = format!(
            "{}:{}",
            if doc.is_vcalendar() { "xcal" } else { "xcard" },
            xml_prop.name
        );

        let full_name = format!("{group_prefix}{}", xml_prop.name);
        let mut prop = match extended.as_str() {
            "xcal:geo" => {
                let mut lat = 0.0f64;
                let mut lon = 0.0f64;
                for vn in &value_nodes {
                    if vn.name == "latitude" {
                        lat = vn.text.trim().parse().unwrap_or(0.0);
                    } else if vn.name == "longitude" {
                        lon = vn.text.trim().parse().unwrap_or(0.0);
                    }
                }
                let mut p = doc.create_property(&full_name, None, params, Some("float"));
                p.value = PropertyValue::Floats(vec![lat, lon]);
                p
            }
            "xcal:request-status" => {
                let parts: Vec<String> = value_nodes.iter().map(|vn| vn.text.clone()).collect();
                let mut p = doc.create_property(&full_name, None, params, Some("text"));
                p.value = PropertyValue::Parts(parts);
                p
            }
            "xcal:rdate" => {
                let mut parts = Vec::new();
                let mut has_period = false;
                for vn in &value_nodes {
                    if vn.name == "period" {
                        has_period = true;
                        let pvals: Vec<String> = vn
                            .children
                            .iter()
                            .map(|c| c.text.replace([':', '-'], ""))
                            .collect();
                        parts.push(pvals.join("/"));
                    } else {
                        parts.push(vn.text.replace([':', '-'], ""));
                    }
                }
                if has_period {
                    params.push(Parameter::new("VALUE", Some("PERIOD".to_owned())));
                }
                let mut p = doc.create_property(
                    &full_name,
                    None,
                    params,
                    Some(if has_period { "period" } else { "date-time" }),
                );
                p.value = PropertyValue::Parts(parts);
                p
            }
            "xcal:freebusy" => {
                let mut parts = Vec::new();
                for vn in &value_nodes {
                    if vn.name == "period" {
                        let pvals: Vec<String> = vn
                            .children
                            .iter()
                            .map(|c| c.text.replace([':', '-'], ""))
                            .collect();
                        parts.push(pvals.join("/"));
                    } else {
                        parts.push(vn.text.clone());
                    }
                }
                let mut p = doc.create_property(&full_name, None, params, Some("period"));
                p.value = PropertyValue::Parts(parts);
                p
            }
            _ => {
                let value_type = value_nodes.first().map_or("text", |vn| vn.name.as_str());
                if value_type == "date" && doc.is_vcalendar() {
                    params.push(Parameter::new("VALUE", Some("DATE".to_owned())));
                }
                let mut p = doc.create_property(&full_name, None, params, Some(value_type));
                match p.value_type {
                    ValueType::Recur => {
                        let mut pairs = Vec::new();
                        if let Some(rnode) = value_nodes.first() {
                            for child in &rnode.children {
                                let k = child.name.to_ascii_uppercase();
                                let mut v = child.text.to_ascii_uppercase();
                                if child.name == "until" {
                                    v = v.replace([':', '-'], "");
                                }
                                let items: Vec<String> = if v.contains(',') {
                                    v.split(',').map(str::to_owned).collect()
                                } else {
                                    vec![v]
                                };
                                pairs.push((k, items));
                            }
                        }
                        p.value = PropertyValue::Recur(pairs);
                    }
                    ValueType::DateTime | ValueType::Date => {
                        let parts: Vec<String> = value_nodes
                            .iter()
                            .map(|vn| vn.text.replace([':', '-'], ""))
                            .collect();
                        p.value = PropertyValue::Parts(parts);
                    }
                    ValueType::Boolean => {
                        let b = value_nodes
                            .first()
                            .is_some_and(|vn| vn.text.eq_ignore_ascii_case("true"));
                        p.value = PropertyValue::Boolean(b);
                    }
                    ValueType::Integer => {
                        let n = value_nodes
                            .first()
                            .and_then(|vn| vn.text.trim().parse::<i64>().ok())
                            .unwrap_or(0);
                        p.value = PropertyValue::Integer(n);
                    }
                    ValueType::Float => {
                        let fs: Vec<f64> = value_nodes
                            .iter()
                            .map(|vn| vn.text.trim().parse::<f64>().unwrap_or(0.0))
                            .collect();
                        p.value = PropertyValue::Floats(fs);
                    }
                    _ => {
                        let parts: Vec<String> = value_nodes.iter().map(|vn| vn.text.clone()).collect();
                        p.value = PropertyValue::Parts(parts);
                    }
                }
                p
            }
        };

        // Ensure xcal:rdate period keeps VALUE=PERIOD parameter cleanly.
        if extended == "xcal:rdate" && prop.value_type == ValueType::Period {
            prop.set_param("VALUE", "PERIOD");
        }
        parent_comp.add_property(prop);
    }
    Ok(())
}

/// Serializes a [`Document`] into xCal or xCard XML matching `Sabre\VObject\Writer::writeXml`.
pub fn write_xml(doc: &Document) -> Result<String, VObjectError> {
    let mut writer = XmlWriter::new_with_indent(Vec::new(), b' ', 1);
    writer
        .write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))
        .map_err(|e| VObjectError::Xml(e.to_string()))?;

    if doc.is_vcalendar() {
        let mut root_start = BytesStart::new("icalendar");
        root_start.push_attribute(("xmlns", XCAL_NAMESPACE));
        writer
            .write_event(Event::Start(root_start))
            .map_err(|e| VObjectError::Xml(e.to_string()))?;
        write_xcal_component(&mut writer, &doc.root, &doc.root)?;
        writer
            .write_event(Event::End(BytesEnd::new("icalendar")))
            .map_err(|e| VObjectError::Xml(e.to_string()))?;
    } else {
        let mut root_start = BytesStart::new("vcards");
        root_start.push_attribute(("xmlns", XCARD_NAMESPACE));
        writer
            .write_event(Event::Start(root_start))
            .map_err(|e| VObjectError::Xml(e.to_string()))?;
        write_xcard_component(&mut writer, &doc.root)?;
        writer
            .write_event(Event::End(BytesEnd::new("vcards")))
            .map_err(|e| VObjectError::Xml(e.to_string()))?;
    }

    let mut out = String::from_utf8(writer.into_inner()).map_err(|e| VObjectError::Xml(e.to_string()))?;
    if !out.ends_with('\n') {
        out.push('\n');
    }
    // Insert newline right after XML declaration to match libxml2 Writer output.
    if let Some(rest) = out.strip_prefix("<?xml version=\"1.0\" encoding=\"UTF-8\"?>")
        && !rest.starts_with('\n')
    {
        out = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{rest}");
    }
    Ok(out)
}

fn write_xcal_component(
    writer: &mut XmlWriter<Vec<u8>>,
    comp: &Component,
    root: &Component,
) -> Result<(), VObjectError> {
    let tag = comp.name.to_ascii_lowercase();
    validate_xml_tag_name(&tag)?;
    writer
        .write_event(Event::Start(BytesStart::new(tag.as_str())))
        .map_err(|e| VObjectError::Xml(e.to_string()))?;

    let mut props = Vec::new();
    let mut comps = Vec::new();
    for ch in comp.children_grouped_order() {
        match ch {
            Child::Property(p) => props.push(p),
            Child::Component(c) => comps.push(c),
        }
    }

    if !props.is_empty() {
        writer
            .write_event(Event::Start(BytesStart::new("properties")))
            .map_err(|e| VObjectError::Xml(e.to_string()))?;
        for p in props {
            write_xml_property(writer, p, root)?;
        }
        writer
            .write_event(Event::End(BytesEnd::new("properties")))
            .map_err(|e| VObjectError::Xml(e.to_string()))?;
    }

    if !comps.is_empty() {
        writer
            .write_event(Event::Start(BytesStart::new("components")))
            .map_err(|e| VObjectError::Xml(e.to_string()))?;
        for c in comps {
            write_xcal_component(writer, c, root)?;
        }
        writer
            .write_event(Event::End(BytesEnd::new("components")))
            .map_err(|e| VObjectError::Xml(e.to_string()))?;
    }

    writer
        .write_event(Event::End(BytesEnd::new(tag.as_str())))
        .map_err(|e| VObjectError::Xml(e.to_string()))?;
    Ok(())
}

fn write_xcard_component(writer: &mut XmlWriter<Vec<u8>>, vcard: &Component) -> Result<(), VObjectError> {
    // Group properties preserving first-seen group order (matching VCard::xmlSerialize).
    let mut groups: Vec<(String, Vec<&Property>)> = Vec::new();
    for child in vcard.children_grouped_order() {
        let Child::Property(p) = child else {
            continue;
        };
        let g = p.group.clone().unwrap_or_default();
        if let Some((_, list)) = groups.iter_mut().find(|(k, _)| k == &g) {
            list.push(p);
        } else {
            groups.push((g, vec![p]));
        }
    }

    writer
        .write_event(Event::Start(BytesStart::new("vcard")))
        .map_err(|e| VObjectError::Xml(e.to_string()))?;

    for (group, props) in groups {
        if !group.is_empty() {
            let mut gs = BytesStart::new("group");
            let g_lower = group.to_ascii_lowercase();
            gs.push_attribute(("name", g_lower.as_str()));
            writer
                .write_event(Event::Start(gs))
                .map_err(|e| VObjectError::Xml(e.to_string()))?;
        }
        for p in props {
            if p.name == "VERSION" {
                continue;
            }
            write_xml_property(writer, p, vcard)?;
        }
        if !group.is_empty() {
            writer
                .write_event(Event::End(BytesEnd::new("group")))
                .map_err(|e| VObjectError::Xml(e.to_string()))?;
        }
    }

    writer
        .write_event(Event::End(BytesEnd::new("vcard")))
        .map_err(|e| VObjectError::Xml(e.to_string()))?;
    Ok(())
}

fn write_xml_property(
    writer: &mut XmlWriter<Vec<u8>>,
    prop: &Property,
    root: &Component,
) -> Result<(), VObjectError> {
    let tag = prop.name.to_ascii_lowercase();
    validate_xml_tag_name(&tag)?;
    writer
        .write_event(Event::Start(BytesStart::new(tag.as_str())))
        .map_err(|e| VObjectError::Xml(e.to_string()))?;

    let params: Vec<&Parameter> = prop.parameters.iter().filter(|p| p.name != "VALUE").collect();
    if !params.is_empty() {
        writer
            .write_event(Event::Start(BytesStart::new("parameters")))
            .map_err(|e| VObjectError::Xml(e.to_string()))?;
        for param in params {
            let ptag = param.name.to_ascii_lowercase();
            validate_xml_tag_name(&ptag)?;
            writer
                .write_event(Event::Start(BytesStart::new(ptag.as_str())))
                .map_err(|e| VObjectError::Xml(e.to_string()))?;
            for part in param.parts() {
                write_elem(writer, "text", Some(part))?;
            }
            writer
                .write_event(Event::End(BytesEnd::new(ptag.as_str())))
                .map_err(|e| VObjectError::Xml(e.to_string()))?;
        }
        writer
            .write_event(Event::End(BytesEnd::new("parameters")))
            .map_err(|e| VObjectError::Xml(e.to_string()))?;
    }

    write_xml_property_value(writer, prop, root)?;

    writer
        .write_event(Event::End(BytesEnd::new(tag.as_str())))
        .map_err(|e| VObjectError::Xml(e.to_string()))?;
    Ok(())
}

fn write_xml_property_value(
    writer: &mut XmlWriter<Vec<u8>>,
    prop: &Property,
    root: &Component,
) -> Result<(), VObjectError> {
    match prop.name.as_str() {
        "GEO" if prop.value_type == ValueType::Float => {
            if let PropertyValue::Floats(fs) = &prop.value {
                let lat = fs.first().copied().unwrap_or(0.0);
                let lon = fs.get(1).copied().unwrap_or(0.0);
                write_elem(writer, "latitude", Some(&crate::model::format_php_float(lat)))?;
                write_elem(writer, "longitude", Some(&crate::model::format_php_float(lon)))?;
                return Ok(());
            }
        }
        "REQUEST-STATUS" => {
            let parts = prop.parts();
            write_elem(writer, "code", parts.first().map(String::as_str))?;
            write_elem(writer, "description", parts.get(1).map(String::as_str))?;
            if let Some(data) = parts.get(2) {
                write_elem(writer, "data", Some(data.as_str()))?;
            }
            return Ok(());
        }
        "N" => {
            let names = ["surname", "given", "additional", "prefix", "suffix"];
            write_structured_xml(writer, &names, &prop.parts())?;
            return Ok(());
        }
        "GENDER" => {
            let names = ["sex", "text"];
            write_structured_xml(writer, &names, &prop.parts())?;
            return Ok(());
        }
        "ADR" => {
            let names = ["pobox", "ext", "street", "locality", "region", "code", "country"];
            write_structured_xml(writer, &names, &prop.parts())?;
            return Ok(());
        }
        "CLIENTPIDMAP" => {
            let names = ["sourceid", "uri"];
            write_structured_xml(writer, &names, &prop.parts())?;
            return Ok(());
        }
        _ => {}
    }

    match prop.effective_value_type() {
        ValueType::Recur => {
            writer
                .write_event(Event::Start(BytesStart::new("recur")))
                .map_err(|e| VObjectError::Xml(e.to_string()))?;
            if let Some(pairs) = prop.as_recur_parts() {
                for (k, vs) in pairs {
                    let key_lower = k.to_ascii_lowercase();
                    for item in vs {
                        let text = if key_lower == "until" {
                            crate::parser_json::format_xml_or_json_until(item, root)
                        } else {
                            item.clone()
                        };
                        write_elem(writer, &key_lower, Some(&text))?;
                    }
                }
            }
            writer
                .write_event(Event::End(BytesEnd::new("recur")))
                .map_err(|e| VObjectError::Xml(e.to_string()))?;
        }
        ValueType::Period => {
            let json_vals = property_json_values(prop, root)?;
            writer
                .write_event(Event::Start(BytesStart::new("period")))
                .map_err(|e| VObjectError::Xml(e.to_string()))?;
            if let Some(Value::Array(pair)) = json_vals.first() {
                let start = pair.first().map(json_val_to_xml_text).unwrap_or_default();
                let end = pair.get(1).map(json_val_to_xml_text).unwrap_or_default();
                write_elem(writer, "start", Some(&start))?;
                if end.starts_with('P') {
                    write_elem(writer, "duration", Some(&end))?;
                } else {
                    write_elem(writer, "end", Some(&end))?;
                }
            }
            writer
                .write_event(Event::End(BytesEnd::new("period")))
                .map_err(|e| VObjectError::Xml(e.to_string()))?;
        }
        ValueType::VCardDateAndOrTime | ValueType::VCardDate | ValueType::VCardDateTime => {
            let vtype = prop.value_type_name().to_ascii_lowercase();
            let formatted = format_vcard_date_xml(&prop.value_string())?;
            write_elem(writer, &vtype, Some(&formatted))?;
        }
        ValueType::VCardTimeStamp => {
            write_elem(writer, "timestamp", Some(&prop.value_string()))?;
        }
        _ => {
            let vtype = prop.value_type_name().to_ascii_lowercase();
            let json_vals = property_json_values(prop, root)?;
            for v in json_vals {
                match v {
                    Value::Array(items) => {
                        for item in items {
                            write_elem(writer, &vtype, Some(&json_val_to_xml_text(&item)))?;
                        }
                    }
                    other => {
                        write_elem(writer, &vtype, Some(&json_val_to_xml_text(&other)))?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn write_structured_xml(
    writer: &mut XmlWriter<Vec<u8>>,
    names: &[&str],
    values: &[String],
) -> Result<(), VObjectError> {
    for (idx, &tag) in names.iter().enumerate() {
        let val = values.get(idx).map(String::as_str).filter(|s| !s.is_empty());
        write_elem(writer, tag, val)?;
    }
    Ok(())
}

fn validate_xml_vobject_token(token: &str, kind: &str) -> Result<(), VObjectError> {
    if token.is_empty() || token.len() > 256 || !token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(VObjectError::Xml(format!(
            "invalid {kind} name in xCal/xCard input"
        )));
    }
    Ok(())
}

fn validate_xml_tag_name(tag: &str) -> Result<(), VObjectError> {
    let bytes = tag.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 256
        || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        || !bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(VObjectError::Xml(format!(
            "cannot serialize invalid XML element name: {tag:?}"
        )));
    }
    Ok(())
}

fn write_elem(writer: &mut XmlWriter<Vec<u8>>, tag: &str, content: Option<&str>) -> Result<(), VObjectError> {
    validate_xml_tag_name(tag)?;
    match content {
        Some(text) if !text.is_empty() => {
            writer
                .write_event(Event::Start(BytesStart::new(tag)))
                .map_err(|e| VObjectError::Xml(e.to_string()))?;
            writer
                .write_event(Event::Text(BytesText::new(text)))
                .map_err(|e| VObjectError::Xml(e.to_string()))?;
            writer
                .write_event(Event::End(BytesEnd::new(tag)))
                .map_err(|e| VObjectError::Xml(e.to_string()))?;
        }
        _ => {
            writer
                .write_event(Event::Empty(BytesStart::new(tag)))
                .map_err(|e| VObjectError::Xml(e.to_string()))?;
        }
    }
    Ok(())
}

fn format_vcard_date_xml(raw: &str) -> Result<String, VObjectError> {
    let parts = DateTimeParser::parse_vcard_date_and_or_time(raw)?;
    let has_date = parts.year.is_some() || parts.month.is_some() || parts.date.is_some();
    let has_time = parts.hour.is_some() || parts.minute.is_some() || parts.second.is_some();
    let mut out = String::new();
    if has_date && !has_time && parts.timezone.is_none() {
        match (&parts.year, &parts.month, &parts.date) {
            (Some(y), Some(m), Some(d)) => {
                out.push_str(y);
                out.push_str(m);
                out.push_str(d);
            }
            (Some(y), Some(m), None) => {
                out.push_str(y);
                out.push('-');
                out.push_str(m);
            }
            (None, Some(m), d) => {
                out.push_str("--");
                out.push_str(m);
                if let Some(d) = d {
                    out.push_str(d);
                }
            }
            (None, None, Some(d)) => {
                out.push_str("---");
                out.push_str(d);
            }
            _ => {}
        }
    } else if !has_date && has_time {
        if let Some(h) = &parts.hour {
            out.push_str(h);
            if let Some(m) = &parts.minute {
                out.push_str(m);
            }
            if let Some(s) = &parts.second {
                out.push_str(s);
            }
        } else if let Some(m) = &parts.minute {
            out.push('-');
            out.push_str(m);
            if let Some(s) = &parts.second {
                out.push_str(s);
            }
        } else if let Some(s) = &parts.second {
            out.push_str("--");
            out.push_str(s);
        }
        if let Some(tz) = &parts.timezone {
            out.push_str(tz);
        }
    } else if parts.date.is_some() && parts.hour.is_some() {
        match (&parts.year, &parts.month, &parts.date) {
            (Some(y), Some(m), Some(d)) => {
                out.push_str(y);
                out.push_str(m);
                out.push_str(d);
            }
            (None, Some(m), Some(d)) => {
                out.push_str("--");
                out.push_str(m);
                out.push_str(d);
            }
            (None, None, Some(d)) => {
                out.push_str("---");
                out.push_str(d);
            }
            _ => {}
        }
        out.push('T');
        if let Some(h) = &parts.hour {
            out.push_str(h);
        }
        if let Some(m) = &parts.minute {
            out.push_str(m);
        }
        if let Some(s) = &parts.second {
            out.push_str(s);
        }
        if let Some(tz) = &parts.timezone {
            out.push_str(tz);
        }
    }
    Ok(out)
}

fn json_val_to_xml_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}
