# edda - Initial SPEC

This is a custom database migrator that supports evolutionary database design.

Any entries that are flagged as `[future]` are there for context. This Spec
does not implement them.


## Requirements

 1. `edda` shall be written in Rust
 2. `edda` shall be a CLI tool: a single `edda` binary found on
    `PATH` (e.g. `cargo install --path .`), needing no other setup.
 3. `edda` shall support multiple database backends through a database
    abstraction layer.
 4. `edda` shall support SQLite through the abstraction layer as a first-class
    database
 5. [future] `edda` shall support Postgresql through the abstraction layer as a
    first-class database
 6. [future] `edda` shall support Cloudflare D1 through the abstraction layer as a
    first-class database
 7. `edda` shall have tests for each of the database implementations
 8. `edda` shall have tests for each of the top-level commands
 9. Each migration in the `./migrations` folder shall have a unique file name. This unqiue filename shall be 
    used as it's 'name' in the database
10. Each migration in the ./migrations folder shall have a corresponding entry
    in the migrations table, its name traced in the `name` column
11. There shall be an entry in the migrations table for each of the transition
    migrations, with is_transition set to TRUE.
12. Finalize migrations shall stay out of the migrations table until they
    have been moved into the ./migrations folder through an `edda finalize`
13. next_id shall be the next XXXX index
14. next_id shall be calculated as the max index between `./migrations` and
    `./transitions` plus 1, with transition migration IDs being one greater
    than their ./migrations counterpart.
15. E2E tests shall be a separate test suite that can be run separately from
    the unit test suite.
16. `edda apply --dry-run` shall not apply any migrations to the database.
17. `edda init` shall not apply the `*_init_migrations.sql` file.
18. The next_id shall not exceed 9999. `edda create` shall fail with an error
    if attempted.
19. All configuration values shall be managed by `edda.yaml`. There shall be no
    hardcoded configuration in the app source code
20. `edda` shall not support manual migrations. All migrations shall be indexed
    and run through the migrator system.
21. All migrations in the migration folders shall end with '.sql'
22. `edda` shall only move associated files from finalization and transition
    folders into the ./migrations folder.
23. Transition migration names shall follow this pattern:
    XXXX_transition_YYYY_base_migration_name.sql, where
    'YYYY_base_migration_name.sql' is the initial migration in `./migrations`
    that this transition migration corresponds to.
24. Finalization migration names shall follow this pattern:
    XXXX_finalize_YYYY_base_migration_name.sql where
    'YYYY_base_migration_name.sql' is the initial migration in `./migrations` that
    this transition migration corresponds to.
25. `edda apply` shall consider a finalization migration inside of
    `./migrations` as any other non-transition migration.
26. `edda` shall signal failure through the following process exit codes, and
    every non-zero exit shall mean the command did not complete.

    | Code | `error.code` | Meaning | Commands |
    |-----:|--------------|---------|----------|
    | 0 | - | success | all |
    | 1 | E_ERROR | refused or failed for a reason with no dedicated code | all |
    | 2 | E_USAGE | unknown command/flag, missing required argument, invalid option value | all |
    | 3 | E_CONFIG | `edda.yaml` missing, unreadable, or holds an invalid value | init, create, apply, finalize, list, status |
    | 4 | E_NOT_INITIALIZED | migrations directory or migrations table not set up | init, create, apply, finalize, status |
    | 5 | E_APPLY_FAILED | a migration or transition failed to run | apply |
    | 6 | E_ID_SPACE_EXHAUSTED | next_id would exceed 9999 (Req 18) | init, create, finalize |
    | 7 | E_DRIFT | applied in the DB but missing locally (Design 6.b) | status |
    | 8 | E_IO | a migrations folder or `.sql` file could not be read or written | init, create, apply, finalize, list, status |
    | 9 | E_BACKEND | backend unsupported, unreachable, or rejected the connection | apply, status |
    | 130 | E_INTERRUPTED | terminated by the user (SIGINT) | init, create, apply, finalize |

27. Exit codes shall be stable and additive only: an existing code shall never
    be renumbered or reused for a different meaning. Automation shall branch on
    the exit code (and `error.code` for `--json` output), never on error message
    text.
28. `edda --help` and `edda version` shall exit 0.
29. `edda` shall exit 2 for any usage error, for every command, before
    `edda.yaml` is read or a database connection is attempted.
30. Every command that reads `edda.yaml` shall exit 3 when the file is required
    but missing, unparseable, or holds an invalid value for `config.dir`,
    `config.db` or `config.migration_table`.
31. `edda apply`, `edda status` and `edda finalize` shall exit 4, with the
    `edda init` command in the error hint, when the migrations table does not
    exist (Design 6.c). They shall not treat an absent migrations table as
    "no migrations applied".
32. `edda init` shall exit 4 when `./migrations` already holds an
    `*_init_migrator.sql` migration, and shall not write any file.
33. `edda create` shall exit 4 when the migrations folders have not been
    created, with the `edda init` command in the error hint.
34. `edda apply` shall exit 5 when a migration or transition fails (Design 2.c
    and Design 2.f): it shall stop at the first failure, roll that migration
    back where the backend supports transactional DDL, not log the failed
    migration, and report which migrations did run.
35. `edda apply --dry-run` shall exit 0 when the plan was computed, even when
    migrations are queued (Req 16). It shall exit 4 or 9 when the database
    cannot be read.
36. `edda status` shall exit 0 when the local folders and the migrations table
    agree, and 7 when the drift described in Design 6.b is detected. Migrations
    that are merely pending shall not be an error. `edda status
    --fail-on-pending` shall exit 5 when migrations or transitions are queued.
37. `edda init`, `edda create` and `edda finalize` shall exit 6, and shall
    create or move no files, when next_id would exceed 9999 (Req 18).
38. `edda` shall exit 8 when a migrations folder or `.sql` file cannot be read
    or written, and shall leave the migrations folders unchanged: no partially
    written file, and no half-completed move between folders (Req 22).
39. `edda apply` and `edda status` shall exit 9 when the configured backend is
    unsupported, unreachable, or rejects the connection (SQLite path not found,
    `postgres.url_env` unset or refused, D1 API token or account rejected).
40. `edda` shall exit 130 when interrupted, and shall not log a migration that
    did not run to completion.
41. The exit code shall not change with the output format. When `--json` is
    requested (Design 5.a, Design 6.a) a failing command shall still write
    exactly one JSON object to stdout with `ok` false and an `error.code`
    matching its exit code, and shall write all logs and diagnostics to stderr.
42. [future] `edda finalize` shall have a dedicated code for Design 4.c (a
    transition migration with no matching finalization migration) so automation
    can tell it apart from an unclassified failure. Until then it exits 1,
    as specified in Design 4.c.
43. `edda` shall commit a migration and its `edda_migrations` row together, so
    a migration is never applied without being logged, nor logged without being
    applied. A migration that cannot run inside a transaction shall be marked
    `-- edda: no-transaction` in its header; `edda` runs those in autocommit,
    statement by statement, and warns that a partial failure must be made
    idempotent before the next `edda apply`.


## Design

Exit codes noted below are those raised by that step and always match
Requirements 26-42. A step with no noted code follows the shared codes in
Req 26 (2 usage, 3 config, 8 I/O, 130 interrupted).

1. `edda init --dir migrations` sets up the `migrations` with the
   evolutionary database migration file structure. 
  a. `--dir migrations` is optional and can be configured in `edda.yaml`
  b. `edda init` defaults to the current directory as the migrations directory
  c. `edda init` creates the following folders: migrations,
     transition_migrations, finalization_migrations
  d. `edda init` Also creates a `{next_id}_init_migrator.sql` script that
     builds out a migrations table in the database that we are managing.
     - A brownfield database will have `${next-id}_init_migrator.sql`
     - A greenfield database will have `0000_init_migrator.sql`
     - Indexes are from 0000-9999. There shouldn't be a need for over 10000
       migrations. `edda init`, `edda create` and `edda finalize` exit 6 rather
       than write an index above 9999, and create or move no files when they do.
     - The migrations table name defaults to `edda_migrations` but can be
       overridden in `edda_yaml`
  e. Writes the `edda.yaml` file with default values.
  f. A brownfield database will import all migrations in the folder into the
     migrations table so that they will not be run
     - This does require the init_migrator migration to be run by itself during
       a deploy.
  g. Exits 4 when `./migrations` already holds an `*_init_migrator.sql`
     migration, writing no files.
2. `edda apply` 
  a. Queries the migration table (exit 4 when the migrations table does not
     exist, exit 9 when the backend is unreachable or rejects the connection)
  b. Lists the migrations in the `./migrations` folder
  c. Run migrations that are in the `./migrations` folder that are not in the
    migrations table.
     - Each migration is run one at a time, in incrementing ID order, with
       their DB state updated after every success.
     - Before running a migration, `edda` reads its leading comment block for
       the `-- edda: no-transaction` directive (Req 43). Migrations without it
       run in a single transaction.
     - If the migration is_transition = TRUE, set the in_transition_state =
       FALSE after success
     - If any statement in a migration fails, abort the run and alert the user
       with the error (exit 5). No later migration is run, and the failed
       migration writes no row and leaves the database exactly as it was: its
       statements and its `edda_migrations` row are committed together
       (Req 43).
  d. Diff the migrations table `is_transition == TRUE` and the ./transitions
     folder
  e. Add new transition migrations to the DB with in_transition_state = TRUE
  f. Run all transition migrations where in_transition_state == TRUE
     - Migrations are run in incrementing ID order
     - If any statement in a transition fails, abort the run and alert the
       user with the error (exit 5). No later transition is run, and the failed
       transition writes no row and leaves the database exactly as it was
       (Req 43). A transition that cannot run in a transaction is marked
       `-- edda: no-transaction` and follows the autocommit rules of Req 43.
  g. `--dry-run` is an optional flag that prints the migrations and
     transitions that will be run, but does not apply them to the database.
     It exits 0 when the plan was computed, even when migrations are queued,
     and exits 4 or 9 when the database cannot be read. The plan marks each
     migration that carries the `-- edda: no-transaction` directive, since it
     will run statement by statement.
3. `edda create` creates a templated migration in the form of the supported
   databases
  a. `-d sqlite|postgres|d1` selects the migration template to use (if the
     syntax is dissimilar)
  b. `sqlite` is the default if not configuration or `-d` is provided 
  c. `--include-finalization-migration|-f` creates a corresponding finalization
     migration in the `./finalization_migrations` directory following the 
     `finalize_$migration-name.sql` where $migration-name matches the initial
     migration, including the prefix index.
     - The user is alerted that a finalization migration have been created
  d. `--include-transition-migration|-t` creates a corresponding transition
     migration in the `./transition_migrations` directory.
     - Transition migrations are idempotent, able to run multiple times, and
       often used for syncing data between the previous version of the schema
       and the new version of the schema prior to it being finalized.
     - Transition migrations can also be used for data migrations while the
       database is up, but only if the data migration will not lock the table
       while migrating.
     - `-t` must also have a corresponding `-f` (exit 2 when `-t` is given
       without `-f`)
     - The user is alerted that both a transition and a finalization migration
       have been created
     - Transitions have an ID of one greater than their `./migrations/`
       counterpart and are tracked in the migrations table even though they
       are in a separate folder. They do include the index of their
       `./migrations` counterpart though:
       XXXX_transitions_YYYY_migration_name.sql
     - Transition migrations have a boolean field in the migrations table
       denoting their type. While they are in the `./transitions` directory,
       they have a `in_transition_state` bool as well.
  e. `-d` overrides what is in `edda.yaml`
  f. `--no-transaction` writes the directive `-- edda: no-transaction` into the
     header of every file created by the invocation, including any
     `--include-transition-migration` and `--include-finalization-migration`
     files. It tells `edda apply` to run the migration in autocommit, statement
     by statement, instead of in one transaction (Req 43). It has no effect on
     the contents of the file.
  g. The directive is written on the line after `-- Migration number: ...`. It
     is only honoured in the leading comment block, before the first statement,
     one directive per line, matched case-insensitively as
     `-- edda: no-transaction`. An unrecognised `-- edda:` directive is an
     error (exit 2) naming the file and the directive and is never ignored: a
     typo would otherwise silently change how the migration runs.
  h. `--no-transaction` is off by default. `edda create` reminds the user of it
     when `-t` is given without it, because a whole-table backfill in a single
     transaction conflicts with Design 3.d: a transition may not lock the table
     while the database is up. Long data migrations are the common case for the
     directive, not an exception to it.
  i. Exits 4 with the `edda init` command as the hint when the migrations
     folders have not been created, and 6 when next_id would exceed 9999.
4. `edda finalize ID` 
  a. Checks to see if there is a corresponding `./transition` migration, 
     - ID == YYYY
  b. Checks to see if there is a corresponding `./finalization` migration
     - ID == YYYY  
  c. If there is a transition migration without a finalization migration, throw
     error and alert user (exit 1 - E_ERROR, see Req 42 for a dedicated code)
  d. If there is neither a transition or finalization migration, notify user
     (exit 0 - there is nothing to finalize, which is not an error)
  e. If there is a transition migration, move it to `./migrations` (no file
     name change as it already has a prefix XXXX).
  f. If there is a finalization migration, move it to
     `./migrations/{next_id}_finalize_${YYYY_migration-name}.sql` (exit 6 when
     next_id would exceed 9999, exit 8 when the file cannot be moved; the
     transition and finalization files are left in place on either failure) 
5. `edda list` lists all of the local migrations across the three folders
  a. Supports `--json` output option
    ```json
    {"migrations":[], "transitions": [], "finalizations":[]}
    ```
  b. Default is a pretty ASCII table.
  c. Exits 0. `edda list` never reads the database, so it can only fail with a
     usage, config or I/O error (2, 3, 8).
6. `edda status` checks the DB migrations table against the local file
   structure and prints the difference between the local and the remote
  a. Supports `--json` output option
    ```json
    {"migrations":[], "transitions": [], "finalizations":[]}
    ```
  b. Flag any migrations that have been run against the DB but are missing
     locally. This is bad and the user should be warned (exit 7 - E_DRIFT).
     Migrations that are merely pending are not drift and exit 0.
  c. If the migration table does not exist, let the user know and provide the
     init command to set up (exit 4 - E_NOT_INITIALIZED). `edda status` shall
     not report an uninitialized database as "nothing applied".
  d. `--fail-on-pending` exits 5 when migrations or transitions are queued to
     run.
  e. Exits 9 when the configured backend is unreachable or rejects the
     connection.
7. `edda version` lists the current version of the binary (exit 0)
8. `./edda.yaml` can be used as a config file
  a. `config.dir` sets the directory that holds the migrations in relation to
     the root of the project
  b. `config.db` sets the type of db: `sqlite|postgres|d1`
  c. `config.migration_table` is the name of the migration table to use.
     Defaults to `edda_migrations`
  d. A required `edda.yaml` that is missing, unreadable, or holds an invalid
     `config.dir`, `config.db` or `config.migration_table` exits 3 for every
     command that reads it.
9. `edda --help` prints out the help message with a short description of each
   command and their options (exit 0). An unknown command or flag exits 2
   before `edda.yaml` is read or a connection is opened.


## Technical Notes

1. Example of 0000_init_migrator.sql for D1 and SQLite
   ```SQL
   -- Migration number: 0000        2023-08-26T21:39:45.337Z
   
   CREATE TABLE IF NOT EXISTS ${config.migration_table} (
       name TEXT UNIQUE PRIMARY KEY,
       is_transition BOOLEAN DEFAULT FALSE NOT NULL,
       in_transition_state BOOLEAN DEFAULT FALSE NOT NULL,
       applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP NOT NULL
   );
   ```
2. For the D1 backend, use the Cloudflare API with an API token.
3. Database abstraction: keep as much logic in the abstraction layer with unit
   tests. Minimize the needed integration/e2e tests.
4. [future] E2E testing strategy for PG: run a local docker image
5. [future] E2E Testing strategy for D1: mock the database
6. Example edda.yaml
   ```yaml
   edda: 1
   dir: app
   migration_table: edda_migrations
   database:
     backend: sqlite
     sqlite: { path: ./dev.db }
     postgres: { url_env: EDDA_DATABASE_URL}
     d1: { account_id: "", database_name: "app", dev_suffix: "-dev"}
   ```
