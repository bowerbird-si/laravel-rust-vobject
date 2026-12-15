//! Quickstart example demonstrating iCalendar parsing, validation, recurrence expansion,
//! vCard conversion, and Laravel HTTP download responses.

use laravel_rust_vobject::{
    AdapterError, Charset, DateTimeParser, DocumentLaravelExt, DocumentType, Limits, ReadOptions, Reader,
    ValidateOptions, Writer,
};

fn main() -> Result<(), AdapterError> {
    let ics = "\
BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//Example//VObject Quickstart//EN\r\n\
BEGIN:VEVENT\r\n\
UID:standup-1@example.test\r\n\
DTSTAMP:20260101T000000Z\r\n\
DTSTART:20260105T090000Z\r\n\
DTEND:20260105T093000Z\r\n\
SUMMARY:Weekly Standup\r\n\
RRULE:FREQ=WEEKLY;COUNT=3\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

    // Parse and validate under bounded limits.
    let mut cal = Reader::read_with_limits(ics, ReadOptions::NONE, Charset::Utf8, Limits::strict())?;
    let warnings = cal.validate(ValidateOptions::NONE);
    assert!(warnings.is_empty());

    // Expand recurring events in a bounded window.
    let start = DateTimeParser::parse_datetime("20260101T000000Z", None)?;
    let end = DateTimeParser::parse_datetime("20260201T000000Z", None)?;
    let expanded = cal.expand(&start, &end, None, Limits::strict())?;
    assert_eq!(expanded.root.select_components("VEVENT").len(), 3);

    // Convert a vCard 3.0 contact to vCard 4.0 and serialize to jCard JSON.
    let vcf = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Jane Van Placeholder\r\nN:Van Placeholder;Jane;;;\r\nEMAIL;TYPE=WORK:jane@example.test\r\nEND:VCARD\r\n";
    let card = Reader::read(vcf, ReadOptions::NONE, Charset::Utf8)?;
    let card4 = card.convert(DocumentType::VCard40)?;
    let jcard = Writer::write_json(&card4)?;
    assert!(jcard.contains("\"vcard\""));

    // Build a Laravel HTTP download response.
    let response = cal.to_download_response("standup.ics")?;
    assert_eq!(response.headers()["content-type"], "text/calendar; charset=utf-8");
    assert_eq!(
        response.headers()["content-disposition"],
        "attachment; filename=\"standup.ics\""
    );

    println!(
        "Expanded {} occurrences and built download response.",
        expanded.root.select_components("VEVENT").len()
    );
    Ok(())
}
