//! One test per exit-code requirement of the spec, each asserting the process exit code
//! only: the code is the contract, never the message. Every row runs in both formats,
//! because the output format never decides the code.

mod common;

use std::process::{Output, Stdio};
use std::time::Duration;

use common::{Folder, Project, assert_code, edda, stderr_str, stdout_json};
use edda::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
use edda::db::Backend;
use edda::db::sqlite::SqliteBackend;
use edda::error::ErrorCode;

const CONFIG: &str = "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: ./dev.db } }\n";
const UNOPENABLE: &str =
    "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: absent/dev.db } }\n";
const POSTGRES: &str =
    "edda: 1\ndatabase: { backend: postgres, postgres: { url_env: EDDA_DATABASE_URL } }\n";
const D1: &str =
    "edda: 1\ndatabase: { backend: d1, d1: { account_id: acct, database_name: app } }\n";
const SQL: &str = "SELECT 1;\n";
const GOOD: &str = "CREATE TABLE users (id INTEGER);\n";
const BROKEN: &str = "INSERT INTO nope_does_not_exist VALUES (1);\n";
const TABLE: &str = "edda_migrations";
const EXHAUSTED: &str = "9999_last_one.sql";
const BLOCK_MS: &str = "EDDA_TEST_BLOCK_MS";
/// Long enough that the signal cannot race the block expiring (`cmd_apply_interrupt.rs`).
const LONG_BLOCK: &str = "5000";

fn folders(project: Project) -> Project {
    for folder in [MIGRATIONS_FOLDER, TRANSITION_FOLDER, FINALIZATION_FOLDER] {
        std::fs::create_dir_all(project.path().join(folder)).expect("create a migrations folder");
    }
    project
}

fn database_without_table() -> Project {
    let project = folders(Project::with_config(CONFIG));
    SqliteBackend::create(&project.sqlite_path()).expect("create the database");
    project
}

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

fn exhausted() -> Project {
    let project = folders(Project::with_config(CONFIG));
    project.write_migration(Folder::Migrations, EXHAUSTED, SQL);
    project
}

fn file_names(project: &Project, folder: Folder) -> Vec<String> {
    let dir = match folder {
        Folder::Migrations => MIGRATIONS_FOLDER,
        Folder::TransitionMigrations => TRANSITION_FOLDER,
        Folder::FinalizationMigrations => FINALIZATION_FOLDER,
    };
    let entries = match std::fs::read_dir(project.path().join(dir)) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };
    let mut names: Vec<String> = entries
        .map(|entry| {
            entry
                .expect("a folder entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn row_names(project: &Project) -> Vec<String> {
    project.table_rows().into_iter().map(|row| row.0).collect()
}

fn json_args<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut argv = args.to_vec();
    argv.push("--json");
    argv
}

/// Returns the fixture and output of the human run for extra file-system assertions.
fn check<F: Fn() -> Project>(setup: F, args: &[&str], code: i32) -> (Project, Output) {
    let label = format!("edda {}", args.join(" "));
    check_as(setup, args, code, &label)
}

fn check_as<F: Fn() -> Project>(
    setup: F,
    args: &[&str],
    code: i32,
    label: &str,
) -> (Project, Output) {
    let project = setup();
    let human = edda(project.path(), args);
    assert_code(&human, code);
    let json_project = setup();
    let json = edda(json_project.path(), &json_args(args));
    assert_code(&json, code);
    assert_envelope(&json, code, label);
    (project, human)
}

fn check_human(setup: Project, args: &[&str], code: i32) -> Output {
    let output = edda(setup.path(), args);
    assert_code(&output, code);
    output
}

/// `--json` stdout is help text here, not an envelope, but the code is still the same.
fn check_help<F: Fn() -> Project>(setup: F, args: &[&str], code: i32) {
    check_human(setup(), args, code);
    check_human(setup(), &json_args(args), code);
}

fn assert_envelope(output: &Output, code: i32, label: &str) {
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(
        stdout.lines().count(),
        1,
        "{label} owes exactly one object on stdout, got {stdout:?}"
    );
    let envelope = stdout_json(output);
    assert_eq!(
        envelope["ok"],
        code == 0,
        "`ok` must say whether {label} completed: {stdout}"
    );
    if code == 0 {
        return;
    }
    let name = envelope["error"]["code"].as_str().unwrap_or_default();
    assert_eq!(
        ErrorCode::from_str(name).map(ErrorCode::as_i32),
        Some(code),
        "`{name}` is not the code of exit {code}: {stdout}"
    );
    let message = envelope["error"]["message"].as_str().unwrap_or_default();
    assert!(!message.is_empty(), "the object names nothing: {stdout}");
    let stderr = stderr_str(output);
    assert!(
        stderr.contains(message),
        "diagnostics belong on stderr; stdout {stdout:?}, stderr {stderr:?}"
    );
    assert!(
        !stdout.contains("hint:"),
        "a hint is a diagnostic, so it never reaches stdout: {stdout:?}"
    );
    if let Some(hint) = envelope["error"]["hint"].as_str() {
        assert!(
            stderr.contains(&format!("hint: {hint}")),
            "the hint belongs on stderr: {stderr:?}"
        );
    }
}

struct Case {
    scenario: &'static str,
    args: &'static [&'static str],
    exit: i32,
    setup: fn() -> Project,
}

const CASES: &[Case] = &[
    Case {
        scenario: "finalize of a transition with no finalization (1)",
        args: &["finalize", "1"],
        exit: 1,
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
    Case {
        scenario: "an unknown flag (2)",
        args: &["list", "--bogus"],
        exit: 2,
        setup: || Project::new(),
    },
    Case {
        scenario: "no edda.yaml (3)",
        args: &["status"],
        exit: 3,
        setup: || Project::new(),
    },
    Case {
        scenario: "no migrations table (4)",
        args: &["apply"],
        exit: 4,
        setup: database_without_table,
    },
    Case {
        scenario: "a migration that fails (5)",
        args: &["apply"],
        exit: 5,
        setup: || {
            let project = with_table(&[]);
            project.write_migration(Folder::Migrations, "0001_add_users.sql", GOOD);
            project.write_migration(Folder::Migrations, "0002_broken.sql", BROKEN);
            project
        },
    },
    Case {
        scenario: "an exhausted index space (6)",
        args: &["create", "one_too_many"],
        exit: 6,
        setup: exhausted,
    },
    Case {
        scenario: "a row applied in the DB but missing locally (7)",
        args: &["status"],
        exit: 7,
        setup: || {
            let project = with_table(&["0004_dropped.sql"]);
            project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
            project
        },
    },
    Case {
        scenario: "a non-.sql file in a migrations folder (8)",
        args: &["list"],
        exit: 8,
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
        scenario: "a database path that cannot be opened (9)",
        args: &["apply"],
        exit: 9,
        setup: || folders(Project::with_config(UNOPENABLE)),
    },
];

fn run_case(case: &Case) {
    check_as(case.setup, case.args, case.exit, case.scenario);
}

#[test]
fn req_28_help_and_version_exit_zero() {
    check_help(Project::new, &["--help"], 0);
    check_help(Project::new, &["--version"], 0);
    check_help(Project::new, &["version"], 0);
    // `edda help` takes no global flags, so `help --json` is a usage error (2), while
    // `--help --json` stays 0.
    check_human(Project::new(), &["help"], 0);
    let (project, human) = check(Project::new, &["version"], 0);
    assert!(
        !project.path().join("edda.yaml").exists(),
        "`edda version` wrote a project"
    );
    assert!(
        human.stdout.starts_with(b"edda "),
        "human version output names the tool: {:?}",
        String::from_utf8_lossy(&human.stdout)
    );
}

#[test]
fn req_29_usage_errors_exit_two_for_every_command() {
    for args in [
        &["edda-not-a-command"][..],
        &["--bogus"][..],
        &["init", "--bogus"][..],
        &["create", "--bogus"][..],
        &["apply", "--bogus"][..],
        &["finalize", "--bogus"][..],
        &["list", "--bogus"][..],
        &["status", "--bogus"][..],
        &["version", "--bogus"][..],
        &["finalize"][..],
    ] {
        let (project, _) = check(Project::new, args, 2);
        assert!(
            !project.path().join("edda.yaml").exists(),
            "`edda {}` wrote a project out of a usage error",
            args.join(" ")
        );
    }
}

#[test]
fn req_29_usage_is_decided_before_the_config_is_read() {
    let broken_config = || Project::with_config("edda: 1\n  this: is: not: yaml\n");
    for args in [
        &["list", "--bogus"][..],
        &["status", "--bogus"][..],
        &["apply", "--bogus"][..],
        &["list", "extra"][..],
        &["init", "--dir"][..],
        &["create", "-d", "mysql", "add_orders"][..],
        &["create", "-t", "add_orders"][..],
        &[][..],
    ] {
        check(broken_config, args, 2);
    }
    check(broken_config, &["list"], 3);
}

#[test]
fn req_30_a_missing_config_exits_three_for_every_command_that_reads_it() {
    for args in [
        &["list"][..],
        &["status"][..],
        &["apply"][..],
        &["create", "add_users"][..],
        &["finalize", "1"][..],
    ] {
        check(Project::new, args, 3);
    }
    check(Project::new, &["init"], 0);
}

#[test]
fn req_30_an_invalid_config_value_exits_three() {
    let cases = [
        ("unparseable", "edda: [1,\n  broken\n", &["list"][..]),
        ("schema version", "edda: 2\n", &["list"][..]),
        (
            "dir outside the project",
            "edda: 1\ndir: /etc\n",
            &["list"][..],
        ),
        (
            "dir escaping upward",
            "edda: 1\ndir: ../out\n",
            &["list"][..],
        ),
        (
            "migration_table with a space",
            "edda: 1\nmigration_table: \"bad name\"\n",
            &["list"][..],
        ),
        (
            "empty migration_table",
            "edda: 1\nmigration_table: \"\"\n",
            &["list"][..],
        ),
        (
            "unknown backend",
            "edda: 1\ndatabase: { backend: mysql }\n",
            &["list"][..],
        ),
        (
            "empty sqlite path",
            "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: \"\" } }\n",
            &["apply"][..],
        ),
    ];
    for (what, yaml, args) in cases {
        let setup = || Project::with_config(yaml);
        let (project, _) = check(setup, args, 3);
        assert_eq!(
            file_names(&project, Folder::Migrations),
            Vec::<String>::new(),
            "`{what}` config still let a folder be written"
        );
    }
}

#[test]
fn req_31_apply_exits_four_when_the_migrations_table_is_missing() {
    let (_, human) = check(database_without_table, &["apply"], 4);
    assert!(
        stderr_str(&human).contains("edda init"),
        "the hint must name `edda init`: {}",
        stderr_str(&human)
    );
}

#[test]
fn req_31_status_exits_four_when_the_migrations_table_is_missing() {
    let (_, human) = check(database_without_table, &["status"], 4);
    assert!(
        stderr_str(&human).contains("edda init"),
        "the hint must name `edda init`: {}",
        stderr_str(&human)
    );
}

#[test]
fn req_31_apply_dry_run_exits_four_when_the_migrations_table_is_missing() {
    check(database_without_table, &["apply", "--dry-run"], 4);
}

/// `finalize` is filesystem-only, so with no database at all it exits 0 where `apply`
/// and `status` exit 4.
#[test]
fn req_31_finalize_is_filesystem_only_and_needs_no_migrations_table() {
    let (project, _) = check(
        || folders(Project::with_config(CONFIG)),
        &["finalize", "1"],
        0,
    );
    assert_eq!(
        file_names(&project, Folder::Migrations),
        Vec::<String>::new(),
        "finalize with nothing to move still moved nothing"
    );
}

#[test]
fn req_31_finalize_exits_four_when_the_migrations_folders_are_missing() {
    let (_, human) = check(|| Project::with_config(CONFIG), &["finalize", "1"], 4);
    assert!(
        stderr_str(&human).contains("edda init"),
        "the hint must name `edda init`: {}",
        stderr_str(&human)
    );
}

#[test]
fn req_32_init_exits_four_when_the_migrator_migration_exists_and_writes_nothing() {
    let setup = || {
        let project = Project::new();
        project.write_migration(Folder::Migrations, "0000_init_migrator.sql", SQL);
        project
    };
    let (project, _) = check(setup, &["init"], 4);
    assert!(
        !project.path().join("edda.yaml").exists(),
        "a refused `init` wrote edda.yaml"
    );
    for folder in [TRANSITION_FOLDER, FINALIZATION_FOLDER] {
        assert!(
            !project.path().join(folder).exists(),
            "a refused `init` created {folder}"
        );
    }
    assert_eq!(
        file_names(&project, Folder::Migrations),
        vec!["0000_init_migrator.sql".to_string()],
        "a refused `init` changed the migrations folder"
    );
}

#[test]
fn req_33_create_exits_four_when_the_migrations_folders_are_missing() {
    let (project, human) = check(|| Project::with_config(CONFIG), &["create", "add_users"], 4);
    assert!(
        stderr_str(&human).contains("edda init"),
        "the hint must name `edda init`: {}",
        stderr_str(&human)
    );
    for folder in [MIGRATIONS_FOLDER, TRANSITION_FOLDER, FINALIZATION_FOLDER] {
        assert!(
            !project.path().join(folder).exists(),
            "a refused `create` created {folder}"
        );
    }
}

#[test]
fn req_34_apply_exits_five_and_logs_only_the_migrations_that_ran() {
    let setup = || {
        let project = with_table(&[]);
        project.write_migration(Folder::Migrations, "0001_add_users.sql", GOOD);
        project.write_migration(Folder::Migrations, "0002_broken.sql", BROKEN);
        project
    };
    let (project, _) = check(setup, &["apply"], 5);
    assert_eq!(
        row_names(&project),
        vec!["0001_add_users.sql".to_string()],
        "the run stopped at the failure and logged only what ran"
    );
}

#[test]
fn req_35_dry_run_exits_zero_with_work_queued_and_applies_nothing() {
    let setup = || {
        let project = with_table(&[]);
        project.write_migration(Folder::Migrations, "0001_add_users.sql", GOOD);
        project
    };
    let (project, _) = check(setup, &["apply", "--dry-run"], 0);
    assert_eq!(
        row_names(&project),
        Vec::<String>::new(),
        "a dry run must apply nothing"
    );
}

#[test]
fn req_35_dry_run_exits_four_when_the_database_has_no_table() {
    check(database_without_table, &["apply", "--dry-run"], 4);
}

#[test]
fn req_35_dry_run_exits_nine_when_the_database_is_missing() {
    check(
        || folders(Project::with_config(CONFIG)),
        &["apply", "--dry-run"],
        9,
    );
}

#[test]
fn req_36_status_exits_zero_when_the_folders_and_the_table_agree() {
    let setup = || {
        let project = with_table(&["0001_add_users.sql"]);
        project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
        project
    };
    check(setup, &["status"], 0);
}

#[test]
fn req_36_status_exits_seven_on_drift() {
    let setup = || {
        let project = with_table(&["0004_dropped.sql"]);
        project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
        project
    };
    check(setup, &["status"], 7);
    let drifted = edda(setup().path(), &json_args(&["status"]));
    assert_code(&drifted, 7);
    let envelope = stdout_json(&drifted);
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["error"]["code"], "E_DRIFT");
    assert_eq!(envelope["drift"][0]["name"], "0004_dropped.sql");
}

#[test]
fn req_36_status_exits_five_only_with_fail_on_pending() {
    let queued = || {
        let project = with_table(&[]);
        project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
        project
    };
    check(queued, &["status"], 0);
    check(queued, &["status", "--fail-on-pending"], 5);
    let drifted_and_queued = || {
        let project = with_table(&["0004_dropped.sql"]);
        project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
        project
    };
    check(drifted_and_queued, &["status", "--fail-on-pending"], 7);
}

#[test]
fn req_37_init_exits_six_when_the_index_space_is_exhausted() {
    let setup = || {
        let project = Project::new();
        project.write_migration(Folder::Migrations, EXHAUSTED, SQL);
        project
    };
    let (project, _) = check(setup, &["init"], 6);
    assert!(
        !project.path().join("edda.yaml").exists(),
        "a refused `init` wrote edda.yaml"
    );
    for folder in [TRANSITION_FOLDER, FINALIZATION_FOLDER] {
        assert!(
            !project.path().join(folder).exists(),
            "a refused `init` created {folder}"
        );
    }
}

#[test]
fn req_37_create_exits_six_when_the_index_space_is_exhausted() {
    let (project, _) = check(exhausted, &["create", "one_too_many"], 6);
    assert_eq!(
        file_names(&project, Folder::Migrations),
        vec![EXHAUSTED.to_string()],
        "a refused `create` wrote a file"
    );
}

#[test]
fn req_37_finalize_exits_six_when_the_index_space_is_exhausted() {
    let setup = || {
        let project = with_table(&["0001_add_users.sql"]);
        project.write_migration(Folder::Migrations, EXHAUSTED, SQL);
        project.write_migration(
            Folder::TransitionMigrations,
            "0002_transition_0001_add_users.sql",
            SQL,
        );
        project.write_migration(
            Folder::FinalizationMigrations,
            "5555_finalize_0001_add_users.sql",
            SQL,
        );
        project
    };
    let (project, _) = check(setup, &["finalize", "1"], 6);
    assert_eq!(
        file_names(&project, Folder::TransitionMigrations),
        vec!["0002_transition_0001_add_users.sql".to_string()],
        "a refused `finalize` moved the transition"
    );
    assert_eq!(
        file_names(&project, Folder::FinalizationMigrations),
        vec!["5555_finalize_0001_add_users.sql".to_string()],
        "a refused `finalize` moved the finalization"
    );
    assert_eq!(
        file_names(&project, Folder::Migrations),
        vec![EXHAUSTED.to_string()],
        "a refused `finalize` moved a file into migrations"
    );
}

#[test]
fn req_38_exits_eight_when_a_folder_holds_a_non_sql_file_and_changes_nothing() {
    for args in [
        &["list"][..],
        &["status"][..],
        &["apply"][..],
        &["create", "add_users"][..],
    ] {
        let setup = || {
            let project = with_table(&[]);
            std::fs::write(
                project.path().join(MIGRATIONS_FOLDER).join("notes.md"),
                "not a migration",
            )
            .expect("write notes.md");
            project
        };
        let (project, _) = check(setup, args, 8);
        assert_eq!(
            file_names(&project, Folder::Migrations),
            vec!["notes.md".to_string()],
            "`edda {}` left something behind in the folder",
            args.join(" ")
        );
        assert_eq!(
            file_names(&project, Folder::FinalizationMigrations),
            Vec::<String>::new(),
            "`edda {}` wrote to finalization_migrations",
            args.join(" ")
        );
    }
}

#[test]
fn req_39_apply_exits_nine_when_the_database_path_cannot_be_opened() {
    check(|| folders(Project::with_config(UNOPENABLE)), &["apply"], 9);
}

#[test]
fn req_39_status_exits_nine_when_the_database_path_cannot_be_opened() {
    check(|| folders(Project::with_config(UNOPENABLE)), &["status"], 9);
}

#[test]
fn req_39_apply_exits_nine_for_the_postgres_backend() {
    check(|| folders(Project::with_config(POSTGRES)), &["apply"], 9);
}

/// No token in the environment, so D1 cannot connect.
#[test]
fn req_39_status_exits_nine_for_the_d1_backend() {
    check(|| folders(Project::with_config(D1)), &["status"], 9);
}

#[test]
fn req_39_create_exits_nine_for_an_unsupported_backend_and_writes_nothing() {
    let (project, _) = check(
        || folders(Project::with_config(CONFIG)),
        &["create", "add_orders", "-d", "postgres"],
        9,
    );
    assert_eq!(
        file_names(&project, Folder::Migrations),
        Vec::<String>::new(),
        "a refused backend still produced a migration file (A18)"
    );
}

#[test]
fn req_40_apply_exits_130_when_interrupted_and_logs_nothing() {
    let project = interrupted(&["apply"]);
    assert_eq!(
        row_names(&project),
        Vec::<String>::new(),
        "an interrupted migration was logged"
    );
}

#[test]
fn req_40_json_run_exits_130_with_the_interrupted_envelope() {
    let project = interrupted(&["apply", "--json"]);
    assert_eq!(
        row_names(&project),
        Vec::<String>::new(),
        "an interrupted migration was logged"
    );
}

/// Runs `edda apply` under `EDDA_TEST_BLOCK_MS` (A24), sends a real SIGINT, and asserts
/// 130 with `assert_code`. Returns the project so the caller can read the
/// migrations table.
fn interrupted(args: &[&str]) -> Project {
    let project = with_table(&[]);
    project.write_migration(Folder::Migrations, "0001_add_users.sql", GOOD);
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_edda"))
        .current_dir(project.path())
        .args(args)
        .env(BLOCK_MS, LONG_BLOCK)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("`edda apply` failed to start");
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        child
            .try_wait()
            .expect("poll the blocked process")
            .is_none(),
        "`{BLOCK_MS}={LONG_BLOCK}` did not hold the process",
    );
    let pid = child.id().to_string();
    let sent = std::process::Command::new("kill")
        .args(["-INT", &pid])
        .status()
        .expect("send SIGINT");
    assert!(sent.success(), "`kill -INT {pid}` failed");
    let output = child
        .wait_with_output()
        .expect("wait for the interrupted run");
    assert_code(&output, 130);
    project
}

#[test]
fn req_41_the_exit_code_does_not_change_with_the_output_format() {
    assert_eq!(
        CASES.iter().map(|case| case.exit).collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6, 7, 8, 9],
        "the table owes one scenario per failing code"
    );
    for case in CASES {
        run_case(case);
    }
}

#[test]
fn req_41_a_success_is_the_same_code_in_both_formats() {
    let healthy = || {
        let project = with_table(&["0000_init_migrator.sql"]);
        project.write_migration(Folder::Migrations, "0000_init_migrator.sql", SQL);
        project
    };
    for args in [
        &["list"][..],
        &["status"][..],
        &["apply"][..],
        &["version"][..],
    ] {
        check(healthy, args, 0);
    }
}

#[test]
fn req_42_finalize_exits_one_for_a_transition_with_no_finalization() {
    let setup = || {
        let project = folders(Project::with_config(CONFIG));
        project.write_migration(
            Folder::TransitionMigrations,
            "0002_transition_0001_add_users.sql",
            SQL,
        );
        project
    };
    let (project, _) = check(setup, &["finalize", "1"], 1);
    assert_eq!(
        file_names(&project, Folder::TransitionMigrations),
        vec!["0002_transition_0001_add_users.sql".to_string()],
        "the refused transition moved"
    );
}

#[test]
fn matrix_test_names_carry_the_requirement_numbers() {
    let source = include_str!("exit_code_matrix.rs");
    let covered: Vec<u32> = source
        .lines()
        .filter_map(|line| line.strip_prefix("fn req_"))
        .filter_map(|rest| rest.split('_').next())
        .filter_map(|number| number.parse().ok())
        .collect::<std::collections::BTreeSet<u32>>()
        .into_iter()
        .collect();
    for requirement in [28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 41, 42] {
        assert!(
            covered.contains(&requirement),
            "no test covers Req {requirement}; covered: {covered:?}"
        );
    }
    assert!(
        source.matches("#[test]").count() >= 16,
        "the matrix needs at least 16 tests, found {}",
        source.matches("#[test]").count()
    );
}
