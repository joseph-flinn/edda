# T700 — D1 REST API spike: findings

Run on 2026-12-31 against a throwaway D1 database through
`https://api.cloudflare.com/client/v4`, with a user API token holding Account → D1 →
Edit, and wrangler 4.177.0. Account id, database UUID and token are redacted as
`<ACCOUNT>`, `<UUID>` and `<TOKEN>`. Requests are
`POST /accounts/<ACCOUNT>/d1/database/<UUID>/query` with body `{"sql": "..."}` unless
stated.

## 1. Is a multi-statement `/query` request atomic?

```sql
INSERT INTO spike_t VALUES (2, FALSE); INSERT INTO spike_t VALUES (3, FALSE);
INSERT INTO no_such_table VALUES (1);
```
→ HTTP 400, `{"success":false,"result":[],"errors":[{"code":7500,"message":"no such table: no_such_table: SQLITE_ERROR"}]}`.
A follow-up `SELECT id FROM spike_t` returned only the pre-existing row `1`: rows 2 and 3
were rolled back. The same holds for DDL: `CREATE TABLE spike_ddl (x); INSERT INTO nope
VALUES (1);` left no `spike_ddl` in `sqlite_master`.

`wrangler d1 migrations apply` relies on the same behaviour: a migration whose second
statement failed left neither its table nor its `d1_migrations` row.

Verdict: yes

## 2. Are `BEGIN`, `COMMIT`, `ROLLBACK` and `SAVEPOINT` rejected?

`BEGIN; INSERT ...; COMMIT;`, `BEGIN TRANSACTION;`, `SAVEPOINT s1;` and `ROLLBACK;`
each → HTTP 400, code 7500, message beginning `To execute a transaction, please use the
state.storage.transaction() or state.storage.transactionSync() APIs instead of the SQL
BEGIN TRANSACTION or SAVEPOINT statements.` Nothing in the request runs.

Verdict: yes

## 3. Response shape

- Success: HTTP 200, `{"success":true,"errors":[],"messages":[],"result":[...]}` with
  **one entry per statement**, in order, each
  `{"success":true,"results":[<row objects>],"meta":{...}}`. `meta` includes `changes`,
  `last_row_id`, `changed_db`, `rows_read`, `rows_written`, `duration`.
- Rows are JSON objects keyed by column name; an unaliased expression is keyed by its
  text (`{"COUNT(*)":1}`), so queries should alias the columns they read.
- `BOOLEAN` columns come back as integers: `{"id":1,"flag":1}`.
- Failure: HTTP 400, `success:false`, `result:[]`, the SQLite message in
  `errors[0].message` (code 7500). **The failing statement's index is not reported.**

Verdict: one result per statement; errors are top-level with no statement index;
booleans are `0`/`1`

## 4. Name → UUID lookup

`GET /accounts/<ACCOUNT>/d1/database?name=<name>` → HTTP 200 with
`result:[{"uuid","name","created_at","version","jurisdiction","num_tables","file_size"}]`.
An unknown name → HTTP 200, `result:[]`.

**`name` is a partial-match filter, not an exact lookup**: `?name=blo` returned the
database named `blog`. A lookup for `app` would also return `app-dev`, so the client
must pick the entry whose `name` is exactly equal, and treat zero exact matches as
"not found".

Verdict: yes, with client-side exact matching required

## 5. Authentication and addressing errors

| Case | HTTP | Body |
|---|---|---|
| No `Authorization` header | 401 | `errors:[{"code":10000,"message":"Authentication error"}]` |
| Invalid token | 401 | same |
| Valid token, unknown account id | 401 | same |
| Valid token, unknown database UUID | 404 | `errors:[{"code":7404,"message":"The database <id> could not be found"}]` |
| Token without D1 edit permission | — | not tested: no second token was provided |

The first three are indistinguishable. `GET /accounts/<ACCOUNT>/tokens/verify` returns
401 `Invalid API Token` (code 1000) for a user token, so it cannot be used to tell
them apart either.

Verdict: 401/10000 for every token or account problem; 404/7404 for a wrong UUID; 403
unverified

## 6. Size limits

- One statement of ~99,000 bytes succeeded; ~101,000 bytes → HTTP 400, code 7500,
  `statement too long: SQLITE_TOOBIG`. The per-statement limit is 100 KB.
- A request of 30 × 50 KB statements (1.5 MB body) and one of 120 × 50 KB statements
  (6.0 MB body) both succeeded with one result per statement. No request-level limit
  was reached; larger bodies were not tried.

Verdict: 100 KB per statement; request bodies of at least 6 MB accepted

## 7. Wrangler's migrations table

Schema as created by wrangler:
```sql
CREATE TABLE "d1_migrations"(
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT UNIQUE,
    applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP NOT NULL
)
```
- `name` is the full file name **with `.sql` and its original case**:
  `0001_add_posts.sql`, `0002_Add_Tags.sql`.
- A row with no matching local file (`0099_orphan.sql`) is ignored:
  `wrangler d1 migrations list` and `apply` both proceeded and applied only the
  pending local file `0003_c.sql`.
- A failing migration leaves no row (see question 1).
- `wrangler d1 migrations create` numbers an empty folder from `0001`, and writes the
  header `-- Migration number: 0001 \t <ISO timestamp>` (space, tab, space). edda's
  header parser splits on any whitespace and reads it. edda's file-name grammar
  requires a lowercase slug, so a wrangler file such as `0002_Add_Tags.sql` is
  rejected by the inventory scan (the T707 behaviour: reported, never renamed).

Verdict: schema as above; `name` keeps `.sql` and case; orphan rows tolerated

## 8. `sqlite_master` and `ddl::exists_sql`

`SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'spike_t';` →
`{"COUNT(*)":1}`. `sqlite_master` also lists D1's internal `_cf_KV` table, which a
name-filtered query never matches.

Verdict: yes

## Impact on set 8

- A25 stands: questions 1 and 2 are both `yes`.
- T701: a transactional failure can name the migration and D1's message but not the
  statement; the error says so instead of guessing. Statements over 100 KB fail with
  `SQLITE_TOOBIG` and are reported as `E_BACKEND` naming the 100 KB limit. Row reads
  use column aliases.
- T702: the lookup picks the exact `name` match client-side. Every 401 maps to one
  message ("token invalid, or `database.d1.account_id` wrong"); 404/7404 names the
  database. The 403 case stays in the tests from the documented status only.
- T707: imported names are lowercased, matching A13; wrangler files with uppercase
  slugs must be renamed by the user before `edda init`.
- A6 amended: stored names keep `.sql` (see §9), so wrangler rows import with
  `lower(name)` alone.

## 9. Target database `blog-drip-dev` (read-only access, `SELECT` only)

The database this project will migrate, in a separate account from the sandbox.

- Name lookup for `blog-drip` returns both `blog-drip` and `blog-drip-dev`, confirming
  §4 on real data. Under A26 the dev database is selected with `--env dev` and a
  `dev.edda.yaml` holding `database_name: blog-drip-dev` (the `--dev` flag this spike
  first assumed was removed).
- `POST /query` with a `SELECT` succeeds with read access.
- Tables: `drip` (66 rows), `d1_migrations` (**empty**), and an `edda_migrations`
  created by a 2023 edda prototype:
  ```sql
  CREATE TABLE edda_migrations (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      name TEXT UNIQUE,
      is_transition BOOLEAN DEFAULT FALSE NOT NULL,
      in_transition_state BOOLEAN DEFAULT FALSE NOT NULL,
      applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP NOT NULL
  )
  ```
  with rows `0000_init_migrator.sql` and `0001_create_drip.sql` (both non-transition,
  applied 2023-09-16).
- The extra `id` column and `name` being `UNIQUE` rather than the primary key do not
  affect edda, whose SQL reads and writes only `name`, `is_transition` and
  `in_transition_state`.
- The rows store names **with `.sql`**. Under the old A6 (stem without `.sql`) edda
  would have planned both as pending; A6 was amended to store the full file name.
- The 403 case of §5 was not probed here: that needs a write, and no write is sent to
  this database without explicit approval.

Verdict: compatible with edda once A6 keeps `.sql`; no wrangler history to import

## Sandbox state left behind

Tables `spike_t`, `spike_posts`, `spike_tags`, `spike_c` and `d1_migrations` (rows
`0001_add_posts.sql`, `0002_Add_Tags.sql`, `0099_orphan.sql`, `0003_c.sql`) remain
in the sandbox database for T707 testing.
