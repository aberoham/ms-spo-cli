//! `access people`: who gets into a site through a group of the directory.

use std::collections::BTreeMap;

use clap::Args;
use serde_json::{json, Value};

use super::access::about_one_list;
use super::directory::{Looked, Lookup, NO_PERMISSION};
use super::{cell, deliver, Completeness, Human, Session, NO_TOTAL, NO_TOTAL_GRAPH};
use crate::capability::{Need, SHAREPOINT_ADMIN};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::model::access::{audience, is_link, stands_for_a_link, Assignment};
use crate::model::directory::{Claim, Part};
use crate::model::group::Member;
use crate::output::OutputOptions;
use crate::path::Typed;
use crate::routes::Securable;
use crate::surface::rest;

/// As `access show`: reading who was given what takes full control. Looking
/// inside the groups is optional (`directory::LOOK_INSIDE`).
pub const PEOPLE: Need = Need {
    sharepoint: SHAREPOINT_ADMIN,
    ..super::list::need("access people")
};

pub const ABOUT: &str = "\
Show the people who get into a site through a security group or a Microsoft \
365 group of the directory: their name and address, whether they are a guest \
or a member of the organisation, whether their account is enabled, through \
which group, and what that group was given. The groups are those that have a \
role on the site itself, those that are in a SharePoint group with such a \
role, and those that administer the site. Groups inside a group are followed, \
and the owners of a Microsoft 365 group are read where SharePoint gave access \
to them alone. Wherever the members of a group are asked for, the owners of \
one are asked for too, each group for itself: Microsoft documents \
GroupMember.Read.All for owners, and they have been read without it.

SharePoint does not say who is in such a group; Microsoft Graph does, and \
only to a sign-in that holds GroupMember.ReadBasic.All. That it says who is a \
guest and whose account is enabled takes User.Read.All as well. An \
administrator consents to both for the app, and 'spo doctor' shows whether \
the token holds them. Without them the command still lists the groups, says \
'not known' for each with the reason, and exits 0. A group that Microsoft \
Graph answers 'not found' for shows as not found or hidden: it was deleted in \
the directory, is a role of the directory, or is hidden from the account. One \
that hides its members, or has more than 5000, or has groups more than 5 \
levels deep, is incomplete, and the command exits 4. One that does not say \
whether it hides anybody, or whose people came as ids without a name, is \
'maybe incomplete': the result is then not called complete, and the exit \
code stays 0.

An enabled account says only that somebody can sign in with it, and not that \
the person still works for the organisation. What has permissions of its own \
below the site is not looked at: 'spo access outside' reads that, and looks \
inside the groups it meets for guests.";

#[derive(Debug, Clone, Args)]
pub struct PeopleArgs {
    #[arg(value_name = "SITE", help = "Address or path of a site or subsite")]
    site: String,
}

pub struct Ready {
    site: Typed,
}

impl PeopleArgs {
    pub fn check(self) -> Result<Ready> {
        Ok(Ready {
            site: Typed::parse("SITE", &self.site)?.site("SITE")?,
        })
    }
}

const HEADERS: &[&str] = &[
    "NAME", "ADDRESS", "KIND", "ACCOUNT", "THROUGH", "RIGHTS", "HOW",
];

/// One way by which a group has access to the site.
struct Way {
    /// `direct`, `site admin`, or the SharePoint group that it is in.
    how: String,
    roles: Vec<String>,
}

/// A group of the directory with access, and how it has it.
struct Source {
    member: Member,
    claim: Option<Claim>,
    ways: Vec<Way>,
}

#[derive(Default)]
struct Sources {
    found: BTreeMap<String, Source>,
    unread: usize,
}

impl Sources {
    /// Notes a way in for `member`, if it is a group that SharePoint cannot
    /// look into: not a person, not a SharePoint group, not everyone.
    fn add(&mut self, member: &Member, how: &str, roles: &[String]) {
        if matches!(member.principal_type, Some(1 | 8))
            || audience(member).is_some()
            || stands_for_a_link(member)
        {
            return;
        }
        let Some(login) = member
            .login
            .clone()
            .filter(|_| member.principal_type.is_some())
        else {
            self.unread += 1;
            return;
        };
        let source = self
            .found
            .entry(login.to_lowercase())
            .or_insert_with(|| Source {
                member: member.clone(),
                claim: Claim::of(member),
                ways: Vec::new(),
            });
        match source.ways.iter_mut().find(|way| way.how == how) {
            Some(way) => {
                for role in roles {
                    if !way.roles.contains(role) {
                        way.roles.push(role.clone());
                    }
                }
            }
            None => source.ways.push(Way {
                how: how.to_owned(),
                roles: roles.to_vec(),
            }),
        }
    }
}

fn account(enabled: Option<bool>) -> &'static str {
    match enabled {
        Some(true) => "enabled",
        Some(false) => "disabled",
        None => "unknown",
    }
}

impl Ready {
    pub async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
    ) -> Result<Outcome> {
        crate::output::selected_indices(&options.select, HEADERS)?;
        let web = super::site::place(session, &self.site)?;
        let transport = &session.transport;
        // Refused here, there is nothing to show.
        let given =
            rest::assignments(transport, &web, Securable::Web, &web.path, &mut env.stderr).await?;
        let mut reasons: Vec<String> = given.stopped.clone().into_iter().collect();
        // Whether a list of SharePoint's ended without a total to compare.
        let mut no_total = given.no_total();
        let mut sources = Sources::default();
        let mut stopped = false;
        for value in &given.items {
            let Some(assignment) = Assignment::read(value) else {
                sources.unread += 1;
                continue;
            };
            let roles: Vec<String> = assignment
                .roles
                .iter()
                .filter(|role| !role.limited)
                .map(|role| role.name.clone())
                .collect();
            if roles.is_empty() {
                continue;
            }
            let member = &assignment.member;
            if member.principal_type != Some(8) {
                sources.add(member, "direct", &roles);
                continue;
            }
            // The people of a link are named one by one.
            if is_link(member) {
                continue;
            }
            let title = cell(&member.title);
            let people = match member.id {
                Some(id) if !stopped => rest::members(transport, &web, id, &mut env.stderr).await,
                Some(_) => Err(SpoError::message("not asked, after the failure before")),
                None => Err(SpoError::message("SharePoint gave no id for the group")),
            };
            match people {
                Ok(people) => {
                    no_total |= people.no_total();
                    reasons.extend(people.stopped.as_ref().map(|stopped| {
                        format!("the group \"{title}\" was not read to the end: {stopped}")
                    }));
                    for person in &people.items {
                        sources.add(&Member::read(person), &format!("group {title}"), &roles);
                    }
                }
                Err(error) => {
                    reasons.push(format!(
                        "who is in the group \"{title}\" could not be read: {error}"
                    ));
                    stopped |= !about_one_list(&error);
                }
            }
        }
        match super::site::administrators(env, session, &web).await {
            Ok((admins, doubts, unsaid)) => {
                no_total |= unsaid;
                reasons.extend(doubts);
                for admin in &admins {
                    sources.add(admin, "site admin", &["Full Control".to_owned()]);
                }
            }
            Err(error) => reasons.push(format!(
                "who administers the site could not be read: {error}"
            )),
        }
        if sources.unread > 0 {
            reasons.push(format!(
                "{} entries do not say who was given what in a form this tool knows",
                sources.unread
            ));
        }

        let mut lookup = Lookup::new(session).await;
        let mut about = vec![("Site", web.address(session.hosts()?))];
        let (mut rows, mut people, mut groups) = (Vec::new(), Vec::new(), Vec::new());
        let (mut unknown, mut no_permission) = (false, false);
        // The same for a list of Microsoft Graph's.
        let mut no_total_graph = false;
        for source in sources.found.values() {
            let title = &source.member.title;
            let ways: Vec<Value> = source
                .ways
                .iter()
                .map(|way| json!({"how": way.how, "roles": way.roles}))
                .collect();
            let Some(claim) = source.claim else {
                // A distribution list, or a claim of a kind not known here.
                unknown = true;
                about.push((
                    "Group",
                    format!(
                        "{}: not known, its login name is not that of a group of the directory \
                         that spo knows",
                        cell(title)
                    ),
                ));
                groups.push(json!({
                    "title": title,
                    "loginName": source.member.login,
                    "state": "not known",
                    "reasons": ["its login name is not that of a group of the directory that \
                                 spo knows"],
                    "ways": ways,
                }));
                continue;
            };
            let looked = lookup.look(env, session, claim).await;
            about.push(("Group", looked.line(title)));
            let mut group = looked.to_json(title, &source.member.login);
            group["ways"] = ways.into();
            groups.push(group);
            let label = looked.label(title);
            reasons.extend(
                looked
                    .partial
                    .iter()
                    .map(|reason| format!("the group \"{label}\": {reason}")),
            );
            unknown |= !looked.doubts.is_empty();
            no_total_graph |= looked.no_total;
            if let Some(why) = &looked.unknown {
                if why.is_failure() {
                    reasons.push(format!(
                        "who is in the group \"{label}\" could not be read: {}",
                        why.sentence()
                    ));
                } else {
                    unknown = true;
                    no_permission |= why.is_no_permission();
                }
            }
            list(source, &looked, &mut rows, &mut people);
        }
        let results = json!({
            "site": web.address(session.hosts()?),
            "people": people,
            "groups": groups,
            "directoryLookup": lookup.to_json(),
        });
        const NOTE: &str = "these are the people in the groups of the directory that have a role \
on the site itself, are in a SharePoint group with one, or administer the site. What has \
permissions of its own below is not looked at. An enabled account does not show that the person \
still works for the organisation";
        const UNKNOWN: &str = "who is in some of the groups is not known, or not known to be \
everybody or by name, for the reason given with each. An enabled account does not show that the \
person still works for the organisation";
        // One sentence with `directory::NO_PERMISSION`, which a note cannot
        // be put together from.
        const LACKS: &str = "who is in the groups is not known: this sign-in does not hold \
GroupMember.ReadBasic.All for Microsoft Graph, which lets spo look inside a group of the \
directory. An administrator can consent to it, and to User.Read.All, for the app that spo signs \
in through; 'spo doctor' shows whether the token holds them";
        debug_assert!(LACKS.ends_with(NO_PERMISSION));
        let note = match (unknown, no_permission) {
            (true, true) => LACKS,
            (true, false) => UNKNOWN,
            _ => NOTE,
        };
        deliver(
            env,
            options,
            results,
            rows.len(),
            &Completeness {
                reasons,
                note: Some(note),
                // A list of SharePoint's without a total may lack a group, which
                // says more than that a group may lack somebody.
                unknown: match (no_total, no_total_graph, unknown) {
                    (true, ..) => Some(NO_TOTAL),
                    (_, true, _) => Some(NO_TOTAL_GRAPH),
                    (.., true) => Some(note),
                    _ => None,
                },
                ..Completeness::default()
            },
            Human::Table {
                about,
                headers: HEADERS,
                rows,
            },
        )
    }
}

/// The rows and the JSON for the people of one group.
fn list(source: &Source, looked: &Looked, rows: &mut Vec<Vec<String>>, people: &mut Vec<Value>) {
    let label = looked.label(&source.member.title);
    let roles: Vec<&str> = source.ways.iter().fold(Vec::new(), |mut all, way| {
        for role in &way.roles {
            if !all.contains(&role.as_str()) {
                all.push(role);
            }
        }
        all
    });
    let hows: Vec<&str> = source.ways.iter().map(|way| way.how.as_str()).collect();
    for one in &looked.people {
        let who = &one.who;
        let mut through = vec![label.clone()];
        through.extend(one.through.iter().cloned());
        if looked.claim.part == Part::Owners {
            through.push("as an owner".to_owned());
        }
        rows.push(vec![
            cell(&who.name),
            who.address().unwrap_or_default().to_owned(),
            who.standing().as_str().to_owned(),
            account(who.enabled).to_owned(),
            through.join(" > "),
            roles.join(", "),
            hows.join("; "),
        ]);
        // The names of `ms-entra-cli` for the same facts, then what is
        // SharePoint's.
        let mut person = json!({
            "displayName": who.name,
            "id": who.id,
            "mail": who.mail,
            "userPrincipalName": who.principal_name,
            "type": who.type_name(),
            "userType": who.user_type,
            "accountEnabled": who.enabled,
            "externalUserState": who.external_state,
            "kind": who.standing().as_str(),
            "group": source.member.title,
            "groupId": looked.claim.id.to_string(),
            "part": looked.claim.part.as_str(),
            "directoryName": looked.name,
            "nestedIn": one.through,
            "roles": roles,
            "ways": source.ways.iter().map(|way| json!({
                "how": way.how,
                "roles": way.roles,
            })).collect::<Vec<_>>(),
        });
        // An owner is neither.
        if looked.claim.part == Part::Members {
            let membership = if one.through.is_empty() {
                "direct"
            } else {
                "nested"
            };
            person["membership"] = membership.into();
        }
        people.push(person);
    }
}
