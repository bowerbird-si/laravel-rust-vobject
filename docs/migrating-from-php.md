# Migrating from PHP

Side-by-side mapping from PHP `sabre/vobject` 5.0.0 classes and methods to `laravel-rust-vobject`, plus every deliberate difference documented in `parity.toml`.

## API mapping

| PHP `sabre/vobject` 5.0.0 | Rust `laravel-rust-vobject` |
| --- | --- |
| `Reader::read($data, $options, $charset)` | `Reader::read(input, options, charset)` / `Reader::read_with_limits(...)` / `Reader::read_single_strict(...)` |
| `Reader::readJson($data, $options)` | `Reader::read_json(input)` / `Reader::read_json_with_limits(...)` / `Reader::read_json_strict(...)` |
| `Reader::readXML($data, $options)` | `Reader::read_xml(input)` / `Reader::read_xml_with_limits(...)` / `Reader::read_xml_strict(...)` |
| `Writer::write($doc)` | `Writer::write(&doc)` |
| `Writer::writeJson($doc)` | `Writer::write_json(&doc)` / `Writer::to_json_value(&doc)` |
| `Writer::writeXml($doc)` | `Writer::write_xml(&doc)` |
| `$doc->validate($options)` | `doc.validate(ValidateOptions::...)` |
| `$vcard->convert(Document::VCARD40)` (2.1/3.0/4.0 -> 3.0 or 4.0) | `card.convert(DocumentType::VCard40)` / `card.convert_with_limits(...)` |
| `$vcard->preferred('EMAIL')` | `card.preferred("EMAIL")` |
| `$vcard->getByType('TEL', 'WORK')` | `card.get_by_type("TEL", "WORK")` |
| `$vcal->expand($start, $end, $tz)` | `cal.expand(&start, &end, tz, limits)` |
| `new RRuleIterator($rrule, $start)` | `RRuleIterator::from_str(rrule, start, limits)` |
| `new RDateIterator($rdates, $start)` | `RDateIterator::new(rdates, start)` |
| `new EventIterator($vcal, $uid, $tz)` | `EventIterator::from_calendar(&cal, uid, tz, limits)` |
| `DateTimeParser::parse($dt, $tz)` | `DateTimeParser::parse(dt, tz)` |
| `TimeZoneUtil::getTimeZone($tzid, $vcal, $fail)` | `TimeZoneUtil::get_timezone(tzid, vcal, fail)` |
| `new FreeBusyGenerator($start, $end, $objs, $tz)` | `FreeBusyGenerator::new(start, end, objs, tz, limits)` |
| `new BirthdayCalendarGenerator($objs)` | `BirthdayCalendarGenerator::new(cards)` |
| `new Splitter\ICalendar($input)` / `Splitter\VCard` | `ICalendarSplitter::new(...)` (`next_document`) / `VCardSplitter::new(...)` (`next_document`) |
| `new ITip\Broker()` (`parseEvent`, `processMessage`) | `Broker::new().with_limits(limits)` (`parse_event`, `process_message`) |

## Deliberate differences from PHP

Five PHP- or CLI-specific surfaces are intentionally different in Rust and are recorded as `diverged` in `parity.toml`:

1. **No `bin/vobject` CLI executable (`Sabre\VObject\Cli`)**: this package ships Rust library crates (`laravel-rust-vobject-core` and `laravel-rust-vobject`). All underlying validate, repair, convert, and format operations are exposed through the library API.
2. **No PHPUnit assertion trait (`Sabre\VObject\PHPUnitAssertions`)**: Rust tests compare serialized output or `Document` values directly with standard `assert_eq!`.
3. **Explicit typed tree methods instead of PHP magic access**: PHP's `__get`, `__set`, `__isset`, `__unset`, `ArrayAccess`, `ElementList`, and manual cycle-breaking (`Node::destroy()`) are replaced by owned Rust values and explicit methods (`first_property`, `first_component`, `select`, `set_property`, `add_property`, `remove`, `param`, `set_param`).
4. **Per-call `Limits` and deterministic UTC fallback instead of global mutable state**: PHP's `Settings::$minDate`, `Settings::$maxDate`, `Settings::$maxRecurrences`, custom static `TimeZoneUtil` finder/guesser registries, and PHP's process-global default timezone fallback are replaced by explicit per-call `Limits` structs and a deterministic UTC fallback when `fail_if_uncertain` is `false`.
5. **Bounded byte/string readers instead of PHP streams and pre-decoded arrays**: Rust `Reader` accepts bounded `&[u8]` / `&str` inputs with explicit `Limits` (plus `read_single_strict`, `read_json_strict`, and `read_xml_strict` for whole-upload validation) rather than PHP stream resources, pre-decoded JSON arrays, or `$options` flags on `readJson`/`readXML`.

## Error handling

PHP exceptions (`ParseException`, `InvalidDataException`, `EofException`, `MaxInstancesExceededException`, `NoInstancesException`, `ITipException`, `InvalidArgumentException`) map to variants on `VObjectError`, which is marked `#[non_exhaustive]`.
