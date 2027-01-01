# T702 — D1 HTTP transport

**Set:** 8 — D1
**Depends on:** T701
**Spec:** Req 39; Tech Note 2
**Accepted defaults:** A27
**Scope:** `src/db/d1/http.rs`, `Cargo.toml`, `tests/d1_http.rs`

## Goal

A thin, blocking client for the Cloudflare D1 REST API that implements `Transport`
and maps every failure to an actionable `E_BACKEND`.

## Deliverables

- `Cargo.toml`: `ureq` (blocking, rustls TLS). No async runtime.
- `HttpTransport::connect(api_base, account_id, database_name, token) -> Result<Self>`:
  resolves the name to its UUID once and keeps it. The API's `name` filter is a
  partial match (T700 §4), so only an entry whose `name` is exactly equal counts.
- `api_base` is a parameter so tests point it at a local server; the production
  default (`https://api.cloudflare.com/client/v4`) lives in `src/config.rs` (Req 19).
- `Transport::query` posts `{"sql": ...}` to `.../d1/database/{uuid}/query`.
- Error mapping, all `E_BACKEND` with a hint:
  - 401 (code 10000, T700 §5: missing token, bad token and unknown account all look
    the same) → one message: token invalid, or `database.d1.account_id` wrong;
  - 403 → token lacks D1 edit permission (documented status, not observed in T700);
  - no exact name match → names the database name; 404 (code 7404) → same;
  - connection or TLS failure → unreachable, names the host;
  - `success: false` body → the first D1 error message and the statement.
- The token never appears in any error, log or `Debug` output.

## Acceptance criteria (deterministic)

`tests/d1_http.rs` runs a local `std::net::TcpListener` stub (no network):

1. `sends_bearer_token_and_json`: the stub sees `Authorization: Bearer <token>` and a
   JSON body whose `sql` equals the input.
2. `resolves_name_to_uuid_once`: two `query` calls → one lookup request, two queries.
2a. `lookup_requires_exact_name`: a lookup for `app` answered with `app-dev` only →
   `E_BACKEND` naming `app`; answered with `app-dev` and `app` → the `app` UUID.
3. `unknown_database_is_e_backend`: empty lookup result → `E_BACKEND` naming the
   database name.
4. `status_401_and_403_are_distinct_e_backend`: different messages, both `E_BACKEND`;
   the 401 message mentions `database.d1.account_id`.
5. `unreachable_host_is_e_backend`: a closed port → `E_BACKEND` naming the host.
6. `token_is_never_printed`: for cases 3–5, neither `err.to_string()` nor
   `format!("{err:?}")` contains the token.
7. `cargo test` passes.

## Out of scope

Reading the token from the environment (T703), choosing an environment (`--env`, A26).
