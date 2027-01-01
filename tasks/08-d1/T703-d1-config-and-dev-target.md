# T703 — D1 config: API token env var and the dev environment

**Set:** 8 — D1
**Depends on:** T101, T003
**Spec:** Req 19, 30, 39; Tech Note 6
**Accepted defaults:** A26, A27
**Scope:** `src/config.rs`, `src/cli.rs`

## Goal

Resolve which D1 database a command talks to and where its token comes from, entirely
from `edda.yaml` and flags.

## Deliverables

- `database.d1.api_token_env` (optional key, serde default empty, runtime default
  `CLOUDFLARE_API_TOKEN` from `src/config.rs`). Optional so `edda: 1` files stay valid;
  no schema version bump. Written by `to_yaml_string` in Tech Note 6 key order.
- `--dev` flag on `apply` and `status` (A26).
- `Config::d1_target(dev: bool) -> Result<D1Target>` returning account id, database
  name and token env var name:
  - `dev == false` → `database_name`;
  - `dev == true` → `database_name + dev_suffix` (e.g. `app-dev`).
- Errors:
  - `--dev` with a backend other than `d1` → `E_CONFIG` naming `database.backend`.
  - `--dev` with an empty `dev_suffix` → `E_CONFIG` naming `database.d1.dev_suffix`.
  - Token env var unset or empty at connect time → `E_BACKEND` naming the variable
    (Req 39 — a backend rejection, not a config error).

## Acceptance criteria (deterministic)

1. Unit test `dev_target_appends_suffix`: `database_name: app`, `dev_suffix: "-dev"`,
   `dev = true` → `app-dev`; `dev = false` → `app`.
2. Unit test `dev_requires_d1_backend`: sqlite backend + `dev = true` → `E_CONFIG`,
   message contains `database.backend`.
3. Unit test `dev_requires_suffix`: `dev_suffix: ""` + `dev = true` → `E_CONFIG`,
   message contains `database.d1.dev_suffix`.
4. Unit test `token_env_defaults`: absent `api_token_env` → `CLOUDFLARE_API_TOKEN`;
   set → that name.
5. Unit test `existing_v1_file_still_loads`: the Tech Note 6 example without
   `api_token_env` loads unchanged.
6. `cargo run -- apply --help` and `status --help` list `--dev`; `create --dev` is a
   usage error (exit 2).
7. `tests/no_hardcoded_config.rs` still passes (no literal `CLOUDFLARE_API_TOKEN` or
   `-dev` outside `src/config.rs`).
8. `cargo test` passes.

## Out of scope

Opening the connection (T704).
