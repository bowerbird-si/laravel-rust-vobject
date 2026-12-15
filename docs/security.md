# Security

Resource bounds, XML external entity protection, and upload hardening enforced when parsing untrusted `.ics`, `.vcf`, jCal/jCard, and xCal/xCard inputs.

## Untrusted input bounds (`Limits`)

Calendar invites and contact files are commonly exchanged between untrusted external senders. Every parser, splitter, recurrence iterator, and free-busy generator accepts a `Limits` struct and enforces all caps fail-closed before allocation or expansion grows unbounded.

| Field | `Limits::default_limits()` | `Limits::strict()` | Purpose |
| --- | --- | --- | --- |
| `max_input_bytes` | 10 MiB | 1 MiB | Maximum raw input byte length |
| `max_line_bytes` | 64 KiB | 16 KiB | Maximum single physical line length before unfolding |
| `max_unfolded_property_bytes` | 1 MiB | 128 KiB | Maximum unfolded property line size |
| `max_component_depth` | 16 | 8 | Maximum nested `BEGIN:` component depth |
| `max_components` | 10,000 | 1,000 | Maximum total components in a document |
| `max_properties` | 50,000 | 5,000 | Maximum total properties in a document |
| `max_parameters_per_property` | 128 | 64 | Maximum parameters on one property |
| `max_recurrences` | 3,500 | 500 | Maximum instances yielded by `EventIterator` / `VCalendar::expand` |
| `max_rrule_steps` | 50,000 | 10,000 | Maximum internal search steps per advance (stops unsatisfiable rules such as Feb 30) |
| `min_year` / `max_year` | 1900 / 2100 | 1970 / 2100 | Default year bounds for recurrence and free-busy queries |
| `max_xml_depth` / `max_json_depth` | 64 / 64 | 32 / 32 | Maximum nesting depth in xCal/xCard and jCal/jCard |
| `max_binary_decoded_bytes` | 1 MiB | 256 KiB | Maximum decoded size of a single base64 property or `data:` URI |

Use `Limits::strict()` (or a custom `Limits`) for any public upload or webhook endpoint:

```rust
use laravel_rust_vobject::{Charset, Limits, ReadOptions, Reader};

let doc = Reader::read_with_limits(untrusted_bytes, ReadOptions::NONE, Charset::Utf8, Limits::strict());
```

## XML (xCal / xCard) hardening

`Reader::read_xml` and `Reader::read_xml_with_limits` parse XML with `quick-xml` in pure Rust without external entity resolution:

- Any `<!DOCTYPE ...>` declaration is rejected immediately with `VObjectError::Xml`, preventing XXE and billion-laughs entity expansion.
- Element nesting depth is capped by `Limits::max_xml_depth`.
- Input byte length is checked against `Limits::max_input_bytes` before parsing.

## Laravel upload and response hardening

- **`VObjectRule`**: opens uploaded temporary files with `O_NOFOLLOW` on Unix, verifies the target is a regular file, reads at most `max_input_bytes + 1` bytes, strips `ValidateOptions::REPAIR` so invalid uploads are rejected rather than silently mutated, and returns fixed messages that never reflect raw uploaded bytes or internal paths.
- **HTTP downloads and mail attachments**: `validate_filename` rejects empty names, control characters (including `\r`, `\n`, and `\0`), `/`, `\`, `"`, and `;` to prevent header injection and path traversal in `Content-Disposition`.

## Fuzz testing and reporting vulnerabilities

Five `cargo-fuzz` targets under `fuzz/` (`fuzz_mimedir`, `fuzz_jcal`, `fuzz_xcal`, `fuzz_rrule`, and `fuzz_vcard_convert`) exercise untrusted parser, recurrence, and converter paths under `Limits::strict()`.

To report a security issue privately, follow [`SECURITY.md`](../SECURITY.md) or use GitHub private vulnerability reporting on the repository.
