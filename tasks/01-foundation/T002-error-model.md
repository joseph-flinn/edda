# T002 — Error type, exit-code table, error envelope

**Set:** 1 — Foundation
**Depends on:** T001
**Spec:** Req 26, 27, 41
**Accepted defaults:** A20 (codes ordered by the binding check order)
**Scope:** `src/error.rs`

## Goal

One error type that carries the spec's fixed exit-code table, so no command ever has
to invent a number.

## Deliverables

- `ErrorCode` enum with the exact variants/codes from Req 26:
  `E_ERROR=1, E_USAGE=2, E_CONFIG=3, E_NOT_INITIALIZED=4, E_APPLY_FAILED=5,
  E_ID_SPACE_EXHAUSTED=6, E_DRIFT=7, E_IO=8, E_BACKEND=9, E_INTERRUPTED=130`.
- `ErrorCode::as_i32()` and `ErrorCode::as_str()` (the `error.code` string).
- `Error` struct: `code`, `message`, optional `hint`, optional `source`
  (`thiserror`), plus constructors `Error::new`, `Error::with_hint`,
  `Error::io(path, err)` and `From<std::io::Error>` mapping to `E_IO`.
- `Result<T> = std::result::Result<T, Error>` and `ExitCode` newtype wrapping
  `ErrorCode`.
- `Error::to_json()` returning the failing-command object shape required by Req 41:
  `{"ok":false,"error":{"code":"E_CONFIG","message":"...","hint":"..."}}`
  (`hint` omitted when absent).
- Unit tests in the same file.

## Acceptance criteria (deterministic)

1. Test `error::tests::exit_codes_match_spec_table` asserts each variant's
   `as_i32()` equals the Req 26 value, including `E_INTERRUPTED == 130`.
2. Test `error::tests::code_strings_are_stable` asserts each `as_str()` equals the
   literal from the Req 26 `error.code` column, and that no two variants share a code
   or a string.
3. Test `error::tests::json_envelope_shape` asserts `Error::new(E_DRIFT, "x").to_json()`
   parses to `ok == false` and `error.code == "E_DRIFT"` (use `serde_json::json!`
   comparison, not string equality).
4. Test `error::tests::hint_omitted_when_none` asserts the serialized object has no
   `hint` key when hint is `None`, and has it when `Some`.
5. `cargo test error::` passes; `cargo build` has zero warnings.

## Out of scope

CLI rendering of the error (T003/T501), any command logic.
