//! vCard version conversion (2.1/3.0/4.0 -> 3.0 or 4.0) matching `Sabre\VObject\VCardConverter`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::datetime::DateTimeParser;
use crate::error::VObjectError;
use crate::limits::Limits;
use crate::model::{Child, Document, DocumentType, Parameter, Property, PropertyValue, ValueType};
use crate::util::{DEFAULT_PRODID, decode_base64_bounded};

/// Converts vCard documents between versions 2.1, 3.0, and 4.0.
///
/// Mirrors PHP's `Sabre\VObject\VCardConverter`.
pub struct VCardConverter;

impl VCardConverter {
    /// Converts a vCard [`Document`] to `target_version` (`DocumentType::VCard30` or
    /// `DocumentType::VCard40`) using default [`Limits`].
    ///
    /// If the input is already at `target_version`, returns a clone.
    /// Mirrors PHP's `VCardConverter::convert($input, $targetVersion)`.
    pub fn convert(input: &Document, target_version: DocumentType) -> Result<Document, VObjectError> {
        Self::convert_with_limits(input, target_version, Limits::default_limits())
    }

    /// Converts a vCard [`Document`] to `target_version` (`DocumentType::VCard30` or
    /// `DocumentType::VCard40`) while enforcing `limits` (such as `max_binary_decoded_bytes`
    /// when decoding `data:` URIs).
    pub fn convert_with_limits(
        input: &Document,
        target_version: DocumentType,
        limits: Limits,
    ) -> Result<Document, VObjectError> {
        if !input.is_vcard() {
            return Err(VObjectError::InvalidArgument(
                "Only VCARD documents can be converted".to_owned(),
            ));
        }
        let input_version = input.document_type();
        if input_version == target_version {
            return Ok(input.clone());
        }
        if !matches!(
            input_version,
            DocumentType::VCard21 | DocumentType::VCard30 | DocumentType::VCard40
        ) {
            return Err(VObjectError::InvalidArgument(
                "Only vCard 2.1, 3.0 and 4.0 are supported for the input data".to_owned(),
            ));
        }
        if !matches!(target_version, DocumentType::VCard30 | DocumentType::VCard40) {
            return Err(VObjectError::InvalidArgument(
                "You can only use vCard 3.0 or 4.0 for the target version".to_owned(),
            ));
        }

        let new_ver = if target_version == DocumentType::VCard40 {
            "4.0"
        } else {
            "3.0"
        };
        let mut output = Document::new_vcard_empty();
        output
            .root
            .add_property(Property::new("VERSION", new_ver, ValueType::FlatText));
        output
            .root
            .add_property(Property::new("PRODID", DEFAULT_PRODID, ValueType::FlatText));

        for child in input.root.children_grouped_order() {
            if let Child::Property(prop) = child {
                convert_property(input, &mut output, prop, target_version, limits)?;
            }
        }

        Ok(output)
    }
}

fn convert_property(
    input: &Document,
    output: &mut Document,
    property: &Property,
    target_version: DocumentType,
    limits: Limits,
) -> Result<(), VObjectError> {
    if matches!(property.name.as_str(), "VERSION" | "PRODID") {
        return Ok(());
    }

    let mut params = property.parameters.clone();
    let mut value_type_opt: Option<String> = None;
    if let Some(idx) = params.iter().position(|p| p.name == "VALUE") {
        value_type_opt = params.remove(idx).value();
    }
    if value_type_opt.is_none() {
        value_type_opt = Some(property.value_type_name().to_owned());
    }
    if target_version != DocumentType::VCard30 && value_type_opt.as_deref() == Some("PHONE-NUMBER") {
        value_type_opt = None;
    }

    let mut new_prop = output.create_property(&property.name, None, Vec::new(), value_type_opt.as_deref());
    // Copy raw value preserving binary bytes when BINARY.
    match (&property.value, new_prop.value_type) {
        (PropertyValue::Binary(b), ValueType::Binary) => {
            new_prop.value = PropertyValue::Binary(b.clone());
        }
        _ => {
            let parts = property.parts();
            if parts.len() == 1 {
                new_prop.set_text_value(parts[0].clone());
            } else {
                new_prop.value = PropertyValue::Parts(parts);
            }
        }
    }

    if target_version == DocumentType::VCard30 {
        if property.value_type == ValueType::Uri
            && matches!(property.name.as_str(), "PHOTO" | "LOGO" | "SOUND")
        {
            new_prop = convert_uri_to_binary(output, new_prop, limits)?;
        } else if matches!(
            property.value_type,
            ValueType::VCardDateAndOrTime | ValueType::VCardDate | ValueType::VCardDateTime
        ) {
            let parts = DateTimeParser::parse_vcard_datetime(&property.value_string())?;
            if parts.year.is_none() {
                let new_val = format!(
                    "1604-{}-{}",
                    parts.month.as_deref().unwrap_or(""),
                    parts.date.as_deref().unwrap_or("")
                );
                new_prop.value = PropertyValue::Parts(vec![new_val]);
                new_prop.set_param("X-APPLE-OMIT-YEAR", "1604");
            }
            if new_prop.name == "ANNIVERSARY" {
                new_prop.name = "X-ANNIVERSARY".to_owned();
                let mut x = 1usize;
                while !output.root.select(&format!("ITEM{x}.")).is_empty() {
                    x += 1;
                }
                let mut abdate = output.create_property(
                    &format!("ITEM{x}.X-ABDATE"),
                    Some(&new_prop.value_string()),
                    vec![Parameter::new("VALUE", Some("DATE-AND-OR-TIME".to_owned()))],
                    Some("DATE-AND-OR-TIME"),
                );
                abdate.value = PropertyValue::Parts(vec![new_prop.value_string()]);
                output.root.add_property(abdate);
                let ablabel = output.create_property(
                    &format!("ITEM{x}.X-ABLABEL"),
                    Some("_$!<Anniversary>!$_"),
                    Vec::new(),
                    None,
                );
                output.root.add_property(ablabel);
            }
        } else if property.name == "KIND" {
            match property.value_string().to_ascii_lowercase().as_str() {
                "org" => {
                    new_prop = output.create_property("X-ABSHOWAS", Some("COMPANY"), Vec::new(), None);
                }
                "individual" => return Ok(()),
                "group" => {
                    new_prop =
                        output.create_property("X-ADDRESSBOOKSERVER-KIND", Some("GROUP"), Vec::new(), None);
                }
                _ => {}
            }
        } else if property.name == "MEMBER" {
            new_prop = output.create_property(
                "X-ADDRESSBOOKSERVER-MEMBER",
                Some(&property.value_string()),
                Vec::new(),
                None,
            );
        }
    } else if target_version == DocumentType::VCard40 {
        if matches!(property.name.as_str(), "NAME" | "MAILER" | "LABEL" | "CLASS") {
            return Ok(());
        }
        if property.value_type == ValueType::Binary {
            new_prop = convert_binary_to_uri(output, &new_prop, &mut params);
        } else if matches!(
            property.value_type,
            ValueType::VCardDateAndOrTime | ValueType::VCardDate | ValueType::VCardDateTime
        ) && let Some(omit_idx) = params.iter().position(|p| p.name == "X-APPLE-OMIT-YEAR")
        {
            let omit_year = params[omit_idx].value().unwrap_or_default();
            let parts = DateTimeParser::parse_vcard_datetime(&property.value_string())?;
            if parts.year.as_deref() == Some(omit_year.as_str()) {
                let new_val = format!(
                    "--{}-{}",
                    parts.month.as_deref().unwrap_or(""),
                    parts.date.as_deref().unwrap_or("")
                );
                new_prop.value = PropertyValue::Parts(vec![new_val]);
            }
            params.remove(omit_idx);
        }

        match property.name.as_str() {
            "X-ABSHOWAS" => {
                if property.value_string().eq_ignore_ascii_case("COMPANY") {
                    new_prop = output.create_property("KIND", Some("ORG"), Vec::new(), None);
                }
            }
            "X-ADDRESSBOOKSERVER-KIND" => {
                if property.value_string().eq_ignore_ascii_case("GROUP") {
                    new_prop = output.create_property("KIND", Some("GROUP"), Vec::new(), None);
                }
            }
            "X-ADDRESSBOOKSERVER-MEMBER" => {
                new_prop = output.create_property("MEMBER", Some(&property.value_string()), Vec::new(), None);
            }
            "X-ANNIVERSARY" => {
                new_prop.name = "ANNIVERSARY".to_owned();
                let val = new_prop.value_string();
                if output
                    .root
                    .select_properties("ANNIVERSARY")
                    .iter()
                    .any(|p| p.value_string() == val)
                {
                    return Ok(());
                }
            }
            "X-ABDATE" => {
                if let Some(group) = &property.group {
                    let labels = input.root.select_properties(&format!("{group}.X-ABLABEL"));
                    if let Some(label) = labels.first()
                        && label.value_string() == "_$!<Anniversary>!$_"
                    {
                        let val = new_prop.value_string();
                        if output
                            .root
                            .select_properties("ANNIVERSARY")
                            .iter()
                            .any(|p| p.value_string() == val)
                        {
                            return Ok(());
                        }
                        new_prop.name = "ANNIVERSARY".to_owned();
                    }
                }
            }
            "X-ABLABEL" if new_prop.value_string() == "_$!<Anniversary>!$_" => {
                return Ok(());
            }
            _ => {}
        }
    }

    new_prop.group = property.group.clone();

    if target_version == DocumentType::VCard40 {
        convert_parameters_40(&mut new_prop, params);
    } else {
        convert_parameters_30(&mut new_prop, params);
    }

    // Add explicit VALUE= if the default valueType for new_prop.name differs.
    let temp = output.create_property(&new_prop.name, None, Vec::new(), None);
    if temp.value_type_name() != new_prop.value_type_name() {
        let vt_str = new_prop.value_type_name().to_owned();
        new_prop.set_param("VALUE", vt_str);
    }

    output.root.add_property(new_prop);
    Ok(())
}

fn convert_binary_to_uri(output: &Document, prop: &Property, params: &mut Vec<Parameter>) -> Property {
    let bytes = prop.as_binary().unwrap_or(&[]);
    let mut mime_type = "application/octet-stream".to_owned();

    if let Some(type_idx) = params.iter().position(|p| p.name == "TYPE") {
        let mut kept = Vec::new();
        for part in params[type_idx].parts() {
            match part.to_ascii_uppercase().as_str() {
                "JPEG" => mime_type = "image/jpeg".to_owned(),
                "PNG" => mime_type = "image/png".to_owned(),
                "GIF" => mime_type = "image/gif".to_owned(),
                _ => kept.push(part.clone()),
            }
        }
        if kept.is_empty() {
            params.remove(type_idx);
        } else {
            params[type_idx].set_parts(kept);
        }
    }

    let uri_val = format!("data:{mime_type};base64,{}", BASE64.encode(bytes));
    let mut uri_prop = output.create_property(&prop.name, None, Vec::new(), Some("URI"));
    uri_prop.value = PropertyValue::Parts(vec![uri_val]);
    uri_prop
}

fn convert_uri_to_binary(
    output: &Document,
    prop: Property,
    limits: Limits,
) -> Result<Property, VObjectError> {
    let val = prop.value_string();
    let Some(after_scheme) = val.strip_prefix("data:") else {
        return Ok(prop);
    };
    let Some((meta, data)) = after_scheme.split_once(',') else {
        return Ok(prop);
    };

    let mut bin_prop = output.create_property(&prop.name, None, Vec::new(), Some("BINARY"));
    let mime_type = if let Some((mt, _)) = meta.split_once(';') {
        let decoded = decode_base64_bounded(data, limits.max_binary_decoded_bytes, false)?;
        bin_prop.value = PropertyValue::Binary(decoded);
        mt
    } else {
        if data.len() > limits.max_binary_decoded_bytes {
            return Err(VObjectError::LimitExceeded {
                limit: "max_binary_decoded_bytes",
                detail: format!(
                    "data URI payload exceeded {} bytes",
                    limits.max_binary_decoded_bytes
                ),
            });
        }
        bin_prop.value = PropertyValue::Binary(data.as_bytes().to_vec());
        meta
    };

    bin_prop.set_param("ENCODING", "b");
    match mime_type {
        "image/jpeg" => bin_prop.set_param("TYPE", "JPEG"),
        "image/png" => bin_prop.set_param("TYPE", "PNG"),
        "image/gif" => bin_prop.set_param("TYPE", "GIF"),
        _ => {}
    }
    Ok(bin_prop)
}

fn convert_parameters_40(new_prop: &mut Property, params: Vec<Parameter>) {
    for mut param in params {
        param.no_name = false;
        match param.name.as_str() {
            "TYPE" => {
                for part in param.parts() {
                    if part.eq_ignore_ascii_case("PREF") {
                        new_prop.add_param(Some("PREF"), "1");
                    } else {
                        new_prop.add_param(Some("TYPE"), part);
                    }
                }
            }
            "ENCODING" | "CHARSET" => {}
            _ => {
                for part in param.parts() {
                    new_prop.add_param(Some(&param.name), part);
                }
            }
        }
    }
}

fn convert_parameters_30(new_prop: &mut Property, params: Vec<Parameter>) {
    for mut param in params {
        param.no_name = false;
        match param.name.as_str() {
            "ENCODING" => {
                if !param
                    .value()
                    .is_some_and(|v| v.eq_ignore_ascii_case("QUOTED-PRINTABLE"))
                {
                    for part in param.parts() {
                        new_prop.add_param(Some("ENCODING"), part);
                    }
                }
            }
            "PREF" => {
                if param.value().as_deref() == Some("1") {
                    new_prop.add_param(Some("TYPE"), "PREF");
                }
            }
            _ => {
                for part in param.parts() {
                    new_prop.add_param(Some(&param.name), part);
                }
            }
        }
    }
}
