# T402 — `edda init` failure matrix and atomicity

**Set:** 5 — Commands
**Depends on:** T400, T401
**Spec:** Req 32, 37, 38; Design 1.g
**Accepted defaults:** A15, A20, A24
**Scope:** `src/commands/init.rs`, `tests/cmd_init_failures.rs`

## Goal

Every failing `init` leaves the project exactly as it was: no half-created folder tree,
no stray `edda.yaml`, no partial `init_migrator.sql`.

## Deliverables

- Already-initialized check first (Design 1.g / Req 32): if `migrations/` contains any
  `*_init_migrator.sql`, return `E_NOT_INITIALIZED` (4) — message
  `migrations already initialized: <path>` plus hint
  `nothing to do; edda init may only be run once` — and write **no** file.
- Id-space check before any write (Req 37): `allocate()` (T302) failure → exit 6 with
  no files created.
- Build the full plan (folders + yaml + sql file contents) in memory, then write in a
  temp subdir of the target and `rename` into place, so a mid-way failure cannot leave
  a partial tree; on any write error return `E_IO` (8) naming the path and roll back
  whatever was created during this invocation (remove only paths this run created).
- Integration tests, one per row.

## Acceptance criteria (deterministic)

For each case, assert exit code **and** the filesystem snapshot before/after (hash the
sorted relative path list + file bytes).

1. `already_initialized_exits_4_and_writes_nothing`: pre-create
   `migrations/0000_init_migrator.sql` → exit 4, message contains
   `0000_init_migrator.sql`, snapshot unchanged (Req 32).
2. `already_initialized_with_high_index_exits_4`: pre-create
   `migrations/0123_init_migrator.sql` → exit 4.
3. `id_space_exhausted_exits_6_and_writes_nothing`: pre-create
   `migrations/9999_big.sql` (so `next_id == 10000`) → exit 6, and neither
   `transition_migrations/`, `finalization_migrations/` nor
   `migrations/10000_init_migrator.sql` exist (Req 37).
4. `unwritable_root_exits_8`: make the project dir read-only (`chmod 0555`) → exit 8,
   message names the project path; `chmod` restored in the test (Req 38).
5. `invalid_edda_yaml_exits_3`: existing `edda: 9` file → exit 3 and file bytes
   unchanged.
6. `usage_error_exits_2_before_config`: `edda init --bogus` → exit 2 (Req 29).
7. `failure_after_partial_progress_leaves_nothing_on_disk`: test-only env hook
   `EDDA_TEST_FAIL_AFTER=<step-index>` (steps: `folders`, `yaml`, `sql`) — with
   `EDDA_TEST_FAIL_AFTER=yaml`, exit code is 8 and the snapshot equals the pre-run
   snapshot. Mark the hook as test-only in a comment (AGENTS rule 3).
8. `init_is_repeatable_after_success`: second `edda init` → exit 4, snapshot unchanged.
9. `cargo test --test cmd_init_failures` passes; `cargo test` overall still green.

## Out of scope

`create`/`finalize` id-space handling (T405, T410).
