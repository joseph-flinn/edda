# T703 — D1 config: API token env var and environments

**Set:** 8 — D1
**Depends on:** T101, T003
**Spec:** Req 19, 30, 39; Tech Note 6
**Accepted defaults:** A26, A27
**Scope:** `src/config.rs`

## Goal

Resolve which D1 database a command talks to and where its token comes from, entirely
from the selected config file. Environments are not D1-specific: the global `--env
<ENV>` flag (A26, already implemented) reads `<ENV>.edda.yaml`, so a dev database is
just a `dev.edda.yaml` with its own `database_name`.

## Deliverables

- `database.d1.api_token_env` (optional key, serde default empty, runtime default
  `CLOUDFLARE_API_TOKEN` from `src/config.rs`). Optional so `edda: 1` files stay valid;
  no schema version bump. Written by `to_yaml_string` in Tech Note 6 key order.
- `Config::d1_target() -> Result<D1Target>` returning account id, database name and
  token env var name.
- Errors:
  - Token env var unset or empty at connect time → `E_BACKEND` naming the variable
    (Req 39 — a backend rejection, not a config error).

## Acceptance criteria (deterministic)

1. Unit test `d1_target_reads_the_selected_file`: `prod.edda.yaml` with `database_name:
   app` and `dev.edda.yaml` with `database_name: app-dev` → `--env prod` targets `app`,
   `--env dev` targets `app-dev`.
2. Unit test `token_env_defaults`: absent `api_token_env` → `CLOUDFLARE_API_TOKEN`;
   set → that name.
3. Unit test `existing_v1_file_still_loads`: the Tech Note 6 example without
   `api_token_env` loads unchanged.
4. `tests/no_hardcoded_config.rs` still passes (no literal `CLOUDFLARE_API_TOKEN`
   outside `src/config.rs`).
5. `cargo test` passes.

## Out of scope

Opening the connection (T704).
