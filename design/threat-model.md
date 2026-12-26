# Threat model

`laravel-rust-vobject` parses, validates, repairs, converts, and expands iCalendar (`.ics`), vCard
(`.vcf`), jCal/jCard (JSON), and xCal/xCard (XML) documents supplied by untrusted external users,
calendar invites, address book imports, and HTTP file uploads.

## Trust boundaries

1. **Untrusted document input -> Parsers (`MimeDir`, `Json`, `Xml`)**: arbitrary byte streams or
   strings may contain oversized lines, folded line bombs, deeply nested components, huge numbers of
   properties or parameters, invalid UTF-8, control characters, XML entity expansion payloads
   (billion laughs), or external DTD/XXE references.
2. **Untrusted recurrence rules -> Expansion (`RRuleIterator`, `EventIterator`, `VCalendar::expand`,
   `FreeBusyGenerator`, `ITip::Broker`)**: crafted `RRULE` values (such as high-frequency infinite
   rules, unsatisfiable `BY*` combinations like Feb 30, or extreme year ranges) can trigger
   CPU exhaustion or unbounded memory growth.
3. **Untrusted uploaded files -> Laravel adapter (`VObjectRule` and response helpers)**: multipart
   uploads may exceed size limits, supply wrong media types, contain malicious payloads, or supply
   crafted filenames containing CRLF, path separators, or header-injection characters.
4. **Parsed documents -> Serializers (`write`, `write_json`, `write_xml`)**: untrusted property
   names, parameters, values, or raw XML fragments must not cause panics, unbounded allocations, or
   header/line injection.

## Assets to protect

- Process availability (CPU time, stack depth, heap memory).
- Confidentiality of host files and internal network services (no XXE, no SSRF, no external entity
  or DTD fetches).
- Integrity of HTTP headers produced by download/inline response helpers.
- Panic-freedom across all library entry points (`#![forbid(unsafe_code)]`, no `unwrap`/`expect`).

## Controls enforced by this package

All limits are configured via `Limits` (with safe defaults enforced on every public entry point;
callers may tighten or raise them explicitly, never silently disable them globally):

| Limit | Default | Protects against |
| --- | --- | --- |
| `max_input_bytes` | 10 MiB (`10 * 1024 * 1024`) | Memory exhaustion from oversized uploads/streams |
| `max_line_bytes` | 64 KiB (`65_536`) | Single-line buffer exhaustion before unfolding |
| `max_unfolded_property_bytes` | 1 MiB (`1024 * 1024`) | Folded-line memory amplification (e.g. huge `PHOTO` or text bomb) |
| `max_component_depth` | 16 | Stack overflow / recursion DoS from nested `BEGIN:` or XML/JSON trees |
| `max_components` | 10,000 | Component-count memory/CPU exhaustion |
| `max_properties` | 50,000 | Property-count memory/CPU exhaustion |
| `max_parameters_per_property` | 128 | Parameter-count DoS / quadratic parameter lookup |
| `max_recurrences` | 3,500 (matches `sabre/vobject`) | Infinite or high-count recurrence expansion |
| `max_rrule_steps` | 50,000 | Unsatisfiable `RRULE` scan loops (e.g. `BYMONTH=2;BYMONTHDAY=30`) |
| `min_year` / `max_year` | 1900 / 2100 (matches `sabre/vobject` `Settings`) | Extreme date-range scanning and date arithmetic overflow |
| `max_xml_depth` | 64 | Deeply nested XML payloads |
| `max_json_depth` | 64 | Deeply nested JSON arrays/objects |
| `max_binary_decoded_bytes` | 1 MiB | Base64 binary decoding amplification |

Additional controls:

- **XXE and entity expansion prevention**: XML parsing uses `quick-xml` in pure Rust, which never
  resolves external entities, never fetches external DTDs or network resources, and rejects `<!DOCTYPE`
  / `<!ENTITY` declarations by default.
- **Bounded namespace lookups**: a namespace name is resolved once, at its declaration, and an
  element refers to that declaration. At most 256 namespace declarations are in scope at one time
  (a fixed bound, not a `Limits` field), and the declarations of an element count towards its
  attribute limit (`max_parameters_per_property` plus 8).
- **No external network I/O**: the core and adapter perform zero network requests (no URL fetching
  for `PHOTO;VALUE=URI`, `ATTACH`, `TZURL`, or XML namespaces).
- **No regex catastrophic backtracking**: MimeDir lexing, parameter parsing, date/time parsing, and
  RRULE parsing use linear-time hand-written scanners rather than backtracking regular expressions.
- **Header-safe filenames**: HTTP response helpers reject empty filenames, control characters
  (including `\r` and `\n`), quotes, semicolons, and path separators (`/` and `\`).
- **Fail-closed validation rule**: `VObjectRule` rejects unreadable files, oversized uploads, parse
  errors, and (when strict mode is enabled) level-3 validation errors.
- **Zero `unsafe` code**: `#![forbid(unsafe_code)]` across both crates.

## Residual risks for applications

Applications integrating this package still need to:

- Enforce HTTP body and upload size limits at the web server / framework layer before buffering files.
- Treat `URL`, `PHOTO`, `ATTACH`, and `CAL-ADDRESS` values from parsed documents as untrusted before
  rendering in HTML (apply output escaping and URL scheme allowlists such as `https:`/`mailto:`) or
  fetching remotely (apply SSRF protections).
- Enforce per-user rate limits on calendar import, free-busy calculation, and iTIP processing routes.
- When `XML` properties from xCard foreign namespaces are re-emitted into XML or HTML contexts,
  validate or sanitize them according to the consumer's XML/HTML security policy.

## Fuzzing

Fuzz targets under `fuzz/` exercise every parser and expansion path on arbitrary byte inputs:

- `fuzz_mimedir`: `Reader::read` (strict, forgiving, ignore-invalid-lines) + `validate` + `write`
- `fuzz_jcal`: `Reader::read_json` + `write_json`
- `fuzz_xcal`: `Reader::read_xml` + `write_xml`
- `fuzz_rrule`: `RRuleIterator` and `VCalendar::expand` with bounded limits
- `fuzz_vcard_convert`: vCard parsing + version conversion (3.0 / 4.0)

Each target asserts panic-freedom and bounded resource consumption under default `Limits`.
