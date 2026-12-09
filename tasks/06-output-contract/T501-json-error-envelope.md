# T501 — `--json` error envelope across every command

**Set:** 6 — Output contract
**Depends on:** T500, T400–T412
**Spec:** Req 27, 41
**Accepted defaults:** A21 (`version --json`), A20 (codes unchanged by format)
**Scope:** `src/cli.rs`, `src/main.rs`, `tests/json_contract.rs`

## Goal

Automation can branch on `error.code` for every failure of every command, and the exit
code never changes with the output format.

## Deliverables

- `main.rs` renders failures through `Printer::error`, so a failing command with
  `--json` emits exactly one JSON object to stdout:
  `{"ok":false,"error":{"code":"<E_*>","message":"...","hint":"..."}}`
  (`hint` key absent when there is no hint).
- Successes with `--json` emit `{"ok":true, ...command payload}` (add `ok: true` to the
  `list`/`status`/`apply --dry-run` payloads if a task omitted it).
- `--json` accepted on every subcommand (and rejected as an unknown flag only where the
  spec forbids it — nowhere does it forbid it).
- `tests/json_contract.rs` with a table-driven case per exit code.

## Acceptance criteria (deterministic)

Each case runs the command twice — once with `--json`, once without — and asserts the
same exit code (Req 41).

| # | Scenario | exit | `error.code` |
|---|----------|-----:|--------------|
| 1 | `edda list --bogus` | 2 | `E_USAGE` |
| 2 | any config-reading command, `edda.yaml` missing | 3 | `E_CONFIG` |
| 3 | `edda apply` with no migrations table | 4 | `E_NOT_INITIALIZED` |
| 4 | `edda apply` with a failing migration | 5 | `E_APPLY_FAILED` |
| 5 | `edda create` at index 9999 | 6 | `E_ID_SPACE_EXHAUSTED` |
| 6 | `edda status` with drift | 7 | `E_DRIFT` |
| 7 | `edda list` with a non-`.sql` file | 8 | `E_IO` |
| 8 | `edda apply` with a bad sqlite path | 9 | `E_BACKEND` |
| 9 | `edda finalize 1` with transition but no finalization | 1 | `E_ERROR` |

For each:
1. `--json` stdout is a single line that parses to `ok == false`.
2. `error.code` equals the table value and `error.code`'s mapped code equals the exit
   code (assert via `ErrorCode::from_str`).
3. stdout contains nothing but that JSON object; the human diagnostics are on stderr.
4. Without `--json`, the same scenario exits with the same code and stdout is not a
   JSON object (assert `serde_json::from_str::<Value>(stdout).is_err()` or empty).

Additional:
5. Test `json_contract::success_has_ok_true`: `edda list --json`,
   `edda status --json` and `edda version --json` in a healthy project → `ok == true`
   plus the command payload keys; `version --json` is exactly
   `{"ok":true,"version":"<CARGO_PKG_VERSION>"}` (A21).
6. Test `json_contract::hint_absent_when_none`: pick a scenario with no hint and assert
   the `error` object has no `hint` key.
7. `cargo test --test json_contract` passes.

## Out of scope

New behaviours (this task only wires/verifies rendering).
