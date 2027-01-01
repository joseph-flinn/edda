//! Human and JSON rendering of command results (Design 5.a, 5.b).
//!
//! Rendering is kept apart from I/O: every helper here returns the bytes a command
//! prints instead of writing them, and [`Printer`] is the only thing that decides where
//! those bytes go — the result on stdout, every log and diagnostic on stderr, and under
//! `--json` exactly one JSON document on stdout (Req 41, Design 5.a, Design 6.a).
//!
//! A failing document is `{"ok":false,"error":{…}}`, and Req 41 lets it carry the
//! command's own keys beside those two, so a machine consumer still sees the report of a
//! run that refused to continue ([`error_envelope`]).

use std::cell::RefCell;
use std::fmt::Display;
use std::io::Write;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::db::MigrationRow;
use crate::error::Error;
use crate::migration::name::{Kind, MigrationName};
use crate::migration::scan::{Entry, Inventory};
use crate::plan::{Plan, Planned};

/// Columns are separated by two spaces and padded to the widest cell of the column.
const COLUMN_GAP: &str = "  ";

/// The indent of a [`section`] item under its heading.
const ITEM_INDENT: &str = "  ";

/// A fixed-width ASCII table: header row, `-` rule, then the rows (Design 5.b).
#[derive(Debug, Clone, Default)]
pub struct Table {
    header: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl Table {
    pub fn new(header: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Table {
            header: header.into_iter().map(Into::into).collect(),
            rows: Vec::new(),
        }
    }

    /// Appends one row, so a caller can build a table from any iterator of cells.
    pub fn push(&mut self, row: impl IntoIterator<Item = impl Into<String>>) -> &mut Self {
        self.rows.push(row.into_iter().map(Into::into).collect());
        self
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Header, `-` rule and rows, padded to the widest cell per column. The last cell
    /// of a line is never padded, so no line has trailing whitespace.
    pub fn render(&self) -> String {
        let widths = self.widths();
        let mut lines = vec![line(&self.header, &widths), rule(&widths)];
        lines.extend(self.rows.iter().map(|row| line(row, &widths)));
        lines.join("\n")
    }

    fn widths(&self) -> Vec<usize> {
        let columns = self
            .header
            .len()
            .max(self.rows.iter().map(Vec::len).max().unwrap_or(0));
        (0..columns)
            .map(|column| {
                std::iter::once(&self.header)
                    .chain(self.rows.iter())
                    .filter_map(|row| row.get(column))
                    .map(|cell| cell.chars().count())
                    .max()
                    .unwrap_or_default()
            })
            .collect()
    }
}

/// Aligns one row: every cell but the last is padded to its column width.
fn line(cells: &[String], widths: &[usize]) -> String {
    cells
        .iter()
        .enumerate()
        .map(|(column, cell)| {
            let last = column + 1 == cells.len();
            let pad = if last {
                0
            } else {
                widths[column].saturating_sub(cell.chars().count())
            };
            format!("{cell}{}", " ".repeat(pad))
        })
        .collect::<Vec<_>>()
        .join(COLUMN_GAP)
}

fn rule(widths: &[usize]) -> String {
    widths
        .iter()
        .map(|width| "-".repeat(*width))
        .collect::<Vec<_>>()
        .join(COLUMN_GAP)
}

/// One line naming a file a run touched: `<verb> <path>` (Design 1, 3.c, 4.e). Every
/// command that reports files spells them this way, relative to the project root.
pub fn file_line(verb: &str, path: impl Display) -> String {
    format!("{verb} {path}")
}

/// One [`file_line`] per touched file, in the order the run touched them.
pub fn file_lines(verb: &str, paths: &[impl Display]) -> Vec<String> {
    paths.iter().map(|path| file_line(verb, path)).collect()
}

/// The stable spelling of a [`Kind`] in list output (Design 5.a).
pub fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Migrator => "migrator",
        Kind::Migration => "migration",
        Kind::Transition => "transition",
        Kind::Finalization => "finalization",
    }
}

/// One entry as `{"index": N, "name": stored_name, "kind": kind}` (Design 5.a).
///
/// `name` is the [`Entry::stored_name`] a migrations table would hold, so a local file
/// and the row that recorded it are spelled the same way.
pub fn entry_json(entry: &Entry) -> Value {
    json!({
        "index": entry.name.index,
        "name": entry.stored_name,
        "kind": kind_label(entry.name.kind),
    })
}

/// A folder's entries as JSON, in inventory order (`index` ascending).
pub fn entries_json(entries: &[Entry]) -> Vec<Value> {
    entries.iter().map(entry_json).collect()
}

/// The three local folders as one JSON object (Design 5.a, plus the `ok` every command's
/// success object carries so one envelope parses everywhere - T501 criterion 5).
pub fn list_json(inventory: &Inventory) -> Value {
    json!({
        "ok": true,
        "migrations": entries_json(&inventory.migrations),
        "transitions": entries_json(&inventory.transitions),
        "finalizations": entries_json(&inventory.finalizations),
    })
}

/// One heading and the items below it, each indented (Design 6.b). The heading is
/// printed even when there are no items, so an empty part of a report is visible.
pub fn section(heading: &str, items: &[String]) -> String {
    std::iter::once(heading.to_string())
        .chain(items.iter().map(|item| format!("{ITEM_INDENT}{item}")))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Queued plan items as `[{"index", "name", "kind"}]`, the shape [`entry_json`] gives a
/// local file. `kind` follows the row `apply` logs, so a plain migration that lives in
/// `migrations/` and a finalization moved there both read as `migration`.
pub fn planned_json(items: &[Planned]) -> Vec<Value> {
    items
        .iter()
        .map(|item| named_json(item.index, &item.name, item.is_transition))
        .collect()
}

/// Applied rows with no local file (Design 6.b) in the same shape as [`planned_json`].
///
/// The row name is the only source of an index, so a hand-edited table can hold a name
/// the grammar does not accept; its `index` is then `null` rather than a guess.
pub fn drift_json(rows: &[MigrationRow]) -> Vec<Value> {
    rows.iter()
        .map(|row| {
            let index = MigrationName::parse(&row.name)
                .ok()
                .map(|name| name.index);
            json!({
                "index": index,
                "name": row.name,
                "kind": kind_of(row.is_transition),
            })
        })
        .collect()
}

/// The name column of a dry run: the longer of its two labels, plus one [`COLUMN_GAP`].
const PLANNED_COLUMN: usize = "planned transition".len() + 1;

/// One planned file (Design 2.g), marked `[no-transaction]` when it carries the directive
/// and so will run statement by statement (Req 43).
pub fn planned_line(planned: &Planned) -> String {
    let label = if planned.is_transition {
        "planned transition"
    } else {
        "planned migration"
    };
    let marker = if planned.no_transaction {
        " [no-transaction]"
    } else {
        ""
    };

    format!(
        "{:<PLANNED_COLUMN$}{COLUMN_GAP}{}{marker}",
        label, planned.name
    )
}

/// Both renderings of `apply --dry-run`: the closing line of the plan and the A7 object,
/// `planned_line` being how each queued file reads above it.
pub fn dry_run_summary(plan: &Plan) -> (String, Value) {
    let human = if plan.is_empty() {
        "nothing to apply".to_string()
    } else {
        format!(
            "dry run: {} migration(s), {} transition(s)",
            plan.migrations.len(),
            plan.run_transitions.len()
        )
    };

    (
        human,
        json!({
            "ok": true,
            "dry_run": true,
            "migrations": dry_run_entries(&plan.migrations),
            "transitions": dry_run_entries(&plan.run_transitions),
        }),
    )
}

/// One planned file in the A7 shape: its name and how it will run, in run order.
fn dry_run_entries(items: &[Planned]) -> Vec<Value> {
    items
        .iter()
        .map(|item| json!({"name": item.name, "no_transaction": item.no_transaction}))
        .collect()
}

fn named_json(index: u16, name: &str, is_transition: bool) -> Value {
    json!({"index": index, "name": name, "kind": kind_of(is_transition)})
}

fn kind_of(is_transition: bool) -> &'static str {
    kind_label(if is_transition {
        Kind::Transition
    } else {
        Kind::Migration
    })
}

/// The stdout object of a failed `--json` run: [`Error::to_json`] plus the keys of the
/// payload the error carries, merged in beside `ok` and `error`.
///
/// Req 41 pins `ok` and `error`, so a payload key that collides with one of them is
/// dropped rather than replacing it, as is a payload that is not an object.
///
/// ```
/// use edda::error::{ErrorCode, Error};
/// use edda::output::error_envelope;
/// use serde_json::json;
///
/// let drift = Error::new(ErrorCode::E_DRIFT, "drift: 0004_dropped")
///     .with_payload(json!({"drift": [{"name": "0004_dropped"}], "ok": true}));
/// let envelope = error_envelope(&drift);
/// assert_eq!(envelope["ok"], json!(false), "the envelope keeps its own `ok`");
/// assert_eq!(envelope["error"]["code"], json!("E_DRIFT"));
/// assert_eq!(envelope["drift"][0]["name"], json!("0004_dropped"));
///
/// let plain = error_envelope(&Error::new(ErrorCode::E_IO, "unreadable"));
/// assert_eq!(plain.as_object().expect("object").len(), 2);
/// ```
pub fn error_envelope(error: &Error) -> Value {
    let mut envelope = error.to_json();
    let Some(Value::Object(payload)) = &error.payload else {
        return envelope;
    };
    if let Some(fields) = envelope.as_object_mut() {
        for (key, value) in payload {
            fields.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    envelope
}

/// The single place a run decides where its bytes go (Req 41, Design 5.a, Design 6.a):
/// the result on stdout, logs and diagnostics on stderr, and under `--json` one JSON
/// document on stdout and nothing human.
///
/// The writers sit behind a [`RefCell`] so every method takes `&self`: a command builds
/// one printer and passes it down the call chain without threading `&mut`.
pub struct Printer {
    json: bool,
    out: RefCell<Box<dyn Write>>,
    err: RefCell<Box<dyn Write>>,
}

impl Printer {
    /// The printer of a real run, writing to the process streams.
    pub fn stdout(json: bool) -> Printer {
        Printer {
            json,
            out: RefCell::new(Box::new(std::io::stdout())),
            err: RefCell::new(Box::new(std::io::stderr())),
        }
    }

    /// A printer wired to two buffers, so stream discipline is assertable without a
    /// child process: the returned handles hold what would have reached stdout and
    /// stderr respectively.
    pub fn for_tests(json: bool) -> (Printer, Arc<Mutex<String>>, Arc<Mutex<String>>) {
        let (out, err) = (Shared::default(), Shared::default());
        let printer = Printer {
            json,
            out: RefCell::new(Box::new(out.clone())),
            err: RefCell::new(Box::new(err.clone())),
        };

        (printer, out.0, err.0)
    }

    pub fn is_json(&self) -> bool {
        self.json
    }

    /// The result of a run: `human` on stdout, or [`Printer::document`] under `--json`.
    pub fn result(&self, human: &str, value: Value) {
        if self.json {
            self.document(&value);
        } else {
            self.write(&self.out, human);
        }
    }

    /// The run's one JSON document on stdout, and nothing at all in text mode.
    pub fn document(&self, value: &Value) {
        if self.json {
            self.write(&self.out, &value.to_string());
        }
    }

    /// A human-only line on stdout, such as the progress of a run: a `--json` run owes
    /// the stream exactly one document, so these are dropped there.
    pub fn human(&self, text: impl Display) {
        if !self.json {
            self.write(&self.out, &text.to_string());
        }
    }

    /// A diagnostic: always stderr, so a `--json` run keeps stdout for its object.
    pub fn log(&self, message: impl Display) {
        self.write(&self.err, &message.to_string());
    }

    /// [`Printer::log`] with the `warning: ` the spec'd lines carry.
    pub fn warn(&self, message: impl Display) {
        self.log(format_args!("warning: {message}"));
    }

    /// A failed run: `--json` gets [`error_envelope`] as its only stdout document, and
    /// both modes get the message and hint as stderr diagnostics. Stdout never carries
    /// the human rendering.
    pub fn error(&self, error: &Error) {
        if self.json {
            self.document(&error_envelope(error));
        }

        self.log(&error.message);
        if let Some(hint) = &error.hint {
            self.log(format_args!("hint: {hint}"));
        }
    }

    /// One line, flushed so a diagnostic written later cannot overtake it.
    fn write(&self, sink: &RefCell<Box<dyn Write>>, text: &str) {
        let mut sink = sink.borrow_mut();
        let _ = sink
            .write_all(text.as_bytes())
            .and_then(|()| sink.write_all(b"\n"))
            .and_then(|()| sink.flush());
    }
}

/// A `String` a [`Printer`] can write to while a test keeps a handle on it.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<String>>);

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("printer buffer")
            .push_str(&String::from_utf8_lossy(buf));

        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use crate::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};
    use crate::error::ErrorCode;

    fn buffer(handle: &Arc<Mutex<String>>) -> String {
        std::mem::take(&mut *handle.lock().expect("printer buffer"))
    }

    #[test]
    fn human_mode_writes_to_stdout_only() {
        let (printer, out, err) = Printer::for_tests(false);
        printer.result(
            "applied 2 migration(s)",
            json!({"ok": true, "applied": ["0001_a"]}),
        );

        assert_eq!(buffer(&out), "applied 2 migration(s)\n");
        assert_eq!(buffer(&err), "");

        let (printer, out, err) = Printer::for_tests(false);
        printer.result("pending migrations:\n  0001_add_users", json!({"ok": true}));
        assert_eq!(
            buffer(&out),
            "pending migrations:\n  0001_add_users\n",
            "the human text is passed through byte for byte"
        );
        assert_eq!(buffer(&err), "");
    }

    #[test]
    fn json_mode_writes_single_line_json() {
        let (printer, out, err) = Printer::for_tests(true);
        printer.result(
            "never printed: applied 2 migration(s)",
            json!({"ok": true, "applied": ["0001_a", "0002_b"]}),
        );

        let stdout = buffer(&out);
        assert_eq!(stdout.lines().count(), 1, "stdout: {stdout}");
        assert!(stdout.ends_with('\n'), "stdout: {stdout}");
        let value: Value = serde_json::from_str(&stdout).expect("one json document");
        assert_eq!(value["applied"][1], "0002_b");
        assert!(!stdout.contains("never printed"), "stdout: {stdout}");
        assert_eq!(buffer(&err), "");
    }

    #[test]
    fn json_mode_logs_go_to_stderr() {
        let (printer, out, err) = Printer::for_tests(true);
        printer.log("resolving the config");
        printer.warn("migrations folder holds a standalone migration");

        assert_eq!(buffer(&out), "");
        assert_eq!(
            buffer(&err),
            "resolving the config\nwarning: migrations folder holds a standalone migration\n"
        );
    }

    #[test]
    fn error_json_envelope() {
        let (printer, out, err) = Printer::for_tests(true);
        printer.error(&Error::with_hint(
            ErrorCode::E_DRIFT,
            "0007_add_orders.sql is missing locally",
            "restore the missing file, or remove its row",
        ));

        let stdout = buffer(&out);
        assert_eq!(stdout.lines().count(), 1, "stdout: {stdout}");
        let value: Value = serde_json::from_str(&stdout).expect("error envelope");
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"]["code"], "E_DRIFT");
        assert!(!stdout.contains("Error:"), "stdout: {stdout}");

        let stderr = buffer(&err);
        assert!(
            stderr.contains("0007_add_orders.sql is missing locally"),
            "stderr: {stderr}"
        );
        assert!(
            stderr.contains("hint: restore the missing file, or remove its row"),
            "stderr: {stderr}"
        );
    }

    #[test]
    fn error_envelope_merges_the_payload_beside_ok_and_error() {
        let error = Error::new(ErrorCode::E_DRIFT, "drift: 0004_dropped")
            .with_payload(json!({"drift": [{"name": "0004_dropped"}], "applied": 1}));
        assert_eq!(
            error_envelope(&error),
            json!({
                "ok": false,
                "error": {"code": "E_DRIFT", "message": "drift: 0004_dropped"},
                "drift": [{"name": "0004_dropped"}],
                "applied": 1,
            })
        );
    }
    #[test]
    fn a_payload_never_replaces_ok_or_error() {
        let error = Error::new(ErrorCode::E_DRIFT, "drift: 0004_dropped")
            .with_payload(json!({"ok": true, "error": "not the envelope", "drift": []}));
        let envelope = error_envelope(&error);
        assert_eq!(envelope["ok"], false, "{envelope}");
        assert_eq!(
            envelope["error"],
            json!({"code": "E_DRIFT", "message": "drift: 0004_dropped"}),
            "{envelope}"
        );
        assert_eq!(envelope["drift"], json!([]));
    }
    #[test]
    fn a_payload_that_is_not_an_object_is_ignored() {
        for payload in [
            json!(null),
            json!(["0004_dropped"]),
            json!("drift"),
            json!(7),
        ] {
            let error = Error::new(ErrorCode::E_IO, "unreadable").with_payload(payload.clone());
            assert_eq!(
                error_envelope(&error),
                Error::new(ErrorCode::E_IO, "unreadable").to_json(),
                "payload {payload} leaked into the envelope"
            );
        }
    }
    #[test]
    fn a_printed_failure_carries_the_payload_in_its_one_object() {
        let drift = || {
            Error::new(ErrorCode::E_DRIFT, "drift: 0004_dropped")
                .with_payload(json!({"drift": [{"name": "0004_dropped"}]}))
        };
        let (printer, out, err) = Printer::for_tests(true);
        printer.error(&drift());
        let stdout = buffer(&out);
        assert_eq!(stdout.lines().count(), 1, "stdout: {stdout}");
        let value: Value = serde_json::from_str(&stdout).expect("one object");
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"]["code"], "E_DRIFT");
        assert_eq!(value["drift"][0]["name"], "0004_dropped");
        // The payload is stdout only; the diagnostics stay the message and hint.
        assert_eq!(buffer(&err), "drift: 0004_dropped\n");
        let (printer, out, err) = Printer::for_tests(false);
        printer.error(&drift());
        assert_eq!(buffer(&out), "", "the human report prints no object");
        assert_eq!(buffer(&err), "drift: 0004_dropped\n");
    }
    #[test]
    fn error_text_mode_writes_stderr_only() {
        let (printer, out, err) = Printer::for_tests(false);
        printer.error(&Error::new(
            ErrorCode::E_IO,
            "could not read or write `migrations`",
        ));

        assert_eq!(buffer(&out), "");
        assert_eq!(buffer(&err), "could not read or write `migrations`\n");

        let (printer, out, err) = Printer::for_tests(false);
        printer.error(&Error::with_hint(
            ErrorCode::E_NOT_INITIALIZED,
            "no migrations table",
            "edda init",
        ));
        assert_eq!(buffer(&out), "");
        assert_eq!(
            buffer(&err),
            "no migrations table\nhint: edda init\n",
            "a hint is a diagnostic, not a result"
        );
    }

    #[test]
    fn a_json_run_prints_no_progress_and_a_text_run_no_document() {
        let (printer, out, err) = Printer::for_tests(true);
        printer.human("applied 0001_add_users");
        printer.document(&json!({"ok": true}));
        assert_eq!(buffer(&out), "{\"ok\":true}\n");
        assert_eq!(buffer(&err), "");

        let (printer, out, _) = Printer::for_tests(false);
        printer.human("applied 0001_add_users");
        printer.document(&json!({"ok": true}));
        assert_eq!(buffer(&out), "applied 0001_add_users\n");
    }

    fn table() -> Table {
        let mut table = Table::new(["NAME", "INDEX"]);
        table.push(["0000_init_migrator", "0000"]);
        table.push(["0001_add_users", "0001"]);
        table
    }

    #[test]
    fn render_pads_to_the_widest_cell_under_a_dash_rule() {
        assert_eq!(
            table().render(),
            "NAME                INDEX\n\
             ------------------  -----\n\
             0000_init_migrator  0000\n\
             0001_add_users      0001"
        );
    }

    #[test]
    fn render_leaves_no_trailing_whitespace() {
        for line in table().render().lines() {
            assert_eq!(line, line.trim_end(), "trailing whitespace in `{line}`");
        }
    }

    #[test]
    fn render_of_no_rows_is_header_and_rule_only() {
        let empty = Table::new(["FOLDER", "INDEX"]);
        assert!(empty.is_empty());
        assert_eq!(empty.render().lines().count(), 2);
    }

    #[test]
    fn kind_labels_are_stable() {
        assert_eq!(kind_label(Kind::Migrator), "migrator");
        assert_eq!(kind_label(Kind::Migration), "migration");
        assert_eq!(kind_label(Kind::Transition), "transition");
        assert_eq!(kind_label(Kind::Finalization), "finalization");
    }

    #[test]
    fn entry_json_has_exactly_the_spec_keys() {
        let inventory = Inventory::for_tests(&[(MIGRATIONS_FOLDER, "0001_add_users.sql")]);
        assert_eq!(
            entries_json(&inventory.migrations),
            vec![json!({"index": 1, "name": "0001_add_users.sql", "kind": "migration"})]
        );
    }

    #[test]
    fn list_json_keys_each_folder_by_its_own_name() {
        let inventory = Inventory::for_tests(&[
            (MIGRATIONS_FOLDER, "0001_add_users.sql"),
            (TRANSITION_FOLDER, "0002_transition_0001_add_users.sql"),
            (FINALIZATION_FOLDER, "0003_finalize_0001_add_users.sql"),
        ]);

        assert_eq!(
            list_json(&inventory),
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
    fn list_json_of_an_empty_inventory_has_three_empty_arrays() {
        assert_eq!(
            list_json(&Inventory::default()),
            json!({"ok": true, "migrations": [], "transitions": [], "finalizations": []})
        );
    }

    #[test]
    fn section_prints_its_heading_even_with_no_items() {
        assert_eq!(section("pending migrations:", &[]), "pending migrations:");
        assert_eq!(
            section(
                "drift (applied but missing locally):",
                &["0004_dropped".to_string(), "0005_gone".to_string()]
            ),
            "drift (applied but missing locally):\n  0004_dropped\n  0005_gone"
        );
    }

    #[test]
    fn planned_json_marks_only_a_transition_as_one() {
        assert_eq!(
            planned_json(&[
                planned(2, "0002_backfill", false),
                planned(3, "0003_transition_0002_backfill", true),
            ]),
            vec![
                json!({"index": 2, "name": "0002_backfill", "kind": "migration"}),
                json!({
                    "index": 3,
                    "name": "0003_transition_0002_backfill",
                    "kind": "transition"
                }),
            ]
        );
    }

    #[test]
    fn file_lines_name_each_touched_path_with_one_verb() {
        assert_eq!(
            file_line("created", "migrations/0001_a.sql"),
            "created migrations/0001_a.sql"
        );
        assert_eq!(
            file_lines(
                "finalized",
                &[
                    "migrations/0002_transition_0001_a.sql".to_string(),
                    "migrations/0003_finalize_0001_a.sql".to_string(),
                ]
            ),
            vec![
                "finalized migrations/0002_transition_0001_a.sql",
                "finalized migrations/0003_finalize_0001_a.sql",
            ]
        );
        assert_eq!(
            file_lines("created", &[] as &[String]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn planned_lines_share_one_name_column() {
        let transition = planned_with("0002_transition_0001_add_users", 2, true, false);

        assert_eq!(
            planned_line(&planned_with("0001_add_users", 1, false, false)),
            "planned migration    0001_add_users"
        );
        assert_eq!(
            planned_line(&transition),
            "planned transition   0002_transition_0001_add_users"
        );
        assert_eq!(
            planned_line(&planned_with("0003_backfill", 3, false, true)),
            "planned migration    0003_backfill [no-transaction]"
        );
    }

    #[test]
    fn dry_run_summary_reports_both_kinds_in_one_object() {
        let plan = Plan {
            migrations: vec![planned_with("0001_add_users", 1, false, false)],
            run_transitions: vec![planned_with(
                "0002_transition_0001_add_users",
                2,
                true,
                true,
            )],
            ..Plan::default()
        };

        let (human, value) = dry_run_summary(&plan);
        assert_eq!(human, "dry run: 1 migration(s), 1 transition(s)");
        assert_eq!(value["ok"], true);
        assert_eq!(value["dry_run"], true);
        assert_eq!(
            value["migrations"],
            json!([{"name": "0001_add_users", "no_transaction": false}])
        );
        assert_eq!(
            value["transitions"],
            json!([{"name": "0002_transition_0001_add_users", "no_transaction": true}])
        );

        let (empty, _) = dry_run_summary(&Plan::default());
        assert_eq!(empty, "nothing to apply");
    }

    fn planned_with(name: &str, index: u16, is_transition: bool, no_transaction: bool) -> Planned {
        Planned {
            name: name.to_string(),
            path: PathBuf::from(name),
            index,
            is_transition,
            no_transaction,
        }
    }

    #[test]
    fn drift_json_indexes_a_file_name_and_leaves_an_unknown_name_null() {
        assert_eq!(
            drift_json(&[
                MigrationRow::new("0004_dropped.sql", false, false),
                MigrationRow::new("hand_written", true, true),
            ]),
            vec![
                json!({"index": 4, "name": "0004_dropped.sql", "kind": "migration"}),
                json!({"index": null, "name": "hand_written", "kind": "transition"}),
            ]
        );
    }

    fn planned(index: u16, name: &str, is_transition: bool) -> Planned {
        Planned {
            name: name.to_string(),
            path: PathBuf::from(name),
            index,
            is_transition,
            no_transaction: false,
        }
    }
}
