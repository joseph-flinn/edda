//! The assertions are written once against [`Backend`]; each backend supplies a factory
//! and one `conformance_tests!` call. Where backends legitimately differ (transactional
//! versus `no_transaction` runs) the assertion takes the expectation as a parameter.

use edda::db::d1::D1Backend;
use edda::db::d1::fake::FakeTransport;
use edda::db::fake::FakeBackend;
use edda::db::sqlite::SqliteBackend;
use edda::db::{Backend, MigrationRow, MigrationToRun};
use edda::error::ErrorCode;
use edda::signal::Interrupt;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use tempfile::TempDir;

/// SQLite and D1 reject the duplicate column unaided; the fake fails on this marker once
/// armed.
const FAIL_MARKER: &str = "edda-conformance-fails-here";
const FAILING_INDEX: u32 = 3;

fn effect(index: u32) -> String {
    format!("conf_effect_{index}")
}

fn body(count: u32) -> String {
    (1..=count)
        .map(|index| format!("CREATE TABLE {} (id INTEGER);\n", effect(index)))
        .collect()
}

fn failing_body(good: u32) -> String {
    assert_eq!(good + 1, FAILING_INDEX);
    format!(
        "{}-- {FAIL_MARKER}\nCREATE TABLE {} (id INTEGER, id INTEGER);\n",
        body(good),
        effect(FAILING_INDEX)
    )
}

/// `Interrupt::for_testing` is `#[cfg(test)]`, so integration tests use the default.
fn uninterrupted() -> Interrupt {
    Interrupt::default()
}

fn autocommit<'a>(name: &'a str, sql: &'a str) -> MigrationToRun<'a> {
    let mut migration = MigrationToRun::plain(name, sql);
    migration.no_transaction = true;
    migration
}

trait BackendFactory {
    type Backend: Backend;

    fn create(&self) -> Self::Backend;

    fn effect_visible(backend: &Self::Backend, name: &str) -> bool;

    fn arm_failure(_backend: &Self::Backend) {}

    /// The one column [`MigrationRow`] does not carry, so it is read from the backend.
    fn applied_at(backend: &Self::Backend, name: &str) -> Option<String>;
}

fn conformance<F: BackendFactory>(factory: F, assertion: impl FnOnce(&F::Backend)) {
    assertion(&factory.create());
}

fn rows(backend: &impl Backend) -> Vec<MigrationRow> {
    backend.applied_rows().unwrap()
}

fn applied_names(backend: &impl Backend) -> Vec<String> {
    rows(backend).into_iter().map(|row| row.name).collect()
}

fn flags(backend: &impl Backend, name: &str) -> (bool, bool) {
    let row = rows(backend)
        .into_iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("no migrations row named `{name}`"));
    (row.is_transition, row.in_transition_state)
}

fn assert_effects_visible<F: BackendFactory>(backend: &F::Backend, count: u32) {
    for index in 1..=count {
        assert!(
            F::effect_visible(backend, &effect(index)),
            "`{}` did not take effect",
            effect(index)
        );
    }
}

fn migrations_table_lifecycle<F: BackendFactory>(backend: &F::Backend) {
    assert!(
        !backend.migrations_table_exists().unwrap(),
        "a backend no `edda init` has run against has no migrations table"
    );

    backend.create_migrations_table().unwrap();
    assert!(backend.migrations_table_exists().unwrap());

    backend.create_migrations_table().unwrap();
    assert!(
        backend.migrations_table_exists().unwrap(),
        "creating an existing migrations table is a no-op"
    );
}

fn applied_rows_empty_on_fresh_table<F: BackendFactory>(backend: &F::Backend) {
    backend.create_migrations_table().unwrap();
    assert!(
        backend.applied_rows().unwrap().is_empty(),
        "a fresh migrations table is empty"
    );
}

fn insert_applied_round_trip<F: BackendFactory>(backend: &F::Backend) {
    backend.create_migrations_table().unwrap();
    backend.insert_applied("0002_second", true, false).unwrap();
    backend.insert_applied("0001_first", false, true).unwrap();

    assert_eq!(applied_names(backend), ["0001_first", "0002_second"]);
    assert_eq!(flags(backend, "0001_first"), (false, true));
    assert_eq!(flags(backend, "0002_second"), (true, false));
}

/// The first row is not rewritten either: it records that the name ran.
fn duplicate_insert_keeps_one_row<F: BackendFactory>(backend: &F::Backend) {
    backend.create_migrations_table().unwrap();
    backend.insert_applied("0001_once", false, false).unwrap();
    backend.insert_applied("0001_once", true, true).unwrap();

    assert_eq!(applied_names(backend), ["0001_once"]);
    assert_eq!(flags(backend, "0001_once"), (false, false));
}

fn set_in_transition_state_round_trip<F: BackendFactory>(backend: &F::Backend) {
    backend.create_migrations_table().unwrap();
    backend.insert_applied("0001_base", true, true).unwrap();
    assert_eq!(flags(backend, "0001_base"), (true, true));

    backend.set_in_transition_state("0001_base", false).unwrap();
    assert_eq!(flags(backend, "0001_base"), (true, false));

    let error = backend
        .set_in_transition_state("9999_absent", true)
        .expect_err("no row means no update");
    assert_eq!(error.code, ErrorCode::E_BACKEND);
    assert!(error.message.contains("9999_absent"), "{error:?}");
    assert_eq!(
        flags(backend, "0001_base"),
        (true, false),
        "the failed update touched nothing else"
    );
}

fn run_migration_transactional_success<F: BackendFactory>(backend: &F::Backend) {
    backend.create_migrations_table().unwrap();
    let sql = body(3);
    let migration = MigrationToRun::plain("0001_conformance_transactional", &sql);

    let outcome = backend.run_migration(&migration, &uninterrupted()).unwrap();
    assert_eq!(outcome.statements, 3);
    assert!(outcome.committed);

    assert_effects_visible::<F>(backend, 3);
    assert_eq!(applied_names(backend), ["0001_conformance_transactional"]);
    assert_eq!(
        flags(backend, "0001_conformance_transactional"),
        (false, false)
    );
}

/// `false` is the transactional contract: a failure leaves no effect and no row. `true`
/// is `no_transaction`: statements before the failure stay applied and the message says
/// how many ran. One function, two callers, so neither behaviour can go soft.
type ExpectedPartialCommit = bool;

fn run_migration_failure<F: BackendFactory>(backend: &F::Backend, partial: ExpectedPartialCommit) {
    backend.create_migrations_table().unwrap();
    F::arm_failure(backend);

    let sql = failing_body(2);
    let transactional = MigrationToRun::plain("0001_conformance_failure", &sql);
    let outside = autocommit("0001_conformance_failure", &sql);
    let error = backend
        .run_migration(
            if partial { &outside } else { &transactional },
            &uninterrupted(),
        )
        .expect_err("the failing statement must fail");

    assert_eq!(error.code, ErrorCode::E_BACKEND);
    for index in 1..=FAILING_INDEX {
        let expected = partial && index < FAILING_INDEX;
        assert_eq!(
            F::effect_visible(backend, &effect(index)),
            expected,
            "`{}` visibility for a partial commit of `{partial}`",
            effect(index)
        );
    }
    assert!(
        backend.applied_rows().unwrap().is_empty(),
        "a failed migration logs no row"
    );
    assert_eq!(
        error.message.contains("after 2 of 3 statements"),
        partial,
        "only a run that left changes behind says how far it got"
    );
    assert_eq!(
        error
            .hint
            .as_deref()
            .is_some_and(|hint| hint.contains("idempotent")),
        partial,
        "only a partial commit is told to make the migration idempotent"
    );
}

fn run_migration_transactional_failure<F: BackendFactory>(backend: &F::Backend) {
    run_migration_failure::<F>(backend, false);
}

fn run_migration_autocommit_failure<F: BackendFactory>(backend: &F::Backend) {
    run_migration_failure::<F>(backend, true);
}

fn run_migration_autocommit_success<F: BackendFactory>(backend: &F::Backend) {
    backend.create_migrations_table().unwrap();
    let sql = body(3);
    let migration = autocommit("0001_conformance_autocommit", &sql);

    let outcome = backend.run_migration(&migration, &uninterrupted()).unwrap();
    assert_eq!(outcome.statements, 3, "the count is every statement run");
    assert!(outcome.committed);

    assert_effects_visible::<F>(backend, 3);
    assert_eq!(
        flags(backend, "0001_conformance_autocommit"),
        (false, false)
    );
}

fn applied_at_is_recorded<F: BackendFactory>(backend: &F::Backend) {
    backend.create_migrations_table().unwrap();
    assert_eq!(
        F::applied_at(backend, "0001_applied_at"),
        None,
        "nothing has been logged yet"
    );
    backend
        .insert_applied("0001_applied_at", false, false)
        .unwrap();

    let row = rows(backend).pop().expect("the row just inserted");
    let stamped = F::applied_at(backend, &row.name);
    assert!(
        stamped
            .as_deref()
            .is_some_and(|stamp| !stamp.trim().is_empty()),
        "applied_at is NOT NULL and defaults to the insert time, got {stamped:?}"
    );
}

/// `open` is re-checked on every fixture because it must never fabricate a database.
#[derive(Default)]
struct SqliteFactory;

fn sqlite_root() -> &'static Path {
    static ROOT: OnceLock<TempDir> = OnceLock::new();
    ROOT.get_or_init(|| TempDir::new().expect("temp dir for the SQLite conformance suite"))
        .path()
}

impl BackendFactory for SqliteFactory {
    type Backend = SqliteBackend;

    fn create(&self) -> SqliteBackend {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = sqlite_root().join(format!(
            "{}-{}.sqlite",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));

        drop(SqliteBackend::create(&path).expect("`create` writes a new database file"));

        let absent = path.with_extension("absent");
        let error = SqliteBackend::open(&absent).expect_err("`open` must not create a database");
        assert_eq!(error.code, ErrorCode::E_BACKEND, "{error:?}");
        assert!(
            !absent.exists(),
            "`open` created the database `{}`",
            absent.display()
        );

        SqliteBackend::open(&path).expect("`open` connects to the file `create` wrote")
    }

    fn effect_visible(backend: &SqliteBackend, name: &str) -> bool {
        let sql =
            format!("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '{name}'");
        backend
            .connection()
            .query_row(&sql, [], |row| row.get::<_, i64>(0))
            .unwrap_or_default()
            > 0
    }

    fn applied_at(backend: &SqliteBackend, name: &str) -> Option<String> {
        // Whichever table carries the column, so the probe repeats no configured table name.
        let table: String = backend
            .connection()
            .query_row(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND EXISTS \
                 (SELECT 1 FROM pragma_table_info(sqlite_master.name) WHERE name = 'applied_at')",
                [],
                |row| row.get(0),
            )
            .ok()?;
        backend
            .connection()
            .query_row(
                &format!("SELECT applied_at FROM {table} WHERE name = '{name}'"),
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
    }
}

#[derive(Default)]
struct FakeFactory;

impl BackendFactory for FakeFactory {
    type Backend = FakeBackend;

    fn create(&self) -> FakeBackend {
        FakeBackend::new()
    }

    fn effect_visible(backend: &FakeBackend, name: &str) -> bool {
        backend
            .statements()
            .iter()
            .any(|statement| statement.contains(name))
    }

    fn arm_failure(backend: &FakeBackend) {
        backend.set_fail_on_statement(Some(FAIL_MARKER.to_string()));
    }

    fn applied_at(backend: &FakeBackend, name: &str) -> Option<String> {
        backend.applied_at(name)
    }
}

#[derive(Default)]
struct D1Factory;

impl BackendFactory for D1Factory {
    type Backend = D1Backend<FakeTransport>;

    fn create(&self) -> Self::Backend {
        D1Backend::new(FakeTransport::new(), "conformance")
    }

    fn effect_visible(backend: &Self::Backend, name: &str) -> bool {
        backend.transport().with_connection(|connection| {
            connection
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [name],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap_or_default()
                > 0
        })
    }

    fn applied_at(backend: &Self::Backend, name: &str) -> Option<String> {
        backend.transport().with_connection(|connection| {
            let table: String = connection
                .query_row(
                    "SELECT name FROM sqlite_master WHERE type = 'table' AND EXISTS \
                     (SELECT 1 FROM pragma_table_info(sqlite_master.name) WHERE name = 'applied_at')",
                    [],
                    |row| row.get(0),
                )
                .ok()?;
            connection
                .query_row(
                    &format!("SELECT applied_at FROM {table} WHERE name = ?1"),
                    [name],
                    |row| row.get::<_, String>(0),
                )
                .ok()
        })
    }
}

macro_rules! conformance_tests {
    ($factory:ty => $($assertion:ident),+ $(,)?) => {
        $(
            #[test]
            fn $assertion() {
                conformance(<$factory>::default(), super::$assertion::<$factory>);
            }
        )+
    };
}

mod sqlite {
    use super::*;

    conformance_tests!(
        SqliteFactory => migrations_table_lifecycle,
        applied_rows_empty_on_fresh_table,
        insert_applied_round_trip,
        duplicate_insert_keeps_one_row,
        set_in_transition_state_round_trip,
        run_migration_transactional_success,
        run_migration_transactional_failure,
        run_migration_autocommit_success,
        run_migration_autocommit_failure,
        applied_at_is_recorded,
    );
}

mod fake {
    use super::*;

    conformance_tests!(
        FakeFactory => migrations_table_lifecycle,
        applied_rows_empty_on_fresh_table,
        insert_applied_round_trip,
        duplicate_insert_keeps_one_row,
        set_in_transition_state_round_trip,
        run_migration_transactional_success,
        run_migration_transactional_failure,
        run_migration_autocommit_success,
        run_migration_autocommit_failure,
        applied_at_is_recorded,
    );
}

mod d1 {
    use super::*;

    conformance_tests!(
        D1Factory => migrations_table_lifecycle,
        applied_rows_empty_on_fresh_table,
        insert_applied_round_trip,
        duplicate_insert_keeps_one_row,
        set_in_transition_state_round_trip,
        run_migration_transactional_success,
        run_migration_transactional_failure,
        run_migration_autocommit_success,
        run_migration_autocommit_failure,
        applied_at_is_recorded,
    );
}
