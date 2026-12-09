# T603 — E2E: brownfield import and finalize lifecycle

**Set:** 7 — E2E
**Depends on:** T600, T401, T410
**Spec:** Design 1.f, 4.a–4.f; Req 10, 11, 12, 14, 25
**Accepted defaults:** A16 (seed rows in the generated `init_migrator`), A14
**Scope:** `tests/e2e/brownfield.rs`

## Goal

Prove the evolutionary path on an existing database: legacy migrations are imported, a
transition keeps the data in step, and finalize retires it.

## Deliverables (`tests/e2e/brownfield.rs`)

Test `brownfield_import_then_finalize`:

1. Lay out a legacy project: `migrations/0001_legacy_a.sql`, `0002_legacy_b.sql`
   (already executed out-of-band), `transition_migrations/0003_transition_0002_legacy_b.sql`
   (pending backfill), `finalization_migrations/` empty. Create the SQLite DB and apply
   the two legacy migrations manually (data present, no `edda_migrations` table).
2. `edda init` → writes `0004_init_migrator.sql` (next_id per Req 14).
3. `edda apply --dry-run` → plans only `0004_init_migrator` (the legacy files must not
   be re-run once the init migration is applied — assert the plan before/after).
4. Apply `0004_init_migrator.sql` out-of-band (deploy step, Design 1.f).
5. Assert table rows: `0001_legacy_a(0,0)`, `0002_legacy_b(0,0)`,
   `0003_transition_0002_legacy_b(1,1)`.
6. `edda status` → 1 pending transition, exit 0.
7. `edda apply` → runs the transition, row becomes `(1,0)`, backfilled data visible.
8. `edda create drop_legacy_column -f` → finalization file created.
9. `edda finalize 2` → transition + finalization moved into `migrations/` (Design 4.e/f,
   finalization renamed to the current `next_id`).
10. `edda apply` → finalization applied and logged as a plain migration (Req 25).
11. `edda status` → exit 0, no drift.

Also `brownfield_finalize_without_finalization_exits_1` (Design 4.c → exit 1, nothing
moved) and `brownfield_rerun_init_exits_4`.

## Acceptance criteria (deterministic)

1. `cargo test --test e2e_sqlite brownfield` passes.
2. Step 2 asserts the exact file name `0004_init_migrator.sql`.
3. Step 5 asserts the three-row vector with flags exactly as listed (Req 10/11).
4. Step 6 shows the transition as pending; step 7 ends with flag `0` and the backfilled
   row count asserted numerically (e.g. `SELECT COUNT(*) FROM users == 3`).
5. After step 9 both companion folders are empty and `migrations/` contains
   `0003_transition_0002_legacy_b.sql` and `0005_finalize_0002_legacy_b.sql` (or the
   A14-computed index, asserted explicitly in the test).
6. After step 10 the finalization row exists with `is_transition = 0`.
7. Step 11 asserts `edda status --json` has `drift: []`.
8. No repository files are created (`git status --porcelain` empty).

## Out of scope

Failure/drift/exhaustion scenarios (T604).
