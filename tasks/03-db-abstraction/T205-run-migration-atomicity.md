# T205 — Apply one migration: transactional and autocommit paths

**Set:** 3 — DB abstraction
**Depends on:** T203, T204
**Spec:** Req 34, 43; Design 2.c, 2.f
**Accepted defaults:** A24
**Scope:** `src/db/sqlite.rs`, `src/db/mod.rs`

## Goal

The atomic unit `run_migration`: migration SQL and its `edda_migrations` row commit
together, or nothing does (Req 43).

## Deliverables

- `pub struct MigrationToRun<'a> { pub name: &'a str, pub sql: &'a str,
  pub is_transition: bool, pub in_transition_state: bool, pub no_transaction: bool }`
- `Backend::run_migration(&self, m: &MigrationToRun) -> Result<RunOutcome>` where
  `RunOutcome { statements: u32, committed: bool }`, implemented for both
  `SqliteBackend` and `FakeBackend`:
  - **transactional** (`no_transaction == false`): `BEGIN IMMEDIATE`; execute each
    split statement; `INSERT` the row; `COMMIT`. Any statement or insert error →
    `ROLLBACK` and return the error (wrapped `E_APPLY_FAILED` at the command layer;
    this layer returns the raw backend message with `E_BACKEND` preserved as source).
    Rollback failure adds a second diagnostic line naming the DB file.
  - **autocommit** (`no_transaction == true`): execute statements one by one (no
    transaction), then insert the row; on failure no row is written; the returned error
    carries `statements_run: u32` so the caller can warn that a partial application
    must be made idempotent before the next `edda apply` (Req 43).
  - Interrupt check between statements via an `Interrupt` handle passed in (T005).
- Diagnostics (which statement index failed, line number from T204) go to stderr.
- Unit tests on `:memory:` DBs.

## Acceptance criteria (deterministic)

1. Test `sqlite::tests::run_migration_commits_sql_and_row`: after a successful run,
   the table created by the migration exists **and** `applied_rows()` contains the
   migration name.
2. Test `sqlite::tests::failed_migration_leaves_no_trace`: migration
   `CREATE TABLE ok(a); INSERT INTO nope VALUES(1);` → `Err`; then
   `sqlite_master` has no `ok` table and `applied_rows()` is empty.
3. Test `sqlite::tests::failed_migration_leaves_prior_migrations_intact`: run a good
   migration, then a bad one; assert the good migration's table and row are still
   present (2 rows in `sqlite_master` check limited to the one table).
4. Test `sqlite::tests::autocommit_path_runs_every_statement`: `no_transaction`
   migration with 3 statements → `RunOutcome.statements == 3` and row present.
5. Test `sqlite::tests::autocommit_failure_writes_no_row_but_keeps_earlier_statements`:
   3 statements where the 3rd fails → `Err`, `statements_run == 2` reported in the
   error/diagnostic, `applied_rows()` empty, and the table from statement 1 exists.
6. Test `sqlite::tests::transition_row_flags_are_written` — `is_transition: true,
   in_transition_state: true` land in the row.
7. Test `fake::tests::run_migration_failure_rolls_back_rows` — same invariant on the
   fake (asserted via `applied_rows()` and recorded statements).
8. `cargo test` passes.

## Out of scope

Ordering/multi-migration loops and exit code 5 mapping (T407/T408).
