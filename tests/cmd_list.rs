//! `edda list` across the three folders (T411; Design 5.a-5.c, Req 21).

mod common;

use common::{Folder, Project, assert_code, edda, stderr_str, stdout_json};
use edda::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
use serde_json::json;

const CONFIG: &str = "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: ./dev.db } }\n";
const SQL: &str = "SELECT 1;\n";

/// A project with `edda.yaml` and the three folders, holding no migrations.
fn initialized() -> Project {
    with_folders(Project::with_config(CONFIG))
}

/// Creates the three migration folders, which is all an initialized layout is.
fn with_folders(project: Project) -> Project {
    for folder in [MIGRATIONS_FOLDER, TRANSITION_FOLDER, FINALIZATION_FOLDER] {
        std::fs::create_dir_all(project.path().join(folder)).expect("create migrations folder");
    }

    project
}

/// One file in every folder.
fn one_per_folder() -> Project {
    let project = initialized();
    project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);
    project.write_migration(
        Folder::TransitionMigrations,
        "0002_transition_0001_add_users.sql",
        SQL,
    );
    project.write_migration(
        Folder::FinalizationMigrations,
        "0003_finalize_0001_add_users.sql",
        SQL,
    );

    project
}

/// The data rows of the ASCII table, i.e. everything below the header and `-` rule.
fn data_rows(output: &std::process::Output) -> Vec<Vec<String>> {
    stdout_lines(output)
        .into_iter()
        .skip(2)
        .map(|line| line.split_whitespace().map(String::from).collect())
        .collect()
}

fn stdout_lines(output: &std::process::Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(String::from)
        .collect()
}

#[test]
fn empty_project_exits_0() {
    let project = initialized();
    let output = edda(project.path(), &["list"]);

    assert_code(&output, 0);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("no migrations found"),
        "empty project said: {stdout}"
    );
    assert_eq!(
        stdout_lines(&output).first().map(String::as_str),
        Some("FOLDER  INDEX  NAME  KIND")
    );
}

#[test]
fn table_lists_all_three_folders() {
    let project = one_per_folder();
    let rows = data_rows(&edda(project.path(), &["list"]));

    let folders: Vec<&str> = rows.iter().map(|row| row[0].as_str()).collect();
    assert_eq!(
        folders,
        [MIGRATIONS_FOLDER, TRANSITION_FOLDER, FINALIZATION_FOLDER],
        "rows: {rows:?}"
    );
    assert_eq!(rows[1][3], "transition");
    assert_eq!(rows[2][3], "finalization");
}

#[test]
fn table_is_sorted_by_index_within_folder() {
    let project = initialized();
    for (folder, name) in [
        (Folder::Migrations, "0007_seventh.sql"),
        (Folder::Migrations, "0002_second.sql"),
        (Folder::Migrations, "0004_fourth.sql"),
    ] {
        project.write_migration(folder, name, SQL);
    }

    let rows = data_rows(&edda(project.path(), &["list"]));
    let indexes: Vec<&str> = rows.iter().map(|row| row[1].as_str()).collect();
    assert_eq!(indexes, ["0002", "0004", "0007"]);
}

#[test]
fn json_matches_spec_shape() {
    let project = one_per_folder();
    let output = edda(project.path(), &["list", "--json"]);

    assert_code(&output, 0);
    let value = stdout_json(&output);

    let mut keys: Vec<&String> = value.as_object().expect("object").keys().collect();
    keys.sort();
    assert_eq!(keys, ["finalizations", "migrations", "ok", "transitions"]);
    for folder in ["migrations", "transitions", "finalizations"] {
        for entry in value[folder].as_array().expect("array") {
            let mut fields: Vec<&String> = entry.as_object().expect("entry").keys().collect();
            fields.sort();
            assert_eq!(fields, ["index", "kind", "name"]);
        }
    }

    assert_eq!(
        value,
        json!({
            "ok": true,
            "migrations": [{"index": 1, "name": "0001_add_users.sql", "kind": "migration"}],
            "transitions": [{
                "index": 2, "name": "0002_transition_0001_add_users.sql", "kind": "transition"
            }],
            "finalizations": [{
                "index": 3, "name": "0003_finalize_0001_add_users.sql", "kind": "finalization"
            }],
        })
    );
}

#[test]
fn json_empty_project_has_three_empty_arrays() {
    let project = initialized();
    let output = edda(project.path(), &["list", "--json"]);

    assert_code(&output, 0);
    assert_eq!(
        stdout_json(&output),
        json!({"ok": true, "migrations": [], "transitions": [], "finalizations": []})
    );
}

#[test]
fn never_opens_the_database() {
    // A `sqlite.path` no connection can reach: `apply` exits 9 here (Req 39), and
    // `list` still reports the folders, because it never connects (Design 5.c).
    let project = with_folders(Project::with_config(
        "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: ./absent/dir/dev.db } }\n",
    ));
    project.write_migration(Folder::Migrations, "0001_add_users.sql", SQL);

    let output = edda(project.path(), &["list"]);

    assert_code(&output, 0);
    assert_eq!(
        data_rows(&output),
        vec![vec![
            "migrations".to_string(),
            "0001".to_string(),
            "0001_add_users.sql".to_string(),
            "migration".to_string()
        ]]
    );
    assert!(!project.path().join("absent").exists(), "list created a db");
}

#[test]
fn bad_config_exits_3() {
    let project = Project::with_config("edda: 2\n");
    let output = edda(project.path(), &["list"]);

    assert_code(&output, 3);
    assert!(
        stderr_str(&output).contains("schema version"),
        "stderr: {}",
        stderr_str(&output)
    );
}

#[test]
fn usage_error_exits_2() {
    let project = initialized();
    let output = edda(project.path(), &["list", "--bogus"]);

    assert_code(&output, 2);
}

#[test]
fn missing_folders_exit_4() {
    let project = Project::with_config(CONFIG);
    let output = edda(project.path(), &["list"]);

    assert_code(&output, 4);
    assert!(
        stderr_str(&output).contains(MIGRATIONS_FOLDER),
        "stderr: {}",
        stderr_str(&output)
    );
}

#[test]
fn non_sql_file_exits_8() {
    let project = initialized();
    let stray = project.path().join(MIGRATIONS_FOLDER).join("notes.md");
    std::fs::write(&stray, "not a migration").expect("write notes.md");

    let output = edda(project.path(), &["list"]);

    assert_code(&output, 8);
    assert!(
        stderr_str(&output).contains("notes.md"),
        "stderr does not name the file: {}",
        stderr_str(&output)
    );
}

#[test]
fn table_output_is_stable() {
    let project = one_per_folder();
    let first = edda(project.path(), &["list"]);
    let second = edda(project.path(), &["list"]);

    assert_code(&first, 0);
    assert_code(&second, 0);
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(
        first.stdout.last(),
        Some(&b'\n'),
        "stdout ends in a newline"
    );
    assert_no_trailing_whitespace(&first.stdout);
}

fn assert_no_trailing_whitespace(stdout: &[u8]) {
    for line in String::from_utf8_lossy(stdout).lines() {
        assert_eq!(line, line.trim_end(), "trailing whitespace in `{line}`");
    }
}
