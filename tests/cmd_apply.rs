//! `edda apply` on the happy path (T406; Design 2.a-2.c, Req 10, 25, 43).
//!
//! Every project here is a real `edda init` project whose database already holds the
//! migrations table and the row for `0000_init_migrator`: `apply` exits 4 while that
//! table is missing (Req 31), so the fixture applies the migrator out of band.

mod common;

use std::path::Path;

use common::{Folder, Project, assert_code, edda, stderr_str, stdout_json};
use rusqlite::Connection;

const MIGRATOR: &str = "migrations/0000_init_migrator.sql";
const MIGRATOR_ROW: &str = "0000_init_migrator.sql";
const TABLE: &str = "edda_migrations";

mod apply {
    use super::*;

    /// Criterion 1: pending migrations run in index order, not in the order their
    /// files were written, and each one is logged as it commits.
    #[test]
    fn applies_pending_in_index_order() {
        let project = initialised(TABLE);
        project.write_migration(Folder::Migrations, "0002_b.sql", &table_sql("b"));
        project.write_migration(Folder::Migrations, "0001_a.sql", &table_sql("a"));

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 0);

        let text = stdout(&output);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "applied 0001_a.sql",
                "applied 0002_b.sql",
                "applied 2 migration(s)"
            ],
            "stdout: {}",
            stdout(&output)
        );
        assert_eq!(
            project.table_rows(),
            vec![row(MIGRATOR_ROW), row("0001_a.sql"), row("0002_b.sql")]
        );
        assert_eq!(
            flags(&project.sqlite_path(), TABLE),
            vec![
                (MIGRATOR_ROW.to_string(), 0, 0),
                ("0001_a.sql".to_string(), 0, 0),
                ("0002_b.sql".to_string(), 0, 0)
            ],
            "a plain migration logs 0 for both flags"
        );
    }

    /// Criterion 2: the migration's own DDL reaches the database.
    #[test]
    fn creates_schema_described_by_migration() {
        let project = initialised(TABLE);
        project.write_migration(
            Folder::Migrations,
            "0001_add_users.sql",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT);",
        );

        assert_code(&edda(project.path(), &["apply"]), 0);

        let columns: Vec<String> = column_names(&project.sqlite_path(), "users");
        assert_eq!(columns, ["id", "email"]);
    }

    /// Criterion 3: an applied migration is never run twice, and an idle run is a
    /// successful, explicit no-op.
    #[test]
    fn is_idempotent() {
        let project = initialised(TABLE);
        project.write_migration(Folder::Migrations, "0001_a.sql", &table_sql("a"));

        assert_code(&edda(project.path(), &["apply"]), 0);
        let rows = count(&project.sqlite_path(), TABLE);

        let second = edda(project.path(), &["apply"]);
        assert_code(&second, 0);
        assert!(stdout(&second).contains("nothing to apply"), "{second:?}");
        assert_eq!(count(&project.sqlite_path(), TABLE), rows);
    }

    /// Criterion 4: the applied rows, not the index sequence, decide what is next.
    #[test]
    fn stops_at_applied_row_not_at_index_gap() {
        let project = initialised(TABLE);
        project.write_migration(Folder::Migrations, "0001_a.sql", &table_sql("a"));
        assert_code(&edda(project.path(), &["apply"]), 0);

        project.write_migration(Folder::Migrations, "0003_c.sql", &table_sql("c"));
        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 0);
        assert_eq!(
            stdout(&output),
            "applied 0003_c.sql\napplied 1 migration(s)\n"
        );
        assert_eq!(
            project.table_rows(),
            vec![row(MIGRATOR_ROW), row("0001_a.sql"), row("0003_c.sql")]
        );
    }

    /// Criterion 5 (Req 31): a database without the migrations table is not
    /// initialized, and nothing of the run is printed first.
    #[test]
    fn missing_migrations_table_exits_4() {
        let project = Project::new();
        assert_code(&edda(project.path(), &["init"]), 0);
        Connection::open(project.sqlite_path()).expect("create an empty dev.db");

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 4);
        assert!(stderr_str(&output).contains("edda init"), "{output:?}");
        assert!(
            !stdout(&output).contains("applied"),
            "stdout: {}",
            stdout(&output)
        );
    }

    /// Criterion 6 (Req 39): `apply` opens the configured file and never creates it.
    #[test]
    fn bad_db_path_exits_9() {
        let project = Project::with_config(&sqlite_yaml("absent/dev.db"));
        assert_code(&edda(project.path(), &["init"]), 0);

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 9);
        assert!(
            stderr_str(&output).contains("absent/dev.db"),
            "stderr: {}",
            stderr_str(&output)
        );
        assert!(
            !project.path().join("absent/dev.db").exists(),
            "a failed connection must not create the database"
        );
    }

    /// Criterion 7 (A10): a backend `edda` cannot connect to is `E_BACKEND` (9).
    #[test]
    fn unsupported_backend_exits_9() {
        let yaml = "\
edda: 1
dir: .
migration_table: edda_migrations
database:
  backend: postgres
  sqlite: { path: ./dev.db }
  postgres: { url_env: EDDA_DATABASE_URL }
";
        let project = Project::with_config(yaml);
        assert_code(&edda(project.path(), &["init"]), 0);

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 9);
        assert!(
            stderr_str(&output).contains("unsupported"),
            "stderr: {}",
            stderr_str(&output)
        );
        assert!(stderr_str(&output).contains("postgres"), "{output:?}");
    }

    /// Criterion 8: the configured table is the one written to, and no
    /// `edda_migrations` table appears beside it.
    #[test]
    fn custom_table_name_is_used() {
        let yaml = "\
edda: 1
dir: .
migration_table: custom_migrations
database:
  backend: sqlite
  sqlite: { path: ./dev.db }
";
        let project = Project::with_config(yaml);
        assert_code(&edda(project.path(), &["init"]), 0);
        seed_migrator(&project, "custom_migrations");
        project.write_migration(Folder::Migrations, "0001_a.sql", &table_sql("a"));

        assert_code(&edda(project.path(), &["apply"]), 0);

        assert_eq!(
            names_in(&project.sqlite_path(), "custom_migrations"),
            [MIGRATOR_ROW, "0001_a.sql"]
        );
        assert!(
            !table_names(&project.sqlite_path())
                .iter()
                .any(|t| t == TABLE),
            "`{TABLE}` must not exist beside the configured table"
        );
    }

    /// Criterion 9 (A11): SQLite writes `applied_at`; `edda` never leaves it null.
    #[test]
    fn applied_at_is_set_by_the_database() {
        let project = initialised(TABLE);
        project.write_migration(Folder::Migrations, "0001_a.sql", &table_sql("a"));
        project.write_migration(Folder::Migrations, "0002_b.sql", &table_sql("b"));

        assert_code(&edda(project.path(), &["apply"]), 0);
        assert_eq!(count(&project.sqlite_path(), TABLE), 3);

        let missing = query(
            &project.sqlite_path(),
            &format!("SELECT name FROM {TABLE} WHERE applied_at IS NULL"),
        );
        assert!(missing.is_empty(), "rows without applied_at: {missing:?}");
    }

    /// A21: `--json` prints exactly one object and no progress lines.
    #[test]
    fn json_run_prints_one_object() {
        let project = initialised(TABLE);
        project.write_migration(Folder::Migrations, "0002_b.sql", &table_sql("b"));
        project.write_migration(Folder::Migrations, "0001_a.sql", &table_sql("a"));

        let output = edda(project.path(), &["apply", "--json"]);
        assert_code(&output, 0);
        assert_eq!(stdout(&output).lines().count(), 1, "{output:?}");

        let value = stdout_json(&output);
        assert_eq!(value["ok"], true);
        assert_eq!(value["applied"][0], "0001_a.sql");
        assert_eq!(value["applied"][1], "0002_b.sql");
    }
}

/// An initialized project whose database is ready for `edda apply`: the migrator file
/// `init` wrote has been run, and its row logged.
fn initialised(table: &str) -> Project {
    let project = Project::new();
    assert_code(&edda(project.path(), &["init"]), 0);
    seed_migrator(&project, table);
    project
}

fn seed_migrator(project: &Project, table: &str) {
    let path = project.path().join(MIGRATOR);
    let sql = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("read `{}`: {err}", path.display()));
    let conn = Connection::open(project.sqlite_path()).expect("open dev.db");
    conn.execute_batch(&sql)
        .expect("run 0000_init_migrator.sql");
    conn.execute(
        &format!(
            "INSERT INTO {table} (name, is_transition, in_transition_state) \
         VALUES (?1, FALSE, FALSE)"
        ),
        rusqlite::params![MIGRATOR_ROW],
    )
    .expect("log the migrator row");
}

/// `apply` reads `database.sqlite.path` relative to the project root (A5); the path
/// only has to be wrong here, not reachable.
fn sqlite_yaml(path: &str) -> String {
    format!(
        "edda: 1\ndir: .\nmigration_table: edda_migrations\ndatabase:\n  backend: sqlite\n  \
         sqlite: {{ path: {path} }}\n"
    )
}

/// The body of a migration that only creates a table.
fn table_sql(name: &str) -> String {
    format!("CREATE TABLE {name} (id INTEGER);")
}

fn row(name: &str) -> (String, String, String) {
    (name.to_string(), "false".to_string(), "false".to_string())
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn with_conn<T>(path: &Path, read: impl FnOnce(&Connection) -> T) -> T {
    let conn = Connection::open(path).unwrap_or_else(|err| panic!("open `{path:?}`: {err}"));
    read(&conn)
}

fn query(path: &Path, sql: &str) -> Vec<String> {
    with_conn(path, |conn| {
        let mut stmt = conn.prepare(sql).expect("query");
        stmt.query_map([], |r| r.get::<_, String>(0))
            .expect("run query")
            .collect::<Result<Vec<_>, _>>()
            .expect("read rows")
    })
}

fn count(path: &Path, table: &str) -> i64 {
    with_conn(path, |conn| {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .expect("count rows")
    })
}

fn names_in(path: &Path, table: &str) -> Vec<String> {
    query(path, &format!("SELECT name FROM {table} ORDER BY name"))
}

fn flags(path: &Path, table: &str) -> Vec<(String, i64, i64)> {
    with_conn(path, |conn| {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT name, is_transition, in_transition_state FROM {table} ORDER BY name"
            ))
            .expect("prepare");
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .expect("run")
            .collect::<Result<Vec<_>, _>>()
            .expect("read flags")
    })
}

fn column_names(path: &Path, table: &str) -> Vec<String> {
    query(
        path,
        &format!("SELECT name FROM pragma_table_info('{table}') ORDER BY cid"),
    )
}

fn table_names(path: &Path) -> Vec<String> {
    query(
        path,
        "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
    )
}
