//! `edda create -f`/`-t` write the base, transition and finalization trio with the
//! naming of Req 23/24 and Design 3.c/3.d/3.h (T404).

mod common;

use std::process::Output;

use common::{Folder, Project, assert_code, edda, stderr_str};
use edda::migration::name::{Kind, MigrationName};

/// A project `edda init` laid out, so the next index is `0001`.
fn initialized() -> Project {
    let project = Project::new();
    assert_code(&edda(project.path(), &["init"]), 0);
    project
}

fn create(project: &Project, args: &[&str]) -> Output {
    let mut argv = vec!["create"];
    argv.extend_from_slice(args);
    edda(project.path(), &argv)
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn both_streams(output: &Output) -> String {
    let (out, err) = (stdout(output), stderr_str(output));
    if err.is_empty() { out } else { out + &err }
}

/// The three folders, as one `(folder, file name)` list.
fn created_files(project: &Project) -> Vec<(Folder, String)> {
    let folders = project.read_paths();
    [
        (Folder::Migrations, folders.migrations),
        (Folder::TransitionMigrations, folders.transition_migrations),
        (
            Folder::FinalizationMigrations,
            folders.finalization_migrations,
        ),
    ]
    .into_iter()
    .flat_map(|(folder, names)| names.into_iter().map(move |name| (folder, name)))
    .collect()
}

mod create_f {
    use super::*;

    /// Criterion 1: base `0001` and its finalization at the next index (Req 24, A14).
    #[test]
    fn writes_finalize_file() {
        let project = initialized();

        let output = create(&project, &["add_users", "-f"]);

        assert_code(&output, 0);
        let folders = project.read_paths();
        assert_eq!(
            folders.migrations,
            ["0000_init_migrator.sql", "0001_add_users.sql"]
        );
        assert_eq!(
            folders.finalization_migrations,
            ["0002_finalize_0001_add_users.sql"]
        );
        assert!(
            folders.transition_migrations.is_empty(),
            "-f alone writes no transition"
        );
    }

    /// Criterion 2: the user is told the finalization migration exists (Design 3.c).
    #[test]
    fn alerts_about_finalization() {
        let project = initialized();

        let output = create(&project, &["add_users", "-f"]);

        assert_code(&output, 0);
        assert!(
            stdout(&output).contains("created finalization migration"),
            "stdout: {}",
            stdout(&output)
        );
    }
}

mod create_t {
    use super::*;

    /// Criterion 3: one run lays out the whole trio (Req 23, 24; A14).
    #[test]
    fn writes_all_three_files() {
        let project = initialized();

        let output = create(&project, &["add_users", "-t", "-f"]);

        assert_code(&output, 0);
        let folders = project.read_paths();
        assert_eq!(
            folders.migrations,
            ["0000_init_migrator.sql", "0001_add_users.sql"]
        );
        assert_eq!(
            folders.transition_migrations,
            ["0002_transition_0001_add_users.sql"]
        );
        assert_eq!(
            folders.finalization_migrations,
            ["0003_finalize_0001_add_users.sql"]
        );
    }

    /// Criterion 4: the transition index is exactly one above the base it names
    /// (Req 14, 23).
    #[test]
    fn transition_index_is_base_plus_one() {
        let project = initialized();

        assert_code(&create(&project, &["add_users", "-t", "-f"]), 0);

        let transition = project
            .read_paths()
            .transition_migrations
            .first()
            .expect("a transition was created")
            .clone();
        let parsed = MigrationName::parse(&transition).expect("transition grammar");

        assert_eq!(parsed.index, 2, "{transition}");
        assert_eq!(parsed.base_index, Some(1), "{transition}");
        assert_eq!(parsed.slug, "add_users");
    }

    /// Criterion 6: both companions are announced (Design 3.d).
    #[test]
    fn alerts_about_both_files() {
        let project = initialized();

        let output = create(&project, &["add_users", "-t", "-f"]);

        assert_code(&output, 0);
        let alerts = stdout(&output);
        assert!(
            alerts.contains("created transition migration")
                && alerts.contains("created finalization migration")
                && alerts.contains("transition migrations must be idempotent"),
            "stdout: {alerts}"
        );
    }

    /// Criterion 7: a transition without `--no-transaction` is reminded about it
    /// (Design 3.h), and passing the flag silences the reminder.
    #[test]
    fn reminds_about_no_transaction_when_absent() {
        let reminded = create(&initialized(), &["add_users", "-t", "-f"]);
        assert_code(&reminded, 0);
        let text = both_streams(&reminded);
        assert!(text.contains("--no-transaction"), "output: {text}");

        let project = initialized();
        let opted_out = create(&project, &["add_users", "-t", "-f", "--no-transaction"]);
        assert_code(&opted_out, 0);
        let text = both_streams(&opted_out);
        assert!(
            !text.contains("--no-transaction"),
            "the reminder is spent once the flag is given: {text}"
        );
    }
}

/// Criterion 5: `-t` alone is a usage error that writes nothing anywhere (Design 3.d).
#[test]
fn create_t_without_f_exits_2() {
    let project = initialized();

    let output = create(&project, &["add_users", "-t"]);

    assert_code(&output, 2);
    let text = both_streams(&output);
    assert!(
        text.contains("--include-finalization-migration"),
        "the message names the flag `-t` needs: {text}"
    );
    let folders = project.read_paths();
    assert_eq!(
        folders.migrations,
        ["0000_init_migrator.sql"],
        "nothing was created"
    );
    assert!(
        folders.transition_migrations.is_empty() && folders.finalization_migrations.is_empty(),
        "nothing was created: {folders:?}"
    );
}

mod create_companions {
    use super::*;

    /// Criterion 8: every created name parses, and each kind sits in its own folder.
    #[test]
    fn all_names_match_grammar() {
        let project = initialized();

        assert_code(&create(&project, &["add_users", "-t", "-f"]), 0);

        let files = created_files(&project);
        assert_eq!(files.len(), 4, "{files:?}");
        for (folder, file_name) in &files {
            let parsed = MigrationName::parse(file_name)
                .unwrap_or_else(|err| panic!("`{file_name}`: {err}"));
            let expected = match folder {
                Folder::Migrations if file_name.ends_with("init_migrator.sql") => Kind::Migrator,
                Folder::Migrations => Kind::Migration,
                Folder::TransitionMigrations => Kind::Transition,
                Folder::FinalizationMigrations => Kind::Finalization,
            };
            assert_eq!(parsed.kind, expected, "`{file_name}` is in `{folder:?}`");
        }
    }

    /// Criterion 9: the 9999 ceiling is decided before anything survives the run
    /// (Req 18, 37).
    #[test]
    fn id_exhausted_writes_nothing() {
        let project = initialized();
        project.write_migration(Folder::Migrations, "9998_x.sql", "SELECT 1;\n");

        let output = create(&project, &["y", "-t", "-f"]);

        assert_code(&output, 6);
        let folders = project.read_paths();
        assert_eq!(folders.migrations, ["0000_init_migrator.sql", "9998_x.sql"]);
        assert!(
            folders.transition_migrations.is_empty() && folders.finalization_migrations.is_empty(),
            "a run that cannot number its transition leaves nothing: {folders:?}"
        );
    }

    /// The all-or-nothing rule of Req 38, for a companion that cannot be written.
    #[test]
    fn a_failed_companion_removes_the_files_of_the_run() {
        let project = initialized();
        // The scan ignores directories, so the transition index stays free while the
        // path it would write is taken.
        project.write_migration(Folder::Migrations, "0001_keep_me.sql", "SELECT 1;\n");
        std::fs::create_dir(
            project
                .path()
                .join("transition_migrations")
                .join("0003_transition_0002_add_users.sql"),
        )
        .expect("create blocking directory");

        let output = create(&project, &["add_users", "-t", "-f"]);

        assert_code(&output, 8);
        let folders = project.read_paths();
        assert_eq!(
            folders.migrations,
            ["0000_init_migrator.sql", "0001_keep_me.sql"]
        );
        assert!(
            folders.finalization_migrations.is_empty() && folders.transition_migrations.is_empty(),
            "the base and any companion written before the failure are gone: {folders:?}"
        );
    }
}
