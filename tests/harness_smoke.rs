//! Smoke tests for the shared command harness (T004). They exercise every
//! public piece of `tests/common/mod.rs` against throwaway temp dirs only.

mod common;

use common::{Folder, Project, assert_code, edda, stderr_str, stdout_json};

#[test]
fn new_project_creates_nothing() {
    let project = Project::new();
    let leftovers = std::fs::read_dir(project.path())
        .expect("read project dir")
        .map(|entry| entry.expect("read dir entry").file_name())
        .collect::<Vec<_>>();
    assert!(
        leftovers.is_empty(),
        "Project::new() must create no edda.yaml and no migrations folders, found {leftovers:?}"
    );
}

#[test]
fn with_config_writes_edda_yaml() {
    let yaml = "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: ./dev.db } }\n";
    let project = Project::with_config(yaml);
    let written =
        std::fs::read_to_string(project.path().join("edda.yaml")).expect("read edda.yaml");
    assert_eq!(written, yaml);
    assert!(!project.path().join("migrations").exists());
}

#[test]
fn write_migration_and_read_paths_round_trip() {
    let project = Project::new();
    project.write_migration(Folder::Migrations, "0002_add_email.sql", "SELECT 2;");
    project.write_migration(Folder::Migrations, "0001_add_users.sql", "SELECT 1;");
    project.write_migration(
        Folder::TransitionMigrations,
        "0002_transition_0001_add_users.sql",
        "SELECT 3;",
    );
    project.write_migration(
        Folder::FinalizationMigrations,
        "0002_finalize_0001_add_users.sql",
        "SELECT 4;",
    );

    let paths = project.read_paths();
    assert_eq!(
        paths.migrations,
        [
            "0001_add_users.sql".to_string(),
            "0002_add_email.sql".to_string()
        ]
    );
    assert_eq!(
        paths.transition_migrations,
        ["0002_transition_0001_add_users.sql".to_string()]
    );
    assert_eq!(
        paths.finalization_migrations,
        ["0002_finalize_0001_add_users.sql".to_string()]
    );
}

#[test]
fn read_paths_of_missing_folders_is_empty() {
    let paths = Project::new().read_paths();
    assert!(paths.migrations.is_empty());
    assert!(paths.transition_migrations.is_empty());
    assert!(paths.finalization_migrations.is_empty());
}

// T202 owns the canonical `edda_migrations` DDL template; reconcile this copy when T202 lands.
const CREATE_MIGRATIONS_TABLE: &str = "\
CREATE TABLE edda_migrations (
    name TEXT UNIQUE PRIMARY KEY,
    is_transition BOOLEAN DEFAULT FALSE NOT NULL,
    in_transition_state BOOLEAN DEFAULT FALSE NOT NULL,
    applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP NOT NULL
);";

#[test]
fn table_rows_returns_rows_sorted_by_name() {
    let project = Project::new();
    let conn = rusqlite::Connection::open(project.sqlite_path()).expect("create dev.db");
    conn.execute_batch(CREATE_MIGRATIONS_TABLE)
        .expect("create edda_migrations");
    for (name, is_transition, in_transition_state) in [
        ("0003_add_email.sql", true, true),
        ("0001_add_users.sql", false, false),
        ("0002_transition_0001_add_users.sql", true, false),
    ] {
        conn.execute(
            "INSERT INTO edda_migrations (name, is_transition, in_transition_state) \
             VALUES (?1, ?2, ?3)",
            rusqlite::params![name, is_transition, in_transition_state],
        )
        .expect("insert migration row");
    }

    assert_eq!(
        project.table_rows(),
        vec![
            (
                "0001_add_users.sql".to_string(),
                "false".to_string(),
                "false".to_string()
            ),
            (
                "0002_transition_0001_add_users.sql".to_string(),
                "true".to_string(),
                "false".to_string()
            ),
            (
                "0003_add_email.sql".to_string(),
                "true".to_string(),
                "true".to_string()
            ),
        ]
    );

    // A11: applied_at comes from the column default; assert non-null, never a literal time.
    let null_applied_at: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM edda_migrations WHERE applied_at IS NULL",
            [],
            |row| row.get(0),
        )
        .expect("count null applied_at");
    assert_eq!(null_applied_at, 0);
}

#[test]
fn table_rows_panics_with_readable_message_when_table_absent() {
    let project = Project::new();
    std::fs::File::create(project.sqlite_path()).expect("create empty dev.db");

    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| project.table_rows()));
    std::panic::set_hook(previous_hook);

    let payload = result.expect_err("table_rows must panic when edda_migrations is absent");
    let message = payload
        .downcast_ref::<String>()
        .expect("table_rows panics with a String message");
    assert!(
        message.contains("edda_migrations") && message.contains("does not exist"),
        "panic message is not readable: {message}"
    );
}

#[test]
fn edda_runs_in_the_project_dir_and_helpers_read_its_output() {
    let project = Project::new();
    let output = edda(project.path(), &["version", "--json"]);
    assert_code(&output, 0);
    assert_eq!(
        stdout_json(&output),
        serde_json::json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") })
    );
    assert!(stderr_str(&output).is_empty());

    let failure = edda(project.path(), &["--not-a-flag"]);
    assert_code(&failure, 2);
    assert!(
        stderr_str(&failure).contains("Usage: edda"),
        "stderr: {}",
        stderr_str(&failure)
    );
    // Usage errors must not create project state.
    assert_eq!(project.read_paths(), common::FolderList::default());
    assert!(!project.path().join("edda.yaml").exists());
}
