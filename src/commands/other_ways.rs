//! Who keeps access in another way when a link or a role goes.

use std::collections::{BTreeMap, BTreeSet};

use super::directory::{Looked, Lookup};
use super::outside::whole;
use super::{cell, Session};
use crate::env::Env;
use crate::model::access::{audience, stands_for_a_link, Assignment, Audience, EveryoneClaim};
use crate::model::directory::Claim;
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
    /// Their id in the directory, when something gave it. SharePoint's list
    /// of who was given what does not.
    pub directory_id: Option<String>,
    /// A group: what its members have elsewhere is not looked up.
    pub is_many: bool,
}

impl Loser {
    pub fn of_a_link(person: &Person) -> Self {
        Self {
            name: person.shown().unwrap_or_else(|| "somebody unnamed".into()),
            login: person.login.clone(),
            id: person.ids[1].as_ref().and_then(|id| id.parse().ok()),
            directory_id: person.ids[0].clone().filter(|id| !id.trim().is_empty()),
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
    /// The sign-in may not ask Microsoft Graph who is in a group.
    no_permission: bool,
}

/// How a group of the directory has access.
enum Through {
    Direct(String),
    /// In a SharePoint group that was given these roles.
    InGroup(String, String),
    Admin,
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
    let all = verdicts(env, session, web, given, losers).await;
    all.iter().map(Kept::line).collect()
}

/// The same as `lines`, with what is said of each kept apart from their
/// name, so that `together` can say it once for several.
pub async fn verdicts(
    env: &mut Env,
    session: &Session,
    web: &Place,
    given: &[Assignment],
    losers: &[Loser],
) -> Vec<Kept> {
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
    // The groups that SharePoint does not look into, each with how it has access.
    let mut closed: Vec<(&Member, Through)> = Vec::new();
    for (member, roles) in &given {
        open_links |= stands_for_a_link(member)
            || matches!(
                audience(member),
                Some(Audience::Anyone | Audience::Organization | Audience::UnknownLink)
            );
        if unseen(member) {
            closed.push((member, Through::Direct(roles.clone())));
        }
        if let (Some(8), None, Some(id)) = (member.principal_type, audience(member), member.id) {
            match groups.get(&id) {
                Some(people) => closed.extend(people.iter().filter(|one| unseen(one)).map(|one| {
                    let through = Through::InGroup(roles.clone(), cell(&member.title));
                    (one, through)
                })),
                None => {
                    blind.unread.insert(format!(
                        "who is in \"{}\" could not be read",
                        cell(&member.title)
                    ));
                }
            }
        }
    }
    closed.extend(
        admins
            .iter()
            .filter(|one| unseen(one))
            .map(|one| (one, Through::Admin)),
    );
    // Microsoft Graph says who is in one, to a sign-in that may ask.
    let mut lookup = Lookup::new(session).await;
    let mut open: Vec<(Looked, String, &Through)> = Vec::new();
    for (group, through) in &closed {
        let Some(claim) = Claim::of(group) else {
            blind.groups.insert(cell(&group.title));
            continue;
        };
        let looked = lookup.look(env, session, claim).await;
        let label = looked.label(&group.title);
        match &looked.unknown {
            Some(why) if why.is_no_permission() => {
                blind.no_permission = true;
                blind.groups.insert(cell(&group.title));
            }
            Some(why) => {
                blind.unread.insert(format!(
                    "who is in \"{label}\" is not known: {}",
                    why.sentence()
                ));
            }
            None => {
                if !looked.is_whole() {
                    let why: Vec<&str> = looked
                        .partial
                        .iter()
                        .chain(&looked.doubts)
                        .map(String::as_str)
                        .collect();
                    blind.unread.insert(format!(
                        "not everybody in \"{label}\" is known: {}",
                        why.join("; ")
                    ));
                }
                open.push((looked, label, through));
            }
        }
    }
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
            let mut is_admin = admins.iter().any(includes);
            if is_admin {
                ways.push("as an administrator of the site".into());
            }
            let login = loser.login.as_deref().filter(|_| !loser.is_many);
            let id = loser.directory_id.as_deref().filter(|_| !loser.is_many);
            // Why somebody in a group may be this person although nothing
            // shows it.
            let mut doubts: Vec<String> = Vec::new();
            for (looked, label, through) in &open {
                // The id decides where it is known, either way: a name can
                // have passed to somebody else. Graph gives everybody in a
                // group an id, so the name decides only without one here.
                let is_in = looked.people.iter().any(|one| match id {
                    Some(id) => one.who.is_id(id),
                    None => login.is_some_and(|login| one.who.is_login(login)),
                });
                if !is_in {
                    // Only the id in the directory tells two accounts apart
                    // for certain: the name that SharePoint has for somebody
                    // may be one that they no longer sign in with.
                    if id.is_none() && !looked.people.is_empty() && !loser.is_many {
                        doubts.push(format!(
                            "nobody in \"{label}\" signs in by the name that SharePoint has for \
                             them, which may be an old one, and nothing gave their id in the \
                             directory to compare"
                        ));
                    }
                    continue;
                }
                ways.push(match through {
                    Through::Admin => {
                        is_admin = true;
                        format!(
                            "as an administrator of the site, through the directory group \
                             \"{label}\""
                        )
                    }
                    Through::Direct(roles) => {
                        format!("{roles}, through the directory group \"{label}\"")
                    }
                    Through::InGroup(roles, group) => format!(
                        "{roles}, through the group \"{group}\", in the directory group \
                         \"{label}\""
                    ),
                });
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
            ways.dedup();
            doubts.sort_unstable();
            doubts.dedup();
            let verdict = verdict(
                loser,
                &ways,
                is_admin,
                &blind,
                &doubts,
                Wide {
                    open_links,
                    everyone,
                    older,
                },
            );
            Kept {
                name: loser.name.clone(),
                verdict,
            }
        })
        .collect()
}

/// What is said of one loser.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    /// The ways in that stay, and whether there may be more.
    Keeps {
        more: bool,
        ways: String,
    },
    /// A group: what its members have was not looked up.
    Group,
    Nothing,
    /// Why it is not known.
    Unknown(String),
}

/// One loser with what is said of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    name: String,
    verdict: Verdict,
}

const MORE: &str = ", and may have more than this";
const A_GROUP: &str = "what its members have was not looked up";

impl Kept {
    /// The whole of it in one sentence.
    pub fn line(&self) -> String {
        let name = &self.name;
        match &self.verdict {
            Verdict::Keeps { more, ways } => format!(
                "{name} keeps access here{}: {ways}",
                if *more { MORE } else { "" }
            ),
            Verdict::Group => format!(
                "Whether {name} keeps access here is not known: it is a group, and {A_GROUP}"
            ),
            Verdict::Nothing => format!("{name} has no other way in here that spo can see"),
            Verdict::Unknown(why) => {
                format!("Whether {name} keeps access here is not known: {why}")
            }
        }
    }
}

/// The same for `count` of them, whose names follow.
fn of_several(verdict: &Verdict, count: usize) -> String {
    match verdict {
        Verdict::Keeps { more, ways } => format!(
            "These {count} keep access here{}: {ways}",
            if *more { MORE } else { "" }
        ),
        Verdict::Group => format!(
            "Whether these {count} keep access here is not known: each is a group, and {A_GROUP}"
        ),
        Verdict::Nothing => format!("These {count} have no other way in here that spo can see"),
        Verdict::Unknown(why) => {
            format!("Whether these {count} keep access here is not known: {why}")
        }
    }
}

/// The lines for a person to read: what is said of several in the same
/// words is said once, with their names below it, each on a line of its
/// own. The order is that of `all`, by the first of each. Nothing is left
/// out: every name is there once for every entry of `all`.
pub fn together(all: &[Kept]) -> Vec<String> {
    let mut lines = Vec::new();
    let mut done = vec![false; all.len()];
    for (at, one) in all.iter().enumerate() {
        if done[at] {
            continue;
        }
        let alike: Vec<usize> = (at..all.len())
            .filter(|&other| !done[other] && all[other].verdict == one.verdict)
            .collect();
        for &other in &alike {
            done[other] = true;
        }
        if let [_] = alike.as_slice() {
            lines.push(one.line());
            continue;
        }
        lines.push(of_several(&one.verdict, alike.len()));
        lines.extend(alike.iter().map(|&other| format!("  {}", all[other].name)));
    }
    lines
}

/// What tells somebody from others: of each kind, what is known.
pub(super) type Known = BTreeMap<String, BTreeSet<String>>;

/// Whether two are one person. An address can pass to another, so it only
/// counts where nothing else speaks against it.
pub(super) fn are_one(one: &Known, other: &Known) -> bool {
    let mut same = false;
    for (kind, values) in one {
        let Some(others) = other.get(kind) else {
            continue;
        };
        if !values.is_disjoint(others) {
            same = true;
        } else if kind != "email" {
            return false;
        }
    }
    same
}

/// The people of one link, each once. Graph can name one person twice, as
/// an account of the directory and as one of the site, the second without a
/// login name (Observed for guests, as a person, on one tenant). Two entries
/// are one person when they have the same id in the directory, the same id
/// on the site or the same login name, and nothing that both have differs;
/// or when one has an address and nothing else, and exactly one other entry
/// has that address. The same address alone is not enough for two entries
/// that each have more: two accounts can have it. Anything else stays two,
/// and so does a group or an app.
pub fn people(people: &[Person]) -> Vec<Loser> {
    let known = |person: &Person| -> Known {
        [
            ("email", &person.email),
            ("login", &person.login),
            ("directory", &person.ids[0]),
            ("site", &person.ids[1]),
        ]
        .into_iter()
        .filter_map(|(kind, value)| {
            let value = value.as_ref()?.trim().to_lowercase();
            (!value.is_empty()).then(|| (kind.to_owned(), BTreeSet::from([value])))
        })
        .collect()
    };
    // An address alone does not make two entries one person: an account of
    // the directory and another of the site can have the same one. So it
    // counts only for an entry that has nothing else, and only when one
    // other entry has that address.
    let bare = |one: &Known| one.len() == 1 && one.contains_key("email");
    let mut full: BTreeMap<String, usize> = BTreeMap::new();
    let mut lone: BTreeMap<String, usize> = BTreeMap::new();
    for person in people
        .iter()
        .filter(|person| !Loser::of_a_link(person).is_many)
    {
        let facts = known(person);
        let count = if bare(&facts) { &mut lone } else { &mut full };
        for mail in facts.get("email").into_iter().flatten() {
            *count.entry(mail.clone()).or_default() += 1;
        }
    }
    let mut found: Vec<(Known, Loser)> = Vec::new();
    for person in people {
        let (facts, loser) = (known(person), Loser::of_a_link(person));
        let same = found
            .iter_mut()
            .find(|(other, earlier)| {
                let named = ["directory", "site", "login"].iter().any(|kind| {
                    matches!((other.get(*kind), facts.get(*kind)), (Some(one), Some(two)) if !one.is_disjoint(two))
                });
                // An entry with an address and nothing else is the second
                // naming of the one account that has the address, when
                // exactly one has it.
                let alone = |one: &Known| {
                    bare(one)
                        && one["email"].iter().all(|mail| {
                            full.get(mail) == Some(&1) && lone.get(mail) == Some(&1)
                        })
                };
                (named || alone(other) || alone(&facts))
                    && !loser.is_many
                    && !earlier.is_many
                    && are_one(other, &facts)
            });
        match same {
            Some((other, earlier)) => {
                for (kind, values) in facts {
                    other.entry(kind).or_default().extend(values);
                }
                // The entry with the login name is the account of the site,
                // and is shown as the lines of others like it are.
                if earlier.login.is_none() && loser.login.is_some() {
                    earlier.name = loser.name;
                }
                earlier.login = earlier.login.take().or(loser.login);
                earlier.id = earlier.id.or(loser.id);
                earlier.directory_id = earlier.directory_id.take().or(loser.directory_id);
            }
            None => found.push((facts, loser)),
        }
    }
    found.into_iter().map(|(_, loser)| loser).collect()
}

/// What lets more than named people in at the place, which a line cannot
/// rule out for one person.
#[derive(Clone, Copy)]
struct Wide {
    open_links: bool,
    everyone: bool,
    older: bool,
}

fn verdict(
    loser: &Loser,
    ways: &[String],
    is_admin: bool,
    blind: &Blind,
    doubts: &[String],
    wide: Wide,
) -> Verdict {
    let Wide {
        open_links,
        everyone,
        older,
    } = wide;
    let mut why: Vec<String> = Vec::new();
    if loser.login.is_none() {
        why.push("Microsoft Graph did not say which account that is on the site".into());
    }
    why.extend(blind.unread.iter().cloned());
    why.extend(doubts.iter().cloned());
    if !blind.groups.is_empty() {
        let names: Vec<&str> = blind.groups.iter().map(String::as_str).collect();
        why.push(format!(
            "SharePoint does not show who is in {}{}",
            names.join(", "),
            if blind.no_permission {
                ", and this sign-in does not hold GroupMember.ReadBasic.All to ask Microsoft Graph"
            } else {
                ""
            }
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
        return Verdict::Keeps {
            more: !is_admin && (loser.is_many || !why.is_empty()),
            ways: ways.join("; "),
        };
    }
    if loser.is_many {
        return Verdict::Group;
    }
    if why.is_empty() {
        Verdict::Nothing
    } else {
        Verdict::Unknown(why.join("; "))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn person(email: Option<&str>, login: Option<&str>, ids: [Option<&str>; 2]) -> Person {
        Person {
            email: email.map(str::to_owned),
            login: login.map(str::to_owned),
            ids: ids.map(|id| id.map(str::to_owned)),
            ..Person::default()
        }
    }

    const PAT: &str = "i:0#.f|membership|pat_fabrikam.example#ext#@contoso.example";
    const ONE: &str = "00000000-0000-4000-8000-0000000000a1";
    const TWO: &str = "00000000-0000-4000-8000-0000000000a2";

    #[test]
    fn two_entries_for_one_person_are_one_and_two_people_stay_two() {
        let mail = Some("pat@fabrikam.example");
        let count = |all: &[Person]| people(all).len();
        // The same address, in other letters, and one has the login name.
        let both = [
            person(Some("Pat@Fabrikam.example"), None, [None, None]),
            person(mail, Some(PAT), [Some(ONE), Some("12")]),
        ];
        let merged = people(&both);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].name, "pat@fabrikam.example");
        assert_eq!(merged[0].login.as_deref(), Some(PAT));
        assert_eq!(merged[0].id, Some(12));
        assert_eq!(merged[0].directory_id.as_deref(), Some(ONE));
        // The same id in the directory, whatever else is known.
        let upper = ONE.to_uppercase();
        assert_eq!(
            count(&[
                person(None, None, [Some(&upper), None]),
                person(mail, Some(PAT), [Some(ONE), None])
            ]),
            1
        );
        // One account, and the address alone twice: who the two are is not known.
        assert_eq!(
            count(&[
                person(mail, Some(PAT), [Some(ONE), None]),
                person(mail, None, [None, None]),
                person(mail, None, [None, None]),
            ]),
            3
        );
        for two in [
            // Two ids in the directory, two ids on the site, two login names.
            [
                // One address, an account of the directory and one of the site,
                // with nothing to compare.
                person(mail, None, [Some(ONE), None]),
                person(mail, Some(PAT), [None, Some("12")]),
            ],
            [
                person(mail, None, [Some(ONE), None]),
                person(mail, None, [Some(TWO), None]),
            ],
            [
                person(mail, None, [None, Some("12")]),
                person(mail, None, [None, Some("13")]),
            ],
            [
                person(mail, Some(PAT), [None, None]),
                person(
                    mail,
                    Some("i:0#.f|membership|pat@contoso.example"),
                    [None, None],
                ),
            ],
            // Nothing in common, or nothing known at all.
            [
                person(mail, None, [None, None]),
                person(Some("lee@fabrikam.example"), None, [None, None]),
            ],
            [
                person(None, None, [None, None]),
                person(None, None, [None, None]),
            ],
        ] {
            assert_eq!(count(&two), 2, "{two:?}");
        }
        // A group is never one with anything.
        let mut group = person(mail, None, [None, None]);
        group.is_many = true;
        assert_eq!(count(&[group, person(mail, None, [None, None])]), 2);
    }

    #[test]
    fn what_is_said_of_several_is_said_once_and_of_one_as_before() {
        let kept = |name: &str, verdict: Verdict| Kept {
            name: name.to_owned(),
            verdict,
        };
        let why = || Verdict::Unknown("SharePoint does not show who is in Partners".into());
        let all = [
            kept("a", why()),
            kept("b", Verdict::Nothing),
            kept("c", why()),
            kept("d", Verdict::Unknown("another link is open".into())),
            kept("e", why()),
        ];
        assert_eq!(
            together(&all),
            [
                "Whether these 3 keep access here is not known: SharePoint does not show who is \
                 in Partners",
                "  a",
                "  c",
                "  e",
                "b has no other way in here that spo can see",
                "Whether d keeps access here is not known: another link is open",
            ]
        );
        // One alone reads as its own line does.
        assert_eq!(together(&all[1..2]), [all[1].line()]);
        assert!(together(&[]).is_empty());
    }
}
