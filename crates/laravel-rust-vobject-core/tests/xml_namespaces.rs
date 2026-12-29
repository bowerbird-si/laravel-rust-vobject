//! Namespace declarations in xCal and xCard: how a namespace name is read, what is refused, and
//! that the time to read grows with the size of the document.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::{Duration, Instant};

use laravel_rust_vobject_core::{Limits, Reader, VObjectError, Writer};

const XCAL: &str = "urn:ietf:params:xml:ns:icalendar-2.0";
const XCARD: &str = "urn:ietf:params:xml:ns:vcard-4.0";

fn read(xml: &str) -> Result<laravel_rust_vobject_core::Document, VObjectError> {
    Reader::read_xml_with_limits(xml, Limits::default())
}

fn mime_dir(xml: &str) -> String {
    Writer::write(&read(xml).unwrap())
}

fn xml_error(xml: &str) -> String {
    match read(xml).expect_err("the document is refused") {
        VObjectError::Xml(message) => message,
        other => panic!("not an XML error: {other}"),
    }
}

/// The message of the error a refused document gives.
fn error_message(xml: &str) -> String {
    read(xml).expect_err("the document is refused").to_string()
}

/// A namespace name of `len` bytes.
fn long_name(len: usize) -> String {
    let mut name = String::from("urn:x-test:");
    while name.len() < len {
        name.push_str("abcdefghijklmnopqrstuvwxyz0123456789");
    }
    name.truncate(len);
    name
}

/// The shortest of three readings of `read`.
fn best_of_three(mut read: impl FnMut()) -> Duration {
    let mut best = Duration::MAX;
    for _ in 0..3 {
        let start = Instant::now();
        read();
        best = start.elapsed().min(best);
    }
    best
}

#[test]
fn a_namespace_name_written_with_references_is_that_name() {
    const CALENDAR: &str = "BEGIN:VCALENDAR\r\nSUMMARY:x\r\nEND:VCALENDAR\r\n";
    // The default namespace and a prefix, each written with a reference for one character.
    for name in [
        "urn:ietf:params:xml:ns:icalendar&#45;2.0",
        "urn:ietf:params:xml:ns:icalendar&#x2D;2.0",
        "urn:ietf:params:xml:ns:icalendar&#x2d;2.0",
        "urn&#58;ietf:params:xml:ns:icalendar-2.0",
    ] {
        assert_eq!(
            mime_dir(&format!(
                "<icalendar xmlns=\"{name}\"><vcalendar><properties><summary><text>x</text></summary>\
                 </properties></vcalendar></icalendar>"
            )),
            CALENDAR,
            "{name}"
        );
        assert_eq!(
            mime_dir(&format!(
                "<p:icalendar xmlns:p=\"{name}\"><p:vcalendar><p:properties><p:summary><p:text>x</p:text>\
                 </p:summary></p:properties></p:vcalendar></p:icalendar>"
            )),
            CALENDAR,
            "{name}"
        );
        // A second prefix for a namespace the root already declares.
        assert_eq!(
            mime_dir(&format!(
                "<icalendar xmlns=\"{XCAL}\" xmlns:a=\"{name}\"><vcalendar><properties><a:summary>\
                 <a:text>x</a:text></a:summary></properties></vcalendar></icalendar>"
            )),
            CALENDAR,
            "{name}"
        );
    }
    assert_eq!(
        mime_dir(
            "<vcards xmlns=\"urn:ietf:params:xml:ns:vcard&#45;4.0\"><vcard><fn><text>Jane</text></fn>\
             </vcard></vcards>"
        ),
        "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Jane\r\nEND:VCARD\r\n"
    );
    assert_eq!(
        mime_dir(&format!(
            "<vcards xmlns=\"{XCARD}\" xmlns:a=\"urn:ietf:params:xml:ns:vcard&#45;4&#46;0\"><vcard>\
             <a:fn><a:text>Jane</a:text></a:fn></vcard></vcards>"
        )),
        "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Jane\r\nEND:VCARD\r\n"
    );
}

#[test]
fn a_whitespace_character_in_a_namespace_name_is_a_space_only_when_it_is_written() {
    // A reference gives its character, so the name is not the namespace of xCal: PHP's parser
    // refuses such a name too.
    for name in [
        "urn:ietf:params:xml:ns:icalendar&#9;2.0",
        "urn:ietf:params:xml:ns:icalendar&#10;2.0",
        "urn:ietf:params:xml:ns:icalendar&#13;2.0",
    ] {
        assert_eq!(
            error_message(&format!("<icalendar xmlns=\"{name}\"><vcalendar/></icalendar>")),
            "parse error: Unsupported XML standard",
            "{name}"
        );
    }
    // A tab, a line feed or a carriage return written in the name is one space.
    for written in ["\t", "\n", "\r\n", "\r"] {
        assert_eq!(
            mime_dir(&format!(
                "<icalendar xmlns=\"{XCAL}\"><vcalendar><properties>\
                 <a:summary xmlns:a=\"urn:x{written}a\"><a:text>x</a:text></a:summary>\
                 </properties></vcalendar></icalendar>"
            )),
            "BEGIN:VCALENDAR\r\nXML:<summary xmlns=\"urn:x a\"><text>x</text></summary>\r\nEND:VCALENDAR\r\n",
            "{written:?}"
        );
    }
    // A name that differs from the namespace of xCal in one character is another namespace.
    assert_eq!(
        error_message(
            "<icalendar xmlns=\"urn:ietf:params:xml:ns:icalendar&#45;2.1\"><vcalendar/></icalendar>"
        ),
        "parse error: Unsupported XML standard"
    );
}

#[test]
fn the_declarations_of_an_element_are_in_scope_over_its_whole_start_tag() {
    // An element may declare the prefix of its own name, and use it in an attribute before the
    // declaration, as libxml2 reads a start tag.
    assert_eq!(
        mime_dir(&format!(
            "<p:icalendar xmlns:p=\"{XCAL}\" p:kind=\"a\"><p:vcalendar xml:lang=\"nl\"/></p:icalendar>"
        )),
        "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"
    );
    // A prefix declared again inside is that namespace there and the old one after.
    assert_eq!(
        mime_dir(&format!(
            "<icalendar xmlns=\"{XCAL}\" xmlns:a=\"{XCAL}\"><vcalendar><properties>\
             <a:summary xmlns:a=\"urn:x\"><a:text>x</a:text></a:summary>\
             <a:summary><a:text>y</a:text></a:summary></properties></vcalendar></icalendar>"
        )),
        "BEGIN:VCALENDAR\r\nXML:<summary xmlns=\"urn:x\"><text>x</text></summary>\r\nSUMMARY:y\r\nEND:VCALENDAR\r\n"
    );
    // `xmlns=""` ends the default namespace for what is inside, as in PHP's parser.
    assert_eq!(
        mime_dir(&format!(
            "<icalendar xmlns=\"{XCAL}\"><vcalendar><properties xmlns=\"\">\
             <summary><text>x</text></summary></properties></vcalendar></icalendar>"
        )),
        "BEGIN:VCALENDAR\r\nXML:<summary><text>x</text></summary>\r\nEND:VCALENDAR\r\n"
    );
}

#[test]
fn foreign_xml_properties_match_shared_fixtures() {
    let raw = include_str!("../../../conformance/xml_properties.json");
    let fixture: serde_json::Value = serde_json::from_str(raw).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() >= 2);
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let input = case["input"].as_str().unwrap();
        let expected = case["serialized"].as_str().unwrap();
        assert_eq!(mime_dir(input), expected, "shared fixture {id}");
    }
    // Mixed text, nested namespaces, and xCard foreign XML properties.
    assert_eq!(
        mime_dir(&format!(
            "<vcards xmlns=\"{XCARD}\"><vcard><a:ext xmlns:a=\"urn:x\" xml:lang=\"en\" a:k=\"1\" a:m=\"2\">\
             hi<b:inner xmlns:b=\"urn:y\" b:flag=\"yes\">there</b:inner>!</a:ext></vcard></vcards>"
        )),
        "BEGIN:VCARD\r\nVERSION:4.0\r\n\
         XML:<ext xmlns=\"urn:x\" xml:lang=\"en\" xmlns:ns1=\"urn:x\" ns1:k=\"1\" ns1:m=\"2\">\r\n \
         hi<inner xmlns=\"urn:y\" xmlns:ns2=\"urn:y\" ns2:flag=\"yes\">there</inner>!</ex\r\n \
         t>\r\nEND:VCARD\r\n"
    );
    // Foreign XML child elements respect max_unfolded_property_bytes.
    let mut tight = Limits::default();
    tight.max_unfolded_property_bytes = 32;
    let xml = format!(
        "<icalendar xmlns=\"{XCAL}\"><vcalendar><properties>\
         <a:note xmlns:a=\"urn:x\"><a:child>01234567890123456789</a:child></a:note>\
         </properties></vcalendar></icalendar>"
    );
    assert!(matches!(
        Reader::read_xml_with_limits(&xml, tight),
        Err(VObjectError::LimitExceeded {
            limit: "max_unfolded_property_bytes",
            ..
        })
    ));
}

#[test]
fn duplicate_attributes_on_an_element_are_refused() {
    const DUPLICATE: &str = "an element has the same attribute more than once";
    for attrs in [
        r#"a="1" a="2""#,
        r#"xmlns:p="urn:u" xmlns:p="urn:u""#,
        r#"xmlns="urn:u1" xmlns="urn:u2""#,
        r#"xmlns:xml="http://www.w3.org/XML/1998/namespace" xmlns:xml="http://www.w3.org/XML/1998/namespace""#,
        r#"xmlns:p="urn:u" xmlns:q="urn:u" p:a="1" q:a="2""#,
        r#"xmlns:p="urn:u" p:a="1" p:a="2""#,
        r#"xml:lang="en" xml:lang="nl""#,
    ] {
        let xcal = format!(
            "<icalendar xmlns=\"{XCAL}\"><vcalendar><properties>\
             <summary {attrs}><text>x</text></summary>\
             </properties></vcalendar></icalendar>"
        );
        assert_eq!(xml_error(&xcal), DUPLICATE, "xCal {attrs}");
        let xcard =
            format!("<vcards xmlns=\"{XCARD}\"><vcard><fn {attrs}><text>x</text></fn></vcard></vcards>");
        assert_eq!(xml_error(&xcard), DUPLICATE, "xCard {attrs}");
    }
    // Distinct namespaces or unprefixed + prefixed with the same local name are valid XML.
    assert_eq!(
        mime_dir(&format!(
            "<icalendar xmlns=\"{XCAL}\"><vcalendar><properties>\
             <summary xmlns:p=\"urn:u1\" xmlns:q=\"urn:u2\" a=\"1\" p:a=\"2\" q:a=\"3\"><text>x</text></summary>\
             </properties></vcalendar></icalendar>"
        )),
        "BEGIN:VCALENDAR\r\nSUMMARY:x\r\nEND:VCALENDAR\r\n"
    );
    // A prefixed `name` attribute on `<group>` is not the xCard group name.
    assert_eq!(
        mime_dir(&format!(
            "<vcards xmlns=\"{XCARD}\" xmlns:p=\"{XCARD}\"><vcard>\
             <p:group p:name=\"a\"><p:fn><p:text>Jane</p:text></p:fn></p:group>\
             </vcard></vcards>"
        )),
        "BEGIN:VCARD\r\nVERSION:4.0\r\nEND:VCARD\r\n"
    );
}

#[test]
fn an_element_or_an_attribute_with_a_prefix_that_is_not_declared_is_refused() {
    const UNDECLARED: &str = "an element or an attribute uses a namespace prefix that is not declared";
    assert_eq!(
        xml_error(&format!("<icalendar xmlns=\"{XCAL}\"><a:vcalendar/></icalendar>")),
        UNDECLARED
    );
    assert_eq!(
        xml_error(&format!(
            "<icalendar xmlns=\"{XCAL}\"><vcalendar><properties><a:summary><text>x</text></a:summary>\
             </properties></vcalendar></icalendar>"
        )),
        UNDECLARED
    );
    // Declared on an element that closed already, or only inside one.
    assert_eq!(
        xml_error(&format!(
            "<icalendar xmlns=\"{XCAL}\"><vcalendar xmlns:a=\"urn:x\"/><a:vcalendar/></icalendar>"
        )),
        UNDECLARED
    );
    assert_eq!(
        xml_error(&format!(
            "<icalendar xmlns=\"{XCAL}\"><a:vcalendar xmlns:a=\"urn:x\"><a:components/></a:vcalendar>\
             <a:vcalendar/></icalendar>"
        )),
        UNDECLARED
    );
    // Declared with an empty namespace name: PHP's parser refuses that too.
    assert_eq!(
        xml_error(&format!(
            "<icalendar xmlns=\"{XCAL}\" xmlns:a=\"{XCAL}\"><a:vcalendar xmlns:a=\"\"><a:components/></a:vcalendar></icalendar>"
        )),
        "a namespace prefix is declared with an empty namespace name"
    );
    // An attribute with a prefix that no declaration binds, in its element or around it.
    for attributes in [" a:kind=\"x\"", " xmlns:b=\"urn:x\" a:kind=\"x\""] {
        assert_eq!(
            xml_error(&format!(
                "<icalendar xmlns=\"{XCAL}\"{attributes}><vcalendar/></icalendar>"
            )),
            UNDECLARED,
            "{attributes}"
        );
    }
    assert_eq!(
        xml_error(&format!(
            "<icalendar xmlns=\"{XCAL}\"><vcalendar xmlns:a=\"urn:x\"/><vcalendar a:kind=\"x\"/></icalendar>"
        )),
        UNDECLARED
    );
    // A declaration of the element itself binds the prefix, wherever it comes in the start tag;
    // one with the `xml` prefix needs no declaration.
    assert_eq!(
        mime_dir(&format!(
            "<icalendar xmlns=\"{XCAL}\" a:kind=\"x\" xmlns:a=\"urn:y\" xml:lang=\"nl\"><vcalendar/></icalendar>"
        )),
        "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"
    );
}

#[test]
fn a_declaration_that_xml_forbids_is_refused() {
    const RESERVED: &str = "a namespace declaration binds a prefix that XML reserves";
    for declaration in [
        "xmlns:xml=\"urn:x\"",
        "xmlns:xmlns=\"urn:x\"",
        "xmlns:a=\"http://www.w3.org/XML/1998/namespace\"",
        "xmlns:a=\"http://www.w3.org/2000/xmlns/\"",
        // The names may be written with references: that does not change what they are.
        "xmlns:a=\"http://www.w3.org/XML/1998/&#110;amespace\"",
        "xmlns:xml=\"http://www.w3.org/XML/1998/&#110;amespace2\"",
    ] {
        assert_eq!(
            xml_error(&format!(
                "<icalendar xmlns=\"{XCAL}\" {declaration}><vcalendar/></icalendar>"
            )),
            RESERVED,
            "{declaration}"
        );
    }
    // Binding the `xml` prefix to its own namespace says nothing new.
    assert_eq!(
        mime_dir(&format!(
            "<icalendar xmlns=\"{XCAL}\" xmlns:xml=\"http://www.w3.org/XML/1998/namespac&#101;\">\
             <vcalendar xml:lang=\"nl\"/></icalendar>"
        )),
        "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"
    );
}

#[test]
fn at_most_256_namespace_declarations_are_in_scope() {
    let declared = |from: usize, count: usize| {
        (from..from + count)
            .map(|i| format!(" xmlns:p{i}=\"urn:x:{i}\""))
            .collect::<String>()
    };
    let limit = |declarations: &str| match read(declarations) {
        Err(VObjectError::LimitExceeded { limit, detail }) => format!("{limit}: {detail}"),
        Err(other) => format!("another error: {other}"),
        Ok(_) => "read".to_owned(),
    };
    const EXCEEDED: &str = "max_xml_namespace_declarations: XML namespace declarations in scope exceeded 256";
    // An element may have only `max_parameters_per_property + 8` attributes, 136 here, and its
    // declarations are among them. So the root holds the most it can, 136 with its default
    // namespace, and the element inside 119 more: 255 are in scope there.
    let root = format!("<icalendar xmlns=\"{XCAL}\"{}>", declared(1, 135));
    let inside = format!("<vcalendar{}>", declared(136, 119));
    assert_eq!(
        limit(&format!(
            "{root}{inside}<p1:x xmlns:p0=\"urn:x:0\"/></vcalendar></icalendar>"
        )),
        "read"
    );
    assert_eq!(
        limit(&format!(
            "{root}{inside}<p1:x xmlns:p0=\"urn:x:0\" xmlns:p1000=\"urn:x:1000\"/></vcalendar></icalendar>"
        )),
        EXCEEDED
    );
    // A declaration of the `xml` prefix adds none.
    assert_eq!(
        limit(&format!(
            "{root}{inside}<p1:x xmlns:xml=\"http://www.w3.org/XML/1998/namespace\"/></vcalendar></icalendar>"
        )),
        "read"
    );
    // An element that closes at once declares for itself only.
    assert_eq!(
        limit(&format!(
            "{root}{inside}<p1:x xmlns:p0=\"urn:x:0\"/><p1:x xmlns:p1000=\"urn:x:1000\"/></vcalendar></icalendar>"
        )),
        "read"
    );
    // 120 on the element inside is the most: 256.
    assert_eq!(
        limit(&format!(
            "{root}<vcalendar{}><p1:x/></vcalendar></icalendar>",
            declared(136, 120)
        )),
        "read"
    );
    // 121 is one too many.
    assert_eq!(
        limit(&format!(
            "{root}<vcalendar{}><p1:x/></vcalendar></icalendar>",
            declared(136, 121)
        )),
        EXCEEDED
    );
    // Declarations of a closed element are out of the way.
    assert_eq!(
        limit(&format!(
            "{root}{inside}</vcalendar><vcalendar{}><p1:x/></vcalendar></icalendar>",
            declared(136, 120)
        )),
        "read"
    );
}

/// A document whose namespace name is long: 4 MB, and 100,000 elements in that namespace. The name
/// is read once, where it is declared; the elements cost the same as in a short namespace, and
/// the document is read in under ten seconds.
#[test]
fn reading_time_does_not_depend_on_the_length_of_a_namespace_name() {
    let name = long_name(4 * 1024 * 1024);
    let xml = format!(
        "<icalendar xmlns=\"{XCAL}\" xmlns:p=\"{name}\"><vcalendar>{}</vcalendar></icalendar>",
        "<p:x/>".repeat(100_000)
    );
    assert!(xml.len() < 10 * 1024 * 1024, "{} bytes", xml.len());
    let start = Instant::now();
    assert!(read(&xml).is_ok());
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_secs(10), "the document took {elapsed:?}");
}

/// The time to read grows with the number of elements when each looks its namespace up through the
/// most declarations that may be in scope: four times the elements take less than sixteen times as
/// long.
#[test]
fn reading_time_grows_through_the_declarations_in_scope() {
    // 135 declarations next to its default namespace are the most the root may have, and 119 the
    // element inside: 255 are in scope, and `p1`, the first of them, is the last a lookup passes.
    let declared = |from: usize| {
        (from..from + 135)
            .map(|i| format!(" xmlns:p{i}=\"urn:x:{i}\""))
            .collect::<String>()
    };
    let more = (136..255)
        .map(|i| format!(" xmlns:p{i}=\"urn:x:{i}\""))
        .collect::<String>();
    let head = format!("<icalendar xmlns=\"{XCAL}\"{}><vcalendar{more}>", declared(1));
    let timed = |elements: usize| {
        let xml = format!("{head}{}</vcalendar></icalendar>", "<p1:x/>".repeat(elements));
        assert!(read(&xml).is_ok(), "the document is read");
    };
    timed(10_000);
    let small = best_of_three(|| timed(50_000));
    let large = best_of_three(|| timed(200_000));
    assert!(
        large.as_secs_f64() < 16.0 * small.as_secs_f64(),
        "four times the elements took {large:?} against {small:?}"
    );
}

/// A comment, an instruction or a CDATA section that never ends: 1,000,000 openings of each are
/// refused in under ten seconds.
#[test]
fn reading_time_when_a_construct_never_ends() {
    for opening in ["<!--", "<?p ", "<![CDATA["] {
        let xml = format!(
            "<icalendar xmlns=\"{XCAL}\"><vcalendar>{}",
            opening.repeat(1_000_000)
        );
        let start = Instant::now();
        assert!(read(&xml).is_err(), "{opening:?}: the document is refused");
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_secs(10),
            "{opening:?}: the document took {elapsed:?}"
        );
    }
}

/// Two prefixes bound to one namespace name of 4 MB, and on every element the attributes that the
/// limit allows, half in each namespace. The document is read in under ten seconds.
#[test]
fn reading_time_with_two_long_names_and_many_attributes() {
    let name = long_name(4 * 1024 * 1024);
    let attributes = (0..136)
        .map(|i| {
            if i % 2 == 0 {
                format!(" p:a{i}=\"v\"")
            } else {
                format!(" q:a{i}=\"v\"")
            }
        })
        .collect::<String>();
    let xml = format!(
        "<icalendar xmlns=\"{XCAL}\" xmlns:p=\"{name}\" xmlns:q=\"{name}\"><vcalendar>\
         <p:x{attributes}/><p:x{attributes}/><p:x{attributes}/></vcalendar></icalendar>"
    );
    assert!(xml.len() < 10 * 1024 * 1024, "{} bytes", xml.len());
    let start = Instant::now();
    assert!(read(&xml).is_ok());
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_secs(10), "the document took {elapsed:?}");
}

/// Elements with the most attributes the limit allows each, half of them with a prefix: four times
/// the elements take less than sixteen times as long.
#[test]
fn reading_time_grows_with_the_attributes_of_the_elements() {
    let attributes = (0..128)
        .map(|i| {
            if i % 2 == 0 {
                format!(" a{i}=\"v{i}\"")
            } else {
                format!(" p:b{i}=\"v{i}\"")
            }
        })
        .collect::<String>();
    let timed = |elements: usize| {
        let xml = format!(
            "<icalendar xmlns=\"{XCAL}\" xmlns:p=\"urn:x\"><vcalendar>{}</vcalendar></icalendar>",
            format!("<e{attributes}/>").repeat(elements)
        );
        assert!(read(&xml).is_ok(), "the document is read");
    };
    timed(100);
    let small = best_of_three(|| timed(500));
    let large = best_of_three(|| timed(2_000));
    assert!(
        large.as_secs_f64() < 16.0 * small.as_secs_f64(),
        "four times the elements took {large:?} against {small:?}"
    );
}
