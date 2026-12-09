//! Shared fixtures for the `e2e_sqlite` target (Req 7, 8, 15).
//!
//! Every scenario drives the binary cargo built for this workspace through the
//! `crate::common` harness, against a real SQLite file inside a `TempDir`; nothing here
//! links against `edda` as a library, so the suite cannot pass on a mock.
//!
//! # Adding a scenario (T602 – T604)
//!
//! The scenario modules are declared at the bottom of this file and the `[[test]]
//! e2e_sqlite` entry in Cargo.toml already covers them, so a scenario task writes only
//! its own file:
//!
//! | module       | owner | contents                          |
//! |--------------|-------|-----------------------------------|
//! | `smoke`      | T600  | init -> create -> apply -> status |
//! | `greenfield` | T602  | full greenfield lifecycle         |
//! | `brownfield` | T603  | brownfield import and finalize    |
//! | `failures`   | T604  | failure, drift and id-space cases |
//!
//! Use `Greenfield::new` for a project whose database already carries the migrator
//! schema, `Project::new` plus `crate::common::edda` for hand-laid fixtures, `step` so a
//! failure names the lifecycle step, and `assert_rows` for database state. Keep every
//! path under a `TempDir`; the suite must leave the repository untouched.

// The seam is wider than `smoke` uses: T602 – T604 fill in the rest.
#![allow(dead_code)]

use std::process::{Command, Output};
use std::time::{Duration, Instant};

use edda::config::MIGRATIONS_FOLDER;
use rusqlite::Connection;

use crate::common::{Project, assert_code, edda};

/// The migrator file `edda init` generates on a greenfield project.
const INIT_MIGRATOR: &str = "0000_init_migrator.sql";

/// A command for the `edda` binary built for this workspace, so a scenario that needs
/// the raw child (signals, permissions) gets the same artifact as [`crate::common::edda`].
pub fn edda_command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_edda"))
}

/// A greenfield project ready for a lifecycle run: `edda init` has written the tree and
/// the Design 1.f deploy step has put the migrator schema in the database.
pub struct Greenfield {
    project: Project,
}

impl Default for Greenfield {
    fn default() -> Self {
        Self::new()
    }
}

impl Greenfield {
    /// `edda init`, then [`deploy_init_migrator`]; both must succeed.
    pub fn new() -> Self {
        let project = Project::new();
        assert_code(&edda(project.path(), &["init"]), 0);
        deploy_init_migrator(&project);
        Self { project }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    /// `edda <args>` in the project dir.
    pub fn run(&self, args: &[&str]) -> Output {
        edda(self.project.path(), args)
    }

    /// `edda create <name> <flags>`: the template flags (`-f`, `-t`, ...) come in `flags`.
    pub fn create(&self, name: &str, flags: &[&str]) -> Output {
        let mut args = vec!["create", name];
        args.extend_from_slice(flags);
        self.run(&args)
    }

    /// `edda apply <flags>`, e.g. `&["--dry-run"]`.
    pub fn apply(&self, flags: &[&str]) -> Output {
        let mut args = vec!["apply"];
        args.extend_from_slice(flags);
        self.run(&args)
    }

    /// `edda status <flags>`, e.g. `&["--json"]`.
    pub fn status(&self, flags: &[&str]) -> Output {
        let mut args = vec!["status"];
        args.extend_from_slice(flags);
        self.run(&args)
    }

    /// `edda finalize <id>`.
    pub fn finalize(&self, id: u16) -> Output {
        self.run(&["finalize", &id.to_string()])
    }
}

/// The deploy step of Design 1.f: create the SQLite file at the configured path and
/// apply `0000_init_migrator.sql` out of band, the way a deploy would.
pub fn deploy_init_migrator(project: &Project) {
    let script = project.path().join(MIGRATIONS_FOLDER).join(INIT_MIGRATOR);
    let sql = std::fs::read_to_string(&script)
        .unwrap_or_else(|err| panic!("read `{}`: {err}", script.display()));
    let db = project.sqlite_path();
    Connection::open(&db)
        .unwrap_or_else(|err| panic!("open `{}`: {err}", db.display()))
        .execute_batch(&sql)
        .unwrap_or_else(|err| panic!("apply `{}`: {err}", script.display()));
}

/// Asserts `edda_migrations` holds exactly `expected`, as
/// `(name, is_transition, in_transition_state)`, in the order `Project::table_rows` returns.
pub fn assert_rows(project: &Project, expected: &[(&str, bool, bool)]) {
    let expected: Vec<(String, String, String)> = expected
        .iter()
        .map(|(name, is_transition, in_transition_state)| {
            (
                (*name).to_string(),
                is_transition.to_string(),
                in_transition_state.to_string(),
            )
        })
        .collect();
    assert_eq!(
        project.table_rows(),
        expected,
        "unexpected `edda_migrations` rows"
    );
}

/// Prints the current lifecycle step so a later assertion failure names its step.
pub fn step(number: u32, what: &str) {
    println!("step {number}: {what}");
}

/// Prints the wall-clock duration of a test when it ends (`--nocapture` shows it).
pub struct Timer {
    name: &'static str,
    started: Instant,
}

impl Timer {
    pub fn start(name: &'static str) -> Self {
        Self {
            name,
            started: Instant::now(),
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        println!(
            "duration {}: {:.3}s",
            self.name,
            self.elapsed().as_secs_f64()
        );
    }
}

mod smoke;

// Scenario suites of T602 – T604. The files are placeholders owned by those tasks, so
// the target compiles today and each task only replaces its own file.
mod brownfield;
mod failures;
mod greenfield;
