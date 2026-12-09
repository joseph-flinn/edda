# T204 — Statement splitter for autocommit mode

**Set:** 3 — DB abstraction
**Depends on:** T200
**Spec:** Req 43; Design 2.c, 3.f
**Accepted defaults:** A24 (fixed fixture, no RNG)
**Scope:** `src/db/split.rs`

## Goal

Split a `.sql` migration body into individual statements so `-- edda: no-transaction`
migrations can run statement by statement (Req 43) without breaking on semicolons that
appear inside strings, comments, or `BEGIN ... END` bodies.

## Deliverables

- `pub fn split_statements(sql: &str) -> Vec<Statement>` where
  `struct Statement { pub text: String, pub line: usize }` (`line` = 1-based line of the
  statement's first character — used in error messages).
- Rules (deterministic):
  - Statement terminator is `;` at top level.
  - Skip `--` line comments to end of line, and `/* ... */` block comments (may span
    lines); comments are preserved in the statement text if they appear inside it, and
    a statement consisting only of comments is dropped.
  - Single-quoted `'...'`, double-quoted `"..."`, and backtick-quoted strings are
    atomic; `''` inside a single-quoted string is an escaped quote, not a terminator.
  - `BEGIN ... END` blocks (`CREATE TRIGGER`, `CREATE FUNCTION`) are kept whole: on
    seeing `BEGIN` not preceded by `;`-terminated `START/DEFERRED/IMMEDIATE/EXCLUSIVE
    TRANSACTION`, keep consuming until the matching `END` then the following `;`.
  - `BEGIN;` / `COMMIT;` / `ROLLBACK;` statements in a migration are an error: return
    `Err(E_USAGE)` naming the file and line (edda owns transaction boundaries).
- Pure function, no I/O; `file_name` passed in for error messages.
- Unit tests.

## Acceptance criteria (deterministic)

1. `split_statements("SELECT 1; SELECT 2;")` → 2 statements, texts `SELECT 1`,
   `SELECT 2` (trimmed), lines 1 and 1.
2. `SELECT ';' AS x; SELECT 2;` → 2 statements (semicolon in string ignored).
3. `-- comment; with semi\nSELECT 1;` → 1 statement whose text contains the comment and
   whose `line == 2`.
4. `/* a; \n b; */ SELECT 1;` → 1 statement.
5. Trigger block case:
   ```sql
   CREATE TRIGGER t AFTER INSERT ON a BEGIN UPDATE b SET c = 1; END;
   SELECT 2;
   ```
   → 2 statements, first contains both inner `;`s.
6. `SELECT 1; COMMIT;` → `Err` with `code == E_USAGE` and message contains `line 1`.
7. Empty/whitespace-only input → empty vector.
8. Statement count property test: for a generated fixture of 50 statements (built by
   the test from a fixed array, no RNG) the splitter returns exactly 50.
9. `cargo test split::` passes.

## Out of scope

Executing statements (T205), directive parsing (T303).
