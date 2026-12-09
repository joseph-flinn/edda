//! `edda init` on a greenfield project (T400; Design 1.a-1.e, Req 17).

mod common;

use std::path::Path;

use common::{Project, assert_code, edda, stderr_str};
use edda::config::{Config, MIGRATIONS_FOLDER};
use edda::db::ddl;
use edda::migration::header::Header;

const CONFIG_FILE: &str = "edda.yaml";
const MIGRATOR: &str = "migrations/0000_init_migrator.sql";
const HEADER_PREFIX: &str = "-- Migration number: 0000        ";

/// Every path below `root`, `/`-suffixed for directories, sorted.
fn snapshot(root: &Path) -> Vec<String> {
    let mut paths = Vec::new();
    collect(root, root, &mut paths);
    paths.sort();
    paths
}

fn collect(root: &Path, dir: &Path, found: &mut Vec<String>) {
    for entry in
        std::fs::read_dir(dir).unwrap_or_else(|err| panic!("read `{}`: {err}", dir.display()))
    {
        let path = entry.expect("dir entry").path();
        let name = path
            .strip_prefix(root)
            .expect("relative path")
            .display()
            .to_string();
        if path.is_dir() {
            found.push(format!("{name}/"));
            collect(root, &path, found);
        } else {
            found.push(name);
        }
    }
}

fn read(project: &Project, relative: &str) -> String {
    std::fs::read_to_string(project.path().join(relative))
        .unwrap_or_else(|err| panic!("read `{relative}`: {err}"))
}

/// A `YYYY-MM-DDTHH:MM:SSZ` timestamp, second precision, no fractional part.
fn is_utc_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    let digits_at = [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18];

    bytes.len() == 20
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
        && bytes[19] == b'Z'
        && digits_at.iter().all(|&i| bytes[i].is_ascii_digit())
}

mod init_greenfield {
    use super::*;

    #[test]
    fn creates_expected_tree() {
        let project = Project::new();
        let output = edda(project.path(), &["init"]);

        assert_code(&output, 0);
        assert_eq!(
            snapshot(project.path()),
            [
                "edda.yaml",
                "finalization_migrations/",
                "migrations/",
                "migrations/0000_init_migrator.sql",
                "transition_migrations/",
            ]
        );
    }

    #[test]
    fn writes_edda_yaml_byte_for_byte_as_the_default_config() {
        let project = Project::new();
        assert_code(&edda(project.path(), &["init"]), 0);

        assert_eq!(
            read(&project, CONFIG_FILE),
            Config::default_for_dir(project.path()).to_yaml_string()
        );
    }

    #[test]
    fn init_migrator_content_matches_ddl_template() {
        let project = Project::new();
        assert_code(&edda(project.path(), &["init"]), 0);
        let text = read(&project, MIGRATOR);

        let (header_line, body) = text
            .split_once("\n\n")
            .expect("a blank line after the header");
        let stamp = header_line
            .strip_prefix(HEADER_PREFIX)
            .unwrap_or_else(|| panic!("unexpected header line: {header_line:?}"));
        assert!(is_utc_timestamp(stamp), "not a UTC timestamp: {stamp:?}");
        assert_eq!(
            body.trim_end(),
            ddl::create_table_sql("edda_migrations").trim_end()
        );

        let header = Header::parse(&text, "0000_init_migrator.sql").expect("parse header");
        assert_eq!(header.migration_number, Some(0));
    }

    #[test]
    fn honours_dir_flag() {
        let project = Project::new();
        assert_code(&edda(project.path(), &["init", "--dir", "app/db"]), 0);

        assert_eq!(
            snapshot(project.path()),
            [
                "app/",
                "app/db/",
                "app/db/finalization_migrations/",
                "app/db/migrations/",
                "app/db/migrations/0000_init_migrator.sql",
                "app/db/transition_migrations/",
                "edda.yaml",
            ]
        );
        let mut expected = Config::default_for_dir(project.path());
        expected.dir = "app/db".to_string();
        assert_eq!(read(&project, CONFIG_FILE), expected.to_yaml_string());
    }

    #[test]
    fn writes_no_database_file() {
        let project = Project::new();
        let output = edda(project.path(), &["init"]);
        assert_code(&output, 0);

        let created = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            stderr_str(&output)
        );
        assert!(
            !created.contains("dev.db"),
            "init mentioned a database: {created}"
        );
        assert!(
            snapshot(project.path())
                .iter()
                .all(|path| !path.ends_with(".db")),
            "init wrote a database file: {:?}",
            snapshot(project.path())
        );
    }

    #[test]
    fn stdout_lists_created_paths() {
        let project = Project::new();
        let output = edda(project.path(), &["init"]);
        assert_code(&output, 0);

        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let lines: Vec<&str> = stdout
            .lines()
            .filter(|line| line.starts_with("created "))
            .collect();

        for expected in [
            "migrations",
            "transition_migrations",
            "finalization_migrations",
            "edda.yaml",
            "0000_init_migrator.sql",
        ] {
            assert!(
                lines.iter().any(|line| line.contains(expected)),
                "`{expected}` missing from the created list {lines:?}"
            );
        }
    }

    #[test]
    fn keeps_existing_valid_edda_yaml() {
        let project = Project::new();
        let mut config = Config::default_for_dir(project.path());
        config.migration_table = "custom_migrations".to_string();
        let yaml = config.to_yaml_string();
        std::fs::write(project.path().join(CONFIG_FILE), &yaml).expect("write edda.yaml");

        assert_code(&edda(project.path(), &["init"]), 0);

        assert_eq!(read(&project, CONFIG_FILE), yaml);
        assert!(
            read(&project, MIGRATOR).contains("CREATE TABLE IF NOT EXISTS custom_migrations"),
            "the configured table name was not used"
        );
    }

    /// Req 30 through the flag: `--dir` is a `dir` value like any other, so an escaping
    /// or absolute one is a config error decided before anything is written.
    #[test]
    fn rejects_a_dir_flag_that_leaves_the_project_root() {
        for dir in ["../outside", "..", "/etc", "inside/../.."] {
            let project = Project::new();
            assert_code(&edda(project.path(), &["init", "--dir", dir]), 3);
            assert!(
                !project.path().join(CONFIG_FILE).exists(),
                "`--dir {dir}` wrote {CONFIG_FILE}"
            );
            assert!(
                !project.path().join(MIGRATIONS_FOLDER).exists(),
                "`--dir {dir}` created {MIGRATIONS_FOLDER}"
            );
        }
    }
}
