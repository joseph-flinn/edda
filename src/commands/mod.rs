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

    #[test]
    fn version_reports_the_crate_version() {
        version(false).expect("version succeeds");
        version(true).expect("version --json succeeds");
    }
}
