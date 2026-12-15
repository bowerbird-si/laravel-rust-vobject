# Cookbook

Task-oriented recipes for validating uploaded `.ics` and `.vcf` files in Laravel, repairing documents, converting vCards, computing free-busy windows, splitting feeds, and handling iTIP invitations.

## Validate uploaded `.ics` and `.vcf` files in a Laravel handler

Use `VObjectRule::icalendar()` or `VObjectRule::vcard()` on `UploadedFile` or `String` fields. Combine `.strict()` with `ValidateOptions::PROFILE_CALDAV` or `ValidateOptions::PROFILE_CARDDAV` for CalDAV/CardDAV endpoints:

```rust
use laravel::http::UploadedFile;
use laravel::validation::Valid;
use laravel_rust_vobject::{VObjectRule, ValidateOptions};

#[laravel::input]
#[validate(anyone)]
struct UploadCalendar {
    #[validate(
        required,
        VObjectRule::icalendar()
            .strict()
            .with_validate_options(ValidateOptions::PROFILE_CALDAV)
    )]
    calendar: UploadedFile,
}

async fn store(Valid(form): Valid<UploadCalendar>) -> String {
    format!("accepted {}", form.calendar.client_name())
}
```

`VObjectRule` validates the entire upload as a single well-terminated document (rejecting missing `END:` terminators, trailing non-whitespace bytes, multi-child XML wrappers, and malformed base64 payloads), opens Unix uploads with `O_NOFOLLOW | O_NONBLOCK`, caps file size at `Limits::max_input_bytes`, blocks XML `DOCTYPE`/entity declarations, and never reflects raw file content into validation messages.

## Return inline, download, jCal, xCal, and mail attachment responses

`DocumentLaravelExt` adds response and mail helpers directly on `Document`, or you can call the free functions in `laravel_rust_vobject::http` and `laravel_rust_vobject::mail`:

```rust
use laravel::http::Response;
use laravel::mail::Message;
use laravel_rust_vobject::{
    AdapterError, Charset, DocumentLaravelExt, ReadOptions, Reader, ical_attachment,
};

fn export_calendar(ics: &str) -> Result<(Response, Message), AdapterError> {
    let doc = Reader::read(ics, ReadOptions::NONE, Charset::Utf8)?;
    let response = doc.to_download_response("schedule.ics")?;
    let message = Message::new()
        .subject("Updated schedule")
        .attach(ical_attachment(&doc, "schedule.ics")?);
    Ok((response, message))
}
```

Download and attachment filenames are validated to reject empty names, control characters, path separators (`/` and `\`), double quotes, and semicolons. Non-ASCII filenames emit both an ASCII fallback and an RFC 5987 `filename*=UTF-8''...` parameter.

## Repair broken calendars and contacts before storing

Pass `ValidateOptions::REPAIR` to fix missing `VERSION`, `PRODID`, `UID`, `DTSTAMP`, or `FN` properties and normalize malformed date values in place:

```rust
use laravel_rust_vobject::{Charset, ReadOptions, Reader, ValidateOptions, Writer};

fn normalize_card(raw: &str) -> Result<String, laravel_rust_vobject::VObjectError> {
    let mut card = Reader::read(raw, ReadOptions::FORGIVING, Charset::Utf8)?;
    let _messages = card.validate(ValidateOptions::REPAIR.union(ValidateOptions::PROFILE_CARDDAV));
    Ok(Writer::write(&card))
}
```

## Convert vCards (2.1/3.0/4.0 -> 3.0 or 4.0) and find preferred fields

vCard 2.1, 3.0, and 4.0 are supported as input versions; conversion targets are vCard 3.0 (`DocumentType::VCard30`) and vCard 4.0 (`DocumentType::VCard40`). Use `convert_with_limits` when converting untrusted contacts containing `data:` URIs:

```rust
use laravel_rust_vobject::{Charset, DocumentType, Limits, ReadOptions, Reader};

fn upgrade_and_lookup(vcf30: &str) -> Result<Option<String>, laravel_rust_vobject::VObjectError> {
    let card = Reader::read(vcf30, ReadOptions::NONE, Charset::Utf8)?;
    let card4 = card.convert_with_limits(DocumentType::VCard40, Limits::strict())?;
    Ok(card4.preferred("EMAIL").map(|p| p.value_string()))
}
```

## Generate a free-busy calendar across recurring events

```rust
use laravel_rust_vobject::{
    Charset, DateTimeParser, FreeBusyGenerator, Limits, ReadOptions, Reader, Writer,
};

fn compute_freebusy(ics: &str) -> Result<String, laravel_rust_vobject::VObjectError> {
    let cal = Reader::read(ics, ReadOptions::NONE, Charset::Utf8)?;
    let start = DateTimeParser::parse_datetime("20260101T000000Z", None)?;
    let end = DateTimeParser::parse_datetime("20260131T235959Z", None)?;

    let generator = FreeBusyGenerator::new(Some(start), Some(end), vec![cal], None, Limits::strict())?;
    let result = generator.get_result()?;
    Ok(Writer::write(&result))
}
```

## Split large multi-event calendars or multi-contact vCard files

```rust
use laravel_rust_vobject::{ICalendarSplitter, Limits, ReadOptions, VCardSplitter};

fn split_exports(
    ics_bytes: &[u8],
    vcf_bytes: &[u8],
) -> Result<(usize, usize), laravel_rust_vobject::VObjectError> {
    let mut ical_splitter = ICalendarSplitter::new(ics_bytes, ReadOptions::NONE, Limits::strict())?;
    let mut events = 0;
    while ical_splitter.next_document().is_some() {
        events += 1;
    }

    let mut vcard_splitter = VCardSplitter::new(vcf_bytes, ReadOptions::NONE, Limits::strict());
    let mut cards = 0;
    while vcard_splitter.next_document()?.is_some() {
        cards += 1;
    }

    Ok((events, cards))
}
```

## Generate and process iTIP meeting invites

```rust
use laravel_rust_vobject::{Broker, Charset, Limits, ReadOptions, Reader};

fn send_invite(ics: &str, organizer_uri: &str) -> Result<usize, laravel_rust_vobject::VObjectError> {
    let cal = Reader::read(ics, ReadOptions::NONE, Charset::Utf8)?;
    let broker = Broker::new().with_limits(Limits::strict());
    let messages = broker.parse_event(Some(&cal), &[organizer_uri], None)?;
    Ok(messages.len())
}
```
