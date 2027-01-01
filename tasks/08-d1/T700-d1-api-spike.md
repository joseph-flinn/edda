# T700 — D1 REST API spike

**Set:** 8 — D1
**Depends on:** —
**Spec:** Req 6, 43; Tech Note 2
**Accepted defaults:** A25, A29
**Scope:** `tasks/08-d1/T700-findings.md` (no source changes)

## Goal

Confirm the Cloudflare D1 behaviours that the rest of set 8 is built on, against a
throwaway D1 database, before any code depends on them.

## Deliverables

`tasks/08-d1/T700-findings.md` answering each question below with the request sent,
the response received (token redacted) and a yes/no verdict:

1. A single `POST /accounts/{account_id}/d1/database/{uuid}/query` whose `sql` holds
   several `;`-separated statements is atomic: a failing last statement leaves no
   effect of the earlier ones (A25).
2. `BEGIN`, `COMMIT`, `ROLLBACK` and `SAVEPOINT` are rejected by the API.
3. The response shape for a multi-statement request: one result per statement, how an
   error is reported, and how booleans and integers come back.
4. `GET /accounts/{account_id}/d1/database?name=<name>` resolves a name to its UUID, and
   what an unknown name returns.
5. HTTP status and error body for: missing token, invalid token, token without D1 edit
   permission, unknown account.
6. Current size limits per statement and per request body.
7. Wrangler's migrations table: exact schema of `d1_migrations`, the stored `name`
   format (with `.sql`?), and whether `wrangler d1 migrations apply` tolerates rows
   with no matching local file (A29).
8. `SELECT ... FROM sqlite_master WHERE type = 'table'` works and `ddl::exists_sql`
   returns the expected count.

## Acceptance criteria (deterministic)

1. `T700-findings.md` exists and has one section per question 1–8, each ending in a
   line `Verdict: yes` / `Verdict: no` / `Verdict: <value>`.
2. If question 1 or 2 is `no`, A25 in `tasks/README.md` is reopened before T701 starts.
3. No token, account id or database UUID appears in the file
   (`grep -E '[0-9a-f]{32}' T700-findings.md` is empty).

## Out of scope

Any source change.
