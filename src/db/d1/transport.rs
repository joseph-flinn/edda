use crate::error::Result;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryResult {
    pub rows: Vec<Map<String, Value>>,
}

pub trait Transport {
    /// One call is one D1 request, which D1 runs atomically (D1 findings §1): on `Err`
    /// nothing in it took effect; on `Ok` there is one result per statement, in order.
    fn query(&self, sql: &str) -> Result<Vec<QueryResult>>;
}

impl<T: Transport + ?Sized> Transport for Box<T> {
    fn query(&self, sql: &str) -> Result<Vec<QueryResult>> {
        (**self).query(sql)
    }
}
