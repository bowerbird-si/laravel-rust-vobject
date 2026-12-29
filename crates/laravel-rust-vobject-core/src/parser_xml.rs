//! xCal (RFC 6321) and xCard (RFC 6351) XXE-safe XML parser and serializer.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`) and `sabre/xml` 4.1.0 (`BSD-3-Clause`).

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use quick_xml::events::attributes::Attribute;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use quick_xml::{Reader as Tokenizer, Writer as XmlWriter};
use serde_json::Value;

use crate::datetime::DateTimeParser;
use crate::error::VObjectError;
use crate::limits::Limits;
use crate::model::{Child, Component, Document, Parameter, Property, PropertyValue, ValueType};
use crate::parser_json::property_json_values;
use crate::util::decode_base64_bounded;

/// RFC 6321 xCal XML namespace.
pub const XCAL_NAMESPACE: &str = "urn:ietf:params:xml:ns:icalendar-2.0";

/// RFC 6351 xCard XML namespace.
pub const XCARD_NAMESPACE: &str = "urn:ietf:params:xml:ns:vcard-4.0";

/// The namespace of the `xml` prefix, which every document may use without declaring it.
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

/// The namespace of the `xmlns` prefix, which no declaration may bind a prefix to.
const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns/";

/// The most namespace declarations in scope at one time.
///
/// A lookup of a namespace walks the declarations in scope, the latest first. The declarations of an
/// element are among its attributes, so the attribute limit of an element bounds them there; this
/// bounds them over all the open elements together.
const MAX_NAMESPACE_DECLARATIONS: usize = 256;

const NO_NAMESPACE_ID: u32 = 0;
const XML_NAMESPACE_ID: u32 = 1;

const RESERVED_PREFIX: &str = "a namespace declaration binds a prefix that XML reserves";
const EMPTY_NAMESPACE: &str = "a namespace prefix is declared with an empty namespace name";
const UNDECLARED_PREFIX: &str = "an element or an attribute uses a namespace prefix that is not declared";
const DUPLICATE_ATTRIBUTE: &str = "an element has the same attribute more than once";

#[derive(Debug, Clone)]
struct XmlAttr {
    ns_id: u32,
    local: String,
    value: String,
}

#[derive(Debug, Clone)]
enum XmlContent {
    Text(Range<usize>),
    Child(usize),
}

#[derive(Debug, Clone)]
struct XmlNode {
    ns_id: u32,
    name: String,
    attrs: Vec<XmlAttr>,
    children: Vec<XmlNode>,
    items: Vec<XmlContent>,
    text: String,
}

/// The namespaces of a document, each by a number.
///
/// A namespace name is resolved once, where a declaration says it. An element holds the number of
/// its namespace and never looks at the bytes of the name.
#[derive(Debug, Default)]
struct NsPool {
    uris: Vec<String>,
    index: HashMap<String, u32>,
}

impl NsPool {
    fn new() -> Self {
        let mut pool = Self {
            uris: Vec::new(),
            index: HashMap::new(),
        };
        let _ = pool.intern("", &mut 0, usize::MAX);
        let _ = pool.intern(XML_NAMESPACE, &mut 0, usize::MAX);
        pool
    }

    fn intern(&mut self, uri: &str, bytes_used: &mut usize, max_bytes: usize) -> Result<u32, VObjectError> {
        if let Some(&id) = self.index.get(uri) {
            return Ok(id);
        }
        *bytes_used = bytes_used.saturating_add(uri.len().saturating_add(16));
        if *bytes_used > max_bytes {
            return Err(VObjectError::LimitExceeded {
                limit: "max_input_bytes",
                detail: "XML retained string budget exceeded".to_owned(),
            });
        }
        let id = u32::try_from(self.uris.len()).unwrap_or(u32::MAX);
        self.uris.push(uri.to_owned());
        self.index.insert(uri.to_owned(), id);
        Ok(id)
    }

    fn get(&self, id: u32) -> &str {
        self.uris.get(id as usize).map_or("", String::as_str)
    }
}

/// A prefix and the namespace a declaration bound it to.
struct Binding {
    prefix: Box<str>,
    ns_id: u32,
}

/// The namespace bound to a prefix: that of its latest declaration in scope.
fn lookup(bindings: &[Binding], prefix: &str) -> Option<u32> {
    bindings
        .iter()
        .rev()
        .find(|binding| binding.prefix.as_ref() == prefix)
        .map(|binding| binding.ns_id)
}

/// Parses an xCal or xCard XML string into a [`Document`] without external entity resolution.
///
/// Rejects `<!DOCTYPE` declarations and enforces [`Limits`] on input size, XML depth, node counts,
/// retained memory, and component/property counts. Mirrors PHP's `Reader::readXML` and
/// `Parser\XML::parse`.
pub fn parse_xml(input: &str, limits: Limits) -> Result<Document, VObjectError> {
    parse_xml_mode(input, limits, false, false)
}

/// Parses a single xCal or xCard XML document strictly (rejecting extra sibling `<vcalendar>` or
/// `<vcard>` elements, empty wrappers, and malformed base64 binary payloads).
pub fn parse_xml_strict(input: &str, limits: Limits) -> Result<Document, VObjectError> {
    parse_xml_mode(input, limits, true, true)
}

fn parse_xml_mode(
    input: &str,
    limits: Limits,
    single_doc: bool,
    strict_binary: bool,
) -> Result<Document, VObjectError> {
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

    let (root, pool) = parse_xml_tree(input, limits)?;
    let mut comp_count = 1usize;
    let mut prop_count = 0usize;
    let mut foreign_bytes = 0usize;
    let root_ns = pool.get(root.ns_id);

    if root_ns == XCAL_NAMESPACE && root.name == "icalendar" {
        if single_doc && root.children.len() != 1 {
            return Err(VObjectError::Parse(
                "xCal wrapper must contain exactly one <vcalendar> element".to_owned(),
            ));
        }
        let mut doc = Document::new_vcalendar_empty();
        if let Some(vcal_node) = root.children.first() {
            if single_doc && (pool.get(vcal_node.ns_id) != XCAL_NAMESPACE || vcal_node.name != "vcalendar") {
                return Err(VObjectError::Parse(
                    "xCal wrapper child must be <vcalendar>".to_owned(),
                ));
            }
            let mut root_comp = Component::new("VCALENDAR");
            parse_xcal_children(
                &doc,
                vcal_node,
                &pool,
                &mut root_comp,
                1,
                &mut comp_count,
                &mut prop_count,
                &mut foreign_bytes,
                limits,
                strict_binary,
            )?;
            doc.root = root_comp;
        }
        return Ok(doc);
    }

    if root_ns == XCARD_NAMESPACE && root.name == "vcards" {
        if single_doc && root.children.len() != 1 {
            return Err(VObjectError::Parse(
                "xCard wrapper must contain exactly one <vcard> element".to_owned(),
            ));
        }
        let mut doc = Document::new_vcard_empty();
        if let Some(vcard_node) = root.children.first() {
            if single_doc && (pool.get(vcard_node.ns_id) != XCARD_NAMESPACE || vcard_node.name != "vcard") {
                return Err(VObjectError::Parse(
                    "xCard wrapper child must be <vcard>".to_owned(),
                ));
            }
            doc.root
                .add_property(Property::new("VERSION", "4.0", ValueType::FlatText));
            let mut props_target = doc.root.clone();
            parse_xml_properties(
                &doc,
                &vcard_node.children,
                &pool,
                &mut props_target,
                "",
                &mut prop_count,
                &mut foreign_bytes,
                limits,
                strict_binary,
            )?;
            doc.root = props_target;
        }
        return Ok(doc);
    }

    Err(VObjectError::Parse("Unsupported XML standard".to_owned()))
}

fn parse_xml_tree(input: &str, limits: Limits) -> Result<(XmlNode, NsPool), VObjectError> {
    // The parser under this function only splits the document: the namespaces are kept here.
    let mut reader = Tokenizer::from_str(input);
    reader.config_mut().check_end_names = true;

    let mut pool = NsPool::new();
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    let mut node_count = 0usize;
    let mut bytes_used = 0usize;
    let max_nodes = limits
        .max_properties
        .saturating_add(limits.max_components)
        .saturating_mul(8)
        .max(4096);
    let max_retained_bytes = limits.max_input_bytes.saturating_mul(2).max(64 * 1024);
    let max_attrs_per_elem = limits.max_parameters_per_property.saturating_add(8);
    // The declarations in scope: the prefix each binds and the namespace, the latest last. The
    // first is the `xml` prefix, which every document may use.
    let mut bindings: Vec<Binding> = vec![Binding {
        prefix: "xml".into(),
        ns_id: XML_NAMESPACE_ID,
    }];
    // How many declarations the open elements made: the bindings a lookup of a namespace walks.
    let mut in_scope = 0usize;
    // The declarations of each open element, to take out of the scope when the element closes.
    let mut open_declarations: Vec<usize> = Vec::new();

    loop {
        let event = reader
            .read_event()
            .map_err(|e| VObjectError::Xml(e.to_string()))?;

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
                if stack.is_empty() && root.is_some() {
                    return Err(VObjectError::Xml("multiple XML root elements".to_owned()));
                }
                node_count += 1;
                if node_count > max_nodes {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_properties",
                        detail: format!("XML element count exceeded {max_nodes}"),
                    });
                }
                let before = bindings.len();
                let node = start_to_node(
                    &e,
                    &mut bindings,
                    in_scope,
                    &mut pool,
                    max_attrs_per_elem,
                    &mut bytes_used,
                    max_retained_bytes,
                )?;
                let declared = bindings.len() - before;
                in_scope += declared;
                open_declarations.push(declared);
                stack.push(node);
            }
            Event::Empty(e) => {
                if stack.len() >= limits.max_xml_depth {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_xml_depth",
                        detail: format!("XML depth exceeded {}", limits.max_xml_depth),
                    });
                }
                if stack.is_empty() && root.is_some() {
                    return Err(VObjectError::Xml("multiple XML root elements".to_owned()));
                }
                node_count += 1;
                if node_count > max_nodes {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_properties",
                        detail: format!("XML element count exceeded {max_nodes}"),
                    });
                }
                // An empty element declares namespaces for itself only.
                let before = bindings.len();
                let node = start_to_node(
                    &e,
                    &mut bindings,
                    in_scope,
                    &mut pool,
                    max_attrs_per_elem,
                    &mut bytes_used,
                    max_retained_bytes,
                )?;
                bindings.truncate(before);
                if let Some(parent) = stack.last_mut() {
                    push_child(parent, node);
                } else {
                    root = Some(node);
                }
            }
            Event::Text(e) => {
                let decoded = e.decode().map_err(|err| VObjectError::Xml(err.to_string()))?;
                if let Some(cur) = stack.last_mut() {
                    bytes_used = bytes_used.saturating_add(decoded.len());
                    if bytes_used > max_retained_bytes {
                        return Err(VObjectError::LimitExceeded {
                            limit: "max_input_bytes",
                            detail: "XML retained text budget exceeded".to_owned(),
                        });
                    }
                    push_text(cur, &decoded);
                } else if !decoded.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')) {
                    return Err(VObjectError::Xml(
                        "unexpected non-whitespace text outside XML root element".to_owned(),
                    ));
                }
            }
            Event::GeneralRef(e) => {
                let Some(cur) = stack.last_mut() else {
                    return Err(VObjectError::Xml(
                        "unexpected XML entity reference outside root element".to_owned(),
                    ));
                };
                if let Some(ch) = e
                    .resolve_char_ref()
                    .map_err(|err| VObjectError::Xml(err.to_string()))?
                {
                    bytes_used = bytes_used.saturating_add(ch.len_utf8());
                    if bytes_used > max_retained_bytes {
                        return Err(VObjectError::LimitExceeded {
                            limit: "max_input_bytes",
                            detail: "XML retained text budget exceeded".to_owned(),
                        });
                    }
                    let mut buf = [0u8; 4];
                    push_text(cur, ch.encode_utf8(&mut buf));
                } else {
                    let name = e.decode().map_err(|err| VObjectError::Xml(err.to_string()))?;
                    let Some(resolved) = quick_xml::escape::resolve_xml_entity(&name) else {
                        return Err(VObjectError::Xml(format!(
                            "unsupported XML entity reference: &{name};"
                        )));
                    };
                    bytes_used = bytes_used.saturating_add(resolved.len());
                    if bytes_used > max_retained_bytes {
                        return Err(VObjectError::LimitExceeded {
                            limit: "max_input_bytes",
                            detail: "XML retained text budget exceeded".to_owned(),
                        });
                    }
                    push_text(cur, resolved);
                }
            }
            Event::CData(e) => {
                let Some(cur) = stack.last_mut() else {
                    return Err(VObjectError::Xml(
                        "unexpected CDATA section outside XML root element".to_owned(),
                    ));
                };
                let s = std::str::from_utf8(e.as_ref()).map_err(|err| VObjectError::Xml(err.to_string()))?;
                bytes_used = bytes_used.saturating_add(s.len());
                if bytes_used > max_retained_bytes {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_input_bytes",
                        detail: "XML retained text budget exceeded".to_owned(),
                    });
                }
                push_text(cur, s);
            }
            Event::End(_) => {
                let finished = stack
                    .pop()
                    .ok_or_else(|| VObjectError::Xml("unexpected closing XML tag".to_owned()))?;
                let declared = open_declarations.pop().unwrap_or_default();
                in_scope = in_scope.saturating_sub(declared);
                bindings.truncate(bindings.len() - declared);
                if let Some(parent) = stack.last_mut() {
                    push_child(parent, finished);
                } else {
                    if root.is_some() {
                        return Err(VObjectError::Xml("multiple XML root elements".to_owned()));
                    }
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

    let root = root.ok_or_else(|| VObjectError::Xml("empty XML document".to_owned()))?;
    Ok((root, pool))
}

/// Binds the prefix of a namespace declaration to the namespace it declares. The name is read as an
/// attribute value: its references decoded, a whitespace character written in it a space. It is
/// resolved here, once per declaration, whatever its length.
///
/// `in_scope` is how many declarations are in scope before this one, the declarations of the
/// element itself included.
fn bind(
    a: &Attribute<'_>,
    key: &str,
    bindings: &mut Vec<Binding>,
    in_scope: usize,
    pool: &mut NsPool,
    bytes_used: &mut usize,
    max_bytes: usize,
) -> Result<(), VObjectError> {
    // `xmlns` declares the default namespace, `xmlns:p` the prefix `p`.
    let prefix = key.strip_prefix("xmlns:").unwrap_or("");
    let uri = a
        .normalized_value(quick_xml::XmlVersion::default())
        .map_err(|err| VObjectError::Xml(err.to_string()))?;
    let uri = uri.as_ref();
    let reserved = match prefix {
        "xml" => uri != XML_NAMESPACE,
        "xmlns" => true,
        _ => uri == XML_NAMESPACE || uri == XMLNS_NAMESPACE,
    };
    if reserved {
        return Err(VObjectError::Xml(RESERVED_PREFIX.to_owned()));
    }
    if !prefix.is_empty() && uri.is_empty() {
        return Err(VObjectError::Xml(EMPTY_NAMESPACE.to_owned()));
    }
    // The `xml` prefix is bound from the start: a declaration of it adds nothing.
    if prefix == "xml" {
        return Ok(());
    }
    if in_scope.saturating_add(1) > MAX_NAMESPACE_DECLARATIONS {
        return Err(VObjectError::LimitExceeded {
            limit: "max_xml_namespace_declarations",
            detail: format!("XML namespace declarations in scope exceeded {MAX_NAMESPACE_DECLARATIONS}"),
        });
    }
    let ns_id = pool.intern(uri, bytes_used, max_bytes)?;
    bindings.push(Binding {
        prefix: prefix.into(),
        ns_id,
    });
    Ok(())
}

/// Reads a start tag into a node: its attributes, the namespaces its declarations bind, and the
/// namespace of its name. The declarations of the element are in scope over its whole start tag, so
/// its name and its attributes may use a prefix that the tag declares.
///
/// The bindings the tag adds are left in `bindings`; the caller takes them out for an element that
/// closes at once.
#[allow(clippy::too_many_arguments)]
fn start_to_node(
    e: &BytesStart<'_>,
    bindings: &mut Vec<Binding>,
    in_scope: usize,
    pool: &mut NsPool,
    max_attrs: usize,
    bytes_used: &mut usize,
    max_bytes: usize,
) -> Result<XmlNode, VObjectError> {
    let raw_name = e.name();
    let raw_name =
        std::str::from_utf8(raw_name.as_ref()).map_err(|err| VObjectError::Xml(err.to_string()))?;
    let (prefix, local) = raw_name.split_once(':').unwrap_or(("", raw_name));
    let name = local.to_owned();
    *bytes_used = bytes_used.saturating_add(name.len().saturating_add(32));
    if *bytes_used > max_bytes {
        return Err(VObjectError::LimitExceeded {
            limit: "max_input_bytes",
            detail: "XML retained node budget exceeded".to_owned(),
        });
    }
    let mut attrs = Vec::new();
    let mut raw_attr_count = 0usize;
    let mut seen_decls: HashSet<&str> = HashSet::new();
    let mut seen_attrs: HashSet<(u32, &str)> = HashSet::new();
    let before = bindings.len();
    // First the declarations. They are in scope over the whole start tag: for the name of the
    // element, and for an attribute that comes before them.
    for a in e.attributes().with_checks(false) {
        let a = a.map_err(|err| VObjectError::Xml(err.to_string()))?;
        raw_attr_count += 1;
        if raw_attr_count > max_attrs {
            return Err(VObjectError::LimitExceeded {
                limit: "max_parameters_per_property",
                detail: format!("XML attribute count exceeded {max_attrs}"),
            });
        }
        let key =
            std::str::from_utf8(a.key.into_inner()).map_err(|err| VObjectError::Xml(err.to_string()))?;
        if key == "xmlns" || key.starts_with("xmlns:") {
            if !seen_decls.insert(key) {
                return Err(VObjectError::Xml(DUPLICATE_ATTRIBUTE.to_owned()));
            }
            bind(
                &a,
                key,
                bindings,
                in_scope + (bindings.len() - before),
                pool,
                bytes_used,
                max_bytes,
            )?;
        }
    }
    // Then the attributes. One with a prefix is in that namespace, and the prefix must be declared:
    // it is looked up by its short name, never through the bytes of the namespace name.
    for a in e.attributes().with_checks(false) {
        let a = a.map_err(|err| VObjectError::Xml(err.to_string()))?;
        let key =
            std::str::from_utf8(a.key.into_inner()).map_err(|err| VObjectError::Xml(err.to_string()))?;
        if key == "xmlns" || key.starts_with("xmlns:") {
            continue;
        }
        let (attr_ns, attr_local) = if let Some((attr_prefix, local)) = key.split_once(':') {
            let Some(ns_id) = lookup(bindings, attr_prefix) else {
                return Err(VObjectError::Xml(UNDECLARED_PREFIX.to_owned()));
            };
            (ns_id, local)
        } else {
            (NO_NAMESPACE_ID, key)
        };
        if !seen_attrs.insert((attr_ns, attr_local)) {
            return Err(VObjectError::Xml(DUPLICATE_ATTRIBUTE.to_owned()));
        }
        let val = a
            .normalized_value(quick_xml::XmlVersion::default())
            .map_err(|err| VObjectError::Xml(err.to_string()))?
            .into_owned();
        *bytes_used = bytes_used.saturating_add(attr_local.len().saturating_add(val.len()));
        if *bytes_used > max_bytes {
            return Err(VObjectError::LimitExceeded {
                limit: "max_input_bytes",
                detail: "XML retained attribute budget exceeded".to_owned(),
            });
        }
        attrs.push(XmlAttr {
            ns_id: attr_ns,
            local: attr_local.to_owned(),
            value: val,
        });
    }
    // A name without a prefix is in the default namespace, when one is declared.
    let ns_id = match lookup(bindings, prefix) {
        Some(ns_id) => ns_id,
        None if prefix.is_empty() => NO_NAMESPACE_ID,
        None => return Err(VObjectError::Xml(UNDECLARED_PREFIX.to_owned())),
    };
    Ok(XmlNode {
        ns_id,
        name,
        attrs,
        children: Vec::new(),
        items: Vec::new(),
        text: String::new(),
    })
}

fn push_text(cur: &mut XmlNode, s: &str) {
    if s.is_empty() {
        return;
    }
    let start = cur.text.len();
    cur.text.push_str(s);
    let end = cur.text.len();
    if let Some(XmlContent::Text(range)) = cur.items.last_mut()
        && range.end == start
    {
        range.end = end;
    } else {
        cur.items.push(XmlContent::Text(start..end));
    }
}

fn push_child(parent: &mut XmlNode, child: XmlNode) {
    let idx = parent.children.len();
    parent.children.push(child);
    parent.items.push(XmlContent::Child(idx));
}

#[allow(clippy::too_many_arguments)]
fn parse_xcal_children(
    doc: &Document,
    node: &XmlNode,
    pool: &NsPool,
    parent_comp: &mut Component,
    depth: usize,
    comp_count: &mut usize,
    prop_count: &mut usize,
    foreign_bytes: &mut usize,
    limits: Limits,
    strict_binary: bool,
) -> Result<(), VObjectError> {
    for child in &node.children {
        match child.name.as_str() {
            "properties" => {
                parse_xml_properties(
                    doc,
                    &child.children,
                    pool,
                    parent_comp,
                    "",
                    prop_count,
                    foreign_bytes,
                    limits,
                    strict_binary,
                )?;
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
                        pool,
                        &mut sub,
                        depth + 1,
                        comp_count,
                        prop_count,
                        foreign_bytes,
                        limits,
                        strict_binary,
                    )?;
                    parent_comp.add_component(sub);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn parse_xml_properties(
    doc: &Document,
    nodes: &[XmlNode],
    pool: &NsPool,
    parent_comp: &mut Component,
    group_prefix: &str,
    prop_count: &mut usize,
    foreign_bytes: &mut usize,
    limits: Limits,
    strict_binary: bool,
) -> Result<(), VObjectError> {
    for xml_prop in nodes {
        let prop_ns = pool.get(xml_prop.ns_id);
        // Foreign namespace -> `<xml>` property on xCard/xCal.
        if prop_ns != XCAL_NAMESPACE && prop_ns != XCARD_NAMESPACE {
            *prop_count += 1;
            if *prop_count > limits.max_properties {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_properties",
                    detail: format!("property count exceeded {}", limits.max_properties),
                });
            }
            let remaining_doc_budget = limits.max_input_bytes.saturating_sub(*foreign_bytes);
            let max_this_prop = limits.max_unfolded_property_bytes.min(remaining_doc_budget);
            let raw_xml = serialize_foreign_xml(xml_prop, pool, max_this_prop)?;
            *foreign_bytes = foreign_bytes.saturating_add(raw_xml.len());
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
            if let Some(attr) = xml_prop
                .attrs
                .iter()
                .find(|a| a.ns_id == NO_NAMESPACE_ID && a.local == "name")
            {
                validate_xml_vobject_token(&attr.value, "group")?;
                let prefix = format!("{}.", attr.value.to_ascii_uppercase());
                parse_xml_properties(
                    doc,
                    &xml_prop.children,
                    pool,
                    parent_comp,
                    &prefix,
                    prop_count,
                    foreign_bytes,
                    limits,
                    strict_binary,
                )?;
            }
            continue;
        }

        validate_xml_vobject_token(&xml_prop.name, "property")?;
        if xml_prop.name.eq_ignore_ascii_case("BEGIN") || xml_prop.name.eq_ignore_ascii_case("END") {
            return Err(VObjectError::Xml(format!(
                "reserved MimeDir property name {:?} is not allowed in XML",
                xml_prop.name
            )));
        }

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
                        const MAX_RRULE_PARTS: usize = 64;
                        let mut pairs: Vec<(String, Vec<String>)> = Vec::new();
                        let mut key_idx: HashMap<String, usize> = HashMap::new();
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
                                if let Some(&idx) = key_idx.get(&k) {
                                    pairs[idx].1.extend(items);
                                } else {
                                    if pairs.len() >= MAX_RRULE_PARTS {
                                        return Err(VObjectError::LimitExceeded {
                                            limit: "max_parameters_per_property",
                                            detail: format!(
                                                "RRULE exceeded {MAX_RRULE_PARTS} distinct parts"
                                            ),
                                        });
                                    }
                                    let idx = pairs.len();
                                    key_idx.insert(k.clone(), idx);
                                    pairs.push((k, items));
                                }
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
                    ValueType::Binary => {
                        let raw_b64 = value_nodes.first().map_or("", |vn| vn.text.as_str());
                        let decoded =
                            decode_base64_bounded(raw_b64, limits.max_binary_decoded_bytes, strict_binary)?;
                        p.value = PropertyValue::Binary(decoded);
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
    // Group properties preserving first-seen group order in O(N) (matching VCard::xmlSerialize).
    let mut groups: Vec<(String, Vec<&Property>)> = Vec::new();
    let mut group_idx: HashMap<&str, usize> = HashMap::new();
    for child in vcard.children_grouped_order() {
        let Child::Property(p) = child else {
            continue;
        };
        let g = p.group.as_deref().unwrap_or("");
        if let Some(&idx) = group_idx.get(g) {
            groups[idx].1.push(p);
        } else {
            let idx = groups.len();
            group_idx.insert(g, idx);
            groups.push((g.to_owned(), vec![p]));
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

fn push_foreign_bounded(out: &mut String, s: &str, max_bytes: usize) -> Result<(), VObjectError> {
    if out.len().saturating_add(s.len()) > max_bytes {
        return Err(VObjectError::LimitExceeded {
            limit: "max_unfolded_property_bytes",
            detail: format!("foreign XML property exceeded {max_bytes} bytes"),
        });
    }
    out.push_str(s);
    Ok(())
}

fn push_escaped_foreign_xml(out: &mut String, s: &str, max_bytes: usize) -> Result<(), VObjectError> {
    let mut last = 0usize;
    for (i, b) in s.bytes().enumerate() {
        let esc = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&#34;",
            b'\'' => "&#39;",
            b'\t' => "&#x9;",
            b'\n' => "&#xA;",
            b'\r' => "&#xD;",
            _ => continue,
        };
        if i > last {
            push_foreign_bounded(out, &s[last..i], max_bytes)?;
        }
        push_foreign_bounded(out, esc, max_bytes)?;
        last = i + 1;
    }
    if last < s.len() {
        push_foreign_bounded(out, &s[last..], max_bytes)?;
    }
    Ok(())
}

fn walk_foreign_xml(
    node: &XmlNode,
    parent_ns: u32,
    ns_counter: &mut usize,
    pool: &NsPool,
    out: &mut String,
    max_bytes: usize,
) -> Result<(), VObjectError> {
    validate_xml_tag_name(&node.name)?;
    push_foreign_bounded(out, "<", max_bytes)?;
    push_foreign_bounded(out, &node.name, max_bytes)?;
    if node.ns_id != parent_ns {
        push_foreign_bounded(out, " xmlns=\"", max_bytes)?;
        push_escaped_foreign_xml(out, pool.get(node.ns_id), max_bytes)?;
        push_foreign_bounded(out, "\"", max_bytes)?;
    }
    let mut ns_prefixes: HashMap<u32, String> = HashMap::new();
    for attr in &node.attrs {
        validate_xml_tag_name(&attr.local)?;
        if attr.ns_id == XML_NAMESPACE_ID {
            push_foreign_bounded(out, " xml:", max_bytes)?;
            push_foreign_bounded(out, &attr.local, max_bytes)?;
        } else if attr.ns_id != NO_NAMESPACE_ID {
            let prefix = if let Some(existing) = ns_prefixes.get(&attr.ns_id) {
                existing.clone()
            } else {
                *ns_counter += 1;
                let generated = format!("ns{}", *ns_counter);
                push_foreign_bounded(out, " xmlns:", max_bytes)?;
                push_foreign_bounded(out, &generated, max_bytes)?;
                push_foreign_bounded(out, "=\"", max_bytes)?;
                push_escaped_foreign_xml(out, pool.get(attr.ns_id), max_bytes)?;
                push_foreign_bounded(out, "\"", max_bytes)?;
                ns_prefixes.insert(attr.ns_id, generated.clone());
                generated
            };
            push_foreign_bounded(out, " ", max_bytes)?;
            push_foreign_bounded(out, &prefix, max_bytes)?;
            push_foreign_bounded(out, ":", max_bytes)?;
            push_foreign_bounded(out, &attr.local, max_bytes)?;
        } else {
            push_foreign_bounded(out, " ", max_bytes)?;
            push_foreign_bounded(out, &attr.local, max_bytes)?;
        }
        push_foreign_bounded(out, "=\"", max_bytes)?;
        push_escaped_foreign_xml(out, &attr.value, max_bytes)?;
        push_foreign_bounded(out, "\"", max_bytes)?;
    }
    push_foreign_bounded(out, ">", max_bytes)?;
    for item in &node.items {
        match item {
            XmlContent::Child(idx) => {
                walk_foreign_xml(&node.children[*idx], node.ns_id, ns_counter, pool, out, max_bytes)?;
            }
            XmlContent::Text(range) => {
                push_escaped_foreign_xml(out, &node.text[range.clone()], max_bytes)?;
            }
        }
    }
    push_foreign_bounded(out, "</", max_bytes)?;
    push_foreign_bounded(out, &node.name, max_bytes)?;
    push_foreign_bounded(out, ">", max_bytes)?;
    Ok(())
}

fn serialize_foreign_xml(node: &XmlNode, pool: &NsPool, max_bytes: usize) -> Result<String, VObjectError> {
    let mut out = String::new();
    let mut ns_counter = 0usize;
    walk_foreign_xml(node, NO_NAMESPACE_ID, &mut ns_counter, pool, &mut out, max_bytes)?;
    Ok(out)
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
