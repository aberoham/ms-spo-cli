//! Plan, approve, send once, read back (`docs/SPEC.md` section 7).
//!
//! A command that changes the tenant looks first, with reads only, and builds
//! a `WritePlan`. `begin` shows the plan or has it approved, and sends it.
//! Only this module can make an `ApprovedWrite`, and only an `ApprovedWrite`
//! can be sent (`http::Transport::send`), as it was shown and once. The
//! command then reads what it changed, and `report` cannot be called without
//! saying what that showed.

use std::io::Write;
use std::path::Path;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::cli::Outcome;
use crate::commands::{deliver, Completeness, Human, Session};
use crate::env::{Env, Input};
use crate::error::{ErrorKind, Result, SpoError};
use crate::http::{Monitor, WriteAnswer};
use crate::output::{sanitize, OutputFormat, OutputOptions};
use crate::redact::Redactor;
use crate::routes::WriteRoute;
use crate::transfer::upload::{self, Content, Pinned};

/// What a command gives to build its plan.
pub struct PlanInput {
    /// The command as typed after `spo`.
    pub command: &'static str,
    pub route: WriteRoute,
    /// `null` for a request without one.
    pub body: Value,
    /// The version it may replace: sent as `If-Match`.
    pub if_match: Option<String>,
    /// The version that the plan is about, where the request cannot name it.
    /// The command has to look at it again before the request.
    pub version: Option<String>,
    /// The bytes that follow it.
    pub content: Option<Content>,
    /// What the write changes, as plain sentences.
    pub effects: Vec<String>,
    pub warnings: Vec<String>,
    /// What the reads before it found.
    pub preflight: Vec<String>,
}

/// One write as it will be sent.
#[derive(Debug, Clone)]
pub struct WritePlan {
    command: &'static str,
    account: String,
    tenant: String,
    host: String,
    path: String,
    route: WriteRoute,
    /// Serialised once: these bytes are shown, digested and sent. More than one
    /// if the work is too much for one request; each is sent once.
    bodies: Vec<Vec<u8>>,
    /// Which of them is next.
    at: usize,
    /// Where the requests after the first go, if not to the same place: each
    /// has a route and the path in it.
    more: Vec<(WriteRoute, String)>,
    /// Whether a person sees only the beginning of the bodies, because the
    /// effects say what they mean.
    brief: bool,
    if_match: Option<String>,
    version: Option<String>,
    content: Option<Content>,
    digest: String,
    effects: Vec<String>,
    warnings: Vec<String>,
    preflight: Vec<String>,
    /// What a person has to type to approve it, where `y` is not enough.
    to_type: Option<String>,
    /// The effects as a person reads them, where they are not the same lines:
    /// see `read_as`.
    read: Option<Vec<String>>,
}

impl WritePlan {
    pub fn new(session: &Session, input: PlanInput) -> Result<Self> {
        let url = input.route.url(session.transport.hosts())?;
        let host = url.host_str().unwrap_or_default().to_owned();
        // A copy says in its query what to do when the name is taken.
        let path = match url.query() {
            Some(query) => format!("{}?{query}", url.path()),
            None => url.path().to_owned(),
        };
        let body = match &input.body {
            Value::Null => Vec::new(),
            Value::String(xml) if input.route.sends_xml() => xml.clone().into_bytes(),
            body => serde_json::to_vec(body)?,
        };
        let account = session.account.email.clone();
        let tenant = session.account.tenant_id.clone();
        if [&input.if_match, &input.version]
            .into_iter()
            .flatten()
            .any(|e_tag| !is_one_version(e_tag))
        {
            return Err(SpoError::message(
                "SharePoint gave a version tag that does not name one version",
            ));
        }
        // The object id too: an address can pass to another person.
        let who = [&account, &tenant, &session.account.oid].map(|part| part.to_lowercase());
        let mut fields: Vec<&[u8]> = vec![
            who[0].as_bytes(),
            who[1].as_bytes(),
            who[2].as_bytes(),
            input.route.method().as_bytes(),
            host.as_bytes(),
            path.as_bytes(),
            &body,
        ];
        if let Some(e_tag) = &input.if_match {
            fields.extend([b"if-match".as_slice(), e_tag.as_bytes()]);
        }
        if let Some(version) = &input.version {
            fields.extend([b"version".as_slice(), version.as_bytes()]);
        }
        if let Some(content) = &input.content {
            fields.extend([b"content".as_slice(), content.sha256.as_bytes()]);
        }
        let digest = digest(&fields);
        Ok(Self {
            command: input.command,
            account,
            tenant,
            host,
            path,
            route: input.route,
            bodies: vec![body],
            at: 0,
            more: Vec::new(),
            brief: false,
            if_match: input.if_match,
            version: input.version,
            content: input.content,
            digest,
            effects: input.effects,
            warnings: input.warnings,
            preflight: input.preflight,
            to_type: None,
            read: None,
        })
    }

    /// The effects as a person reads them: `lines` say the same as the
    /// effects, with what holds for several people said once and their names
    /// below it. `--json` has the effects themselves, one for each person. The
    /// digest is of the request and does not change with either.
    pub fn read_as(mut self, lines: Vec<String>) -> Self {
        self.read = (lines != self.effects).then_some(lines);
        self
    }

    /// For a change that everybody on a site or in the tenant can feel. A
    /// person types `word` to approve it, and `--yes` needs the digest of the
    /// plan (`docs/SPEC.md` section 7.3).
    pub fn affects_everyone(mut self, word: &str) -> Self {
        // The digest says so too: a plan that asks for this approval never
        // has the digest of one that does not.
        self.digest = digest(&[
            self.digest.as_bytes(),
            b"affects everyone".as_slice(),
            word.as_bytes(),
        ]);
        self.to_type = Some(word.to_owned());
        self
    }

    /// For work that is too much for one request: the same request again with
    /// each of these bodies, under one approval. No two may ask for the same,
    /// because nothing is ever sent twice. A person is shown the beginning of a
    /// long body, and `--json` has all of it.
    pub fn and_then(mut self, more: &[Value]) -> Result<Self> {
        self.brief = true;
        for body in more {
            self.bodies.push(serde_json::to_vec(body)?);
        }
        if !more.is_empty() {
            let mut fields = vec![self.digest.as_bytes()];
            fields.extend(self.bodies.iter().map(Vec::as_slice));
            self.digest = digest(&fields);
        }
        Ok(self)
    }

    /// The same change to several things: one request to each of these routes,
    /// with the body of the first if it has one, after it and under one approval. It stops at the
    /// first that is not clearly accepted. `details` is what the plan was made
    /// from, where the routes do not show it: the digest covers it.
    pub fn and_to(
        mut self,
        session: &Session,
        routes: Vec<WriteRoute>,
        details: &Value,
    ) -> Result<Self> {
        let mut seen = std::collections::HashSet::from([self.path.clone()]);
        for route in routes {
            let url = route.url(session.transport.hosts())?;
            let same = url.host_str() == Some(self.host.as_str())
                && route.method() == self.route.method()
                && url.query().is_none()
                && self.bodies.iter().all(|body| *body == self.bodies[0]);
            let path = url.path().to_owned();
            if !same || !seen.insert(path.clone()) {
                return Err(SpoError::message(
                    "one plan cannot hold these changes, because two are the same or they differ in \
                     kind",
                ));
            }
            self.bodies.push(self.bodies[0].clone());
            self.more.push((route, path));
        }
        let details = serde_json::to_vec(details)?;
        let mut fields = vec![self.digest.as_bytes(), b"and to".as_slice(), &details];
        fields.extend(self.more.iter().map(|(_, path)| path.as_bytes()));
        self.digest = digest(&fields);
        Ok(self)
    }

    /// The body as it can be shown: XML is text. All of them, if there are more.
    fn shown_body(&self) -> Value {
        let shown = |body: &[u8]| {
            if self.route.sends_xml() {
                return String::from_utf8_lossy(body).into_owned().into();
            }
            serde_json::from_slice(body).unwrap_or_default()
        };
        match self.bodies.as_slice() {
            [body] => shown(body),
            // The same for each.
            [body, ..] if !self.more.is_empty() => shown(body),
            all => all.iter().map(|body| shown(body)).collect(),
        }
    }

    /// The bodies for a person, who cannot read a thousand ids.
    fn body_text(&self) -> Option<String> {
        const ENOUGH: usize = 4000;
        let first = String::from_utf8_lossy(self.bodies.first()?).into_owned();
        if first.is_empty() {
            return None;
        }
        let long = first.chars().count() > ENOUGH;
        if !self.brief || (!long && self.bodies.len() == 1) {
            return Some(first);
        }
        let begin: String = first
            .chars()
            .take(if long { 200 } else { ENOUGH })
            .collect();
        Some(format!(
            "{begin}{} [{}, {} bytes together; --json shows all of it]",
            if long { "…" } else { "" },
            match self.bodies.len() {
                1 => "1 request".to_owned(),
                several => format!("{several} requests"),
            },
            self.bodies.iter().map(Vec::len).sum::<usize>()
        ))
    }

    /// Of the request that is next.
    pub fn route(&self) -> &WriteRoute {
        match self.at.checked_sub(1).and_then(|at| self.more.get(at)) {
            Some((route, _)) => route,
            None => &self.route,
        }
    }

    pub fn body(&self) -> &[u8] {
        &self.bodies[self.at]
    }

    pub fn if_match(&self) -> Option<&str> {
        self.if_match.as_deref()
    }

    fn to_json(&self) -> Value {
        let mut plan = json!({
            "command": self.command,
            "account": self.account,
            "tenant": self.tenant,
            "method": self.route.method(),
            "host": self.host,
            "path": self.path,
            "body": self.shown_body(),
            "digest": self.digest,
            "effects": self.effects,
            "warnings": self.warnings,
            "preflight": self.preflight,
        });
        if !self.more.is_empty() {
            let more = self.more.iter().map(|(_, path)| path);
            plan["paths"] = std::iter::once(&self.path).chain(more).cloned().collect();
        }
        if let Some(e_tag) = &self.if_match {
            plan["ifMatch"] = e_tag.as_str().into();
        }
        if let Some(version) = &self.version {
            plan["version"] = version.as_str().into();
        }
        if let Some(word) = &self.to_type {
            plan["typeToApprove"] = word.as_str().into();
        }
        if let Some(content) = &self.content {
            plan["content"] = json!({
                "size": content.size,
                "sha256": content.sha256,
                "quickXorHash": content.quick_xor,
            });
        }
        plan
    }

    /// The plan for a person.
    fn write_text(&self, out: &mut dyn Write, redactor: &Redactor) -> Result<()> {
        let clean = |text: &str| sanitize(&redactor.redact_encoded(text));
        writeln!(out, "Plan: spo {}", self.command)?;
        for effect in self.read.as_ref().unwrap_or(&self.effects) {
            writeln!(out, "  {}", clean(effect))?;
        }
        for (label, value) in [
            ("account", Some(self.account.clone())),
            ("tenant", Some(self.tenant.clone())),
            (
                "request",
                Some(
                    format!("{} https://{}{}", self.route.method(), self.host, self.path)
                        + &match self.more.len() {
                            0 => String::new(),
                            more => format!(" and {more} more like it; --json shows all"),
                        },
                ),
            ),
            ("body", self.body_text()),
            ("version", self.if_match.clone().or(self.version.clone())),
            (
                "content",
                self.content
                    .as_ref()
                    .map(|content| format!("{} bytes, SHA-256 {}", content.size, content.sha256)),
            ),
            ("digest", Some(self.digest.clone())),
        ] {
            if let Some(value) = value {
                writeln!(out, "  {:<8} {}", format!("{label}:"), clean(&value))?;
            }
        }
        for line in &self.preflight {
            writeln!(out, "  checked: {}", clean(line))?;
        }
        for line in &self.warnings {
            writeln!(out, "  warning: {}", clean(line))?;
        }
        Ok(())
    }
}

/// Whether an `If-Match` with this value names one version: one tag in
/// quotes, never `*`, and nothing that a header cannot hold.
pub fn is_one_version(e_tag: &str) -> bool {
    e_tag
        .strip_prefix("W/")
        .unwrap_or(e_tag)
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .is_some_and(|tag| {
            !tag.is_empty()
                && tag
                    .bytes()
                    .all(|byte| byte.is_ascii_graphic() && byte != b'"')
        })
}

/// SHA-256 of the fields in order, each after its length as eight bytes, so
/// that no two requests share an encoding.
fn digest(fields: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for field in fields {
        hasher.update((field.len() as u64).to_be_bytes());
        hasher.update(field);
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The value of `--expect-digest`: 64 hexadecimal digits, in any case. The
/// error does not repeat it.
pub fn expected_digest(value: &str) -> Result<String> {
    let value = value.trim();
    if value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(value.to_ascii_lowercase())
    } else {
        Err(SpoError::message(
            "--expect-digest takes the digest that a plan shows: 64 hexadecimal digits",
        ))
    }
}

/// A plan that may be sent, once: it is not `Clone`, and sending takes it.
#[derive(Debug)]
pub struct ApprovedWrite(WritePlan);

impl ApprovedWrite {
    pub fn into_plan(self) -> WritePlan {
        self.0
    }
}

/// The options that decide about a plan.
#[derive(Debug, Clone, Default)]
pub struct Approval {
    pub dry_run: bool,
    pub yes: bool,
    pub no_input: bool,
    /// Checked by `expected_digest`.
    pub expect_digest: Option<String>,
}

/// Why a plan was not sent: exit code 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotApplied {
    ConfirmationRequired,
    Declined,
    DigestMismatch,
    DigestRequired,
}

impl NotApplied {
    fn code(self) -> &'static str {
        match self {
            Self::ConfirmationRequired => "ConfirmationRequired",
            Self::Declined => "Declined",
            Self::DigestMismatch => "DigestMismatch",
            Self::DigestRequired => "DigestRequired",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::ConfirmationRequired => {
                "nothing was changed, because nobody approved the plan. Add --yes to approve it, or \
                 run the command in a terminal without --no-input to be asked"
            }
            Self::Declined => "nothing was changed, because the plan was declined",
            Self::DigestMismatch => {
                "nothing was changed, because this is not the plan that --expect-digest names. \
                 Compare it with the one that was approved"
            }
            Self::DigestRequired => {
                "nothing was changed, because this can affect everybody on the site or in the \
                 tenant. --yes approves it only together with --expect-digest and the digest of \
                 the plan"
            }
        }
    }
}

#[derive(Debug)]
enum Decision {
    DryRun(WritePlan),
    Approved(ApprovedWrite),
    NotApplied(WritePlan, NotApplied),
}

/// `--dry-run` wins over everything, then a digest that does not match, then
/// `--yes`. Otherwise a person is asked, when there is one to ask: only `y` or
/// `yes` approves, or the word that the plan names.
async fn decide(
    mut plan: WritePlan,
    approval: &Approval,
    interactive: bool,
    input: &dyn Input,
    prompt: &mut (dyn Write + Send),
    redactor: &Redactor,
) -> Result<Decision> {
    let mismatch = approval
        .expect_digest
        .as_ref()
        .is_some_and(|expected| *expected != plan.digest);
    if approval.dry_run {
        if mismatch {
            plan.warnings.push(
                "this is not the plan that --expect-digest names, so it would not be sent"
                    .to_owned(),
            );
        }
        return Ok(Decision::DryRun(plan));
    }
    if mismatch {
        return Ok(Decision::NotApplied(plan, NotApplied::DigestMismatch));
    }
    if approval.yes {
        // A digest that does not match has ended above.
        if plan.to_type.is_some() && approval.expect_digest.is_none() {
            return Ok(Decision::NotApplied(plan, NotApplied::DigestRequired));
        }
        return Ok(Decision::Approved(ApprovedWrite(plan)));
    }
    if approval.no_input || !interactive {
        return Ok(Decision::NotApplied(plan, NotApplied::ConfirmationRequired));
    }
    plan.write_text(prompt, redactor)?;
    match &plan.to_type {
        Some(word) => write!(
            prompt,
            "Type {} to apply: ",
            sanitize(&redactor.redact_encoded(word))
        )?,
        None => write!(prompt, "Apply? [y/N] ")?,
    }
    prompt.flush()?;
    let answer = input.read_line().await?;
    if answer.is_none() {
        // Nothing ended the prompt's line.
        writeln!(prompt)?;
    }
    let answer = answer.unwrap_or_default();
    let answer = answer.trim();
    let approved = match &plan.to_type {
        Some(word) => answer == word,
        None => matches!(answer.to_ascii_lowercase().as_str(), "y" | "yes"),
    };
    Ok(if approved {
        Decision::Approved(ApprovedWrite(plan))
    } else {
        Decision::NotApplied(plan, NotApplied::Declined)
    })
}

/// How far a plan got.
#[must_use]
pub enum Progress {
    /// It was not sent, and has been shown.
    Done(Outcome),
    /// It was sent. The command must read back what it changed.
    Sent(Box<Sent>),
}

/// A write that was sent, waiting for its `report`.
#[must_use]
pub struct Sent {
    plan: WritePlan,
    pub answer: WriteAnswer,
    /// Of several requests, the one that `answer` is about changed nothing:
    /// it was refused, or never went out. Those before it were accepted.
    pub refused: bool,
    /// Where to ask how far a copy is.
    pub monitor: Option<Monitor>,
}

impl Sent {
    /// Which request `answer` is about, counted from 0. Those before it were
    /// accepted, and those after it never sent.
    pub fn last(&self) -> usize {
        self.plan.at
    }
}

/// What several requests under one plan did so far, for a run that Ctrl-C ends
/// before its report. Without it nobody could tell what to undo.
pub struct Unfinished {
    /// The name that the entries have in the report.
    name: &'static str,
    /// One for each request, in their order, as the report shows them.
    entries: Vec<Value>,
    plan: Value,
    accepted: usize,
    /// A request went out after those, and its answer is not known.
    asked: bool,
}

impl Unfinished {
    pub fn new(name: &'static str, entries: Vec<Value>) -> Self {
        Self {
            name,
            entries,
            plan: Value::Null,
            accepted: 0,
            asked: false,
        }
    }

    /// The report, as far as it is known. `sent` is `null` where nobody knows
    /// whether the request was carried out.
    pub fn to_json(&self) -> Value {
        let entries: Vec<Value> = self
            .entries
            .iter()
            .enumerate()
            .map(|(number, entry)| {
                let mut entry = entry.clone();
                entry["sent"] = if number < self.accepted {
                    true.into()
                } else if number == self.accepted && self.asked {
                    Value::Null
                } else {
                    false.into()
                };
                entry
            })
            .collect();
        json!({
            "applied": null,
            "check": null,
            "plan": self.plan,
            "result": { self.name: entries },
        })
    }
}

/// Notes how far the requests of a plan got.
fn so_far(env: &mut Env, accepted: usize, asked: bool) {
    if let Some(unfinished) = &mut env.unfinished {
        unfinished.accepted = accepted;
        unfinished.asked = asked;
    }
}

/// Decides about the plan and, once it is approved, sends it. An error means
/// that nothing was changed.
pub async fn begin(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    plan: WritePlan,
) -> Result<Progress> {
    begin_after(env, options, session, approval, plan, async |_| Ok(())).await
}

/// `begin` for a write that cannot name a version. `look` checks again, after
/// the approval and just before the request, and its error stops the write.
pub async fn begin_after(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    plan: WritePlan,
    look: impl AsyncFnOnce(&mut Env) -> Result<()>,
) -> Result<Progress> {
    let approved = approve(env, options, approval, plan).await?;
    if !approval.yes {
        // Whoever was asked has just read the plan.
        session.transport.quiet.spoke();
    }
    let write = match approved {
        Approved::No(outcome) => return Ok(Progress::Done(outcome)),
        Approved::Yes(write) => write,
    };
    look(env).await?;
    // From here on, whatever stops the command must say that the change may
    // have been made.
    env.sent_write = true;
    let mut write = *write;
    if let Some(unfinished) = &mut env.unfinished {
        unfinished.plan = write.0.to_json();
    }
    let mut refused = false;
    loop {
        so_far(env, write.0.at, true);
        // A refusal does not give the plan back.
        let asked = write.0.clone();
        let (mut plan, answer, monitor) = match session.transport.send(write, &mut env.stderr).await
        {
            Ok(sent) => sent,
            Err(error) if asked.at == 0 => {
                env.sent_write = false;
                return Err(error);
            }
            // The requests before it were carried out.
            Err(error) => {
                let reason = error.to_string();
                refused = true;
                so_far(env, asked.at, false);
                (asked, WriteAnswer::Unclear(reason), None)
            }
        };
        let number = plan.at + 1;
        let all = plan.bodies.len();
        if matches!(answer, WriteAnswer::Accepted(_)) {
            so_far(env, number, false);
        }
        let answer = match answer {
            WriteAnswer::Accepted(_) if number < all => {
                plan.at = number;
                write = ApprovedWrite(plan);
                continue;
            }
            WriteAnswer::Unclear(reason) if all > 1 => {
                WriteAnswer::Unclear(format!("it stopped at request {number} of {all}: {reason}"))
            }
            answer => answer,
        };
        return Ok(Progress::Sent(Box::new(Sent {
            plan,
            answer,
            refused,
            monitor,
        })));
    }
}

/// `begin` for a file. The approved write opens a session, which changes
/// nothing yet, and then the file at `path` is sent to it. Whatever stops that
/// before the end leaves a session for `cli::drive` to cancel.
pub async fn upload(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    plan: WritePlan,
    path: &Path,
    pinned: Option<&Pinned>,
) -> Result<Progress> {
    let approved = approve(env, options, approval, plan).await?;
    if !approval.yes {
        // Whoever was asked has just read the plan.
        session.transport.quiet.spoke();
    }
    let write = match approved {
        Approved::No(outcome) => return Ok(Progress::Done(outcome)),
        Approved::Yes(write) => write,
    };
    let sent = send_file(env, session, write, path, pinned).await;
    if env.sent_write {
        return sent;
    }
    sent.map_err(|error| error.context("nothing was changed"))
}

async fn send_file(
    env: &mut Env,
    session: &Session,
    write: Box<ApprovedWrite>,
    path: &Path,
    pinned: Option<&Pinned>,
) -> Result<Progress> {
    let transport = &session.transport;
    // For Ctrl-C before the answer, when there is no address to cancel at.
    env.cleanup = Some(Box::pin(async {
        "if an upload was started, SharePoint drops it when it expires".to_owned()
    }));
    let sent = transport.send(*write, &mut env.stderr).await;
    env.cleanup = None;
    let (plan, answer, _) = sent.map_err(|error| match error.api() {
        Some(refusal) if refusal.status == 412 => error.context(
            "the file in SharePoint has changed since the plan was made. Look at it, then \
                 run the command again",
        ),
        _ => error.context("the upload could not be started"),
    })?;
    let started = match answer {
        WriteAnswer::Accepted(value) => value,
        WriteAnswer::Unclear(reason) => {
            return Err(SpoError::message(format!(
                "the upload could not be started: {reason}"
            )))
        }
    };
    let target = transport.upload_session(&started)?;
    env.cleanup = Some(Box::pin(transport.cancel_upload(&target)));
    let Some(content) = &plan.content else {
        return Err(SpoError::message("the plan has no content to send"));
    };
    let answer = upload::send(env, transport, &target, path, content, pinned).await?;
    Ok(Progress::Sent(Box::new(Sent {
        plan,
        answer,
        refused: false,
        monitor: None,
    })))
}

enum Approved {
    /// It is not to be sent, and has been shown.
    No(Outcome),
    Yes(Box<ApprovedWrite>),
}

/// Shows the plan or has it approved.
async fn approve(
    env: &mut Env,
    options: &OutputOptions,
    approval: &Approval,
    plan: WritePlan,
) -> Result<Approved> {
    let interactive = env.stdin_is_terminal && env.stderr_is_terminal;
    let input = env.input.clone();
    let redactor = env.redactor.clone();
    let json = options.format == OutputFormat::Json;
    match decide(
        plan,
        approval,
        interactive,
        input.as_ref(),
        &mut env.stderr,
        &redactor,
    )
    .await?
    {
        Decision::DryRun(plan) => {
            if json {
                let document = document(env, options, &plan)?;
                return Ok(Approved::No(Outcome::finished(0, Some(document))));
            }
            plan.write_text(&mut env.stdout, &redactor)?;
            writeln!(env.stdout, "Dry run: nothing was changed.")?;
            Ok(Approved::No(Outcome::finished(0, None)))
        }
        Decision::NotApplied(plan, reason) => {
            if json {
                // Whole whatever --results-only says: bare results would hide
                // that nothing was done.
                let whole = OutputOptions {
                    results_only: false,
                    ..options.clone()
                };
                let mut document = document(env, &whole, &plan)?;
                document["error"] =
                    json!({"code": reason.code(), "status": 0, "message": reason.message()});
                return Ok(Approved::No(Outcome::finished(3, Some(document))));
            }
            if reason != NotApplied::Declined {
                plan.write_text(&mut env.stderr, &redactor)?;
            }
            writeln!(env.stderr, "Not applied: {}", reason.message())?;
            Ok(Approved::No(Outcome::finished(3, None)))
        }
        Decision::Approved(write) => Ok(Approved::Yes(Box::new(write))),
    }
}

/// The JSON of a plan that was not sent.
fn document(env: &Env, options: &OutputOptions, plan: &WritePlan) -> Result<Value> {
    options.untrusted_json_value(
        results(plan, Some(false), None, None),
        1,
        None,
        &env.redactor,
    )
}

fn results(
    plan: &WritePlan,
    applied: Option<bool>,
    check: Option<&Check>,
    result: Option<Value>,
) -> Value {
    json!({
        "applied": applied,
        "check": check.map(Check::as_str),
        "plan": plan.to_json(),
        "result": result,
    })
}

/// What reading back a write showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// What was asked for is there.
    Verified,
    /// SharePoint made the file and then changed what is in it, as it does
    /// with Office files.
    Rewritten,
    /// SharePoint accepted the write, and something else is there.
    Different(String),
    /// It could not be told whether the write was carried out.
    Unverified(String),
}

impl Check {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Rewritten => "rewritten-by-service",
            Self::Different(_) => "different",
            Self::Unverified(_) => "unverified",
        }
    }
}

/// What asking for the one thing that a request took away showed
/// (`docs/safety.md`, "What `verified` means after a removal").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// The service said that it has no such thing: HTTP 404, with this code.
    Gone { code: String },
    /// It answered, and what was taken away is not there: somebody who is no
    /// administrator any more, or what a principal was given without the role.
    Without,
    /// The site refused the account that took itself away, with this code,
    /// and had called it an administrator just before the request. A site
    /// never refuses its own administrators (`Asked::shut_out`).
    ShutOut { code: String },
    /// It is still there.
    There,
    /// The question did not tell: why, and the status and the code of a
    /// refusal. `answered` says that the service did answer, with something
    /// that is about another thing, is a part, or contradicts itself. Then
    /// what it would say of the thing is not known, and a list with a total
    /// does not make up for that: the two reads disagree about what is there.
    Unknown {
        why: String,
        status: Option<u16>,
        code: Option<String>,
        answered: bool,
    },
}

/// Whether `code` is `number, name`, both compared whole. Only the space
/// after the comma may be missing.
fn hresult_is(code: &str, number: &str, name: &str) -> bool {
    code.split_once(',').is_some_and(|(first, rest)| {
        first == number && rest.strip_prefix(' ').unwrap_or(rest) == name
    })
}

/// The code with which a service was seen to answer, with HTTP 404, that the
/// one thing that was asked for is not there (Observed, `docs/api-notes.md`).
/// A 404 with another code may be about something else: what held the thing
/// was moved or deleted in the moment before, or the address is not known
/// there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoneCode {
    /// A member that a group does not have, and a number that a site does
    /// not have for anybody.
    NoSuchUser,
    /// A principal to whom nothing is given.
    NothingGiven,
    /// A permission of a site that Microsoft Graph does not have.
    NoSuchPermission,
}

impl GoneCode {
    /// Whether `code` is the one, compared whole and never by its words.
    /// SharePoint's is `HRESULT, type name`, and both parts count: the same
    /// type name with another number is another answer, such as
    /// `-2130575338, System.ArgumentException` for a row that is not there.
    /// Only the space after the comma may be missing.
    fn is(self, code: &str) -> bool {
        let both = |number: &str, name: &str| hresult_is(code, number, name);
        match self {
            Self::NoSuchUser => both(
                "-1",
                "Microsoft.SharePoint.Client.ResourceNotFoundException",
            ),
            Self::NothingGiven => both("-1", "System.ArgumentException"),
            Self::NoSuchPermission => code == "itemNotFound",
        }
    }
}

impl Asked {
    /// What a refusal of the question says. Only a 404 with the code that
    /// was seen for this question says that the thing is gone, never its
    /// words and never another 404. Whoever asks has just read what held the
    /// thing, so it answered a moment earlier.
    pub fn refused(error: &SpoError, gone: GoneCode) -> Self {
        match error.api() {
            Some(refusal) if refusal.status == 404 && gone.is(&refusal.code) => Self::Gone {
                code: refusal.code.clone(),
            },
            refusal => Self::unknown(error, refusal.map(|refusal| refusal.status)),
        }
    }

    /// A refusal of the question about the account that took itself away from
    /// the administrators of a site, when the site had called it an
    /// administrator just before: that a site refuses an account for want of
    /// access then says that it is none any more. Only a 403 with the code
    /// that was seen for this counts (Observed, `docs/api-notes.md`), compared
    /// whole, and never one that asks for another sign-in, which
    /// administrators get too. Anything else is a question that failed.
    pub fn shut_out(error: &SpoError) -> Self {
        match error.api() {
            Some(refusal)
                if refusal.status == 403
                    && error.kind() == Some(ErrorKind::AccessDenied)
                    && hresult_is(
                        &refusal.code,
                        "-2147024891",
                        "System.UnauthorizedAccessException",
                    ) =>
            {
                Self::ShutOut {
                    code: refusal.code.clone(),
                }
            }
            _ => Self::failed(error),
        }
    }

    /// A question that failed, where a 404 would not be about the thing.
    pub fn failed(error: &SpoError) -> Self {
        Self::unknown(error, error.api().map(|refusal| refusal.status))
    }

    fn unknown(error: &SpoError, status: Option<u16>) -> Self {
        Self::Unknown {
            why: error.to_string(),
            status,
            code: error.api().map(|refusal| refusal.code.clone()),
            answered: !Self::no_answer(error),
        }
    }

    /// Whether `error` means that the question got no answer about the
    /// thing at all: the service refused it with a status of refusal, or
    /// no token was to be had. It goes by the kind of the
    /// error and never by its words. Everything else is an answer that came
    /// and could not be used, such as a success without the body that
    /// belongs to it, an error inside a success, one that is too large or a
    /// redirect: the service said something, and nobody knows what about
    /// the thing.
    fn no_answer(error: &SpoError) -> bool {
        match error {
            SpoError::Context { source, .. } => Self::no_answer(source),
            SpoError::Api(refusal) => refusal.status >= 400,
            SpoError::TokenUnavailable { .. } => true,
            // A connection that broke may have broken in the middle of a
            // success: whether an answer had begun is not known, so it does
            // not count as none.
            _ => false,
        }
    }

    /// An answer that came and was not understood, or was not whole.
    pub fn unclear(why: &str) -> Self {
        Self::Unknown {
            why: why.to_owned(),
            status: None,
            code: None,
            answered: true,
        }
    }
}

/// How a removal is told from what was read after it, once the list that
/// was read no longer has the thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub asked: Asked,
    /// Whether that list came whole, with the service's own total.
    pub counted: bool,
}

/// The words of one command for `Removal::check`.
pub struct RemovalWords<'a> {
    /// "the member".
    pub it: &'a str,
    /// What the list shows: "the members that SharePoint listed no longer
    /// include them".
    pub list_lacks: &'a str,
    /// "they are not in the group".
    pub gone: &'a str,
    /// "they are still in the group".
    pub there: &'a str,
}

impl Removal {
    /// What shows that the thing is gone: the question about it alone, or a
    /// list with a total when that question was refused or failed. `None`
    /// if nothing does. A question that was answered with something else
    /// than was asked, or with a part, leaves two reads that do not agree,
    /// and then the total proves nothing either.
    pub fn proof(&self) -> Option<&'static str> {
        match &self.asked {
            Asked::Gone { .. } | Asked::Without | Asked::ShutOut { .. } => Some("asked"),
            Asked::There => None,
            Asked::Unknown { answered, .. } => (self.counted && !answered).then_some("total"),
        }
    }

    /// `sent` says how the request was taken, and `accepted` whether that
    /// was clear. A list without a total proves nothing by what it lacks
    /// (rule 8), so without a proof the removal is `unverified`.
    pub fn check(&self, sent: &str, accepted: bool, words: &RemovalWords<'_>) -> Check {
        let RemovalWords {
            it,
            list_lacks,
            gone,
            there,
        } = words;
        match (&self.asked, accepted) {
            (Asked::There, true) => {
                Check::Different(format!("{sent}, but asked about {it} alone, {there}"))
            }
            (Asked::There, false) => Check::Unverified(format!(
                "{sent}, and asked about {it} alone, {there}. Look again before you repeat the \
                 command"
            )),
            (Asked::Unknown { why, .. }, _) if !self.counted => Check::Unverified(format!(
                "{sent}, and {list_lacks}. That list came without a total, so it does not show \
                 that {gone}, and the question about {it} alone did not tell: {why}"
            )),
            (
                Asked::Unknown {
                    why,
                    answered: true,
                    ..
                },
                _,
            ) => Check::Unverified(format!(
                "{sent}, and {list_lacks}. That list came with a total, but the question about \
                 {it} alone got an answer that does not go with it, so nothing shows that \
                 {gone}: {why}"
            )),
            (_, true) => Check::Verified,
            (_, false) => Check::Unverified(format!(
                "{sent}. Now {gone}. This request may have done it, or someone else"
            )),
        }
    }

    /// A line for `--verbose`: which answer the question about `it` alone
    /// got, and whether the list had a total.
    pub fn told(&self, it: &str) -> String {
        let answer = match &self.asked {
            Asked::Gone { code } => format!("HTTP 404 (code: {code}), so it is gone"),
            Asked::Without => "it is there, without what was taken away".to_owned(),
            Asked::ShutOut { code } => format!(
                "HTTP 403 (code: {code}), and before the request the site called this account an \
                 administrator, so it is none any more"
            ),
            Asked::There => "it is still there".to_owned(),
            Asked::Unknown {
                status: Some(status),
                code,
                ..
            } => format!(
                "HTTP {status} (code: {}), which does not tell",
                code.as_deref().unwrap_or_default()
            ),
            Asked::Unknown { .. } => "an answer that does not tell".to_owned(),
        };
        format!(
            "asked about {it} alone: {answer}. The list that no longer has it came {} a total",
            if self.counted { "with" } else { "without" }
        )
    }

    /// For `--json`: what the question about the one thing showed, with the
    /// status and code where it was refused, and what the report rests on.
    pub fn to_json(&self) -> Value {
        let (asked, status, code) = match &self.asked {
            Asked::Gone { code } => ("notFound", Some(404), Some(code.clone())),
            Asked::Without => ("without", None, None),
            Asked::ShutOut { code } => ("shutOut", Some(403), Some(code.clone())),
            Asked::There => ("there", None, None),
            Asked::Unknown { status, code, .. } => ("unknown", *status, code.clone()),
        };
        json!({
            "asked": asked,
            "status": status,
            "code": code,
            "listHadTotal": self.counted,
            "proof": self.proof(),
        })
    }
}

/// Prints what became of a write. Anything but `Verified` and
/// `Rewritten` exits 4 (R-20).
/// `applied` is `null` in JSON when it is not known.
pub fn report(
    env: &mut Env,
    options: &OutputOptions,
    sent: Box<Sent>,
    check: &Check,
    result: Option<Value>,
    mut fields: Vec<(&'static str, String)>,
) -> Result<Outcome> {
    let (applied, reasons) = match check {
        Check::Verified | Check::Rewritten => (Some(true), Vec::new()),
        // It can quote a name from the tenant.
        Check::Different(reason) | Check::Unverified(reason) => {
            (None, vec![env.redactor.redact_encoded(reason)])
        }
    };
    fields.push(("Check", check.as_str().to_owned()));
    deliver(
        env,
        options,
        results(&sent.plan, applied, Some(check), result),
        1,
        &Completeness {
            reasons,
            note: (*check == Check::Rewritten).then_some(
                "the content was not verified: SharePoint rewrites Office files when they arrive, so \
                 the size or hash there is not that of the original, and spo cannot tell that \
                 from damage",
            ),
            ..Completeness::default()
        },
        Human::Fields(fields),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::ScriptedInput;

    #[test]
    fn a_version_tag_names_one_version() {
        for good in ["\"{0A},3\"", "W/\"x\""] {
            assert!(is_one_version(good), "{good}");
        }
        for bad in ["", "*", "\"\"", "\"", "x", "\"a\", \"b\"", "\"a\n\"", "W/*"] {
            assert!(!is_one_version(bad), "{bad}");
        }
    }

    fn plan() -> WritePlan {
        WritePlan {
            command: "folder create",
            account: "alex@contoso.example".into(),
            tenant: "00000000-0000-4000-8000-000000000002".into(),
            host: "graph.microsoft.com".into(),
            path: "/v1.0/drives/D/items/I/children".into(),
            route: WriteRoute::CreateChild {
                drive: "D".into(),
                folder: "I".into(),
            },
            bodies: vec![b"{}".to_vec()],
            at: 0,
            more: Vec::new(),
            brief: false,
            if_match: None,
            version: None,
            content: None,
            digest: "a".repeat(64),
            effects: vec!["Creates a folder".into()],
            warnings: Vec::new(),
            preflight: Vec::new(),
            to_type: None,
            read: None,
        }
    }

    async fn decided(approval: Approval, interactive: bool, answers: &[&str]) -> (String, usize) {
        let input = ScriptedInput::new(answers);
        let decision = decide(
            plan(),
            &approval,
            interactive,
            &input,
            &mut Vec::new(),
            &Redactor::new(),
        )
        .await
        .unwrap();
        let name = match decision {
            Decision::DryRun(plan) => format!("dry run, {} warnings", plan.warnings.len()),
            Decision::Approved(_) => "approved".to_owned(),
            Decision::NotApplied(_, reason) => reason.code().to_owned(),
        };
        (name, input.reads())
    }

    #[tokio::test]
    async fn only_a_clear_yes_approves() {
        for (answers, wanted) in [
            (&["y"][..], "approved"),
            (&[" YES "], "approved"),
            (&["n"], "Declined"),
            (&[""], "Declined"),
            (&["yep"], "Declined"),
            (&[], "Declined"),
        ] {
            let (name, reads) = decided(Approval::default(), true, answers).await;
            assert_eq!((name.as_str(), reads), (wanted, 1), "{answers:?}");
        }
        // Nobody to ask.
        let no_input = Approval {
            no_input: true,
            ..Approval::default()
        };
        for (approval, interactive) in [(Approval::default(), false), (no_input, true)] {
            let (name, reads) = decided(approval, interactive, &["y"]).await;
            assert_eq!((name.as_str(), reads), ("ConfirmationRequired", 0));
        }
    }

    #[tokio::test]
    async fn a_dry_run_wins_and_a_wrong_digest_stops_a_yes() {
        let approval = |dry_run, digest: &str| Approval {
            dry_run,
            yes: true,
            no_input: false,
            expect_digest: Some(digest.repeat(64)),
        };
        for (approval, wanted) in [
            (approval(true, "a"), "dry run, 0 warnings"),
            (approval(true, "b"), "dry run, 1 warnings"),
            (approval(false, "a"), "approved"),
            (approval(false, "b"), "DigestMismatch"),
        ] {
            assert_eq!(decided(approval, true, &["y"]).await, (wanted.into(), 0));
        }
        // A digest says which plan, and is no approval of it.
        let digest_alone = Approval {
            expect_digest: Some("a".repeat(64)),
            ..Approval::default()
        };
        let (name, _) = decided(digest_alone, false, &[]).await;
        assert_eq!(name, "ConfirmationRequired");
    }

    #[test]
    fn a_digest_covers_each_field_and_where_it_ends() {
        let base = digest(&[b"ab", b"c"]);
        assert_eq!(base.len(), 64);
        assert_ne!(base, digest(&[b"a", b"bc"]));
        assert_ne!(base, digest(&[b"ab", b"d"]));
        assert_eq!(expected_digest(&base.to_uppercase()).unwrap(), base);
        for bad in ["", "abc", &"g".repeat(64)] {
            let error = expected_digest(bad).unwrap_err().to_string();
            assert!(error.contains("64 hexadecimal"), "{error}");
        }
    }
}
