# T407 — `edda apply` transition lifecycle

**Set:** 5 — Commands
**Depends on:** T406, T304
**Spec:** Req 11, 12; Design 2.d, 2.e, 2.f; Req 34
**Accepted defaults:** A24 (test-only fail-after hook)
**Scope:** `src/commands/apply.rs`

## Goal

Transitions are registered in the table, run while they are in transition state, and
only then cleared — the mechanism that makes evolutionary designs deployable.

## Deliverables

- After the `plan.migrations` loop (T406), in the same `apply` invocation:
  1. Diff `applied_rows()` where `is_transition == true` against
     `transition_migrations/` (Design 2.d).
  2. For each new transition: `insert_applied(name, true, true)` **before** running it
     (Design 2.e), printed as `registered transition <name>`.
  3. Run every transition with `in_transition_state == true` in ascending index order
     (Design 2.f) via `run_migration` with `is_transition = true`,
     `in_transition_state = true`.
  4. On success: `set_in_transition_state(name, false)` (Design 2.c) and print
     `applied transition <name>`.
  5. Registering and running the same transition must be two separate DB steps, so an
     interrupt between them leaves `in_transition_state == true` and the next `apply`
     re-runs it (Req 11/Design 2.f).
  6. A transition whose local file is missing but whose row is present → drift handling
     is left to `status`; `apply` warns on stderr and skips it (no run, no state change).
- Exit 0 on success.
- Integration tests `tests/cmd_apply_transitions.rs`.

## Acceptance criteria (deterministic)

Fixture: `migrations/0001_add_users.sql` creating `users`, companion
`transition_migrations/0002_transition_0001_add_users.sql` doing
`INSERT INTO users (email) VALUES ('synced')` guarded to be idempotent via
`WHERE NOT EXISTS`.

1. Test `apply_transitions::registers_then_runs`: after `edda apply`, `table_rows()`
   contains `("0002_transition_0001_add_users","1","0")` and the `users` table holds the
   synced row.
2. Test `apply_transitions::state_flag_is_true_between_phases`: use the test-only env
   hook `EDDA_TEST_FAIL_AFTER=<transition-name>` that makes `apply` return `E_ERROR`
   immediately after registering and before running; assert the row exists with
   `("...","1","1")`. Comment the hook as test-only (AGENTS rule 3).
3. Test `apply_transitions::rerun_completes_a_half_done_transition`: build on case 2
   (flag `1,1`), run `edda apply` → exit 0, row becomes `("...","1","0")`, and total row
   count is unchanged (no duplicate registration).
4. Test `apply_transitions::does_not_rerun_completed_transition`: second `edda apply`
   does not insert a second synced row (`SELECT COUNT(*) FROM users` unchanged) and
   prints no `applied transition`.
5. Test `apply_transitions::transitions_run_after_all_pending_migrations`: fixture with
   `0003_new.sql` pending and transition `0002_transition_0001_...` pending; assert
   stdout order is `applied 0003_new` before `applied transition 0002_...`
   (Design 2.c then 2.f).
6. Test `apply_transitions::multiple_transitions_run_in_index_order` with transitions
   `0002_...` and `0004_...` (bases 0001 and 0003): stdout lists 0002 before 0004.
7. Test `apply_transitions::missing_local_file_warns_and_skips`: applied row
   `0002_transition_0001_x` with `in_transition_state = 1` and no file → exit 0, stderr
   names the missing name, flag stays `1`.
8. Test `apply_transitions::no_files_moved`: `transition_migrations/` still contains its
   file after apply (only `finalize` moves files, Req 22).
9. `cargo test --test cmd_apply_transitions` passes.

## Out of scope

Failure/exit-5 reporting (T408), `finalize` (T410).
