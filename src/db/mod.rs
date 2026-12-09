//! Database abstraction layer and its backend implementations.
//!
//! Plan and apply logic talks to [`Backend`] only, so it is unit-testable against
//! [`fake::FakeBackend`] and each real backend stays a thin SQL adapter (Req 3,
//! Tech Note 3). There is deliberately no `AppliedQuery` type: reading applied rows
//! needs no filter beyond "every row", and no `begin`/`commit`/`rollback` either — a
//! migration and its row commit together inside the backend, never from the caller
//! (Req 43).

pub mod fake;

use crate::error::{Error, ErrorCode, Result};
use std::fmt;
use std::str::FromStr;

/// One row of the migrations table (Tech Note 1).
///
/// `name` is the migration file stem without `.sql` (A6) and is the row identity:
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

/// Everything the migrator needs from a database (Req 3).
///
/// Object-safe so callers hold a `Box<dyn Backend>` and stay backend-agnostic.
/// Transaction control is not exposed: a migration and its row are one atomic unit
/// owned by the implementation (Req 43).
pub trait Backend {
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

    /// Set `in_transition_state` on the row named `name`; no such row is `E_BACKEND`.
    fn set_in_transition_state(&self, name: &str, value: bool) -> Result<()>;

    /// Run one migration file body, honouring [`RunOpts::in_transaction`] (Req 43).
    fn run_sql(&self, sql: &str, opts: &RunOpts) -> Result<()>;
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
    use super::{Backend, RunOpts};
    use crate::db::fake::FakeBackend;
    use crate::error::ErrorCode;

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
    }
}
