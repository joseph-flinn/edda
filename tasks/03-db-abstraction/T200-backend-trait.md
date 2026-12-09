# T200 — Backend trait and in-memory fake backend

**Set:** 3 — DB abstraction
**Depends on:** T001, T002
**Spec:** Req 3, 7; Tech Note 3
**Accepted defaults:** A6 (row identity is `stored_name`), A19 (no checksum column)
**Scope:** `src/db/mod.rs`, `src/db/fake.rs`

## Goal

The seam that keeps migrator logic backend-agnostic and unit-testable without a real
database (Tech Note 3).

## Deliverables (`src/db/mod.rs`)

- `pub struct MigrationRow { pub name: String, pub is_transition: bool,
  pub in_transition_state: bool }`
- `pub struct AppliedQuery` / no filters needed beyond “all rows”.
- `pub trait Backend` (object-safe) with exactly:
  - `fn migrations_table_exists(&self) -> Result<bool>`
  - `fn create_migrations_table(&self) -> Result<()>`
  - `fn applied_rows(&self) -> Result<Vec<MigrationRow>>`
  - `fn insert_applied(&self, name: &str, is_transition: bool,
  in_transition_state: bool) -> Result<()>`
  - `fn set_in_transition_state(&self, name: &str, value: bool) -> Result<()>`
  - `fn run_sql(&self, sql: &str, opts: &RunOpts) -> Result<()>` — runs one migration
    file body, `RunOpts { in_transaction: bool }`
  - `fn begin/commit/rollback` are **not** exposed; transaction handling is inside
    `run_sql`/`insert_applied` composites (Req 43).
- `pub enum BackendKind { Sqlite, Postgres, D1 }` with `as_str()`, `FromStr`
  (`sqlite|postgres|d1`).
- `src/db/fake.rs`: `FakeBackend` — `Arc<Mutex<Vec<MigrationRow>>>` plus a
  `Vec<String>` of executed SQL statements, with programmable failure
  (`fail_on_statement: Option<String>`, `table_exists: bool`) so plan/failure tests are
  deterministic without SQL.
- Unit tests for `FakeBackend` behaviour and `BackendKind::FromStr`.

## Acceptance criteria (deterministic)

1. Test `db::fake::tests::insert_then_read_back` inserts 2 rows and asserts
   `applied_rows()` equals the expected vector sorted by `name`.
2. Test `db::fake::tests::set_in_transition_state_updates_only_target_row`.
3. Test `db::fake::tests::run_sql_records_statements_and_fails_on_marker`: with
   `fail_on_statement = Some("BOOM")`, `run_sql("SELECT 1; BOOM")` returns `Err` and
   the fake records that the composite did not commit (applied rows unchanged).
4. Test `db::tests::backend_kind_from_str` asserts `sqlite/postgres/d1` parse, and
   `MySQL`, `""`, `SQLITE` (case-sensitive per A-config) return `Err` naming the
   allowed values.
5. Test `db::tests::trait_is_object_safe` — `fn _assert<O: Backend>() {}` used with
   `Box<dyn Backend>` compiles (compile-time assertion in the test module).
6. `cargo test db::` passes.

## Out of scope

SQLite implementation (T201–T205), DDL text templates (T202).
