//! Filesystem only: a finalize migration earns its row from the `apply` that runs it. A
//! run that cannot finish both moves leaves both files where they started.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

use crate::cli::FinalizeArgs;
use crate::config::{CommandId, Config, Context};
use crate::error::{Error, ErrorCode, Result};
use crate::migration::id;
use crate::migration::name::{Kind, MigrationName};
use crate::migration::scan::{Entry, Folder, Inventory};
use crate::output::{self, Printer};

/// Test-only (A24): the move after which `finalize` stops, so the undo is reachable
/// without an unwritable disk.
const FAIL_AFTER: &str = "EDDA_TEST_FAIL_AFTER";

#[derive(Clone, Copy)]
enum Step {
    FirstMove,
    SecondMove,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Step::FirstMove => "first-move",
            Step::SecondMove => "second-move",
        }
    }

    fn fail_if_requested(self) -> Result<()> {
        if std::env::var(FAIL_AFTER).is_ok_and(|step| step == self.name()) {
            return Err(Error::new(
                ErrorCode::E_IO,
                format!(
                    "`{FAIL_AFTER}={}` asked `finalize` to stop here",
                    self.name()
                ),
            ));
        }

        Ok(())
    }
}

struct Outcome {
    base: u16,
    moved: Vec<PathBuf>,
    /// Only the finalization file was there; no transition is required to move with it.
    transition_missing: bool,
}

impl Outcome {
    fn nothing(base: u16) -> Outcome {
        Outcome {
            base,
            moved: Vec::new(),
            transition_missing: false,
        }
    }

    fn lines(&self) -> Vec<String> {
        if self.moved.is_empty() {
            return vec![format!("nothing to finalize for {}", self.base)];
        }

        self.moved
            .iter()
            .map(|path| output::file_line("finalized", path.display()))
            .collect()
    }

    fn note(&self) -> Option<String> {
        self.transition_missing.then(|| {
            format!(
                "note: no transition migration for {}, so only the finalization moved",
                self.base
            )
        })
    }
}

pub fn finalize(args: &FinalizeArgs, env: Option<&str>, json: bool) -> Result<()> {
    let cwd =
        std::env::current_dir().map_err(|source| Error::io("the working directory", source))?;
    let base = base_index(&args.id)?;
    let outcome = run(base, &cwd, env)?;
    let printer = Printer::stdout(json);

    let note = outcome.note();
    let mut human = outcome.lines();
    if let Some(note) = &note {
        human.push(note.clone());
    }
    printer.result(
        &human.join("\n"),
        json!({"ok": true,
               "base": base,
               "finalized": outcome.moved.iter().map(|path| path.display().to_string()).collect::<Vec<_>>()}),
    );
    if printer.is_json()
        && let Some(note) = &note
    {
        printer.log(note);
    }

    Ok(())
}

fn run(base: u16, cwd: &Path, env: Option<&str>) -> Result<Outcome> {
    let (config, root) = Context::for_command(CommandId::Finalize, cwd, env)?;
    let inventory = Inventory::scan(&root, &config)?;

    match decide(&inventory, base) {
        Decision::Nothing => Ok(Outcome::nothing(base)),
        Decision::MissingFinalization { transition } => {
            Err(missing_finalization(&config, &root, &transition))
        }
        Decision::Move {
            transition,
            finalization,
        } => {
            // Allocated before the first rename: an exhausted index space is exit 6 with both
            // files still in their folders.
            let next = id::allocate(&inventory)?;

            let migrations = config.migrations_dir(&root);

            Plan {
                base,
                root,
                migrations,
                transition,
                finalization,
            }
            .commit(next)
        }
    }
}

/// Found by base index, not by file name: a file's own index is `next_id`'s business.
enum Decision {
    Nothing,
    MissingFinalization {
        transition: Entry,
    },
    Move {
        transition: Option<Entry>,
        finalization: Entry,
    },
}

fn decide(inventory: &Inventory, base: u16) -> Decision {
    let transition = inventory
        .transitions
        .iter()
        .find(|entry| entry.name.base_index == Some(base))
        .cloned();
    let Some(finalization) = inventory
        .finalizations
        .iter()
        .find(|entry| entry.name.base_index == Some(base))
        .cloned()
    else {
        return match transition {
            Some(transition) => Decision::MissingFinalization { transition },
            None => Decision::Nothing,
        };
    };

    Decision::Move {
        transition,
        finalization,
    }
}

/// Exit 1 until a dedicated code exists.
fn missing_finalization(config: &Config, root: &Path, transition: &Entry) -> Error {
    Error::with_hint(
        ErrorCode::E_ERROR,
        format!(
            "transition `{}` has no finalization migration: expected `{}` in `{}`",
            relative(root, &transition.path).display(),
            expected_finalization_name(transition),
            relative(root, &Folder::FinalizationMigrations.dir(config, root)).display()
        ),
        "write the finalization migration, or remove the transition migration",
    )
}

/// Spelled `NNNN` because the index comes from `next_id` only at move time (A14).
fn expected_finalization_name(transition: &Entry) -> String {
    format!(
        "NNNN_finalize_{:04}_{}.sql",
        transition.name.base_index.unwrap_or_default(),
        transition.name.slug
    )
}

struct Plan {
    base: u16,
    root: PathBuf,
    migrations: PathBuf,
    transition: Option<Entry>,
    finalization: Entry,
}

impl Plan {
    /// The finalization is renamed; the transition keeps its name.
    fn moves(&self, next: u16) -> Vec<(PathBuf, PathBuf)> {
        let renamed = MigrationName {
            index: next,
            kind: Kind::Finalization,
            base_index: Some(self.base),
            slug: self.finalization.name.slug.clone(),
        };
        let mut moves = vec![(
            self.finalization.path.clone(),
            self.migrations.join(renamed.file_name()),
        )];

        if let Some(transition) = &self.transition {
            moves.push((
                transition.path.clone(),
                self.migrations
                    .join(transition.path.file_name().unwrap_or_default()),
            ));
        }

        moves
    }

    fn commit(&self, next: u16) -> Result<Outcome> {
        let staging = Staging::new(&self.root)?;
        let mut undo = Undo::default();

        match self.execute(&staging, next, &mut undo) {
            Ok(moved) => Ok(Outcome {
                base: self.base,
                moved,
                transition_missing: self.transition.is_none(),
            }),
            Err(error) => {
                undo.rollback();
                Err(error)
            }
        }
    }

    fn execute(&self, staging: &Staging, next: u16, undo: &mut Undo) -> Result<Vec<PathBuf>> {
        let mut moved = Vec::new();

        for (from, to) in self.moves(next) {
            staging.relocate(&self.root, &from, &to, undo)?;
            moved.push(relative(&self.root, &to));

            let step = if moved.len() == 1 {
                Step::FirstMove
            } else {
                Step::SecondMove
            };
            step.fail_if_requested()?;
        }

        Ok(moved)
    }
}

/// A run that dies halfway leaves the file in a folder nobody scans, never in two
/// places or none.
struct Staging {
    dir: PathBuf,
}

impl Staging {
    fn new(root: &Path) -> Result<Staging> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = root.join(format!(".edda-finalize-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).map_err(|source| Error::io(root.display(), source))?;

        Ok(Staging { dir })
    }

    fn relocate(&self, root: &Path, from: &Path, to: &Path, undo: &mut Undo) -> Result<()> {
        if to.symlink_metadata().is_ok() {
            return Err(Error::new(
                ErrorCode::E_IO,
                format!(
                    "`{}` already exists and `edda finalize` never overwrites a file",
                    relative(root, to).display()
                ),
            ));
        }

        let staged = self.dir.join(to.file_name().unwrap_or_default());
        std::fs::rename(from, &staged).map_err(|source| Error::io(from.display(), source))?;
        std::fs::rename(&staged, to).map_err(|source| {
            // The staged file holds the original bytes, so it goes home here and the undo list
            // describes only the moves that landed.
            let _ = std::fs::rename(&staged, from);
            Error::io(to.display(), source)
        })?;
        undo.moved(to.to_path_buf(), from.to_path_buf());

        Ok(())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `(where the file is now, where it belongs)`; rollback walks it backwards.
#[derive(Default)]
struct Undo {
    moves: Vec<(PathBuf, PathBuf)>,
}

impl Undo {
    fn moved(&mut self, destination: PathBuf, original: PathBuf) {
        self.moves.push((destination, original));
    }

    fn rollback(&mut self) {
        for (here, original) in self.moves.drain(..).rev() {
            let _ = std::fs::rename(here, original);
        }
    }
}

/// `1` and `0001` both mean index 1 (A12).
pub(crate) fn base_index(raw: &str) -> Result<u16> {
    match raw.trim().parse::<u16>() {
        Ok(index) if index <= id::MAX_ID => Ok(index),
        _ => Err(Error::with_hint(
            ErrorCode::E_USAGE,
            format!(
                "invalid migration index `{raw}`: expected an index from 0000 to {}",
                id::MAX_ID
            ),
            "edda finalize <id>, e.g. `edda finalize 1`",
        )),
    }
}

fn relative(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root).unwrap_or(path).to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};

    const ADD_USERS: &str = "0001_add_users.sql";
    const TRANSITION: &str = "0002_transition_0001_add_users.sql";
    const FINALIZATION: &str = "0003_finalize_0001_add_users.sql";

    fn inventory(files: &[(&str, &str)]) -> Inventory {
        Inventory::for_tests(files)
    }

    fn entry(folder: &str, file_name: &str) -> Entry {
        let inv = inventory(&[(folder, file_name)]);
        inv.counted_iter()
            .chain(&inv.finalizations)
            .next()
            .cloned()
            .expect("fixture entry")
    }

    fn plan(transition: Option<&str>) -> Plan {
        Plan {
            base: 1,
            root: PathBuf::from("/project"),
            migrations: PathBuf::from("/project/migrations"),
            transition: transition.map(|name| entry(TRANSITION_FOLDER, name)),
            finalization: entry(FINALIZATION_FOLDER, FINALIZATION),
        }
    }

    #[test]
    fn base_index_accepts_both_spellings_of_an_index() {
        assert_eq!(base_index("1").expect("1"), 1);
        assert_eq!(base_index("0001").expect("0001"), 1);
        assert_eq!(base_index(" 7 ").expect("padded"), 7);
        assert_eq!(base_index("9999").expect("top of the space"), 9999);
    }

    #[test]
    fn base_index_rejects_what_is_not_an_index() {
        for raw in ["", "seven", "1.0", "10000", "-1"] {
            let error = base_index(raw).expect_err("`{raw}` is not an index");
            assert_eq!(error.code, ErrorCode::E_USAGE, "`{raw}`: {error}");
        }
    }

    #[test]
    fn decide_reports_nothing_when_no_file_names_the_base() {
        let inv = inventory(&[
            (MIGRATIONS_FOLDER, ADD_USERS),
            (TRANSITION_FOLDER, "0006_transition_0005_other.sql"),
            (FINALIZATION_FOLDER, "0007_finalize_0005_other.sql"),
        ]);

        assert!(matches!(decide(&inv, 1), Decision::Nothing));
    }

    #[test]
    fn decide_sees_a_transition_without_its_finalization() {
        let inv = inventory(&[
            (MIGRATIONS_FOLDER, ADD_USERS),
            (TRANSITION_FOLDER, TRANSITION),
        ]);

        let Decision::MissingFinalization { transition } = decide(&inv, 1) else {
            panic!("a transition alone is missing its finalization");
        };
        assert_eq!(transition.name.file_name(), TRANSITION);
    }

    #[test]
    fn decide_pairs_a_finalization_with_its_transition() {
        let inv = inventory(&[
            (MIGRATIONS_FOLDER, ADD_USERS),
            (TRANSITION_FOLDER, TRANSITION),
            (FINALIZATION_FOLDER, FINALIZATION),
        ]);

        let Decision::Move {
            transition,
            finalization,
        } = decide(&inv, 1)
        else {
            panic!("both files are a move");
        };
        assert_eq!(transition.expect("transition").name.index, 2);
        assert_eq!(finalization.name.base_index, Some(1));
    }

    #[test]
    fn decide_moves_a_finalization_that_has_no_transition() {
        let inv = inventory(&[
            (MIGRATIONS_FOLDER, ADD_USERS),
            (FINALIZATION_FOLDER, FINALIZATION),
        ]);

        let Decision::Move {
            transition,
            finalization,
        } = decide(&inv, 1)
        else {
            panic!("a finalization does not require a transition");
        };
        assert!(transition.is_none());
        assert_eq!(finalization.name.file_name(), FINALIZATION);
    }

    #[test]
    fn the_missing_finalization_error_names_both_files() {
        let error = missing_finalization(
            &Config::default_for_dir(Path::new("/project")),
            Path::new("/project"),
            &entry(TRANSITION_FOLDER, TRANSITION),
        );

        assert_eq!(error.code, ErrorCode::E_ERROR);
        assert!(
            error.message.contains("finalize_0001_add_users"),
            "{}",
            error.message
        );
        assert!(error.message.contains(TRANSITION), "{}", error.message);
    }

    #[test]
    fn only_the_finalization_is_renamed_with_next_id() {
        let moves = plan(Some(TRANSITION)).moves(3);
        let names: Vec<Vec<String>> = moves
            .iter()
            .map(|(from, to)| {
                vec![
                    from.file_name().unwrap().to_string_lossy().into_owned(),
                    to.file_name().unwrap().to_string_lossy().into_owned(),
                ]
            })
            .collect();

        assert_eq!(
            names,
            [
                vec![FINALIZATION, "0003_finalize_0001_add_users.sql"],
                vec![TRANSITION, TRANSITION],
            ],
            "the finalization moves first and is the only rename"
        );
    }

    #[test]
    fn a_finalization_only_run_moves_one_file() {
        let moves = plan(None).moves(7);

        assert_eq!(moves.len(), 1);
        assert_eq!(
            moves[0].1.file_name().unwrap().to_string_lossy(),
            "0007_finalize_0001_add_users.sql"
        );
    }

    #[test]
    fn nothing_to_finalize_is_reported_as_a_plain_exit() {
        let outcome = Outcome::nothing(7);

        assert_eq!(outcome.lines(), ["nothing to finalize for 7"]);
        assert!(outcome.note().is_none());
    }

    #[test]
    fn a_finalization_only_run_notes_the_missing_transition() {
        let outcome = Outcome {
            base: 1,
            moved: vec![PathBuf::from("migrations/0003_finalize_0001_add_users.sql")],
            transition_missing: true,
        };

        assert_eq!(
            outcome.lines(),
            ["finalized migrations/0003_finalize_0001_add_users.sql"]
        );
        assert!(
            outcome.note().expect("note").contains("no transition"),
            "{:?}",
            outcome.note()
        );
    }

    #[test]
    fn the_test_hook_is_inert_when_unset() {
        assert!(std::env::var(FAIL_AFTER).is_err(), "test isolation");
        assert!(Step::FirstMove.fail_if_requested().is_ok());
        assert!(Step::SecondMove.fail_if_requested().is_ok());
    }

    #[test]
    fn the_test_hook_names_each_move() {
        assert_eq!(Step::FirstMove.name(), "first-move");
        assert_eq!(Step::SecondMove.name(), "second-move");
    }
}
