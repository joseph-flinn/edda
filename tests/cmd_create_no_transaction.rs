mod common;

use std::path::{Path, PathBuf};

use common::{Project, assert_code, edda, stdout_json};
use edda::error::ErrorCode;
use edda::migration::header::Header;
use predicates::Predicate;

const DIRECTIVE: &str = "-- edda: no-transaction";

fn initialized() -> Project {
    let project = Project::new();
    assert_code(&edda(project.path(), &["init"]), 0);
    project
}

fn create(project: &Project, name: &str, extra: &[&str]) -> Vec<PathBuf> {
    let mut argv = vec!["create", "--json", name];
    argv.extend_from_slice(extra);

    let output = edda(project.path(), &argv);
    assert_code(&output, 0);

    stdout_json(&output)["created"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "no `created` array; stderr: {}",
                common::stderr_str(&output)
            )
        })
        .iter()
        .map(|path| PathBuf::from(path.as_str().expect("created path is a string")))
        .collect()
}

fn read(project: &Project, relative: &Path) -> String {
    std::fs::read_to_string(project.path().join(relative))
        .unwrap_or_else(|err| panic!("read `{}`: {err}", relative.display()))
}

fn file_name(relative: &Path) -> String {
    relative
        .file_name()
        .unwrap_or_else(|| panic!("`{}` has a file name", relative.display()))
        .to_string_lossy()
        .into_owned()
}

fn line(text: &str, number: usize) -> String {
    text.lines().nth(number - 1).unwrap_or_default().to_string()
}

/// Everything from the blank line that closes the header on: nothing the header is free
/// to differ in (its timestamp and the directive line).
fn body(text: &str) -> &str {
    let mut offset = 0;
    for line in text.lines() {
        if line.is_empty() {
            return &text[offset..];
        }
        offset += line.len() + 1;
    }
    &text[offset..]
}

fn assert_migration_number_line(text: &str, index: &str) {
    let first = line(text, 1);
    let pattern = format!(
        r"^-- Migration number: {index} {{8}}\d{{4}}-\d{{2}}-\d{{2}}T\d{{2}}:\d{{2}}:\d{{2}}Z$"
    );

    assert!(
        predicates::str::is_match(&pattern)
            .expect("header regex")
            .eval(&first),
        "header line `{first}` does not match {pattern}"
    );
}

const TRIO: [&str; 3] = [
    "migrations/0001_add_users.sql",
    "transition_migrations/0002_transition_0001_add_users.sql",
    "finalization_migrations/0003_finalize_0001_add_users.sql",
];

mod no_transaction {
    use super::*;

    #[test]
    fn places_directive_on_second_line() {
        let project = initialized();

        let created = create(&project, "add_users", &["--no-transaction"]);

        assert_eq!(created, [PathBuf::from("migrations/0001_add_users.sql")]);
        let text = read(&project, &created[0]);
        assert_migration_number_line(&text, "0001");
        assert_eq!(line(&text, 2), DIRECTIVE);
        assert_eq!(line(&text, 3), "");
    }

    #[test]
    fn applies_to_every_created_file() {
        let project = initialized();

        let created = create(&project, "add_users", &["-t", "-f", "--no-transaction"]);

        assert_eq!(created, TRIO.iter().map(PathBuf::from).collect::<Vec<_>>());
        for relative in &created {
            let text = read(&project, relative);
            assert_migration_number_line(&text, &file_name(relative)[..4]);
            assert_eq!(line(&text, 2), DIRECTIVE, "{}", relative.display());
        }
    }

    #[test]
    fn body_is_unchanged() {
        for extra in [&[][..], &["-t", "-f"][..]] {
            let plain = initialized();
            let flagged = initialized();

            let plain_files = create(&plain, "add_users", extra);
            let mut with_flag = extra.to_vec();
            with_flag.push("--no-transaction");
            let flagged_files = create(&flagged, "add_users", &with_flag);

            assert_eq!(plain_files, flagged_files, "same name, same paths");
            for (relative, flagged_relative) in plain_files.iter().zip(&flagged_files) {
                let plain_text = read(&plain, relative);
                let flagged_text = read(&flagged, flagged_relative);

                assert_eq!(
                    body(&plain_text),
                    body(&flagged_text),
                    "{}: SQL body changed",
                    relative.display()
                );
                assert_eq!(
                    flagged_text.lines().count(),
                    plain_text.lines().count() + 1,
                    "{}: only the directive line differs",
                    relative.display()
                );
            }
        }
    }

    #[test]
    fn round_trips_through_header_parser() {
        let project = initialized();

        let created = create(&project, "add_users", &["-t", "-f", "--no-transaction"]);

        assert_eq!(created.len(), 3);
        for relative in &created {
            let header = Header::parse(&read(&project, relative), &file_name(relative))
                .unwrap_or_else(|err| panic!("parse `{}`: {err}", relative.display()));

            assert!(header.no_transaction(), "{}", relative.display());
        }
    }

    #[test]
    fn absent_by_default() {
        let project = initialized();

        let created = create(&project, "add_users", &[]);

        let text = read(&project, &created[0]);
        assert_migration_number_line(&text, "0001");
        assert_eq!(line(&text, 2), "");
        assert!(!text.contains("no-transaction"), "{text}");

        let header = Header::parse(&text, &file_name(&created[0])).expect("header parses");
        assert!(!header.no_transaction());
    }

    #[test]
    fn unknown_directive_never_generated() {
        let err = Header::parse(
            "-- Migration number: 0001        2026-01-01T00:00:00Z\n-- edda: no-transactions\n\nSELECT 1;\n",
            "control.sql",
        )
        .expect_err("a near-miss directive is an unknown one");
        assert_eq!(err.code, ErrorCode::E_USAGE, "{err}");

        for extra in [
            &[][..],
            &["--no-transaction"][..],
            &["-t", "-f"][..],
            &["-t", "-f", "--no-transaction"][..],
        ] {
            let project = initialized();

            for relative in create(&project, "add_users", extra) {
                let text = read(&project, &relative);
                Header::parse(&text, &file_name(&relative))
                    .unwrap_or_else(|err| panic!("`{}`: {err}", relative.display()));

                let directives = text
                    .lines()
                    .take_while(|l| l.starts_with("--") || l.is_empty())
                    .filter(|l| l.trim_start().starts_with("-- edda:"))
                    .collect::<Vec<_>>();

                assert!(
                    directives.iter().all(|l| *l == DIRECTIVE),
                    "{}: unexpected directive lines {directives:?}",
                    relative.display()
                );
            }
        }
    }
}
