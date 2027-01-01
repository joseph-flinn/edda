//! `edda status` — the local folders compared with the migrations table (Design 6;
//! Req 31, 36, 39, 41).
//!
//! `status` reads everything and changes nothing: it opens the database without
//! creating a file, and renders the plan of T304 instead of running it. Merely pending
//! work exits 0 while drift exits 7 (Req 36), and `--fail-on-pending` makes queued work
//! an error too (A9), so automation can branch on the exit code alone.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::cli::StatusArgs;
use crate::config::{Backend, CommandId, Config, Context};
use crate::db::Backend as _;
use crate::db::sqlite::SqliteBackend;
use crate::error::{Error, ErrorCode, Result};
use crate::migration::scan::Inventory;
use crate::output::{self, Printer};
use crate::plan::Plan;

/// Headings of the human report, in the order Design 6 prints them.
const PENDING_MIGRATIONS: &str = "pending migrations:";
const PENDING_TRANSITIONS: &str = "pending transitions:";
const DRIFT: &str = "drift (applied but missing locally):";

/// `edda status` — reports the difference between the project and the database.
pub fn status(args: &StatusArgs, env: Option<&str>, json: bool) -> Result<()> {
    let cwd =
        std::env::current_dir().map_err(|source| Error::io("the working directory", source))?;
    let (config, root) = Context::for_command(CommandId::Status, &cwd, env)?;

    let report = report_of(&config, &root)?;
    let printer = Printer::stdout(json);
    if let Some(error) = verdict(&report.plan, args.fail_on_pending) {
        // Drift is the one failure with a report to hand over: the names are the point of
        // the run, so `--json` gets them beside `error` (`output::error_envelope`).
        // A human still gets the whole report either way, and `main` prints the object.
        let error = if error.code == ErrorCode::E_DRIFT {
            error.with_payload(report.payload())
        } else {
            error
        };
        printer.human(&report.text);
        return Err(error);
    }

    printer.result(&report.text, report.json);
    Ok(())
}

/// Both renderings of one plan, so the human and JSON reports cannot disagree.
struct Report {
    plan: Plan,
    text: String,
    json: Value,
}

impl Report {
    fn new(plan: Plan, inventory: &Inventory, applied: usize) -> Report {
        let text = [
            output::section(
                PENDING_MIGRATIONS,
                &names(&plan.migrations, |item| item.name.as_str()),
            ),
            output::section(
                PENDING_TRANSITIONS,
                &names(&plan.run_transitions, |item| item.name.as_str()),
            ),
            output::section(DRIFT, &names(&plan.drift, |row| row.name.as_str())),
            format!("applied: {applied}"),
        ]
        .join("\n");
        let json = json!({
            "ok": true,
            "migrations": output::planned_json(&plan.migrations),
            "transitions": output::planned_json(&plan.run_transitions),
            "finalizations": output::entries_json(&inventory.finalizations),
            "drift": output::drift_json(&plan.drift),
            "applied": applied,
        });

        Report { plan, text, json }
    }
    /// The success object without its `ok`, so a failing run can report the same facts
    /// beside the error instead of hiding them.
    fn payload(&self) -> Value {
        let mut payload = self.json.clone();
        if let Some(fields) = payload.as_object_mut() {
            fields.remove("ok");
        }
        payload
    }
}

/// Reads the folders, then the database, and reports what differs (Design 6.b).
///
/// The folders are scanned first because an uninitialized layout is code 4 and a
/// database that will not open is code 9, and 4 is decided first (A8, A20). An absent
/// migrations table is reported as the missing table it is and never as an empty set of
/// applied migrations (Req 31, Design 6.c).
fn report_of(config: &Config, root: &Path) -> Result<Report> {
    let inventory = Inventory::scan(root, config)?;
    ensure_sqlite(config)?;

    let db = SqliteBackend::open(&database_path(config, root))?
        .with_migrations_table(config.table_name());
    if !db.migrations_table_exists()? {
        return Err(Error::with_hint(
            ErrorCode::E_NOT_INITIALIZED,
            format!(
                "migrations table `{}` does not exist in `{}`",
                config.table_name(),
                db.path().display()
            ),
            "run `edda init` to create the migrations table",
        ));
    }

    let applied = db.applied_rows()?;
    let plan = Plan::build(&inventory, &applied)?;
    Ok(Report::new(plan, &inventory, applied.len()))
}

/// The exit code the report deserves: drift outranks queued work (A8), and queued work
/// is only a failure when `--fail-on-pending` asked for one (Req 36, A9).
fn verdict(plan: &Plan, fail_on_pending: bool) -> Option<Error> {
    if !plan.drift.is_empty() {
        let missing = names(&plan.drift, |row| row.name.as_str()).join(", ");
        return Some(Error::with_hint(
            ErrorCode::E_DRIFT,
            format!("drift: applied but missing locally: {missing}"),
            "restore the missing files, or remove their rows from the migrations table",
        ));
    }
    fail_on_pending.then(|| pending_error(plan)).flatten()
}

/// `--fail-on-pending`: everything `apply` would run, named in the message (A9).
fn pending_error(plan: &Plan) -> Option<Error> {
    let queued = names(&plan.migrations, |item| item.name.as_str())
        .into_iter()
        .chain(names(&plan.run_transitions, |item| item.name.as_str()))
        .collect::<Vec<_>>();
    (!queued.is_empty()).then(|| {
        Error::with_hint(
            ErrorCode::E_APPLY_FAILED,
            format!("work is queued to run: {}", queued.join(", ")),
            "run `edda apply` to apply it",
        )
    })
}

/// Req 39: a backend `edda` does not implement stops `status` with 9 before it can read
/// a database that is not the configured one.
fn ensure_sqlite(config: &Config) -> Result<()> {
    let backend = config.backend();
    if backend == Backend::Sqlite {
        return Ok(());
    }

    Err(Error::with_hint(
        ErrorCode::E_BACKEND,
        format!(
            "backend `{}` is not supported yet: edda implements `{}` only",
            backend.name(),
            Backend::Sqlite.name(),
        ),
        "set database.backend to sqlite",
    ))
}

/// `database.sqlite.path`, resolved against the project root (A5).
fn database_path(config: &Config, root: &Path) -> PathBuf {
    config.database_path(root)
}

fn names<T>(items: &[T], name: impl Fn(&T) -> &str) -> Vec<String> {
    items.iter().map(|item| name(item).to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{MIGRATIONS_FOLDER, TRANSITION_FOLDER};
    use crate::db::MigrationRow;
    use crate::migration::scan::Inventory;

    fn plan(migrations: &[&str], transitions: &[&str], drift: &[&str]) -> Plan {
        let mut files: Vec<(&str, &str)> = migrations
            .iter()
            .map(|name| (MIGRATIONS_FOLDER, *name))
            .chain(transitions.iter().map(|name| (TRANSITION_FOLDER, *name)))
            .collect();
        files.sort();
        let inventory = Inventory::for_tests(&files);
        let applied: Vec<MigrationRow> = drift
            .iter()
            .map(|name| MigrationRow::new(*name, false, false))
            .collect();
        Plan::build(&inventory, &applied).expect("build plan")
    }

    #[test]
    fn pending_work_is_not_an_error_without_the_flag() {
        let plan = plan(&["0002_backfill.sql"], &[], &[]);

        assert!(verdict(&plan, false).is_none());
        assert_eq!(
            verdict(&plan, true)
                .expect("the flag makes it an error")
                .code,
            ErrorCode::E_APPLY_FAILED
        );
    }

    #[test]
    fn drift_outranks_queued_work_either_way() {
        let plan = plan(&["0002_backfill.sql"], &[], &["0004_dropped"]);

        for fail_on_pending in [false, true] {
            assert_eq!(
                verdict(&plan, fail_on_pending)
                    .expect("drift is always an error")
                    .code,
                ErrorCode::E_DRIFT
            );
        }
    }

    #[test]
    fn an_empty_plan_holds_the_flag_out_too() {
        let plan = plan(&[], &[], &[]);

        assert!(verdict(&plan, true).is_none());
    }

    #[test]
    fn text_has_every_heading_then_the_applied_count() {
        let inventory = Inventory::for_tests(&[(MIGRATIONS_FOLDER, "0002_backfill.sql")]);
        let plan = Plan::build(&inventory, &[]).expect("build plan");

        assert_eq!(
            Report::new(plan, &inventory, 2).text,
            "pending migrations:\n  0002_backfill.sql\n\
             pending transitions:\n\
             drift (applied but missing locally):\n\
             applied: 2"
        );
    }
    #[test]
    fn the_payload_is_the_report_without_its_ok() {
        let inventory = Inventory::for_tests(&[(MIGRATIONS_FOLDER, "0002_backfill.sql")]);
        let applied = [MigrationRow::new("0004_dropped", false, false)];
        let plan = Plan::build(&inventory, &applied).expect("build plan");
        let report = Report::new(plan, &inventory, 3);
        let payload = report.payload();
        assert!(payload.get("ok").is_none(), "{payload}");
        assert_eq!(payload["drift"][0]["name"], json!("0004_dropped"));
        assert_eq!(payload["applied"], json!(3));
        for key in ["migrations", "transitions", "finalizations"] {
            assert!(payload[key].is_array(), "{key} missing from {payload}");
        }
    }
}
