//! Cloudflare D1 backend (Req 6, set 8).
//!
//! D1 speaks SQLite, but refuses `BEGIN`/`COMMIT` and runs each `/query` request
//! atomically (T700 §1, §2). A transactional migration and its row are therefore sent
//! as one request (A25); a `no-transaction` one is sent statement by statement. All of
//! that lives here, over a [`Transport`], so it is tested without a network.

pub mod fake;
pub mod http;
pub mod transport;

use super::split::{Statement, split_statements_in_file};
use super::{Backend, MigrationRow, MigrationToRun, RunOpts, RunOutcome, ddl};
use crate::config::DEFAULT_MIGRATION_TABLE;
use crate::error::{Error, ErrorCode, Result};
use crate::signal::Interrupt;
use serde_json::{Map, Value};
pub use transport::{QueryResult, Transport};

/// D1 refuses a longer statement with `SQLITE_TOOBIG` (T700 §6).
pub const MAX_STATEMENT_BYTES: usize = 100_000;

/// A D1 database reached through `T`.
#[derive(Debug)]
pub struct D1Backend<T: Transport> {
    transport: T,
    database_name: String,
    table: String,
}

impl<T: Transport> D1Backend<T> {
    pub fn new(transport: T, database_name: impl Into<String>) -> Self {
        Self {
            transport,
            database_name: database_name.into(),
            table: DEFAULT_MIGRATION_TABLE.to_string(),
        }
    }

    /// Use `name` as the migrations table instead of [`DEFAULT_MIGRATION_TABLE`].
    pub fn with_migrations_table(mut self, name: impl Into<String>) -> Self {
        self.table = name.into();
        self
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    fn request(&self, sql: &str) -> Result<Vec<QueryResult>> {
        self.transport.query(sql).map_err(|err| Error {
            message: format!("D1 database `{}`: {}", self.database_name, err.message),
            ..err
        })
    }

    fn first_row(
        &self,
        sql: &str,
        results: Vec<QueryResult>,
        index: usize,
    ) -> Result<Map<String, Value>> {
        results
            .into_iter()
            .nth(index)
            .and_then(|result| result.rows.into_iter().next())
            .ok_or_else(|| self.malformed(sql, "no row came back"))
    }

    fn malformed(&self, sql: &str, what: &str) -> Error {
        Error::new(
            ErrorCode::E_BACKEND,
            format!(
                "D1 database `{}` answered `{sql}` unexpectedly: {what}",
                self.database_name
            ),
        )
    }

    fn statements(&self, m: &MigrationToRun) -> Result<Vec<Statement>> {
        let statements = split_statements_in_file(m.name, m.sql)?;
        if let Some(big) = statements
            .iter()
            .find(|s| s.text.len() > MAX_STATEMENT_BYTES)
        {
            return Err(Error::with_hint(
                ErrorCode::E_BACKEND,
                format!(
                    "{}: the statement at line {} is {} bytes; D1 refuses statements over 100 KB",
                    m.name,
                    big.line,
                    big.text.len()
                ),
                "split the statement, or load large data outside migrations",
            ));
        }
        Ok(statements)
    }

    fn insert_sql(&self, name: &str, is_transition: bool, in_transition_state: bool) -> String {
        ddl::seed_rows_sql(
            &self.table,
            &[MigrationRow::new(name, is_transition, in_transition_state)],
        )
    }

    /// Every statement and the row insert in one request: D1 commits them together or
    /// not at all (A25). D1 does not say which statement failed (T700 §3).
    fn run_transactional(
        &self,
        m: &MigrationToRun,
        statements: &[Statement],
        interrupt: &Interrupt,
    ) -> Result<RunOutcome> {
        interrupt.check()?;
        let mut sql = join(statements);
        sql.push_str(&self.insert_sql(m.name, m.is_transition, m.in_transition_state));
        self.request(&sql).map_err(|err| Error {
            message: format!(
                "{}: {} (D1 does not report which statement failed; nothing from this migration was applied)",
                m.name, err.message
            ),
            ..err
        })?;
        Ok(RunOutcome {
            statements: statements.len() as u32,
            committed: true,
        })
    }

    /// One request per statement, then the row: a failure keeps what already ran
    /// (Req 43), and the error says how much that was.
    fn run_autocommit(
        &self,
        m: &MigrationToRun,
        statements: &[Statement],
        interrupt: &Interrupt,
    ) -> Result<RunOutcome> {
        let total = statements.len() as u32;
        for (run, statement) in statements.iter().enumerate() {
            let run = run as u32;
            interrupt
                .check()
                .map_err(|source| partial_failure(m, source, run, total))?;
            self.request(&statement.text).map_err(|err| {
                let failure = Error {
                    message: format!(
                        "statement {}/{total} at line {} failed: {}",
                        run + 1,
                        statement.line,
                        err.message
                    ),
                    ..err
                };
                partial_failure(m, failure, run, total)
            })?;
        }

        self.insert_applied(m.name, m.is_transition, m.in_transition_state)
            .map_err(|source| partial_failure(m, source, total, total))?;
        Ok(RunOutcome {
            statements: total,
            committed: true,
        })
    }
}

impl<T: Transport> Backend for D1Backend<T> {
    fn location(&self) -> String {
        format!("d1://{}", self.database_name)
    }

    fn migrations_table_exists(&self) -> Result<bool> {
        let sql = format!(
            "SELECT COUNT(*) AS present FROM sqlite_master WHERE type = 'table' AND name = '{}';",
            self.table
        );
        let row = self.first_row(&sql, self.request(&sql)?, 0)?;
        match row.get("present").and_then(Value::as_i64) {
            Some(count) => Ok(count > 0),
            None => Err(self.malformed(&sql, "`present` is not a number")),
        }
    }

    fn create_migrations_table(&self) -> Result<()> {
        self.request(&ddl::create_table_sql(&self.table)).map(drop)
    }

    fn applied_rows(&self) -> Result<Vec<MigrationRow>> {
        let sql = ddl::select_applied_sql(&self.table);
        let results = self.request(&sql)?;
        let rows = results
            .into_iter()
            .next()
            .map(|r| r.rows)
            .unwrap_or_default();
        rows.into_iter()
            .map(|row| {
                let name = row
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| self.malformed(&sql, "a row has no text `name`"))?
                    .to_string();
                Ok(MigrationRow {
                    is_transition: flag(&row, "is_transition", &name)?,
                    in_transition_state: flag(&row, "in_transition_state", &name)?,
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
        self.request(&self.insert_sql(name, is_transition, in_transition_state))
            .map(drop)
    }

    fn remove_applied(&self, name: &str) -> Result<()> {
        let sql = format!("DELETE FROM {} WHERE name = '{}';", self.table, quote(name));
        self.request(&sql).map(drop)
    }

    fn set_in_transition_state(&self, name: &str, value: bool) -> Result<()> {
        let sql = format!(
            "UPDATE {} SET in_transition_state = {} WHERE name = '{}';\nSELECT changes() AS changed;",
            self.table,
            if value { "TRUE" } else { "FALSE" },
            quote(name)
        );
        let row = self.first_row(&sql, self.request(&sql)?, 1)?;
        if row.get("changed").and_then(Value::as_i64) == Some(0) {
            return Err(Error::with_hint(
                ErrorCode::E_BACKEND,
                format!("migrations row `{name}` not found in `{}`", self.table),
                "a transition is logged before its state is set; check the transition name",
            ));
        }
        Ok(())
    }

    fn run_sql(&self, sql: &str, opts: &RunOpts) -> Result<()> {
        let statements = split_statements_in_file("<sql>", sql)?;
        if opts.in_transaction {
            return self.request(&join(&statements)).map(drop);
        }
        statements
            .iter()
            .try_for_each(|statement| self.request(&statement.text).map(drop))
    }

    fn run_migration(&self, m: &MigrationToRun, interrupt: &Interrupt) -> Result<RunOutcome> {
        let statements = self.statements(m)?;
        if m.no_transaction {
            self.run_autocommit(m, &statements, interrupt)
        } else {
            self.run_transactional(m, &statements, interrupt)
        }
    }
}

/// Statements as one request body. The terminator goes on its own line so a statement
/// ending in a `--` comment cannot swallow it.
fn join(statements: &[Statement]) -> String {
    statements
        .iter()
        .map(|statement| format!("{}\n;\n", statement.text))
        .collect()
}

/// D1 returns `BOOLEAN` columns as `0`/`1` (T700 §3).
fn flag(row: &Map<String, Value>, column: &str, name: &str) -> Result<bool> {
    match row.get(column).and_then(Value::as_i64) {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(Error::with_hint(
            ErrorCode::E_BACKEND,
            format!(
                "migrations row `{name}` has `{column}` = {}, which is not 0 or 1",
                row.get(column).unwrap_or(&Value::Null)
            ),
            "repair the migrations table so its flag columns hold 0 or 1",
        )),
    }
}

fn quote(value: &str) -> String {
    value.replace('\'', "''")
}

/// The autocommit failure of Req 43, worded as [`super::sqlite::SqliteBackend`] words it.
fn partial_failure(m: &MigrationToRun, failure: Error, run: u32, total: u32) -> Error {
    if failure.code == ErrorCode::E_INTERRUPTED {
        return failure;
    }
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

#[cfg(test)]
mod tests {
    use super::fake::FakeTransport;
    use super::*;

    fn backend() -> (D1Backend<FakeTransport>, FakeTransport) {
        let fake = FakeTransport::new();
        let backend = D1Backend::new(fake.clone(), "app");
        backend.create_migrations_table().unwrap();
        (backend, fake)
    }

    fn requests_since(fake: &FakeTransport, before: usize) -> Vec<String> {
        fake.requests().split_off(before)
    }

    fn table_exists(fake: &FakeTransport, table: &str) -> bool {
        fake.with_connection(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
                [table],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
                > 0
        })
    }

    const THREE: &str = "CREATE TABLE a (x);\nCREATE TABLE b (x);\nCREATE TABLE c (x);\n";

    fn autocommit<'a>(name: &'a str, sql: &'a str) -> MigrationToRun<'a> {
        MigrationToRun {
            no_transaction: true,
            ..MigrationToRun::plain(name, sql)
        }
    }

    fn assert_no_transaction_control(fake: &FakeTransport) {
        for request in fake.requests() {
            let upper = request.to_uppercase();
            for word in ["BEGIN", "COMMIT", "ROLLBACK"] {
                assert!(!upper.contains(word), "`{word}` sent: {request}");
            }
        }
    }

    #[test]
    fn transactional_run_is_one_request() {
        let (backend, fake) = backend();
        let before = fake.requests().len();
        let outcome = backend
            .run_migration(
                &MigrationToRun::plain("0001_abc.sql", THREE),
                &Interrupt::for_testing(),
            )
            .unwrap();
        assert_eq!(outcome.statements, 3);

        let sent = requests_since(&fake, before);
        assert_eq!(sent.len(), 1, "{sent:?}");
        for part in [
            "CREATE TABLE a",
            "CREATE TABLE b",
            "CREATE TABLE c",
            "INSERT OR IGNORE",
        ] {
            assert!(sent[0].contains(part), "{part} missing from {}", sent[0]);
        }
        assert_eq!(backend.applied_rows().unwrap()[0].name, "0001_abc.sql");
        assert_no_transaction_control(&fake);
    }

    #[test]
    fn transactional_failure_leaves_nothing() {
        let (backend, fake) = backend();
        fake.fail_statement(2);
        let err = backend
            .run_migration(
                &MigrationToRun::plain("0001_abc.sql", THREE),
                &Interrupt::for_testing(),
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert!(err.message.contains("0001_abc.sql"), "{err}");
        assert!(
            err.message.contains("does not report which statement"),
            "{err}"
        );
        assert!(!table_exists(&fake, "a"));
        assert!(backend.applied_rows().unwrap().is_empty());
        assert_no_transaction_control(&fake);
    }

    #[test]
    fn autocommit_runs_one_request_per_statement() {
        let (backend, fake) = backend();
        let before = fake.requests().len();
        backend
            .run_migration(
                &autocommit("0001_abc.sql", THREE),
                &Interrupt::for_testing(),
            )
            .unwrap();
        assert_eq!(requests_since(&fake, before).len(), 4);
        assert_no_transaction_control(&fake);
    }

    #[test]
    fn autocommit_failure_keeps_earlier_statements() {
        let (backend, fake) = backend();
        fake.fail_statement(2);
        let err = backend
            .run_migration(
                &autocommit("0001_abc.sql", THREE),
                &Interrupt::for_testing(),
            )
            .unwrap_err();
        assert!(err.message.contains("after 1 of 3 statements"), "{err}");
        assert!(err.message.contains("statement 2/3"), "{err}");
        assert!(table_exists(&fake, "a"));
        assert!(!table_exists(&fake, "b"));
        assert!(backend.applied_rows().unwrap().is_empty());
        assert_no_transaction_control(&fake);
    }

    #[test]
    fn interrupt_before_send_sends_nothing() {
        let (backend, fake) = backend();
        let before = fake.requests().len();
        let interrupt = Interrupt::for_testing();
        interrupt.trigger();
        let err = backend
            .run_migration(&MigrationToRun::plain("0001_abc.sql", THREE), &interrupt)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::E_INTERRUPTED);
        assert!(requests_since(&fake, before).is_empty());
    }

    #[test]
    fn names_with_quotes_round_trip() {
        let (backend, _) = backend();
        backend.insert_applied("0001_o'brien", true, true).unwrap();
        backend
            .set_in_transition_state("0001_o'brien", false)
            .unwrap();
        assert_eq!(
            backend.applied_rows().unwrap(),
            vec![MigrationRow::new("0001_o'brien", true, false)]
        );
        backend.remove_applied("0001_o'brien").unwrap();
        assert!(backend.applied_rows().unwrap().is_empty());
    }

    #[test]
    fn oversized_statement_is_refused_before_sending() {
        let (backend, fake) = backend();
        let before = fake.requests().len();
        let prefix = "SELECT '";
        let sql = format!(
            "{prefix}{}'",
            "x".repeat(MAX_STATEMENT_BYTES + 1 - prefix.len() - 1)
        );
        assert_eq!(sql.len(), MAX_STATEMENT_BYTES + 1);
        let err = backend
            .run_migration(
                &MigrationToRun::plain("0001_big.sql", &sql),
                &Interrupt::for_testing(),
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert!(err.message.contains("100 KB"), "{err}");
        assert!(requests_since(&fake, before).is_empty());
    }

    #[test]
    fn table_existence_and_missing_rows() {
        let fake = FakeTransport::new();
        let backend = D1Backend::new(fake, "app").with_migrations_table("custom_table");
        assert!(!backend.migrations_table_exists().unwrap());
        backend.create_migrations_table().unwrap();
        assert!(backend.migrations_table_exists().unwrap());
        let err = backend
            .set_in_transition_state("0009_none.sql", false)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert_eq!(backend.location(), "d1://app");
    }

    #[test]
    fn a_trailing_comment_cannot_swallow_the_terminator() {
        let (backend, fake) = backend();
        backend
            .run_migration(
                &MigrationToRun::plain("0001_c.sql", "CREATE TABLE a (x) -- note"),
                &Interrupt::for_testing(),
            )
            .unwrap();
        assert!(table_exists(&fake, "a"));
        assert_eq!(backend.applied_rows().unwrap().len(), 1);
    }
}
