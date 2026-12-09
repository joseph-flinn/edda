# T100 — `edda.yaml` schema, parser and defaults

**Set:** 2 — Config
**Depends on:** T001, T002
**Spec:** Req 19; Design 8a–8c; Tech Note 6
**Accepted defaults:** A5 (`sqlite.path` relative to project root), A10 (postgres/d1 parse but are future)
**Scope:** `src/config.rs`

## Goal

One typed view of `edda.yaml` holding every configurable value, with defaults applied
in exactly one place (Req 19).

## Deliverables

- `Config` struct mirroring Tech Note 6:
  ```yaml
  edda: 1
  dir: app
  migration_table: edda_migrations
  database:
    backend: sqlite
    sqlite: { path: ./dev.db }
    postgres: { url_env: EDDA_DATABASE_URL }
    d1: { account_id: "", database_name: "app", dev_suffix: "-dev" }
  ```
  serde-documented; `edda` field is the schema version (integer, must be `1`).
- `Config::load(path: &Path) -> Result<Config>` — missing file → `E_CONFIG`; unreadable
  → `E_CONFIG`; unparseable YAML → `E_CONFIG`; wrong/missing `edda` version → `E_CONFIG`.
- `Config::default_for_dir(project_dir) -> Config` — `dir: .`, `migration_table:
  edda_migrations`, `backend: sqlite`, `sqlite.path: ./dev.db`, empty d1 strings,
  `postgres.url_env: EDDA_DATABASE_URL`, `edda: 1`.
- Defaults applied when optional keys are absent: `migration_table`, `edda`.
- Accessors: `migrations_dir(root)`, `transition_dir(root)`, `finalization_dir(root)`,
  `table_name()`, `backend()`.
- Unit tests in `src/config.rs` using `tempfile`.

## Acceptance criteria (deterministic)

1. Test `config::tests::parses_spec_example` loads the exact YAML block from Tech
   Note 6 and asserts `dir == "app"`, `migration_table == "edda_migrations"`,
   `backend == Backend::Sqlite`, `sqlite.path == "./dev.db"`,
   `postgres.url_env == "EDDA_DATABASE_URL"`, `d1.database_name == "app"`,
   `d1.dev_suffix == "-dev"`.
2. Test `config::tests::defaults_when_keys_absent`: YAML with only `edda: 1` and
   `database: {backend: sqlite, sqlite: {path: x.db}}` yields
   `migration_table == "edda_migrations"`, `dir == "."`.
3. Test `config::tests::missing_file_is_config_error`: `load` on a nonexistent path
   returns `code == E_CONFIG` and `as_i32() == 3`.
4. Test `config::tests::bad_yaml_is_config_error`: input `": : :"` → `E_CONFIG`.
5. Test `config::tests::wrong_schema_version_is_config_error`: `edda: 2` → `E_CONFIG`.
6. Test `config::tests::default_yaml_round_trips`: `default_for_dir` → serialize →
   `load` equals the original (`assert_eq!` on the struct).
7. `cargo test config::` passes.

## Out of scope

Value validation (T101), writing the file from `init` (T400), backend connections.
