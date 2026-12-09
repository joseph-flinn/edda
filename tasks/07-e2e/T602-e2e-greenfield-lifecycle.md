# T602 — E2E: greenfield lifecycle

**Set:** 7 — E2E
**Depends on:** T600
**Spec:** Design 1, 2, 3, 5, 6; Req 10, 16, 25
**Accepted defaults:** A14 (finalize naming)
**Scope:** `tests/e2e/greenfield.rs`

## Goal

The full day-1 user story on SQLite, asserted step by step against the real binary and
the real database file.

## Deliverables (`tests/e2e/greenfield.rs`)

One long-form test `greenfield_full_lifecycle` plus focused tests:

1. `edda init` → tree created (T400 assertions, summarized).
2. Create the DB file and apply `0000_init_migrator.sql` (deploy step).
3. `edda status` → 0 pending, exit 0.
4. `edda apply --dry-run` → 0, nothing changes.
5. `edda create add_users -f -t` → 3 files (T404 names).
6. `edda apply --dry-run` → lists migration + transition, nothing changes (Req 16).
7. `edda status` → same plan, exit 0.
8. `edda apply` → exit 0; assert `edda_migrations` rows exactly
   `("0001_add_users",0,0)` and `("0002_transition_0001_add_users",1,0)`.
9. `edda list --json` → `migrations` has 2 entries (`0000`, `0001`),
   `transitions` 1, `finalizations` 1.
10. `edda finalize 1` → both files moved; `migrations/` gains
    `0003_finalize_0001_add_users.sql` (counted indexes are {0000, 0001} ∪ {0002}, so
    `next_id` is 3 — Design 4.f, A14) and keeps the transition file's own name.
11. `edda apply` → exit 0; the finalize file is logged as a plain migration
    (`is_transition = 0`, Req 25); the transition is **not** re-run.
12. Final `edda status` → exit 0, no pending, no drift.

## Acceptance criteria (deterministic)

1. `cargo test --test e2e_sqlite greenfield` passes.
2. After step 8, `table_rows()` equals exactly the expected vector (length 3 including
   `0000_init_migrator`).
3. After step 11, `table_rows()` contains `("0003_finalize_0001_add_users", 0, 0)` and
   still exactly one row for `0002_transition_0001_add_users` with `is_transition = 1,
   in_transition_state = 0`; `transition_migrations/` and
   `finalization_migrations/` are empty.
4. After step 11, `edda status --json` yields `drift: []` and empty pending arrays.
5. Every step asserts its exit code immediately; the test fails with the step number in
   the assertion message (helper `step(n, description)`).
6. The test leaves no files outside its `TempDir` (`git status --porcelain` empty).

## Out of scope

Failure paths (T604), brownfield (T603), Postgres/D1.
