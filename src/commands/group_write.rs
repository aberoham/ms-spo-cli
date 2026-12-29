//! `group member add` and `group member remove`.

use std::collections::HashSet;

use clap::{Args, Subcommand};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::group::{open, MembersArgs};
use super::{cell, Session};
use crate::capability::{Need, SHAREPOINT_ADMIN};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::access::{self, Assignment};
use crate::model::group::{Group, Member};
use crate::output::{hidden_characters, sanitize, OutputOptions};
use crate::path::{Place, Typed};
use crate::routes::{GroupRef, Securable, WriteRoute};
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};
use crate::surface::rest;
use crate::token::Access;

const fn need(command: &'static str) -> Need {
    Need {
        command,
        access: Access::Write,
        resources: &[Resource::Tenant],
        graph: &[],
        // To manage who has access (Community, Q23).
        sharepoint: SHAREPOINT_ADMIN,
        role: None,
        per_site: true,
    }
}

pub const ADD: Need = need("group member add");
pub const REMOVE: Need = need("group member remove");

#[derive(Debug, Clone, Subcommand)]
pub enum MemberCommand {
    #[command(
        about = "Add somebody to a SharePoint group",
        long_about = "\
Add one person or group to a SharePoint group of a site. They then have all \
the access that the group has, in the whole site collection. The plan shows \
what the group may do on the site; it does not look at every library and file.

PERSON is the address that somebody signs in with, or a login name as \
'spo group members' shows it. A guest and a security group need the login \
name: the address of a guest is not what they sign in to SharePoint with.",
        after_help = "\
Examples:
  spo group member add /sites/finance \"Finance Visitors\" sam@contoso.example --dry-run
  spo group member add /sites/finance 5 sam@contoso.example --yes --json"
    )]
    Add(MemberArgs),
    #[command(
        about = "Remove somebody from a SharePoint group",
        long_about = "\
Remove one person or group from a SharePoint group of a site. They keep the \
access that they have in any other way. 'spo access show' tells some of it, \
for one place at a time.

PERSON is the address that somebody signs in with, or the login name that \
'spo group members' shows. An email address that is not also the sign-in \
address is not enough.",
        after_help = "\
Examples:
  spo group member remove /sites/finance \"Finance Visitors\" sam@contoso.example --dry-run
  spo group member remove /sites/finance 5 sam@contoso.example --yes --json"
    )]
    Remove(MemberArgs),
}

#[derive(Debug, Clone, Args)]
pub struct MemberArgs {
    #[command(flatten)]
    group: MembersArgs,
    #[arg(
        value_name = "PERSON",
        help = "Address that they sign in with, or a login name as 'spo group members' shows it"
    )]
    person: String,
}

pub struct Ready {
    add: bool,
    site: Typed,
    group: GroupRef,
    who: Who,
}

/// Somebody, as typed.
pub struct Who {
    typed: String,
    pub login: String,
}

impl Who {
    pub fn parse(text: &str) -> Result<Self> {
        let typed = text.trim();
        let spaced = typed.chars().any(char::is_whitespace);
        // A login name has a claim before its bars.
        let login = if typed.contains('|') && !spaced {
            typed.to_owned()
        } else {
            let parts: Vec<&str> = typed.split('@').collect();
            if spaced || parts.len() != 2 || parts.iter().any(|part| part.is_empty()) {
                return Err(SpoError::message(
                    "PERSON takes the address that somebody signs in with, such as \
                     sam@contoso.example, or a login name as 'spo group members' shows it",
                ));
            }
            // How SharePoint writes a person of the directory (Observed).
            format!("i:0#.f|membership|{}", typed.to_lowercase())
        };
        Ok(Self {
            typed: typed.to_owned(),
            login,
        })
    }

    /// Whether a login name is the one that was typed.
    pub fn is(&self, member: &Member) -> bool {
        same_text(&member.login, &self.login)
    }

    pub fn stands_for_a_person(&self) -> bool {
        Self::is_person(&self.login)
    }

    /// Whether it is one person of the directory, a guest included. Other
    /// claims stand for groups, or for apps, which begin with `i:0i.t|`.
    fn is_person(login: &str) -> bool {
        login.to_lowercase().starts_with("i:0#.f|membership|")
    }
}

fn same_text(known: &Option<String>, wanted: &str) -> bool {
    known
        .as_ref()
        .is_some_and(|known| known.to_lowercase() == wanted.to_lowercase())
}

impl MemberCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Add(_) => ADD.command,
            Self::Remove(_) => REMOVE.command,
        }
    }

    pub fn check(self) -> Result<Ready> {
        let (add, args) = match self {
            Self::Add(args) => (true, args),
            Self::Remove(args) => (false, args),
        };
        let (site, group) = args.group.check()?;
        Ok(Ready {
            add,
            site,
            group,
            who: Who::parse(&args.person)?,
        })
    }
}

pub fn refuse<T>(what: &str) -> Result<T> {
    Err(SpoError::message(format!(
        "nothing was sent, because {what}"
    )))
}

/// Everybody in a group, or an error: a member that was not read could be
/// the one that matters.
async fn everybody(
    env: &mut Env,
    session: &Session,
    place: &Place,
    group: u32,
) -> Result<Vec<Member>> {
    let listing = rest::members(&session.transport, place, group, &mut env.stderr).await?;
    if let Some(reason) = listing.stopped {
        return Err(SpoError::message(format!(
            "the members of the group could not all be read: {reason}"
        )));
    }
    let members: Vec<Member> = listing.items.iter().map(Member::read).collect();
    let mut ids = HashSet::new();
    let mut logins = HashSet::new();
    for member in &members {
        let login = member.login.as_deref().unwrap_or_default().trim();
        let (Some(id), false) = (member.id, login.is_empty()) else {
            return Err(SpoError::message(
                "SharePoint did not say who one of the members is",
            ));
        };
        // Otherwise an id could name somebody else than its login does.
        if !ids.insert(id) || !logins.insert(login.to_lowercase()) {
            return Err(SpoError::message(
                "SharePoint gave the same member twice, so who is in the group is not clear",
            ));
        }
    }
    Ok(members)
}

/// The member that `who` names. An address that is only somebody's email does
/// not name them: a guest or a group can have the address of another person.
fn pick<'a>(members: &'a [Member], who: &Who) -> Result<Option<&'a Member>> {
    let found = members.iter().find(|member| who.is(member));
    if found.is_none() {
        if let Some(other) = members
            .iter()
            .find(|member| same_text(&member.email, &who.typed))
        {
            return refuse(&format!(
                "that address is the email of a member with another login name, {}. Give the login \
                 name of the one that you mean",
                sanitize(&named(other))
            ));
        }
    }
    Ok(found)
}

/// What the group may do on the site itself.
#[derive(Clone, PartialEq, Eq)]
struct Rights {
    text: String,
    /// The roles by id, which tells two of the same name apart.
    roles: Vec<(Option<i64>, String)>,
}

/// Rights that cannot be read do not stop the command: the owner of a group
/// may manage it without seeing the permissions of the site. The plan says so.
async fn rights(env: &mut Env, session: &Session, place: &Place, group: u32) -> Rights {
    let listing = rest::assignments(
        &session.transport,
        place,
        Securable::Web,
        &place.path,
        &mut env.stderr,
    )
    .await;
    let elsewhere = "It may have access to other places in the site collection too";
    let unknown = |what: &str| Rights {
        text: format!(
            "What the group may do on the site could not {what}be read. {elsewhere}, which was not \
             looked for"
        ),
        roles: Vec::new(),
    };
    let listing = match listing {
        Ok(listing) if listing.stopped.is_none() => listing,
        _ => return unknown(""),
    };
    let read: Option<Vec<Assignment>> = listing.items.iter().map(Assignment::read).collect();
    let Some(read) = read else {
        return unknown("all ");
    };
    let given = || {
        read.iter()
            .filter(|assignment| assignment.member.id == Some(group))
            .flat_map(|assignment| &assignment.roles)
    };
    let mut roles: Vec<(Option<i64>, String)> =
        given().map(|role| (role.id, role.name.clone())).collect();
    // SharePoint promises no order, and they are compared later.
    roles.sort_unstable();
    let mut names: Vec<&str> = given()
        .filter(|role| !role.limited)
        .map(|role| role.name.as_str())
        .collect();
    names.sort_unstable();
    let text = if !names.is_empty() {
        format!(
            "The group has this on the site: {}. {elsewhere}",
            names.join(", ")
        )
    } else if roles.is_empty() {
        format!("The group was given nothing on the site itself. {elsewhere}")
    } else {
        format!(
            "The group has only Limited Access on the site itself, which means that it was given \
             something further down. {elsewhere}"
        )
    };
    Rights { text, roles }
}

pub fn named(member: &Member) -> String {
    let login = cell(&member.login);
    match &member.title {
        Some(title) => format!("\"{title}\" ({login})"),
        None => login,
    }
}

impl Ready {
    pub async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
        approval: &Approval,
    ) -> Result<Outcome> {
        let (place, group, id) = open(env, session, &self.site, &self.group).await?;
        // Without its name, it could be the group behind a sharing link.
        let title = match &group.title {
            Some(title) if !title.trim().is_empty() => title.clone(),
            _ => return refuse("SharePoint did not give the name of the group"),
        };
        // The groups behind sharing links look like any other.
        if title.starts_with("SharingLinks.") {
            return refuse(
                "that group stands for a sharing link. Use 'spo link create' and 'spo link \
                 revoke' for links",
            );
        }
        let before = everybody(env, session, &place, id)
            .await
            .map_err(|error| error.context("nothing was sent"))?;
        let member = pick(&before, &self.who)?.cloned();
        if self.add {
            if let Some(member) = &member {
                return Err(SpoError::AlreadyExists(format!(
                    "nothing was sent, because {} is in the group already",
                    sanitize(&named(member))
                )));
            }
        }
        let wanted = match (self.add, member) {
            (true, _) => Member {
                login: Some(self.who.login.clone()),
                ..Member::default()
            },
            (false, Some(member)) => member,
            (false, None) => {
                return refuse("nobody in the group has that sign-in address or login name")
            }
        };
        let site = place.address(session.hosts()?);
        let who = named(&wanted);
        let rights_now = rights(env, session, &place, id).await;
        let mut effects = vec![
            if self.add {
                format!("Adds {who} to the SharePoint group \"{title}\" of {site}")
            } else {
                format!("Removes {who} from the SharePoint group \"{title}\" of {site}")
            },
            if self.add {
                "They get all the access that the group has".to_owned()
            } else {
                "They lose the access that they have only through this group".to_owned()
            },
            rights_now.text.clone(),
        ];
        let login = wanted.login.clone().unwrap_or_default();
        if !Who::is_person(&login) {
            effects.push(
                "This login name does not look like one person's. It counts for everybody it stands \
                 for"
                    .to_owned(),
            );
        }
        effects.push(
            if self.add {
                "To undo it, remove them again"
            } else {
                "To undo it, add them again"
            }
            .to_owned(),
        );
        let mut warnings = Vec::new();
        let kind = access::kind(&wanted);
        if kind.starts_with("everyone") {
            warnings.push(format!("this login stands for {kind}"));
        }
        if !self.add && login.to_lowercase().ends_with(&own_ending(session)) {
            warnings.push("this is the account that you are signed in with".to_owned());
        }
        for (what, text) in [("the name of the group", &title), ("the login name", &who)] {
            let hidden = hidden_characters(text);
            if !hidden.is_empty() {
                warnings.push(format!(
                    "{what} holds characters that cannot be seen here: {}",
                    hidden.join(", ")
                ));
            }
        }
        let route = match (self.add, wanted.id) {
            (true, _) => WriteRoute::AddMember {
                web: place.clone(),
                group: id,
            },
            (false, Some(member)) => WriteRoute::RemoveMember {
                web: place.clone(),
                group: id,
                member,
            },
            (false, None) => return refuse("SharePoint did not give the id of the member"),
        };
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: if self.add {
                    ADD.command
                } else {
                    REMOVE.command
                },
                route,
                body: if self.add {
                    json!({ "LoginName": self.who.login })
                } else {
                    Value::Null
                },
                if_match: None,
                // A group has no version. What was read of it stands in, so
                // that an approval is for these rights only.
                version: Some(stand_in(&json!([title, rights_now.text, rights_now.roles]))),
                content: None,
                effects,
                warnings,
                preflight: vec![format!("the group is there, with {} members", before.len())],
            },
        )?;
        let look = async |env: &mut Env| {
            let now = async {
                let group = rest::group(
                    &session.transport,
                    &place,
                    &GroupRef::Id(id),
                    &mut env.stderr,
                )
                .await?;
                let members = everybody(env, session, &place, id).await?;
                Ok((group, members, rights(env, session, &place, id).await))
            }
            .await
            .map_err(|error: SpoError| {
                error.context("nothing was sent, because the group could not be read again")
            })?;
            let (now, members, rights_then) = now;
            let there = pick(&members, &self.who)?;
            let same = there.map(|member| (member.id, member.login.clone()))
                == (!self.add).then(|| (wanted.id, wanted.login.clone()));
            if now.id == Some(id) && now.title == group.title && same && rights_then == rights_now {
                return Ok(());
            }
            refuse(
                "the group, or what it may do on the site, has changed since the plan was made. Run \
                 the command again",
            )
        };
        let sent = match safety::begin_after(env, options, session, approval, plan, look).await? {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let after = everybody(env, session, &place, id).await;
        let check = compare(&sent.answer, &after, &wanted, self.add);
        let shown = after
            .ok()
            .and_then(|members| members.into_iter().find(|member| is_same(member, &wanted)))
            .unwrap_or(wanted);
        let fields = vec![
            ("Site", site),
            ("Group", cell(&group.title)),
            (
                if check != Check::Verified {
                    "Target"
                } else if self.add {
                    "Added"
                } else {
                    "Removed"
                },
                named(&shown),
            ),
        ];
        let result = json!({"group": Group::to_json(&group), "member": shown.to_json()});
        safety::report(env, options, sent, &check, Some(result), fields)
    }
}

/// How the login name of the signed-in person ends.
pub fn own_ending(session: &Session) -> String {
    format!("|{}", session.account.email.to_lowercase())
}

/// Stands in for a version, for what has none: a hash of what was read.
pub fn stand_in(read: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(read.to_string());
    let hex: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("\"{hex}\"")
}

fn is_same(member: &Member, wanted: &Member) -> bool {
    wanted
        .login
        .as_ref()
        .is_some_and(|login| same_text(&member.login, login))
}

/// What the members after the request say about it.
fn compare(answer: &WriteAnswer, after: &Result<Vec<Member>>, wanted: &Member, add: bool) -> Check {
    let sent = match answer {
        WriteAnswer::Accepted(_) => "SharePoint accepted the request".to_owned(),
        WriteAnswer::Unclear(reason) => format!("the request got no clear answer ({reason})"),
    };
    let members = match after {
        Ok(members) => members,
        Err(error) => {
            return Check::Unverified(format!(
                "{sent}, but the group could not be read afterwards: {error}"
            ))
        }
    };
    let there = members.iter().any(|member| is_same(member, wanted));
    // A removal names the id, so it has to be gone as well, and an id and a
    // login name that are both there have to be one member's.
    let torn = members.iter().any(|member| {
        let id = wanted.id.is_some() && member.id == wanted.id;
        id != is_same(member, wanted)
    });
    if !add && torn {
        return Check::Unverified(format!(
            "{sent}, but the id and the login name of the member no longer belong together. Look at \
             the group with 'spo group members'"
        ));
    }
    let accepted = match answer {
        WriteAnswer::Accepted(value) => {
            // SharePoint can know somebody by another login name, as it does
            // guests.
            let said = Member::read(value);
            if add && said.login.is_some() && !is_same(&said, wanted) {
                return Check::Unverified(format!(
                    "{sent}, but it answered with another login name: {}. Check that this is who \
                     you meant",
                    named(&said)
                ));
            }
            true
        }
        WriteAnswer::Unclear(_) => false,
    };
    let now = if there { "in" } else { "not in" };
    match (accepted, there == add) {
        (true, true) => Check::Verified,
        (true, false) => Check::Different(format!("{sent}, but they are {now} the group")),
        (false, true) => Check::Unverified(format!(
            "{sent}. They are {now} the group now. This request may have done it, or someone else"
        )),
        (false, false) => Check::Unverified(format!(
            "{sent}, and they are still {now} the group. Look again before you repeat the command"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_is_an_address_or_a_login_name() {
        let who = Who::parse(" Sam@Contoso.example ").unwrap();
        assert_eq!(who.login, "i:0#.f|membership|sam@contoso.example");
        let group = "c:0t.c|tenant|00000000-0000-4000-8000-000000000004";
        assert_eq!(Who::parse(group).unwrap().login, group);
        for bad in [
            "",
            "Sam",
            "Sam Rivera",
            "@x",
            "a@",
            "a@b@c",
            "a |b",
            "sam @x",
        ] {
            assert!(Who::parse(bad).is_err(), "{bad}");
        }
    }
}
