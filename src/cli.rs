//! The command line: global options, dispatch, and the printer that turns a
//! command's `Outcome` or error into output and an exit code.
//!
//! The driver is adapted from `ms-spo-cli` (`src/cli.rs`).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use clap::{error::ErrorKind, Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use serde_json::{json, Value};

use crate::capability;
use crate::commands::{self, Session};
use crate::env::Env;
use crate::error::{describe_wait, Result, SpoError};
use crate::http::{HttpClient, DEFAULT_TIMEOUT, MAX_TIMEOUT_SECONDS};
use crate::output::{
    error_value, interrupted_value, sanitize, sanitize_multiline, untrusted_error_value,
    OutputFormat, OutputOptions,
};
use crate::safety::{self, Approval};

/// The command line. Clap never reads the process environment here: flag
/// defaults come from `Env::vars` (see `FlagDefaults`).
#[derive(Debug, Clone, Parser)]
#[command(
    name = "spo",
    // Fixed, so usage reads `spo` and not `spo.exe` on Windows.
    bin_name = "spo",
    about = "SharePoint Online from the terminal: find out what your account can do, read and \
change files, lists, sharing and permissions, and administer sites and the tenant. Every change is \
shown as a plan and needs approval",
    // `--version` and `-V` print what `spo version` prints (version_line).
    version = VERSION,
    propagate_version = true,
    after_help = "\
Examples:
  spo auth login --client-id <application-client-id> --tenant-id <tenant-id>
  spo doctor
  spo doctor --site /sites/finance
  spo site list finance
  spo file list '/sites/finance/Shared Documents'
  spo file download '/sites/finance/Shared Documents/Q1 report.xlsx' --out .
  spo folder create '/sites/finance/Shared Documents/2027' --dry-run

A plan has a digest, and --expect-digest takes it. To approve exactly the plan that you read:
  spo folder create '/sites/finance/Shared Documents/2027' --dry-run --json
      (changes nothing; the digest is at results.plan.digest, and the plan as text has a line 'digest')
  spo folder create '/sites/finance/Shared Documents/2027' --yes --expect-digest <digest>
      (sends the change if the plan made now has that digest; a plan that differs is not sent, exit 3)

A library has a title and a path, which can differ: the library with the title Documents is at the path \
'Shared Documents'.
  A path:   what the file, folder, link and access commands act on: '/sites/finance/Shared Documents'
  A title:  LIST of 'list get', 'list fields' and the item commands, --list and --library: Documents

Exit codes: 0 success, 1 failure, 3 change not applied, 4 finished but incomplete or not \
verified, 130 interrupted.",
    next_help_heading = "Global Options"
)]
struct Cli {
    #[command(flatten)]
    globals: GlobalArgs,
    #[command(subcommand)]
    command: Command,
}

/// The options every command takes.
#[derive(Debug, Clone, Args)]
#[command(next_help_heading = "Global Options")]
struct GlobalArgs {
    #[arg(
        long,
        global = true,
        help = "Print JSON, as {\"results\": ..., \"count\": ...} [env: SPO_JSON=true]"
    )]
    json: bool,
    #[arg(
        long,
        global = true,
        help = "With --json, print the results without the {results, count} envelope \
[env: SPO_RESULTS_ONLY=true]"
    )]
    results_only: bool,
    #[arg(
        long,
        global = true,
        help = "Print lists as tab-separated values with no header row [env: SPO_PLAIN=true]"
    )]
    plain: bool,
    #[arg(
        long,
        global = true,
        value_name = "COLS",
        help = "Table or --plain columns to print, by header name, comma-separated \
[env: SPO_SELECT]"
    )]
    select: Option<String>,
    #[arg(
        long,
        global = true,
        value_name = "EMAIL",
        help = "Stored account to use, by its address or the upn recorded at sign-in, ignoring \
case (default: the default account) [env: SPO_ACCOUNT]"
    )]
    account: Option<String>,
    #[arg(
        long,
        global = true,
        help = "Never prompt; a command that needs input fails instead [env: SPO_NO_INPUT=true]"
    )]
    no_input: bool,
    #[arg(
        short,
        long,
        global = true,
        help = "Log each request and token refresh on stderr, without secrets, and say when a list has no total to compare [env: SPO_VERBOSE=true]"
    )]
    verbose: bool,
    #[arg(
        long,
        global = true,
        value_name = "SECS",
        help = "Timeout for each request, and for each wait for data in a download; 0 means 60, at most 600 \
[env: SPO_TIMEOUT]"
    )]
    timeout: Option<String>,
    #[arg(
        long,
        global = true,
        value_name = "DIR",
        help = "Record each request and answer as a JSON file in DIR, without tokens or \
request headers; the files hold tenant data [env: SPO_TRACE_DIR]"
    )]
    trace: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "In JSON, wrap text that tenant users wrote (names, titles, descriptions, paths, \
addresses) in [UNTRUSTED:<id>] markers [env: SPO_WRAP_UNTRUSTED=true]"
    )]
    wrap_untrusted: bool,
    #[arg(
        long,
        global = true,
        value_name = "FILE",
        help = "Trust the certificates in this PEM file besides the system's, for a proxy that \
inspects TLS [env: SPO_CA_BUNDLE]"
    )]
    ca_bundle: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "Refuse every command that changes the tenant [env: SPO_NO_WRITE=true]"
    )]
    no_write: bool,
    #[arg(
        long,
        global = true,
        help = "For a command that changes the tenant: show the plan and change nothing, even with \
--yes"
    )]
    dry_run: bool,
    #[arg(long, global = true, help = "Approve the change without being asked")]
    yes: bool,
    #[arg(
        long,
        global = true,
        value_name = "DIGEST",
        help = "Send the change only if its plan has this digest, which --dry-run shows; it still \
needs approval"
    )]
    expect_digest: Option<String>,
}

#[derive(Debug, Clone, Subcommand)]
enum Command {
    #[command(about = "Sign in, refresh, check, list and sign out accounts")]
    Auth {
        #[command(subcommand)]
        command: commands::auth::AuthCommand,
    },
    #[command(
        about = "Show what this account can do, and what stops it",
        long_about = commands::doctor::LONG_ABOUT,
        after_help = commands::doctor::EXAMPLES
    )]
    Doctor(commands::doctor::DoctorArgs),
    #[command(about = "Find sites, and look at one and at its administrators")]
    Site {
        #[command(subcommand)]
        command: commands::site::SiteCommand,
    },
    #[command(about = "List, look at, download, upload, rename, move, copy and delete files")]
    File {
        #[command(subcommand)]
        command: commands::file::FileCommand,
    },
    #[command(about = "Create and delete folders")]
    Folder {
        #[command(subcommand)]
        command: commands::folder::FolderCommand,
    },
    #[command(about = "Show the lists of a site and their columns")]
    List {
        #[command(subcommand)]
        command: commands::list::ListCommand,
    },
    #[command(about = "Read and change the rows of a list")]
    Item {
        #[command(subcommand)]
        command: commands::item::ItemCommand,
    },
    #[command(
        about = "Search files, folders, rows, lists and sites",
        long_about = commands::search::LONG_ABOUT,
        after_help = commands::search::EXAMPLES
    )]
    Search(commands::search::SearchArgs),
    #[command(about = "List, restore, or delete for good, what is in the recycle bin of a site")]
    RecycleBin {
        #[command(subcommand)]
        command: commands::recycle_bin::RecycleBinCommand,
    },
    #[command(about = "Show the SharePoint groups of a site, and change who is in them")]
    Group {
        #[command(subcommand)]
        command: commands::group::GroupCommand,
    },
    #[command(about = "Show, create and revoke sharing links")]
    Link {
        #[command(subcommand)]
        command: commands::link::LinkCommand,
    },
    #[command(
        about = "Show who may do what, give and take away roles, and break or restore inheritance",
        long_about = commands::access::ABOUT
    )]
    Access {
        #[command(subcommand)]
        command: commands::access::AccessCommand,
    },
    #[command(about = "Tenant administration; needs a tenant role")]
    Admin {
        #[command(subcommand)]
        command: commands::admin::AdminCommand,
    },
    #[command(about = "Print the version, commit and build target")]
    Version,
}

/// Defaults for flags, from the `SPO_*` variables in `Env::vars`. The
/// boolean ones accept `true` or `false`, and an empty or unset variable
/// is `false`. The text ones are taken as given; an empty one is unset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FlagDefaults {
    json: bool,
    results_only: bool,
    plain: bool,
    no_input: bool,
    verbose: bool,
    wrap_untrusted: bool,
    select: Option<String>,
    account: Option<String>,
    timeout: Option<String>,
    trace_dir: Option<String>,
    client_id: Option<String>,
    tenant_id: Option<String>,
    tenant_host: Option<String>,
    ca_bundle: Option<String>,
    no_write: bool,
}

impl FlagDefaults {
    fn from_vars(vars: &BTreeMap<String, OsString>) -> std::result::Result<Self, String> {
        let flag = |name: &str| match vars.get(name) {
            None => Ok(false),
            Some(value) if value.is_empty() || value == "false" => Ok(false),
            Some(value) if value == "true" => Ok(true),
            Some(_) => Err(format!("{name} must be true or false")),
        };
        let text = |name: &str| match vars.get(name) {
            None => Ok(None),
            Some(value) => match value.to_str() {
                Some(text) if text.trim().is_empty() => Ok(None),
                Some(text) => Ok(Some(text.trim().to_owned())),
                None => Err(format!("{name} is not valid UTF-8")),
            },
        };
        Ok(Self {
            json: flag("SPO_JSON")?,
            results_only: flag("SPO_RESULTS_ONLY")?,
            plain: flag("SPO_PLAIN")?,
            no_input: flag("SPO_NO_INPUT")?,
            verbose: flag("SPO_VERBOSE")?,
            wrap_untrusted: flag("SPO_WRAP_UNTRUSTED")?,
            select: text("SPO_SELECT")?,
            account: text("SPO_ACCOUNT")?,
            timeout: text("SPO_TIMEOUT")?,
            trace_dir: text("SPO_TRACE_DIR")?,
            client_id: text("SPO_CLIENT_ID")?,
            tenant_id: text("SPO_TENANT_ID")?,
            tenant_host: text("SPO_TENANT_HOST")?,
            ca_bundle: text("SPO_CA_BUNDLE")?,
            no_write: flag("SPO_NO_WRITE")?,
        })
    }
}

/// The global settings a command reads, after flags and their variables
/// are combined.
#[derive(Debug, Clone, Default)]
pub struct Globals {
    pub account: Option<String>,
    pub no_input: bool,
    pub verbose: bool,
    /// The per-request timeout, already resolved (`0` is the default).
    pub timeout: Duration,
    pub trace_dir: Option<PathBuf>,
    pub ca_bundle: Option<PathBuf>,
    pub client_id: Option<String>,
    pub tenant_id: Option<String>,
    pub tenant_host: Option<String>,
    pub no_write: bool,
    /// What decides about a change.
    pub approval: Approval,
}

impl Globals {
    /// An explicit flag wins over its variable. An explicit flag that is
    /// blank is an error, never a fall back to the variable or the
    /// default: `--account "$unset"` must not act on the default account.
    fn new(cli: &GlobalArgs, defaults: &FlagDefaults) -> Result<Self> {
        let path = |flag: &str, given: &Option<PathBuf>, default: &Option<String>| {
            Ok::<_, SpoError>(match given {
                Some(path) if path.to_string_lossy().trim().is_empty() => {
                    return Err(SpoError::message(format!(
                        "{flag} was given an empty value"
                    )))
                }
                Some(path) => Some(path.clone()),
                None => default.as_deref().map(PathBuf::from),
            })
        };
        Ok(Self {
            account: match cli.account.as_deref() {
                Some(value) => Some(explicit("--account", value)?),
                None => defaults.account.clone(),
            },
            no_input: cli.no_input || defaults.no_input,
            verbose: cli.verbose || defaults.verbose,
            timeout: match cli.timeout.as_deref() {
                Some(value) => request_timeout("--timeout", &explicit("--timeout", value)?)?,
                None => match defaults.timeout.as_deref() {
                    Some(value) => request_timeout("SPO_TIMEOUT", value)?,
                    None => DEFAULT_TIMEOUT,
                },
            },
            trace_dir: path("--trace", &cli.trace, &defaults.trace_dir)?,
            ca_bundle: path("--ca-bundle", &cli.ca_bundle, &defaults.ca_bundle)?,
            client_id: defaults.client_id.clone(),
            tenant_id: defaults.tenant_id.clone(),
            tenant_host: defaults.tenant_host.clone(),
            no_write: cli.no_write || defaults.no_write,
            approval: Approval {
                dry_run: cli.dry_run,
                yes: cli.yes,
                no_input: cli.no_input || defaults.no_input,
                expect_digest: cli
                    .expect_digest
                    .as_deref()
                    .map(safety::expected_digest)
                    .transpose()?,
            },
        })
    }

    /// The run's HTTP client, for sign-in and for everything else.
    pub fn http(&self, env: &Env) -> Result<HttpClient> {
        HttpClient::prepared(self.ca_bundle.as_deref(), env.prepare_http)
    }
}

/// A per-request timeout in whole seconds: `0` means the default of
/// 60, and at most `MAX_TIMEOUT_SECONDS`.
fn request_timeout(name: &str, value: &str) -> Result<Duration> {
    match value.trim().parse::<u64>() {
        Ok(0) => Ok(DEFAULT_TIMEOUT),
        Ok(seconds) if seconds <= MAX_TIMEOUT_SECONDS => Ok(Duration::from_secs(seconds)),
        _ => Err(SpoError::message(format!(
            "{name} must be a whole number of seconds from 0 to {MAX_TIMEOUT_SECONDS}"
        ))),
    }
}

/// The trimmed value of a flag given on the command line, refused when
/// blank.
pub fn explicit(flag: &str, value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(SpoError::message(format!(
            "{flag} was given an empty value; pass a value or leave the flag out"
        )));
    }
    Ok(value.to_owned())
}

/// `word` when it is exactly `--` and the long name of a flag of some
/// command in the tree, compared with the tree's own names.
fn known_long_flag(word: &str) -> Option<String> {
    fn walk(command: &clap::Command, word: &str) -> Option<String> {
        command
            .get_arguments()
            .filter_map(clap::Arg::get_long)
            .map(|long| format!("--{long}"))
            .find(|flag| flag == word)
            .or_else(|| {
                command
                    .get_subcommands()
                    .find_map(|subcommand| walk(subcommand, word))
            })
    }
    // Building adds Clap's own `--help` and `--version`.
    let mut tree = command();
    tree.build();
    walk(&tree, word)
}

/// The whole Clap tree, with each command's declared needs at the end of
/// its help.
#[doc(hidden)]
pub fn command() -> clap::Command {
    fn add(command: clap::Command, path: &[&str], text: &str) -> clap::Command {
        match path {
            [] => {
                let examples = command
                    .get_after_help()
                    .map(|help| format!("{help}\n\n"))
                    .unwrap_or_default();
                command.after_help(format!("{examples}{text}"))
            }
            [first, rest @ ..] => command.mut_subcommand(first, |inner| add(inner, rest, text)),
        }
    }
    capability::needs().fold(Cli::command(), |command, need| {
        // The need of an option goes below the need of its command.
        let path: Vec<&str> = need
            .command
            .split(' ')
            .filter(|word| !word.starts_with("--"))
            .collect();
        add(command, &path, &need.help())
    })
}

/// What a command produced. Exit code 0 is success and 4 is a result that
/// is not whole; a fatal error is an `Err` from the command, which the
/// top-level printer turns into exit 1. `stdout_value` is the JSON document
/// written to stdout, after redaction, when one was written in full.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub exit_code: i32,
    pub stdout_value: Option<Value>,
}

impl Outcome {
    pub fn finished(exit_code: i32, stdout_value: Option<Value>) -> Self {
        Self {
            exit_code,
            stdout_value,
        }
    }

    fn failure(stdout_value: Option<Value>) -> Self {
        Self::finished(1, stdout_value)
    }
}

/// Parses with the tree of `command`, whose help holds the needs.
fn parse(args: &[OsString]) -> std::result::Result<Cli, clap::Error> {
    let mut tree = command();
    let matches = tree.try_get_matches_from_mut(args)?;
    // Clap refuses a second one only on the same level. Across levels the last
    // would win, and with it a plan that nobody approved.
    let digests = args
        .iter()
        .skip(1)
        .take_while(|arg| *arg != "--")
        .filter_map(|arg| arg.to_str())
        .filter(|arg| *arg == "--expect-digest" || arg.starts_with("--expect-digest="))
        .count();
    if digests > 1 {
        return Err(tree.error(
            ErrorKind::ArgumentConflict,
            "--expect-digest can be given only once",
        ));
    }
    Cli::from_arg_matches(&matches).map_err(|error| error.format(&mut tree))
}

/// What is printed when the program stops on a fault of its own. Rust's own
/// report goes past the redactor and quotes the fault's message, which could
/// hold a secret or text from the tenant, so only the place is shown.
fn fault(info: &std::panic::PanicHookInfo<'_>) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "{}", fault_text(info.location()));
}

fn fault_text(location: Option<&std::panic::Location<'_>>) -> String {
    let at = location.map_or_else(String::new, |at| {
        format!(" at {}:{}", sanitize(at.file()), at.line())
    });
    format!(
        "error: spo stopped on a fault of its own{at}. The fault's message is not shown, because \
         it could hold a secret. If the command changes something, look at what it did before \
         you run it again. Please report this with the output of 'spo version'"
    )
}

/// Runs the process's own command line and returns its exit code.
pub async fn execute() -> i32 {
    std::panic::set_hook(Box::new(fault));
    execute_with(Env::production(), std::env::args_os())
        .await
        .exit_code
}

/// Runs one command line in-process against `env`. Everything the command
/// prints goes to `env.stdout` and `env.stderr`, through the redactor; JSON
/// is redacted as a value before it is serialised. A failure to write or
/// flush stdout makes the exit code 1.
#[doc(hidden)]
pub async fn execute_with<I, T>(env: Env, args: I) -> Outcome
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    drive(
        env,
        &args,
        parse(&args).map(|cli| (cli.globals, cli.command)),
        async |env: &mut Env, options: &OutputOptions, globals: &Globals, command: Command| {
            run(env, options, globals, command).await
        },
    )
    .await
}

/// How long a stopped command may take to clean up.
const CLEANUP_TIME: Duration = Duration::from_secs(10);

/// Parses, runs and prints one command line: the flag defaults from
/// `Env::vars`, the output options and globals, the command, then the
/// document or error, and the checks that both streams were written.
async fn drive<P>(
    mut env: Env,
    args: &[OsString],
    parsed: std::result::Result<(GlobalArgs, P), clap::Error>,
    command: impl AsyncFnOnce(&mut Env, &OutputOptions, &Globals, P) -> Result<Outcome>,
) -> Outcome {
    let defaults = FlagDefaults::from_vars(&env.vars);
    // Read on its own, so that an invalid SPO_PLAIN or
    // SPO_RESULTS_ONLY still gets its error in JSON when asked.
    let json_default = env
        .vars
        .get("SPO_JSON")
        .is_some_and(|value| value == "true");
    // A command line or a variable that is refused is an error too.
    let mut printer = Printer {
        wrap_untrusted: has_flag(args, "--wrap-untrusted")
            || env
                .vars
                .get("SPO_WRAP_UNTRUSTED")
                .is_some_and(|value| value == "true"),
        ..Printer::default()
    };
    let mut outcome = match (parsed, defaults) {
        (Ok((globals, payload)), Ok(defaults)) => {
            let json_mode = output_format(&globals, &defaults) == OutputFormat::Json;
            let result = match (
                output_options(&globals, &defaults),
                Globals::new(&globals, &defaults),
            ) {
                (Ok(options), Ok(globals)) => {
                    let interrupt = env.interrupt.clone();
                    // Dropping the command drops what it holds, such as the
                    // temporary file of a download.
                    tokio::select! {
                        biased;
                        result = command(&mut env, &options, &globals, payload) => result,
                        () = interrupt.wait() => Err(SpoError::Interrupted),
                    }
                }
                (Err(error), _) | (_, Err(error)) => Err(error),
            };
            if let Some(cleanup) = env.cleanup.take().filter(|_| result.is_err()) {
                if !env.sent_write {
                    let said = tokio::time::timeout(CLEANUP_TIME, cleanup)
                        .await
                        .unwrap_or_else(|_| {
                            "the unfinished upload could not be cancelled in time. SharePoint \
                             drops it when it expires"
                                .to_owned()
                        });
                    // Every other error of an upload says so itself.
                    if matches!(result, Err(SpoError::Interrupted)) {
                        let _ = writeln!(env.stderr, "note: nothing was changed");
                    }
                    let _ = writeln!(env.stderr, "note: {}", sanitize(&said));
                }
            }
            match result {
                Ok(outcome) => printer.deliver(&mut env, outcome),
                // A command that failed because stdout refused its output
                // gets the output diagnostic, not a second error.
                Err(SpoError::Io(error)) if env.stdout.has_failed() => {
                    printer.output_failed(&mut env, &error)
                }
                Err(error) if env.stdout.has_failed() => printer.output_failed(&mut env, &error),
                Err(SpoError::Interrupted) if env.sent_write => {
                    let mut outcome = printer.interrupted(&mut env, json_mode);
                    outcome.exit_code = 130;
                    outcome
                }
                Err(error) => {
                    let mut outcome = printer.fail(&mut env, json_mode, &error);
                    if matches!(error, SpoError::Interrupted) {
                        outcome.exit_code = 130;
                    }
                    outcome
                }
            }
        }
        (Ok((globals, _)), Err(message)) => {
            let usage = Cli::command().render_usage().to_string();
            let message = format!(
                "{message}\n\n{}\n\nFor more information, try '--help'.",
                usage.trim_end()
            );
            printer.fail(
                &mut env,
                globals.json || (json_default && !globals.plain),
                &SpoError::message(message),
            )
        }
        (Err(error), _) => printer.parse_failure(&mut env, args, json_default, error),
    };
    if let Err(error) = env.stdout.finish() {
        outcome = printer.output_failed(&mut env, &error);
    }
    // A run that opened a trace ends by saying what it wrote, whatever its
    // outcome: the files hold tenant data, and the operator removes them.
    // It is the last line on stderr; a run that could not say it fails.
    if let Some(trace) = env.trace.take() {
        if writeln!(env.stderr, "{}", trace.summary()).is_err() {
            outcome.exit_code = 1;
        }
    }
    // Exit 1 would say that nothing changed.
    if env.sent_write && outcome.exit_code == 1 {
        let _ = writeln!(
            env.stderr,
            "warning: the change was sent and may have been made, but its outcome could not be \
             reported. Look before you repeat the command"
        );
    }
    if env.stderr.finish().is_err() {
        outcome.exit_code = 1;
    }
    if env.sent_write && outcome.exit_code == 1 {
        outcome.exit_code = 4;
    }
    outcome
}

/// The output format: a flag given on the command line wins over the
/// `SPO_*` variable behind the other one, so `--plain` overrides
/// `SPO_JSON=true` and `--json` overrides `SPO_PLAIN=true`. With
/// both flags, or both variables and no flag, JSON wins.
fn output_format(cli: &GlobalArgs, defaults: &FlagDefaults) -> OutputFormat {
    if cli.json {
        OutputFormat::Json
    } else if cli.plain {
        OutputFormat::Plain
    } else if defaults.json {
        OutputFormat::Json
    } else if defaults.plain {
        OutputFormat::Plain
    } else {
        OutputFormat::Table
    }
}

fn output_options(cli: &GlobalArgs, defaults: &FlagDefaults) -> Result<OutputOptions> {
    let select = match cli.select.as_deref() {
        Some(value) => explicit("--select", value)?,
        None => defaults.select.clone().unwrap_or_default(),
    };
    Ok(OutputOptions {
        format: output_format(cli, defaults),
        select,
        results_only: cli.results_only || defaults.results_only,
        wrap_untrusted: cli.wrap_untrusted || defaults.wrap_untrusted,
        verbose: cli.verbose || defaults.verbose,
    })
}

/// Writes results and errors, and remembers whether stdout has already
/// failed, so the failure is reported once and no second document follows
/// a partial one.
#[derive(Debug, Default)]
struct Printer {
    stdout_failed: bool,
    /// `--wrap-untrusted`.
    wrap_untrusted: bool,
}

impl Printer {
    fn deliver(&mut self, env: &mut Env, outcome: Outcome) -> Outcome {
        let Some(value) = outcome.stdout_value else {
            return outcome;
        };
        match json_document(env, &value) {
            Some((safe, bytes)) => match env.stdout.write_all(&bytes) {
                Ok(()) => Outcome {
                    exit_code: outcome.exit_code,
                    stdout_value: Some(safe),
                },
                Err(error) => self.output_failed(env, &error),
            },
            None => self.fail(
                env,
                true,
                &SpoError::message(
                    "refusing to print the result: a part of it outside a JSON string, such as \
                     a number, matches a secret the tool holds",
                ),
            ),
        }
    }

    /// Ctrl-C after something was sent. Of a plan with several requests it
    /// tells which were, because that is what can be undone.
    fn interrupted(&mut self, env: &mut Env, json_mode: bool) -> Outcome {
        let error = SpoError::InterruptedWrite;
        let Some(results) = env.unfinished.take().map(|so_far| so_far.to_json()) else {
            return self.fail(env, json_mode, &error);
        };
        if json_mode {
            let document = interrupted_value(&error, &results, self.wrap_untrusted, &env.redactor);
            if let Ok(document) = document {
                let outcome = self.deliver(env, Outcome::failure(Some(document)));
                // Ctrl-C also ends the program that a pipe leads to.
                if let Err(error) = env.stdout.flush() {
                    self.output_failed(env, &error);
                }
                if outcome.stdout_value.is_some() && !self.stdout_failed {
                    return outcome;
                }
            }
        }
        let outcome = self.fail(env, false, &error);
        let entries = results["result"].as_object().into_iter().flatten();
        for entry in entries.filter_map(|(_, all)| all.as_array()).flatten() {
            let says = match entry["sent"] {
                Value::Bool(true) => "changed",
                Value::Null => "perhaps changed",
                _ => continue,
            };
            let name = entry["webUrl"].as_str().unwrap_or_default();
            let name = sanitize(&env.redactor.redact_encoded(name));
            let _ = writeln!(env.stderr, "note: {says}: {name}");
        }
        outcome
    }

    /// Exit 1: the error document on stdout under `--json`, otherwise
    /// `Error: …` on stderr. An error document that cannot be printed
    /// safely falls back to stderr.
    fn fail(&mut self, env: &mut Env, json_mode: bool, error: &SpoError) -> Outcome {
        if json_mode && !self.stdout_failed {
            let document = if self.wrap_untrusted {
                // Without a marker the message is not shown.
                untrusted_error_value(error).unwrap_or_else(|failed| error_value(&failed))
            } else {
                error_value(error)
            };
            if let Some((value, bytes)) = json_document(env, &document) {
                return match env.stdout.write_all(&bytes) {
                    Ok(()) => Outcome::failure(Some(value)),
                    Err(write_error) => self.output_failed(env, &write_error),
                };
            }
        }
        let _ = writeln!(
            env.stderr,
            "Error: {}",
            sanitize_multiline(&error.to_string())
        );
        Outcome::failure(None)
    }

    /// Stdout could not be written or flushed: say so on stderr, once.
    fn output_failed(&mut self, env: &mut Env, error: &dyn std::fmt::Display) -> Outcome {
        if !self.stdout_failed {
            self.stdout_failed = true;
            let _ = writeln!(
                env.stderr,
                "Error: could not write to standard output: {}",
                sanitize(&error.to_string())
            );
        }
        Outcome::failure(None)
    }

    /// Clap's help is success on stdout. Any other parse failure is an
    /// argument error, exit 1, in the JSON error shape when JSON was asked
    /// for, and otherwise as `Error: …` followed by Clap's usage.
    fn parse_failure(
        &mut self,
        env: &mut Env,
        args: &[OsString],
        json_default: bool,
        error: clap::Error,
    ) -> Outcome {
        let rendered = if error.kind() == ErrorKind::DisplayVersion {
            format!("{}\n", version_line())
        } else {
            error.render().to_string()
        };
        if matches!(
            error.kind(),
            ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
        ) {
            return match env.stdout.write_all(rendered.as_bytes()) {
                Ok(()) => Outcome::finished(0, None),
                Err(write_error) => self.output_failed(env, &write_error),
            };
        }
        let message = if error.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand {
            format!("a command is required\n\n{}", rendered.trim_end())
        } else if matches!(
            error.kind(),
            ErrorKind::UnknownArgument | ErrorKind::InvalidSubcommand
        ) {
            // Clap names the word it did not expect, and repeats it in its
            // tip; the word could be part of a pasted value, such as the
            // second word of an unquoted query. Only Clap's usage context
            // is kept, which is built from the command, never the input.
            let usage = match error.get(clap::error::ContextKind::Usage) {
                Some(clap::error::ContextValue::StyledStr(usage)) => {
                    format!("\n\n{}", usage.to_string().trim_end())
                }
                _ => String::new(),
            };
            // A word equal to a long flag of some command in the tree is
            // the tool's own text, not the input's, so it may be named: an
            // agent that passed a flag to the wrong command learns which.
            // Clap gives `--flag` for `--flag=value`, and anything else is
            // withheld as before.
            let known = match error.get(clap::error::ContextKind::InvalidArg) {
                Some(clap::error::ContextValue::String(word)) => known_long_flag(word),
                _ => None,
            };
            // The usage is built from the command, so this is not input either.
            if known.as_deref() == Some("--site") && usage.contains("spo search ") {
                format!(
                    "search takes no --site; put the address of the site in the query, as in \
                     'budget path:\"https://contoso.sharepoint.com/sites/finance\"'{usage}\n\nFor \
                     more information, try '--help'."
                )
            } else if let Some(flag) = known {
                format!(
                    "{flag} is not accepted here; it is a flag of this tool, so check which \
                     command takes it, and that it comes before any --{usage}\n\nFor more \
                     information, try '--help'."
                )
            } else {
                format!(
                    "an argument that this command does not take (not repeated here); quote a \
                     value that holds spaces{usage}\n\nFor more information, try '--help'."
                )
            }
        } else {
            let text = rendered.trim();
            text.strip_prefix("error: ").unwrap_or(text).to_owned()
        };
        // Clap quotes the value it refused, which could be a secret pasted
        // into the wrong place. That value is left out, and any other URL in
        // the message is redacted as in free text.
        let message = match error.get(clap::error::ContextKind::InvalidValue) {
            Some(clap::error::ContextValue::String(value)) if !value.is_empty() => {
                message.replace(&format!(" '{value}'"), "")
            }
            _ => message,
        };
        let message = crate::redact::urls_in_text(&message, &env.redactor);
        let json_mode = json_requested(args, json_default);
        self.fail(env, json_mode, &SpoError::message(message))
    }
}

/// The document as it will be printed: strings redacted as values, then
/// serialised with a final newline. `None` when the serialised bytes still
/// match a secret, which can only happen outside string contents (a number,
/// say); byte redaction there would break the JSON, so the caller fails
/// closed instead.
fn json_document(env: &Env, value: &Value) -> Option<(Value, Vec<u8>)> {
    let safe = env.redactor.redact_value(value);
    let mut bytes = serde_json::to_vec_pretty(&safe).ok()?;
    bytes.push(b'\n');
    (!env.redactor.recognises_bytes(&bytes)).then_some((safe, bytes))
}

/// Whether a command line Clap refused asked for JSON: `--json` before any
/// `--`, or `SPO_JSON=true` in `Env` unless `--plain` was given, as in
/// `output_format`.
fn json_requested(args: &[OsString], json_default: bool) -> bool {
    has_flag(args, "--json") || (json_default && !has_flag(args, "--plain"))
}

/// Whether `flag` stands before any `--`, in a command line that Clap may
/// have refused.
fn has_flag(args: &[OsString], flag: &str) -> bool {
    args.iter()
        .skip(1)
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == flag)
}

impl Command {
    /// The name that a `Need` has, for a command that needs one.
    fn name(&self) -> Option<&'static str> {
        Some(match self {
            Self::Version | Self::Auth { .. } | Self::Doctor(_) => return None,
            Self::Site { command } => command.name(),
            Self::File { command } => command.name(),
            Self::Folder { command } => command.name(),
            Self::List { command } => command.name(),
            Self::Item { command } => command.name(),
            Self::Search(_) => "search",
            Self::RecycleBin { command } => command.name(),
            Self::Group { command } => command.name(),
            Self::Link { command } => command.name(),
            Self::Access { command } => command.name(),
            Self::Admin { command } => command.name(),
        })
    }
}

/// Runs one command. What a person typed is checked before anything is
/// sent, sign-in included; then the access level is; then the command runs.
async fn run(
    env: &mut Env,
    options: &OutputOptions,
    globals: &Globals,
    command: Command,
) -> Result<Outcome> {
    enum Ready {
        Site(commands::site::Ready),
        File(commands::file::Ready),
        Folder(commands::folder::Ready),
        List(commands::list::Ready),
        Item(commands::item::Ready),
        Search(commands::search::SearchArgs),
        RecycleBin(commands::recycle_bin::Ready),
        Group(commands::group::Ready),
        Links(commands::link::Ready),
        Access(commands::access::Ready),
        Admin(commands::admin::Ready),
    }
    // By what it declares, so that no list has to be kept.
    let changes_tenant = command
        .name()
        .and_then(capability::need)
        .is_some_and(capability::Need::changes_tenant);
    if changes_tenant && globals.no_write {
        return Err(SpoError::WriteRefused);
    }
    let approval = &globals.approval;
    if !changes_tenant && (approval.dry_run || approval.expect_digest.is_some()) {
        return Err(SpoError::message(
            "nothing was done: --dry-run and --expect-digest are for commands that change the \
             tenant, and this is not one",
        ));
    }
    let (name, ready) = match command {
        Command::Version => return version(env, options),
        Command::Auth { command } => {
            return commands::auth::run(env, options, globals, command).await
        }
        Command::Doctor(doctor) => {
            let doctor = doctor.check()?;
            let (account, credential) = commands::auth::signed_in(env, globals)?;
            let session = Session::open(env, globals, account, credential)?;
            return commands::doctor::run(env, options, &session, doctor).await;
        }
        // It reads a file of this computer, and needs nobody to be signed in.
        Command::Admin {
            command:
                commands::admin::AdminCommand::VersionReport {
                    command: commands::version_report::VersionReportCommand::Show(show),
                },
        } => return commands::version_what_if::run(env, options, show),
        Command::Site { command } => (command.name(), Ready::Site(command.check()?)),
        Command::File { command } => (command.name(), Ready::File(command.check()?)),
        Command::Folder { command } => (command.name(), Ready::Folder(command.check()?)),
        Command::List { command } => (command.name(), Ready::List(command.check()?)),
        Command::Item { command } => (command.name(), Ready::Item(command.check()?)),
        Command::Search(search) => ("search", Ready::Search(search.check()?)),
        Command::RecycleBin { command } => (command.name(), Ready::RecycleBin(command.check()?)),
        Command::Group { command } => (command.name(), Ready::Group(command.check()?)),
        Command::Link { command } => (command.name(), Ready::Links(command.check()?)),
        Command::Access { command } => (command.name(), Ready::Access(command.check()?)),
        Command::Admin { command } => (command.name(), Ready::Admin(command.check()?)),
    };
    let need = capability::need(name)
        .ok_or_else(|| SpoError::message("this command does not declare what it needs"))?;
    let (account, credential) = commands::auth::signed_in(env, globals)?;
    let need = &need.for_sign_in(&credential);
    if !credential.access.allows(need.access) {
        return Err(SpoError::AccessLevelTooLow {
            command: need.command,
            needed: need.access.as_str(),
            held: credential.access.as_str(),
            with: crate::capability::login_with(&credential),
        });
    }
    let session = Session::open(env, globals, account, credential)?;
    let mut result = match ready {
        Ready::Site(ready) => ready.run(env, options, &session).await,
        Ready::File(ready) => ready.run(env, options, &session, approval).await,
        Ready::Folder(ready) => ready.run(env, options, &session, approval).await,
        Ready::List(ready) => ready.run(env, options, &session).await,
        Ready::Item(ready) => ready.run(env, options, &session, approval).await,
        Ready::Search(search) => search.run(env, options, &session).await,
        Ready::RecycleBin(ready) => ready.run(env, options, &session, approval).await,
        Ready::Group(ready) => ready.run(env, options, &session, approval).await,
        Ready::Links(ready) => ready.run(env, options, &session, approval).await,
        Ready::Access(ready) => ready.run(env, options, &session, approval).await,
        Ready::Admin(ready) => ready.run(env, options, &session, approval).await,
    };
    let waited = session.transport.waited();
    if waited >= Duration::from_secs(1) && (result.is_ok() || options.format != OutputFormat::Json)
    {
        writeln!(
            env.stderr,
            "note: spent {} waiting, because a server was busy or unreachable",
            describe_wait(waited)
        )?;
    }
    if let Err(error) = &mut result {
        let credential = session.provider.credential().await;
        capability::explain(error, need, &credential);
    }
    result
}

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// `SPO_BUILD_COMMIT` as it was when the crate was compiled. The
/// release workflow and `contrib/install.sh` set it; a build with the
/// variable unset or empty has no commit.
const BUILD_COMMIT: Option<&str> = option_env!("SPO_BUILD_COMMIT");
/// Set by `build.rs` from Cargo's `TARGET`.
const BUILD_TARGET: &str = env!("SPO_BUILD_TARGET");

/// `spo <version> <commit> <target>`, or the same three fields in the
/// JSON envelope. A build without a recorded commit prints `unknown` and
/// JSON `null`.
fn version(env: &mut Env, output: &OutputOptions) -> Result<Outcome> {
    let commit = BUILD_COMMIT.filter(|value| !value.is_empty());
    if output.format == OutputFormat::Json {
        let result = json!({
            "version": VERSION,
            "commit": commit,
            "target": BUILD_TARGET,
        });
        return Ok(Outcome::finished(0, Some(output.json_value(&result, 1)?)));
    }
    writeln!(env.stdout, "{}", version_line())?;
    Ok(Outcome::finished(0, None))
}

/// `spo <version> <commit> <target>`, as `spo version` and
/// `spo --version` print it.
fn version_line() -> String {
    let commit = BUILD_COMMIT.filter(|value| !value.is_empty());
    format!(
        "spo {VERSION} {} {}",
        sanitize(commit.unwrap_or("unknown")),
        sanitize(BUILD_TARGET)
    )
}

#[cfg(test)]
mod fault_tests {
    /// The message of a fault can quote anything, so it is never printed.
    #[test]
    fn a_fault_names_its_place_and_not_its_message() {
        let text = super::fault_text(Some(std::panic::Location::caller()));
        assert!(text.contains("cli.rs:"), "{text}");
        assert!(text.contains("is not shown"), "{text}");
        assert!(super::fault_text(None).starts_with("error: spo stopped on a fault of its own."));
    }
}
