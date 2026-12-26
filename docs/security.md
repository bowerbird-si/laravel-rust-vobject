# Security

Resource bounds, XML external entity protection, and upload hardening enforced when parsing untrusted `.ics`, `.vcf`, jCal/jCard, and xCal/xCard inputs.

## Untrusted input bounds (`Limits`)

Calendar invites and contact files are commonly exchanged between untrusted external senders. Every parser, splitter, vCard converter (`convert_with_limits`), recurrence iterator, free-busy generator, and iTIP broker accepts a `Limits` struct and enforces all caps fail-closed before allocation or expansion grows unbounded.

| Field | `Limits::default_limits()` | `Limits::strict()` | Purpose |
| --- | --- | --- | --- |
| `max_input_bytes` | 10 MiB | 1 MiB | Maximum raw input byte length and cumulative expanded output byte budget |
| `max_line_bytes` | 64 KiB | 16 KiB | Maximum single physical line length before unfolding |
| `max_unfolded_property_bytes` | 1 MiB | 128 KiB | Maximum unfolded property line size (including first physical line and foreign XML) |
| `max_component_depth` | 16 | 8 | Maximum nested `BEGIN:` component depth |
| `max_components` | 10,000 | 1,000 | Maximum total components in a document or generated iTIP messages |
| `max_properties` | 50,000 | 5,000 | Maximum total properties in a document or expanded output |
| `max_parameters_per_property` | 128 | 64 | Maximum raw parameter occurrences on one property |
| `max_recurrences` | 3,500 | 500 | Maximum instances yielded by `RRuleIterator`, `EventIterator`, and `Document::expand` |
| `max_rrule_steps` | 50,000 | 10,000 | Cumulative search-step budget across `advance`, `fast_forward`, and exception scans |
| `min_year` / `max_year` | 1900 / 2100 | 1970 / 2100 | Year bounds enforced across all recurrence frequencies and default free-busy ranges |
| `max_xml_depth` / `max_json_depth` | 64 / 64 | 32 / 32 | Maximum nesting depth in xCal/xCard and jCal/jCard (pre-scanned before JSON allocation) |
| `max_binary_decoded_bytes` | 1 MiB | 256 KiB | Maximum decoded size of a single base64 `BINARY` property or vCard `data:` URI |

Use `Limits::strict()` (or a custom `Limits`) for any public upload or webhook endpoint:

```rust
use laravel_rust_vobject::{Charset, Limits, ReadOptions, Reader};

let doc = Reader::read_single_strict(untrusted_bytes, ReadOptions::NONE, Charset::Utf8, Limits::strict());
```

## XML (xCal / xCard) hardening

`Reader::read_xml`, `Reader::read_xml_with_limits`, and `Reader::read_xml_strict` parse XML with `quick-xml` in pure Rust without external entity resolution:

- Any `<!DOCTYPE ...>` declaration or non-predefined entity reference is rejected immediately with `VObjectError::Xml`, preventing XXE and billion-laughs entity expansion while preserving the five standard XML predefined entities (`&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`) and numeric character references.
- A namespace name is resolved once, at its declaration, after its character references are decoded; an element refers to that declaration and never reads the name again.
- At most 256 namespace declarations are in scope at one time. A document with more is refused with `VObjectError::LimitExceeded` and the limit `max_xml_namespace_declarations`. This bound is fixed; it is not a field of `Limits`.
- The declarations of an element are among its attributes and count towards the attribute limit of an element, which is `max_parameters_per_property` plus 8 (136 by default, 72 under `Limits::strict()`).
- An element or an attribute whose namespace prefix is not declared, a prefix declared with an empty namespace name, and a declaration that XML forbids (`xml` bound to another namespace, `xmlns` bound, or a prefix or the default namespace bound to the namespace of `xml` or `xmlns`) are refused with `VObjectError::Xml`, as PHP's parser refuses them.
- Total XML elements, attributes per element, depth (`max_xml_depth`), and retained text bytes are bounded while consuming events.
- Multiple top-level XML roots, nested `<group>` elements, and reserved MimeDir property names (`BEGIN`/`END`) are rejected.

## Laravel upload and response hardening

- **`VObjectRule`**:
  - Validates the entire upload with strict single-document readers (`Reader::read_single_strict`, `Reader::read_json_strict`, `Reader::read_xml_strict`): requires explicit root `END:` termination, rejects trailing non-whitespace bytes, rejects multi-child XML wrappers, and rejects malformed base64 binary payloads.
  - On Unix targets, opens the uploaded temporary file with `O_NOFOLLOW | O_NONBLOCK` (preventing symlink traversal and FIFO blocking) and verifies descriptor metadata (`is_file()`). On non-Unix targets, checks `symlink_metadata` before opening and re-verifies descriptor metadata. This assumes the OS/framework upload temp directory is not writable by untrusted local users.
  - Caps reads at `max_input_bytes + 1`, strips `ValidateOptions::REPAIR` so invalid uploads are rejected rather than mutated, and returns fixed messages that never reflect raw uploaded bytes or internal paths.
- **HTTP downloads and mail attachments**: `validate_filename` rejects empty names, control characters (including `\r`, `\n`, and `\0`), `/`, `\`, `"`, and `;` to prevent header injection and path traversal in `Content-Disposition`.

## Fuzz testing and reporting vulnerabilities

Five `cargo-fuzz` targets under `fuzz/` (`fuzz_mimedir`, `fuzz_jcal`, `fuzz_xcal`, `fuzz_rrule`, and `fuzz_vcard_convert`) exercise untrusted MimeDir, JSON, XML, recurrence expansion, free-busy generation, and vCard conversion paths under `Limits::strict()`.

To report a security issue privately, follow [`SECURITY.md`](../SECURITY.md) or use GitHub private vulnerability reporting on the repository.
