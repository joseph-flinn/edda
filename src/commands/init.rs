//! `edda init` — the project layout of Design 1 (Req 10-12, 14, 17).
//!
//! `init` writes files and nothing else: it opens no connection and applies nothing.
//! The migrations table — and, for a brownfield project, the rows that mark the
//! migrations already on disk as applied (A16) — arrive when the `*_init_migrator.sql`
//! written here is applied later.
//!
//! Every refusal (Req 32, 37) is decided before the first byte is written, each file is
//! staged in a temp folder and `rename`d onto its path, and any failure removes what the
//! run created, so a failing `init` leaves no half-created tree and no partially written
//! file (Req 38).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

use crate::cli::InitArgs;
use crate::config::{self, CommandId, Config, Context, config_file_name};
use crate::db::MigrationRow;
use crate::db::ddl::{self, SeedRow};
use crate::error::{Error, ErrorCode, Result};
use crate::migration::id;
use crate::migration::name::{Kind, MigrationName};
use crate::migration::scan::{Folder, Inventory};
use crate::output::{self, Printer};
use crate::template;

/// Tail of the migrator file name, preceded by the index Design 1.d allocates for it.
const MIGRATOR_SUFFIX: &str = "init_migrator.sql";

/// Design 1.f: the seeded rows only protect a deploy that applies them on their own.
const STANDALONE_WARNING: &str =
    "init_migrator must be applied by itself before any other migration";

/// `--import-wrangler` hands the database over from wrangler to edda for good (A29).
const WRANGLER_NOTE: &str = "init_migrator imports the migrations wrangler applied: apply it by itself, \
    then stop using `wrangler d1 migrations apply` on this database";

/// What one `init` invocation did.
#[derive(Debug)]
struct Outcome {
    /// Created paths relative to the project root, in creation order.
    created: Vec<PathBuf>,
    /// Rows seeded into the migrator file; empty when the project was greenfield (A16).
    seeds: Vec<SeedRow>,
    /// The wrangler table imported from, with `--import-wrangler` (A29).
    wrangler_table: Option<String>,
}

/// Test-only (A24): the write step after which `init` fails, so the rollback of Req 38 is
/// testable without an unwritable disk. Unset or unmatched, `init` behaves normally.
const FAIL_AFTER: &str = "EDDA_TEST_FAIL_AFTER";

/// The write steps of [`Plan::commit`], in commit order, each named as [`FAIL_AFTER`]
/// names it.
#[derive(Clone, Copy)]
enum Step {
    Yaml,
    Folders,
    Sql,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Step::Yaml => "yaml",
            Step::Folders => "folders",
            Step::Sql => "sql",
        }
    }

    /// Fails once `self` is on disk, when `EDDA_TEST_FAIL_AFTER` names this step (A24).
    fn fail_if_requested(self) -> Result<()> {
        if std::env::var(FAIL_AFTER).is_ok_and(|step| step == self.name()) {
            return Err(Error::new(
                ErrorCode::E_IO,
                format!("`{FAIL_AFTER}={}` asked `init` to stop here", self.name()),
            ));
        }
        Ok(())
    }
}

/// `edda init` — writes the layout and reports each created path (Design 1, A2).
pub fn init(args: &InitArgs, env: Option<&str>, json: bool) -> Result<()> {
    let cwd =
        std::env::current_dir().map_err(|source| Error::io("the working directory", source))?;
    let outcome = initialize(args, &cwd, env)?;
    let printer = Printer::stdout(json);

    let created: Vec<String> = outcome
        .created
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    printer.result(
        &output::file_lines("created", &created).join("\n"),
        json!({"ok": true, "created": created}),
    );

    if outcome.wrangler_table.is_some() {
        printer.warn(WRANGLER_NOTE);
    } else if !outcome.seeds.is_empty() {
        // Req 41: stdout holds the JSON object alone, so the warning is always stderr.
        printer.warn(STANDALONE_WARNING);
    }

    Ok(())
}

/// Writes the layout of Design 1 under `cwd`, returning what was created, relative to
/// the project root, in creation order.
fn initialize(args: &InitArgs, cwd: &Path, env: Option<&str>) -> Result<Outcome> {
    // An absent `edda.yaml` is `init`'s own job (Req 31); an existing one that does not
    // load is exit 3 and is never repaired (A15).
    let (config, root) = Context::for_command(CommandId::Init, cwd, env)?;
    plan(&config, args, &root, &config_file_name(env))?.commit()
}

/// Reads everything the run needs and decides every path and every byte it will write,
/// so each refusal happens while the tree is still untouched (Req 32, 37; A20).
///
/// The already-initialized check comes first, then the index space: an exhausted
/// `next_id` is reported as exit 6 even though `init` could not have written the file
/// anyway. The folders are scanned with [`Inventory::scan_tolerant`] because creating
/// them is what `init` is for, so a project that holds only `migrations/` is brownfield
/// rather than broken.
fn plan(loaded: &Config, args: &InitArgs, root: &Path, config_file: &str) -> Result<Plan> {
    if args.import_wrangler.is_some() && loaded.backend() != config::Backend::D1 {
        return Err(Error::with_hint(
            ErrorCode::E_CONFIG,
            format!(
                "`--import-wrangler` needs `database.backend` to be `d1`, not `{}`",
                loaded.backend().name()
            ),
            "set `database.backend` to `d1` in the config file, then run `edda init` again",
        ));
    }

    if let Some(existing) = find_migrator(loaded, root) {
        return Err(Error::with_hint(
            ErrorCode::E_NOT_INITIALIZED,
            format!(
                "migrations already initialized: `{}`",
                loaded.migrations_dir(root).join(existing).display()
            ),
            "nothing to do; edda init may only be run once",
        ));
    }

    // `--dir` overrides `dir` for this run, and is recorded only in a config `init`
    // itself writes: an existing `edda.yaml` is never edited (A15).
    let writes_config = !root.join(config_file).is_file();
    let mut config = loaded.clone();
    if let Some(dir) = args.dir.as_deref() {
        let dir = Path::new(dir);
        Config::check_dir_value(&dir.to_string_lossy())?;
        if writes_config {
            config.dir = dir.to_string_lossy().into_owned();
        }
    }

    let inventory = Inventory::scan_tolerant(root, &config)?;
    let index = id::allocate(&inventory)?;
    let wrangler_table = args.import_wrangler.clone();
    let mut seeds = seed_rows(&inventory);
    if wrangler_table.is_some() {
        // Only what wrangler recorded as applied is imported, never every local file.
        seeds.retain(|row| row.is_transition);
    }
    let migrator = relative(
        root,
        &config.migrations_dir(root).join(migrator_file(index)),
    );

    Ok(Plan {
        root: root.to_path_buf(),
        config_file: PathBuf::from(config_file),
        yaml: writes_config.then(|| config.to_yaml_string()),
        folders: vec![
            config.migrations_dir(root),
            config.transition_dir(root),
            config.finalization_dir(root),
        ],
        migrator,
        sql: migrator_sql(
            index,
            config.table_name(),
            &seeds,
            wrangler_table.as_deref(),
        ),
        seeds,
        wrangler_table,
    })
}

/// The whole run decided up front: the paths to create, their contents, and the rows the
/// generated file seeds.
struct Plan {
    /// The project root: the folder holding `edda.yaml`, and the only place `init` writes.
    root: PathBuf,
    /// The config file `--env` selects, relative to the project root.
    config_file: PathBuf,
    /// The `edda.yaml` to write, `None` when the project already has one (A15).
    yaml: Option<String>,
    /// The three layout folders, absolute, in the order `init` reports them.
    folders: Vec<PathBuf>,
    /// The generated migrator file, relative to the project root.
    migrator: PathBuf,
    /// The bytes of that file.
    sql: String,
    seeds: Vec<SeedRow>,
    wrangler_table: Option<String>,
}

impl Plan {
    /// Puts the plan on disk: `edda.yaml`, the folders, then the generated file. Every
    /// file is staged in [`Staging`] and `rename`d into place, and a failure at any step
    /// removes everything this run created before the error is returned (Req 38).
    fn commit(&self) -> Result<Outcome> {
        let staging = Staging::new(&self.root)?;
        let (mut undo, mut created) = (Undo::default(), Vec::new());

        match self.write(&staging, &mut undo, &mut created) {
            Ok(()) => Ok(Outcome {
                created,
                seeds: self.seeds.clone(),
                wrangler_table: self.wrangler_table.clone(),
            }),
            Err(err) => {
                undo.rollback();
                Err(err)
            }
        }
    }

    fn write(&self, staging: &Staging, undo: &mut Undo, created: &mut Vec<PathBuf>) -> Result<()> {
        if let Some(yaml) = &self.yaml {
            self.publish(staging, &self.config_file, yaml, undo, created)?;
        }
        Step::Yaml.fail_if_requested()?;

        for folder in &self.folders {
            create_dir_tracked(folder, undo)?;
            created.push(relative(&self.root, folder));
        }
        Step::Folders.fail_if_requested()?;

        self.publish(staging, &self.migrator, &self.sql, undo, created)?;
        Step::Sql.fail_if_requested()
    }

    /// Stages one file and records its path as both created and undone.
    fn publish(
        &self,
        staging: &Staging,
        relative: &Path,
        bytes: &str,
        undo: &mut Undo,
        created: &mut Vec<PathBuf>,
    ) -> Result<()> {
        staging.publish(&self.root.join(relative), bytes.as_bytes())?;
        undo.push(self.root.join(relative));
        created.push(relative.to_path_buf());
        Ok(())
    }
}

/// The folder under the project root that each `init` file is written into before it is
/// `rename`d onto its real path: a write that dies halfway then leaves a stray file in a
/// folder nobody reads, never a truncated `edda.yaml` or migrator (Req 38).
struct Staging {
    dir: PathBuf,
}

impl Staging {
    fn new(root: &Path) -> Result<Staging> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = root.join(format!(".edda-init-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).map_err(|source| Error::io(root.display(), source))?;

        Ok(Staging { dir })
    }

    /// Writes `bytes` into the staging folder and `rename`s it onto `target`, which is
    /// never overwritten: a path that exists belongs to the user (A15). The staged name
    /// is the target's own, and the two files `init` writes can never share one.
    fn publish(&self, target: &Path, bytes: &[u8]) -> Result<()> {
        if target.symlink_metadata().is_ok() {
            return Err(Error::new(
                ErrorCode::E_IO,
                format!(
                    "`{}` already exists and `edda init` never overwrites a file",
                    target.display()
                ),
            ));
        }

        let staged = self.dir.join(target.file_name().unwrap_or_default());
        std::fs::write(&staged, bytes).map_err(|source| Error::io(staged.display(), source))?;
        std::fs::rename(&staged, target).map_err(|source| Error::io(target.display(), source))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Every path one run created, in creation order. Rollback removes them, deepest first,
/// and never a path that was already there (Req 38: remove only what this run made).
#[derive(Default)]
struct Undo {
    paths: Vec<PathBuf>,
}

impl Undo {
    fn push(&mut self, path: PathBuf) {
        self.paths.push(path);
    }

    fn rollback(&mut self) {
        for path in self.paths.drain(..).rev() {
            if path.is_dir() {
                let _ = std::fs::remove_dir(&path);
            } else {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

/// Creates `path`, recording it and each ancestor this run creates. `create_dir_all`
/// cannot tell a new folder from an old one, which is what a rollback has to know.
fn create_dir_tracked(path: &Path, undo: &mut Undo) -> Result<()> {
    let new = std::iter::successors(Some(path.to_path_buf()), |dir| {
        dir.parent().map(Path::to_path_buf)
    })
    .take_while(|dir| !dir.is_dir())
    .collect::<Vec<_>>();

    for dir in new.iter().rev() {
        std::fs::create_dir(dir).map_err(|source| Error::io(dir.display(), source))?;
        undo.push(dir.clone());
    }

    Ok(())
}

/// One row per migration `init` found, so applying the file it generates marks those
/// migrations applied instead of running them again (Req 10, 11, 12; A16).
///
/// A transition is seeded with both flags set (Req 11): the local files are a state the
/// database has to catch up with, not a transition in flight. Files still in
/// `finalization_migrations/` earn no row (Req 12). Sorted by `stored_name`, because the
/// row order is the order of the generated file and that file is compared byte for byte.
fn seed_rows(inventory: &Inventory) -> Vec<SeedRow> {
    let mut rows: Vec<SeedRow> = inventory
        .counted_iter()
        .map(|entry| {
            let transition = entry.folder == Folder::TransitionMigrations;
            MigrationRow::new(entry.stored_name.clone(), transition, transition)
        })
        .collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows
}

/// The migrator file name: `{next_id}_init_migrator.sql`, so `0000_init_migrator.sql`
/// for a project with no migrations at all (Design 1.d).
fn migrator_file(index: u16) -> String {
    format!("{}_{MIGRATOR_SUFFIX}", id::format_id(index))
}

/// The body of the generated migrator: the header line of the T300 grammar, a blank
/// line, the one migrations-table schema of Tech Note 1 (Req 10, 11), then the seed rows
/// of a brownfield import — none of which rewrite anything of the user's (A16). With
/// `wrangler_table`, the rows of `migrations/` come from wrangler's table instead (A29).
fn migrator_sql(
    index: u16,
    table: &str,
    seeds: &[SeedRow],
    wrangler_table: Option<&str>,
) -> String {
    let import = wrangler_table
        .map(|wrangler| ddl::import_wrangler_sql(table, wrangler))
        .unwrap_or_default();
    format!(
        "{}{}{import}{}",
        template::header(index, false),
        ddl::create_table_sql(table),
        ddl::seed_rows_sql(table, seeds),
    )
}

/// The name of an `*_init_migrator.sql` already in the migrations folder (Design 1.g),
/// which is what makes a project brownfield rather than greenfield.
fn find_migrator(config: &Config, root: &Path) -> Option<String> {
    let entries = std::fs::read_dir(config.migrations_dir(root)).ok()?;

    entries.filter_map(|entry| entry.ok()).find_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_migrator = entry.path().is_file()
            && MigrationName::parse(&name).is_ok_and(|parsed| parsed.kind == Kind::Migrator);
        is_migrator.then_some(name)
    })
}

fn relative(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root).unwrap_or(path).to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::config::{CONFIG_FILE, FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
    use crate::timestamp;

    /// Name of the migrator file of a project with no migrations yet.
    const GREENFIELD_FILE: &str = "0000_init_migrator.sql";

    fn init_in(dir: &Path, flag: Option<&str>) -> Vec<String> {
        let args = InitArgs {
            dir: flag.map(PathBuf::from),
            import_wrangler: None,
        };
        initialize(&args, dir, None)
            .expect("init")
            .created
            .iter()
            .map(|path| path.display().to_string())
            .collect()
    }

    #[test]
    fn creates_the_whole_layout_in_order() {
        let project = tempfile::tempdir().expect("temp project");
        let created = init_in(project.path(), None);

        assert_eq!(
            created,
            [
                CONFIG_FILE,
                MIGRATIONS_FOLDER,
                TRANSITION_FOLDER,
                FINALIZATION_FOLDER,
                &format!("{MIGRATIONS_FOLDER}/{GREENFIELD_FILE}"),
            ]
        );
        assert_eq!(
            std::fs::read_to_string(project.path().join(CONFIG_FILE)).expect("read config"),
            Config::default_for_dir(project.path()).to_yaml_string()
        );
    }

    #[test]
    fn env_writes_its_own_config_file() {
        let project = tempfile::tempdir().expect("temp project");
        let outcome = initialize(
            &InitArgs {
                dir: None,
                import_wrangler: None,
            },
            project.path(),
            Some("prod"),
        )
        .expect("init");

        assert_eq!(outcome.created[0], Path::new("prod.edda.yaml"));
        assert!(project.path().join("prod.edda.yaml").is_file());
        assert!(!project.path().join(CONFIG_FILE).exists());
    }

    fn migrator_in(root: &Path, file: &str) -> String {
        std::fs::read_to_string(root.join(MIGRATIONS_FOLDER).join(file)).expect("read migrator")
    }

    #[test]
    fn migrator_file_is_header_then_ddl() {
        let project = tempfile::tempdir().expect("temp project");
        init_in(project.path(), None);
        let text = migrator_in(project.path(), GREENFIELD_FILE);

        let (header, rest) = text.split_once("\n\n").expect("blank line after header");
        let stamp = header
            .strip_prefix("-- Migration number: 0000        ")
            .expect("canonical header line");
        let now = timestamp::unix_now();
        assert!(
            timestamp::format_utc(now - 5).as_str() <= stamp
                && stamp <= timestamp::format_utc(now + 5).as_str(),
            "header timestamp {stamp} is not around {now}"
        );
        assert_eq!(rest, ddl::create_table_sql("edda_migrations"));
    }

    #[test]
    fn dir_flag_replaces_the_configured_dir() {
        let project = tempfile::tempdir().expect("temp project");
        let created = init_in(project.path(), Some("app/db"));
        let yaml = std::fs::read_to_string(project.path().join(CONFIG_FILE)).expect("read config");

        assert!(yaml.contains("dir: app/db\n"), "{yaml}");
        assert!(created.contains(&"app/db/migrations/0000_init_migrator.sql".to_string()));
        assert!(project.path().join("app/db/migrations").is_dir());
        assert!(!project.path().join("migrations").exists());
    }

    #[test]
    fn keeps_an_existing_config_and_uses_its_table() {
        let project = tempfile::tempdir().expect("temp project");
        let mut config = Config::default_for_dir(project.path());
        config.migration_table = "custom_migrations".to_string();
        let yaml = config.to_yaml_string();
        std::fs::write(project.path().join(CONFIG_FILE), &yaml).expect("write config");

        let created = init_in(project.path(), Some("ignored"));

        assert!(!created.iter().any(|p| p == CONFIG_FILE), "{created:?}");
        assert_eq!(
            std::fs::read_to_string(project.path().join(CONFIG_FILE)).expect("read config"),
            yaml
        );
        assert!(
            migrator_in(project.path(), GREENFIELD_FILE)
                .contains("CREATE TABLE IF NOT EXISTS custom_migrations"),
        );
    }

    #[test]
    fn a_broken_config_is_an_error_that_writes_nothing() {
        let project = tempfile::tempdir().expect("temp project");
        std::fs::write(project.path().join(CONFIG_FILE), "edda: 99\n").expect("write config");

        let err = initialize(
            &InitArgs {
                dir: None,
                import_wrangler: None,
            },
            project.path(),
            None,
        )
        .expect_err("an unsupported schema version is E_CONFIG");

        assert_eq!(err.code, ErrorCode::E_CONFIG);
        assert!(!project.path().join(MIGRATIONS_FOLDER).exists());
    }

    #[test]
    fn a_write_that_fails_halfway_leaves_nothing_of_the_run() {
        let project = tempfile::tempdir().expect("temp project");
        // A folder where the migrator file belongs: `find_migrator` and the scan both
        // ignore directories, so the run only notices at its very last write.
        std::fs::create_dir_all(project.path().join(MIGRATIONS_FOLDER).join(GREENFIELD_FILE))
            .expect("occupy the migrator path");

        let err = initialize(
            &InitArgs {
                dir: None,
                import_wrangler: None,
            },
            project.path(),
            None,
        )
        .expect_err("the taken target of the migrator is E_IO");

        assert_eq!(err.code, ErrorCode::E_IO);
        assert!(err.message.contains(GREENFIELD_FILE), "{err}");
        assert!(!project.path().join(CONFIG_FILE).exists());
        assert!(!project.path().join(TRANSITION_FOLDER).exists());
        assert!(!project.path().join(FINALIZATION_FOLDER).exists());
        assert!(
            project.path().join(MIGRATIONS_FOLDER).is_dir(),
            "the folder that was already there was removed"
        );
        assert!(
            staging_dirs(project.path()).is_empty(),
            "staging left behind"
        );
    }

    #[test]
    fn a_successful_init_leaves_no_staging_folder() {
        let project = tempfile::tempdir().expect("temp project");
        init_in(project.path(), Some("deep/nested"));

        assert!(staging_dirs(project.path()).is_empty());
        assert!(project.path().join("deep/nested/migrations").is_dir());
    }

    fn staging_dirs(root: &Path) -> Vec<String> {
        std::fs::read_dir(root)
            .expect("read project root")
            .map(|entry| {
                entry
                    .expect("dir entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|name| name.starts_with(".edda-init"))
            .collect()
    }

    #[test]
    fn create_dir_tracked_records_only_the_folders_it_made() {
        let project = tempfile::tempdir().expect("temp project");
        let existing = project.path().join(MIGRATIONS_FOLDER);
        std::fs::create_dir(&existing).expect("create folder");

        let mut undo = Undo::default();
        create_dir_tracked(&existing.join("nested/deeper"), &mut undo).expect("create tree");

        assert_eq!(
            undo.paths,
            [existing.join("nested"), existing.join("nested/deeper")]
        );

        undo.rollback();
        assert!(
            existing.is_dir(),
            "rollback removed a folder it did not create"
        );
        assert!(!existing.join("nested").exists());
    }

    #[test]
    fn refuses_a_project_that_already_has_a_migrator() {
        let project = tempfile::tempdir().expect("temp project");
        std::fs::create_dir_all(project.path().join(MIGRATIONS_FOLDER)).expect("create folder");
        let held = project
            .path()
            .join(format!("{MIGRATIONS_FOLDER}/0003_init_migrator.sql"));
        std::fs::write(&held, "SELECT 1;\n").expect("write migrator");

        let err = initialize(
            &InitArgs {
                dir: None,
                import_wrangler: None,
            },
            project.path(),
            None,
        )
        .expect_err("an existing migrator stops init");

        assert_eq!(err.code, ErrorCode::E_NOT_INITIALIZED);
        assert!(err.message.contains("0003_init_migrator.sql"), "{err}");
        assert!(!project.path().join(TRANSITION_FOLDER).exists());
        assert_eq!(
            std::fs::read_to_string(&held).expect("read migrator"),
            "SELECT 1;\n"
        );
    }

    fn write_file(root: &Path, relative: &str, sql: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("folder")).expect("create folder");
        std::fs::write(&path, sql).expect("write file");
    }

    #[test]
    fn a_plain_migration_takes_the_next_index_and_a_seed_row() {
        let project = tempfile::tempdir().expect("temp project");
        write_file(
            project.path(),
            &format!("{MIGRATIONS_FOLDER}/0001_add_users.sql"),
            "SELECT 1;\n",
        );

        let created = init_in(project.path(), None);
        let text = migrator_in(project.path(), "0002_init_migrator.sql");

        assert!(
            created.contains(&"migrations/0002_init_migrator.sql".to_string()),
            "{created:?}"
        );
        assert!(
            text.contains("CREATE TABLE IF NOT EXISTS edda_migrations"),
            "{text}"
        );
        assert!(
            text.contains("INSERT OR IGNORE INTO edda_migrations (name, is_transition, in_transition_state) VALUES ('0001_add_users.sql', FALSE, FALSE);"),
            "{text}"
        );
        assert!(
            text.starts_with("-- Migration number: 0002"),
            "header carries the allocated index: {text}"
        );
    }

    #[test]
    fn a_migration_folder_of_its_own_is_enough_to_be_brownfield() {
        let project = tempfile::tempdir().expect("temp project");
        write_file(
            project.path(),
            &format!("{TRANSITION_FOLDER}/0002_transition_0001_add_users.sql"),
            "SELECT 1;\n",
        );

        init_in(project.path(), None);

        assert!(project.path().join(MIGRATIONS_FOLDER).is_dir());
        assert!(
            migrator_in(project.path(), "0003_init_migrator.sql")
                .contains("VALUES ('0002_transition_0001_add_users.sql', TRUE, TRUE);"),
        );
    }

    #[test]
    fn seeds_are_sorted_by_stored_name_across_both_folders() {
        let inventory = Inventory::for_tests(&[
            (TRANSITION_FOLDER, "0002_transition_0001_b.sql"),
            (MIGRATIONS_FOLDER, "0005_a.sql"),
            (MIGRATIONS_FOLDER, "0001_c.sql"),
            (FINALIZATION_FOLDER, "0007_finalize_0001_c.sql"),
        ]);

        assert_eq!(
            seed_rows(&inventory),
            [
                MigrationRow::new("0001_c.sql", false, false),
                MigrationRow::new("0002_transition_0001_b.sql", true, true),
                MigrationRow::new("0005_a.sql", false, false),
            ]
        );
    }

    #[test]
    fn the_seed_block_is_the_same_bytes_for_the_same_files() {
        let files = [
            (MIGRATIONS_FOLDER, "0002_b.sql"),
            (MIGRATIONS_FOLDER, "0001_a.sql"),
            (TRANSITION_FOLDER, "0003_transition_0002_b.sql"),
        ];
        let text = |inventory: Inventory| {
            migrator_sql(
                id::next_id(&inventory),
                "edda_migrations",
                &seed_rows(&inventory),
                None,
            )
        };

        let mut reversed = files.to_vec();
        reversed.reverse();
        let header_stripped = |inventory: Inventory| {
            text(inventory)
                .split_once('\n')
                .expect("header line")
                .1
                .to_string()
        };

        assert_eq!(
            header_stripped(Inventory::for_tests(&files)),
            header_stripped(Inventory::for_tests(&reversed))
        );
    }
}
