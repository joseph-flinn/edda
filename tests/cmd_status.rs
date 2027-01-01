//! `edda status` — the local folders against the migrations table (T412;
//! Design 6.a-6.e, Req 31, 36, 39, 41).

mod common;

use common::{Folder, Project, assert_code, edda, stderr_str, stdout_json};
use edda::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
use edda::db::Backend;
use edda::db::sqlite::SqliteBackend;
use serde_json::json;

const CONFIG: &str = "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: ./dev.db } }\n";
const SQL: &str = "SELECT 1;\n";
const MIGRATOR: &str = "0000_init_migrator.sql";
const MIGRATOR_ROW: &str = "0000_init_migrator.sql";
const PENDING_MIGRATIONS: &str = "pending migrations:";
const PENDING_TRANSITIONS: &str = "pending transitions:";
const DRIFT: &str = "drift (applied but missing locally):";

/// An applied-row fixture: `(name, is_transition, in_transition_state)`.
type Row<'a> = (&'a str, bool, bool);

/// A project with `edda.yaml`, the three folders, and a `dev.db` whose migrations
/// table holds `rows`.
fn project(rows: &[Row]) -> Project {
    let project = with_folders(Project::with_config(CONFIG));
    seed(&project.sqlite_path(), rows);
    project
}

/// The same, with the migrator both on disk and applied, plus `rows`.
fn with_migrator(rows: &[Row]) -> Project {
    let mut applied = vec![(MIGRATOR_ROW, false, false)];
    applied.extend_from_slice(rows);
    let project = project(&applied);
    project.write_migration(Folder::Migrations, MIGRATOR, SQL);
    project
}

fn with_folders(project: Project) -> Project {
    for folder in [MIGRATIONS_FOLDER, TRANSITION_FOLDER, FINALIZATION_FOLDER] {
        std::fs::create_dir_all(project.path().join(folder)).expect("create migrations folder");
    }
    project
}

/// Creates a migrations table holding `rows`. Without `rows` this is an initialized
/// database with no rows at all.
fn seed(db_path: &std::path::Path, rows: &[Row]) {
    let db = SqliteBackend::create(db_path)
        .expect("create the database")
        .with_migrations_table("edda_migrations");
    db.create_migrations_table().expect("create the table");
    for (name, is_transition, in_transition_state) in rows {
        db.insert_applied(name, *is_transition, *in_transition_state)
            .expect("log an applied row");
    }
}

/// The indented items printed under one heading.
fn items(stdout: &str, heading: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut in_section = false;
    for line in stdout.lines() {
        if line == heading {
            in_section = true;
        } else if !line.starts_with("  ") {
            in_section = false;
        } else if in_section {
            items.push(line.trim().to_string());
        }
    }
    items
}

fn stdout_str(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Criterion 1: a project whose every file is applied agrees with the database.
#[test]
fn in_sync_exits_0() {
    let project = with_folders(Project::with_config(CONFIG));
    assert_code(&edda(project.path(), &["init"]), 0);
    project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
    seed(
        &project.sqlite_path(),
        &[
            (MIGRATOR_ROW, false, false),
            ("0001_add_users.sql", false, false),
        ],
    );

    let output = edda(project.path(), &["status"]);

    assert_code(&output, 0);
    let stdout = stdout_str(&output);
    assert!(stdout.contains("applied: 2"), "stdout: {stdout}");
    for heading in [PENDING_MIGRATIONS, PENDING_TRANSITIONS, DRIFT] {
        assert!(stdout.contains(heading), "missing `{heading}` in: {stdout}");
        assert_eq!(items(&stdout, heading), Vec::<String>::new());
    }
}

/// Criterion 2 (Req 36): pending work is reported, and is not an error.
#[test]
fn pending_is_not_an_error() {
    let project = with_migrator(&[]);
    project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
    project.write_migration(Folder::Migrations, "0002_backfill.sql", SQL);

    let output = edda(project.path(), &["status"]);

    assert_code(&output, 0);
    let stdout = stdout_str(&output);
    assert_eq!(
        items(&stdout, PENDING_MIGRATIONS),
        ["0001_add_users.sql", "0002_backfill.sql"]
    );
    assert_eq!(items(&stdout, PENDING_TRANSITIONS), Vec::<String>::new());
}

/// Criterion 3 (Req 36, Req 26): an applied row with no local file is drift, and drift exits 7.
#[test]
fn drift_exits_7() {
    let project = with_migrator(&[("0004_dropped.sql", false, false)]);

    let output = edda(project.path(), &["status"]);

    assert_code(&output, 7);
    let stdout = stdout_str(&output);
    assert!(stdout.contains("drift"), "stdout: {stdout}");
    assert_eq!(items(&stdout, DRIFT), ["0004_dropped.sql"]);
}

/// Criterion 4: drift decides the exit code even while work is pending.
#[test]
fn drift_wins_over_pending() {
    let project = with_migrator(&[("0004_dropped.sql", false, false)]);
    project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);

    assert_code(&edda(project.path(), &["status"]), 7);
}

/// Criterion 5 (Req 36, A9): `--fail-on-pending` turns queued work into exit 5 and
/// names what is queued.
#[test]
fn fail_on_pending_exits_5() {
    let project = with_migrator(&[]);
    project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);

    let output = edda(project.path(), &["status", "--fail-on-pending"]);

    assert_code(&output, 5);
    let stderr = stderr_str(&output);
    assert!(stderr.contains("0001_add_users.sql"), "stderr: {stderr}");
}

/// Criterion 6: the same flag is silent when nothing is queued.
#[test]
fn fail_on_pending_clean_exits_0() {
    let project = with_migrator(&[]);

    let output = edda(project.path(), &["status", "--fail-on-pending"]);

    assert_code(&output, 0);
    assert!(
        stdout_str(&output).contains("applied: 1"),
        "stdout: {}",
        stdout_str(&output)
    );
}

/// Criterion 7 (A8): drift outranks `--fail-on-pending`.
#[test]
fn fail_on_pending_and_drift_exits_7() {
    let project = with_migrator(&[("0004_dropped.sql", false, false)]);
    project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);

    assert_code(&edda(project.path(), &["status", "--fail-on-pending"]), 7);
}

/// Criterion 8 (Req 31, Design 6.c): a database with no migrations table is
/// uninitialized, never a project with nothing applied.
#[test]
fn missing_table_exits_4_with_init_hint() {
    let project = with_folders(Project::with_config(CONFIG));
    SqliteBackend::create(&project.sqlite_path()).expect("create an empty database");

    let output = edda(project.path(), &["status"]);

    assert_code(&output, 4);
    assert!(
        stderr_str(&output).contains("edda init"),
        "stderr: {}",
        stderr_str(&output)
    );
    let stdout = stdout_str(&output);
    assert!(
        !stdout.contains("applied: 0")
            && !stdout.contains("nothing")
            && !stdout.contains("applied"),
        "an absent table was reported as nothing applied: {stdout}"
    );
}

/// Criterion 9 (Req 39, Design 6.e): an unreachable database exits 9 and names the path.
#[test]
fn unreachable_db_exits_9() {
    let project = with_folders(Project::with_config(
        "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: ./missing.db } }\n",
    ));

    let output = edda(project.path(), &["status"]);

    assert_code(&output, 9);
    let stderr = stderr_str(&output);
    assert!(stderr.contains("missing.db"), "stderr: {stderr}");
    assert!(
        stderr.contains(&project.path().display().to_string()),
        "the message must name the resolved path; stderr: {stderr}"
    );
}

/// Criterion 10 (Design 6.a): `--json` reports the queued work, the local
/// finalizations and the applied count as one object.
#[test]
fn json_shape() {
    let project = with_migrator(&[]);
    project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
    project.write_migration(
        Folder::TransitionMigrations,
        "0002_transition_0001_add_users.sql",
        SQL,
    );
    project.write_migration(
        Folder::FinalizationMigrations,
        "0003_finalize_0001_add_users.sql",
        SQL,
    );

    let output = edda(project.path(), &["status", "--json"]);

    assert_code(&output, 0);
    assert_eq!(
        stdout_json(&output),
        json!({
            "ok": true,
            "migrations": [{"index": 1, "name": "0001_add_users.sql", "kind": "migration"}],
            "transitions": [{
                "index": 2, "name": "0002_transition_0001_add_users.sql", "kind": "transition"
            }],
            "finalizations": [{
                "index": 3, "name": "0003_finalize_0001_add_users.sql", "kind": "finalization"
            }],
            "drift": [],
            "applied": 1,
        })
    );
}

/// Criterion 11 (Req 41): a failing `--json` run prints one object, `ok: false`, and
/// keeps the hint in stderr.
#[test]
fn json_error_is_one_object() {
    let project = with_folders(Project::with_config(CONFIG));
    SqliteBackend::create(&project.sqlite_path()).expect("create an empty database");

    let output = edda(project.path(), &["status", "--json"]);

    assert_code(&output, 4);
    // `stdout_json` parses the whole of stdout, so it only succeeds for one object.
    let value = stdout_json(&output);
    assert_eq!(value["ok"], json!(false));
    assert_eq!(value["error"]["code"], json!("E_NOT_INITIALIZED"));
    assert_eq!(
        value["error"]["hint"],
        json!("run `edda init` to create the migrations table")
    );
    assert!(
        value["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("edda_migrations")),
        "the message must name the missing table: {value}"
    );
    // The hint line is a diagnostic, so it is written to stderr (Req 41) and stdout
    // holds nothing beside the one JSON object.
    let stdout = stdout_str(&output);
    assert_eq!(stdout.lines().count(), 1, "stdout: {stdout}");
    assert!(
        stderr_str(&output).contains("hint: run `edda init` to create the migrations table"),
        "stderr: {}",
        stderr_str(&output)
    );
}

/// Criterion 3 and 11 together (round 11 ruling): a drifting `--json` run is still one
/// `ok: false` object at exit 7, and it names the drifted rows beside the error so a
/// machine consumer learns *which* migrations went missing.
#[test]
fn json_drift_lists_the_missing_names_beside_the_error() {
    let project = with_migrator(&[("0004_dropped.sql", false, false)]);
    project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
    let output = edda(project.path(), &["status", "--json"]);
    assert_code(&output, 7);
    // `stdout_json` parses the whole of stdout, so it only succeeds for one object.
    let value = stdout_json(&output);
    assert_eq!(value["ok"], json!(false));
    assert_eq!(value["error"]["code"], json!("E_DRIFT"));
    assert_eq!(
        value["drift"],
        json!([{"index": 4, "name": "0004_dropped.sql", "kind": "migration"}])
    );
    for key in ["migrations", "transitions", "finalizations", "applied"] {
        assert!(
            value.get(key).is_some_and(|value| !value.is_null()),
            "{key} missing from {value}"
        );
    }
    assert_eq!(
        value.as_object().expect("object").len(),
        7,
        "the object is the envelope plus the report: {value}"
    );
    assert_eq!(stdout_str(&output).lines().count(), 1);
    assert!(
        stderr_str(&output).contains("hint: restore"),
        "stderr: {}",
        stderr_str(&output)
    );
    // Human mode is unchanged: the report on stdout, no object on either stream.
    let human = edda(project.path(), &["status"]);
    assert_code(&human, 7);
    assert_eq!(items(&stdout_str(&human), DRIFT), ["0004_dropped.sql"]);
    assert!(
        !stdout_str(&human).contains('{'),
        "stdout: {}",
        stdout_str(&human)
    );
}

/// Criterion 12 (A9): an applied transition still in a transition state is queued work.
#[test]
fn transition_in_transition_state_counts_as_pending() {
    const TRANSITION: &str = "0002_transition_0001_add_users.sql";
    let project = with_migrator(&[(TRANSITION, true, true)]);
    project.write_migration(
        Folder::TransitionMigrations,
        &TRANSITION.to_string(),
        SQL,
    );

    let stdout = stdout_str(&edda(project.path(), &["status"]));
    assert_eq!(items(&stdout, PENDING_TRANSITIONS), [TRANSITION]);
    assert_eq!(items(&stdout, PENDING_MIGRATIONS), Vec::<String>::new());

    let flagged = edda(project.path(), &["status", "--fail-on-pending"]);
    assert_code(&flagged, 5);
    assert!(
        stderr_str(&flagged).contains(TRANSITION),
        "stderr: {}",
        stderr_str(&flagged)
    );
}
