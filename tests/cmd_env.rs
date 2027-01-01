//! `--env <ENV>` selects `<ENV>.edda.yaml`; without it every command reads `edda.yaml`.

mod common;

use common::{Project, assert_code, edda, stderr_str, stdout_json};
use edda::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};

const DEFAULT_CONFIG: &str =
    "edda: 1\ndir: default\ndatabase: { backend: sqlite, sqlite: { path: ./default.db } }\n";
const PROD_CONFIG: &str =
    "edda: 1\ndir: prod\ndatabase: { backend: sqlite, sqlite: { path: ./prod.db } }\n";

/// `edda.yaml` and `prod.edda.yaml` point at different `dir`s, each holding one migration
/// named after its config, so `list` shows which file was read.
fn two_configs() -> Project {
    let project = Project::with_config(DEFAULT_CONFIG);
    std::fs::write(project.path().join("prod.edda.yaml"), PROD_CONFIG).expect("write prod config");

    for (dir, migration) in [("default", "0001_default.sql"), ("prod", "0001_prod.sql")] {
        for folder in [MIGRATIONS_FOLDER, TRANSITION_FOLDER, FINALIZATION_FOLDER] {
            std::fs::create_dir_all(project.path().join(dir).join(folder)).expect("create folder");
        }
        std::fs::write(
            project
                .path()
                .join(dir)
                .join(MIGRATIONS_FOLDER)
                .join(migration),
            "SELECT 1;\n",
        )
        .expect("write migration");
    }

    project
}

fn listed(project: &Project, args: &[&str]) -> String {
    let output = edda(project.path(), args);
    assert_code(&output, 0);
    stdout_json(&output).to_string()
}

#[test]
fn without_env_every_command_reads_edda_yaml() {
    let project = two_configs();

    let listing = listed(&project, &["list", "--json"]);

    assert!(listing.contains("0001_default.sql"), "{listing}");
    assert!(!listing.contains("0001_prod.sql"), "{listing}");
}

#[test]
fn env_reads_its_own_config_file() {
    let project = two_configs();

    let listing = listed(&project, &["--env", "prod", "list", "--json"]);

    assert!(listing.contains("0001_prod.sql"), "{listing}");
    assert!(!listing.contains("0001_default.sql"), "{listing}");
}

#[test]
fn without_env_a_missing_edda_yaml_is_e_config_even_beside_an_env_file() {
    let project = Project::new();
    std::fs::write(project.path().join("prod.edda.yaml"), PROD_CONFIG).expect("write prod config");

    let output = edda(project.path(), &["list"]);

    assert_code(&output, 3);
    assert!(
        stderr_str(&output).contains("edda.yaml"),
        "{}",
        stderr_str(&output)
    );
    assert!(
        !stderr_str(&output).contains("prod.edda.yaml"),
        "{}",
        stderr_str(&output)
    );
}

#[test]
fn init_writes_edda_yaml_without_env_and_the_env_file_with_it() {
    let project = Project::new();

    assert_code(&edda(project.path(), &["init"]), 0);
    assert!(project.path().join("edda.yaml").is_file());

    let other = Project::new();
    assert_code(&edda(other.path(), &["--env", "prod", "init"]), 0);
    assert!(other.path().join("prod.edda.yaml").is_file());
    assert!(!other.path().join("edda.yaml").exists());
}
