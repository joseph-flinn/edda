# T404 — `edda create -f` and `-t` companion migrations

**Set:** 5 — Commands
**Depends on:** T403
**Spec:** Req 23, 24; Design 3.c, 3.d
**Accepted defaults:** A1, A14, A18 (`-d postgres|d1` refuse before creating companions)
**Scope:** `src/commands/create.rs`, `tests/cmd_create_companions.rs`

## Goal

One invocation can produce the base + transition + finalization trio with the exact
naming rules from Req 23/24 and Design 3.d.

## Deliverables

- Extend `create::run`:
  - `-f|--include-finalization-migration`: additionally write
    `finalization_migrations/{NNNN+1}_finalize_{YYYY}_{NAME}.sql` where `YYYY` is the
    base index just created. Per Design 4.f the finalize file carries `next_id` at
    creation time, so use `allocate()` **after** reserving the base index (base `YYYY`
    then finalize index `YYYY+1`), and state that ordering in a comment.
  - `-t|--include-transition-migration`: additionally write
    `transition_migrations/{YYYY+1}_transition_{YYYY}_{NAME}.sql` (Req 23: transition ID
    is exactly one greater than its counterpart, Design 3.d).
  - `-t` without `-f` → `E_USAGE` (2) **before** any file write, message naming both
    flags (Design 3.d).
  - Templates: reuse `template::migration_sql` plus a one-line purpose comment —
    `-- transition: idempotent, safe to re-run` / `-- finalization: run once after the
    transition is verified`.
  - Alerts (stdout): `-f` alone → `created finalization migration ...`;
    `-t` → `created transition migration ...` and `created finalization migration ...`,
    plus `-t` also emits `transition migrations must be idempotent` (Req: Design 3.d)
    and, when `--no-transaction` is absent,
    `consider --no-transaction for long backfills (a single transaction may lock the
    table)` (Design 3.h).
  - All-or-nothing: if any companion write fails (`E_IO`, 8), remove the files this
    invocation created.
- Integration tests.

## Acceptance criteria (deterministic)

1. Test `create_f::writes_finalize_file`: `edda create add_users -f` in a project whose
   next_id is 1 creates `migrations/0001_add_users.sql` and
   `finalization_migrations/0002_finalize_0001_add_users.sql`; exit 0.
2. Test `create_f::alerts_about_finalization`: stdout contains
   `created finalization migration`.
3. Test `create_t::writes_all_three_files`: `edda create add_users -t -f` creates
   `migrations/0001_add_users.sql`,
   `transition_migrations/0002_transition_0001_add_users.sql`,
   `finalization_migrations/0003_finalize_0001_add_users.sql`.
4. Test `create_t::transition_index_is_base_plus_one`: parsed `index == 2` and
   `base_index == 1` via `MigrationName::parse` (Req 14/23).
5. Test `create_t_without_f_exits_2`: `edda create add_users -t` → exit 2, message
   contains `--include-finalization-migration`, and **no** file is created anywhere
   (empty `migrations/` afterwards).
6. Test `create_t::alerts_about_both_files`: stdout contains both
   `created transition migration` and `created finalization migration`.
7. Test `create_t::reminds_about_no_transaction_when_absent`: stderr or stdout contains
   `--no-transaction`; and the reminder is absent when the flag is passed.
8. Test `create_companions::all_names_match_grammar`: every created file parses with
   `MigrationName::parse` and the kind/folder pairing is correct
   (Transition↔`transition_migrations`, Finalization↔`finalization_migrations`).
9. Test `create_companions::id_exhausted_writes_nothing`: with `migrations/9998_x.sql`
   and `edda create y -t -f` → exit 6, and the three folders contain only the
   pre-existing files (Req 37).
10. `cargo test --test cmd_create_companions` passes.

## Out of scope

`--no-transaction` directive text (T405), `finalize` moving these files (T409).
