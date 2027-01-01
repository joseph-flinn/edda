# T704 — Backend-agnostic connect and command wiring

**Set:** 8 — D1
**Depends on:** T702, T703, T406, T412
**Spec:** Req 3, 16, 31, 35, 39
**Accepted defaults:** A10 (amended), A26, A8
**Scope:** `src/db/connect.rs`, `src/db/mod.rs`, `src/commands/apply.rs`,
`src/commands/status.rs`

## Goal

Commands hold a `Box<dyn Backend>` and never name `SqliteBackend`; D1 becomes
reachable from `apply` and `status`.

## Deliverables

- `Backend::location(&self) -> String`: the file path for SQLite,
  `d1://<database_name>` for D1 (no account id or UUID). Replaces `path()` in command
  error messages.
- `db::connect(config, root, access) -> Result<Box<dyn Backend>>`:
  - `sqlite` → today's `open` / `open_read_only`;
  - `d1` → reads the token env var, builds `HttpTransport` + `D1Backend`;
  - `postgres` → today's "backend unsupported" `E_BACKEND` (A10).
- `apply` and `status` call `connect` instead of `ensure_sqlite` + `SqliteBackend`,
  using the config `--env` selected. The migrations-table check and `E_NOT_INITIALIZED`
  message use `location()`.
- `--dry-run` on D1 issues read queries only (D1 has no read-only handle; A26 notes
  a read-only token is recommended for CI).

## Acceptance criteria (deterministic)

1. `grep -n SqliteBackend src/commands/` is empty.
2. Every existing `tests/cmd_apply*.rs`, `tests/cmd_status.rs` and `tests/e2e*` test
   passes unchanged.
3. Integration test `d1_without_token_exits_9`: `backend: d1`, token env var unset →
   `edda status` exits 9 and stderr names the variable.
4. Integration test `postgres_still_unsupported`: unchanged exit 9 + `unsupported`.
5. Unit test `dry_run_sends_no_writes`: `apply --dry-run` against a `FakeTransport`
   records no request containing `INSERT`, `UPDATE`, `CREATE` or `DELETE`.
6. `cargo test` passes.

## Out of scope

`init` and `create` (T705, T707).
