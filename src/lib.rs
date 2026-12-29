//! The library behind the `spo` binary. It exists for the binary and its
//! tests and is not a stable API. `cli::execute_with` and `env::Env` are the
//! in-process test harness.

pub mod auth;
pub mod capability;
pub mod certificate;
pub mod cli;
pub mod commands;
pub mod config;
pub mod env;
pub mod error;
pub mod hosts;
pub mod http;
pub mod model;
pub mod odata;
pub mod origin;
pub mod output;
pub mod path;
pub mod quiet;
pub mod redact;
pub mod routes;
pub mod safety;
pub mod secrets;
pub mod surface;
pub mod token;
pub mod trace;
pub mod transfer;
