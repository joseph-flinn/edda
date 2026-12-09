//! Integration tests for the `edda` CLI surface (T003): `version`, `--help` and
//! usage errors. Every case runs in an empty temp dir, so a command that read
//! `edda.yaml` or created migration folders would be caught (Req 29, criterion 10).

use assert_cmd::Command;
use serde_json::Value;

/// Empty temp dir that commands run in, checking on drop that nothing was written.
struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("create temp dir");
        assert!(
            std::fs::read_dir(dir.path())
                .expect("read temp dir")
                .next()
                .is_none(),
            "the sandbox must start empty"
        );
        Self { dir }
    }

    fn edda(&self) -> Command {
        let mut cmd =
            Command::cargo_bin("edda").expect("edda binary is built for integration tests");
        cmd.current_dir(self.dir.path());
        cmd
    }

    /// Runs `args` and returns the exit code without asserting anything about it.
    fn code(&self, args: &[&str]) -> i32 {
        let output = self
            .edda()
            .args(args)
            .output()
            .unwrap_or_else(|err| panic!("`edda {}` failed to start: {err}", args.join(" ")));
        output
            .status
            .code()
            .unwrap_or_else(|| panic!("`edda {}` was killed by a signal", args.join(" ")))
    }

    fn assert_untouched(&self) {
        let path = self.dir.path();
        for name in [
            "edda.yaml",
            "migrations",
            "transition_migrations",
            "finalization_migrations",
        ] {
            assert!(
                !path.join(name).exists(),
                "`edda` created `{}`; usage, help and version never touch config (Req 29)",
                path.join(name).display()
            );
        }
        assert!(
            std::fs::read_dir(path)
                .expect("read temp dir")
                .next()
                .is_none(),
            "`edda` wrote to the working directory"
        );
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        self.assert_untouched();
    }
}

/// Criterion 1: `edda version` prints `edda <semver>` and exits 0.
#[test]
fn version_prints_the_binary_version() {
    let sandbox = Sandbox::new();

    sandbox
        .edda()
        .arg("version")
        .assert()
        .success()
        .code(0)
        .stdout(predicates::str::is_match(r"^edda [0-9]+\.[0-9]+\.[0-9]+").expect("semver regex"))
        .stdout(format!("edda {}\n", env!("CARGO_PKG_VERSION")))
        .stderr("");
}

/// Criterion 1b: `edda version --json` prints exactly the A21 object (A21).
#[test]
fn version_json_is_the_a21_object() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .edda()
        .args(["version", "--json"])
        .output()
        .expect("`edda version --json` to run");
    let stdout = String::from_utf8(output.stdout.clone()).expect("utf-8 stdout");

    assert_eq!(output.status.code(), Some(0), "stdout: {stdout:?}");
    assert!(output.stderr.is_empty(), "stderr: {:?}", output.stderr);

    let payload: Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|err| panic!("stdout is not JSON ({err}): {stdout:?}"));
    let expected = serde_json::json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") });

    assert_eq!(payload, expected);
    let object = payload.as_object().expect("a JSON object");
    assert_eq!(
        object.keys().collect::<Vec<_>>(),
        vec!["ok", "version"],
        "exactly the `ok` and `version` keys"
    );
    assert_eq!(
        stdout.trim(),
        serde_json::to_string(&expected).expect("serialize expected")
    );
    assert_eq!(
        stdout.lines().count(),
        1,
        "one JSON object and nothing else"
    );
}

/// A21 puts `--json` on every subcommand, so it also works before the subcommand.
#[test]
fn json_before_the_subcommand_prints_the_same_object() {
    let sandbox = Sandbox::new();

    sandbox
        .edda()
        .args(["--json", "version"])
        .assert()
        .success()
        .stdout(format!(
            "{{\"ok\":true,\"version\":\"{}\"}}\n",
            env!("CARGO_PKG_VERSION")
        ));
}

/// Criterion 2: `edda --help` exits 0 and names every subcommand.
#[test]
fn help_lists_every_subcommand() {
    let sandbox = Sandbox::new();

    for subcommand in [
        "init", "create", "apply", "finalize", "list", "status", "version",
    ] {
        sandbox
            .edda()
            .arg("--help")
            .assert()
            .success()
            .code(0)
            .stdout(predicates::str::contains(subcommand));
    }

    sandbox
        .edda()
        .arg("--help")
        .assert()
        .stdout(predicates::str::contains("--json"));
}

/// Criterion 3: `edda` with no args is a usage error.
#[test]
fn no_args_exits_2() {
    let sandbox = Sandbox::new();

    sandbox
        .edda()
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicates::str::contains("Usage: edda"));
}

/// Criterion 4: an unknown command is a usage error.
#[test]
fn unknown_command_exits_2() {
    let sandbox = Sandbox::new();

    sandbox
        .edda()
        .arg("bogus")
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicates::str::contains("bogus"));
}

/// Criterion 5: an unknown flag is a usage error.
#[test]
fn unknown_flag_exits_2() {
    let sandbox = Sandbox::new();

    sandbox
        .edda()
        .args(["apply", "--bogus-flag"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicates::str::contains("--bogus-flag"));
}

/// Criterion 6: `finalize` requires its `<ID>`.
#[test]
fn missing_required_argument_exits_2() {
    let sandbox = Sandbox::new();

    sandbox
        .edda()
        .arg("finalize")
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicates::str::contains("ID"));

    // With an ID the parser is satisfied, so usage checking stops and the next check
    // in A20's order (config, exit 3) is what remains in an empty project.
    sandbox
        .edda()
        .args(["finalize", "0007"])
        .assert()
        .code(3)
        .stdout("");
}

/// Criterion 7: `-d` accepts only the supported backends.
#[test]
fn invalid_backend_value_exits_2() {
    let sandbox = Sandbox::new();

    sandbox
        .edda()
        .args(["create", "-d", "mysql"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicates::str::contains("mysql"))
        .stderr(predicates::str::contains("sqlite"));

    for backend in ["sqlite", "postgres", "d1"] {
        let code = sandbox.code(&["create", "-d", backend, "add_users"]);
        assert_ne!(
            code, 2,
            "`-d {backend}` is valid, so it must not be a usage error"
        );
    }
}

/// Criterion 8: `-t` without `-f` is a usage error, decided before config.
#[test]
fn transition_migration_without_finalization_exits_2() {
    let sandbox = Sandbox::new();

    for args in [
        vec!["create", "-t"],
        vec!["create", "--include-transition-migration"],
        vec!["create", "add_orders", "-t", "--no-transaction"],
    ] {
        sandbox
            .edda()
            .args(&args)
            .assert()
            .code(2)
            .stdout("")
            .stderr(predicates::str::contains("include-finalization-migration"));
    }

    for args in [
        vec!["create", "-f", "-t", "add_orders"],
        vec!["create", "-t", "-f", "add_orders"],
    ] {
        let code = sandbox.code(&args);
        assert_ne!(code, 2, "`edda {}` pairs -t with -f", args.join(" "));
    }
}

/// Criterion 9: help exits 0 at the top level and for every subcommand.
#[test]
fn help_exits_zero_everywhere() {
    let sandbox = Sandbox::new();

    for args in [
        vec!["--help"],
        vec!["-h"],
        vec!["init", "--help"],
        vec!["create", "--help"],
        vec!["apply", "--help"],
        vec!["apply", "-h"],
        vec!["finalize", "--help"],
        vec!["list", "--help"],
        vec!["status", "--help"],
        vec!["version", "--help"],
    ] {
        sandbox
            .edda()
            .args(&args)
            .assert()
            .success()
            .code(0)
            .stderr("")
            .stdout(
                predicates::str::is_match(r"(?s)Usage:.*--json").expect("option summary regex"),
            );
    }
}

/// A21: `--json` is accepted by every subcommand, and accepting it never means
/// config was read.
#[test]
fn json_is_accepted_by_every_subcommand() {
    let sandbox = Sandbox::new();

    for args in [
        vec!["version", "--json"],
        vec!["create", "--json", "add_users"],
        vec!["apply", "--json"],
        vec!["finalize", "1", "--json"],
        vec!["list", "--json"],
        vec!["status", "--json"],
    ] {
        let code = sandbox.code(&args);
        assert_ne!(code, 2, "`edda {}` must accept --json", args.join(" "));
    }
}

/// Criterion 10: none of the criteria 1-9 scenarios (version, help and usage errors)
/// exits 3, and none writes `edda.yaml` or a migrations folder. Commands that require
/// configuration exit 3 by design (Req 30, A20) and are covered in
/// `tests/config_matrix.rs`, so they are not listed here.
#[test]
fn no_scenario_reads_config_or_writes_files() {
    let sandbox = Sandbox::new();

    for args in [
        vec!["version"],
        vec!["version", "--json"],
        vec!["--help"],
        vec!["-h"],
        vec!["apply", "--help"],
        vec![],
        vec!["bogus"],
        vec!["apply", "--bogus-flag"],
        vec!["finalize"],
        vec!["create", "-d", "mysql"],
        vec!["create", "-t"],
    ] {
        let code = sandbox.code(&args);
        assert_ne!(
            code,
            3,
            "`edda {}` exited 3, so it read config",
            args.join(" ")
        );
    }

    sandbox.assert_untouched();
}

/// Req 29 again, at the two arguments clap cannot judge: a missing `create` name and a
/// `finalize` ID that is not an index are usage errors, decided before `edda.yaml` exists.
#[test]
fn argument_level_usage_errors_exit_two_without_a_config() {
    let sandbox = Sandbox::new();

    for args in [
        vec!["create"],
        vec!["--json", "create"],
        vec!["finalize", "seven"],
        vec!["finalize", "99999"],
    ] {
        assert_eq!(
            sandbox.code(&args),
            2,
            "`edda {}` is a usage error with no config present",
            args.join(" ")
        );
    }

    sandbox.assert_untouched();
}
