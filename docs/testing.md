---
description: How to run each edda test suite (unit, integration, E2E) and what the
  test-only environment hooks do. Use this to reproduce a failure or to run one
  suite in isolation.
---

# Testing

`cargo test` is the definition of done: everything must pass before a task is
complete. The suites are separate cargo test targets, so any one of them runs on
its own.

```sh
cargo test                 # every suite: unit, integration and E2E
cargo test --lib           # unit tests only (the ones inside src/)
cargo test --doc           # documentation tests
cargo test --test cmd_apply_base       # one integration target
cargo test --test e2e_sqlite           # the E2E suite only
cargo test drift           # every test whose name contains "drift", in every target
```

## Unit tests

Unit tests live in the file they test, in a `#[cfg(test)] mod tests` block at the
bottom (`AGENTS.md` rule 4). They run against the library, so they call the
functions directly and never start a process: `cargo test --lib` covers them all.

## Integration tests

Integration tests live in `./tests`, one target per file: `cargo test --test
<file-stem>` runs a single file, and `cargo test` runs every one of them.
`tests/common/mod.rs` is the shared harness — a throwaway `Project` directory,
`edda()` to run the real binary in it, `assert_code()` for the Req 26 exit code,
and JSON/stderr helpers. Every fixture is a `TempDir`, so no test touches the
repository working tree, and each target exercises only the part of the harness it
needs (hence its `#![allow(dead_code)]`).

## Conformance gates

Two targets check the project against the requirements rather than against a
behaviour of one module, and both fail the build on their own:

```sh
cargo test --test exit_code_matrix       # Req 28-42 over the Req 26 exit-code table
cargo test --test no_hardcoded_config    # Req 19: every default lives in src/config.rs
```

`exit_code_matrix.rs` is the exit-code conformance matrix: one test per requirement
assertion, named after the requirement (`req_34_…`), each building its own fixture
and asserting the process exit code with `assert_code` — never error-message text,
which Req 27 leaves free. Each row runs twice, plain and with `--json`, because Req
41 says the format never decides the code, and the `--json` run must leave exactly
one object on stdout with `ok` false and an `error.code` that maps to that code.

`no_hardcoded_config.rs` walks `src/**/*.rs` and fails if a default configuration
value is spelled outside `src/config.rs`: the migrations table name, the folder and
`dev.db` names, or a default `.sql` path. Literals inside a `#[cfg(test)]` item are
exempt — a unit test that names the default is asserting on it, not hardcoding a
second copy — and `src/db/ddl.rs` and `src/template.rs` are allowlisted for the
clauses they legitimately touch. To fix a violation, declare the value in
`src/config.rs` (extend `Config` when it should be settable in `edda.yaml`) and have
the reported line read it.

## End-to-end tests

The E2E suite drives the built `edda` binary against real SQLite files (Req 7, 8,
15) and is its own target on purpose, so it can run apart from everything else:

```sh
cargo test --test e2e_sqlite
```

Scenarios live in `tests/e2e/` (`greenfield.rs`, `brownfield.rs`, `failures.rs`,
`smoke.rs`), so adding a scenario never touches `Cargo.toml`. SQLite only:
Postgres and D1 are `[future]` backends (Req 5, 6, A10), so their suites arrive
with their backends.

## Test-only environment hooks (A24)

Two environment variables exist so that Req 34, 37, 38 and 40 can be tested
deterministically without an unwritable disk or a hand-timed Ctrl-C. Both are
inert when unset — the only state outside the test suite — and neither changes
behaviour unless it names the exact step it is set to.

| Variable | Read by | Value | Effect |
|----------|---------|-------|--------|
| `EDDA_TEST_FAIL_AFTER` | `init` | `yaml`, `folders`, `sql` | Stops `init` right after that write step has landed, with `E_IO` (8), so the rollback of Req 38 is observable: nothing half-written survives. |
| `EDDA_TEST_FAIL_AFTER` | `finalize` | `first-move`, `second-move` | Stops `finalize` after that rename, again `E_IO` (8), leaving no half-completed move between folders. |
| `EDDA_TEST_FAIL_AFTER` | `apply` | a transition migration name | Stops `apply` between registering a transition and running it, the point that leaves `in_transition_state` set (Req 11, Design 2.f). |
| `EDDA_TEST_BLOCK_MS` | `src/signal.rs`, before dispatch | milliseconds | Waits that long before running the command, giving a test a deterministic window to send a real `SIGINT`; the wait ends as soon as the interrupt arrives, so an interrupted run leaves 130 (Req 40) instead of running out its block. A non-numeric value is an `E_ERROR` that tells you to unset it. |

Example — the SIGINT case, as `tests/cmd_apply_interrupt.rs` does it:

```sh
EDDA_TEST_BLOCK_MS=5000 edda apply &   # then: kill -INT $! ; wait $! ; echo $?   # 130
```
