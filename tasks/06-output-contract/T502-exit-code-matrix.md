# T502 — Exit-code conformance matrix and no-hardcoded-config gate

**Set:** 6 — Output contract
**Depends on:** T400–T412, T501
**Spec:** Req 19, 26, 27, 28–42
**Accepted defaults:** A20 (binding check order), A24 (test hooks allowed)
**Scope:** `tests/exit_code_matrix.rs`, `tests/no_hardcoded_config.rs`

## Goal

The definition-of-done gate for Requirements 26–42 in one runnable artifact, plus a
machine check for Requirement 19.

## Deliverables

- `tests/exit_code_matrix.rs`: one test per Req 28–42 assertion, named after the
  requirement (`req_32_init_already_initialized_exits_4`, …), each building a fixture
  with `tests/common` and asserting only the exit code (plus, where the requirement
  names it, one message substring such as `edda init`).
  Cover at minimum: 28, 29, 30, 31, 32, 33, 34, 35, 36 (all three exits), 37 (three
  commands), 38, 39 (three commands/backends), 40, 41, 42.
- `tests/no_hardcoded_config.rs`: source-level gate for Req 19 —
  - assert the literal `"edda_migrations"` appears only in `src/config.rs` and
    `src/db/ddl.rs` (walk `src/**/*.rs` at compile time via `CARGO_MANIFEST_DIR`);
  - assert the literals `"dev.db"`, `"transition_migrations"`,
    `"finalization_migrations"` appear only in `src/config.rs`;
  - assert no `.sql` default path literal outside `src/config.rs` and `src/template.rs`.
  Report offending `file:line` in the assertion message.
- `tests/README.md` (2–3 paragraphs) explaining how to run the matrix alone.

## Acceptance criteria (deterministic)

1. `cargo test --test exit_code_matrix` passes with >= 16 `#[test]` functions, each
   name matching `^req_\d+_`.
2. `grep -c '^fn \|#\[test\]' tests/exit_code_matrix.rs` >= 16 and the set of requirement
   numbers covered, extracted from the test names, includes at least
   `{28,29,30,31,32,33,34,35,36,37,38,39,41,42}`.
3. `cargo test --test no_hardcoded_config` passes.
4. Negative control for the config gate: temporarily adding `edda_migrations` to
   `src/commands/apply.rs` makes the test fail with that file:line in the message
   (verify locally, then revert — record the check in the test's doc comment).
5. Each matrix test asserts the exit code with `assert_code(out, N)`; no test asserts on
   full error message text (Req 27: automation must not branch on message text).
6. Full `cargo test` passes and `cargo build` is warning-free.

## Out of scope

Changing product behaviour to satisfy the matrix is allowed only as bug fixes; note any
such fix in the commit message.
