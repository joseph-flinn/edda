mod common;

use std::path::Path;
use std::process::Output;

use common::{Folder, FolderList, Project, assert_code, edda, stderr_str, stdout_json};
use rusqlite::Connection;
use serde_json::json;

const MIGRATOR: &str = "migrations/0000_init_migrator.sql";
const MIGRATOR_ROW: &str = "0000_init_migrator.sql";
const TABLE: &str = "edda_migrations";
const BASE: &str = "0001_add_users.sql";
const BACKFILL: &str = "0002_backfill.sql";
const TRANSITION: &str = "0002_transition_0001_add_users.sql";

mod dry_run {
    use super::*;

    #[test]
    fn writes_nothing() {
        let project = seeded();
        write_queue(&project);
        let before = snapshot(&project);

        assert_code(&edda(project.path(), &["apply", "--dry-run"]), 0);

        assert_eq!(snapshot(&project), before, "a dry run touched the project");
    }

    #[test]
    fn prints_planned_migrations_in_order() {
        let project = seeded();
        project.write_migration(
            Folder::Migrations,
            "0002_backfill.sql",
            &table_sql("backfill"),
        );
        project.write_migration(
            Folder::Migrations,
            "0001_add_users.sql",
            &table_sql("users"),
        );

        let output = edda(project.path(), &["apply", "--dry-run"]);
        assert_code(&output, 0);

        assert_eq!(
            stdout(&output).lines().collect::<Vec<_>>(),
            [
                "planned migration    0001_add_users.sql",
                "planned migration    0002_backfill.sql",
                "dry run: 2 migration(s), 0 transition(s)",
            ]
        );
    }

    #[test]
    fn marks_no_transaction_migrations() {
        let project = seeded();
        project.write_migration(Folder::Migrations, BASE, &table_sql("users"));
        project.write_migration(
            Folder::Migrations,
            BACKFILL,
            &no_transaction_sql("backfill"),
        );

        let output = edda(project.path(), &["apply", "--dry-run"]);
        assert_code(&output, 0);
        let lines = stdout(&output);

        assert!(
            lines
                .lines()
                .any(|line| line == format!("planned migration    {BACKFILL} [no-transaction]")),
            "the marked file is not marked: {lines}"
        );
        assert_eq!(
            lines
                .lines()
                .find(|line| line.contains(BASE))
                .expect("`{BASE}` is not listed")
                .split_whitespace()
                .last()
                .expect("a planned line names its file"),
            BASE,
            "an unmarked line carries a marker"
        );
    }

    #[test]
    fn lists_transitions() {
        let project = seeded();
        project.write_migration(Folder::Migrations, BASE, &table_sql("users"));
        project.write_migration(Folder::Migrations, BACKFILL, &table_sql("b"));
        project.write_migration(Folder::TransitionMigrations, TRANSITION, &sync_sql());

        let output = edda(project.path(), &["apply", "--dry-run"]);
        assert_code(&output, 0);
        assert_eq!(
            stdout(&output).lines().collect::<Vec<_>>(),
            [
                "planned migration    0001_add_users.sql",
                "planned migration    0002_backfill.sql",
                "planned transition   0002_transition_0001_add_users.sql",
                "dry run: 2 migration(s), 1 transition(s)",
            ]
        );

        project.write_migration(
            Folder::TransitionMigrations,
            "0003_transition_0001_add_users.sql",
            &sync_sql(),
        );
        let rejected = edda(project.path(), &["apply", "--dry-run"]);
        assert!(
            !rejected.status.success() && stderr_str(&rejected).contains("one greater"),
            "the sample name should not scan: {rejected:?}"
        );
    }

    #[test]
    fn exits_0_with_pending_work() {
        let project = seeded();
        write_queue(&project);

        let output = edda(project.path(), &["apply", "--dry-run"]);
        assert_code(&output, 0);

        assert!(
            stdout(&output).contains("dry run: 2 migration(s), 1 transition(s)"),
            "stdout: {}",
            stdout(&output)
        );
        assert_eq!(
            project.table_rows(),
            [(MIGRATOR_ROW.to_string(), "false".into(), "false".into())],
            "a dry run logged the work it planned"
        );
    }

    #[test]
    fn empty_plan_says_nothing_to_apply() {
        let project = seeded();

        let output = edda(project.path(), &["apply", "--dry-run"]);
        assert_code(&output, 0);

        assert_eq!(stdout(&output), "nothing to apply\n");
    }

    #[test]
    fn missing_migrations_table_exits_4() {
        let project = Project::new();
        assert_code(&edda(project.path(), &["init"]), 0);
        Connection::open(project.sqlite_path()).expect("create an empty dev.db");
        project.write_migration(Folder::Migrations, BASE, &table_sql("users"));

        let output = edda(project.path(), &["apply", "--dry-run"]);
        assert_code(&output, 4);

        assert!(stderr_str(&output).contains("edda init"), "{output:?}");
        assert_eq!(stdout(&output), "", "a dry run printed a plan it has none");
    }

    #[test]
    fn unreachable_db_exits_9() {
        let project = Project::with_config(&sqlite_yaml("absent/dev.db"));
        assert_code(&edda(project.path(), &["init"]), 0);

        let output = edda(project.path(), &["apply", "--dry-run"]);
        assert_code(&output, 9);

        assert!(
            stderr_str(&output).contains("absent/dev.db"),
            "stderr: {}",
            stderr_str(&output)
        );
        assert!(
            !project.path().join("absent/dev.db").exists(),
            "even a dry run must not create a database"
        );
    }

    #[test]
    fn json_shape() {
        let project = seeded();
        write_queue(&project);

        let output = edda(project.path(), &["apply", "--dry-run", "--json"]);
        assert_code(&output, 0);
        assert_eq!(stdout(&output).lines().count(), 1, "{output:?}");

        assert_eq!(
            stdout_json(&output),
            json!({
                "ok": true,
                "dry_run": true,
                "migrations": [
                    {"name": BASE, "no_transaction": false},
                    {"name": BACKFILL, "no_transaction": true},
                ],
                "transitions": [
                    {"name": TRANSITION, "no_transaction": false},
                ],
            })
        );
    }

    /// A database no one may write still plans, which proves no write was attempted.
    #[test]
    fn does_not_connect_for_writes() {
        let project = seeded();
        write_queue(&project);
        set_read_only(&project.sqlite_path());

        let output = edda(project.path(), &["apply", "--dry-run"]);
        assert_code(&output, 0);
        assert!(
            stdout(&output).contains("planned migration    0001_add_users.sql"),
            "stdout: {}",
            stdout(&output)
        );

        if !running_as_root() {
            let unwritable = edda(project.path(), &["apply"]);
            assert_code(&unwritable, 9);
            assert!(
                stderr_str(&unwritable).contains("not readable and writable"),
                "the file should still refuse a real run: {unwritable:?}"
            );
        }
    }
}

fn write_queue(project: &Project) {
    project.write_migration(Folder::Migrations, BASE, &table_sql("users"));
    project.write_migration(
        Folder::Migrations,
        BACKFILL,
        &no_transaction_sql("backfill"),
    );
    project.write_migration(Folder::TransitionMigrations, TRANSITION, &sync_sql());
}

fn seeded() -> Project {
    let project = Project::new();
    assert_code(&edda(project.path(), &["init"]), 0);

    let migrator = project.path().join(MIGRATOR);
    let sql = std::fs::read_to_string(&migrator)
        .unwrap_or_else(|err| panic!("read `{}`: {err}", migrator.display()));
    let conn = Connection::open(project.sqlite_path()).expect("open dev.db");
    conn.execute_batch(&sql).expect("apply the migrator");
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

#[derive(PartialEq, Eq, Debug)]
struct Snapshot {
    database: Vec<u8>,
    folders: FolderList,
    project_files: Vec<String>,
    rows: Vec<(String, String, String)>,
}

fn snapshot(project: &Project) -> Snapshot {
    Snapshot {
        database: std::fs::read(project.sqlite_path()).expect("read dev.db"),
        folders: project.read_paths(),
        project_files: top_level_names(project.path()),
        rows: project.table_rows(),
    }
}

fn top_level_names(dir: &Path) -> Vec<String> {
    let mut names = std::fs::read_dir(dir)
        .expect("read the project dir")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn table_sql(name: &str) -> String {
    format!("CREATE TABLE {name} (id INTEGER);")
}

fn no_transaction_sql(name: &str) -> String {
    format!("-- edda: no-transaction\n{}", table_sql(name))
}

fn sync_sql() -> String {
    "INSERT INTO users SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM users);".to_string()
}

fn sqlite_yaml(path: &str) -> String {
    format!(
        "edda: 1\ndir: .\nmigration_table: edda_migrations\ndatabase:\n  backend: sqlite\n  \
         sqlite: {{ path: {path} }}\n"
    )
}

fn set_read_only(path: &Path) {
    let mut permissions = std::fs::metadata(path).expect("stat dev.db").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o444);
    std::fs::set_permissions(path, permissions).expect("chmod 444 dev.db");
}

/// Root ignores the file mode, so the read-only control proves nothing in that case.
fn running_as_root() -> bool {
    std::fs::read("/proc/self/status")
        .map(|status| String::from_utf8_lossy(&status).contains("Uid:\t0\t"))
        .unwrap_or(false)
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}
