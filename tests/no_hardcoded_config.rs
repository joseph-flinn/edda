//! Each default configuration value is spelled once, in `src/config.rs`, so `edda.yaml`
//! is the only place a project can disagree with it. Only what the production
//! build compiles is checked: comments and `#[cfg(test)]` items are exempt.
//!
//! For `.sql` literals only default-path shapes count (a separator, a `DEFAULT_*`/`*_PATH`/
//! `*_DIR` item, or an argument to a path-building call): the file-name grammar is naming,
//! not a configurable path, and matching every `.sql` would bury the defaults in noise.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Also allowed in `db/ddl.rs`, which builds SQL around a table name it is handed.
const TABLE_NAME: &str = "edda_migrations";
const TABLE_ALLOWED: [&str; 2] = ["config.rs", "db/ddl.rs"];
const CONFIG_ONLY: [&str; 6] = [
    "dev.db",
    "transition_migrations",
    "finalization_migrations",
    "CLOUDFLARE_API_TOKEN",
    "api.cloudflare.com",
    "d1_migrations",
];
const SQL_PATH_ALLOWED: [&str; 2] = ["config.rs", "template.rs"];
const PATH_CALLS: [&str; 11] = [
    ".join",
    "Path::new",
    "PathBuf::from",
    ".with_extension",
    "File::open",
    "File::create",
    "OpenOptions::new",
    "fs::read",
    "fs::write",
    "fs::read_dir",
    ".canonicalize",
];
const DEFAULT_ITEM_MARKERS: [&str; 3] = ["DEFAULT", "PATH", "DIR"];

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Violation {
    clause: &'static str,
    file: String,
    line: usize,
    literal: String,
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: {}:{}: {:?}",
            self.clause, self.file, self.line, self.literal
        )
    }
}

fn report(violations: &[Violation]) -> String {
    violations
        .iter()
        .map(Violation::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn source_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)
            .unwrap_or_else(|err| panic!("read `{}`: {err}", dir.display()))
            .map(|entry| entry.expect("read dir entry").path())
        {
            if entry.is_dir() {
                stack.push(entry);
            } else if entry.extension().is_some_and(|ext| ext == "rs") {
                files.push(entry);
            }
        }
    }
    files.sort();
    files
}

fn check_tree(root: &Path) -> Vec<Violation> {
    let mut violations = Vec::new();
    for path in source_files(root) {
        let rel = path
            .strip_prefix(root)
            .expect("file under the scanned root")
            .to_string_lossy()
            .replace('\\', "/");
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("read `{}`: {err}", path.display()));
        let shown = format!("src/{rel}");
        for found in production_literals(&text) {
            let offending =
                found.literal.contains(TABLE_NAME) && !TABLE_ALLOWED.contains(&rel.as_str());
            let config_only = !rel.eq("config.rs")
                && CONFIG_ONLY
                    .iter()
                    .any(|needle| found.literal.contains(needle));
            let sql_path = is_default_sql_path(&found) && !SQL_PATH_ALLOWED.contains(&rel.as_str());
            for (clause, is_violation) in [
                ("default migrations table name", offending),
                ("default configuration value", config_only),
                ("default .sql path", sql_path),
            ] {
                if is_violation {
                    violations.push(Violation {
                        clause,
                        file: shown.clone(),
                        line: found.line,
                        literal: found.literal.clone(),
                    });
                }
            }
        }
    }
    violations.sort();
    violations
}

fn is_default_sql_path(found: &Found) -> bool {
    if !found.literal.ends_with(".sql") {
        return false;
    }
    found.literal.contains('/')
        || found
            .item
            .as_deref()
            .is_some_and(|item| DEFAULT_ITEM_MARKERS.iter().any(|m| item.contains(m)))
        || found
            .call
            .as_deref()
            .is_some_and(|call| PATH_CALLS.iter().any(|p| call.ends_with(p)))
}

struct Found {
    line: usize,
    literal: String,
    item: Option<String>,
    call: Option<String>,
}

fn production_literals(src: &str) -> Vec<Found> {
    let chars: Vec<char> = src.chars().collect();
    let mut found = Vec::new();
    let mut i = 0;
    let mut line = 1;
    let mut depth: usize = 0;
    let mut test_body: Option<usize> = None;
    let mut test_pending = false;
    let mut item: Option<String> = None;
    let mut name_next = false;
    let mut call: Option<String> = None;
    let mut expr = String::new();

    while i < chars.len() {
        let c = chars[i];
        match c {
            '\n' => {
                line += 1;
                i += 1;
                expr.clear();
                continue;
            }
            '/' if chars.get(i + 1) == Some(&'/') => {
                i += 2;
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                i += 2;
                let mut nesting = 1;
                while i < chars.len() && nesting > 0 {
                    if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                        nesting += 1;
                        i += 2;
                    } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                        nesting -= 1;
                        i += 2;
                    } else {
                        if chars[i] == '\n' {
                            line += 1;
                        }
                        i += 1;
                    }
                }
                expr.clear();
                continue;
            }
            '#' if chars.get(i + 1) == Some(&'[') => {
                let start = i + 2;
                let (end, attr_line) = read_brackets(&chars, start, line);
                if names_test_cfg(&chars[start..end.saturating_sub(1).min(chars.len())]) {
                    test_pending = true;
                }
                line = attr_line;
                i = end;
                expr.clear();
                continue;
            }
            '{' => {
                depth += 1;
                if test_pending {
                    test_body = Some(depth);
                    test_pending = false;
                }
                item = None;
                i += 1;
                expr.clear();
                continue;
            }
            '}' => {
                if test_body == Some(depth) {
                    test_body = None;
                }
                depth = depth.saturating_sub(1);
                item = None;
                i += 1;
                expr.clear();
                continue;
            }
            ';' => {
                test_pending = false;
                item = None;
                i += 1;
                expr.clear();
                continue;
            }
            _ if c == '"' || (c == 'r' && matches!(chars.get(i + 1), Some('"') | Some('#'))) => {
                let (body, body_line, next) = read_string(&chars, i, line);
                if test_body.is_none() {
                    found.push(Found {
                        line,
                        literal: body,
                        item: item.clone(),
                        call: call.clone(),
                    });
                }
                line = body_line;
                i = next;
                expr.clear();
                continue;
            }
            _ if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                if test_body.is_none() {
                    if name_next {
                        item = Some(word.clone());
                        name_next = false;
                    } else if word == "const" || word == "static" {
                        name_next = true;
                    }
                }
                expr = match expr.as_str() {
                    "" => word.clone(),
                    prev => format!("{prev}{word}"),
                };
                continue;
            }
            '.' => {
                expr.push('.');
                i += 1;
                continue;
            }
            ':' => {
                if chars.get(i + 1) == Some(&':') {
                    expr.push_str("::");
                    i += 2;
                } else {
                    expr.clear();
                    i += 1;
                }
                continue;
            }
            '(' => {
                call = (!expr.is_empty()).then(|| expr.clone());
                i += 1;
                expr.clear();
                continue;
            }
            _ => {
                i += 1;
                expr.clear();
                continue;
            }
        }
    }
    found
}

fn read_brackets(chars: &[char], from: usize, line: usize) -> (usize, usize) {
    let (mut i, mut nesting, mut line) = (from, 1usize, line);
    while i < chars.len() && nesting > 0 {
        match chars[i] {
            '[' => nesting += 1,
            ']' => nesting -= 1,
            '\n' => line += 1,
            '"' => {
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    (i, line)
}

fn read_string(chars: &[char], from: usize, line: usize) -> (String, usize, usize) {
    let mut hashes = 0usize;
    let mut open = from;
    if chars[from] == 'r' {
        open += 1;
        while chars.get(open) == Some(&'#') {
            hashes += 1;
            open += 1;
        }
    }
    let start = open + 1;
    let (mut i, mut end_line) = (start, line);
    while i < chars.len() {
        if chars[i] == '\n' {
            if hashes == 0 {
                break;
            }
            end_line += 1;
        } else if chars[i] == '\\' && hashes == 0 {
            i += 1;
        } else if chars[i] == '"' {
            let mut tail = 1;
            while tail <= hashes && chars.get(i + tail) == Some(&'#') {
                tail += 1;
            }
            if tail > hashes {
                return (chars[start..i].iter().collect(), end_line, i + 1 + hashes);
            }
        }
        i += 1;
    }
    (
        chars[start..i.min(chars.len())].iter().collect(),
        end_line,
        i,
    )
}

/// `#[cfg(not(test))]` items ship, and `#[cfg_attr(test, …)]` decorates shipped code.
fn names_test_cfg(attr: &[char]) -> bool {
    let text: String = attr.iter().filter(|c| !c.is_whitespace()).collect();
    text.starts_with("cfg(")
        && text.ends_with(')')
        && !text.contains("not(test")
        && text.contains("test")
}

#[test]
fn no_default_configuration_value_lives_outside_src_config_rs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let violations = check_tree(&root);
    assert!(
        violations.is_empty(),
        "{} Req 19 violation(s):\n{}",
        violations.len(),
        report(&violations)
    );
}

/// The negative control: planted defaults are reported by `file:line`, and no exempt
/// line is.
#[test]
fn gate_reports_every_planted_default() {
    let tree = tempfile::tempdir().expect("temp tree");
    let src = tree.path();
    let configs = r#"
pub const MIGRATIONS_FOLDER: &str = "migrations";
pub const TRANSITION_FOLDER: &str = "transition_migrations";
pub const FINALIZATION_FOLDER: &str = "finalization_migrations";
const DEFAULT_MIGRATION_TABLE: &str = "edda_migrations";
const DEFAULT_SQLITE_PATH: &str = "./dev.db";
"#;
    let ddl = r#"
pub fn create_table_sql(table: &str) -> String {
    format!("CREATE TABLE IF NOT EXISTS {table} (name TEXT);")
}
#[cfg(test)]
mod tests {
    #[test]
    fn seeds_the_default_table() {
        assert!(create_table_sql("edda_migrations").contains("edda_migrations"));
    }
}
"#;
    let planted = r#"
use std::path::Path;
/// A doc comment that says `edda_migrations` and `dev.db` and `seed.sql` is exempt.
/* edda_migrations in a block comment is exempt too. */
fn helper() -> String {
    let grammar = format!("{}_init_migrator.sql", 0);
    let other = "0001_add_users.sql";
    grammar + other
}
#[cfg(test)]
mod tests {
    const IN_A_TEST: &str = "edda_migrations";
}
const CONTROL: &str = "edda_migrations";
const PLANTED_DEFAULT_SEED: &str = "seed.sql";
fn planted_join(root: &Path) -> std::path::PathBuf { root.join("planted.sql") }
"#;
    write(src, "config.rs", configs);
    write(src, "db/ddl.rs", ddl);
    write(src, "commands/apply.rs", planted);
    write(
        src,
        "template.rs",
        "pub fn sql_name() -> String { \"body.sql\".to_string() }\n",
    );

    let line_of = |needle: &str| {
        planted
            .lines()
            .position(|line| line.contains(needle))
            .map(|index| index + 1)
            .unwrap_or_else(|| panic!("`{needle}` is not in the sample"))
    };
    let violations = check_tree(src);
    let lines = violations
        .iter()
        .map(|v| (v.clause, v.file.as_str(), v.line))
        .collect::<Vec<_>>();
    assert_eq!(
        lines,
        vec![
            (
                "default .sql path",
                "src/commands/apply.rs",
                line_of("PLANTED_DEFAULT_SEED")
            ),
            (
                "default .sql path",
                "src/commands/apply.rs",
                line_of("root.join")
            ),
            (
                "default migrations table name",
                "src/commands/apply.rs",
                line_of("const CONTROL")
            ),
        ],
        "gate output:\n{}",
        report(&violations)
    );
    let reported: BTreeSet<&str> = violations
        .iter()
        .map(|v| v.literal.as_str())
        .collect::<BTreeSet<_>>();
    assert!(
        reported.contains(TABLE_NAME) && reported.contains("planted.sql"),
        "the assertion message names the literals: {reported:?}"
    );
}

/// Guards against passing vacuously: real files are found and their literals checked.
#[test]
fn gate_reads_the_production_source_of_this_checkout() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files = source_files(&root);
    assert!(
        files.len() > 15,
        "expected the whole of src/, found {} files",
        files.len()
    );
    let config = std::fs::read_to_string(root.join("config.rs")).expect("src/config.rs");
    let literals: Vec<String> = production_literals(&config)
        .into_iter()
        .map(|f| f.literal)
        .collect();
    assert!(
        literals.iter().any(|l| l == TABLE_NAME),
        "src/config.rs still spells the default table name: {literals:?}"
    );
    assert!(
        literals.iter().any(|l| l.contains("dev.db")),
        "src/config.rs still spells the default SQLite path: {literals:?}"
    );
}

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("a parent dir")).expect("create dir");
    std::fs::write(path, text).expect("write source file");
}
