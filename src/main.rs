//! Process entry point: run the CLI, report the failure through the printer of the
//! format that run asked for, and exit with the code of its error — `E_INTERRUPTED`
//! therefore leaves 130, and a `--json` run leaves one error object on stdout
//! (Req 26, Req 40, Req 41).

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

/// The `--json` of a run that never reached a parsed `Cli`: a clap usage error, or any
/// failure raised before the dispatcher hands the flag to a command. Reading argv is the
/// only way such a run can still owe stdout its one object (Req 41).
fn json_requested() -> bool {
    json_in(std::env::args_os())
}

/// `args` is argv, program name first. `args_os` rather than `args` so argv that is not
/// UTF-8 stays a usage error instead of a panic in the entry point.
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
