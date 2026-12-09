# T004 — Command test harness

**Set:** 1 — Foundation
**Depends on:** T001, T002
**Spec:** Req 7, 8, 15; Tech Note 3
**Accepted defaults:** A5 (SQLite path handling), A11 (never assert literal timestamps)
**Scope:** `tests/common/mod.rs`

## Goal

A small fixture harness every later integration/E2E test reuses, so tests never depend
on each other or on the repo working tree.

## Deliverables (`tests/common/mod.rs`)

- `Project` struct wrapping a `tempfile::TempDir` with:
  - `Project::new()` — empty project dir
  - `with_config(yaml: &str)` — writes `edda.yaml`
  - `sqlite_path() -> PathBuf` — `<tmp>/dev.db`
  - `write_migration(folder, file_name, sql)` — writes into `migrations`,
    `transition_migrations`, or `finalization_migrations`
  - `read_paths()` helper returning the three folders' sorted file-name lists
  - `table_rows() -> Vec<(String,String,String)>` — opens the SQLite file with
    `rusqlite` and returns `(name, is_transition, in_transition_state)` rows from
    `edda_migrations`, sorted by name; panics with a readable message if the table
    does not exist.
- `fn edda(project_dir, args: &[&str]) -> Output` using `assert_cmd::Command`
  (`env!("CARGO_BIN_EXE_edda")`), cwd = project dir.
- Assertion helpers `assert_code(output, i32)`, `stdout_json(output) -> serde_json::Value`,
  `stderr_str(output)`.
- One self-test file `tests/harness_smoke.rs` that uses the harness to create a SQLite
  file, create `edda_migrations` manually, and read it back.

## Acceptance criteria (deterministic)

1. `cargo test --test harness_smoke` passes.
2. `tests/common/mod.rs` contains no `#[test]` fn outside `#[cfg(test)]`-gated module
   body and compiles when included by two different integration test targets
   (`cargo test --test harness_smoke --test cli_usage` passes together).
3. `Project::new()` creates no `edda.yaml` and no migrations folders (asserted in the
   smoke test).
4. `table_rows()` returns rows sorted by `name` — smoke test inserts 3 rows out of
   order and asserts the sorted tuple vector.
5. Harness code does not read anything from the repository working directory
   (`grep -n '"\\."' tests/common/mod.rs` finds nothing; all paths derive from
   `TempDir::path()`).

## Out of scope

Product code changes.
