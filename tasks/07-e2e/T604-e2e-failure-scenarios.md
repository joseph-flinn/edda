# T604 — E2E: failure, drift and id-space scenarios

**Set:** 7 — E2E
**Depends on:** T600, T408, T412
**Spec:** Req 18, 34, 36, 38, 39, 40; Design 2.c, 6.b
**Accepted defaults:** A17, A22 (`apply` exits 0 on drift), A24
**Scope:** `tests/e2e/failures.rs`

## Goal

The operator-visible disaster scenarios behave as specified end to end, with the right
exit code and a database state that a human can reason about.

## Deliverables (`tests/e2e/failures.rs`)

1. `apply_failure_rolls_back_and_blocks_the_queue` — 3 queued migrations, #2 fails;
   exit 5, only #1 committed, #3 still pending; fix #2, re-apply → exit 0, all applied.
2. `apply_failure_in_transition_leaves_state_flag_set` — failing transition keeps the
   DB in a re-runnable state and the next apply finishes it.
3. `drift_detected_and_reported` — delete an applied migration file locally →
   `edda status` exits 7, `--json` lists it under `drift`, and
   `edda apply` still exits 0 (drift is `status`'s job only — assert that explicitly).
4. `unreachable_database_exits_9_everywhere` — bad `sqlite.path` for `apply`, `status`;
   both exit 9 with the path in the message (Req 39).
5. `unsupported_backend_exits_9` — `backend: postgres` (A10) for `apply` and `status`.
6. `id_space_exhausted_blocks_create_and_finalize` — `migrations/9999_x.sql`;
   `edda create y` → 6, `edda finalize 1` → 6, `edda init` on a fresh brownfield → 6,
   and no file created/moved in any case (Req 18, 37).
7. `unwritable_sql_file_exits_8` — `chmod 000` a queued migration → `edda apply` exits 8
   and no rows are written (Req 38).
8. `interrupt_mid_apply_exits_130` — SIGINT during apply (T005 hook) → 130, no row for
   the unfinished migration, previously applied rows intact (Req 40).
9. `non_sql_file_blocks_the_folder` — `migrations/notes.md` → `apply`/`list` exit 8
   naming the file (Req 21).

## Acceptance criteria (deterministic)

1. `cargo test --test e2e_sqlite failures` passes (9 tests).
2. Scenario 1 asserts row sets before/after with `assert_rows`, not message text.
3. Scenario 3 asserts both exit code 7 **and** `apply` exit 0 on the same fixture.
4. Scenario 6 asserts, per command, that the sorted folder listing is byte-identical
   before and after (no file created or moved).
5. Scenario 8 asserts `stdout` contains no `applied <name>` line for the interrupted
   migration.
6. Each scenario restores permissions it changes (`chmod`) so the temp dir is removable.
7. `cargo test` full suite passes.

## Out of scope

JSON envelope conformance (T501), Postgres/D1 behaviour beyond the unsupported-backend
exit.
