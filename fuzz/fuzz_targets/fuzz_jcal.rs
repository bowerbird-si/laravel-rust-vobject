#![no_main]

use laravel_rust_vobject_core::{Limits, Reader, Writer};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data)
        && let Ok(doc) = Reader::read_json_with_limits(text, Limits::strict())
    {
        let _ = Writer::write(&doc);
        let _ = Writer::write_json(&doc);
    }
});
