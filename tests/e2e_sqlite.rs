//! End-to-end suite against the real `edda` binary and real SQLite files (Req 7, 8, 15).
//!
//! This is its own cargo test target so it can run apart from the unit tests:
//!
//! ```sh
//! cargo test --lib                 # unit tests only
//! cargo test --test e2e_sqlite     # end-to-end suite only
//! cargo test                       # everything
//! ```
//!
//! SQLite only: Postgres and D1 are `[future]` backends (Req 5/6, A10), so their E2E
//! suites land together with their backends (Tech Note 4/5).

mod common;
mod e2e;
