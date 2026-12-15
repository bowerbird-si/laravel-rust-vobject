//! MimeDir (iCalendar 2.0 and vCard 2.1/3.0/4.0) parser matching `Sabre\VObject\Parser\MimeDir`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use crate::error::VObjectError;
use crate::limits::{Limits, ReadOptions};
use crate::model::{
    Component, Document, DocumentType, Parameter, Property, PropertyValue, ValueType, parse_recur_string,
    split_group_name,
};
use crate::util::{decode_base64_bounded, decode_iso_8859_1, decode_windows_1252};

/// Supported input character sets matching `MimeDir::$SUPPORTED_CHARSETS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Charset {
    /// UTF-8 (default).
    #[default]
    Utf8,
    /// ISO-8859-1 (Latin-1).
    Iso8859_1,
    /// Windows-1252.
    Windows1252,
}

impl Charset {
    /// Parses a charset name (case-insensitive).
    pub fn parse(name: &str) -> Result<Self, VObjectError> {
        match name.to_ascii_lowercase().as_str() {
            "utf-8" | "utf8" => Ok(Self::Utf8),
            "iso-8859-1" => Ok(Self::Iso8859_1),
            "windows-1252" => Ok(Self::Windows1252),
            _ => Err(VObjectError::UnsupportedCharset(name.to_owned())),
        }
    }
}

/// Streaming/line-oriented MimeDir parser with resource bounds.
///
/// Mirrors PHP's `Sabre\VObject\Parser\MimeDir`.
pub struct MimeDirParser<'a> {
    input: &'a [u8],
    pos: usize,
    line_buffer: Option<Vec<u8>>,
    line_index: usize,
    start_line: usize,
    raw_line: Vec<u8>,
    options: ReadOptions,
    charset: Charset,
    limits: Limits,
    component_count: usize,
    property_count: usize,
    strict_whole: bool,
    strict_binary: bool,
}

impl<'a> MimeDirParser<'a> {
    /// Creates a new MimeDir parser over raw bytes.
    #[must_use]
    pub fn new(input: &'a [u8], options: ReadOptions, charset: Charset, limits: Limits) -> Self {
        Self {
            input,
            pos: 0,
            line_buffer: None,
            line_index: 0,
            start_line: 0,
            raw_line: Vec::new(),
            options,
            charset,
            limits,
            component_count: 0,
            property_count: 0,
            strict_whole: false,
            strict_binary: false,
        }
    }

    /// Parses exactly one top-level `VCALENDAR` or `VCARD` document, requiring an explicit
    /// matching `END:` line (no EOF auto-close), rejecting non-whitespace trailing bytes, and
    /// rejecting malformed base64 binary values.
    pub fn parse_single_strict(&mut self) -> Result<Document, VObjectError> {
        self.strict_whole = true;
        self.strict_binary = true;
        let doc = self.parse_next()?;
        if self
            .line_buffer
            .as_ref()
            .is_some_and(|l| !l.iter().all(u8::is_ascii_whitespace))
        {
            return Err(VObjectError::Parse(
                "Unexpected trailing content after root END: line".to_owned(),
            ));
        }
        if self.pos < self.input.len() && !self.input[self.pos..].iter().all(u8::is_ascii_whitespace) {
            return Err(VObjectError::Parse(
                "Unexpected trailing content after root END: line".to_owned(),
            ));
        }
        Ok(doc)
    }

    /// Parses the next top-level `VCALENDAR` or `VCARD` document from the input stream.
    ///
    /// Returns `Err(VObjectError::Eof(_))` when no more documents remain.
    pub fn parse_next(&mut self) -> Result<Document, VObjectError> {
        if self.input.len() > self.limits.max_input_bytes {
            return Err(VObjectError::LimitExceeded {
                limit: "max_input_bytes",
                detail: format!(
                    "input size {} exceeds limit {}",
                    self.input.len(),
                    self.limits.max_input_bytes
                ),
            });
        }
        self.component_count = 0;
        self.property_count = 0;

        let mut line = self.read_line()?;
        // Strip UTF-8 BOM (EF BB BF) if present on the first line.
        if line.starts_with(&[0xEF, 0xBB, 0xBF]) {
            line.drain(..3);
        }

        let upper_head = String::from_utf8_lossy(&line).to_ascii_uppercase();
        let mut doc = match upper_head.as_str() {
            "BEGIN:VCALENDAR" => Document::new_vcalendar_empty(),
            "BEGIN:VCARD" => Document::new_vcard_empty(),
            _ => {
                return Err(VObjectError::Parse(
                    "This parser only supports VCARD and VCALENDAR files".to_owned(),
                ));
            }
        };
        self.component_count += 1;

        let root_name = doc.root.name.clone();
        loop {
            let next_line = match self.read_line() {
                Ok(l) => l,
                Err(VObjectError::Eof(_)) if !self.strict_whole => format!("END:{root_name}").into_bytes(),
                Err(VObjectError::Eof(_)) => {
                    return Err(VObjectError::Parse(format!(
                        "Invalid MimeDir file. expected: \"END:{root_name}\" got EOF"
                    )));
                }
                Err(e) => return Err(e),
            };
            if starts_with_ignore_ascii_case(&next_line, b"END:") {
                let end_name = String::from_utf8_lossy(&next_line[4..]).to_ascii_uppercase();
                if end_name != root_name {
                    return Err(VObjectError::Parse(format!(
                        "Invalid MimeDir file. expected: \"END:{root_name}\" got: \"END:{end_name}\""
                    )));
                }
                break;
            }
            self.parse_line_into(&mut doc, None, &next_line, 1)?;
        }

        Ok(doc)
    }

    fn parse_line_into(
        &mut self,
        doc: &mut Document,
        target: Option<&mut Component>,
        line: &[u8],
        depth: usize,
    ) -> Result<(), VObjectError> {
        if starts_with_ignore_ascii_case(line, b"BEGIN:") {
            if depth >= self.limits.max_component_depth {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_component_depth",
                    detail: format!("component nesting exceeded {}", self.limits.max_component_depth),
                });
            }
            self.component_count += 1;
            if self.component_count > self.limits.max_components {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_components",
                    detail: format!("component count exceeded {}", self.limits.max_components),
                });
            }

            let raw_name = String::from_utf8_lossy(&line[6..]).into_owned();
            if raw_name.is_empty()
                || raw_name.len() > 256
                || !raw_name.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || b == b'-'
                        || (self.options.contains(ReadOptions::FORGIVING) && b == b'_')
                })
            {
                return Err(VObjectError::Parse(format!(
                    "Invalid MimeDir file. Invalid component name: \"{}\"",
                    String::from_utf8_lossy(line)
                )));
            }
            if raw_name.eq_ignore_ascii_case(&doc.root.name) {
                return Err(VObjectError::Parse(format!(
                    "Invalid MimeDir file. Unexpected component: \"{}\" in document type {}",
                    String::from_utf8_lossy(line),
                    doc.root.name
                )));
            }

            let mut comp = Component::new(raw_name);
            loop {
                let inner_line = self.read_line()?;
                if starts_with_ignore_ascii_case(&inner_line, b"END:") {
                    let end_name = String::from_utf8_lossy(&inner_line[4..]).to_ascii_uppercase();
                    if end_name != comp.name {
                        return Err(VObjectError::Parse(format!(
                            "Invalid MimeDir file. expected: \"END:{}\" got: \"END:{end_name}\"",
                            comp.name
                        )));
                    }
                    break;
                }
                self.parse_line_into(doc, Some(&mut comp), &inner_line, depth + 1)?;
            }

            match target {
                Some(parent) => parent.add_component(comp),
                None => doc.root.add_component(comp),
            }
            return Ok(());
        }

        if let Some(prop) = self.read_property(doc, line)? {
            self.property_count += 1;
            if self.property_count > self.limits.max_properties {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_properties",
                    detail: format!("property count exceeded {}", self.limits.max_properties),
                });
            }
            match target {
                Some(parent) => parent.add_property(prop),
                None => doc.root.add_property(prop),
            }
        }
        Ok(())
    }

    fn read_raw_physical_line(&mut self) -> Result<Option<Vec<u8>>, VObjectError> {
        if self.pos >= self.input.len() {
            return Ok(None);
        }
        let start = self.pos;
        let mut end = start;
        while end < self.input.len() && self.input[end] != b'\n' {
            end += 1;
            if end - start > self.limits.max_line_bytes {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_line_bytes",
                    detail: format!("line length exceeded {} bytes", self.limits.max_line_bytes),
                });
            }
        }
        self.pos = if end < self.input.len() { end + 1 } else { end };
        let mut slice = &self.input[start..end];
        while slice.ends_with(b"\r") || slice.ends_with(b"\n") {
            slice = &slice[..slice.len() - 1];
        }
        Ok(Some(slice.to_vec()))
    }

    fn read_line(&mut self) -> Result<Vec<u8>, VObjectError> {
        let mut raw_line = if let Some(buf) = self.line_buffer.take() {
            buf
        } else {
            loop {
                let Some(l) = self.read_raw_physical_line()? else {
                    return Err(VObjectError::Eof(
                        "End of document reached prematurely".to_owned(),
                    ));
                };
                self.line_index += 1;
                if !l.is_empty() {
                    break l;
                }
            }
        };

        let mut line = raw_line.clone();
        if line.len() > self.limits.max_unfolded_property_bytes {
            return Err(VObjectError::LimitExceeded {
                limit: "max_unfolded_property_bytes",
                detail: format!(
                    "unfolded property exceeded {} bytes",
                    self.limits.max_unfolded_property_bytes
                ),
            });
        }
        self.start_line = self.line_index;

        // Look ahead for folded continuation lines starting with SP or HTAB.
        while let Some(next) = self.read_raw_physical_line()? {
            self.line_index += 1;
            if next.is_empty() {
                break;
            }
            if next[0] == b' ' || next[0] == b'\t' {
                let cont = &next[1..];
                if line.len().saturating_add(cont.len()) > self.limits.max_unfolded_property_bytes {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_unfolded_property_bytes",
                        detail: format!(
                            "unfolded property exceeded {} bytes",
                            self.limits.max_unfolded_property_bytes
                        ),
                    });
                }
                line.extend_from_slice(cont);
                raw_line.extend_from_slice(b"\n ");
                raw_line.extend_from_slice(cont);
            } else {
                self.line_buffer = Some(next);
                break;
            }
        }

        self.raw_line = raw_line;
        Ok(line)
    }

    fn read_property(&mut self, doc: &Document, line: &[u8]) -> Result<Option<Property>, VObjectError> {
        let forgiving = self.options.contains(ReadOptions::FORGIVING);
        let ignore_invalid = self.options.contains(ReadOptions::IGNORE_INVALID_LINES);

        // Scan property name up to `;` or `:`.
        let mut i = 0usize;
        while i < line.len() && is_prop_name_byte(line[i], forgiving) {
            i += 1;
        }
        if i == 0 || i >= line.len() || (line[i] != b';' && line[i] != b':') {
            if ignore_invalid {
                return Ok(None);
            }
            return Err(VObjectError::Parse(format!(
                "Invalid Mimedir file. Line starting at {} did not follow iCalendar/vCard conventions",
                self.start_line
            )));
        }
        let raw_prop_name = std::str::from_utf8(&line[..i])
            .map_err(|_| VObjectError::Parse("invalid UTF-8 in property name".to_owned()))?
            .to_owned();

        let mut named_params: Vec<(String, Vec<String>)> = Vec::new();
        let mut nameless_params: Vec<String> = Vec::new();
        let mut raw_param_count = 0usize;

        // Parse parameters while current byte is ';'.
        while i < line.len() && line[i] == b';' {
            i += 1; // consume ';'
            raw_param_count += 1;
            if raw_param_count > self.limits.max_parameters_per_property {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_parameters_per_property",
                    detail: format!(
                        "parameter count exceeded {}",
                        self.limits.max_parameters_per_property
                    ),
                });
            }
            let p_start = i;
            while i < line.len() && is_param_name_byte(line[i]) {
                i += 1;
            }
            if i == p_start || i >= line.len() {
                if ignore_invalid {
                    return Ok(None);
                }
                return Err(VObjectError::Parse(format!(
                    "Invalid Mimedir file. Line starting at {} did not follow iCalendar/vCard conventions",
                    self.start_line
                )));
            }
            let p_name = std::str::from_utf8(&line[p_start..i])
                .map_err(|_| VObjectError::Parse("invalid UTF-8 in parameter name".to_owned()))?
                .to_ascii_uppercase();

            if named_params.len() + nameless_params.len() >= self.limits.max_parameters_per_property {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_parameters_per_property",
                    detail: format!(
                        "parameter count exceeded {}",
                        self.limits.max_parameters_per_property
                    ),
                });
            }

            if line[i] == b';' || line[i] == b':' {
                // Nameless vCard 2.1 parameter.
                nameless_params.push(p_name);
                continue;
            }
            if line[i] != b'=' {
                if ignore_invalid {
                    return Ok(None);
                }
                return Err(VObjectError::Parse(format!(
                    "Invalid Mimedir file. Line starting at {} did not follow iCalendar/vCard conventions",
                    self.start_line
                )));
            }

            // Consume `=` and one or more comma-separated parameter values.
            loop {
                i += 1; // consume '=' or ','
                let val_str = if i < line.len() && line[i] == b'"' {
                    i += 1; // consume opening '"'
                    let v_start = i;
                    while i < line.len() && line[i] != b'"' {
                        i += 1;
                    }
                    if i >= line.len() {
                        if ignore_invalid {
                            return Ok(None);
                        }
                        return Err(VObjectError::Parse(format!(
                            "Invalid Mimedir file. Line starting at {} has unterminated quoted parameter",
                            self.start_line
                        )));
                    }
                    let raw = String::from_utf8_lossy(&line[v_start..i]).into_owned();
                    i += 1; // consume closing '"'
                    unescape_param(&raw)
                } else {
                    let v_start = i;
                    while i < line.len() && !matches!(line[i], b';' | b':' | b',' | b'"') {
                        i += 1;
                    }
                    let raw = String::from_utf8_lossy(&line[v_start..i]).into_owned();
                    unescape_param(&raw)
                };

                if let Some((_, vals)) = named_params.iter_mut().find(|(k, _)| k == &p_name) {
                    // Match sabre/vobject deduplication when single identical value repeats.
                    if !(vals.len() == 1 && vals[0] == val_str) {
                        vals.push(val_str);
                    }
                } else {
                    named_params.push((p_name.clone(), vec![val_str]));
                }

                if i < line.len() && line[i] == b',' {
                    continue;
                }
                break;
            }
        }

        if i >= line.len() || line[i] != b':' {
            if ignore_invalid {
                return Ok(None);
            }
            return Err(VObjectError::Parse(format!(
                "Invalid Mimedir file. Line starting at {} did not follow iCalendar/vCard conventions",
                self.start_line
            )));
        }

        let raw_value_bytes = &line[i + 1..];

        // Build Parameter list.
        let params: Vec<Parameter> = named_params
            .into_iter()
            .map(|(k, vs)| Parameter::from_parts(k, vs))
            .collect();

        let value_param = params
            .iter()
            .find(|p| p.name == "VALUE")
            .and_then(Parameter::value);
        let value_type = doc.resolve_value_type(&raw_prop_name, value_param.as_deref());
        let (group, prop_name) = split_group_name(&raw_prop_name);

        let mut prop = Property {
            name: prop_name,
            group,
            value_type,
            value: PropertyValue::Parts(Vec::new()),
            parameters: Vec::new(),
            line_index: Some(self.start_line),
            line_string: Some(String::from_utf8_lossy(line).into_owned()),
        };
        prop.parameters = params;
        for nl in nameless_params {
            prop.add_param(None, &nl);
        }

        // Check QUOTED-PRINTABLE encoding.
        let is_qp = prop
            .param_value("ENCODING")
            .is_some_and(|v| v.eq_ignore_ascii_case("QUOTED-PRINTABLE"));

        if is_qp {
            if self.strict_binary && prop.value_type == ValueType::Binary {
                return Err(VObjectError::InvalidData(
                    "QUOTED-PRINTABLE encoding is not valid for BINARY properties".to_owned(),
                ));
            }
            let qp_raw = self.extract_quoted_printable_value()?;
            let decoded_bytes = quoted_printable_decode(&qp_raw);
            if prop.value_type == ValueType::Binary {
                if decoded_bytes.len() > self.limits.max_binary_decoded_bytes {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_binary_decoded_bytes",
                        detail: format!(
                            "binary property size {} exceeds limit {}",
                            decoded_bytes.len(),
                            self.limits.max_binary_decoded_bytes
                        ),
                    });
                }
                prop.value = PropertyValue::Binary(decoded_bytes);
                return Ok(Some(prop));
            }
            let charset = self.effective_charset(doc, &prop)?;
            let decoded = decode_with_charset(&decoded_bytes, charset);
            if prop.value_type == ValueType::FlatText {
                prop.value = PropertyValue::Parts(vec![decoded]);
            } else {
                // Split on unescaped `;` (matching Property\Text::setQuotedPrintableValue).
                let parts = split_unescaped_semicolon(&decoded);
                prop.value = PropertyValue::Parts(parts);
            }
            return Ok(Some(prop));
        }

        // Charset handling.
        let charset = self.effective_charset(doc, &prop)?;
        match charset {
            Charset::Utf8 => {
                if let Ok(val_str) = std::str::from_utf8(raw_value_bytes) {
                    set_raw_mimedir_value_mode(
                        &mut prop,
                        val_str,
                        self.limits.max_binary_decoded_bytes,
                        self.strict_binary,
                    )?;
                } else if prop.value_type == ValueType::Binary {
                    if self.strict_binary {
                        return Err(VObjectError::InvalidData(
                            "BINARY property must contain valid UTF-8 base64".to_owned(),
                        ));
                    }
                    if raw_value_bytes.len() > self.limits.max_binary_decoded_bytes {
                        return Err(VObjectError::LimitExceeded {
                            limit: "max_binary_decoded_bytes",
                            detail: format!(
                                "binary property size {} exceeds limit {}",
                                raw_value_bytes.len(),
                                self.limits.max_binary_decoded_bytes
                            ),
                        });
                    }
                    prop.value = PropertyValue::RawBytes(raw_value_bytes.to_vec());
                } else {
                    // Preserve raw non-UTF-8 bytes so validate() / validate(REPAIR) can detect and fix.
                    prop.value = PropertyValue::RawBytes(raw_value_bytes.to_vec());
                }
            }
            Charset::Iso8859_1 => {
                let s = decode_iso_8859_1(raw_value_bytes);
                set_raw_mimedir_value_mode(
                    &mut prop,
                    &s,
                    self.limits.max_binary_decoded_bytes,
                    self.strict_binary,
                )?;
            }
            Charset::Windows1252 => {
                let s = decode_windows_1252(raw_value_bytes);
                set_raw_mimedir_value_mode(
                    &mut prop,
                    &s,
                    self.limits.max_binary_decoded_bytes,
                    self.strict_binary,
                )?;
            }
        }

        Ok(Some(prop))
    }

    fn effective_charset(&self, doc: &Document, prop: &Property) -> Result<Charset, VObjectError> {
        if doc.document_type() == DocumentType::VCard21
            && let Some(cs) = prop.param_value("CHARSET")
        {
            return Charset::parse(&cs);
        }
        Ok(self.charset)
    }

    fn extract_quoted_printable_value(&mut self) -> Result<Vec<u8>, VObjectError> {
        // Find first ':' outside double quotes in self.raw_line.
        let mut in_quotes = false;
        let mut colon_idx = None;
        for (idx, &b) in self.raw_line.iter().enumerate() {
            if b == b'"' {
                in_quotes = !in_quotes;
            } else if b == b':' && !in_quotes {
                colon_idx = Some(idx);
                break;
            }
        }
        let Some(cidx) = colon_idx else {
            return Ok(Vec::new());
        };
        let raw = &self.raw_line[cidx + 1..];
        // Replace "\n " with "\n" (keep newline for QP soft line-breaks).
        let mut val = Vec::with_capacity(raw.len());
        let mut k = 0;
        while k < raw.len() {
            if raw[k] == b'\n' && k + 1 < raw.len() && raw[k + 1] == b' ' {
                val.push(b'\n');
                k += 2;
            } else {
                val.push(raw[k]);
                k += 1;
            }
        }

        if self.options.contains(ReadOptions::FORGIVING) {
            while val.ends_with(b"=") && self.line_buffer.is_some() {
                let _ = self.read_line()?;
                if val.len().saturating_add(self.raw_line.len() + 1) > self.limits.max_unfolded_property_bytes
                {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_unfolded_property_bytes",
                        detail: "quoted-printable continuation exceeded limit".to_owned(),
                    });
                }
                val.push(b'\n');
                val.extend_from_slice(&self.raw_line);
            }
        }

        Ok(val)
    }
}

/// Applies a raw unfolded MimeDir value string to `prop`, according to its [`ValueType`].
pub(crate) fn set_raw_mimedir_value(
    prop: &mut Property,
    val: &str,
    max_binary_bytes: usize,
) -> Result<(), VObjectError> {
    set_raw_mimedir_value_mode(prop, val, max_binary_bytes, false)
}

fn set_raw_mimedir_value_mode(
    prop: &mut Property,
    val: &str,
    max_binary_bytes: usize,
    strict_binary: bool,
) -> Result<(), VObjectError> {
    match prop.value_type {
        ValueType::Binary => {
            let decoded = decode_base64_bounded(val, max_binary_bytes, strict_binary)?;
            prop.value = PropertyValue::Binary(decoded);
        }
        ValueType::Boolean => {
            prop.value = PropertyValue::Boolean(val.eq_ignore_ascii_case("TRUE"));
        }
        ValueType::Integer => {
            prop.value = PropertyValue::Integer(val.trim().parse::<i64>().unwrap_or(0));
        }
        ValueType::Float => {
            let floats = val
                .split(';')
                .map(|p| p.trim().parse::<f64>().unwrap_or(0.0))
                .collect();
            prop.value = PropertyValue::Floats(floats);
        }
        ValueType::Recur => {
            let parts = parse_recur_string(val)?;
            prop.value = PropertyValue::Recur(parts);
        }
        ValueType::Uri => {
            if prop.name == "URL" {
                prop.value = PropertyValue::Parts(vec![unescape_url_colon(val)]);
            } else {
                prop.value = PropertyValue::Parts(vec![val.replace("\\,", ",")]);
            }
        }
        ValueType::Text | ValueType::FlatText | ValueType::Unknown => {
            let delim = prop.delimiter();
            if delim.is_empty() {
                prop.value = PropertyValue::Parts(vec![unescape_value_single(val)]);
            } else {
                let ch = delim.chars().next().unwrap_or(';');
                prop.value = PropertyValue::Parts(unescape_value_parts(val, ch));
            }
        }
        ValueType::DateTime | ValueType::Date | ValueType::Duration | ValueType::Period => {
            let parts: Vec<String> = val.split(',').map(str::to_owned).collect();
            prop.value = PropertyValue::Parts(parts);
        }
        ValueType::CalAddress
        | ValueType::Time
        | ValueType::UtcOffset
        | ValueType::VCardDate
        | ValueType::VCardDateTime
        | ValueType::VCardDateAndOrTime
        | ValueType::VCardTimeStamp
        | ValueType::VCardLanguageTag
        | ValueType::VCardPhoneNumber => {
            prop.value = PropertyValue::Parts(vec![val.to_owned()]);
        }
    }
    Ok(())
}

/// Unescapes a MimeDir property value and splits on `delimiter` (when `Some`), or returns a
/// single unescaped string (when `None`).
///
/// Mirrors PHP's `Parser\MimeDir::unescapeValue($input, $delimiter)`.
#[must_use]
pub fn unescape_value_parts(input: &str, delimiter: char) -> Vec<String> {
    let mut results = Vec::new();
    let mut current = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('\\') => {
                    chars.next();
                    current.push('\\');
                }
                Some('n' | 'N') => {
                    chars.next();
                    current.push('\n');
                }
                Some(';') => {
                    chars.next();
                    current.push(';');
                }
                Some(',') => {
                    chars.next();
                    current.push(',');
                }
                _ => {
                    current.push('\\');
                }
            }
        } else if ch == delimiter {
            results.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    results.push(current);
    results
}

/// Unescapes a MimeDir property value without splitting on any delimiter.
///
/// Mirrors PHP's `Parser\MimeDir::unescapeValue($input, '')`.
#[must_use]
pub fn unescape_value_single(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('\\') => {
                    chars.next();
                    out.push('\\');
                }
                Some('n' | 'N') => {
                    chars.next();
                    out.push('\n');
                }
                Some(';') => {
                    chars.next();
                    out.push(';');
                }
                Some(',') => {
                    chars.next();
                    out.push(',');
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Unescapes RFC 6868 parameter escapes (`^n` -> `\n`, `^^` -> `^`, `^'` -> `"`).
#[must_use]
pub(crate) fn unescape_param(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '^' {
            match chars.peek().copied() {
                Some('n') => {
                    chars.next();
                    out.push('\n');
                }
                Some('^') => {
                    chars.next();
                    out.push('^');
                }
                Some('\'') => {
                    chars.next();
                    out.push('"');
                }
                _ => out.push('^'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn unescape_url_colon(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    let mut chars = val.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('\\') => {
                    chars.next();
                    out.push_str("\\\\");
                }
                Some(':') => {
                    chars.next();
                    out.push(':');
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn split_unescaped_semicolon(val: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev_backslash = false;
    for ch in val.chars() {
        if ch == ';' && !prev_backslash {
            out.push(std::mem::take(&mut cur));
            prev_backslash = false;
        } else {
            cur.push(ch);
            prev_backslash = ch == '\\';
        }
    }
    out.push(cur);
    out
}

fn decode_with_charset(bytes: &[u8], charset: Charset) -> String {
    match charset {
        Charset::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        Charset::Iso8859_1 => decode_iso_8859_1(bytes),
        Charset::Windows1252 => decode_windows_1252(bytes),
    }
}

fn quoted_printable_decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        if input[i] == b'=' {
            if i + 2 < input.len() && input[i + 1] == b'\r' && input[i + 2] == b'\n' {
                i += 3;
                continue;
            }
            if i + 1 < input.len() && input[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if i + 2 < input.len()
                && let (Some(hi), Some(lo)) = (hex_val(input[i + 1]), hex_val(input[i + 2]))
            {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn is_prop_name_byte(b: u8, forgiving: bool) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || (forgiving && matches!(b, b'_' | b'/' | b'\\'))
}

fn is_param_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}

fn starts_with_ignore_ascii_case(haystack: &[u8], prefix: &[u8]) -> bool {
    haystack.len() >= prefix.len() && haystack[..prefix.len()].eq_ignore_ascii_case(prefix)
}
