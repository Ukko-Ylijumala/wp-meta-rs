// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
A comparable version type, kept next to the raw header string, and the
reader for core's `wp-includes/version.php` ([VersionPhp]).

`Version` orders the way PHP's `version_compare()` does, because that is
what WordPress itself uses for `Requires at least`, update checks and the
like: the string is canonicalised (`-`, `_`, `+` become `.`, a dot is
inserted at every digit/letter boundary), then compared part by part, a
numeric part numerically, a textual part by its special-form rank
(`dev < alpha < beta < RC < number < pl`). The one deliberate deviation
is a leading `v`, which is dropped (`v1.2` would otherwise sort below
every plain number).
*/

use std::cmp::Ordering;
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;
use serde::de::Error as DeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// `$wp_version = '6.5.2';` and friends: a string assignment in version.php.
static VERSION_PHP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\$(wp_version|wp_db_version|required_php_version|required_mysql_version|wp_local_package)\s*=\s*['"]?([^'";]*)['"]?\s*;"#)
        .expect("valid version.php regex")
});

/// How much of version.php is read: the assignments sit in the first lines.
pub const VERSION_PHP_READ_BYTES: usize = 4096;

/// What core says about itself in `wp-includes/version.php`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionPhp {
    /// `$wp_version` as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wp_version: Option<String>,
    /// `$wp_version` parsed, when it parses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Version>,
    /// `$wp_db_version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_version: Option<u64>,
    /// `$required_php_version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_php: Option<String>,
    /// `$required_mysql_version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_mysql: Option<String>,
    /// `$wp_local_package`: the locale of a localized build (`fi`, `de_DE`), which has files of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_package: Option<String>,
}

/// The rank of a textual version part, as PHP's `compare_special_version_forms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Rank {
    Unknown,
    Dev,
    Alpha,
    Beta,
    Rc,
    Number,
    Patch,
}

/// One canonical part of a version string.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Part {
    Num(u64),
    Tag(Rank),
}

/**
A parsed version. Equality and ordering use the canonical parts only, so
`1.0-beta` equals `1.0beta`, while `raw` keeps exactly what the header
said for display and for the JSON output.
*/
#[derive(Debug, Clone)]
pub struct Version {
    raw: String,
    parts: Vec<Part>,
}

impl Rank {
    fn of(word: &str) -> Self {
        match word {
            "dev" => Self::Dev,
            "alpha" | "a" => Self::Alpha,
            "beta" | "b" => Self::Beta,
            "rc" => Self::Rc,
            "pl" | "p" => Self::Patch,
            _ => Self::Unknown,
        }
    }
}

impl Part {
    fn rank(&self) -> Rank {
        match self {
            Self::Num(_) => Rank::Number,
            Self::Tag(r) => *r,
        }
    }
}

impl PartialOrd for Part {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Part {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

impl Version {
    /**
    Parse a version string. Returns [None] for a string without a single
    digit in it, which is not a version by any reading.
    */
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let body = match trimmed.strip_prefix(['v', 'V']) {
            Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit()) => rest,
            _ => trimmed,
        };
        let parts = canonical_parts(body);
        if !parts.iter().any(|p| matches!(p, Part::Num(_))) {
            return None;
        }
        Some(Self {
            raw: raw.to_string(),
            parts,
        })
    }

    /// The version string exactly as the header had it.
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// The leading numeric components, `6.5.2` -> `[6, 5, 2]`, stopping at the first tag.
    pub fn numbers(&self) -> Vec<u64> {
        self.parts
            .iter()
            .map_while(|p| match p {
                Part::Num(n) => Some(*n),
                Part::Tag(_) => None,
            })
            .collect()
    }

    /// The major component, when the version starts with a number.
    pub fn major(&self) -> Option<u64> {
        match self.parts.first() {
            Some(Part::Num(n)) => Some(*n),
            _ => None,
        }
    }
}

/**
Split a version string into canonical parts the way `php_canonicalize_version`
does: separators `.`, `-`, `_`, `+` all split, and so does every boundary
between a digit and a letter. Any other character is dropped.
*/
fn canonical_parts(s: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut word = String::new();
    let mut digits = String::new();

    let mut flush = |word: &mut String, digits: &mut String| {
        if !digits.is_empty() {
            parts.push(Part::Num(digits.parse().unwrap_or(u64::MAX)));
            digits.clear();
        }
        if !word.is_empty() {
            parts.push(Part::Tag(Rank::of(&word.to_ascii_lowercase())));
            word.clear();
        }
    };

    for c in s.chars() {
        if c.is_ascii_digit() {
            if !word.is_empty() {
                flush(&mut word, &mut digits);
            }
            digits.push(c);
        } else if c.is_ascii_alphabetic() {
            if !digits.is_empty() {
                flush(&mut word, &mut digits);
            }
            word.push(c);
        } else {
            flush(&mut word, &mut digits);
        }
    }
    flush(&mut word, &mut digits);
    parts
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    /**
    PHP's rules: compare part by part; when one side runs out, the longer
    side is greater if its next part is a number, otherwise its tag is
    compared against a number (so `1.0` > `1.0-beta` but `1.0` < `1.0.0`).
    */
    fn cmp(&self, other: &Self) -> Ordering {
        let mut a = self.parts.iter();
        let mut b = other.parts.iter();
        loop {
            match (a.next(), b.next()) {
                (Some(x), Some(y)) => match x.cmp(y) {
                    Ordering::Equal => continue,
                    ord => return ord,
                },
                (Some(x), None) => return longer_side(x),
                (None, Some(y)) => return longer_side(y).reverse(),
                (None, None) => return Ordering::Equal,
            }
        }
    }
}

/**
How the side with more parts compares, given its first extra part: a
number or a patch tag makes it greater, any pre-release tag makes it less.
*/
fn longer_side(extra: &Part) -> Ordering {
    match extra.rank().cmp(&Rank::Number) {
        Ordering::Equal => Ordering::Greater,
        ord => ord,
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.raw)
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).ok_or_else(|| D::Error::custom(format!("not a version: {raw:?}")))
    }
}

/* ===== version.php ===== */

impl VersionPhp {
    /**
    Read the assignments out of `wp-includes/version.php`. The buffer is the
    head of the file (see [VERSION_PHP_READ_BYTES]); non-UTF-8 bytes are
    replaced. Nothing found yields a default: a file that is there and
    says nothing, which is the caller's to tell from no file at all.
    */
    pub fn parse(head: &[u8]) -> Self {
        let text = String::from_utf8_lossy(head);
        let mut core = Self::default();
        for caps in VERSION_PHP_RE.captures_iter(&text) {
            let value = caps[2].trim().to_string();
            if value.is_empty() {
                continue;
            }
            match &caps[1] {
                "wp_version" if core.wp_version.is_none() => {
                    core.version = Version::parse(&value);
                    core.wp_version = Some(value);
                }
                "wp_db_version" if core.db_version.is_none() => {
                    core.db_version = value.parse().ok()
                }
                "required_php_version" if core.required_php.is_none() => {
                    core.required_php = Some(value)
                }
                "required_mysql_version" if core.required_mysql.is_none() => {
                    core.required_mysql = Some(value)
                }
                "wp_local_package" if core.local_package.is_none() => {
                    core.local_package = Some(value)
                }
                _ => {}
            }
        }
        core
    }
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap_or_else(|| panic!("{s:?} should parse"))
    }

    #[test]
    fn canonical_parts_split_like_php() {
        assert_eq!(canonical_parts("6.5.2"), vec![Part::Num(6), Part::Num(5), Part::Num(2)]);
        assert_eq!(
            canonical_parts("1.0RC1"),
            vec![
                Part::Num(1),
                Part::Num(0),
                Part::Tag(Rank::Rc),
                Part::Num(1)
            ]
        );
        assert_eq!(
            canonical_parts("2.0-beta.3"),
            vec![
                Part::Num(2),
                Part::Num(0),
                Part::Tag(Rank::Beta),
                Part::Num(3)
            ]
        );
        assert_eq!(
            canonical_parts("1_0+dev"),
            vec![Part::Num(1), Part::Num(0), Part::Tag(Rank::Dev)]
        );
    }

    #[test]
    fn ordering_follows_version_compare() {
        assert!(v("5.3") < v("5.3.1"));
        assert!(v("5.3.1") < v("5.10"));
        assert!(v("1.0") < v("1.0.0"), "PHP says 1.0 < 1.0.0");
        assert!(v("1.0-beta") < v("1.0"));
        assert!(v("1.0-alpha") < v("1.0-beta"));
        assert!(v("1.0-beta") < v("1.0-RC1"));
        assert!(v("1.0-RC1") < v("1.0-RC2"));
        assert!(v("1.0-RC2") < v("1.0"));
        assert!(v("1.0") < v("1.0-pl1"));
        assert!(v("1.0.dev") < v("1.0.alpha"));
        assert!(v("1.0-foo") < v("1.0-dev"), "unknown forms rank lowest");
        assert_eq!(v("1.0-beta"), v("1.0beta"));
        assert_eq!(v("1.0 "), v("1.0"));
    }

    #[test]
    fn leading_v_is_dropped() {
        assert_eq!(v("v1.2"), v("1.2"));
        assert_eq!(v("V1.2").raw(), "V1.2");
        assert!(v("version1").numbers().is_empty(), "'version' is a tag, not a prefix");
    }

    #[test]
    fn no_digits_is_not_a_version() {
        assert!(Version::parse("").is_none());
        assert!(Version::parse("latest").is_none());
        assert!(Version::parse("trunk").is_none());
        assert!(Version::parse(" - ").is_none());
    }

    #[test]
    fn accessors() {
        assert_eq!(v("6.5.2").numbers(), vec![6, 5, 2]);
        assert_eq!(v("6.5.2").major(), Some(6));
        assert_eq!(v("2.0-beta.3").numbers(), vec![2, 0]);
        assert_eq!(v("beta2").major(), None);
        assert_eq!(v("6.5.2").to_string(), "6.5.2");
    }

    #[test]
    fn serde_round_trip() {
        let json = serde_json::to_string(&v("6.5.2")).unwrap();
        assert_eq!(json, "\"6.5.2\"");
        let back: Version = serde_json::from_str(&json).unwrap();
        assert_eq!(back, v("6.5.2"));
        assert!(serde_json::from_str::<Version>("\"trunk\"").is_err());
    }

    #[test]
    fn version_php() {
        let head = b"<?php\n/**\n * WordPress Version\n */\n\n$wp_version = '6.5.2';\n\n$wp_db_version = 57155;\n\n$tinymce_version = '49110-20201110';\n\n$required_php_version = '7.0.0';\n\n$required_mysql_version = \"5.5.5\";\n";
        let core = VersionPhp::parse(head);
        assert_eq!(core.wp_version.as_deref(), Some("6.5.2"));
        assert_eq!(core.version, Some(v("6.5.2")));
        assert_eq!(core.db_version, Some(57155));
        assert_eq!(core.required_php.as_deref(), Some("7.0.0"));
        assert_eq!(core.required_mysql.as_deref(), Some("5.5.5"));
        assert_eq!(core.local_package, None);
        // a localized build names its locale, after the rest
        let finnish = VersionPhp::parse(b"$wp_version = '6.5.2';\n$wp_local_package = 'fi';\n");
        assert_eq!((finnish.wp_version.as_deref(), finnish.local_package.as_deref()), (Some("6.5.2"), Some("fi")));
    }

    #[test]
    fn version_php_first_assignment_wins_and_garbage_is_default() {
        let head = b"$wp_version = '6.4';\n$wp_version = '6.5';\n";
        assert_eq!(VersionPhp::parse(head).wp_version.as_deref(), Some("6.4"));
        let core = VersionPhp::parse(b"<?php echo 'nothing here';");
        assert!(core.wp_version.is_none() && core.db_version.is_none());
        let core = VersionPhp::parse(b"$wp_version = '6.5\xff';");
        assert_eq!(core.wp_version.as_deref(), Some("6.5\u{fffd}"));
    }
}
