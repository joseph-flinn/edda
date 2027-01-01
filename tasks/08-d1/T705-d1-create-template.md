# T705 — `edda create -d d1`

**Set:** 8 — D1
**Depends on:** T403, T405
**Spec:** Design 3.a, 3.b
**Accepted defaults:** A18 (amended)
**Scope:** `src/template.rs`, `src/commands/create.rs`, `tests/cmd_create.rs`

## Goal

D1 speaks SQLite's dialect, so `create` generates D1 files with the same header grammar.

## Deliverables

- `template::migration_sql(BackendKind::D1, name)` → `-- D1 migration: {name}\n`.
- `create.rs`: `Backend::D1 → BackendKind::D1`; only `postgres` is refused (A18).
- Companion (`-f`, `-t`) and `--no-transaction` files work for `-d d1`.

## Acceptance criteria (deterministic)

1. Test `create_d1_writes_file`: `edda create -d d1 add_users` exits 0 and writes
   `migrations/NNNN_add_users.sql` whose body line is `-- D1 migration: add_users`.
2. Test `create_d1_header_parses`: the file's header parses with T303's parser.
3. Test `create_d1_companions`: `-d d1 -f -t` writes all three files.
4. Test `create_postgres_still_refused`: exit 9, no file written.
5. `template.rs` unit test loop over unsupported backends now covers `Postgres` only.
6. `cargo test` passes.

## Out of scope

Connecting (create never connects).
