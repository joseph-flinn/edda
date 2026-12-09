# T408 — `edda apply` failure reporting, rollback and interrupt

**Set:** 5 — Commands
**Depends on:** T406, T407
**Spec:** Req 34, 40, 43; Design 2.c, 2.f
**Accepted defaults:** A20, A24
**Scope:** `src/commands/apply.rs`, `tests/cmd_apply_failure.rs`

## Goal

When a migration blows up, `apply` stops cleanly, leaves the DB exactly as it was for
that migration, and tells the user precisely what ran and what did not.

## Deliverables

- Wrap the run loops so the **first** failing migration/transition:
  - aborts the loop (no later item runs),
  - returns `E_APPLY_FAILED` (exit 5) whose message names the failing file and the
    backend error text (statement line from T204 when available),
  - prints to stderr, after the error line, a block:
    ```
    applied before failure:
      0001_add_users
    not applied:
      0002_bad_sql
      0003_after
    ```
    (both sections printed, empty when there is nothing in them),
  - for `-- no-transaction` migrations, adds the Req 43 warning line
    `migration ran outside a transaction; make it idempotent before the next edda apply`
    and names the statements already executed.
- `Interrupt::check()` between every migration **and** between statements of an
  autocommit migration; an interrupt returns `E_INTERRUPTED` (130) and writes no row for
  the unfinished migration (Req 40).
- No `applied ...` line is printed for a migration that did not commit.
- Integration tests.

## Acceptance criteria (deterministic)

1. Test `apply_failure::exits_5_and_stops`: fixture `0001_good.sql`,
   `0002_bad.sql` (`INSERT INTO nope VALUES(1);`), `0003_after.sql` → exit code 5, and
   `table_rows()` == `[0000_init_migrator, 0001_good]` only (Req 34).
2. Test `apply_failure::rolled_back_the_failed_migration`: the object created by
   statement 1 of `0002_bad.sql` (transactional, no directive) does not exist after the
   run.
3. Test `apply_failure::reports_ran_and_did_not_run`: stderr contains
   `applied before failure:` followed by `0001_good`, and `not applied:` followed by
   `0002_bad` and `0003_after` in that order.
4. Test `apply_failure::names_the_backend_error`: stderr contains the substring
   `no such table: nope`.
5. Test `apply_failure::autocommit_path_warns`: `0002_bad.sql` carrying
   `-- edda: no-transaction` → exit 5, stderr contains
   `ran outside a transaction`, and the table from statement 1 **does** exist while
   `applied_rows()` has no `0002_bad` row.
6. Test `apply_failure::failed_transition_is_not_logged`: failing transition file →
   exit 5, `table_rows()` has no row for that transition name (Design 2.f), and no later
   transition ran.
7. Test `apply_failure::resume_after_fix`: fix `0002_bad.sql` and re-run `edda apply` →
   exit 0 and rows are `0000,0001,0002,0003` with no duplicates.
8. Test `apply_failure::sigint_exits_130_without_logging`: use `EDDA_TEST_BLOCK_MS`
   (T005) on an `apply` with 1 pending migration; send SIGINT → exit 130, pending row
   absent, and stdout has no `applied 0001` line (Req 40).
9. `cargo test --test cmd_apply_failure` passes.

## Out of scope

JSON rendering of the error (T501), drift exit 7 (T412).
