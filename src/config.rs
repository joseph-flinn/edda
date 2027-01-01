//! `edda.yaml` configuration: loading, defaults, validation.
//!
//! [`Config`] mirrors the schema of Tech Note 6 and is the only place a default
//! for a configurable value is written (Req 19, Design 8).

use crate::error::{Error, ErrorCode, Result};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Schema version written to `edda.yaml` and required when it is read.
pub const SCHEMA_VERSION: u32 = 1;

/// Name of the config file, looked up in the directory the command runs in.
pub const CONFIG_FILE: &str = "edda.yaml";

/// The config file `--env` selects: `<env>.edda.yaml`, or [`CONFIG_FILE`] without one.
pub fn config_file_name(env: Option<&str>) -> String {
    match env {
        Some(env) => format!("{env}.{CONFIG_FILE}"),
        None => CONFIG_FILE.to_string(),
    }
}

/// Rejects an `--env` value that would not name a file in the project root.
pub fn check_env_name(env: &str) -> std::result::Result<(), String> {
    let valid = env
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if env.is_empty() || !valid || env.starts_with('.') || env.ends_with('.') {
        return Err(format!(
            "`{env}` is not an environment name: use letters, digits, `_`, `-` and inner `.`"
        ));
    }
    Ok(())
}

const DEFAULT_DIR: &str = ".";
/// The default migrations table (Req 19). The one place its name is spelled: backends
/// take it from here rather than repeating a copy that can drift.
pub const DEFAULT_MIGRATION_TABLE: &str = "edda_migrations";
const DEFAULT_SQLITE_PATH: &str = "./dev.db";
const DEFAULT_POSTGRES_URL_ENV: &str = "EDDA_DATABASE_URL";
/// The env var holding the D1 API token when `database.d1.api_token_env` is absent (A27).
pub const DEFAULT_D1_TOKEN_ENV: &str = "CLOUDFLARE_API_TOKEN";
/// The Cloudflare REST API that D1 requests go to.
pub const DEFAULT_D1_API_BASE: &str = "https://api.cloudflare.com/client/v4";
/// Wrangler's default `migrations_table`, which `init --import-wrangler` reads (A29).
pub const DEFAULT_WRANGLER_TABLE: &str = "d1_migrations";
/// Test-only (A24): replaces [`DEFAULT_D1_API_BASE`] so the E2E suite can serve a mocked
/// D1 from localhost (Tech Note 5). Unset, D1 requests go to Cloudflare.
pub const D1_API_BASE_TEST_ENV: &str = "EDDA_TEST_D1_API_BASE";

/// Folders below `dir` that hold each migration type (Design 1.c, A2).
pub const MIGRATIONS_FOLDER: &str = "migrations";
pub const TRANSITION_FOLDER: &str = "transition_migrations";
pub const FINALIZATION_FOLDER: &str = "finalization_migrations";

/// What `Config::write_default` did with an `edda.yaml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    /// The file was written.
    Created,
    /// A valid file was already there, so it was left byte for byte (A15).
    LeftUnchanged,
}

/// Database backend named by `database.backend`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    #[default]
    Sqlite,
    Postgres,
    D1,
}

impl Backend {
    /// The name of this backend in `edda.yaml`, on `-d` and in error messages.
    pub fn name(self) -> &'static str {
        match self {
            Backend::Sqlite => "sqlite",
            Backend::Postgres => "postgres",
            Backend::D1 => "d1",
        }
    }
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
    /// Name of the env var holding the API token; empty means [`DEFAULT_D1_TOKEN_ENV`].
    #[serde(default)]
    pub api_token_env: String,
}

/// The D1 database a command talks to, and where its token is read from (A26, A27).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct D1Target {
    pub account_id: String,
    pub database_name: String,
    pub token_env: String,
    pub api_base: String,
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
                    api_token_env: DEFAULT_D1_TOKEN_ENV.to_string(),
                },
            },
        }
    }

    /// Writes [`Config::default_for_dir`] to `path`, never overwriting (A15).
    ///
    /// The project directory is the folder holding `edda.yaml` (A5). An existing
    /// file that parses and validates is left untouched; an existing file that
    /// does not is an `E_CONFIG` error and is still left untouched, because
    /// `edda` never repairs a config the user may have been editing.
    pub fn write_default(path: &Path) -> Result<WriteOutcome> {
        if path.exists() {
            Config::load(path)?;
            return Ok(WriteOutcome::LeftUnchanged);
        }

        let project_dir = path.parent().unwrap_or(Path::new("."));
        let yaml = Config::default_for_dir(project_dir).to_yaml_string();
        std::fs::write(path, yaml).map_err(|source| Error::io(path.display(), source))?;
        Ok(WriteOutcome::Created)
    }

    /// This config as `edda.yaml` text: schema key order, two-space indent and
    /// one trailing newline.
    ///
    /// Written directly rather than with `serde_yaml_ng::to_string`, whose
    /// emitter writes `account_id: ''` where Tech Note 6 documents the
    /// double-quoted form.
    pub fn to_yaml_string(&self) -> String {
        let db = &self.database;

        format!(
            r#"edda: {edda}
dir: {dir}
migration_table: {migration_table}
database:
  backend: {backend}
  sqlite:
    path: {sqlite_path}
  postgres:
    url_env: {postgres_url_env}
  d1:
    account_id: {d1_account_id}
    database_name: {d1_database_name}
{d1_api_token_env}"#,
            edda = self.edda,
            dir = yaml_scalar(&self.dir),
            migration_table = yaml_scalar(&self.migration_table),
            backend = db.backend.name(),
            sqlite_path = yaml_scalar(&db.sqlite.path),
            postgres_url_env = yaml_scalar(&db.postgres.url_env),
            d1_account_id = yaml_scalar(&db.d1.account_id),
            d1_database_name = yaml_scalar(&db.d1.database_name),
            d1_api_token_env = if db.d1.api_token_env.is_empty() {
                String::new()
            } else {
                format!("    api_token_env: {}\n", yaml_scalar(&db.d1.api_token_env))
            },
        )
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

    /// The configured SQLite file, resolved against the project root (A5). The one
    /// place that turns `database.sqlite.path` into a path, so commands cannot drift.
    pub fn database_path(&self, root: &Path) -> std::path::PathBuf {
        root.join(&self.database.sqlite.path)
    }

    /// The configured D1 database (A26) and the env var its token comes from (A27).
    pub fn d1_target(&self) -> D1Target {
        let d1 = &self.database.d1;
        let token_env = if d1.api_token_env.is_empty() {
            DEFAULT_D1_TOKEN_ENV
        } else {
            &d1.api_token_env
        };
        let api_base = std::env::var(D1_API_BASE_TEST_ENV)
            .ok()
            .filter(|base| !base.is_empty())
            .unwrap_or_else(|| DEFAULT_D1_API_BASE.to_string());
        D1Target {
            account_id: d1.account_id.clone(),
            database_name: d1.database_name.clone(),
            token_env: token_env.to_string(),
            api_base,
        }
    }

    /// This config as a command with `-d <backend>` sees it (Design 3.e).
    ///
    /// No validation of the swapped-in value: the file was validated as itself, and
    /// a `-d` value the project has no block for still has to reach the supported
    /// backend check, which decides 9 before anything reads a connection string (A18).
    pub fn with_backend_override(&self, backend: Option<Backend>) -> Config {
        let mut overridden = self.clone();
        if let Some(backend) = backend {
            overridden.database.backend = backend;
        }
        overridden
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
        Self::check_dir_value(&self.dir)
    }

    /// The Req 30 rules for a `dir` value, shared by `edda.yaml` validation and
    /// `edda init --dir`, which supplies one before any config exists.
    pub fn check_dir_value(dir: &str) -> Result<()> {
        const FIX: &str = "a directory inside the project root, e.g. `.`";
        let path = Path::new(dir);
        let problem = if dir.is_empty() {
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
            Some(problem) => Err(invalid_value("dir", dir, problem, FIX)),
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

        if db.backend == Backend::D1
            && !db.d1.api_token_env.is_empty()
            && !is_table_name(&db.d1.api_token_env)
        {
            return Err(invalid_value(
                "database.d1.api_token_env",
                &db.d1.api_token_env,
                "must be an environment variable name matching `[A-Za-z_][A-Za-z0-9_]*`",
                "an environment variable name like `CLOUDFLARE_API_TOKEN`",
            ));
        }

        for (key, value) in required {
            if value.is_empty() {
                return Err(invalid_value(
                    key,
                    value,
                    &format!(
                        "is required when `database.backend` is `{}`",
                        db.backend.name()
                    ),
                    &format!("a non-empty value for the `{}` backend", db.backend.name()),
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

/// What one command needs before its own behaviour runs (Design 5.c, 6.c, 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandReqs {
    /// Whether `edda.yaml` must be there, readable and valid (Req 30).
    pub needs_config: bool,
    /// Whether a database connection is needed (Req 33).
    pub needs_db: bool,
    /// Whether the migrations table must already exist (Req 35).
    pub needs_migrations_table: bool,
}

impl CommandReqs {
    const fn new(needs_config: bool, needs_db: bool, needs_migrations_table: bool) -> Self {
        CommandReqs {
            needs_config,
            needs_db,
            needs_migrations_table,
        }
    }
}

/// A command with a row in the requirement table. `Help` stands for the
/// `--help`/`-h` output clap renders, which is a command in the table but not in
/// the parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandId {
    Version,
    Help,
    Init,
    Create,
    Apply,
    Finalize,
    List,
    Status,
}

/// The requirement table: every command's needs, in one place, so no command can
/// have its own idea of the check order (A8).
pub fn reqs_for(command: CommandId) -> CommandReqs {
    match command {
        CommandId::Version | CommandId::Help => CommandReqs::new(false, false, false),
        CommandId::Init => CommandReqs::new(true, false, false),
        CommandId::Create => CommandReqs::new(true, false, false),
        CommandId::Apply => CommandReqs::new(true, true, true),
        CommandId::Finalize => CommandReqs::new(true, false, false),
        CommandId::List => CommandReqs::new(true, false, false),
        CommandId::Status => CommandReqs::new(true, true, true),
    }
}

/// The project a command runs against: the validated config and the project root,
/// the folder holding `edda.yaml`, that every relative path resolves to (A5).
pub struct Context {
    pub config: Config,
    pub root: PathBuf,
}

impl Context {
    /// Applies the requirement table of [`reqs_for`] in the order A8 fixes: usage
    /// (2) is decided by clap before this is reached, config (3) is decided here,
    /// and what remains (initialization, backend, the database) belongs to the
    /// command itself.
    ///
    /// A command whose row says `needs_config: false` never reads the file, so a
    /// missing or broken `edda.yaml` cannot reach it (Req 29, Design 9.c); it gets
    /// [`Config::default_for_dir`], because running with no configuration means the
    /// defaults of Design 3.b. `init` does need the file, but it is the command that
    /// creates it, so only an existing one can fail it (Req 31); a broken file is an
    /// error `init` never repairs (A15).
    ///
    /// `env` selects `<env>.edda.yaml` in place of `edda.yaml` (see [`config_file_name`]).
    pub fn for_command(
        command: CommandId,
        cwd: &Path,
        env: Option<&str>,
    ) -> Result<(Config, PathBuf)> {
        if !reqs_for(command).needs_config {
            return Ok((Config::default_for_dir(cwd), cwd.to_path_buf()));
        }

        let path = cwd.join(config_file_name(env));
        if !path.is_file() && command == CommandId::Init {
            // `init` is the command that creates the file, so its absence is not
            // the error of the command whose job is to write it (Req 31).
            return Ok((Config::default_for_dir(cwd), cwd.to_path_buf()));
        }

        // Absent, unreadable, unparseable or invalid: all `E_CONFIG` (Req 30).
        Ok((Config::load(&path)?, cwd.to_path_buf()))
    }
}

fn read_error(path: &Path, source: std::io::Error) -> Error {
    let message = if source.kind() == std::io::ErrorKind::NotFound {
        format!("no config file at `{}`", path.display())
    } else {
        format!("could not read config file `{}`: {source}", path.display())
    };

    let file = path
        .file_name()
        .map_or_else(|| CONFIG_FILE.into(), |name| name.to_string_lossy());
    let init = match file.strip_suffix(&format!(".{CONFIG_FILE}")) {
        Some(env) => format!("edda --env {env} init"),
        None => "edda init".to_string(),
    };

    Error::with_hint(
        ErrorCode::E_CONFIG,
        message,
        format!("run `{init}` to create {file}"),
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

/// A value written plain would not read back as itself, so it gets double quotes.
const YAML_INDICATORS: &[char] = &[
    '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`',
];

/// `value` as a YAML scalar: plain whenever YAML reads exactly `value` back,
/// double-quoted otherwise, so an empty `account_id` cannot read back as null.
fn yaml_scalar(value: &str) -> String {
    if reads_back_as_is(value) {
        value.to_owned()
    } else {
        // JSON escapes `"`, `\` and control characters the way YAML's
        // double-quoted style does, so its output is a valid quoted scalar.
        serde_json::to_string(value).expect("a str always serializes as a scalar")
    }
}

/// Whether a document holding only `value` is that value as a YAML string, which
/// is what keeps `true` or `123` from being written plain into a string field.
fn reads_back_as_is(value: &str) -> bool {
    !value.is_empty()
        && value == value.trim()
        && !value.starts_with(YAML_INDICATORS)
        && !value.contains(": ")
        && !value.contains(" #")
        && !value.chars().any(char::is_control)
        && serde_yaml_ng::from_str::<serde_yaml_ng::Value>(value)
            .is_ok_and(|read| read == serde_yaml_ng::Value::String(value.to_owned()))
}

/// Whether `name` matches the T101 identifier pattern `[A-Za-z_][A-Za-z0-9_]*`, which
/// is what lets a table name be embedded in SQL unquoted.
pub fn is_table_name(name: &str) -> bool {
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
    use crate::error::ErrorCode::{E_CONFIG, E_IO};

    const SPEC_YAML: &str = "\
edda: 1
dir: app
migration_table: edda_migrations
database:
  backend: sqlite
  sqlite: { path: ./dev.db }
  postgres: { url_env: EDDA_DATABASE_URL}
  d1: { account_id: \"\", database_name: \"app\" }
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
            let name = backend.name();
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

    /// The `edda.yaml` `edda init` writes, exactly (Design 1.e, Tech Note 6).
    const DEFAULT_YAML: &str = "\
edda: 1
dir: .
migration_table: edda_migrations
database:
  backend: sqlite
  sqlite:
    path: ./dev.db
  postgres:
    url_env: EDDA_DATABASE_URL
  d1:
    account_id: \"\"
    database_name: \"\"
    api_token_env: CLOUDFLARE_API_TOKEN
";

    #[test]
    fn write_default_content_is_exact() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(
            Config::default_for_dir(dir.path()).to_yaml_string(),
            DEFAULT_YAML
        );
    }

    #[test]
    fn write_default_creates_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("edda.yaml");

        assert_eq!(Config::write_default(&path).unwrap(), WriteOutcome::Created);
        assert!(path.exists());
        assert_eq!(std::fs::read(&path).unwrap(), DEFAULT_YAML.as_bytes());
        assert_eq!(
            Config::load(&path).unwrap(),
            Config::default_for_dir(dir.path())
        );
    }

    #[test]
    fn write_default_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("edda.yaml");
        Config::write_default(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();

        assert_eq!(
            Config::write_default(&path).unwrap(),
            WriteOutcome::LeftUnchanged
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn write_default_leaves_a_valid_file_of_ones_own_untouched() {
        let yaml = "edda: 1\ndir: app\ndatabase: { backend: sqlite, sqlite: { path: x.db } }\n";
        let dir = tempfile::tempdir().unwrap();
        let path = write_config(dir.path(), yaml);

        assert_eq!(
            Config::write_default(&path).unwrap(),
            WriteOutcome::LeftUnchanged
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), yaml);
    }

    #[test]
    fn write_default_does_not_clobber_invalid() {
        let unfixable = [
            "edda: 9\n",
            ": : :",
            "dir: ../out\n",
            "edda: 1\ndatabase: { backend: mysql }\n",
        ];

        for yaml in unfixable {
            let dir = tempfile::tempdir().unwrap();
            let path = write_config(dir.path(), yaml);

            let error = Config::write_default(&path).unwrap_err();

            assert_eq!(error.code, E_CONFIG, "message: {}", error.message);
            assert_eq!(error.code.as_i32(), 3);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), yaml);
        }
    }

    #[test]
    fn write_default_io_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("no-such-dir").join("edda.yaml");

        let error = Config::write_default(&path).unwrap_err();

        assert_eq!(error.code, E_IO, "message: {}", error.message);
        assert_eq!(error.code.as_i32(), 8);
    }

    #[test]
    fn backend_override_replaces_only_the_backend() {
        let from_file = Config::default_for_dir(Path::new("/proj"));

        for (flag, expected) in [
            (None, Backend::Sqlite),
            (Some(Backend::Sqlite), Backend::Sqlite),
            (Some(Backend::Postgres), Backend::Postgres),
            (Some(Backend::D1), Backend::D1),
        ] {
            let overridden = from_file.with_backend_override(flag);

            assert_eq!(overridden.backend(), expected, "flag `{flag:?}`");
            assert_eq!(overridden.database.sqlite, from_file.database.sqlite);
            assert_eq!(overridden.database.postgres, from_file.database.postgres);
        }
    }

    #[test]
    fn backend_override_needs_no_block_of_the_backend_it_names() {
        // A18: `-d postgres` has to reach the supported-backend check even in a
        // project with no `postgres` block, so the override cannot fail on its own.
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load(&write_config(
            dir.path(),
            "edda: 1\ndatabase: { backend: sqlite, sqlite: { path: ./unused.db } }\n",
        ))
        .unwrap();

        let overridden = config.with_backend_override(Some(Backend::Postgres));

        assert_eq!(overridden.backend(), Backend::Postgres);
        assert_eq!(overridden.database.postgres.url_env, "");
    }

    #[test]
    fn for_command_reports_e_config_for_every_row_that_needs_the_file() {
        let dir = tempfile::tempdir().unwrap();

        for command in [
            CommandId::Create,
            CommandId::Apply,
            CommandId::Finalize,
            CommandId::List,
            CommandId::Status,
        ] {
            let error = Context::for_command(command, dir.path(), None)
                .expect_err(&format!("{command:?} needs edda.yaml"));

            assert_eq!(error.code, E_CONFIG, "message: {}", error.message);
            assert_eq!(error.code.as_i32(), 3);
        }
    }

    #[test]
    fn for_command_runs_without_a_file_it_never_reads_or_that_it_creates() {
        let dir = tempfile::tempdir().unwrap();

        for command in [CommandId::Version, CommandId::Help, CommandId::Init] {
            let (config, root) =
                Context::for_command(command, dir.path(), None).unwrap_or_else(|err| {
                    panic!("{command:?} blocked by a missing file: {}", err.message)
                });

            assert_eq!(config, Config::default_for_dir(dir.path()));
            assert_eq!(root, dir.path());
        }
    }

    #[test]
    fn for_command_loads_the_file_of_a_command_that_needs_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_config(dir.path(), SPEC_YAML);

        let (config, root) = Context::for_command(CommandId::List, dir.path(), None).unwrap();

        assert_eq!(config, Config::load(&path).unwrap());
        assert_eq!(root, dir.path());
    }

    #[test]
    fn env_selects_its_own_config_file() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "edda: 2\n");
        std::fs::write(dir.path().join("prod.edda.yaml"), SPEC_YAML).unwrap();

        let (config, _) = Context::for_command(CommandId::List, dir.path(), Some("prod")).unwrap();

        assert_eq!(
            config,
            Config::load(&dir.path().join("prod.edda.yaml")).unwrap()
        );
    }

    #[test]
    fn missing_env_file_is_config_error_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), SPEC_YAML);

        let error = Context::for_command(CommandId::List, dir.path(), Some("prod")).unwrap_err();

        assert_eq!(error.code, E_CONFIG);
        assert!(
            error.message.contains("prod.edda.yaml"),
            "{}",
            error.message
        );
        assert_eq!(
            error.hint.as_deref(),
            Some("run `edda --env prod init` to create prod.edda.yaml")
        );
    }

    #[test]
    fn config_file_name_prefixes_the_env() {
        assert_eq!(config_file_name(None), "edda.yaml");
        assert_eq!(config_file_name(Some("staging")), "staging.edda.yaml");
    }

    #[test]
    fn env_names_are_plain_file_name_parts() {
        for ok in ["prod", "dev-2", "eu_west", "us.east"] {
            assert!(check_env_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", ".", "..", "../x", "a/b", "a\\b", ".x", "x.", "a b"] {
            assert!(check_env_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn for_command_checks_an_existing_file_even_for_init() {
        // A15: `init` never repairs a config it did not write.
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "edda: 2\n");

        let error = Context::for_command(CommandId::Init, dir.path(), None).unwrap_err();

        assert_eq!(error.code, E_CONFIG, "message: {}", error.message);
    }

    #[test]
    fn for_command_ignores_a_file_its_command_never_reads() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "edda: not-a-version\n");

        for command in [CommandId::Version, CommandId::Help] {
            assert!(
                Context::for_command(command, dir.path(), None).is_ok(),
                "{command:?} must not read edda.yaml"
            );
        }
    }

    #[test]
    fn yaml_string_round_trips_values_that_need_quotes() {
        let mut config = Config::default_for_dir(Path::new("/proj"));
        config.dir = "app #1".into();
        config.migration_table = "true".into();
        let dir = tempfile::tempdir().unwrap();

        let loaded = Config::load(&write_config(dir.path(), &config.to_yaml_string())).unwrap();

        assert_eq!(loaded, config);
    }

    #[test]
    fn d1_target_reads_the_selected_file() {
        let dir = tempfile::tempdir().unwrap();
        for (env, name) in [("prod", "app"), ("dev", "app-dev")] {
            std::fs::write(
                dir.path().join(config_file_name(Some(env))),
                format!("edda: 1\ndatabase: {{ backend: d1, d1: {{ account_id: acct, database_name: {name} }} }}\n"),
            )
            .unwrap();
        }
        for (env, name) in [("prod", "app"), ("dev", "app-dev")] {
            let (config, _) =
                Context::for_command(CommandId::Status, dir.path(), Some(env)).unwrap();
            let target = config.d1_target();
            assert_eq!(target.database_name, name);
            assert_eq!(target.account_id, "acct");
        }
    }

    #[test]
    fn token_env_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let absent = load_in(
            dir.path(),
            "edda: 1\ndatabase: { backend: d1, d1: { account_id: a, database_name: b } }\n",
        );
        assert_eq!(absent.d1_target().token_env, "CLOUDFLARE_API_TOKEN");
        let set = load_in(
            dir.path(),
            "edda: 1\ndatabase: { backend: d1, d1: { account_id: a, database_name: b, api_token_env: MY_TOKEN } }\n",
        );
        assert_eq!(set.d1_target().token_env, "MY_TOKEN");
    }

    #[test]
    fn existing_v1_file_still_loads() {
        let loaded = load_ok(SPEC_YAML);
        assert_eq!(loaded.database.d1.api_token_env, "");
        assert_eq!(loaded.database.d1.database_name, "app");
    }

    #[test]
    fn token_env_must_be_a_variable_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("edda.yaml"),
            "edda: 1\ndatabase: { backend: d1, d1: { account_id: a, database_name: b, api_token_env: \"x y\" } }\n",
        )
        .unwrap();
        let err = Config::load(&dir.path().join("edda.yaml")).unwrap_err();
        assert_eq!(err.code, E_CONFIG);
        assert!(err.message.contains("database.d1.api_token_env"), "{err}");
    }

    #[test]
    fn a_custom_token_env_round_trips_through_yaml() {
        let mut config = Config::default_for_dir(Path::new("."));
        config.database.d1.api_token_env = "D1_TOKEN".into();
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_in(dir.path(), &config.to_yaml_string()), config);
    }

    fn load_in(dir: &Path, yaml: &str) -> Config {
        let path = dir.join("edda.yaml");
        std::fs::write(&path, yaml).unwrap();
        Config::load(&path).unwrap()
    }
}
