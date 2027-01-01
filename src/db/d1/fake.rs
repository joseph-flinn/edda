//! An in-memory stand-in for the D1 API (T701), public like [`crate::db::fake`] so the
//! conformance suite and the E2E stub server can drive [`super::D1Backend`] with it.
//!
//! It keeps the behaviours T700 observed on the real service: a request runs in one
//! transaction and leaves nothing behind when any statement in it fails (§1), and
//! `BEGIN`/`COMMIT`/`ROLLBACK`/`SAVEPOINT` are refused with D1's message (§2).

use super::transport::{QueryResult, Transport};
use crate::db::split::split_statements;
use crate::error::{Error, ErrorCode, Result};
use rusqlite::Connection;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value};
use std::sync::{Arc, Mutex, MutexGuard};

/// The start of the message D1 answers a transaction statement with (T700 §2).
pub const TRANSACTION_REFUSAL: &str = "To execute a transaction, please use the state.storage.transaction() or state.storage.transactionSync() APIs instead of the SQL BEGIN TRANSACTION or SAVEPOINT statements.";

#[derive(Debug)]
struct State {
    connection: Connection,
    requests: Vec<String>,
    /// Statements left before the armed one fails; counted across requests.
    fail_in: Option<usize>,
}

/// A [`Transport`] over an in-memory SQLite database. Clones share one database.
#[derive(Debug, Clone)]
pub struct FakeTransport {
    state: Arc<Mutex<State>>,
}

impl Default for FakeTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeTransport {
    pub fn new() -> Self {
        let connection = Connection::open_in_memory().expect("in-memory SQLite always opens");
        Self {
            state: Arc::new(Mutex::new(State {
                connection,
                requests: Vec::new(),
                fail_in: None,
            })),
        }
    }

    /// Make the `n`th statement received from now on fail (1-based), whichever request
    /// carries it.
    pub fn fail_statement(&self, n: usize) {
        assert!(n > 0, "statements are counted from 1");
        self.lock().fail_in = Some(n);
    }

    /// Every request body received, oldest first.
    pub fn requests(&self) -> Vec<String> {
        self.lock().requests.clone()
    }

    /// Run `read` against the database directly, outside any request.
    pub fn with_connection<R>(&self, read: impl FnOnce(&Connection) -> R) -> R {
        read(&self.lock().connection)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Transport for FakeTransport {
    fn query(&self, sql: &str) -> Result<Vec<QueryResult>> {
        let mut state = self.lock();
        state.requests.push(sql.to_string());

        let statements = split_statements(sql).map_err(|_| d1_error(TRANSACTION_REFUSAL))?;
        if statements.iter().any(|s| is_savepoint(&s.text)) {
            return Err(d1_error(TRANSACTION_REFUSAL));
        }

        let State {
            connection,
            fail_in,
            ..
        } = &mut *state;
        connection
            .execute_batch("BEGIN")
            .map_err(|source| d1_error(&source.to_string()))?;

        let mut results = Vec::with_capacity(statements.len());
        for statement in &statements {
            let armed = fail_in.as_mut().is_some_and(|left| {
                *left -= 1;
                *left == 0
            });
            let outcome = if armed {
                *fail_in = None;
                Err(format!(
                    "armed failure at `{}`: SQLITE_ERROR",
                    statement.text
                ))
            } else {
                run(connection, &statement.text)
            };
            match outcome {
                Ok(rows) => results.push(QueryResult { rows }),
                Err(message) => {
                    connection.execute_batch("ROLLBACK").ok();
                    return Err(d1_error(&message));
                }
            }
        }

        connection
            .execute_batch("COMMIT")
            .map_err(|source| d1_error(&source.to_string()))?;
        Ok(results)
    }
}

fn run(connection: &Connection, sql: &str) -> std::result::Result<Vec<Map<String, Value>>, String> {
    let failed = |source: rusqlite::Error| format!("{source}: SQLITE_ERROR");
    let mut statement = connection.prepare(sql).map_err(failed)?;
    let columns: Vec<String> = statement
        .column_names()
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut rows = statement.query([]).map_err(failed)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(failed)? {
        let mut object = Map::new();
        for (index, column) in columns.iter().enumerate() {
            object.insert(column.clone(), json(row.get_ref(index).map_err(failed)?));
        }
        out.push(object);
    }
    Ok(out)
}

fn json(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => Value::from(n),
        ValueRef::Real(x) => Value::from(x),
        ValueRef::Text(text) => Value::from(String::from_utf8_lossy(text).into_owned()),
        ValueRef::Blob(bytes) => Value::from(bytes.to_vec()),
    }
}

fn is_savepoint(text: &str) -> bool {
    let code = text
        .lines()
        .map(str::trim_start)
        .find(|line| !line.is_empty() && !line.starts_with("--"))
        .unwrap_or("");
    let first = code.split_whitespace().next().unwrap_or("");
    first.eq_ignore_ascii_case("SAVEPOINT") || first.eq_ignore_ascii_case("RELEASE")
}

/// What the HTTP transport produces for a `success: false` body.
fn d1_error(message: &str) -> Error {
    Error::new(ErrorCode::E_BACKEND, message.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(fake: &FakeTransport, table: &str) -> i64 {
        fake.with_connection(|c| {
            c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        })
    }

    #[test]
    fn a_failing_request_rolls_back_entirely() {
        let fake = FakeTransport::new();
        fake.query("CREATE TABLE t (x)").unwrap();
        let err = fake
            .query("INSERT INTO t VALUES (1); INSERT INTO nope VALUES (1)")
            .unwrap_err();
        assert!(err.message.contains("no such table"), "{err}");
        assert_eq!(count(&fake, "t"), 0);
    }

    #[test]
    fn transaction_statements_are_refused() {
        let fake = FakeTransport::new();
        for sql in ["BEGIN; SELECT 1; COMMIT;", "SAVEPOINT s1", "ROLLBACK"] {
            let err = fake.query(sql).unwrap_err();
            assert!(
                err.message.starts_with("To execute a transaction"),
                "{sql}: {err}"
            );
        }
    }

    #[test]
    fn results_are_one_per_statement_keyed_by_column() {
        let fake = FakeTransport::new();
        let results = fake
            .query("SELECT 1 AS a; SELECT 'x' AS b, NULL AS c")
            .unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].rows[0]["a"], 1);
        assert_eq!(results[1].rows[0]["b"], "x");
        assert!(results[1].rows[0]["c"].is_null());
    }

    #[test]
    fn the_armed_statement_counts_across_requests() {
        let fake = FakeTransport::new();
        fake.fail_statement(2);
        fake.query("SELECT 1").unwrap();
        assert!(fake.query("SELECT 2").is_err());
        fake.query("SELECT 3").unwrap();
        assert_eq!(fake.requests().len(), 3);
    }
}
