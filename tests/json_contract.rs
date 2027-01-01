//! The `--json` contract of every command (T501; Req 27, Req 41, A20, A21): a failure is
//! exactly one `{"ok":false,"error":{…}}` object on stdout with its diagnostics on stderr,
//! a success is one `{"ok":true,…}` object, and neither format ever changes the exit code.
//! `output_layer.rs` proves the stream discipline of one scenario in depth; this is the
//! same contract as a table over every code of Req 26.

mod common;

use std::path::Path;
use std::process::Output;

use common::{Folder, Project, assert_code, edda, stderr_str, stdout_json};
use edda::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
use edda::db::Backend;
use edda::db::sqlite::SqliteBackend;
use edda::error::ErrorCode;
use serde_json::Value;

const CONFIG: &str = "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: ./dev.db } }\n";
const SQL: &str = "SELECT 1;\n";
const TABLE: &str = "edda_migrations";

/// One failing scenario: the command line, the project it runs in, and the code of
/// Req 26 both formats have to report.
struct Case {
    /// What the scenario is, for the assertion messages.
    scenario: &'static str,
    args: &'static [&'static str],
    exit: i32,
    code: ErrorCode,
    setup: fn() -> Project,
}

/// One row per exit code of the Req 26 table a command can reach (Req 27).
const CASES: &[Case] = &[
    Case {
        scenario: "unknown flag",
        args: &["list", "--bogus"],
        exit: 2,
        code: ErrorCode::E_USAGE,
        setup: || Project::new(),
    },
    Case {
        scenario: "no edda.yaml",
        args: &["list"],
        exit: 3,
        code: ErrorCode::E_CONFIG,
        setup: || Project::new(),
    },
    Case {
        scenario: "apply with no migrations table",
        args: &["apply"],
        exit: 4,
        code: ErrorCode::E_NOT_INITIALIZED,
        setup: || without_table(folders(Project::with_config(CONFIG))),
    },
    Case {
        scenario: "apply of a failing migration",
        args: &["apply"],
        exit: 5,
        code: ErrorCode::E_APPLY_FAILED,
        setup: || {
            let project = with_table(&[]);
            project.write_migration(
                Folder::Migrations,
                "0001_broken.sql",
                "CREATE TABLE broke_it (id INTEGER);\nINSERT INTO nope VALUES(1);",
            );
            project
        },
    },
    Case {
        scenario: "create with no id left",
        args: &["create", "one_too_many"],
        exit: 6,
        code: ErrorCode::E_ID_SPACE_EXHAUSTED,
        setup: || {
            let project = Project::new();
            assert_code(&edda(project.path(), &["init"]), 0);
            project.write_migration(Folder::Migrations, "9999_last.sql", SQL);
            project
        },
    },
    Case {
        scenario: "status of a drifted project",
        args: &["status"],
        exit: 7,
        code: ErrorCode::E_DRIFT,
        setup: || {
            let project = with_table(&["0004_dropped.sql"]);
            project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
            project
        },
    },
    Case {
        scenario: "a folder holding a non-.sql file",
        args: &["list"],
        exit: 8,
        code: ErrorCode::E_IO,
        setup: || {
            let project = folders(Project::with_config(CONFIG));
            std::fs::write(
                project.path().join(MIGRATIONS_FOLDER).join("notes.md"),
                "not a migration",
            )
            .expect("write notes.md");
            project
        },
    },
    Case {
        scenario: "apply of a database path it cannot open",
        args: &["apply"],
        exit: 9,
        code: ErrorCode::E_BACKEND,
        setup: || {
            folders(Project::with_config(
                "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: absent/dev.db } }\n",
            ))
        },
    },
    Case {
        scenario: "finalize of a transition with no finalization",
        args: &["finalize", "1"],
        exit: 1,
        code: ErrorCode::E_ERROR,
        setup: || {
            let project = folders(Project::with_config(CONFIG));
            project.write_migration(
                Folder::TransitionMigrations,
                "0002_transition_0001_add_users.sql",
                SQL,
            );
            project
        },
    },
];

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// `args` plus the `--json` of A21.
fn json_args<'a>(args: &'a [&'a str]) -> Vec<&'a str> {
    let mut argv = args.to_vec();
    argv.push("--json");
    argv
}

fn folders(project: Project) -> Project {
    for folder in [MIGRATIONS_FOLDER, TRANSITION_FOLDER, FINALIZATION_FOLDER] {
        std::fs::create_dir_all(project.path().join(folder)).expect("create a folder");
    }

    project
}

/// A project whose `dev.db` holds `applied` rows in the migrations table.
fn with_table(applied: &[&str]) -> Project {
    let project = folders(Project::with_config(CONFIG));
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

/// A project whose `dev.db` exists but holds no migrations table.
fn without_table(project: Project) -> Project {
    SqliteBackend::create(&project.sqlite_path()).expect("create the database");
    project
}

/// Criteria 1, 2, 3 and 4: every failure of every command is one envelope on stdout, its
/// diagnostics on stderr, and the same exit code with or without `--json`.
#[test]
fn every_failure_is_one_envelope_at_the_same_code() {
    for case in CASES {
        let json_run = {
            let project = (case.setup)();
            edda(project.path(), &json_args(case.args))
        };
        assert_code(&json_run, case.exit);

        let text = stdout(&json_run);
        assert_eq!(
            text.lines().count(),
            1,
            "{}: stdout holds one object: {text:?}",
            case.scenario
        );
        let envelope = stdout_json(&json_run);
        assert_eq!(envelope["ok"], false, "{}: {text}", case.scenario);
        assert_eq!(
            envelope["error"]["code"],
            case.code.as_str(),
            "{}: {text}",
            case.scenario
        );

        assert_eq!(
            envelope["error"]["code"]
                .as_str()
                .and_then(ErrorCode::from_str)
                .map(ErrorCode::as_i32),
            Some(case.exit),
            "{}: the code of {} does not map to the exit code",
            case.scenario,
            case.code.as_str()
        );

        let message = envelope["error"]["message"].as_str().unwrap_or_default();
        assert!(
            !message.is_empty(),
            "{}: the object names nothing: {text}",
            case.scenario
        );
        let stderr = stderr_str(&json_run);
        assert!(
            stderr.contains(message),
            "{}: the diagnostics belong on stderr; stdout {text:?}, stderr {stderr:?}",
            case.scenario
        );
        assert!(
            !text.lines().any(|line| line.starts_with("hint:")),
            "{}: a hint is a diagnostic line, so it never reaches stdout: {text:?}",
            case.scenario
        );

        if let Some(hint) = envelope["error"]["hint"].as_str() {
            assert!(
                stderr.contains(&format!("hint: {hint}")),
                "{}: the hint belongs on stderr: {stderr:?}",
                case.scenario
            );
        }

        let human = {
            let project = (case.setup)();
            edda(project.path(), case.args)
        };
        assert_code(&human, case.exit);

        let text = stdout(&human);
        assert!(
            text.is_empty() || serde_json::from_str::<Value>(&text).is_err(),
            "{}: the human path prints text, not an object: {text:?}",
            case.scenario
        );
        assert!(
            serde_json::from_str::<Value>(&stdout(&json_run)).is_ok(),
            "{}: the `--json` stdout is not one document",
            case.scenario
        );
    }
}

/// Criterion 5: a success carries `ok: true` beside the command payload in every format,
/// and `version --json` is exactly the A21 object.
#[test]
fn success_has_ok_true() {
    let healthy = || {
        let project = with_table(&["0000_init_migrator.sql"]);
        project.write_migration(Folder::Migrations, "0000_init_migrator.sql", SQL);
        project
    };

    // `list` prints the three folders (Design 5.a) inside the same envelope as every
    // other command, so automation parses one shape: `ok` is present on success too.
    let project = healthy();
    let output = edda(project.path(), &["list", "--json"]);
    assert_code(&output, 0);
    assert_eq!(stdout(&output).lines().count(), 1, "{}", stdout(&output));
    let value = stdout_json(&output);
    assert_eq!(value["ok"], true);
    assert_eq!(value["migrations"][0]["name"], "0000_init_migrator.sql");
    assert!(value["transitions"].is_array() && value["finalizations"].is_array());

    let project = healthy();
    let output = edda(project.path(), &["status", "--json"]);
    assert_code(&output, 0);
    let value = stdout_json(&output);
    assert_eq!(value["ok"], true);
    assert_eq!(value["applied"], 1);
    assert_eq!(value["drift"], Value::Array(Vec::new()));
    for key in ["migrations", "transitions", "finalizations"] {
        assert!(value[key].is_array(), "{key} missing from {}", value);
    }
    assert_eq!(edda(healthy().path(), &["status"]).status, output.status);

    let project = Project::new();
    let output = edda(project.path(), &["version", "--json"]);
    assert_code(&output, 0);
    assert_eq!(
        stdout(&output),
        format!(
            "{{\"ok\":true,\"version\":\"{}\"}}\n",
            env!("CARGO_PKG_VERSION")
        )
    );
    assert_eq!(
        stdout_json(&output),
        serde_json::json!({"ok": true, "version": env!("CARGO_PKG_VERSION")})
    );
    assert_eq!(
        edda(Project::new().path(), &["version"]).status,
        output.status,
        "the format does not decide the exit code (A20)"
    );
}

/// Req 41 read with the round 11 ruling: the one object of a failing run may carry the
/// command's own payload keys, and `ok` and `error` survive beside them. A drifting
/// `status` is that case — `drift` lists what a consumer has to go and restore.
#[test]
fn a_failing_object_may_carry_payload_keys() {
    let drifted = || {
        let project = with_table(&["0004_dropped.sql"]);
        project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
        project
    };
    let output = edda(drifted().path(), &["status", "--json"]);
    assert_code(&output, 7);
    let text = stdout(&output);
    assert_eq!(text.lines().count(), 1, "stdout holds one object: {text:?}");
    let envelope = stdout_json(&output);
    assert_eq!(
        envelope["ok"], false,
        "a payload never replaces `ok`: {text}"
    );
    assert_eq!(
        envelope["error"]["code"],
        ErrorCode::E_DRIFT.as_str(),
        "a payload never replaces `error`: {text}"
    );
    assert_eq!(envelope["drift"][0]["name"], "0004_dropped.sql", "{text}");
    assert_eq!(envelope["applied"], 1, "{text}");
    // A payload that is not a map would be dropped rather than printed bare, which is
    // what every other row of `CASES` — an error with nothing to add — prints.
    let plain = edda(Project::new().path(), &["list", "--bogus", "--json"]);
    assert_code(&plain, 2);
    assert_eq!(
        stdout_json(&plain).as_object().expect("object").len(),
        2,
        "{}",
        stdout(&plain)
    );
}

/// Criterion 6: a failure with nothing to suggest has no `hint` key at all, on either
/// stream. Usage and I/O errors are the two codes `edda` raises without a hint.
#[test]
fn hint_absent_when_none() {
    let project = Project::new();
    let output = edda(project.path(), &["list", "--bogus", "--json"]);
    assert_code(&output, 2);

    let text = stdout(&output);
    let envelope = stdout_json(&output);
    assert_eq!(envelope["error"]["code"], "E_USAGE");
    assert!(
        !envelope["error"]
            .as_object()
            .expect("error object")
            .contains_key("hint"),
        "{text}"
    );
    assert!(!text.contains("hint"), "stdout: {text}");

    let project = folders(Project::with_config(CONFIG));
    std::fs::write(project.path().join(MIGRATIONS_FOLDER).join("notes.md"), "x").expect("write");
    let output = edda(project.path(), &["list", "--json"]);
    assert_code(&output, 8);

    let text = stdout(&output);
    let envelope = stdout_json(&output);
    assert_eq!(envelope["error"]["code"], "E_IO");
    assert!(
        !envelope["error"]
            .as_object()
            .expect("error object")
            .contains_key("hint"),
        "{text}"
    );
    assert!(!text.contains("hint"), "stdout: {text}");
}

/// The flag itself is global: no subcommand rejects `--json` as an unknown flag (A21).
#[test]
fn every_subcommand_takes_the_json_flag() {
    for args in [
        vec!["init"],
        vec!["create", "add_orders"],
        vec!["apply"],
        vec!["finalize", "1"],
        vec!["list"],
        vec!["status"],
        vec!["version"],
    ] {
        let project = Project::new();
        let code = run(project.path(), &json_args(&args));
        assert_ne!(
            code,
            2,
            "`edda {} --json` refused the flag instead of running",
            args.join(" ")
        );
    }
}

fn run(dir: &Path, args: &[&str]) -> i32 {
    edda(dir, args).status.code().expect("the command exited")
}
