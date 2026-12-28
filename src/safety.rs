//! Plan, approve, send once, read back (`docs/SPEC.md` section 7).
//!
//! A command that changes the tenant looks first, with reads only, and builds
//! a `WritePlan`. `begin` shows the plan or has it approved, and sends it.
//! Only this module can make an `ApprovedWrite`, and only an `ApprovedWrite`
//! can be sent (`http::Transport::send`), as it was shown and once. The
//! command then reads what it changed, and `report` cannot be called without
//! saying what that showed.

use std::io::Write;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::cli::Outcome;
use crate::commands::{deliver, Completeness, Human, Session};
use crate::env::{Env, Input};
use crate::error::{Result, SpoError};
use crate::http::WriteAnswer;
use crate::output::{sanitize, OutputFormat, OutputOptions};
use crate::redact::Redactor;
use crate::routes::WriteRoute;

/// What a command gives to build its plan.
pub struct PlanInput {
    /// The command as typed after `spo`.
    pub command: &'static str,
    pub route: WriteRoute,
    pub body: Value,
    /// What the write changes, as plain sentences.
    pub effects: Vec<String>,
    pub warnings: Vec<String>,
    /// What the reads before it found.
    pub preflight: Vec<String>,
}

/// One write as it will be sent.
#[derive(Debug)]
pub struct WritePlan {
    command: &'static str,
    account: String,
    tenant: String,
    host: String,
    path: String,
    route: WriteRoute,
    /// Serialised once: these bytes are shown, digested and sent.
    body: Vec<u8>,
    digest: String,
    effects: Vec<String>,
    warnings: Vec<String>,
    preflight: Vec<String>,
}

impl WritePlan {
    pub fn new(session: &Session, input: PlanInput) -> Result<Self> {
        let url = input.route.url(session.transport.hosts())?;
        let host = url.host_str().unwrap_or_default().to_owned();
        let path = url.path().to_owned();
        let body = serde_json::to_vec(&input.body)?;
        let account = session.account.email.clone();
        let tenant = session.account.tenant_id.clone();
        let digest = digest(&[
            account.to_lowercase().as_bytes(),
            tenant.to_lowercase().as_bytes(),
            // An address can pass to another person.
            session.account.oid.to_lowercase().as_bytes(),
            input.route.method().as_bytes(),
            host.as_bytes(),
            path.as_bytes(),
            &body,
        ]);
        Ok(Self {
            command: input.command,
            account,
            tenant,
            host,
            path,
            route: input.route,
            body,
            digest,
            effects: input.effects,
            warnings: input.warnings,
            preflight: input.preflight,
        })
    }

    pub fn route(&self) -> &WriteRoute {
        &self.route
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    fn to_json(&self) -> Value {
        json!({
            "command": self.command,
            "account": self.account,
            "tenant": self.tenant,
            "method": self.route.method(),
            "host": self.host,
            "path": self.path,
            "body": serde_json::from_slice::<Value>(&self.body).unwrap_or_default(),
            "digest": self.digest,
            "effects": self.effects,
            "warnings": self.warnings,
            "preflight": self.preflight,
        })
    }

    /// The plan for a person.
    fn write_text(&self, out: &mut dyn Write, redactor: &Redactor) -> Result<()> {
        let clean = |text: &str| sanitize(&redactor.redact_encoded(text));
        writeln!(out, "Plan: spo {}", self.command)?;
        for effect in &self.effects {
            writeln!(out, "  {}", clean(effect))?;
        }
        for (label, value) in [
            ("account", self.account.clone()),
            ("tenant", self.tenant.clone()),
            (
                "request",
                format!("{} https://{}{}", self.route.method(), self.host, self.path),
            ),
            ("body", String::from_utf8_lossy(&self.body).into_owned()),
            ("digest", self.digest.clone()),
        ] {
            writeln!(out, "  {:<8} {}", format!("{label}:"), clean(&value))?;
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
}

impl NotApplied {
    fn code(self) -> &'static str {
        match self {
            Self::ConfirmationRequired => "ConfirmationRequired",
            Self::Declined => "Declined",
            Self::DigestMismatch => "DigestMismatch",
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
/// `yes` approves.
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
        return Ok(Decision::Approved(ApprovedWrite(plan)));
    }
    if approval.no_input || !interactive {
        return Ok(Decision::NotApplied(plan, NotApplied::ConfirmationRequired));
    }
    plan.write_text(prompt, redactor)?;
    write!(prompt, "Apply? [y/N] ")?;
    prompt.flush()?;
    let answer = input.read_line().await?;
    if answer.is_none() {
        // Nothing ended the prompt's line.
        writeln!(prompt)?;
    }
    let answer = answer.unwrap_or_default().trim().to_ascii_lowercase();
    Ok(if matches!(answer.as_str(), "y" | "yes") {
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
                return Ok(Progress::Done(Outcome::finished(0, Some(document))));
            }
            plan.write_text(&mut env.stdout, &redactor)?;
            writeln!(env.stdout, "Dry run: nothing was changed.")?;
            Ok(Progress::Done(Outcome::finished(0, None)))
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
                return Ok(Progress::Done(Outcome::finished(3, Some(document))));
            }
            if reason != NotApplied::Declined {
                plan.write_text(&mut env.stderr, &redactor)?;
            }
            writeln!(env.stderr, "Not applied: {}", reason.message())?;
            Ok(Progress::Done(Outcome::finished(3, None)))
        }
        Decision::Approved(write) => {
            // From here on, whatever stops the command must say that the
            // change may have been made.
            env.sent_write = true;
            match session.transport.send(write, &mut env.stderr).await {
                Ok((plan, answer)) => Ok(Progress::Sent(Box::new(Sent { plan, answer }))),
                Err(error) => {
                    env.sent_write = false;
                    Err(error)
                }
            }
        }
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
    /// SharePoint accepted the write, and something else is there.
    Different(String),
    /// It could not be told whether the write was carried out.
    Unverified(String),
}

impl Check {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Different(_) => "different",
            Self::Unverified(_) => "unverified",
        }
    }
}

/// Prints what became of a write. Anything but `Verified` exits 4 (R-20).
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
        Check::Verified => (Some(true), Vec::new()),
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
            ..Completeness::default()
        },
        Human::Fields(fields),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::ScriptedInput;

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
            body: b"{}".to_vec(),
            digest: "a".repeat(64),
            effects: vec!["Creates a folder".into()],
            warnings: Vec::new(),
            preflight: Vec::new(),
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
