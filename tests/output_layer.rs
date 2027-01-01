//! The stream discipline of Req 41 / Design 5.a, 6.a end to end (T500): a result is
//! stdout, a diagnostic is stderr, and a `--json` run holds exactly one JSON document on
//! stdout whether it succeeded or failed. `src/output.rs` unit-tests the same rules
//! against buffers; this is the same contract through the real process streams.

mod common;

use std::process::Output;

use common::{Folder, Project, assert_code, edda, stderr_str, stdout_json};
use edda::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
use edda::db::Backend;
use edda::db::sqlite::SqliteBackend;

const CONFIG: &str = "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: ./dev.db } }\n";
const SQL: &str = "SELECT 1;\n";
fn ddl(table: &str) -> String {
    format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY);\n")
}
const TABLE: &str = "edda_migrations";

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A project with `edda.yaml` and the three folders, and a `dev.db` whose migrations
/// table holds `applied` (names of rows applied without a local file).
fn project_with_table(applied: &[&str]) -> Project {
    let project = with_folders(Project::with_config(CONFIG));
    let db = SqliteBackend::create(&project.sqlite_path())
        .expect("create the database")
        .with_migrations_table(TABLE);
    db.create_migrations_table().expect("create the table");
    for name in applied {
        db.insert_applied(name, false, false)
            .expect("log an applied row");
    }
    project
}

/// A project whose database file exists but holds no migrations table (Design 6.c).
fn project_without_table() -> Project {
    let project = with_folders(Project::with_config(CONFIG));
    SqliteBackend::create(&project.sqlite_path()).expect("create the database");
    project
}

fn with_folders(project: Project) -> Project {
    for folder in [MIGRATIONS_FOLDER, TRANSITION_FOLDER, FINALIZATION_FOLDER] {
        std::fs::create_dir_all(project.path().join(folder)).expect("create a folder");
    }
    project
}

#[test]
fn a_human_result_is_stdout_and_nothing_else() {
    let project = project_with_table(&[]);
    project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);

    let output = edda(project.path(), &["list"]);
    assert_code(&output, 0);

    let text = stdout(&output);
    assert!(
        text.contains("0001_add_users.sql"),
        "the table is the result: {text}"
    );
    assert_eq!(
        stderr_str(&output),
        "",
        "a successful run says nothing else"
    );
}

#[test]
fn a_json_result_is_one_document_on_stdout() {
    let project = project_with_table(&[]);
    project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);

    let output = edda(project.path(), &["list", "--json"]);
    assert_code(&output, 0);

    assert_eq!(stdout(&output).lines().count(), 1, "{output:?}");
    assert_eq!(
        stdout_json(&output)["migrations"][0]["name"],
        "0001_add_users.sql"
    );
    assert_eq!(stderr_str(&output), "");
}

#[test]
fn progress_lines_join_neither_a_json_document_nor_stderr() {
    let project = project_with_table(&[]);
    project.write_migration(Folder::Migrations, "0001_a.sql", &ddl("out_layer_a"));
    project.write_migration(Folder::Migrations, "0002_b.sql", &ddl("out_layer_b"));

    let text = edda(project.path(), &["apply"]);
    assert_code(&text, 0);
    assert_eq!(
        stdout(&text).lines().collect::<Vec<_>>(),
        [
            "applied 0001_a.sql",
            "applied 0002_b.sql",
            "applied 2 migration(s)"
        ]
    );
    assert_eq!(stderr_str(&text), "");

    let project = project_with_table(&[]);
    project.write_migration(Folder::Migrations, "0001_a.sql", &ddl("out_layer"));
    let json = edda(project.path(), &["apply", "--json"]);
    assert_code(&json, 0);

    assert_eq!(stdout(&json).lines().count(), 1, "{json:?}");
    assert_eq!(stdout_json(&json)["applied"][0], "0001_a.sql");
    assert_eq!(stderr_str(&json), "");
}

#[test]
fn a_warning_is_stderr_under_both_formats() {
    let brownfield = |files: [(&str, &str); 1]| {
        let project = Project::new();
        project.write_migration(Folder::Migrations, files[0].0, files[0].1);
        project
    };

    let text = edda(brownfield([("0001_a.sql", SQL)]).path(), &["init"]);
    assert_code(&text, 0);
    assert!(
        !stdout(&text).contains("warning"),
        "stdout: {}",
        stdout(&text)
    );
    assert!(
        stderr_str(&text).contains("warning: init_migrator must be applied by itself"),
        "stderr: {}",
        stderr_str(&text)
    );

    let json = edda(
        brownfield([("0002_b.sql", SQL)]).path(),
        &["init", "--json"],
    );
    assert_code(&json, 0);
    assert_eq!(stdout(&json).lines().count(), 1, "{json:?}");
    assert_eq!(stdout_json(&json)["ok"], true);
    assert!(stderr_str(&json).contains("warning:"), "stderr: {json:?}");
}

/// A `--json` failure is the `Error::to_json` envelope on stdout and the human message
/// and hint on stderr, so stdout never mixes a document with prose (Req 41).
#[test]
fn a_json_failure_is_the_envelope_alone() {
    let project = project_without_table();

    let output = edda(project.path(), &["status", "--json"]);
    assert_code(&output, 4);

    let text = stdout(&output);
    assert_eq!(text.lines().count(), 1, "stdout: {text}");
    let value = stdout_json(&output);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "E_NOT_INITIALIZED");
    assert!(!text.contains("Error:"), "stdout: {text}");
    assert!(!text.contains("hint:"), "stdout: {text}");

    let stderr = stderr_str(&output);
    assert!(
        stderr.contains(&format!("migrations table `{TABLE}` does not exist")),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("hint: run `edda init`"), "stderr: {stderr}");
}

#[test]
fn a_text_failure_writes_nothing_to_stdout() {
    let project = project_without_table();

    let output = edda(project.path(), &["status"]);
    assert_code(&output, 4);

    assert_eq!(stdout(&output), "", "a failure has no result to print");
    let stderr = stderr_str(&output);
    assert!(stderr.contains(TABLE), "stderr: {stderr}");
    assert!(stderr.contains("hint: run `edda init`"), "stderr: {stderr}");
}

/// Drift is both a report and a failure (Design 6.b): a human keeps the report on
/// stdout, `--json` trades it for the single `E_DRIFT` object.
#[test]
fn a_drift_run_holds_one_stream_contract_per_format() {
    let drifted = || {
        let project = project_with_table(&["0004_dropped.sql"]);
        project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
        project
    };

    let text = edda(drifted().path(), &["status"]);
    assert_code(&text, 7);
    assert!(
        stdout(&text).contains("drift (applied but missing locally):"),
        "stdout: {}",
        stdout(&text)
    );
    assert!(
        stderr_str(&text).contains("0004_dropped.sql"),
        "stderr: {}",
        stderr_str(&text)
    );

    let json = edda(drifted().path(), &["status", "--json"]);
    assert_code(&json, 7);
    let text = stdout(&json);
    assert_eq!(text.lines().count(), 1, "stdout: {text}");
    assert_eq!(stdout_json(&json)["error"]["code"], "E_DRIFT");
    assert!(!text.contains("drift (applied"), "stdout: {text}");
}
