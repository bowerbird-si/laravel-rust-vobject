//! Laravel validation rule for uploaded `.ics` / `.vcf` files and vObject string payloads.

use std::fs::OpenOptions;
use std::io::Read;
use std::path::Path;

use laravel::http::UploadedFile;
use laravel::validation::{Field, InputValue, Rule, RuleError, ValidationRule};
use laravel_rust_vobject_core::{Charset, Document, Limits, ReadOptions, Reader, ValidateOptions};

/// Expected vObject document kind for [`VObjectRule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum VObjectKind {
    /// Accept either an iCalendar (`VCALENDAR`) or a vCard (`VCARD`) document.
    #[default]
    Any,
    /// Accept only iCalendar (`VCALENDAR`) documents.
    ICalendar,
    /// Accept only vCard (`VCARD`) documents (versions 2.1, 3.0, or 4.0).
    VCard,
}

/// Wire format expected by [`VObjectRule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum VObjectFormat {
    /// Standard RFC 5545 / RFC 6350 MimeDir (`.ics` / `.vcf`).
    #[default]
    MimeDir,
    /// RFC 7265 jCal / RFC 7095 jCard JSON.
    Json,
    /// RFC 6321 xCal / RFC 6351 xCard XML.
    Xml,
}

/// Laravel validation rule that parses and validates uploaded `.ics` / `.vcf` files or inline
/// vObject strings under bounded resource [`Limits`].
///
/// Rejects malformed syntax, wrong document types, oversized uploads, symlinks or non-regular
/// upload paths, XML `DOCTYPE`/entity declarations, and validation errors (optionally warnings).
/// Raw input bytes and internal parser diagnostics are never reflected into the validation error
/// message.
///
/// ```
/// use laravel::validation::{Rule, Rules};
/// use laravel_rust_vobject::{Limits, VObjectRule, ValidateOptions};
///
/// let rules = Rules::new().field(
///     "calendar",
///     [
///         Rule::required(),
///         VObjectRule::icalendar()
///             .with_limits(Limits::strict())
///             .with_validate_options(ValidateOptions::PROFILE_CALDAV)
///             .into(),
///     ],
/// );
/// let _ = rules;
/// ```
#[derive(Debug, Clone)]
pub struct VObjectRule {
    kind: VObjectKind,
    format: VObjectFormat,
    limits: Limits,
    read_options: ReadOptions,
    validate_options: ValidateOptions,
    fail_on_warnings: bool,
    message: Option<String>,
}

impl Default for VObjectRule {
    fn default() -> Self {
        Self::new()
    }
}

impl VObjectRule {
    /// Creates a rule accepting either iCalendar or vCard MimeDir documents with default [`Limits`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            kind: VObjectKind::Any,
            format: VObjectFormat::MimeDir,
            limits: Limits::default_limits(),
            read_options: ReadOptions::NONE,
            validate_options: ValidateOptions::NONE,
            fail_on_warnings: false,
            message: None,
        }
    }

    /// Creates a rule accepting only iCalendar (`.ics`) documents.
    #[must_use]
    pub const fn icalendar() -> Self {
        Self {
            kind: VObjectKind::ICalendar,
            format: VObjectFormat::MimeDir,
            limits: Limits::default_limits(),
            read_options: ReadOptions::NONE,
            validate_options: ValidateOptions::NONE,
            fail_on_warnings: false,
            message: None,
        }
    }

    /// Creates a rule accepting only vCard (`.vcf`) documents.
    #[must_use]
    pub const fn vcard() -> Self {
        Self {
            kind: VObjectKind::VCard,
            format: VObjectFormat::MimeDir,
            limits: Limits::default_limits(),
            read_options: ReadOptions::NONE,
            validate_options: ValidateOptions::NONE,
            fail_on_warnings: false,
            message: None,
        }
    }

    /// Accepts either iCalendar or vCard documents.
    #[must_use]
    pub const fn any(mut self) -> Self {
        self.kind = VObjectKind::Any;
        self
    }

    /// Sets the expected wire format (MimeDir, jCal/jCard JSON, or xCal/xCard XML).
    #[must_use]
    pub const fn format(mut self, format: VObjectFormat) -> Self {
        self.format = format;
        self
    }

    /// Sets custom resource [`Limits`] for parsing and validation.
    #[must_use]
    pub const fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Applies [`Limits::strict`] for stricter bounds on untrusted public uploads.
    #[must_use]
    pub const fn strict(mut self) -> Self {
        self.limits = Limits::strict();
        self
    }

    /// Sets MimeDir [`ReadOptions`] (e.g. `ReadOptions::FORGIVING`).
    #[must_use]
    pub const fn with_read_options(mut self, options: ReadOptions) -> Self {
        self.read_options = options;
        self
    }

    /// Sets [`ValidateOptions`] (e.g. `ValidateOptions::PROFILE_CALDAV` or
    /// `ValidateOptions::PROFILE_CARDDAV`).
    ///
    /// Note: `ValidateOptions::REPAIR` is stripped during validation checks so that repairable
    /// errors are still reported unless the caller explicitly chooses otherwise.
    #[must_use]
    pub const fn with_validate_options(mut self, options: ValidateOptions) -> Self {
        self.validate_options = options;
        self
    }

    /// When `true`, validation warnings (`WarningLevel::Warning`) also reject the input in
    /// addition to `WarningLevel::Error`. Defaults to `false`.
    #[must_use]
    pub const fn fail_on_warnings(mut self, fail: bool) -> Self {
        self.fail_on_warnings = fail;
        self
    }

    /// Overrides the validation error message while keeping the [`VObjectRule`] type for chaining.
    #[must_use]
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Overrides the validation error message and converts this rule into a [`Rule`].
    #[must_use]
    pub fn message(self, message: impl Into<String>) -> Rule {
        Rule::custom(self).message(message)
    }

    fn default_message(&self) -> &'static str {
        match self.kind {
            VObjectKind::Any => "The :attribute field must be a valid iCalendar or vCard document.",
            VObjectKind::ICalendar => "The :attribute field must be a valid iCalendar document.",
            VObjectKind::VCard => "The :attribute field must be a valid vCard document.",
        }
    }

    fn validate_bytes(&self, bytes: &[u8]) -> bool {
        if bytes.len() > self.limits.max_input_bytes {
            return false;
        }
        let doc = match self.parse_bytes(bytes) {
            Ok(doc) => doc,
            Err(_) => return false,
        };
        self.validate_document(doc)
    }

    fn parse_bytes(&self, bytes: &[u8]) -> Result<Document, laravel_rust_vobject_core::VObjectError> {
        match self.format {
            VObjectFormat::MimeDir => {
                Reader::read_single_strict(bytes, self.read_options, Charset::Utf8, self.limits)
            }
            VObjectFormat::Json => {
                let s = std::str::from_utf8(bytes)
                    .map_err(|err| laravel_rust_vobject_core::VObjectError::Parse(err.to_string()))?;
                Reader::read_json_strict(s, self.limits)
            }
            VObjectFormat::Xml => {
                let s = std::str::from_utf8(bytes)
                    .map_err(|err| laravel_rust_vobject_core::VObjectError::Parse(err.to_string()))?;
                Reader::read_xml_strict(s, self.limits)
            }
        }
    }

    fn validate_document(&self, mut doc: Document) -> bool {
        let kind_ok = match self.kind {
            VObjectKind::Any => doc.is_vcalendar() || doc.is_vcard(),
            VObjectKind::ICalendar => doc.is_vcalendar(),
            VObjectKind::VCard => doc.is_vcard(),
        };
        if !kind_ok {
            return false;
        }

        // Strip REPAIR when checking validity so invalid uploads are rejected rather than
        // silently mutated into passing.
        let opts = ValidateOptions::from_bits(self.validate_options.bits() & !ValidateOptions::REPAIR.bits());
        let messages = doc.validate(opts);
        // ValidationMessage::level: 1 = repaired, 2 = warning, 3 = error.
        let min_failing_level: u8 = if self.fail_on_warnings { 2 } else { 3 };
        !messages.iter().any(|m| m.level >= min_failing_level)
    }

    fn validate_uploaded_file(&self, file: &UploadedFile) -> bool {
        if file.size() > self.limits.max_input_bytes as u64 {
            return false;
        }
        let Ok(bytes) = read_bounded_regular_file(file.path(), self.limits.max_input_bytes) else {
            return false;
        };
        self.validate_bytes(&bytes)
    }
}

impl From<VObjectRule> for Rule {
    fn from(rule: VObjectRule) -> Self {
        Self::custom(rule)
    }
}

impl ValidationRule for VObjectRule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let Some(value) = field.value else {
            return Ok(());
        };
        let message = self.message.as_deref().unwrap_or_else(|| self.default_message());

        match value {
            InputValue::File(file) => {
                if self.validate_uploaded_file(file) {
                    Ok(())
                } else {
                    Err(field.reject(message))
                }
            }
            InputValue::String(s) => {
                if self.validate_bytes(s.as_bytes()) {
                    Ok(())
                } else {
                    Err(field.reject(message))
                }
            }
            InputValue::Array(items) => {
                for item in items {
                    let ok = match item {
                        InputValue::File(file) => self.validate_uploaded_file(file),
                        InputValue::String(s) => self.validate_bytes(s.as_bytes()),
                        _ => false,
                    };
                    if !ok {
                        return Err(field.reject(message));
                    }
                }
                Ok(())
            }
            _ => Err(field.reject(message)),
        }
    }
}

/// Reads a regular file up to `max_bytes` without following symlinks and without blocking on
/// special files such as FIFOs.
///
/// On Unix targets, opens the file with `O_NOFOLLOW | O_NONBLOCK` and validates descriptor
/// metadata (`File::metadata().file_type().is_file()`). On non-Unix targets, checks
/// `symlink_metadata` before opening and re-validates descriptor metadata. Callers rely on the
/// framework's upload temporary directory not being writable by untrusted local users.
fn read_bounded_regular_file(path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    #[cfg(not(unix))]
    {
        let lmeta = std::fs::symlink_metadata(path)?;
        if lmeta.file_type().is_symlink() || !lmeta.file_type().is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "uploaded path is not a regular file",
            ));
        }
    }
    let mut open_opts = OpenOptions::new();
    open_opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = open_opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "uploaded path is not a regular file",
        ));
    }
    if meta.len() > max_bytes as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "uploaded file exceeds max_input_bytes",
        ));
    }
    let cap = usize::try_from(meta.len()).unwrap_or(max_bytes).min(max_bytes);
    let mut buf = Vec::with_capacity(cap);
    let limit = (max_bytes as u64).saturating_add(1);
    file.take(limit).read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "uploaded file exceeds max_input_bytes",
        ));
    }
    Ok(buf)
}

#[cfg(all(test, unix))]
#[allow(clippy::expect_used)]
mod tests {
    use super::read_bounded_regular_file;

    #[test]
    fn rejects_symlink_and_oversized_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("real.ics");
        std::fs::write(&target, b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n").expect("write");
        let link = dir.path().join("link.ics");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");

        assert!(read_bounded_regular_file(&link, 1024).is_err());
        assert!(read_bounded_regular_file(&target, 1024).is_ok());
        assert!(read_bounded_regular_file(&target, 8).is_err());
    }
}
