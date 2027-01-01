//! A local HTTP server standing in for the Cloudflare D1 API (Tech Note 5), shared by
//! `d1_http` and `e2e_d1`. One thread, one request per connection, no network.

#![allow(dead_code)]

use edda::db::d1::Transport;
use edda::db::d1::fake::FakeTransport;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

pub const ACCOUNT: &str = "acct-123";
pub const TOKEN: &str = "stub-secret-token-9f2c";
pub const DATABASE: &str = "app";
pub const UUID: &str = "uuid-app";

/// One request as the stub saw it.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Recorded {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or(&self.target)
    }

    pub fn query_param(&self, key: &str) -> Option<String> {
        let (_, query) = self.target.split_once('?')?;
        query.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            (k == key).then(|| v.to_string())
        })
    }
}

type Handler = dyn Fn(&Recorded) -> (u16, String) + Send;

pub struct Stub {
    pub base: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl Stub {
    /// Serve every request with `handler`, which returns status and JSON body.
    pub fn spawn(handler: impl Fn(&Recorded) -> (u16, String) + Send + 'static) -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local port");
        let base = format!("http://{}/client/v4", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let handler: Box<Handler> = Box::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if let Some(request) = read_request(&stream) {
                    let (status, body) = handler(&request);
                    seen.lock().unwrap().push(request);
                    write_response(stream, status, &body);
                }
            }
        });
        Stub { base, requests }
    }

    /// A D1 API for [`ACCOUNT`]/[`TOKEN`] holding `app` and `app-dev`, whose `app`
    /// database is `fake`.
    pub fn d1(fake: FakeTransport) -> Stub {
        Stub::spawn(move |request| serve_d1(&fake, request))
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

fn serve_d1(fake: &FakeTransport, request: &Recorded) -> (u16, String) {
    if request.header("authorization") != Some(&format!("Bearer {TOKEN}")) {
        return error(401, 10000, "Authentication error");
    }
    let databases = format!("/client/v4/accounts/{ACCOUNT}/d1/database");
    let query = format!("{databases}/{UUID}/query");
    match (request.method.as_str(), request.path()) {
        ("GET", path) if path == databases => {
            let filter = request.query_param("name").unwrap_or_default();
            let result: Vec<Value> = [(UUID, DATABASE), ("uuid-app-dev", "app-dev")]
                .into_iter()
                .filter(|(_, name)| name.contains(&filter))
                .map(|(uuid, name)| json!({"uuid": uuid, "name": name}))
                .collect();
            ok(json!(result))
        }
        ("POST", path) if path == query => {
            let sql = serde_json::from_str::<Value>(&request.body)
                .ok()
                .and_then(|body| body["sql"].as_str().map(str::to_string))
                .unwrap_or_default();
            match fake.query(&sql) {
                Ok(results) => ok(json!(
                    results
                        .into_iter()
                        .map(|r| json!({"success": true, "results": r.rows, "meta": {}}))
                        .collect::<Vec<_>>()
                )),
                Err(err) => error(400, 7500, &err.message),
            }
        }
        ("POST", path) if path.starts_with(&databases) => {
            error(404, 7404, "The database could not be found")
        }
        _ => error(404, 7000, "No route for that URI"),
    }
}

pub fn ok(result: Value) -> (u16, String) {
    (
        200,
        json!({"success": true, "errors": [], "messages": [], "result": result}).to_string(),
    )
}

pub fn error(status: u16, code: i64, message: &str) -> (u16, String) {
    (
        status,
        json!({"success": false, "errors": [{"code": code, "message": message}], "result": []})
            .to_string(),
    )
}

fn read_request(stream: &TcpStream) -> Option<Recorded> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();

    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).ok()?;
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((key, value)) = header.split_once(':') {
            headers.push((key.trim().to_string(), value.trim().to_string()));
        }
    }

    let length = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(Recorded {
        method,
        target,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn write_response(mut stream: TcpStream, status: u16, body: &str) {
    let response = format!(
        "HTTP/1.1 {status} Stub\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).ok();
    stream.flush().ok();
}
