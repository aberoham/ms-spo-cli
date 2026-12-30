//! Who keeps access in another way when a link or a role goes.

use std::collections::{BTreeMap, BTreeSet};

use super::outside::whole;
use super::{cell, Session};
use crate::env::Env;
use crate::model::access::{audience, stands_for_a_link, Assignment, Audience, EveryoneClaim};
use crate::model::group::Member;
use crate::model::link::Person;
use crate::path::Place;
use crate::surface::rest;

/// Somebody who loses one way in, as far as they are known.
pub struct Loser {
    pub name: String,
    pub login: Option<String>,
    /// Their id on the site.
    pub id: Option<u32>,
    /// A group: what its members have elsewhere is not looked up.
    pub is_many: bool,
}

impl Loser {
    pub fn of_a_link(person: &Person) -> Self {
        Self {
            name: person.shown().unwrap_or_else(|| "somebody unnamed".into()),
            login: person.login.clone(),
            id: person.ids[1].as_ref().and_then(|id| id.parse().ok()),
            is_many: person.is_many,
        }
    }

    /// An address can pass to another person, so it tells nothing.
    fn is(&self, member: &Member) -> bool {
        match (&self.login, &member.login) {
            (Some(one), Some(other)) => one.to_lowercase() == other.to_lowercase(),
            _ => self.id.is_some() && self.id == member.id,
        }
    }

    fn is_guest(&self) -> bool {
        audience(&Member {
            login: self.login.clone(),
            ..Member::default()
        }) == Some(Audience::Guest)
    }
}

/// What could not be read, or not be looked into, and so may hold somebody.
#[derive(Default)]
struct Blind {
    groups: BTreeSet<String>,
    unread: BTreeSet<String>,
}

/// One line for each of `losers`: what else lets them in at `given`, which is
/// what will be left there. This only informs, so what cannot be read makes a
/// line say so and stops nothing.
pub async fn lines(
    env: &mut Env,
    session: &Session,
    web: &Place,
    given: &[Assignment],
    losers: &[Loser],
) -> Vec<String> {
    if losers.is_empty() {
        return Vec::new();
    }
    let mut blind = Blind::default();
    let given: Vec<(&Member, String)> = given
        .iter()
        .filter_map(|one| {
            let roles: Vec<&str> = one
                .roles
                .iter()
                .filter(|role| !role.limited)
                .map(|role| role.name.as_str())
                .collect();
            (!roles.is_empty()).then(|| (&one.member, roles.join(", ")))
        })
        .collect();
    let ids: Vec<u32> = given
        .iter()
        .filter(|(member, _)| member.principal_type == Some(8) && audience(member).is_none())
        .filter_map(|(member, _)| member.id)
        .collect();
    let groups = members(env, session, web, &ids).await;
    let transport = &session.transport;
    let admins = match rest::site_admins(transport, web, &mut env.stderr).await {
        Ok(listing) if listing.stopped.is_none() && are_administrators(&listing.items) => {
            listing.items.iter().map(Member::read).collect()
        }
        _ => {
            blind
                .unread
                .insert("who administers the site could not be read".into());
            Vec::new()
        }
    };
    let unseen = |member: &Member| {
        !matches!(member.principal_type, Some(1 | 8))
            && audience(member).is_none()
            && !stands_for_a_link(member)
    };
    let mut open_links = false;
    for (member, _) in &given {
        open_links |= stands_for_a_link(member)
            || matches!(
                audience(member),
                Some(Audience::Anyone | Audience::Organization | Audience::UnknownLink)
            );
        if unseen(member) {
            blind.groups.insert(cell(&member.title));
        }
        if let (Some(8), None, Some(id)) = (member.principal_type, audience(member), member.id) {
            match groups.get(&id) {
                Some(people) => blind.groups.extend(
                    people
                        .iter()
                        .filter(|one| unseen(one))
                        .map(|one| cell(&one.title)),
                ),
                None => {
                    blind.unread.insert(format!(
                        "who is in \"{}\" could not be read",
                        cell(&member.title)
                    ));
                }
            }
        }
    }
    blind.groups.extend(
        admins
            .iter()
            .filter(|one| unseen(one))
            .map(|one| cell(&one.title)),
    );
    // Whether guests count is a setting of the tenant (Docs), which is not
    // read here, and a guest account can be that of a member of the
    // organisation.
    let everyone = given
        .iter()
        .map(|(member, _)| *member)
        .chain(&admins)
        .chain(groups.values().flatten())
        .any(|member| {
            matches!(
                audience(member),
                Some(Audience::Everyone(EveryoneClaim::Everyone) | Audience::EveryoneExceptGuests)
            )
        });
    // The older claims have a reason of their own, and only that one.
    let older = given
        .iter()
        .map(|(member, _)| *member)
        .chain(&admins)
        .chain(groups.values().flatten())
        .any(|member| {
            matches!(
                audience(member),
                Some(Audience::Everyone(
                    EveryoneClaim::AllUsersWindows | EveryoneClaim::AllUsersForms
                ))
            )
        });
    losers
        .iter()
        .map(|loser| {
            // The older claims for all users are not counted as a way in:
            // that one of the organisation's people holds them here was never
            // seen (Assumption). They leave it "not known" below.
            let includes = |member: &Member| {
                loser.is(member)
                    || (matches!(
                        audience(member),
                        Some(
                            Audience::Everyone(EveryoneClaim::Everyone)
                                | Audience::EveryoneExceptGuests
                        )
                    ) && loser.login.is_some()
                        && !loser.is_guest()
                        && !loser.is_many)
            };
            let mut ways: Vec<String> = Vec::new();
            let is_admin = admins.iter().any(includes);
            if is_admin {
                ways.push("as an administrator of the site".into());
            }
            for (member, roles) in &given {
                if loser.is(member) {
                    ways.push(format!("{roles}, given to them directly"));
                } else if includes(member) {
                    ways.push(format!("{roles}, given to everyone"));
                } else if member.principal_type == Some(8) {
                    let people = member.id.and_then(|id| groups.get(&id));
                    if people.is_some_and(|people| people.iter().any(includes)) {
                        ways.push(match crate::model::access::is_link(member) {
                            true => format!("{roles}, through another link"),
                            false => {
                                format!("{roles}, through the group \"{}\"", cell(&member.title))
                            }
                        });
                    }
                }
            }
            // SharePoint promises no order, and an approval is for these words.
            ways.sort_unstable();
            verdict(loser, &ways, is_admin, &blind, open_links, everyone, older)
        })
        .collect()
}

fn verdict(
    loser: &Loser,
    ways: &[String],
    is_admin: bool,
    blind: &Blind,
    open_links: bool,
    everyone: bool,
    older: bool,
) -> String {
    let name = &loser.name;
    let mut why: Vec<String> = Vec::new();
    if loser.login.is_none() {
        why.push("Microsoft Graph did not say which account that is on the site".into());
    }
    why.extend(blind.unread.iter().cloned());
    if !blind.groups.is_empty() {
        let names: Vec<&str> = blind.groups.iter().map(String::as_str).collect();
        why.push(format!(
            "SharePoint does not show who is in {}",
            names.join(", ")
        ));
    }
    if open_links {
        why.push("another link is open to more than named people".into());
    }
    let counted = loser.login.is_some() && !loser.is_guest() && !loser.is_many;
    if everyone && !counted {
        why.push("access was given to everyone, which may or may not count for them".into());
    }
    if older {
        why.push(
            "access was given to an older claim for all users, which may or may not count for them"
                .into(),
        );
    }
    if !ways.is_empty() {
        // What is not known can be a larger role, but not than that of an
        // administrator.
        let more = match !is_admin && (loser.is_many || !why.is_empty()) {
            true => ", and may have more than this",
            false => "",
        };
        return format!("{name} keeps access here{more}: {}", ways.join("; "));
    }
    if loser.is_many {
        return format!(
            "Whether {name} keeps access here is not known: it is a group, and what its members \
             have was not looked up"
        );
    }
    if why.is_empty() {
        format!("{name} has no other way in here that spo can see")
    } else {
        format!(
            "Whether {name} keeps access here is not known: {}",
            why.join("; ")
        )
    }
}

/// Whether it can be told whom an entry is for.
fn is_clear(member: &Member) -> bool {
    member.id.is_some() && member.principal_type.is_some() && member.login.is_some()
}

/// Every site has an administrator. With none, this sign-in is not shown
/// them, and with somebody else the filter did not count.
fn are_administrators(items: &[serde_json::Value]) -> bool {
    !items.is_empty()
        && items
            .iter()
            .map(Member::read)
            .all(|member| is_clear(&member) && member.site_admin == Some(true))
}

/// Who is in each of these groups. One that could not be read whole is left out.
async fn members(
    env: &mut Env,
    session: &Session,
    web: &Place,
    ids: &[u32],
) -> BTreeMap<u32, Vec<Member>> {
    let transport = &session.transport;
    let mut found: BTreeMap<u32, Vec<Member>> = BTreeMap::new();
    // As many as fit in one address.
    for batch in ids.chunks(50) {
        let read = rest::groups_with_members(transport, web, batch, &mut env.stderr).await;
        let items = read.map(|listing| listing.items).unwrap_or_default();
        for &id in batch {
            let mut same = items.iter().filter(|group| {
                group.get("Id").and_then(serde_json::Value::as_u64) == Some(id.into())
            });
            if let (Some(group), None) = (same.next(), same.next()) {
                if let Some(people) = whole(group).filter(|people| people.iter().all(is_clear)) {
                    found.insert(id, people);
                }
            }
        }
    }
    for id in ids {
        if !found.contains_key(id) {
            if let Ok(listing) = rest::members(transport, web, *id, &mut env.stderr).await {
                let people: Vec<Member> = listing.items.iter().map(Member::read).collect();
                if listing.stopped.is_none() && people.iter().all(is_clear) {
                    found.insert(*id, people);
                }
            }
        }
    }
    found
}
