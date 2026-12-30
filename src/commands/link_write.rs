//! `link create` and `link revoke`.

use std::collections::HashSet;

use clap::{Args, ValueEnum};
use serde_json::{json, Value};

use super::access_write;
use super::delete::is_the_document;
use super::file::{ids, locate, Target, TargetArgs};
use super::group_write::stand_in;
use super::other_ways::{self, Loser};
use super::{cell, Session};
use crate::capability::{Need, GRAPH_FILES_WRITE, SHAREPOINT_READ};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::http::Listing;
use crate::http::WriteAnswer;
use crate::model::access::{Assignment, LinkName};
use crate::model::link::{Link, Person};
use crate::model::wire::{Item, ItemKind};
use crate::odata::is_moment;
use crate::output::{hidden_characters, OutputOptions};
use crate::path::{Place, ServerRelativePath};
use crate::routes::{Securable, WriteRoute};
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};
use crate::surface::{graph, rest};
use crate::token::Access;

pub const CREATE: Need = Need {
    command: "link create",
    access: Access::Write,
    resources: &[Resource::Graph],
    graph: GRAPH_FILES_WRITE,
    sharepoint: &[],
    role: None,
    per_site: true,
};

pub const REVOKE: Need = Need {
    command: "link revoke",
    // SharePoint's own API says whose link it is.
    resources: &[Resource::Graph, Resource::Tenant],
    sharepoint: SHAREPOINT_READ,
    ..CREATE
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Scope {
    /// Anyone signed in to your organisation who has the link
    Organization,
    /// Anyone who has the link, without signing in
    Anyone,
    /// Only the people named with --to, who have to sign in
    People,
}

impl Scope {
    fn as_sent(self) -> &'static str {
        match self {
            Self::Organization => "organization",
            Self::Anyone => "anonymous",
            Self::People => "users",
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
        long = "to",
        value_name = "ADDRESS",
        help = "Address that somebody signs in with, for '--scope people'; repeat it for more people"
    )]
    people: Vec<String>,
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
    /// Whom it is for, in small letters. Only for `Scope::People`.
    people: Vec<String>,
}

impl Wanted {
    /// Whether Graph may give this link instead of a new one.
    fn is_like(&self, link: &Link) -> bool {
        link.kind.as_deref() == Some(self.kind.as_sent())
            && link.scope.as_deref() == Some(self.scope.as_sent())
    }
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
        let mut people: Vec<String> = Vec::new();
        for typed in &self.people {
            let address = typed.trim().to_lowercase();
            let parts: Vec<&str> = address.split('@').collect();
            if parts.len() != 2
                || parts.iter().any(|part| part.is_empty())
                || address.contains(|c: char| c.is_whitespace() || ",;|<>\"".contains(c))
                || !hidden_characters(&address).is_empty()
            {
                return Err(SpoError::message(
                    "--to takes one address, such as sam@contoso.example. Repeat it for more people",
                ));
            }
            if !people.contains(&address) {
                people.push(address);
            }
        }
        if (self.scope == Scope::People) == people.is_empty() {
            return Err(SpoError::message(
                "'--scope people' and --to need each other: --to names whom the link is for",
            ));
        }
        Ok(Ready::Create {
            target: self.target.check()?,
            wanted: Wanted {
                scope: self.scope,
                kind: self.kind,
                expires: self.expires,
                people,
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
        let library = matches!(target, Target::InLibrary { parts, .. } if parts.is_empty());
        if library || !item.in_folder {
            return refuse(
                "that is a whole library, or SharePoint did not name the folder it is in",
            );
        }
        let Some(e_tag) = item.e_tag.as_deref() else {
            return refuse("SharePoint did not say which version is there");
        };
        if !is_the_document(target, e_tag) {
            return refuse(
                "nothing shows that the file found is the document in the address. Give its path",
            );
        }
        match self {
            Self::Create { target, wanted } => {
                create(env, options, session, approval, (&target, &item), &wanted).await
            }
            Self::Revoke { target, id } => {
                revoke(env, options, session, approval, (&target, &item), &id).await
            }
        }
    }
}

fn address(item: &Item) -> &str {
    item.web_url.as_deref().unwrap_or("[no address given]")
}

pub(super) fn unseen(item: &Item) -> Vec<String> {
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
    (target, item): (&Target, &Item),
    wanted: &Wanted,
) -> Result<Outcome> {
    let (drive, id) = ids(item)?;
    // Graph gives an equal link that exists instead of a new one (Docs).
    let before = graph::permissions(&session.transport, drive, id, &mut env.stderr).await?;
    if let Some(reason) = &before.stopped {
        return refuse(&format!(
            "the links that exist could not all be read: {reason}"
        ));
    }
    if before.items.iter().any(Link::unreadable) {
        return refuse("one of the permissions that exist could not be read, and may be a link");
    }
    let equal = before
        .items
        .iter()
        .filter_map(Link::read)
        .any(|link| wanted.is_like(&link));
    let what = item.kind.as_str();
    let mut effects = vec![
        format!(
            "Makes a link that lets {} {} the {what} {}",
            match wanted.scope {
                Scope::Organization => crate::model::link::ORGANISATION.to_owned(),
                Scope::Anyone => "anyone who has the link, without signing in,".to_owned(),
                Scope::People => format!("only {}, signed in,", wanted.people.join(", ")),
            },
            match wanted.kind {
                Kind::View => "read",
                Kind::Edit => "read and change",
            },
            address(item)
        ),
        match &wanted.expires {
            Some(time) => format!("Asks for the link to end at {time}"),
            None => "The link has no end, unless your organisation sets one".to_owned(),
        },
        "The item may get permissions of its own by this. spo asks to keep those that it \
         inherited, but later changes to the permissions above may then not reach it"
            .to_owned(),
        // Observed for links for the organisation and for a person, on a
        // file and on a folder. No request asks for it.
        "SharePoint may also stop the whole library from following the permissions of the site, and \
         revoking the link does not undo that. 'spo access broken' shows it, and 'spo access \
         restore-inheritance' on the library ends it"
            .to_owned(),
    ];
    if wanted.scope == Scope::People {
        effects.push("spo does not ask for a mail to them. Send them the link yourself".to_owned());
    }
    if item.kind == ItemKind::Folder {
        effects.push(
            "The link opens everything in the folder, and what is added to it later".to_owned(),
        );
    }
    effects.push(
        "If an equal link exists already, Microsoft Graph may give that one. This account may not \
         be shown every link"
            .to_owned(),
    );
    effects.push("To undo it, revoke the link with 'spo link revoke'".to_owned());
    let mut warnings = unseen(item);
    if wanted.scope == Scope::Anyone {
        warnings.push(
            "people outside your organisation can use it, and nobody can tell who they are"
                .to_owned(),
        );
    }
    if wanted.scope == Scope::People {
        let account = session.account.email.to_lowercase();
        let ending = account.split_once('@').map(|(_, ending)| ending);
        // How the directory writes the sign-in address of a guest (Docs).
        let elsewhere: Vec<&str> = wanted
            .people
            .iter()
            .filter(|person| {
                person.contains("#ext#") || person.split_once('@').map(|(_, end)| end) != ending
            })
            .map(String::as_str)
            .collect();
        warnings.push(
            "spo cannot tell whether the people named belong to your organisation. A guest can have \
             an address like yours"
                .to_owned(),
        );
        if !elsewhere.is_empty() {
            warnings.push(format!(
                "these addresses look like those of people outside your organisation: {}",
                elsewhere.join(", ")
            ));
        }
        let known: Vec<String> = before
            .items
            .iter()
            .filter_map(Link::read)
            .filter(|link| wanted.is_like(link))
            .flat_map(|link| link.named())
            .collect();
        if !known.is_empty() {
            warnings.push(format!(
                "links of this type exist already for {}",
                known.join(", ")
            ));
        }
    }
    if equal {
        warnings.push(
            match wanted.scope {
                Scope::People => {
                    "a link of this type for named people exists already. Microsoft Graph may give \
                     that one, which may then be for its people and yours. To revoke it would stop \
                     all of them"
                }
                _ => {
                    "a link of this type for the same people exists already. Microsoft Graph may \
                     give that one, with a new end if you named one. To revoke it would then stop \
                     everybody who has it"
                }
            }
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
    if wanted.scope == Scope::People {
        // In the reference of the beta alone. Another tool sends it to v1.0
        // (Community). It was heeded there for one person (Observed, Q25). For
        // others that is an Assumption, so the look afterwards has to show
        // the people.
        body["recipients"] = wanted
            .people
            .iter()
            .map(|person| json!({ "email": person }))
            .collect();
    }
    // It goes into a hash below, where the plan cannot look at it.
    if !item.e_tag.as_deref().is_some_and(safety::is_one_version) {
        return refuse("SharePoint gave a version tag that does not name one version");
    }
    // Graph may give one of those links, so the approval is for them too.
    let alike_before = alike(&before.items, wanted);
    let version = match wanted.scope {
        Scope::People => Some(stand_in(&json!([item.e_tag, alike_before]))),
        _ => item.e_tag.clone(),
    };
    let plan = WritePlan::new(
        session,
        PlanInput {
            command: CREATE.command,
            route: WriteRoute::CreateLink {
                drive: drive.to_owned(),
                item: id.to_owned(),
            },
            body,
            // The request takes no version, so the item is looked at again.
            if_match: None,
            version,
            content: None,
            effects,
            warnings,
            preflight: vec![format!(
                "the {what} is there, in the site {}",
                item.site_url.as_deref().unwrap_or("[not named]")
            )],
        },
    )?;
    // Whoever has the link sees what the file holds by then.
    let look = async |env: &mut Env| {
        let now = locate(env, session, target).await.map_err(|error| {
            error.context("nothing was sent, because the item could not be read again")
        })?;
        let same = |item: &Item| {
            (
                item.id.clone(),
                item.e_tag.clone(),
                item.web_url.clone(),
                item.kind,
            )
        };
        if same(&now) != same(item) {
            return refuse(
                "the item has changed since the plan was made. Look at it, then run the command \
                 again",
            );
        }
        if wanted.scope == Scope::People {
            let now = graph::permissions(&session.transport, drive, id, &mut env.stderr)
                .await
                .map_err(|error| {
                    error.context("nothing was sent, because the links could not be read again")
                })?;
            if now.stopped.is_some()
                || now.items.iter().any(Link::unreadable)
                || alike(&now.items, wanted) != alike_before
            {
                return refuse(
                    "the links of the item have changed since the plan was made, or could not all \
                     be read again. Run the command again",
                );
            }
        }
        Ok(())
    };
    let sent = match safety::begin_after(env, options, session, approval, plan, look).await? {
        Progress::Done(outcome) => return Ok(outcome),
        Progress::Sent(sent) => sent,
    };
    let made = match &sent.answer {
        WriteAnswer::Accepted(answer) => {
            Link::read(answer).and_then(|link| link.id.clone().map(|id| (id, link)))
        }
        WriteAnswer::Unclear(_) => None,
    };
    let (check, link) = match made {
        Some((made, link)) => {
            let found =
                graph::permission(&session.transport, drive, id, &made, &mut env.stderr).await;
            let check = compare(&found, &made, wanted);
            // As it was read back, whatever the check says; else as Graph
            // answered. The address may come only with the answer.
            let link = found
                .ok()
                .and_then(|value| Link::read(&value))
                .filter(|found| found.id == link.id)
                .map_or(link.clone(), |found| Link {
                    address: found.address.or(link.address),
                    ..found
                });
            (check, Some(link))
        }
        None => {
            let why = match &sent.answer {
                WriteAnswer::Unclear(reason) => {
                    format!("the request got no clear answer ({reason})")
                }
                WriteAnswer::Accepted(_) => {
                    "Microsoft Graph accepted the request, but did not say which link it made"
                        .to_owned()
                }
            };
            let after = graph::permissions(&session.transport, drive, id, &mut env.stderr).await;
            (unnamed(&why, &before.items, &after, wanted), None)
        }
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
        if !link.people.is_empty() {
            fields.push(("People", link.named().join(", ")));
        }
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

/// What the item's links say about a link whose id is not known.
fn unnamed(why: &str, before: &[Value], after: &Result<Listing>, wanted: &Wanted) -> Check {
    let after = match after {
        Ok(after) if after.stopped.is_none() => after,
        Ok(_) => {
            return Check::Unverified(format!(
                "{why}, and the links of the item could not all be read. Look with 'spo link list' \
                 before you repeat the command"
            ))
        }
        Err(error) => {
            return Check::Unverified(format!(
                "{why}, and the links of the item could not be read: {error}. Look with 'spo link \
                 list' before you repeat the command"
            ))
        }
    };
    let known: Vec<Option<String>> = before
        .iter()
        .filter_map(Link::read)
        .map(|link| link.id)
        .collect();
    let new = after
        .items
        .iter()
        .filter_map(Link::read)
        .any(|link| wanted.is_like(&link) && !known.contains(&link.id));
    Check::Unverified(if new {
        format!(
            "{why}. The item has a new link of this type now. This request may have made it, or \
             someone else. 'spo link list' shows it"
        )
    } else {
        format!(
            "{why}, and the item shows no new link of this type. It may still appear, so look with \
             'spo link list' before you repeat the command"
        )
    })
}

/// How the people that Graph names differ from those asked for, and whether
/// that is sure. `None` only if each address is one person's and nobody else
/// is there.
fn differs_in_people(link: &Link, wanted: &Wanted) -> Option<(bool, String)> {
    let shown = |people: &[&Person]| {
        let names: Vec<String> = people.iter().filter_map(|person| person.shown()).collect();
        names.join(", ")
    };
    let many: Vec<&Person> = link.people.iter().filter(|one| one.is_many).collect();
    if !many.is_empty() {
        let names = shown(&many);
        return Some((
            true,
            format!("it is for a group or an app, and not only for people: {names}"),
        ));
    }
    let missing: Vec<&str> = wanted
        .people
        .iter()
        .filter(|address| !link.people.iter().any(|person| person.is(address)))
        .map(String::as_str)
        .collect();
    let others: Vec<&Person> = link
        .people
        .iter()
        .filter(|person| !wanted.people.iter().any(|address| person.is(address)))
        .collect();
    if !missing.is_empty() {
        let missing = missing.join(", ");
        let text = if others.is_empty() {
            format!("Microsoft Graph does not show that it is for {missing}")
        } else {
            // Somebody can have more than one address.
            format!(
                "Microsoft Graph names {} and not {missing}. That may be another address of the same \
                 person, or somebody else",
                shown(&others)
            )
        };
        return Some((false, text));
    }
    if others.iter().any(|person| person.shown().is_none()) {
        return Some((
            false,
            "Microsoft Graph also shows somebody without saying who".to_owned(),
        ));
    }
    if !others.is_empty() {
        return Some((true, format!("it is also for {}", shown(&others))));
    }
    // Graph may name somebody twice in the same way. Two ways of naming can be
    // two people.
    let mut one: Vec<&Person> = Vec::new();
    for person in &link.people {
        if !one.contains(&person) {
            one.push(person);
        }
    }
    let twice = |of: fn(&Person) -> Option<String>| {
        let mut seen = HashSet::new();
        one.iter()
            .filter_map(|person| of(person))
            .any(|known| !seen.insert(known.to_lowercase()))
    };
    let unclear = one.len() != wanted.people.len()
        || one.iter().any(|person| {
            let theirs = wanted.people.iter().filter(|address| person.is(address));
            theirs.count() != 1
        })
        || twice(|person| person.ids[0].clone())
        || twice(|person| person.ids[1].clone())
        || twice(|person| person.login.clone());
    unclear.then(|| {
        (
            false,
            "Microsoft Graph's answer does not show one person for each address".to_owned(),
        )
    })
}

/// The links that Graph may give instead of a new one, and whom they are for.
fn alike(links: &[Value], wanted: &Wanted) -> Vec<String> {
    let mut found: Vec<String> = links
        .iter()
        .filter_map(Link::read)
        .filter(|link| wanted.is_like(link))
        .map(|link| {
            // All that Graph says of them: an email can pass to a group.
            let mut people: Vec<String> = link
                .people
                .iter()
                .map(|one| one.whole.to_string())
                .collect();
            people.sort_unstable();
            json!([link.id, link.expires, people]).to_string()
        })
        .collect();
    found.sort_unstable();
    found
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
    let mut silent = Vec::new();
    let mut check = |what, found: Option<&str>, wanted: &str| match found {
        None => silent.push(what),
        Some(found) if found != wanted => wrong.push(what),
        Some(_) => {}
    };
    check(
        "what it allows",
        link.kind.as_deref(),
        wanted.kind.as_sent(),
    );
    check(
        "who can use it",
        link.scope.as_deref(),
        wanted.scope.as_sent(),
    );
    // An end that nobody asked for is the organisation's own rule.
    if let Some(time) = &wanted.expires {
        // Graph may add a fraction of a second.
        let found = link.expires.as_deref().map(|found| {
            found
                .split_once('.')
                .filter(|(_, rest)| rest.trim_end_matches('Z').bytes().all(|byte| byte == b'0'))
                .map_or(found.to_owned(), |(whole, _)| format!("{whole}Z"))
        });
        // Graph's word for no end is a difference; saying nothing is not.
        let said = value.get("expirationDateTime").and_then(Value::as_str);
        check(
            "when it ends",
            found.as_deref().or(said.map(|_| "never")),
            time,
        );
    }
    // For another kind of link the difference is told already.
    if wanted.scope == Scope::People && link.scope.as_deref().is_none_or(|scope| scope == "users") {
        if let Some((sure, shown)) = differs_in_people(&link, wanted) {
            let mut text = format!(
                "the link was made, but {shown}. Look at it with 'spo link list', and revoke it if it \
                 is not what you want"
            );
            // Whatever else is not as it was asked for is told as well.
            if !wrong.is_empty() {
                text = format!("{text}. It also differs in {}", wrong.join(" and "));
            }
            if !silent.is_empty() {
                text = format!(
                    "{text}. Nor does Microsoft Graph show {}",
                    silent.join(" and ")
                );
            }
            return if sure || !wrong.is_empty() {
                Check::Different(text)
            } else {
                Check::Unverified(text)
            };
        }
    }
    if wrong.is_empty() && !silent.is_empty() {
        return Check::Unverified(format!(
            "the link was made, but Microsoft Graph does not show {}",
            silent.join(" and ")
        ));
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
    (target, item): (&Target, &Item),
    link_id: &str,
) -> Result<Outcome> {
    let (drive, id) = ids(item)?;
    let transport = &session.transport;
    let link = current(env, session, drive, id, link_id).await?;
    let there = has_its_own(env, session, target, item).await?;
    let mut effects = vec![format!(
        "Revokes a link that lets {} {} the {} {}",
        link.who(),
        link.may(),
        item.kind.as_str(),
        // The address that Graph gives an Office file has only its id, so
        // this one is made from the path, as the other plans show theirs.
        there.address(session)?
    )];
    // Graph can name one person twice, and the plan names each once.
    let losers: Vec<Loser> = other_ways::people(&link.people);
    if !losers.is_empty() {
        let names: Vec<&str> = losers.iter().map(|loser| loser.name.as_str()).collect();
        effects.push(format!("It was made for {}", names.join(", ")));
    }
    effects.push(
        "Whoever has access only through this link loses it. The link cannot be brought back"
            .to_owned(),
    );
    effects.push(old_address("The link's address", item.kind.as_str()));
    // For a person, what is said of several in the same words is said once.
    // `--json` has one line for each. The digest is of the request.
    let mut read = effects.clone();
    match who_keeps_access(env, session, &there, link_id, &losers).await {
        Ok(kept) => {
            effects.extend(kept.iter().map(other_ways::Kept::line));
            read.extend(other_ways::together(&kept));
        }
        Err(unread) => {
            effects.push(unread.clone());
            read.push(unread);
        }
    }
    if item.kind == ItemKind::Folder {
        let below =
            "Items below with permissions of their own can have the same link. It ends there too";
        effects.push(below.to_owned());
        read.push(below.to_owned());
    }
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
            preflight: vec![
                "the link is there, and the item has permissions of its own, so the link is not \
                 only that of a folder above"
                    .to_owned(),
            ],
        },
    )?
    .read_as(read);
    let look = async |env: &mut Env| {
        let now = current(env, session, drive, id, link_id).await?;
        if now.to_json() != link.to_json() {
            return refuse("the link has changed since the plan was made. Run the command again");
        }
        // The path has to lead to the same item still, and the link to be its
        // own.
        let again = locate(env, session, target).await.map_err(|error| {
            error.context("nothing was sent, because the item could not be read again")
        })?;
        if (&again.id, &again.web_url) != (&item.id, &item.web_url) {
            return refuse("the item has changed since the plan was made. Run the command again");
        }
        has_its_own(env, session, target, &again).await.map(|_| ())
    };
    let sent = match safety::begin_after(env, options, session, approval, plan, look).await? {
        Progress::Done(outcome) => return Ok(outcome),
        Progress::Sent(sent) => sent,
    };
    let found = graph::permission(transport, drive, id, link_id, &mut env.stderr).await;
    let check = gone(&sent.answer, &found, link_id);
    let fields = vec![
        ("Site", cell(&item.site_url)),
        ("Item", cell(&item.web_url)),
        ("Who", link.who()),
        ("Id", cell(&link.id)),
    ];
    safety::report(env, options, sent, &check, Some(link.to_json()), fields)
}

/// The link with this id, if it belongs to the item itself.
pub(super) async fn current(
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
    let Some(mut link) =
        Link::read(&value).filter(|link| link.kind.is_some() || link.scope.is_some())
    else {
        return refuse("nothing shows that this id is a link and not another permission");
    };
    if link.id.as_deref() != Some(id) {
        return refuse("Microsoft Graph's answer is not about the id that was asked for");
    }
    // More than `Link::from_above` accepts: whatever stands there, stop.
    if value
        .get("inheritedFrom")
        .is_some_and(|from| !from.is_null())
    {
        return refuse("the link belongs to a folder above. Name that folder to revoke it");
    }
    // Graph promises no order, and an approval is for what the plan says.
    link.people
        .sort_by_cached_key(|person| (person.shown(), person.whole.to_string()));
    Ok(link)
}

/// Where SharePoint has an item.
pub(super) struct Spot {
    web: Place,
    on: Securable,
    path: ServerRelativePath,
}

impl Spot {
    /// The address of the item, encoded, as a browser would show it. It is
    /// only shown: no request is made from it.
    fn address(&self, session: &Session) -> Result<String> {
        let place = Place {
            resource: self.web.resource,
            path: self.path.clone(),
        };
        Ok(place.address(session.hosts()?))
    }
}

/// What a plan says of the address of a link that goes. After a revoke the
/// address said that the link had been removed, and offered no way to ask for
/// access, also to somebody who could still open the file in another way; the
/// file's own address still worked for those, and offered others to ask for
/// access (Observed in a browser, on one tenant, for a link for the
/// organisation).
pub(super) fn old_address(address: &str, what: &str) -> String {
    format!(
        "{address} stops working for everybody, also for those who keep access in another way: \
         send them the address of the {what} itself"
    )
}

/// What else lets the people of a link in at the item: of each of them, or
/// one sentence if that could not be read.
async fn who_keeps_access(
    env: &mut Env,
    session: &Session,
    spot: &Spot,
    link_id: &str,
    losers: &[Loser],
) -> std::result::Result<Vec<other_ways::Kept>, String> {
    if losers.is_empty() {
        return Ok(Vec::new());
    }
    let transport = &session.transport;
    let read = rest::assignments(transport, &spot.web, spot.on, &spot.path, &mut env.stderr).await;
    let given: Option<Vec<Assignment>> = read
        .ok()
        .filter(|listing| listing.stopped.is_none())
        .and_then(|listing| listing.items.iter().map(access_write::whole).collect());
    let Some(mut given) = given else {
        return Err(
            "Whether they keep access in another way is not known: this sign-in could not read who \
             has access there"
                .to_owned(),
        );
    };
    given.retain(|one| {
        let link = one.member.title.as_deref().and_then(LinkName::read);
        !link.is_some_and(|name| name.link.eq_ignore_ascii_case(link_id))
    });
    Ok(other_ways::verdicts(env, session, &spot.web, &given, losers).await)
}

/// Stops unless the item has permissions of its own. Graph has said
/// that a link comes from above (Observed), but is documented not to for
/// SharePoint, and an item without its own has only such ones.
pub(super) async fn has_its_own(
    env: &mut Env,
    session: &Session,
    target: &Target,
    item: &Item,
) -> Result<Spot> {
    let on = match item.kind {
        ItemKind::File => Securable::File,
        ItemKind::Folder => Securable::Folder,
        _ => return refuse("that is neither a file nor a folder"),
    };
    let own = async {
        let place = super::link::place_of(env, session, target, item).await?;
        let web = rest::web_of(&session.transport, &place, &mut env.stderr).await?;
        let own =
            rest::inheritance(&session.transport, &web, on, &place.path, &mut env.stderr).await?;
        let path = place.path;
        Ok((own, Spot { web, on, path }))
    }
    .await
    .map_err(|error: SpoError| {
        error.context(
            "nothing was sent, because whether the link belongs to the item could not be read",
        )
    })?;
    match own.0 {
        Some(true) => Ok(own.1),
        Some(false) => refuse(
            "the item has no permissions of its own, so the link belongs to a folder above. Name \
             that folder to revoke it",
        ),
        None => refuse("SharePoint did not say whether the link belongs to the item"),
    }
}

/// What the read after a revocation says about it. Only a 404 counts as gone,
/// and only the link itself as still there.
pub(super) fn gone(answer: &WriteAnswer, found: &Result<Value>, id: &str) -> Check {
    let sent = match answer {
        WriteAnswer::Accepted(_) => "Microsoft Graph accepted the request".to_owned(),
        WriteAnswer::Unclear(reason) => format!("the request got no clear answer ({reason})"),
    };
    let accepted = matches!(answer, WriteAnswer::Accepted(_));
    match found {
        Err(error) if error.is_absent() && accepted => Check::Verified,
        Err(error) if error.is_absent() => Check::Unverified(format!(
            "{sent}. The link is no longer shown. This request may have revoked it, or someone \
             else"
        )),
        Err(error) => Check::Unverified(format!(
            "{sent}, but whether the link is gone could not be read: {error}"
        )),
        Ok(value) => {
            let there = Link::read(value).is_some_and(|link| link.id.as_deref() == Some(id));
            if !there {
                Check::Unverified(format!(
                    "{sent}, but the answer to whether the link is gone was about something else"
                ))
            } else if accepted {
                Check::Different(format!(
                    "{sent}, but still shows the link. It may still work"
                ))
            } else {
                Check::Unverified(format!(
                    "{sent}, and the link is still there and may work. Look again before you \
                     repeat the command"
                ))
            }
        }
    }
}
