# T403 — `edda create` base migration

**Set:** 5 — Commands
**Depends on:** T003, T102, T300, T302, T303
**Spec:** Req 20, 21; Design 3.a, 3.b, 3.e; Tech Note 1
**Accepted defaults:** A18 (`-d postgres|d1` → exit 9, no file)
**Scope:** `src/commands/create.rs`, `src/template.rs`

## Goal

`edda create NAME` writes a correctly indexed, backend-templated migration file.

## Deliverables

- `src/template.rs`:
  - `pub fn migration_sql(backend: BackendKind, name: &str) -> String` and
    `pub fn header(index: u16, no_transaction: bool) -> String` producing:
    ```sql
    -- Migration number: NNNN        <YYYY-MM-DDTHH:MM:SSZ>
    -- edda: no-transaction            (only when requested)

    ```
    followed by backend-specific scaffold:
    - `sqlite`: `-- SQLite migration\n` — the only backend that generates files in this
    spec.
    - `postgres` / `d1`: `template::migration_sql` returns
        `Err(E_BACKEND)` with `backend <name> is not supported yet` (Req 5/6 are
        `[future]`; A18). Keep a single `match` so a real template is one edit away.
  - The check happens after argument/config resolution and before any file write, so
    `-d postgres` never leaves a partial migration behind.
- `commands::create::run` (base part, before `-f`/`-t` handling):
  - Require the three folders to exist; missing → `E_NOT_INITIALIZED` (4) with hint
    containing the literal `edda init` (Req 33, Design 3.i).
  - `NAME` argument: `snake_case`, `[a-z0-9_]+`; empty/invalid → `E_USAGE` (2).
  - `next_id` from T302, exhausted → `E_ID_SPACE_EXHAUSTED` (6), no file written
    (Req 37).
  - Write `migrations/{NNNN}_{NAME}.sql`.
  - Refuse to overwrite an existing path (`E_IO`, 8).
  - Print `created migrations/{NNNN}_{NAME}.sql` to stdout; exit 0.
- Integration tests `tests/cmd_create.rs`.

## Acceptance criteria (deterministic)

1. Test `create::creates_numbered_file_in_migrations`: after `edda create add_users` in
   an initialized empty project, `migrations/0001_add_users.sql` exists (next_id is 1
   because `0000_init_migrator.sql` is present) and exit code is 0.
2. Test `create::header_format`: file's first line matches
   `^-- Migration number: 0001 {8}\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$` and the second
   line is blank when `--no-transaction` is not given.
3. Test `create::increments_past_existing_index`: with `0001_a.sql` and
   `0002_b.sql` present, `edda create c` → `migrations/0003_c.sql`.
4. Test `create::sqlite_is_the_default`: with `edda.yaml` backend `sqlite` and no `-d`,
   file body contains `SQLite migration`.
5. Test `create::d_postgres_refuses_and_writes_nothing` (A18): `edda.yaml` says
   `sqlite`, command is `edda create add_users -d postgres` → exit 9, stderr contains
   `postgres` and `not supported`, and `migrations/` still holds only
   `0000_init_migrator.sql`.
6. Test `create::d_d1_refuses_and_writes_nothing` (A18): `-d d1` → exit 9, no new file.
6b. Test `create::d_flag_override_is_reported_before_refusal`: in the case-5 run the
   resolved backend is `postgres` (unit assertion on
   `Config::with_backend_override`) — i.e. the flag did override the file, and the
   refusal is about the backend, not about parsing (Design 3.e + A18).
7. Test `create::missing_folders_exit_4`: initialized config but no folders → exit 4
   and stderr contains `edda init` (Req 33).
8. Test `create::invalid_name_exit_2`: `edda create "Add Users"` → exit 2 and no file.
9. Test `create::id_exhausted_exit_6_no_file`: with `migrations/9999_x.sql` → exit 6
   and directory listing still has exactly the pre-existing files (Req 37).
10. Test `create::file_names_parse_with_our_grammar` — `MigrationName::parse` succeeds
    on every file created by tests 1–6 (Req 21).
11. Test `create::sqlite_backend_still_default`: no `-d`, config `sqlite` → file
    created, body contains `SQLite migration` (Req: Design 3.b).
12. `cargo test --test cmd_create` passes.

## Out of scope

`-f`/`-t` companions (T404), `--no-transaction` (T405), any non-SQLite template content
(Req 5/6 are `[future]`, A18).
