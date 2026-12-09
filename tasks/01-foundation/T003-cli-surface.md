# T003 — CLI surface, `version`, `--help`, usage errors

**Set:** 1 — Foundation
**Depends on:** T001, T002
**Spec:** Req 2, 28, 29; Design 7, 9
**Accepted defaults:** A21 (`--json` is global, including `version`)
**Scope:** `src/cli.rs`, `src/commands/mod.rs`, `src/main.rs`

## Goal

Full argument surface for every command with zero behaviour behind it, so usage-error
exit codes are testable before any command exists.

## Deliverables

- clap derive parser with subcommands: `init`, `create`, `apply`, `finalize`, `list`,
  `status`, `version`, and flags:
  - global: `--json` (accepted by every subcommand, including `version` — A21)
  - `init [--dir <DIR>]`
  - `create [NAME] -d|--backend <sqlite|postgres|d1> -f|--include-finalization-migration
    -t|--include-transition-migration --no-transaction`
  - `apply [--dry-run]`
  - `finalize <ID>`
  - `list`, `status [--fail-on-pending]`
- Dispatch to `commands::*` stubs that return `ErrorCode::E_ERROR` with message
  `not implemented` (stubs live in `src/commands/mod.rs`).
- `version` prints `edda <CARGO_PKG_VERSION>` to stdout and returns success.
- `--help`/`-h` (top level and each subcommand) prints per-command option summary.
- `main.rs`: run parser, execute, on `Error` print message to stderr and
  `std::process::exit(err.code.as_i32())`; clap errors mapped to `E_USAGE` (2).
- Unknown command, unknown flag, missing required arg, invalid option value → exit 2.
- Integration tests in `tests/cli_usage.rs`.

## Acceptance criteria (deterministic)

For all criteria, run in a temp dir containing **no** `edda.yaml` and no migrations
folders, proving usage/help/version never read config (Req 29).

1. `edda version` → exit 0, stdout matches `^edda [0-9]+\.[0-9]+\.[0-9]+`.
1b. `edda version --json` → exit 0 and stdout parses to
    `{"ok":true,"version":"<CARGO_PKG_VERSION>"}` (A21).
2. `edda --help` → exit 0 and stdout contains every literal subcommand name
   (`init create apply finalize list status version`).
3. `edda` (no args) → exit 2.
4. `edda bogus` → exit 2.
5. `edda apply --bogus-flag` → exit 2.
6. `edda finalize` (missing `<ID>`) → exit 2.
7. `edda create -d mysql` → exit 2 (invalid option value).
8. `edda create -t` (i.e. `-t` without `-f`) → exit 2 (Req: Design 3.d) — validated in
   the CLI layer, before config.
9. `edda --help` and `edda apply --help` both exit 0.
10. No test creates an `edda.yaml`; none of the above may exit 3.

## Out of scope

Reading config, touching the database, implementing any command.
