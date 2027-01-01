//! Command-line entry point: argument parsing and dispatch.
//!
//! Parsing has no behaviour behind it: usage errors are decided here, before
//! `edda.yaml` is read or a connection is opened (Req 29, A20), and every clap
//! parser failure is mapped through [`ErrorCode::E_USAGE`] so `edda` — not clap's
//! own exit path — chooses the exit code (Req 26).

use std::ffi::OsString;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::commands;
use crate::config::{Backend, CommandId, Context, check_env_name};
use crate::error::{Error, ErrorCode, Result};
use crate::signal;

/// A database backend named with `create -d`.
///
/// Mirrors [`crate::config::Backend`]; kept separate because the flag only names
/// a template (Design 3.a) while the config type carries connection settings.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[value(rename_all = "lower")]
pub enum BackendFlag {
    Sqlite,
    Postgres,
    D1,
}

impl From<BackendFlag> for Backend {
    fn from(flag: BackendFlag) -> Self {
        match flag {
            BackendFlag::Sqlite => Backend::Sqlite,
            BackendFlag::Postgres => Backend::Postgres,
            BackendFlag::D1 => Backend::D1,
        }
    }
}

/// Top level of the `edda` CLI.
#[derive(Parser, Debug)]
#[command(
    name = "edda",
    about = "A database migrator that supports evolutionary database design.",
    version
)]
pub struct Cli {
    /// Emit machine-readable JSON instead of human-readable output (A21).
    #[arg(long, global = true)]
    pub json: bool,

    /// Read `<ENV>.edda.yaml` instead of `edda.yaml`, for any backend
    #[arg(long, global = true, value_name = "ENV", value_parser = parse_env)]
    pub env: Option<String>,

    #[command(subcommand)]
    pub command: Command,
}

/// Every command `edda` accepts (Req 2, Design 1-7).
#[derive(Subcommand, Debug)]
pub enum Command {
    /// Set up the migration folders, edda.yaml and the migrations table script
    Init(InitArgs),
    /// Create a templated migration
    Create(CreateArgs),
    /// Apply the pending migrations and transition migrations
    Apply(ApplyArgs),
    /// Move the transition and finalization migrations of an index into migrations
    Finalize(FinalizeArgs),
    /// List the local migrations across the three folders
    List,
    /// Compare the local migrations with the migrations table
    Status(StatusArgs),
    /// Print the version of this binary
    Version,
}

impl From<&Command> for CommandId {
    fn from(command: &Command) -> Self {
        match command {
            Command::Init(_) => CommandId::Init,
            Command::Create(_) => CommandId::Create,
            Command::Apply(_) => CommandId::Apply,
            Command::Finalize(_) => CommandId::Finalize,
            Command::List => CommandId::List,
            Command::Status(_) => CommandId::Status,
            Command::Version => CommandId::Version,
        }
    }
}

#[derive(Args, Debug)]
pub struct InitArgs {
    /// Directory that holds the migrations; overrides `dir` in edda.yaml
    #[arg(long)]
    pub dir: Option<std::path::PathBuf>,

    /// D1 only: import the migrations wrangler applied, from its migrations table
    #[arg(
        long,
        value_name = "TABLE",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = crate::config::DEFAULT_WRANGLER_TABLE,
        value_parser = wrangler_table,
    )]
    pub import_wrangler: Option<String>,
}

/// `--import-wrangler=<table>` is embedded in SQL, so it must be a plain identifier.
fn wrangler_table(value: &str) -> std::result::Result<String, String> {
    if crate::config::is_table_name(value) {
        Ok(value.to_string())
    } else {
        Err(format!(
            "`{value}` is not a table name: expected `[A-Za-z_][A-Za-z0-9_]*`"
        ))
    }
}

#[derive(Args, Debug)]
pub struct CreateArgs {
    /// Name of the migration, without index or extension
    pub name: Option<String>,

    /// Migration template to use; overrides the configured backend
    #[arg(short = 'd', long, value_enum)]
    pub backend: Option<BackendFlag>,

    /// Also create the matching finalization migration
    #[arg(short = 'f', long)]
    pub include_finalization_migration: bool,

    /// Also create the matching transition migration (Req: Design 3.d)
    #[arg(short = 't', long, requires = "include_finalization_migration")]
    pub include_transition_migration: bool,

    /// Mark the created files to run outside a transaction
    #[arg(long)]
    pub no_transaction: bool,
}

#[derive(Args, Debug)]
pub struct ApplyArgs {
    /// Print the plan without touching the database
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Args, Debug)]
pub struct FinalizeArgs {
    /// Index of the migration to finalize
    pub id: String,
}

#[derive(Args, Debug)]
pub struct StatusArgs {
    /// Fail when migrations or transitions are queued
    #[arg(long)]
    pub fail_on_pending: bool,
}

fn parse_env(value: &str) -> std::result::Result<String, String> {
    check_env_name(value).map(|()| value.to_string())
}

/// Parse the real argv and run the command it names.
pub fn run() -> Result<()> {
    run_from(std::env::args_os())
}

/// Parse `args` (argv, starting with the program name) and run the command it names.
///
/// `--help`/`--version` render to stdout and succeed without dispatching (Req 28);
/// any other clap failure is a usage error, raised before anything reads config
/// or opens a connection (Req 29, A20).
pub fn run_from<I, T>(args: I) -> Result<()>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(err) if err.use_stderr() => return Err(usage_error(err)),
        Err(err) => {
            print!("{err}");
            return Ok(());
        }
    };

    run_parsed(&cli)
}

/// Runs a parsed command behind the interrupt checkpoint of Req 40.
///
/// The handler is installed after parsing so a usage error never depends on it, and
/// an interrupt seen at any point decides the exit code — 130 (Req 26) — whatever
/// the command itself returned.
pub fn run_parsed(cli: &Cli) -> Result<()> {
    let interrupt = signal::Interrupt::install()?;
    signal::block_when_requested(&interrupt)?;
    let outcome = dispatch(cli);
    interrupt.check()?;
    outcome
}

/// clap's own parser failures are usage errors: `edda` picks the exit code, clap
/// never gets to call `exit` (Req 26, Design 9).
fn usage_error(err: clap::Error) -> Error {
    Error::new(ErrorCode::E_USAGE, err.to_string())
}

/// Send a parsed command to its implementation, passing the `--json` flag from A21.
///
/// The checks every command shares run first, from the one requirement table: clap
/// decided usage (2), [`Context::for_command`] decides config (3), and only then does
/// the command run (A8). `create` additionally resolves `-d` over `edda.yaml`
/// (Design 3.e) and refuses a backend it does not implement before it can write a
/// file (A18).
pub fn dispatch(cli: &Cli) -> Result<()> {
    check_argument_usage(&cli.command)?;

    let cwd =
        std::env::current_dir().map_err(|source| Error::io("the working directory", source))?;
    let env = cli.env.as_deref();
    let (config, _root) = Context::for_command(CommandId::from(&cli.command), &cwd, env)?;

    match &cli.command {
        Command::Init(args) => commands::init(args, env, cli.json),
        Command::Create(args) => {
            let backend = config
                .with_backend_override(args.backend.map(Backend::from))
                .backend();
            ensure_supported_backend(backend)?;

            commands::create(args, env, cli.json)
        }
        Command::Apply(args) => commands::apply(args, env, cli.json),
        Command::Finalize(args) => commands::finalize(args, env, cli.json),
        Command::List => commands::list(env, cli.json),
        Command::Status(args) => commands::status(args, env, cli.json),
        Command::Version => commands::version(cli.json),
    }
}

/// The usage errors clap cannot decide (Req 29): both values are free-form text, so a
/// missing `create` name and a non-index `finalize` ID are rejected here, before
/// `edda.yaml` is read, using the commands' own parsers so the grammar stays defined once.
fn check_argument_usage(command: &Command) -> Result<()> {
    match command {
        Command::Create(args) => {
            commands::create::migration_slug(args.name.as_deref())?;
            Ok(())
        }
        Command::Finalize(args) => {
            commands::finalize::base_index(&args.id)?;
            Ok(())
        }
        _ => Ok(()),
    }
}

/// SQLite is the only backend `edda` implements, so naming another one stops the
/// command where it stands, with nothing written (A18, Req 5 and 6 are `[future]`).
fn ensure_supported_backend(backend: Backend) -> Result<()> {
    if matches!(backend, Backend::Sqlite | Backend::D1) {
        return Ok(());
    }

    Err(Error::with_hint(
        ErrorCode::E_BACKEND,
        format!(
            "backend `{}` is not supported yet: edda implements `{}` and `{}` only",
            backend.name(),
            Backend::Sqlite.name(),
            Backend::D1.name(),
        ),
        format!(
            "create with `-d {}` or `-d {}`",
            Backend::Sqlite.name(),
            Backend::D1.name()
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(argv: &[&str]) -> Cli {
        Cli::try_parse_from(argv)
            .unwrap_or_else(|err| panic!("`edda {}` failed: {err}", argv[1..].join(" ")))
    }

    /// Runs the real entry point so the assertion covers clap routing, not just
    /// the parser: a stub command would fail with `E_ERROR`, usage with `E_USAGE`.
    fn run_failure(argv: &[&str]) -> Error {
        match run_from(argv) {
            Ok(()) => panic!(
                "`edda {}` ran, but should be a usage error",
                argv[1..].join(" ")
            ),
            Err(err) => err,
        }
    }

    #[test]
    fn every_subcommand_parses() {
        assert!(matches!(
            parsed(&["edda", "init", "--dir", "db/migrations"]).command,
            Command::Init(InitArgs {
                dir: Some(dir),
                import_wrangler: None,
            }) if dir == std::path::Path::new("db/migrations")
        ));
        assert!(matches!(parsed(&["edda", "list"]).command, Command::List));
        assert!(matches!(
            parsed(&["edda", "version"]).command,
            Command::Version
        ));
        assert!(matches!(
            parsed(&["edda", "finalize", "0007"]).command,
            Command::Finalize(FinalizeArgs { id }) if id == "0007"
        ));

        let Command::Apply(apply) = parsed(&["edda", "apply", "--dry-run"]).command else {
            panic!("expected apply");
        };
        assert!(apply.dry_run);

        let Command::Status(status) = parsed(&["edda", "status", "--fail-on-pending"]).command
        else {
            panic!("expected status");
        };
        assert!(status.fail_on_pending);

        let Command::Create(create) = parsed(&[
            "edda",
            "create",
            "add_orders",
            "-d",
            "postgres",
            "-f",
            "-t",
            "--no-transaction",
        ])
        .command
        else {
            panic!("expected create");
        };
        assert_eq!(create.name.as_deref(), Some("add_orders"));
        assert_eq!(create.backend, Some(BackendFlag::Postgres));
        assert!(create.include_finalization_migration);
        assert!(create.include_transition_migration);
        assert!(create.no_transaction);
    }

    #[test]
    fn create_flags_default_to_off() {
        let Command::Create(create) = parsed(&["edda", "create"]).command else {
            panic!("expected create");
        };

        assert_eq!(create.name, None);
        assert_eq!(create.backend, None);
        assert!(!create.include_finalization_migration);
        assert!(!create.include_transition_migration);
        assert!(!create.no_transaction);
    }

    #[test]
    fn json_is_accepted_by_every_subcommand() {
        for argv in [
            &["edda", "--json", "version"][..],
            &["edda", "init", "--json"][..],
            &["edda", "create", "--json"][..],
            &["edda", "apply", "--json"][..],
            &["edda", "finalize", "1", "--json"][..],
            &["edda", "list", "--json"][..],
            &["edda", "status", "--json"][..],
        ] {
            assert!(
                parsed(argv).json,
                "`edda {}` lost --json",
                argv[1..].join(" ")
            );
        }
    }

    #[test]
    fn env_is_accepted_by_every_subcommand() {
        for argv in [
            &["edda", "--env", "prod", "init"][..],
            &["edda", "create", "--env", "prod"][..],
            &["edda", "apply", "--env", "prod"][..],
            &["edda", "finalize", "1", "--env", "prod"][..],
            &["edda", "list", "--env", "prod"][..],
            &["edda", "status", "--env", "prod"][..],
        ] {
            assert_eq!(
                parsed(argv).env.as_deref(),
                Some("prod"),
                "`edda {}` lost --env",
                argv[1..].join(" ")
            );
        }
        assert_eq!(parsed(&["edda", "list"]).env, None);
    }

    #[test]
    fn env_must_name_a_file_in_the_project_root() {
        for env in ["", "../prod", "a/b", ".hidden", "prod.", "pr od"] {
            let err = run_failure(&["edda", "list", "--env", env]);
            assert_eq!(err.code, ErrorCode::E_USAGE, "--env {env:?}");
        }
    }

    #[test]
    fn usage_errors_map_to_e_usage() {
        for argv in [
            vec!["edda"],
            vec!["edda", "bogus"],
            vec!["edda", "apply", "--bogus-flag"],
            vec!["edda", "finalize"],
            vec!["edda", "create", "-d", "mysql"],
            vec!["edda", "create", "-t"],
        ] {
            let err = run_failure(&argv);
            assert_eq!(err.code, ErrorCode::E_USAGE, "`edda {}`", argv.join(" "));
            assert_eq!(err.code.as_i32(), 2);
        }
    }

    #[test]
    fn transition_migration_requires_finalization() {
        let err = run_failure(&["edda", "create", "-t"]);
        assert!(
            err.message.contains("include-finalization-migration"),
            "message should name the missing flag, got: {}",
            err.message
        );

        let Command::Create(create) = parsed(&["edda", "create", "-f", "-t"]).command else {
            panic!("expected create");
        };
        assert!(create.include_transition_migration);
    }

    #[test]
    fn help_and_version_exit_zero() {
        for argv in [
            &["edda", "--help"][..],
            &["edda", "-h"][..],
            &["edda", "apply", "--help"][..],
            &["edda", "--version"][..],
        ] {
            assert!(
                run_from(argv).is_ok(),
                "`edda {}` should render and succeed",
                argv[1..].join(" ")
            );
        }
    }

    #[test]
    fn every_subcommand_has_a_requirement_row() {
        for (argv, expected) in [
            (vec!["edda", "init"], CommandId::Init),
            (vec!["edda", "create", "add_orders"], CommandId::Create),
            (vec!["edda", "apply"], CommandId::Apply),
            (vec!["edda", "finalize", "0007"], CommandId::Finalize),
            (vec!["edda", "list"], CommandId::List),
            (vec!["edda", "status"], CommandId::Status),
            (vec!["edda", "version"], CommandId::Version),
        ] {
            let cli = Cli::try_parse_from(&argv).expect("parses");

            assert_eq!(CommandId::from(&cli.command), expected, "{argv:?}");
        }
    }

    #[test]
    fn unsupported_backends_are_refused_by_name() {
        assert!(ensure_supported_backend(Backend::Sqlite).is_ok());
        assert!(ensure_supported_backend(Backend::D1).is_ok());

        let backend = Backend::Postgres;
        let err = ensure_supported_backend(backend).expect_err("postgres is not implemented");

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert_eq!(err.code.as_i32(), 9);
        assert!(
            err.message.contains(backend.name()),
            "message must name the backend, got: {}",
            err.message
        );
    }

    #[test]
    fn backend_flag_maps_to_config_backend() {
        assert_eq!(Backend::from(BackendFlag::Sqlite), Backend::Sqlite);
        assert_eq!(Backend::from(BackendFlag::Postgres), Backend::Postgres);
        assert_eq!(Backend::from(BackendFlag::D1), Backend::D1);
    }
}
