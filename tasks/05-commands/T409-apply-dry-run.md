# T409 — `edda apply --dry-run`

**Set:** 5 — Commands
**Depends on:** T406, T407
**Spec:** Req 16, 35; Design 2.g; A7
**Accepted defaults:** A7, A22 (drift is not an apply error)
**Scope:** `src/commands/apply.rs`, `tests/cmd_apply_dry_run.rs`

## Goal

The plan is computed and printed without a single write to the database, and exit 0 even
when work is queued.

## Deliverables

- `--dry-run` short-circuits after `Plan::build`:
  - No `run_migration`, no `insert_applied`, no `set_in_transition_state` call.
  - Human output, in execution order: migrations first, then transitions, one line each:
    ```
    planned migration    0001_add_users
    planned migration    0002_backfill [no-transaction]
    planned transition   0003_transition_0001_add_users
    ```
    `[no-transaction]` printed only for files carrying the directive (Design 2.g).
  - Trailing summary `dry run: 2 migration(s), 1 transition(s)`; with an empty plan
    `nothing to apply`.
  - `--json` shape (A7): `{"ok":true,"dry_run":true,"migrations":[{"name":...,
    "no_transaction":bool}],"transitions":[{"name":...,"no_transaction":bool}]}`.
  - Exit 0 when the plan was computed even with queued items (Req 35).
  - Missing table → 4; unreadable DB → 9 — same as a real apply (Req 35).
- Integration tests.

## Acceptance criteria (deterministic)

1. Test `dry_run::writes_nothing`: snapshot the DB file bytes and the three folders
   before/after `edda apply --dry-run` with 2 pending migrations → byte-identical, exit 0.
2. Test `dry_run::prints_planned_migrations_in_order`: stdout lines are exactly the
   expected `planned migration ...` sequence.
3. Test `dry_run::marks_no_transaction_migrations`: a migration with the directive →
   its line ends with `[no-transaction]`; a normal migration's line does not contain it.
4. Test `dry_run::lists_transitions`: a pending transition appears as
   `planned transition 0003_transition_0001_add_users`.
5. Test `dry_run::exits_0_with_pending_work` (Req 35).
6. Test `dry_run::empty_plan_says_nothing_to_apply` and exits 0.
7. Test `dry_run::missing_migrations_table_exits_4` (Req 35).
8. Test `dry_run::unreachable_db_exits_9` (Req 35).
9. Test `dry_run::json_shape` — `--json --dry-run` stdout parses to the exact object
   above (assert field names and the `no_transaction` booleans).
10. Test `dry_run::does_not_connect_for_writes`: run against a read-only DB file
    (`chmod 444`) with a pending migration → exit 0 (proves no write was attempted).
11. `cargo test --test cmd_apply_dry_run` passes.

## Out of scope

Real apply behaviour (T406/T407), `status` diffing (T412).
