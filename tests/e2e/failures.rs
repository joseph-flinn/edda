//! Failure, drift and id-space scenarios (T604): the operator-visible disasters, driven
//! through the binary cargo built for this workspace against a real SQLite file
//! (Req 18, 34, 36, 38, 39, 40; Design 2.c, 6.b; A17, A22, A24).
//!
//! Every `#[test]` lays out its own project and labels each step, so a failure names the
//! scenario and the step that caused it. State is asserted as row sets, table sets and
//! folder listings rather than error-message prose (Req 27) — except where a requirement
//! itself names a path or a file (Req 21, 39).

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::Value;

use super::{Greenfield, Timer, assert_rows, deploy_init_migrator, edda_command, step};
use crate::common::{Folder, Project, assert_code, edda, stderr_str, stdout_json};
use edda::config::{FINALIZATION_FOLDER, TRANSITION_FOLDER};

/// The A24 hook that stops `apply` between registering a transition and running it.
const FAIL_AFTER: &str = "EDDA_TEST_FAIL_AFTER";
/// The A24 hook that holds a command before dispatch, so a SIGINT cannot race it.
const BLOCK_MS: &str = "EDDA_TEST_BLOCK_MS";
/// Long enough that the signal cannot arrive after the block expires.
const LONG_BLOCK: &str = "5000";

/// `database.backend: sqlite` at the project's own `dev.db`, for fixtures that write the
/// tree themselves instead of running `edda init`.
const SQLITE_CONFIG: &str = "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: ./dev.db } }\n";
/// Req 39: a SQLite path whose parent directory does not exist.
const ABSENT_CONFIG: &str =
    "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: absent/dev.db } }\n";
/// A10: a backend `edda` does not implement.
const POSTGRES_CONFIG: &str =
    "edda: 1\ndatabase: { backend: postgres, postgres: { url_env: EDDA_DATABASE_URL } }\n";

const MIGRATOR: &str = "0000_init_migrator.sql";
/// The file that fills the id space (Req 18).
const LAST_INDEX: &str = "9999_last_one.sql";

/// Req 34: a failing migration stops the queue, and only the migrations that ran to
/// completion leave a row — the failed file's own statements are rolled back with it.
#[test]
fn apply_failure_rolls_back_and_blocks_the_queue() {
    let greenfield = Greenfield::new();
    let project = greenfield.project();

    step(
        1,
        "queue three migrations, the second one broken after its first statement",
    );
    project.write_migration(
        Folder::Migrations,
        "0001_one.sql",
        "CREATE TABLE one (id INTEGER);\n",
    );
    project.write_migration(
        Folder::Migrations,
        "0002_two.sql",
        "CREATE TABLE half_done (id INTEGER);\nINSERT INTO nope_missing_table VALUES (1);\n",
    );
    project.write_migration(
        Folder::Migrations,
        "0003_three.sql",
        "CREATE TABLE three (id INTEGER);\n",
    );

    step(
        2,
        "`edda apply` fails at the second migration and commits only the first",
    );
    assert_code(&greenfield.apply(&[]), 5);
    assert_rows(
        project,
        &[(MIGRATOR, false, false), ("0001_one.sql", false, false)],
    );
    assert_eq!(
        tables(project),
        ["edda_migrations", "one"],
        "`0002_two` did not roll back the table it created before the failing statement",
    );

    step(
        3,
        "the failed migration and the untouched third are still pending",
    );
    let status = greenfield.status(&["--json"]);
    assert_code(&status, 0);
    let envelope = stdout_json(&status);
    assert_eq!(
        json_names(&envelope["migrations"]),
        ["0002_two.sql", "0003_three.sql"],
        "`status --json` after the failure",
    );
    assert_eq!(json_names(&envelope["drift"]), Vec::<String>::new());

    step(4, "fixing the file lets the same queue finish");
    project.write_migration(
        Folder::Migrations,
        "0002_two.sql",
        "CREATE TABLE two (id INTEGER);\n",
    );
    assert_code(&greenfield.apply(&[]), 0);
    assert_rows(
        project,
        &[
            (MIGRATOR, false, false),
            ("0001_one.sql", false, false),
            ("0002_two.sql", false, false),
            ("0003_three.sql", false, false),
        ],
    );
    assert_eq!(tables(project), ["edda_migrations", "one", "three", "two"],);
}

/// Req 11 / Design 2.f: a failure while a transition runs leaves `in_transition_state` set
/// — the migration is registered, its body is not run — and the next apply finishes it.
#[test]
fn apply_failure_in_transition_leaves_state_flag_set() {
    let greenfield = Greenfield::new();
    let project = greenfield.project();
    let transition = "0002_transition_0001_add_users.sql";

    step(1, "queue a base migration and its transition");
    project.write_migration(
        Folder::Migrations,
        "0001_add_users.sql",
        "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL);\n",
    );
    project.write_migration(
        Folder::TransitionMigrations,
        transition,
        "INSERT INTO users (email) VALUES ('synced@example.com');\n",
    );

    step(
        2,
        "the A24 hook stops `apply` once the transition is registered",
    );
    let hooked = edda_with_env(project, &["apply"], (FAIL_AFTER, transition));
    assert_code(&hooked, 1);
    assert_rows(
        project,
        &[
            (MIGRATOR, false, false),
            ("0001_add_users.sql", false, false),
            (transition, true, true),
        ],
    );
    assert_eq!(
        count_rows(project, "users"),
        0,
        "the transition body ran even though the hook stopped `apply`",
    );

    step(
        3,
        "the next apply re-runs the transition and clears the flag",
    );
    assert_code(&greenfield.apply(&[]), 0);
    assert_rows(
        project,
        &[
            (MIGRATOR, false, false),
            ("0001_add_users.sql", false, false),
            (transition, true, false),
        ],
    );
    assert_eq!(
        count_rows(project, "users"),
        1,
        "the re-run transition did not take effect",
    );
}

/// Req 36 / A22: drift is `status`'s job — `status` exits 7 and names the missing file in
/// the `drift` array of its `--json` object, while `apply` on the same fixture succeeds.
#[test]
fn drift_detected_and_reported() {
    let greenfield = Greenfield::new();
    let project = greenfield.project();
    let base = "0001_add_users.sql";

    step(1, "apply a migration, then lose its file locally");
    project.write_migration(
        Folder::Migrations,
        base,
        "CREATE TABLE users (id INTEGER);\n",
    );
    assert_code(&greenfield.apply(&[]), 0);
    assert_rows(project, &[(MIGRATOR, false, false), (base, false, false)]);
    std::fs::remove_file(project.path().join("migrations").join("0001_add_users.sql"))
        .expect("remove the applied migration file");

    step(2, "`edda status` reports the drift and exits 7");
    assert_code(&greenfield.status(&[]), 7);

    step(
        3,
        "`edda status --json` still lists the file under `drift` alongside the error",
    );
    let drifted = greenfield.status(&["--json"]);
    assert_code(&drifted, 7);
    let envelope = stdout_json(&drifted);
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["error"]["code"], "E_DRIFT");
    assert_eq!(
        json_names(&envelope["drift"]),
        [base],
        "the failing `status --json` envelope lost its drift report",
    );

    step(4, "`edda apply` ignores the drift (A22)");
    assert_code(&greenfield.apply(&[]), 0);
    assert_rows(project, &[(MIGRATOR, false, false), (base, false, false)]);
}

/// Req 39: a database path that cannot be opened is exit 9 for every command that needs
/// the backend, and the message names the path the operator has to fix.
#[test]
fn unreachable_database_exits_9_everywhere() {
    let project = Project::with_config(ABSENT_CONFIG);
    let missing = project.path().join("absent/dev.db");
    let missing = missing.display().to_string();

    step(1, "`edda init` succeeds without the backend (Req 17)");
    assert_code(&edda(project.path(), &["init"]), 0);

    step(
        2,
        "`apply`, `apply --dry-run` and `status` all exit 9 naming the path",
    );
    for args in [
        &["apply"][..],
        &["apply", "--dry-run"][..],
        &["status"][..],
        &["status", "--json"][..],
    ] {
        let output = edda(project.path(), args);
        assert_code(&output, 9);
        let message = if args.contains(&"--json") {
            let envelope = stdout_json(&output);
            assert_eq!(
                envelope["ok"],
                false,
                "`edda {}` in json mode",
                args.join(" ")
            );
            envelope["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        } else {
            stderr_str(&output)
        };
        assert!(
            message.contains(&missing),
            "`edda {}` exit 9 does not name `{missing}`: {message}",
            args.join(" "),
        );
        assert!(
            !project.sqlite_path().exists(),
            "`edda {}` created the project database at the default path",
            args.join(" "),
        );
    }
}

/// Req 39 / A10: a backend `edda` does not implement is exit 9 for both commands that
/// reach for a connection, and the message says which backend it refused.
#[test]
fn unsupported_backend_exits_9() {
    let project = Project::with_config(POSTGRES_CONFIG);

    step(
        1,
        "lay out the tree and the database under the refused backend",
    );
    assert_code(&edda(project.path(), &["init"]), 0);
    deploy_init_migrator(&project);
    project.write_migration(
        Folder::Migrations,
        "0001_add_users.sql",
        "CREATE TABLE users (id INTEGER);\n",
    );

    step(2, "`apply` and `status` both exit 9 naming `postgres`");
    for args in [&["apply"][..], &["status"][..]] {
        let output = edda(project.path(), args);
        assert_code(&output, 9);
        let stderr = stderr_str(&output);
        assert!(
            stderr.contains("postgres"),
            "`edda {}` exit 9 does not name the refused backend: {stderr}",
            args.join(" "),
        );
    }
}

/// Req 18 / 37: once `migrations/9999_*.sql` fills the id space, the three commands that
/// need a new index exit 6 and leave the tree exactly as they found it.
#[test]
fn id_space_exhausted_blocks_create_and_finalize() {
    step(1, "`edda create` exits 6 and writes no file");
    let crowded = Greenfield::new();
    crowded
        .project()
        .write_migration(Folder::Migrations, LAST_INDEX, "SELECT 1;\n");
    let before = snapshot(crowded.project());
    assert_code(&crowded.create("one_too_many", &[]), 6);
    assert_listing_unchanged("create one_too_many", &before, &snapshot(crowded.project()));

    step(
        2,
        "`edda finalize` exits 6 and moves neither the transition nor the finalization",
    );
    let crowded = Greenfield::new();
    crowded
        .project()
        .write_migration(Folder::Migrations, LAST_INDEX, "SELECT 1;\n");
    crowded.project().write_migration(
        Folder::TransitionMigrations,
        "0002_transition_0001_add_users.sql",
        "SELECT 1;\n",
    );
    crowded.project().write_migration(
        Folder::FinalizationMigrations,
        "5555_finalize_0001_add_users.sql",
        "SELECT 1;\n",
    );
    let before = snapshot(crowded.project());
    assert_code(&crowded.finalize(1), 6);
    assert_listing_unchanged("finalize 1", &before, &snapshot(crowded.project()));

    // A1 + round 11: `init` reads `edda.yaml` before it creates anything, so the
    // brownfield that hits the exhausted id space is a project already: config present,
    // `transition_migrations/` and `finalization_migrations/` not yet.
    step(
        3,
        "`edda init` on a configured brownfield exits 6 and writes no tree",
    );
    let brownfield = Project::with_config(SQLITE_CONFIG);
    brownfield.write_migration(Folder::Migrations, LAST_INDEX, "SELECT 1;\n");
    let config = brownfield.path().join("edda.yaml");
    let config_before = std::fs::read_to_string(&config).expect("read edda.yaml");
    let before = snapshot(&brownfield);
    assert_code(&edda(brownfield.path(), &["init"]), 6);
    assert_listing_unchanged("init", &before, &snapshot(&brownfield));
    assert_eq!(
        std::fs::read_to_string(&config).expect("read edda.yaml"),
        config_before,
        "the refused `init` rewrote edda.yaml",
    );
    for folder in [TRANSITION_FOLDER, FINALIZATION_FOLDER] {
        assert!(
            !brownfield.path().join(folder).exists(),
            "the refused `init` created {folder}",
        );
    }
}

/// Req 38: a queued migration `edda` cannot read is exit 8 with nothing applied — no row
/// at all, not even for the migrations that would have run before it.
#[test]
fn unwritable_sql_file_exits_8() {
    let greenfield = Greenfield::new();
    let project = greenfield.project();

    step(1, "queue two migrations and make the second unreadable");
    project.write_migration(
        Folder::Migrations,
        "0001_add_users.sql",
        "CREATE TABLE users (id INTEGER);\n",
    );
    let blocked = project.write_migration(
        Folder::Migrations,
        "0002_add_posts.sql",
        "CREATE TABLE posts (id INTEGER);\n",
    );
    let _restored = ModeGuard::new(&blocked);
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o000))
        .expect("chmod 000 the queued migration");

    step(2, "`edda apply` exits 8 and writes no rows");
    assert_code(&greenfield.apply(&[]), 8);
    assert_rows(project, &[]);
    assert_eq!(tables(project), ["edda_migrations"]);

    step(3, "restoring the mode lets the queue run (criterion 6)");
    drop(_restored);
    assert_eq!(
        std::fs::metadata(&blocked)
            .expect("stat the migration")
            .permissions()
            .mode()
            & 0o777,
        READABLE,
        "the guard did not restore the file mode",
    );
    assert_code(&greenfield.apply(&[]), 0);
    assert_rows(
        project,
        &[
            (MIGRATOR, false, false),
            ("0001_add_users.sql", false, false),
            ("0002_add_posts.sql", false, false),
        ],
    );
}

/// Req 40: SIGINT during apply leaves 130, no row for the migration it was working on, no
/// `applied` line naming it, and the already-committed rows intact.
#[test]
fn interrupt_mid_apply_exits_130() {
    let _timer = Timer::start("interrupt_mid_apply_exits_130");
    let greenfield = Greenfield::new();
    let project = greenfield.project();

    step(1, "commit one migration, then queue the one to interrupt");
    project.write_migration(
        Folder::Migrations,
        "0001_add_users.sql",
        "CREATE TABLE users (id INTEGER);\n",
    );
    assert_code(&greenfield.apply(&[]), 0);
    assert_rows(
        project,
        &[
            (MIGRATOR, false, false),
            ("0001_add_users.sql", false, false),
        ],
    );
    let interrupted = "0002_add_posts.sql";
    project.write_migration(
        Folder::Migrations,
        interrupted,
        "CREATE TABLE posts (id INTEGER);\n",
    );

    step(2, "SIGINT the apply that the A24 hook is holding");
    let mut child = edda_command()
        .current_dir(project.path())
        .args(["apply"])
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
        "`{BLOCK_MS}={LONG_BLOCK}` did not hold the process, so the signal proves nothing",
    );

    let pid = child.id().to_string();
    // No `libc` dev-dependency: `kill` is the portable way to deliver a real SIGINT here.
    let sent = Command::new("kill")
        .args(["-INT", &pid])
        .status()
        .expect("`kill -INT` is available on Linux");
    assert!(sent.success(), "`kill -INT {pid}` failed");
    let signaled = Instant::now();

    let output = child
        .wait_with_output()
        .expect("wait for the interrupted process");
    assert_eq!(
        output.status.code(),
        Some(130),
        "interrupted `edda apply`; stderr: {}",
        stderr_str(&output),
    );
    assert!(
        signaled.elapsed() < Duration::from_secs(4),
        "the process ran out its {LONG_BLOCK}ms block instead of reacting to SIGINT",
    );

    step(
        3,
        "nothing is logged or announced for the interrupted migration",
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains(&format!("applied {interrupted}")),
        "an interrupted run announced the migration it did not finish: {stdout}",
    );
    assert_rows(
        project,
        &[
            (MIGRATOR, false, false),
            ("0001_add_users.sql", false, false),
        ],
    );
    assert_eq!(tables(project), ["edda_migrations", "users"]);
}

/// Req 21: one stray file in `migrations/` blocks the folder — exit 8 naming it, for every
/// command that scans, with no row written.
#[test]
fn non_sql_file_blocks_the_folder() {
    let greenfield = Greenfield::new();
    let project = greenfield.project();

    step(1, "queue a migration and a note in `migrations/`");
    project.write_migration(
        Folder::Migrations,
        "0001_add_users.sql",
        "CREATE TABLE users (id INTEGER);\n",
    );
    let stray = project.path().join("migrations").join("notes.md");
    std::fs::write(&stray, "not a migration\n").expect("write migrations/notes.md");

    step(2, "`edda apply` and `edda list` exit 8 naming the file");
    for args in [&["apply"][..], &["list"][..]] {
        let output = edda(project.path(), args);
        assert_code(&output, 8);
        let stderr = stderr_str(&output);
        assert!(
            stderr.contains(&stray.display().to_string()),
            "`edda {}` exit 8 does not name `{}`: {stderr}",
            args.join(" "),
            stray.display(),
        );
    }

    step(3, "no row was written");
    assert_rows(project, &[]);
    assert_eq!(tables(project), ["edda_migrations"]);
}

// --------------------------------------------------------------------------- helpers

/// `edda <args>` in the project with one extra environment variable: the A24 hooks are
/// per-run, so they must not leak into the harness commands of the same test.
fn edda_with_env(project: &Project, args: &[&str], (key, value): (&str, &str)) -> Output {
    edda_command()
        .current_dir(project.path())
        .args(args)
        .env(key, value)
        .output()
        .unwrap_or_else(|err| panic!("`edda {}` failed to start: {err}", args.join(" ")))
}

/// Every path under the project root, relative and sorted, as one string.
fn snapshot(project: &Project) -> String {
    let mut paths = Vec::new();
    collect(project.path(), project.path(), &mut paths);
    paths.sort();
    paths.join("\n")
}

fn collect(root: &Path, dir: &Path, paths: &mut Vec<String>) {
    let entries =
        std::fs::read_dir(dir).unwrap_or_else(|err| panic!("read `{}`: {err}", dir.display()));
    for entry in entries {
        let path = entry.expect("read a project dir entry").path();
        paths.push(
            path.strip_prefix(root)
                .expect("path under the project root")
                .display()
                .to_string(),
        );
        if path.is_dir() {
            collect(root, &path, paths);
        }
    }
}

fn assert_listing_unchanged(command: &str, before: &str, after: &str) {
    assert_eq!(
        before, after,
        "`edda {command}` created or moved a project file",
    );
}

/// The `name` of every element of a report array (`drift`, `migrations`, ...).
fn json_names(entries: &Value) -> Vec<String> {
    entries
        .as_array()
        .unwrap_or_else(|| panic!("expected a JSON array, found {entries}"))
        .iter()
        .map(|entry| {
            entry["name"]
                .as_str()
                .unwrap_or_else(|| panic!("report entry without a name: {entry}"))
                .to_string()
        })
        .collect()
}

/// User tables of the project database, oldest name first; SQLite internals excluded.
fn tables(project: &Project) -> Vec<String> {
    let conn = connection(project);
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master \
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .expect("query sqlite_master");
    stmt.query_map([], |row| row.get::<_, String>(0))
        .expect("read sqlite_master")
        .collect::<Result<Vec<_>, _>>()
        .expect("read sqlite_master rows")
}

fn count_rows(project: &Project, table: &str) -> i64 {
    connection(project)
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap_or_else(|err| panic!("count rows of `{table}`: {err}"))
}

fn connection(project: &Project) -> Connection {
    let path = project.sqlite_path();
    Connection::open(&path).unwrap_or_else(|err| panic!("open `{}`: {err}", path.display()))
}

/// The mode `Project::write_migration` leaves a `.sql` file in.
const READABLE: u32 = 0o644;

/// Restores a file mode on drop, so a failed assertion cannot leave a temp dir behind.
struct ModeGuard {
    path: PathBuf,
}

impl ModeGuard {
    fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
        }
    }
}

impl Drop for ModeGuard {
    fn drop(&mut self) {
        std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(READABLE))
            .unwrap_or_else(|err| panic!("restore `{}`: {err}", self.path.display()));
    }
}
