#![no_main]

use jiff::tz::TimeZone;
use laravel_rust_vobject_core::{Limits, RRuleIterator};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(rrule) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(civil) = "2026-01-01T09:00:00".parse::<jiff::civil::DateTime>() else {
        return;
    };
    let Ok(start) = civil.to_zoned_datetime(TimeZone::UTC) else {
        return;
    };
    let mut limits = Limits::strict();
    limits.max_recurrences = 32;
    limits.max_rrule_steps = 512;
    if let Ok(mut it) = RRuleIterator::from_str(rrule, start, limits) {
        let mut count = 0usize;
        while it.valid() && count < 32 {
            let _ = it.current();
            if it.advance().is_err() {
                break;
            }
            count += 1;
        }
    }
});
