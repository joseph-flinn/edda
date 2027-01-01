//! End-to-end suite for the D1 backend (T706; Req 6, 7, 15; Tech Note 5).
//!
//! The real binary runs against a local HTTP stub of the D1 API whose database is a
//! `FakeTransport`, so a whole lifecycle runs with no network. One live test reaches a
//! real, throwaway D1 database; `cargo test` skips it, and its attribute says how to run
//! it by hand.

mod d1_stub;

use d1_stub::{ACCOUNT, DATABASE, Stub, TOKEN};
use edda::config::{D1_API_BASE_TEST_ENV, DEFAULT_D1_TOKEN_ENV};
use edda::db::d1::Transport;
use edda::db::d1::fake::FakeTransport;
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const MIGRATOR: &str = "0000_init_migrator.sql";
const BASE: &str = "0001_add_users.sql";
const TRANSITION: &str = "0002_transition_0001_add_users.sql";
const FINALIZATION: &str = "0003_finalize_0001_add_users.sql";

fn d1_config(account: &str, database: &str, table: &str) -> String {
    format!(
        "edda: 1\nmigration_table: {table}\ndatabase:\n  backend: d1\n  d1:\n    account_id: {account}\n    database_name: {database}\n"
    )
}

struct Project {
    dir: TempDir,
    api_base: String,
    token: Option<String>,
}

impl Project {
    fn new(config: &str, api_base: &str, token: Option<&str>) -> Project {
        let dir = TempDir::new().expect("temp project dir");
        std::fs::write(dir.path().join("edda.yaml"), config).expect("write edda.yaml");
        Project {
            dir,
            api_base: api_base.to_string(),
            token: token.map(str::to_string),
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_edda"));
        command
            .current_dir(self.path())
            .args(args)
            .env(D1_API_BASE_TEST_ENV, &self.api_base)
            .env_remove(DEFAULT_D1_TOKEN_ENV);
        if let Some(token) = &self.token {
            command.env(DEFAULT_D1_TOKEN_ENV, token);
        }
        command.output().expect("edda starts")
    }

    /// `edda <args>`, which must exit `code`; returns stdout.
    fn expect(&self, args: &[&str], code: i32) -> String {
        let output = self.run(args);
        assert_eq!(
            output.status.code(),
            Some(code),
            "`edda {}`\nstdout: {}\nstderr: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_string()
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.path().join(relative))
            .unwrap_or_else(|err| panic!("read `{relative}`: {err}"))
    }

    fn append(&self, relative: &str, sql: &str) {
        let body = format!("{}{sql}\n", self.read(relative));
        std::fs::write(self.path().join(relative), body).expect("write migration body");
    }
}

fn rows(fake: &FakeTransport) -> Vec<(String, bool, bool)> {
    fake.with_connection(|connection| {
        let mut statement = connection
            .prepare("SELECT name, is_transition, in_transition_state FROM edda_migrations ORDER BY name")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    })
}

fn users(fake: &FakeTransport) -> Vec<(String, bool)> {
    fake.with_connection(|connection| {
        let mut statement = connection
            .prepare("SELECT email, verified FROM users ORDER BY id")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    })
}

fn row(name: &str, is_transition: bool, in_transition_state: bool) -> (String, bool, bool) {
    (name.to_string(), is_transition, in_transition_state)
}

#[test]
fn d1_full_lifecycle_against_a_mocked_api() {
    let fake = FakeTransport::new();
    let stub = Stub::d1(fake.clone());
    let project = Project::new(
        &d1_config(ACCOUNT, DATABASE, "edda_migrations"),
        &stub.base,
        Some(TOKEN),
    );

    // 1. `init` writes files and never connects (A16, A28).
    project.expect(&["init"], 0);
    assert!(
        stub.requests().is_empty(),
        "init sent {:?}",
        stub.requests()
    );

    // 2. apply `/migrations/0000_init_migrator.sql` the way `wrangler d1 execute` would.
    fake.query(&project.read(&format!("migrations/{MIGRATOR}")))
        .expect("the migrator runs on D1");
    assert_eq!(
        project.expect(&["apply"], 0),
        format!("applied {MIGRATOR}\napplied 1 migration(s)")
    );
    assert_eq!(rows(&fake), vec![row(MIGRATOR, false, false)]);

    // 3. `create` with the config's backend writes D1 templates.
    project.expect(&["create", "add_users", "-f", "-t"], 0);
    assert!(
        project
            .read(&format!("migrations/{BASE}"))
            .contains("-- D1 migration: add_users")
    );
    project.append(
        &format!("migrations/{BASE}"),
        "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL);",
    );
    project.append(
        &format!("transition_migrations/{TRANSITION}"),
        "INSERT INTO users (email) SELECT 'synced@example.com' WHERE NOT EXISTS (SELECT 1 FROM users);",
    );
    project.append(
        &format!("finalization_migrations/{FINALIZATION}"),
        "ALTER TABLE users ADD COLUMN verified BOOLEAN DEFAULT FALSE NOT NULL;",
    );

    // 4. a dry run plans, and sends no write.
    let before = fake.requests().len();
    project.expect(&["apply", "--dry-run"], 0);
    for request in &fake.requests()[before..] {
        assert!(
            request.trim_start().to_uppercase().starts_with("SELECT"),
            "dry run sent {request}"
        );
    }

    // 5. `status` sees the queue; `--fail-on-pending` turns it into exit 5.
    let status: Value = serde_json::from_str(&project.expect(&["--json", "status"], 0)).unwrap();
    assert_eq!(status["migrations"][0]["name"], BASE, "{status}");
    project.expect(&["status", "--fail-on-pending"], 5);

    // 6. `apply` runs the base, registers and runs the transition.
    assert_eq!(
        project.expect(&["apply"], 0),
        format!(
            "applied {BASE}\nregistered transition {TRANSITION}\napplied transition {TRANSITION}\napplied 2 migration(s)"
        )
    );
    assert_eq!(
        rows(&fake),
        vec![
            row(MIGRATOR, false, false),
            row(BASE, false, false),
            row(TRANSITION, true, false)
        ]
    );
    let synced = fake.with_connection(|c| {
        c.query_row("SELECT COUNT(*) FROM users", [], |r| r.get::<_, i64>(0))
            .unwrap()
    });
    assert_eq!(synced, 1, "the transition ran once");

    // 7. `finalize` moves the finalization into migrations/, `apply` runs it.
    project.expect(&["finalize", "1"], 0);
    assert_eq!(
        project.expect(&["apply"], 0),
        format!("applied {FINALIZATION}\napplied 1 migration(s)")
    );
    assert_eq!(
        users(&fake),
        vec![("synced@example.com".to_string(), false)]
    );
    assert_eq!(rows(&fake).len(), 4);

    // 8. nothing left, no drift.
    project.expect(&["status", "--fail-on-pending"], 0);
    for request in fake.requests() {
        assert!(
            !request.to_uppercase().contains("BEGIN"),
            "sent a transaction: {request}"
        );
    }
}

#[test]
fn d1_failure_rolls_back_the_migration_and_its_row() {
    let fake = FakeTransport::new();
    let stub = Stub::d1(fake.clone());
    let project = Project::new(
        &d1_config(ACCOUNT, DATABASE, "edda_migrations"),
        &stub.base,
        Some(TOKEN),
    );
    project.expect(&["init"], 0);
    fake.query(&project.read(&format!("migrations/{MIGRATOR}")))
        .unwrap();

    project.expect(&["create", "broken"], 0);
    project.append(
        "migrations/0001_broken.sql",
        "CREATE TABLE kept (id INTEGER);\nINSERT INTO missing_table VALUES (1);",
    );
    let output = project.run(&["apply"]);
    assert_eq!(output.status.code(), Some(5));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("0001_broken.sql"), "{stderr}");
    assert!(stderr.contains("no such table"), "{stderr}");

    let kept = fake.with_connection(|c| {
        c.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'kept'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    });
    assert_eq!(
        kept, 0,
        "the failed migration's first statement was rolled back"
    );
    assert_eq!(rows(&fake), vec![row(MIGRATOR, false, false)]);
}

#[test]
fn d1_without_token_exits_9() {
    let stub = Stub::d1(FakeTransport::new());
    let project = Project::new(
        &d1_config(ACCOUNT, DATABASE, "edda_migrations"),
        &stub.base,
        None,
    );
    project.expect(&["init"], 0);

    let output = project.run(&["status"]);

    assert_eq!(output.status.code(), Some(9));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(DEFAULT_D1_TOKEN_ENV), "{stderr}");
    assert!(stub.requests().is_empty(), "no request without a token");
}

#[test]
fn d1_uninitialized_database_exits_4_naming_it() {
    let stub = Stub::d1(FakeTransport::new());
    let project = Project::new(
        &d1_config(ACCOUNT, DATABASE, "edda_migrations"),
        &stub.base,
        Some(TOKEN),
    );
    project.expect(&["init"], 0);

    let output = project.run(&["apply"]);

    assert_eq!(output.status.code(), Some(4));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("d1://app"), "{stderr}");
    assert!(!stderr.contains(TOKEN), "{stderr}");
}

#[test]
fn d1_wrong_credentials_exit_9() {
    let stub = Stub::d1(FakeTransport::new());
    let project = Project::new(
        &d1_config(ACCOUNT, DATABASE, "edda_migrations"),
        &stub.base,
        Some("wrong"),
    );
    project.expect(&["init"], 0);

    let output = project.run(&["status"]);

    assert_eq!(output.status.code(), Some(9));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("database.d1.account_id"), "{stderr}");
}

#[test]
fn postgres_still_unsupported() {
    let project = Project::new(
        "edda: 1\ndatabase: { backend: postgres, postgres: { url_env: EDDA_DATABASE_URL } }\n",
        "http://127.0.0.1:9",
        None,
    );
    std::fs::create_dir_all(project.path().join("migrations")).unwrap();
    std::fs::create_dir_all(project.path().join("transition_migrations")).unwrap();
    std::fs::create_dir_all(project.path().join("finalization_migrations")).unwrap();

    let output = project.run(&["status"]);

    assert_eq!(output.status.code(), Some(9));
    assert!(String::from_utf8_lossy(&output.stderr).contains("unsupported"));
}

/// Against a real D1 database; every table it makes carries the process id and is
/// dropped at the end.
#[test]
#[ignore = "reaches Cloudflare: EDDA_D1_LIVE=1 EDDA_D1_ACCOUNT_ID=.. EDDA_D1_DATABASE=.. CLOUDFLARE_API_TOKEN=.. cargo test --test e2e_d1 -- --include-ignored live"]
fn live_lifecycle_against_a_throwaway_database() {
    if std::env::var("EDDA_D1_LIVE").as_deref() != Ok("1") {
        eprintln!("skipped: EDDA_D1_LIVE is not 1");
        return;
    }
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} must be set"));
    let (account, database, token) = (
        var("EDDA_D1_ACCOUNT_ID"),
        var("EDDA_D1_DATABASE"),
        var(DEFAULT_D1_TOKEN_ENV),
    );
    let suffix = std::process::id();
    let table = format!("edda_live_{suffix}");
    let users = format!("live_users_{suffix}");
    let base = edda::config::DEFAULT_D1_API_BASE;
    let project = Project::new(&d1_config(&account, &database, &table), base, Some(&token));
    let remote = edda::db::d1::http::HttpTransport::connect(base, &account, &database, &token)
        .expect("the throwaway database is reachable");

    project.expect(&["init"], 0);
    remote
        .query(&project.read(&format!("migrations/{MIGRATOR}")))
        .unwrap();
    project.expect(&["create", "add_users"], 0);
    project.append(
        &format!("migrations/{BASE}"),
        &format!("CREATE TABLE {users} (id INTEGER);"),
    );

    let applied = project.run(&["apply"]);
    let status = project.run(&["status", "--fail-on-pending"]);
    remote
        .query(&format!(
            "DROP TABLE IF EXISTS {users}; DROP TABLE IF EXISTS {table};"
        ))
        .expect("clean up the live tables");

    assert_eq!(
        applied.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    assert_eq!(
        status.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
}

/// `blog-drip-dev` as T700 §9 found it: the 2023 prototype's `edda_migrations` (an extra
/// `id` column, `name` only `UNIQUE`) holding its two files, names stored with `.sql`.
/// The files are the prototype's own, wrangler-style headers included.
#[test]
fn blog_drip_prototype_database_is_up_to_date() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("example-migrations/blog-drip/migrations");
    let fake = FakeTransport::new();
    let stub = Stub::d1(fake.clone());
    let project = Project::new(
        &d1_config(ACCOUNT, DATABASE, "edda_migrations"),
        &stub.base,
        Some(TOKEN),
    );
    std::fs::create_dir(project.path().join("migrations")).unwrap();
    std::fs::create_dir(project.path().join("transition_migrations")).unwrap();
    std::fs::create_dir(project.path().join("finalization_migrations")).unwrap();
    for file in [MIGRATOR, "0001_create_drip.sql"] {
        let sql = std::fs::read_to_string(fixture.join(file))
            .unwrap_or_else(|err| panic!("read fixture `{file}`: {err}"));
        std::fs::write(project.path().join("migrations").join(file), &sql).unwrap();
        fake.query(&sql).expect("the prototype's file runs on D1");
    }
    fake.query("INSERT INTO edda_migrations (name) VALUES ('0000_init_migrator.sql'), ('0001_create_drip.sql');")
        .unwrap();

    let status: Value = serde_json::from_str(&project.expect(&["--json", "status"], 0)).unwrap();
    assert_eq!(status["migrations"], serde_json::json!([]), "{status}");
    assert_eq!(status["drift"], serde_json::json!([]), "{status}");
    assert_eq!(status["applied"], 2, "{status}");
    project.expect(&["status", "--fail-on-pending"], 0);
    assert_eq!(project.expect(&["apply"], 0), "nothing to apply");

    project.expect(&["create", "add_tags"], 0);
    project.append(
        "migrations/0002_add_tags.sql",
        "ALTER TABLE drip ADD COLUMN author TEXT;",
    );
    assert_eq!(
        project.expect(&["apply"], 0),
        "applied 0002_add_tags.sql\napplied 1 migration(s)"
    );
    assert_eq!(
        rows(&fake),
        vec![
            row(MIGRATOR, false, false),
            row("0001_create_drip.sql", false, false),
            row("0002_add_tags.sql", false, false),
        ]
    );
}
