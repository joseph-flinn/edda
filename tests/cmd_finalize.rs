//! `edda finalize ID` — the six branches of Design 4, one per test (T410;
//! Req 12, 22, 37, 38, 42; A12, A14).
//!
//! Every project is a real project root: an `edda.yaml` and the three folders of
//! Design 1.c. Fixture `F` is `0001_add_users.sql` plus the transition and finalization
//! file of that base index. `finalize` never reads a database, so no test seeds one
//! except the last, which hands the moved files to `apply`.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use assert_cmd::Command;
use common::{Folder, Project, assert_code, edda, stderr_str, stdout_json};
use rusqlite::Connection;

/// Test-only hook (A24): `finalize` stops after the named move so the undo is reachable.
const FAIL_AFTER: &str = "EDDA_TEST_FAIL_AFTER";

const MIGRATIONS: &str = "migrations";
const TRANSITIONS: &str = "transition_migrations";
const FINALIZATIONS: &str = "finalization_migrations";

const BASE: &str = "0001_add_users.sql";
const TRANSITION: &str = "0002_transition_0001_add_users.sql";
const FINALIZATION: &str = "0003_finalize_0001_add_users.sql";

/// The other base index of criterion 6, which `finalize 1` must leave alone.
const OTHER_TRANSITION: &str = "0006_transition_0005_other.sql";
const OTHER_FINALIZATION: &str = "0007_finalize_0005_other.sql";

/// A project root that is configured but holds no migrations at all.
fn project() -> Project {
    let project = Project::with_config(CONFIG);
    for folder in [MIGRATIONS, TRANSITIONS, FINALIZATIONS] {
        fs::create_dir_all(project.path().join(folder)).expect("create a migration folder");
    }

    project
}

const CONFIG: &str = "\
edda: 1
dir: .
migration_table: edda_migrations
database:
  backend: sqlite
  sqlite: { path: dev.db }
";

/// The same project, configured against a database that cannot be opened because its
/// folder does not exist: any connection attempt fails with exit 9.
fn project_without_an_openable_database() -> Project {
    let project = Project::with_config(&CONFIG.replace(
        "sqlite: { path: dev.db }",
        "sqlite: { path: absent/dev.db }",
    ));
    for folder in [MIGRATIONS, TRANSITIONS, FINALIZATIONS] {
        fs::create_dir_all(project.path().join(folder)).expect("create a migration folder");
    }

    project
}

/// Fixture `F`: the base migration and both companions of base index 1.
fn fixture() -> Project {
    let project = project();
    write_base(&project);
    write_transition(&project);
    write_finalization(&project);
    project
}

fn write_base(project: &Project) {
    project.write_migration(Folder::Migrations, BASE, &migration_sql("users"));
}

fn write_transition(project: &Project) {
    project.write_migration(
        Folder::TransitionMigrations,
        TRANSITION,
        &migration_sql("draft"),
    );
}

fn write_finalization(project: &Project) {
    project.write_migration(
        Folder::FinalizationMigrations,
        FINALIZATION,
        &migration_sql("verified"),
    );
}

/// Valid SQLite, so a moved file can be handed to `apply` afterwards.
fn migration_sql(table: &str) -> String {
    format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY);\n")
}

fn path_in(project: &Project, folder: &str, file_name: &str) -> PathBuf {
    project.path().join(folder).join(file_name)
}

fn read(project: &Project, folder: &str, file_name: &str) -> String {
    fs::read_to_string(path_in(project, folder, file_name))
        .unwrap_or_else(|err| panic!("read `{folder}/{file_name}`: {err}"))
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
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
            if path.is_dir() {
                folders.push(path);
            } else {
                files.push(format!(
                    "{} {}",
                    digest(&fs::read(&path).expect("read file")),
                    path.strip_prefix(root).expect("relative path").display(),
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

/// The staging folders of runs that never got to clean up after themselves.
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

/// `edda finalize <id>` with `FAIL_AFTER` set, which [`edda`] cannot express.
fn edda_failing_after(project_dir: &Path, step: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_edda"))
        .current_dir(project_dir)
        .env(FAIL_AFTER, step)
        .args(["finalize", "1"])
        .output()
        .expect("`edda finalize` failed to start")
}

mod finalize {
    use super::*;

    /// Criterion 1: both files move, only the finalization file is renamed, and the
    /// index it takes is `next_id` over `migrations` and `transition_migrations` (A14).
    #[test]
    fn both_files_exist_exits_0() {
        let project = fixture();

        let output = edda(project.path(), &["finalize", "1"]);

        assert_code(&output, 0);
        let list = project.read_paths();
        assert!(list.transition_migrations.is_empty(), "{list:?}");
        assert!(list.finalization_migrations.is_empty(), "{list:?}");
        assert_eq!(
            list.migrations,
            [
                BASE.to_string(),
                TRANSITION.to_string(),
                "0003_finalize_0001_add_users.sql".to_string(),
            ],
            "the transition keeps its name (Design 4.e) and the finalization takes \
             next_id 3 (Design 4.f, A14)"
        );
        assert_eq!(
            read(&project, MIGRATIONS, TRANSITION),
            migration_sql("draft"),
            "the moved transition changed on the way"
        );
        assert_eq!(
            read(&project, MIGRATIONS, "0003_finalize_0001_add_users.sql"),
            migration_sql("verified"),
            "the renamed finalization changed on the way"
        );

        let text = stdout(&output);
        assert!(
            text.contains("finalized migrations/0003_finalize_0001_add_users.sql"),
            "{text}"
        );
        assert!(
            text.contains("finalized migrations/0002_transition_0001_add_users.sql"),
            "{text}"
        );
        assert!(staging_dirs(project.path()).is_empty());
    }

    /// Criterion 2: a transition with no finalization is exit 1, naming the file the user
    /// has to write, and nothing moves (Design 4.c, Req 42).
    #[test]
    fn transition_without_finalization_exits_1() {
        let project = project();
        write_base(&project);
        write_transition(&project);
        let before = snapshot(project.path());

        let output = edda(project.path(), &["finalize", "1"]);

        assert_code(&output, 1);
        let stderr = stderr_str(&output);
        assert!(
            stderr.contains("finalize_0001_add_users"),
            "the missing finalization file is not named: {stderr}"
        );
        assert!(
            stderr.contains(TRANSITION),
            "the transition that has no companion is not named: {stderr}"
        );
        assert_eq!(
            snapshot(project.path()),
            before,
            "a refused run moved a file"
        );
        assert_eq!(project.read_paths().migrations, [BASE.to_string()]);
        assert!(staging_dirs(project.path()).is_empty());
    }

    /// Criterion 3: an index with neither file is a successful no-op (Design 4.d).
    #[test]
    fn neither_exists_exits_0() {
        let project = fixture();
        let before = snapshot(project.path());

        let output = edda(project.path(), &["finalize", "7"]);

        assert_code(&output, 0);
        assert!(
            stdout(&output).contains("nothing to finalize for 7"),
            "{}",
            stdout(&output)
        );
        assert_eq!(snapshot(project.path()), before, "the project changed");
    }

    /// Criterion 4: Design 4.f does not require a transition, so a lone finalization
    /// file moves and is renamed (A14).
    #[test]
    fn finalization_only_is_moved() {
        let project = project();
        write_base(&project);
        write_finalization(&project);

        let output = edda(project.path(), &["finalize", "1"]);

        assert_code(&output, 0);
        let list = project.read_paths();
        assert!(list.finalization_migrations.is_empty(), "{list:?}");
        assert_eq!(
            list.migrations,
            [
                BASE.to_string(),
                "0002_finalize_0001_add_users.sql".to_string(),
            ],
            "next_id over 0001 is 2"
        );
        assert_eq!(
            read(&project, MIGRATIONS, "0002_finalize_0001_add_users.sql"),
            migration_sql("verified")
        );
        assert!(
            stdout(&output).contains("no transition"),
            "the missing transition is not reported: {}",
            stdout(&output)
        );
    }

    /// Criterion 5: an exhausted index space is exit 6 and moves nothing (Req 37).
    #[test]
    fn id_exhausted_moves_nothing() {
        let project = fixture();
        project.write_migration(Folder::Migrations, "9999_last.sql", &migration_sql("last"));
        let before = snapshot(project.path());

        let output = edda(project.path(), &["finalize", "1"]);

        assert_code(&output, 6);
        assert!(
            stderr_str(&output).contains("9999"),
            "the exhausted index space is not explained: {}",
            stderr_str(&output)
        );
        assert_eq!(snapshot(project.path()), before, "a run that moved nothing");
        assert!(path_in(&project, TRANSITIONS, TRANSITION).is_file());
        assert!(path_in(&project, FINALIZATIONS, FINALIZATION).is_file());
        assert!(staging_dirs(project.path()).is_empty());
    }

    /// Criterion 6: only the files of `ID` are touched (Req 22).
    #[test]
    fn moves_only_the_matching_id() {
        let project = fixture();
        project.write_migration(
            Folder::TransitionMigrations,
            OTHER_TRANSITION,
            &migration_sql("other_draft"),
        );
        project.write_migration(
            Folder::FinalizationMigrations,
            OTHER_FINALIZATION,
            &migration_sql("other_verified"),
        );

        let output = edda(project.path(), &["finalize", "1"]);

        assert_code(&output, 0);
        let list = project.read_paths();
        assert_eq!(
            list.transition_migrations,
            [OTHER_TRANSITION.to_string()],
            "the transition of base 0005 moved"
        );
        assert_eq!(
            list.finalization_migrations,
            [OTHER_FINALIZATION.to_string()],
            "the finalization of base 0005 moved"
        );
        assert_eq!(
            list.migrations,
            [
                BASE.to_string(),
                TRANSITION.to_string(),
                // next_id over {0001, 0002, 0006} is 7; the 0005 file that shares the
                // index is still in `finalization_migrations/` and so is not counted.
                "0007_finalize_0001_add_users.sql".to_string(),
            ]
        );
        assert_eq!(
            read(&project, TRANSITIONS, OTHER_TRANSITION),
            migration_sql("other_draft")
        );
    }

    /// Criterion 7: with both files gone the same run is a no-op, not an error.
    #[test]
    fn second_finalize_of_same_id_reports_nothing() {
        let project = fixture();
        assert_code(&edda(project.path(), &["finalize", "1"]), 0);

        let output = edda(project.path(), &["finalize", "1"]);

        assert_code(&output, 0);
        assert!(
            stdout(&output).contains("nothing to finalize for 1"),
            "{}",
            stdout(&output)
        );
        let list = project.read_paths();
        assert!(list.transition_migrations.is_empty());
        assert!(list.finalization_migrations.is_empty());
    }

    /// Criterion 8: a move that fails halfway leaves both originals in place with their
    /// own bytes (Req 38).
    #[test]
    fn move_failure_leaves_originals_in_place() {
        let project = fixture();
        let before = snapshot(project.path());

        let output = edda_failing_after(project.path(), "first-move");

        assert_code(&output, 8);
        assert_eq!(
            snapshot(project.path()),
            before,
            "the undone move left a changed tree"
        );
        assert_eq!(
            read(&project, FINALIZATIONS, FINALIZATION),
            migration_sql("verified"),
            "the undone finalization is not the bytes it started with"
        );
        assert_eq!(project.read_paths().migrations, [BASE.to_string()]);
        assert!(
            staging_dirs(project.path()).is_empty(),
            "a staging folder survived: {:?}",
            staging_dirs(project.path())
        );
    }

    /// Criterion 9: the configured database is never opened, so an unreachable one cannot
    /// fail the run (Req 12; Design 4).
    #[test]
    fn never_touches_the_database() {
        let project = project_without_an_openable_database();
        write_base(&project);
        write_transition(&project);
        write_finalization(&project);

        let output = edda(project.path(), &["finalize", "1"]);

        assert_code(&output, 0);
        assert!(
            !project.path().join("absent").exists(),
            "`finalize` created the folder of its database path"
        );
        assert!(!project.path().join("dev.db").exists());
        assert_eq!(
            project.read_paths().migrations.len(),
            3,
            "both files should have moved"
        );
    }

    /// Criterion 10: a moved transition and a moved finalization are ordinary migrations
    /// of `migrations/`, and the folders still scan (Req 25).
    #[test]
    fn moved_files_parse_and_are_apply_ready() {
        let project = fixture();
        seed_migrations_table(&project);
        assert_code(&edda(project.path(), &["finalize", "1"]), 0);

        let listing = stdout_json(&edda(project.path(), &["list", "--json"]));
        let names = json_names(&listing, "migrations");
        assert!(
            names.contains(&"0002_transition_0001_add_users.sql".to_string())
                && names.contains(&"0003_finalize_0001_add_users.sql".to_string()),
            "{names:?}"
        );
        assert!(json_names(&listing, "transitions").is_empty());
        assert!(json_names(&listing, "finalizations").is_empty());

        let output = edda(project.path(), &["apply", "--dry-run"]);
        assert_code(&output, 0);
        let text = stdout(&output);
        assert!(
            text.contains("0002_transition_0001_add_users.sql")
                && text.contains("0003_finalize_0001_add_users.sql"),
            "the moved files are not both listed: {text}"
        );
        assert!(
            !text.contains("transition 0002_transition_0001_add_users"),
            "a moved transition was listed as a transition: {text}"
        );
    }

    /// The migrations table of `edda init`, without the file: `apply` exits 4 without it,
    /// so criterion 10 needs a database to point at.
    fn seed_migrations_table(project: &Project) {
        let connection = Connection::open(project.sqlite_path()).expect("open the test database");
        connection
            .execute_batch(&edda::db::ddl::create_table_sql("edda_migrations"))
            .expect("create edda_migrations");
    }

    fn json_names(listing: &serde_json::Value, folder: &str) -> Vec<String> {
        listing[folder]
            .as_array()
            .unwrap_or_else(|| panic!("`{folder}` is not an array: {listing}"))
            .iter()
            .map(|entry| entry["name"].as_str().unwrap_or_default().to_string())
            .collect()
    }
}
