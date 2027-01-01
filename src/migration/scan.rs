//! The three migration folders read into one deterministic inventory (Req 9, 21, 25; A13, A17).
//!
//! Entries are grouped by the folder they were found in, never by the kind their name
//! parses to: a `*_finalize_*.sql` file that was moved into `migrations/` is counted and
//! applied as an ordinary migration (Req 25). A stray file or an unparsable name is a
//! hard `E_IO` failure rather than something to ignore, because it usually means the
//! folder is not an edda folder.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{Config, FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
use crate::error::{Error, ErrorCode, Result};
use crate::migration::name::{MigrationName, NameError, has_sql_extension, stored_name};

/// One of the three folders migrations live in (Design 1.c).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Folder {
    Migrations,
    TransitionMigrations,
    FinalizationMigrations,
}

/// Every folder, in scan order and in the order `edda list` reports them (Design 5.a).
pub const ALL_FOLDERS: [Folder; 3] = [
    Folder::Migrations,
    Folder::TransitionMigrations,
    Folder::FinalizationMigrations,
];

impl Folder {
    /// The folder's name on disk.
    pub fn as_str(self) -> &'static str {
        match self {
            Folder::Migrations => MIGRATIONS_FOLDER,
            Folder::TransitionMigrations => TRANSITION_FOLDER,
            Folder::FinalizationMigrations => FINALIZATION_FOLDER,
        }
    }

    /// The folder of a project rooted at `root`, honouring `config.dir`.
    pub fn dir(self, cfg: &Config, root: &Path) -> PathBuf {
        match self {
            Folder::Migrations => cfg.migrations_dir(root),
            Folder::TransitionMigrations => cfg.transition_dir(root),
            Folder::FinalizationMigrations => cfg.finalization_dir(root),
        }
    }

    /// The folder a path component names, as in [`Inventory::for_tests`].
    pub fn parse(name: &str) -> Option<Folder> {
        ALL_FOLDERS
            .into_iter()
            .find(|folder| folder.as_str() == name)
    }
}

/// One migration file found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: MigrationName,
    /// The folder the file was found in, which is what decides how `apply` treats it.
    pub folder: Folder,
    pub path: PathBuf,
    /// The `name` column value: the file name, lowercased (A6, A13).
    pub stored_name: String,
}

impl Entry {
    /// The file's SQL. A file that cannot be read is an `E_IO` failure (Req 38).
    pub fn read_sql(&self) -> Result<String> {
        fs::read_to_string(&self.path).map_err(|source| Error::io(self.path.display(), source))
    }
}

/// Everything edda found locally, each folder sorted by `(index, stored_name)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    pub migrations: Vec<Entry>,
    pub transitions: Vec<Entry>,
    pub finalizations: Vec<Entry>,
    /// `migrations` + `transitions`: the entries that consume an index (Req 14, A4).
    counted: Vec<Entry>,
}

impl Inventory {
    /// Reads the three migration folders of the project rooted at `root`.
    pub fn scan(root: &Path, cfg: &Config) -> Result<Inventory> {
        scan_with(root, cfg, Missing::Report)
    }
    /// [`Inventory::scan`] with an absent folder read as empty rather than reported as
    /// an uninitialized project: the caller is about to create the folders, and needs
    /// the indexes already on disk to decide whether it may write at all (Req 37).
    ///
    /// Only the missing-folder check is relaxed. A folder that exists is read with the
    /// same hard rules as [`Inventory::scan`], so a stray file or an unparsable name
    /// still fails (Req 21, A17).
    pub fn scan_tolerant(root: &Path, cfg: &Config) -> Result<Inventory> {
        scan_with(root, cfg, Missing::Empty)
    }

    /// An inventory built from `(folder name, file name)` pairs, so tests need no
    /// filesystem: `Inventory::for_tests(&[(MIGRATIONS_FOLDER, "0000_init_migrator.sql")])`.
    ///
    /// Panics when a folder or a file name is not one edda accepts.
    pub fn for_tests(files: &[(&str, &str)]) -> Inventory {
        let mut folders: [Vec<Entry>; 3] = std::array::from_fn(|_| Vec::new());
        for (folder, file_name) in files {
            let entry = fixture_entry(folder, file_name);
            match entry.folder {
                Folder::Migrations => folders[0].push(entry),
                Folder::TransitionMigrations => folders[1].push(entry),
                Folder::FinalizationMigrations => folders[2].push(entry),
            }
        }
        let [migrations, transitions, finalizations] = folders;
        Inventory::new(migrations, transitions, finalizations)
    }

    /// Every entry under `migrations` and `transition_migrations`, sorted (Req 14).
    pub fn counted_entries(&self) -> &[Entry] {
        &self.counted
    }

    pub fn counted_iter(&self) -> impl Iterator<Item = &Entry> {
        self.counted.iter()
    }

    /// The highest index among [`Inventory::counted_entries`], `None` when there are none.
    pub fn max_index(&self) -> Option<u16> {
        self.counted.iter().map(|entry| entry.name.index).max()
    }

    fn new(
        mut migrations: Vec<Entry>,
        mut transitions: Vec<Entry>,
        mut finalizations: Vec<Entry>,
    ) -> Inventory {
        for folder in [&mut migrations, &mut transitions, &mut finalizations] {
            sort_entries(folder);
        }
        let mut counted: Vec<Entry> = migrations.iter().chain(&transitions).cloned().collect();
        sort_entries(&mut counted);
        Inventory {
            migrations,
            transitions,
            finalizations,
            counted,
        }
    }
}

/// What an absent migration folder means to the caller of a scan.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Missing {
    /// An uninitialized project (Req 33): `E_NOT_INITIALIZED` with `edda init` as hint.
    Report,
    /// Nothing has been written here yet, which is what an empty folder means.
    Empty,
}

fn scan_with(root: &Path, cfg: &Config, missing: Missing) -> Result<Inventory> {
    let mut by_stored_name: HashMap<String, PathBuf> = HashMap::new();
    let mut read = |folder| read_folder(folder, root, cfg, &mut by_stored_name, missing);
    Ok(Inventory::new(
        read(Folder::Migrations)?,
        read(Folder::TransitionMigrations)?,
        read(Folder::FinalizationMigrations)?,
    ))
}

fn read_folder(
    folder: Folder,
    root: &Path,
    cfg: &Config,
    by_stored_name: &mut HashMap<String, PathBuf>,
    missing: Missing,
) -> Result<Vec<Entry>> {
    let dir = folder.dir(cfg, root);
    if !dir.is_dir() {
        if missing == Missing::Empty {
            return Ok(Vec::new());
        }
        return Err(Error::with_hint(
            ErrorCode::E_NOT_INITIALIZED,
            format!(
                "project is not initialized: `{}` does not exist",
                dir.display()
            ),
            "edda init",
        ));
    }

    let mut entries = Vec::new();
    let mut by_index_slug: HashMap<(u16, String), PathBuf> = HashMap::new();
    for (file_name, path) in migration_candidates(&dir)? {
        if !has_sql_extension(&file_name) {
            return Err(Error::new(
                ErrorCode::E_IO,
                format!(
                    "`{}` is not a `.sql` file: every migration in `{}` must end in `.sql`",
                    path.display(),
                    dir.display()
                ),
            ));
        }
        let name = MigrationName::parse(&file_name).map_err(|error| {
            NameError::new(error.expected, &path.to_string_lossy()).to_error(ErrorCode::E_IO)
        })?;
        let entry = Entry {
            name,
            folder,
            path,
            stored_name: stored_name(&file_name),
        };

        if let Some(first) = by_stored_name.get(&entry.stored_name) {
            return Err(duplicate(
                &format!("migration name `{}`", entry.stored_name),
                first,
                &entry.path,
            ));
        }
        by_stored_name.insert(entry.stored_name.clone(), entry.path.clone());

        let key = (entry.name.index, entry.name.slug.clone());
        if let Some(first) = by_index_slug.get(&key) {
            return Err(duplicate(
                &format!("migration index {:04} for slug `{}`", key.0, key.1),
                first,
                &entry.path,
            ));
        }
        by_index_slug.insert(key, entry.path.clone());

        entry.read_sql()?;
        entries.push(entry);
    }
    Ok(entries)
}

/// A folder's entries, sorted so a scan is reproducible. Dotfiles and directories are
/// not migrations (Req 21, A17); a non-`.sql` file is reported by the caller.
fn migration_candidates(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut files: Vec<(String, PathBuf)> = fs::read_dir(dir)
        .map_err(|source| Error::io(dir.display(), source))?
        .map(|entry| entry.map_err(|source| Error::io(dir.display(), source)))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            )
        })
        .filter(|(name, path)| !name.starts_with('.') && !path.is_dir())
        .collect();
    files.sort();
    Ok(files)
}

fn duplicate(what: &str, first: &Path, second: &Path) -> Error {
    Error::new(
        ErrorCode::E_IO,
        format!(
            "duplicate {what}: `{}` and `{}`",
            first.display(),
            second.display()
        ),
    )
}

fn fixture_entry(folder: &str, file_name: &str) -> Entry {
    let folder = Folder::parse(folder).unwrap_or_else(|| panic!("`{folder}` is not a folder"));
    let name =
        MigrationName::parse(file_name).unwrap_or_else(|error| panic!("fixture name: {error}"));
    Entry {
        name,
        folder,
        path: Path::new(folder.as_str()).join(file_name),
        stored_name: stored_name(file_name),
    }
}

fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| (a.name.index, &a.stored_name).cmp(&(b.name.index, &b.stored_name)));
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIGRATIONS: Folder = Folder::Migrations;
    const TRANSITIONS: Folder = Folder::TransitionMigrations;
    const FINALIZATIONS: Folder = Folder::FinalizationMigrations;

    /// A project root holding `folders`, with `files` written into them.
    fn project(folders: &[Folder], files: &[(Folder, &str)]) -> tempfile::TempDir {
        let root = tempfile::tempdir().expect("temp dir");
        let cfg = Config::default_for_dir(root.path());
        for folder in folders {
            fs::create_dir_all(folder.dir(&cfg, root.path())).expect("create folder");
        }
        for (folder, file_name) in files {
            fs::write(folder.dir(&cfg, root.path()).join(file_name), "SELECT 1;")
                .expect("write file");
        }
        root
    }

    fn config(root: &Path) -> Config {
        Config::default_for_dir(root)
    }

    fn scan_ok(root: &Path) -> Inventory {
        Inventory::scan(root, &config(root)).unwrap_or_else(|error| panic!("{error}"))
    }

    fn scan_err(root: &Path) -> Error {
        Inventory::scan(root, &config(root)).expect_err("scan should fail")
    }

    fn stored_names(entries: &[Entry]) -> Vec<&str> {
        entries
            .iter()
            .map(|entry| entry.stored_name.as_str())
            .collect()
    }

    #[test]
    fn empty_project_reports_not_initialized() {
        let root = tempfile::tempdir().expect("temp dir");
        let err = scan_err(root.path());
        assert_eq!(err.code, ErrorCode::E_NOT_INITIALIZED);
        assert!(
            err.message.contains(MIGRATIONS_FOLDER),
            "message should name `migrations`: {err}"
        );
    }

    #[test]
    fn partial_layout_reports_not_initialized() {
        let root = project(&[MIGRATIONS], &[]);
        let err = scan_err(root.path());
        assert_eq!(err.code, ErrorCode::E_NOT_INITIALIZED);
        assert!(
            err.message.contains(TRANSITION_FOLDER),
            "message should name the missing folder: {err}"
        );
    }

    #[test]
    fn missing_finalizations_reports_not_initialized() {
        let root = project(&[MIGRATIONS, TRANSITIONS], &[]);
        let err = scan_err(root.path());
        assert_eq!(err.code, ErrorCode::E_NOT_INITIALIZED);
        assert!(err.message.contains(FINALIZATION_FOLDER), "{err}");
    }

    #[test]
    fn tolerant_scan_reads_a_missing_layout_as_empty() {
        let root = tempfile::tempdir().expect("temp dir");
        let inventory = Inventory::scan_tolerant(root.path(), &config(root.path()))
            .expect("a missing folder is empty, not an error");
        assert!(inventory.counted_entries().is_empty());
        assert_eq!(inventory, Inventory::default());
    }
    #[test]
    fn tolerant_scan_reads_the_folders_that_do_exist() {
        let root = project(
            &[MIGRATIONS],
            &[
                (MIGRATIONS, "0001_add_users.sql"),
                (MIGRATIONS, "9999_last_one.sql"),
            ],
        );
        let inventory = Inventory::scan_tolerant(root.path(), &config(root.path()))
            .expect("a present folder is read like `scan` reads it");
        assert_eq!(
            stored_names(inventory.counted_entries()),
            ["0001_add_users.sql", "9999_last_one.sql"]
        );
        assert_eq!(inventory.max_index(), Some(9999));
    }
    #[test]
    fn tolerant_scan_still_rejects_a_folder_that_is_not_edda_s() {
        let root = project(
            &[MIGRATIONS, TRANSITIONS, FINALIZATIONS],
            &[(MIGRATIONS, "README.md")],
        );
        let err = Inventory::scan_tolerant(root.path(), &config(root.path()))
            .expect_err("a present folder keeps the hard rules");
        assert_eq!(err.code, ErrorCode::E_IO);
        assert!(err.message.contains("README.md"), "{err}");
    }
    #[test]
    fn scans_all_three_folders() {
        let root = project(
            &ALL_FOLDERS,
            &[
                (FINALIZATIONS, "0003_finalize_0001_add_users.sql"),
                (TRANSITIONS, "0002_transition_0001_add_users.sql"),
                (MIGRATIONS, "0001_add_users.sql"),
                (MIGRATIONS, "0000_init_migrator.sql"),
            ],
        );
        let inv = scan_ok(root.path());

        assert_eq!(
            (
                inv.migrations.len(),
                inv.transitions.len(),
                inv.finalizations.len()
            ),
            (2, 1, 1)
        );
        assert_eq!(
            stored_names(&inv.migrations),
            ["0000_init_migrator.sql", "0001_add_users.sql"]
        );
        assert_eq!(
            stored_names(&inv.transitions),
            ["0002_transition_0001_add_users.sql"]
        );
        assert_eq!(
            stored_names(&inv.finalizations),
            ["0003_finalize_0001_add_users.sql"]
        );
        assert_eq!(inv.migrations[0].folder, MIGRATIONS);
        assert_eq!(inv.transitions[0].folder, TRANSITIONS);
        assert_eq!(inv.finalizations[0].folder, FINALIZATIONS);
        assert_eq!(inv.migrations[1].name.base_index, None);
        assert_eq!(inv.transitions[0].name.base_index, Some(1));
        assert_eq!(
            inv.migrations[0].path,
            MIGRATIONS
                .dir(&config(root.path()), root.path())
                .join("0000_init_migrator.sql")
        );
        assert_eq!(inv.migrations[0].read_sql().expect("read sql"), "SELECT 1;");
    }

    #[test]
    fn entries_are_sorted_by_index_then_stored_name() {
        let root = project(
            &ALL_FOLDERS,
            &[
                (MIGRATIONS, "0002_b.sql"),
                (MIGRATIONS, "0010_c.sql"),
                (MIGRATIONS, "0002_a.sql"),
                (MIGRATIONS, "0001_d.sql"),
            ],
        );
        let inv = scan_ok(root.path());
        assert_eq!(
            stored_names(&inv.migrations),
            ["0001_d.sql", "0002_a.sql", "0002_b.sql", "0010_c.sql"]
        );
        assert_eq!(
            stored_names(inv.counted_entries()),
            ["0001_d.sql", "0002_a.sql", "0002_b.sql", "0010_c.sql"]
        );
    }

    #[test]
    fn non_sql_file_is_io_error() {
        let root = project(&ALL_FOLDERS, &[(MIGRATIONS, "notes.md")]);
        let err = scan_err(root.path());
        assert_eq!(err.code, ErrorCode::E_IO);
        assert!(
            err.message.contains("notes.md"),
            "message should name the file: {err}"
        );
    }

    #[test]
    fn dotfiles_are_ignored() {
        let root = project(
            &ALL_FOLDERS,
            &[
                (MIGRATIONS, ".gitkeep"),
                (MIGRATIONS, ".0001_hidden.sql"),
                (MIGRATIONS, "0000_init_migrator.sql"),
            ],
        );
        assert_eq!(
            stored_names(&scan_ok(root.path()).migrations),
            ["0000_init_migrator.sql"]
        );
    }

    #[test]
    fn subdirectories_are_ignored() {
        let root = project(&ALL_FOLDERS, &[(MIGRATIONS, "0000_init_migrator.sql")]);
        let nested = MIGRATIONS
            .dir(&config(root.path()), root.path())
            .join("archive");
        fs::create_dir_all(&nested).expect("create nested folder");
        fs::write(nested.join("notes.md"), "not a migration").expect("write notes");
        fs::write(nested.join("0009_archived.sql"), "SELECT 1;").expect("write archived");

        assert_eq!(
            stored_names(&scan_ok(root.path()).migrations),
            ["0000_init_migrator.sql"]
        );
    }

    #[test]
    fn unparseable_sql_name_is_io_error() {
        let root = project(&ALL_FOLDERS, &[(MIGRATIONS, "00007_bad.sql")]);
        let err = scan_err(root.path());
        assert_eq!(err.code, ErrorCode::E_IO);
        assert!(
            err.message.contains("00007_bad.sql"),
            "message should name the file: {err}"
        );
        assert!(
            err.message.contains("4-digit index"),
            "message should state the expected pattern: {err}"
        );
    }

    #[test]
    fn duplicate_stored_names_are_io_error() {
        let root = project(
            &ALL_FOLDERS,
            &[
                (MIGRATIONS, "0000_init_migrator.sql"),
                (MIGRATIONS, "0001_a.sql"),
                (MIGRATIONS, "0001_a.SQL"),
            ],
        );
        let err = scan_err(root.path());
        assert_eq!(err.code, ErrorCode::E_IO);
        assert!(
            err.message.contains("0001_a.sql") && err.message.contains("0001_a.SQL"),
            "message should name both paths: {err}"
        );
    }

    #[test]
    fn duplicate_stored_names_across_folders_are_io_error() {
        let root = project(
            &ALL_FOLDERS,
            &[
                (MIGRATIONS, "0001_add_users.sql"),
                (FINALIZATIONS, "0001_add_users.sql"),
            ],
        );
        let err = scan_err(root.path());
        assert_eq!(err.code, ErrorCode::E_IO);
        assert!(err.message.contains("0001_add_users"), "{err}");
    }

    #[test]
    fn same_index_and_slug_in_one_folder_is_io_error() {
        let root = project(
            &ALL_FOLDERS,
            &[
                (MIGRATIONS, "0002_add_users.sql"),
                (MIGRATIONS, "0002_transition_0001_add_users.sql"),
            ],
        );
        let err = scan_err(root.path());
        assert_eq!(err.code, ErrorCode::E_IO);
        assert!(
            err.message.contains("0002_add_users.sql")
                && err.message.contains("0002_transition_0001_add_users.sql"),
            "message should name both paths: {err}"
        );
    }

    #[test]
    fn same_index_and_slug_in_different_folders_is_allowed() {
        let root = project(
            &ALL_FOLDERS,
            &[
                (MIGRATIONS, "0002_add_users.sql"),
                (TRANSITIONS, "0002_transition_0001_add_users.sql"),
                (FINALIZATIONS, "0003_finalize_0002_add_users.sql"),
            ],
        );
        let inv = scan_ok(root.path());
        assert_eq!(inv.migrations.len(), 1);
        assert_eq!(inv.transitions.len(), 1);
        assert_eq!(inv.finalizations.len(), 1);
    }

    #[test]
    fn max_index_counts_transitions_too() {
        let root = project(
            &ALL_FOLDERS,
            &[
                (MIGRATIONS, "0005_x.sql"),
                (TRANSITIONS, "0006_transition_0005_x.sql"),
            ],
        );
        assert_eq!(scan_ok(root.path()).max_index(), Some(6));
    }

    #[test]
    fn max_index_ignores_finalizations_and_is_none_when_empty() {
        let root = project(
            &ALL_FOLDERS,
            &[
                (MIGRATIONS, "0000_init_migrator.sql"),
                (FINALIZATIONS, "0009_finalize_0000_init_migrator.sql"),
            ],
        );
        assert_eq!(scan_ok(root.path()).max_index(), Some(0));

        let empty = project(&ALL_FOLDERS, &[]);
        assert_eq!(scan_ok(empty.path()).max_index(), None);
    }

    #[test]
    fn finalize_file_in_migrations_is_counted_as_a_migration() {
        let root = project(
            &ALL_FOLDERS,
            &[
                (MIGRATIONS, "0000_init_migrator.sql"),
                (MIGRATIONS, "0004_finalize_0000_init_migrator.sql"),
            ],
        );
        let inv = scan_ok(root.path());
        assert_eq!(
            stored_names(&inv.migrations),
            [
                "0000_init_migrator.sql",
                "0004_finalize_0000_init_migrator.sql"
            ]
        );
        assert!(inv.finalizations.is_empty());
        assert_eq!(inv.max_index(), Some(4));
    }

    #[test]
    fn unreadable_sql_file_is_io_error() {
        let root = project(&ALL_FOLDERS, &[]);
        let dir = MIGRATIONS.dir(&config(root.path()), root.path());
        std::os::unix::fs::symlink(dir.join("missing.sql"), dir.join("0000_init_migrator.sql"))
            .expect("symlink");
        let err = scan_err(root.path());
        assert_eq!(err.code, ErrorCode::E_IO);
        assert!(err.message.contains("0000_init_migrator.sql"), "{err}");
    }

    #[test]
    fn counted_iter_matches_counted_entries() {
        let inv = Inventory::for_tests(&[
            (MIGRATIONS_FOLDER, "0001_a.sql"),
            (TRANSITION_FOLDER, "0002_transition_0001_a.sql"),
            (FINALIZATION_FOLDER, "0003_finalize_0001_a.sql"),
        ]);
        assert_eq!(
            inv.counted_iter().collect::<Vec<_>>(),
            inv.counted_entries().iter().collect::<Vec<_>>()
        );
    }

    #[test]
    fn for_tests_groups_and_sorts_without_the_filesystem() {
        let inv = Inventory::for_tests(&[
            (FINALIZATION_FOLDER, "0004_finalize_0001_a.sql"),
            (MIGRATIONS_FOLDER, "0002_b.sql"),
            (MIGRATIONS_FOLDER, "0001_a.sql"),
            (TRANSITION_FOLDER, "0002_transition_0001_a.sql"),
        ]);
        assert_eq!(stored_names(&inv.migrations), ["0001_a.sql", "0002_b.sql"]);
        assert_eq!(
            stored_names(&inv.transitions),
            ["0002_transition_0001_a.sql"]
        );
        assert_eq!(inv.finalizations[0].folder, FINALIZATIONS);
        assert_eq!(
            inv.migrations[0].path,
            Path::new(MIGRATIONS_FOLDER).join("0001_a.sql")
        );
        assert_eq!(
            stored_names(inv.counted_entries()),
            ["0001_a.sql", "0002_b.sql", "0002_transition_0001_a.sql"]
        );
        assert_eq!(inv.max_index(), Some(2));
    }

    #[test]
    fn read_sql_of_a_missing_file_is_io_error() {
        let inv = Inventory::for_tests(&[(MIGRATIONS_FOLDER, "0000_init_migrator.sql")]);
        let err = inv.migrations[0].read_sql().expect_err("no such file");
        assert_eq!(err.code, ErrorCode::E_IO);
        assert!(err.message.contains("0000_init_migrator.sql"), "{err}");
    }
}
