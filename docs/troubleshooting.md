# Troubleshooting

Common parser, validation, timezone, recurrence, and upload errors in `laravel-rust-vobject` and how to resolve them.

## `VObjectError::Parse` on legacy `.ics` or `.vcf` exports

Strict mode (`ReadOptions::NONE`) rejects non-standard property names (such as `_` or `/` in vendor extensions) and malformed lines. If you must ingest exports from older mail or phone clients, pass `ReadOptions::FORGIVING` or combine it with `ReadOptions::IGNORE_INVALID_LINES`:

```rust
use laravel_rust_vobject::{Charset, ReadOptions, Reader};

let opts = ReadOptions::FORGIVING.union(ReadOptions::IGNORE_INVALID_LINES);
let doc = Reader::read(legacy_bytes, opts, Charset::Utf8)?;
```

## `VObjectError::LimitExceeded` or `VObjectError::MaxInstancesExceeded`

Default bounds reject files over 10 MiB, lines over 64 KiB, documents with more than 10,000 components or 50,000 properties, or recurrence expansions over 3,500 instances. In XML, more than 256 namespace declarations in scope at one time are refused too (`max_xml_namespace_declarations`); this bound is fixed, so declare namespaces on the outer elements and not again on each element inside.

- For legitimately large trusted calendars, construct a custom `Limits` value and pass it to `Reader::read_with_limits` or `Document::expand`.
- For infinite `RRULE`s without `COUNT` or `UNTIL`, always pass a bounded `(start, end)` window to `Document::expand` or stop iterating `RRuleIterator` after your window end.

## `VObjectError::Xml` on xCal / xCard input

`Reader::read_xml` rejects documents containing `<!DOCTYPE ...>` declarations, an element or an attribute whose namespace prefix is not declared, a prefix declared with an empty namespace name, a declaration that XML forbids (such as `xml` bound to another namespace), or a root element outside `urn:ietf:params:xml:ns:icalendar-2.0` (xCal) and `urn:ietf:params:xml:ns:vcard-4.0` (xCard). Strip `DOCTYPE` declarations at the sender or ensure the root element declares the RFC 6321 / RFC 6351 namespace and every prefix the document uses is declared. A namespace name may be written with character references: `icalendar&#45;2.0` is the namespace of xCal.

The `limit` field of `VObjectError::LimitExceeded` names the bound the way the fields of `Limits` are named. The one bound of XML that is not a field of `Limits` is `max_xml_namespace_declarations`.

## Timezone resolution falls back to UTC or fails

`TimeZoneUtil::get_timezone(tzid, vcalendar, fail_if_uncertain)` checks IANA identifiers, `GMT±HHMM`, bundled Windows/Exchange/Lotus timezone tables, and `VTIMEZONE` `X-LIC-LOCATION` / `X-MICROSOFT-CDO-TZID` properties.

- Pass `Some(&cal.root)` as `vcalendar` whenever resolving a `TZID` from a `VCALENDAR` so custom `VTIMEZONE` blocks are consulted.
- Pass `fail_if_uncertain = false` to fall back to UTC, or `true` to receive `VObjectError::InvalidArgument` for unknown identifiers.

## `VObjectRule` rejects a file that `Reader::read` accepted

`VObjectRule` runs `Document::validate` after parsing and rejects any finding at level 3 (`Error`) by default (for example, an empty `VCALENDAR` with no `VEVENT`/`VTODO`, or a `VCARD` missing `UID` under `ValidateOptions::PROFILE_CARDDAV`).

To inspect exact findings during debugging, call `doc.validate(ValidateOptions::NONE)` directly and log each `ValidationMessage`'s `level`, `node_name`, and `message`.

## `AdapterError::InvalidFilename` on download or mail attachment

Download and attachment filenames must be non-empty and cannot contain control characters, `/`, `\`, `"`, or `;`. Sanitize user-provided names (for example, taking only the basename and replacing disallowed characters) before passing them to `ical_download`, `vcard_download`, `ical_attachment`, or `vcard_attachment`.
