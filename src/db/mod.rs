//! Plan and apply logic talks to [`Backend`] only. There is no `begin`/`commit` on it:
//! a migration and its row commit together inside the backend, never from the caller.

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

/// `name` is the file name, `.sql` included (A6), and the row identity: there is no
/// checksum column, so applied files are compared by name only (A19).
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOpts {
    pub in_transaction: bool,
}

impl RunOpts {
    pub const TRANSACTIONAL: Self = Self {
        in_transaction: true,
    };

    pub const AUTOCOMMIT: Self = Self {
        in_transaction: false,
    };
}

impl Default for RunOpts {
    fn default() -> Self {
        Self::TRANSACTIONAL
    }
}

/// The row is written inside the same unit as the SQL, so a migration is never
/// applied without being logged, nor logged without being applied.
#[derive(Debug, Clone, Copy)]
pub struct MigrationToRun<'a> {
    pub name: &'a str,
    pub sql: &'a str,
    pub is_transition: bool,
    pub in_transition_state: bool,
    pub no_transaction: bool,
}

impl<'a> MigrationToRun<'a> {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOutcome {
    pub statements: u32,
    /// Autocommit can only run statements its commit does not cover by returning `Err`,
    /// so every `Ok` carries `true`.
    pub committed: bool,
}

pub trait Backend {
    /// For messages; never carries a credential.
    fn location(&self) -> String;

    fn migrations_table_exists(&self) -> Result<bool>;

    fn create_migrations_table(&self) -> Result<()>;

    /// Ordered by `name`, the order callers diff local files against.
    fn applied_rows(&self) -> Result<Vec<MigrationRow>>;

    /// Re-logging a name that is already there is a no-op.
    fn insert_applied(
        &self,
        name: &str,
        is_transition: bool,
        in_transition_state: bool,
    ) -> Result<()>;

    /// Only `apply` undoing a registration of its own uses this.
    fn remove_applied(&self, name: &str) -> Result<()>;

    fn set_in_transition_state(&self, name: &str, value: bool) -> Result<()>;

    /// Superseded by [`Backend::run_migration`]; kept for tests of statement handling.
    fn run_sql(&self, sql: &str, opts: &RunOpts) -> Result<()>;

    /// A transactional failure leaves no trace; an autocommit failure keeps the statements
    /// that already ran, and its `Err` says how many.
    fn run_migration(&self, m: &MigrationToRun, interrupt: &Interrupt) -> Result<RunOutcome>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackendKind {
    Sqlite,
    Postgres,
    D1,
}

impl BackendKind {
    pub const ALL: [BackendKind; 3] = [BackendKind::Sqlite, BackendKind::Postgres, BackendKind::D1];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::D1 => "d1",
        }
    }

    pub fn allowed_values() -> &'static str {
        "sqlite | postgres | d1"
    }
}

impl fmt::Display for BackendKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Case-sensitive: `SQLITE` is rejected like any other unknown value.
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
