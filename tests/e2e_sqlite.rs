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
//! SQLite only: D1 has its own target, `e2e_d1`, and Postgres is a `[future]` backend
//! (Req 5, A10) whose suite lands with it (Tech Note 4).

mod common;
mod e2e;
