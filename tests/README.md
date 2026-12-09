# Integration tests

Each file here is its own test binary and drives the compiled `edda` binary against a
throwaway project directory, so they assert the observable contract - exit codes, stdout
and stderr streams, files on disk and rows in the database - rather than internal
functions. Shared fixtures live in `tests/common/mod.rs`: `Project::new()` builds an
initialized project in a `TempDir`, `Project::with_config()` writes given `edda.yaml`
contents, `edda()` runs a command and captures it, and `table_rows()`/`assert_code()`/
`stdout_json()` read back the database and the exit status. `cargo test` runs everything;
`cargo test --test cmd_apply` runs one file, and `cargo test --test e2e_sqlite` runs the
end-to-end SQLite scenarios, which are a separate cargo target of their own so `src/**`
can `panic = abort` for the interrupt tests without killing the assertion harness.

The exit-code matrix (`tests/exit_code_matrix.rs`, named `req_NN_*` per Spec
requirement) is the regression net for the error contract: every code `edda` can return
is asserted together with its stream discipline and the shape of `--json`, in both
modes. Run it alone with `cargo test --test exit_code_matrix`, a single requirement with
`cargo test --test exit_code_matrix req_12`, and the two static gates - no hardcoded
config (`tests/no_hardcoded_config.rs`) and no hardcoded database path
(`tests/db_path_single_source.rs`) - with `cargo test --test no_hardcoded_config
--test db_path_single_source`.

Test-only environment hooks (`EDDA_TEST_FAIL_AFTER`, `EDDA_TEST_BLOCK_MS`) and the
per-scenario details are documented in `docs/testing.md`. They are compiled into the
binary on purpose: they let a test make the real binary fail at a chosen step - after the
YAML is written, mid-apply, or while it blocks for a signal - instead of faking the
failure in-process. Nothing outside `cargo test` should set them.
