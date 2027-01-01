//! Migration file templates — T403 (base), T405 (`no-transaction`).
//!
//! A created file is [`header`] followed by [`migration_sql`], so the header keeps the
//! one grammar [`crate::migration::header`] parses and the SQL body is the only part
//! that differs between backends.

use crate::db::BackendKind;
use crate::error::{Error, ErrorCode, Result};
use crate::migration::header::Directive;
use crate::timestamp;

/// Separator between the index and the timestamp of a header line (the T300 grammar).
const HEADER_GAP: &str = "        ";

/// The leading comment block of a created migration: the `-- Migration number:` line,
/// the `-- edda: no-transaction` directive when asked for, and the blank line that
/// separates the block from the SQL (Design 3.f, 3.g).
pub fn header(index: u16, no_transaction: bool) -> String {
    let directive = if no_transaction {
        format!("-- edda: {}\n", Directive::NoTransaction.as_str())
    } else {
        String::new()
    };

    format!(
        "-- Migration number: {index:04}{HEADER_GAP}{}\n{directive}\n",
        timestamp::now_utc(),
    )
}

/// The SQL body of the migration `name` for `backend`, header excluded.
///
/// SQLite and D1, which speaks SQLite's dialect, have templates (Design 3.b, T705);
/// Postgres is `[future]` (Req 5), so naming it is an `E_BACKEND` refusal raised before
/// any file exists (A18).
pub fn migration_sql(backend: BackendKind, name: &str) -> Result<String> {
    match backend {
        BackendKind::Sqlite => Ok(format!("-- SQLite migration: {name}\n")),
        BackendKind::D1 => Ok(format!("-- D1 migration: {name}\n")),
        BackendKind::Postgres => Err(not_implemented(backend)),
    }
}

/// Why [`migration_sql`] refused, in the shape A18 fixes: name the backend, name the
/// values that do generate files.
fn not_implemented(backend: BackendKind) -> Error {
    Error::with_hint(
        ErrorCode::E_BACKEND,
        format!("backend {backend} is not supported yet"),
        format!(
            "create with `-d {}` or `-d {}`",
            BackendKind::Sqlite,
            BackendKind::D1
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migration::header::Header;

    fn line(text: &str, number: usize) -> String {
        text.lines().nth(number - 1).unwrap_or("").to_string()
    }

    #[test]
    fn header_is_the_migration_number_line_then_a_blank_one() {
        let text = header(1, false);
        let first = line(&text, 1);
        let stamp = first
            .strip_prefix("-- Migration number: 0001        ")
            .expect("canonical header line");
        let now = timestamp::unix_now();

        assert!(
            timestamp::format_utc(now - 5).as_str() <= stamp
                && stamp <= timestamp::format_utc(now + 5).as_str(),
            "header timestamp `{stamp}` is not around {now}"
        );
        assert_eq!(line(&text, 2), "");
        assert_eq!(text.lines().count(), 2, "{text:?}");
    }

    #[test]
    fn no_transaction_directive_lands_on_the_second_line() {
        let text = header(42, true);

        assert!(line(&text, 1).starts_with("-- Migration number: 0042        "));
        assert_eq!(line(&text, 2), "-- edda: no-transaction");
        assert_eq!(line(&text, 3), "");
    }

    #[test]
    fn both_headers_round_trip_through_the_header_parser() {
        for (index, no_transaction) in [(1, false), (7, true)] {
            let parsed = Header::parse(&header(index, no_transaction), "x.sql").expect("parse");

            assert_eq!(parsed.migration_number, Some(index));
            assert_eq!(parsed.no_transaction(), no_transaction);
        }
    }

    #[test]
    fn sqlite_body_names_the_backend_and_the_migration() {
        let sql = migration_sql(BackendKind::Sqlite, "add_users").expect("sqlite template");

        assert_eq!(sql, "-- SQLite migration: add_users\n");
    }

    #[test]
    fn d1_body_names_the_backend_and_the_migration() {
        let sql = migration_sql(BackendKind::D1, "add_users").expect("d1 template");

        assert_eq!(sql, "-- D1 migration: add_users\n");
    }

    #[test]
    fn unimplemented_backends_are_refused_by_name() {
        let backend = BackendKind::Postgres;
        let err = migration_sql(backend, "add_users").expect_err("only sqlite is templated");

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert_eq!(err.code.as_i32(), 9);
        assert!(err.message.contains(&backend.to_string()), "{err}");
        assert!(err.message.contains("is not supported yet"), "{err}");
        assert_eq!(
            err.hint.as_deref(),
            Some("create with `-d sqlite` or `-d d1`")
        );
    }
}
