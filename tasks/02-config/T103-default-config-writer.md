# T103 — Default `edda.yaml` writer

**Set:** 2 — Config
**Depends on:** T100, T101
**Spec:** Design 1.e, Design 8; Tech Note 6
**Accepted defaults:** A15 (never overwrite an existing `edda.yaml`)
**Scope:** `src/config.rs`

## Goal

Produce the exact `edda.yaml` that `edda init` will write, and define what happens when
one already exists, so `init` (T400/T402) has deterministic behaviour to assert.

## Deliverables

- `Config::write_default(path: &Path) -> Result<WriteOutcome>` where
  `enum WriteOutcome { Created, LeftUnchanged }`:
  - No file → write `Config::default_for_dir(project_dir)` as YAML, key order exactly
    `edda, dir, migration_table, database` (serialize with serde_yaml_ng;
    `database` sub-keys in order `backend, sqlite, postgres, d1`).
  - Existing file that parses and validates → `LeftUnchanged`, file bytes untouched.
  - Existing file that is unparseable or invalid → `E_CONFIG` (3), file untouched.
  - Unwritable path (e.g. parent missing/permission) → `E_IO` (8).
- `Config::to_yaml_string() -> String` used by both writer and a golden-file test.
- Unit tests.

## Acceptance criteria (deterministic)

1. Test `config::tests::write_default_content_is_exact` compares `to_yaml_string()` to
   this literal (whitespace-exact, 2-space indent, no trailing blank lines):
   ```yaml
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
       account_id: ""
       database_name: ""
       dev_suffix: "-dev"
   ```
2. Test `config::tests::write_default_creates_file`: after the call the file exists and
   `Config::load` returns a config equal to `default_for_dir` (`Created`).
3. Test `config::tests::write_default_is_idempotent`: calling twice returns
   `LeftUnchanged` and the file bytes are unchanged (compare byte vectors).
4. Test `config::tests::write_default_does_not_clobber_invalid`: pre-existing
   `edda: 9\n` → result `code == E_CONFIG` and the file still contains `edda: 9`.
5. Test `config::tests::write_default_io_error`: target path under a nonexistent
   directory → `code == E_IO`.
6. `cargo test config::` passes.

## Out of scope

Creating migration folders (T400).
