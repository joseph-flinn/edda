//! `edda apply` — Design 2 (Req 10, 11, 12, 25, 34, 43).
//!
//! This file runs the pending migrations one at a time, ascending by index, commits
//! each with its row, then registers the new transitions and runs every transition
//! still in a transition state. The first failure ends the run with exit 5 and a
//! report of what ran and what did not (Req 34); an interrupt keeps exit 130 and
//! logs nothing that did not finish (Req 40). `--dry-run` (T409) stops at the plan: it
//! prints what a run would do and writes nothing (Req 16, Design 2.g).

use std::collections::HashSet;
use std::path::Path;

use serde_json::{Value, json};

use crate::cli::ApplyArgs;
use crate::config::{self, CommandId, Config};
use crate::db::connect::{self as db_connect, Access as DbAccess};
use crate::db::{Backend, MigrationRow, MigrationToRun};
use crate::error::{Error, ErrorCode, Result};
use crate::migration::scan::Inventory;
use crate::output::{self, Printer};
use crate::plan::{Plan, Planned};
use crate::signal::Interrupt;

/// Test-only (A24): the transition after whose registration `apply` stops.
const FAIL_AFTER: &str = "EDDA_TEST_FAIL_AFTER";

/// What a command asked of the database. A plan is read with [`DbAccess::ReadOnly`], so
/// `--dry-run` on SQLite cannot write even by accident.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// Execute the plan.
    Execute,
    /// Compute the plan and stop.
    Plan,
}

/// Everything a run needs once the A8 checks have passed: the config, the connection that
/// passed them, the rows it holds and the plan built from them.
struct Prepared {
    config: Config,
    backend: Box<dyn Backend>,
    plan: Plan,
    rows: Vec<MigrationRow>,
}

/// The A8 order for `apply`: config (3), then the backend the config names (9), then the
/// database file itself (9), then the migrations table (4), and only then the plan: the
/// migrations of Design 2.b-2.c, then the transitions of Design 2.e-2.f. `--dry-run` walks
/// exactly the same steps, because Req 35 gives it the same 4 and 9 as the run it plans.
fn prepare(cwd: &Path, env: Option<&str>, access: Access) -> Result<Prepared> {
    let (config, root) = config::Context::for_command(CommandId::Apply, cwd, env)?;
    let backend = connect(&config, &root, access)?;
    prepared_from(config, &root, backend)
}

fn prepared_from(config: Config, root: &Path, backend: Box<dyn Backend>) -> Result<Prepared> {
    let rows = backend.applied_rows()?;
    let plan = Plan::build(&Inventory::scan(root, &config)?, &rows)?;

    Ok(Prepared {
        config,
        backend,
        plan,
        rows,
    })
}

/// `edda apply` — the dispatcher passes the parsed flags and the `--json` flag (A21).
pub fn apply(args: &ApplyArgs, env: Option<&str>, json: bool) -> Result<()> {
    let cwd =
        std::env::current_dir().map_err(|source| Error::io("the working directory", source))?;

    let printer = Printer::stdout(json);
    if args.dry_run {
        return dry_run(&cwd, env, &printer);
    }

    let applied = apply_pending(&cwd, env, &printer)?;
    let (human, value) = summary(&applied);
    printer.result(&human, value);

    Ok(())
}

fn apply_pending(cwd: &Path, env: Option<&str>, printer: &Printer) -> Result<Vec<String>> {
    let prepared = prepare(cwd, env, Access::Execute)?;
    let Prepared {
        config,
        backend,
        plan,
        rows,
    } = &prepared;
    let interrupt = Interrupt::install()?;

    let mut run = Run::new(plan, config.table_name());
    for planned in &plan.migrations {
        interrupt.check()?;
        run.migration(backend.as_ref(), planned, &interrupt)?;
        printer.human(format!("applied {}", planned.name));
    }

    // Design 2.e: every new transition is logged before any transition runs, so a run
    // that stops midway leaves its work visible as `in_transition_state`.
    for planned in &plan.register_transitions {
        interrupt.check()?;
        backend.insert_applied(&planned.name, true, true)?;
        run.registered(&planned.name);
        printer.human(format!("registered transition {}", planned.name));

        fail_after_registering(&planned.name)?;
    }

    warn_stranded(plan, rows, printer);

    for planned in &plan.run_transitions {
        interrupt.check()?;
        run.transition(backend.as_ref(), planned, printer, &interrupt)?;
        printer.human(format!("applied transition {}", planned.name));
    }

    Ok(run.applied)
}

/// `--dry-run` (Req 16, 35; Design 2.g): the plan a run would execute, in the order it
/// would execute it, with nothing written — no `run_migration`, no `insert_applied`, no
/// `set_in_transition_state`. A plan that computed exits 0 however much it queues; the
/// 4 and 9 of a database it could not read come from [`prepare`], unchanged.
fn dry_run(cwd: &Path, env: Option<&str>, printer: &Printer) -> Result<()> {
    print_dry_run(&prepare(cwd, env, Access::Plan)?, printer);
    Ok(())
}

fn print_dry_run(prepared: &Prepared, printer: &Printer) {
    for planned in &prepared.plan.migrations {
        printer.human(planned_line(planned));
    }

    warn_stranded(&prepared.plan, &prepared.rows, printer);

    // Design 2.e: `run_transitions` holds the transitions to register and the ones an
    // interrupted run left behind, so listing it once lists every transition a run does.
    for planned in &prepared.plan.run_transitions {
        printer.human(planned_line(planned));
    }

    let (human, value) = dry_run_summary(&prepared.plan);
    printer.result(&human, value);
}

/// Plan names are one column: the longest label plus the two-space column gap.
const PLAN_COLUMN: usize = "planned transition".len() + 1;

/// The [`PLAN_COLUMN`] gap, repeated here because `output::COLUMN_GAP` is private.
const PLAN_COLUMN_GAP: &str = "  ";

/// One planned file (Design 2.g), marked `[no-transaction]` when it carries the directive
/// and so will run statement by statement (Req 43).
fn planned_line(planned: &Planned) -> String {
    let label = if planned.is_transition {
        "planned transition"
    } else {
        "planned migration"
    };
    let marker = if planned.no_transaction {
        " [no-transaction]"
    } else {
        ""
    };

    format!(
        "{:<PLAN_COLUMN$}{PLAN_COLUMN_GAP}{}{marker}",
        label, planned.name
    )
}

/// The line that closes a dry run. `--json` gets the A7 object instead of `human`.
fn dry_run_summary(plan: &Plan) -> (String, Value) {
    let human = if plan.is_empty() {
        "nothing to apply".to_string()
    } else {
        format!(
            "dry run: {} migration(s), {} transition(s)",
            plan.migrations.len(),
            plan.run_transitions.len()
        )
    };

    let value = json!({
        "ok": true,
        "dry_run": true,
        "migrations": dry_run_entries(&plan.migrations),
        "transitions": dry_run_entries(&plan.run_transitions),
    });

    (human, value)
}

/// One planned file in the A7 shape: name and how it will run, in run order.
fn dry_run_entries(items: &[Planned]) -> Vec<Value> {
    items
        .iter()
        .map(|planned| json!({"name": planned.name, "no_transaction": planned.no_transaction}))
        .collect()
}

/// Design 6.b: a transition row with no local file is `status`'s to report, so the run
/// that cannot run it says so and moves on. A dry run warns the same way.
fn warn_stranded(plan: &Plan, rows: &[MigrationRow], printer: &Printer) {
    for name in stranded_transitions(plan, rows) {
        printer.warn(format!(
            "transition {name} has no local file to run; left as-is"
        ));
    }
}

/// How far the run got, so the first failure can say what ran and what did not (Req 34).
struct Run<'a> {
    plan: &'a Plan,
    /// The table a failed transition's registration is removed from (Design 2.f).
    table: &'a str,
    /// Transitions this invocation registered (Design 2.e). Only its own registration is
    /// undone when a transition fails: one that an interrupted run left behind is exactly
    /// what Req 11 has the next run resume, so it keeps `in_transition_state = 1`.
    registered: Vec<&'a str>,
    applied: Vec<String>,
}

impl<'a> Run<'a> {
    fn new(plan: &'a Plan, table: &'a str) -> Self {
        Self {
            plan,
            table,
            registered: Vec::new(),
            applied: Vec::new(),
        }
    }

    fn registered(&mut self, name: &'a str) {
        self.registered.push(name);
    }

    fn migration(
        &mut self,
        backend: &dyn Backend,
        planned: &'a Planned,
        interrupt: &Interrupt,
    ) -> Result<()> {
        run_body(backend, planned, interrupt).map_err(|source| self.abort(planned, source))?;
        self.applied.push(planned.name.clone());
        Ok(())
    }

    /// Runs the transition, then clears its transition state (Design 2.c): its row was
    /// registered in this run, or in one that was interrupted, so clearing it is what
    /// makes the transition done (Req 11). A body that fails writes no row (Design 2.f).
    fn transition(
        &mut self,
        backend: &dyn Backend,
        planned: &'a Planned,
        printer: &Printer,
        interrupt: &Interrupt,
    ) -> Result<()> {
        match run_body(backend, planned, interrupt) {
            Ok(()) => {
                backend.set_in_transition_state(&planned.name, false)?;
                self.applied.push(planned.name.clone());
                Ok(())
            }
            Err(source) => {
                let failure = self.abort(planned, source);
                if let Err(stale) = self.undo_registration(backend, planned, &failure) {
                    printer.log(format_args!("edda: {stale}"));
                }

                Err(failure)
            }
        }
    }

    /// Design 2.f: a transition whose body fails writes no row, so the registration this
    /// invocation logged for it goes with the body. An interrupt keeps its registration,
    /// and so does one from an interrupted run: that row is what Req 11 has the next run
    /// resume.
    fn undo_registration(
        &self,
        backend: &dyn Backend,
        planned: &Planned,
        failure: &Error,
    ) -> Result<()> {
        let new_to_this_run = self.registered.contains(&planned.name.as_str());
        if failure.code != ErrorCode::E_APPLY_FAILED || !new_to_this_run {
            return Ok(());
        }

        backend.remove_applied(&planned.name).map_err(|err| Error {
            message: format!(
                "cannot remove the `{}` row from `{}`: {}",
                planned.name, self.table, err.message
            ),
            ..err
        })
    }

    /// Every item the plan queued that this run did not apply: the failing one first,
    /// then everything after it, in the order `apply` would have run them.
    fn not_applied(&self) -> Vec<String> {
        let applied: HashSet<&str> = self.applied.iter().map(String::as_str).collect();
        self.plan
            .migrations
            .iter()
            .chain(&self.plan.run_transitions)
            .map(|planned| planned.name.as_str())
            .filter(|name| !applied.contains(name))
            .map(str::to_string)
            .collect()
    }

    /// The error that ends the run. An interrupt is not a failed migration, so it keeps
    /// exit 130 and no report (Req 40); anything else becomes `E_APPLY_FAILED` (5)
    /// naming the failing file, carrying the backend's own message (its statement line
    /// and `after N of M statements` text from T205), and — printed by the error, so it
    /// lands on stderr after the error line — the Req 34 report of what ran and did not.
    fn abort(&self, planned: &Planned, source: Error) -> Error {
        if source.code == ErrorCode::E_INTERRUPTED {
            return source;
        }

        let kind = if planned.is_transition {
            "transition"
        } else {
            "migration"
        };
        let message = format!(
            "{kind} `{}` failed: {}\n{}",
            planned.name,
            source.message,
            failure_report(self, planned)
        );

        Error {
            hint: source.hint,
            source: source.source,
            ..Error::new(ErrorCode::E_APPLY_FAILED, message)
        }
    }
}

/// The Req 34 report: what ran, what did not, and — for a `-- edda: no-transaction`
/// file — that its earlier statements are still in the database. Both sections print
/// even when empty, so a report always reads the same way. The statements an autocommit
/// run had already executed are named by the backend's `after N of M statements` text,
/// which the failure message carries.
fn failure_report(run: &Run, planned: &Planned) -> String {
    let mut report = output::section("applied before failure:", &run.applied);
    report.push('\n');
    report.push_str(&output::section("not applied:", &run.not_applied()));

    if planned.no_transaction {
        report.push_str(&format!(
            "\n{}: migration ran outside a transaction; make it idempotent before the next edda apply",
            planned.name
        ));
    }

    report
}

/// Test-only (A24): `EDDA_TEST_FAIL_AFTER=<transition name>` stops `apply` between
/// registering a transition and running it, the interrupt point of Req 11/Design 2.f that
/// leaves `in_transition_state` set. Unset, or naming no transition, `apply` is normal.
fn fail_after_registering(name: &str) -> Result<()> {
    if std::env::var(FAIL_AFTER).is_ok_and(|named| named == name) {
        return Err(Error::new(
            ErrorCode::E_ERROR,
            format!("`{FAIL_AFTER}={name}` asked `apply` to stop here"),
        ));
    }

    Ok(())
}

/// Applied transitions still in a transition state that the plan cannot run — Design 6.b
/// leaves them to `status`, so `apply` warns and skips them: no run, no state change.
fn stranded_transitions(plan: &Plan, rows: &[MigrationRow]) -> Vec<String> {
    let runnable: HashSet<&str> = plan
        .run_transitions
        .iter()
        .map(|planned| planned.name.as_str())
        .collect();

    rows.iter()
        .filter(|row| row.is_transition && row.in_transition_state)
        .map(|row| row.name.as_str())
        .filter(|name| !runnable.contains(name))
        .map(str::to_string)
        .collect()
}

/// The line that closes a run: one object under `--json` (A21), a count for humans,
/// and an explicit statement that there was nothing to do.
fn summary(applied: &[String]) -> (String, Value) {
    let human = if applied.is_empty() {
        "nothing to apply".to_string()
    } else {
        format!("applied {} migration(s)", applied.len())
    };

    (human, json!({"ok": true, "applied": applied}))
}

/// Connects to the configured database, never creating it, and requires the migrations
/// table the project's `*_init_migrator.sql` builds (Req 31). `--dry-run` connects
/// through the same checks, read-only where the backend can enforce it.
fn connect(config: &Config, root: &Path, access: Access) -> Result<Box<dyn Backend>> {
    let access = match access {
        Access::Execute => DbAccess::ReadWrite,
        Access::Plan => DbAccess::ReadOnly,
    };
    let backend = db_connect::connect(config, root, access)?;
    if !backend.migrations_table_exists()? {
        return Err(Error::with_hint(
            ErrorCode::E_NOT_INITIALIZED,
            format!(
                "`{}` has no `{}` table",
                backend.location(),
                config.table_name()
            ),
            "run `edda init`, then `edda apply` the `*_init_migrator.sql` it writes",
        ));
    }

    Ok(backend)
}

/// Runs one planned file through the backend, which commits its body and its row
/// together (Req 43). A transition keeps the transition state its registration wrote
/// (Design 2.e) until `apply` clears it once the body has committed.
fn run_body(backend: &dyn Backend, planned: &Planned, interrupt: &Interrupt) -> Result<()> {
    let sql = body(planned)?;
    let migration = MigrationToRun {
        name: &planned.name,
        sql: &sql,
        is_transition: planned.is_transition,
        in_transition_state: planned.is_transition,
        no_transaction: planned.no_transaction,
    };

    backend.run_migration(&migration, interrupt)?;

    if planned.is_transition {
        return Ok(());
    }

    if !backend
        .applied_rows()?
        .iter()
        .any(|row| row.name == planned.name)
    {
        return Err(Error::new(
            ErrorCode::E_BACKEND,
            format!("`{}` committed without its row", planned.name),
        ));
    }

    Ok(())
}

fn body(planned: &Planned) -> Result<String> {
    std::fs::read_to_string(&planned.path)
        .map_err(|source| Error::io(planned.path.display(), source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A10: postgres is still refused with 9 and `unsupported`, through the shared connect.
    #[test]
    fn postgres_is_refused() {
        let mut config = Config::default_for_dir(Path::new("."));
        config.database.backend = config::Backend::Postgres;
        let err = connect(&config, Path::new("."), Access::Execute)
            .err()
            .expect("postgres never connects");
        assert_eq!(err.code.as_i32(), 9);
        assert!(err.message.contains("unsupported"), "{err}");
        assert!(err.message.contains("postgres"), "{err}");
    }

    /// D1 has no read-only handle, so `--dry-run` must itself send nothing but reads.
    #[test]
    fn dry_run_sends_no_writes() {
        use crate::db::d1::D1Backend;
        use crate::db::d1::fake::FakeTransport;

        let project = tempfile::tempdir().unwrap();
        let config = Config::default_for_dir(project.path());
        let migrations = config.migrations_dir(project.path());
        std::fs::create_dir_all(&migrations).unwrap();
        std::fs::create_dir_all(config.transition_dir(project.path())).unwrap();
        std::fs::create_dir_all(config.finalization_dir(project.path())).unwrap();
        std::fs::write(migrations.join("0000_a.sql"), "CREATE TABLE a (x);\n").unwrap();
        std::fs::write(migrations.join("0001_b.sql"), "CREATE TABLE b (x);\n").unwrap();

        let fake = FakeTransport::new();
        let backend = D1Backend::new(fake.clone(), "app");
        backend.create_migrations_table().unwrap();
        let seeded = fake.requests().len();

        let prepared = prepared_from(config, project.path(), Box::new(backend)).unwrap();
        assert_eq!(prepared.plan.migrations.len(), 2);
        print_dry_run(&prepared, &Printer::stdout(true));

        for request in &fake.requests()[seeded..] {
            let upper = request.to_uppercase();
            for write in ["INSERT", "UPDATE", "CREATE", "DELETE"] {
                assert!(
                    !upper.contains(write),
                    "`{write}` sent by a dry run: {request}"
                );
            }
        }
    }

    #[test]
    fn summary_is_one_object_under_json() {
        let applied = ["0001_a".to_string(), "0002_b".to_string()];
        let (_, value) = summary(&applied);
        assert_eq!(value["ok"], true);
        assert_eq!(value["applied"][0], "0001_a");
        assert_eq!(value["applied"][1], "0002_b");

        let (_, empty) = summary(&[]);
        assert_eq!(empty["applied"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn summary_counts_for_humans() {
        assert_eq!(summary(&[]).0, "nothing to apply");
        assert_eq!(
            summary(&["0001_a".to_string(), "0002_b".to_string()]).0,
            "applied 2 migration(s)"
        );
    }

    fn planned(name: &str, index: u16) -> Planned {
        Planned {
            name: name.to_string(),
            path: PathBuf::from(format!("transition_migrations/{name}.sql")),
            index,
            is_transition: true,
            no_transaction: false,
        }
    }

    /// Design 6.b hands a transition row with no local file to `status`: `apply` must see
    /// it, to warn about it, without treating it as work or touching its state.
    #[test]
    fn stranded_transitions_are_in_state_rows_the_plan_cannot_run() {
        let rows = vec![
            MigrationRow::new("0002_transition_0001_a", true, true),
            MigrationRow::new("0004_transition_0003_b", true, false),
            MigrationRow::new("0005_plain", false, true),
            MigrationRow::new("0006_transition_0005_c", true, true),
        ];
        let plan = Plan {
            run_transitions: vec![planned("0006_transition_0005_c", 6)],
            ..Plan::default()
        };

        assert_eq!(
            stranded_transitions(&plan, &rows),
            ["0002_transition_0001_a"]
        );
    }

    /// Design 2.g: one column for the names, and the marker only on the file that carries
    /// the directive.
    #[test]
    fn planned_lines_share_one_name_column() {
        let backfill = Planned {
            no_transaction: true,
            ..migration_planned("0002_backfill", 2)
        };

        assert_eq!(
            planned_line(&migration_planned("0001_add_users", 1)),
            "planned migration    0001_add_users"
        );
        assert_eq!(
            planned_line(&backfill),
            "planned migration    0002_backfill [no-transaction]"
        );
        assert_eq!(
            planned_line(&planned("0002_transition_0001_add_users", 2)),
            "planned transition   0002_transition_0001_add_users"
        );
    }

    /// Req 35, A7: a queued plan is counted in both formats, naming each file once with
    /// how it will run.
    #[test]
    fn dry_run_summary_reports_both_kinds() {
        let plan = Plan {
            migrations: vec![
                migration_planned("0001_add_users", 1),
                Planned {
                    no_transaction: true,
                    ..migration_planned("0002_backfill", 2)
                },
            ],
            run_transitions: vec![planned("0002_transition_0001_add_users", 2)],
            ..Plan::default()
        };

        let (human, value) = dry_run_summary(&plan);
        assert_eq!(human, "dry run: 2 migration(s), 1 transition(s)");
        assert_eq!(value["ok"], true);
        assert_eq!(value["dry_run"], true);
        assert_eq!(value["migrations"][0]["name"], "0001_add_users");
        assert_eq!(value["migrations"][0]["no_transaction"], false);
        assert_eq!(value["migrations"][1]["no_transaction"], true);
        assert_eq!(
            value["transitions"][0]["name"],
            "0002_transition_0001_add_users"
        );
    }

    /// An idle dry run reads exactly like an idle run.
    #[test]
    fn an_empty_dry_plan_says_nothing_to_apply() {
        let (human, value) = dry_run_summary(&Plan::default());

        assert_eq!(human, "nothing to apply");
        assert_eq!(value["dry_run"], true);
        assert_eq!(value["migrations"].as_array().map(Vec::len), Some(0));
        assert_eq!(value["transitions"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn the_test_hook_is_inert_when_unset() {
        assert!(std::env::var(FAIL_AFTER).is_err(), "test isolation");
        assert!(fail_after_registering("0002_transition_0001_a").is_ok());
    }

    fn migration_planned(name: &str, index: u16) -> Planned {
        Planned {
            path: PathBuf::from(format!("migrations/{name}.sql")),
            is_transition: false,
            ..planned(name, index)
        }
    }

    /// Req 34: the report names the whole rest of the plan, transitions included, in the
    /// order `apply` would have run them, and never an item that committed.
    #[test]
    fn not_applied_is_the_failing_item_and_everything_after_it() {
        let plan = Plan {
            migrations: vec![
                migration_planned("0001_good", 1),
                migration_planned("0002_bad", 2),
                migration_planned("0003_after", 3),
            ],
            register_transitions: vec![planned("0005_transition_0004_posts", 5)],
            run_transitions: vec![
                planned("0005_transition_0004_posts", 5),
                planned("0007_transition_0006_orders", 7),
            ],
            ..Plan::default()
        };
        let mut run = Run::new(&plan, "edda_migrations");
        run.applied.push("0001_good".to_string());

        assert_eq!(
            run.not_applied(),
            [
                "0002_bad",
                "0003_after",
                "0005_transition_0004_posts",
                "0007_transition_0006_orders",
            ]
        );
    }

    #[test]
    fn failure_report_prints_both_sections_even_when_empty() {
        let plan = Plan {
            migrations: vec![migration_planned("0001_bad", 1)],
            ..Plan::default()
        };
        let run = Run::new(&plan, "edda_migrations");

        assert_eq!(
            failure_report(&run, &plan.migrations[0]),
            "applied before failure:\nnot applied:\n  0001_bad"
        );
    }

    /// Req 43: an autocommit run keeps the statements it already ran, so the report says
    /// the migration must be made idempotent before it is tried again.
    #[test]
    fn failure_report_warns_when_the_body_ran_outside_a_transaction() {
        let failing = Planned {
            no_transaction: true,
            ..migration_planned("0002_bad", 2)
        };
        let plan = Plan {
            migrations: vec![migration_planned("0001_good", 1), failing],
            ..Plan::default()
        };
        let mut run = Run::new(&plan, "edda_migrations");
        run.applied.push("0001_good".to_string());

        let report = failure_report(&run, &plan.migrations[1]);
        assert_eq!(
            report,
            "applied before failure:\n  0001_good\nnot applied:\n  0002_bad\n\
             0002_bad: migration ran outside a transaction; make it idempotent before the next edda apply"
        );
    }

    /// Req 34: exit 5 names the failing file, keeps the backend's message (and its hint)
    /// so the statement detail of T204/T205 reaches the user, and carries the report
    /// after the error line.
    #[test]
    fn a_backend_failure_becomes_apply_failed_naming_the_file() {
        let plan = Plan {
            migrations: vec![
                migration_planned("0001_good", 1),
                migration_planned("0002_bad", 2),
            ],
            ..Plan::default()
        };
        let mut run = Run::new(&plan, "edda_migrations");
        run.applied.push("0001_good".to_string());
        let source = Error::with_hint(
            ErrorCode::E_BACKEND,
            "no such table: nope after 1 of 2 statements",
            "make it idempotent",
        );

        let failure = run.abort(&plan.migrations[1], source);

        assert_eq!(failure.code, ErrorCode::E_APPLY_FAILED);
        assert_eq!(failure.code.as_i32(), 5);
        assert!(
            failure.message.starts_with(
                "migration `0002_bad` failed: no such table: nope after 1 of 2 statements\n"
            ),
            "{}",
            failure.message
        );
        assert!(
            failure
                .message
                .contains("applied before failure:\n  0001_good"),
            "{}",
            failure.message
        );
        assert!(
            failure.message.contains("not applied:\n  0002_bad"),
            "{}",
            failure.message
        );
        assert_eq!(failure.hint.as_deref(), Some("make it idempotent"));
    }

    #[test]
    fn a_failing_transition_is_named_as_one() {
        let plan = Plan {
            run_transitions: vec![planned("0002_transition_0001_a", 2)],
            ..Plan::default()
        };
        let run = Run::new(&plan, "edda_migrations");
        let source = Error::new(ErrorCode::E_BACKEND, "constraint failed");

        let failure = run.abort(&plan.run_transitions[0], source);

        assert!(
            failure
                .message
                .starts_with("transition `0002_transition_0001_a` failed: "),
            "{failure}"
        );
    }

    /// Req 40: Ctrl-C is not a failed migration, so it keeps `E_INTERRUPTED` and no
    /// failure report.
    #[test]
    fn an_interrupt_keeps_its_own_code_and_no_report() {
        let plan = Plan {
            migrations: vec![migration_planned("0001_x", 1)],
            ..Plan::default()
        };
        let run = Run::new(&plan, "edda_migrations");
        let source = Error::new(ErrorCode::E_INTERRUPTED, "interrupted (SIGINT)");

        let failure = run.abort(&plan.migrations[0], source);

        assert_eq!(failure.code, ErrorCode::E_INTERRUPTED);
        assert_eq!(failure.code.as_i32(), 130);
        assert_eq!(failure.message, "interrupted (SIGINT)");
    }
}
