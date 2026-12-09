# T600 — Separate E2E test target

**Set:** 7 — E2E
**Depends on:** T400–T412, T004
**Spec:** Req 7, 8, 15
**Accepted defaults:** A10 (SQLite-only E2E), A16 (deploy step in the fixture)
**Scope:** `Cargo.toml`, `tests/e2e_sqlite.rs`, `tests/e2e/` module

## Goal

`edda`'s end-to-end suite is its own cargo test target that can be run — and must be
runnable — independently of the unit tests (Req 15).

## Deliverables

- `tests/e2e_sqlite.rs` declaring `mod e2e;` with helpers in `tests/e2e/mod.rs`:
  - `Greenfield::new() -> Project` — runs `edda init`, creates the SQLite file at the
    configured path, then applies `0000_init_migrator.sql` with
    `rusqlite::Connection::open(...).execute_batch(...)` (mirroring the deploy step from
    Design 1.f).
  - `Greenfield::create(&self, name, flags)`, `::apply(&self, flags)`,
    `::status(&self, flags)`, `::finalize(&self, id)` wrappers returning
    `std::process::Output`.
  - `fn assert_rows(project, expected: &[(&str, bool, bool)])`.
- `Cargo.toml`: `[[test]] name = "e2e_sqlite"` with `harness = true` (default), plus a
  `[profile]`-free setup; document in a comment that E2E tests are SQLite-only because
  Postgres/D1 are `[future]` (Tech Note 4/5).
- `tests/e2e/smoke.rs` — one trivial lifecycle test (init → create → apply → status)
  proving the target runs.
- `docs/testing.md`: the three commands (unit only / e2e only / all).

## Acceptance criteria (deterministic)

1. `cargo test --test e2e_sqlite` passes.
2. `cargo test --lib` passes **and** executes zero tests from `tests/e2e_sqlite.rs`
   (assert with `cargo test --lib 2>&1 | grep -c 'test e2e' == 0`).
3. `cargo test --tests -- --list` lists both unit and e2e test names, showing they are
   distinct targets.
4. E2E tests create everything under `tempfile::TempDir`; `git status --porcelain` is
   empty after `cargo test --test e2e_sqlite` (no fixture files left in the repo).
5. Each E2E test completes in < 2 s (`cargo test --test e2e_sqlite -- --nocapture` with
   a printed per-test duration; assert the printed total in a dedicated test that runs
   the smoke lifecycle once and asserts elapsed < 2 s).
6. `cargo test` (full) passes.

## Out of scope

The lifecycle scenarios themselves (T602–T604), non-SQLite backends.
