//! One way for a command to reach its database, whatever `database.backend` says
//! (T704), so no command names a backend type.

use super::Backend;
use super::d1::D1Backend;
use super::d1::http::HttpTransport;
use super::sqlite::SqliteBackend;
use crate::config::{self, Config};
use crate::error::{Error, ErrorCode, Result};
use std::path::Path;

/// What the command will do with the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ReadWrite,
    /// Change nothing. SQLite enforces it with a read-only handle; D1 has none, so
    /// there it is the caller's promise to send only reads (A26).
    ReadOnly,
}

/// Connect to the configured database. Creates nothing; a backend edda does not
/// implement is `E_BACKEND` (A10).
pub fn connect(config: &Config, root: &Path, access: Access) -> Result<Box<dyn Backend>> {
    let table = config.table_name();
    match config.backend() {
        config::Backend::Sqlite => {
            let path = config.database_path(root);
            let backend = match access {
                Access::ReadWrite => SqliteBackend::open(&path)?,
                Access::ReadOnly => SqliteBackend::open_read_only(&path)?,
            };
            Ok(Box::new(backend.with_migrations_table(table)))
        }
        config::Backend::D1 => {
            let target = config.d1_target();
            let token = read_token(&target.token_env)?;
            let transport = HttpTransport::connect(
                &target.api_base,
                &target.account_id,
                &target.database_name,
                &token,
            )?;
            Ok(Box::new(
                D1Backend::new(transport, &target.database_name).with_migrations_table(table),
            ))
        }
        unsupported => Err(Error::with_hint(
            ErrorCode::E_BACKEND,
            format!(
                "backend unsupported: `{}`: edda connects to `{}` and `{}` only",
                unsupported.name(),
                config::Backend::Sqlite.name(),
                config::Backend::D1.name(),
            ),
            format!(
                "set `database.backend` to `{}` or `{}`",
                config::Backend::Sqlite.name(),
                config::Backend::D1.name()
            ),
        )),
    }
}

/// A missing token is the backend refusing us, not a bad config file (Req 39, A27).
fn read_token(var: &str) -> Result<String> {
    match std::env::var(var) {
        Ok(token) if !token.trim().is_empty() => Ok(token.trim().to_string()),
        _ => Err(Error::with_hint(
            ErrorCode::E_BACKEND,
            format!("the D1 API token env var `{var}` is not set"),
            format!("export `{var}` with a Cloudflare API token that has D1 Edit permission"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_with(backend: config::Backend) -> Config {
        let mut config = Config::default_for_dir(Path::new("."));
        config.database.backend = backend;
        config.database.d1.account_id = "acct".into();
        config.database.d1.database_name = "app".into();
        config.database.d1.api_token_env = "EDDA_UNIT_TEST_UNSET_TOKEN".into();
        config
    }

    #[test]
    fn postgres_is_unsupported() {
        let err = connect(
            &config_with(config::Backend::Postgres),
            Path::new("."),
            Access::ReadOnly,
        )
        .err()
        .unwrap();
        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert!(err.message.contains("unsupported"), "{err}");
        assert!(err.message.contains("postgres"), "{err}");
    }

    #[test]
    fn d1_without_token_names_the_variable() {
        let err = connect(
            &config_with(config::Backend::D1),
            Path::new("."),
            Access::ReadOnly,
        )
        .err()
        .unwrap();
        assert_eq!(err.code, ErrorCode::E_BACKEND);
        assert!(err.message.contains("EDDA_UNIT_TEST_UNSET_TOKEN"), "{err}");
    }
}
