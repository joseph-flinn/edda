fn main() -> std::process::ExitCode {
    match edda::cli::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{}", err.message);
            if let Some(hint) = &err.hint {
                eprintln!("hint: {hint}");
            }
            edda::error::ExitCode::from(err).into()
        }
    }
}
