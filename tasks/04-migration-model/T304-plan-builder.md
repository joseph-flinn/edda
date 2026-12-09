# T304 — Plan builder (pending, transitions, drift)

**Set:** 4 — Migration model
**Depends on:** T301, T302, T303, T200
**Spec:** Req 10, 11, 12, 25; Design 2.b–2.f, 6.b, 6.d
**Accepted defaults:** A19 (name-only comparison; an edited applied file is never drift)
**Scope:** `src/plan.rs`

## Goal

Pure function that turns `(Inventory, applied rows)` into the exact work list `apply`
executes and `status` prints — the only place ordering and classification are decided.

## Deliverables

- `struct Plan { pub migrations: Vec<Planned>, pub register_transitions:
  Vec<Planned>, pub run_transitions: Vec<Planned>, pub drift: Vec<MigrationRow> }`
- `struct Planned { name: String, path: PathBuf, index: u16, is_transition: bool,
  no_transaction: bool }` (`no_transaction` from T303, so `--dry-run` can mark it —
  Design 2.g).
- `Plan::build(inv: &Inventory, applied: &[MigrationRow]) -> Result<Plan>`:
  - `migrations` = entries in `migrations/` whose `stored_name` is not in `applied`,
    sorted by `index` ascending (Design 2.b/c); `init_migrator` and finalize files in
    `migrations/` are ordinary entries here (Req 25).
  - `register_transitions` = transition entries in `transition_migrations/` whose
    `stored_name` is not in `applied` — these are logged with `is_transition = TRUE,
    in_transition_state = TRUE` (Design 2.e) and then run.
  - `run_transitions` = (a) newly registered transitions plus (b) applied rows with
    `is_transition == true && in_transition_state == true`, resolved to their file in
    `transition_migrations/`; sorted by `index` ascending. An applied transition row
    with **no** local file is drift, not runnable (Design 6.b).
  - `drift` = applied rows whose `stored_name` matches no local file in any of the
    three folders (Design 6.b).
  - Non-determinism check: if two local entries would produce the same `stored_name`
    across different folders, return `E_IO` (Req 9).
- `Plan::is_empty(&self) -> bool` (nothing pending at all).
- Unit tests over `Inventory::for_tests` fixtures (no filesystem).

## Acceptance criteria (deterministic)

1. Test `plan::tests::fresh_project_plans_init_migrator_only`: inventory has
   `migrations/0000_init_migrator.sql`, applied empty → `migrations == ["0000_init_migrator"]`,
   other vectors empty.
2. Test `plan::tests::applied_migrations_are_skipped`: applied contains
   `0000_init_migrator`, `0001_a` → plan holds only `0002_b`.
3. Test `plan::tests::order_is_ascending_by_index` with out-of-order fixture
   `0003_c, 0001_a, 0002_b` → `["0001_a","0002_b","0003_c"]`.
4. Test `plan::tests::new_transition_is_registered_and_run`: transition file
   `0002_transition_0001_a.sql`, applied empty → `register_transitions == ["0002_transition_0001_a"]`
   and `run_transitions` holds the same name; `is_transition == true`.
5. Test `plan::tests::already_running_transition_reruns_only_when_in_transition_state`:
   applied row `(0002_transition_0001_a, is_transition=true, in_transition_state=true)`
   → not in `register_transitions`, present in `run_transitions`; with
   `in_transition_state=false` → absent from both.
6. Test `plan::tests::finalize_file_in_migrations_is_a_plain_migration` (Req 25).
7. Test `plan::tests::drift_lists_missing_applied_rows`: applied rows
   `0004_gone` with no local file → `drift == [0004_gone]` and `migrations` excludes it.
8. Test `plan::tests::pending_is_not_drift`: 3 pending migrations, applied empty →
   `drift.is_empty()`.
9. Test `plan::tests::no_transaction_flag_is_carried`: a migration file containing the
   directive → `Planned.no_transaction == true` (use a tempdir for this one file).
10. `cargo test plan::` passes.

## Out of scope

Executing the plan (T407–T409), rendering it (T500/T501).
