# Getting started

Install `laravel-rust-vobject` (or the framework-free core crate), parse an iCalendar or vCard document, validate it, expand recurrences, and return a Laravel HTTP response.

## Installation

Add `laravel-rust-vobject` to your Laravel for Rust project's `Cargo.toml`:

```toml
[dependencies]
laravel-rust-vobject = { git = "https://github.com/bowerbird-si/laravel-rust-vobject" }
```

If you do not use Laravel for Rust and only need the parser, validator, recurrence engine, and converters, depend on the framework-free core crate instead:

```toml
[dependencies]
laravel-rust-vobject-core = { git = "https://github.com/bowerbird-si/laravel-rust-vobject" }
```

`laravel-rust-vobject` requires Rust 1.99 or newer and `laravel-rust` 0.3.

## Parse, validate, and expand an iCalendar file

`Reader::read_with_limits` parses MimeDir bytes under explicit resource bounds. Call `Document::validate` to inspect RFC 5545 compliance, and `Document::expand` to materialize recurring events in a bounded window:

```rust
use laravel_rust_vobject::{
    AdapterError, Charset, DateTimeParser, DocumentLaravelExt, DocumentType, Limits, ReadOptions,
    Reader, ValidateOptions, Writer,
};

fn main() -> Result<(), AdapterError> {
    let ics = "\
BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//Example//VObject Quickstart//EN\r\n\
BEGIN:VEVENT\r\n\
UID:standup-2026-01\r\n\
DTSTAMP:20260101T000000Z\r\n\
DTSTART:20260105T090000Z\r\n\
DTEND:20260105T093000Z\r\n\
SUMMARY:Weekly Standup\r\n\
RRULE:FREQ=WEEKLY;COUNT=3\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

    let mut cal =
        Reader::read_with_limits(ics, ReadOptions::NONE, Charset::Utf8, Limits::strict())?;
    let warnings = cal.validate(ValidateOptions::NONE);
    assert!(warnings.is_empty());

    let start = DateTimeParser::parse_datetime("20260101T000000Z", None)?;
    let end = DateTimeParser::parse_datetime("20260201T000000Z", None)?;
    let expanded = cal.expand(&start, &end, None, Limits::strict())?;
    assert_eq!(expanded.root.select_components("VEVENT").len(), 3);

    let vcf = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Jane Van Placeholder\r\nN:Van Placeholder;Jane;;;\r\nTEL;TYPE=WORK:+1-555-0100\r\nEND:VCARD\r\n";
    let card = Reader::read(vcf, ReadOptions::NONE, Charset::Utf8)?;
    let card4 = card.convert(DocumentType::VCard40)?;
    let jcard = Writer::write_json(&card4)?;
    assert!(jcard.contains("\"vcard\""));

    let response = cal.to_download_response("standup.ics")?;
    assert_eq!(
        response.headers()["content-type"],
        "text/calendar; charset=utf-8"
    );
    Ok(())
}
```

## Choosing a parser format

| Input format | Reader function | Writer function |
| --- | --- | --- |
| iCalendar (`.ics`) / vCard (`.vcf`) | `Reader::read`, `Reader::read_with_limits` | `Writer::write` |
| jCal / jCard JSON (RFC 7265 / 7095) | `Reader::read_json`, `Reader::read_json_with_limits` | `Writer::write_json`, `Writer::to_json_value` |
| xCal / xCard XML (RFC 6321 / 6351) | `Reader::read_xml`, `Reader::read_xml_with_limits` | `Writer::write_xml` |

## Next steps

- See [Cookbook](cookbook.md) for upload validation, CalDAV/CardDAV repair, free-busy calculation, stream splitting, and iTIP scheduling.
- See [Security](security.md) before parsing untrusted `.ics`, `.vcf`, jCal, or xCal files from users.
- See [Migrating from PHP](migrating-from-php.md) if you are porting existing `sabre/vobject` code.
