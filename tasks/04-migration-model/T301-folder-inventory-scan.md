# T301 — Folder inventory scan

**Set:** 4 — Migration model
**Depends on:** T300, T100
**Spec:** Req 9, 21, 25, 38; Design 2.b, 5; A13
**Accepted defaults:** A17 (non-`.sql` file is a hard exit 8; dotfiles ignored)
**Scope:** `src/migration/scan.rs`

## Goal

Read the three migration folders into a deterministic in-memory inventory, with I/O and
layout errors classified exactly as the spec requires.

## Deliverables

- `enum Folder { Migrations, TransitionMigrations, FinalizationMigrations }`
- `struct Inventory { migrations: Vec<Entry>, transitions: Vec<Entry>,
  finalizations: Vec<Entry> }`, `struct Entry { name: MigrationName, folder: Folder,
  path: PathBuf, stored_name: String }`, each vector sorted by `(index, stored_name)`.
- Entries are grouped **by folder**, not by parsed kind: a `*_finalize_*.sql` file that
  was moved into `migrations/` sits in `Inventory::migrations` (Req 25 — `apply` treats
  it as an ordinary migration). Expose `Inventory::counted_entries() -> &[Entry]`+
  iterator returning everything under `migrations` + `transition_migrations` (used by
  T302).
- `Inventory::scan(root: &Path, cfg: &Config) -> Result<Inventory>`:
  - Reads `cfg.migrations_dir(root)`, `cfg.transition_dir(root)`,
    `cfg.finalization_dir(root)`.
  - A missing `migrations/` folder → `E_NOT_INITIALIZED` (4). A missing
    `transition_migrations/` or `finalization_migrations/` folder → `E_NOT_INITIALIZED`
    (4) with the missing folder path in the message.
  - Ignores entries whose name starts with `.` and ignores directories.
  - Any other file without a `.sql` extension (case-insensitive) → `E_IO` (8) naming
    the path (Req 21, A8/A13 decision).
  - Any `.sql` file whose name fails `MigrationName::parse` → `E_IO` (8) naming the
    path and the expected pattern.
  - Two entries whose `stored_name` is equal, or two entries in the same folder with the
    same `(index, slug)`, → `E_IO` (8) naming **both** paths (Req 9).
  - Reads each file's bytes (`Entry::read_sql()`), unreadable file → `E_IO` (8).
- Helper `Inventory::max_index() -> Option<u16>` over `counted_entries()`
  (consumed by T302).
- Test fixture helper `Inventory::for_tests(files: &[(&str /* folder */, &str /* name */)])`
  so T302/T304 tests do not need the filesystem.
- Unit tests using `tempfile` + `Config::default_for_dir`.

## Acceptance criteria (deterministic)

1. Test `scan::tests::empty_project_reports_not_initialized`: no folders → `code ==
   E_NOT_INITIALIZED`, message contains `migrations`.
2. Test `scan::tests::partial_layout_reports_not_initialized`: only `migrations/`
   exists → `E_NOT_INITIALIZED` naming `transition_migrations`.
3. Test `scan::tests::scans_all_three_folders`: fixture with
   `migrations/0000_init_migrator.sql`, `migrations/0001_add_users.sql`,
   `transition_migrations/0002_transition_0001_add_users.sql`,
   `finalization_migrations/0003_finalize_0001_add_users.sql` → counts
   `(2, 1, 1)` and sorted orders asserted.
4. Test `scan::tests::non_sql_file_is_io_error`: `migrations/notes.md` → `code ==
   E_IO`, message contains `notes.md`.
5. Test `scan::tests::dotfiles_are_ignored`: `.gitkeep` present → scan succeeds.
6. Test `scan::tests::unparseable_sql_name_is_io_error`:
   `migrations/00007_bad.sql` → `E_IO` containing `00007_bad.sql`.
7. Test `scan::tests::duplicate_stored_names_are_io_error`: `0001_a.sql` and
   `0001_a.SQL` → `E_IO` naming both paths.
8. Test `scan::tests::max_index_counts_transitions_too`: fixture with
   `migrations/0005_x.sql` and `transition_migrations/0006_transition_0005_x.sql` →
   `max_index() == Some(6)`.
9. `cargo test migration::scan` passes.

## Out of scope

next_id and the 9999 guard (T302), DB comparison (T304).
