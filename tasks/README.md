# edda — Task Breakdown

Source spec: `specs/initial-spec.md` (commit "Initial spec"). This directory breaks
the spec into small, independently verifiable task sets. Each task file is scoped to
fit in a single 132k-token agent session (including subagent fan-out).

## Layout

| Set | Directory | Theme | Tasks |
|----:|-----------|-------|-------|
| 1 | `01-foundation/` | Cargo skeleton, error/exit-code model, CLI router, test harness | T001–T005 |
| 2 | `02-config/` | `edda.yaml` schema, defaults, validation, backend selection | T100–T103 |
| 3 | `03-db-abstraction/` | Backend trait, SQLite backend, transactions, statement splitter | T200–T205 |
| 4 | `04-migration-model/` | File naming, inventory scan, next_id, plan building, directives | T300–T304 |
| 5 | `05-commands/` | init, create, apply, finalize, list, status | T400–T412 |
| 6 | `06-output-contract/` | human + `--json` output, stdout/stderr discipline, exit-code matrix | T500–T502 |
| 7 | `07-e2e/` | separate E2E suite, backend conformance, SQLite lifecycles | T600–T604 |
| 8 | `08-d1/` | Cloudflare D1 backend, dev environment, wrangler import | T700–T707 |

Task IDs encode their set (`T0xx` = set 1, `T1xx` = set 2, …). File names are
`T<id>-<slug>.md`.

Execution order: set N must be green before set N+1 starts, except that within a set
tasks with no listed dependency on each other may run in parallel (one writer per
file set — see `AGENTS.md` boundaries).

## Session sizing rules used

- One task = one module or one command, plus its tests. Nothing in a task needs more
  than ~1 new source file plus 1 test file.
- Unit tests live next to the code (`#[cfg(test)]` in the same file, per `AGENTS.md`).
- Cross-command behaviour is asserted in `tests/` as integration tests.
- Anything that touches a real database is either a unit test against an in-memory
  SQLite DB (`:memory:`) or an E2E test in set 7.
- Every task lists acceptance criteria that a `cargo test` run, a process exit code, a
  file listing, or a JSON comparison can decide — no "looks correct" criteria.

## Running these tasks with subagents

- Give a subagent the task file path plus `AGENTS.md`; it should read only the listed
  `Spec:` sections of `specs/initial-spec.md`, the deliverable files, and the files its
  `Depends on` tasks created.
- One writer per directory at a time; tasks in the same parallel group touch disjoint
  files by construction.
- A task is done when its own acceptance criteria pass **and** the global gate passes
  (`cargo test`). Report failing criteria verbatim instead of relaxing them.

## Global acceptance gate (applies to every task)

1. `cargo build` succeeds with no warnings introduced by the task
   (`cargo build 2>&1 | grep -c '^warning'` must not increase).
2. `cargo test` fully passes (definition of done, `AGENTS.md` §Boundaries 1).
3. No hardcoded config values in app source (Req 19): all defaults live in
   `src/config.rs` only.
4. New exit-code behaviour is expressed through the `ExitCode` enum in
   `src/error.rs`, never a raw integer at a call site.

## Spec ambiguities and the decisions used by these tasks

Deterministic acceptance criteria need one answer per ambiguity. These are the
decisions assumed below; change them here, not per task.

**Status: all open questions accepted.** The nine items raised in
[`OPEN-QUESTIONS.md`](OPEN-QUESTIONS.md) were accepted with their defaults on
2026-12-08 and are now normal decisions in the table below (A16–A24, each tagged with
its former `Q` id). Nothing blocks any task. `OPEN-QUESTIONS.md` is kept as the record
of what was asked; if a decision changes, change it here and update the tasks it names.

| # | Ambiguity | Decision used |
|---|-----------|---------------|
| A1 | Req 23/24 say `XXXX_transition_YYYY_base.sql`; Design 3.d writes `XXXX_transitions_YYYY_...` | Singular `transition` (Req 23 wins). Pattern: `{NNNN}_transition_{YYYY}_{base_name}.sql`. |
| A2 | Transition/finalization folder names: Design 1.c names them `transition_migrations`, `finalization_migrations`; other text says `./transitions` | Folder names are exactly `transition_migrations/` and `finalization_migrations/`; `./transitions` in prose means `transition_migrations/`. |
| A3 | Req 32/Design 1.d: `*_init_migrator.sql` vs Req 17 `*_init_migrations.sql` | `init_migrator` spelling (Req 32, Design 1.d, Tech Note 1). |
| A4 | Req 14 next_id = max index across `./migrations` and transitions + 1 | max over (all 4-digit indexes found in `migrations/` and `transition_migrations/`) + 1. Empty → `0000`. Result is formatted `%04`. |
| A5 | Where SQLite connects to | `database.sqlite.path` from `edda.yaml`, resolved relative to the project root (dir containing `edda.yaml`). Tests always pass an explicit path. |
| A6 | Migration `name` stored in the DB | The file name, lowercased, `.sql` included, e.g. `0001_add_users.sql` (Req 9: "this unique filename shall be used as its 'name'"). Used for both plain and transition migrations, and shown as-is in `list`, `status` and `apply` output. Amended 2026-12-31 from "file stem without `.sql`": it matches the rows of the 2023 prototype in `blog-drip-dev` and wrangler's `d1_migrations` (T700 §7, §9); no project used the stem form. |
| A7 | `--dry-run` output format | Human list by default, JSON object `{"dry_run":true,"migrations":[...],"transitions":[...]}` with `--json`. Names only, in run order. |
| A8 | Order of checks | Usage (2) → config (3) → initialization (4) → backend (9) → id-space (6) → I/O (8) → command-specific (5/7/1). A check earlier in this list always wins. |
| A9 | `edda status` "queued" set for `--fail-on-pending` | pending plain migrations (in `migrations/`, absent from table) plus transitions that would be registered or re-run by `apply`. |
| A10 | Postgres/D1 backends | Postgres is `[future]`: recognised in config, no implementation; any command needing a connection exits 9 (E_BACKEND) with a "backend unsupported" message. D1 is implemented by set 8 (amended 2026-12-31; T704). |
| A11 | Timestamp column values | Written by SQLite `DEFAULT CURRENT_TIMESTAMP`; `edda` never writes `applied_at`. Tests assert only that it is non-null, never a literal time. |
| A12 | `finalize` matching of `ID` | `ID` is the `YYYY` base index; a finalization file is `{next_id}_finalize_{YYYY}_...sql` (Design 4.f) and a transition is `{YYYY+1}_transition_{YYYY}_...sql`. |
| A13 | Duplicate local names (Req 9); case of the `.sql` extension | Uniqueness is evaluated on `stored_name` (file name, lowercased, A6) across all three folders; two files normalizing to the same name are an E_IO (8) error naming both paths. `.sql` matching is case-insensitive. Enforced by T301. |
| A14 | Finalization file names: Design 3.c says `finalize_$migration-name.sql`, Req 24 says `XXXX_finalize_YYYY_base.sql`, and Design 4.f renames to `{next_id}_finalize_YYYY_base.sql` | Req 24 grammar always. At creation time the file is written to `finalization_migrations/` as `{N}_finalize_{YYYY}_base.sql` where `N` is `next_id` computed **after** the base (and transition, if any) files of the same invocation are counted. `edda finalize` renames it to `{next_id}_finalize_{YYYY}_base.sql` at move time (Design 4.f). Transition files are never renamed (Design 4.e). |
| A15 | `init` with an existing valid `edda.yaml` (Q4) | Leave the file untouched (T103 `LeftUnchanged`); an invalid one is an error (exit 3), never auto-repaired. `init` never overwrites. |
| A16 | Brownfield import mechanism: Design 1.f must "import all migrations into the migrations table" while Req 17 forbids `init` applying anything (Q1) | The generated `{next_id}_init_migrator.sql` contains `INSERT OR IGNORE` seed rows for every already-present local migration; `init` itself writes no database state, and the seed rows land when that file is applied by itself at deploy time. (T401, T603) |
| A17 | Non-`.sql` regular file inside a migrations folder (Req 21) (Q2) | Hard error: `E_IO` (8) naming the path. Dotfiles (`.`-prefixed) are ignored. Never silently skipped, because a stray file usually means the folder is not an edda folder. (T301, T411, T604) |
| A18 | `edda create -d postgres` / `-d d1` while Req 5/6 are `[future]` (Q3) | Refuse: exit 9 (`E_BACKEND`, "backend unsupported") and write no file. `-d sqlite` and, from set 8, `-d d1` (amended 2026-12-31; T705) are the values that generate files. The value still parses (so `-d mysql` is a usage error, 2), and it still overrides `edda.yaml` before the check. (T403, T102) |
| A19 | Comparing local files to the DB: contents or names only (Q5) | Name-only (`stored_name`, A6). Editing an already-applied `.sql` file is **not** drift and is never detected; drift means "row in the table, file gone". No checksum column exists. (T304, T412) |
| A20 | Check-order precedence (Q6) | A8 as written is binding: usage (2) → config (3) → initialization (4) → backend (9) → id-space (6) → I/O (8) → command-specific (5/7/1). Every multi-condition acceptance criterion below assumes it. (T102, T412, T502) |
| A21 | `--json` on `version` (Q7) | Accepted for uniformity: `edda version --json` prints `{"ok":true,"version":"<semver>"}` and exits 0. `--json` is a global flag on every subcommand. (T003, T501) |
| A22 | `edda apply` when drift exists (Q8) | Exit 0. Only `status` detects drift (Req 7 / Design 6.b); `apply` neither refuses nor warns beyond the standard plan output. (T604) |
| A23 | Design 5.c says `list` may only fail with 2/3/8, but an uninitialized layout must be distinguishable (Q9) | `list` reports a missing migrations folder as exit 4; Design 5.c's "2, 3, 8" is read as "never 5, 7 or 9". (T411) |
| A24 | Test-only failure/interrupt hooks (`EDDA_TEST_BLOCK_MS`, `EDDA_TEST_FAIL_AFTER`, and from set 8 `EDDA_TEST_D1_API_BASE`) | Accepted as the deterministic way to test Req 34/37/38/40, and D1 without a network (T706). Each hook is gated on an env var, commented as test-only (AGENTS rule 3), and never changes behaviour when unset. (T005, T402, T407, T408, T410, T604) |
| A25 | Req 43 on D1, whose API rejects `BEGIN`/`COMMIT` | A transactional migration and its row are sent as **one** multi-statement `/query` request, which D1 runs atomically; `no-transaction` bodies send one request per statement. Interrupts are checked before the single request, or between statements on the autocommit path. Conditional on T700 confirming atomicity. (T700, T701) |
| A26 | How a command selects an environment (Q10) | The global `--env <ENV>` flag reads `<ENV>.edda.yaml` from the project root in place of `edda.yaml`, for every backend and every command that reads config (`init` writes that file). Without `--env` the file is `edda.yaml`. The value must be letters, digits, `_`, `-` and inner `.`; anything else is `E_USAGE` (2). A missing selected file is `E_CONFIG` (3) naming it. Amended 2026-12-31: replaces the D1-only `database.d1.dev_suffix` key and `--dev` flag, which are removed. D1 has no read-only handle, so `--dry-run` guarantees only that no write is sent. (T703, T704) |
| A27 | D1 API token | Read from the env var named by the optional `database.d1.api_token_env`, default `CLOUDFLARE_API_TOKEN` (in `src/config.rs`). Optional key, so `edda: 1` stays valid. Unset/empty at connect time is `E_BACKEND` (9) naming the variable; the token is never printed. (T702, T703) |
| A28 | `edda init` on D1 | `init` still never connects (A16, Req 17) and cannot create a D1 database: it must exist (`wrangler d1 create`). A missing database surfaces at `apply`/`status` as `E_BACKEND` (9). (T704) |
| A29 | Wrangler's `d1_migrations` table (Q11) | Import once, never share: `edda init --import-wrangler[=<table>]` puts an `INSERT OR IGNORE ... SELECT lower(name)` from the wrangler table into the init migrator in place of per-file seed rows for `migrations/`, so only migrations wrangler applied are imported. Sharing the table at runtime is `[future]`; once edda manages a database, `wrangler d1 migrations apply` must not be used on it. (T707) |

## Task index and parallel groups

Tasks in the same **Parallel** group have no file conflicts (different files) and may
run as concurrent subagents on the same checkout — except that anything adding a
dependency or touching `src/lib.rs`/`Cargo.toml` (T001) must land first.

| Task | Title | Depends on | Parallel group |
|------|-------|-----------|----------------|
| T001 | Crate skeleton and dependencies | — | A (solo, first) |
| T002 | Error type, exit-code table, envelope | T001 | B |
| T003 | CLI surface, version, help, usage errors | T001, T002 | C |
| T004 | Command test harness | T001, T002 | C |
| T005 | SIGINT handling and checkpoint | T001–T004 | D |
| T100 | `edda.yaml` schema and defaults | T001, T002 | B |
| T101 | Config value validation | T100 | B |
| T102 | Command requirement matrix | T100, T101, T003 | D |
| T103 | Default `edda.yaml` writer | T100, T101 | D |
| T200 | Backend trait and fake backend | T001, T002 | B |
| T201 | SQLite connect | T200 | E |
| T202 | Migrations-table DDL template | T200, T100 | E |
| T203 | SQLite migrations-table CRUD | T201, T202 | F |
| T204 | Statement splitter | T200 | E |
| T205 | Run one migration atomically | T203, T204 | G |
| T300 | Migration file-name grammar | T001, T002 | B |
| T301 | Folder inventory scan | T300, T100 | H |
| T302 | `next_id` and 9999 guard | T301 | H |
| T303 | Header and directive parsing | T300 | B |
| T304 | Plan builder | T301, T302, T303, T200 | I |
| T400 | `init` greenfield | T003, T102, T103, T302, T202 | J |
| T401 | `init` brownfield import | T400, T301, T304 | J |
| T402 | `init` failure matrix/atomicity | T400, T401 | J |
| T403 | `create` base migration | T003, T102, T300, T302, T303 | K |
| T404 | `create -f` / `-t` companions | T403 | K |
| T405 | `create --no-transaction` | T403, T404, T303 | K |
| T406 | `apply` migrations | T203, T205, T304, T102 | L |
| T407 | `apply` transitions | T406, T304 | L |
| T408 | `apply` failure + interrupt | T406, T407 | L |
| T409 | `apply --dry-run` | T406, T407 | L |
| T410 | `finalize` | T402, T300, T302 | M |
| T411 | `list` | T301, T102 | M |
| T412 | `status` | T304, T406, T411 | M |
| T500 | Output layer (human/JSON, streams) | T002, T411, T412 | N |
| T501 | `--json` error envelope everywhere | T500, T400–T412 | N |
| T502 | Exit-code matrix + no-hardcode gate | T400–T412, T501 | O |
| T600 | Separate E2E target | T004, T400–T412 | P |
| T601 | Backend conformance suite | T200, T205 | P |
| T602 | E2E greenfield lifecycle | T600 | Q |
| T603 | E2E brownfield + finalize | T600, T401, T410 | Q |
| T604 | E2E failure scenarios | T600, T408, T412 | Q |
| T700 | D1 REST API spike | — | R (solo, first) |
| T701 | D1 backend over a transport | T700, T205 | S |
| T703 | D1 config + `--env` environments | T101, T003 | S |
| T705 | `create -d d1` | T403, T405 | S |
| T702 | D1 HTTP transport | T701 | T |
| T707 | `init --import-wrangler` | T401, T402, T705 | T |
| T704 | Backend-agnostic connect + wiring | T702, T703, T406, T412 | U |
| T706 | D1 conformance + E2E | T601, T701, T704, T705 | V |

**Suggested waves** (each wave is 1–6 subagent sessions, all green before the next):
A → B → C → D/E → F/G → H/I → J/K → L → M → N → O → P → Q → R → S → T → U → V.
T702 adds `ureq` to `Cargo.toml`, so it must not run alongside another task touching that file.

## Requirement coverage

| Spec | Task(s) | | Spec | Task(s) |
|------|---------|-|------|---------|
| R1 Rust | T001 | | R23 transition names | T300, T404 |
| R2 single binary | T001, T003 | | R24 finalize names | T300, T404, T410 |
| R3 abstraction | T200, T601 | | R25 finalize→apply | T304, T410, T602 |
| R4 SQLite | T201–T205 | | R26–27 exit codes | T002, T502 |
| R6 D1 | T700–T707 | | Tech Notes 2, 5 (D1 API, mocked D1) | T702, T706 |
| R7 backend tests | T203, T601 | | R28 help/version | T003 |
| R8 command tests | T400–T412 | | R29 usage before config | T003, T102 |
| R9 unique names | T300, T301 | | R30 config errors | T101, T102 |
| R10–12 table rows | T202, T304, T406, T407 | | R31 uninitialized | T406, T412 |
| R13–14 next_id | T302 | | R32 already initialized | T402 |
| R15 separate E2E | T600 | | R33 create needs init | T403 |
| R16/35 dry run | T409 | | R34 apply failure | T408 |
| R17 init applies nothing | T400 | | R36 status exits | T412 |
| R18/37 id ceiling | T302, T402, T403, T410 | | R38 I/O atomicity | T402, T408, T410 |
| R19 no hardcoded config | T100, T502 | | R39 backend errors | T201, T406, T412 |
| R20 no manual migrations | T403, T301 | | R40 interrupt | T005, T408 |
| R21 `.sql` only | T300, T301 | | R41/42 JSON + codes | T501, T502 |
| R22 only associated files move | T410 | | R43 transactions | T205, T303, T405 |

Uncovered by design (spec marks them `[future]`): R5, Design 4 code for R42,
Tech Note 4.

## Verification commands

```sh
cargo test                      # full suite (unit + integration + e2e)
cargo test --lib                # unit tests only
cargo test --test e2e_sqlite    # E2E suite only (Req 15: runnable separately)
cargo test --test e2e_d1        # D1 E2E against a local API stub (set 8)
EDDA_D1_LIVE=1 cargo test --test e2e_d1 -- --ignored   # optional live D1 run
```
