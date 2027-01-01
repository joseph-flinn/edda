//! SQLite backend: connecting (T201), applied-row CRUD (T203), atomic runs (T205).
//!
//! Every connection failure is an `E_BACKEND` naming the resolved path (Req 39,
//! Design 2.a, Design 6.e), so `apply`/`status` exit 9 with a message the user can act
//! on. Opening never creates a file: [`SqliteBackend::open`] drops `SQLITE_OPEN_CREATE`
//! so a typo in `database.sqlite.path` cannot fabricate an empty database in a bogus
//! location. Creating is an explicit [`SqliteBackend::create`], used by `edda init`, and
//! [`SqliteBackend::open_read_only`] is the one connect that does not need write access.

use super::split::{Statement, split_statements_in_file};
use super::{Backend, MigrationRow, MigrationToRun, RunOpts, RunOutcome, ddl};
use crate::config::DEFAULT_MIGRATION_TABLE;
use crate::error::{Error, ErrorCode, Result};
use crate::signal::Interrupt;
use rusqlite::{
    Connection, ErrorCode as SqliteErrorCode, OpenFlags, Row, ToSql, params, types::Value,
};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

/// A SQLite database reached over one read/write connection.
#[derive(Debug)]
pub struct SqliteBackend {
    connection: Connection,
    path: PathBuf,
    table: String,
}

/// What a connection is opened for, which decides how much access the file must grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// Read and write an existing database.
    ReadWrite,
    /// Create the database when it is absent, then read and write it.
    Create,
    /// Read an existing database and change nothing: `--dry-run` computes its plan from a
    /// file the user has no write access to (Req 16, 35).
    ReadOnly,
}

impl Access {
    fn flags(self) -> OpenFlags {
        match self {
            Self::ReadOnly => OpenFlags::SQLITE_OPEN_READ_ONLY,
            Self::ReadWrite => OpenFlags::SQLITE_OPEN_READ_WRITE,
            Self::Create => OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        }
    }

    fn creates(self) -> bool {
        self == Self::Create
    }

    /// SQLite reports a file it cannot read, but never one it cannot write, so that is the
    /// one check a read-only connect has nothing to gain from making.
    fn requires_write_access(self) -> bool {
        self != Self::ReadOnly
    }
}

impl SqliteBackend {
    /// Connect to an existing database file read/write, creating nothing.
    pub fn open(path: &Path) -> Result<Self> {
        Self::connect(path, Access::ReadWrite)
    }

    /// Connect, creating the database file when it is absent (`edda init`, tests).
    pub fn create(path: &Path) -> Result<Self> {
        Self::connect(path, Access::Create)
    }

    /// Connect to an existing database file read-only, creating nothing. `edda apply
    /// --dry-run` reads its plan through this, so a queue is listable wherever it is
    /// readable (Req 16, 35) and no write can happen even by accident.
    pub fn open_read_only(path: &Path) -> Result<Self> {
        Self::connect(path, Access::ReadOnly)
    }

    /// The resolved path this backend is connected to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The live connection, for the SQL the [`Backend`] trait does not cover.
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Use `name` as the migrations table instead of [`DEFAULT_MIGRATION_TABLE`].
    pub fn with_migrations_table(mut self, name: impl Into<String>) -> Self {
        self.table = name.into();
        self
    }

    fn connect(path: &Path, access: Access) -> Result<Self> {
        let resolved = resolve(path);
        preflight(&resolved, access)?;
        let connection = Connection::open_with_flags(&resolved, access.flags())
            .map_err(|source| open_error(&resolved, source))?;
        validate_database(&connection, &resolved)?;
        if access.creates() {
            write_header(&connection, &resolved)?;
        }

        Ok(Self {
            connection,
            path: resolved,
            table: DEFAULT_MIGRATION_TABLE.to_string(),
        })
    }

    fn backend_error(&self, what: impl Into<String>) -> Error {
        backend_error(&self.path, what)
    }

    /// One SQL statement failure is an `E_BACKEND` naming both the SQL and SQLite's
    /// own message, so a schema problem is diagnosable from the exit-9 output.
    fn sql_error(&self, sql: &str, source: rusqlite::Error) -> Error {
        self.backend_error(format!("rejected `{sql}`: {source}"))
            .with_source(source)
    }

    fn query<T>(
        &self,
        sql: &str,
        read: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        let mut statement = self
            .connection
            .prepare(sql)
            .map_err(|source| self.sql_error(sql, source))?;
        statement
            .query_map([], read)
            .and_then(|rows| rows.collect())
            .map_err(|source| self.sql_error(sql, source))
    }

    fn write(&self, sql: &str, values: &[&dyn ToSql]) -> Result<usize> {
        self.connection
            .execute(sql, values)
            .map_err(|source| self.sql_error(sql, source))
    }

    fn run_migration_inner(&self, m: &MigrationToRun, interrupt: &Interrupt) -> Result<RunOutcome> {
        let statements = split_statements_in_file(m.name, m.sql)?;
        if m.no_transaction {
            self.run_autocommit(m, &statements, interrupt)
        } else {
            self.run_transactional(m, &statements, interrupt)
        }
    }

    /// `BEGIN IMMEDIATE` ... `COMMIT` with the row insert inside, so the body and
    /// its `edda_migrations` row land together or not at all (Req 43).
    fn run_transactional(
        &self,
        m: &MigrationToRun,
        statements: &[Statement],
        interrupt: &Interrupt,
    ) -> Result<RunOutcome> {
        self.transaction_control("BEGIN IMMEDIATE")?;
        match self.run_body(m, statements, interrupt) {
            Ok(()) => {
                self.transaction_control("COMMIT")?;
                Ok(RunOutcome {
                    statements: statements.len() as u32,
                    committed: true,
                })
            }
            Err(failure) => Err(self.discard(failure)),
        }
    }

    /// Autocommit: statements land one by one, so a failure leaves the earlier
    /// ones applied (Req 43). The error names how many ran so the caller can warn
    /// that the migration must be made idempotent before the next `edda apply`.
    fn run_autocommit(
        &self,
        m: &MigrationToRun,
        statements: &[Statement],
        interrupt: &Interrupt,
    ) -> Result<RunOutcome> {
        let total = statements.len() as u32;
        let mut run = 0u32;
        for statement in statements {
            if let Err(source) = interrupt.check() {
                return Err(self.partial_failure(m, source, run, total));
            }
            if let Err(failure) = self.execute_statement(statement) {
                self.report(m, run + 1, total, statement, &failure);
                return Err(self.partial_failure(m, failure, run, total));
            }
            run += 1;
        }

        if let Err(source) = self.insert_applied(m.name, m.is_transition, m.in_transition_state) {
            return Err(self.partial_failure(m, source, run, total));
        }

        Ok(RunOutcome {
            statements: run,
            committed: true,
        })
    }

    /// Every statement, then the row, on the open transaction. No COMMIT here.
    fn run_body(
        &self,
        m: &MigrationToRun,
        statements: &[Statement],
        interrupt: &Interrupt,
    ) -> Result<()> {
        let total = statements.len() as u32;
        for (index, statement) in statements.iter().enumerate() {
            let index = index as u32 + 1;
            interrupt
                .check()
                .inspect_err(|source| self.report(m, index, total, statement, source))?;
            self.execute_statement(statement)
                .inspect_err(|failure| self.report(m, index, total, statement, failure))?;
        }

        self.insert_applied(m.name, m.is_transition, m.in_transition_state)
    }

    fn execute_statement(&self, statement: &Statement) -> Result<()> {
        self.connection
            .execute(&statement.text, [])
            .map_err(|source| self.sql_error(&statement.text, source))
            .map(drop)
    }

    /// BEGIN/COMMIT are not statements a migration may write (T204 rejects
    /// them), so these only fail on locked or broken databases.
    fn transaction_control(&self, verb: &str) -> Result<()> {
        self.connection.execute_batch(verb).map_err(|source| {
            self.backend_error(format!("`{verb}` failed: {source}"))
                .with_source(source)
        })
    }

    /// The discarded changes of a failed transactional run are a real ROLLBACK;
    /// rusqlite has no explicit discard, so an open transaction is the pending
    /// change. A rollback failure is a second diagnostic naming the database.
    fn discard(&self, failure: Error) -> Error {
        if self.connection.is_autocommit() {
            return failure;
        }

        match self.connection.execute_batch("ROLLBACK") {
            Ok(()) => failure,
            Err(source) => {
                eprintln!(
                    "edda: rollback failed for database `{}`: {source}",
                    self.path.display()
                );
                failure
            }
        }
    }

    /// Which statement failed and where, on stderr (stdout is reserved for the
    /// command result, Req 41).
    fn report(
        &self,
        m: &MigrationToRun,
        index: u32,
        total: u32,
        statement: &Statement,
        failure: &Error,
    ) {
        eprintln!(
            "edda: {} statement {index}/{total} failed at line {}: {}",
            m.name, statement.line, failure.message
        );
    }

    /// Autocommit keeps what ran, so the `E_BACKEND` message and the stderr
    /// diagnostic both carry the run count (Req 43).
    fn partial_failure(&self, m: &MigrationToRun, failure: Error, run: u32, total: u32) -> Error {
        let outcome = format!("after {run} of {total} statements");
        eprintln!("edda: {} stopped {outcome}: {}", m.name, failure.message);

        Error {
            message: format!("{} {outcome}", failure.message),
            hint: Some(
                "the migration ran outside a transaction: make it idempotent before running `edda apply` again"
                    .to_string(),
            ),
            ..failure
        }
    }
}

impl Backend for SqliteBackend {
    fn location(&self) -> String {
        self.path.display().to_string()
    }

    fn remove_applied(&self, name: &str) -> Result<()> {
        let sql = format!("DELETE FROM {} WHERE name = ?1", self.table);
        self.write(&sql, params![name]).map(drop)
    }

    fn migrations_table_exists(&self) -> Result<bool> {
        self.connection
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                (self.table.as_str(),),
                |row| row.get::<_, bool>(0),
            )
            .map_err(|source| self.backend_error(format!("cannot read `sqlite_master`: {source}")))
    }

    fn create_migrations_table(&self) -> Result<()> {
        let sql = ddl::create_table_sql(&self.table);
        self.connection
            .execute_batch(&sql)
            .map_err(|source| self.sql_error(&sql, source))
    }

    fn applied_rows(&self) -> Result<Vec<MigrationRow>> {
        let sql = ddl::select_applied_sql(&self.table);
        let raw = self.query(&sql, |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Value>(1)?,
                row.get::<_, Value>(2)?,
            ))
        })?;

        raw.into_iter()
            .map(|(name, is_transition, in_transition_state)| {
                Ok(MigrationRow {
                    is_transition: flag(is_transition, "is_transition", &name)?,
                    in_transition_state: flag(in_transition_state, "in_transition_state", &name)?,
                    name,
                })
            })
            .collect()
    }

    fn insert_applied(
        &self,
        name: &str,
        is_transition: bool,
        in_transition_state: bool,
    ) -> Result<()> {
        // `INSERT OR IGNORE`: re-logging a name is a no-op even when the flags differ,
        // because the row is the record of what ran, not of how it was flagged here.
        let sql = ddl::insert_applied_sql(&self.table);
        self.write(&sql, params![name, is_transition, in_transition_state])
            .map(drop)
    }

    fn set_in_transition_state(&self, name: &str, value: bool) -> Result<()> {
        let sql = ddl::update_in_transition_state_sql(&self.table);
        let changed = self.write(&sql, params![name, value])?;
        if changed == 0 {
            return Err(Error::with_hint(
                ErrorCode::E_BACKEND,
                format!("migrations row `{name}` not found in `{}`", self.table),
                "a transition is logged before its state is set; check the transition name",
            ));
        }

        Ok(())
    }

    /// Kept for the statement-level tests that predate it, still a stub: every
    /// real run goes through [`Backend::run_migration`].
    fn run_sql(&self, _sql: &str, _opts: &RunOpts) -> Result<()> {
        Err(todo_error("run_sql", "T205"))
    }

    fn run_migration(&self, m: &MigrationToRun, interrupt: &Interrupt) -> Result<RunOutcome> {
        self.run_migration_inner(m, interrupt)
    }
}

/// SQLite stores the schema's `BOOLEAN` columns as integers, so a flag column holds 0 or
/// 1 and anything else means the table was written by something other than edda
/// (Tech Note 1).
fn flag(value: Value, column: &str, row: &str) -> Result<bool> {
    match value {
        Value::Integer(0) => Ok(false),
        Value::Integer(1) => Ok(true),
        other => Err(Error::with_hint(
            ErrorCode::E_BACKEND,
            format!("migrations row `{row}` has `{column}` = {other:?}, which is not 0 or 1"),
            "repair the migrations table so its flag columns hold 0 or 1",
        )),
    }
}

/// The path as it will appear in every message: absolute, so a relative
/// `database.sqlite.path` is unambiguous wherever the command was run from (A5).
fn resolve(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Checks SQLite cannot report itself: it answers every failure below with the same
/// opaque `unable to open database file`, which tells the user nothing.
fn preflight(path: &Path, access: Access) -> Result<()> {
    match path.metadata() {
        Ok(metadata) if metadata.is_dir() => Err(backend_error(
            path,
            "is a directory, not a SQLite database file",
        )),
        Ok(_) if !access.requires_write_access() => Ok(()),
        Ok(_) => check_writable(path),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            let parent = path.parent().unwrap_or_else(|| Path::new(""));
            if parent.is_dir() {
                // `open` reports this through SQLite; `create` needs a real parent.
                if access.creates() {
                    Ok(())
                } else {
                    Err(backend_error(path, "does not exist yet"))
                }
            } else {
                Err(path_not_found(path))
            }
        }
        Err(source) => {
            Err(backend_error(path, format!("cannot be inspected: {source}")).with_source(source))
        }
    }
}

/// SQLite checks the `SQLite format 3` header lazily, so `open_with_flags` returns `Ok`
/// even for a text file. Reading the schema moves the `NotADatabase` failure into the
/// connect, where it is an `E_BACKEND`, instead of into a later migration (Req 39).
fn validate_database(connection: &Connection, path: &Path) -> Result<()> {
    connection
        .query_row("PRAGMA schema_version", [], |row| row.get::<_, i32>(0))
        .map(|_| ())
        .map_err(|source| open_error(path, source))
}

/// SQLite grows the file on first use, so a freshly created database is 0 bytes on disk
/// and indistinguishable from a truncated one. Writing `user_version` back to its own
/// value flushes the header without changing anything stored.
fn write_header(connection: &Connection, path: &Path) -> Result<()> {
    let empty = path.metadata().map(|meta| meta.len() == 0).unwrap_or(false);
    if !empty {
        return Ok(());
    }

    let version = connection
        .query_row("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
        .map_err(|source| open_error(path, source))?;
    connection
        .pragma_update(None, "user_version", version)
        .map_err(|source| open_error(path, source))
}

/// A database SQLite cannot open read/write is a backend failure, never an `E_IO` one:
/// the file is the connection target, not a migrations folder (Req 39).
fn check_writable(path: &Path) -> Result<()> {
    match OpenOptions::new().read(true).write(true).open(path) {
        Ok(_) => Ok(()),
        Err(source) if source.kind() == std::io::ErrorKind::PermissionDenied => {
            Err(backend_error_with_hint(
                path,
                "is not readable and writable",
                "grant read and write access to the database file",
            )
            .with_source(source))
        }
        Err(source) => {
            Err(backend_error(path, format!("cannot be opened: {source}")).with_source(source))
        }
    }
}

fn open_error(path: &Path, source: rusqlite::Error) -> Error {
    let code = match &source {
        rusqlite::Error::SqliteFailure(failure, _) => failure.code,
        _ => SqliteErrorCode::Unknown,
    };

    let what = match code {
        SqliteErrorCode::NotADatabase => "is not a SQLite database".to_string(),
        SqliteErrorCode::CannotOpen => "could not be opened by SQLite".to_string(),
        SqliteErrorCode::ReadOnly => "is read-only".to_string(),
        _ => format!("could not be opened by SQLite: {source}"),
    };

    backend_error(path, what).with_source(source)
}

/// The configured path cannot hold a database at all, so nothing was opened (Req 39).
fn path_not_found(path: &Path) -> Error {
    Error::with_hint(
        ErrorCode::E_BACKEND,
        format!(
            "database path not found: `{}` has no parent directory",
            path.display()
        ),
        "check database.sqlite.path in edda.yaml, or create the directory",
    )
}

fn backend_error(path: &Path, what: impl Into<String>) -> Error {
    backend_error_with_hint(path, what, "check database.sqlite.path in edda.yaml")
}

fn backend_error_with_hint(path: &Path, what: impl Into<String>, hint: impl Into<String>) -> Error {
    let what = what.into();
    Error::with_hint(
        ErrorCode::E_BACKEND,
        format!("database `{}` {what}", path.display()),
        hint,
    )
}

/// Placeholder for the backend methods the later SQLite tasks fill in (T205).
/// An `E_BACKEND` rather than a panic: an unfinished path must still exit 9.
fn todo_error(method: &str, task: &str) -> Error {
    Error::with_hint(
        ErrorCode::E_BACKEND,
        format!("SQLite backend method `{method}` is not implemented yet"),
        format!("implemented by {task}"),
    )
}

#[cfg(test)]
mod tests {
    use super::{SqliteBackend, ddl};
    use crate::config::DEFAULT_MIGRATION_TABLE;
    use crate::db::{Backend, MigrationToRun, RunOpts};
    use crate::error::{Error, ErrorCode, Result};
    use crate::signal::Interrupt;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use tempfile::TempDir;

    fn db_path(tmp: &TempDir) -> PathBuf {
        tmp.path().join("dev.db")
    }

    /// Every connect failure is `E_BACKEND`/9 naming the path it tried to reach.
    fn assert_backend_error(err: &Error, path: &Path) {
        assert_eq!(err.code, ErrorCode::E_BACKEND, "message: {}", err.message);
        assert_eq!(err.code.as_i32(), 9);
        assert!(
            err.message.contains(&path.display().to_string()),
            "message omits the path `{}`: {}",
            path.display(),
            err.message
        );
    }

    fn created(tmp: &TempDir) -> SqliteBackend {
        SqliteBackend::create(&db_path(tmp)).expect("create succeeds in an existing directory")
    }

    /// A connected database whose migrations table exists, built straight from
    /// [`ddl::create_table_sql`] so the CRUD tests do not create the table through the
    /// same trait they are exercising.
    fn ready(tmp: &TempDir) -> SqliteBackend {
        let db = created(tmp);
        db.connection()
            .execute_batch(&ddl::create_table_sql(DEFAULT_MIGRATION_TABLE))
            .unwrap();
        db
    }

    fn rows(db: &SqliteBackend) -> Vec<(String, bool, bool)> {
        db.applied_rows()
            .unwrap()
            .into_iter()
            .map(|row| (row.name, row.is_transition, row.in_transition_state))
            .collect()
    }

    fn count(db: &SqliteBackend, sql: &str) -> i64 {
        db.connection()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    fn table_names(db: &SqliteBackend) -> Vec<String> {
        db.connection()
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn open_missing_parent_dir_is_backend_error() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("nope/dev.db");

        let err = SqliteBackend::open(&path).unwrap_err();

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert_eq!(err.code.as_i32(), 9);
        assert!(
            err.message.contains("nope/dev.db"),
            "message omits `nope/dev.db`: {}",
            err.message
        );
        assert!(
            err.message.contains("database path not found"),
            "{}",
            err.message
        );
        assert!(!path.exists());
    }

    #[test]
    fn open_directory_is_backend_error() {
        let tmp = TempDir::new().unwrap();
        let dir = db_path(&tmp);
        fs::create_dir(&dir).unwrap();

        let err = SqliteBackend::open(&dir).unwrap_err();

        assert_backend_error(&err, &dir);
        assert!(err.message.contains("directory"), "{}", err.message);
    }

    #[test]
    fn open_non_database_file_is_backend_error() {
        let tmp = TempDir::new().unwrap();
        let path = db_path(&tmp);
        fs::write(&path, "hello").unwrap();

        let err = SqliteBackend::open(&path).unwrap_err();

        assert_backend_error(&err, &path);
        assert!(
            err.message.contains("not a SQLite database"),
            "{}",
            err.message
        );
        assert_eq!(fs::read(&path).unwrap(), b"hello", "the file was rewritten");
    }

    #[test]
    fn open_unwritable_file_is_backend_error() {
        // Root ignores the file mode, so there is nothing to assert in that case.
        if running_as_root() {
            return;
        }

        let tmp = TempDir::new().unwrap();
        let path = db_path(&tmp);
        drop(created(&tmp));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();

        let err = SqliteBackend::open(&path).unwrap_err();
        assert_backend_error(&err, &path);
        assert!(
            err.message.contains("not readable and writable"),
            "{}",
            err.message
        );
    }

    /// Req 16/35: a read-only connect is what lets `--dry-run` plan a database the user
    /// cannot write, and it keeps `open`'s write check untouched.
    #[test]
    fn open_read_only_reads_where_open_refuses() {
        let tmp = TempDir::new().unwrap();
        let path = db_path(&tmp);
        let db = ready(&tmp);
        db.insert_applied("0001_add_users", false, false).unwrap();
        drop(db);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();

        let read_only =
            SqliteBackend::open_read_only(&path).expect("reading a database needs no write access");
        assert_eq!(
            rows(&read_only),
            [("0001_add_users".to_string(), false, false)]
        );
        assert!(
            read_only
                .connection()
                .execute_batch("CREATE TABLE nope (id INTEGER)")
                .is_err(),
            "a read-only connection must not be able to write"
        );

        if !running_as_root() {
            assert!(
                SqliteBackend::open(&path).is_err(),
                "`open` still refuses a file it cannot write"
            );
        }
    }

    #[test]
    fn open_read_only_creates_nothing() {
        let tmp = TempDir::new().unwrap();
        let path = db_path(&tmp);

        assert_backend_error(&SqliteBackend::open_read_only(&path).unwrap_err(), &path);
        assert!(!path.exists(), "a read-only connect must not create a file");
    }

    #[test]
    fn create_then_open_succeeds() {
        let tmp = TempDir::new().unwrap();
        let path = db_path(&tmp);

        let created = SqliteBackend::create(&path).unwrap();
        let connected = created.path().to_path_buf();
        assert!(
            connected.is_absolute(),
            "connected path is not resolved: {}",
            connected.display()
        );
        assert_eq!(connected.file_name().unwrap(), "dev.db");
        drop(created);

        let size = fs::metadata(&path).unwrap().len();
        assert!(size > 0, "created database is {size} bytes");

        let reopened = SqliteBackend::open(&path).unwrap();
        assert_eq!(reopened.path(), connected);
    }

    #[test]
    fn create_missing_parent_dir_is_backend_error() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("nope/dev.db");

        let err = SqliteBackend::create(&path).unwrap_err();

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert!(err.message.contains("nope/dev.db"), "{}", err.message);
        assert!(!path.exists());
    }

    #[test]
    fn open_does_not_create_a_database() {
        let tmp = TempDir::new().unwrap();
        let path = db_path(&tmp);

        let err = SqliteBackend::open(&path).unwrap_err();

        assert_backend_error(&err, &path);
        assert!(!path.exists(), "`open` created a database file");
    }

    #[test]
    fn migrations_table_exists_is_false_on_fresh_db() {
        let tmp = TempDir::new().unwrap();
        let db = created(&tmp);

        assert!(!db.migrations_table_exists().unwrap());
    }

    #[test]
    fn migrations_table_exists_is_true_after_manual_create() {
        let tmp = TempDir::new().unwrap();
        let db = created(&tmp);

        db.connection()
            .execute_batch(
                "CREATE TABLE edda_migrations (
                     name TEXT PRIMARY KEY,
                     is_transition INTEGER NOT NULL DEFAULT 0,
                     in_transition_state INTEGER NOT NULL DEFAULT 0,
                     applied_at TEXT
                 )",
            )
            .unwrap();

        assert!(db.migrations_table_exists().unwrap());

        // The name is a bind parameter, so another table name still reads false.
        let renamed = SqliteBackend::open(&db_path(&tmp))
            .unwrap()
            .with_migrations_table("other_migrations");
        assert!(!renamed.migrations_table_exists().unwrap());
        assert_eq!(DEFAULT_MIGRATION_TABLE, "edda_migrations");
    }

    #[test]
    fn unimplemented_methods_return_backend_errors_without_panicking() {
        let tmp = TempDir::new().unwrap();
        let db = created(&tmp);

        let pending: Vec<Result<()>> = vec![db.run_sql("SELECT 1;", &RunOpts::default())];

        for result in pending {
            let err = result.unwrap_err();
            assert_eq!(err.code, ErrorCode::E_BACKEND);
            assert_eq!(err.code.as_i32(), 9);
            assert!(err.message.contains("not implemented yet"));
        }
    }

    #[test]
    fn applied_rows_empty_table_returns_empty_vec() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);

        assert_eq!(db.applied_rows().unwrap(), Vec::new());
    }

    #[test]
    fn insert_then_applied_rows_round_trip() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);

        // Inserted newest first, so the order below can only come from `ORDER BY name`.
        db.insert_applied("0002_transition_0001_add_users", true, true)
            .unwrap();
        db.insert_applied("0001_add_users", false, false).unwrap();

        assert_eq!(
            rows(&db),
            vec![
                ("0001_add_users".to_string(), false, false),
                ("0002_transition_0001_add_users".to_string(), true, true),
            ]
        );
    }

    #[test]
    fn insert_is_idempotent_on_duplicate_name() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);

        db.insert_applied("0001_add_users", false, false).unwrap();
        db.insert_applied("0001_add_users", false, false).unwrap();

        assert_eq!(count(&db, "SELECT COUNT(*) FROM edda_migrations"), 1);

        // A conflicting row with other flags is not this layer's error either.
        db.insert_applied("0001_add_users", true, true).unwrap();
        assert_eq!(count(&db, "SELECT COUNT(*) FROM edda_migrations"), 1);
        assert_eq!(
            rows(&db),
            vec![("0001_add_users".to_string(), false, false)],
            "the first row logged for a name is kept"
        );
    }

    #[test]
    fn set_in_transition_state_flips_flag() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);
        let transition = "2026_transition_0001_add_users";
        db.insert_applied(transition, true, true).unwrap();

        db.set_in_transition_state(transition, false).unwrap();
        assert_eq!(
            rows(&db),
            vec![(transition.to_string(), true, false)],
            "only `in_transition_state` changes"
        );

        db.set_in_transition_state(transition, true).unwrap();
        assert_eq!(rows(&db), vec![(transition.to_string(), true, true)]);
    }

    #[test]
    fn set_in_transition_state_missing_row_is_backend_error() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);

        let err = db
            .set_in_transition_state("0009_never_applied", true)
            .unwrap_err();

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert_eq!(err.code.as_i32(), 9);
        assert!(
            err.message.contains("0009_never_applied"),
            "message omits the missing name: {}",
            err.message
        );
        assert_eq!(count(&db, "SELECT COUNT(*) FROM edda_migrations"), 0);
    }

    #[test]
    fn create_table_is_idempotent() {
        let tmp = TempDir::new().unwrap();
        let db = created(&tmp);

        db.create_migrations_table().unwrap();
        db.create_migrations_table().unwrap();

        assert!(db.migrations_table_exists().unwrap());
        assert_eq!(table_names(&db), vec![DEFAULT_MIGRATION_TABLE.to_string()]);
    }

    #[test]
    fn custom_table_name_is_used() {
        let tmp = TempDir::new().unwrap();
        let db = created(&tmp).with_migrations_table("my_mig_tbl");

        db.create_migrations_table().unwrap();

        db.insert_applied("0001_add_users", false, false).unwrap();

        assert_eq!(
            rows(&db),
            vec![("0001_add_users".to_string(), false, false)]
        );
        assert_eq!(
            table_names(&db),
            vec!["my_mig_tbl".to_string()],
            "nothing was written to `edda_migrations`"
        );
    }

    #[test]
    fn applied_rows_rejects_a_flag_that_is_not_zero_or_one() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);
        db.connection()
            .execute_batch(
                "INSERT INTO edda_migrations (name, is_transition) VALUES ('0001_add_users', 7);",
            )
            .unwrap();

        let err = db.applied_rows().unwrap_err();

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert!(err.message.contains("0001_add_users"), "{}", err.message);
        assert!(err.message.contains("is_transition"), "{}", err.message);
    }

    #[test]
    fn sql_failures_name_the_sql_and_the_sqlite_message() {
        let tmp = TempDir::new().unwrap();
        let db = created(&tmp);

        let err = db
            .insert_applied("0001_add_users", false, false)
            .unwrap_err();

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert!(
            err.message
                .contains("INSERT OR IGNORE INTO edda_migrations"),
            "message omits the SQL: {}",
            err.message
        );
        assert!(
            err.message.contains("no such table"),
            "message omits the SQLite message: {}",
            err.message
        );
    }

    /// Names of the tables a migration could have created.
    fn owned_tables(db: &SqliteBackend) -> Vec<String> {
        table_names(db)
            .into_iter()
            .filter(|name| name != DEFAULT_MIGRATION_TABLE)
            .collect()
    }

    fn run(db: &SqliteBackend, m: &MigrationToRun) -> Result<super::RunOutcome> {
        db.run_migration(m, &Interrupt::for_testing())
    }

    #[test]
    fn run_migration_commits_sql_and_row() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);

        let outcome = run(
            &db,
            &MigrationToRun::plain(
                "0001_add_users",
                "CREATE TABLE users (id INTEGER PRIMARY KEY);\nINSERT INTO users VALUES (1);",
            ),
        )
        .unwrap();

        assert_eq!(outcome.statements, 2);
        assert!(outcome.committed);
        assert_eq!(owned_tables(&db), vec!["users".to_string()]);
        assert_eq!(
            rows(&db),
            vec![("0001_add_users".to_string(), false, false)],
            "the row commits with the SQL"
        );
    }

    #[test]
    fn failed_migration_leaves_no_trace() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);

        let err = run(
            &db,
            &MigrationToRun::plain(
                "0001_broken",
                "CREATE TABLE ok(a); INSERT INTO nope VALUES(1);",
            ),
        )
        .unwrap_err();

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert!(
            err.message.contains("no such table: nope"),
            "{}",
            err.message
        );
        assert_eq!(
            owned_tables(&db),
            Vec::<String>::new(),
            "the rolled-back CREATE TABLE left a trace"
        );
        assert!(db.applied_rows().unwrap().is_empty());
    }

    #[test]
    fn failed_migration_leaves_prior_migrations_intact() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);

        run(
            &db,
            &MigrationToRun::plain("0001_add_users", "CREATE TABLE users (id INTEGER);"),
        )
        .unwrap();
        run(
            &db,
            &MigrationToRun::plain(
                "0002_broken",
                "CREATE TABLE posts (id INTEGER); INSERT INTO nope VALUES(1);",
            ),
        )
        .unwrap_err();

        assert_eq!(
            owned_tables(&db),
            vec!["users".to_string()],
            "the failed run left its table behind, or took the good one with it"
        );
        assert_eq!(
            rows(&db),
            vec![("0001_add_users".to_string(), false, false)],
            "only the good migration is logged"
        );
    }

    #[test]
    fn autocommit_path_runs_every_statement() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);

        let outcome = run(
            &db,
            &MigrationToRun {
                no_transaction: true,
                ..MigrationToRun::plain(
                    "0001_three",
                    "CREATE TABLE a (x); CREATE TABLE b (x); CREATE TABLE c (x);",
                )
            },
        )
        .unwrap();

        assert_eq!(outcome.statements, 3);
        assert!(outcome.committed);
        assert_eq!(
            owned_tables(&db),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
        assert_eq!(rows(&db), vec![("0001_three".to_string(), false, false)]);
    }

    #[test]
    fn autocommit_failure_writes_no_row_but_keeps_earlier_statements() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);

        let err = run(
            &db,
            &MigrationToRun {
                no_transaction: true,
                ..MigrationToRun::plain(
                    "0001_partial",
                    "CREATE TABLE early (x); INSERT INTO early VALUES (1); INSERT INTO nope VALUES (2);",
                )
            },
        )
        .unwrap_err();

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert!(
            err.message.contains("after 2 of 3 statements"),
            "message omits the run count: {}",
            err.message
        );
        assert!(db.applied_rows().unwrap().is_empty(), "no row was written");
        assert_eq!(
            owned_tables(&db),
            vec!["early".to_string()],
            "autocommit keeps the statement that already ran"
        );
    }

    #[test]
    fn transition_row_flags_are_written() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);

        run(
            &db,
            &MigrationToRun {
                is_transition: true,
                in_transition_state: true,
                ..MigrationToRun::plain("0001_transition", "CREATE TABLE flagged (a);")
            },
        )
        .unwrap();

        assert_eq!(rows(&db), vec![("0001_transition".to_string(), true, true)]);
    }

    #[test]
    fn interrupted_run_writes_no_row_and_leaves_no_trace() {
        let tmp = TempDir::new().unwrap();
        let db = ready(&tmp);
        let interrupt = Interrupt::for_testing();
        interrupt.trigger();

        let err = db
            .run_migration(
                &MigrationToRun::plain(
                    "0001_broken",
                    "CREATE TABLE ok(a); INSERT INTO nope VALUES(1);",
                ),
                &interrupt,
            )
            .unwrap_err();

        assert_eq!(err.code, ErrorCode::E_INTERRUPTED);
        assert_eq!(owned_tables(&db), Vec::<String>::new());
        assert!(db.applied_rows().unwrap().is_empty());
    }

    fn running_as_root() -> bool {
        fs::read("/proc/self/status")
            .map(|status| String::from_utf8_lossy(&status).contains("Uid:\t0\t"))
            .unwrap_or(false)
    }
}
