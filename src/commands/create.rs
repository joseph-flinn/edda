//! `edda create` — the base migration of Design 3 and its `-f`/`-t` companions
//! (Req 18, 20, 21, 23, 24; Design 3.c, 3.d, 3.h).
//!
//! One invocation resolves the template backend over `edda.yaml` (Design 3.e), checks
//! everything it can before it touches the disk, and then writes
//! `{dir}/migrations/{NNNN}_{NAME}.sql` plus, when asked for, the transition and
//! finalization files that name it as their base.

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::cli::CreateArgs;
use crate::config::{Backend, CommandId, Config, Context};
use crate::db::BackendKind;
use crate::error::{Error, ErrorCode, Result};
use crate::migration::id;
use crate::migration::name::{Kind, MigrationName};
use crate::migration::scan::{ALL_FOLDERS, Folder, Inventory};
use crate::output::{self, Printer};
use crate::template;

/// The purpose comment of a transition file (Design 3.d).
const TRANSITION_NOTE: &str = "-- transition: idempotent, safe to re-run";

/// The purpose comment of a finalization file (Design 3.c, 4.f).
const FINALIZATION_NOTE: &str = "-- finalization: run once after the transition is verified";

/// One file this invocation wrote, relative to the project root.
#[derive(Debug)]
struct Created {
    kind: Kind,
    path: PathBuf,
}

/// `edda create` — one templated migration, its companions, and the alerts they earn.
pub fn create(args: &CreateArgs, env: Option<&str>, json: bool) -> Result<()> {
    let cwd =
        std::env::current_dir().map_err(|source| Error::io("the working directory", source))?;
    let created = run(args, &cwd, env)?;
    let printer = Printer::stdout(json);

    let advice = reminders(args);
    let mut human: Vec<String> = created.iter().map(announcement).collect();
    human.extend(advice.iter().map(|reminder| reminder.to_string()));
    printer.result(
        &human.join("\n"),
        json!({"ok": true,
               "created": created.iter().map(|file| file.path.display().to_string()).collect::<Vec<_>>()}),
    );
    if printer.is_json() {
        // Req 41: stdout holds the JSON object alone, so the advice goes to stderr.
        for reminder in advice {
            printer.log(reminder);
        }
    }

    Ok(())
}

/// Resolves the whole invocation, then writes the base migration and the companions it
/// was asked for, in that order.
fn run(args: &CreateArgs, cwd: &Path, env: Option<&str>) -> Result<Vec<Created>> {
    ensure_finalization_for_transition(args)?;

    let (config, root) = Context::for_command(CommandId::Create, cwd, env)?;
    let slug = migration_slug(args.name.as_deref())?;
    ensure_folders(&config, &root)?;

    let backend = config
        .with_backend_override(args.backend.map(Backend::from))
        .backend();
    let sql = template::migration_sql(template_kind(backend), &slug)?;

    let mut created = Vec::new();
    if let Err(err) = write_invocation(args, &config, &root, &slug, &sql, &mut created) {
        discard(&root, &created);
        return Err(err);
    }

    Ok(created)
}

/// Writes the base migration, then the transition and finalization files of Design 3.c
/// and 3.d.
///
/// Files are written base, transition, finalization, and each index is taken from the
/// inventory of the moment — so an index is never one this very invocation already used
/// (A14).
fn write_invocation(
    args: &CreateArgs,
    config: &Config,
    root: &Path,
    slug: &str,
    sql: &str,
    created: &mut Vec<Created>,
) -> Result<()> {
    let base = MigrationName {
        index: id::allocate(&Inventory::scan(root, config)?)?,
        kind: Kind::Migration,
        base_index: None,
        slug: slug.to_string(),
    };
    write_file(config, root, &base, args, sql, None, created)?;

    if args.include_transition_migration {
        // Req 23, Design 3.d: a transition is numbered exactly one above its base, so
        // the index is derived from the base rather than taken from the next free slot.
        let transition = MigrationName {
            index: id::transition_id_for(base.index)?,
            kind: Kind::Transition,
            base_index: Some(base.index),
            slug: slug.to_string(),
        };
        write_file(
            config,
            root,
            &transition,
            args,
            sql,
            Some(TRANSITION_NOTE),
            created,
        )?;
    }

    if args.include_finalization_migration {
        // Design 4.f reserves the finalization index at creation time, and A14 takes it
        // from an inventory that already counts the base (and the transition above): a
        // fresh scan, so `-f` gives base `YYYY` then finalize `YYYY+1`, and `-t -f`
        // gives `YYYY`, `YYYY+1`, `YYYY+2`.
        let finalization = MigrationName {
            index: id::allocate(&Inventory::scan(root, config)?)?,
            kind: Kind::Finalization,
            base_index: Some(base.index),
            slug: slug.to_string(),
        };
        write_file(
            config,
            root,
            &finalization,
            args,
            sql,
            Some(FINALIZATION_NOTE),
            created,
        )?;
    }

    Ok(())
}

/// Writes one migration of `kind` to its own folder and records it as created.
fn write_file(
    config: &Config,
    root: &Path,
    name: &MigrationName,
    args: &CreateArgs,
    sql: &str,
    note: Option<&str>,
    created: &mut Vec<Created>,
) -> Result<()> {
    let path = folder_of(name.kind)
        .dir(config, root)
        .join(name.file_name());
    write_new(&path, &template_text(name, args, sql, note))?;

    created.push(Created {
        kind: name.kind,
        path: path.strip_prefix(root).unwrap_or(&path).to_path_buf(),
    });

    Ok(())
}

/// Removes what this invocation wrote: a create that fails halfway leaves neither a
/// companion nor its base behind (Req 37, 38). The failure already decided the exit
/// code, so a file that will not go away cannot change it.
fn discard(root: &Path, created: &[Created]) {
    for file in created.iter().rev() {
        let _ = std::fs::remove_file(root.join(&file.path));
    }
}

/// `-t` never stands alone: a transition needs the finalization that ends it (Design 3.d).
fn ensure_finalization_for_transition(args: &CreateArgs) -> Result<()> {
    if args.include_transition_migration && !args.include_finalization_migration {
        return Err(Error::with_hint(
            ErrorCode::E_USAGE,
            "`--include-transition-migration` (`-t`) needs `--include-finalization-migration` (`-f`)",
            "edda create NAME --include-transition-migration --include-finalization-migration",
        ));
    }

    Ok(())
}

/// The alert each created file announces itself with (Design 3.c, 3.d).
fn announcement(file: &Created) -> String {
    let kind = match file.kind {
        Kind::Transition => "created transition migration",
        Kind::Finalization => "created finalization migration",
        Kind::Migration | Kind::Migrator => "created",
    };

    output::file_line(kind, file.path.display())
}

/// What a run that wrote a transition owes its author (Design 3.d, 3.h).
fn reminders(args: &CreateArgs) -> Vec<&'static str> {
    if !args.include_transition_migration {
        return Vec::new();
    }

    let mut lines = vec!["transition migrations must be idempotent"];
    if !args.no_transaction {
        lines.push(
            "consider --no-transaction for long backfills (a single transaction may lock the table)",
        );
    }

    lines
}

/// The folder a kind of migration lives in (Design 1.c).
fn folder_of(kind: Kind) -> Folder {
    match kind {
        Kind::Transition => Folder::TransitionMigrations,
        Kind::Finalization => Folder::FinalizationMigrations,
        Kind::Migration | Kind::Migrator => Folder::Migrations,
    }
}

/// The file contents: the header block of the T300 grammar, the purpose comment of a
/// companion inside that same block, then the backend scaffold.
fn template_text(name: &MigrationName, args: &CreateArgs, sql: &str, note: Option<&str>) -> String {
    let header = template::header(name.index, args.no_transaction);
    match note {
        // `header` ends in the blank line that closes the comment block, so the comment
        // is inserted before it and stays part of the block `Header::parse` reads.
        Some(note) => format!(
            "{}{note}\n\n{sql}",
            header.strip_suffix('\n').unwrap_or(&header)
        ),
        None => format!("{header}{sql}"),
    }
}

/// `NAME` as the slug of a plain migration.
///
/// The name is checked by round-tripping the file it would produce through
/// [`MigrationName`], so `[a-z0-9_]+` and the reserved `transition`/`finalize` tokens
/// have exactly one definition (Req 21).
pub(crate) fn migration_slug(raw: Option<&str>) -> Result<String> {
    let candidate = MigrationName {
        index: 0,
        kind: Kind::Migration,
        base_index: None,
        slug: raw.unwrap_or_default().to_string(),
    };

    if MigrationName::parse(&candidate.file_name()).is_ok_and(|parsed| parsed == candidate) {
        return Ok(candidate.slug);
    }

    Err(Error::with_hint(
        ErrorCode::E_USAGE,
        format!("`{}` is not a migration name", raw.unwrap_or("<missing>")),
        "a name is `snake_case`: `[a-z0-9_]+`, e.g. `add_users`",
    ))
}

/// The three folders of Design 1.c; a missing one means nothing was initialized here
/// (Req 33, Design 3.i).
fn ensure_folders(config: &Config, root: &Path) -> Result<()> {
    for folder in ALL_FOLDERS {
        let dir = folder.dir(config, root);
        if !dir.is_dir() {
            return Err(Error::with_hint(
                ErrorCode::E_NOT_INITIALIZED,
                format!(
                    "project is not initialized: `{}` does not exist",
                    dir.display()
                ),
                "edda init",
            ));
        }
    }

    Ok(())
}

/// The template backend for a configured backend: the same three backends, two types.
fn template_kind(backend: Backend) -> BackendKind {
    match backend {
        Backend::Sqlite => BackendKind::Sqlite,
        Backend::Postgres => BackendKind::Postgres,
        Backend::D1 => BackendKind::D1,
    }
}

/// Writes `contents` to a path that must not exist yet: a created migration is never
/// replaced (Req 38).
fn write_new(path: &Path, contents: &str) -> Result<()> {
    if path.exists() {
        return Err(Error::with_hint(
            ErrorCode::E_IO,
            format!("`{}` already exists", path.display()),
            "`edda create` never overwrites: give the migration another name",
        ));
    }

    std::fs::write(path, contents).map_err(|source| Error::io(path.display(), source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::BackendFlag;
    use crate::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
    use crate::migration::header::Header;

    /// A project `edda init` has laid out: config, the three folders and the migrator.
    fn initialized() -> tempfile::TempDir {
        let project = tempfile::tempdir().expect("temp project");
        let config = Config::default_for_dir(project.path());
        std::fs::write(
            project.path().join(crate::config::CONFIG_FILE),
            config.to_yaml_string(),
        )
        .expect("write edda.yaml");

        for folder in [MIGRATIONS_FOLDER, TRANSITION_FOLDER, FINALIZATION_FOLDER] {
            std::fs::create_dir(project.path().join(folder)).expect("create folder");
        }
        std::fs::write(
            project
                .path()
                .join(MIGRATIONS_FOLDER)
                .join("0000_init_migrator.sql"),
            "CREATE TABLE IF NOT EXISTS edda_migrations (name TEXT);\n",
        )
        .expect("write migrator");

        project
    }

    fn args(name: Option<&str>) -> CreateArgs {
        CreateArgs {
            name: name.map(str::to_string),
            backend: None,
            include_finalization_migration: false,
            include_transition_migration: false,
            no_transaction: false,
        }
    }

    fn created(project: &Path, relative: &str) -> String {
        std::fs::read_to_string(project.join(relative)).expect("read created migration")
    }

    /// The relative path of the one file a run wrote.
    fn sole_file(project: &Path, args: &CreateArgs) -> PathBuf {
        let files = run(args, project, None).expect("create");
        assert_eq!(files.len(), 1, "expected a single created file");
        files[0].path.clone()
    }

    fn files_in(project: &Path, folder: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(project.join(folder))
            .expect("read folder")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn writes_the_next_index_with_the_sqlite_template() {
        let project = initialized();
        let relative = sole_file(project.path(), &args(Some("add_users")));

        assert_eq!(relative, PathBuf::from("migrations/0001_add_users.sql"));
        let text = created(project.path(), "migrations/0001_add_users.sql");
        assert!(text.starts_with("-- Migration number: 0001        "));
        assert!(text.contains("SQLite migration"), "{text}");
        assert_eq!(
            files_in(project.path(), MIGRATIONS_FOLDER),
            ["0000_init_migrator.sql", "0001_add_users.sql"]
        );
    }

    #[test]
    fn the_file_round_trips_through_the_grammar_and_header() {
        let project = initialized();
        let relative = sole_file(project.path(), &args(Some("add_users")));
        let file_name = relative
            .file_name()
            .expect("file name")
            .to_string_lossy()
            .into_owned();

        let parsed = MigrationName::parse(&file_name).expect("grammar");
        assert_eq!(parsed.kind, Kind::Migration);
        assert_eq!(parsed.index, 1);

        let header = Header::parse(
            &created(project.path(), &relative.to_string_lossy()),
            &file_name,
        )
        .expect("header");
        assert_eq!(header.migration_number, Some(1));
        assert!(!header.no_transaction());
    }

    #[test]
    fn the_index_keeps_counting_past_what_is_there() {
        let project = initialized();
        for name in ["0001_a.sql", "0002_b.sql"] {
            std::fs::write(
                project.path().join(MIGRATIONS_FOLDER).join(name),
                "SELECT 1;\n",
            )
            .expect("write migration");
        }

        let relative = sole_file(project.path(), &args(Some("c")));

        assert_eq!(relative, PathBuf::from("migrations/0003_c.sql"));
    }

    #[test]
    fn a_d_override_resolves_before_the_backend_is_refused() {
        let config = Config::default_for_dir(Path::new("."));
        assert_eq!(config.backend(), Backend::Sqlite);

        for flag in [BackendFlag::Postgres, BackendFlag::D1] {
            let overridden = config.with_backend_override(Some(Backend::from(flag)));

            assert_eq!(overridden.backend(), Backend::from(flag));
            let err = template::migration_sql(template_kind(overridden.backend()), "add_users")
                .expect_err("only sqlite has a template (A18)");
            assert_eq!(err.code, ErrorCode::E_BACKEND);
            assert!(err.message.contains("is not supported yet"), "{err}");
        }

        assert!(
            template::migration_sql(
                template_kind(
                    config
                        .with_backend_override(Some(Backend::Sqlite))
                        .backend()
                ),
                "add_users",
            )
            .is_ok(),
            "`-d sqlite` still generates files"
        );
    }

    #[test]
    fn an_unsupported_template_backend_writes_no_file() {
        let project = initialized();
        let mut args = args(Some("add_users"));
        args.backend = Some(BackendFlag::Postgres);

        let err = run(&args, project.path(), None).expect_err("postgres is [future] (A18)");

        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert_eq!(
            files_in(project.path(), MIGRATIONS_FOLDER),
            ["0000_init_migrator.sql"]
        );
    }

    #[test]
    fn missing_folders_ask_for_edda_init() {
        let project = tempfile::tempdir().expect("temp project");
        std::fs::write(
            project.path().join(crate::config::CONFIG_FILE),
            Config::default_for_dir(project.path()).to_yaml_string(),
        )
        .expect("write config");

        let err = run(&args(Some("add_users")), project.path(), None)
            .expect_err("no folders means nothing was initialized");

        assert_eq!(err.code, ErrorCode::E_NOT_INITIALIZED);
        assert_eq!(err.hint.as_deref(), Some("edda init"));
        assert!(!project.path().join(MIGRATIONS_FOLDER).exists());
    }

    #[test]
    fn a_missing_or_ungrammatical_name_is_a_usage_error() {
        let project = initialized();

        for name in [
            None,
            Some(""),
            Some("Add Users"),
            Some("add-users"),
            Some("add Users"),
        ] {
            let err = run(&args(name), project.path(), None)
                .expect_err(&format!("`{name:?}` is a usage error"));

            assert_eq!(err.code, ErrorCode::E_USAGE, "{name:?}");
            assert_eq!(
                files_in(project.path(), MIGRATIONS_FOLDER),
                ["0000_init_migrator.sql"],
                "{name:?}"
            );
        }
    }

    #[test]
    fn a_reserved_token_is_not_a_plain_migration_name() {
        let project = initialized();

        for name in ["transition_users", "finalize_users", "init_migrator"] {
            let err = run(&args(Some(name)), project.path(), None)
                .expect_err("`{name}` names a companion or the migrator");

            assert_eq!(err.code, ErrorCode::E_USAGE, "{name}");
        }
    }

    #[test]
    fn an_exhausted_index_space_writes_no_file() {
        let project = initialized();
        std::fs::write(
            project.path().join(MIGRATIONS_FOLDER).join("9999_x.sql"),
            "SELECT 1;\n",
        )
        .expect("write migration");

        let err = run(&args(Some("last_one")), project.path(), None)
            .expect_err("next_id would pass 9999 (Req 37)");

        assert_eq!(err.code, ErrorCode::E_ID_SPACE_EXHAUSTED);
        assert_eq!(
            files_in(project.path(), MIGRATIONS_FOLDER),
            ["0000_init_migrator.sql", "9999_x.sql"]
        );
    }

    #[test]
    fn an_existing_path_is_never_overwritten() {
        let project = initialized();
        // A directory the scan ignores, so index 1 is free but the path is taken.
        std::fs::create_dir(
            project
                .path()
                .join(MIGRATIONS_FOLDER)
                .join("0001_add_users.sql"),
        )
        .expect("create blocking directory");

        let err = run(&args(Some("add_users")), project.path(), None)
            .expect_err("create never replaces a path");

        assert_eq!(err.code, ErrorCode::E_IO);
    }

    #[test]
    fn no_transaction_lands_in_the_header_of_the_base_file() {
        let project = initialized();
        let mut args = args(Some("add_users"));
        args.no_transaction = true;

        let relative = sole_file(project.path(), &args);
        let text = created(project.path(), &relative.to_string_lossy());

        assert_eq!(
            text.lines().nth(1),
            Some("-- edda: no-transaction"),
            "{text}"
        );
    }

    fn companion_args(name: &str) -> CreateArgs {
        CreateArgs {
            include_finalization_migration: true,
            ..args(Some(name))
        }
    }

    #[test]
    fn finalization_takes_the_index_the_base_just_used_up() {
        let project = initialized();

        let files = run(&companion_args("add_users"), project.path(), None).expect("-f");

        assert_eq!(
            files
                .iter()
                .map(|file| file.path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            [
                "migrations/0001_add_users.sql",
                "finalization_migrations/0002_finalize_0001_add_users.sql"
            ]
        );
    }

    #[test]
    fn a_companion_index_never_repeats_a_file_written_earlier_in_the_run() {
        let project = initialized();
        let mut args = companion_args("add_users");
        args.include_transition_migration = true;

        let files = run(&args, project.path(), None).expect("-t -f");

        assert_eq!(
            files
                .iter()
                .map(|file| file.path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            [
                "migrations/0001_add_users.sql",
                "transition_migrations/0002_transition_0001_add_users.sql",
                "finalization_migrations/0003_finalize_0001_add_users.sql"
            ]
        );
    }

    #[test]
    fn a_companion_is_written_to_its_own_folder_with_its_own_grammar() {
        let project = initialized();
        let mut args = companion_args("add_users");
        args.include_transition_migration = true;

        let files = run(&args, project.path(), None).expect("-t -f");

        for file in &files {
            let file_name = file
                .path
                .file_name()
                .expect("file name")
                .to_string_lossy()
                .into_owned();
            let parsed = MigrationName::parse(&file_name).expect("grammar");
            assert_eq!(parsed.kind, file.kind, "{}", file.path.display());
            let folder = file
                .path
                .parent()
                .expect("folder")
                .to_string_lossy()
                .into_owned();
            assert_eq!(folder, folder_of(file.kind).as_str());
        }

        let transition = created(
            project.path(),
            "transition_migrations/0002_transition_0001_add_users.sql",
        );
        assert!(transition.contains(TRANSITION_NOTE), "{transition}");
        let finalization = created(
            project.path(),
            "finalization_migrations/0003_finalize_0001_add_users.sql",
        );
        assert!(finalization.contains(FINALIZATION_NOTE), "{finalization}");

        let header = Header::parse(&finalization, "0003_finalize_0001_add_users.sql")
            .expect("header still parses with its purpose comment");
        assert_eq!(header.migration_number, Some(3));
    }

    #[test]
    fn a_transition_without_finalization_is_refused_before_any_file() {
        let project = initialized();
        let mut args = args(Some("add_users"));
        args.include_transition_migration = true;

        let err = run(&args, project.path(), None).expect_err("-t alone is a usage error");

        assert_eq!(err.code, ErrorCode::E_USAGE);
        assert!(
            err.message.contains("--include-transition-migration")
                && err.message.contains("--include-finalization-migration"),
            "{err}"
        );
        assert_eq!(
            files_in(project.path(), MIGRATIONS_FOLDER),
            ["0000_init_migrator.sql"]
        );
        assert!(files_in(project.path(), TRANSITION_FOLDER).is_empty());
        assert!(files_in(project.path(), FINALIZATION_FOLDER).is_empty());
    }

    #[test]
    fn a_companion_that_cannot_be_written_takes_the_base_with_it() {
        let project = initialized();
        // The scan ignores directories, so the transition index is free while its path
        // is taken.
        std::fs::create_dir(
            project
                .path()
                .join(TRANSITION_FOLDER)
                .join("0002_transition_0001_add_users.sql"),
        )
        .expect("create blocking directory");
        let mut args = companion_args("add_users");
        args.include_transition_migration = true;

        let err = run(&args, project.path(), None)
            .expect_err("a companion that cannot be written is E_IO");

        assert_eq!(err.code, ErrorCode::E_IO);
        assert_eq!(
            files_in(project.path(), MIGRATIONS_FOLDER),
            ["0000_init_migrator.sql"],
            "the base file is removed with the companion that failed"
        );
        assert!(files_in(project.path(), FINALIZATION_FOLDER).is_empty());
    }

    #[test]
    fn a_transition_overflow_leaves_no_base_behind() {
        let project = initialized();
        std::fs::write(
            project.path().join(MIGRATIONS_FOLDER).join("9998_x.sql"),
            "SELECT 1;\n",
        )
        .expect("write migration");
        let mut args = companion_args("y");
        args.include_transition_migration = true;

        let err = run(&args, project.path(), None)
            .expect_err("the transition of 9999 has no index (Req 37)");

        assert_eq!(err.code, ErrorCode::E_ID_SPACE_EXHAUSTED);
        assert_eq!(
            files_in(project.path(), MIGRATIONS_FOLDER),
            ["0000_init_migrator.sql", "9998_x.sql"]
        );
        assert!(files_in(project.path(), TRANSITION_FOLDER).is_empty());
        assert!(files_in(project.path(), FINALIZATION_FOLDER).is_empty());
    }

    #[test]
    fn only_a_transition_run_gives_the_idempotence_and_transaction_reminders() {
        assert!(reminders(&args(Some("a"))).is_empty());

        let transition = reminders(&{
            let mut args = companion_args("a");
            args.include_transition_migration = true;
            args
        });
        assert_eq!(transition.len(), 2, "{transition:?}");
        assert_eq!(transition[0], "transition migrations must be idempotent");
        assert!(transition[1].contains("--no-transaction"), "{transition:?}");

        let mut opted_out = companion_args("a");
        opted_out.include_transition_migration = true;
        opted_out.no_transaction = true;
        assert_eq!(
            reminders(&opted_out),
            ["transition migrations must be idempotent"]
        );
    }
}
