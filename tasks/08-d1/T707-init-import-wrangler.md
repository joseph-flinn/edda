# T707 — `edda init --import-wrangler`: adopt a wrangler-managed D1 database

**Set:** 8 — D1
**Depends on:** T401, T402, T705
**Spec:** Design 1.d, 1.f; Req 17
**Accepted defaults:** A16, A29, A13, A11
**Scope:** `src/commands/init.rs`, `src/db/ddl.rs`, `src/cli.rs`,
`tests/cmd_init_brownfield.rs`

## Goal

A project that applied migrations with `wrangler d1 migrations apply` switches to edda
without re-running them and without marking never-applied files as applied. `init`
still connects to nothing (A16): the import happens when the init migrator is applied.

## Deliverables

- `edda init --import-wrangler[=<table>]`, default table `d1_migrations` (wrangler's
  configurable `migrations_table`); `<table>` must match the T101 identifier pattern
  (usage error, exit 2, otherwise).
- `ddl::import_wrangler_sql(edda_table, wrangler_table)`:
  ```sql
  INSERT OR IGNORE INTO {edda_table} (name, is_transition, in_transition_state)
  SELECT lower(name), FALSE, FALSE
  FROM {wrangler_table} WHERE lower(name) LIKE '%.sql';
  ```
  Wrangler already stores the file name with `.sql` (T700 §7), so names are only
  lowercased (A6, A13); `applied_at` is not copied (A11).
- With `--import-wrangler`, the generated `{next_id}_init_migrator.sql` contains the
  `CREATE TABLE`, then this statement **instead of** per-file seed rows for
  `migrations/`. Transition seeding (T401) is unchanged; wrangler has no transitions.
- Stderr note: apply the init migrator by itself, and stop using
  `wrangler d1 migrations apply` on this database afterwards.
- `--import-wrangler` with `database.backend` other than `d1` → `E_CONFIG` naming
  `database.backend`.
- Wrangler file names that fail the T300 grammar are reported by the existing
  inventory scan (exit 8); nothing is renamed.

## Acceptance criteria (deterministic)

1. Test `import_replaces_plain_seed_rows`: `migrations/0000_a.sql`,
   `migrations/0001_b.sql` + `--import-wrangler` → the init migrator has one
   `INSERT OR IGNORE ... SELECT ... FROM d1_migrations` and no
   `VALUES ('0000_a.sql'` / `VALUES ('0001_b.sql'` rows.
2. Test `import_custom_table`: `--import-wrangler=my_migrations` → `FROM my_migrations`.
3. Test `import_only_applied`: apply the generated file to a temp SQLite DB holding a
   wrangler table with rows `0000_a.sql`, `0001_B.SQL` (and local files `0000_a`,
   `0001_b`, `0002_c`) → `applied_rows()` is exactly `0000_a.sql`, `0001_b.sql`; `0002_c.sql`
   stays pending in the plan.
4. Test `import_still_seeds_transitions`: a transition file is still seeded
   `TRUE, TRUE`.
5. Test `import_needs_d1`: sqlite backend + `--import-wrangler` → exit 3.
6. Test `import_bad_table_is_usage_error`: `--import-wrangler='x;drop'` → exit 2.
7. Test `init_opens_no_connection`: with an unset token env var, `init
   --import-wrangler` still exits 0.
8. `cargo test` passes.

## Out of scope

Sharing the wrangler table at runtime (A29: `[future]`).
