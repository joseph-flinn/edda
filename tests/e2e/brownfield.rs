//! Legacy migrations already executed by hand are imported by `edda init`, a transition
//! keeps the data in step, and `edda finalize` retires it.
//!
//! Step 8: `edda create -f` can only bind a finalization to the base it writes in the
//! same invocation, so the finalization of the legacy transition is written by hand, as
//! the missing-finalization error tells the user to do.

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
const AUTHORED_FINALIZATION_FILE: &str = "0003_finalize_0002_legacy_b.sql";
/// `next_id` at move time: max(migrations 0004, transition 0003) + 1.
const FINALIZATION_FILE: &str = "0005_finalize_0002_legacy_b.sql";
const DROP_BASE_FILE: &str = "0006_drop_legacy_column.sql";
const DROP_FINALIZATION_FILE: &str = "0007_finalize_0006_drop_legacy_column.sql";

const LEGACY_A: &str = "0001_legacy_a.sql";
const LEGACY_B: &str = "0002_legacy_b.sql";
const TRANSITION: &str = "0003_transition_0002_legacy_b.sql";
const INIT_MIGRATOR: &str = "0004_init_migrator.sql";
const FINALIZATION: &str = "0005_finalize_0002_legacy_b.sql";

/// `next_id == 4` because the transition folder counts too.
const INIT_LINES: &str = "created edda.yaml\ncreated migrations\ncreated transition_migrations\n\
    created finalization_migrations\ncreated migrations/0004_init_migrator.sql";

const INIT_WARNING: &str = "init_migrator must be applied by itself before any other migration";

const PLAN_LINES: &str = "planned migration    0004_init_migrator.sql\n\
    planned transition   0003_transition_0002_legacy_b.sql\n\
    dry run: 1 migration(s), 1 transition(s)";

const PENDING_STATUS_LINES: &str = "pending migrations:\n  0004_init_migrator.sql\n\
    pending transitions:\n  0003_transition_0002_legacy_b.sql\n\
    drift (applied but missing locally):\napplied: 3";

const APPLY_LINES: &str = "applied 0004_init_migrator.sql\n\
    applied transition 0003_transition_0002_legacy_b.sql\napplied 2 migration(s)";

const FINALIZE_LINES: &str = "finalized migrations/0005_finalize_0002_legacy_b.sql\n\
    finalized migrations/0003_transition_0002_legacy_b.sql";

const APPLY_FINALIZATION_LINES: &str =
    "applied 0005_finalize_0002_legacy_b.sql\napplied 1 migration(s)";

const CREATE_LINES: &str = "created migrations/0006_drop_legacy_column.sql\n\
    created finalization migration finalization_migrations/0007_finalize_0006_drop_legacy_column.sql";

const MISSING_FINALIZATION: &str = "transition `transition_migrations/0003_transition_0002_legacy_b.sql` \
     has no finalization migration: expected `NNNN_finalize_0002_legacy_b.sql` in \
     `finalization_migrations`";
const WRITE_FINALIZATION_HINT: &str =
    "write the finalization migration, or remove the transition migration";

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

    let step2 = Stage::of(2, "`edda init` writes 0004_init_migrator.sql");
    let initiated = step2.output(&project, &["init"]);
    step2.eq("init output", stdout_text(&initiated), INIT_LINES);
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
    // `init` writes no database state; the seed rows land when the file is deployed.
    step2.eq(
        "tables after init: still only the legacy ones",
        tables(&project),
        vec!["users"],
    );

    let step3 = Stage::of(3, "no legacy file is ever re-planned");
    // Before the deploy the table is absent, so both commands exit 4 rather than planning
    // the legacy files.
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

    let step4 = Stage::of(4, "the deploy applies 0004_init_migrator.sql by itself");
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
    step3.eq(
        "planned migrations after the deploy",
        planned_migrations(&plan),
        vec![INIT_MIGRATOR],
    );

    let step5 = Stage::of(5, "the seed rows imported the legacy migrations");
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
    assert_rows(
        &project,
        &[
            (LEGACY_A, false, false),
            (LEGACY_B, false, false),
            (TRANSITION, true, false),
            (INIT_MIGRATOR, false, false),
        ],
    );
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
        "the operator authors the finalization for the in-flight transition",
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
    step8.eq(
        "dry run with a finalization still in its own folder",
        step8.text(&project, &["apply", "--dry-run"]),
        "nothing to apply",
    );
    step8.eq(
        "no finalization row yet",
        row_names(&project),
        vec![LEGACY_A, LEGACY_B, TRANSITION, INIT_MIGRATOR],
    );

    let step9 = Stage::of(9, "`edda finalize 2` moves both companion files");
    let moved = step9.text(&project, &["finalize", "2"]);
    step9.eq("finalize output", moved, FINALIZE_LINES);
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
        "`edda apply` logs the finalization as a plain migration",
    );
    let applied = step10.text(&project, &["apply"]);
    step10.eq("apply output", applied, APPLY_FINALIZATION_LINES);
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
        "`edda create drop_legacy_column -f` on the imported project",
    );
    let created = step12.text(&project, &["create", "drop_legacy_column", "-f"]);
    step12.eq("create output", created, CREATE_LINES);
    step12.eq("local files", project.read_paths(), with_new_drop_list());
}

#[test]
fn brownfield_finalize_without_finalization_exits_1() {
    let _timer = Timer::start("brownfield_finalize_without_finalization_exits_1");
    let project = transition_applied();

    let stage = Stage::of(9, "`edda finalize 2` with no finalization migration");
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

    let stage = Stage::of(2, "a second `edda init` is refused and writes nothing");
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

fn initialized_project() -> Project {
    let project = legacy_project();
    Stage::of(2, "`edda init`").output(&project, &["init"]);
    project
}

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

fn transition_applied() -> Project {
    let project = deployed_project();
    Stage::of(7, "`edda apply` the migrator and the transition").output(&project, &["apply"]);
    project
}

/// The way a deploy would: `edda` is not involved, so nothing is logged.
fn run_script(project: &Project, script: &std::path::Path) {
    let sql = std::fs::read_to_string(script)
        .unwrap_or_else(|err| panic!("read `{}`: {err}", script.display()));
    let db = project.sqlite_path();
    Connection::open(&db)
        .unwrap_or_else(|err| panic!("open `{}`: {err}", db.display()))
        .execute_batch(&sql)
        .unwrap_or_else(|err| panic!("apply `{}`: {err}", script.display()));
}

fn legacy_list() -> FolderList {
    FolderList {
        migrations: vec![LEGACY_A_FILE.into(), LEGACY_B_FILE.into()],
        transition_migrations: vec![TRANSITION_FILE.into()],
        finalization_migrations: Vec::new(),
    }
}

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

fn finalization_queued_list() -> FolderList {
    FolderList {
        finalization_migrations: vec![AUTHORED_FINALIZATION_FILE.into()],
        ..after_init_list()
    }
}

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

fn with_new_drop_list() -> FolderList {
    let mut list = finalized_list();
    list.migrations.push(DROP_BASE_FILE.into());
    list.finalization_migrations = vec![DROP_FINALIZATION_FILE.into()];
    list
}

fn empty_status(applied: usize) -> String {
    format!(
        "pending migrations:\npending transitions:\n\
         drift (applied but missing locally):\napplied: {applied}"
    )
}

fn tables(project: &Project) -> Vec<String> {
    column(
        project,
        "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
    )
}

fn row_names(project: &Project) -> Vec<String> {
    column(project, "SELECT name FROM edda_migrations ORDER BY name")
}

fn column(project: &Project, sql: &str) -> Vec<String> {
    query(project, sql, |row| row.get::<_, String>(0))
}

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

fn planned_migrations(plan: &str) -> Vec<String> {
    plan.lines()
        .filter_map(|line| line.strip_prefix("planned migration"))
        .map(|rest| rest.trim().to_string())
        .collect()
}

fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string()
}

/// Duplicated from `greenfield.rs` on purpose: each scenario file is self-contained.
struct Stage {
    number: u32,
    what: &'static str,
}

impl Stage {
    fn of(number: u32, what: &'static str) -> Stage {
        step(number, what);
        Stage { number, what }
    }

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

    fn text(&self, project: &Project, args: &[&str]) -> String {
        stdout_text(&self.output(project, args))
    }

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
