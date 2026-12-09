//! `edda.yaml` configuration: loading, defaults, validation.
//!
//! [`Config`] mirrors the schema of Tech Note 6 and is the only place a default
//! for a configurable value is written (Req 19, Design 8).

use crate::error::{Error, ErrorCode, Result};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Schema version written to `edda.yaml` and required when it is read.
pub const SCHEMA_VERSION: u32 = 1;

const DEFAULT_DIR: &str = ".";
const DEFAULT_MIGRATION_TABLE: &str = "edda_migrations";
const DEFAULT_SQLITE_PATH: &str = "./dev.db";
const DEFAULT_POSTGRES_URL_ENV: &str = "EDDA_DATABASE_URL";
const DEFAULT_D1_DEV_SUFFIX: &str = "-dev";

/// Folders below `dir` that hold each migration type (Design 1.c, A2).
pub const MIGRATIONS_FOLDER: &str = "migrations";
pub const TRANSITION_FOLDER: &str = "transition_migrations";
pub const FINALIZATION_FOLDER: &str = "finalization_migrations";

/// Database backend named by `database.backend`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    #[default]
    Sqlite,
    Postgres,
    D1,
}

/// Everything `edda.yaml` can configure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// Schema version of this file; must be [`SCHEMA_VERSION`].
    pub edda: u32,
    /// Directory holding the migration folders, relative to the project root.
    #[serde(default = "default_dir")]
    pub dir: String,
    #[serde(default = "default_migration_table")]
    pub migration_table: String,
    #[serde(default)]
    pub database: Database,
}

/// `database` section: the selected backend plus one block per backend.
///
/// Invariant: the defaults serde applies to absent keys are *unset* values, not
/// the values `edda` runs with. Absent keys are left empty so value validation
/// can reject them instead of silently filling in a path or an env var name; the
/// values a new project gets come from [`Config::default_for_dir`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Database {
    #[serde(default)]
    pub backend: Backend,
    #[serde(default)]
    pub sqlite: Sqlite,
    #[serde(default)]
    pub postgres: Postgres,
    #[serde(default)]
    pub d1: D1,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Sqlite {
    /// Resolved relative to the project root, the folder holding `edda.yaml` (A5).
    #[serde(default)]
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Postgres {
    /// Name of the environment variable that holds the connection URL.
    #[serde(default)]
    pub url_env: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct D1 {
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub database_name: String,
    #[serde(default)]
    pub dev_suffix: String,
}

fn default_dir() -> String {
    DEFAULT_DIR.to_string()
}

fn default_migration_table() -> String {
    DEFAULT_MIGRATION_TABLE.to_string()
}

impl Config {
    /// Reads `edda.yaml` from `path`, applying the defaults of absent optional keys.
    ///
    /// A missing, unreadable or unparseable file, a file whose `edda` version is
    /// not [`SCHEMA_VERSION`], and a file holding an invalid value are all
    /// `E_CONFIG` errors (Req 30, Design 8.d, A20).
    pub fn load(path: &Path) -> Result<Config> {
        let config = Self::read_and_parse(path)?;
        config.check_schema_version()?;
        config.validate()
    }

    /// Rejects values `edda` cannot act on and returns the config unchanged.
    ///
    /// Every error is `E_CONFIG` naming the key path to fix, so commands report it
    /// before any initialization or backend check (Req 30, A20).
    pub fn validate(self) -> Result<Config> {
        self.check_dir()?;
        self.check_migration_table()?;
        self.check_backend_settings()?;
        Ok(self)
    }

    /// The configuration `edda init` writes for the project in `project_dir`.
    ///
    /// Every stored path is relative to the project root and resolved at use time
    /// (A5), so nothing here depends on where `project_dir` is.
    pub fn default_for_dir(_project_dir: &Path) -> Config {
        Config {
            edda: SCHEMA_VERSION,
            dir: DEFAULT_DIR.to_string(),
            migration_table: DEFAULT_MIGRATION_TABLE.to_string(),
            database: Database {
                backend: Backend::Sqlite,
                sqlite: Sqlite {
                    path: DEFAULT_SQLITE_PATH.to_string(),
                },
                postgres: Postgres {
                    url_env: DEFAULT_POSTGRES_URL_ENV.to_string(),
                },
                d1: D1 {
                    account_id: String::new(),
                    database_name: String::new(),
                    dev_suffix: DEFAULT_D1_DEV_SUFFIX.to_string(),
                },
            },
        }
    }

    /// Folder holding plain migrations, relative to the project root.
    pub fn migrations_dir(&self, root: &Path) -> PathBuf {
        self.folder_in_dir(root, MIGRATIONS_FOLDER)
    }

    /// Folder holding transition migrations, relative to the project root.
    pub fn transition_dir(&self, root: &Path) -> PathBuf {
        self.folder_in_dir(root, TRANSITION_FOLDER)
    }

    /// Folder holding finalization migrations, relative to the project root.
    pub fn finalization_dir(&self, root: &Path) -> PathBuf {
        self.folder_in_dir(root, FINALIZATION_FOLDER)
    }

    /// Name of the table that records applied migrations.
    pub fn table_name(&self) -> &str {
        &self.migration_table
    }

    pub fn backend(&self) -> Backend {
        self.database.backend
    }

    fn read_and_parse(path: &Path) -> Result<Config> {
        let text = std::fs::read_to_string(path).map_err(|source| read_error(path, source))?;
        let document: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&text).map_err(|source| parse_error(path, source))?;

        // Read `database.backend` as a raw scalar first: serde rejects an unknown
        // variant without naming the key, and the key path is part of the contract.
        let raw_backend = raw_backend_value(&document);
        serde_yaml_ng::from_value(document).map_err(|source| match raw_backend {
            Some(ref raw) if parse_backend(raw).is_none() => backend_error(raw, source),
            _ => parse_error(path, source),
        })
    }

    fn check_dir(&self) -> Result<()> {
        const FIX: &str = "a directory inside the project root, e.g. `.`";
        let path = Path::new(&self.dir);
        let problem = if self.dir.is_empty() {
            Some("must not be empty")
        } else if path.is_absolute() {
            Some("must be relative to the project root")
        } else if path
            .components()
            .any(|component| component == Component::ParentDir)
        {
            Some("must not contain `..`")
        } else {
            None
        };

        match problem {
            Some(problem) => Err(invalid_value("dir", &self.dir, problem, FIX)),
            None => Ok(()),
        }
    }

    fn check_migration_table(&self) -> Result<()> {
        if is_table_name(&self.migration_table) {
            return Ok(());
        }

        Err(invalid_value(
            "migration_table",
            &self.migration_table,
            "must match `[A-Za-z_][A-Za-z0-9_]*`",
            "a table name like `edda_migrations`",
        ))
    }

    fn check_backend_settings(&self) -> Result<()> {
        let db = &self.database;
        let required: Vec<(&str, &str)> = match db.backend {
            Backend::Sqlite => vec![("database.sqlite.path", db.sqlite.path.as_str())],
            Backend::Postgres => vec![("database.postgres.url_env", db.postgres.url_env.as_str())],
            Backend::D1 => vec![
                ("database.d1.account_id", db.d1.account_id.as_str()),
                ("database.d1.database_name", db.d1.database_name.as_str()),
            ],
        };

        for (key, value) in required {
            if value.is_empty() {
                return Err(invalid_value(
                    key,
                    value,
                    &format!(
                        "is required when `database.backend` is `{}`",
                        backend_name(db.backend)
                    ),
                    &format!(
                        "a non-empty value for the `{}` backend",
                        backend_name(db.backend)
                    ),
                ));
            }
        }

        Ok(())
    }

    fn check_schema_version(&self) -> Result<()> {
        if self.edda == SCHEMA_VERSION {
            return Ok(());
        }

        Err(Error::with_hint(
            ErrorCode::E_CONFIG,
            format!("`edda` schema version {} is not supported", self.edda),
            format!("set the `edda` key to {SCHEMA_VERSION}"),
        ))
    }

    /// `root`/`dir`/`folder`, with any `.` components collapsed out of the path.
    fn folder_in_dir(&self, root: &Path, folder: &str) -> PathBuf {
        root.join(&self.dir).join(folder).components().collect()
    }
}

fn read_error(path: &Path, source: std::io::Error) -> Error {
    let message = if source.kind() == std::io::ErrorKind::NotFound {
        format!("no config file at `{}`", path.display())
    } else {
        format!("could not read config file `{}`: {source}", path.display())
    };

    Error::with_hint(
        ErrorCode::E_CONFIG,
        message,
        "run `edda init` to create edda.yaml",
    )
    .with_source(source)
}

/// The `database.backend` scalar exactly as written, so an unknown value can be
/// reported even though serde only knows the three variants.
fn raw_backend_value(document: &serde_yaml_ng::Value) -> Option<String> {
    let raw = document.get("database")?.get("backend")?;
    Some(match raw.as_str() {
        Some(name) => name.to_owned(),
        None => format!("{raw:?}"),
    })
}

fn parse_backend(name: &str) -> Option<Backend> {
    match name {
        "sqlite" => Some(Backend::Sqlite),
        "postgres" => Some(Backend::Postgres),
        "d1" => Some(Backend::D1),
        _ => None,
    }
}

fn backend_name(backend: Backend) -> &'static str {
    match backend {
        Backend::Sqlite => "sqlite",
        Backend::Postgres => "postgres",
        Backend::D1 => "d1",
    }
}

fn is_table_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|next| next.is_ascii_alphanumeric() || next == '_')
}

fn invalid_value(key: &str, value: &str, problem: &str, fix: &str) -> Error {
    Error::with_hint(
        ErrorCode::E_CONFIG,
        format!("invalid `{key}` value `{value}`: {problem}"),
        format!("set `{key}` to {fix}"),
    )
}

fn backend_error(raw: &str, source: serde_yaml_ng::Error) -> Error {
    Error::with_hint(
        ErrorCode::E_CONFIG,
        format!("invalid `database.backend` value `{raw}`: expected one of sqlite, postgres, d1"),
        "set `database.backend` to sqlite, postgres or d1",
    )
    .with_source(source)
}

fn parse_error(path: &Path, source: serde_yaml_ng::Error) -> Error {
    Error::with_hint(
        ErrorCode::E_CONFIG,
        format!("could not parse config file `{}`: {source}", path.display()),
        "expected keys: edda, dir, migration_table, database",
    )
    .with_source(source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode::E_CONFIG;

    const SPEC_YAML: &str = "\
edda: 1
dir: app
migration_table: edda_migrations
database:
  backend: sqlite
  sqlite: { path: ./dev.db }
  postgres: { url_env: EDDA_DATABASE_URL}
  d1: { account_id: \"\", database_name: \"app\", dev_suffix: \"-dev\"}
";

    fn write_config(dir: &Path, contents: &str) -> PathBuf {
        let path = dir.join("edda.yaml");
        std::fs::write(&path, contents).unwrap();
        path
    }

    fn load_error(yaml: &str) -> Error {
        let dir = tempfile::tempdir().unwrap();
        let error = Config::load(&write_config(dir.path(), yaml)).unwrap_err();
        assert_eq!(error.code, E_CONFIG, "message: {}", error.message);
        error
    }

    #[test]
    fn parses_spec_example() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load(&write_config(dir.path(), SPEC_YAML)).unwrap();

        assert_eq!(config.edda, SCHEMA_VERSION);
        assert_eq!(config.dir, "app");
        assert_eq!(config.migration_table, "edda_migrations");
        assert_eq!(config.backend(), Backend::Sqlite);
        assert_eq!(config.database.sqlite.path, "./dev.db");
        assert_eq!(config.database.postgres.url_env, "EDDA_DATABASE_URL");
        assert_eq!(config.database.d1.database_name, "app");
        assert_eq!(config.database.d1.dev_suffix, "-dev");
    }

    #[test]
    fn defaults_when_keys_absent() {
        let dir = tempfile::tempdir().unwrap();
        let yaml = "edda: 1\ndatabase: {backend: sqlite, sqlite: {path: x.db}}\n";
        let config = Config::load(&write_config(dir.path(), yaml)).unwrap();

        assert_eq!(config.migration_table, "edda_migrations");
        assert_eq!(config.dir, ".");
    }

    #[test]
    fn missing_file_is_config_error() {
        let dir = tempfile::tempdir().unwrap();
        let error = Config::load(&dir.path().join("edda.yaml")).unwrap_err();

        assert_eq!(error.code, E_CONFIG);
        assert_eq!(error.code.as_i32(), 3);
        assert!(error.message.contains("edda.yaml"));
    }

    #[test]
    fn unreadable_file_is_config_error() {
        let dir = tempfile::tempdir().unwrap();

        let error = Config::load(dir.path()).unwrap_err();

        assert_eq!(error.code, E_CONFIG);
        assert_eq!(error.code.as_i32(), 3);
    }

    #[test]
    fn bad_yaml_is_config_error() {
        let error = load_error(": : :");

        assert!(error.source.is_some());
    }

    #[test]
    fn wrong_schema_version_is_config_error() {
        let error = load_error("edda: 2\n");

        assert_eq!(error.code.as_i32(), 3);
        assert!(error.message.contains("edda"));
    }

    #[test]
    fn absent_schema_version_is_config_error() {
        let error = load_error("dir: app\n");

        assert!(error.message.contains("edda"));
    }

    #[test]
    fn backend_accepts_all_three_names() {
        // Each name is paired with the settings validation requires of that backend.
        for (backend, settings) in [
            (Backend::Sqlite, "sqlite: { path: ./dev.db }"),
            (
                Backend::Postgres,
                "postgres: { url_env: EDDA_DATABASE_URL }",
            ),
            (Backend::D1, "d1: { account_id: acct, database_name: app }"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let name = backend_name(backend);
            let yaml = format!("edda: 1\ndatabase: {{backend: {name}, {settings}}}\n");
            let config = Config::load(&write_config(dir.path(), &yaml)).unwrap();

            assert_eq!(config.backend(), backend);
        }
    }

    #[test]
    fn default_config_holds_the_documented_values() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::default_for_dir(dir.path());

        assert_eq!(config.edda, 1);
        assert_eq!(config.dir, ".");
        assert_eq!(config.migration_table, "edda_migrations");
        assert_eq!(config.backend(), Backend::Sqlite);
        assert_eq!(config.database.sqlite.path, "./dev.db");
        assert_eq!(config.database.postgres.url_env, "EDDA_DATABASE_URL");
        assert_eq!(config.database.d1.account_id, "");
        assert_eq!(config.database.d1.database_name, "");
        assert_eq!(config.database.d1.dev_suffix, "-dev");
    }

    #[test]
    fn default_yaml_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let default = Config::default_for_dir(dir.path());

        let config = Config::load(&write_config(
            dir.path(),
            &serde_yaml_ng::to_string(&default).unwrap(),
        ))
        .unwrap();

        assert_eq!(config, default);
    }

    #[test]
    fn accessors_place_the_folders_under_dir() {
        let root = Path::new("/proj");
        let default = Config::default_for_dir(root);

        assert_eq!(
            default.migrations_dir(root),
            PathBuf::from("/proj/migrations")
        );
        assert_eq!(
            default.transition_dir(root),
            PathBuf::from("/proj/transition_migrations")
        );
        assert_eq!(
            default.finalization_dir(root),
            PathBuf::from("/proj/finalization_migrations")
        );
        assert_eq!(default.table_name(), "edda_migrations");

        let mut nested = default;
        nested.dir = "app/db".into();

        assert_eq!(
            nested.migrations_dir(root),
            PathBuf::from("/proj/app/db/migrations")
        );
        assert_eq!(
            nested.transition_dir(root),
            PathBuf::from("/proj/app/db/transition_migrations")
        );
    }

    /// The table of criteria 1-10: `(yaml, key path the error must name)`, where a
    /// `None` key path is a control case that has to load `Ok`.
    fn cases() -> Vec<(String, Option<&'static str>)> {
        let sqlite = "database: { backend: sqlite, sqlite: { path: ./dev.db } }";

        vec![
            (
                format!("edda: 1\nmigration_table: \"1bad\"\n{sqlite}\n"),
                Some("migration_table"),
            ),
            (
                format!("edda: 1\nmigration_table: \"edda; drop\"\n{sqlite}\n"),
                Some("migration_table"),
            ),
            (
                format!("edda: 1\nmigration_table: \"\"\n{sqlite}\n"),
                Some("migration_table"),
            ),
            (
                format!("edda: 1\ndir: \"/abs/path\"\n{sqlite}\n"),
                Some("dir"),
            ),
            (format!("edda: 1\ndir: \"../out\"\n{sqlite}\n"), Some("dir")),
            (format!("edda: 1\ndir: \"\"\n{sqlite}\n"), Some("dir")),
            (
                "edda: 1\ndatabase: { backend: mysql }\n".into(),
                Some("database.backend"),
            ),
            (
                "edda: 1\ndatabase: { backend: sqlite, sqlite: {} }\n".into(),
                Some("database.sqlite.path"),
            ),
            (
                "edda: 1\ndatabase: { backend: postgres }\n".into(),
                Some("database.postgres.url_env"),
            ),
            (
                "edda: 1\ndatabase: { backend: d1, d1: { account_id: \"\", database_name: app } }\n"
                    .into(),
                Some("database.d1.account_id"),
            ),
            (
                "edda: 1\ndatabase: { backend: d1, d1: { account_id: acct, database_name: \"\" } }\n"
                    .into(),
                Some("database.d1.database_name"),
            ),
            (
                format!("edda: 1\ndir: app/db\nmigration_table: edda_migrations\n{sqlite}\n"),
                None,
            ),
            (
                format!("edda: 1\ndir: app/db\nmigration_table: Migrations_1\n{sqlite}\n"),
                None,
            ),
        ]
    }

    fn load_ok(yaml: &str) -> Config {
        let dir = tempfile::tempdir().unwrap();
        Config::load(&write_config(dir.path(), yaml))
            .unwrap_or_else(|error| panic!("{yaml:?} should load, failed: {error}"))
    }

    #[test]
    fn invalid_values_are_config_error() {
        for (yaml, expected_key) in cases() {
            let Some(expected_key) = expected_key else {
                load_ok(&yaml);
                continue;
            };

            let error = load_error(&yaml);

            assert_eq!(error.code.as_i32(), 3, "message: {}", error.message);
            assert!(
                error.message.contains(expected_key),
                "message {:?} omits {expected_key:?}",
                error.message
            );
        }
    }

    #[test]
    fn error_hint_names_the_key() {
        for (yaml, expected_key) in cases() {
            let Some(expected_key) = expected_key else {
                continue;
            };

            let error = load_error(&yaml);
            let hint = error
                .hint
                .expect("every config error carries a hint naming the key to fix");

            assert!(
                hint.contains(expected_key),
                "hint {hint:?} omits {expected_key:?} for message {:?}",
                error.message
            );
        }
    }

    #[test]
    fn error_message_names_the_offending_value() {
        let sqlite = "database: { backend: sqlite, sqlite: { path: ./dev.db } }";

        for (yaml, value) in [
            (
                format!("edda: 1\nmigration_table: \"1bad\"\n{sqlite}\n"),
                "1bad",
            ),
            (format!("edda: 1\ndir: /abs/path\n{sqlite}\n"), "/abs/path"),
            (
                "edda: 1\ndatabase: { backend: mysql }\n".to_string(),
                "mysql",
            ),
        ] {
            let error = load_error(&yaml);

            assert!(
                error.message.contains(value),
                "message {:?} omits {value:?}",
                error.message
            );
        }
    }

    #[test]
    fn validate_returns_the_config_unchanged() {
        let loaded = load_ok(SPEC_YAML);

        assert_eq!(loaded.clone().validate().unwrap(), loaded);
    }
}
