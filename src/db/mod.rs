//! Database abstraction layer and its backend implementations.
//!
//! Plan and apply logic talks to [`Backend`] only, so it is unit-testable against
//! [`fake::FakeBackend`] and each real backend stays a thin SQL adapter (Req 3,
//! Tech Note 3). There is deliberately no `AppliedQuery` type: reading applied rows
//! needs no filter beyond "every row", and no `begin`/`commit`/`rollback` either — a
//! migration and its row commit together inside the backend, never from the caller
//! (Req 43).

pub mod connect;
pub mod d1;
pub mod ddl;
pub mod fake;
pub mod split;
pub mod sqlite;

use crate::error::{Error, ErrorCode, Result};
use crate::signal::Interrupt;
use std::fmt;
use std::str::FromStr;

/// One row of the migrations table (Tech Note 1).
///
/// `name` is the migration file name, `.sql` included (A6), and is the row identity:
/// no checksum column exists, so applied files are compared by name only (A19).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationRow {
    pub name: String,
    pub is_transition: bool,
    pub in_transition_state: bool,
}

impl MigrationRow {
    pub fn new(name: impl Into<String>, is_transition: bool, in_transition_state: bool) -> Self {
        Self {
            name: name.into(),
            is_transition,
            in_transition_state,
        }
    }
}

/// How [`Backend::run_sql`] wraps the statements of one migration file body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOpts {
    /// Run the body in a single transaction. `false` is the
    /// `-- edda: no-transaction` path: autocommit, statement by statement (Req 43).
    pub in_transaction: bool,
}

impl RunOpts {
    /// One transaction for the whole body: it commits with its row or not at all.
    pub const TRANSACTIONAL: Self = Self {
        in_transaction: true,
    };

    /// Autocommit: a partial failure leaves the earlier statements applied (Req 43).
    pub const AUTOCOMMIT: Self = Self {
        in_transaction: false,
    };
}

impl Default for RunOpts {
    fn default() -> Self {
        Self::TRANSACTIONAL
    }
}

/// One migration body and the row that must commit with it (Req 43).
///
/// The row is written by [`Backend::run_migration`] inside the same unit as the
/// SQL, so a migration is never applied without being logged, nor logged
/// without being applied.
#[derive(Debug, Clone, Copy)]
pub struct MigrationToRun<'a> {
    /// Migration name: the file name, and the `edda_migrations` row identity (A6).
    pub name: &'a str,
    /// Raw `.sql` body, split by the backend (T204).
    pub sql: &'a str,
    pub is_transition: bool,
    pub in_transition_state: bool,
    /// The `-- edda: no-transaction` directive: autocommit, statement by
    /// statement (Req 43).
    pub no_transaction: bool,
}

impl<'a> MigrationToRun<'a> {
    /// A plain migration: not a transition, one transaction for the body.
    pub fn plain(name: &'a str, sql: &'a str) -> Self {
        Self {
            name,
            sql,
            is_transition: false,
            in_transition_state: false,
            no_transaction: false,
        }
    }
}

/// What one [`Backend::run_migration`] executed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOutcome {
    /// Statements that ran before the row was written.
    pub statements: u32,
    /// The body and its row are durably applied. Only `false` when the backend
    /// ran statements that its commit did not cover — autocommit reaches that
    /// point only by returning `Err`, so callers see `true` in every `Ok`.
    pub committed: bool,
}

/// Everything the migrator needs from a database (Req 3).
///
/// Object-safe so callers hold a `Box<dyn Backend>` and stay backend-agnostic.
/// Transaction control is not exposed: a migration and its row are one atomic unit
/// owned by the implementation (Req 43).
pub trait Backend {
    /// Where this backend points, for messages: a file path, or `d1://<name>`. Never
    /// carries a credential.
    fn location(&self) -> String;

    /// Whether the migrations table exists; `false` means `edda init` has not run.
    fn migrations_table_exists(&self) -> Result<bool>;

    /// Create the migrations table when missing; never fails when it already exists.
    fn create_migrations_table(&self) -> Result<()>;

    /// Every row, ordered by `name` — the order callers diff local files against.
    fn applied_rows(&self) -> Result<Vec<MigrationRow>>;

    /// Log a migration as applied. Re-logging a name that is already there is a no-op.
    fn insert_applied(
        &self,
        name: &str,
        is_transition: bool,
        in_transition_state: bool,
    ) -> Result<()>;

    /// Delete the row named `name`; no such row is not an error. Only `apply` undoing
    /// a registration of its own uses this (Design 2.f).
    fn remove_applied(&self, name: &str) -> Result<()>;

    /// Set `in_transition_state` on the row named `name`; no such row is `E_BACKEND`.
    fn set_in_transition_state(&self, name: &str, value: bool) -> Result<()>;

    /// Run one migration file body, honouring [`RunOpts::in_transaction`] (Req 43).
    ///
    /// Superseded by [`Backend::run_migration`], which owns the row as well as
    /// the body; kept for tests that exercise statement handling alone.
    fn run_sql(&self, sql: &str, opts: &RunOpts) -> Result<()>;

    /// Run one migration and log its row as a single atomic unit (Req 43).
    ///
    /// `no_transaction` bodies run statement by statement in autocommit; every
    /// other body runs inside one `BEGIN IMMEDIATE` transaction together with
    /// its row. A transactional failure leaves no trace; an autocommit failure
    /// keeps the statements that already ran, and its `Err` says how many.
    /// `interrupt` is checked between statements (Req 40).
    fn run_migration(&self, m: &MigrationToRun, interrupt: &Interrupt) -> Result<RunOutcome>;
}

/// A database backend named in `edda.yaml` or on the command line (Req 3, A10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackendKind {
    Sqlite,
    Postgres,
    D1,
}

impl BackendKind {
    /// Every kind, in the spelling order used by config and help text.
    pub const ALL: [BackendKind; 3] = [BackendKind::Sqlite, BackendKind::Postgres, BackendKind::D1];

    /// The spelling this kind parses from.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::D1 => "d1",
        }
    }

    /// The accepted spellings, for error messages.
    pub fn allowed_values() -> &'static str {
        "sqlite | postgres | d1"
    }
}

impl fmt::Display for BackendKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Exact match on the accepted spellings: backend names are case-sensitive, so
/// `SQLITE` is rejected like any other unknown value.
impl FromStr for BackendKind {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == value)
            .ok_or_else(|| {
                Error::with_hint(
                    ErrorCode::E_USAGE,
                    format!(
                        "unknown backend `{value}`; allowed values: {}",
                        Self::allowed_values()
                    ),
                    "backend names are case-sensitive and must match one of the allowed values exactly",
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::BackendKind::{self, *};
    use super::{Backend, MigrationToRun, RunOpts};
    use crate::db::fake::FakeBackend;
    use crate::error::ErrorCode;
    use crate::signal::Interrupt;

    #[test]
    fn backend_kind_from_str() {
        for (text, expected) in [("sqlite", Sqlite), ("postgres", Postgres), ("d1", D1)] {
            assert_eq!(text.parse::<BackendKind>().unwrap(), expected);
        }

        for rejected in ["MySQL", "", "SQLITE", "Sqlite", "sqlite ", "d1;sqlite"] {
            let err = rejected.parse::<BackendKind>().unwrap_err();
            assert_eq!(err.code, ErrorCode::E_USAGE);
            for allowed in ["sqlite", "postgres", "d1"] {
                assert!(
                    err.message.contains(allowed),
                    "`{rejected:?}` rejected without naming `{allowed}`: {}",
                    err.message
                );
            }
        }
    }

    #[test]
    fn backend_kind_as_str_round_trips() {
        for kind in BackendKind::ALL {
            assert_eq!(kind.as_str().parse::<BackendKind>().unwrap(), kind);
            assert_eq!(kind.to_string(), kind.as_str());
        }
    }

    #[test]
    fn trait_is_object_safe() {
        fn _assert<B: Backend + ?Sized>() {}
        _assert::<dyn Backend>();

        let backend: Box<dyn Backend> = Box::new(FakeBackend::new());
        assert!(!backend.migrations_table_exists().unwrap());
        backend.create_migrations_table().unwrap();
        assert!(backend.migrations_table_exists().unwrap());

        backend.run_sql("SELECT 1", &RunOpts::default()).unwrap();
        assert_eq!(backend.applied_rows().unwrap(), Vec::new());

        backend.create_migrations_table().unwrap();
        let outcome = backend
            .run_migration(
                &MigrationToRun::plain("0001_add_users", "CREATE TABLE users (id INTEGER);"),
                &Interrupt::for_testing(),
            )
            .unwrap();
        assert_eq!(outcome.statements, 1);
        assert!(outcome.committed);
    }
}
