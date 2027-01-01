mod common;

use std::path::Path;

use common::{Project, assert_code, edda, stderr_str};

/// Each with the arguments clap requires, so a 3 cannot be a usage error in disguise.
const CONFIG_COMMANDS: [&[&str]; 5] = [
    &["create", "add_orders"],
    &["apply"],
    &["finalize", "0007"],
    &["list"],
    &["status"],
];

/// The path names no real database: nothing in this file may connect.
const SQLITE_YAML: &str = "\
edda: 1
dir: .
migration_table: edda_migrations
database:
  backend: sqlite
  sqlite: { path: unused.db }
";

const BAD_TABLE_YAML: &str = "\
edda: 1
migration_table: \"1bad\"
database:
  backend: sqlite
  sqlite: { path: unused.db }
";

mod unit {
    use std::path::Path;

    use edda::config::{Backend, CommandId, CommandReqs, Config, reqs_for};

    #[test]
    fn table_matches_spec() {
        let rows: [(CommandId, (bool, bool, bool)); 8] = [
            (CommandId::Version, (false, false, false)),
            (CommandId::Help, (false, false, false)),
            (CommandId::Init, (true, false, false)),
            (CommandId::Create, (true, false, false)),
            (CommandId::Apply, (true, true, true)),
            (CommandId::Finalize, (true, false, false)),
            (CommandId::List, (true, false, false)),
            (CommandId::Status, (true, true, true)),
        ];

        for (command, (needs_config, needs_db, needs_table)) in rows {
            assert_eq!(
                reqs_for(command),
                CommandReqs {
                    needs_config,
                    needs_db,
                    needs_migrations_table: needs_table,
                },
                "wrong requirement row for {command:?}"
            );
        }
    }

    #[test]
    fn backend_override_beats_the_file() {
        let from_file = Config::default_for_dir(Path::new("."));
        assert_eq!(from_file.backend(), Backend::Sqlite);

        let overridden = from_file.with_backend_override(Some(Backend::Postgres));

        assert_eq!(overridden.backend(), Backend::Postgres);
        assert_eq!(overridden.database.sqlite, from_file.database.sqlite);
        assert_eq!(overridden.migration_table, from_file.migration_table);
        assert_eq!(overridden.dir, from_file.dir);
        assert_eq!(
            from_file.with_backend_override(None).backend(),
            Backend::Sqlite,
            "no `-d` keeps the configured backend"
        );
    }
}

#[test]
fn missing_config_stops_every_command_that_needs_it() {
    let project = Project::new();

    for args in CONFIG_COMMANDS {
        let output = edda(project.path(), args);
        assert_code(&output, 3);
        assert!(
            stderr_str(&output).contains("edda.yaml"),
            "`edda {}` should name the file it needs; stderr: {}",
            args.join(" "),
            stderr_str(&output)
        );
    }
}

#[test]
fn version_and_help_succeed_without_a_config() {
    let project = Project::new();

    for args in [
        vec!["version"],
        vec!["version", "--json"],
        vec!["--help"],
        vec!["-h"],
        vec!["status", "--help"],
    ] {
        assert_code(&edda(project.path(), &args), 0);
    }
}

#[test]
fn init_is_not_blocked_by_the_missing_config() {
    let project = Project::new();

    let output = edda(project.path(), &["init"]);
    let code = output.status.code().expect("edda exits with a code");

    assert_ne!(
        code,
        3,
        "`edda init` was stopped by the config it creates; stderr: {}",
        stderr_str(&output)
    );
}

#[test]
fn create_backend_override_exits_backend_and_writes_nothing() {
    let project = Project::with_config(SQLITE_YAML);

    let backend = "postgres";
    let output = edda(project.path(), &["create", "add_orders", "-d", backend]);
    assert_code(&output, 9);
    assert!(
        stderr_str(&output).contains(backend),
        "`edda create -d {backend}` must name the backend; stderr: {}",
        stderr_str(&output)
    );

    // The file says `sqlite`, so only a flag that overrode it can produce 9.
    let sqlite_run = edda(project.path(), &["create", "add_orders", "-d", "sqlite"]);
    let sqlite_code = sqlite_run.status.code().expect("edda exits with a code");
    assert!(
        sqlite_code != 9 && sqlite_code != 3,
        "`-d sqlite` matches edda.yaml, so it must pass both checks; stderr: {}",
        stderr_str(&sqlite_run)
    );

    assert_eq!(
        project.read_paths(),
        Default::default(),
        "no migration file"
    );
    assert_eq!(
        top_level_names(project.path()),
        vec!["edda.yaml".to_string()],
        "an unsupported backend may write no file"
    );
    assert_eq!(
        std::fs::read_to_string(project.path().join("edda.yaml")).expect("read edda.yaml"),
        SQLITE_YAML,
        "edda.yaml must be left as it was"
    );

    // `-d` still parses the three known values, so an unknown one is clap's decision.
    assert_code(
        &edda(project.path(), &["create", "add_orders", "-d", "mysql"]),
        2,
    );
}

#[test]
fn invalid_value_stops_every_command_that_reads_config() {
    let project = Project::with_config(BAD_TABLE_YAML);

    for args in CONFIG_COMMANDS {
        let output = edda(project.path(), args);
        assert_code(&output, 3);
        assert!(
            stderr_str(&output).contains("migration_table"),
            "`edda {}` should name the key to fix; stderr: {}",
            args.join(" "),
            stderr_str(&output)
        );
    }

    assert_code(&edda(project.path(), &["version"]), 0);
}

#[test]
fn database_commands_stop_before_connecting() {
    for project in [Project::new(), Project::with_config(BAD_TABLE_YAML)] {
        for args in [vec!["apply"], vec!["status"], vec!["apply", "--dry-run"]] {
            let output = edda(project.path(), &args);
            assert_code(&output, 3);

            let stderr = stderr_str(&output);
            assert!(
                !stderr.contains("dev.db"),
                "`edda {}` mentioned a database path, so it got further than config: {stderr}",
                args.join(" ")
            );
            assert!(
                database_files(project.path()).is_empty(),
                "`edda {}` created a database file",
                args.join(" ")
            );
        }
    }
}

fn top_level_names(dir: &Path) -> Vec<String> {
    let mut names = std::fs::read_dir(dir)
        .expect("read project dir")
        .map(|entry| {
            entry
                .expect("read dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn database_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];

    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("read project dir") {
            let path = entry.expect("read dir entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "db") {
                found.push(path);
            }
        }
    }

    found
}
