//! `edda init` on a brownfield project (T401; Design 1.d, 1.f; Req 10-12, 14; A16).

mod common;

use common::{Folder, Project, assert_code, edda, stderr_str};
use edda::db::{Backend, MigrationRow, sqlite::SqliteBackend};

const MIGRATIONS: Folder = Folder::Migrations;
const TRANSITIONS: Folder = Folder::TransitionMigrations;
const FINALIZATIONS: Folder = Folder::FinalizationMigrations;

fn file_names(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("read `{}`: {err}", dir.display()))
        .map(|entry| {
            let entry = entry.expect("dir entry");
            entry.file_name().to_string_lossy().into_owned()
        })
        .collect()
}

/// The `*_init_migrator.sql` file `init` wrote into `migrations/`.
fn generated(project: &Project) -> String {
    let mut migrators: Vec<String> = file_names(&project.path().join("migrations"))
        .into_iter()
        .filter(|name| name.ends_with("_init_migrator.sql"))
        .collect();
    assert_eq!(
        migrators.len(),
        1,
        "expected one migrator file, got {migrators:?}"
    );

    let path = project
        .path()
        .join("migrations")
        .join(migrators.pop().expect("one migrator"));
    std::fs::read_to_string(path).expect("read the generated migrator")
}

/// The seed statements of the generated file, in the order the file holds them.
fn insert_statements(project: &Project) -> Vec<String> {
    generated(project)
        .lines()
        .filter(|line| line.starts_with("INSERT"))
        .map(str::to_string)
        .collect()
}

fn assert_migrator_named(project: &Project, expected: &str) {
    let names = file_names(&project.path().join("migrations"));
    assert!(
        names.iter().any(|name| name == expected),
        "`{expected}` was not created; migrations/ holds {names:?}"
    );
}

/// Runs every statement of the generated file against a throwaway database and returns
/// the rows the migrations table holds afterwards, oldest name first.
fn apply_generated_file(project: &Project, sql: &str) -> Vec<MigrationRow> {
    let backend = SqliteBackend::create(&project.sqlite_path()).expect("create a temp database");
    backend
        .connection()
        .execute_batch(sql)
        .expect("the generated file is executable SQL");

    backend.applied_rows().expect("read applied rows")
}

fn seed(name: &str, is_transition: bool, in_transition_state: bool) -> MigrationRow {
    MigrationRow::new(name, is_transition, in_transition_state)
}

mod init_brownfield {
    use super::*;

    #[test]
    fn names_file_with_next_id() {
        let project = Project::new();
        project.write_migration(MIGRATIONS, "0001_a.sql", "SELECT 1;\n");
        project.write_migration(MIGRATIONS, "0002_b.sql", "SELECT 2;\n");

        assert_code(&edda(project.path(), &["init"]), 0);

        assert_migrator_named(&project, "0003_init_migrator.sql");
    }

    #[test]
    fn transition_index_counts_toward_next_id() {
        let project = Project::new();
        let seeded: Vec<(std::path::PathBuf, String)> = [
            project.write_migration(MIGRATIONS, "0001_a.sql", "SELECT 1;\n"),
            project.write_migration(TRANSITIONS, "0002_transition_0001_a.sql", "SELECT 2;\n"),
        ]
        .iter()
        .map(|path| {
            let contents = std::fs::read_to_string(path).expect("read a seeded migration");
            (path.clone(), contents)
        })
        .collect();

        assert_code(&edda(project.path(), &["init"]), 0);

        assert_migrator_named(&project, "0003_init_migrator.sql");
        for (path, before) in &seeded {
            let after = std::fs::read_to_string(path)
                .unwrap_or_else(|err| panic!("read `{}`: {err}", path.display()));
            assert_eq!(&after, before, "`{}` was rewritten", path.display());
        }
    }

    #[test]
    fn seeds_existing_migrations() {
        let project = Project::new();
        project.write_migration(MIGRATIONS, "0002_b.sql", "SELECT 2;\n");
        project.write_migration(MIGRATIONS, "0001_a.sql", "SELECT 1;\n");

        assert_code(&edda(project.path(), &["init"]), 0);

        assert_eq!(
            insert_statements(&project),
            [
                "INSERT OR IGNORE INTO edda_migrations (name, is_transition, in_transition_state) VALUES ('0001_a.sql', FALSE, FALSE);",
                "INSERT OR IGNORE INTO edda_migrations (name, is_transition, in_transition_state) VALUES ('0002_b.sql', FALSE, FALSE);",
            ]
        );
    }

    #[test]
    fn seeds_transitions_as_transitions() {
        let project = Project::new();
        project.write_migration(MIGRATIONS, "0001_a.sql", "SELECT 1;\n");
        project.write_migration(TRANSITIONS, "0002_transition_0001_a.sql", "SELECT 2;\n");

        assert_code(&edda(project.path(), &["init"]), 0);

        let text = generated(&project);
        assert!(
            text.contains("VALUES ('0002_transition_0001_a.sql', TRUE, TRUE);"),
            "{text}"
        );
    }

    #[test]
    fn does_not_seed_finalizations() {
        let project = Project::new();
        project.write_migration(MIGRATIONS, "0001_a.sql", "SELECT 1;\n");
        project.write_migration(FINALIZATIONS, "0009_finalize_0001_a.sql", "SELECT 9;\n");

        assert_code(&edda(project.path(), &["init"]), 0);

        let text = generated(&project);
        assert!(
            !text.contains("0009_finalize_0001_a.sql"),
            "a finalization was seeded: {text}"
        );
        assert_migrator_named(&project, "0002_init_migrator.sql");
    }

    #[test]
    fn generated_file_is_executable_sql() {
        let project = Project::new();
        project.write_migration(MIGRATIONS, "0001_a.sql", "SELECT 1;\n");
        project.write_migration(MIGRATIONS, "0002_b.sql", "SELECT 2;\n");
        project.write_migration(TRANSITIONS, "0003_transition_0002_b.sql", "SELECT 3;\n");
        project.write_migration(FINALIZATIONS, "0009_finalize_0002_b.sql", "SELECT 9;\n");

        assert_code(&edda(project.path(), &["init"]), 0);
        let rows = apply_generated_file(&project, &generated(&project));

        assert_eq!(
            rows,
            [
                seed("0001_a.sql", false, false),
                seed("0002_b.sql", false, false),
                seed("0003_transition_0002_b.sql", true, true),
            ]
        );
    }

    #[test]
    fn greenfield_case_unchanged() {
        let project = Project::new();

        assert_code(&edda(project.path(), &["init"]), 0);

        assert_migrator_named(&project, "0000_init_migrator.sql");
        assert_eq!(insert_statements(&project), Vec::<String>::new());
    }

    #[test]
    fn warns_about_standalone_apply() {
        let project = Project::new();
        project.write_migration(MIGRATIONS, "0001_a.sql", "SELECT 1;\n");

        let output = edda(project.path(), &["init"]);

        assert_code(&output, 0);
        let stderr = stderr_str(&output);
        assert!(
            stderr.contains("must be applied by itself"),
            "no standalone warning: {stderr}"
        );
    }

    #[test]
    fn no_warning_without_anything_to_seed() {
        let project = Project::new();

        let output = edda(project.path(), &["init"]);

        assert_code(&output, 0);
        assert_eq!(stderr_str(&output), "");
    }
}
