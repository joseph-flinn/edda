# T410 — `edda finalize ID`

**Set:** 5 — Commands
**Depends on:** T402 (atomic-write helper), T300, T302
**Spec:** Req 12, 22, 37, 38, 42; Design 4.a–4.f; A12, A14
**Accepted defaults:** A14, A24
**Scope:** `src/commands/finalize.rs`, `tests/cmd_finalize.rs`

## Goal

Move exactly the associated transition/finalization files into `migrations/`, renaming
only the finalization file, with each of the six Design-4 branches independently
testable.

## Deliverables

- `commands::finalize::run(args: { id: u16 }, ctx)`:
  1. `ID` is the `YYYY` base index (A12).
  2. Locate `transition_migrations/*_transition_{YYYY}_*.sql` and
     `finalization_migrations/*_finalize_{YYYY}_*.sql` (Design 4.a/4.b).
  3. Transition without finalization → `E_ERROR` (1) naming both expected patterns;
     no files moved (Design 4.c, Req 42).
  4. Neither present → exit 0, message `nothing to finalize for {YYYY}` (Design 4.d).
  5. Allocate `next_id` (T302) **before** moving; exhausted → `E_ID_SPACE_EXHAUSTED` (6)
     with both files still in place (Req 37).
  6. Move finalization first, as
     `migrations/{next_id}_finalize_{YYYY}_{slug}.sql` (Design 4.f), then move the
     transition unchanged (Design 4.e) — using the atomic temp+rename helper from T402;
     on any move error → `E_IO` (8) and undo the moves made in this invocation, leaving
     both originals in place (Req 38, Req 22).
  7. If only a finalization file exists (no transition), move it (Design 4.a/4.f does
     not require a transition) and print a note.
  8. Only files matching `YYYY` are touched — assert an unrelated migration in the same
     folders is untouched (Req 22).
  9. Prints `finalized ...` lines for each moved file; exit 0. No DB access at all
     (finalize never connects).
- Integration tests, one per branch.

## Acceptance criteria (deterministic)

Fixture `F`: `migrations/0001_add_users.sql`,
`transition_migrations/0002_transition_0001_add_users.sql`,
`finalization_migrations/0003_finalize_0001_add_users.sql`.

1. Test `finalize::both_files_exist_exits_0` on `F`: exit 0; after the run
   `transition_migrations/` and `finalization_migrations/` are empty and
   `migrations/` contains `0002_transition_0001_add_users.sql` (unchanged name, Design
   4.e) and `0003_finalize_0001_add_users.sql` (`next_id` over `migrations` {0001} ∪
   `transition_migrations` {0002} = 3; Design 4.f, A14).
2. Test `finalize::transition_without_finalization_exits_1`: only the transition file →
   exit 1, message contains `finalize_0001_add_users`, and no file moved (Req 42).
3. Test `finalize::neither_exists_exits_0`: `edda finalize 7` on `F` → exit 0, stdout
   contains `nothing to finalize for 7`, snapshot unchanged (Design 4.d).
4. Test `finalize::finalization_only_is_moved`: only the finalize file → exit 0, file
   lands in `migrations/` renamed with `next_id`.
5. Test `finalize::id_exhausted_moves_nothing`: pre-create `migrations/9999_last.sql`
   (next_id 10000) on `F` → exit 6, both files still in their folders (Req 37).
6. Test `finalize::moves_only_the_matching_id`: add
   `transition_migrations/0006_transition_0005_other.sql` +
   `finalization_migrations/0007_finalize_0005_other.sql`; `edda finalize 1` → exit 0 and
   the `0005` files are untouched (Req 22).
7. Test `finalize::second_finalize_of_same_id_reports_nothing`: run twice → second run
   exits 0 with `nothing to finalize for 1`.
8. Test `finalize::move_failure_leaves_originals_in_place`: test-only env hook
   `EDDA_TEST_FAIL_AFTER=first-move` → exit 8 and both original files still present with
   unchanged bytes; comment the hook as test-only.
9. Test `finalize::never_touches_the_database`: config points at a nonexistent DB path
   and finalize still exits 0 on `F` (proves no connection is attempted).
10. Test `finalize::moved_files_parse_and_are_apply_ready`: after case 1,
    `edda apply --dry-run` lists both moved files as plain migrations and
    `Inventory::scan` reports no error (Req 25).
11. `cargo test --test cmd_finalize` passes.

## Out of scope

Marking rows in the DB (finalize is filesystem-only; `apply` logs them, Req 10).
