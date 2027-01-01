# T706 — D1 conformance and end-to-end coverage

**Set:** 8 — D1
**Depends on:** T601, T701, T704, T705
**Spec:** Req 6, 7, 15; Tech Notes 3, 5
**Accepted defaults:** A25
**Scope:** `tests/backend_conformance.rs`, `tests/e2e_d1.rs`, `Cargo.toml`

## Goal

D1 passes the same backend guarantees as SQLite, and a real-binary lifecycle runs
against a mocked D1 (Tech Note 5) with an optional live run.

## Deliverables

- `tests/backend_conformance.rs`: a `d1` factory over `FakeTransport`; the shared
  assertion bodies are not edited.
- `tests/e2e_d1.rs` (`[[test]] name = "e2e_d1"`): the real binary against a local
  HTTP stub that serves the D1 API over `FakeTransport` semantics: `init` → apply the
  init migrator → `create` → `apply` → `status` → `finalize` → `apply`.
- One live test in the same file, `#[ignore]`, run only with `EDDA_D1_LIVE=1` plus
  account/database/token env vars, against a throwaway database (T700). It never runs
  in `cargo test`.

## Acceptance criteria (deterministic)

1. `cargo test --test backend_conformance` runs the 10 assertions for `d1` as well
   (`d1::<assertion_name>`), all passing.
2. The assertion-7/9 partial-commit expectation for D1 matches SQLite (transactional:
   nothing; autocommit: earlier statements visible).
3. `cargo test --test e2e_d1` passes with no network access.
4. `grep -c 'ignore' tests/e2e_d1.rs` is exactly 1 (the live test).
5. `cargo test` passes.

## Out of scope

Running the live test in CI.
