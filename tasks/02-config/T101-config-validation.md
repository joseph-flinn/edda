# T101 — Config value validation and error detail

**Set:** 2 — Config
**Depends on:** T100
**Spec:** Req 30; Design 8.d
**Accepted defaults:** A10, A20
**Scope:** `src/config.rs`

## Goal

Every invalid `dir`, `db`/`backend` or `migration_table` value is rejected as
`E_CONFIG` (exit 3) with a message naming the offending key.

## Deliverables

- `Config::validate(self) -> Result<Config>` called by `load`:
  - `dir` must be non-empty, must not be absolute, must not contain `..` as a path
    component.
  - `migration_table` must be non-empty and match `^[A-Za-z_][A-Za-z0-9_]*$`
    (it is interpolated into DDL/queries).
  - `database.backend` must be one of `sqlite | postgres | d1` (serde should already
    reject others; map the parse failure to `E_CONFIG` naming `database.backend`).
  - `backend: sqlite` requires a non-empty `database.sqlite.path`.
  - `backend: postgres` requires a non-empty `database.postgres.url_env`.
  - `backend: d1` requires non-empty `database.d1.account_id` and
    `database.d1.database_name`.
- Error messages contain the key path (`database.backend`, `migration_table`, …) and
  the value, and a `hint` naming the key to fix.
- Unit tests.

## Acceptance criteria (deterministic)

Table-driven test `config::tests::invalid_values_are_config_error` where each case is
`(yaml_fragment, expected_substring_of_message)` and each asserts `code == E_CONFIG`
(`as_i32() == 3`) and `message.contains(expected)` for:
1. `migration_table: "1bad"` → `migration_table`
2. `migration_table: "edda; drop"` → `migration_table`
3. `migration_table: ""` → `migration_table`
4. `dir: "/abs/path"` → `dir`
5. `dir: "../out"` → `dir`
6. `backend: mysql` → `database.backend`
7. `backend: sqlite` with `sqlite: {}` (no path) → `database.sqlite.path`
8. `backend: postgres` with no `url_env` → `database.postgres.url_env`
9. `backend: d1` with `account_id: ""` → `database.d1.account_id`
10. Valid control cases `edda_migrations`, `Migrations_1`, `dir: "app/db"` load `Ok`.

Also:
11. Test `config::tests::error_hint_names_the_key` asserts every error case above has
    `hint.is_some()` and the hint contains the same key path as the message.
12. `cargo test config::` passes (T100 tests still green).

## Out of scope

Command-level “config file required” policy (T102), backend connectivity (T201/T202).
