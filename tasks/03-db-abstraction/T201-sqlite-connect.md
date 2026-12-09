# T201 — SQLite connect and connectivity errors

**Set:** 3 — DB abstraction
**Depends on:** T200
**Spec:** Req 4, 9; Req 39; Design 2.a, 6.e; A5
**Accepted defaults:** A5
**Scope:** `src/db/sqlite.rs`

## Goal

Opening the configured SQLite file either yields a usable connection or a precise
`E_BACKEND` (9) — never a panic and never a silently created database in a bogus
location.

## Deliverables

- `SqliteBackend::open(path: &Path) -> Result<SqliteBackend>` using `rusqlite`
  (`OpenFlags::SQLITE_OPEN_READ_WRITE` and `CREATE` **disabled** here — DB creation is
  a separate, explicit call so `apply` cannot fabricate a database).
- `SqliteBackend::create(path: &Path) -> Result<SqliteBackend>` — creates the file
  (used by `init`/tests).
- Failure mapping (all `E_BACKEND`, code 9), message includes the resolved path:
  - parent directory does not exist → “database path not found”
  - path exists but is a directory
  - file exists but is not a SQLite database (open returns `NotADatabase`)
  - file exists but is not readable/writable (permission)
- `impl Backend for SqliteBackend` skeleton implementing `migrations_table_exists`
  (query `sqlite_master` for `type='table' AND name=?`) — the rest return a
  `todo_error()` that T202–T205 replace.
- Unit tests using `tempfile`.

## Acceptance criteria (deterministic)

1. Test `sqlite::tests::open_missing_parent_dir_is_backend_error`: path
   `<tmp>/nope/dev.db` → `code == E_BACKEND`, `as_i32() == 9`, message contains
   `nope/dev.db`.
2. Test `sqlite::tests::open_directory_is_backend_error`: pass a directory path →
   `E_BACKEND`.
3. Test `sqlite::tests::open_non_database_file_is_backend_error`: write `hello` to
   `dev.db`, open → `E_BACKEND`.
4. Test `sqlite::tests::create_then_open_succeeds`: `create` then `open` returns `Ok`,
   and the file exists with size > 0.
5. Test `sqlite::tests::open_does_not_create_a_database`: `open` on a path inside an
   existing directory but with no file returns `E_BACKEND` **and** the file still does
   not exist afterwards.
6. Test `sqlite::tests::migrations_table_exists_is_false_on_fresh_db` and
   `..._true_after_manual_create` (create the table with a raw `rusqlite` call).
7. `cargo test db::sqlite` passes.

## Out of scope

Applied-row CRUD (T203), running migrations (T205), DDL templates (T202).
