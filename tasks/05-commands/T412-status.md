# T412 — `edda status`

**Set:** 5 — Commands
**Depends on:** T304, T406 (backend plumbing), T411 (output helpers)
**Spec:** Req 31, 36, 39; Design 6.a–6.e; A9
**Accepted defaults:** A19, A20
**Scope:** `src/commands/status.rs`, `tests/cmd_status.rs`

## Goal

Report the local-vs-DB difference, and make drift distinguishable from merely-pending
work by exit code alone.

## Deliverables

- `commands::status::run(args: { fail_on_pending }, ctx)`:
  1. Connect (→ 9 on unreachable/refused, Req 39), then
     `migrations_table_exists()` false → `E_NOT_INITIALIZED` (4) with a message that
     states the table is missing and a hint containing `edda init`; **never** print
     "nothing applied" in that case (Req 31, Design 6.c).
  2. `Plan::build` (T304); classify: pending migrations, queued transitions,
     applied-not-local (drift), in-sync.
  3. Human output sections in this order, each printed even when empty:
     ```
     pending migrations:
       0002_backfill
     pending transitions:
       0003_transition_0001_add_users
     drift (applied but missing locally):
       0004_dropped
     applied: 2
     ```
  4. `--json` (Design 6.a): `{"ok":true,"migrations":[...],"transitions":[...],
     "finalizations":[...],"drift":[...],"applied":N}` where `migrations` = local
     pending, `transitions` = queued, `finalizations` = local finalization files.
  5. Exit codes: 0 when local and DB agree (pending allowed, Req 36); 7 on drift
     (Req 36/26); `--fail-on-pending` → 5 when anything is queued (Req 36, A9);
     precedence 4 → 9 → 7 → 5 (A8).
- Integration tests.

## Acceptance criteria (deterministic)

1. Test `status::in_sync_exits_0`: init + apply everything → exit 0, stdout contains
   `applied: 2` (init_migrator + one migration) and empty pending sections.
2. Test `status::pending_is_not_an_error` (Req 36): 2 unapplied migrations → exit 0 and
   both names listed under `pending migrations:`.
3. Test `status::drift_exits_7` (Req 36/26): applied row `0004_dropped` with no local
   file → exit 7, stdout contains `drift` and `0004_dropped`.
4. Test `status::drift_wins_over_pending`: both conditions → exit 7.
5. Test `status::fail_on_pending_exits_5`: pending work + `--fail-on-pending` → exit 5,
   message names the queued items.
6. Test `status::fail_on_pending_clean_exits_0`: nothing queued + the flag → exit 0.
7. Test `status::fail_on_pending_and_drift_exits_7` (precedence A8).
8. Test `status::missing_table_exits_4_with_init_hint` (Req 31): DB exists, table does
   not → exit 4, stderr contains `edda init`, stdout does **not** contain `applied: 0`
   or `nothing`.
9. Test `status::unreachable_db_exits_9` (Req 39) and message contains the configured
   path.
10. Test `status::json_shape` — full `assert_eq!` against the documented object for a
    fixture with 1 pending migration, 1 queued transition, 1 finalization file and
    `applied: 1`.
11. Test `status::json_error_is_one_object` — with `--json` and a missing table, stdout
    is exactly one JSON object with `ok:false`, `error.code == "E_NOT_INITIALIZED"`
    (Req 41), and the `edda init` hint appears in stderr, not stdout.
12. Test `status::transition_in_transition_state_counts_as_pending`: applied row
    `(0002_transition_0001_x, 1, 1)` with the file present → listed under
    `pending transitions:` and `--fail-on-pending` exits 5.
13. `cargo test --test cmd_status` passes.

## Out of scope

`apply` execution paths, JSON error envelope for other commands (T501).
