//! Implementations of the top-level `edda` commands.
//!
//! Each command lives in its own submodule and takes the parsed arguments from
//! [`crate::cli`] plus the `--json` flag (A21), returning `crate::error::Result<()>`:
//! the exit code comes from the returned [`ErrorCode`], never from a value printed
//! here. Set 5 replaces the `not implemented` stubs with behaviour, keeping the
//! signatures the dispatcher calls.

use serde_json::json;

use crate::error::Result;
use crate::output::Printer;

pub mod apply;
pub mod create;
pub mod finalize;
pub mod init;
pub mod list;
pub mod status;

pub use apply::apply;
pub use create::create;
pub use finalize::finalize;
pub use init::init;
pub use list::list;
pub use status::status;

/// `edda version` prints the binary version (Design 7); `--json` is A21.
pub fn version(json_output: bool) -> Result<()> {
    Printer::stdout(json_output).result(
        &format!("edda {}", env!("CARGO_PKG_VERSION")),
        json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}),
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Set 5 replaces stubs command by command, so this only pins the one command
    /// that is never implemented from a file: `version`.
    #[test]
    fn version_reports_the_crate_version() {
        version(false).expect("version succeeds");
        version(true).expect("version --json succeeds");
    }
}
