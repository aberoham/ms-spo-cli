//! `doctor`: what this account can do, and what stops it
//! (`docs/SPEC.md` section 6.3). Every line is `have`, `missing` or
//! `unknown`, with its evidence. "Unknown" is never reported as "missing".

use clap::Args;
use serde_json::{json, Value};

use super::site::{is_answer, place, Seen};
use super::{deliver, yes_no, Completeness, Human, Session};
use crate::capability::{self, scope_holds, Need, Status, GRAPH_SETTINGS};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::hosts::Resource;
use crate::http::TOKEN_VALIDITY;
use crate::model::wire::text;
use crate::output::OutputOptions;
use crate::path::{Place, ServerRelativePath, Typed};
use crate::surface::{graph, rest};
use crate::token::{Access, Credential, TokenProvider};

pub const LONG_ABOUT: &str = "\
Show what the signed-in account can do, and what stops it. doctor only reads.

It gets a token for each host, asks each host one question, and compares the \
answers with what every command declares it needs. Each line says have, \
missing or unknown. Unknown means that doctor could not tell, and never that \
the answer is no.

With --site it also asks about one site. With --for it checks one command.

The exit code is 0 when every check was made, whatever the answers were, and \
4 when a check could not be made.";

pub const EXAMPLES: &str = "\
Examples:
  spo doctor
  spo doctor --site /sites/finance
  spo doctor --for \"file download\" --site /sites/finance --json";

#[derive(Debug, Clone, Args)]
pub struct DoctorArgs {
    #[arg(long, value_name = "SITE", help = "Also ask about this site")]
    site: Option<String>,
    #[arg(
        long = "for",
        value_name = "COMMAND",
        help = "Check one command, such as \"file list\""
    )]
    command: Option<String>,
}

pub struct Doctor {
    site: Option<Typed>,
    need: Option<&'static Need>,
}

impl DoctorArgs {
    pub fn check(self) -> Result<Doctor> {
        Ok(Doctor {
            site: self
                .site
                .map(|site| Typed::parse("--site", &site)?.site("--site"))
                .transpose()?,
            need: self
                .command
                .map(|command| {
                    let command = command.split_whitespace().collect::<Vec<_>>().join(" ");
                    let command = command.strip_prefix("spo ").unwrap_or(&command);
                    capability::need(command).ok_or_else(|| {
                        SpoError::message(format!(
                            "--for names no command that doctor can check; it checks: {}",
                            capability::needs()
                                .map(|need| need.command)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ))
                    })
                })
                .transpose()?,
        })
    }
}

/// One answer and why.
struct Check {
    section: &'static str,
    name: String,
    status: Status,
    evidence: String,
}

impl Check {
    fn new(
        section: &'static str,
        name: impl Into<String>,
        status: Status,
        evidence: impl Into<String>,
    ) -> Self {
        Self {
            section,
            name: name.into(),
            status,
            evidence: evidence.into(),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "section": self.section,
            "check": self.name,
            "status": self.status.as_str(),
            "evidence": self.evidence,
        })
    }
}

/// What an error says about a yes-or-no question. The server's own "no" is
/// `missing`; a failure to ask is `unknown`, and a reason for exit 4.
fn judge(error: &SpoError) -> (Status, bool) {
    if error.is_consent_required()
        || is_answer(error)
        || matches!(
            error.kind(),
            Some(ErrorKind::TokenRefused | ErrorKind::ClaimsChallenge)
        )
        // Any other refusal by the identity platform: a policy, an
        // unknown host, an app that is not assigned.
        || error.oauth().is_some_and(|refusal| refusal.status < 500)
    {
        (Status::Missing, true)
    } else {
        (
            Status::Unknown,
            matches!(error, SpoError::TenantHostUnknown),
        )
    }
}

pub async fn run(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    doctor: Doctor,
) -> Result<Outcome> {
    let mut checks = Vec::new();
    let mut completeness = Completeness::default();
    let access = session.credential.access;

    // Hosts: a token, then one question that needs no more than sign-in.
    let mut hosts: Vec<(Resource, Status)> = Vec::new();
    for resource in Resource::ALL {
        let (status, evidence, asked) = if access.resources().contains(&resource) {
            host(env, session, resource).await
        } else {
            (
                Status::Unknown,
                format!(
                    "not tried: access level {} does not use it; 'spo auth login --access \
                     admin-read' does",
                    access.as_str()
                ),
                true,
            )
        };
        if !asked {
            completeness
                .reasons
                .push(format!("{} host: {evidence}", resource.as_str()));
        }
        hosts.push((resource, status));
        checks.push(Check::new("Hosts", resource.as_str(), status, evidence));
    }
    let credential = session.provider.credential().await;

    let settings = settings(env, session, &credential, &hosts, &mut completeness).await;
    let role = settings.status;
    checks.push(settings);

    let mut site_status = None;
    let mut site_facts = Value::Null;
    if let Some(typed) = &doctor.site {
        let place = place(session, typed)?;
        let (found, status, facts) = site(env, session, &place, &mut completeness).await?;
        checks.extend(found);
        site_status = Some(status);
        site_facts = facts;
    }

    for need in capability::needs() {
        if doctor.need.is_none_or(|wanted| wanted == need) {
            let (status, evidence) = command(need, &credential, &hosts, role, site_status);
            checks.push(Check::new("Commands", need.command, status, evidence));
        }
    }

    let results = json!({
        "account": credential.email,
        "signIn": "delegated",
        "access": access.as_str(),
        "tenantHost": credential.hosts.as_ref().map(|hosts| hosts.host(Resource::Tenant)),
        "scopes": credential.tokens.iter().map(|(resource, token)| (
            resource.as_str().to_owned(),
            Value::from(token.scope.clone()),
        )).collect::<serde_json::Map<_, _>>(),
        "siteFacts": site_facts,
        "checks": checks.iter().map(Check::to_json).collect::<Vec<_>>(),
    });
    let rows = checks
        .iter()
        .map(|check| {
            vec![
                check.section.to_owned(),
                check.name.clone(),
                check.status.as_str().to_owned(),
                check.evidence.clone(),
            ]
        })
        .collect();
    // Graph's permissions and SharePoint's are different sets that look
    // alike, so each is shown with its host.
    let scope = |resource| credential.scope(resource).unwrap_or("no token").to_owned();
    deliver(
        env,
        options,
        results,
        checks.len(),
        &completeness,
        Human::Table {
            about: vec![
                (
                    "Identity",
                    format!(
                        "{}, delegated, access level: {}",
                        credential.email,
                        access.as_str()
                    ),
                ),
                ("Graph permissions", scope(Resource::Graph)),
                ("SharePoint permissions", scope(Resource::Tenant)),
            ],
            headers: &["SECTION", "CHECK", "STATUS", "EVIDENCE"],
            rows,
        },
    )
}

/// Whether a host gives a token and accepts it. The last value is whether
/// the question could be asked.
async fn host(env: &mut Env, session: &Session, resource: Resource) -> (Status, String, bool) {
    let token = session.provider.token(resource, TOKEN_VALIDITY).await;
    if let Err(error) = token {
        let (status, asked) = judge(&error);
        return (status, error.to_string(), asked);
    }
    let answer = match resource {
        Resource::Graph => graph::root_site(&session.transport, &mut env.stderr).await,
        _ => {
            let root = Place {
                resource,
                path: ServerRelativePath::root(),
            };
            rest::current_user(&session.transport, &root, &mut env.stderr).await
        }
    };
    let minutes = session
        .provider
        .credential()
        .await
        .tokens
        .get(&resource)
        .map(|token| token.expires_at.duration_since(env.clock.now()).as_mins())
        .unwrap_or_default();
    match answer {
        Ok(_) => (Status::Have, format!("token, {minutes} min"), true),
        // Someone without a permission on the root site still has a working
        // token. On the admin host the same answer means no role.
        Err(error) if is_answer(&error) && resource != Resource::Admin => (
            Status::Have,
            format!(
                "token, {minutes} min; its root site answered HTTP {}",
                error.metadata().1
            ),
            true,
        ),
        Err(error) => {
            let (status, asked) = judge(&error);
            (status, error.to_string(), asked)
        }
    }
}

/// Whether the tenant's settings can be read, which tells an administrator
/// or Global Reader from everybody else.
async fn settings(
    env: &mut Env,
    session: &Session,
    credential: &Credential,
    hosts: &[(Resource, Status)],
    completeness: &mut Completeness,
) -> Check {
    let check = |status, evidence: String| Check::new("Tenant", "read settings", status, evidence);
    if !credential.access.allows(Access::AdminRead) {
        return check(
            Status::Unknown,
            format!(
                "not tried: access level is {}; 'spo auth login --access admin-read' tells whether \
                 the account has a tenant role",
                credential.access.as_str()
            ),
        );
    }
    if hosts.contains(&(Resource::Graph, Status::Missing)) {
        return check(
            Status::Missing,
            "Microsoft Graph refuses this sign-in".into(),
        );
    }
    match graph::tenant_settings(&session.transport, &mut env.stderr).await {
        Ok(_) => check(Status::Have, "Microsoft Graph showed them".into()),
        Err(error) if error.kind() == Some(ErrorKind::AccessDenied) => {
            let scope = credential.scope(Resource::Graph).unwrap_or_default();
            if scope_holds(scope, GRAPH_SETTINGS) == Some(false) {
                check(
                    Status::Missing,
                    format!(
                        "HTTP 403: the token does not hold {}, so the role is not known",
                        GRAPH_SETTINGS[0]
                    ),
                )
            } else {
                check(
                    Status::Missing,
                    "HTTP 403: needs SharePoint Administrator or Global Reader".into(),
                )
            }
        }
        Err(error) => {
            let (status, asked) = judge(&error);
            if !asked {
                completeness
                    .reasons
                    .push(format!("tenant settings: {error}"));
            }
            check(status, error.to_string())
        }
    }
}

/// What can be told about one site. The status is whether it can be read.
async fn site(
    env: &mut Env,
    session: &Session,
    place: &Place,
    completeness: &mut Completeness,
) -> Result<(Vec<Check>, Status, Value)> {
    let seen = Seen::look(env, session, place).await;
    let mut checks = Vec::new();
    let mut ask = |name: &str, answer: std::result::Result<String, &SpoError>| {
        let (status, evidence) = match answer {
            Ok(evidence) => (Status::Have, evidence),
            Err(error) => {
                let (status, asked) = judge(error);
                if !asked {
                    completeness.reasons.push(format!("site, {name}: {error}"));
                }
                (status, error.to_string())
            }
        };
        checks.push(Check::new("Site", name, status, evidence));
        status
    };
    let graph = ask(
        "through Graph",
        seen.graph
            .as_ref()
            .map(|site| site.web_url.clone().unwrap_or_default()),
    );
    let web = ask(
        "through SharePoint",
        seen.web
            .as_ref()
            .map(|web| text(web, &["Url"]).unwrap_or_default()),
    );
    let details = seen.details();
    if seen.web.is_ok() {
        let user = rest::current_user(&session.transport, place, &mut env.stderr).await;
        let admin = user
            .as_ref()
            .ok()
            .and_then(|user| user.get("IsSiteAdmin"))
            .and_then(Value::as_bool);
        let flag = |status: Option<bool>| match status {
            Some(true) => Status::Have,
            Some(false) => Status::Missing,
            None => Status::Unknown,
        };
        checks.push(Check::new(
            "Site",
            "site admin",
            flag(admin),
            match &user {
                Ok(_) => "from SharePoint's record of you on the site".to_owned(),
                Err(error) => error.to_string(),
            },
        ));
        let permissions = text(&details, &["permissions", "summary"]);
        checks.push(Check::new(
            "Site",
            "your permissions",
            if permissions.is_some() {
                Status::Have
            } else {
                Status::Unknown
            },
            permissions.unwrap_or_else(|| "SharePoint's answer did not hold them".to_owned()),
        ));
        // Facts about the site, not things to have or lack.
        let known = |key: &str| yes_no(details.get(key).and_then(Value::as_bool));
        let word = |key: &str| text(&details, &[key]).unwrap_or_else(|| "not shown".to_owned());
        for (name, value) in [
            ("read-only", known("readOnly")),
            ("write locked", known("writeLocked")),
            ("Microsoft 365 group", known("groupConnected")),
            ("Teams channel site", known("channelSite")),
            ("sensitivity label", word("sensitivityLabel")),
        ] {
            let status = if value == "unknown" || value == "not shown" {
                Status::Unknown
            } else {
                Status::Have
            };
            let evidence = match status {
                Status::Have => value,
                _ => "SharePoint did not say".to_owned(),
            };
            checks.push(Check::new("Site", name, status, evidence));
        }
    }
    let status = match (graph, web) {
        (Status::Have, _) => Status::Have,
        (Status::Missing, Status::Missing) => Status::Missing,
        _ => Status::Unknown,
    };
    Ok((checks, status, details))
}

/// Whether a command can work, from its declared needs and the answers so
/// far.
fn command(
    need: &Need,
    credential: &Credential,
    hosts: &[(Resource, Status)],
    role: Status,
    site: Option<Status>,
) -> (Status, String) {
    if !credential.access.allows(need.access) {
        return (
            Status::Missing,
            format!(
                "needs access level {level}: 'spo auth login --access {level}'",
                level = need.access.as_str()
            ),
        );
    }
    let of = |resource: &Resource| {
        hosts
            .iter()
            .find(|(known, _)| known == resource)
            .map_or(Status::Unknown, |(_, status)| *status)
    };
    for wanted in [Status::Missing, Status::Unknown] {
        if let Some(resource) = need
            .resources
            .iter()
            .find(|resource| of(resource) == wanted)
        {
            return (wanted, format!("depends on the {} host", resource.as_str()));
        }
    }
    for (resource, sufficient) in [
        (Resource::Graph, need.graph),
        (Resource::Tenant, need.sharepoint),
    ] {
        let Some(least) = sufficient.first() else {
            continue;
        };
        if scope_holds(credential.scope(resource).unwrap_or_default(), sufficient) == Some(false) {
            return (
                Status::Missing,
                format!(
                    "the {} token does not hold {least}; an administrator has to consent to it",
                    resource.as_str()
                ),
            );
        }
    }
    if let Some(name) = need.role {
        if role != Status::Have {
            return (role, format!("needs the role {name}"));
        }
    }
    if !need.per_site {
        return (Status::Have, String::new());
    }
    match site {
        None => (
            Status::Unknown,
            "depends on the site: doctor --site <site>".to_owned(),
        ),
        Some(Status::Have) => (Status::Have, "on this site".to_owned()),
        // A file can be shared with someone who may not open its site.
        Some(Status::Missing) if need.command != "site get" => (
            Status::Unknown,
            "this site is closed to the account; single files in it may be shared".to_owned(),
        ),
        Some(status) => (status, "on this site".to_owned()),
    }
}
