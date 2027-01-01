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

/// T707: a D1 project whose migrations wrangler applied.
const D1_YAML: &str =
    "edda: 1\ndatabase: { backend: d1, d1: { account_id: acct, database_name: app } }\n";

fn wrangler_project() -> Project {
    let project = Project::with_config(D1_YAML);
    project.write_migration(MIGRATIONS, "0000_a.sql", "CREATE TABLE a (x);\n");
    project.write_migration(MIGRATIONS, "0001_b.sql", "CREATE TABLE b (x);\n");
    project
}

#[test]
fn import_replaces_plain_seed_rows() {
    let project = wrangler_project();

    let output = edda(project.path(), &["init", "--import-wrangler"]);

    assert_code(&output, 0);
    let sql = generated(&project);
    assert_eq!(sql.matches("INSERT OR IGNORE").count(), 1, "{sql}");
    assert!(sql.contains("FROM d1_migrations"), "{sql}");
    assert!(!sql.contains("VALUES ('0000_a.sql'"), "{sql}");
    assert!(!sql.contains("VALUES ('0001_b.sql'"), "{sql}");
    assert!(stderr_str(&output).contains("wrangler d1 migrations apply"));
}

#[test]
fn import_custom_table() {
    let project = wrangler_project();

    assert_code(
        &edda(project.path(), &["init", "--import-wrangler=my_migrations"]),
        0,
    );

    assert!(generated(&project).contains("FROM my_migrations"));
}

#[test]
fn import_only_applied() {
    let project = wrangler_project();
    project.write_migration(MIGRATIONS, "0002_c.sql", "CREATE TABLE c (x);\n");
    assert_code(&edda(project.path(), &["init", "--import-wrangler"]), 0);

    let db_path = project.path().join("wrangler.db");
    let db = SqliteBackend::create(&db_path).expect("create the database");
    db.connection()
        .execute_batch(
            "CREATE TABLE d1_migrations (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT UNIQUE);
             INSERT INTO d1_migrations (name) VALUES ('0000_a.sql'), ('0001_B.SQL');",
        )
        .unwrap();
    db.connection()
        .execute_batch(&generated(&project))
        .expect("apply the migrator");

    let rows = db.applied_rows().unwrap();
    assert_eq!(
        rows,
        vec![
            MigrationRow::new("0000_a.sql", false, false),
            MigrationRow::new("0001_b.sql", false, false),
        ]
    );

    let config = edda::config::Config::load(&project.path().join("edda.yaml")).unwrap();
    let inventory = edda::migration::scan::Inventory::scan(project.path(), &config).unwrap();
    let plan = edda::plan::Plan::build(&inventory, &rows).unwrap();
    let pending: Vec<&str> = plan.migrations.iter().map(|m| m.name.as_str()).collect();
    assert!(pending.contains(&"0002_c.sql"), "{pending:?}");
    assert!(
        !pending.contains(&"0000_a.sql") && !pending.contains(&"0001_b.sql"),
        "{pending:?}"
    );
}

#[test]
fn import_still_seeds_transitions() {
    let project = wrangler_project();
    project.write_migration(TRANSITIONS, "0002_transition_0001_b.sql", "SELECT 1;\n");

    assert_code(&edda(project.path(), &["init", "--import-wrangler"]), 0);

    assert!(
        generated(&project).contains("VALUES ('0002_transition_0001_b.sql', TRUE, TRUE)"),
        "{}",
        generated(&project)
    );
}

#[test]
fn import_needs_d1() {
    let project = Project::new();

    let output = edda(project.path(), &["init", "--import-wrangler"]);

    assert_code(&output, 3);
    assert!(stderr_str(&output).contains("database.backend"));
    assert!(!project.path().join("migrations").exists());
}

#[test]
fn import_bad_table_is_usage_error() {
    let project = wrangler_project();

    assert_code(
        &edda(project.path(), &["init", "--import-wrangler=x;drop"]),
        2,
    );
}

#[test]
fn init_opens_no_connection() {
    let project = wrangler_project();

    // The harness runs with the D1 token env var removed, so a connect would exit 9.
    assert_code(&edda(project.path(), &["init", "--import-wrangler"]), 0);
}
