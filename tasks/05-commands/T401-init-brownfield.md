# T401 — `edda init` (brownfield import)

**Set:** 5 — Commands
**Depends on:** T400, T301, T304
**Spec:** Design 1.d, 1.f; Req 10, 11, 12, 14
**Accepted defaults:** A16 (brownfield import = seed rows inside the generated `init_migrator` file)
**Scope:** `src/commands/init.rs`

## Goal

Importing an existing database: `init` writes an `init_migrator` migration that creates
the table **and** seeds rows so already-applied local migrations are never re-run.

## Deliverables

- Extend `init::run`: when `migrations/` already contains `.sql` files other than
  `*_init_migrator.sql` (brownfield), use `next_id` (T302) for the file name
  `{next_id}_init_migrator.sql` (Design 1.d) and append
  `ddl::seed_rows_sql(table, rows)` (T202) with one row per existing local migration:
  - files in `migrations/` → `(stored_name, is_transition=false,
    in_transition_state=false)`
  - files in `transition_migrations/` → `(stored_name, is_transition=true,
    in_transition_state=true)` (Req 11)
  - files in `finalization_migrations/` → **no rows** (Req 12)
- Rows sorted by `stored_name` for byte-deterministic file output.
- Warn on stderr: `init_migrator must be applied by itself before any other migration`.
- Exit 0; still no DB connection.
- Integration tests in `tests/cmd_init_brownfield.rs`.

## Acceptance criteria (deterministic)

1. Test `init_brownfield::names_file_with_next_id`: existing
   `migrations/0001_a.sql`, `migrations/0002_b.sql` → created file is
   `migrations/0003_init_migrator.sql`, exit 0.
2. Test `init_brownfield::transition_index_counts_toward_next_id`: existing
   `migrations/0001_a.sql` + `transition_migrations/0002_transition_0001_a.sql` →
   file `0003_init_migrator.sql`.
3. Test `init_brownfield::seeds_existing_migrations`: the generated file contains, in
   sorted order, the statements
   `INSERT OR IGNORE INTO edda_migrations (name, is_transition, in_transition_state)
   VALUES ('0001_a.sql', FALSE, FALSE);` and `... ('0002_b.sql', FALSE, FALSE);`.
4. Test `init_brownfield::seeds_transitions_as_transitions`: with
   `transition_migrations/0002_transition_0001_a.sql`, the file contains
   `VALUES ('0002_transition_0001_a.sql', TRUE, TRUE);` (Req 11).
5. Test `init_brownfield::does_not_seed_finalizations`: with
   `finalization_migrations/0009_finalize_0001_a.sql`, no statement mentions
   `0009_finalize_0001_a` (Req 12).
6. Test `init_brownfield::generated_file_is_executable_sql`: run the generated file's
   statements against a temp SQLite DB with `rusqlite::execute_batch`, then assert
   `applied_rows()` equals exactly the seeded set with the expected flags.
7. Test `init_brownfield::greenfield_case_unchanged`: empty project still produces
   `0000_init_migrator.sql` with zero `INSERT` statements (T400 stays green).
8. Test `init_brownfield::warns_about_standalone_apply`: stderr contains
   `must be applied by itself`.
9. `cargo test --test cmd_init` passes (both init suites).

## Out of scope

Refusal cases and atomicity (T402), applying the file (T406).
