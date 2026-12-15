# Architecture and API Specification

`laravel-rust-vobject` is a two-crate Rust workspace porting `sabre/vobject` 5.0.0 (BSD-3-Clause)
with a framework-free core and a thin Laravel for Rust 0.3 adapter.

## Crates

### 1. `laravel-rust-vobject-core`

Framework-free crate (`edition = "2024"`, `rust-version = "1.99"`, `#![forbid(unsafe_code)]`,
`#![deny(missing_docs)]`, `license = "MIT AND BSD-3-Clause AND Unicode-DFS-2016"`).

Dependencies:
- `jiff = { version = "1", features = ["tzdb-bundle-always"] }` — IANA timezone database, zoned
  date-times, civil dates/times, DST transitions.
- `serde` + `serde_json` (`>= 1.0.157`) — jCal / jCard JSON parsing and serialization.
- `quick-xml` — pure-Rust XXE-free xCal / xCard XML parsing and serialization.
- `base64` — RFC 4648 base64 encoding/decoding for `BINARY` properties and `data:` URIs.
- `thiserror` — typed `#[non_exhaustive]` `VObjectError`.

Modules:
- `error`: `VObjectError` (`#[non_exhaustive]`) covering `Parse`, `Eof`, `InvalidData`, `LimitExceeded`,
  `MaxInstancesExceeded`, `NoInstances`, `ITip`, `SameOrganizerForAllComponents`, `Xml`, `Json`,
  `UnsupportedCharset`, `InvalidArgument`.
- `limits`: `Limits` struct (`Clone`, `Debug`, `PartialEq`, `Eq`, `Default`) and `ReadOptions` bitflags
  (`FORGIVING`, `IGNORE_INVALID_LINES`), `ValidateOptions` bitflags (`REPAIR`, `PROFILE_CARDDAV`,
  `PROFILE_CALDAV`).
- `model`:
  - `DocumentType` (`Unknown = 1`, `VCalendar10 = 2`, `ICalendar20 = 3`, `VCard21 = 4`, `VCard30 = 5`, `VCard40 = 6`).
  - `ValueType` (`Binary`, `Boolean`, `CalAddress`, `Date`, `DateTime`, `Duration`, `Float`, `Integer`,
    `Period`, `Recur`, `Text`, `FlatText`, `Time`, `Unknown`, `Uri`, `UtcOffset`, `VCardDate`,
    `VCardDateTime`, `VCardDateAndOrTime`, `VCardTimeStamp`, `VCardLanguageTag`, `VCardPhoneNumber`).
  - `Parameter`: `name`, `values: Vec<String>`, `no_name: bool`, `guess_parameter_name_by_value`,
    `value`, `parts`, `set_value`, `set_parts`, `add_value`, `has`, `serialize`, RFC 6868 encoding.
  - `Property`: `name`, `group: Option<String>`, `value_type: ValueType`, `values: PropertyValue`,
    `parameters: Vec<Parameter>` (insertion-ordered, case-insensitive lookup), `line_index`,
    `line_string`, typed accessors (`as_text`, `parts`, `raw_mime_dir_value`, `as_binary`, `as_datetimes`,
    `as_recur_parts`, `normalized_cal_address`, `has_time`, `is_floating`), `serialize`.
  - `Component`: `name`, `children: Vec<Child>` (preserving insertion order; `Child::Property` or
    `Child::Component`), `add_property`, `add_component`, `remove`, `remove_at`, `children`,
    `properties`, `components`, `select` (case-insensitive & group-aware: `EMAIL`, `ITEM1.EMAIL`,
    `.EMAIL`, `ITEM1.`), `serialize` (canonical order: `VERSION`, properties, `VTIMEZONE`, components).
  - `Document`: wraps root `Component` (`VCALENDAR` or `VCARD`), `new_vcalendar`, `new_vcard`,
    `document_type`, `create_component`, `create_property`, `validate`, `expand`, `convert` (vCard),
    `preferred`, `get_by_type`, `get_by_types`, `get_base_components`, `get_base_component`,
    `get_by_uid`, component time-range helpers (`is_in_time_range`, `is_free`,
    `effective_trigger_time`, `effective_start_end`).
- `parser`:
  - `mimedir`: linear-time line unfolder + property/parameter scanner + quoted-printable + charset
    decoding (`UTF-8`, `ISO-8859-1`, `Windows-1252`), `unescape_value`, strict `Limits` enforcement.
  - `json`: jCal and jCard parser (`read_json`) with depth & node-count limits.
  - `xml`: xCal and xCard parser (`read_xml`) using `quick-xml`, rejecting DOCTYPE/ENTITY, enforcing
    depth & node-count limits.
- `writer`:
  - `write` (MimeDir with 75-octet UTF-8-safe folding & vCard 2.1 QP),
  - `write_json` (jCal & jCard),
  - `write_xml` (xCal & xCard with 1-space indentation matching `sabre/xml`).
- `reader`: `Reader::read`, `Reader::read_with_limits`, `Reader::read_json`, `Reader::read_xml`.
- `datetime`: `DateTimeParser` (`parse_datetime`, `parse_date`, `parse_duration`,
  `parse_duration_as_string`, `parse`, `parse_vcard_datetime`, `parse_vcard_time`,
  `parse_vcard_date_and_or_time`, `Duration`, `VCardDateParts`, `VCardTimeParts`).
- `timezone`: `TimeZoneUtil` (`get_timezone`, `get_timezone_with_vcalendar`), bundled tables
  (Windows CLDR `windowszones`, Exchange, Lotus, PHP workaround/BC), `X-LIC-LOCATION`,
  `X-MICROSOFT-CDO-TZID` (including Sarajevo/Lisbon id 2), `GMT+/-HHMM`.
- `validate`: `ValidationMessage` (`level: u8` 1/2/3, `message: String`, `node_name: String`) and
  full validation + repair for `VCalendar`, `VCard`, all sub-components, `DateTime`, `DateAndOrTime`,
  `Recur`, `Text`, `Property`.
- `vcard_converter`: `VCardConverter::convert` (2.1/3.0/4.0 -> 3.0 or 4.0).
- `recur`: `RRuleIterator`, `RDateIterator`, `EventIterator`, `VCalendar::expand`, bounded by
  `Limits`.
- `freebusy`: `FreeBusyData`, `FreeBusyGenerator` (including `VAVAILABILITY`/`AVAILABLE`).
- `birthday`: `BirthdayCalendarGenerator`.
- `splitter`: `ICalendarSplitter`, `VCardSplitter`.
- `itip`: `Broker` (`process_message`, `parse_event`), `Message` (`schedule_status_code`).
- `util`: `is_utf8`, `convert_to_utf8`, `generate_uuid`, `validate_uuid`.

### 2. `laravel-rust-vobject`

Thin Laravel for Rust 0.3 adapter crate re-exporting `laravel_rust_vobject_core`:
- Validation rules for `laravel::http::UploadedFile` (and `String` payloads):
  - `VObjectRule` (configurable: accept iCalendar, vCard, or either; optional format `MimeDir`/`Json`/`Xml`;
    optional `ValidateOptions` e.g. `PROFILE_CALDAV`/`PROFILE_CARDDAV`; custom `Limits`; fail-closed
    on size/parse/validation errors).
  - Convenience constructors: `VObjectRule::icalendar()`, `VObjectRule::vcard()`, `VObjectRule::any()`.
- HTTP response helpers (`http` module):
  - `ical_response(&Document)` (`text/calendar; charset=utf-8`), `ical_download(&Document, filename)`
  - `vcard_response(&Document)` (`text/vcard; charset=utf-8`), `vcard_download(&Document, filename)`
  - `jcal_response(&Document)` (`application/calendar+json; charset=utf-8`)
  - `jcard_response(&Document)` (`application/vcard+json; charset=utf-8`)
  - `xcal_response(&Document)` (`application/calendar+xml; charset=utf-8`)
  - `xcard_response(&Document)` (`application/vcard+xml; charset=utf-8`)
  - Filename validation preventing header injection.
- Mail attachment helpers (`mail` module): `ical_attachment`, `vcard_attachment`.
- `DocumentLaravelExt` trait on `Document` for ergonomic `.to_ical_response()`, `.to_vcard_download(...)`, etc.
