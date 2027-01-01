//! `edda create` writes one indexed, backend-templated migration (T403; Design 3.a,
//! 3.b, 3.e, Req 18, 20, 21, A18).

mod common;

use common::{Folder, Project, assert_code, edda, stderr_str, stdout_json};
use edda::config::Config;
use edda::migration::header::Header;
use edda::migration::name::{Kind, MigrationName};
use predicates::Predicate;

const MIGRATIONS: &str = "migrations";

/// A project `edda init` laid out: `edda.yaml`, the three folders and
/// `migrations/0000_init_migrator.sql`, so the next index is `0001`.
fn initialized() -> Project {
    let project = Project::new();
    assert_code(&edda(project.path(), &["init"]), 0);
    project
}

fn create(project: &Project, args: &[&str]) -> std::process::Output {
    let mut argv = vec!["create"];
    argv.extend_from_slice(args);
    edda(project.path(), &argv)
}

fn read(project: &Project, relative: &str) -> String {
    std::fs::read_to_string(project.path().join(relative))
        .unwrap_or_else(|err| panic!("read `{relative}`: {err}"))
}

/// Criterion 2: the header line and the blank line that ends the comment block.
fn assert_header(text: &str, index: &str) {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default().to_string();
    let pattern = format!(
        r"^-- Migration number: {index} {{8}}\d{{4}}-\d{{2}}-\d{{2}}T\d{{2}}:\d{{2}}:\d{{2}}Z$"
    );
    let matches = predicates::str::is_match(&pattern).expect("header regex");

    assert!(
        matches.eval(&first),
        "header line `{first}` does not match {pattern}"
    );
    assert_eq!(lines.next(), Some(""), "line 2 is blank by default");
}

/// Criterion 1.
#[test]
fn creates_numbered_file_in_migrations() {
    let project = initialized();

    let output = create(&project, &["add_users"]);

    assert_code(&output, 0);
    assert!(
        project
            .path()
            .join("migrations/0001_add_users.sql")
            .is_file(),
        "next_id is 1 because `0000_init_migrator.sql` is counted; stderr: {}",
        stderr_str(&output)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "created migrations/0001_add_users.sql\n"
    );
}

/// Criteria 2 and 11: the header grammar, and SQLite as the default template
/// (Design 3.b).
#[test]
fn header_format_and_sqlite_is_the_default() {
    let project = initialized();

    assert_code(&create(&project, &["add_users"]), 0);

    let text = read(&project, "migrations/0001_add_users.sql");
    assert_header(&text, "0001");
    assert!(text.contains("SQLite migration"), "{text}");
    let header = Header::parse(&text, "0001_add_users.sql").expect("header parses");
    assert_eq!(header.migration_number, Some(1));
    assert!(!header.no_transaction());
}

/// Criterion 3.
#[test]
fn increments_past_existing_index() {
    let project = initialized();
    for name in ["0001_a.sql", "0002_b.sql"] {
        project.write_migration(Folder::Migrations, name, "SELECT 1;\n");
    }

    assert_code(&create(&project, &["c"]), 0);

    assert_eq!(
        project.read_paths().migrations,
        [
            "0000_init_migrator.sql",
            "0001_a.sql",
            "0002_b.sql",
            "0003_c.sql"
        ]
    );
}

/// Criteria 5 and A18: `-d postgres` overrides the file, is refused, and nothing is
/// written. The resolution the refusal rests on is asserted in
/// `commands::create::tests::a_d_override_resolves_before_the_backend_is_refused`.
///
/// The refusal text is A18's `backend unsupported`, which the orchestrator-owned
/// dispatcher prints before `create` runs; `template::migration_sql`'s own refusal says
/// `is not supported yet` (asserted in `src/template.rs` and `src/commands/create.rs`).
#[test]
fn d_postgres_refuses_and_writes_nothing() {
    let project = initialized();

    let output = create(&project, &["add_users", "-d", "postgres"]);

    assert_code(&output, 9);
    let stderr = stderr_str(&output);
    assert!(stderr.contains("postgres"), "{stderr}");
    assert!(stderr.contains("backend"), "{stderr}");
    assert!(is_backend_refusal(&stderr), "{stderr}");
    assert_eq!(project.read_paths().migrations, ["0000_init_migrator.sql"]);
}

/// A backend refusal, either wording: the dispatcher's (A18) or the template's.
fn is_backend_refusal(stderr: &str) -> bool {
    stderr.contains("not supported") || stderr.contains("unsupported")
}

/// T705 criterion 1: D1 speaks SQLite, so `-d d1` writes a file like `-d sqlite` does.
#[test]
fn create_d1_writes_file() {
    let project = initialized();

    let output = create(&project, &["add_users", "-d", "d1"]);

    assert_code(&output, 0);
    let text = read(&project, "migrations/0001_add_users.sql");
    assert_header(&text, "0001");
    assert!(
        text.lines()
            .any(|line| line == "-- D1 migration: add_users"),
        "{text}"
    );
}

/// T705 criterion 2.
#[test]
fn create_d1_header_parses() {
    let project = initialized();
    assert_code(
        &create(&project, &["add_users", "-d", "d1", "--no-transaction"]),
        0,
    );

    let text = read(&project, "migrations/0001_add_users.sql");
    let header = Header::parse(&text, "0001_add_users.sql").expect("header parses");
    assert!(header.no_transaction());
}

/// T705 criterion 3.
#[test]
fn create_d1_companions() {
    let project = initialized();

    assert_code(&create(&project, &["add_users", "-d", "d1", "-f", "-t"]), 0);

    let paths = project.read_paths();
    assert_eq!(paths.migrations.len(), 2, "{paths:?}");
    assert_eq!(paths.transition_migrations.len(), 1, "{paths:?}");
    assert_eq!(paths.finalization_migrations.len(), 1, "{paths:?}");
}

/// Criterion 7 (Req 33, Design 3.i).
#[test]
fn missing_folders_exit_4() {
    let project = Project::new();
    let yaml = Config::default_for_dir(project.path()).to_yaml_string();
    std::fs::write(project.path().join("edda.yaml"), yaml).expect("write edda.yaml");

    let output = create(&project, &["add_users"]);

    assert_code(&output, 4);
    let stderr = stderr_str(&output);
    assert!(stderr.contains("edda init"), "{stderr}");
    assert!(!project.path().join(MIGRATIONS).exists());
}

/// Criterion 8.
#[test]
fn invalid_name_exit_2() {
    let project = initialized();

    let output = create(&project, &["Add Users"]);

    assert_code(&output, 2);
    assert!(stderr_str(&output).contains("Add Users"));
    assert_eq!(project.read_paths().migrations, ["0000_init_migrator.sql"]);
}

/// Criterion 9 (Req 37).
#[test]
fn id_exhausted_exit_6_no_file() {
    let project = initialized();
    project.write_migration(Folder::Migrations, "9999_x.sql", "SELECT 1;\n");

    let output = create(&project, &["last_one"]);

    assert_code(&output, 6);
    assert_eq!(
        project.read_paths().migrations,
        ["0000_init_migrator.sql", "9999_x.sql"]
    );
}

/// Criterion 10 (Req 21): every name `create` writes is one the grammar owns.
#[test]
fn file_names_parse_with_our_grammar() {
    let project = initialized();

    for name in ["add_users", "c", "add_users", "t1"] {
        assert_code(&create(&project, &[name]), 0);
    }

    let created = project.read_paths().migrations;
    assert_eq!(
        created,
        [
            "0000_init_migrator.sql",
            "0001_add_users.sql",
            "0002_c.sql",
            "0003_add_users.sql",
            "0004_t1.sql",
        ]
    );

    for file_name in &created[1..] {
        let parsed =
            MigrationName::parse(file_name).unwrap_or_else(|err| panic!("`{file_name}`: {err}"));
        assert_eq!(parsed.kind, Kind::Migration, "{file_name}");
        assert!(parsed.file_name() == *file_name, "{parsed} != {file_name}");
    }
}

/// A21: `--json` reports the created path instead of the human line.
#[test]
fn json_names_the_created_file() {
    let project = initialized();

    let output = create(&project, &["add_users", "--json"]);

    assert_code(&output, 0);
    assert_eq!(
        stdout_json(&output)["created"][0],
        serde_json::json!("migrations/0001_add_users.sql")
    );
}

/// Refuse-to-overwrite is an `E_IO` failure naming the path (Req 38).
#[test]
fn an_occupied_path_exits_8() {
    let project = initialized();
    // The scan ignores directories, so index 1 is free while the path is taken.
    std::fs::create_dir(project.path().join(MIGRATIONS).join("0001_add_users.sql"))
        .expect("create blocking directory");

    let output = create(&project, &["add_users"]);

    assert_code(&output, 8);
    assert!(
        stderr_str(&output).contains("migrations/0001_add_users.sql"),
        "{}",
        stderr_str(&output)
    );
}
