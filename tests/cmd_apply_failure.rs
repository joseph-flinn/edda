mod common;

use std::path::Path;

use common::{Folder, Project, assert_code, edda, stderr_str};
use rusqlite::Connection;

const MIGRATOR: &str = "migrations/0000_init_migrator.sql";
const MIGRATOR_ROW: &str = "0000_init_migrator.sql";
const TABLE: &str = "edda_migrations";

fn bad_sql() -> String {
    "CREATE TABLE half_done (id INTEGER);\nINSERT INTO nope VALUES(1);".to_string()
}

mod apply_failure {
    use super::*;

    #[test]
    fn exits_5_and_stops() {
        let project = initialised();
        project.write_migration(Folder::Migrations, "0001_good.sql", &table_sql("good"));
        project.write_migration(Folder::Migrations, "0002_bad.sql", &bad_sql());
        project.write_migration(Folder::Migrations, "0003_after.sql", &table_sql("after_it"));

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 5);

        assert_eq!(
            project.table_rows(),
            vec![row(MIGRATOR_ROW), row("0001_good.sql")],
            "only committed migrations are logged"
        );
        let text = stdout(&output);
        assert!(text.contains("applied 0001_good"), "stdout: {text}");
        assert!(
            !text.contains("applied 0002_bad") && !text.contains("applied 0003_after"),
            "nothing that did not commit is announced: {text}"
        );
    }

    #[test]
    fn rolled_back_the_failed_migration() {
        let project = failing_run(&bad_sql());
        assert!(
            !table_names(&project.sqlite_path())
                .iter()
                .any(|name| name == "half_done"),
            "the failed migration must leave the database as it was"
        );
    }

    #[test]
    fn reports_ran_and_did_not_run() {
        let project = pending_project(&bad_sql());
        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 5);

        let stderr = stderr_str(&output);
        let after = assert_after(&stderr, "applied before failure:", 0);
        let after = assert_after(&stderr, "0001_good.sql", after);
        let after = assert_after(&stderr, "not applied:", after);
        let after = assert_after(&stderr, "0002_bad.sql", after);
        assert_after(&stderr, "0003_after.sql", after);
    }

    #[test]
    fn names_the_backend_error() {
        let project = initialised();
        project.write_migration(Folder::Migrations, "0001_good.sql", &table_sql("good"));
        project.write_migration(Folder::Migrations, "0002_bad.sql", &bad_sql());

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 5);

        let stderr = stderr_str(&output);
        assert!(
            stderr.contains("no such table: nope"),
            "stderr must carry the backend message: {stderr}"
        );
        assert!(
            stderr.contains("0002_bad.sql"),
            "the error must name the failing migration: {stderr}"
        );
    }

    #[test]
    fn autocommit_path_warns() {
        let project = initialised();
        project.write_migration(Folder::Migrations, "0001_good.sql", &table_sql("good"));
        project.write_migration(
            Folder::Migrations,
            "0002_bad.sql",
            &format!("-- edda: no-transaction\n{}", bad_sql()),
        );

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 5);

        let stderr = stderr_str(&output);
        assert!(
            stderr.contains("ran outside a transaction"),
            "stderr: {stderr}"
        );
        assert!(
            table_names(&project.sqlite_path())
                .iter()
                .any(|name| name == "half_done"),
            "an autocommit run keeps the statements it already executed"
        );
        assert!(
            !project
                .table_rows()
                .iter()
                .any(|(name, _, _)| name == "0002_bad.sql"),
            "a migration without its transaction is still not logged: {:?}",
            project.table_rows()
        );
    }

    #[test]
    fn failed_transition_is_not_logged() {
        let project = initialised();
        project.write_migration(
            Folder::Migrations,
            "0001_add_users.sql",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT);",
        );
        project.write_migration(
            Folder::TransitionMigrations,
            "0002_transition_0001_add_users.sql",
            "INSERT INTO users (email) VALUES ('synced');\nINSERT INTO nope VALUES(1);",
        );
        project.write_migration(
            Folder::TransitionMigrations,
            "0004_transition_0003_add_posts.sql",
            &table_sql("later_ran"),
        );

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 5);

        let names: Vec<String> = project
            .table_rows()
            .iter()
            .map(|(name, _, _)| name.clone())
            .collect();
        assert!(
            !names
                .iter()
                .any(|name| name == "0002_transition_0001_add_users.sql"),
            "the failed transition writes no row: {names:?}"
        );
        assert!(
            !table_names(&project.sqlite_path())
                .iter()
                .any(|name| name == "later_ran"),
            "no later transition ran"
        );
        let text = stdout(&output);
        assert!(
            !text.contains("applied transition 0004_transition_0003_add_posts"),
            "stdout: {text}"
        );
    }

    #[test]
    fn a_stranded_failing_transition_keeps_its_state_row() {
        let project = initialised();
        project.write_migration(
            Folder::Migrations,
            "0001_add_users.sql",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT);",
        );
        let transition = "0002_transition_0001_add_users.sql";
        let transition_row = "0002_transition_0001_add_users.sql";
        project.write_migration(
            Folder::TransitionMigrations,
            transition,
            "INSERT INTO nope VALUES(1);",
        );

        // Register the transition, then stop before its body runs, as if interrupted.
        let stopped = edda_failing_after(project.path(), transition_row);
        assert_code(&stopped, 1);
        assert!(
            project.table_rows().contains(&(
                transition_row.to_string(),
                "true".into(),
                "true".into()
            )),
            "the run registers its transition: {:?}",
            project.table_rows()
        );

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 5);
        assert!(
            project.table_rows().contains(&(
                transition_row.to_string(),
                "true".into(),
                "true".into()
            )),
            "a failing body keeps a row it did not register: {:?}",
            project.table_rows()
        );
    }

    #[test]
    fn resume_after_fix() {
        let project = failing_run(&bad_sql());
        project.write_migration(Folder::Migrations, "0002_bad.sql", &table_sql("fixed_late"));

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 0);

        assert_eq!(
            project.table_rows(),
            vec![
                row(MIGRATOR_ROW),
                row("0001_good.sql"),
                row("0002_bad.sql"),
                row("0003_after.sql"),
            ],
            "the fixed run fills in the gap without duplicates"
        );
    }
}

fn initialised() -> Project {
    let project = Project::new();
    assert_code(&edda(project.path(), &["init"]), 0);
    let path = project.path().join(MIGRATOR);
    let sql = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("read `{}`: {err}", path.display()));
    let conn = Connection::open(project.sqlite_path()).expect("open dev.db");
    conn.execute_batch(&sql)
        .expect("run 0000_init_migrator.sql");
    conn.execute(
        &format!(
            "INSERT INTO {TABLE} (name, is_transition, in_transition_state) \
             VALUES (?1, FALSE, FALSE)"
        ),
        rusqlite::params![MIGRATOR_ROW],
    )
    .expect("log the migrator row");
    project
}

fn pending_project(bad: &str) -> Project {
    let project = initialised();
    project.write_migration(Folder::Migrations, "0001_good.sql", &table_sql("good"));
    project.write_migration(Folder::Migrations, "0002_bad.sql", bad);
    project.write_migration(Folder::Migrations, "0003_after.sql", &table_sql("after_it"));
    project
}

fn failing_run(bad: &str) -> Project {
    let project = pending_project(bad);
    assert_code(&edda(project.path(), &["apply"]), 5);
    project
}

fn table_sql(name: &str) -> String {
    format!("CREATE TABLE {name} (id INTEGER);")
}

fn edda_failing_after(project_dir: &Path, transition: &str) -> std::process::Output {
    use std::process::Command;
    Command::new(env!("CARGO_BIN_EXE_edda"))
        .current_dir(project_dir)
        .args(["apply"])
        .env("EDDA_TEST_FAIL_AFTER", transition)
        .output()
        .unwrap_or_else(|err| panic!("`edda apply` failed to start: {err}"))
}

fn row(name: &str) -> (String, String, String) {
    (name.to_string(), "false".to_string(), "false".to_string())
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Returns the offset just past `needle`, so a chain of calls asserts their order.
fn assert_after(haystack: &str, needle: &str, from: usize) -> usize {
    let offset = haystack[from..]
        .find(needle)
        .unwrap_or_else(|| panic!("`{needle}` missing after offset {from}; stderr: {haystack}"));
    from + offset + needle.len()
}

fn table_names(path: &Path) -> Vec<String> {
    let conn = Connection::open(path).unwrap_or_else(|err| panic!("open `{path:?}`: {err}"));
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .expect("prepare");
    stmt.query_map([], |r| r.get::<_, String>(0))
        .expect("run")
        .collect::<Result<Vec<_>, _>>()
        .expect("read table names")
}
