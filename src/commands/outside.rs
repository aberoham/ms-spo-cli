//! `access outside`: what of a site is open to people outside the company.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::time::{Duration, Instant};

use clap::Args;
use serde_json::{json, Value};

use super::access::{about_one_list, refused_for_one, scan, Own};
use super::directory::{Looked, Lookup};
use super::{cell, deliver, Completeness, Human, Session, NO_TOTAL, NO_TOTAL_GRAPH};
use crate::capability::{Need, SHAREPOINT_ADMIN};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::http::Stop;
use crate::model::access::{
    audience, is_link, stands_for_a_link, Assignment, Audience, ClaimSettings, LinkName,
};
use crate::model::directory::{Claim, Standing};
use crate::model::group::Member;
use crate::model::link::{has_passed, Link};
use crate::output::OutputOptions;
use crate::path::{Place, ServerRelativePath, Typed};
use crate::routes::{ListRef, Securable};
use crate::surface::{graph, rest};

pub const OUTSIDE: Need = Need {
    sharepoint: SHAREPOINT_ADMIN,
    ..super::list::need("access outside")
};

/// What needs Microsoft Graph besides, as `doctor` and the help name it.
pub const FLEXIBLE_LINKS: &str =
    "links whose kind does not tell who can use them, with --include-organization";

pub const ABOUT: &str = "\
Show what of a site is open to people outside the organisation, and how: the \
site itself, its lists and libraries, folders, files and rows. It shows \
guests, links that open for anyone, and roles given to everyone. Whether \
guests count as everyone is a setting of the tenant (ShowEveryoneClaim), which \
this command does not read; it shows such a role and says so. What a guest may open through a group or through a library shows \
there, and not again for each file in it.

With --include-organization it also shows what is open to the whole \
organisation: such links, and roles given to everyone except guests. The name \
that SharePoint gives a link tells its audience only for some kinds. For a \
link of the kind Flexible, which can be for named people, for everybody in \
the organisation or for anyone, the command asks Microsoft Graph: one request for each file, folder or library \
that has one. An item that Graph does not answer for is named, and the command \
exits 4. So it does for such a link on a list or a row, which Graph tells nothing \
about. Every file and folder also has a main link, which is in none of \
SharePoint's lists. If it is open to the organisation, it is shown only for items \
that Graph was asked about, and there can be more; 'spo link list' shows it for \
one item. A link that has expired can be missing here and still be in 'spo link \
list' and 'spo link made'.

SharePoint does not show who is in a security group or a Microsoft 365 group, \
such as that of a team, and a guest can be in one. When the sign-in holds \
GroupMember.ReadBasic.All for Microsoft Graph, the command asks Graph who is \
in each such group that has access, the groups inside it included, and shows \
the guests among them; 'spo access people' lists everybody. Without that \
permission, and for a group that Graph does not show whole, the command names \
the group under 'Groups not looked into' and says why. Above the table, it counts for each guest the places \
listed, not what is below them. It shows what was given: a link may have expired, \
and the settings of the site or the tenant may forbid sharing by now. 'spo \
link made' shows when the links of the site were made and by whom, as far as \
the site tells.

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

/// How many rows, or groups, to ask about at once.
const BATCH: usize = 50;
/// A group with as many members is read by itself, page by page: nobody has
/// seen whether SharePoint sends them all beside those of other groups.
const MANY: usize = 100;
/// How long to read without a word about it.
const QUIET: Duration = Duration::from_secs(30);
const HEADERS: &[&str] = &["WHO", "AUDIENCE", "RIGHTS", "HOW", "TYPE", "PATH"];

/// One way in, for one audience.
struct Opening {
    who: Member,
    audience: Audience,
    roles: Vec<String>,
    via: &'static str,
    group: Option<String>,
    link: Option<String>,
    /// It is the link of a folder above, which Graph named for this item.
    from_above: bool,
    /// Which of `places`.
    place: usize,
    /// The group of the directory that they are in, and the groups inside
    /// it that lead to them, when that is how they come in.
    inside: Option<String>,
    /// Their sign-in name in the directory, then, and their id there.
    principal: Option<String>,
    directory_id: Option<String>,
}

impl Opening {
    /// What tells one guest from another: the sign-in name, which a login
    /// name of SharePoint ends in (Derived).
    fn guest(&self) -> String {
        match self.principal.as_ref().or(self.directory_id.as_ref()) {
            Some(name) => name.to_lowercase(),
            None => {
                let login = self.who.login.as_deref().unwrap_or_default().to_lowercase();
                match login.strip_prefix("i:0#.f|membership|") {
                    Some(name) => name.to_owned(),
                    None => login,
                }
            }
        }
    }
}

/// The members that came with a group, unless some may be missing.
pub(super) fn whole(group: &Value) -> Option<Vec<Member>> {
    let mut fields = group.as_object()?.keys();
    // Such as a link to the rest of them.
    if fields.any(|name| name.starts_with("Users@")) {
        return None;
    }
    let people: Vec<Member> = group
        .get("Users")?
        .as_array()?
        .iter()
        .map(Member::read)
        .collect();
    let sound = people.len() < MANY && people.iter().all(|person| person.id.is_some());
    sound.then_some(people)
}

/// A link of a kind that does not tell who can use it, on one thing.
#[derive(Clone)]
struct Flexible {
    /// `None` when the name of the group is not in the form of a link's.
    link: Option<String>,
    group: Member,
    roles: Vec<String>,
    /// Which of `places`.
    place: usize,
}

impl Flexible {
    /// What tells one link from another: the name of its group has the id of
    /// the item that it was made on and its own.
    fn key(&self) -> String {
        self.group
            .title
            .as_deref()
            .unwrap_or_default()
            .to_lowercase()
    }
}

/// How often Microsoft Graph may refuse the first questions about links
/// before the rest is not asked: the sign-in then most likely lacks the
/// permission.
const REFUSED: usize = 5;
/// How many items a reason names before it only counts them.
const NAMED: usize = 5;

/// Instead of the scope of a link that has expired, which nobody can use.
const ENDED: &str = "(expired)";

/// Why nothing is known of a link on something else than a file or folder.
const NOT_A_FILE: &str =
    "it is not on a file, folder or library, and Microsoft Graph tells who can use a link only for files, folders and libraries";

/// Whether a refusal of Microsoft Graph is about one item. SharePoint
/// answers 500 for one list that is too long; from Graph it is the service.
fn about_one_item(kind: ErrorKind, status: u16) -> bool {
    status != 500 && refused_for_one(kind, status)
}

struct Search<'a> {
    session: &'a Session,
    web: &'a Place,
    organization: bool,
    users: BTreeMap<u32, Member>,
    /// Everybody in a SharePoint group that was read ahead, until it is needed.
    ahead: BTreeMap<u32, Vec<Member>>,
    /// Those in a SharePoint group that matter here, once asked.
    members: BTreeMap<u32, Vec<Member>>,
    openings: Vec<Opening>,
    /// Groups of the directory with access, whose members stay unknown, by login.
    unknown: BTreeMap<String, Member>,
    /// What each of them was given, to give to the guests in it.
    given: Vec<(String, Opening)>,
    /// Those that Microsoft Graph was asked about, and what it said.
    looked: Vec<(Member, Looked)>,
    /// Whether one stays unknown because the sign-in may not look inside.
    no_permission: bool,
    /// Groups that are named in a way that tells no id in the directory.
    unnamed: Vec<String>,
    lookup: Value,
    reasons: Vec<String>,
    /// One of the lists read ended without a total to compare: who was
    /// given what on the site, a list or a row, the people of the site, or
    /// who is in a group.
    no_total: bool,
    /// The same for who Microsoft Graph says is in a group of the directory.
    no_total_graph: bool,
    /// Links whose kind does not tell who can use them, each time one was
    /// met, when that is to be told.
    flexible: Vec<Flexible>,
    /// Those for which it stayed unknown, and why. `None` if nobody asked.
    unchecked: Option<Vec<(Flexible, String)>>,
    /// Links that Microsoft Graph named on something that it was asked about,
    /// and that SharePoint has no group for there.
    without_a_group: Vec<(usize, Link)>,
    /// Links that were met on something.
    met: BTreeSet<u32>,
    unread: usize,
    /// How many of the files, folders and rows are done, of how many, and when
    /// that was last told.
    looked_at: usize,
    to_look_at: usize,
    told: Instant,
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
                from_above: false,
                who,
                audience,
                ..opening
            }),
            Some(_) => {}
            None if matches!(who.principal_type, Some(2 | 4)) => {
                let login = login.to_lowercase();
                self.unknown.entry(login.clone()).or_insert(who);
                self.given.push((login, opening));
            }
            None => {}
        }
    }

    /// Reads the groups that `values` name in few requests. What does not come
    /// is asked for one by one later, and a failure is told then.
    async fn read_ahead(&mut self, env: &mut Env, values: &[&Value]) {
        let ids: BTreeSet<u32> = values
            .iter()
            .filter_map(|value| Assignment::read(value))
            .filter(|given| given.roles.iter().any(|role| !role.limited))
            .map(|given| self.known(&given.member))
            .filter(|member| member.principal_type == Some(8) && audience(member).is_none())
            .filter_map(|member| member.id)
            .filter(|id| !self.members.contains_key(id) && !self.ahead.contains_key(id))
            .collect();
        let ids: Vec<u32> = ids.into_iter().collect();
        if ids.len() < 2 {
            return;
        }
        for batch in ids.chunks(BATCH) {
            let transport = &self.session.transport;
            let read = rest::groups_with_members(transport, self.web, batch, &mut env.stderr);
            let Ok(listing) = read.await else { return };
            let (mut seen, mut twice) = (BTreeSet::new(), BTreeSet::new());
            for group in &listing.items {
                let id = group.get("Id").and_then(Value::as_u64);
                let id = id.and_then(|id| u32::try_from(id).ok());
                let Some(id) = id.filter(|id| batch.contains(id)) else {
                    continue;
                };
                if !seen.insert(id) {
                    twice.insert(id);
                }
                if let Some(people) = whole(group) {
                    self.ahead.insert(id, people);
                }
            }
            // Which of the two is right, only the group itself can say.
            self.ahead.retain(|id, _| !twice.contains(id));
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
        let everybody = match self.ahead.remove(&id) {
            // They came inside the answer about several groups, and no count
            // of that answer is one of them.
            Some(people) => {
                self.no_total = true;
                people
            }
            None if self.halted => return Vec::new(),
            None => self.read_group(env, id, &cell(&group.title)).await,
        };
        let people: Vec<Member> = everybody
            .iter()
            .map(|person| self.known(person))
            .filter(|person| {
                person.login.is_none()
                    || person.principal_type != Some(1)
                    || audience(person).is_some()
            })
            .collect();
        // The rest is noted once. A group of the directory in it is kept:
        // its guests come in at every place that the SharePoint group does.
        let again = people.iter().filter(|person| {
            audience(person).is_some()
                || (person.login.is_some() && matches!(person.principal_type, Some(2 | 4)))
        });
        self.members.insert(id, again.cloned().collect());
        people
    }

    async fn read_group(&mut self, env: &mut Env, id: u32, title: &str) -> Vec<Member> {
        let transport = &self.session.transport;
        match rest::members(transport, self.web, id, &mut env.stderr).await {
            Ok(listing) => {
                self.no_total |= listing.no_total();
                self.reasons.extend(listing.stopped.map(|stopped| {
                    format!("the group \"{title}\" was not read to the end: {stopped}")
                }));
                listing.items.iter().map(Member::read).collect()
            }
            Err(error) => {
                self.failed(&format!("who is in the group \"{title}\""), &error);
                Vec::new()
            }
        }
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
                from_above: false,
                who: Member::default(),
                audience: Audience::Guest,
                roles: roles.clone(),
                via,
                group,
                link,
                place,
                inside: None,
                principal: None,
                directory_id: None,
            };
            if stands_for_a_link(member) {
                claims.push(Opening {
                    from_above: false,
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
            let title = member.title.as_deref().unwrap_or_default();
            // Whoever names a group can write anything where the id should be.
            let link = LinkName::exact(title).map(|name| name.link);
            if self.organization && LinkName::title_is_flexible(title) {
                self.flexible.push(Flexible {
                    link: link.clone(),
                    group: member.clone(),
                    roles: roles.clone(),
                    place,
                });
            }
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
            // A count of this answer would be one of rows, not of the roles
            // inside each.
            self.no_total |= listing.stopped.is_none();
            self.reasons.extend(listing.stopped.clone());
            let given: Vec<&Value> = listing
                .items
                .iter()
                .filter_map(|row| row.get("RoleAssignments")?.as_array())
                .flatten()
                .collect();
            self.read_ahead(env, &given).await;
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
            self.looked_at += batch.len();
            if self.told.elapsed() >= QUIET {
                self.told = Instant::now();
                let note = format!(
                    "note: looked at who has access to {} of {} files, folders and rows",
                    self.looked_at, self.to_look_at
                );
                // The report matters more than this.
                let _ = writeln!(env.stderr, "{note}");
                self.session.transport.quiet.spoke();
            }
        }
    }

    /// Asks Microsoft Graph who can use the links whose kind does not tell:
    /// one request for each file or folder that has one, for all the links on
    /// it. An answer about one of them holds for the same link wherever it was
    /// met, because what gets permissions of its own can keep the link of the
    /// folder above. Another link that Graph names there is kept too: the
    /// main link of an item has no group (Observed).
    async fn ask_about_links(&mut self, env: &mut Env, places: &[Own]) {
        let flexible = std::mem::take(&mut self.flexible);
        let asked_for: BTreeSet<(usize, String)> = flexible
            .iter()
            .filter_map(|one| Some((one.place, one.link.as_ref()?.to_lowercase())))
            .collect();
        // By `Flexible::key`. `None` if Graph said nothing of use.
        let mut scopes: BTreeMap<String, Option<String>> = BTreeMap::new();
        // Below which folder each was when Graph said that it is the folder's.
        let mut below: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        let mut why: BTreeMap<usize, String> = BTreeMap::new();
        // Until something else than a refusal comes.
        let (mut only_refused, mut refused) = (true, 0);
        let mut stopped = self
            .halted
            .then(|| "not asked, because reading had stopped before".to_owned());
        let wanted: BTreeSet<usize> = flexible.iter().map(|one| one.place).collect();
        for (done, place) in wanted.iter().enumerate() {
            // A link without an id cannot be found in any answer.
            let open: Vec<(String, String)> = flexible
                .iter()
                .filter(|one| {
                    one.place == *place && !matches!(scopes.get(&one.key()), Some(Some(_)))
                })
                .filter_map(|one| Some((one.key(), one.link.as_ref()?.to_lowercase())))
                .collect();
            if open.is_empty() {
                continue;
            }
            if let Some(stopped) = &stopped {
                why.insert(*place, stopped.clone());
                continue;
            }
            let own = &places[*place];
            // Graph refuses every other thing (Observed), so it is not asked.
            let transport = &self.session.transport;
            let asked = match (own.kind, &own.within, own.id) {
                ("file" | "folder", Some(ListRef::Id(list)), Some(row)) => {
                    graph::permissions_of_row(transport, self.web, *list, row, &mut env.stderr)
                        .await
                }
                ("library", ..) => match self.address(own) {
                    Ok(address) => {
                        graph::permissions_by_address(transport, &address, &mut env.stderr).await
                    }
                    Err(error) => {
                        why.insert(*place, error.to_string());
                        continue;
                    }
                },
                _ => continue,
            };
            match asked {
                Ok(listing) => {
                    only_refused = false;
                    let links: Vec<Link> = listing.items.iter().filter_map(Link::read).collect();
                    let unreadable = listing.items.iter().filter(|one| Link::unreadable(one));
                    let unreadable = unreadable.count();
                    if unreadable > 0 {
                        self.reasons.push(format!(
                            "{unreadable} entries that Microsoft Graph sent about {} are in a form \
                             that this tool cannot read, so a link may be missing",
                            cell(&own.path)
                        ));
                    }
                    // Graph goes on naming a link that has expired (Observed).
                    let now = env.clock.now();
                    for (key, id) in open {
                        let own_link = |link: &&Link| {
                            link.id.as_ref().is_some_and(|one| one.to_lowercase() == id)
                        };
                        let mut all = links.iter().filter(own_link).peekable();
                        if all.peek().is_some() && all.all(|link| link.from_above) {
                            let path = own.path.as_deref().unwrap_or_default();
                            below.entry(key.clone()).or_default().push(path);
                        }
                        let mut said = links.iter().filter(own_link).map(|link| {
                            match has_passed(link.expires.as_deref(), now) {
                                true => Some(ENDED.to_owned()),
                                false => link.scope.clone(),
                            }
                        });
                        if let Some(first) = said.next() {
                            // Two that differ leave it unknown.
                            let same = said.all(|other| other == first);
                            scopes.insert(key, first.filter(|_| same));
                        }
                    }
                    self.without_a_group.extend(
                        links
                            .into_iter()
                            .filter(|link| !has_passed(link.expires.as_deref(), now))
                            .map(|link| (*place, link)),
                    );
                    let mut short =
                        "Microsoft Graph did not name the link among those of the item".to_owned();
                    if let Some(ended) = listing.stopped {
                        short =
                            format!("Microsoft Graph's answer was not read to the end: {ended}");
                        self.reasons.push(format!(
                            "the links of {} were not read to the end: {ended}",
                            cell(&places[*place].path)
                        ));
                        let for_one = match listing.stopped_by {
                            Some(Stop::Refused(kind, status)) => about_one_item(kind, status),
                            Some(Stop::Unanswered) => false,
                            None => true,
                        };
                        if !for_one {
                            stopped = Some(format!(
                                "not asked, because an earlier question failed: {ended}"
                            ));
                        }
                    }
                    why.insert(*place, short);
                }
                Err(error) => {
                    if !error
                        .api()
                        .is_some_and(|one| about_one_item(one.kind, one.status))
                    {
                        stopped = Some(format!(
                            "not asked, because an earlier question failed: {error}"
                        ));
                    } else if error.kind() == Some(ErrorKind::AccessDenied) {
                        refused += 1;
                        if only_refused && refused == REFUSED {
                            stopped = Some(format!(
                                "not asked, because Microsoft Graph refused the first {REFUSED} \
                                 questions: {error}"
                            ));
                        }
                    } else {
                        only_refused = false;
                    }
                    why.insert(*place, error.to_string());
                }
            }
            if self.told.elapsed() >= QUIET {
                self.told = Instant::now();
                let note = format!(
                    "note: asked Microsoft Graph about the links of {} of {} items",
                    done + 1,
                    wanted.len()
                );
                // The report matters more than this.
                let _ = writeln!(env.stderr, "{note}");
                self.session.transport.quiet.spoke();
            }
        }
        let mut unchecked = Vec::new();
        for one in flexible {
            let Some(link) = one.link.clone() else {
                let why = "the name of the link's group does not hold the id of the link";
                unchecked.push((one, why.to_owned()));
                continue;
            };
            // A link for anyone has an entry of its own, which told of it
            // without its id (Observed). It stays also when Graph says that
            // the link has ended: SharePoint does not say so.
            let entry = link.to_lowercase().replace('-', "");
            let scope = scopes.get(&one.key()).and_then(Option::as_deref);
            if matches!(scope, Some("anonymous" | ENDED)) {
                let known = self.openings.iter_mut().find(|known| {
                    known.place == one.place
                        && known.audience == Audience::Anyone
                        && known
                            .who
                            .login
                            .as_deref()
                            .is_some_and(|login| login.to_lowercase().ends_with(&entry))
                });
                if let Some(known) = known {
                    known.link = Some(link);
                    continue;
                }
            }
            let audience = match scopes.get(&one.key()) {
                Some(Some(scope)) => match scope.as_str() {
                    "users" | "existingAccess" | ENDED => continue,
                    "organization" => Audience::Organization,
                    "anonymous" => Audience::Anyone,
                    other => {
                        let other = format!("Microsoft Graph calls its audience \"{other}\"");
                        unchecked.push((one, other));
                        continue;
                    }
                },
                Some(None) => {
                    let why = "Microsoft Graph did not say who can use it, or said two things";
                    unchecked.push((one, why.to_owned()));
                    continue;
                }
                None => {
                    let why = why
                        .get(&one.place)
                        .cloned()
                        .unwrap_or_else(|| NOT_A_FILE.to_owned());
                    unchecked.push((one, why));
                    continue;
                }
            };
            // It is a folder's own where the others are below it.
            let path = places[one.place].path.as_deref().unwrap_or_default();
            let from_above = below.get(&one.key()).is_some_and(|all| {
                !all.iter().any(|other| {
                    other
                        .strip_prefix(path)
                        .is_some_and(|rest| rest.starts_with('/'))
                })
            });
            self.openings.push(Opening {
                from_above,
                who: one.group,
                audience,
                roles: one.roles,
                via: "link",
                group: None,
                link: Some(link),
                place: one.place,
                inside: None,
                principal: None,
                directory_id: None,
            });
        }
        self.add_without_a_group(&asked_for, &mut unchecked);
        // One line for all of them: nothing can be done about one.
        let others: BTreeSet<usize> = unchecked
            .iter()
            .filter(|(_, why)| why == NOT_A_FILE)
            .map(|(one, _)| one.place)
            .collect();
        if !others.is_empty() {
            self.reasons.push(format!(
                "who can use the links of {} lists, rows or other things that Microsoft Graph does not tell about is not known, and it may be the whole \
                 organisation: Microsoft Graph tells it only for files and folders. \
                 'linksNotChecked' in --json names them",
                others.len()
            ));
        }
        if unchecked.iter().any(|(_, why)| why != NOT_A_FILE) {
            let named: BTreeMap<usize, &String> = unchecked
                .iter()
                .filter(|(_, why)| why != NOT_A_FILE)
                .map(|(one, why)| (one.place, why))
                .collect();
            let shown: Vec<String> = named
                .iter()
                .take(NAMED)
                .map(|(place, why)| format!("{} ({why})", cell(&places[*place].path)))
                .collect();
            let rest = match named.len().saturating_sub(NAMED) {
                0 => String::new(),
                more => format!("; and {more} more, which 'linksNotChecked' in --json names"),
            };
            self.reasons.push(format!(
                "who can use the links of {} items is not known, and it may be the whole \
                 organisation: {}{rest}",
                named.len(),
                shown.join("; ")
            ));
        }
        self.unchecked = Some(unchecked);
    }

    /// The address of a library.
    fn address(&self, own: &Own) -> Result<String> {
        let path = own.path.as_deref().ok_or_else(|| {
            SpoError::message("SharePoint did not say where it is, so nobody could be asked")
        })?;
        Ok(Place {
            resource: self.web.resource,
            path: ServerRelativePath::from_decoded(path)?,
        }
        .address(self.session.hosts()?))
    }

    /// Adds the links for the organisation or anyone that only Graph named on
    /// an item. `asked_for` has those that the questions were about. What a
    /// group elsewhere is called says nothing of a link here. A link that
    /// comes from a folder above is shown, marked, on each item that Graph
    /// names it for, unless the report has the folder's own: that may not
    /// have been asked about.
    fn add_without_a_group(
        &mut self,
        asked_for: &BTreeSet<(usize, String)>,
        unchecked: &mut Vec<(Flexible, String)>,
    ) {
        let mut all: BTreeMap<(usize, String), Vec<Link>> = BTreeMap::new();
        for (number, (place, link)) in std::mem::take(&mut self.without_a_group)
            .into_iter()
            .enumerate()
        {
            let id = match &link.id {
                Some(id) => id.to_lowercase(),
                // Never taken for another one.
                None => format!("#{number}"),
            };
            all.entry((place, id)).or_default().push(link);
        }
        // Those of the items themselves first.
        let above = |links: &[Link]| links.iter().all(|link| link.from_above);
        let mut all: Vec<_> = all.into_iter().collect();
        all.sort_by_key(|(_, links)| above(links));
        for ((place, id), mut links) in all {
            let from_above = above(&links);
            if asked_for.contains(&(place, id.clone())) {
                continue;
            }
            let same = links.iter().all(|link| link.scope == links[0].scope);
            let link = links.swap_remove(0);
            let audience = match link.scope.as_deref() {
                _ if !same => Err("Microsoft Graph said two things of who can use it".to_owned()),
                Some("organization") => Ok(Audience::Organization),
                Some("anonymous") => Ok(Audience::Anyone),
                Some("users" | "existingAccess") => continue,
                Some(other) => Err(format!("Microsoft Graph calls its audience \"{other}\"")),
                None => Err("Microsoft Graph did not say who can use it".to_owned()),
            };
            let audience = match audience {
                Ok(audience) => audience,
                Err(why) => {
                    // The folder above has said that nobody knows.
                    let told = |one: &Flexible| {
                        one.link
                            .as_ref()
                            .is_some_and(|link| link.to_lowercase() == id)
                    };
                    if from_above && unchecked.iter().any(|(one, _)| told(one)) {
                        continue;
                    }
                    let unknown = Flexible {
                        link: link.id,
                        group: Member::default(),
                        roles: link.roles,
                        place,
                    };
                    unchecked.push((unknown, why));
                    continue;
                }
            };
            // SharePoint told of it as well, of one for anyone perhaps
            // without its id.
            let entry = id.replace('-', "");
            if let Some(known) = self.openings.iter_mut().find(|known| {
                (known.place == place || (from_above && !known.from_above))
                    && known.audience == audience
                    && match &known.link {
                        Some(link) => link.to_lowercase() == id,
                        None => {
                            audience == Audience::Anyone
                                && known
                                    .who
                                    .login
                                    .as_deref()
                                    .is_some_and(|login| login.to_lowercase().ends_with(&entry))
                        }
                    }
            }) {
                known.link = known.link.take().or(link.id);
                continue;
            }
            self.openings.push(Opening {
                from_above,
                who: Member::default(),
                audience,
                // Graph's words for what it allows.
                roles: link.roles,
                via: "link",
                group: None,
                link: link.id,
                place,
                inside: None,
                principal: None,
                directory_id: None,
            });
        }
    }

    /// Asks Microsoft Graph who is in the groups of the directory that have
    /// access, and adds the guests among them. A group stays in `unknown`
    /// unless Graph showed all of it and said of everybody whether they are
    /// a guest.
    async fn look_inside(&mut self, env: &mut Env) {
        let mut lookup = Lookup::new(self.session).await;
        for (login, group) in std::mem::take(&mut self.unknown) {
            let Some(claim) = Claim::of(&group) else {
                self.unnamed.push(format!(
                    "{}: not known, its login name is not that of a group of the directory that \
                     spo knows",
                    cell(&group.title)
                ));
                self.unknown.insert(login, group);
                continue;
            };
            let looked = lookup.look(env, self.session, claim).await;
            let label = looked.label(&group.title);
            for one in &looked.people {
                if one.who.standing() != Standing::Guest {
                    continue;
                }
                let mut inside = vec![label.clone()];
                inside.extend(one.through.iter().cloned());
                for (_, given) in self.given.iter().filter(|(to, _)| *to == login) {
                    self.openings.push(Opening {
                        from_above: false,
                        who: Member {
                            title: one.who.name.clone(),
                            email: one.who.address().map(str::to_owned),
                            ..Member::default()
                        },
                        audience: Audience::Guest,
                        roles: given.roles.clone(),
                        via: given.via,
                        group: given.group.clone(),
                        link: given.link.clone(),
                        place: given.place,
                        inside: Some(inside.join(" > ")),
                        principal: one.who.principal_name.clone(),
                        directory_id: Some(one.who.id.clone()),
                    });
                }
            }
            self.reasons.extend(
                looked
                    .partial
                    .iter()
                    .map(|reason| format!("the group \"{label}\": {reason}")),
            );
            if let Some(why) = looked.unknown.as_ref().filter(|why| why.is_failure()) {
                self.reasons.push(format!(
                    "who is in the group \"{label}\" could not be read: {}",
                    why.sentence()
                ));
            }
            self.no_permission |= looked
                .unknown
                .as_ref()
                .is_some_and(|why| why.is_no_permission());
            if !looked.is_whole() || looked.standings().1 > 0 {
                self.unknown.insert(login, group.clone());
            }
            self.no_total_graph |= looked.no_total;
            self.looked.push((group, looked));
        }
        self.lookup = lookup.to_json();
    }

    /// Each guest once, with the places they can open, the most first.
    fn guests(&self) -> Vec<(&Member, BTreeSet<usize>)> {
        let mut guests: BTreeMap<String, (&Member, BTreeSet<usize>)> = BTreeMap::new();
        for one in &self.openings {
            if one.audience == Audience::Guest {
                let guest = guests
                    .entry(one.guest())
                    .or_insert_with(|| (&one.who, BTreeSet::new()));
                guest.1.insert(one.place);
            }
        }
        let mut guests: Vec<_> = guests.into_values().collect();
        guests.sort_by_key(|(_, places)| std::cmp::Reverse(places.len()));
        guests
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
                from_above: false,
                who: Member::default(),
                audience: Audience::Guest,
                roles: vec!["Full Control".to_owned()],
                via: "site admin",
                group: None,
                link: None,
                place: 0,
                inside: None,
                principal: None,
                directory_id: None,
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
            ahead: BTreeMap::new(),
            members: BTreeMap::new(),
            openings: Vec::new(),
            unknown: BTreeMap::new(),
            given: Vec::new(),
            looked: Vec::new(),
            no_permission: false,
            unnamed: Vec::new(),
            lookup: Value::Null,
            reasons: scan.reasons,
            no_total: of_the_site.no_total() || users.no_total(),
            no_total_graph: false,
            flexible: Vec::new(),
            unchecked: None,
            without_a_group: Vec::new(),
            met: BTreeSet::new(),
            unread: 0,
            looked_at: 0,
            to_look_at: 0,
            told: Instant::now(),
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
                    search.no_total |= listing.no_total();
                    search.reasons.extend(listing.stopped);
                    search.assignments(env, index, &listing.items).await;
                }
                Err(error) => {
                    let what = format!("who has access to the list \"{}\"", cell(&own.list));
                    search.failed(&what, &error);
                }
            }
        }
        search.to_look_at = rows.iter().map(|(_, ids)| ids.len()).sum();
        for (list, ids) in &rows {
            let title = cell(&places[ids[0].0].list);
            search.rows(env, list, &title, ids).await;
        }
        if self.organization {
            search.ask_about_links(env, &places).await;
        }
        search.look_inside(env).await;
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
                let name = LinkName::exact(group.title.as_deref()?);
                Some(json!({
                    "audience": audience.as_str(),
                    "linkId": name.as_ref().map(|name| &name.link),
                    "itemId": name.as_ref().map(|name| &name.item),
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
                "Links not seen in use",
                format!(
                    "{}, expired, to something deleted, or in what was not read",
                    elsewhere.len()
                ),
            ));
        }
        let guests = search.guests();
        about.extend(guests.iter().map(|(guest, places)| {
            let name = guest.email.as_ref().map_or(&guest.title, |_| &guest.email);
            let places = match places.len() {
                1 => "1 place".to_owned(),
                many => format!("{many} places"),
            };
            ("Guest", format!("{}, {places}", cell(name)))
        }));
        about.extend(super::access::everyone_lines(
            search.openings.iter().map(|opening| &opening.who),
        ));
        // What Graph said of each group that it was asked about.
        about.extend(
            search
                .looked
                .iter()
                .filter(|(_, looked)| {
                    !looked
                        .unknown
                        .as_ref()
                        .is_some_and(|why| why.is_no_permission())
                })
                .map(|(group, looked)| ("Group", looked.line(&group.title))),
        );
        // Without the permission, nothing is said of any group one by one.
        if !search.no_permission {
            about.extend(search.unnamed.iter().map(|line| ("Group", line.clone())));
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
                    one.audience.shown().to_owned(),
                    one.roles.join(", "),
                    {
                        let how = match &one.group {
                            Some(group) => format!("group {group}"),
                            None if one.from_above => {
                                format!("{} of a folder above", one.via)
                            }
                            None => one.via.to_owned(),
                        };
                        match &one.inside {
                            Some(inside) => format!("{how}, in {inside}"),
                            None => how,
                        }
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
                    "everyone": one.audience.claim()
                        .map(|claim| claim.to_json(&ClaimSettings::NOT_READ)),
                    "title": one.who.title,
                    "email": one.who.email,
                    "loginName": one.who.login,
                    "roles": one.roles,
                    "via": one.via,
                    "group": one.group,
                    "directoryGroup": one.inside,
                    "userPrincipalName": one.principal,
                    "directoryId": one.directory_id,
                    "linkId": one.link,
                    "fromAbove": one.from_above.then_some(true),
                    "type": place.kind,
                    "path": place.path,
                    "list": place.list,
                    "id": place.id,
                })
            }).collect::<Vec<_>>(),
            "guests": guests.iter().map(|(guest, places)| json!({
                "title": guest.title,
                "email": guest.email,
                "loginName": guest.login,
                "places": places.len(),
            })).collect::<Vec<_>>(),
            "directoryGroups": search.looked.iter().map(|(group, looked)| {
                looked.to_json(&group.title, &group.login)
            }).collect::<Vec<_>>(),
            "directoryLookup": search.lookup,
            "linksNotSeenInUse": elsewhere,
            "linksNotChecked": search.unchecked.as_ref().map(|all| {
                all.iter()
                    .map(|(one, why)| json!({
                        "linkId": one.link,
                        "title": one.group.title,
                        "type": places[one.place].kind,
                        "path": places[one.place].path,
                        "list": places[one.place].list,
                        "id": places[one.place].id,
                        "why": why,
                    }))
                    .collect::<Vec<_>>()
            }),
            "groupsNotLookedInto": search.unknown.values().map(|group| json!({
                "title": group.title,
                "loginName": group.login,
            })).collect::<Vec<_>>(),
        });
        const NOTE: &str = "this is what was given; a link may have expired, and the settings of \
the site or the tenant may not allow it any more. Hidden lists and subsites are not looked at. 'spo link made' shows when the \
links of the site were made and by whom, as far as the site tells";
        const WITH_GROUPS: &str =
            "security groups or Microsoft 365 groups have access whose people \
are not all known, for the reason given with each, and a guest can be in one. For the rest, this \
is what was given; a link may have expired, and the settings of the site or the tenant may not \
allow it any more. Hidden lists and subsites are not looked at. 'spo link made' shows when the \
links of the site were made and by whom, as far as the site tells";
        const LACKS: &str = "security groups or Microsoft 365 groups have access, and a guest \
can be in one: SharePoint does not show who is, and this sign-in does not hold \
GroupMember.ReadBasic.All for Microsoft Graph, with which spo would look inside them ('spo \
doctor' shows it). For the rest, this is what was given; a link may have expired, and the \
settings of the site or the tenant may not allow it any more. Hidden lists and subsites are not \
looked at. 'spo link made' shows when the links of the site were made and by whom, as far as the \
site tells";
        const MAIN_LINKS: &str = "Every file and folder has a main link, which SharePoint shows \
nowhere among what was given. One that is open to the whole organisation is shown only where the \
item has another link that Microsoft Graph was asked about, so there can be more of them";
        let groups = !search.unknown.is_empty();
        let with_groups = if search.no_permission {
            LACKS
        } else {
            WITH_GROUPS
        };
        deliver(
            env,
            options,
            results,
            search.openings.len(),
            &Completeness {
                reasons: search.reasons,
                note: Some(if groups { with_groups } else { NOTE }),
                unknown: match (search.no_total, search.no_total_graph) {
                    (true, _) => Some(NO_TOTAL),
                    (_, true) => Some(NO_TOTAL_GRAPH),
                    _ => groups.then_some(with_groups),
                },
                also: self.organization.then_some(MAIN_LINKS),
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
