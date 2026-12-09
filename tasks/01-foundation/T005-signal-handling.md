# T005 — SIGINT handling and interrupt checkpoint

**Set:** 1 — Foundation
**Depends on:** T001, T002, T003, T004
**Spec:** Req 26 (130), 40
**Accepted defaults:** A24 (`EDDA_TEST_BLOCK_MS` test hook)
**Scope:** `src/signal.rs` (new), `src/cli.rs`, `src/main.rs`

## Goal

A user Ctrl-C results in exit code 130 and never leaves a logged row for a migration
that did not finish.

## Deliverables

- `src/signal.rs`:
  - `Interrupt` type holding an `Arc<AtomicBool>`; `Interrupt::install()` registers a
    Ctrl-C handler that sets the flag (use `ctrlc` crate or a raw `signal_hook`; add
    the dependency and note it in this file's doc comment).
  - `Interrupt::check(&self) -> Result<()>` → `Err(E_INTERRUPTED)` when set.
  - Test-only `Interrupt::for_testing()` / `trigger()` so the checkpoint logic is
    unit-testable without signals.
  - Test-only hook `EDDA_TEST_BLOCK_MS` env var: when set, `main` blocks for that many
    milliseconds after argument parsing and before executing the command. Used by the
    integration test to have a deterministic window to send a real SIGINT. Comment this
    as a test-only workaround (AGENTS rule 3).
- `cli.rs`/`main.rs`: install the handler after parsing; any error whose code is
  `E_INTERRUPTED` exits 130.
- Unit tests in `src/signal.rs`; integration test in `tests/signals.rs`.

## Acceptance criteria (deterministic)

1. Unit test `signal::tests::check_returns_interrupted_after_trigger` asserts
   `check()` before trigger is `Ok(())` and after `trigger()` is `Err` with
   `code == E_INTERRUPTED` and `as_i32() == 130`.
2. Unit test `signal::tests::interrupt_code_is_130` asserts
   `ErrorCode::E_INTERRUPTED.as_i32() == 130`.
3. Integration test `tests/signals.rs::sigint_exits_130`: spawn
   `env!("CARGO_BIN_EXE_edda") version` with `EDDA_TEST_BLOCK_MS=5000`, send
   `SIGINT`, wait; assert exit code == 130. Must pass on Linux without flakiness
   (run it 5 times in a row locally before finishing).
4. Integration test asserts `SIGINT` is not used for anything else: `edda version`
   without the env var still exits 0.
5. `cargo test` passes.

## Out of scope

Per-migration interrupt checks (T407–T409 call `Interrupt::check` between migrations).
