# T701 — D1 backend over a transport, with a fake transport

**Set:** 8 — D1
**Depends on:** T700, T205
**Spec:** Req 3, 6, 40, 43; Tech Notes 3, 5
**Accepted defaults:** A25, A11, A19
**Scope:** `src/db/d1/mod.rs`, `src/db/d1/transport.rs`, `src/db/d1/fake.rs`, `src/db/mod.rs`

## Goal

All D1 logic lives behind a `Transport` so it is unit-testable without a network; the
HTTP client (T702) stays a thin adapter.

## Deliverables

- `transport.rs`: `pub trait Transport { fn query(&self, sql: &str) -> Result<Vec<QueryResult>>; }`
  with `QueryResult { rows: Vec<serde_json::Map<String, Value>> }`, shaped by the
  T700 findings. One call is one D1 request.
- `FakeTransport` in `src/db/d1/fake.rs`, `pub` like `db::fake::FakeBackend` so the
  conformance suite (T706) can use it, backed by in-memory `rusqlite` that emulates D1:
  - each `query` call runs inside one transaction and rolls back entirely on any
    statement error;
  - rejects `BEGIN`/`COMMIT`/`ROLLBACK`/`SAVEPOINT` with an error like the API's;
  - can be armed to fail the Nth statement, and records every request it received.
- `D1Backend<T: Transport>` implementing `Backend`, reusing `ddl` and `split` unchanged:
  - `migrations_table_exists`, `create_migrations_table`, `applied_rows`,
    `insert_applied`, `set_in_transition_state` via one request each; rows decode
    `0`/`1` as booleans.
  - `run_migration`, transactional: check `interrupt` once, then send **one** request
    holding every split statement followed by the row insert (A25). The row values are
    embedded with the escaping of `ddl::seed_rows_sql`, not bound.
  - `run_migration`, `no_transaction`: one request per statement with an `interrupt`
    check between, then the row insert; a failure returns the partial-failure error
    with `statements_run`, as `SqliteBackend::run_autocommit` does.
  - SQL errors are `E_BACKEND` with D1's message. On the autocommit path they name the
    statement; on the transactional path D1 does not say which statement failed
    (T700 §3), so the error names the migration and says the statement is unknown.
  - A split statement over 100 KB is refused before sending, as `E_BACKEND` naming
    the migration and the limit (T700 §6).
  - Row reads alias every selected column (T700 §3).
- `src/db/mod.rs`: `pub mod d1;`.

## Acceptance criteria (deterministic)

1. Unit test `transactional_run_is_one_request`: a 3-statement body produces exactly one
   recorded request containing the 3 statements and the row insert.
2. Unit test `transactional_failure_leaves_nothing`: arming statement 2 to fail leaves
   neither statement 1's effect nor the row.
3. Unit test `autocommit_runs_one_request_per_statement`: 3 statements → 4 requests.
4. Unit test `autocommit_failure_keeps_earlier_statements`: arming statement 2 leaves
   statement 1's effect, no row, and the error reports `statements_run == 1`.
5. Unit test `interrupt_before_send_sends_nothing`: a raised interrupt on the
   transactional path records zero requests.
6. Unit test `no_begin_is_ever_sent`: across tests 1–5 no recorded request contains
   `BEGIN`, `COMMIT` or `ROLLBACK` (case-insensitive).
7. Unit test `names_with_quotes_round_trip`: a migration named `0001_o'brien` is
   inserted and read back unchanged.
8. Unit test `oversized_statement_is_refused_before_sending`: a 100,001-byte statement
   records zero requests and returns `E_BACKEND` mentioning `100 KB`.
9. `cargo test` passes.

## Out of scope

HTTP (T702), wiring into commands (T704).
