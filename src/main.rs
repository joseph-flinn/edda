use std::ffi::{OsStr, OsString};

use edda::error::ExitCode;
use edda::output::Printer;

fn main() -> std::process::ExitCode {
    match edda::cli::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            Printer::stdout(json_requested()).error(&error);
            ExitCode::from(error).into()
        }
    }
}

/// A usage error fails before `--json` is parsed, yet still owes stdout one JSON object.
fn json_requested() -> bool {
    json_in(std::env::args_os())
}

/// `args_os` so argv that is not UTF-8 is a usage error, not a panic.
fn json_in<I, T>(args: I) -> bool
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    args.into_iter()
        .skip(1)
        .map(Into::into)
        .any(|arg| arg == OsStr::new("--json"))
}

#[cfg(test)]
mod tests {
    use super::json_in;

    #[test]
    fn the_flag_counts_whatever_side_of_the_subcommand_it_is_on() {
        assert!(json_in(["edda", "--json", "list"]));
        assert!(json_in(["edda", "status", "--json"]));
        assert!(json_in(["edda", "--json", "list", "--bogus"]));
    }

    #[test]
    fn a_flag_that_only_looks_like_it_does_not() {
        assert!(!json_in(["edda", "list"]));
        assert!(!json_in(["edda", "--jsonx"]));
        assert!(!json_in(["edda", "--json=false"]));
        assert!(!json_in(["edda", "create", "--json file"]));
    }
}
