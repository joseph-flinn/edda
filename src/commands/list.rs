//! `edda list` — the local migration set across the three folders (Design 5; Req 21).
//!
//! `list` reads files and nothing else: it never resolves a backend and never opens a
//! connection (Design 5.c), so it reports the same project whether the database exists,
//! is empty, or is unreachable.

use crate::config::{CommandId, Context};
use crate::error::{Error, ErrorCode, Result};
use crate::migration::scan::{ALL_FOLDERS, Entry, Folder, Inventory};
use crate::output::{self, Printer, Table};

/// What an initialized project with no migration files prints (Design 5.b).
const NO_MIGRATIONS: &str = "no migrations found";

/// `edda list` — scans the folders and renders them as a table or as JSON (A21).
pub fn list(env: Option<&str>, json: bool) -> Result<()> {
    let cwd =
        std::env::current_dir().map_err(|source| Error::io("the working directory", source))?;
    let (config, root) = Context::for_command(CommandId::List, &cwd, env)?;
    let inventory = Inventory::scan(&root, &config).map_err(map_scan_error)?;

    Printer::stdout(json).result(&list_text(&inventory), output::list_json(&inventory));
    Ok(())
}

/// The table of Design 5.b, or the empty-project notice above its header.
fn list_text(inventory: &Inventory) -> String {
    let table = list_table(inventory);
    if table.is_empty() {
        return format!("{}\n{NO_MIGRATIONS}", table.render());
    }

    table.render()
}

/// Rows ordered by `(folder rank, index)`, which is [`ALL_FOLDERS`] order over the
/// already-sorted folders of the inventory.
fn list_table(inventory: &Inventory) -> Table {
    let mut table = Table::new(["FOLDER", "INDEX", "NAME", "KIND"]);
    for folder in ALL_FOLDERS {
        for entry in entries_of(inventory, folder) {
            table.push([
                folder.as_str(),
                &format!("{:04}", entry.name.index),
                entry.stored_name.as_str(),
                output::kind_label(entry.name.kind),
            ]);
        }
    }

    table
}

fn entries_of(inventory: &Inventory, folder: Folder) -> &[Entry] {
    match folder {
        Folder::Migrations => &inventory.migrations,
        Folder::TransitionMigrations => &inventory.transitions,
        Folder::FinalizationMigrations => &inventory.finalizations,
    }
}

/// Keeps a scan failure inside the surface of Design 5.c as read by A23: a layout that
/// does not exist is initialization (4), anything the folders hold that `edda` cannot
/// use is I/O (8), and no other code can escape `list`.
fn map_scan_error(error: Error) -> Error {
    match error.code {
        ErrorCode::E_NOT_INITIALIZED | ErrorCode::E_IO => error,
        _ => Error {
            code: ErrorCode::E_IO,
            ..error
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
    use serde_json::json;

    fn inventory(files: &[(&str, &str)]) -> Inventory {
        Inventory::for_tests(files)
    }

    #[test]
    fn empty_project_shows_the_header_and_a_notice() {
        let text = list_text(&Inventory::default());
        let lines: Vec<&str> = text.lines().collect();

        assert_eq!(lines[0], "FOLDER  INDEX  NAME  KIND");
        assert_eq!(lines.last(), Some(&NO_MIGRATIONS));
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn table_lists_folders_in_rank_order() {
        let text = list_text(&inventory(&[
            (FINALIZATION_FOLDER, "0003_finalize_0001_add_users.sql"),
            (TRANSITION_FOLDER, "0002_transition_0001_add_users.sql"),
            (MIGRATIONS_FOLDER, "0001_add_users.sql"),
            (MIGRATIONS_FOLDER, "0000_init_migrator.sql"),
        ]));

        let folders: Vec<&str> = data_columns(&text, 0);
        assert_eq!(
            folders,
            [
                "migrations",
                "migrations",
                "transition_migrations",
                "finalization_migrations"
            ]
        );
    }

    #[test]
    fn table_is_sorted_by_index_within_a_folder() {
        let text = list_text(&inventory(&[
            (MIGRATIONS_FOLDER, "0007_seventh.sql"),
            (MIGRATIONS_FOLDER, "0002_second.sql"),
            (MIGRATIONS_FOLDER, "0004_fourth.sql"),
        ]));

        let indexes: Vec<&str> = data_columns(&text, 1);
        assert_eq!(indexes, ["0002", "0004", "0007"]);
    }

    #[test]
    fn kind_names_the_name_grammar_and_not_the_folder() {
        let text = list_text(&inventory(&[(
            MIGRATIONS_FOLDER,
            "0003_finalize_0001_add_users.sql",
        )]));
        let rows: Vec<&str> = text.lines().skip(2).collect();

        assert_eq!(rows.len(), 1);
        assert!(rows[0].starts_with("migrations"), "{}", rows[0]);
        assert!(rows[0].ends_with("finalization"), "{}", rows[0]);
    }

    #[test]
    fn json_separates_the_three_folders_by_index() {
        let value = output::list_json(&inventory(&[
            (FINALIZATION_FOLDER, "0003_finalize_0001_add_users.sql"),
            (TRANSITION_FOLDER, "0002_transition_0001_add_users.sql"),
            (MIGRATIONS_FOLDER, "0001_add_users.sql"),
        ]));

        assert_eq!(
            value,
            json!({
                "ok": true,
                "migrations": [{"index": 1, "name": "0001_add_users.sql", "kind": "migration"}],
                "transitions": [{
                    "index": 2, "name": "0002_transition_0001_add_users.sql", "kind": "transition"
                }],
                "finalizations": [{
                    "index": 3, "name": "0003_finalize_0001_add_users.sql", "kind": "finalization"
                }],
            })
        );
    }

    #[test]
    fn empty_project_json_has_three_empty_arrays() {
        assert_eq!(
            output::list_json(&Inventory::default()),
            json!({"ok": true, "migrations": [], "transitions": [], "finalizations": []})
        );
    }

    #[test]
    fn scan_failures_are_only_initialization_or_io() {
        for code in [
            ErrorCode::E_NOT_INITIALIZED,
            ErrorCode::E_IO,
            ErrorCode::E_USAGE,
            ErrorCode::E_CONFIG,
            ErrorCode::E_DRIFT,
            ErrorCode::E_BACKEND,
            ErrorCode::E_ERROR,
        ] {
            let mapped = map_scan_error(Error::new(code, "boom"));
            let expected = if matches!(code, ErrorCode::E_NOT_INITIALIZED | ErrorCode::E_IO) {
                code
            } else {
                ErrorCode::E_IO
            };

            assert_eq!(mapped.code, expected, "{code:?} mapped wrongly");
            assert_eq!(mapped.message, "boom", "{code:?} lost its message");
        }
    }

    /// One column of the data rows of a rendered table.
    fn data_columns(text: &str, column: usize) -> Vec<&str> {
        text.lines()
            .skip(2)
            .map(|line| {
                line.split_whitespace()
                    .nth(column)
                    .unwrap_or_else(|| panic!("column {column} of `{line}`"))
            })
            .collect()
    }
}
