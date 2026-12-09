//! The leading comment block of a migration file (Req 43; Design 3.f, 3.g).
//!
//! A directive is only honoured inside the run of `--` and blank lines at the top of
//! the file; an `-- edda:` line after the first statement is an ordinary SQL comment.
//! An unrecognised directive is an `E_USAGE` failure rather than something to ignore,
//! because a typo would otherwise silently change how the migration runs.

use crate::error::{Error, ErrorCode, Result};

const MIGRATION_NUMBER_KEY: &str = "migration number:";
const EDDA_KEY: &str = "edda";
const NO_TRANSACTION: &str = "no-transaction";

/// A `-- edda:` directive declared by a migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Directive {
    /// Run the migration in autocommit, statement by statement (Req 43).
    NoTransaction,
}

impl Directive {
    /// The directive as it is written in a migration header.
    pub fn as_str(self) -> &'static str {
        match self {
            Directive::NoTransaction => NO_TRANSACTION,
        }
    }
}

/// What a migration's leading comment block declares.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Header {
    /// The `NNNN` of a `-- Migration number: NNNN` line, when the block has one.
    pub migration_number: Option<u16>,
    /// The directives named in the block, deduplicated in the order first seen.
    pub directives: Vec<Directive>,
}

impl Header {
    /// Parses the leading comment block of `sql`, which came from `file_name`.
    ///
    /// `file_name` appears in the message of the `E_USAGE` error raised for an
    /// unrecognised directive.
    pub fn parse(sql: &str, file_name: &str) -> Result<Header> {
        let mut header = Header::default();

        for (line_no, body) in leading_comments(sql) {
            let Some(body) = comment_body(body) else {
                continue;
            };
            if let Some(value) = edda_directive(body) {
                if Directive::NoTransaction
                    .as_str()
                    .eq_ignore_ascii_case(value)
                {
                    if !header.directives.contains(&Directive::NoTransaction) {
                        header.directives.push(Directive::NoTransaction);
                    }
                } else {
                    return Err(unknown_directive(file_name, line_no, value));
                }
            } else if let Some(number) = migration_number(body) {
                header.migration_number.get_or_insert(number);
            }
        }

        Ok(header)
    }

    pub fn no_transaction(&self) -> bool {
        self.directives.contains(&Directive::NoTransaction)
    }
}

fn unknown_directive(file_name: &str, line_no: usize, found: &str) -> Error {
    Error::with_hint(
        ErrorCode::E_USAGE,
        format!("unknown `-- edda:` directive `{found}` in `{file_name}` line {line_no}"),
        format!("known directives: `{}`", Directive::NoTransaction.as_str()),
    )
}

/// The `--` lines of the leading comment block, with the 1-based line number of each.
fn leading_comments(sql: &str) -> impl Iterator<Item = (usize, &str)> {
    sql.lines()
        .enumerate()
        .take_while(|(_, line)| is_comment(line) || line.trim().is_empty())
        .map(|(idx, line)| (idx + 1, line))
}

fn is_comment(line: &str) -> bool {
    line.trim_start().starts_with("--")
}

/// The text of a comment line without its `--` marker and surrounding whitespace.
fn comment_body(line: &str) -> Option<&str> {
    line.trim().strip_prefix("--").map(str::trim)
}

/// The value of an `-- edda: <value>` line, matched as `^--\s*edda\s*:`.
fn edda_directive(body: &str) -> Option<&str> {
    let rest = strip_prefix_ignore_ascii_case(body, EDDA_KEY)?;
    let value = rest.trim_start();
    value.strip_prefix(':').map(str::trim)
}

/// The `NNNN` of a `-- Migration number: NNNN` line; trailing text such as the
/// generation timestamp is ignored.
fn migration_number(body: &str) -> Option<u16> {
    let rest = strip_prefix_ignore_ascii_case(body, MIGRATION_NUMBER_KEY)?;
    let digits = rest.split_whitespace().next()?;
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn strip_prefix_ignore_ascii_case<'a>(haystack: &'a str, prefix: &str) -> Option<&'a str> {
    // `get` instead of `split_at`: a non-ASCII comment must not panic on a byte offset.
    let head = haystack.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &haystack[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::{Directive, Header};
    use crate::error::ErrorCode::E_USAGE;

    const FILE: &str = "0001_x.sql";
    const STAMP: &str = "2023-08-26T21:39:45.337Z";

    fn parse(sql: &str) -> Header {
        Header::parse(sql, FILE).unwrap_or_else(|err| panic!("{err}"))
    }

    #[test]
    fn parses_spec_header() {
        let header = parse(&format!(
            "-- Migration number: 0000        {STAMP}\n\nCREATE TABLE t (id INTEGER);\n"
        ));

        assert_eq!(header.migration_number, Some(0));
        assert!(header.directives.is_empty());
        assert!(!header.no_transaction());
    }

    #[test]
    fn detects_no_transaction() {
        let sql = &format!(
            "-- Migration number: 0001        {STAMP}\n-- edda: no-transaction\n\n\
             ALTER TABLE t ADD COLUMN c TEXT;\n"
        );

        let header = parse(sql);

        assert!(header.no_transaction());
        assert_eq!(header.directives, [Directive::NoTransaction]);
        assert_eq!(header.migration_number, Some(1));
    }

    #[test]
    fn directive_is_case_insensitive() {
        let header = parse("-- EDDA: NO-TRANSACTION\n\nSELECT 1;\n");

        assert!(header.no_transaction());
        assert_eq!(header.directives, [Directive::NoTransaction]);
    }

    #[test]
    fn duplicate_directives_collapse() {
        let header = parse("-- edda: no-transaction\n-- edda: no-transaction\n\nSELECT 1;\n");

        assert_eq!(header.directives.len(), 1);
    }

    #[test]
    fn directive_after_first_statement_is_ignored() {
        let header = Header::parse("SELECT 1;\n-- edda: no-transaction\n", FILE)
            .expect("a directive after the first statement is a plain comment");

        assert!(!header.no_transaction());
        assert!(header.directives.is_empty());
    }

    #[test]
    fn unknown_directive_is_usage_error() {
        let err = Header::parse(
            &format!(
                "-- Migration number: 0001        {STAMP}\n-- edda: no-trasaction\n\nSELECT 1;\n"
            ),
            FILE,
        )
        .expect_err("a typo in a directive must not be ignored");

        assert_eq!(err.code, E_USAGE);
        assert_eq!(err.code.as_i32(), 2);
        assert!(err.message.contains(FILE), "message: {}", err.message);
        assert!(
            err.message.contains("no-trasaction"),
            "message: {}",
            err.message
        );
    }

    #[test]
    fn blank_lines_and_other_comments_are_fine() {
        let sql = "-- hello\n\n   \n--Migration number: 0002        2023-08-26T21:39:45.337Z\n\
                   --\tedda:\tno-transaction\n-- edda:   no-transaction   \n\nSELECT 1;\n";

        let header = parse(sql);

        assert!(header.no_transaction());
        assert_eq!(header.directives.len(), 1);
        assert_eq!(header.migration_number, Some(2));
    }

    #[test]
    fn empty_file_yields_empty_header() {
        let header = parse("");

        assert_eq!(header.migration_number, None);
        assert!(header.directives.is_empty());
        assert!(!header.no_transaction());
    }

    #[test]
    fn unparseable_migration_number_lines_are_ignored() {
        for line in [
            "-- Migration number: 00",
            "-- Migration number: 00000",
            "-- Migration number: abcd",
            "-- Migration number:",
            "-- migration numbers: 0003",
            "-- edda-x: no-transaction",
        ] {
            let header = parse(&format!("{line}\n\nSELECT 1;\n"));
            assert_eq!(header.migration_number, None, "line: {line}");
            assert!(!header.no_transaction(), "line: {line}");
        }
    }
}
