# T405 — `edda create --no-transaction`

**Set:** 5 — Commands
**Depends on:** T403, T404, T303
**Spec:** Req 43; Design 3.f, 3.g, 3.h
**Accepted defaults:** A24
**Scope:** `src/commands/create.rs`, `src/template.rs`

## Goal

The directive lands in the exact line position `edda apply` expects, in **every** file
created by the invocation, and round-trips through the parser.

## Deliverables

- `template::header(index, no_transaction)` writes the directive on the line directly
  after `-- Migration number: ...`, as `-- edda: no-transaction`, before the blank line
  that precedes SQL (Design 3.g).
- `--no-transaction` applies to the base migration and to any `-t`/`-f` companion files
  (Design 3.f).
- The flag changes only the header; the SQL body is byte-identical with and without it
  (Design 3.f: “no effect on the contents of the file”).
- Round-trip: every file created with the flag must be reported `no_transaction() ==
  true` by `Header::parse` (T303).
- Tests in `tests/cmd_create_no_transaction.rs`.

## Acceptance criteria (deterministic)

1. Test `no_transaction::places_directive_on_second_line`: line 1 matches
   `-- Migration number:`, line 2 equals `-- edda: no-transaction`, line 3 is blank.
2. Test `no_transaction::applies_to_every_created_file`: `edda create x -t -f
   --no-transaction` → all 3 created files have the directive on line 2.
3. Test `no_transaction::body_is_unchanged`: create the same-named migration twice (in
   two separate temp projects, once with and once without the flag) and compare the
   files after dropping lines 1–2 → byte-equal.
4. Test `no_transaction::round_trips_through_header_parser`: for each created file,
   `Header::parse(&sql, name).unwrap().no_transaction() == true`.
5. Test `no_transaction::absent_by_default`: default create → line 2 is blank and
   `no_transaction() == false` (Design 3.h).
6. Test `no_transaction::unknown_directive_never_generated`: no created file triggers
   the `E_USAGE` unknown-directive path of `Header::parse`.
7. `cargo test --test cmd_create_no_transaction` passes.

## Out of scope

Honouring the directive at apply time (T205, T406).
