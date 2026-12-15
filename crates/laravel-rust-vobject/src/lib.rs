//! Rust port of sabre/vobject: iCalendar, vCard, jCal/jCard, and xCal/xCard parsing, validation, and recurrence expansion.
//!
//! Upstream: <https://github.com/sabre-io/vobject>
//!
//! ```
//! assert_eq!(laravel_rust_vobject::version(), env!("CARGO_PKG_VERSION"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// The version of this crate.
///
/// ```
/// assert!(!laravel_rust_vobject::version().is_empty());
/// ```
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}
