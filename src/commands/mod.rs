//! The commands, one file per noun. Each declares its arguments, what it
//! needs (`capability::Need`), and how it prints.

pub mod access;
pub mod access_write;
pub mod admin;
pub mod admin_write;
pub mod app_grant;
pub mod auth;
pub mod delete;
pub mod directory;
pub mod doctor;
pub mod empty_bin;
pub mod file;
pub mod folder;
pub mod group;
pub mod group_write;
pub mod item;
pub mod link;
pub mod link_made;
pub mod link_revoke_listed;
pub mod link_write;
pub mod list;
pub mod new_place;
mod other_ways;
pub mod outside;
pub mod people;
pub mod recycle_bin;
pub mod relocate;
pub mod restore;
pub mod row_write;
pub mod search;
pub mod site;
pub mod site_set_listed;
pub mod upload;
pub mod version_limit;
pub mod version_report;
pub mod version_trim;
pub mod version_what_if;

use std::sync::Arc;

use serde_json::{json, Value};

use crate::cli::{Globals, Outcome};
use crate::config::AccountRecord;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::TenantHosts;
use crate::http::{Settings, Transport};
use crate::output::{sanitize, write_fields, write_rows, OutputFormat, OutputOptions};
use crate::token::{Credential, StoredTokenProvider};

/// A signed-in account with its transport.
pub struct Session {
    pub transport: Transport,
    pub provider: Arc<StoredTokenProvider>,
    pub account: AccountRecord,
    /// The credential as it was when the command started.
    pub credential: Credential,
}

impl Session {
    pub fn open(
        env: &mut Env,
        globals: &Globals,
        account: AccountRecord,
        credential: Credential,
    ) -> Result<Self> {
        let http = globals.http(env)?;
        let provider = Arc::new(auth::provider(env, globals, credential.clone())?);
        let trace = auth::open_trace(env, globals)?;
        let transport = Transport::new(
            http,
            Settings {
                hosts: credential.hosts.clone(),
                host_map: env.host_map.clone(),
                timeout: globals.timeout,
                verbose: globals.verbose,
                trace,
                account: account.email.clone(),
            },
            provider.clone(),
            env.redactor.clone(),
            env.clock.clone(),
        );
        Ok(Self {
            transport,
            provider,
            account,
            credential,
        })
    }

    pub fn hosts(&self) -> Result<&TenantHosts> {
        self.transport.hosts().ok_or(SpoError::TenantHostUnknown)
    }
}

/// What is said of a list that SharePoint sent to a page without a link to
/// the next, when nothing gives a total to compare (`Listing::no_total`).
pub const NO_TOTAL: &str = "SharePoint sent its list to the end and gives no total to compare, so whether anything is missing is not known";
/// The same for a list from Microsoft Graph.
pub const NO_TOTAL_GRAPH: &str = "Microsoft Graph sent its list to the end and gives no total to compare, so whether anything is missing is not known";

/// Whether a result is whole. Any reason makes the exit code 4.
#[derive(Debug, Default, Clone)]
pub struct Completeness {
    /// `--limit` left something out.
    pub limited: bool,
    pub reasons: Vec<String>,
    /// What the result cannot show even when it is whole.
    pub note: Option<&'static str>,
    /// Why nobody can tell whether it is whole. It is then neither called
    /// complete nor, without another reason, a failure.
    pub unknown: Option<&'static str>,
    /// Another reason for that, which is always said.
    pub also: Option<&'static str>,
}

impl Completeness {
    pub fn exit_code(&self) -> i32 {
        if self.reasons.is_empty() {
            0
        } else {
            4
        }
    }

    /// The notes: the command's own, then why nobody can tell. The second is
    /// left out when a reason or a limit says that more is there.
    fn said(&self) -> Vec<&'static str> {
        let whole = self.reasons.is_empty() && !self.limited;
        let unknown = self
            .unknown
            .filter(|unknown| whole && self.note != Some(*unknown));
        let all = [self.note, unknown, self.also];
        all.into_iter().flatten().collect()
    }

    pub fn to_json(&self) -> Value {
        let whole = self.reasons.is_empty() && !self.limited;
        let mut value = json!({
            "complete": if whole && self.unknown.or(self.also).is_some() { Value::Null } else { whole.into() },
            "limited": self.limited,
            "reasons": self.reasons,
        });
        let said = self.said();
        if let (false, Some(object)) = (said.is_empty(), value.as_object_mut()) {
            // One text, as before; each part is a sentence of its own.
            object.insert("note".into(), said.join(". ").into());
        }
        value
    }

    /// Whether all that is unknown is that a list came without a total, which
    /// is so on every ordinary answer of the commands that read such a list.
    fn only_lacks_a_total(&self) -> bool {
        matches!(self.unknown, Some(unknown) if unknown == NO_TOTAL || unknown == NO_TOTAL_GRAPH)
    }

    /// The same for a person, one line each. That a list came without a total
    /// is said only when `no_total` asks for it: beside a table it reads like
    /// a warning, and `--json` has it in `outcome` whatever is printed here.
    /// Every other note, and every reason, is always said.
    pub fn lines(&self, no_total: bool) -> Vec<String> {
        let mut lines: Vec<String> = self
            .reasons
            .iter()
            .map(|reason| format!("incomplete: {reason}"))
            .collect();
        if self.limited {
            lines.push("note: --limit left out the rest".to_owned());
        }
        let quiet = self.only_lacks_a_total() && !no_total;
        let said = self.said();
        let said = said
            .iter()
            .filter(|note| !(quiet && self.unknown == Some(**note)));
        lines.extend(said.map(|note| format!("note: {note}")));
        lines
    }
}

/// How a result looks outside JSON.
pub enum Human<'a> {
    Fields(Vec<(&'static str, String)>),
    /// Lines about the whole, which `--plain` leaves out, then a table.
    Table {
        about: Vec<(&'static str, String)>,
        headers: &'a [&'a str],
        rows: Vec<Vec<String>>,
    },
}

/// Prints a result, and gives the exit code its completeness calls for.
/// Tenant text passes through the redactor and `sanitize` on the way.
pub fn deliver(
    env: &mut Env,
    options: &OutputOptions,
    results: Value,
    count: usize,
    completeness: &Completeness,
    human: Human<'_>,
) -> Result<Outcome> {
    let exit_code = completeness.exit_code();
    if options.format == OutputFormat::Json {
        let document = options.untrusted_json_value(
            results,
            count,
            Some(completeness.to_json()),
            &env.redactor,
        )?;
        if options.results_only {
            warn(env, options, completeness)?;
        }
        return Ok(Outcome::finished(exit_code, Some(document)));
    }
    let shown = |text: &String| env.redactor.redact_encoded(text);
    let redact = |fields: Vec<(&'static str, String)>| -> Vec<(&'static str, String)> {
        fields
            .into_iter()
            .map(|(label, value)| (label, shown(&value)))
            .collect()
    };
    match human {
        Human::Fields(fields) => {
            let fields = redact(fields);
            write_fields(&mut env.stdout, &fields)?;
        }
        Human::Table {
            about,
            headers,
            rows,
        } => {
            let rows: Vec<Vec<String>> = rows
                .iter()
                .map(|row| row.iter().map(shown).collect())
                .collect();
            // Checked first, so that a refusal prints nothing.
            crate::output::selected_indices(&options.select, headers)?;
            if options.format == OutputFormat::Table && !about.is_empty() {
                let about = redact(about);
                write_fields(&mut env.stdout, &about)?;
                use std::io::Write;
                writeln!(env.stdout)?;
            }
            write_rows(&mut env.stdout, options, headers, &rows)?;
        }
    }
    warn(env, options, completeness)?;
    Ok(Outcome::finished(exit_code, None))
}

/// Says on stderr what a printed table or a bare result cannot. That a list
/// came without a total to compare is said beside a table only with
/// `--verbose`. Bare results of `--json --results-only` have no `outcome` to
/// carry it, so there it is always said.
pub fn warn(env: &mut Env, options: &OutputOptions, completeness: &Completeness) -> Result<()> {
    use std::io::Write;
    let no_total = options.verbose || options.format == OutputFormat::Json;
    for line in completeness.lines(no_total) {
        // A reason can quote a name, and a name can hold an address.
        let line = crate::redact::urls_in_text(&line, &env.redactor);
        writeln!(env.stderr, "{}", sanitize(&line))?;
    }
    Ok(())
}

/// `None` as an empty cell.
pub fn cell<T: ToString>(value: &Option<T>) -> String {
    value.as_ref().map(ToString::to_string).unwrap_or_default()
}

pub fn yes_no(value: Option<bool>) -> String {
    match value {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    }
    .to_owned()
}
