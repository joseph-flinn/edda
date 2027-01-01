// Each integration target exercises a subset of the harness.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Output;

use assert_cmd::Command;
use edda::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
use rusqlite::Connection;
use serde_json::Value;

const CONFIG_FILE: &str = "edda.yaml";
const SQLITE_FILE: &str = "dev.db";
const MIGRATIONS_TABLE: &str = "edda_migrations";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    Migrations,
    TransitionMigrations,
    FinalizationMigrations,
}

impl Folder {
    fn name(self) -> &'static str {
        match self {
            Folder::Migrations => MIGRATIONS_FOLDER,
            Folder::TransitionMigrations => TRANSITION_FOLDER,
            Folder::FinalizationMigrations => FINALIZATION_FOLDER,
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct FolderList {
    pub migrations: Vec<String>,
    pub transition_migrations: Vec<String>,
    pub finalization_migrations: Vec<String>,
}

pub struct Project {
    dir: tempfile::TempDir,
}

impl Default for Project {
    fn default() -> Self {
        Self::new()
    }
}

impl Project {
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("create temp project dir"),
        }
    }

    pub fn with_config(yaml: &str) -> Self {
        let project = Self::new();
        std::fs::write(project.path().join(CONFIG_FILE), yaml).expect("write edda.yaml");
        project
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn sqlite_path(&self) -> PathBuf {
        self.path().join(SQLITE_FILE)
    }

    pub fn write_migration(&self, folder: Folder, file_name: &str, sql: &str) -> PathBuf {
        let dir = self.path().join(folder.name());
        std::fs::create_dir_all(&dir)
            .unwrap_or_else(|err| panic!("create `{}`: {err}", dir.display()));
        let path = dir.join(file_name);
        std::fs::write(&path, sql)
            .unwrap_or_else(|err| panic!("write `{}`: {err}", path.display()));
        path
    }

    pub fn read_paths(&self) -> FolderList {
        FolderList {
            migrations: sorted_file_names(self.path(), Folder::Migrations),
            transition_migrations: sorted_file_names(self.path(), Folder::TransitionMigrations),
            finalization_migrations: sorted_file_names(self.path(), Folder::FinalizationMigrations),
        }
    }

    pub fn table_rows(&self) -> Vec<(String, String, String)> {
        let path = self.sqlite_path();
        let conn = Connection::open(&path)
            .unwrap_or_else(|err| panic!("open sqlite db `{}`: {err}", path.display()));
        let query = format!(
            "SELECT name, is_transition, in_transition_state FROM {MIGRATIONS_TABLE} ORDER BY name"
        );
        let mut stmt = conn.prepare(&query).unwrap_or_else(|err| {
            panic!(
                "query `{query}` failed on `{}`: {err} \
                 (table `{MIGRATIONS_TABLE}` does not exist in this project's database)",
                path.display()
            )
        });
        stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, bool>(1)?.to_string(),
                row.get::<_, bool>(2)?.to_string(),
            ))
        })
        .expect("query edda_migrations")
        .collect::<Result<Vec<_>, _>>()
        .expect("read edda_migrations rows")
    }
}

fn sorted_file_names(root: &Path, folder: Folder) -> Vec<String> {
    let entries = match std::fs::read_dir(root.join(folder.name())) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(err) => panic!("read migrations folder `{}`: {err}", folder.name()),
    };
    let mut names = entries
        .map(|entry| entry.expect("read migrations dir entry"))
        .filter(|entry| entry.path().is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    names.sort();
    names
}

pub fn edda(project_dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_edda"))
        .current_dir(project_dir)
        .args(args)
        // A developer's real D1 token must never reach a test run.
        .env_remove(edda::config::DEFAULT_D1_TOKEN_ENV)
        .env_remove(edda::config::D1_API_BASE_TEST_ENV)
        .output()
        .unwrap_or_else(|err| panic!("`edda {}` failed to start: {err}", args.join(" ")))
}

pub fn assert_code(output: &Output, expected: i32) {
    let actual = output.status.code().unwrap_or_else(|| {
        panic!(
            "`edda` was killed by a signal; stderr: {}",
            stderr_str(output)
        )
    });
    assert_eq!(
        actual,
        expected,
        "unexpected exit code; stderr: {}",
        stderr_str(output)
    );
}

pub fn stdout_json(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&stdout).unwrap_or_else(|err| {
        panic!("stdout is not valid JSON ({err}); stdout: {stdout}");
    })
}

pub fn stderr_str(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
