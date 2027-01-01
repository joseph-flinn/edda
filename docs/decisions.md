---
description: The binding decisions (A1–A29) edda makes where the spec in
  specs/initial-spec.md is ambiguous or silent. Code comments cite them as `A<n>`.
extra-instructions: When a decision changes, edit its row here first, then the
  code and tests that cite it.
---

# Decisions

Where `specs/initial-spec.md` leaves a question open, edda follows the decision
below. Code and tests refer to a row by its number, e.g. `A6`.

| # | Ambiguity | Decision used |
|---|-----------|---------------|
| A1 | Req 23/24 say `XXXX_transition_YYYY_base.sql`; Design 3.d writes `XXXX_transitions_YYYY_...` | Singular `transition` (Req 23 wins). Pattern: `{NNNN}_transition_{YYYY}_{base_name}.sql`. |
| A2 | Transition/finalization folder names: Design 1.c names them `transition_migrations`, `finalization_migrations`; other text says `./transitions` | Folder names are exactly `transition_migrations/` and `finalization_migrations/`; `./transitions` in prose means `transition_migrations/`. |
| A3 | Req 32/Design 1.d: `*_init_migrator.sql` vs Req 17 `*_init_migrations.sql` | `init_migrator` spelling (Req 32, Design 1.d, Tech Note 1). |
| A4 | Req 14 next_id = max index across `./migrations` and transitions + 1 | max over (all 4-digit indexes found in `migrations/` and `transition_migrations/`) + 1. Empty → `0000`. Result is formatted `%04`. |
| A5 | Where SQLite connects to | `database.sqlite.path` from `edda.yaml`, resolved relative to the project root (dir containing `edda.yaml`). Tests always pass an explicit path. |
| A6 | Migration `name` stored in the DB | The file name, lowercased, `.sql` included, e.g. `0001_add_users.sql` (Req 9: "this unique filename shall be used as its 'name'"). Used for both plain and transition migrations, and shown as-is in `list`, `status` and `apply` output. Amended 2026-12-31 from "file stem without `.sql`": it matches the rows of the 2023 prototype in `blog-drip-dev` and wrangler's `d1_migrations` ([D1 findings](d1-api-findings.md) §7, §9); no project used the stem form. |
| A7 | `--dry-run` output format | Human list by default, JSON object `{"dry_run":true,"migrations":[...],"transitions":[...]}` with `--json`. Names only, in run order. |
| A8 | Order of checks | Usage (2) → config (3) → initialization (4) → backend (9) → id-space (6) → I/O (8) → command-specific (5/7/1). A check earlier in this list always wins. |
| A9 | `edda status` "queued" set for `--fail-on-pending` | pending plain migrations (in `migrations/`, absent from table) plus transitions that would be registered or re-run by `apply`. |
| A10 | Postgres/D1 backends | Postgres is `[future]`: recognised in config, no implementation; any command needing a connection exits 9 (E_BACKEND) with a "backend unsupported" message. D1 is implemented (amended 2026-12-31). |
| A11 | Timestamp column values | Written by SQLite `DEFAULT CURRENT_TIMESTAMP`; `edda` never writes `applied_at`. Tests assert only that it is non-null, never a literal time. |
| A12 | `finalize` matching of `ID` | `ID` is the `YYYY` base index; a finalization file is `{next_id}_finalize_{YYYY}_...sql` (Design 4.f) and a transition is `{YYYY+1}_transition_{YYYY}_...sql`. |
| A13 | Duplicate local names (Req 9); case of the `.sql` extension | Uniqueness is evaluated on `stored_name` (file name, lowercased, A6) across all three folders; two files normalizing to the same name are an E_IO (8) error naming both paths. `.sql` matching is case-insensitive. |
| A14 | Finalization file names: Design 3.c says `finalize_$migration-name.sql`, Req 24 says `XXXX_finalize_YYYY_base.sql`, and Design 4.f renames to `{next_id}_finalize_YYYY_base.sql` | Req 24 grammar always. At creation time the file is written to `finalization_migrations/` as `{N}_finalize_{YYYY}_base.sql` where `N` is `next_id` computed **after** the base (and transition, if any) files of the same invocation are counted. `edda finalize` renames it to `{next_id}_finalize_{YYYY}_base.sql` at move time (Design 4.f). Transition files are never renamed (Design 4.e). |
| A15 | `init` with an existing valid `edda.yaml` | Leave the file untouched (`WriteOutcome::LeftUnchanged`); an invalid one is an error (exit 3), never auto-repaired. `init` never overwrites. |
| A16 | Brownfield import mechanism: Design 1.f must "import all migrations into the migrations table" while Req 17 forbids `init` applying anything | The generated `{next_id}_init_migrator.sql` contains `INSERT OR IGNORE` seed rows for every already-present local migration; `init` itself writes no database state, and the seed rows land when that file is applied by itself at deploy time. |
| A17 | Non-`.sql` regular file inside a migrations folder (Req 21) | Hard error: `E_IO` (8) naming the path. Dotfiles (`.`-prefixed) are ignored. Never silently skipped, because a stray file usually means the folder is not an edda folder. |
| A18 | `edda create -d postgres` / `-d d1` while Req 5/6 are `[future]` | Refuse: exit 9 (`E_BACKEND`, "backend unsupported") and write no file. `-d sqlite` and `-d d1` (amended 2026-12-31) are the values that generate files. The value still parses (so `-d mysql` is a usage error, 2), and it still overrides `edda.yaml` before the check. |
| A19 | Comparing local files to the DB: contents or names only | Name-only (`stored_name`, A6). Editing an already-applied `.sql` file is **not** drift and is never detected; drift means "row in the table, file gone". No checksum column exists. |
| A20 | Check-order precedence | A8 as written is binding: usage (2) → config (3) → initialization (4) → backend (9) → id-space (6) → I/O (8) → command-specific (5/7/1). Every multi-condition acceptance criterion below assumes it. |
| A21 | `--json` on `version` | Accepted for uniformity: `edda version --json` prints `{"ok":true,"version":"<semver>"}` and exits 0. `--json` is a global flag on every subcommand. |
| A22 | `edda apply` when drift exists | Exit 0. Only `status` detects drift (Req 7 / Design 6.b); `apply` neither refuses nor warns beyond the standard plan output. |
| A23 | Design 5.c says `list` may only fail with 2/3/8, but an uninitialized layout must be distinguishable | `list` reports a missing migrations folder as exit 4; Design 5.c's "2, 3, 8" is read as "never 5, 7 or 9". |
| A24 | Test-only failure/interrupt hooks (`EDDA_TEST_BLOCK_MS`, `EDDA_TEST_FAIL_AFTER`, `EDDA_TEST_D1_API_BASE`) | Accepted as the deterministic way to test Req 34/37/38/40, and D1 without a network. Each hook is gated on an env var, commented as test-only (AGENTS rule 3), and never changes behaviour when unset. |
| A25 | Req 43 on D1, whose API rejects `BEGIN`/`COMMIT` | A transactional migration and its row are sent as **one** multi-statement `/query` request, which D1 runs atomically; `no-transaction` bodies send one request per statement. Interrupts are checked before the single request, or between statements on the autocommit path. Confirmed by [the D1 API findings](d1-api-findings.md) §1–§2. |
| A26 | How a command selects an environment | The global `--env <ENV>` flag reads `<ENV>.edda.yaml` from the project root in place of `edda.yaml`, for every backend and every command that reads config (`init` writes that file). Without `--env` the file is `edda.yaml`. The value must be letters, digits, `_`, `-` and inner `.`; anything else is `E_USAGE` (2). A missing selected file is `E_CONFIG` (3) naming it. Amended 2026-12-31: replaces the D1-only `database.d1.dev_suffix` key and `--dev` flag, which are removed. D1 has no read-only handle, so `--dry-run` guarantees only that no write is sent. |
| A27 | D1 API token | Read from the env var named by the optional `database.d1.api_token_env`, default `CLOUDFLARE_API_TOKEN` (in `src/config.rs`). Optional key, so `edda: 1` stays valid. Unset/empty at connect time is `E_BACKEND` (9) naming the variable; the token is never printed. |
| A28 | `edda init` on D1 | `init` still never connects (A16, Req 17) and cannot create a D1 database: it must exist (`wrangler d1 create`). A missing database surfaces at `apply`/`status` as `E_BACKEND` (9). |
| A29 | Wrangler's `d1_migrations` table | Import once, never share: `edda init --import-wrangler[=<table>]` puts an `INSERT OR IGNORE ... SELECT lower(name)` from the wrangler table into the init migrator in place of per-file seed rows for `migrations/`, so only migrations wrangler applied are imported. Sharing the table at runtime is `[future]`; once edda manages a database, `wrangler d1 migrations apply` must not be used on it. |
