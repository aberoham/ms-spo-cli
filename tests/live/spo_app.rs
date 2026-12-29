//! `spo` as an app, with its tokens in memory only: this build can then be
//! tried on a tenant made for tests without the system's credential store,
//! which would ask for a password after each build. `tests/live/README.md`
//! says how to use it.
//!
//! `SPO_LIVE_CERTIFICATE` is the PEM file. The ids and the host come from
//! `SPO_CLIENT_ID`, `SPO_TENANT_ID` and `SPO_TENANT_HOST`.

use std::io::Write;
use std::sync::Arc;

use ms_spo_cli::cli::execute_with;
use ms_spo_cli::env::Env;
use ms_spo_cli::redact::RedactingWriter;
use ms_spo_cli::secrets::{CredentialStore, MemoryStore};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let certificate = std::env::var("SPO_LIVE_CERTIFICATE").expect("SPO_LIVE_CERTIFICATE");
    let store: Arc<dyn CredentialStore> = Arc::new(MemoryStore::default());
    let config = std::env::temp_dir().join(format!("spo-app-{}", std::process::id()));
    let env = |quiet: bool| {
        let mut env = Env::production();
        env.credentials = store.clone();
        env.config_dir = Some(config.clone());
        // Whatever account it names is not in this store.
        env.vars.remove("SPO_ACCOUNT");
        if quiet {
            let sink = || Box::new(std::io::sink());
            env.stdout = RedactingWriter::new(sink(), env.redactor.clone());
        }
        env
    };
    let login = ["spo", "auth", "login", "--access", "admin", "--certificate"];
    // The recorder is a proxy, and is to see only the command itself.
    let proxy = std::env::var_os("HTTPS_PROXY");
    std::env::remove_var("HTTPS_PROXY");
    let mut code = execute_with(
        env(true),
        login.iter().copied().chain([certificate.as_str()]),
    )
    .await
    .exit_code;
    if let Some(proxy) = proxy {
        std::env::set_var("HTTPS_PROXY", proxy);
    }
    if code == 0 {
        code = execute_with(env(false), std::env::args_os())
            .await
            .exit_code;
    }
    if let Err(error) = std::fs::remove_dir_all(&config) {
        let _ = writeln!(std::io::stderr(), "{}: {error}", config.display());
    }
    std::process::exit(code);
}
