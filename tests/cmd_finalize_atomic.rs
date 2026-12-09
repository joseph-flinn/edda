//! `edda finalize` when a move does not finish (T410; Req 22, 38; A24).
//!
//! The moves go through a staging folder and `rename`, so a run that stops halfway puts
//! the same bytes back on the original paths: neither file is ever in two folders or in
//! none, and nothing of the run survives it.

mod common;

use std::fs;
use std::path::Path;
use std::process::Output;

use assert_cmd::Command;
use common::{Folder, Project, assert_code, edda, stderr_str};

/// Test-only hook (A24): `finalize` stops after the named move.
const FAIL_AFTER: &str = "EDDA_TEST_FAIL_AFTER";

const MIGRATIONS: &str = "migrations";
const TRANSITIONS: &str = "transition_migrations";
const FINALIZATIONS: &str = "finalization_migrations";

const BASE: &str = "0001_add_users.sql";
const TRANSITION: &str = "0002_transition_0001_add_users.sql";
const FINALIZATION: &str = "0003_finalize_0001_add_users.sql";
const RENAMED_FINALIZATION: &str = "0003_finalize_0001_add_users.sql";

const CONFIG: &str = "\
edda: 1
dir: .
migration_table: edda_migrations
database:
  backend: sqlite
  sqlite: { path: dev.db }
";

/// Fixture `F`: the base migration and both companions of base index 1.
fn fixture() -> Project {
    let project = Project::with_config(CONFIG);
    for folder in [MIGRATIONS, TRANSITIONS, FINALIZATIONS] {
        fs::create_dir_all(project.path().join(folder)).expect("create a migration folder");
    }
    project.write_migration(
        Folder::Migrations,
        BASE,
        "CREATE TABLE users (id INTEGER);\n",
    );
    project.write_migration(
        Folder::TransitionMigrations,
        TRANSITION,
        "CREATE TABLE draft (id INTEGER);\n",
    );
    project.write_migration(
        Folder::FinalizationMigrations,
        FINALIZATION,
        "CREATE TABLE verified (id INTEGER);\n",
    );
    project
}

/// `edda finalize 1` with the test hook set to stop after `step`.
fn edda_failing_after(project_dir: &Path, step: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_edda"))
        .current_dir(project_dir)
        .env(FAIL_AFTER, step)
        .args(["finalize", "1"])
        .output()
        .expect("`edda finalize` failed to start")
}

/// Every file under `root` as `<digest> <path>`, sorted: two equal snapshots are the same
/// tree holding the same bytes.
fn snapshot(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut folders = vec![root.to_path_buf()];

    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap_or_else(|err| panic!("read `{folder:?}`: {err}"))
        {
            let path = entry.expect("dir entry").path();
            let name = path.strip_prefix(root).expect("relative path");

            if path.is_dir() {
                folders.push(path);
            } else {
                files.push(format!(
                    "{} {}",
                    digest(&fs::read(&path).expect("read file")),
                    name.display(),
                ));
            }
        }
    }

    files.sort();
    files
}

/// FNV-1a, so a snapshot compares without holding the contents in memory.
fn digest(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }

    format!("{hash:016x}")
}

fn staging_dirs(root: &Path) -> Vec<String> {
    fs::read_dir(root)
        .expect("read project root")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.starts_with(".edda-finalize"))
        .collect()
}

fn bytes(project: &Project, folder: &str, file_name: &str) -> Vec<u8> {
    fs::read(project.path().join(folder).join(file_name)).unwrap_or_else(|err| {
        panic!("read `{folder}/{file_name}`: {err}");
    })
}

fn exists(project: &Project, folder: &str, file_name: &str) -> bool {
    project.path().join(folder).join(file_name).exists()
}

#[test]
fn a_failure_after_the_first_move_returns_the_finalization_file() {
    let project = fixture();
    let before = snapshot(project.path());

    let output = edda_failing_after(project.path(), "first-move");

    assert_code(&output, 8);
    assert!(
        stderr_str(&output).contains("first-move"),
        "the hook is not named: {}",
        stderr_str(&output)
    );
    assert_eq!(snapshot(project.path()), before);
    assert!(
        !exists(&project, MIGRATIONS, RENAMED_FINALIZATION),
        "the renamed finalization survived the undo"
    );
    assert!(staging_dirs(project.path()).is_empty());
}

#[test]
fn a_failure_after_the_second_move_returns_both_files() {
    let project = fixture();
    let before = snapshot(project.path());

    let output = edda_failing_after(project.path(), "second-move");

    assert_code(&output, 8);
    assert_eq!(
        snapshot(project.path()),
        before,
        "the undo of two moves left a changed tree"
    );
    assert_eq!(
        bytes(&project, TRANSITIONS, TRANSITION),
        b"CREATE TABLE draft (id INTEGER);\n",
        "the undone transition is not the bytes it started with"
    );
    assert_eq!(
        bytes(&project, FINALIZATIONS, FINALIZATION),
        b"CREATE TABLE verified (id INTEGER);\n",
        "the undone finalization is not the bytes it started with"
    );
    assert_eq!(project.read_paths().migrations, [BASE.to_string()]);
    assert!(staging_dirs(project.path()).is_empty());
}

#[test]
fn a_run_undone_halfway_can_be_retried() {
    let project = fixture();
    assert_code(&edda_failing_after(project.path(), "second-move"), 8);

    assert_code(&edda(project.path(), &["finalize", "1"]), 0);

    let list = project.read_paths();
    assert!(list.transition_migrations.is_empty());
    assert!(list.finalization_migrations.is_empty());
    assert_eq!(
        list.migrations,
        [
            BASE.to_string(),
            TRANSITION.to_string(),
            RENAMED_FINALIZATION.to_string(),
        ]
    );
}

#[test]
fn a_hook_that_names_no_move_changes_nothing() {
    let project = fixture();

    let output = edda_failing_after(project.path(), "folders");

    // `folders` is a step of `init`, not of `finalize`: an unmatched hook is inert (A24).
    assert_code(&output, 0);
    assert!(project.read_paths().transition_migrations.is_empty());
    assert!(staging_dirs(project.path()).is_empty());
}

#[test]
fn both_moves_land_in_migrations_and_nothing_else_is_written() {
    let project = fixture();
    let before = snapshot(project.path());
    let moved_bytes = (
        bytes(&project, TRANSITIONS, TRANSITION),
        bytes(&project, FINALIZATIONS, FINALIZATION),
    );

    assert_code(&edda(project.path(), &["finalize", "1"]), 0);

    let after = snapshot(project.path());
    let only_the_four_files: Vec<&str> = after
        .iter()
        .map(String::as_str)
        .filter_map(|entry| entry.split(' ').nth(1))
        .collect();
    assert_eq!(
        sorted(&only_the_four_files),
        [
            "edda.yaml",
            "migrations/0001_add_users.sql",
            "migrations/0002_transition_0001_add_users.sql",
            "migrations/0003_finalize_0001_add_users.sql",
        ],
        "the run wrote or left something unexpected (it started from {:?})",
        sorted(
            &before
                .iter()
                .map(String::as_str)
                .filter_map(|entry| entry.split(' ').nth(1))
                .collect::<Vec<_>>()
        )
    );
    assert_eq!(bytes(&project, MIGRATIONS, TRANSITION), moved_bytes.0);
    assert_eq!(
        bytes(&project, MIGRATIONS, RENAMED_FINALIZATION),
        moved_bytes.1
    );
}

fn sorted(values: &[&str]) -> Vec<String> {
    let mut values: Vec<String> = values.iter().map(|value| (*value).to_string()).collect();
    values.sort();
    values
}

/// The paths of a run that fails at the second move, as the user would see them: no
/// file of the project is left behind in a folder it did not start in.
#[test]
fn an_undone_run_leaves_every_file_in_its_own_folder() {
    let project = fixture();

    assert_code(&edda_failing_after(project.path(), "second-move"), 8);

    let list = project.read_paths();
    assert_eq!(list.migrations, [BASE.to_string()]);
    assert_eq!(list.transition_migrations, [TRANSITION.to_string()]);
    assert_eq!(list.finalization_migrations, [FINALIZATION.to_string()]);
}
