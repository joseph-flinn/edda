# T202 — Migrations-table DDL template

**Set:** 3 — DB abstraction
**Depends on:** T200, T100
**Spec:** Req 10, 11; Design 1.d; Tech Note 1; A6
**Accepted defaults:** A6, A11, A16 (seed-row statements)
**Scope:** `src/db/ddl.rs`

## Goal

The single source of the `edda_migrations` DDL, with the table name substituted from
config, so both `init` (generated `.sql` file) and `Backend::create_migrations_table`
emit the same schema.

## Deliverables

- `pub fn create_table_sql(table: &str) -> String` producing exactly the Tech Note 1
  shape with `${config.migration_table}` replaced:
  ```sql
  CREATE TABLE IF NOT EXISTS <table> (
      name TEXT UNIQUE PRIMARY KEY,
      is_transition BOOLEAN DEFAULT FALSE NOT NULL,
      in_transition_state BOOLEAN DEFAULT FALSE NOT NULL,
      applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP NOT NULL
  );
  ```
- `pub fn seed_rows_sql(table: &str, rows: &[SeedRow]) -> String` emitting one
  `INSERT OR IGNORE INTO <table> (name, is_transition, in_transition_state) VALUES
  (...);` per row, single-quoted with `'` doubled for escaping (used by brownfield init,
  T401).
- `pub fn exists_sql(table)`, `pub fn select_applied_sql(table)`,
  `pub fn insert_applied_sql(table)`, `pub fn update_in_transition_state_sql(table)` —
  all taking the table name already validated by `Config` (T101 identifier regex).
- Unit tests.

## Acceptance criteria (deterministic)

1. Test `ddl::tests::create_table_sql_matches_spec` asserts the returned string equals
   the block above with `<table>` = `edda_migrations` after trimming trailing
   whitespace (compare with `assert_eq!` on normalized whitespace).
2. Test `ddl::tests::create_table_sql_honours_custom_table_name`: `create_table_sql
   ("my_mig_tbl")` contains `CREATE TABLE IF NOT EXISTS my_mig_tbl` and no
   `edda_migrations`.
3. Test `ddl::tests::seed_rows_escape_single_quotes`: seeding name `a'b` produces
   `...'a''b'...`.
4. Test `ddl::tests::seed_rows_emit_one_statement_per_row`: 3 rows → 3 statements
   (split on `;` yields 4 parts, last blank) and each statement contains
   `INSERT OR IGNORE`.
5. Test `ddl::tests::statements_are_valid_sql`: every generated statement executes
   successfully against an in-memory `rusqlite` connection (create table, then seed 2
   rows, then select/insert/update helpers).
6. `cargo test ddl::` passes.

## Out of scope

Executing these from commands; brownfield row selection (T401).
