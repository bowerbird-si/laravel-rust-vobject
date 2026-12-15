#![no_main]

use laravel_rust_vobject_core::{Charset, DocumentType, Limits, ReadOptions, Reader, Writer};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let limits = Limits::strict();
    if let Ok(doc) = Reader::read_with_limits(data, ReadOptions::NONE, Charset::Utf8, limits)
        && doc.is_vcard()
    {
        if let Ok(v3) = doc.convert(DocumentType::VCard30) {
            let _ = Writer::write(&v3);
        }
        if let Ok(v4) = doc.convert(DocumentType::VCard40) {
            let _ = Writer::write(&v4);
        }
    }
});
