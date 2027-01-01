//! T702: the D1 HTTP transport against a local stub (no network).

mod d1_stub;

use d1_stub::{ACCOUNT, DATABASE, Stub, TOKEN, UUID, error, ok};
use edda::db::d1::Transport;
use edda::db::d1::fake::FakeTransport;
use edda::db::d1::http::HttpTransport;
use edda::error::{Error, ErrorCode};
use serde_json::{Value, json};

fn connect(stub: &Stub, database: &str) -> Result<HttpTransport, Error> {
    HttpTransport::connect(&stub.base, ACCOUNT, database, TOKEN)
}

fn assert_backend_error_without_token(err: &Error) {
    assert_eq!(err.code, ErrorCode::E_BACKEND, "{err}");
    assert!(!err.to_string().contains(TOKEN), "token in Display: {err}");
    assert!(
        !format!("{err:?}").contains(TOKEN),
        "token in Debug: {err:?}"
    );
}

#[test]
fn sends_bearer_token_and_json() {
    let stub = Stub::d1(FakeTransport::new());
    let transport = connect(&stub, DATABASE).unwrap();

    let results = transport.query("SELECT 41 + 1 AS answer").unwrap();

    assert_eq!(results[0].rows[0]["answer"], 42);
    let query = stub.requests().pop().unwrap();
    assert_eq!(query.method, "POST");
    assert_eq!(
        query.header("authorization"),
        Some(format!("Bearer {TOKEN}").as_str())
    );
    let body: Value = serde_json::from_str(&query.body).unwrap();
    assert_eq!(body["sql"], "SELECT 41 + 1 AS answer");
}

#[test]
fn resolves_name_to_uuid_once() {
    let stub = Stub::d1(FakeTransport::new());
    let transport = connect(&stub, DATABASE).unwrap();
    transport.query("SELECT 1").unwrap();
    transport.query("SELECT 2").unwrap();

    let requests = stub.requests();
    let lookups = requests.iter().filter(|r| r.method == "GET").count();
    let queries: Vec<_> = requests.iter().filter(|r| r.method == "POST").collect();
    assert_eq!(lookups, 1);
    assert_eq!(queries.len(), 2);
    assert!(
        queries[0].path().ends_with(&format!("/{UUID}/query")),
        "{}",
        queries[0].target
    );
}

#[test]
fn lookup_requires_exact_name() {
    let only_dev = Stub::spawn(|_| ok(json!([{"uuid": "u-dev", "name": "app-dev"}])));
    let err = connect(&only_dev, "app").unwrap_err();
    assert_backend_error_without_token(&err);
    assert!(err.message.contains("`app`"), "{err}");

    let both = Stub::spawn(|request| {
        if request.method == "GET" {
            ok(json!([{"uuid": "u-dev", "name": "app-dev"}, {"uuid": "u-app", "name": "app"}]))
        } else {
            ok(json!([{"success": true, "results": [], "meta": {}}]))
        }
    });
    connect(&both, "app").unwrap().query("SELECT 1").unwrap();
    assert!(
        both.requests()
            .last()
            .unwrap()
            .path()
            .ends_with("/u-app/query")
    );
}

#[test]
fn unknown_database_is_e_backend() {
    let stub = Stub::spawn(|_| ok(json!([])));
    let err = connect(&stub, "missing_db").unwrap_err();
    assert_backend_error_without_token(&err);
    assert!(err.message.contains("missing_db"), "{err}");
}

#[test]
fn status_401_and_403_are_distinct_e_backend() {
    let unauthorized = Stub::spawn(|_| error(401, 10000, "Authentication error"));
    let forbidden = Stub::spawn(|_| error(403, 10000, "Forbidden"));

    let e401 = connect(&unauthorized, DATABASE).unwrap_err();
    let e403 = connect(&forbidden, DATABASE).unwrap_err();

    assert_backend_error_without_token(&e401);
    assert_backend_error_without_token(&e403);
    assert_ne!(e401.message, e403.message);
    assert!(e401.message.contains("database.d1.account_id"), "{e401}");
    assert!(e403.message.contains("permission"), "{e403}");
}

#[test]
fn unreachable_host_is_e_backend() {
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let base = format!("http://127.0.0.1:{port}/client/v4");

    let err = HttpTransport::connect(&base, ACCOUNT, DATABASE, TOKEN).unwrap_err();

    assert_backend_error_without_token(&err);
    assert!(err.message.contains(&format!("127.0.0.1:{port}")), "{err}");
}

#[test]
fn a_rejected_statement_carries_d1_message() {
    let stub = Stub::d1(FakeTransport::new());
    let transport = connect(&stub, DATABASE).unwrap();

    let err = transport.query("INSERT INTO nope VALUES (1)").unwrap_err();

    assert_backend_error_without_token(&err);
    assert!(err.message.contains("no such table"), "{err}");
    assert!(err.message.contains("INSERT INTO nope"), "{err}");
}

#[test]
fn a_wrong_uuid_is_not_found() {
    let stub = Stub::spawn(|request| {
        if request.method == "GET" {
            ok(json!([{"uuid": "gone", "name": "app"}]))
        } else {
            error(404, 7404, "The database gone could not be found")
        }
    });
    let err = connect(&stub, DATABASE)
        .unwrap()
        .query("SELECT 1")
        .unwrap_err();
    assert_backend_error_without_token(&err);
    assert!(err.message.contains("`app` was not found"), "{err}");
}

#[test]
fn token_is_never_printed_in_debug_of_the_transport() {
    let stub = Stub::d1(FakeTransport::new());
    let transport = connect(&stub, DATABASE).unwrap();
    assert!(!format!("{transport:?}").contains(TOKEN));
}
