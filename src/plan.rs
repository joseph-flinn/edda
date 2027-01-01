//! The work list `edda apply` runs and `edda status` prints (Req 10, 11, 12, 25;
//! Design 2.b–2.f, 6.b).
//!
//! Ordering and classification are decided here and nowhere else: `apply` executes the
//! vectors in order and `status` renders them, so neither re-derives anything from the
//! inventory. Comparison with the database is by name only (A19), so an edited applied
//! file is never drift.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::db::MigrationRow;
use crate::error::{Error, ErrorCode, Result};
use crate::migration::header::Header;
use crate::migration::scan::{Entry, Folder, Inventory};

/// One local migration the plan will run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// The `name` column value: the file name, lowercased (A6).
    pub name: String,
    pub path: PathBuf,
    pub index: u16,
    /// Logged with `is_transition = TRUE` (Req 11, Design 2.e).
    pub is_transition: bool,
    /// Carries the `-- edda: no-transaction` directive so `--dry-run` can mark it
    /// without reading the file again (Req 43, Design 2.g).
    pub no_transaction: bool,
}

/// Everything `apply` will do, each vector already in execution order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Pending entries of `migrations/`, ascending by index (Design 2.b, 2.c). A
    /// finalization file that lives in `migrations/` is an ordinary migration here.
    pub migrations: Vec<Planned>,
    /// Transitions to log before running, with `in_transition_state = TRUE` (2.e).
    pub register_transitions: Vec<Planned>,
    /// Transitions to run: the newly registered ones plus applied rows still in a
    /// transition state (Design 2.f).
    pub run_transitions: Vec<Planned>,
    /// Applied rows with no local file (Design 6.b).
    pub drift: Vec<MigrationRow>,
}

impl Plan {
    /// Turns the local inventory and the applied rows into the work list.
    pub fn build(inv: &Inventory, applied: &[MigrationRow]) -> Result<Plan> {
        let local = local_entries(inv)?;
        let applied_names: HashSet<&str> = applied.iter().map(|row| row.name.as_str()).collect();

        let migrations = plan_entries(
            inv.migrations
                .iter()
                .filter(|entry| !applied_names.contains(entry.stored_name.as_str())),
        )?;
        let register_transitions = plan_entries(
            inv.transitions
                .iter()
                .filter(|entry| !applied_names.contains(entry.stored_name.as_str())),
        )?;

        let mut run_transitions = register_transitions.clone();
        for row in applied
            .iter()
            .filter(|row| row.is_transition && row.in_transition_state)
        {
            // A transition that has left `transition_migrations/` is not runnable, and
            // a row with no file at all is reported as drift below (Design 6.b).
            if let Some(entry) = local
                .get(row.name.as_str())
                .filter(|entry| entry.folder == Folder::TransitionMigrations)
            {
                run_transitions.push(planned(entry)?);
            }
        }
        run_transitions.sort_by_key(|migration| migration.index);

        let drift = applied
            .iter()
            .filter(|row| !local.contains_key(row.name.as_str()))
            .cloned()
            .collect();

        Ok(Plan {
            migrations,
            register_transitions,
            run_transitions,
            drift,
        })
    }

    /// Nothing is queued to run. Drift is reported on its own (Design 6.b), so it does
    /// not make a plan non-empty.
    pub fn is_empty(&self) -> bool {
        self.migrations.is_empty()
            && self.register_transitions.is_empty()
            && self.run_transitions.is_empty()
    }
}

fn planned(entry: &Entry) -> Result<Planned> {
    Ok(Planned {
        name: entry.stored_name.clone(),
        path: entry.path.clone(),
        index: entry.name.index,
        is_transition: entry.folder == Folder::TransitionMigrations,
        no_transaction: no_transaction(entry)?,
    })
}

fn plan_entries<'a>(entries: impl Iterator<Item = &'a Entry>) -> Result<Vec<Planned>> {
    entries.map(planned).collect()
}

fn no_transaction(entry: &Entry) -> Result<bool> {
    // `Inventory::scan` already read every file (Req 38), so a file unreadable here is
    // one removed after the scan, or a fixture path: mark it transactional and let the
    // read failure surface when the migration actually runs.
    let Ok(sql) = entry.read_sql() else {
        return Ok(false);
    };
    let name = entry.path.to_string_lossy();
    Ok(Header::parse(&sql, &name)?.no_transaction())
}

/// Every local entry by `stored_name`, failing when two files claim one name (Req 9),
/// because the name is the row identity and the winner would be arbitrary.
fn local_entries(inv: &Inventory) -> Result<HashMap<&str, &Entry>> {
    let mut local: HashMap<&str, &Entry> = HashMap::new();
    for entry in inv
        .migrations
        .iter()
        .chain(&inv.transitions)
        .chain(&inv.finalizations)
    {
        if let Some(first) = local.get(entry.stored_name.as_str()) {
            return Err(Error::new(
                ErrorCode::E_IO,
                format!(
                    "duplicate migration name `{}`: `{}` and `{}`",
                    entry.stored_name,
                    first.path.display(),
                    entry.path.display()
                ),
            ));
        }
        local.insert(entry.stored_name.as_str(), entry);
    }
    Ok(local)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
    use std::fs;

    fn row(name: &str, is_transition: bool, in_transition_state: bool) -> MigrationRow {
        MigrationRow::new(name, is_transition, in_transition_state)
    }

    fn names(plan: &[Planned]) -> Vec<&str> {
        plan.iter()
            .map(|migration| migration.name.as_str())
            .collect()
    }

    fn drift_names(drift: &[MigrationRow]) -> Vec<&str> {
        drift.iter().map(|row| row.name.as_str()).collect()
    }

    fn build(inv: &Inventory, applied: &[MigrationRow]) -> Plan {
        Plan::build(inv, applied).unwrap_or_else(|error| panic!("{error}"))
    }

    #[test]
    fn fresh_project_plans_init_migrator_only() {
        let inv = Inventory::for_tests(&[(MIGRATIONS_FOLDER, "0000_init_migrator.sql")]);
        let plan = build(&inv, &[]);

        assert_eq!(names(&plan.migrations), ["0000_init_migrator.sql"]);
        assert!(plan.register_transitions.is_empty());
        assert!(plan.run_transitions.is_empty());
        assert!(plan.drift.is_empty());
        assert!(!plan.is_empty());
        assert!(!plan.migrations[0].is_transition);
        assert_eq!(plan.migrations[0].index, 0);
    }

    #[test]
    fn applied_migrations_are_skipped() {
        let inv = Inventory::for_tests(&[
            (MIGRATIONS_FOLDER, "0000_init_migrator.sql"),
            (MIGRATIONS_FOLDER, "0001_a.sql"),
            (MIGRATIONS_FOLDER, "0002_b.sql"),
        ]);
        let applied = [
            row("0000_init_migrator.sql", false, false),
            row("0001_a.sql", false, false),
        ];

        assert_eq!(names(&build(&inv, &applied).migrations), ["0002_b.sql"]);
    }

    #[test]
    fn order_is_ascending_by_index() {
        let inv = Inventory::for_tests(&[
            (MIGRATIONS_FOLDER, "0003_c.sql"),
            (MIGRATIONS_FOLDER, "0001_a.sql"),
            (MIGRATIONS_FOLDER, "0002_b.sql"),
        ]);
        let plan = build(&inv, &[]);

        assert_eq!(
            names(&plan.migrations),
            ["0001_a.sql", "0002_b.sql", "0003_c.sql"]
        );
        assert_eq!(
            plan.migrations[2].path.to_str().unwrap(),
            "migrations/0003_c.sql"
        );
    }

    #[test]
    fn new_transition_is_registered_and_run() {
        let inv = Inventory::for_tests(&[
            (MIGRATIONS_FOLDER, "0001_a.sql"),
            (TRANSITION_FOLDER, "0002_transition_0001_a.sql"),
        ]);
        let plan = build(&inv, &[]);

        assert_eq!(
            names(&plan.register_transitions),
            ["0002_transition_0001_a.sql"]
        );
        assert_eq!(names(&plan.run_transitions), ["0002_transition_0001_a.sql"]);
        assert!(plan.run_transitions[0].is_transition);
        assert_eq!(names(&plan.migrations), ["0001_a.sql"]);
        assert!(plan.drift.is_empty());
    }

    #[test]
    fn already_running_transition_reruns_only_when_in_transition_state() {
        let inv = Inventory::for_tests(&[
            (MIGRATIONS_FOLDER, "0001_a.sql"),
            (TRANSITION_FOLDER, "0002_transition_0001_a.sql"),
        ]);

        let running = build(&inv, &[row("0002_transition_0001_a.sql", true, true)]);
        assert!(running.register_transitions.is_empty());
        assert_eq!(
            names(&running.run_transitions),
            ["0002_transition_0001_a.sql"]
        );
        assert_eq!(names(&running.migrations), ["0001_a.sql"]);

        let finished = build(&inv, &[row("0002_transition_0001_a.sql", true, false)]);
        assert!(finished.register_transitions.is_empty());
        assert!(finished.run_transitions.is_empty());
        assert!(finished.drift.is_empty());
        assert_eq!(names(&finished.migrations), ["0001_a.sql"]);
    }

    #[test]
    fn run_transitions_are_ascending_by_index() {
        let inv = Inventory::for_tests(&[
            (TRANSITION_FOLDER, "0002_transition_0001_a.sql"),
            (TRANSITION_FOLDER, "0004_transition_0003_c.sql"),
        ]);
        let applied = [row("0004_transition_0003_c.sql", true, true)];
        let plan = build(&inv, &applied);

        assert_eq!(
            names(&plan.register_transitions),
            ["0002_transition_0001_a.sql"]
        );
        assert_eq!(
            names(&plan.run_transitions),
            ["0002_transition_0001_a.sql", "0004_transition_0003_c.sql"]
        );
    }

    #[test]
    fn finalize_file_in_migrations_is_a_plain_migration() {
        let inv = Inventory::for_tests(&[
            (MIGRATIONS_FOLDER, "0001_add_users.sql"),
            (MIGRATIONS_FOLDER, "0003_finalize_0001_add_users.sql"),
            (FINALIZATION_FOLDER, "0004_finalize_0002_b.sql"),
        ]);
        let applied = [row("0001_add_users.sql", false, false)];
        let plan = build(&inv, &applied);

        assert_eq!(
            names(&plan.migrations),
            ["0003_finalize_0001_add_users.sql"]
        );
        assert!(!plan.migrations[0].is_transition);
        assert!(plan.run_transitions.is_empty());
        assert!(plan.drift.is_empty());
    }

    #[test]
    fn drift_lists_missing_applied_rows() {
        let inv = Inventory::for_tests(&[(MIGRATIONS_FOLDER, "0001_a.sql")]);
        let applied = [
            row("0001_a.sql", false, false),
            row("0004_gone.sql", false, false),
            row("0006_transition_0005_gone.sql", true, true),
        ];
        let plan = build(&inv, &applied);

        assert_eq!(
            drift_names(&plan.drift),
            ["0004_gone.sql", "0006_transition_0005_gone.sql"]
        );
        assert!(plan.migrations.is_empty());
        assert!(plan.run_transitions.is_empty());
    }

    #[test]
    fn pending_is_not_drift() {
        let inv = Inventory::for_tests(&[
            (MIGRATIONS_FOLDER, "0000_init_migrator.sql"),
            (MIGRATIONS_FOLDER, "0001_a.sql"),
            (MIGRATIONS_FOLDER, "0002_b.sql"),
        ]);
        let plan = build(&inv, &[]);

        assert!(plan.drift.is_empty());
        assert_eq!(plan.migrations.len(), 3);
    }

    #[test]
    fn edited_applied_file_is_not_drift() {
        let inv = Inventory::for_tests(&[(MIGRATIONS_FOLDER, "0001_a.sql")]);
        let plan = build(&inv, &[row("0001_a.sql", false, false)]);

        assert!(plan.drift.is_empty());
        assert!(plan.is_empty());
    }

    #[test]
    fn duplicate_stored_name_across_folders_is_io_error() {
        let inv = Inventory::for_tests(&[
            (MIGRATIONS_FOLDER, "0001_a.sql"),
            (TRANSITION_FOLDER, "0001_a.sql"),
        ]);
        let err = Plan::build(&inv, &[]).expect_err("duplicate name should fail");

        assert_eq!(err.code, ErrorCode::E_IO);
        assert!(err.message.contains("0001_a"), "{err}");
        assert!(err.message.contains("migrations"), "{err}");
        assert!(err.message.contains("transition_migrations"), "{err}");
    }

    #[test]
    fn no_transaction_flag_is_carried() {
        let dir = tempfile::tempdir().expect("temp dir");
        let flagged = dir.path().join("0001_backfill.sql");
        fs::write(
            &flagged,
            "-- Migration number: 0001\n-- edda: no-transaction\n\nUPDATE t SET x = 1;\n",
        )
        .expect("write migration");

        let mut inv = Inventory::for_tests(&[
            (MIGRATIONS_FOLDER, "0001_backfill.sql"),
            (MIGRATIONS_FOLDER, "0002_plain.sql"),
        ]);
        inv.migrations[0].path = flagged;

        let plan = build(&inv, &[]);
        assert!(plan.migrations[0].no_transaction);
        assert!(!plan.migrations[1].no_transaction);
    }
}
