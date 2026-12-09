# T303 — Migration header and `-- edda:` directive parsing

**Set:** 4 — Migration model
**Depends on:** T300
**Spec:** Req 43; Design 3.f, 3.g
**Accepted defaults:** A24
**Scope:** `src/migration/header.rs`

## Goal

Read the leading comment block of a migration to learn whether it must run outside a
transaction, and refuse to ignore an unknown `-- edda:` directive (Req 43: a typo must
not silently change execution).

## Deliverables

- `struct Header { pub migration_number: Option<u16>, pub directives: Vec<Directive> }`,
  `enum Directive { NoTransaction }`.
- `Header::parse(sql: &str, file_name: &str) -> Result<Header>`:
  - Leading comment block = the run of `--` lines and blank lines at the top of the
    file, up to the first non-comment, non-blank line. Directives after that point are
    **not** honoured (Design 3.g).
  - Recognizes `-- Migration number: NNNN` (case-sensitive on that key is not required;
    match case-insensitively) and captures the 4-digit number.
  - Recognizes `-- edda: no-transaction` case-insensitively, one per line, any number of
    times (duplicates collapse to one).
  - Any other line matching `^--\s*edda\s*:` (case-insensitive) → `Err(E_USAGE)` with a
    message containing both the file name and the offending directive text.
  - Directive lines are matched after trimming trailing whitespace; tabs allowed between
    `--` and `edda:`.
- `Header::no_transaction(&self) -> bool`.
- Unit tests.

## Acceptance criteria (deterministic)

1. Test `header::tests::parses_spec_header` on
   `-- Migration number: 0000        2023-08-26T21:39:45.337Z\n\nCREATE TABLE ...` →
   `migration_number == Some(0)`, `directives.is_empty()`.
2. Test `header::tests::detects_no_transaction` for the exact line
   `-- edda: no-transaction` in the leading block.
3. Test `header::tests::directive_is_case_insensitive`: `-- EDDA: NO-TRANSACTION` →
   `no_transaction() == true`.
4. Test `header::tests::duplicate_directives_collapse`: two identical directive lines →
   `directives.len() == 1`.
5. Test `header::tests::directive_after_first_statement_is_ignored`: file
   `SELECT 1;\n-- edda: no-transaction\n` → `no_transaction() == false` and **no** error.
6. Test `header::tests::unknown_directive_is_usage_error`: `-- edda:
   no-trasaction` → `code == E_USAGE` (2) and message contains both
   `0001_x.sql` (the file name argument) and `no-trasaction`.
7. Test `header::tests::blank_lines_and_other_comments_are_fine`: mixed
   `-- hello`, blank lines, `--edda:no-transaction` (no spaces) → `no_transaction()
   == true`, no error.
8. Test `header::tests::empty_file_yields_empty_header`.
9. `cargo test migration::header` passes.

## Out of scope

Executing per the directive (T205), generating headers in templates (T403/T406).
