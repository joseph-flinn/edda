# T203 — SQLite migrations-table CRUD

**Set:** 3 — DB abstraction
**Depends on:** T201, T202
**Spec:** Req 10, 11, 12; Design 2.a, 2.c, 2.f
**Accepted defaults:** A6, A11, A19
**Scope:** `src/db/sqlite.rs`

## Goal

Read and write `edda_migrations` rows through the trait, so plan/apply logic never
contains SQL.

## Deliverables (replace `todo_error()` stubs in `impl Backend for SqliteBackend`)

- `migrations_table_exists` — `sqlite_master` lookup, prepared with the table name as
  pattern argument (no string interpolation of the name beyond `ddl::` helpers).
- `create_migrations_table` — executes `ddl::create_table_sql`.
- `applied_rows` — `SELECT name, is_transition, in_transition_state FROM <table>
  ORDER BY name`, mapped to `MigrationRow` (SQLite booleans stored as 0/1 → map
  `0=>false`, `1=>true`, anything else → `E_BACKEND`).
- `insert_applied(name, is_transition, in_transition_state)` — insert with
  `ON CONFLICT(name) DO NOTHING`; a conflicting row with **different** flags is not an
  error at this layer.
- `set_in_transition_state(name, value)` — `UPDATE`, and if 0 rows changed return
  `E_BACKEND` naming the missing row (invariant: transitions are always logged first).
- All errors from `rusqlite` map to `E_BACKEND` with the SQL and the SQLite message.
- Unit tests against `:memory:` / temp-file DBs.

## Acceptance criteria (deterministic)

1. Test `sqlite::tests::applied_rows_empty_table_returns_empty_vec`.
2. Test `sqlite::tests::insert_then_applied_rows_round_trip` asserts
   `applied_rows() == vec![("0001_add_users".into(), false, false),
   ("0002_transition_0001_add_users".into(), true, true)]` in that sorted order.
3. Test `sqlite::tests::insert_is_idempotent_on_duplicate_name`: inserting the same
   name twice leaves exactly 1 row (`SELECT COUNT(*) == 1`).
4. Test `sqlite::tests::set_in_transition_state_flips_flag` then re-reads it.
5. Test `sqlite::tests::set_in_transition_state_missing_row_is_backend_error`:
   `code == E_BACKEND` and message contains the missing name.
6. Test `sqlite::tests::create_table_is_idempotent` — calling `create_migrations_table`
   twice does not error (`IF NOT EXISTS`).
7. Test `sqlite::tests::custom_table_name_is_used`: config table `my_mig_tbl` → rows
   exist only in that table (assert `sqlite_master` names).
8. `cargo test db::sqlite` passes.

## Out of scope

Running migration SQL (T205), plan logic (T304).
