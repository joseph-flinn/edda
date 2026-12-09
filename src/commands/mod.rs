//! Implementations of the top-level `edda` commands.
//!
//! Each command takes the parsed arguments from [`crate::cli`] plus the `--json`
//! flag (A21) and returns `crate::error::Result<()>`: the exit code comes from the
//! returned [`ErrorCode`], never from a value printed here. Set 5 replaces the
//! `not implemented` stubs with behaviour, keeping these signatures.

use serde_json::json;

use crate::cli::{ApplyArgs, CreateArgs, FinalizeArgs, InitArgs, StatusArgs};
use crate::error::{Error, ErrorCode, Result};

/// The message every unimplemented command returns.
const NOT_IMPLEMENTED: &str = "not implemented";

fn not_implemented() -> Error {
    Error::new(ErrorCode::E_ERROR, NOT_IMPLEMENTED)
}

/// `edda version` prints the binary version (Design 7); `--json` is A21.
pub fn version(json_output: bool) -> Result<()> {
    if json_output {
        println!(
            "{}",
            json!({"ok": true, "version": env!("CARGO_PKG_VERSION")})
        );
    } else {
        println!("edda {}", env!("CARGO_PKG_VERSION"));
    }

    Ok(())
}

/// `edda init` (Design 1) — T400–T402.
pub fn init(_args: &InitArgs, _json: bool) -> Result<()> {
    Err(not_implemented())
}

/// `edda create` (Design 3) — T403–T405.
pub fn create(_args: &CreateArgs, _json: bool) -> Result<()> {
    Err(not_implemented())
}

/// `edda apply` (Design 2) — T406–T409.
pub fn apply(_args: &ApplyArgs, _json: bool) -> Result<()> {
    Err(not_implemented())
}

/// `edda finalize` (Design 4) — T410.
pub fn finalize(_args: &FinalizeArgs, _json: bool) -> Result<()> {
    Err(not_implemented())
}

/// `edda list` (Design 5) — T411.
pub fn list(_json: bool) -> Result<()> {
    Err(not_implemented())
}

/// `edda status` (Design 6) — T412.
pub fn status(_args: &StatusArgs, _json: bool) -> Result<()> {
    Err(not_implemented())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stubs_report_e_error_not_implemented() {
        let create_args = CreateArgs {
            name: Some("add_orders".to_string()),
            backend: Some(crate::cli::BackendFlag::Postgres),
            include_finalization_migration: true,
            include_transition_migration: true,
            no_transaction: true,
        };

        let stubs: Vec<Result<()>> = vec![
            super::init(&InitArgs { dir: None }, false),
            super::create(&create_args, true),
            super::apply(&ApplyArgs { dry_run: true }, false),
            super::finalize(
                &FinalizeArgs {
                    id: "0007".to_string(),
                },
                false,
            ),
            super::list(true),
            super::status(
                &StatusArgs {
                    fail_on_pending: true,
                },
                false,
            ),
        ];

        for stub in stubs {
            let err = stub.expect_err("stubs must not succeed");
            assert_eq!(err.code, ErrorCode::E_ERROR);
            assert_eq!(err.message, NOT_IMPLEMENTED);
        }
    }
}
