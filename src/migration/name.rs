//! The exact file-name grammar edda owns (Req 9, 21, 23, 24; A1, A3, A6, A13, A14).
//!
//! Every name is `{NNNN}_...sql` with a `%04` index, a `[a-z0-9_]+` slug and a
//! case-insensitive `.sql` extension, so a folder scan and a generated file can never
//! disagree about what a name means. `transition` and `finalize` are reserved second
//! tokens: a plain migration may not start its slug with them.

use crate::error::{Error, ErrorCode};

const INIT_MIGRATOR: &str = "init_migrator";
const TRANSITION: &str = "transition";
const FINALIZE: &str = "finalize";

const PATTERNS: &str = "one of `NNNN_init_migrator.sql`, `NNNN_slug.sql`, \
                        `NNNN_transition_YYYY_slug.sql` or `NNNN_finalize_YYYY_slug.sql`, \
                        where NNNN/YYYY are 4-digit indexes and slug is [a-z0-9_]+";
const INDEX_EXPECTED: &str = "`NNNN`, a 4-digit index from 0000 to 9999";
const BASE_EXPECTED: &str = "`YYYY`, a 4-digit base index after the keyword";
const SLUG_EXPECTED: &str = "`slug`, one or more `[a-z0-9_]` characters";
const TRANSITION_RULE: &str = "a transition index one greater than its base index, \
                               e.g. `0008_transition_0007_add_users.sql`";

/// What a file name denotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// `{NNNN}_init_migrator.sql`, the schema of the migrations table itself (A3).
    Migrator,
    /// `{NNNN}_{slug}.sql`.
    Migration,
    /// `{NNNN}_transition_{YYYY}_{slug}.sql` with `NNNN == YYYY + 1` (Req 14, 23; A1).
    Transition,
    /// `{NNNN}_finalize_{YYYY}_{slug}.sql` (Req 24; A14).
    Finalization,
}

/// A parsed migration file name.
///
/// The invariant for [`Kind::Transition`] and [`Kind::Finalization`] is that
/// `base_index` is `Some`; [`MigrationName::parse`] establishes it for every name it
/// accepts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MigrationName {
    pub index: u16,
    pub kind: Kind,
    /// `YYYY` for a transition or finalization, `None` otherwise.
    pub base_index: Option<u16>,
    pub slug: String,
}

/// A file name that does not match the grammar.
///
/// The message quotes the offending input, so callers can reuse it for either `E_IO`
/// (a name found while scanning) or `E_USAGE` (a name the user supplied).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid migration file name `{found}`: expected {expected}")]
pub struct NameError {
    pub expected: &'static str,
    pub found: String,
}

impl NameError {
    pub fn new(expected: &'static str, found: &str) -> Self {
        Self {
            expected,
            found: found.to_string(),
        }
    }

    /// Re-tags this failure with the code the caller's context requires.
    pub fn to_error(self, code: ErrorCode) -> Error {
        Error::new(code, self.to_string())
    }
}

impl MigrationName {
    /// Parses a bare file name (never a path): `MigrationName::parse("0007_add_users.sql")`.
    pub fn parse(file_name: &str) -> Result<Self, NameError> {
        let stem = sql_stem(file_name).ok_or_else(|| NameError::new(PATTERNS, file_name))?;
        let (digits, rest) = stem.split_once('_').unwrap_or((stem, ""));
        let index = parse_index(digits).ok_or_else(|| NameError::new(INDEX_EXPECTED, file_name))?;

        if rest == INIT_MIGRATOR {
            return Ok(Self {
                index,
                kind: Kind::Migrator,
                base_index: None,
                slug: rest.to_string(),
            });
        }
        let (keyword, tail) = rest.split_once('_').unwrap_or((rest, ""));
        match keyword {
            TRANSITION | FINALIZE => Self::parse_companion(file_name, index, keyword, tail),
            _ if is_slug(rest) => Ok(Self {
                index,
                kind: Kind::Migration,
                base_index: None,
                slug: rest.to_string(),
            }),
            _ => Err(NameError::new(SLUG_EXPECTED, file_name)),
        }
    }

    fn parse_companion(
        file_name: &str,
        index: u16,
        keyword: &str,
        tail: &str,
    ) -> Result<Self, NameError> {
        let (digits, slug) = tail.split_once('_').unwrap_or((tail, ""));
        let base_index =
            parse_index(digits).ok_or_else(|| NameError::new(BASE_EXPECTED, file_name))?;
        if !is_slug(slug) {
            return Err(NameError::new(SLUG_EXPECTED, file_name));
        }
        if keyword == TRANSITION && base_index + 1 != index {
            return Err(NameError::new(TRANSITION_RULE, file_name));
        }

        Ok(Self {
            index,
            kind: if keyword == TRANSITION {
                Kind::Transition
            } else {
                Kind::Finalization
            },
            base_index: Some(base_index),
            slug: slug.to_string(),
        })
    }

    /// The index a transition on `base` must carry (Req 14, Design 3.d). The 9999
    /// ceiling is checked where next_id is computed, not here.
    pub fn next_transition_index(base: u16) -> u16 {
        base + 1
    }

    /// The name without its extension.
    pub fn file_stem(&self) -> String {
        match self.kind {
            Kind::Migrator => format!("{:04}_{INIT_MIGRATOR}", self.index),
            Kind::Migration => format!("{:04}_{}", self.index, self.slug),
            Kind::Transition => format!(
                "{:04}_{TRANSITION}_{:04}_{}",
                self.index,
                self.base_index.unwrap_or_default(),
                self.slug
            ),
            Kind::Finalization => format!(
                "{:04}_{FINALIZE}_{:04}_{}",
                self.index,
                self.base_index.unwrap_or_default(),
                self.slug
            ),
        }
    }

    /// The name on disk, always with the lowercase `.sql` extension.
    pub fn file_name(&self) -> String {
        format!("{}.sql", self.file_stem())
    }
}

impl std::fmt::Display for MigrationName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.file_name())
    }
}

/// `true` when `file_name` ends in `.sql` regardless of case, and has a non-empty stem
/// so a bare `.sql` is not treated as a migration (A13, A21).
pub fn has_sql_extension(file_name: &str) -> bool {
    sql_stem(file_name).is_some()
}

/// The name stored in the migrations table: the file name lowercased, extension
/// included (A6, A13), so `0001_A.SQL` is stored as `0001_a.sql`. A name without a
/// `.sql` extension is lowercased unchanged.
pub fn stored_name(file_name: &str) -> String {
    match sql_stem(file_name) {
        Some(stem) => format!("{}.sql", stem.to_lowercase()),
        None => file_name.to_lowercase(),
    }
}

fn sql_stem(file_name: &str) -> Option<&str> {
    let (stem, ext) = file_name.rsplit_once('.')?;
    (!stem.is_empty() && ext.eq_ignore_ascii_case("sql")).then_some(stem)
}

fn parse_index(digits: &str) -> Option<u16> {
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn is_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::Kind::*;
    use super::{MigrationName, NameError};
    use crate::error::ErrorCode::{E_IO, E_USAGE};

    fn parse(name: &str) -> MigrationName {
        MigrationName::parse(name).unwrap_or_else(|err| panic!("{err}"))
    }

    fn name(index: u16, kind: super::Kind, base_index: Option<u16>, slug: &str) -> MigrationName {
        MigrationName {
            index,
            kind,
            base_index,
            slug: slug.to_string(),
        }
    }

    #[test]
    fn valid_names_parse_to_expected_fields() {
        let cases = [
            (
                "0000_init_migrator.sql",
                name(0, Migrator, None, "init_migrator"),
            ),
            ("0007_add_users.sql", name(7, Migration, None, "add_users")),
            (
                "0008_transition_0007_add_users.sql",
                name(8, Transition, Some(7), "add_users"),
            ),
            (
                "0012_finalize_0007_add_users.sql",
                name(12, Finalization, Some(7), "add_users"),
            ),
            ("9999_last_one.sql", name(9999, Migration, None, "last_one")),
        ];

        for (file_name, expected) in cases {
            assert_eq!(parse(file_name), expected, "parsing {file_name}");
        }
    }

    #[test]
    fn invalid_names_are_errors_that_quote_the_input() {
        let cases = [
            "0_thing.sql",
            "00007_thing.sql",
            "things.sql",
            "0001_Thing.sql",
            "0001-.sql",
            "0001_transition_0009_add.sql",
            "0001_transition_add.sql",
            "0001_init_migrator.SQLX",
            "0001_add_users.txt",
            "",
            ".sql",
        ];

        for file_name in cases {
            let err = MigrationName::parse(file_name)
                .err()
                .unwrap_or_else(|| panic!("{file_name:?} must not parse"));
            assert!(
                err.to_string().contains(&format!("`{file_name}`")),
                "{file_name:?} not quoted in `{err}`"
            );
            assert!(
                !err.expected.is_empty(),
                "{file_name:?} has no expected pattern"
            );
        }
    }

    #[test]
    fn valid_names_round_trip_through_file_name() {
        let cases = [
            "0000_init_migrator.sql",
            "0007_add_users.sql",
            "0008_transition_0007_add_users.sql",
            "0012_finalize_0007_add_users.sql",
            "9999_last_one.sql",
        ];

        for file_name in cases {
            let parsed = parse(file_name);
            assert_eq!(parsed.file_name(), file_name);
            assert_eq!(parsed.file_stem(), file_name.trim_end_matches(".sql"));
            assert_eq!(parsed.to_string(), file_name);
        }

        // The extension is case-insensitive, so a scanned `.SQL` renders lowercased.
        assert_eq!(
            parse("0008_transition_0007_add_users.SQL").file_name(),
            "0008_transition_0007_add_users.sql"
        );
    }

    #[test]
    fn transition_index_rule() {
        assert_eq!(MigrationName::next_transition_index(7), 8);
        assert!(MigrationName::parse("0009_transition_0007_x.sql").is_err());
        assert_eq!(parse("0008_transition_0007_x.sql").index, 8);
    }

    #[test]
    fn sql_extension_is_case_insensitive() {
        assert!(super::has_sql_extension("0001_A.sql"));
        assert!(!super::has_sql_extension("0001_a.md"));
        assert!(super::has_sql_extension("0001_a.SQL"));
        // A bare `.sql` has no stem, so it is not a migration file.
        assert!(!super::has_sql_extension(".sql"));
    }

    #[test]
    fn stored_name_keeps_a_lowercase_extension() {
        assert_eq!(
            super::stored_name("0001_add_users.sql"),
            "0001_add_users.sql"
        );
        assert_eq!(
            super::stored_name("0002_transition_0001_add_users.SQL"),
            "0002_transition_0001_add_users.sql"
        );
        assert_eq!(super::stored_name("0003_Mixed.Sql"), "0003_mixed.sql");
        assert_eq!(super::stored_name("notes.md"), "notes.md");
    }

    #[test]
    fn name_error_conversions_keep_the_message() {
        let build = |code| NameError::new(super::INDEX_EXPECTED, "0_thing.sql").to_error(code);

        for (code, err) in [(E_IO, build(E_IO)), (E_USAGE, build(E_USAGE))] {
            assert_eq!(err.code, code);
            assert_eq!(
                err.message,
                format!(
                    "invalid migration file name `0_thing.sql`: expected {}",
                    super::INDEX_EXPECTED
                )
            );
        }
    }

    #[test]
    fn companion_keywords_are_reserved() {
        assert!(MigrationName::parse("0001_transition.sql").is_err());
        assert!(MigrationName::parse("0001_finalize_x.sql").is_err());
        assert!(MigrationName::parse("0001_init_migrator_extra.sql").is_ok());
        assert_eq!(
            parse("0001_init_migrator_extra.sql").kind,
            Migration,
            "only the bare keyword means the migrator"
        );
    }
}
