//! The Cloudflare D1 REST API as a [`Transport`] (T702): blocking, one HTTPS request
//! per call, every failure an `E_BACKEND` the user can act on (Req 39).

use super::transport::{QueryResult, Transport};
use crate::error::{Error, ErrorCode, Result};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::fmt;
use std::time::Duration;

/// D1 caps a query at 30 s; the margin covers the round trip.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);

/// How much of a failing request an error quotes.
const QUOTE_LIMIT: usize = 200;

/// The API token; its `Debug` never shows the value.
struct Token(String);

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

/// A D1 database addressed by account and UUID, resolved once from its name.
#[derive(Debug)]
pub struct HttpTransport {
    agent: ureq::Agent,
    token: Token,
    host: String,
    database_name: String,
    query_url: String,
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    errors: Vec<ApiError>,
    #[serde(default)]
    result: Value,
}

#[derive(Deserialize)]
struct ApiError {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct DatabaseEntry {
    uuid: String,
    name: String,
}

#[derive(Deserialize)]
struct StatementResult {
    #[serde(default)]
    results: Vec<Map<String, Value>>,
}

impl HttpTransport {
    /// Resolve `database_name` in `account_id` to its UUID. The API's `name` filter
    /// matches substrings (T700 §4), so only an entry with exactly this name counts.
    pub fn connect(
        api_base: &str,
        account_id: &str,
        database_name: &str,
        token: &str,
    ) -> Result<Self> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build()
            .into();
        let base = api_base.trim_end_matches('/');
        let databases_url = format!("{base}/accounts/{account_id}/d1/database");
        let mut transport = Self {
            agent,
            token: Token(token.to_string()),
            host: host_of(base),
            database_name: database_name.to_string(),
            query_url: String::new(),
        };

        let request = transport
            .agent
            .get(&databases_url)
            .header("Authorization", &transport.bearer())
            .query("name", database_name);
        let result = transport.finish(request.call(), None)?;
        let entries: Vec<DatabaseEntry> = serde_json::from_value(result)
            .map_err(|_| transport.unexpected("the database list is not a list of databases"))?;
        let uuid = entries
            .into_iter()
            .find(|entry| entry.name == database_name)
            .map(|entry| entry.uuid)
            .ok_or_else(|| transport.not_found())?;

        transport.query_url = format!("{databases_url}/{uuid}/query");
        Ok(transport)
    }

    fn bearer(&self) -> String {
        format!("Bearer {}", self.token.0)
    }

    /// Turns a response into its `result`, or into the error its status and body mean.
    fn finish(
        &self,
        sent: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
        sql: Option<&str>,
    ) -> Result<Value> {
        let mut response = sent.map_err(|source| self.unreachable(source))?;
        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|source| self.unreachable(source))?;
        let envelope = serde_json::from_str::<Envelope>(&text).ok();
        let first = envelope.as_ref().and_then(|e| e.errors.first());

        match status {
            401 => return Err(self.unauthorized()),
            403 => return Err(self.forbidden()),
            404 => return Err(self.not_found()),
            _ if first.is_some_and(|e| e.code == 7404) => return Err(self.not_found()),
            _ => {}
        }

        match envelope {
            Some(envelope) if envelope.success && (200..300).contains(&status) => {
                Ok(envelope.result)
            }
            Some(envelope) => {
                let message = envelope
                    .errors
                    .first()
                    .map(|e| e.message.clone())
                    .unwrap_or_else(|| format!("HTTP {status} without an error message"));
                Err(self.rejected(&message, sql))
            }
            None => Err(self.unexpected(&format!("HTTP {status} with a body that is not JSON"))),
        }
    }

    fn rejected(&self, message: &str, sql: Option<&str>) -> Error {
        let quoted = sql
            .map(|sql| format!(" in `{}`", abbreviate(sql)))
            .unwrap_or_default();
        Error::new(
            ErrorCode::E_BACKEND,
            format!("D1 rejected the request{quoted}: {message}"),
        )
    }

    fn unauthorized(&self) -> Error {
        Error::with_hint(
            ErrorCode::E_BACKEND,
            "D1 refused the credentials (HTTP 401): the API token is invalid, or `database.d1.account_id` is wrong",
            "check the API token and `database.d1.account_id`",
        )
    }

    fn forbidden(&self) -> Error {
        Error::with_hint(
            ErrorCode::E_BACKEND,
            "D1 refused the request (HTTP 403): the API token lacks the Account → D1 → Edit permission",
            "grant the token D1 Edit on this account",
        )
    }

    fn not_found(&self) -> Error {
        Error::with_hint(
            ErrorCode::E_BACKEND,
            format!(
                "D1 database `{}` was not found in this account",
                self.database_name
            ),
            "check `database.d1.database_name`, or create it with `wrangler d1 create`",
        )
    }

    fn unreachable(&self, source: ureq::Error) -> Error {
        Error::with_hint(
            ErrorCode::E_BACKEND,
            format!("D1 API at `{}` is unreachable: {source}", self.host),
            "check the network connection",
        )
        .with_source(source)
    }

    fn unexpected(&self, what: &str) -> Error {
        Error::new(
            ErrorCode::E_BACKEND,
            format!("D1 API at `{}` answered unexpectedly: {what}", self.host),
        )
    }
}

impl Transport for HttpTransport {
    fn query(&self, sql: &str) -> Result<Vec<QueryResult>> {
        let body = json!({ "sql": sql }).to_string();
        let request = self
            .agent
            .post(&self.query_url)
            .header("Authorization", &self.bearer())
            .header("Content-Type", "application/json");
        let result = self.finish(request.send(body), Some(sql))?;
        let statements: Vec<StatementResult> = serde_json::from_value(result)
            .map_err(|_| self.unexpected("the query result is not a list of statement results"))?;
        Ok(statements
            .into_iter()
            .map(|statement| QueryResult {
                rows: statement.results,
            })
            .collect())
    }
}

fn host_of(base: &str) -> String {
    let rest = base.split_once("://").map_or(base, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest).to_string()
}

fn abbreviate(sql: &str) -> String {
    let flat = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(QUOTE_LIMIT) {
        Some((cut, _)) => format!("{}…", &flat[..cut]),
        None => flat,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_is_scheme_and_path_free() {
        assert_eq!(
            host_of("https://api.cloudflare.com/client/v4"),
            "api.cloudflare.com"
        );
        assert_eq!(host_of("http://127.0.0.1:9/x"), "127.0.0.1:9");
    }

    #[test]
    fn long_sql_is_abbreviated() {
        let sql = "x ".repeat(500);
        assert!(abbreviate(&sql).chars().count() <= QUOTE_LIMIT + 1);
        assert_eq!(abbreviate("SELECT\n  1"), "SELECT 1");
    }

    #[test]
    fn token_debug_is_redacted() {
        assert!(!format!("{:?}", Token("secret".into())).contains("secret"));
    }
}
