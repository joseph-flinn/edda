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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Execute,
    Plan,
}

struct Prepared {
    config: Config,
    backend: Box<dyn Backend>,
    plan: Plan,
    rows: Vec<MigrationRow>,
}

/// `--dry-run` walks the same checks as a run, so it fails with the same 4 and 9.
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

    // Every new transition is logged before any runs, so a run that stops midway leaves
    // its work visible as `in_transition_state`.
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

fn dry_run(cwd: &Path, env: Option<&str>, printer: &Printer) -> Result<()> {
    print_dry_run(&prepare(cwd, env, Access::Plan)?, printer);
    Ok(())
}

fn print_dry_run(prepared: &Prepared, printer: &Printer) {
    for planned in &prepared.plan.migrations {
        printer.human(planned_line(planned));
    }

    warn_stranded(&prepared.plan, &prepared.rows, printer);

    // `run_transitions` holds both the new transitions and those an interrupted run left
    // behind, so listing it once lists every transition a run does.
    for planned in &prepared.plan.run_transitions {
        printer.human(planned_line(planned));
    }

    let (human, value) = dry_run_summary(&prepared.plan);
    printer.result(&human, value);
}

const PLAN_COLUMN: usize = "planned transition".len() + 1;

/// Repeated here because `output::COLUMN_GAP` is private.
const PLAN_COLUMN_GAP: &str = "  ";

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

fn dry_run_entries(items: &[Planned]) -> Vec<Value> {
    items
        .iter()
        .map(|planned| json!({"name": planned.name, "no_transaction": planned.no_transaction}))
        .collect()
}

/// A transition row with no local file is `status`'s to report, so `apply` warns and
/// moves on.
fn warn_stranded(plan: &Plan, rows: &[MigrationRow], printer: &Printer) {
    for name in stranded_transitions(plan, rows) {
        printer.warn(format!(
            "transition {name} has no local file to run; left as-is"
        ));
    }
}

struct Run<'a> {
    plan: &'a Plan,
    table: &'a str,
    /// Only this run's registrations are undone when a transition fails: one an interrupted
    /// run left behind is what the next run resumes, so it keeps `in_transition_state`.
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

    /// A transition whose body fails writes no row. An interrupt keeps the registration,
    /// so the next run resumes it.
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

    /// An interrupt is not a failed migration, so it keeps exit 130 and no report.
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

fn fail_after_registering(name: &str) -> Result<()> {
    if std::env::var(FAIL_AFTER).is_ok_and(|named| named == name) {
        return Err(Error::new(
            ErrorCode::E_ERROR,
            format!("`{FAIL_AFTER}={name}` asked `apply` to stop here"),
        ));
    }

    Ok(())
}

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

fn summary(applied: &[String]) -> (String, Value) {
    let human = if applied.is_empty() {
        "nothing to apply".to_string()
    } else {
        format!("applied {} migration(s)", applied.len())
    };

    (human, json!({"ok": true, "applied": applied}))
}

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

/// A transition keeps the state its registration wrote until `apply` clears it once the
/// body has committed.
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

    /// D1 has no read-only handle, so `--dry-run` itself must send nothing but reads.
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
