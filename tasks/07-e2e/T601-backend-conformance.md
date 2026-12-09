# T601 — Backend conformance suite (fake + SQLite)

**Set:** 7 — E2E
**Depends on:** T200, T205
**Spec:** Req 3, 4, 7; Tech Note 3
**Accepted defaults:** A10, A19
**Scope:** `tests/backend_conformance.rs`, `src/db/mod.rs`

## Goal

One shared set of assertions every backend must satisfy, so a Postgres/D1 backend added
later is verified by the same tests (minimizing per-backend E2E work, Tech Note 3).

## Deliverables

- `tests/backend_conformance.rs` with
  `fn conformance<B: BackendFactory>(factory: B)` containing the shared assertions:
  1. `migrations_table_exists` false → `create_migrations_table` → true (twice is
     idempotent).
  2. `applied_rows()` empty on a fresh table.
  3. `insert_applied` + `applied_rows` round trip, sorted by name, flags preserved.
  4. Duplicate `insert_applied` does not duplicate rows.
  5. `set_in_transition_state` true→false and the missing-row error case.
  6. `run_migration` transactional success: SQL and row both visible.
  7. `run_migration` transactional failure: neither SQL effects nor row.
  8. `run_migration` autocommit: all statements run, row inserted, count reported.
  9. `run_migration` autocommit failure: row absent, earlier statements visible.
  10. `applied_at` is non-null after `insert_applied`.
- Run it against `FakeBackend` and `SqliteBackend` (two `#[test]` fns calling the same
  generic function; no `#[ignore]`).
- `src/db/mod.rs`: `pub trait BackendFactory { fn create() -> Self::Backend }` (or a
  plain `fn` parameter) so the suite stays generic — keep it minimal, documented.

## Acceptance criteria (deterministic)

1. `cargo test --test backend_conformance` passes with exactly 20 `#[test]` functions
   (10 assertions × 2 backends), named
   `sqlite::<assertion_name>` / `fake::<assertion_name>` (implemented via two macro- or
   explicitly-named wrappers).
2. Both backends pass all 10 assertions — no `#[ignore]`, no `assert!(true)` placeholders
   (`grep -c 'ignore' tests/backend_conformance.rs` is 0).
3. Assertion 7 and 9 are the same shared function and both backends show the differing
   semantics documented in T205 (assert with backend-specific expectations encoded in the
   shared fn through one `ExpectedPartialCommit` bool parameter, documented).
4. Adding a third dummy backend factory in a scratch branch makes the suite compile and
   run without editing the assertion bodies (verify locally; state the result in the PR
   message/commit note).
5. `cargo test` passes.

## Out of scope

Postgres/D1 implementations (Req 5/6 are `[future]`).
