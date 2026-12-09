# T300 — Migration file-name grammar

**Set:** 4 — Migration model
**Depends on:** T001, T002
**Spec:** Req 9, 21, 23, 24; A1, A3, A6, A7
**Accepted defaults:** A1, A3, A6, A7, A13, A14
**Scope:** `src/migration/name.rs`

## Goal

Parse and render every file name edda owns, so folder scans and generated files can
never disagree about what a name means.

## Deliverables

- `enum Kind { Migrator, Migration, Transition, Finalization }`
- `struct MigrationName { index: u16, kind: Kind, base_index: Option<u16>,
  slug: String }` with `file_stem()` and `file_name()` renderers.
- Grammar (all `%04` indexes, `slug` = `[a-z0-9_]+`):
  - `{NNNN}_init_migrator.sql` → `Migrator`
  - `{NNNN}_{slug}.sql` → `Migration`
  - `{NNNN}_transition_{YYYY}_{slug}.sql` → `Transition` with `base_index == YYYY`,
    **invariant** `NNNN == YYYY + 1`
  - `{NNNN}_finalize_{YYYY}_{slug}.sql` → `Finalization` with `base_index == YYYY`
- `MigrationName::parse(file_name: &str) -> Result<Self>` with errors that quote the
  offending file name and state the expected pattern (code `E_IO` when it came from a
  scan, `E_USAGE` when the user passed the name — caller chooses; the parser returns a
  neutral `NameError { expected, found }`).
- `MigrationName::next_transition_index(base: u16) -> u16` (== `base + 1`, Req 14 /
  Design 3.d).
- `fn has_sql_extension(file_name: &str) -> bool` — case-insensitive `.sql` (A13).
- `fn stored_name(file_name: &str) -> String` — file name minus extension, lowercased
  (A6, A13).
- Table-driven unit tests.

## Acceptance criteria (deterministic)

1. Valid-name table asserts parsed fields for:
   `0000_init_migrator.sql`, `0007_add_users.sql`,
   `0008_transition_0007_add_users.sql`, `0012_finalize_0007_add_users.sql`,
   `9999_last_one.sql`.
2. Invalid-name table (each asserts an error quoting the input):
   `0_thing.sql`, `00007_thing.sql`, `things.sql`, `0001_Thing.sql` (uppercase slug),
   `0001-.sql`, `0001_transition_0009_add.sql` (index ≠ base+1),
   `0001_transition_add.sql` (missing base index), `0001_init_migrator.SQLX`,
   `0001_add_users.txt`, `` , `.sql`.
3. Round-trip test: for every valid name, `parse(n).file_name() == n` (after
   lowercasing) — 4 cases.
4. Test `name::tests::transition_index_rule`: `next_transition_index(7) == 8` and
   parsing `0009_transition_0007_x.sql` is an error.
5. Test `name::tests::sql_extension_is_case_insensitive`: `has_sql_extension
   ("0001_A.sql")` true, `("0001_a.md")` false.
6. Test `name::tests::stored_name_strips_extension`: `0001_add_users.sql` →
   `0001_add_users`.
7. `cargo test migration::name` passes.

## Out of scope

Directory scanning (T301), header directives (T303).
