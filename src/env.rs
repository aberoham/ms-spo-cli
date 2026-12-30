//! `Env`: everything a command reads from or writes to outside its
//! arguments, injected so that `cli::execute_with` can run a whole command
//! in-process under test.
//!
//! It carries the identity-platform base URL, the credential store, the
//! clock, the browser opener and Ctrl-C.
//! The production `Env` reads no environment variable that could change an
//! endpoint, so the release binary has no path that could send a token to
//! another host.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::fmt;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;
use url::Url;

use crate::redact::{RedactingWriter, Redactor};
use crate::secrets::{CredentialStore, KeyringStore, MemoryStore};

/// The Microsoft identity platform. The device-code and token endpoints
/// are `<tenant>/oauth2/v2.0/devicecode` and `<tenant>/oauth2/v2.0/token`
/// below it.
pub const IDENTITY_BASE: &str = "https://login.microsoftonline.com";

/// Wall-clock time and waiting, injected so that tests control expiry and
/// polling without sleeping.
#[async_trait]
pub trait Clock: Send + Sync {
    /// Wall-clock time, for token expiry stamps.
    fn now(&self) -> Timestamp;
    /// Monotonic time since the clock was made, for deadlines that a change
    /// to the wall clock must not move.
    fn elapsed(&self) -> Duration;
    async fn sleep(&self, duration: Duration);
}

/// Ctrl-C, injected so that tests can interrupt a wait.
#[async_trait]
pub trait Interrupt: Send + Sync {
    /// Returns when the person interrupts the command.
    async fn wait(&self);
}

/// The process's Ctrl-C, through tokio's signal handler. The handler is
/// installed when a command starts, so that an interrupted download can
/// remove its partial file.
#[derive(Debug, Default)]
pub struct CtrlC;

#[async_trait]
impl Interrupt for CtrlC {
    async fn wait(&self) {
        if tokio::signal::ctrl_c().await.is_err() {
            // No handler could be installed: nothing will interrupt.
            std::future::pending::<()>().await;
        }
    }
}

/// An interrupt for tests: it fires when `fire` is called, and stays fired.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct ManualInterrupt {
    fired: std::sync::atomic::AtomicBool,
    notify: tokio::sync::Notify,
}

#[doc(hidden)]
impl ManualInterrupt {
    pub fn fire(&self) {
        self.fired.store(true, std::sync::atomic::Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    /// Wakes only the listeners waiting now, as a real Ctrl-C does: one
    /// made later never sees it.
    pub fn pulse(&self) {
        self.notify.notify_waiters();
    }
}

#[async_trait]
impl Interrupt for ManualInterrupt {
    /// Ends once `fire` has been called, or when `pulse` wakes it while it
    /// waits. `Notify` wakes no waiter without a call, so one wake ends it.
    async fn wait(&self) {
        let notified = self.notify.notified();
        if self.fired.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        notified.await;
    }
}

/// Opens an address in a web browser, for `auth login --browser`.
pub trait BrowserOpener: Send + Sync {
    fn open(&self, url: &Url) -> io::Result<()>;
}

/// The system's default browser, through the platform's own opener:
/// `open` on macOS, the URL protocol handler on Windows, `xdg-open`
/// elsewhere.
#[derive(Debug, Default)]
pub struct SystemBrowser;

impl BrowserOpener for SystemBrowser {
    /// Opens only an `https` address. The program is a fixed one and the
    /// address goes to it as a single argument, never through a shell; the
    /// scheme check keeps a handler that also opens files (Windows'
    /// `FileProtocolHandler`) from being given a path.
    fn open(&self, url: &Url) -> io::Result<()> {
        if url.scheme() != "https" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "only an https address is opened in the browser",
            ));
        }
        let (program, args) = browser_command(url.as_str());
        launch(program, &args)
    }
}

fn browser_command(url: &str) -> (&'static str, Vec<String>) {
    if cfg!(target_os = "macos") {
        ("/usr/bin/open", vec![url.to_owned()])
    } else if cfg!(windows) {
        // The address goes to the handler as one argument, with no shell to
        // read the `&` in its query.
        (
            "rundll32.exe",
            vec!["url.dll,FileProtocolHandler".to_owned(), url.to_owned()],
        )
    } else {
        ("xdg-open", vec![url.to_owned()])
    }
}

/// Runs an opener and waits for it to exit. The program is a literal from
/// `browser_command` (or a test), never a value read at run time. It gets none of this process's
/// standard streams, so nothing it or a browser it starts prints can reach
/// the command's output: under `--json`, stdout must hold one document.
fn launch(program: &'static str, args: &[String]) -> io::Result<()> {
    let status = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("{program} exited with {status}")))
    }
}

/// The opener of an in-memory `Env`: it opens nothing and fails, until a
/// test replaces it with one that plays the browser's part.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct NoBrowser;

impl BrowserOpener for NoBrowser {
    fn open(&self, _url: &Url) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "no browser in this environment",
        ))
    }
}

/// The system clock and tokio's timer.
#[derive(Debug)]
pub struct SystemClock {
    started: tokio::time::Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self {
            started: tokio::time::Instant::now(),
        }
    }
}

#[async_trait]
impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }

    fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

/// A clock for tests: time moves only when a test advances it or a
/// command sleeps, and sleeping returns at once.
#[doc(hidden)]
#[derive(Debug)]
pub struct ManualClock {
    now: Mutex<Timestamp>,
    elapsed: Mutex<Duration>,
    slept: Mutex<Vec<Duration>>,
}

#[doc(hidden)]
impl ManualClock {
    pub fn new(now: Timestamp) -> Self {
        Self {
            now: Mutex::new(now),
            elapsed: Mutex::default(),
            slept: Mutex::default(),
        }
    }

    /// Moves the wall clock and the monotonic clock forward together.
    pub fn advance(&self, duration: Duration) {
        let mut now = self
            .now
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *now = now.saturating_add(duration).unwrap_or(Timestamp::MAX);
        *self
            .elapsed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) += duration;
    }

    /// Every sleep a command asked for, in order.
    pub fn sleeps(&self) -> Vec<Duration> {
        self.slept
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[async_trait]
impl Clock for ManualClock {
    fn now(&self) -> Timestamp {
        *self
            .now
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn elapsed(&self) -> Duration {
        *self
            .elapsed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    async fn sleep(&self, duration: Duration) {
        self.slept
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(duration);
        self.advance(duration);
        tokio::task::yield_now().await;
    }
}

/// The instant an in-memory `Env`'s clock starts at.
#[doc(hidden)]
pub fn test_epoch() -> Timestamp {
    "2026-01-05T09:00:00Z"
        .parse()
        .unwrap_or(Timestamp::UNIX_EPOCH)
}

/// Where the answer to a write's `Apply? [y/N]` is read from.
#[async_trait]
pub trait Input: Send + Sync {
    /// One line, or `None` at the end of input.
    async fn read_line(&self) -> io::Result<Option<String>>;
}

/// The process's standard input, read on a thread that may block.
#[derive(Debug, Default)]
pub struct Stdin;

#[async_trait]
impl Input for Stdin {
    async fn read_line(&self) -> io::Result<Option<String>> {
        tokio::task::spawn_blocking(|| {
            let mut line = String::new();
            Ok((io::stdin().read_line(&mut line)? > 0).then_some(line))
        })
        .await
        .map_err(io::Error::other)?
    }
}

/// Answers for tests, in order, then the end of input.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct ScriptedInput {
    answers: Mutex<VecDeque<String>>,
    reads: std::sync::atomic::AtomicUsize,
}

#[doc(hidden)]
impl ScriptedInput {
    pub fn new(answers: &[&str]) -> Self {
        Self {
            answers: Mutex::new(answers.iter().map(|answer| (*answer).to_owned()).collect()),
            ..Self::default()
        }
    }

    /// How many lines were asked for.
    pub fn reads(&self) -> usize {
        self.reads.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait]
impl Input for ScriptedInput {
    async fn read_line(&self) -> io::Result<Option<String>> {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(self
            .answers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop_front())
    }
}

#[doc(hidden)]
pub struct Env {
    /// Holds every secret seen, for the life of the process.
    pub redactor: Arc<Redactor>,
    /// Standard output, through the redactor.
    pub stdout: RedactingWriter,
    /// Standard error, through the redactor.
    pub stderr: RedactingWriter,
    pub stdin_is_terminal: bool,
    pub stdout_is_terminal: bool,
    pub stderr_is_terminal: bool,
    /// `SPO_CONFIG_DIR`; `None` means the platform default.
    pub config_dir: Option<PathBuf>,
    /// The `SPO_*` variables that set flag defaults, as captured by
    /// `production()`. Commands read flag defaults only from here, never
    /// from the process environment, so an in-process run does not depend
    /// on the shell that started the tests.
    pub vars: BTreeMap<String, OsString>,
    /// The identity platform: `IDENTITY_BASE` in production, a mock origin
    /// in tests.
    pub identity_base: Url,
    /// Where each host's requests really go, for tests: a host name to a
    /// mock server's address. The tool builds, checks and records every URL
    /// with its real host (`contoso.sharepoint.com`), and only the send
    /// itself is moved, so the origin and token rules are the production
    /// ones. `None` in production, which sends to the host named. With a
    /// map, a host missing from it cannot be reached at all.
    #[doc(hidden)]
    pub host_map: Option<BTreeMap<String, Url>>,
    /// For tests, whose hosts are on this computer and use no TLS: they leave
    /// out the system's certificates, which take long to read. `None` in
    /// production. What `HttpClient` sets itself comes after it.
    #[doc(hidden)]
    pub prepare_http: Option<crate::http::PrepareHttp>,
    /// Where tokens persist: the operating-system store in production, a
    /// `MemoryStore` in tests.
    pub credentials: Arc<dyn CredentialStore>,
    pub clock: Arc<dyn Clock>,
    /// The timeout for each identity-platform request: `auth::REQUEST_TIMEOUT`
    /// in production; tests shorten it to exercise a stalled request.
    pub identity_timeout: Duration,
    /// Opens the sign-in address for `auth login --browser`: the system
    /// browser in production, `NoBrowser` in `in_memory()` until a test
    /// sets one that answers the loopback redirect.
    pub browser: Arc<dyn BrowserOpener>,
    /// How long `auth login --browser` waits for the browser:
    /// `auth::BROWSER_TIMEOUT` in production; tests shorten it.
    pub browser_timeout: Duration,
    /// Makes one of `auth login`'s writes fail before it is made, for tests
    /// of a sign-in that stops part way. Always `None` in production.
    #[doc(hidden)]
    pub login_write_fault: Option<LoginWrite>,
    /// The per-account locks that serialise login, logout and refresh
    /// commits across processes. `None` in `in_memory()` until a test sets
    /// them.
    pub account_locks: Option<crate::secrets::AccountLocks>,
    /// Ctrl-C while a command runs: the process's own in
    /// production, a `ManualInterrupt` that never fires in `in_memory()`.
    pub interrupt: Arc<dyn Interrupt>,
    /// The trace this run opened for `--trace`, kept so that the run can
    /// end with its summary. `None` until a command opens one.
    pub trace: Option<Arc<crate::trace::TraceSink>>,
    /// Where a person approves a write.
    pub input: Arc<dyn Input>,
    /// A write was sent and not refused, so this run may have changed the
    /// tenant, whatever happens to its output.
    pub sent_write: bool,
    /// Undoes what a command left half done, and says what came of it. It
    /// runs when the command fails or is interrupted before `sent_write`.
    pub cleanup: Option<Cleanup>,
    /// What a plan of several requests did so far, printed when Ctrl-C ends
    /// the command before its report.
    pub unfinished: Option<crate::safety::Unfinished>,
}

pub type Cleanup = std::pin::Pin<Box<dyn std::future::Future<Output = String> + Send>>;

/// One of the writes that store a sign-in, in the order they are made.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginWrite {
    Credential,
    AccountFile,
    Config,
}

/// The environment variables that give flags their defaults.
pub const FLAG_VARIABLES: &[&str] = &[
    "SPO_JSON",
    "SPO_RESULTS_ONLY",
    "SPO_PLAIN",
    "SPO_SELECT",
    "SPO_ACCOUNT",
    "SPO_NO_INPUT",
    "SPO_VERBOSE",
    "SPO_TIMEOUT",
    "SPO_TRACE_DIR",
    "SPO_WRAP_UNTRUSTED",
    "SPO_CLIENT_ID",
    "SPO_TENANT_ID",
    "SPO_TENANT_HOST",
    "SPO_CA_BUNDLE",
    "SPO_NO_WRITE",
];

impl fmt::Debug for Env {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Env")
            .field("redactor", &self.redactor)
            .field("stdin_is_terminal", &self.stdin_is_terminal)
            .field("stdout_is_terminal", &self.stdout_is_terminal)
            .field("stderr_is_terminal", &self.stderr_is_terminal)
            .field("config_dir", &self.config_dir)
            // Names only: a value could be anything a user pasted.
            .field("vars", &self.vars.keys().collect::<Vec<_>>())
            .field("identity_base", &self.identity_base.as_str())
            .finish_non_exhaustive()
    }
}

impl Env {
    /// The process's own streams and terminal state.
    pub fn production() -> Self {
        let redactor = Arc::new(Redactor::new());
        Self {
            stdout: RedactingWriter::new(Box::new(io::stdout()), redactor.clone()),
            stderr: RedactingWriter::new(Box::new(io::stderr()), redactor.clone()),
            redactor,
            stdin_is_terminal: io::stdin().is_terminal(),
            stdout_is_terminal: io::stdout().is_terminal(),
            stderr_is_terminal: io::stderr().is_terminal(),
            config_dir: std::env::var_os("SPO_CONFIG_DIR")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from),
            vars: FLAG_VARIABLES
                .iter()
                .filter_map(|name| std::env::var_os(name).map(|value| ((*name).to_owned(), value)))
                .collect(),
            identity_base: production_identity_base(),
            host_map: None,
            prepare_http: None,
            credentials: Arc::new(KeyringStore),
            clock: Arc::new(SystemClock::default()),
            identity_timeout: crate::auth::REQUEST_TIMEOUT,
            browser: Arc::new(SystemBrowser),
            browser_timeout: crate::auth::BROWSER_TIMEOUT,
            login_write_fault: None,
            account_locks: crate::secrets::AccountLocks::production(),
            interrupt: Arc::new(CtrlC),
            trace: None,
            input: Arc::new(Stdin),
            sent_write: false,
            cleanup: None,
            unfinished: None,
        }
    }

    /// An `Env` whose stdout and stderr are kept in memory, with no
    /// terminal attached and no `SPO_*` variables set, for in-process
    /// tests.
    #[doc(hidden)]
    pub fn in_memory() -> (Self, Captured) {
        let captured = Captured::default();
        let env = Self::with_writers(
            Box::new(captured.stdout.clone()),
            Box::new(captured.stderr.clone()),
        );
        (env, captured)
    }

    /// An `Env` over the given streams, with no terminal attached, no
    /// `SPO_*` variables set, an empty in-memory credential store, a
    /// manual clock at `test_epoch()`, and hosts that cannot be reached until
    /// a test points them at mocks.
    #[doc(hidden)]
    pub fn with_writers(stdout: Box<dyn Write + Send>, stderr: Box<dyn Write + Send>) -> Self {
        let redactor = Arc::new(Redactor::new());
        Self {
            stdout: RedactingWriter::new(stdout, redactor.clone()),
            stderr: RedactingWriter::new(stderr, redactor.clone()),
            redactor,
            stdin_is_terminal: false,
            stdout_is_terminal: false,
            stderr_is_terminal: false,
            config_dir: None,
            vars: BTreeMap::new(),
            identity_base: unreachable_identity_base(),
            host_map: Some(BTreeMap::new()),
            prepare_http: None,
            credentials: Arc::new(MemoryStore::default()),
            clock: Arc::new(ManualClock::new(test_epoch())),
            identity_timeout: crate::auth::REQUEST_TIMEOUT,
            browser: Arc::new(NoBrowser),
            browser_timeout: crate::auth::BROWSER_TIMEOUT,
            login_write_fault: None,
            account_locks: None,
            interrupt: Arc::new(ManualInterrupt::default()),
            trace: None,
            input: Arc::new(ScriptedInput::default()),
            sent_write: false,
            cleanup: None,
            unfinished: None,
        }
    }
}

fn production_identity_base() -> Url {
    // A constant that parses; the test below proves it.
    Url::parse(IDENTITY_BASE).unwrap_or_else(|_| unreachable_identity_base())
}

/// A host under the reserved `.example` domain (RFC 2606), which a test
/// must replace with a mock origin.
fn unreachable_identity_base() -> Url {
    Url::parse("http://identity-unset.example")
        .unwrap_or_else(|_| unreachable!("a valid URL literal"))
}

/// The streams of an in-memory `Env`, readable after the command ends.
#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct Captured {
    pub stdout: SharedBuffer,
    pub stderr: SharedBuffer,
}

#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

impl SharedBuffer {
    pub fn bytes(&self) -> Vec<u8> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes()).into_owned()
    }
}

impl Write for SharedBuffer {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_endpoints_are_the_identity_platform() {
        assert_eq!(
            production_identity_base().as_str(),
            "https://login.microsoftonline.com/"
        );
        assert!(Env::production().host_map.is_none());
        assert!(Env::production().prepare_http.is_none());
    }

    #[tokio::test]
    async fn the_manual_clock_moves_only_when_told_or_slept() {
        let clock = ManualClock::new(test_epoch());
        assert_eq!(clock.now(), test_epoch());
        clock.sleep(Duration::from_secs(5)).await;
        clock.advance(Duration::from_secs(1));
        assert_eq!(clock.now(), test_epoch() + Duration::from_secs(6));
        assert_eq!(clock.sleeps(), [Duration::from_secs(5)]);
    }

    #[cfg(unix)]
    #[test]
    fn an_opener_gets_none_of_the_commands_streams() {
        // Each stream must be a character device that is not a terminal:
        // /dev/null. An inherited stream is a terminal, or a pipe under CI.
        let check = "for fd in 0 1 2; do if [ -t $fd ]; then exit 3; fi; done; \
                     [ -c /dev/stdin ] && [ -c /dev/stdout ] && [ -c /dev/stderr ] || exit 4";
        launch("/bin/sh", &["-c".to_owned(), check.to_owned()]).unwrap();
        let failed = launch("/bin/sh", &["-c".to_owned(), "exit 7".to_owned()]).unwrap_err();
        assert!(
            failed.to_string().contains("/bin/sh exited with"),
            "{failed}"
        );
    }

    #[test]
    fn the_system_browser_opens_only_https_addresses() {
        for refused in [
            "file:///etc/passwd",
            "http://login.microsoftonline.com/x",
            "javascript:alert(1)",
        ] {
            let error = SystemBrowser
                .open(&Url::parse(refused).unwrap())
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{refused}");
        }
    }

    #[test]
    fn the_opener_passes_the_address_as_one_argument() {
        let url = "https://login.microsoftonline.com/x/oauth2/v2.0/authorize?a=1&b=2";
        let (program, args) = browser_command(url);
        assert_eq!(args.last().map(String::as_str), Some(url));
        if cfg!(target_os = "macos") {
            assert_eq!(program, "/usr/bin/open");
        }
    }

    #[test]
    fn the_debug_form_names_flag_variables_without_their_values() {
        let (mut env, _) = Env::in_memory();
        env.redactor.register("canary-plain-0001");
        env.vars
            .insert("SPO_PLAIN".into(), "canary-plain-0001".into());
        let shown = format!("{env:?}");
        assert!(shown.contains("SPO_PLAIN"), "{shown}");
        assert!(!shown.contains("canary"), "{shown}");
    }
}
