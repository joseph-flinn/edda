//! `0002_transition_0001_add_users` is guarded by `WHERE NOT EXISTS`, so running it
//! twice is observable but not an error.

mod common;

use std::path::Path;
use std::process::{Command, Output};

use common::{Folder, Project, assert_code, edda, stderr_str};
use rusqlite::Connection;

const MIGRATOR: &str = "migrations/0000_init_migrator.sql";
const MIGRATOR_ROW: &str = "0000_init_migrator.sql";
const TABLE: &str = "edda_migrations";
const BASE: &str = "0001_add_users.sql";
const TRANSITION: &str = "0002_transition_0001_add_users.sql";
const OTHER: &str = "0004_transition_0003_add_posts.sql";

const FAIL_AFTER: &str = "EDDA_TEST_FAIL_AFTER";

mod apply_transitions {
    use super::*;

    #[test]
    fn registers_then_runs() {
        let project = project();
        write_design(&project);

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 0);
        let text = stdout(&output);
        assert!(
            text.contains(&format!("registered transition {TRANSITION}")),
            "stdout: {text}"
        );
        assert!(
            text.contains(&format!("applied transition {TRANSITION}")),
            "stdout: {text}"
        );

        assert_eq!(
            flags(&project.sqlite_path()),
            vec![
                row(MIGRATOR_ROW, 0, 0),
                row(BASE, 0, 0),
                row(TRANSITION, 1, 0),
            ]
        );
        assert_eq!(emails(&project.sqlite_path()), ["synced"]);
    }

    #[test]
    fn state_flag_is_true_between_phases() {
        let project = project();
        write_design(&project);

        let output = edda_failing_after(project.path(), TRANSITION);
        assert_code(&output, 1);
        assert!(
            stdout(&output).contains(&format!("registered transition {TRANSITION}")),
            "stdout: {}",
            stdout(&output)
        );

        assert_eq!(
            flags(&project.sqlite_path()),
            vec![
                row(MIGRATOR_ROW, 0, 0),
                row(BASE, 0, 0),
                row(TRANSITION, 1, 1),
            ],
            "a registered transition waits in its transition state"
        );
        assert!(
            emails(&project.sqlite_path()).is_empty(),
            "the transition body must not have run"
        );
    }

    #[test]
    fn rerun_completes_a_half_done_transition() {
        let project = project();
        write_design(&project);
        assert_code(&edda_failing_after(project.path(), TRANSITION), 1);
        let rows = count(&project.sqlite_path(), TABLE);

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 0);

        assert_eq!(
            flags(&project.sqlite_path()),
            vec![
                row(MIGRATOR_ROW, 0, 0),
                row(BASE, 0, 0),
                row(TRANSITION, 1, 0),
            ]
        );
        assert_eq!(
            count(&project.sqlite_path(), TABLE),
            rows,
            "a re-run completes the transition, it does not register another"
        );
        assert!(
            !stdout(&output).contains("registered transition"),
            "stdout: {}",
            stdout(&output)
        );
        assert_eq!(emails(&project.sqlite_path()), ["synced"]);
    }

    #[test]
    fn does_not_rerun_completed_transition() {
        let project = project();
        write_design(&project);
        assert_code(&edda(project.path(), &["apply"]), 0);

        let second = edda(project.path(), &["apply"]);
        assert_code(&second, 0);

        assert_eq!(count(&project.sqlite_path(), "users"), 1);
        assert_eq!(count(&project.sqlite_path(), TABLE), 3);
        assert!(
            !stdout(&second).contains("applied transition"),
            "stdout: {}",
            stdout(&second)
        );
    }

    #[test]
    fn transitions_run_after_all_pending_migrations() {
        let project = project();
        write_design(&project);
        project.write_migration(
            Folder::Migrations,
            "0003_new.sql",
            "CREATE TABLE audit (id INTEGER);",
        );

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 0);

        let text = stdout(&output);
        let migration = position(&text, "applied 0003_new");
        let transition = position(&text, &format!("applied transition {TRANSITION}"));
        assert!(
            migration < transition,
            "a transition ran before a pending migration; stdout: {text}"
        );
    }

    #[test]
    fn multiple_transitions_run_in_index_order() {
        let project = project();
        project.write_migration(Folder::TransitionMigrations, OTHER, &sync_sql("posts"));
        project.write_migration(
            Folder::Migrations,
            "0003_add_posts.sql",
            &create_table("posts"),
        );
        write_design(&project);

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 0);

        let text = stdout(&output);
        assert!(
            position(&text, &format!("applied transition {TRANSITION}"))
                < position(&text, &format!("applied transition {OTHER}")),
            "stdout: {text}"
        );
    }

    #[test]
    fn missing_local_file_warns_and_skips() {
        let project = project();
        write_base(&project);
        assert_code(&edda(project.path(), &["apply"]), 0);
        seed_row(&project, TRANSITION, 1, 1);

        let output = edda(project.path(), &["apply"]);
        assert_code(&output, 0);

        assert!(
            stderr_str(&output).contains(TRANSITION),
            "stderr: {}",
            stderr_str(&output)
        );
        assert!(
            flags(&project.sqlite_path()).contains(&row(TRANSITION, 1, 1)),
            "the skipped transition must keep its state"
        );
        assert!(emails(&project.sqlite_path()).is_empty());
    }

    #[test]
    fn no_files_moved() {
        let project = project();
        write_design(&project);

        assert_code(&edda(project.path(), &["apply"]), 0);

        assert_eq!(
            project.read_paths().transition_migrations,
            [TRANSITION.to_string()]
        );
    }
}

fn project() -> Project {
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

fn write_design(project: &Project) {
    write_base(project);
    project.write_migration(Folder::TransitionMigrations, TRANSITION, &sync_sql("users"));
}

fn write_base(project: &Project) {
    project.write_migration(Folder::Migrations, BASE, &create_table("users"));
}

fn create_table(name: &str) -> String {
    format!("CREATE TABLE {name} (id INTEGER PRIMARY KEY, email TEXT);")
}

fn sync_sql(table: &str) -> String {
    format!(
        "INSERT INTO {table} (email) \
         SELECT 'synced' WHERE NOT EXISTS (SELECT 1 FROM {table} WHERE email = 'synced');"
    )
}

fn edda_failing_after(project_dir: &Path, transition: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_edda"))
        .current_dir(project_dir)
        .env(FAIL_AFTER, transition)
        .arg("apply")
        .output()
        .unwrap_or_else(|err| panic!("`edda apply` failed to start: {err}"))
}

fn seed_row(project: &Project, name: &str, is_transition: i64, in_transition_state: i64) {
    let conn = Connection::open(project.sqlite_path()).expect("open dev.db");
    conn.execute(
        &format!(
            "INSERT INTO {TABLE} (name, is_transition, in_transition_state) VALUES (?1, ?2, ?3)"
        ),
        rusqlite::params![name, is_transition, in_transition_state],
    )
    .expect("seed a transition row");
}

fn row(name: &str, is_transition: i64, in_transition_state: i64) -> (String, i64, i64) {
    (name.to_string(), is_transition, in_transition_state)
}

fn flags(path: &Path) -> Vec<(String, i64, i64)> {
    with_conn(path, |conn| {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT name, is_transition, in_transition_state FROM {TABLE} ORDER BY name"
            ))
            .expect("prepare");
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .expect("run")
            .collect::<Result<Vec<_>, _>>()
            .expect("read rows")
    })
}

fn emails(path: &Path) -> Vec<String> {
    query(path, "SELECT email FROM users ORDER BY id")
}

fn query(path: &Path, sql: &str) -> Vec<String> {
    with_conn(path, |conn| {
        let mut stmt = conn.prepare(sql).expect("query");
        stmt.query_map([], |r| r.get::<_, String>(0))
            .expect("run query")
            .collect::<Result<Vec<_>, _>>()
            .expect("read values")
    })
}

fn count(path: &Path, table: &str) -> i64 {
    with_conn(path, |conn| {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .expect("count rows")
    })
}

fn with_conn<T>(path: &Path, read: impl FnOnce(&Connection) -> T) -> T {
    let conn = Connection::open(path).unwrap_or_else(|err| panic!("open `{path:?}`: {err}"));
    read(&conn)
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn position(text: &str, needle: &str) -> usize {
    text.find(needle)
        .unwrap_or_else(|| panic!("`{needle}` missing from stdout: {text}"))
}
