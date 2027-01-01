//! The greenfield day-1 lifecycle (T602): `init` -> deploy -> `create` -> `apply` ->
//! `list` -> `finalize` -> `apply`, asserted step by step against the real binary and the
//! real SQLite file (Design 1, 2, 3, 5, 6; Req 10, 16, 25; A14).
//!
//! Every `#[test]` builds its own project, so a failure names the step that caused it and
//! no scenario depends on another's leftovers.

use std::fmt::Debug;
use std::process::Output;

use rusqlite::Connection;
use serde_json::{Value, json};

use super::{Greenfield, Timer, assert_rows, deploy_init_migrator, step};
use crate::common::{FolderList, Project, edda, stderr_str, stdout_json};
use edda::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};

const MIGRATOR_FILE: &str = "0000_init_migrator.sql";
const BASE_FILE: &str = "0001_add_users.sql";
const TRANSITION_FILE: &str = "0002_transition_0001_add_users.sql";
const FINALIZATION_FILE: &str = "0003_finalize_0001_add_users.sql";

const MIGRATOR: &str = "0000_init_migrator.sql";
const BASE: &str = "0001_add_users.sql";
const TRANSITION: &str = "0002_transition_0001_add_users.sql";
const FINALIZATION: &str = "0003_finalize_0001_add_users.sql";

/// What `edda init` prints on a greenfield project (Design 1.c-e, T400).
const INIT_LINES: &str = "created edda.yaml\ncreated migrations\ncreated transition_migrations\n\
    created finalization_migrations\ncreated migrations/0000_init_migrator.sql";

/// `edda create add_users -f -t`: one line per file, then both reminders
/// (Design 3.c, 3.d, 3.h).
const CREATE_LINES: &str = "created migrations/0001_add_users.sql\n\
    created transition migration transition_migrations/0002_transition_0001_add_users.sql\n\
    created finalization migration finalization_migrations/0003_finalize_0001_add_users.sql\n\
    transition migrations must be idempotent\n\
    consider --no-transaction for long backfills (a single transaction may lock the table)";

/// The deploy step: `apply` runs the migrator and logs its row (Req 10).
const DEPLOY_LINES: &str = "applied 0000_init_migrator.sql\napplied 1 migration(s)";

/// The Design 2.g plan of the trio, and the line that closes a dry run.
const PLAN_LINES: &str = "planned migration    0001_add_users.sql\n\
    planned transition   0002_transition_0001_add_users.sql\n\
    dry run: 1 migration(s), 1 transition(s)";

/// `edda status` while the trio is queued (Design 6.b).
const PENDING_STATUS_LINES: &str = "pending migrations:\n  0001_add_users.sql\n\
    pending transitions:\n  0002_transition_0001_add_users.sql\n\
    drift (applied but missing locally):\napplied: 1";

/// `edda apply` with the trio queued: the base, then the transition it registers and runs.
const APPLY_TRIO_LINES: &str = "applied 0001_add_users.sql\n\
    registered transition 0002_transition_0001_add_users.sql\n\
    applied transition 0002_transition_0001_add_users.sql\napplied 2 migration(s)";

/// `edda finalize 1`: the finalization renamed to `next_id` (A14), the transition kept
/// under its own name (Design 4.e, 4.f).
const FINALIZE_LINES: &str = "finalized migrations/0003_finalize_0001_add_users.sql\n\
    finalized migrations/0002_transition_0001_add_users.sql";

/// The finalization runs as a plain migration of `migrations/` (Req 25).
const APPLY_FINALIZATION_LINES: &str =
    "applied 0003_finalize_0001_add_users.sql\napplied 1 migration(s)";

/// Real SQL for the three template bodies: each leaves state a later step can observe.
const BASE_SQL: &str = "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL);";
const TRANSITION_SQL: &str = "INSERT INTO users (email) VALUES ('synced@example.com');";
const FINALIZATION_SQL: &str =
    "ALTER TABLE users ADD COLUMN verified BOOLEAN DEFAULT FALSE NOT NULL;";

#[test]
fn greenfield_full_lifecycle() {
    let _timer = Timer::start("greenfield_full_lifecycle");
    let project = Project::new();

    let init = Stage::of(1, "`edda init` lays out the greenfield tree");
    let created = init.text(&project, &["init"]);
    init.eq("init output", created, INIT_LINES);
    init.eq("local files", project.read_paths(), migrator_only_list());
    init.holds(
        "`edda.yaml` exists",
        project.path().join("edda.yaml").is_file(),
    );
    init.holds("no database yet (Req 17)", !project.sqlite_path().exists());

    let deploy = Stage::of(2, "deploy the migrator to the database");
    deploy_init_migrator(&project);
    deploy.holds("the database exists", project.sqlite_path().is_file());
    deploy.eq(
        "tables before any run",
        tables(&project),
        vec!["edda_migrations"],
    );
    let applied = deploy.text(&project, &["apply"]);
    deploy.eq("apply output", applied, DEPLOY_LINES);
    assert_rows(&project, &[(MIGRATOR, false, false)]);

    let status = Stage::of(3, "`edda status` with nothing pending");
    let report = status.text(&project, &["status"]);
    status.eq("status output", report, empty_status(1));

    let dry = Stage::of(4, "`edda apply --dry-run` with nothing queued");
    let planned = dry.text(&project, &["apply", "--dry-run"]);
    dry.eq("dry-run output", planned, "nothing to apply");
    dry.eq(
        "rows after the dry run",
        row_names(&project),
        vec![MIGRATOR],
    );

    let create = Stage::of(5, "`edda create add_users -f -t` writes the trio");
    let created = create.text(&project, &["create", "add_users", "-f", "-t"]);
    create.eq("create output", created, CREATE_LINES);
    create.eq("local files", project.read_paths(), trio_list());
    Stage::of(5, "replace the template bodies with SQL that leaves state");
    write_bodies(&project);

    let dry = Stage::of(
        6,
        "`edda apply --dry-run` plans the trio, changes nothing (Req 16)",
    );
    let planned = dry.text(&project, &["apply", "--dry-run"]);
    dry.eq("dry-run output", planned, PLAN_LINES);
    dry.eq(
        "rows after the dry run",
        row_names(&project),
        vec![MIGRATOR],
    );
    dry.eq(
        "tables after the dry run",
        tables(&project),
        vec!["edda_migrations"],
    );

    let status = Stage::of(7, "`edda status` reports the same plan");
    let report = status.text(&project, &["status"]);
    status.eq("status output", report, PENDING_STATUS_LINES);

    let apply = Stage::of(8, "`edda apply` runs the migration and its transition");
    let applied = apply.text(&project, &["apply"]);
    apply.eq("apply output", applied, APPLY_TRIO_LINES);
    // Acceptance criterion 2: exactly these three rows, with the transition flagged.
    assert_rows(
        &project,
        &[
            (MIGRATOR, false, false),
            (BASE, false, false),
            (TRANSITION, true, false),
        ],
    );
    apply.eq(
        "tables after apply",
        tables(&project),
        vec!["edda_migrations", "users"],
    );
    apply.eq("synced rows", emails(&project), vec!["synced@example.com"]);

    let list = Stage::of(9, "`edda list --json` counts the trio where it lives");
    let inventory = list.json(&project, &["list", "--json"]);
    list.eq("list --json", inventory, trio_json());

    let finalize = Stage::of(10, "`edda finalize 1` moves both companion files");
    let moved = finalize.text(&project, &["finalize", "1"]);
    finalize.eq("finalize output", moved, FINALIZE_LINES);
    finalize.eq("local files", project.read_paths(), finalized_list());

    let apply = Stage::of(
        11,
        "`edda apply` logs the finalization as a plain migration",
    );
    let applied = apply.text(&project, &["apply"]);
    apply.eq("apply output", applied, APPLY_FINALIZATION_LINES);
    assert_rows(
        &project,
        &[
            (MIGRATOR, false, false),
            (BASE, false, false),
            (TRANSITION, true, false),
            (FINALIZATION, false, false),
        ],
    );
    apply.eq(
        "columns of `users`",
        column(
            &project,
            "SELECT name FROM pragma_table_info('users') ORDER BY cid",
        ),
        vec!["id", "email", "verified"],
    );
    // Req 25 and Design 2.c: the moved transition has a row, so it is not run again.
    apply.eq(
        "rows after the second apply",
        emails(&project),
        vec!["synced@example.com"],
    );

    let status = Stage::of(12, "`edda status` finds nothing pending and no drift");
    let report = status.text(&project, &["status"]);
    status.eq("status output", report, empty_status(4));
    let report = status.json(&project, &["status", "--json"]);
    status.eq("status --json", report, empty_status_json(4));
}

#[test]
fn init_writes_the_tree_but_no_database() {
    let _timer = Timer::start("init_writes_the_tree_but_no_database");
    let stage = Stage::of(1, "`edda init` lays out the greenfield tree");
    let project = Project::new();

    let created = stage.text(&project, &["init"]);
    stage.eq("init output", created, INIT_LINES);
    stage.holds(
        "all three folders exist",
        [MIGRATIONS_FOLDER, TRANSITION_FOLDER, FINALIZATION_FOLDER]
            .iter()
            .all(|folder| project.path().join(folder).is_dir()),
    );
    stage.eq(
        "the migrator is the only local file",
        project.read_paths().migrations,
        vec![MIGRATOR_FILE],
    );
    // Req 17: a deploy applies the migrator, `init` never does.
    stage.holds("no database yet", !project.sqlite_path().exists());
}

#[test]
fn deploying_the_migrator_leaves_nothing_pending() {
    let _timer = Timer::start("deploying_the_migrator_leaves_nothing_pending");
    let deploy = Stage::of(2, "deploy the migrator to the database");
    let project = Project::new();
    deploy.output(&project, &["init"]);
    deploy_init_migrator(&project);

    let applied = deploy.text(&project, &["apply"]);
    deploy.eq("apply output", applied, DEPLOY_LINES);
    assert_rows(&project, &[(MIGRATOR, false, false)]);

    let status = Stage::of(3, "`edda status` with nothing pending");
    let report = status.text(&project, &["status"]);
    status.eq("status output", report, empty_status(1));
    let report = status.json(&project, &["status", "--json"]);
    status.eq("status --json", report, empty_status_json(1));
}

#[test]
fn dry_run_reports_the_plan_and_touches_nothing() {
    let _timer = Timer::start("dry_run_reports_the_plan_and_touches_nothing");
    let greenfield = trio_on_disk();
    let project = greenfield.project();
    let size = db_size(project);

    let stage = Stage::of(
        6,
        "`edda apply --dry-run` plans the trio, changes nothing (Req 16)",
    );
    let planned = stage.text(project, &["apply", "--dry-run"]);
    stage.eq("dry-run output", planned, PLAN_LINES);
    stage.eq("rows", row_names(project), vec![MIGRATOR]);
    stage.eq("tables", tables(project), vec!["edda_migrations"]);
    stage.eq("database size", db_size(project), size);
}

#[test]
fn create_writes_the_companion_trio() {
    let _timer = Timer::start("create_writes_the_companion_trio");
    let greenfield = Greenfield::new();
    let project = greenfield.project();

    let stage = Stage::of(5, "`edda create add_users -f -t` writes the trio");
    let created = stage.text(project, &["create", "add_users", "-f", "-t"]);
    stage.eq("create output", created, CREATE_LINES);
    stage.eq("local files", project.read_paths(), trio_list());
    stage.holds("nothing applied yet", project.table_rows().is_empty());
}

#[test]
fn apply_logs_one_row_per_migration_and_one_for_its_transition() {
    let _timer = Timer::start("apply_logs_one_row_per_migration_and_one_for_its_transition");
    let greenfield = trio_on_disk();
    let project = greenfield.project();

    let stage = Stage::of(8, "`edda apply` runs the migration and its transition");
    let applied = stage.text(project, &["apply"]);
    stage.eq("apply output", applied, APPLY_TRIO_LINES);
    assert_rows(
        project,
        &[
            (MIGRATOR, false, false),
            (BASE, false, false),
            (TRANSITION, true, false),
        ],
    );
    stage.eq("tables", tables(project), vec!["edda_migrations", "users"]);
    stage.eq("synced rows", emails(project), vec!["synced@example.com"]);
}

#[test]
fn finalize_moves_both_files_into_migrations() {
    let _timer = Timer::start("finalize_moves_both_files_into_migrations");
    let greenfield = trio_on_disk();
    let project = greenfield.project();
    Stage::of(8, "`edda apply` the trio").output(project, &["apply"]);

    let stage = Stage::of(10, "`edda finalize 1` moves both companion files");
    let moved = stage.text(project, &["finalize", "1"]);
    stage.eq("finalize output", moved, FINALIZE_LINES);
    stage.eq("local files", project.read_paths(), finalized_list());
}

#[test]
fn a_finalization_applies_as_a_plain_migration() {
    let _timer = Timer::start("a_finalization_applies_as_a_plain_migration");
    let greenfield = finalized();
    let project = greenfield.project();

    let stage = Stage::of(
        11,
        "`edda apply` logs the finalization as a plain migration",
    );
    let applied = stage.text(project, &["apply"]);
    stage.eq("apply output", applied, APPLY_FINALIZATION_LINES);
    assert_rows(
        project,
        &[
            (MIGRATOR, false, false),
            (BASE, false, false),
            (TRANSITION, true, false),
            (FINALIZATION, false, false),
        ],
    );

    // Criterion 3: the transition keeps exactly one row, still flagged, never in state.
    let rows = project.table_rows();
    let flags = transition_flags(&rows);
    stage.eq(
        "the transition rows",
        flags,
        vec![(TRANSITION.to_string(), "true".into(), "false".into())],
    );
    stage.eq("no leftovers", project.read_paths(), finalized_list());
    // Req 25: the transition ran once, when it lived in its own folder.
    stage.eq(
        "the transition did not run again",
        emails(project),
        vec!["synced@example.com"],
    );

    let status = Stage::of(12, "`edda status` finds nothing pending and no drift");
    let report = status.text(project, &["status"]);
    status.eq("status output", report, empty_status(4));
    let report = status.json(project, &["status", "--json"]);
    status.eq("drift", report["drift"].clone(), json!([]));
    for queued in ["migrations", "transitions", "finalizations"] {
        status.eq(queued, report[queued].clone(), json!([]));
    }
    status.eq("applied", report["applied"].clone(), json!(4));
}

// ---------------------------------------------------------------- fixtures

/// A project at step 5: the migrator applied, and the `add_users` trio on disk with SQL
/// bodies instead of template comments.
fn trio_on_disk() -> Greenfield {
    let greenfield = Greenfield::new();
    let project = greenfield.project();
    Stage::of(2, "deploy the migrator").output(project, &["apply"]);
    let create = Stage::of(5, "`edda create add_users -f -t`");
    create.output(project, &["create", "add_users", "-f", "-t"]);
    Stage::of(5, "replace the template bodies with SQL that leaves state");
    write_bodies(project);
    greenfield
}

/// A project at step 10: the trio applied, then finalized.
fn finalized() -> Greenfield {
    let greenfield = trio_on_disk();
    let project = greenfield.project();
    Stage::of(8, "`edda apply` the trio").output(project, &["apply"]);
    Stage::of(10, "`edda finalize 1`").output(project, &["finalize", "1"]);
    greenfield
}

/// Replaces every template body with SQL of its own, keeping each header line.
fn write_bodies(project: &Project) {
    set_body(project, MIGRATIONS_FOLDER, BASE_FILE, BASE_SQL);
    set_body(project, TRANSITION_FOLDER, TRANSITION_FILE, TRANSITION_SQL);
    set_body(
        project,
        FINALIZATION_FOLDER,
        FINALIZATION_FILE,
        FINALIZATION_SQL,
    );
}

/// Replaces a created file's body with `sql`, keeping the header line `create` wrote.
fn set_body(project: &Project, folder: &'static str, file: &str, sql: &str) {
    let path = project.path().join(folder).join(file);
    let created = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("read `{}`: {err}", path.display()));
    let header = created.lines().next().unwrap_or_default();
    std::fs::write(&path, format!("{header}\n\n{sql}\n"))
        .unwrap_or_else(|err| panic!("write `{}`: {err}", path.display()));
}

/// The three folders right after `edda init`.
fn migrator_only_list() -> FolderList {
    FolderList {
        migrations: vec![MIGRATOR_FILE.into()],
        transition_migrations: Vec::new(),
        finalization_migrations: Vec::new(),
    }
}

/// The three folders right after `edda create add_users -f -t`.
fn trio_list() -> FolderList {
    FolderList {
        migrations: vec![MIGRATOR_FILE.into(), BASE_FILE.into()],
        transition_migrations: vec![TRANSITION_FILE.into()],
        finalization_migrations: vec![FINALIZATION_FILE.into()],
    }
}

/// The three folders right after `edda finalize 1`: both companions live in
/// `migrations/` and neither companion folder holds anything (Design 4.e, 4.f).
fn finalized_list() -> FolderList {
    FolderList {
        migrations: vec![
            MIGRATOR_FILE.into(),
            BASE_FILE.into(),
            TRANSITION_FILE.into(),
            FINALIZATION_FILE.into(),
        ],
        transition_migrations: Vec::new(),
        finalization_migrations: Vec::new(),
    }
}

/// `edda list --json` with the trio in its created folders (Design 5.a).
fn trio_json() -> Value {
    json!({
        "ok": true,
        "migrations": [
            {"index": 0, "name": MIGRATOR, "kind": "migrator"},
            {"index": 1, "name": BASE, "kind": "migration"},
        ],
        "transitions": [{"index": 2, "name": TRANSITION, "kind": "transition"}],
        "finalizations": [{"index": 3, "name": FINALIZATION, "kind": "finalization"}],
    })
}

/// The `edda status` report of a project with nothing queued and nothing adrift.
fn empty_status(applied: usize) -> String {
    format!(
        "pending migrations:\npending transitions:\n\
         drift (applied but missing locally):\napplied: {applied}"
    )
}

fn empty_status_json(applied: usize) -> Value {
    json!({"ok": true, "migrations": [], "transitions": [], "finalizations": [],
           "drift": [], "applied": applied})
}

// ---------------------------------------------------------------- database reads

/// Table names of the project database, sorted.
fn tables(project: &Project) -> Vec<String> {
    column(
        project,
        "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
    )
}

/// The `email` column of `users`, in insertion order.
fn emails(project: &Project) -> Vec<String> {
    column(project, "SELECT email FROM users ORDER BY id")
}

/// The migration names in `edda_migrations`, sorted.
fn row_names(project: &Project) -> Vec<String> {
    column(project, "SELECT name FROM edda_migrations ORDER BY name")
}

/// `(name, is_transition, in_transition_state)` for the transition row(s), as text.
fn transition_flags(rows: &[(String, String, String)]) -> Vec<(String, String, String)> {
    rows.iter()
        .filter(|(name, _, _)| name == TRANSITION)
        .cloned()
        .collect()
}

/// One text column of a query against the project database.
fn column(project: &Project, sql: &str) -> Vec<String> {
    let db = project.sqlite_path();
    let connection =
        Connection::open(&db).unwrap_or_else(|err| panic!("open `{}`: {err}", db.display()));
    connection
        .prepare(sql)
        .unwrap_or_else(|err| panic!("prepare `{sql}`: {err}"))
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap_or_else(|err| panic!("query `{sql}`: {err}"))
        .collect::<Result<Vec<_>, _>>()
        .expect("read the query rows")
}

fn db_size(project: &Project) -> u64 {
    std::fs::metadata(project.sqlite_path())
        .unwrap_or_else(|err| panic!("stat `{}`: {err}", project.sqlite_path().display()))
        .len()
}

// ---------------------------------------------------------------- step plumbing

/// One numbered lifecycle step: announces itself, then names itself in every failure
/// it raises (criterion 5).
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

    /// [`Stage::output`] as trimmed stdout text.
    fn text(&self, project: &Project, args: &[&str]) -> String {
        String::from_utf8_lossy(&self.output(project, args).stdout)
            .trim_end()
            .to_string()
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
