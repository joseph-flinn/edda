//! `edda init` failure matrix (T402; Design 1.g; Req 29, 32, 37, 38; A20, A24).
//!
//! Every row asserts the exit code *and* that the project holds exactly what it held
//! before: no half-created folder tree, no stray `edda.yaml`, no partial migrator.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;

use assert_cmd::Command;
use common::{Folder, Project, assert_code, edda, stderr_str};

const MIGRATIONS: &str = "migrations";
const TRANSITIONS: &str = "transition_migrations";
const FINALIZATIONS: &str = "finalization_migrations";
const CONFIG_FILE: &str = "edda.yaml";
const DATABASE: &str = "dev.db";
/// Test-only hook (A24): `init` stops after the named step so a rollback is reachable.
const FAIL_AFTER: &str = "EDDA_TEST_FAIL_AFTER";

/// Every path below `root`, sorted, each file carrying the digest of its bytes. Two equal
/// snapshots mean the same tree holding the same contents.
fn snapshot(root: &Path) -> Vec<String> {
    let mut entries = Vec::new();
    walk(root, root, &mut entries);
    entries.sort();
    entries
}

fn walk(root: &Path, dir: &Path, entries: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|err| panic!("read `{}`: {err}", dir.display())) {
        let path = entry.expect("dir entry").path();
        let name = path
            .strip_prefix(root)
            .expect("relative path")
            .display()
            .to_string();

        if path.is_dir() {
            entries.push(format!("{name}/"));
            walk(root, &path, entries);
        } else {
            entries.push(format!(
                "{} {}",
                digest(&fs::read(&path).expect("read file")),
                name
            ));
        }
    }
}

/// FNV-1a, so a snapshot compares without holding the file contents in memory.
fn digest(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Nothing `init` could have written is on disk: no folders, no files, no database.
fn assert_no_layout(root: &Path) {
    for path in [
        MIGRATIONS,
        TRANSITIONS,
        FINALIZATIONS,
        CONFIG_FILE,
        DATABASE,
    ] {
        assert!(
            !root.join(path).exists(),
            "`{path}` survived a failing `init`"
        );
    }
    assert!(
        staging_dirs(root).is_empty(),
        "staging folders survived: {:?}",
        staging_dirs(root)
    );
}

fn staging_dirs(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };

    entries
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.starts_with(".edda-init"))
        .collect()
}

fn assert_unchanged(root: &Path, before: &[String]) {
    assert_eq!(snapshot(root), before, "the project tree changed");
}

/// `edda <args>` with `FAIL_AFTER` set, which [`edda`] cannot express.
fn edda_failing_after(project_dir: &Path, step: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_edda"))
        .current_dir(project_dir)
        .env(FAIL_AFTER, step)
        .arg("init")
        .output()
        .unwrap_or_else(|err| panic!("`edda init` failed to start: {err}"))
}

/// Makes a project dir unwritable and puts the mode back on the way out, so a panicking
/// assertion cannot leave the temp dir undeletable.
struct Unwritable {
    dir: PathBuf,
    mode: u32,
}

impl Unwritable {
    fn new(dir: &Path) -> Unwritable {
        let mode = fs::metadata(dir)
            .expect("project metadata")
            .permissions()
            .mode();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o555))
            .unwrap_or_else(|err| panic!("chmod 0555 `{}`: {err}", dir.display()));
        Unwritable {
            dir: dir.to_path_buf(),
            mode,
        }
    }
}

impl Drop for Unwritable {
    fn drop(&mut self) {
        fs::set_permissions(&self.dir, fs::Permissions::from_mode(self.mode))
            .unwrap_or_else(|err| panic!("restore `{}`: {err}", self.dir.display()));
    }
}

#[test]
fn already_initialized_exits_4_and_writes_nothing() {
    let project = Project::new();
    project.write_migration(Folder::Migrations, "0000_init_migrator.sql", "SELECT 1;\n");
    let before = snapshot(project.path());

    let output = edda(project.path(), &["init"]);

    assert_code(&output, 4);
    let stderr = stderr_str(&output);
    assert!(
        stderr.contains("0000_init_migrator.sql"),
        "the held migrator is not named: {stderr}"
    );
    assert!(
        stderr.contains("migrations already initialized"),
        "{stderr}"
    );
    assert!(
        stderr.contains("nothing to do; edda init may only be run once"),
        "the hint is missing: {stderr}"
    );
    assert_unchanged(project.path(), &before);
    assert!(!project.path().join(TRANSITIONS).exists());
    assert!(!project.path().join(FINALIZATIONS).exists());
    assert!(!project.path().join(CONFIG_FILE).exists());
    assert!(!project.path().join(DATABASE).exists());
}

#[test]
fn already_initialized_with_high_index_exits_4() {
    let project = Project::new();
    project.write_migration(Folder::Migrations, "0123_init_migrator.sql", "SELECT 1;\n");
    let before = snapshot(project.path());

    assert_code(&edda(project.path(), &["init"]), 4);

    assert_unchanged(project.path(), &before);
    assert!(!project.path().join(TRANSITIONS).exists());
    assert!(!project.path().join(CONFIG_FILE).exists());
    assert!(!project.path().join(DATABASE).exists());
}

#[test]
fn id_space_exhausted_exits_6_and_writes_nothing() {
    let project = Project::new();
    project.write_migration(Folder::Migrations, "9999_big.sql", "SELECT 1;\n");
    let before = snapshot(project.path());

    let output = edda(project.path(), &["init"]);

    assert_code(&output, 6);
    assert!(
        stderr_str(&output).contains("9999"),
        "the exhausted id space is not explained: {}",
        stderr_str(&output)
    );
    assert!(
        !project.path().join(TRANSITIONS).exists(),
        "`transition_migrations/` was created"
    );
    assert!(
        !project.path().join(FINALIZATIONS).exists(),
        "`finalization_migrations/` was created"
    );
    assert!(
        !project
            .path()
            .join(MIGRATIONS)
            .join("10000_init_migrator.sql")
            .exists(),
        "a migrator above the id space was written"
    );
    assert!(
        !project.path().join(CONFIG_FILE).exists(),
        "edda.yaml was written"
    );
    assert_unchanged(project.path(), &before);
}

#[test]
fn unwritable_root_exits_8() {
    let project = Project::new();
    let before = snapshot(project.path());
    let unwritable = Unwritable::new(project.path());

    let output = edda(project.path(), &["init"]);
    let stderr = stderr_str(&output);

    drop(unwritable);

    assert_code(&output, 8);
    assert!(
        stderr.contains(&project.path().display().to_string()),
        "the project path is not named: {stderr}"
    );
    assert_no_layout(project.path());
    assert_unchanged(project.path(), &before);
}

#[test]
fn invalid_edda_yaml_exits_3() {
    let project = Project::with_config("edda: 9\n");
    let before = snapshot(project.path());

    assert_code(&edda(project.path(), &["init"]), 3);

    assert_eq!(
        fs::read_to_string(project.path().join(CONFIG_FILE)).expect("read edda.yaml"),
        "edda: 9\n",
        "an invalid config was repaired instead of reported"
    );
    assert_unchanged(project.path(), &before);
    assert!(!project.path().join(MIGRATIONS).exists());
    assert!(!project.path().join(TRANSITIONS).exists());
    assert!(!project.path().join(DATABASE).exists());
}

#[test]
fn usage_error_exits_2_before_config() {
    let project = Project::new();

    assert_code(&edda(project.path(), &["init", "--bogus"]), 2);

    assert_eq!(
        snapshot(project.path()),
        Vec::<String>::new(),
        "`init` wrote"
    );

    // A config that would exit 3 is never read when the command line is wrong (Req 29).
    let broken = Project::with_config("edda: 9\n");
    let output = edda(broken.path(), &["init", "--bogus"]);
    assert_code(&output, 2);
    assert!(!stderr_str(&output).contains("edda.yaml"));
}

#[test]
fn failure_after_partial_progress_leaves_nothing_on_disk() {
    for step in ["folders", "yaml", "sql"] {
        let project = Project::new();
        let before = snapshot(project.path());

        let output = edda_failing_after(project.path(), step);
        let stderr = stderr_str(&output);

        assert_code(&output, 8);
        assert!(
            stderr.contains(step),
            "`{step}` is not named in the failure: {stderr}"
        );
        assert_no_layout(project.path());
        assert_unchanged(project.path(), &before);
    }
}

#[test]
fn init_is_repeatable_after_success() {
    let project = Project::new();
    assert_code(&edda(project.path(), &["init"]), 0);
    let after_init = snapshot(project.path());
    assert!(
        after_init.contains(&format!("{MIGRATIONS}/")),
        "the first `init` wrote nothing: {after_init:?}"
    );

    let output = edda(project.path(), &["init"]);

    assert_code(&output, 4);
    assert!(
        stderr_str(&output).contains("0000_init_migrator.sql"),
        "{}",
        stderr_str(&output)
    );
    assert_unchanged(project.path(), &after_init);
    assert!(
        !project.path().join(DATABASE).exists(),
        "`init` touched a database"
    );
}

#[test]
fn a_second_init_after_a_failure_still_works() {
    let project = Project::new();
    assert_code(&edda_failing_after(project.path(), "sql"), 8);
    assert_no_layout(project.path());

    assert_code(&edda(project.path(), &["init"]), 0);

    assert!(
        project
            .path()
            .join(MIGRATIONS)
            .join("0000_init_migrator.sql")
            .is_file(),
        "the layout is not complete after the retry"
    );
    assert!(staging_dirs(project.path()).is_empty());
}
