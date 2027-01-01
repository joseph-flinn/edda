//! The `e2e_sqlite` target's own scenario (T600): `init` -> `create` -> `apply` ->
//! `status`, driven through the real binary and asserted against the real database file.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use super::{Greenfield, Timer, assert_rows, edda_command, step};
use crate::common::{assert_code, stdout_json};

const MIGRATION_NAME: &str = "smoke_change";

/// The shortest lifecycle that touches every part of the seam, run once end to end.
fn lifecycle() -> Greenfield {
    step(1, "`edda init` and the Design 1.f deploy step");
    let project = Greenfield::new();
    assert!(
        project.project().sqlite_path().is_file(),
        "the deploy step must create the database at `database.sqlite.path`"
    );

    step(
        2,
        "`edda create` with a transition and a finalization migration",
    );
    assert_code(&project.create(MIGRATION_NAME, &["-f", "-t"]), 0);

    step(3, "`edda apply`");
    assert_code(&project.apply(&[]), 0);

    step(4, "`edda status`");
    assert_code(&project.status(&[]), 0);

    project
}

#[test]
fn init_create_apply_status_round_trip() {
    let _timer = Timer::start("init_create_apply_status_round_trip");
    let project = lifecycle();

    assert_rows(
        project.project(),
        &[
            ("0000_init_migrator.sql", false, false),
            ("0001_smoke_change.sql", false, false),
            ("0002_transition_0001_smoke_change.sql", true, false),
        ],
    );

    let status = stdout_json(&project.status(&["--json"]));
    assert_eq!(status["applied"], 3, "`status --json` counts every row");
    for queued in ["migrations", "transitions", "drift"] {
        assert_eq!(
            status[queued]
                .as_array()
                .expect("array in `status --json`")
                .len(),
            0,
            "`status --json` reports nothing {queued}"
        );
    }
}

#[test]
fn lifecycle_completes_in_under_two_seconds() {
    let timer = Timer::start("lifecycle_completes_in_under_two_seconds");
    lifecycle();

    // The budget covers the scenario itself, not cargo: every step runs the real binary.
    let elapsed = timer.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "lifecycle took {:.3}s, over the 2s budget",
        elapsed.as_secs_f64()
    );
}

#[test]
fn drives_the_binary_built_from_this_workspace() {
    let _timer = Timer::start("drives_the_binary_built_from_this_workspace");
    let bin = Path::new(env!("CARGO_BIN_EXE_edda"));
    assert!(
        bin.is_absolute() && bin.is_file(),
        "`{}` is not a built binary of this workspace",
        bin.display()
    );

    let version = Command::new(bin)
        .arg("version")
        .output()
        .expect("`edda version` failed to start");
    assert_code(&version, 0);
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        format!("edda {}", env!("CARGO_PKG_VERSION")),
        "the driven binary is not the crate this suite was compiled from"
    );

    // A stale `edda` on `PATH` must stay unreachable: the harness only ever runs the
    // absolute artifact path cargo exported.
    let decoy = tempfile::tempdir().expect("decoy dir");
    let stale = decoy.path().join("edda");
    std::fs::write(&stale, "#!/bin/sh\necho stale decoy\nexit 99\n").expect("write decoy");
    std::fs::set_permissions(&stale, std::fs::Permissions::from_mode(0o755))
        .expect("make the decoy executable");
    let via_path = edda_command()
        .arg("version")
        .env("PATH", decoy.path())
        .output()
        .expect("`edda version` failed to start");
    assert_code(&via_path, 0);
    let stdout = String::from_utf8_lossy(&via_path.stdout);
    assert!(
        stdout.contains(env!("CARGO_PKG_VERSION")) && !stdout.contains("stale decoy"),
        "a `PATH` lookup drove the run; stdout: {stdout}"
    );

    // The artifact must not predate the sources it was compiled from.
    let built = bin
        .metadata()
        .expect("stat the binary")
        .modified()
        .expect("binary mtime");
    let (newest, newest_path) = newest_mtime(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    assert!(
        built >= newest,
        "`{}` predates `{}`: the suite would drive a stale build",
        bin.display(),
        newest_path.display()
    );
}

/// Newest modification time under `dir`, with the file it belongs to.
fn newest_mtime(dir: &Path) -> (SystemTime, PathBuf) {
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).expect("read the source tree") {
            let path = entry.expect("source dir entry").path();
            let metadata = path.metadata().expect("stat a source entry");
            if metadata.is_dir() {
                dirs.push(path);
                continue;
            }
            let modified = metadata.modified().expect("source mtime");
            if newest.as_ref().is_none_or(|(best, _)| modified > *best) {
                newest = Some((modified, path));
            }
        }
    }
    newest.expect("the crate has sources")
}
