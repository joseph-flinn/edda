//! An in-memory [`Backend`] so plan and failure tests run without a database
//! (Tech Note 3).
//!
//! State lives behind `Arc<Mutex<..>>`: a test hands the fake to the code under test
//! and still inspects what it recorded afterwards. Nothing here understands SQL —
//! `run_sql` splits on `;` and fails on a substring marker, which keeps failure tests
//! deterministic. The statement splitter that ships is the SQLite one (T204).

use super::split::{Statement, split_statements_in_file};
use super::{Backend, MigrationRow, MigrationToRun, RunOpts, RunOutcome};
use crate::error::{Error, ErrorCode, Result};
use crate::signal::Interrupt;
use std::sync::{Arc, Mutex, MutexGuard};

/// What [`FakeBackend::create_migrations_table`] records; the fake has no configured
/// table name, so it names the default from `config` rather than a second copy of it
/// (Req 19), and real DDL text belongs to the backends.
fn create_table_marker() -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {}",
        crate::config::DEFAULT_MIGRATION_TABLE
    )
}

#[derive(Debug, Default)]
struct State {
    rows: Vec<MigrationRow>,
    /// Statements `run_sql` committed, in run order. Row writes are not statements
    /// here, so callers assert on `applied_rows` instead.
    committed: Vec<String>,
    /// Statements an aborted `run_sql` did not commit, in run order.
    discarded: Vec<String>,
    /// `applied_at` per row, in the order rows were logged: the fake has no
    /// `CURRENT_TIMESTAMP` default, so it stamps the insert itself (Tech Note 1).
    applied_at: Vec<(String, String)>,
    fail_on_statement: Option<String>,
    table_exists: bool,
}

/// `ON CONFLICT(name) DO NOTHING`, stamping `applied_at` the way the real table's
/// `DEFAULT CURRENT_TIMESTAMP` does (Tech Note 1).
fn apply_row(state: &mut State, name: &str, is_transition: bool, in_transition_state: bool) {
    if !state.rows.iter().any(|row| row.name == name) {
        state
            .rows
            .push(MigrationRow::new(name, is_transition, in_transition_state));
        state
            .applied_at
            .push((name.to_string(), crate::timestamp::now_utc()));
    }
}

/// A [`Backend`] backed by vectors, with knobs to force failures.
#[derive(Debug, Clone, Default)]
pub struct FakeBackend {
    state: Arc<Mutex<State>>,
}

impl FakeBackend {
    /// A fake with no migrations table, i.e. `edda init` has not run yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// A fake whose migrations table already exists, ready to take rows.
    pub fn with_migrations_table() -> Self {
        let fake = Self::new();
        fake.create_migrations_table()
            .expect("a fresh fake accepts create_migrations_table");
        fake
    }

    /// Make any `run_sql` statement containing `marker` fail. Case-sensitive substring.
    pub fn failing_on(self, marker: impl Into<String>) -> Self {
        self.set_fail_on_statement(Some(marker.into()));
        self
    }

    pub fn set_fail_on_statement(&self, marker: Option<String>) {
        self.lock().fail_on_statement = marker;
    }

    pub fn set_table_exists(&self, exists: bool) {
        self.lock().table_exists = exists;
    }

    /// Statements committed so far, in run order.
    pub fn statements(&self) -> Vec<String> {
        self.lock().committed.clone()
    }

    /// Statements that were run but not committed, oldest first.
    pub fn discarded(&self) -> Vec<String> {
        self.lock().discarded.clone()
    }
    /// The `applied_at` stamped when `name` was logged, or `None` with no such row.
    pub fn applied_at(&self, name: &str) -> Option<String> {
        self.lock()
            .applied_at
            .iter()
            .find(|(row, _)| row == name)
            .map(|(_, stamp)| stamp.clone())
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A poisoned lock means another test panicked mid-update; the fake holds no
        // invariant worth failing every later test over.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn require_table(&self) -> Result<()> {
        if self.lock().table_exists {
            Ok(())
        } else {
            Err(Error::with_hint(
                ErrorCode::E_BACKEND,
                "migrations table not found",
                "create it first: `edda init`, or create_migrations_table in tests",
            ))
        }
    }
}

impl Backend for FakeBackend {
    fn location(&self) -> String {
        "fake".to_string()
    }

    fn remove_applied(&self, name: &str) -> Result<()> {
        self.require_table()?;
        let mut state = self.lock();
        state.rows.retain(|row| row.name != name);
        state.applied_at.retain(|(row, _)| row != name);
        Ok(())
    }

    fn migrations_table_exists(&self) -> Result<bool> {
        Ok(self.lock().table_exists)
    }

    fn create_migrations_table(&self) -> Result<()> {
        let mut state = self.lock();
        if state.table_exists {
            return Ok(());
        }
        state.table_exists = true;
        state.committed.push(create_table_marker());
        Ok(())
    }

    fn applied_rows(&self) -> Result<Vec<MigrationRow>> {
        let mut rows = self.lock().rows.clone();
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(rows)
    }

    fn insert_applied(
        &self,
        name: &str,
        is_transition: bool,
        in_transition_state: bool,
    ) -> Result<()> {
        self.require_table()?;
        // The first row wins: flags are never updated.
        apply_row(&mut self.lock(), name, is_transition, in_transition_state);
        Ok(())
    }

    fn set_in_transition_state(&self, name: &str, value: bool) -> Result<()> {
        self.require_table()?;
        let mut state = self.lock();
        match state.rows.iter_mut().find(|row| row.name == name) {
            Some(row) => {
                row.in_transition_state = value;
                Ok(())
            }
            None => Err(Error::new(
                ErrorCode::E_BACKEND,
                format!("no migrations row named `{name}`"),
            )),
        }
    }

    fn run_sql(&self, sql: &str, opts: &RunOpts) -> Result<()> {
        let marker = self.lock().fail_on_statement.clone();
        let mut state = self.lock();
        let mut pending: Vec<String> = Vec::new();

        for statement in split_statements(sql) {
            if marker
                .as_deref()
                .is_some_and(|marker| statement.contains(marker))
            {
                // A transactional run leaves nothing behind; an autocommit run keeps
                // the statements that already landed (Req 43).
                if opts.in_transaction {
                    state.discarded.append(&mut pending);
                }
                state.discarded.push(statement.clone());
                return Err(Error::with_hint(
                    ErrorCode::E_BACKEND,
                    format!("statement failed: {statement}"),
                    format!(
                        "fake backend is set to fail on statements containing `{}`",
                        marker.as_deref().unwrap_or_default()
                    ),
                ));
            }

            if opts.in_transaction {
                pending.push(statement);
            } else {
                state.committed.push(statement);
            }
        }

        state.committed.append(&mut pending);
        Ok(())
    }

    fn run_migration(&self, m: &MigrationToRun, interrupt: &Interrupt) -> Result<RunOutcome> {
        let statements = split_statements_in_file(m.name, m.sql)?;
        let total = statements.len() as u32;
        let marker = self.lock().fail_on_statement.clone();

        let mut state = self.lock();
        let mut pending: Vec<String> = Vec::new();
        let mut run = 0u32;
        for statement in &statements {
            let outcome = interrupt
                .check()
                .and_then(|()| statement_result(statement, marker.as_deref()));
            if let Err(failure) = outcome {
                if m.no_transaction {
                    state.discarded.push(statement.text.clone());
                    return Err(partial_failure(failure, run, total));
                }
                state.discarded.append(&mut pending);
                state.discarded.push(statement.text.clone());
                return Err(failure);
            }

            if m.no_transaction {
                state.committed.push(statement.text.clone());
            } else {
                pending.push(statement.text.clone());
            }
            run += 1;
        }

        // The row write is the fake's `INSERT OR IGNORE`; its table check is the
        // only way it can fail, and a transactional failure discards everything.
        if !state.table_exists {
            if !m.no_transaction {
                state.discarded.append(&mut pending);
            }
            return Err(partial_failure(
                Error::with_hint(
                    ErrorCode::E_BACKEND,
                    "migrations table not found",
                    "create it first: `edda init`, or create_migrations_table in tests",
                ),
                run,
                total,
            ));
        }

        apply_row(&mut state, m.name, m.is_transition, m.in_transition_state);
        state.committed.append(&mut pending);

        Ok(RunOutcome {
            statements: run,
            committed: true,
        })
    }
}

/// Whether `marker` makes this statement fail, in the shape `run_sql` uses.
fn statement_result(statement: &Statement, marker: Option<&str>) -> Result<()> {
    match marker.filter(|marker| statement.text.contains(marker)) {
        Some(marker) => Err(Error::with_hint(
            ErrorCode::E_BACKEND,
            format!("statement failed: {}", statement.text),
            format!("fake backend is set to fail on statements containing `{marker}`"),
        )),
        None => Ok(()),
    }
}

/// Autocommit keeps the statements that already ran, so the count travels in
/// the message: a partial application must be made idempotent (Req 43).
fn partial_failure(failure: Error, run: u32, total: u32) -> Error {
    Error {
        message: format!("{} after {run} of {total} statements", failure.message),
        hint: Some(
            "the migration ran outside a transaction: make it idempotent before running `edda apply` again"
                .to_string(),
        ),
        ..failure
    }
}

/// Deliberately naive: `;` separators, comments and quoting are the SQLite splitter's
/// problem (T204). Empty statements are dropped.
fn split_statements(sql: &str) -> Vec<String> {
    sql.split(';')
        .map(str::trim)
        .filter(|statement| !statement.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::FakeBackend;
    use crate::db::{Backend, MigrationRow, MigrationToRun, RunOpts};
    use crate::error::ErrorCode;
    use crate::signal::Interrupt;
    use std::sync::Arc;

    #[test]
    fn run_migration_commits_statements_and_row() {
        let fake = FakeBackend::with_migrations_table();

        let outcome = fake
            .run_migration(
                &MigrationToRun {
                    is_transition: true,
                    in_transition_state: true,
                    ..MigrationToRun::plain("0001_transition", "CREATE TABLE t (a); SELECT 1;")
                },
                &Interrupt::for_testing(),
            )
            .unwrap();

        assert_eq!(outcome.statements, 2);
        assert!(outcome.committed);
        assert_eq!(
            fake.applied_rows().unwrap(),
            vec![MigrationRow::new("0001_transition", true, true)]
        );
        assert_eq!(
            fake.statements(),
            [
                "CREATE TABLE IF NOT EXISTS edda_migrations",
                "CREATE TABLE t (a)",
                "SELECT 1",
            ]
        );
    }

    #[test]
    fn run_migration_failure_rolls_back_rows() {
        let fake = FakeBackend::with_migrations_table().failing_on("BOOM");
        fake.insert_applied("0001_add_users", false, false).unwrap();

        let err = fake
            .run_migration(
                &MigrationToRun::plain("0002_broken", "CREATE TABLE t (a); BOOM; SELECT 3;"),
                &Interrupt::for_testing(),
            )
            .unwrap_err();

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert_eq!(err.message, "statement failed: BOOM");
        assert_eq!(fake.discarded(), ["CREATE TABLE t (a)", "BOOM"]);
        assert!(
            !fake.statements().iter().any(|s| s.contains("BOOM")),
            "the aborted run reached the statement log"
        );
        assert_eq!(
            fake.applied_rows().unwrap(),
            vec![MigrationRow::new("0001_add_users", false, false)],
            "the failed run wrote no row"
        );
    }

    #[test]
    fn run_migration_autocommit_failure_keeps_statements_and_counts_them() {
        let fake = FakeBackend::with_migrations_table().failing_on("BOOM");

        let err = fake
            .run_migration(
                &MigrationToRun {
                    no_transaction: true,
                    ..MigrationToRun::plain("0001_partial", "SELECT 1; SELECT 2; BOOM;")
                },
                &Interrupt::for_testing(),
            )
            .unwrap_err();

        assert!(
            err.message.contains("after 2 of 3 statements"),
            "message omits the run count: {}",
            err.message
        );
        assert_eq!(
            fake.applied_rows().unwrap(),
            Vec::new(),
            "a failed run never logs its row"
        );
    }

    #[test]
    fn run_migration_stops_on_interrupt() {
        let fake = FakeBackend::with_migrations_table();
        let interrupt = Interrupt::for_testing();
        interrupt.trigger();

        let err = fake
            .run_migration(
                &MigrationToRun::plain("0001_add_users", "SELECT 1;"),
                &interrupt,
            )
            .unwrap_err();

        assert_eq!(err.code, ErrorCode::E_INTERRUPTED);
        assert!(fake.applied_rows().unwrap().is_empty());
        assert_eq!(fake.discarded(), ["SELECT 1"]);
    }

    #[test]
    fn insert_then_read_back() {
        let fake = FakeBackend::with_migrations_table();

        // Inserted out of name order; `applied_rows` answers in `name` order.
        fake.insert_applied("0002_transition_0001_add_users", true, true)
            .unwrap();
        fake.insert_applied("0001_add_users", false, false).unwrap();

        assert_eq!(
            fake.applied_rows().unwrap(),
            vec![
                MigrationRow::new("0001_add_users", false, false),
                MigrationRow::new("0002_transition_0001_add_users", true, true),
            ]
        );
    }

    #[test]
    fn set_in_transition_state_updates_only_target_row() {
        let fake = FakeBackend::with_migrations_table();
        fake.insert_applied("0001_add_users", false, false).unwrap();
        fake.insert_applied("0002_transition_0001_add_users", true, true)
            .unwrap();

        fake.set_in_transition_state("0002_transition_0001_add_users", false)
            .unwrap();

        assert_eq!(
            fake.applied_rows().unwrap(),
            vec![
                MigrationRow::new("0001_add_users", false, false),
                MigrationRow::new("0002_transition_0001_add_users", true, false),
            ]
        );
    }

    #[test]
    fn run_sql_records_statements_and_fails_on_marker() {
        let fake = FakeBackend::with_migrations_table().failing_on("BOOM");
        fake.insert_applied("0001_add_users", false, false).unwrap();

        fake.run_sql(
            "CREATE TABLE users (id INTEGER); INSERT INTO users VALUES (1)",
            &RunOpts::TRANSACTIONAL,
        )
        .unwrap();
        assert_eq!(
            fake.statements(),
            [
                "CREATE TABLE IF NOT EXISTS edda_migrations",
                "CREATE TABLE users (id INTEGER)",
                "INSERT INTO users VALUES (1)",
            ]
        );

        let err = fake
            .run_sql("SELECT 1; BOOM", &RunOpts::TRANSACTIONAL)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert_eq!(fake.discarded(), ["SELECT 1", "BOOM"]);
        // The composite never committed: the aborted run is not in the statement log
        // and the applied rows are exactly what they were before it.
        assert!(!fake.statements().iter().any(|s| s.contains("BOOM")));
        assert_eq!(
            fake.applied_rows().unwrap(),
            vec![MigrationRow::new("0001_add_users", false, false)]
        );
    }

    #[test]
    fn autocommit_run_keeps_statements_that_already_ran() {
        let fake = FakeBackend::new().failing_on("BOOM");

        let err = fake
            .run_sql("CREATE TABLE t (a); BOOM; SELECT 3", &RunOpts::AUTOCOMMIT)
            .unwrap_err();

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert_eq!(fake.statements(), ["CREATE TABLE t (a)"]);
        assert_eq!(fake.discarded(), ["BOOM"]);
    }

    #[test]
    fn insert_applied_is_idempotent_on_duplicate_name() {
        let fake = FakeBackend::with_migrations_table();
        fake.insert_applied("0001_add_users", false, false).unwrap();
        fake.insert_applied("0001_add_users", true, true).unwrap();

        assert_eq!(
            fake.applied_rows().unwrap(),
            vec![MigrationRow::new("0001_add_users", false, false)]
        );
    }

    #[test]
    fn create_migrations_table_is_idempotent() {
        let fake = FakeBackend::new();
        assert!(!fake.migrations_table_exists().unwrap());

        fake.create_migrations_table().unwrap();
        fake.create_migrations_table().unwrap();

        assert!(fake.migrations_table_exists().unwrap());
        assert_eq!(fake.statements().len(), 1);
    }

    #[test]
    fn set_in_transition_state_missing_row_is_backend_error() {
        let fake = FakeBackend::with_migrations_table();

        let err = fake
            .set_in_transition_state("0009_missing", false)
            .unwrap_err();

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert!(err.message.contains("0009_missing"), "{}", err.message);
    }

    #[test]
    fn row_writes_require_the_migrations_table() {
        let fake = FakeBackend::new();

        for code in [
            fake.insert_applied("0001_add_users", false, false)
                .unwrap_err()
                .code,
            fake.set_in_transition_state("0001_add_users", true)
                .unwrap_err()
                .code,
        ] {
            assert_eq!(code, ErrorCode::E_BACKEND);
        }
        assert!(fake.applied_rows().unwrap().is_empty());
    }

    #[test]
    fn state_is_shared_through_arc_and_reads_as_mutable() {
        let fake = Arc::new(FakeBackend::with_migrations_table());
        let other = Arc::clone(&fake);

        other.run_sql("SELECT 1", &RunOpts::TRANSACTIONAL).unwrap();
        other
            .insert_applied("0001_add_users", false, false)
            .unwrap();

        assert_eq!(fake.statements().len(), 2);
        assert_eq!(fake.applied_rows().unwrap().len(), 1);
    }

    #[test]
    fn applied_at_is_stamped_when_a_row_is_logged() {
        let fake = FakeBackend::with_migrations_table();
        assert!(fake.applied_at("0001_add_users").is_none());

        fake.insert_applied("0001_add_users", false, false).unwrap();
        let stamped = fake
            .applied_at("0001_add_users")
            .expect("logging a row stamps it");
        assert!(!stamped.trim().is_empty(), "{stamped:?}");

        fake.insert_applied("0001_add_users", true, true).unwrap();
        assert_eq!(
            fake.applied_at("0001_add_users").as_deref(),
            Some(stamped.as_str()),
            "a duplicate leaves the logged row alone"
        );
    }
}
