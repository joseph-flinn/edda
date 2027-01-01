//! `edda apply` interrupt handling (T408; Req 40).
//!
//! `EDDA_TEST_BLOCK_MS` (T005, A24) holds the process before dispatch, giving a
//! deterministic window to deliver a real SIGINT: the run must leave 130 and log
//! nothing that did not run to completion.

mod common;

use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::{Folder, Project, assert_code, edda, stderr_str};
use rusqlite::Connection;

const MIGRATOR: &str = "migrations/0000_init_migrator.sql";
const MIGRATOR_ROW: &str = "0000_init_migrator.sql";
const TABLE: &str = "edda_migrations";
const BLOCK_MS: &str = "EDDA_TEST_BLOCK_MS";
/// Long enough that the signal cannot race the block expiring.
const LONG_BLOCK: &str = "5000";

mod apply_failure {
    use super::*;

    /// Criterion 8 (Req 40): SIGINT on an apply with one pending migration exits 130,
    /// writes no row for the interrupted migration, and announces no `applied` line —
    /// while the row already in the table survives.
    #[test]
    fn sigint_exits_130_without_logging() {
        let project = initialised();
        project.write_migration(
            Folder::Migrations,
            "0001_good.sql",
            "CREATE TABLE good (id INTEGER);",
        );

        let mut child = Command::new(env!("CARGO_BIN_EXE_edda"))
            .current_dir(project.path())
            .args(["apply"])
            .env_remove(BLOCK_MS)
            .env(BLOCK_MS, LONG_BLOCK)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("`edda apply` failed to start");

        // The process has to be alive inside the block when the signal lands, else the
        // assertion would only prove that `edda apply` finishes on its own.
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
            "expected exit 130; stderr: {}",
            stderr_str(&output)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stdout.contains("applied 0001"),
            "an interrupted run announces nothing: {stdout}"
        );
        assert_eq!(
            project.table_rows(),
            vec![row(MIGRATOR_ROW)],
            "the interrupted migration left no row, and the committed row survived"
        );
        assert!(
            signaled.elapsed() < Duration::from_millis(4_000),
            "the process ran out its {LONG_BLOCK}ms block instead of reacting to SIGINT",
        );
    }
}

/// An initialized project whose database holds the migrations table and the committed
/// `0000_init_migrator` row (as in `cmd_apply_base.rs`).
fn initialised() -> Project {
    let project = Project::new();
    assert_code(&edda(project.path(), &["init"]), 0);
    let path = project.path().join(MIGRATOR);
    let sql = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("read `{}`: {err}", path.display()));
    let conn = Connection::open(project.sqlite_path()).expect("open dev.db");
    conn.execute_batch(&sql)
        .expect("run 0000_init_migrator.sql");
    conn.execute(
        &format!(
            "INSERT INTO {TABLE} (name, is_transition, in_transition_state) \
             VALUES (?1, FALSE, FALSE)"
        ),
        rusqlite::params![MIGRATOR_ROW],
    )
    .expect("log the migrator row");
    project
}

fn row(name: &str) -> (String, String, String) {
    (name.to_string(), "false".to_string(), "false".to_string())
}
