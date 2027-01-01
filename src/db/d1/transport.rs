//! The seam between [`super::D1Backend`] and the network (T701): one call is one D1
//! `/query` request, so every rule about what shares a request lives in the backend and
//! is testable against [`super::fake::FakeTransport`].

use crate::error::Result;
use serde_json::{Map, Value};

/// The rows of one statement in a request, keyed by column name (T700 §3).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryResult {
    pub rows: Vec<Map<String, Value>>,
}

/// Sends SQL to one D1 database.
pub trait Transport {
    /// Run `sql`, which may hold several `;`-separated statements, as one request. D1
    /// runs a request atomically (T700 §1): on `Err` nothing in it took effect. On `Ok`
    /// there is one [`QueryResult`] per statement, in order.
    fn query(&self, sql: &str) -> Result<Vec<QueryResult>>;
}

impl<T: Transport + ?Sized> Transport for Box<T> {
    fn query(&self, sql: &str) -> Result<Vec<QueryResult>> {
        (**self).query(sql)
    }
}
