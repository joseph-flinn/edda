# T500 — Output layer: human/JSON dispatch and stream discipline

**Set:** 6 — Output contract
**Depends on:** T002, T411, T412
**Spec:** Req 41; Design 5.a, 6.a
**Accepted defaults:** A21 (`--json` is global)
**Scope:** `src/output.rs`, `src/output/tests` inline

## Goal

One place decides where bytes go: results to stdout, logs/diagnostics to stderr, and
exactly one JSON document per `--json` invocation.

## Deliverables

- `struct Printer { json: bool, out: Box<dyn Write>, err: Box<dyn Write> }` with
  `stdout()` constructor and `for_tests() -> (Printer, Arc<Mutex<String>>,
  Arc<Mutex<String>>)` so rendering is unit-testable without a child process.
- `Printer::result(&self, human: &str, value: serde_json::Value)`:
  - human mode writes `human` to stdout verbatim;
  - json mode writes `serde_json::to_string(&value)` + `\n` to stdout and **nothing** to
    stderr.
- `Printer::log(&self, msg)` / `warn(&self, msg)`: always stderr; in json mode a human
  message never lands on stdout.
- `Printer::error(&self, err: &Error)`: json mode writes exactly one object
  `err.to_json()` (T002) to stdout and the human-readable error + hint to stderr; text
  mode writes message+hint to stdout... **no**: text mode writes the error message and
  hint to **stderr** and nothing to stdout (decided here; asserted below).
- Commands migrated to `Printer` (no direct `println!` outside `output.rs`).
- Unit tests in `src/output.rs`.

## Acceptance criteria (deterministic)

1. Test `output::tests::human_mode_writes_to_stdout_only` (stdout buffer == the text;
   stderr buffer empty).
2. Test `output::tests::json_mode_writes_single_line_json`: stdout is one line, parses
   as JSON, stderr empty.
3. Test `output::tests::json_mode_logs_go_to_stderr`: `log()` in json mode leaves stdout
   empty and appends to stderr.
4. Test `output::tests::error_json_envelope`: json mode error render → stdout parses to
   `ok == false`, `error.code == "E_DRIFT"`; stderr contains the message text; stdout
   contains no `Error:` substring.
5. Test `output::tests::error_text_mode_writes_stderr_only`.
6. `grep -rn "println!\|print!" src/commands src/db src/migration src/plan.rs` prints
   nothing (all output via `Printer`); `cargo fmt` clean.
7. `cargo test output::` passes.

## Out of scope

Per-command JSON payloads (already specified in T409/T411/T412).
