//! Error types and the mapping from errors to process exit codes.
//!
//! The codes below are the fixed table from Req 26. They are stable and additive
//! only (Req 27): an existing code is never renumbered or reused, and automation
//! branches on the code, never on the message text.

use serde_json::{Value, json};
use std::fmt;

/// A failure `edda` can report, carrying the exit code from the Req 26 table.
///
/// Variant names are the stable `error.code` strings, hence the non-camel-case
/// naming (Req 27).
#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    /// Refused or failed for a reason with no dedicated code.
    E_ERROR,
    /// Unknown command/flag, missing required argument, invalid option value.
    E_USAGE,
    /// `edda.yaml` missing, unreadable, or holding an invalid value.
    E_CONFIG,
    /// Migrations directory or migrations table not set up.
    E_NOT_INITIALIZED,
    /// A migration or transition failed to run.
    E_APPLY_FAILED,
    /// `next_id` would exceed 9999.
    E_ID_SPACE_EXHAUSTED,
    /// Applied in the DB but missing locally.
    E_DRIFT,
    /// A migrations folder or `.sql` file could not be read or written.
    E_IO,
    /// Backend unsupported, unreachable, or rejected the connection.
    E_BACKEND,
    /// Terminated by the user (SIGINT).
    E_INTERRUPTED,
}

impl ErrorCode {
    /// Every code, ordered by the binding check order of A20:
    /// usage -> config -> initialization -> backend -> id-space -> I/O -> specific.
    pub const ALL: [ErrorCode; 10] = [
        ErrorCode::E_ERROR,
        ErrorCode::E_USAGE,
        ErrorCode::E_CONFIG,
        ErrorCode::E_NOT_INITIALIZED,
        ErrorCode::E_APPLY_FAILED,
        ErrorCode::E_ID_SPACE_EXHAUSTED,
        ErrorCode::E_DRIFT,
        ErrorCode::E_IO,
        ErrorCode::E_BACKEND,
        ErrorCode::E_INTERRUPTED,
    ];

    /// The process exit code for this error.
    pub fn as_i32(self) -> i32 {
        match self {
            ErrorCode::E_ERROR => 1,
            ErrorCode::E_USAGE => 2,
            ErrorCode::E_CONFIG => 3,
            ErrorCode::E_NOT_INITIALIZED => 4,
            ErrorCode::E_APPLY_FAILED => 5,
            ErrorCode::E_ID_SPACE_EXHAUSTED => 6,
            ErrorCode::E_DRIFT => 7,
            ErrorCode::E_IO => 8,
            ErrorCode::E_BACKEND => 9,
            ErrorCode::E_INTERRUPTED => 130,
        }
    }

    /// The stable `error.code` string emitted in `--json` output.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::E_ERROR => "E_ERROR",
            ErrorCode::E_USAGE => "E_USAGE",
            ErrorCode::E_CONFIG => "E_CONFIG",
            ErrorCode::E_NOT_INITIALIZED => "E_NOT_INITIALIZED",
            ErrorCode::E_APPLY_FAILED => "E_APPLY_FAILED",
            ErrorCode::E_ID_SPACE_EXHAUSTED => "E_ID_SPACE_EXHAUSTED",
            ErrorCode::E_DRIFT => "E_DRIFT",
            ErrorCode::E_IO => "E_IO",
            ErrorCode::E_BACKEND => "E_BACKEND",
            ErrorCode::E_INTERRUPTED => "E_INTERRUPTED",
        }
    }

    /// Reverse of [`ErrorCode::as_str`]. Inherent rather than `str::FromStr` so
    /// callers get `Option`, the shape the exit-code matrix tests assert on.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(code: &str) -> Option<ErrorCode> {
        ErrorCode::ALL.into_iter().find(|c| c.as_str() == code)
    }
}

/// A failure with the message, optional hint and underlying cause behind it.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct Error {
    pub code: ErrorCode,
    pub message: String,
    pub hint: Option<String>,
    #[source]
    pub source: Option<Box<dyn std::error::Error + Send + Sync + 'static>>,
    /// Extra JSON a failing command reports beside the envelope, merged in by
    /// [`crate::output::error_envelope`]. It never changes `Display`, the code or the
    /// exit code, and a command with nothing extra leaves it `None`.
    pub payload: Option<Value>,
}

/// Result alias for everything that can fail with an [`ErrorCode`].
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
            source: None,
            payload: None,
        }
    }

    pub fn with_hint(code: ErrorCode, message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            hint: Some(hint.into()),
            ..Self::new(code, message)
        }
    }

    pub fn with_source(self, source: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self {
            source: Some(Box::new(source)),
            ..self
        }
    }
    /// [`Error::payload`] set on an error that has a report to hand to a machine
    /// consumer even though it failed.
    pub fn with_payload(self, payload: Value) -> Self {
        Self {
            payload: Some(payload),
            ..self
        }
    }

    /// A migrations folder or `.sql` file could not be read or written (Req 8, 38).
    pub fn io(path: impl fmt::Display, source: std::io::Error) -> Self {
        Self::new(
            ErrorCode::E_IO,
            format!("could not read or write `{path}`: {source}"),
        )
        .with_source(source)
    }

    /// The failing-command object of Req 41; `hint` is absent when there is none.
    ///
    /// ```
    /// use edda::error::{ErrorCode, Error};
    /// use serde_json::json;
    ///
    /// let drift = Error::new(ErrorCode::E_DRIFT, "0007_add_orders.sql is missing locally");
    /// assert_eq!(
    ///     drift.to_json(),
    ///     json!({"ok": false,
    ///            "error": {"code": "E_DRIFT",
    ///                      "message": "0007_add_orders.sql is missing locally"}})
    /// );
    ///
    /// let not_init = Error::with_hint(ErrorCode::E_NOT_INITIALIZED, "no migrations table", "edda init");
    /// assert_eq!(not_init.to_json()["error"]["hint"], json!("edda init"));
    /// ```
    pub fn to_json(&self) -> Value {
        let mut envelope = json!({
            "ok": false,
            "error": {
                "code": self.code.as_str(),
                "message": self.message,
            }
        });
        if let Some(hint) = &self.hint {
            envelope["error"]["hint"] = json!(hint);
        }
        envelope
    }
}

impl From<std::io::Error> for Error {
    fn from(source: std::io::Error) -> Self {
        Self::new(ErrorCode::E_IO, source.to_string()).with_source(source)
    }
}

/// A process exit code derived from the Req 26 table, so call sites never
/// hardcode an integer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitCode(pub ErrorCode);

impl ExitCode {
    pub fn code(self) -> ErrorCode {
        self.0
    }

    pub fn as_i32(self) -> i32 {
        self.0.as_i32()
    }
}

impl From<ErrorCode> for ExitCode {
    fn from(code: ErrorCode) -> Self {
        Self(code)
    }
}

impl From<Error> for ExitCode {
    fn from(err: Error) -> Self {
        Self(err.code)
    }
}

impl From<&Error> for ExitCode {
    fn from(err: &Error) -> Self {
        Self(err.code)
    }
}

impl From<ExitCode> for std::process::ExitCode {
    fn from(code: ExitCode) -> Self {
        // Invariant: every Req 26 code is below 256, so the narrowing cast is lossless.
        std::process::ExitCode::from(code.as_i32() as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::ErrorCode::{self, *};
    use super::{Error, ExitCode};
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn exit_codes_match_spec_table() {
        let expected = [
            (E_ERROR, 1),
            (E_USAGE, 2),
            (E_CONFIG, 3),
            (E_NOT_INITIALIZED, 4),
            (E_APPLY_FAILED, 5),
            (E_ID_SPACE_EXHAUSTED, 6),
            (E_DRIFT, 7),
            (E_IO, 8),
            (E_BACKEND, 9),
            (E_INTERRUPTED, 130),
        ];

        assert_eq!(ErrorCode::ALL.len(), expected.len());
        for (code, want) in expected {
            assert_eq!(code.as_i32(), want, "exit code for {code:?}");
        }
    }

    #[test]
    fn code_strings_are_stable() {
        let expected = [
            (E_ERROR, "E_ERROR"),
            (E_USAGE, "E_USAGE"),
            (E_CONFIG, "E_CONFIG"),
            (E_NOT_INITIALIZED, "E_NOT_INITIALIZED"),
            (E_APPLY_FAILED, "E_APPLY_FAILED"),
            (E_ID_SPACE_EXHAUSTED, "E_ID_SPACE_EXHAUSTED"),
            (E_DRIFT, "E_DRIFT"),
            (E_IO, "E_IO"),
            (E_BACKEND, "E_BACKEND"),
            (E_INTERRUPTED, "E_INTERRUPTED"),
        ];

        for (code, want) in expected {
            assert_eq!(code.as_str(), want);
            assert_eq!(ErrorCode::from_str(want), Some(code));
        }

        let codes: HashSet<i32> = ErrorCode::ALL.iter().map(|c| c.as_i32()).collect();
        let strings: HashSet<&str> = ErrorCode::ALL.iter().map(|c| c.as_str()).collect();
        assert_eq!(codes.len(), ErrorCode::ALL.len(), "duplicate exit code");
        assert_eq!(strings.len(), ErrorCode::ALL.len(), "duplicate code string");
    }

    #[test]
    fn json_envelope_shape() {
        let envelope = Error::new(E_DRIFT, "x").to_json();

        assert_eq!(envelope["ok"], json!(false));
        assert_eq!(envelope["error"]["code"], json!("E_DRIFT"));
        assert_eq!(envelope["error"]["message"], json!("x"));
        assert_eq!(
            envelope,
            json!({"ok": false, "error": {"code": "E_DRIFT", "message": "x"}})
        );
    }

    #[test]
    fn hint_omitted_when_none() {
        let no_hint = Error::new(E_CONFIG, "config.dir is empty").to_json();
        assert!(no_hint["error"].get("hint").is_none());

        let with_hint =
            Error::with_hint(E_NOT_INITIALIZED, "no migrations table", "edda init").to_json();
        assert_eq!(with_hint["error"]["hint"], json!("edda init"));
    }

    #[test]
    fn io_constructor_and_from_std_io_map_to_e_io() {
        let io_error = std::io::Error::new(std::io::ErrorKind::NotFound, "no such file");
        let err = Error::io("migrations/0001_init_migrator.sql", io_error);
        assert_eq!(err.code, E_IO);
        assert!(err.message.contains("migrations/0001_init_migrator.sql"));
        assert_eq!(ExitCode::from(&err).as_i32(), 8);

        let converted: Error = std::io::Error::other("boom").into();
        assert_eq!(converted.code, E_IO);
        assert_eq!(
            std::error::Error::source(&converted).unwrap().to_string(),
            "boom"
        );
        assert_eq!(converted.to_string(), "boom");
    }
    #[test]
    fn a_payload_is_extra_json_that_to_json_leaves_alone() {
        assert!(Error::new(E_DRIFT, "x").payload.is_none());
        assert!(Error::with_hint(E_DRIFT, "x", "h").payload.is_none());
        let carried =
            Error::with_hint(E_DRIFT, "x", "h").with_payload(json!({"drift": ["0004_dropped"]}));
        assert_eq!(carried.payload, Some(json!({"drift": ["0004_dropped"]})));
        // `to_json` stays the plain Req 41 object; merging is `output::error_envelope`.
        assert_eq!(
            carried.to_json(),
            json!({"ok": false, "error": {"code": "E_DRIFT", "message": "x", "hint": "h"}})
        );
    }
    #[test]
    fn a_payload_leaves_display_and_the_exit_code_alone() {
        let message = "drift: applied but missing locally: 0004_dropped";
        let plain = Error::with_hint(E_DRIFT, message, "restore the missing files");
        let carried = Error::with_hint(E_DRIFT, message, "restore the missing files")
            .with_payload(json!({"drift": [{"name": "0004_dropped"}]}));
        assert_eq!(carried.to_string(), plain.to_string());
        assert_eq!(carried.code, plain.code);
        assert_eq!(carried.hint, plain.hint);
        assert_eq!(ExitCode::from(&carried).as_i32(), 7);
        assert_eq!(ExitCode::from(&carried), ExitCode::from(&plain));
    }
}
