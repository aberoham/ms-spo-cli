//! `doctor`: what this account can do, and what stops it
//! (`docs/SPEC.md` section 6.3). Every line is `have`, `missing` or
//! `unknown`, with its evidence. "Unknown" is never reported as "missing".

use clap::Args;
use serde_json::{json, Value};

use super::site::{is_answer, place, Seen};
use super::{deliver, yes_no, Completeness, Human, Session};
use crate::capability::{
    self, login_with, named_in, scope_holds, Need, Status, GRAPH_DIRECTORY, GRAPH_DIRECTORY_OWNERS,
    GRAPH_SETTINGS, GRAPH_SETTINGS_WRITE, GRAPH_USERS, SHAREPOINT_ADMIN,
};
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

With --site it also asks about one site. With --for it checks one command. \
Without either, the commands whose answer depends on the site share one line \
of the table, and --json has a check for each.

The permissions are those that each token names for its own API. The sign-in \
service repeats the names of the other API in a token, and --json has them \
too, under permissions.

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
            Some(ErrorKind::TokenRefused | ErrorKind::ClaimsChallenge | ErrorKind::SiteLocked)
        )
        // Any other refusal by the identity platform: a policy, an
        // unknown host, an app that is not assigned.
        || error.oauth().is_some_and(|refusal| refusal.status < 500 && refusal.status != 429)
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
                     admin-read{}' does",
                    access.as_str(),
                    login_with(&session.credential)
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

    let (settings, role) = settings(env, session, &credential, &hosts, &mut completeness).await;
    let tenant = Tenant {
        settings: settings.status,
        role,
    };
    checks.push(settings);
    checks.push(directory(&credential));

    let mut site_status = None;
    let mut site_facts = Value::Null;
    if let Some(typed) = &doctor.site {
        let place = place(session, typed)?;
        let (found, status, facts) = site(env, session, &place, &mut completeness).await?;
        checks.extend(found);
        site_status = Some(status);
        site_facts = facts;
    }

    // The requests may have renewed a token.
    let credential = session.provider.credential().await;
    for need in capability::needs() {
        if doctor.need.is_none_or(|wanted| wanted == need) {
            let (status, evidence) =
                command(need, &credential, &hosts, tenant, site_status.as_ref());
            checks.push(Check::new("Commands", need.command, status, evidence));
        }
    }

    let results = json!({
        "account": credential.email,
        "signIn": super::auth::sign_in(&credential),
        "access": access.as_str(),
        "tenantHost": credential.hosts.as_ref().map(|hosts| hosts.host(Resource::Tenant)),
        "scopes": credential.tokens.iter().map(|(resource, token)| (
            resource.as_str().to_owned(),
            Value::from(token.scope.clone()),
        )).collect::<serde_json::Map<_, _>>(),
        "permissions": credential.tokens.iter().map(|(resource, token)| {
            let named = named_in(&token.scope, *resource, credential.is_app());
            (resource.as_str().to_owned(), json!({
                "names": named.own,
                "ofTheOtherApi": named.other,
                "alsoNamed": named.unknown,
                "namedByTheToken": !named.unnamed,
            }))
        }).collect::<serde_json::Map<_, _>>(),
        "siteFacts": site_facts,
        "checks": checks.iter().map(Check::to_json).collect::<Vec<_>>(),
    });
    let rows = rows(&checks, doctor.site.is_none() && doctor.need.is_none());
    // Graph's permissions and SharePoint's are different sets that look
    // alike, so each is shown with its host, and without the names that the
    // sign-in service repeats from the other.
    let scope = |resource| match credential.scope(resource) {
        Some(scope) => named_in(scope, resource, credential.is_app()).line(),
        None => "no token".to_owned(),
    };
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
                        "{}, {}, access level: {}",
                        credential.email,
                        super::auth::sign_in(&credential),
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

/// What every command that works in a site says when no site was named.
const DEPENDS_ON_THE_SITE: &str = "depends on the site: doctor --site <site>";

/// The rows of the table. With `together`, the commands whose answer depends
/// on a site that was not named share one row, where the first of them was:
/// they are most of the commands, and each says the same. `--json` keeps
/// them all.
fn rows(checks: &[Check], together: bool) -> Vec<Vec<String>> {
    let waits = |check: &Check| {
        check.section == "Commands"
            && check.status == Status::Unknown
            && check.evidence == DEPENDS_ON_THE_SITE
    };
    let count = checks.iter().filter(|check| waits(check)).count();
    let together = together && count > 1;
    let mut said = false;
    let mut rows = Vec::new();
    for check in checks {
        if together && waits(check) {
            if !std::mem::replace(&mut said, true) {
                rows.push(vec![
                    check.section.to_owned(),
                    format!("{count} commands"),
                    check.status.as_str().to_owned(),
                    "depend on the site: 'spo doctor --site <site>' checks them there, and 'spo \
                     doctor --json' names them"
                        .to_owned(),
                ]);
            }
            continue;
        }
        rows.push(vec![
            check.section.to_owned(),
            check.name.clone(),
            check.status.as_str().to_owned(),
            check.evidence.clone(),
        ]);
    }
    rows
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
        // token, and so has everybody if it is locked. On the admin host the
        // same answer means no role.
        Err(error)
            if (is_answer(&error) || error.metadata().1 == 423) && resource != Resource::Admin =>
        {
            (
                Status::Have,
                format!(
                    "token, {minutes} min; its root site answered HTTP {}",
                    error.metadata().1
                ),
                true,
            )
        }
        Err(error) => {
            let (status, asked) = judge(&error);
            (status, error.to_string(), asked)
        }
    }
}

/// Whether the token for Graph lets a command look inside a group of the
/// directory. Nothing is asked: there is no group to ask about, and the
/// commands that look say for each group what Graph answered.
fn directory(credential: &Credential) -> Check {
    let scope = credential.scope(Resource::Graph).unwrap_or_default();
    let app = credential.is_app();
    let users = match capability::held_name(scope, GRAPH_USERS) {
        Some(name) => format!("and {name}"),
        None => format!(
            "but not {}, so who is a guest and whose account is disabled may stay unknown",
            GRAPH_USERS[0]
        ),
    };
    let owners = match scope_holds(scope, GRAPH_DIRECTORY_OWNERS, app) {
        Some(true) => "",
        // Not a lack: owners are asked for without it, and have been read so.
        _ => {
            "; it does not name GroupMember.Read.All, which Microsoft documents for the owners \
             of a Microsoft 365 group: spo asks for them all the same, and they have been read \
             without it"
        }
    };
    let (status, evidence) = match scope_holds(scope, GRAPH_DIRECTORY, app) {
        Some(true) => (
            Status::Have,
            format!(
                "the Graph token holds {}, {users}{owners}",
                capability::held_name(scope, GRAPH_DIRECTORY).unwrap_or("a permission for it")
            ),
        ),
        Some(false) => (
            Status::Missing,
            format!(
                "the Graph token holds neither {} nor {}; an administrator can consent to one, \
                 and to {}, for the app. Until then such a group stays 'not known'",
                GRAPH_DIRECTORY[0], GRAPH_DIRECTORY[1], GRAPH_USERS[0]
            ),
        ),
        None => (
            Status::Unknown,
            format!(
                "the Graph token does not show whether it holds {} or {}",
                GRAPH_DIRECTORY[0], GRAPH_DIRECTORY[1]
            ),
        ),
    };
    Check::new(
        "Directory",
        "look inside directory groups",
        status,
        evidence,
    )
}

/// What Graph's answer about the tenant's settings showed.
#[derive(Clone, Copy)]
struct Tenant {
    /// Whether they can be read.
    settings: Status,
    /// Whether the account is an administrator or Global Reader. Missing only
    /// when a token that holds the permission was refused them.
    role: Status,
}

/// Whether the tenant's settings can be read, and whether the account has one
/// of the roles that they open for.
async fn settings(
    env: &mut Env,
    session: &Session,
    credential: &Credential,
    hosts: &[(Resource, Status)],
    completeness: &mut Completeness,
) -> (Check, Status) {
    let judged = |status, role, evidence: String| {
        let check = Check::new("Tenant", "read settings", status, evidence);
        (check, role)
    };
    let check = |status, evidence: String| judged(status, Status::Unknown, evidence);
    if !credential.access.allows(Access::AdminRead) {
        return check(
            Status::Unknown,
            format!(
                "not tried: access level is {}; 'spo auth login --access admin-read{}' tells whether \
                 the account can",
                credential.access.as_str(),
                login_with(credential)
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
        Ok(_) => judged(
            Status::Have,
            Status::Have,
            "Microsoft Graph showed them".into(),
        ),
        Err(error) if error.kind() == Some(ErrorKind::AccessDenied) => {
            // The request may have renewed the token.
            let credential = &session.provider.credential().await;
            let scope = credential.scope(Resource::Graph).unwrap_or_default();
            let holds = scope_holds(scope, GRAPH_SETTINGS, credential.is_app());
            if holds == Some(false) {
                check(
                    Status::Missing,
                    format!(
                        "HTTP 403: the token does not hold {}{}",
                        GRAPH_SETTINGS[0],
                        if credential.is_app() {
                            ""
                        } else {
                            ", so the role is not known"
                        }
                    ),
                )
            } else {
                let untold = format!("does not show whether it holds {}", GRAPH_SETTINGS[0]);
                match (credential.is_app(), holds) {
                    (true, Some(_)) => check(
                        Status::Missing,
                        "HTTP 403, and the token does hold a permission that is enough".into(),
                    ),
                    (true, None) => {
                        check(Status::Missing, format!("HTTP 403, and the token {untold}"))
                    }
                    (false, Some(_)) => judged(
                        Status::Missing,
                        Status::Missing,
                        "HTTP 403: needs SharePoint Administrator or Global Reader".into(),
                    ),
                    (false, None) => check(
                        Status::Missing,
                        format!("HTTP 403, and the token {untold}, so the role is not known"),
                    ),
                }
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

/// Whether one site can be read through each API, and which host it is on.
struct SiteStatus {
    resource: Resource,
    graph: Status,
    web: Status,
    /// Read-only or locked: nobody can change anything in it.
    locked: bool,
    /// Locked as a whole, such as an archived site: nothing in it opens.
    closed: bool,
    /// Whether this sign-in may see who has access to the site itself.
    sees_access: Option<bool>,
    /// Whether it may change who has access, and the site itself.
    controls: Option<bool>,
    /// Whether the mask has full control and may browse the site's users:
    /// what an administrator and an app had who read the list of users and
    /// groups. A member read it too, on one site, which is not enough for `have`.
    lists_users: Option<bool>,
}

/// What can be told about one site.
async fn site(
    env: &mut Env,
    session: &Session,
    place: &Place,
    completeness: &mut Completeness,
) -> Result<(Vec<Check>, SiteStatus, Value)> {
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
        for (what, error) in [
            ("site collection", seen.collection.as_ref().err()),
            ("site admin", user.as_ref().err()),
        ] {
            if let Some(error) = error.filter(|error| !judge(error).1) {
                completeness.reasons.push(format!("site, {what}: {error}"));
            }
        }
        let admin = user
            .as_ref()
            .ok()
            .and_then(|user| user.get("IsSiteAdmin"))
            .and_then(Value::as_bool);
        // SharePoint also says no to an administrator whose token lacks full
        // control (Observed on one site). The token can be newer than the
        // one that the command started with.
        let credential = session.provider.credential().await;
        let full = capability::named_for(SHAREPOINT_ADMIN[0], credential.is_app());
        let scope = credential.scope(place.resource).unwrap_or_default();
        let held = scope_holds(scope, SHAREPOINT_ADMIN, credential.is_app());
        checks.push(Check::new(
            "Site",
            "site admin",
            match admin {
                Some(true) => Status::Have,
                Some(false) if held == Some(true) => Status::Missing,
                _ => Status::Unknown,
            },
            match (&user, admin) {
                (Ok(_), Some(false)) if held != Some(true) => format!(
                    "SharePoint says no to this sign-in, whose token {} {full}; it can say no to \
                     an administrator then too",
                    if held.is_some() {
                        "does not hold"
                    } else {
                        "does not show whether it holds"
                    }
                ),
                (Ok(user), None) if rest::is_nobody(user) => {
                    "SharePoint has no record of you on this site".to_owned()
                }
                (Ok(_), Some(_)) => "from SharePoint's record of you on the site".to_owned(),
                (Ok(_), None) => "SharePoint's answer did not say".to_owned(),
                (Err(error), _) => error.to_string(),
            },
        ));
        // With what is not held, as 'spo access mine' says it: only for
        // somebody with nearly everything, whom the summary alone would tell
        // too much. It is no check of its own: nearly every owner lacks one
        // permission that the site takes from everybody, and that is no fault.
        let mask = seen.web.as_ref().ok().and_then(rest::mask);
        let permissions = text(&details, &["permissions", "summary"]).map(|summary| {
            match mask.and_then(super::access::not_held) {
                Some(missing) => format!("{summary}. Not held: {missing}"),
                None => summary,
            }
        });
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
                _ => match &seen.collection {
                    Err(error) if name != "Teams channel site" => error.to_string(),
                    _ => "SharePoint did not say".to_owned(),
                },
            };
            checks.push(Check::new("Site", name, status, evidence));
        }
    }
    let status = SiteStatus {
        resource: place.resource,
        graph,
        web,
        locked: ["readOnly", "writeLocked"]
            .iter()
            .any(|key| details.get(*key).and_then(Value::as_bool) == Some(true)),
        closed: seen.graph.as_ref().err().and_then(SpoError::kind) == Some(ErrorKind::SiteLocked),
        sees_access: seen
            .web
            .as_ref()
            .ok()
            .and_then(rest::mask)
            .map(|mask| mask.has("EnumeratePermissions")),
        controls: seen
            .web
            .as_ref()
            .ok()
            .and_then(rest::mask)
            .map(|mask| mask.has("ManagePermissions") && mask.has("ManageWeb")),
        lists_users: seen.web.as_ref().ok().and_then(rest::mask).map(|mask| {
            ["ManagePermissions", "ManageWeb", "BrowseUserInfo"]
                .iter()
                .all(|name| mask.has(name))
        }),
    };
    Ok((checks, status, details))
}

/// Whether a command can work, and which of its targets would not.
fn command(
    need: &Need,
    credential: &Credential,
    hosts: &[(Resource, Status)],
    tenant: Tenant,
    site: Option<&SiteStatus>,
) -> (Status, String) {
    let (status, mut evidence) = with_a_plain_target(need, credential, hosts, tenant, site);
    let targets = need.for_some_targets();
    if targets.is_empty() || status == Status::Missing {
        return (status, evidence);
    }
    let mut add = |target: &str, why: &str| {
        if !evidence.is_empty() {
            evidence.push_str("; ");
        }
        evidence.push_str(&format!("{target} may not work: {why}"));
    };
    for resource in [Resource::Graph, Resource::Tenant] {
        let targets: Vec<_> = targets
            .iter()
            .filter(|target| target.resource == resource)
            .collect();
        if targets.is_empty() {
            continue;
        }
        // The command needs the host for every target, and that was said.
        let always = need.resources.contains(&resource);
        // A personal site is on a host of its own.
        let host = match site {
            Some(site) if resource == Resource::Tenant => site.resource,
            _ => resource,
        };
        if hosts
            .iter()
            .any(|(known, answer)| *known == host && *answer != Status::Have)
        {
            if !always {
                let names: Vec<_> = targets
                    .iter()
                    .filter(|target| !target.optional)
                    .map(|target| target.target)
                    .collect();
                if names.is_empty() {
                    continue;
                }
                add(
                    &names.join(" or "),
                    &format!("it depends on the {} host", host.as_str()),
                );
            }
            continue;
        }
        let scope = credential.scope(host).unwrap_or_default();
        let mut site_is_named = false;
        let only_optional = targets.iter().all(|target| target.optional);
        for target in targets {
            if target.optional {
                // The command works without it.
                if scope_holds(scope, target.sufficient, credential.is_app()) == Some(false) {
                    add(
                        target.target,
                        &format!(
                            "the {} token does not hold {}, and the command then says 'not \
                             known' for them",
                            host.as_str(),
                            target.sufficient[0]
                        ),
                    );
                }
                continue;
            }
            if need.is_held(scope, target.sufficient, credential.is_app()) == Some(false) {
                site_is_named |= target.target != "a sharing link";
                let least = capability::named_for(target.sufficient[0], credential.is_app());
                add(
                    target.target,
                    &format!("the {} token does not hold {least}", host.as_str()),
                );
            }
        }
        // One reason is enough, and the missing permission explains the rest.
        if always || site_is_named || only_optional {
            continue;
        }
        let (target, name, answer) = match resource {
            Resource::Graph => ("--library", "Graph", site.map(|site| site.graph)),
            _ => (
                "the address of an open document",
                "SharePoint",
                site.map(|site| site.web),
            ),
        };
        match answer {
            Some(Status::Missing) => add(target, &format!("{name} does not show this site")),
            Some(Status::Unknown) => add(
                target,
                &format!("whether {name} shows this site is not known"),
            ),
            _ => {}
        }
    }
    (status, evidence)
}

/// For what needs full control of the site. An app can have a permission that
/// gives it that everywhere. A person needs a role in the tenant besides.
fn with_control_of_the_site(
    need: &Need,
    credential: &Credential,
    role: Status,
    site: Option<&SiteStatus>,
) -> (Status, String) {
    let scope = credential.scope(Resource::Graph).unwrap_or_default();
    let held = need.is_held(scope, need.graph, credential.is_app());
    let app = credential.is_app();
    // What the site says comes from SharePoint's own permission, which can be
    // wider than the one for Graph.
    let only_selected = |scope: &str| {
        let scope = scope.to_ascii_lowercase();
        scope.contains("sites.selected") && !scope.contains("sites.fullcontrol.all")
    };
    let selected = only_selected(scope)
        && credential
            .scope(Resource::Tenant)
            .is_some_and(only_selected);
    let (status, evidence) = match site {
        // Neither every site nor selected ones.
        _ if app && held == Some(false) => (
            Status::Missing,
            "the graph token holds neither Sites.FullControl.All nor Sites.Selected",
        ),
        Some(site) if site.graph == Status::Missing => {
            (Status::Missing, "the site does not open for this sign-in")
        }
        _ if !app && role == Status::Missing => {
            (Status::Missing, "needs the role SharePoint Administrator")
        }
        _ if app && held == Some(true) => (Status::Have, "the app holds the permission"),
        None => (Status::Unknown, DEPENDS_ON_THE_SITE),
        Some(site) => match site.controls {
            Some(false) => (Status::Missing, "needs full control of the site"),
            Some(true) if app && selected => (Status::Have, "the app controls this site"),
            Some(true) if app => (
                Status::Unknown,
                "the app controls this site in SharePoint, which does not show whether it does in \
                 Microsoft Graph",
            ),
            Some(true) => (
                Status::Unknown,
                "you control this site; it needs the role SharePoint Administrator besides",
            ),
            None => (
                Status::Unknown,
                "needs full control of the site, which could not be checked",
            ),
        },
    };
    (status, evidence.to_owned())
}

/// The same for a target that needs nothing besides, from the declared needs
/// and the answers so far.
fn with_a_plain_target(
    need: &Need,
    credential: &Credential,
    hosts: &[(Resource, Status)],
    tenant: Tenant,
    site: Option<&SiteStatus>,
) -> (Status, String) {
    let need = &need.for_sign_in(credential);
    if credential.is_app() && need.person_only() {
        return (
            Status::Missing,
            "works for a person only, not for an app".to_owned(),
        );
    }
    // Before the access level: a higher one would not help.
    if need.per_site && site.is_some_and(|site| site.closed) {
        return (Status::Missing, "the site itself is locked".to_owned());
    }
    if !credential.access.allows(need.access) {
        // What a new sign-in alone would not bring.
        let besides = match need.role {
            Some(role) if !credential.is_app() => {
                let site = if need.controls_a_site() {
                    " and full control of the site"
                } else {
                    ""
                };
                format!(", and the role {role}{site}")
            }
            _ => String::new(),
        };
        return (
            Status::Missing,
            format!(
                "needs access level {level}: 'spo auth login --access {level}{}'{besides}",
                login_with(credential),
                level = need.access.as_str()
            ),
        );
    }
    // What an administrator does to a site is not done in it: that is how it
    // is unlocked.
    if need.per_site && need.access.writes() && site.is_some_and(|site| site.locked) {
        return (
            Status::Missing,
            "this site is locked against changes".to_owned(),
        );
    }
    // A personal site is on a host of its own.
    let actual = |resource: Resource| match site {
        Some(site) if need.per_site && resource == Resource::Tenant => site.resource,
        _ => resource,
    };
    let of = |resource: &Resource| {
        let resource = actual(*resource);
        hosts
            .iter()
            .find(|(known, _)| *known == resource)
            .map_or(Status::Unknown, |(_, status)| *status)
    };
    for wanted in [Status::Missing, Status::Unknown] {
        if let Some(resource) = need
            .resources
            .iter()
            .find(|resource| of(resource) == wanted)
        {
            return (
                wanted,
                format!("depends on the {} host", actual(*resource).as_str()),
            );
        }
    }
    let scopes = need.resources.iter().map(|resource| match resource {
        Resource::Graph => (Resource::Graph, need.graph),
        _ => (actual(*resource), need.sharepoint),
    });
    // The host whose token does not say whether it holds the permission.
    let mut untold = None;
    for (resource, sufficient) in scopes {
        let Some(least) = sufficient.first().filter(|_| !need.controls_a_site()) else {
            continue;
        };
        let scope = credential.scope(resource).unwrap_or_default();
        let holds = need.is_held(scope, sufficient, credential.is_app());
        if holds.is_none() {
            untold = Some(format!(
                "the {} token does not show whether it holds {}",
                resource.as_str(),
                capability::named_for(least, credential.is_app())
            ));
        }
        if holds == Some(false) {
            return (
                Status::Missing,
                format!(
                    "the {} token does not hold {}; an administrator has to consent to it",
                    resource.as_str(),
                    capability::named_for(least, credential.is_app())
                ),
            );
        }
    }
    if need.controls_a_site() {
        return with_control_of_the_site(need, credential, tenant.role, site);
    }
    // An app has no role. Its permission stands for one.
    let settings = [GRAPH_SETTINGS, GRAPH_SETTINGS_WRITE].contains(&need.graph);
    let role = need.role.filter(|_| !credential.is_app());
    if credential.is_app() && need.role.is_some() {
        match &untold {
            _ if settings => {
                return (tenant.settings, "from the tenant's settings".to_owned());
            }
            Some(untold) => return (Status::Unknown, untold.clone()),
            None if !need.per_site || site.is_none_or(|site| site.web == Status::Have) => {
                return (Status::Have, "the app holds the permission".to_owned());
            }
            // The site did not answer, so the permission is not all.
            None => {}
        }
    }
    let administers = need.resources.contains(&Resource::Admin);
    if let Some(name) = role {
        match (tenant.role, tenant.settings) {
            (Status::Missing, _) => return (Status::Missing, format!("needs the role {name}")),
            (_, status) if settings && status != Status::Have => {
                return (status, "from the tenant's settings".to_owned())
            }
            (Status::Unknown, _) if administers => {
                return (
                    Status::Unknown,
                    format!("needs the role {name}, which could not be checked"),
                )
            }
            // Reading the settings is all that shows the role, and a Global
            // Reader can do that too.
            _ if !name.contains("Global Reader") => {
                return (
                    Status::Unknown,
                    format!("needs the role {name}; that you can read the tenant does not show whether you have it"),
                )
            }
            _ => {}
        }
    }
    if !need.per_site {
        // Graph showed the settings, which proves more than its token's words.
        // It proves nothing about the token for the administration.
        let proven = settings;
        if let Some(untold) = untold.filter(|_| !proven) {
            return (Status::Unknown, untold);
        }
        return (Status::Have, String::new());
    }
    let Some(site) = site else {
        return (Status::Unknown, DEPENDS_ON_THE_SITE.to_owned());
    };
    // What the site answered through each API the command uses.
    let answers: Vec<Status> = need
        .resources
        .iter()
        .map(|resource| match resource {
            Resource::Graph => site.graph,
            _ => site.web,
        })
        .collect();
    let any = |status| answers.contains(&status);
    if !any(Status::Missing) && !any(Status::Unknown) && need.access.writes() {
        (
            Status::Unknown,
            "the site answers; it depends on your permissions on the folder: 'spo access mine \
             <folder>'"
                .to_owned(),
        )
    } else if need.command == "access show" && site.web == Status::Have {
        match site.sees_access {
            Some(true) => (Status::Have, "on this site".to_owned()),
            // What is in it can have permissions of its own.
            Some(false) => (
                Status::Unknown,
                "SharePoint does not let this sign-in see who has access to the site itself; a \
                 library or file with permissions of its own may differ"
                    .to_owned(),
            ),
            None => (
                Status::Unknown,
                "SharePoint did not say whether you may see who has access to this site".to_owned(),
            ),
        }
    } else if need.command == super::link_made::NEED.command && site.web == Status::Have {
        match site.lists_users {
            Some(true) => (Status::Have, "on this site".to_owned()),
            // That the site answers does not show that its hidden list of
            // users and groups does.
            Some(false) => (
                Status::Unknown,
                format!(
                    "{}, and this sign-in does not have full control of the site",
                    super::link_made::WHO_HAS_READ_IT
                ),
            ),
            None => (
                Status::Unknown,
                format!(
                    "{}, and SharePoint did not say what this sign-in may do on the site",
                    super::link_made::WHO_HAS_READ_IT
                ),
            ),
        }
    } else if !any(Status::Missing) && !any(Status::Unknown) {
        (Status::Have, "on this site".to_owned())
    } else if need.command == "site get" && any(Status::Have) {
        (
            Status::Have,
            "on this site, but only in part: one of the two APIs did not show it".to_owned(),
        )
    } else if any(Status::Unknown) {
        (Status::Unknown, "on this site".to_owned())
    } else if need.command == "site get" {
        (Status::Missing, "on this site".to_owned())
    } else {
        // A file can be shared with someone who may not open its site.
        (
            Status::Unknown,
            format!(
                "{}; single files in it may be shared",
                match (site.graph, site.web) {
                    (Status::Missing, Status::Missing) => "this site is closed to the account",
                    (Status::Missing, _) => "Graph does not show this site",
                    _ => "SharePoint does not show this site",
                }
            ),
        )
    }
}
