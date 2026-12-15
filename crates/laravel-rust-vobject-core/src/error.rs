//! Typed errors for `laravel-rust-vobject-core`.

use thiserror::Error;

/// Error returned by parsing, validation, conversion, recurrence expansion, and iTIP operations.
///
/// Maps PHP exceptions from `sabre/vobject` (`ParseException`, `EofException`,
/// `InvalidDataException`, `Recur\MaxInstancesExceededException`, `Recur\NoInstancesException`,
/// `ITip\ITipException`, `ITip\SameOrganizerForAllComponentsException`) plus security resource
/// limit errors.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum VObjectError {
    /// Syntax or structural error while parsing a MimeDir, jCal/jCard, or xCal/xCard document.
    #[error("parse error: {0}")]
    Parse(String),

    /// Unexpected end of input stream (matches PHP `EofException`).
    #[error("end of input: {0}")]
    Eof(String),

    /// Semantically invalid property value, date/time, duration, or recurrence rule
    /// (matches PHP `InvalidDataException`).
    #[error("invalid data: {0}")]
    InvalidData(String),

    /// Input or expansion exceeded a configured [`crate::Limits`] bound.
    #[error("limit exceeded ({limit}): {detail}")]
    LimitExceeded {
        /// Name of the enforced resource bound.
        limit: &'static str,
        /// Human-readable description of the exceeded limit.
        detail: String,
    },

    /// Recurrence expansion exceeded `max_recurrences`
    /// (matches PHP `Recur\MaxInstancesExceededException`).
    #[error("maximum recurrence instances exceeded: {0}")]
    MaxInstancesExceeded(usize),

    /// Recurrence rule produced zero valid instances (matches PHP `Recur\NoInstancesException`).
    #[error("recurrence rule produced no instances: {0}")]
    NoInstances(String),

    /// iTIP scheduling error (matches PHP `ITip\ITipException`).
    #[error("iTIP error: {0}")]
    ITip(String),

    /// Multiple components in an iTIP calendar had different organizers
    /// (matches PHP `ITip\SameOrganizerForAllComponentsException`).
    #[error("every instance of the event must have the same organizer")]
    SameOrganizerForAllComponents,

    /// XML parsing or serialization error (matches PHP `Sabre\Xml\LibXMLException`).
    #[error("XML error: {0}")]
    Xml(String),

    /// JSON parsing or serialization error.
    #[error("JSON error: {0}")]
    Json(String),

    /// Unsupported character set declared on parser or vCard 2.1 property.
    #[error("unsupported charset: {0}")]
    UnsupportedCharset(String),

    /// Invalid argument passed to a public API (matches PHP `\InvalidArgumentException`).
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}
