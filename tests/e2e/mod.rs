//! Shared fixtures for the `e2e_sqlite` target. Scenarios drive the built binary
//! against a real SQLite file, so the suite cannot pass on a mock.

#![allow(dead_code)]

use std::process::{Command, Output};
use std::time::{Duration, Instant};

use edda::config::MIGRATIONS_FOLDER;
use rusqlite::Connection;

use crate::common::{Project, assert_code, edda};

const INIT_MIGRATOR: &str = "0000_init_migrator.sql";

pub fn edda_command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_edda"))
}

pub struct Greenfield {
    project: Project,
}

impl Default for Greenfield {
    fn default() -> Self {
        Self::new()
    }
}

impl Greenfield {
    pub fn new() -> Self {
        let project = Project::new();
        assert_code(&edda(project.path(), &["init"]), 0);
        deploy_init_migrator(&project);
        Self { project }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn run(&self, args: &[&str]) -> Output {
        edda(self.project.path(), args)
    }

    pub fn create(&self, name: &str, flags: &[&str]) -> Output {
        let mut args = vec!["create", name];
        args.extend_from_slice(flags);
        self.run(&args)
    }

    pub fn apply(&self, flags: &[&str]) -> Output {
        let mut args = vec!["apply"];
        args.extend_from_slice(flags);
        self.run(&args)
    }

    pub fn status(&self, flags: &[&str]) -> Output {
        let mut args = vec!["status"];
        args.extend_from_slice(flags);
        self.run(&args)
    }

    pub fn finalize(&self, id: u16) -> Output {
        self.run(&["finalize", &id.to_string()])
    }
}

/// Applies `0000_init_migrator.sql` out of band, the way a deploy would.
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

pub fn step(number: u32, what: &str) {
    println!("step {number}: {what}");
}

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

mod brownfield;
mod failures;
mod greenfield;
