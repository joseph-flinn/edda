//! Integration tests for real SIGINT delivery (T005): Ctrl-C exits 130 (Req 26)
//! and nothing else rides on SIGINT (Req 40). The `EDDA_TEST_BLOCK_MS` hook
//! (A24) opens a window in which the signal is guaranteed to arrive mid-run; every
//! case starts by removing that hook, so the parent environment cannot decide one.
//!
//! The signal is delivered with `kill -INT` so the suite gains no libc dev dependency.

mod common;

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::{assert_code, stderr_str};

const BLOCK_MS: &str = "EDDA_TEST_BLOCK_MS";
/// Long enough that the signal cannot race the block expiring.
const LONG_BLOCK: &str = "5000";

/// `edda <args>` in `cwd`, stdio piped, with the test-only block hook cleared.
fn edda(args: &[&str], cwd: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_edda"));
    cmd.current_dir(cwd)
        .args(args)
        .env_remove(BLOCK_MS)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

#[test]
fn sigint_exits_130() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let mut child = edda(&["version"], dir.path())
        .env(BLOCK_MS, LONG_BLOCK)
        .spawn()
        .expect("`edda version` failed to start");

    // The process has to be alive inside the block when the signal lands, else the
    // assertion would only prove that `edda version` finishes on its own.
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        child
            .try_wait()
            .expect("poll the blocked process")
            .is_none(),
        "`{BLOCK_MS}={LONG_BLOCK}` did not hold the process",
    );

    let pid = child.id().to_string();
    let sent = Command::new("kill")
        .args(["-INT", &pid])
        .status()
        .expect("`kill -INT` is available on Linux");
    assert!(sent.success(), "`kill -INT {pid}` failed");
    let signaled = Instant::now();

    let output: Output = child
        .wait_with_output()
        .expect("wait for the interrupted process");

    assert_eq!(
        output.status.code(),
        Some(130),
        "expected exit 130, but the process was killed by the signal or exited differently; stderr: {}",
        stderr_str(&output)
    );
    assert!(
        output.stdout.is_empty(),
        "an interrupted run wrote to stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        signaled.elapsed() < Duration::from_millis(4_000),
        "the process ran out its {LONG_BLOCK}ms block instead of reacting to SIGINT",
    );
}

#[test]
fn sigint_exits_130_five_times_in_a_row() {
    for round in 1..=5 {
        let dir = tempfile::tempdir().expect("create temp dir");
        let child = edda(&["version"], dir.path())
            .env(BLOCK_MS, LONG_BLOCK)
            .spawn()
            .expect("`edda version` failed to start");

        std::thread::sleep(Duration::from_millis(250));
        let pid = child.id().to_string();
        assert!(
            Command::new("kill")
                .args(["-INT", &pid])
                .status()
                .expect("`kill -INT` is available on Linux")
                .success(),
            "round {round}: `kill -INT {pid}` failed"
        );

        let output = child
            .wait_with_output()
            .expect("wait for the interrupted process");
        assert_eq!(
            output.status.code(),
            Some(130),
            "round {round} was not a clean exit 130; stderr: {}",
            stderr_str(&output)
        );
    }
}

#[test]
fn version_without_the_test_hook_exits_zero() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let output = edda(&["version"], dir.path())
        .output()
        .expect("`edda version` failed");
    assert_code(&output, 0);

    let json = edda(&["--json", "version"], dir.path())
        .output()
        .expect("`edda --json version` failed");
    assert_code(&json, 0);
    assert_eq!(
        common::stdout_json(&json)["ok"],
        serde_json::Value::Bool(true)
    );
}

#[test]
fn the_test_hook_alone_changes_nothing_but_the_timing() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let started = Instant::now();
    let output = edda(&["version"], dir.path())
        .env(BLOCK_MS, "300")
        .output()
        .expect("`edda version` failed");
    let elapsed = started.elapsed();

    assert_code(&output, 0);
    assert!(
        elapsed >= Duration::from_millis(300),
        "the block hook returned early after {elapsed:?}"
    );
}

#[test]
fn a_malformed_block_hook_is_reported_not_ignored() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let output = edda(&["version"], dir.path())
        .env(BLOCK_MS, "soon")
        .output()
        .expect("`edda version` failed");

    assert_code(&output, 1);
    assert!(
        stderr_str(&output).contains(BLOCK_MS),
        "the failure should name the hook"
    );
}
