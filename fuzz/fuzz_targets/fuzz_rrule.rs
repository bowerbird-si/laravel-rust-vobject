#![no_main]

use jiff::tz::TimeZone;
use laravel_rust_vobject_core::{
    Charset, DateTimeParser, FreeBusyGenerator, Limits, RRuleIterator, ReadOptions, Reader,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(rrule) = std::str::from_utf8(data) else {
        return;
    };
    let rrule = rrule.trim();
    if rrule.is_empty() || rrule.contains(['\r', '\n']) {
        return;
    }
    let Ok(civil) = "2026-01-01T09:00:00".parse::<jiff::civil::DateTime>() else {
        return;
    };
    let Ok(start) = civil.to_zoned_datetime(TimeZone::UTC) else {
        return;
    };
    let mut limits = Limits::strict();
    limits.max_recurrences = 32;
    limits.max_rrule_steps = 512;

    if let Ok(mut it) = RRuleIterator::from_str(rrule, start.clone(), limits) {
        let mut count = 0usize;
        while it.valid() && count < 32 {
            let _ = it.current();
            if it.advance().is_err() {
                break;
            }
            count += 1;
        }
    }

    // Also exercise Document::expand and FreeBusyGenerator on a calendar carrying this RRULE.
    let ics = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Fuzz//EN\r\nBEGIN:VEVENT\r\nUID:f@example.test\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:20260101T090000Z\r\nDTEND:20260101T100000Z\r\nRRULE:{rrule}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    if let Ok(doc) = Reader::read_with_limits(&ics, ReadOptions::NONE, Charset::Utf8, limits)
        && let Ok(end) = DateTimeParser::parse_datetime("20260301T000000Z", None)
    {
        let _ = doc.expand(&start, &end, None, limits);
        if let Ok(fb) = FreeBusyGenerator::new(Some(start), Some(end), vec![doc], None, limits) {
            let _ = fb.get_result();
        }
    }
});
