//! `access outside`: what of a site is open to people outside the company.

use std::collections::{BTreeMap, BTreeSet};

use clap::Args;
use serde_json::{json, Value};

use super::access::{about_one_list, scan, Own};
use super::{cell, deliver, Completeness, Human, Session};
use crate::capability::{Need, SHAREPOINT_ADMIN};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::model::access::{audience, is_link, stands_for_a_link, Assignment, Audience, LinkName};
use crate::model::group::Member;
use crate::output::OutputOptions;
use crate::path::{Place, ServerRelativePath, Typed};
use crate::routes::{ListRef, Securable};
use crate::surface::rest;

pub const OUTSIDE: Need = Need {
    sharepoint: SHAREPOINT_ADMIN,
    ..super::list::need("access outside")
};

pub const ABOUT: &str = "\
Show what of a site is open to people outside the organisation, and how: the \
site itself, its lists and libraries, folders, files and rows. It shows \
guests, links that open for anyone, and roles given to everyone, guests \
included. What a guest may open through a group or through a library shows \
there, and not again for each file in it.

With --include-organization it also shows what is open to the whole \
organisation: such links, and roles given to everyone except guests.

SharePoint does not show who is in a security group or a Microsoft 365 group, \
such as that of a team, and a guest can be in one. The command names \
those that have access. It shows what was given: a link may have expired, \
and the settings of the site or the tenant may forbid sharing by now.

Like 'spo access broken', it reads every row of every list that is not \
hidden, so a large site takes minutes. It exits 4 when a part could not be \
read, or when SharePoint does not treat the sign-in as an administrator of \
the site.";

#[derive(Debug, Clone, Args)]
pub struct OutsideArgs {
    #[arg(value_name = "SITE", help = "Address or path of a site or subsite")]
    site: String,
    #[arg(long, help = "Show what is open to the whole organisation as well")]
    include_organization: bool,
}

pub struct Ready {
    site: Typed,
    organization: bool,
}

impl OutsideArgs {
    pub fn check(self) -> Result<Ready> {
        Ok(Ready {
            site: Typed::parse("SITE", &self.site)?.site("SITE")?,
            organization: self.include_organization,
        })
    }
}

/// How many rows to ask about at once.
const BATCH: usize = 50;
const HEADERS: &[&str] = &["WHO", "AUDIENCE", "RIGHTS", "HOW", "TYPE", "PATH"];

/// One way in, for one audience.
struct Opening {
    who: Member,
    audience: Audience,
    roles: Vec<String>,
    via: &'static str,
    group: Option<String>,
    link: Option<String>,
    /// Which of `places`.
    place: usize,
}

struct Search<'a> {
    session: &'a Session,
    web: &'a Place,
    organization: bool,
    users: BTreeMap<u32, Member>,
    /// Those in a SharePoint group that matter here, once asked.
    members: BTreeMap<u32, Vec<Member>>,
    openings: Vec<Opening>,
    /// Groups of the directory with access, whose members stay unknown, by login.
    unknown: BTreeMap<String, Member>,
    reasons: Vec<String>,
    /// Links that were met on something.
    met: BTreeSet<u32>,
    unread: usize,
    /// Nothing more is asked after a failure that would only happen again.
    halted: bool,
}

impl Search<'_> {
    fn wanted(&self, audience: Audience) -> bool {
        audience.is_outside() || self.organization
    }

    /// With what the users of the site say, where an entry leaves it out. A
    /// role never comes with an address.
    fn known(&self, who: &Member) -> Member {
        let mut who = who.clone();
        if let Some(user) = who.id.and_then(|id| self.users.get(&id)) {
            who.email = who.email.or_else(|| user.email.clone());
            who.login = who.login.or_else(|| user.login.clone());
            who.title = who.title.or_else(|| user.title.clone());
            who.principal_type = who.principal_type.or(user.principal_type);
        }
        who
    }

    /// Notes a failure, and whether anything else is worth asking.
    fn failed(&mut self, what: &str, error: &SpoError) {
        let rest = if about_one_list(error) {
            ""
        } else {
            self.halted = true;
            "; stopped there, so the rest was not looked at"
        };
        self.reasons
            .push(format!("{what} could not be read: {error}{rest}"));
    }

    /// Adds `who`, if they are somebody to tell about.
    fn add(&mut self, who: &Member, opening: Opening) {
        let who = self.known(who);
        // Whom it does not name, nobody can place.
        let Some(login) = who.login.clone().filter(|_| who.principal_type.is_some()) else {
            self.unread += 1;
            return;
        };
        match audience(&who) {
            Some(audience) if self.wanted(audience) => self.openings.push(Opening {
                who,
                audience,
                ..opening
            }),
            Some(_) => {}
            None if matches!(who.principal_type, Some(2 | 4)) => {
                self.unknown.entry(login.to_lowercase()).or_insert(who);
            }
            None => {}
        }
    }

    /// Those in a group who are not simply people of the organisation.
    async fn members(&mut self, env: &mut Env, group: &Member) -> Vec<Member> {
        let Some(id) = group.id else {
            self.unread += 1;
            return Vec::new();
        };
        if let Some(known) = self.members.get(&id) {
            return known.clone();
        }
        if self.halted {
            return Vec::new();
        }
        let title = cell(&group.title);
        let read = rest::members(&self.session.transport, self.web, id, &mut env.stderr).await;
        let people: Vec<Member> = match read {
            Ok(listing) => {
                self.reasons.extend(listing.stopped.map(|stopped| {
                    format!("the group \"{title}\" was not read to the end: {stopped}")
                }));
                listing
                    .items
                    .iter()
                    .map(|person| self.known(&Member::read(person)))
                    .filter(|person| {
                        person.login.is_none()
                            || person.principal_type != Some(1)
                            || audience(person).is_some()
                    })
                    .collect()
            }
            Err(error) => {
                self.failed(&format!("who is in the group \"{title}\""), &error);
                Vec::new()
            }
        };
        // The rest is noted once.
        let again = people.iter().filter(|person| audience(person).is_some());
        self.members.insert(id, again.cloned().collect());
        people
    }

    /// Reads the roles that were given on one thing.
    async fn assignments(&mut self, env: &mut Env, place: usize, values: &[Value]) {
        let first = self.openings.len();
        let mut claims = Vec::new();
        for value in values {
            let Some(assignment) = Assignment::read(value) else {
                self.unread += 1;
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
            let member = &self.known(&assignment.member);
            let opening = |via, group, link| Opening {
                who: Member::default(),
                audience: Audience::Guest,
                roles: roles.clone(),
                via,
                group,
                link,
                place,
            };
            if stands_for_a_link(member) {
                claims.push(Opening {
                    who: member.clone(),
                    audience: Audience::Anyone,
                    ..opening("link", None, None)
                });
                continue;
            }
            if member.principal_type != Some(8) {
                self.add(member, opening("direct", None, None));
                continue;
            }
            if !is_link(member) {
                for person in self.members(env, member).await {
                    self.add(&person, opening("group", member.title.clone(), None));
                }
                continue;
            }
            self.met.extend(member.id);
            let name = member.title.as_deref().and_then(LinkName::read);
            let link = name.as_ref().map(|name| name.link.clone());
            // Everybody who has such a link can use it, whoever has done so yet.
            if audience(member).is_some() {
                self.add(member, opening("link", None, link));
            } else {
                for person in self.members(env, member).await {
                    self.add(&person, opening("link", None, link.clone()));
                }
            }
        }
        // The group of the same link says more, and is nearly always there.
        for claim in claims {
            let login = claim
                .who
                .login
                .as_deref()
                .unwrap_or_default()
                .to_lowercase();
            let told = self.openings[first..]
                .iter()
                .filter(|opening| opening.audience == Audience::Anyone)
                .filter_map(|opening| opening.link.as_deref())
                .any(|link| login.ends_with(&link.to_lowercase().replace('-', "")));
            if !told {
                self.openings.push(claim);
            }
        }
    }

    /// Reads the roles on the rows of one list that have permissions of their own.
    async fn rows(&mut self, env: &mut Env, list: &ListRef, title: &str, rows: &[(usize, u64)]) {
        for (done, batch) in rows.chunks(BATCH).enumerate() {
            if self.halted {
                return;
            }
            let ids: Vec<u64> = batch.iter().map(|(_, id)| *id).collect();
            let transport = &self.session.transport;
            let listing =
                rest::assignments_of_rows(transport, self.web, list, &ids, &mut env.stderr).await;
            let listing = match listing {
                Ok(listing) => listing,
                Err(error) => {
                    let what = format!(
                        "who has access to {} files, folders or rows of the list \"{title}\"",
                        rows.len() - done * BATCH
                    );
                    return self.failed(&what, &error);
                }
            };
            self.reasons.extend(listing.stopped);
            for (place, id) in batch {
                let row = listing
                    .items
                    .iter()
                    .find(|row| row.get("Id").and_then(Value::as_u64) == Some(*id));
                match row
                    .and_then(|row| row.get("RoleAssignments"))
                    .and_then(Value::as_array)
                {
                    Some(values) => self.assignments(env, *place, values).await,
                    None => self.unread += 1,
                }
            }
        }
    }

    /// The administrators of the site, who can open all of it.
    fn administrators(&mut self) {
        let users: Vec<Member> = self.users.values().cloned().collect();
        let unsaid = users.iter().filter(|user| user.site_admin.is_none());
        self.unread += unsaid.count();
        if !users.iter().any(|user| user.site_admin == Some(true)) {
            self.reasons.push(
                "SharePoint named no administrator of the site, although every site has one"
                    .to_owned(),
            );
        }
        for admin in users.iter().filter(|user| user.site_admin == Some(true)) {
            let opening = Opening {
                who: Member::default(),
                audience: Audience::Guest,
                roles: vec!["Full Control".to_owned()],
                via: "site admin",
                group: None,
                link: None,
                place: 0,
            };
            self.add(admin, opening);
        }
    }
}

impl Ready {
    pub async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
    ) -> Result<Outcome> {
        // Before minutes of reading, not after.
        crate::output::selected_indices(&options.select, HEADERS)?;
        let web = super::site::place(session, &self.site)?;
        let transport = &session.transport;
        // Refused here, there is nothing to show.
        let of_the_site =
            rest::assignments(transport, &web, Securable::Web, &web.path, &mut env.stderr).await?;
        let groups = rest::groups(transport, &web, &mut env.stderr).await?;
        let users = rest::site_users(transport, &web, &mut env.stderr).await?;
        let scan = scan(env, session, &web, None, false).await?;
        let mut search = Search {
            session,
            web: &web,
            organization: self.organization,
            users: users
                .items
                .iter()
                .map(Member::read)
                .filter_map(|user| Some((user.id?, user)))
                .collect(),
            members: BTreeMap::new(),
            openings: Vec::new(),
            unknown: BTreeMap::new(),
            reasons: scan.reasons,
            met: BTreeSet::new(),
            unread: 0,
            halted: scan.halted,
        };
        search.reasons.extend(of_the_site.stopped);
        search.reasons.extend(groups.stopped);
        search.reasons.extend(users.stopped);
        let mut places = vec![Own {
            kind: "site",
            path: Some(web.path.as_str().to_owned()),
            list: None,
            id: None,
            within: None,
        }];
        places.extend(scan.found.into_iter().filter(|own| own.kind != "site"));
        search.unread += users.items.len() - search.users.len();
        search.administrators();
        search.assignments(env, 0, &of_the_site.items).await;
        let mut rows: Vec<(ListRef, Vec<(usize, u64)>)> = Vec::new();
        for (index, own) in places.iter().enumerate().skip(1) {
            if let (Some(list), Some(id)) = (&own.within, own.id) {
                match rows.last_mut().filter(|(known, _)| known == list) {
                    Some((_, ids)) => ids.push((index, id)),
                    None => rows.push((list.clone(), vec![(index, id)])),
                }
                continue;
            }
            if search.halted {
                continue;
            }
            let read = match own.path.as_deref().map(ServerRelativePath::from_decoded) {
                Some(Ok(path)) => {
                    let on = Securable::List;
                    rest::assignments(transport, &web, on, &path, &mut env.stderr).await
                }
                _ => {
                    search.unread += 1;
                    continue;
                }
            };
            match read {
                Ok(listing) => {
                    search.reasons.extend(listing.stopped);
                    search.assignments(env, index, &listing.items).await;
                }
                Err(error) => {
                    let what = format!("who has access to the list \"{}\"", cell(&own.list));
                    search.failed(&what, &error);
                }
            }
        }
        for (list, ids) in &rows {
            let title = cell(&places[ids[0].0].list);
            search.rows(env, list, &title, ids).await;
        }
        if search.unread > 0 {
            search.reasons.push(format!(
                "for {} entries, SharePoint did not say who was given what in a form this tool \
                 knows",
                search.unread
            ));
        }
        // Links whose file was not met.
        let elsewhere: Vec<Value> = groups
            .items
            .iter()
            .map(Member::read)
            .filter(|group| !group.id.is_some_and(|id| search.met.contains(&id)))
            .filter_map(|group| {
                // They came from the list of groups, which does not say so.
                let group = Member {
                    principal_type: Some(8),
                    ..group
                };
                let audience = audience(&group).filter(|audience| search.wanted(*audience))?;
                let name = LinkName::read(group.title.as_deref()?)?;
                Some(json!({
                    "audience": audience.as_str(),
                    "linkId": name.link,
                    "itemId": name.item,
                }))
            })
            .collect();
        self.print(env, options, &places, search, elsewhere)
    }

    fn print(
        &self,
        env: &mut Env,
        options: &OutputOptions,
        places: &[Own],
        mut search: Search<'_>,
        elsewhere: Vec<Value>,
    ) -> Result<Outcome> {
        search.openings.sort_by_key(|opening| opening.place);
        let address = search.web.address(search.session.hosts()?);
        let mut about = vec![("Site", address.clone())];
        if !elsewhere.is_empty() {
            about.push((
                "Links to nothing found",
                format!(
                    "{}, probably to something deleted, or in what was not read",
                    elsewhere.len()
                ),
            ));
        }
        if !search.unknown.is_empty() {
            let names: Vec<String> = search
                .unknown
                .values()
                .map(|group| cell(&group.title))
                .collect();
            about.push(("Groups not looked into", names.join(", ")));
        }
        let rows = search
            .openings
            .iter()
            .map(|one| {
                let place = &places[one.place];
                vec![
                    match one.via {
                        "link" if one.audience != Audience::Guest => String::new(),
                        _ => cell(
                            one.who
                                .email
                                .as_ref()
                                .map_or(&one.who.title, |_| &one.who.email),
                        ),
                    },
                    one.audience.as_str().to_owned(),
                    one.roles.join(", "),
                    match &one.group {
                        Some(group) => format!("group {}", cell(&Some(group.clone()))),
                        None => one.via.to_owned(),
                    },
                    place.kind.to_owned(),
                    cell(&place.path),
                ]
            })
            .collect();
        let results = json!({
            "site": address,
            "access": search.openings.iter().map(|one| {
                let place = &places[one.place];
                json!({
                    "audience": one.audience.as_str(),
                    "title": one.who.title,
                    "email": one.who.email,
                    "loginName": one.who.login,
                    "roles": one.roles,
                    "via": one.via,
                    "group": one.group,
                    "linkId": one.link,
                    "type": place.kind,
                    "path": place.path,
                    "list": place.list,
                    "id": place.id,
                })
            }).collect::<Vec<_>>(),
            "linksToNothingFound": elsewhere,
            "groupsNotLookedInto": search.unknown.values().map(|group| json!({
                "title": group.title,
                "loginName": group.login,
            })).collect::<Vec<_>>(),
        });
        const NOTE: &str = "this is what was given; a link may have expired, and the settings of \
the site or the tenant may not allow it any more. Hidden lists and subsites are not looked at";
        const WITH_GROUPS: &str =
            "security groups or Microsoft 365 groups have access, and a guest \
can be in one: SharePoint does not show who is. For the rest, this is what was given; a link may \
have expired, and the settings of the site or the tenant may not allow it any more. Hidden lists \
and subsites are not looked at";
        let groups = !search.unknown.is_empty();
        deliver(
            env,
            options,
            results,
            search.openings.len(),
            &Completeness {
                reasons: search.reasons,
                note: Some(if groups { WITH_GROUPS } else { NOTE }),
                unknown: groups.then_some(WITH_GROUPS),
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
