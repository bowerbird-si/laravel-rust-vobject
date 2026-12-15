//! Security bounds and option bitflags for parsing and validating untrusted VObject documents.

/// Resource bounds enforced while parsing and expanding untrusted calendar and contact data.
///
/// Replaces `sabre/vobject`'s global `Settings` statics with explicit, per-call immutable bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// Maximum total input bytes accepted by a parser (default: 10 MiB).
    pub max_input_bytes: usize,
    /// Maximum single raw line length in bytes before unfolding (default: 64 KiB).
    pub max_line_bytes: usize,
    /// Maximum unfolded property line length in bytes (default: 1 MiB).
    pub max_unfolded_property_bytes: usize,
    /// Maximum component nesting depth (default: 16).
    pub max_component_depth: usize,
    /// Maximum total components in a single document (default: 10,000).
    pub max_components: usize,
    /// Maximum total properties in a single document (default: 50,000).
    pub max_properties: usize,
    /// Maximum parameters on a single property (default: 128).
    pub max_parameters_per_property: usize,
    /// Maximum recurrence instances produced by `EventIterator` / `VCalendar::expand`
    /// (default: 3,500, matching `sabre/vobject` `Settings::$maxRecurrences`).
    pub max_recurrences: usize,
    /// Maximum internal search steps inside a single `RRuleIterator` advance to guard against
    /// unsatisfiable rules such as Feb 30 (default: 50,000).
    pub max_rrule_steps: usize,
    /// Minimum year accepted for default free-busy ranges and bounded expansion (default: 1900).
    pub min_year: i16,
    /// Maximum year accepted for default free-busy ranges and bounded expansion (default: 2100).
    pub max_year: i16,
    /// Maximum XML nesting depth (default: 64).
    pub max_xml_depth: usize,
    /// Maximum JSON nesting depth (default: 64).
    pub max_json_depth: usize,
    /// Maximum decoded byte size for a single `BINARY` property or `data:` URI (default: 1 MiB).
    pub max_binary_decoded_bytes: usize,
}

impl Limits {
    /// Returns the default resource bounds (`10 MiB` input, `3,500` recurrences).
    #[must_use]
    pub const fn default_limits() -> Self {
        Self {
            max_input_bytes: 10 * 1024 * 1024,
            max_line_bytes: 64 * 1024,
            max_unfolded_property_bytes: 1024 * 1024,
            max_component_depth: 16,
            max_components: 10_000,
            max_properties: 50_000,
            max_parameters_per_property: 128,
            max_recurrences: 3_500,
            max_rrule_steps: 50_000,
            min_year: 1900,
            max_year: 2100,
            max_xml_depth: 64,
            max_json_depth: 64,
            max_binary_decoded_bytes: 1024 * 1024,
        }
    }

    /// Returns stricter resource bounds intended for untrusted public uploads
    /// (`1 MiB` input, `1,000` components, `5,000` properties, `500` recurrences).
    #[must_use]
    pub const fn strict() -> Self {
        Self {
            max_input_bytes: 1024 * 1024,
            max_line_bytes: 16 * 1024,
            max_unfolded_property_bytes: 128 * 1024,
            max_component_depth: 8,
            max_components: 1_000,
            max_properties: 5_000,
            max_parameters_per_property: 64,
            max_recurrences: 500,
            max_rrule_steps: 10_000,
            min_year: 1970,
            max_year: 2100,
            max_xml_depth: 32,
            max_json_depth: 32,
            max_binary_decoded_bytes: 256 * 1024,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::default_limits()
    }
}

/// Parser options matching `Sabre\VObject\Reader::OPTION_*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReadOptions(u32);

impl ReadOptions {
    /// Strict parsing (no forgiving flags).
    pub const NONE: Self = Self(0);
    /// Allow extra characters (`_`, `/`, `\`) in property names and unindented quoted-printable
    /// continuations (matches `Reader::OPTION_FORGIVING = 1`).
    pub const FORGIVING: Self = Self(1);
    /// Skip lines that cannot be parsed instead of returning a parse error
    /// (matches `Reader::OPTION_IGNORE_INVALID_LINES = 2`).
    pub const IGNORE_INVALID_LINES: Self = Self(2);

    /// Constructs options from a raw PHP-compatible bitmask.
    #[must_use]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits & 0b11)
    }

    /// Returns the raw bitmask.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Combines two option sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns `true` if `flag` is enabled.
    #[must_use]
    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0
    }
}

/// Validation options matching `Sabre\VObject\Node::REPAIR`, `PROFILE_CARDDAV`, `PROFILE_CALDAV`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ValidateOptions(u32);

impl ValidateOptions {
    /// Validate without modifying the document.
    pub const NONE: Self = Self(0);
    /// Attempt to repair fixable problems in place (matches `Node::REPAIR = 1`).
    pub const REPAIR: Self = Self(1);
    /// Apply CardDAV-specific validation rules (matches `Node::PROFILE_CARDDAV = 2`).
    pub const PROFILE_CARDDAV: Self = Self(2);
    /// Apply CalDAV-specific validation rules (matches `Node::PROFILE_CALDAV = 4`).
    pub const PROFILE_CALDAV: Self = Self(4);

    /// Constructs validation options from a raw PHP-compatible bitmask.
    #[must_use]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits & 0b111)
    }

    /// Returns the raw bitmask.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Combines two option sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns `true` if `flag` is enabled.
    #[must_use]
    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0
    }
}
