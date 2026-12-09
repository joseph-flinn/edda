# T001 — Crate skeleton and approved dependencies

**Set:** 1 — Foundation
**Depends on:** none
**Spec:** Req 1, 2, 3, 19; Design 8; Tech Note 3
**Accepted defaults:** none specific (module layout used by all decisions)
**Scope:** `Cargo.toml`, `src/main.rs`, `src/lib.rs`, new module stubs

## Goal

Turn the hello-world crate into the `edda` binary crate layout that every later task
plugs into, with the dependency set already verified to build on this machine
(rustc 1.100.1).

## Deliverables

- `Cargo.toml`: package `edda`, `edition = "2024"`, `[[bin]] name = "edda"`, plus
  exactly these dependencies (versions verified to resolve here):
  - `clap = { version = "4", features = ["derive"] }`
  - `serde = { version = "1", features = ["derive"] }`
  - `serde_json = "1"`
  - `serde_yaml_ng = "0.10"`
  - `rusqlite = { version = "0.32", features = ["bundled"] }`
  - `thiserror = "2"`
  - dev: `tempfile = "3"`, `assert_cmd = "2"`, `predicates = "3"`
- `src/lib.rs` exposing modules: `cli`, `config`, `error`, `db`, `migration`,
  `plan`, `output`, `commands` (each a stub file with `//! doc` comment only).
- `src/main.rs` calls `edda::cli::run()` and exits with its `ExitCode`.

## Acceptance criteria (deterministic)

1. `cargo build` exits 0.
2. `cargo test` exits 0 (no tests yet is acceptable; no compile errors).
3. `cargo tree -e normal --depth 1` lists exactly: clap, serde, serde_json,
   serde_yaml_ng, rusqlite, thiserror (no other direct normal deps).
4. `cargo run --quiet --version` or `cargo run --quiet` does not panic (any exit code
   is fine at this stage).
5. `grep -c 'mod ' src/lib.rs` >= 8 and every listed module file exists
   (`for m in cli config error db migration plan output commands; do test -f
   src/$m.rs || test -f src/$m/mod.rs || echo MISSING $m; done` prints nothing).

## Out of scope

Any behaviour, argument parsing, or database code.
