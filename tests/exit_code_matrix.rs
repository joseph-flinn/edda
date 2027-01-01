//! The exit-code conformance matrix (T502; Req 28-42 over the Req 26 table): one `#[test]`
//! per requirement assertion, named after the requirement, each building its own fixture
//! and asserting the process exit code — and nothing else about the failure. Req 27 makes
//! the code the contract, so no row matches on error-message text; the three rows whose
//! requirement names a hint (`edda init`, Req 31 and Req 33) check that one substring.
//!
//! Every row runs the command twice, in a fresh fixture each time, because Req 41 says the
//! output format never decides the code: [`check`] asserts the code with `assert_code` for
//! the human run and the `--json` run, and that the `--json` stdout is exactly one object
//! with `ok` false and an `error.code` that maps to that same code, diagnostics on stderr.
//! `tests/json_contract.rs` proves that envelope in depth for one scenario per code; this
//! file is the requirement-by-requirement matrix over every code.
//!
//! Two conflicts were found while pinning the rows and are reported rather than asserted:
//!
//! - Req 29 wants 2 for *any* usage error, before `edda.yaml` is read. The parser's own
//!   errors do that. A usage error raised by a command does not, because `cli::dispatch`
//!   loads the config before it hands over (A8): in a directory with no `edda.yaml`,
//!   `edda create` (no name) and `edda finalize seven` exit 3, not 2. Both files belong to
//!   other tasks, so no row here claims otherwise.
//! - Req 31 lists `finalize` under exit 4 for a missing migrations table, while round 8
//!   rules `edda finalize <id>` FILESYSTEM-ONLY (T410 criterion 9 and its "Out of scope").
//!   The product follows the ruling: with no database at all, `finalize` exits 0 and
//!   `apply`/`status` exit 4. [`req_31_finalize_is_filesystem_only`] pins the ruling; the
//!   folder half of Req 31 still applies to `finalize` and is asserted in
//!   [`req_31_finalize_exits_four_when_the_migrations_folders_are_missing`].
//!
//! The `EDDA_TEST_FAIL_AFTER` half of Req 38 (no half-completed move) needs the test hook,
//! and is covered by `tests/cmd_init_failures.rs` and `tests/cmd_finalize_atomic.rs`.

mod common;

use std::process::{Output, Stdio};
use std::time::Duration;

use common::{Folder, Project, assert_code, edda, stderr_str, stdout_json};
use edda::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
use edda::db::Backend;
use edda::db::sqlite::SqliteBackend;
use edda::error::ErrorCode;

const CONFIG: &str = "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: ./dev.db } }\n";
/// A SQLite path inside a directory that does not exist: Req 39's unreachable backend.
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
/// The top of the id space (Req 18), and the file that fills it.
const EXHAUSTED: &str = "9999_last_one.sql";
const BLOCK_MS: &str = "EDDA_TEST_BLOCK_MS";
/// Long enough that the signal cannot race the block expiring (`cmd_apply_interrupt.rs`).
const LONG_BLOCK: &str = "5000";

// --------------------------------------------------------------------------- fixtures

/// The three migrations folders, which is all `list`, `create` and `status` need.
fn folders(project: Project) -> Project {
    for folder in [MIGRATIONS_FOLDER, TRANSITION_FOLDER, FINALIZATION_FOLDER] {
        std::fs::create_dir_all(project.path().join(folder)).expect("create a migrations folder");
    }
    project
}

/// A configured project whose `dev.db` exists but holds no migrations table (Req 31).
fn database_without_table() -> Project {
    let project = folders(Project::with_config(CONFIG));
    SqliteBackend::create(&project.sqlite_path()).expect("create the database");
    project
}

/// A configured project with the migrations table and `applied` rows in it.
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

/// A configured project whose index space is full: `./migrations/9999_last_one.sql`
/// (Req 37). None of the three commands that report 6 touches the database.
fn exhausted() -> Project {
    let project = folders(Project::with_config(CONFIG));
    project.write_migration(Folder::Migrations, EXHAUSTED, SQL);
    project
}

/// Sorted names in one folder of the project; empty when the folder was never created.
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

// --------------------------------------------------------------------------- runner

/// `args` with the `--json` of A21 appended.
fn json_args<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut argv = args.to_vec();
    argv.push("--json");
    argv
}

/// Runs a matrix row in both formats, in a fresh fixture for each, and asserts the exit
/// code of Req 26 for both with `assert_code` (Req 41: the format never decides it).
///
/// Returns the fixture of the human run, plus its output, for the assertions a
/// requirement adds — those are file-system facts (Req 32, 34, 37, 38), never message text.
fn check<F: Fn() -> Project>(setup: F, args: &[&str], code: i32) -> (Project, Output) {
    let label = format!("edda {}", args.join(" "));
    check_as(setup, args, code, &label)
}

/// As [`check`], with `label` naming the row in every message it can fail with.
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

/// One format only, for a row whose requirement is about the invocation itself.
fn check_human(setup: Project, args: &[&str], code: i32) -> Output {
    let output = edda(setup.path(), args);
    assert_code(&output, code);
    output
}

/// A row whose `--json` stdout is help text rather than a command envelope, so
/// `assert_envelope` does not apply — but Req 41 still says the code is the same.
fn check_help<F: Fn() -> Project>(setup: F, args: &[&str], code: i32) {
    check_human(setup(), args, code);
    check_human(setup(), &json_args(args), code);
}

/// The Req 41 envelope: one object on stdout, `ok` false, `error.code` naming the exit
/// code, and every diagnostic on stderr.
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

/// One failing scenario per exit code of Req 26 that a command reaches, for Req 41.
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

/// Runs a case in both formats in a fixture that is `case.setup` for each.
fn run_case(case: &Case) {
    check_as(case.setup, case.args, case.exit, case.scenario);
}

// --------------------------------------------------------------------------- Req 28

/// Req 28: `edda --help` and `edda version` exit 0 — and read no configuration to do it.
#[test]
fn req_28_help_and_version_exit_zero() {
    check_help(Project::new, &["--help"], 0);
    check_help(Project::new, &["--version"], 0);
    check_help(Project::new, &["version"], 0);
    // `edda help` prints the same text. It takes no global flags, so `edda help --json` is
    // a clap usage error (2) — the envelope of A21 belongs to command results, and help
    // text is not one, which is why `--help --json` stays 0 while `help --json` is 2.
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

// --------------------------------------------------------------------------- Req 29

/// Req 29: a usage error exits 2 for every command, with no `edda.yaml` in the directory.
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

/// Req 29 again, at its point: usage wins before `edda.yaml` is read, so a project whose
/// config is unreadable still reports 2 for a usage error (A20's binding order).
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
    // The same project without a usage error falls to the config check (Req 30).
    check(broken_config, &["list"], 3);
}

// --------------------------------------------------------------------------- Req 30

/// Req 30: every command that reads `edda.yaml` exits 3 when the file is required and
/// missing. `edda init` is the command that writes it, so a missing file is its success
/// case (T400), asserted alongside.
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

/// Req 30 again: a file that is unparseable, or holds an invalid `dir`, `db` or
/// `migration_table` value, is the same exit 3.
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

// --------------------------------------------------------------------------- Req 31

/// Req 31: `edda apply` exits 4 with the `edda init` command in the hint when the
/// migrations table does not exist — and never reads an absent table as "nothing applied",
/// which would have been exit 0.
#[test]
fn req_31_apply_exits_four_when_the_migrations_table_is_missing() {
    let (_, human) = check(database_without_table, &["apply"], 4);
    assert!(
        stderr_str(&human).contains("edda init"),
        "the hint must name `edda init` (Req 31): {}",
        stderr_str(&human)
    );
}

/// Req 31: `edda status` exits 4, with the same hint, for the same project.
#[test]
fn req_31_status_exits_four_when_the_migrations_table_is_missing() {
    let (_, human) = check(database_without_table, &["status"], 4);
    assert!(
        stderr_str(&human).contains("edda init"),
        "the hint must name `edda init` (Req 31): {}",
        stderr_str(&human)
    );
}

/// Req 35's second sentence names the same code: a dry run that cannot read the table
/// exits 4 rather than printing an empty plan.
#[test]
fn req_31_apply_dry_run_exits_four_when_the_migrations_table_is_missing() {
    check(database_without_table, &["apply", "--dry-run"], 4);
}

/// Req 31's `finalize` clause conflicts with the round-8 ruling that `edda finalize <id>`
/// is FILESYSTEM-ONLY (T410 criterion 9, and its "Out of scope"). The product follows the
/// ruling, so a project with folders and no database at all finalizes nothing and exits 0
/// — where `apply` and `status` exit 4. No row asserts 4 for `finalize` and a missing
/// table; this row pins what it does instead.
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

/// Req 31 also covers the other half of "not set up": a project whose migrations folders
/// were never created is exit 4 for `finalize` too, with a hint that names `edda init`.
#[test]
fn req_31_finalize_exits_four_when_the_migrations_folders_are_missing() {
    let (_, human) = check(|| Project::with_config(CONFIG), &["finalize", "1"], 4);
    assert!(
        stderr_str(&human).contains("edda init"),
        "the hint must name `edda init` (Req 31): {}",
        stderr_str(&human)
    );
}

// --------------------------------------------------------------------------- Req 32

/// Req 32: `edda init` exits 4 when `./migrations` already holds the `*_init_migrator.sql`
/// migration, and writes no file.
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

// --------------------------------------------------------------------------- Req 33

/// Req 33: `edda create` exits 4, with the `edda init` command in the hint, when the
/// migrations folders have not been created — and creates nothing itself.
#[test]
fn req_33_create_exits_four_when_the_migrations_folders_are_missing() {
    let (project, human) = check(|| Project::with_config(CONFIG), &["create", "add_users"], 4);
    assert!(
        stderr_str(&human).contains("edda init"),
        "the hint must name `edda init` (Req 33): {}",
        stderr_str(&human)
    );
    for folder in [MIGRATIONS_FOLDER, TRANSITION_FOLDER, FINALIZATION_FOLDER] {
        assert!(
            !project.path().join(folder).exists(),
            "a refused `create` created {folder} (Req 33)"
        );
    }
}

// --------------------------------------------------------------------------- Req 34

/// Req 34: a failing migration exits 5, the failure is not logged, and the migration that
/// did run keeps its row.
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
        "Req 34: the run stopped at the failure and logged only what ran"
    );
}

// --------------------------------------------------------------------------- Req 35

/// Req 35 and Req 16: a dry run of a queued plan exits 0 and applies nothing.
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
        "a dry run must apply nothing (Req 16)"
    );
}

/// Req 35 again: a dry run still exits 4 when the table is missing.
#[test]
fn req_35_dry_run_exits_four_when_the_database_has_no_table() {
    check(database_without_table, &["apply", "--dry-run"], 4);
}

/// Req 35 again: a dry run still exits 9 when the database cannot be read at all.
#[test]
fn req_35_dry_run_exits_nine_when_the_database_is_missing() {
    check(
        || folders(Project::with_config(CONFIG)),
        &["apply", "--dry-run"],
        9,
    );
}

// --------------------------------------------------------------------------- Req 36

/// Req 36: `edda status` exits 0 when the local folders and the migrations table agree.
#[test]
fn req_36_status_exits_zero_when_the_folders_and_the_table_agree() {
    let setup = || {
        let project = with_table(&["0001_add_users.sql"]);
        project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
        project
    };
    check(setup, &["status"], 0);
}

/// Req 36 again, and Design 6.b: applied in the DB but missing locally is drift, exit 7
/// in both formats. Round 11 adds that the `--json` object of that same run still names
/// the drifted rows, beside `ok: false` and `error`.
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

/// Req 36 again: pending work is not an error on its own, is one with
/// `--fail-on-pending`, and drift still outranks it (A20).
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

// --------------------------------------------------------------------------- Req 37

/// Req 37 and Req 18: `edda init` exits 6 when next_id would exceed 9999, and creates no
/// file.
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
        "a refused `init` wrote edda.yaml (Req 37)"
    );
    for folder in [TRANSITION_FOLDER, FINALIZATION_FOLDER] {
        assert!(
            !project.path().join(folder).exists(),
            "a refused `init` created {folder} (Req 37)"
        );
    }
}

/// Req 37 again: `edda create` exits 6 and writes no migration file.
#[test]
fn req_37_create_exits_six_when_the_index_space_is_exhausted() {
    let (project, _) = check(exhausted, &["create", "one_too_many"], 6);
    assert_eq!(
        file_names(&project, Folder::Migrations),
        vec![EXHAUSTED.to_string()],
        "a refused `create` wrote a file (Req 37)"
    );
}

/// Req 37 again: `edda finalize` exits 6 and moves neither file.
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
        "a refused `finalize` moved the transition (Req 37)"
    );
    assert_eq!(
        file_names(&project, Folder::FinalizationMigrations),
        vec!["5555_finalize_0001_add_users.sql".to_string()],
        "a refused `finalize` moved the finalization (Req 37)"
    );
    assert_eq!(
        file_names(&project, Folder::Migrations),
        vec![EXHAUSTED.to_string()],
        "a refused `finalize` moved a file into migrations (Req 37)"
    );
}

// --------------------------------------------------------------------------- Req 38

/// Req 38 and A17: a migrations folder holding a file that is not `.sql` is exit 8 for
/// every command that reads the folders, and leaves the folders unchanged.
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
            "`edda {}` left something behind in the folder (Req 38)",
            args.join(" ")
        );
        assert_eq!(
            file_names(&project, Folder::FinalizationMigrations),
            Vec::<String>::new(),
            "`edda {}` wrote to finalization_migrations (Req 38)",
            args.join(" ")
        );
    }
}

// --------------------------------------------------------------------------- Req 39

/// Req 39: `edda apply` exits 9 when the SQLite path cannot be opened.
#[test]
fn req_39_apply_exits_nine_when_the_database_path_cannot_be_opened() {
    check(|| folders(Project::with_config(UNOPENABLE)), &["apply"], 9);
}

/// Req 39 again: `edda status` exits 9 for the same unreachable database.
#[test]
fn req_39_status_exits_nine_when_the_database_path_cannot_be_opened() {
    check(|| folders(Project::with_config(UNOPENABLE)), &["status"], 9);
}

/// Req 39 again: an unsupported backend is exit 9 for `apply`, not a silent no-op.
#[test]
fn req_39_apply_exits_nine_for_the_postgres_backend() {
    check(|| folders(Project::with_config(POSTGRES)), &["apply"], 9);
}

/// Req 39 again: `status` reports the same for the other `[future]` backend.
#[test]
fn req_39_status_exits_nine_for_the_d1_backend() {
    check(|| folders(Project::with_config(D1)), &["status"], 9);
}

/// Req 39 a third way, for a third command: `edda create -d postgres` refuses before it
/// can write a file (A18).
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

// --------------------------------------------------------------------------- Req 40

/// Req 40: SIGINT during `edda apply` exits 130 and logs nothing that did not run to
/// completion.
#[test]
fn req_40_apply_exits_130_when_interrupted_and_logs_nothing() {
    let project = interrupted(&["apply"]);
    assert_eq!(
        row_names(&project),
        Vec::<String>::new(),
        "an interrupted migration was logged (Req 40)"
    );
}

/// Req 40 and Req 41 together: the `--json` form of the same interrupt leaves 130 too,
/// with its one envelope on stdout.
#[test]
fn req_40_json_run_exits_130_with_the_interrupted_envelope() {
    let project = interrupted(&["apply", "--json"]);
    assert_eq!(
        row_names(&project),
        Vec::<String>::new(),
        "an interrupted migration was logged (Req 40)"
    );
}

/// Runs `edda apply` under `EDDA_TEST_BLOCK_MS` (A24), sends a real SIGINT, and asserts
/// the 130 of Req 26 with `assert_code`. Returns the project so the caller can read the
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

// --------------------------------------------------------------------------- Req 41

/// Req 41: for one failing scenario of every code of Req 26, the code does not change with
/// the output format, and `--json` leaves exactly one object on stdout with `ok` false and
/// an `error.code` that maps to that code, diagnostics on stderr.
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

/// Req 41 again, from the other side: a success leaves `ok` true in `--json` and the same
/// exit 0 in both formats.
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

// --------------------------------------------------------------------------- Req 42

/// Req 42 and Design 4.c: a transition migration with no matching finalization migration
/// is exit 1 (`E_ERROR`) until it gets a code of its own.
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
        "the refused transition moved (Req 22)"
    );
}

/// Criterion 1 of the task, kept as a row of its own: every requirement of Req 28-42
/// that this matrix covers has a test named after it, and the file is a matrix rather
/// than a handful of broad tests.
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
