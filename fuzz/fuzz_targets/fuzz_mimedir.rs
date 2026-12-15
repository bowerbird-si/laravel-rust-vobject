#![no_main]

use laravel_rust_vobject_core::{Charset, Limits, ReadOptions, Reader, ValidateOptions, Writer};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let limits = Limits::strict();
    if let Ok(mut doc) = Reader::read_with_limits(data, ReadOptions::NONE, Charset::Utf8, limits) {
        let _ = Writer::write(&doc);
        let _ = Writer::write_json(&doc);
        let _ = Writer::write_xml(&doc);
        let _ = doc.validate(ValidateOptions::REPAIR);
    }
    let _ = Reader::read_with_limits(
        data,
        ReadOptions::FORGIVING.union(ReadOptions::IGNORE_INVALID_LINES),
        Charset::Utf8,
        limits,
    );
});
