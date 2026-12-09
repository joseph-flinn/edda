# T102 — Command requirement matrix (config, DB, initialization)

**Set:** 2 — Config
**Depends on:** T100, T101, T003
**Spec:** Req 29, 30, 31, 33, 35, 39; Design 5.c, 6.c, 8, 9
**Accepted defaults:** A18 (`create -d postgres|d1` exits 9, writes nothing), A20 (check order)
**Scope:** `src/config.rs` (requirement table), `src/cli.rs`, `tests/config_matrix.rs`

## Goal

One place that declares, per command, whether `edda.yaml` is required, whether a DB
connection is needed, and whether the migrations table must exist — so the check order
(A8) is identical for every command.

## Deliverables

- `struct CommandReqs { needs_config: bool, needs_db: bool, needs_migrations_table: bool }`
  and `fn reqs_for(command) -> CommandReqs` with exactly:

  | command | config | db | migrations table |
  |---------|:------:|:--:|:----------------:|
  | version | no | no | no |
  | --help | no | no | no |
  | init | yes | no | no |
  | create | yes | no | no |
  | apply | yes | yes | yes |
  | finalize | yes | no | no |
  | list | yes | no | no |
  | status | yes | yes | yes |

- A `Context::for_command(cmd, cwd) -> Result<(Config, PathBuf)>` helper that applies
  the table in order: usage (already handled by clap, 2) → config (3) → nothing else.
  `init` tolerates a missing `edda.yaml` only insofar as `edda init` creates it
  (T400); `--dir` overrides `dir` from the file (Design 1.a).
- Backend override plumbing: `create -d <backend>` overrides the file value
  (Design 3.e) — expose `Config::with_backend_override(Option<Backend>)`.
- Integration tests in `tests/config_matrix.rs` using `tests/common`.

## Acceptance criteria (deterministic)

1. Test `config_matrix::unit::table_matches_spec` asserts the 8 rows above literally
   (bool triple per command).
2. For each of `create, apply, finalize, list, status` in a temp dir with **no**
   `edda.yaml`: exit code == 3 (Req 30).
3. For `version` and `--help` in the same dir: exit code == 0.
4. For `init` in the same dir: exit code != 3 (config missing must not block init —
   init creates it; other failures such as “not implemented” are acceptable at this
   stage and asserted only as `!= 3`).
5. `create -d postgres` in a dir whose `edda.yaml` says `backend: sqlite`: the resolved
   backend is `postgres` (unit assertion on `Config::with_backend_override`, Design 3.e),
   and because non-SQLite backends are `[future]` the command exits 9 (`E_BACKEND`)
   naming `postgres` and writes no file (A18).
6. `edda.yaml` containing `migration_table: "1bad"` (invalid value) makes each of
   `create, apply, finalize, list, status` exit 3 (Req 30, Design 8.d).
7. No test in this file creates a database file; `apply`/`status` must fail with 3
   before any connection attempt (assert stderr does not mention a path like `dev.db`).
8. `cargo test` passes.

## Out of scope

Exit 4/9 behaviour (implemented with the commands in set 5); writing `edda.yaml`.
