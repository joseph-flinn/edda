# T406 — `edda apply` (migrations, happy path)

**Set:** 5 — Commands
**Depends on:** T203, T205, T304, T102
**Spec:** Req 10, 25, 43; Design 2.a–2.c
**Accepted defaults:** A5, A10, A11, A20
**Scope:** `src/commands/apply.rs`

## Goal

Apply pending local migrations in index order, committing and logging each one before
starting the next.

## Deliverables

- `commands::apply::run(args, ctx) -> Result<()>`, transitions part left to T407:
  1. Load config (T102) → connect backend (T201) → `migrations_table_exists()` false →
     `E_NOT_INITIALIZED` (4) with hint containing `edda init` (Req 31).
  2. `Backend` unreachable/refused → `E_BACKEND` (9) (Req 39).
  3. Scan inventory (T301), read `applied_rows()`, `Plan::build` (T304).
  4. Run each `plan.migrations` entry via `run_migration` (T205) with
     `is_transition = false`, one at a time, ascending index, and re-read applied rows
     after each success (Design 2.c: "DB state updated after every success").
  5. Print per migration: `applied 0001_add_users` to stdout; summary
     `applied 3 migration(s)` (exit 0).
  6. Call `Interrupt::check()` (T005) between migrations.
- Exit 0 when nothing is pending, printing `nothing to apply`.
- Integration tests `tests/cmd_apply.rs` (fixture project helper: init + create the DB
  file + apply the init migration via `rusqlite::execute_batch`).

## Acceptance criteria (deterministic)

1. Test `apply::applies_pending_in_index_order`: after applying
   `0001_a.sql`/`0002_b.sql` (written out of order), stdout is
   `applied 0001_a` then `applied 0002_b`, exit 0, and `table_rows()` ==
   `[("0000_init_migrator","0","0"), ("0001_a","0","0"), ("0002_b","0","0")]`.
2. Test `apply::creates_schema_described_by_migration`: a migration
   `CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT);` leaves a queryable
   `users` table (assert via `table_info('users')` returning 2 columns).
3. Test `apply::is_idempotent`: running `edda apply` twice → second run exit 0, stdout
   contains `nothing to apply`, row count unchanged.
4. Test `apply::stops_at_applied_row_not_at_index_gap`: with `0001`, `0003` present and
   `0001` already applied → only `0003` applied.
5. Test `apply::missing_migrations_table_exits_4` (Req 31): valid config pointing at a
   DB file with **no** `edda_migrations` table → exit 4, stderr contains `edda init`,
   and stdout does not contain `applied`.
6. Test `apply::bad_db_path_exits_9` (Req 39): config `sqlite.path` pointing to
   `<tmp>/absent/dev.db` → exit 9 and message contains `absent/dev.db`.
7. Test `apply::unsupported_backend_exits_9`: config `backend: postgres` (A10) → exit 9
   and stderr contains `unsupported`.
8. Test `apply::custom_table_name_is_used`: `migration_table: custom_migrations` →
   rows land in `custom_migrations` and `edda_migrations` does not exist.
9. Test `apply::applied_at_is_set_by_the_database` (A11): every row has a non-null
   `applied_at`.
10. `cargo test --test cmd_apply` passes.

## Out of scope

Transitions (T407), failure/rollback reporting (T408), `--dry-run` (T409).
