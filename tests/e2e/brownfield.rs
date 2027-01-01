//! The brownfield lifecycle (T603): legacy migrations already executed out of band are
//! imported by `edda init`, one transition keeps the data in step, and `edda finalize`
//! retires it (Design 1.f, 4.a–4.f; Req 10, 11, 12, 14, 25; A14, A16).
//!
//! Every `#[test]` lays out its own project inside a `TempDir` and drives the binary cargo
//! built for this workspace against a real SQLite file, so nothing is written outside the
//! fixture and the repository working tree is left untouched.
//!
//! Two steps are asserted per the orchestrator's round-10 ruling, which the task file's
//! literal wording cannot accommodate:
//!
//! * Steps 3/4: while `edda_migrations` is absent, `apply --dry-run` and `status` exit 4
//!   (Design 2.a, Req 31/35), so there is no plan to read yet. The intent of step 3 — no
//!   legacy file is ever re-run — is asserted before *and* after the deploy instead.
//! * Step 8: `edda create -f` can only bind a finalization to the base file it writes in
//!   the same invocation (Req 24, A14), so the finalization of the in-flight legacy
//!   transition is authored by the operator in `finalization_migrations/` — exactly what
//!   Design 4.c's error hint tells the user to do. `edda create drop_legacy_column -f` runs
//!   last, where its A14-computed names are asserted.

use std::fmt::Debug;
use std::process::Output;

use rusqlite::Connection;
use serde_json::{Value, json};

use super::{Timer, assert_rows, step};
use crate::common::{Folder, FolderList, Project, edda, stderr_str, stdout_json};
use edda::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};

const LEGACY_A_FILE: &str = "0001_legacy_a.sql";
const LEGACY_B_FILE: &str = "0002_legacy_b.sql";
const TRANSITION_FILE: &str = "0003_transition_0002_legacy_b.sql";
const INIT_FILE: &str = "0004_init_migrator.sql";
/// The operator-authored finalization, before `edda finalize` renames it (A14).
const AUTHORED_FINALIZATION_FILE: &str = "0003_finalize_0002_legacy_b.sql";
/// `next_id` at move time: max(migrations 0004, transition 0003) + 1 (Design 4.f).
const FINALIZATION_FILE: &str = "0005_finalize_0002_legacy_b.sql";
const DROP_BASE_FILE: &str = "0006_drop_legacy_column.sql";
const DROP_FINALIZATION_FILE: &str = "0007_finalize_0006_drop_legacy_column.sql";

const LEGACY_A: &str = "0001_legacy_a.sql";
const LEGACY_B: &str = "0002_legacy_b.sql";
const TRANSITION: &str = "0003_transition_0002_legacy_b.sql";
const INIT_MIGRATOR: &str = "0004_init_migrator.sql";
const FINALIZATION: &str = "0005_finalize_0002_legacy_b.sql";

/// `edda init` on a brownfield project: the same five lines as greenfield, and
/// `next_id == 4` because Req 14 counts the transition folder too.
const INIT_LINES: &str = "created edda.yaml\ncreated migrations\ncreated transition_migrations\n\
    created finalization_migrations\ncreated migrations/0004_init_migrator.sql";

/// The A16 warning `init` adds when it seeds rows (T401).
const INIT_WARNING: &str = "init_migrator must be applied by itself before any other migration";

/// The Design 2.g plan right after the deploy: the migrator, and the transition the seed
/// rows left in transition state. Neither legacy file is in it.
const PLAN_LINES: &str = "planned migration    0004_init_migrator.sql\n\
    planned transition   0003_transition_0002_legacy_b.sql\n\
    dry run: 1 migration(s), 1 transition(s)";

/// `edda status` with the migrator and the transition queued (Design 6.b).
const PENDING_STATUS_LINES: &str = "pending migrations:\n  0004_init_migrator.sql\n\
    pending transitions:\n  0003_transition_0002_legacy_b.sql\n\
    drift (applied but missing locally):\napplied: 3";

/// `edda apply`: the deployed migrator, then the transition the seed rows marked pending.
const APPLY_LINES: &str = "applied 0004_init_migrator.sql\n\
    applied transition 0003_transition_0002_legacy_b.sql\napplied 2 migration(s)";

/// `edda finalize 2`: the finalization renamed to `next_id` (A14), the transition moved
/// under its own name (Design 4.e, 4.f).
const FINALIZE_LINES: &str = "finalized migrations/0005_finalize_0002_legacy_b.sql\n\
    finalized migrations/0003_transition_0002_legacy_b.sql";

/// The finalization applies as a plain migration of `migrations/` (Req 25).
const APPLY_FINALIZATION_LINES: &str =
    "applied 0005_finalize_0002_legacy_b.sql\napplied 1 migration(s)";

/// `edda create drop_legacy_column -f`: `next_id` is taken after the base of the same
/// invocation is counted (A14).
const CREATE_LINES: &str = "created migrations/0006_drop_legacy_column.sql\n\
    created finalization migration finalization_migrations/0007_finalize_0006_drop_legacy_column.sql";

/// Design 4.c: the refusal names the file the operator has to write.
const MISSING_FINALIZATION: &str = "transition `transition_migrations/0003_transition_0002_legacy_b.sql` \
     has no finalization migration: expected `NNNN_finalize_0002_legacy_b.sql` in \
     `finalization_migrations`";
const WRITE_FINALIZATION_HINT: &str =
    "write the finalization migration, or remove the transition migration";

/// Real SQL, applied out of band before `edda` ever sees the project (step 1).
const LEGACY_A_SQL: &str = "CREATE TABLE users (id INTEGER PRIMARY KEY, legacy_name TEXT NOT NULL);\n\
    INSERT INTO users (legacy_name) VALUES ('ada'), ('grace'), ('alan');";
const LEGACY_B_SQL: &str = "ALTER TABLE users ADD COLUMN email TEXT;";
const TRANSITION_SQL: &str =
    "UPDATE users SET email = legacy_name || '@example.com' WHERE email IS NULL;";
const FINALIZATION_SQL: &str = "ALTER TABLE users DROP COLUMN legacy_name;";

#[test]
fn brownfield_import_then_finalize() {
    let _timer = Timer::start("brownfield_import_then_finalize");

    let step1 = Stage::of(
        1,
        "the legacy project: two applied migrations, one pending transition, no migrator table",
    );
    let project = legacy_project();
    step1.eq("local files", project.read_paths(), legacy_list());
    step1.eq(
        "tables of the legacy database",
        tables(&project),
        vec!["users"],
    );
    step1.eq(
        "legacy data",
        column(&project, "SELECT legacy_name FROM users ORDER BY id"),
        vec!["ada", "grace", "alan"],
    );
    step1.eq(
        "email is still empty",
        count(
            &project,
            "SELECT COUNT(*) FROM users WHERE email IS NOT NULL",
        ),
        0,
    );

    let step2 = Stage::of(2, "`edda init` writes 0004_init_migrator.sql (Req 14, A16)");
    let initiated = step2.output(&project, &["init"]);
    step2.eq("init output", stdout_text(&initiated), INIT_LINES);
    // Criterion 2: the file is named exactly, on disk as well as in the output.
    step2.holds(
        "`migrations/0004_init_migrator.sql` exists",
        project
            .path()
            .join(MIGRATIONS_FOLDER)
            .join(INIT_FILE)
            .is_file(),
    );
    step2.eq("local files", project.read_paths(), after_init_list());
    step2.holds(
        "the import warning is on stderr",
        stderr_str(&initiated).contains(INIT_WARNING),
    );
    // Req 17 / A16: `init` writes no database state, not even the table the seed rows
    // need; they land when the file is applied by itself at deploy time.
    step2.eq(
        "tables after init: still only the legacy ones",
        tables(&project),
        vec!["users"],
    );

    let step3 = Stage::of(3, "no legacy file is ever re-planned (Design 1.f)");
    // Ruling: before the deploy there is no plan to read - the table is absent, so both
    // commands exit 4 (Design 2.a, Req 31/35) rather than planning the legacy files.
    let unplannable = step3.exits(&project, &["apply", "--dry-run"], 4);
    step3.holds(
        "apply --dry-run names the missing table",
        stderr_str(&unplannable).contains("edda_migrations"),
    );
    step3.holds(
        "no legacy file is planned",
        !(stdout_text(&unplannable).contains(LEGACY_A)
            || stdout_text(&unplannable).contains(LEGACY_B)),
    );
    step3.exits(&project, &["status"], 4);

    let step4 = Stage::of(
        4,
        "the deploy applies 0004_init_migrator.sql by itself (Design 1.f)",
    );
    run_script(
        &project,
        &project.path().join(MIGRATIONS_FOLDER).join(INIT_FILE),
    );
    step4.eq(
        "tables after the deploy",
        tables(&project),
        vec!["edda_migrations", "users"],
    );

    let plan = step3.text(&project, &["apply", "--dry-run"]);
    step3.eq("dry-run plan after the deploy", &plan, PLAN_LINES);
    // Criterion for step 3/4 read literally: the import keeps the legacy files out of the
    // plan, before and after the deploy (Req 10, 11).
    step3.eq(
        "planned migrations after the deploy",
        planned_migrations(&plan),
        vec![INIT_MIGRATOR],
    );

    let step5 = Stage::of(
        5,
        "the seed rows imported the legacy migrations (Req 10, 11)",
    );
    assert_rows(
        &project,
        &[
            (LEGACY_A, false, false),
            (LEGACY_B, false, false),
            (TRANSITION, true, true),
        ],
    );
    step5.eq(
        "imported names",
        row_names(&project),
        vec![LEGACY_A, LEGACY_B, TRANSITION],
    );

    let step6 = Stage::of(6, "`edda status` shows one pending transition, exit 0");
    let report = step6.text(&project, &["status"]);
    step6.eq("status output", report, PENDING_STATUS_LINES);
    let report = step6.json(&project, &["status", "--json"]);
    step6.eq(
        "status --json transitions",
        report["transitions"].clone(),
        json!([{"index": 3, "name": TRANSITION, "kind": "transition"}]),
    );
    step6.eq("status --json drift", report["drift"].clone(), json!([]));

    let step7 = Stage::of(7, "`edda apply` runs the migrator and the transition");
    let applied = step7.text(&project, &["apply"]);
    step7.eq("apply output", applied, APPLY_LINES);
    // Req 10: the deployed migrator is only logged now, and the transition clears its
    // `in_transition_state` flag once it has run (Design 2.f).
    assert_rows(
        &project,
        &[
            (LEGACY_A, false, false),
            (LEGACY_B, false, false),
            (TRANSITION, true, false),
            (INIT_MIGRATOR, false, false),
        ],
    );
    // Criterion 4: the backfill is visible numerically, and the flag is back to 0.
    step7.eq(
        "backfilled rows",
        count(
            &project,
            "SELECT COUNT(*) FROM users WHERE email IS NOT NULL",
        ),
        3,
    );
    step7.eq(
        "backfilled addresses",
        column(&project, "SELECT email FROM users ORDER BY id"),
        vec!["ada@example.com", "grace@example.com", "alan@example.com"],
    );

    let step8 = Stage::of(
        8,
        "the operator authors the finalization for the in-flight transition (Design 4.c)",
    );
    project.write_migration(
        Folder::FinalizationMigrations,
        AUTHORED_FINALIZATION_FILE,
        FINALIZATION_SQL,
    );
    step8.eq(
        "local files",
        project.read_paths(),
        finalization_queued_list(),
    );
    // Req 12: a finalization stays out of the plan (and the table) until `finalize` moves it.
    step8.eq(
        "dry run with a finalization still in its own folder",
        step8.text(&project, &["apply", "--dry-run"]),
        "nothing to apply",
    );
    // Req 12: the finalization earns no row while it waits in its own folder.
    step8.eq(
        "no finalization row yet",
        row_names(&project),
        vec![LEGACY_A, LEGACY_B, TRANSITION, INIT_MIGRATOR],
    );

    let step9 = Stage::of(
        9,
        "`edda finalize 2` moves both companion files (Design 4.e, 4.f)",
    );
    let moved = step9.text(&project, &["finalize", "2"]);
    step9.eq("finalize output", moved, FINALIZE_LINES);
    // Criterion 5: both companion folders are empty and `migrations/` holds both files.
    step9.eq("local files", project.read_paths(), finalized_list());
    step9.holds(
        "the transition left `transition_migrations/`",
        !project
            .path()
            .join(TRANSITION_FOLDER)
            .join(TRANSITION_FILE)
            .exists(),
    );
    step9.holds(
        "the authored finalization left `finalization_migrations/`",
        !project
            .path()
            .join(FINALIZATION_FOLDER)
            .join(AUTHORED_FINALIZATION_FILE)
            .exists(),
    );

    let step10 = Stage::of(
        10,
        "`edda apply` logs the finalization as a plain migration (Req 25)",
    );
    let applied = step10.text(&project, &["apply"]);
    step10.eq("apply output", applied, APPLY_FINALIZATION_LINES);
    // Criterion 6: the finalization row exists with `is_transition = 0`.
    assert_rows(
        &project,
        &[
            (LEGACY_A, false, false),
            (LEGACY_B, false, false),
            (TRANSITION, true, false),
            (INIT_MIGRATOR, false, false),
            (FINALIZATION, false, false),
        ],
    );
    step10.eq(
        "columns of `users`",
        column(
            &project,
            "SELECT name FROM pragma_table_info('users') ORDER BY cid",
        ),
        vec!["id", "email"],
    );
    step10.eq(
        "the transition did not run again",
        count(&project, "SELECT COUNT(*) FROM users"),
        3,
    );

    let step11 = Stage::of(11, "`edda status` finds nothing pending and no drift");
    let report = step11.text(&project, &["status"]);
    step11.eq("status output", report, empty_status(5));
    let report = step11.json(&project, &["status", "--json"]);
    step11.eq("drift", report["drift"].clone(), json!([]));
    for queued in ["migrations", "transitions", "finalizations"] {
        step11.eq(queued, report[queued].clone(), json!([]));
    }
    step11.eq("applied", report["applied"].clone(), json!(5));

    let step12 = Stage::of(
        12,
        "`edda create drop_legacy_column -f` on the imported project (Req 24, A14)",
    );
    let created = step12.text(&project, &["create", "drop_legacy_column", "-f"]);
    step12.eq("create output", created, CREATE_LINES);
    step12.eq("local files", project.read_paths(), with_new_drop_list());
}

#[test]
fn brownfield_finalize_without_finalization_exits_1() {
    let _timer = Timer::start("brownfield_finalize_without_finalization_exits_1");
    let project = transition_applied();

    let stage = Stage::of(
        9,
        "`edda finalize 2` with no finalization migration (Design 4.c)",
    );
    let refused = stage.exits(&project, &["finalize", "2"], 1);
    let text = stderr_str(&refused);
    stage.holds(
        "the error names the file to write",
        text.contains(MISSING_FINALIZATION),
    );
    stage.holds(
        "the error carries the hint",
        text.contains(WRITE_FINALIZATION_HINT),
    );
    // Nothing moved: the transition is still in its own folder and no finalization exists.
    stage.eq("local files", project.read_paths(), after_apply_list());
    stage.eq(
        "rows",
        row_names(&project),
        vec![LEGACY_A, LEGACY_B, TRANSITION, INIT_MIGRATOR],
    );
    stage.eq(
        "the JSON envelope",
        stdout_json(&stage.exits(&project, &["finalize", "2", "--json"], 1)),
        json!({
            "ok": false,
            "error": {
                "code": "E_ERROR",
                "message": MISSING_FINALIZATION,
                "hint": WRITE_FINALIZATION_HINT,
            },
        }),
    );
    stage.eq(
        "still nothing moved",
        project.read_paths(),
        after_apply_list(),
    );
}

#[test]
fn brownfield_rerun_init_exits_4() {
    let _timer = Timer::start("brownfield_rerun_init_exits_4");
    let project = initialized_project();

    let stage = Stage::of(
        2,
        "a second `edda init` is refused and writes nothing (Design 1.g)",
    );
    let refused = stage.exits(&project, &["init"], 4);
    let text = stderr_str(&refused);
    stage.holds(
        "the existing migrator is named",
        text.contains(&format!(
            "migrations already initialized: `{}/{INIT_FILE}`",
            project.path().join(MIGRATIONS_FOLDER).display()
        )),
    );
    stage.holds(
        "the hint says init runs once",
        text.contains("nothing to do; edda init may only be run once"),
    );
    stage.eq(
        "no file was written",
        project.read_paths(),
        after_init_list(),
    );
    // Req 17: a refused `init` writes nothing to the database either.
    stage.eq("tables", tables(&project), vec!["users"]);

    let envelope = stdout_json(&stage.exits(&project, &["init", "--json"], 4));
    stage.eq("ok", envelope["ok"].clone(), json!(false));
    stage.eq(
        "code",
        envelope["error"]["code"].clone(),
        json!("E_NOT_INITIALIZED"),
    );
    stage.eq(
        "no file was written",
        project.read_paths(),
        after_init_list(),
    );
}

// ---------------------------------------------------------------- fixtures

/// Step 1: the legacy project as an operator finds it — `migrations/` already executed by
/// hand, one pending transition, an empty `finalization_migrations/`, and a database with
/// the data but no `edda_migrations` table.
fn legacy_project() -> Project {
    let project = Project::new();
    project.write_migration(Folder::Migrations, LEGACY_A_FILE, LEGACY_A_SQL);
    project.write_migration(Folder::Migrations, LEGACY_B_FILE, LEGACY_B_SQL);
    project.write_migration(
        Folder::TransitionMigrations,
        TRANSITION_FILE,
        TRANSITION_SQL,
    );
    std::fs::create_dir_all(project.path().join(FINALIZATION_FOLDER))
        .expect("create the empty finalization folder");
    run_script(
        &project,
        &project.path().join(MIGRATIONS_FOLDER).join(LEGACY_A_FILE),
    );
    run_script(
        &project,
        &project.path().join(MIGRATIONS_FOLDER).join(LEGACY_B_FILE),
    );
    project
}

/// Step 2: [`legacy_project`] with `edda init` run.
fn initialized_project() -> Project {
    let project = legacy_project();
    Stage::of(2, "`edda init`").output(&project, &["init"]);
    project
}

/// Step 4: [`initialized_project`] with the migrator deployed out of band (Design 1.f).
fn deployed_project() -> Project {
    let project = initialized_project();
    Stage::of(4, "deploy 0004_init_migrator.sql").holds(
        "the migrator is on disk",
        project
            .path()
            .join(MIGRATIONS_FOLDER)
            .join(INIT_FILE)
            .is_file(),
    );
    run_script(
        &project,
        &project.path().join(MIGRATIONS_FOLDER).join(INIT_FILE),
    );
    project
}

/// Step 7: [`deployed_project`] with the migrator and the transition applied by `edda`.
fn transition_applied() -> Project {
    let project = deployed_project();
    Stage::of(7, "`edda apply` the migrator and the transition").output(&project, &["apply"]);
    project
}

/// Applies one `.sql` file to the project database the way a deploy would: `edda` is not
/// involved, so nothing is logged (Design 1.f).
fn run_script(project: &Project, script: &std::path::Path) {
    let sql = std::fs::read_to_string(script)
        .unwrap_or_else(|err| panic!("read `{}`: {err}", script.display()));
    let db = project.sqlite_path();
    Connection::open(&db)
        .unwrap_or_else(|err| panic!("open `{}`: {err}", db.display()))
        .execute_batch(&sql)
        .unwrap_or_else(|err| panic!("apply `{}`: {err}", script.display()));
}

/// The three folders of the hand-laid legacy project (step 1).
fn legacy_list() -> FolderList {
    FolderList {
        migrations: vec![LEGACY_A_FILE.into(), LEGACY_B_FILE.into()],
        transition_migrations: vec![TRANSITION_FILE.into()],
        finalization_migrations: Vec::new(),
    }
}

/// The three folders right after `edda init` (step 2), and again after `edda apply`
/// (step 7): apply moves no files.
fn after_init_list() -> FolderList {
    FolderList {
        migrations: vec![LEGACY_A_FILE.into(), LEGACY_B_FILE.into(), INIT_FILE.into()],
        transition_migrations: vec![TRANSITION_FILE.into()],
        finalization_migrations: Vec::new(),
    }
}

fn after_apply_list() -> FolderList {
    after_init_list()
}

/// The three folders with the authored finalization queued (step 8).
fn finalization_queued_list() -> FolderList {
    FolderList {
        finalization_migrations: vec![AUTHORED_FINALIZATION_FILE.into()],
        ..after_init_list()
    }
}

/// Criterion 5: both companion folders are empty and `migrations/` holds the moved
/// transition and the renamed finalization (Design 4.e, 4.f).
fn finalized_list() -> FolderList {
    FolderList {
        migrations: vec![
            LEGACY_A_FILE.into(),
            LEGACY_B_FILE.into(),
            TRANSITION_FILE.into(),
            INIT_FILE.into(),
            FINALIZATION_FILE.into(),
        ],
        transition_migrations: Vec::new(),
        finalization_migrations: Vec::new(),
    }
}

/// The three folders after `edda create drop_legacy_column -f` (step 12).
fn with_new_drop_list() -> FolderList {
    let mut list = finalized_list();
    list.migrations.push(DROP_BASE_FILE.into());
    list.finalization_migrations = vec![DROP_FINALIZATION_FILE.into()];
    list
}

/// `edda status` of a project with nothing queued and nothing adrift.
fn empty_status(applied: usize) -> String {
    format!(
        "pending migrations:\npending transitions:\n\
         drift (applied but missing locally):\napplied: {applied}"
    )
}

// ---------------------------------------------------------------- database reads

/// Table names of the project database, sorted.
fn tables(project: &Project) -> Vec<String> {
    column(
        project,
        "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
    )
}

/// The migration names in `edda_migrations`, sorted.
fn row_names(project: &Project) -> Vec<String> {
    column(project, "SELECT name FROM edda_migrations ORDER BY name")
}

/// One text column of a query against the project database.
fn column(project: &Project, sql: &str) -> Vec<String> {
    query(project, sql, |row| row.get::<_, String>(0))
}

/// A `COUNT(*)`-style scalar of the project database.
fn count(project: &Project, sql: &str) -> i64 {
    *query(project, sql, |row| row.get::<_, i64>(0))
        .first()
        .unwrap_or_else(|| panic!("`{sql}` returned no rows"))
}

fn query<T>(
    project: &Project,
    sql: &str,
    mut read: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>,
) -> Vec<T> {
    let db = project.sqlite_path();
    let connection =
        Connection::open(&db).unwrap_or_else(|err| panic!("open `{}`: {err}", db.display()));
    connection
        .prepare(sql)
        .unwrap_or_else(|err| panic!("prepare `{sql}`: {err}"))
        .query_map([], |row| read(row))
        .unwrap_or_else(|err| panic!("query `{sql}`: {err}"))
        .collect::<Result<Vec<_>, _>>()
        .expect("read the query rows")
}

/// The names of the `planned migration` lines of a dry run, in plan order.
fn planned_migrations(plan: &str) -> Vec<String> {
    plan.lines()
        .filter_map(|line| line.strip_prefix("planned migration"))
        .map(|rest| rest.trim().to_string())
        .collect()
}

/// stdout of a command that succeeded, trimmed.
fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string()
}

// ---------------------------------------------------------------- step plumbing

/// One numbered lifecycle step: announces itself, then names itself in every failure
/// it raises. Duplicated from `greenfield.rs` on purpose: the scenario files are
/// self-contained, so `tests/e2e/mod.rs` stays untouched.
struct Stage {
    number: u32,
    what: &'static str,
}

impl Stage {
    fn of(number: u32, what: &'static str) -> Stage {
        step(number, what);
        Stage { number, what }
    }

    /// Runs `edda <args>` in `project` and asserts it exited 0.
    fn output(&self, project: &Project, args: &[&str]) -> Output {
        let output = edda(project.path(), args);
        let code = output.status.code();
        assert_eq!(
            code,
            Some(0),
            "step {} ({}) ran `edda {}` and exited {code:?}; stderr: {}",
            self.number,
            self.what,
            args.join(" "),
            stderr_str(&output),
        );
        output
    }

    /// Runs `edda <args>` and asserts it exited `code`.
    fn exits(&self, project: &Project, args: &[&str], code: i32) -> Output {
        let output = edda(project.path(), args);
        let actual = output.status.code();
        assert_eq!(
            actual,
            Some(code),
            "step {} ({}) ran `edda {}`, expected exit {code}; got {actual:?}; \
             stdout: {}stderr: {}",
            self.number,
            self.what,
            args.join(" "),
            stdout_text(&output),
            stderr_str(&output),
        );
        output
    }

    /// [`Stage::output`] as trimmed stdout text.
    fn text(&self, project: &Project, args: &[&str]) -> String {
        stdout_text(&self.output(project, args))
    }

    /// [`Stage::output`] as a parsed JSON document.
    fn json(&self, project: &Project, args: &[&str]) -> Value {
        stdout_json(&self.output(project, args))
    }

    fn eq<A, B>(&self, what: &str, actual: A, expected: B)
    where
        A: PartialEq<B> + Debug,
        B: Debug,
    {
        assert_eq!(
            actual, expected,
            "step {} ({}) failed: {what}",
            self.number, self.what
        );
    }

    fn holds(&self, what: &str, condition: bool) {
        assert!(
            condition,
            "step {} ({}) failed: {what}",
            self.number, self.what
        );
    }
}
