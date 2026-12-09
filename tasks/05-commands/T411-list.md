# T411 — `edda list`

**Set:** 5 — Commands
**Depends on:** T301, T102
**Spec:** Req 21; Design 5.a–5.c
**Accepted defaults:** A17, A23 (missing folder exits 4)
**Scope:** `src/commands/list.rs`, `src/output.rs`, `tests/cmd_list.rs`

## Goal

Show the local migration set across the three folders, in a stable ASCII table and in a
stable JSON shape, without ever touching a database.

## Deliverables

- `commands::list::run(args, ctx)`:
  - `Inventory::scan` only — no config DB read beyond loading the file, no connection
    (Design 5.c).
  - ASCII table with columns `FOLDER | INDEX | NAME | KIND`, rows sorted by
    `(folder_rank, index)` where `folder_rank` is migrations=0,
    transition_migrations=1, finalization_migrations=2, header row, `---` separator,
    column widths from the widest cell, no trailing whitespace.
  - Empty project → header plus `no migrations found` on stdout, exit 0.
  - `--json` (Design 5.a): `{"migrations":[{"index":1,"name":"0001_add_users",
    "kind":"migration"}...],"transitions":[...],"finalizations":[...]}` — arrays sorted
    by `index`, `index` as a JSON number.
  - Failure surface limited to 2 / 3 / 8 (Design 5.c): usage error, bad config, bad
    folder layout (`Inventory::scan` errors map to 4 for a missing folder and 8 for bad
    files — the missing-folder case must surface as 4, and the spec's 2/3/8 list is
    satisfied by treating an uninitialized layout as 4; keep the mapping in one
    `map_scan_error` fn and unit-test it).
- Output rendering helpers in `src/output.rs` (`render_table(rows) -> String`,
  `list_json(&Inventory) -> serde_json::Value`) reused by T412/T500.
- Integration tests.

## Acceptance criteria (deterministic)

1. Test `list::empty_project_exits_0`: exit 0, stdout contains `no migrations found`.
2. Test `list::table_lists_all_three_folders`: fixture with one file per folder → 3 data
   rows, order `migrations`, `transition_migrations`, `finalization_migrations`.
3. Test `list::table_is_sorted_by_index_within_folder`: files created out of order →
   `INDEX` column ascending.
4. Test `list::json_matches_spec_shape`: `--json` stdout parses; keys are exactly
   `migrations`, `transitions`, `finalizations`; each element has exactly
   `index`, `name`, `kind`; assert a full expected value with `assert_eq!` on
   `serde_json::json!`.
5. Test `list::json_empty_project_has_three_empty_arrays` (Design 5.a example).
6. Test `list::never_opens_the_database`: config `sqlite.path` points at a path inside a
   nonexistent directory → exit 0 (contrast with `apply`, which exits 9).
7. Test `list::bad_config_exits_3`, `list::usage_error_exits_2` (`--bogus`).
8. Test `list::missing_folders_exit_4` (uninitialized layout).
9. Test `list::non_sql_file_exits_8` naming the file (Req 21).
10. Test `list::table_output_is_stable`: run twice, byte-identical stdout.
11. `cargo test --test cmd_list` passes.

## Out of scope

DB comparison and drift (T412).
