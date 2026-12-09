//! SQL statement splitter for `-- edda: no-transaction` runs — T204.
//!
//! An autocommit migration runs statement by statement (Req 43), so a `.sql` body has
//! to be cut on every top-level `;` without cutting on a `;` that sits inside a string,
//! a comment or a `BEGIN ... END` body. Transaction control statements are rejected
//! because edda, not the migration, owns the transaction boundary.

use crate::error::{Error, ErrorCode, Result};
use std::iter::Peekable;
use std::str::Chars;

/// Name used in messages by [`split_statements`] when the caller has no file to name.
const ANONYMOUS_FILE: &str = "<sql>";

/// Keywords that open a transaction in front of `TRANSACTION`.
const TRANSACTION_START: [&str; 4] = ["START", "DEFERRED", "IMMEDIATE", "EXCLUSIVE"];

/// One statement from a migration body, ready to hand to the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    /// Raw body text, trimmed: leading comments kept, terminating `;` removed.
    pub text: String,
    /// 1-based line of the statement's first code character, skipping any leading
    /// comments, for error messages.
    pub line: usize,
}

/// Split a migration body into the statements of an autocommit run (Req 43).
///
/// The terminator is not part of [`Statement::text`]; everything else, comments
/// included, is kept verbatim. A body that is empty, whitespace or comments only
/// yields no statements.
pub fn split_statements(sql: &str) -> Result<Vec<Statement>> {
    split_statements_in_file(ANONYMOUS_FILE, sql)
}

/// [`split_statements`] naming `file` in the transaction-control message.
pub fn split_statements_in_file(file: &str, sql: &str) -> Result<Vec<Statement>> {
    Scanner {
        file,
        chars: sql.chars().peekable(),
        out: Vec::new(),
        buf: String::new(),
        words: Vec::new(),
        line: 1,
        code_line: 0,
        blocks: 0,
    }
    .run()
}

struct Scanner<'a> {
    file: &'a str,
    chars: Peekable<Chars<'a>>,
    out: Vec<Statement>,
    /// Verbatim text of the statement being read, comments included.
    buf: String,
    /// Upper-cased code words of that statement; empty means nothing but comments.
    words: Vec<String>,
    line: usize,
    code_line: usize,
    /// Open `BEGIN ... END` bodies; a `;` only terminates the statement at zero.
    blocks: usize,
}

impl Scanner<'_> {
    fn run(mut self) -> Result<Vec<Statement>> {
        while let Some(c) = self.chars.next() {
            match c {
                '\n' => self.push_newline(),
                '-' if self.chars.peek() == Some(&'-') => {
                    let text = line_comment(&mut self.chars);
                    self.append(&text);
                }
                '/' if self.chars.peek() == Some(&'*') => {
                    let text = block_comment(&mut self.chars);
                    self.append(&text);
                }
                q @ ('\'' | '"' | '`') => {
                    self.buf.push(c);
                    let text = quoted(&mut self.chars, q);
                    self.append(&text);
                }
                ';' if self.blocks == 0 => self.finish_statement()?,
                _ if is_word_char(c) => self.word(c),
                _ => self.push_char(c),
            }
        }
        // A final statement may carry no terminator. An unterminated string or comment
        // runs to here and is handed on whole: the backend reports the syntax error.
        self.finish_statement()?;
        Ok(self.out)
    }

    fn finish_statement(&mut self) -> Result<()> {
        if let Some(keyword) = transaction_control(&self.words) {
            return Err(Error::with_hint(
                ErrorCode::E_USAGE,
                format!(
                    "{}: {keyword} at line {} is not allowed",
                    self.file, self.code_line
                ),
                "edda owns transaction boundaries: drop the statement",
            ));
        }
        if !self.words.is_empty() {
            self.out.push(Statement {
                text: self.buf.trim().to_string(),
                line: self.code_line,
            });
        }
        self.buf.clear();
        self.words.clear();
        self.code_line = 0;
        self.blocks = 0;
        Ok(())
    }

    fn word(&mut self, first: char) {
        let mut word = String::new();
        word.push(first);
        while self.chars.peek().is_some_and(|c| is_word_char(*c)) {
            word.push(self.chars.next().unwrap());
        }
        let upper = word.to_uppercase();
        if upper == "BEGIN" && (self.blocks > 0 || !self.starts_transaction()) {
            self.blocks += 1;
        } else if upper == "END" && self.blocks > 0 {
            self.blocks -= 1;
        }
        if self.words.is_empty() {
            self.code_line = self.line;
        }
        self.words.push(upper);
        self.buf.push_str(&word);
    }

    /// `true` when the `BEGIN` just read opens a transaction — `BEGIN;`,
    /// `BEGIN TRANSACTION;` and the SQLite `BEGIN IMMEDIATE;` family — instead of the
    /// body of a `CREATE TRIGGER` or `CREATE FUNCTION`.
    fn starts_transaction(&self) -> bool {
        let mut probe = self.chars.clone();
        skip_blanks(&mut probe);
        match probe.peek() {
            Some(';') => true,
            Some(c) if is_word_char(*c) => {
                let next = next_word(&mut probe).to_uppercase();
                if next == "TRANSACTION" {
                    return true;
                }
                skip_blanks(&mut probe);
                matches!(next.as_str(), "IMMEDIATE" | "DEFERRED" | "EXCLUSIVE")
                    && probe.peek() == Some(&';')
            }
            _ => false,
        }
    }

    fn push_char(&mut self, c: char) {
        if self.words.is_empty() && !c.is_whitespace() {
            self.code_line = self.line;
        }
        self.buf.push(c);
    }

    fn push_newline(&mut self) {
        self.line += 1;
        self.buf.push('\n');
    }

    fn append(&mut self, (text, newlines): &(String, usize)) {
        self.line += newlines;
        self.buf.push_str(text);
    }
}

/// Consume a `--` comment, stopping before the newline that ends it. The opening `-` is
/// already consumed by the caller.
fn line_comment(chars: &mut Peekable<Chars>) -> (String, usize) {
    let mut text = String::from("--");
    chars.next();
    while let Some(c) = chars.peek().copied() {
        if c == '\n' {
            break;
        }
        text.push(c);
        chars.next();
    }
    (text, 0)
}

/// Consume a `/* ... */` comment, which may span lines. The opening `/` is already consumed.
fn block_comment(chars: &mut Peekable<Chars>) -> (String, usize) {
    let mut text = String::from("/*");
    let mut newlines = 0;
    chars.next();
    while let Some(c) = chars.next() {
        if c == '\n' {
            newlines += 1;
        }
        text.push(c);
        if c == '*' && chars.peek() == Some(&'/') {
            chars.next();
            text.push('/');
            break;
        }
    }
    (text, newlines)
}

/// Consume a quoted run, where a doubled quote is the quote itself and not the close.
/// The opening quote is already consumed by the caller.
fn quoted(chars: &mut Peekable<Chars>, quote: char) -> (String, usize) {
    let mut text = String::new();
    let mut newlines = 0;
    while let Some(c) = chars.next() {
        if c == '\n' {
            newlines += 1;
        }
        text.push(c);
        if c == quote {
            if chars.peek() == Some(&quote) {
                chars.next();
                text.push(quote);
            } else {
                break;
            }
        }
    }
    (text, newlines)
}

/// Move a lookahead past whitespace and comments. It discards what it consumes, so it
/// runs on a clone the scanner keeps for exactly this.
fn skip_blanks(chars: &mut Peekable<Chars>) {
    loop {
        let Some(c) = chars.peek().copied() else {
            return;
        };
        if c.is_whitespace() {
            chars.next();
        } else if c == '-' && second(chars) == Some('-') {
            let _ = line_comment(chars);
        } else if c == '/' && second(chars) == Some('*') {
            let _ = block_comment(chars);
        } else {
            return;
        }
    }
}

fn second(chars: &Peekable<Chars>) -> Option<char> {
    chars.clone().nth(1)
}

fn next_word(chars: &mut Peekable<Chars>) -> String {
    let mut word = String::new();
    while let Some(c) = chars.peek().copied() {
        if !is_word_char(c) {
            break;
        }
        word.push(c);
        chars.next();
    }
    word
}

/// The transaction-control keyword of a statement, judged on code words only so a
/// commented-out `-- COMMIT;` cannot trip it.
fn transaction_control(words: &[String]) -> Option<&'static str> {
    let first = words.first()?;
    match first.as_str() {
        "BEGIN" => Some("BEGIN"),
        "COMMIT" => Some("COMMIT"),
        "ROLLBACK" => Some("ROLLBACK"),
        _ if words.get(1).map(String::as_str) == Some("TRANSACTION") => TRANSACTION_START
            .iter()
            .copied()
            .find(|keyword| *keyword == first.as_str()),
        _ => None,
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(sql: &str) -> Vec<Statement> {
        split_statements(sql).expect("split ok")
    }

    fn texts(sql: &str) -> Vec<String> {
        split(sql).into_iter().map(|s| s.text).collect()
    }

    #[test]
    fn c1_two_statements_on_one_line() {
        let got = split("SELECT 1; SELECT 2;");
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].text, "SELECT 1");
        assert_eq!(got[1].text, "SELECT 2");
        assert_eq!((got[0].line, got[1].line), (1, 1));
    }

    #[test]
    fn c2_semicolon_inside_string_is_not_a_terminator() {
        assert_eq!(
            texts("SELECT ';' AS x; SELECT 2;"),
            ["SELECT ';' AS x", "SELECT 2"]
        );
    }

    #[test]
    fn c2_semicolon_inside_double_and_backtick_quotes() {
        assert_eq!(
            texts("SELECT \"a;b\" AS x; SELECT `c;d`;"),
            ["SELECT \"a;b\" AS x", "SELECT `c;d`"]
        );
    }

    #[test]
    fn doubled_quote_is_an_escaped_quote_not_a_terminator() {
        assert_eq!(
            texts("SELECT 'it''s; here'; SELECT 2;"),
            ["SELECT 'it''s; here'", "SELECT 2"]
        );
    }

    #[test]
    fn c3_line_comment_kept_and_line_is_first_code_line() {
        let got = split("-- comment; with semi\nSELECT 1;");
        assert_eq!(got.len(), 1);
        assert!(
            got[0].text.contains("-- comment; with semi"),
            "{}",
            got[0].text
        );
        assert_eq!(got[0].line, 2);
    }

    #[test]
    fn c4_block_comment_spanning_lines_with_semicolons() {
        let got = split("/* a; \n b; */ SELECT 1;");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].text, "/* a; \n b; */ SELECT 1");
        assert_eq!(got[0].line, 2);
    }

    #[test]
    fn c5_trigger_block_is_one_statement() {
        let sql = "CREATE TRIGGER t AFTER INSERT ON a BEGIN UPDATE b SET c = 1; END;\nSELECT 2;";
        let got = split(sql);
        assert_eq!(got.len(), 2);
        // Round-trip proves neither inner `;` was dropped or used as a cut point.
        assert_eq!(
            got[0].text,
            "CREATE TRIGGER t AFTER INSERT ON a BEGIN UPDATE b SET c = 1; END"
        );
        assert_eq!(
            format!("{};", got[0].text),
            "CREATE TRIGGER t AFTER INSERT ON a BEGIN UPDATE b SET c = 1; END;"
        );
        assert_eq!(got[1].text, "SELECT 2");
        assert_eq!(got[1].line, 2);
    }

    #[test]
    fn c5_nested_begin_end_blocks_stay_whole() {
        let sql = "CREATE FUNCTION f() BEGIN BEGIN SELECT 1; END; END;\nSELECT 2;";
        let got = split(sql);
        assert_eq!(got.len(), 2);
        assert_eq!(
            got[0].text,
            "CREATE FUNCTION f() BEGIN BEGIN SELECT 1; END; END"
        );
    }

    #[test]
    fn c6_commit_is_a_usage_error_naming_file_and_line() {
        let err = split_statements_in_file("backfill.sql", "SELECT 1; COMMIT;").unwrap_err();
        assert_eq!(err.code, ErrorCode::E_USAGE);
        assert_eq!(err.message, "backfill.sql: COMMIT at line 1 is not allowed");
        assert!(err.message.contains("line 1"), "{}", err.message);
        assert!(err.message.contains("backfill.sql"), "{}", err.message);

        let err = split_statements("SELECT 1; COMMIT;").unwrap_err();
        assert_eq!(err.code, ErrorCode::E_USAGE);
        assert!(err.message.contains("line 1"), "{}", err.message);
    }

    #[test]
    fn c6_begin_and_rollback_report_their_own_line() {
        let err = split_statements("BEGIN;\nSELECT 1;").unwrap_err();
        assert_eq!(err.code, ErrorCode::E_USAGE);
        assert!(err.message.contains("line 1"), "{}", err.message);

        let err = split_statements_in_file("m.sql", "SELECT 1;\nROLLBACK;").unwrap_err();
        assert!(err.message.contains("line 2"), "{}", err.message);
        assert!(err.message.contains("m.sql"), "{}", err.message);

        let err = split_statements("START TRANSACTION;\nSELECT 1;").unwrap_err();
        assert_eq!(err.code, ErrorCode::E_USAGE);
    }

    #[test]
    fn commented_out_transaction_control_is_not_an_error() {
        assert_eq!(texts("-- COMMIT;\nSELECT 1;"), ["-- COMMIT;\nSELECT 1"]);
    }

    #[test]
    fn c7_empty_and_whitespace_only_input() {
        assert!(split("").is_empty());
        assert!(split("   \n\t \n").is_empty());
    }

    #[test]
    fn comment_only_input_yields_no_statements() {
        assert!(split("-- nothing here;\n/* nor ; here\n*/").is_empty());
    }

    #[test]
    fn statement_without_trailing_semicolon_is_kept() {
        assert_eq!(texts("SELECT 1;\nSELECT 2"), ["SELECT 1", "SELECT 2"]);
    }

    /// Each shape is one statement carrying a semicolon that is not a terminator.
    /// Five rounds of these ten make the 50-statement fixture; fixed, no RNG (A24).
    const FIXTURE_SHAPES: [&str; 10] = [
        "INSERT INTO t (id) VALUES (1);",
        "UPDATE t SET note = 'a;b' WHERE id = 1;",
        "-- bump;\nUPDATE t SET n = 1;",
        "CREATE TRIGGER trg AFTER INSERT ON t BEGIN UPDATE t SET n = 1; END;",
        "/* keep; */ DELETE FROM t WHERE id = 1;",
        "SELECT 'it''s; fine';",
        "SELECT \"col;name\" FROM t;",
        "SELECT `x;y` FROM t;",
        "CREATE FUNCTION f() BEGIN BEGIN SELECT 1; END; END;",
        "UPDATE t SET n = 1 -- trailing; note\n;",
    ];

    #[test]
    fn c8_fifty_statement_fixture_splits_into_fifty() {
        let fixture: String = FIXTURE_SHAPES
            .iter()
            .cycle()
            .take(50)
            .flat_map(|statement| [statement.to_string(), "\n".to_string()])
            .collect();
        let got = split_statements_in_file("fixture.sql", &fixture).expect("fixture splits");
        assert_eq!(got.len(), 50);
        let expected: Vec<&str> = FIXTURE_SHAPES.iter().cycle().take(50).copied().collect();
        for (statement, shape) in got.iter().zip(&expected) {
            assert_eq!(statement.text, shape.trim_end_matches(';').trim());
        }
        assert_eq!(got[0].line, 1);
        assert!(got.windows(2).all(|pair| pair[0].line < pair[1].line));
    }
}
