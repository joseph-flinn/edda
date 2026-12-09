# T400 — `edda init` (greenfield)

**Set:** 5 — Commands
**Depends on:** T003, T102, T103, T302, T202
**Spec:** Req 17, 32; Design 1.a–1.e
**Accepted defaults:** A15 (existing valid `edda.yaml` is kept)
**Scope:** `src/commands/init.rs`

## Goal

`edda init` produces a complete, self-consistent greenfield layout on disk and touches
no database (Req 17).

## Deliverables

- `commands::init::run(args: InitArgs, ctx: &Context) -> Result<()>`:
  1. Resolve migrations root: `--dir <DIR>` overrides `dir` from `edda.yaml`
     (Design 1.a); with neither, the current directory is the root (Design 1.b).
  2. Create folders `migrations/`, `transition_migrations/`,
     `finalization_migrations/` relative to the root (Design 1.c), all-or-nothing
     (see T402 for rollback).
  3. Write `edda.yaml` via `Config::write_default` (T103) when absent, leave it when
     valid.
  4. Write `0000_init_migrator.sql` into `migrations/` for a greenfield project
     (no `*_init_migrator.sql` and no other `.sql` present). File content = header +
     `ddl::create_table_sql(cfg.table_name())`:
     ```sql
     -- Migration number: 0000        <ISO-8601 UTC timestamp>

     CREATE TABLE IF NOT EXISTS edda_migrations ( ... );
     ```
     (timestamp from `chrono`/`time`, format `YYYY-MM-DDTHH:MM:SSZ`).
  5. Print created paths to stdout, one per line, prefixed `created `.
  6. Never open a database connection (Req 17).
- Exit 0 on success.
- Integration tests in `tests/cmd_init_greenfield.rs` using `tests/common`.

## Acceptance criteria (deterministic)

1. Test `init_greenfield::creates_expected_tree`: after `edda init` in an empty temp
   project, exactly these paths exist: `migrations/`, `transition_migrations/`,
   `finalization_migrations/`, `edda.yaml`,
   `migrations/0000_init_migrator.sql`; exit code 0.
2. Same test asserts `edda.yaml` bytes equal `Config::to_yaml_string()` from T103
   (exact match).
3. Test `init_greenfield::init_migrator_content_matches_ddl_template`: file starts with
   a line matching `^-- Migration number: 0000 {8}\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$`,
   then a blank line, and its remainder (after the header block) equals
   `ddl::create_table_sql("edda_migrations")` modulo trailing whitespace.
4. Test `init_greenfield::honours_dir_flag`: `edda init --dir app/db` creates
   `app/db/migrations/0000_init_migrator.sql` and `edda.yaml` at the project root
   containing `dir: app/db`.
5. Test `init_greenfield::writes_no_database_file`: after init, no `*.db` file exists
   anywhere under the project and no `dev.db` path appears in stdout/stderr.
6. Test `init_greenfield::stdout_lists_created_paths`: stdout contains the 5 substrings
   `migrations`, `transition_migrations`, `finalization_migrations`, `edda.yaml`,
   `0000_init_migrator.sql`, each on a line beginning with `created `.
7. Test `init_greenfield::keeps_existing_valid_edda_yaml`: pre-write a valid custom
   `edda.yaml` with `migration_table: custom_migrations`; after init the file bytes are
   unchanged **and** the generated SQL contains `custom_migrations`.
8. `cargo test --test cmd_init_greenfield` passes.

## Out of scope

Brownfield import (T401), failure matrix (T402), applying anything.
