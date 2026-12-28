//! `link create` and `link revoke`.

use clap::{Args, ValueEnum};
use serde_json::{json, Value};

use super::file::{ids, locate, Target, TargetArgs};
use super::{cell, Session};
use crate::capability::{Need, GRAPH_FILES_WRITE};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::link::Link;
use crate::model::wire::{Item, ItemKind};
use crate::odata::is_moment;
use crate::output::{hidden_characters, OutputOptions};
use crate::routes::WriteRoute;
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};
use crate::surface::graph;
use crate::token::Access;

const fn need(command: &'static str) -> Need {
    Need {
        command,
        access: Access::Write,
        resources: &[Resource::Graph],
        graph: GRAPH_FILES_WRITE,
        sharepoint: &[],
        role: None,
        per_site: true,
    }
}

pub const CREATE: Need = need("link create");
pub const REVOKE: Need = need("link revoke");

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Scope {
    /// Anyone signed in to your organisation who has the link
    Organization,
    /// Anyone who has the link, without signing in
    Anyone,
}

impl Scope {
    fn as_sent(self) -> &'static str {
        match self {
            Self::Organization => "organization",
            Self::Anyone => "anonymous",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Kind {
    /// Read only
    View,
    /// Read and change
    Edit,
}

impl Kind {
    fn as_sent(self) -> &'static str {
        match self {
            Self::View => "view",
            Self::Edit => "edit",
        }
    }
}

#[derive(Debug, Clone, Args)]
pub struct LinkCreate {
    #[command(flatten)]
    target: TargetArgs,
    #[arg(long, value_enum, help = "Who can use the link")]
    scope: Scope,
    #[arg(
        long = "type",
        value_enum,
        default_value = "view",
        help = "What the link allows"
    )]
    kind: Kind,
    #[arg(
        long,
        value_name = "TIME",
        help = "When the link ends, in UTC, such as 2026-01-31T09:00:00Z"
    )]
    expires: Option<String>,
}

#[derive(Debug, Clone, Args)]
pub struct LinkRevoke {
    #[command(flatten)]
    target: TargetArgs,
    #[arg(
        long,
        value_name = "ID",
        help = "Id of the link, as 'spo link list --json' shows it"
    )]
    id: String,
}

/// The link to make.
#[derive(Debug, Clone)]
pub struct Wanted {
    scope: Scope,
    kind: Kind,
    expires: Option<String>,
}

pub enum Ready {
    Create { target: Target, wanted: Wanted },
    Revoke { target: Target, id: String },
}

impl LinkCreate {
    pub fn check(self) -> Result<Ready> {
        if self.expires.as_deref().is_some_and(|time| !is_moment(time)) {
            return Err(SpoError::message(
                "--expires takes a date and time in UTC, such as 2026-01-31T09:00:00Z",
            ));
        }
        Ok(Ready::Create {
            target: self.target.check()?,
            wanted: Wanted {
                scope: self.scope,
                kind: self.kind,
                expires: self.expires,
            },
        })
    }
}

impl LinkRevoke {
    pub fn check(self) -> Result<Ready> {
        let id = self.id.trim();
        if id.is_empty() || id.contains("://") {
            return Err(SpoError::message(
                "--id takes the id that 'spo link list --json' shows, not the address of the link",
            ));
        }
        Ok(Ready::Revoke {
            id: id.to_owned(),
            target: self.target.check()?,
        })
    }
}

fn refuse<T>(what: &str) -> Result<T> {
    Err(SpoError::message(format!(
        "nothing was sent, because {what}"
    )))
}

impl Ready {
    pub async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
        approval: &Approval,
    ) -> Result<Outcome> {
        let (Self::Create { target, .. } | Self::Revoke { target, .. }) = &self;
        let item = locate(env, session, target).await?;
        if !item.in_folder {
            return refuse(
                "that is a whole library, or SharePoint did not name the folder it is in",
            );
        }
        match self {
            Self::Create { wanted, .. } => {
                create(env, options, session, approval, &item, &wanted).await
            }
            Self::Revoke { id, .. } => revoke(env, options, session, approval, &item, &id).await,
        }
    }
}

fn address(item: &Item) -> &str {
    item.web_url.as_deref().unwrap_or("[no address given]")
}

fn unseen(item: &Item) -> Vec<String> {
    let hidden = item
        .web_url
        .as_deref()
        .map(hidden_characters)
        .unwrap_or_default();
    if hidden.is_empty() {
        return Vec::new();
    }
    vec![format!(
        "the address holds characters that cannot be seen here: {}",
        hidden.join(", ")
    )]
}

async fn create(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    item: &Item,
    wanted: &Wanted,
) -> Result<Outcome> {
    let (drive, id) = ids(item)?;
    // Graph gives an equal link that exists instead of a new one (Docs).
    let before = graph::permissions(&session.transport, drive, id, &mut env.stderr).await?;
    let equal = before.items.iter().filter_map(Link::read).any(|link| {
        link.kind.as_deref() == Some(wanted.kind.as_sent())
            && link.scope.as_deref() == Some(wanted.scope.as_sent())
    });
    let what = item.kind.as_str();
    let mut effects = vec![
        format!(
            "Makes a link that lets {} {} the {what} {}",
            match wanted.scope {
                Scope::Organization => "anyone signed in to your organisation who has the link",
                Scope::Anyone => "anyone who has the link, without signing in,",
            },
            match wanted.kind {
                Kind::View => "read",
                Kind::Edit => "read and change",
            },
            address(item)
        ),
        match &wanted.expires {
            Some(time) => format!("The link ends at {time}"),
            None => "The link has no end, unless your organisation sets one".to_owned(),
        },
        "If the item has no permissions of its own yet, it gets them, and keeps those that it \
         inherited. Later changes to the permissions above it may then not reach it"
            .to_owned(),
    ];
    if item.kind == ItemKind::Folder {
        effects.push(
            "The link opens everything in the folder, and what is added to it later".to_owned(),
        );
    }
    effects.push("To undo it, revoke the link with 'spo link revoke'".to_owned());
    let mut warnings = unseen(item);
    if wanted.scope == Scope::Anyone {
        warnings.push(
            "people outside your organisation can use it, and nobody can tell who they are"
                .to_owned(),
        );
    }
    if equal {
        warnings.push(
            "a link of this type for the same people exists already. Microsoft Graph may give that \
             one, with a new end if you named one. To revoke it would then stop everybody who \
             has it"
                .to_owned(),
        );
    }
    let mut body = json!({
        "type": wanted.kind.as_sent(),
        // Left out, the tenant's default would apply, which may be anyone.
        "scope": wanted.scope.as_sent(),
        "retainInheritedPermissions": true,
    });
    if let Some(time) = &wanted.expires {
        body["expirationDateTime"] = time.as_str().into();
    }
    let plan = WritePlan::new(
        session,
        PlanInput {
            command: CREATE.command,
            route: WriteRoute::CreateLink {
                drive: drive.to_owned(),
                item: id.to_owned(),
            },
            body,
            // The request takes no version. A link changes no content.
            if_match: None,
            version: None,
            content: None,
            effects,
            warnings,
            preflight: vec![format!(
                "the {what} is there, in the site {}",
                item.site_url.as_deref().unwrap_or("[not named]")
            )],
        },
    )?;
    let sent = match safety::begin(env, options, session, approval, plan).await? {
        Progress::Done(outcome) => return Ok(outcome),
        Progress::Sent(sent) => sent,
    };
    let (check, link) = match &sent.answer {
        WriteAnswer::Unclear(reason) => (
            Check::Unverified(format!(
                "the request got no clear answer ({reason}). The link may exist, so look with \
                 'spo link list' before you repeat the command"
            )),
            None,
        ),
        WriteAnswer::Accepted(answer) => match Link::read(answer) {
            Some(link) if link.id.is_some() => {
                let made = link.id.clone().unwrap_or_default();
                let found =
                    graph::permission(&session.transport, drive, id, &made, &mut env.stderr).await;
                let check = compare(&found, &made, wanted);
                // As it was read back; else as Graph answered, for its address.
                let link = found
                    .ok()
                    .and_then(|value| Link::read(&value))
                    .filter(|_| check == Check::Verified)
                    .map_or(link.clone(), |found| Link {
                        address: found.address.or(link.address),
                        ..found
                    });
                (check, Some(link))
            }
            _ => (
                Check::Unverified(
                    "Microsoft Graph accepted the request, but did not say which link it made. \
                     Look with 'spo link list'"
                        .to_owned(),
                ),
                None,
            ),
        },
    };
    // Known only for the links that this account is shown.
    let existed = link.as_ref().is_some_and(|link| {
        before
            .items
            .iter()
            .filter_map(Link::read)
            .any(|old| old.id == link.id)
    });
    let mut fields = vec![
        ("Site", cell(&item.site_url)),
        ("Item", cell(&item.web_url)),
    ];
    if let Some(link) = &link {
        fields.push(("Link", cell(&link.address)));
        fields.push(("Who", link.who()));
        fields.push(("Expires", cell(&link.expires)));
        fields.push(("Id", cell(&link.id)));
        if existed {
            fields.push(("Note", "this link existed before".to_owned()));
        }
    }
    let result = link.map(|link| {
        let mut value = link.to_json();
        value["existedBefore"] = if existed { true.into() } else { Value::Null };
        value
    });
    safety::report(env, options, sent, &check, result, fields)
}

/// Whether what Graph shows under the new link's id is what was asked for.
fn compare(found: &Result<Value>, id: &str, wanted: &Wanted) -> Check {
    let value = match found {
        Ok(value) => value,
        Err(error) => {
            return Check::Unverified(format!(
                "Microsoft Graph accepted the request, but the link could not be read back: {error}"
            ))
        }
    };
    let Some(link) = Link::read(value).filter(|link| link.id.as_deref() == Some(id)) else {
        return Check::Unverified(
            "Microsoft Graph accepted the request, but answered about something else when the link \
             was read back"
                .to_owned(),
        );
    };
    let mut wrong = Vec::new();
    if link.kind.as_deref() != Some(wanted.kind.as_sent()) {
        wrong.push("what it allows");
    }
    if link.scope.as_deref() != Some(wanted.scope.as_sent()) {
        wrong.push("who can use it");
    }
    // An end that nobody asked for is the organisation's own rule.
    if let Some(time) = &wanted.expires {
        if link.expires.as_ref() != Some(time) {
            wrong.push("when it ends");
        }
    }
    if wrong.is_empty() {
        Check::Verified
    } else {
        Check::Different(format!(
            "the link was made, but differs in {}. Look at it, and revoke it if it is not what you \
             want",
            wrong.join(" and ")
        ))
    }
}

async fn revoke(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    item: &Item,
    link_id: &str,
) -> Result<Outcome> {
    let (drive, id) = ids(item)?;
    let transport = &session.transport;
    let link = current(env, session, drive, id, link_id).await?;
    let mut effects = vec![format!(
        "Revokes a link that lets {} {} the {} {}",
        link.who(),
        match link.kind.as_deref() {
            Some("view") => "read",
            Some("edit") => "read and change",
            _ => "use",
        },
        item.kind.as_str(),
        address(item)
    )];
    if !link.people.is_empty() {
        let people: Vec<String> = link
            .people
            .iter()
            .map(|person| cell(&person.email.clone().or(person.name.clone())))
            .collect();
        effects.push(format!("It was made for {}", people.join(", ")));
    }
    effects.push(
        "Whoever has access only through this link loses it. The link cannot be brought back: a \
         new one has another address"
            .to_owned(),
    );
    let plan = WritePlan::new(
        session,
        PlanInput {
            command: REVOKE.command,
            route: WriteRoute::DeletePermission {
                drive: drive.to_owned(),
                item: id.to_owned(),
                permission: link_id.to_owned(),
            },
            body: Value::Null,
            // A version would be that of the file, not of the link.
            if_match: None,
            version: None,
            content: None,
            effects,
            warnings: unseen(item),
            preflight: vec!["the link is there, and belongs to this item".to_owned()],
        },
    )?;
    let look = async |env: &mut Env| {
        let now = current(env, session, drive, id, link_id).await?;
        if now.to_json() == link.to_json() {
            return Ok(());
        }
        refuse("the link has changed since the plan was made. Run the command again")
    };
    let sent = match safety::begin_after(env, options, session, approval, plan, look).await? {
        Progress::Done(outcome) => return Ok(outcome),
        Progress::Sent(sent) => sent,
    };
    let found = graph::permission(transport, drive, id, link_id, &mut env.stderr)
        .await
        .map(|_| ());
    let check = gone(&sent.answer, &found);
    let fields = vec![
        ("Site", cell(&item.site_url)),
        ("Item", cell(&item.web_url)),
        ("Who", link.who()),
        ("Id", cell(&link.id)),
    ];
    safety::report(env, options, sent, &check, Some(link.to_json()), fields)
}

/// The link with this id, if it belongs to the item itself.
async fn current(
    env: &mut Env,
    session: &Session,
    drive: &str,
    item: &str,
    id: &str,
) -> Result<Link> {
    let value = graph::permission(&session.transport, drive, item, id, &mut env.stderr)
        .await
        .map_err(|error| {
            if error.is_absent() {
                error.context("nothing was sent. The item has no link with that id, or hides it")
            } else {
                error.context("nothing was sent, because the link could not be read")
            }
        })?;
    let Some(link) = Link::read(&value) else {
        return refuse("that id is not a link, but another permission");
    };
    if link.id.as_deref() != Some(id) {
        return refuse("Microsoft Graph's answer is not about the id that was asked for");
    }
    if value
        .get("inheritedFrom")
        .is_some_and(|from| !from.is_null())
    {
        return refuse("the link belongs to a folder above. Name that folder to revoke it");
    }
    Ok(link)
}

/// What the read after a revocation says about it. Only a 404 means gone.
fn gone(answer: &WriteAnswer, found: &Result<()>) -> Check {
    let absent = found.as_ref().err().is_some_and(SpoError::is_absent);
    match (answer, found) {
        (WriteAnswer::Accepted(_), Err(_)) if absent => Check::Verified,
        (WriteAnswer::Accepted(_), Err(error)) => Check::Unverified(format!(
            "Microsoft Graph accepted the request, but whether the link is gone could not be \
             read: {error}"
        )),
        (WriteAnswer::Accepted(_), Ok(())) => Check::Different(
            "Microsoft Graph accepted the request, but still shows the link. It may still work"
                .to_owned(),
        ),
        (WriteAnswer::Unclear(reason), Err(_)) if absent => Check::Unverified(format!(
            "the request got no clear answer ({reason}). The link is gone. This request may have \
             revoked it, or someone else"
        )),
        (WriteAnswer::Unclear(reason), Err(error)) => Check::Unverified(format!(
            "the request got no clear answer ({reason}), and whether the link is gone could not \
             be read: {error}"
        )),
        (WriteAnswer::Unclear(reason), Ok(())) => Check::Unverified(format!(
            "the request got no clear answer ({reason}), and the link is still there and may \
             work. Look again before you repeat the command"
        )),
    }
}
