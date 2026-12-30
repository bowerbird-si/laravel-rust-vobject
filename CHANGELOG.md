# Changelog

All notable changes to this package. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow the package standards'
versioning rules: while the version is `0.x`, a minor release may break, a patch never does.

## [Unreleased]

## [0.4.1] - 2026-12-29

### Changed

- xCal and xCard XML parsing now refuses elements with duplicate attributes (repeated attribute names, repeated `xmlns`/`xmlns:*` declarations, and two prefixes bound to the same namespace with the same local attribute name) with `VObjectError::Xml`, matching `sabre/vobject` 5.0.0; documents that were previously read are now refused (#12).

### Fixed

- Foreign-namespace `XML` properties in xCal and xCard documents now preserve prefixed attributes (as valid XML using `xml:*` and generated `nsN` prefixes) and child elements within the configured byte limits, matching `laravel-go-vobject` (#11).

## [0.4.0] - 2026-12-27

Requires `laravel-rust` 0.7 (was 0.5).

### Changed

- **Breaking:** requires `laravel-rust` 0.7 (was 0.5).

### Migration from 0.3
Update your dependencies in `Cargo.toml`.

```toml
[dependencies]
laravel-rust = "0.7"
laravel-rust-vobject = "0.4"
```

If you use only `laravel-rust-vobject-core`, update it to `"0.4"`. The core crate remains independent of Laravel.

## [0.3.1] - 2026-12-26

### Fixed

- xCal and xCard: a namespace name written with character references, such as `icalendar&#45;2.0`, is decoded before it is compared, as PHP's parser reads it. The port refused such a document, or read the elements of that namespace as `XML` properties instead of the properties they are.
- xCal and xCard: an element or an attribute whose namespace prefix is not declared, and a prefix declared with an empty namespace name, are refused with `VObjectError::Xml`. PHP's parser refuses both; the port read the document and turned those elements into `XML` properties.

### Changed

- xCal and xCard: at most 256 namespace declarations may be in scope at one time. A document with more is refused with `VObjectError::LimitExceeded` and the limit `max_xml_namespace_declarations`; before, any number was read. See [Security](docs/security.md).
- xCal and xCard: a declaration that XML forbids is refused with a fixed message that no longer repeats the document's text. The default namespace bound to the namespace of `xml` or `xmlns` is refused too, as PHP's parser refuses it; before, the port read the document.
- xCal and xCard: namespace names are resolved once per declaration.

## [0.3.0] - 2026-12-24

**Yanked.** For the adapter or the core crate, upgrade to 0.3.1 for stricter XML namespace handling.

Requires `laravel-rust` 0.5 (was 0.4).

### Changed

- **Breaking:** requires `laravel-rust` 0.5 (was 0.4).

### Added

- A Discord community badge, a "Questions and help" contact in the issue chooser and `SUPPORT.md`.

### Fixed

- The install lines and requirement lines in `README.md` and the getting-started guide name the current versions.

### Migration from 0.2

Update your dependencies in `Cargo.toml`.

Before:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-vobject = "0.2"
```

After:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-vobject = "0.3"
```

If you use only `laravel-rust-vobject-core`, update it to `"0.3"`. The core crate remains independent of Laravel.

## [0.2.1] - 2026-12-30

### Fixed

- Handle XML namespace declarations more strictly in xCal and xCard.

## [0.2.0] - 2026-12-17

**Yanked.** For the adapter or the core crate, upgrade to 0.2.1 for stricter XML namespace handling.

Requires `laravel-rust` 0.4 (was 0.3).

### Changed

- **Breaking:** requires `laravel-rust` 0.4 (was 0.3).
- Framework 0.4 compatibility: fix: migrate InputValue pattern matches to accessor methods.

### Migration from 0.1

Update your dependencies in `Cargo.toml`.

Before:

```toml
[dependencies]
laravel-rust = "0.3"
laravel-rust-vobject = "0.1"
```

After:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-vobject = "0.2"
```

If you use only `laravel-rust-vobject-core`, update it to `"0.2"`. The core crate remains independent of Laravel.

## [0.1.1] - 2026-12-30

### Fixed

- Handle XML namespace declarations more strictly.

## [0.1.0] - 2026-12-15

**Yanked.** For the adapter or the core crate, upgrade to 0.1.1 for stricter XML namespace handling.

### Added

- `laravel-rust-vobject-core`: framework-free Rust port of `sabre/vobject` 5.0.0:
  - RFC 5545 iCalendar (`.ics`) and RFC 6350 / RFC 2426 vCard (`.vcf`) MimeDir parser and serializer with 75-octet UTF-8 folding, RFC 6868 parameters, property groups, quoted-printable decoding, and UTF-8 / ISO-8859-1 / Windows-1252 charset support.
  - RFC 7265 jCal / RFC 7095 jCard JSON and RFC 6321 xCal / RFC 6351 xCard XML readers and writers (XXE- and `DOCTYPE`-free with XML predefined/numeric character reference support).
  - Document validation and in-place repair (`ValidateOptions::REPAIR`, `PROFILE_CALDAV`, `PROFILE_CARDDAV`), vCard 2.1/3.0/4.0 -> 3.0/4.0 conversion (`convert`, `convert_with_limits`), and vCard lookup helpers (`preferred`, `get_by_type`, `get_by_types`).
  - Date/time/duration parsing and IANA + bundled Windows/Exchange/Lotus timezone resolution (`TimeZoneUtil`).
  - Recurrence expansion (`RRuleIterator`, `RDateIterator`, `EventIterator`, `Document::expand`), time-range queries, `FreeBusyData` / `FreeBusyGenerator`, `BirthdayCalendarGenerator`, `ICalendarSplitter` / `VCardSplitter`, and `Broker` / `ITipMessage` scheduling.
  - Per-call `Limits` (`Limits::default_limits()`, `Limits::strict()`) and strict whole-input readers (`read_single_strict`, `read_json_strict`, `read_xml_strict`) for untrusted inputs.
- `laravel-rust-vobject`: Laravel for Rust 0.3 adapter with `VObjectRule` upload/string validation, `VObjectResponse`, RFC HTTP inline/download/JSON/XML response helpers, `ical_attachment` / `vcard_attachment` mail helpers, and `DocumentLaravelExt`.
- 102 PHP-generated conformance fixtures from `sabre/vobject` 5.0.0 on PHP 8.5, user documentation in `docs/`, and five `cargo-fuzz` targets under `fuzz/`.
