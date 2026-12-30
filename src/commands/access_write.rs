//! `access grant`, `access revoke`, `access break-inheritance` and
//! `access restore-inheritance`.

use std::collections::{BTreeSet, HashMap, HashSet};

use clap::Args;
use serde_json::{json, Value};
use uuid::Uuid;

use super::access::{kind_at, kind_name, permissions};
use super::file::{Target, TargetArgs};
use super::group::find;
use super::group_write::{
    guest_line, known, named, own_ending, refuse, says_otherwise, stand_in, Who,
};
use super::other_ways::{self, Loser};
use super::{cell, Session};
use crate::capability::{Need, SHAREPOINT_ADMIN};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::access::{self, is_link, Assignment, Role};
use crate::model::group::Member;
use crate::model::permission::PermissionMask;
use crate::output::{hidden_characters, sanitize, OutputOptions};
use crate::path::Place;
use crate::routes::{GroupRef, Securable, SecurityChange, WriteRoute};
use crate::safety::{
    self, Approval, Asked, Check, GoneCode, PlanInput, Progress, Removal, RemovalWords, WritePlan,
};
use crate::surface::rest;
use crate::token::Access;

const fn need(command: &'static str) -> Need {
    Need {
        command,
        access: Access::Write,
        resources: &[Resource::Tenant],
        graph: &[],
        // To manage who has access (Derived, Q24).
        sharepoint: SHAREPOINT_ADMIN,
        role: None,
        per_site: true,
    }
}

pub const GRANT: Need = need("access grant");
pub const REVOKE: Need = need("access revoke");
pub const BREAK: Need = need("access break-inheritance");
pub const RESTORE: Need = need("access restore-inheritance");

pub const GRANT_ABOUT: &str = "\
Give one person or SharePoint group a role on a site, library, folder, file \
or list, such as Read or Edit.

The target must have permissions of its own. If it follows those of what \
holds it, nothing is sent: give the access there, or use \
'spo access break-inheritance' first. This command never does that for you.

A row of a list is a target too, by its path, such as \
/sites/finance/Lists/Tasks/91_.000; 'spo access broken' shows such paths.

An address after --person is looked up, and nothing is guessed: first among \
the people of the site, by the name that they sign in with and then by their \
email address, and then with SharePoint's own search for people. So a guest \
can be named by their own address. The person must be known to the site \
already, because this command adds nobody to a site. If they are not, nothing \
is sent, and the error gives their login name: add them to a SharePoint group \
with 'spo group member add'.

A login that stands for everybody, such as \"Everyone\" or \"Everyone except \
external users\", is felt by everybody. Then you type the address of the target \
to approve it, and --yes works only together with --expect-digest and the \
digest of the plan.

A SharePoint group that such a login is in counts the same. The members of a \
group that gains or loses a role are read for the plan. If they cannot be read, \
it is not known whether such a login is among them, and the stronger approval \
is asked all the same.";

pub const REVOKE_ABOUT: &str = "\
Take one role on a site, library, folder, file or list away from one person or \
SharePoint group. Only what was given to them directly there can be taken away. \
They keep the access that they have in any other way, such as through a group. \
Rows, files and folders below with permissions of their own are not changed: \
find them with 'spo access broken'.

The target must have permissions of its own. Use 'spo link revoke' for a \
sharing link.

An address after --person has to be the one that they sign in with. For a \
guest, give the login name that 'spo access show' shows.

A login that stands for everybody, such as \"Everyone\" or \"Everyone except \
external users\", is felt by everybody. Then you type the address of the target \
to approve it, and --yes works only together with --expect-digest and the \
digest of the plan.

A SharePoint group that such a login is in counts the same. The members of a \
group that gains or loses a role are read for the plan. If they cannot be read, \
it is not known whether such a login is among them, and the stronger approval \
is asked all the same.";

pub const BREAK_ABOUT: &str = "\
Give a library, list, folder or file permissions of its own. They start as a \
copy of those that it follows now, so nobody gains or loses access. Later \
changes to the permissions above no longer reach it.

What is inside it and has permissions of its own already keeps them.";

pub const RESTORE_ABOUT: &str = "\
Make a library, list, folder or file follow the permissions of what holds it \
again. The permissions of its own are lost, and sharing links that depend on \
them can stop working. The plan lists who gains and who loses access. No \
command puts the old permissions back, so keep the plan.

What is inside it and has permissions of its own keeps them.

If a login that stands for everybody, such as \"Everyone\" or \"Everyone except \
external users\", gains or loses a role by it, you type the address of the \
target to approve it, and --yes works only together with --expect-digest and \
the digest of the plan.

A SharePoint group that such a login is in counts the same. The members of a \
group that gains or loses a role are read for the plan. If they cannot be read, \
it is not known whether such a login is among them, and the stronger approval \
is asked all the same.";

#[derive(Debug, Clone, Args)]
#[group(id = "who", required = true, multiple = false)]
pub struct WhoArgs {
    #[arg(
        long,
        value_name = "PERSON",
        help = "Their address, or a login name as 'spo access show' shows it"
    )]
    person: Option<String>,
    #[arg(
        long,
        value_name = "GROUP",
        help = "Name of a SharePoint group of the site, or its id"
    )]
    group: Option<String>,
}

#[derive(Debug, Clone, Args)]
pub struct GrantArgs {
    #[command(flatten)]
    target: TargetArgs,
    #[command(flatten)]
    who: WhoArgs,
    #[arg(
        long,
        value_name = "ROLE",
        help = "Name of the role in the language of the site, such as Read, or its id"
    )]
    role: String,
}

#[derive(Debug, Clone, Args)]
pub struct RevokeArgs {
    #[command(flatten)]
    target: TargetArgs,
    #[command(flatten)]
    who: WhoArgs,
    #[arg(
        long,
        value_name = "ROLE",
        help = "Name or id of the role to take away; needed when they have several"
    )]
    role: Option<String>,
}

#[derive(Debug, Clone, Args)]
pub struct InheritanceArgs {
    #[command(flatten)]
    target: TargetArgs,
}

enum Principal {
    Person(Who),
    Group(GroupRef),
}

impl WhoArgs {
    fn check(&self) -> Result<Principal> {
        match (&self.person, &self.group) {
            (Some(person), None) => Who::parse(person).map(Principal::Person),
            (None, Some(group)) => GroupRef::parse(group).map(Principal::Group),
            _ => Err(SpoError::message("give one of --person and --group")),
        }
    }
}

enum Change {
    Grant(Principal, String),
    Revoke(Principal, Option<String>),
    Break,
    Restore,
}

pub struct Ready {
    target: Target,
    change: Change,
}

fn role_text(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(SpoError::message("--role is empty; give a name or an id"));
    }
    Ok(text.to_owned())
}

impl GrantArgs {
    pub fn check(self) -> Result<Ready> {
        Ok(Ready {
            target: self.target.check()?,
            change: Change::Grant(self.who.check()?, role_text(&self.role)?),
        })
    }
}

impl RevokeArgs {
    pub fn check(self) -> Result<Ready> {
        Ok(Ready {
            target: self.target.check()?,
            change: Change::Revoke(
                self.who.check()?,
                self.role.as_deref().map(role_text).transpose()?,
            ),
        })
    }
}

impl InheritanceArgs {
    pub fn check(self, restore: bool) -> Result<Ready> {
        Ok(Ready {
            target: self.target.check()?,
            change: if restore {
                Change::Restore
            } else {
                Change::Break
            },
        })
    }
}

/// Something, and who was given what on it. All of it, or an error.
struct Found {
    place: Place,
    web: Place,
    on: Securable,
    /// Another thing at the same path has another.
    id: Uuid,
    own: bool,
    given: Vec<Assignment>,
    /// The list of them ended, and nothing gave a total to compare.
    no_total: bool,
    /// The list came whole, with a total that agrees with it.
    has_total: bool,
}

/// An assignment that leaves nothing open: a write is decided by it.
pub(super) fn whole(item: &Value) -> Option<Assignment> {
    let filled = |text: &Option<String>| text.as_ref().is_some_and(|text| !text.trim().is_empty());
    let one = Assignment::read(item)?;
    let same = item.get("PrincipalId").and_then(Value::as_u64) == one.member.id.map(u64::from);
    // The name of a SharePoint group tells whether it stands for a link.
    let named = one.member.principal_type != Some(8) || filled(&one.member.title);
    let roles = item.get("RoleDefinitionBindings")?.as_array()?;
    (same && named && filled(&one.member.login) && roles.iter().all(is_clear)).then_some(one)
}

/// Whether a role has its id, its name and its kind.
fn is_clear(role: &Value) -> bool {
    role.get("Id").is_some_and(Value::is_i64)
        && role.get("RoleTypeKind").is_some_and(Value::is_i64)
        && role
            .get("Name")
            .and_then(Value::as_str)
            .is_some_and(|name| !name.trim().is_empty())
}

fn member_state(member: &Member) -> Value {
    json!([member.id, member.login, member.title, member.principal_type])
}

/// A principal and a role, by id.
type Pair = (u32, i64);

impl Found {
    async fn read(env: &mut Env, session: &Session, place: Place) -> Result<Self> {
        let (web, on, _) = permissions(env, session, &place).await?;
        Self::read_as(env, session, place, web, on).await
    }

    async fn read_as(
        env: &mut Env,
        session: &Session,
        place: Place,
        web: Place,
        on: Securable,
    ) -> Result<Self> {
        let transport = &session.transport;
        let (id, own) = rest::identity(transport, &web, on, &place.path, &mut env.stderr).await?;
        let listing = rest::assignments(transport, &web, on, &place.path, &mut env.stderr).await?;
        let no_total = listing.no_total();
        let has_total = listing.has_total();
        if let Some(reason) = listing.stopped {
            return Err(SpoError::message(format!(
                "the permissions could not all be read: {reason}"
            )));
        }
        let mut ids = HashSet::new();
        let mut logins = HashSet::new();
        let mut known: HashMap<Option<i64>, Role> = HashMap::new();
        let given: Option<Vec<Assignment>> = listing
            .items
            .iter()
            .map(|item| {
                let one = whole(item)?;
                let login = one.member.login.as_ref()?.to_lowercase();
                // A role is the same one wherever it is given, and given once.
                let mut held = HashSet::new();
                let clear = one.roles.iter().all(|role| {
                    held.insert(role.id)
                        && known.entry(role.id).or_insert_with(|| role.clone()) == role
                });
                (clear && ids.insert(one.member.id) && logins.insert(login)).then_some(one)
            })
            .collect();
        let given = given.ok_or_else(|| {
            SpoError::message("SharePoint did not say clearly who was given what")
        })?;
        Ok(Self {
            place,
            web,
            on,
            id,
            own,
            given,
            no_total,
            has_total,
        })
    }

    /// What `principal` was given here, asked for alone, says about `role`.
    /// With none of their roles left there is nothing to send, and only a
    /// 404 says so. With others left, the answer has them and not this one.
    async fn asked_alone(
        &self,
        env: &mut Env,
        session: &Session,
        principal: u32,
        role: i64,
    ) -> Asked {
        let transport = &session.transport;
        let path = &self.place.path;
        let alone = rest::assignment_of(
            transport,
            &self.web,
            self.on,
            path,
            principal,
            &mut env.stderr,
        )
        .await;
        let value = match alone {
            Ok(value) => value,
            Err(error) => return Asked::refused(&error, GoneCode::NothingGiven),
        };
        // An answer whose principal and member disagree is not about this
        // principal. One that is has the role or not: a part of it is enough
        // to show that the role is there, and only all of it, read as an
        // entry of the list is, shows that it is not.
        let about = |key: &Value| key.as_u64() == Some(u64::from(principal));
        let theirs = about(&value["PrincipalId"]) && about(&value["Member"]["Id"]);
        let has = |bindings: &Value| {
            bindings
                .as_array()
                .is_some_and(|all| all.iter().any(|one| one["Id"].as_i64() == Some(role)))
        };
        // A role that came twice may stand where another should be, as in
        // the list.
        let nothing_open = !crate::http::cut_inside(&value)
            && whole(&value).is_some_and(|one| {
                let mut held = HashSet::new();
                one.roles.iter().all(|role| held.insert(role.id))
            });
        match theirs {
            true if has(&value["RoleDefinitionBindings"]) => Asked::There,
            true if nothing_open => Asked::Without,
            _ => Asked::unclear(
                "SharePoint's answer was not plainly what that one person or group was given",
            ),
        }
    }

    async fn again(&self, env: &mut Env, session: &Session) -> Result<Self> {
        let (place, web) = (self.place.clone(), self.web.clone());
        Self::read_as(env, session, place, web, self.on).await
    }

    /// Without Limited Access, which SharePoint adds and removes by itself.
    fn pairs(&self) -> BTreeSet<Pair> {
        self.given
            .iter()
            .flat_map(|one| {
                let who = one.member.id;
                roles(one).filter_map(move |role| Some((who?, role.id?)))
            })
            .collect()
    }

    /// All that an approval is about.
    fn state(&self) -> Value {
        let mut given: Vec<Value> = self
            .given
            .iter()
            .filter(|one| roles(one).next().is_some())
            .map(|one| {
                let mut roles: Vec<_> = roles(one).map(|role| (role.id, &role.name)).collect();
                roles.sort_unstable();
                json!([member_state(&one.member), roles])
            })
            .collect();
        // SharePoint promises no order.
        given.sort_by_cached_key(Value::to_string);
        // Whether a total stood behind the list is a part of what was
        // approved: a plan made from a counted list says more than one from
        // a list that only ended.
        json!([self.id.to_string(), self.own, given, self.no_total])
    }

    /// Those of its pairs that `other` lacks, for a person to read.
    fn beyond(&self, other: &BTreeSet<Pair>) -> Vec<(&Member, Vec<&str>)> {
        self.given
            .iter()
            .filter_map(|one| {
                let names: Vec<&str> = roles(one)
                    .filter(|role| {
                        !matches!((one.member.id, role.id), (Some(who), Some(id))
                            if other.contains(&(who, id)))
                    })
                    .map(|role| role.name.as_str())
                    .collect();
                (!names.is_empty()).then_some((&one.member, names))
            })
            .collect()
    }

    fn to_json(&self, address: &str) -> Value {
        json!({
            "webUrl": address,
            "type": kind_at(self.on, &self.place),
            "ownPermissions": self.own,
            "given": self
                .given
                .iter()
                .map(|one| {
                    let mut who = one.member.to_json();
                    who["roles"] = roles(one).map(|role| role.name.as_str()).collect();
                    who
                })
                .collect::<Vec<_>>(),
        })
    }
}

fn roles(one: &Assignment) -> impl Iterator<Item = &Role> {
    one.roles.iter().filter(|role| !role.limited)
}

/// The one role that `wanted` names, by id or by name in any letter case.
fn pick_role<'a>(roles: &[&'a Role], wanted: &str) -> Result<Option<&'a Role>> {
    let by_id = roles
        .iter()
        .find(|role| role.id.is_some_and(|id| id.to_string() == wanted));
    if let Some(role) = by_id {
        return Ok(Some(role));
    }
    let mut named = roles
        .iter()
        .filter(|role| role.name.to_lowercase() == wanted.to_lowercase());
    match (named.next(), named.next()) {
        (_, Some(_)) => refuse("several roles have that name. Give the id of the role"),
        (one, None) => Ok(one.copied()),
    }
}

fn listed(roles: &[&Role]) -> String {
    let names: Vec<String> = roles
        .iter()
        .map(|role| format!("{} ({})", sanitize(&role.name), cell(&role.id)))
        .collect();
    names.join(", ")
}

/// Whom to give access to. Nobody is added to the site's users for this:
/// that would be a second change.
async fn principal(
    env: &mut Env,
    session: &Session,
    web: &Place,
    who: &Principal,
) -> Result<(Member, Option<String>)> {
    let mut way = None;
    let member = match who {
        Principal::Group(wanted) => {
            let (group, id) = find(env, session, web, wanted).await?;
            Member {
                id: Some(id),
                login: group.title.clone(),
                title: group.title,
                principal_type: Some(8),
                ..Member::default()
            }
        }
        Principal::Person(who) => {
            let person = known(env, session, web, who).await?;
            way = Some(person.how);
            person.member
        }
    };
    if member
        .title
        .as_ref()
        .is_none_or(|title| title.trim().is_empty())
    {
        return refuse("SharePoint did not give the name of the person or group");
    }
    Ok((member, way))
}

/// Whom a grant names, and the role with the rights that it holds now.
async fn recipient(
    env: &mut Env,
    session: &Session,
    web: &Place,
    who: &Principal,
    wanted: &str,
) -> Result<(Member, Role, Value, Option<String>)> {
    let all = rest::roles(&session.transport, web, &mut env.stderr).await?;
    if let Some(reason) = all.stopped {
        return refuse(&format!("the roles could not all be read: {reason}"));
    }
    // Each with its rights, and each id once.
    let mut rights = HashMap::new();
    let roles: Option<Vec<Role>> = all
        .items
        .iter()
        .map(|item| {
            let role = Role::read(item).filter(|_| is_clear(item))?;
            let mask = PermissionMask::from_value(item.get("BasePermissions")?)?;
            let new = rights.insert(role.id, mask).is_none();
            new.then_some(role)
        })
        .collect();
    let Some(roles) = roles else {
        return refuse("SharePoint did not say clearly which roles there are");
    };
    let open: Vec<&Role> = roles.iter().filter(|role| !role.limited).collect();
    let Some(role) = pick_role(&open, wanted)? else {
        return refuse(&format!(
            "the site has no such role that can be given. It has: {}",
            listed(&open)
        ));
    };
    let rights = rights.get(&role.id).map(|mask| [mask.high(), mask.low()]);
    let (member, way) = principal(env, session, web, who).await?;
    // How the person was found is part of what an approval is about.
    let basis = json!([member_state(&member), role.id, role.name, rights, way]);
    Ok((member, role.clone(), basis, way))
}

/// What was given to `who` directly.
fn holder<'a>(found: &'a Found, who: &Principal) -> Option<&'a Assignment> {
    found.given.iter().find(|one| match who {
        Principal::Person(who) => one.member.principal_type != Some(8) && who.is(&one.member),
        Principal::Group(GroupRef::Id(id)) => {
            one.member.principal_type == Some(8) && one.member.id == Some(*id)
        }
        Principal::Group(GroupRef::Name(name)) => {
            one.member.principal_type == Some(8)
                && one
                    .member
                    .title
                    .as_ref()
                    .is_some_and(|title| title.trim().to_lowercase() == name.to_lowercase())
        }
    })
}

fn no_link(member: &Member) -> Result<()> {
    if is_link(member) {
        return refuse(
            "that group stands for a sharing link. Use 'spo link create' and 'spo link revoke' \
             for links",
        );
    }
    Ok(())
}

/// What the request should bring about: whether the target has permissions of
/// its own, and who then has which role.
struct Goal {
    own: bool,
    pairs: BTreeSet<Pair>,
    /// Whom a role is given to, as the plan showed them: the number that is
    /// sent, the login name and the kind.
    whom: Option<Member>,
}

/// Whether what is given on the target says that the number, the login name
/// or the kind of whom a plan names is somebody else's. Limited Access is
/// looked at like any other role: it is given to a principal too.
fn another(found: &Found, whom: &Member) -> Option<String> {
    says_otherwise(whom, found.given.iter().map(|one| &one.member), "there")
}

impl Goal {
    /// `None` when it is so, or else what is the case.
    fn missed(&self, found: &Found) -> Option<String> {
        if found.own != self.own {
            return Some(
                if found.own {
                    "the target has permissions of its own"
                } else {
                    "the target has no permissions of its own"
                }
                .to_owned(),
            );
        }
        // The role is theirs only if the number is still theirs.
        if let Some(why) = self.whom.as_ref().and_then(|whom| another(found, whom)) {
            return Some(why);
        }
        let pairs = found.pairs();
        if pairs == self.pairs {
            None
        } else if self.pairs.is_subset(&pairs) {
            Some("more roles are given there than the plan says".to_owned())
        } else if self.pairs.is_superset(&pairs) {
            Some("fewer roles are given there than the plan says".to_owned())
        } else {
            Some("other roles are given there than the plan says".to_owned())
        }
    }
}

/// What a plan says, and the request.
struct Draft {
    command: &'static str,
    change: SecurityChange,
    goal: Goal,
    /// Whom and what a grant names, as the site has them.
    basis: Value,
    /// How the person of a grant was found.
    way: Option<String>,
    effects: Vec<String>,
    warnings: Vec<String>,
    /// Whether a role is given to, or taken from, a login that stands for
    /// everybody. Then everybody can feel the change, and `--yes` alone does
    /// not approve it.
    everyone: bool,
    /// The SharePoint groups that gain or lose a role, and what was read
    /// about who is in each. An approval covers it, and it is read again
    /// before the request.
    groups: Vec<(Member, Inside)>,
}

/// What `--yes` alone does not approve, as the plan says it.
pub const FOR_EVERYBODY: &str = "this changes what everybody whom that login stands for can open, \
so --yes needs --expect-digest with the digest of this plan";

/// Warns of a login that stands for everybody, and says whether it is one.
fn warn_of(warnings: &mut Vec<String>, member: &Member) -> bool {
    let claim = access::EveryoneClaim::of_member(member);
    if let Some(claim) = claim {
        let whom = claim.describe(&access::ClaimSettings::NOT_READ);
        warnings.push(format!("this login stands for {whom}"));
        if !warnings.iter().any(|known| known == FOR_EVERYBODY) {
            warnings.push(FOR_EVERYBODY.to_owned());
        }
    }
    let hidden = hidden_characters(&named(member));
    if !hidden.is_empty() {
        warnings.push(format!(
            "the name holds characters that cannot be seen here: {}",
            hidden.join(", ")
        ));
    }
    claim.is_some()
}

/// What was read about who is in a SharePoint group that gains or loses a
/// role. A login that stands for everybody in it makes the change
/// everybody's, as if the login had been named. A group that could not be
/// read whole is not a group without such a login (rule 8).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Inside {
    /// The claims among the members that were listed, which may be none,
    /// and whether the list came without a total to compare.
    Claims(Vec<access::EveryoneClaim>, bool),
    /// A word for why it is not known, which is the same in every language,
    /// and what a person is told.
    NotKnown(&'static str, String),
}

/// One for each of `groups` that is a SharePoint group, in their order. Every
/// group is read, with one request: the group of a sharing link too, because
/// only its title tells it from another, and anybody can choose a title.
async fn inside(
    env: &mut Env,
    session: &Session,
    web: &Place,
    groups: &[Member],
) -> Vec<(Member, Inside)> {
    let mut all = Vec::new();
    for group in groups {
        if group.principal_type != Some(8) {
            continue;
        }
        let Some(id) = group.id else {
            let why = "SharePoint gave no id for the group".to_owned();
            all.push((group.clone(), Inside::NotKnown("no id", why)));
            continue;
        };
        let read = rest::members(&session.transport, web, id, &mut env.stderr).await;
        let found = match read {
            // Why it failed is said, and is no part of what is approved:
            // the text of an error is the tenant's, and differs each time.
            Err(error) => Inside::NotKnown("not read", error.to_string()),
            Ok(listing) => match super::group_write::whole(&listing) {
                Err(why) => Inside::NotKnown(why.word(), why.text()),
                // A claim is known by its kind and by its login name as it
                // is written. Without a kind, or with spaces around the
                // login name, a member is not plainly anybody.
                Ok(members) if members.iter().any(|one| one.principal_type.is_none()) => {
                    let why = "SharePoint did not say what kind one of the members is";
                    Inside::NotKnown("no kind", why.to_owned())
                }
                Ok(members)
                    if members.iter().any(|one| {
                        one.login
                            .as_deref()
                            .is_some_and(|login| login != login.trim())
                    }) =>
                {
                    let why = "the login name of one of the members has spaces around it";
                    Inside::NotKnown("spaces", why.to_owned())
                }
                Ok(members) => {
                    let mut claims: Vec<_> = members
                        .iter()
                        .filter_map(access::EveryoneClaim::of_member)
                        .collect();
                    claims.sort_by_key(|claim| claim.name());
                    claims.dedup();
                    Inside::Claims(claims, listing.no_total())
                }
            },
        };
        all.push((group.clone(), found));
    }
    all
}

/// What an approval covers of it: for each group its id, and the claims in
/// it or the word for why they are not known.
fn inside_state(all: &[(Member, Inside)]) -> Value {
    // By id: SharePoint promises no order for what it lists.
    let mut all: Vec<&(Member, Inside)> = all.iter().collect();
    all.sort_by_key(|(group, _)| group.id);
    all.into_iter()
        .map(|(group, found)| match found {
            Inside::Claims(claims, no_total) => {
                let names: Vec<&str> = claims.iter().map(|claim| claim.name()).collect();
                json!({"group": group.id, "claims": names, "noTotal": no_total})
            }
            Inside::NotKnown(word, _) => json!({"group": group.id, "notKnown": word}),
        })
        .collect()
}

/// Says in the plan what was found in the groups, and whether the change is
/// one that everybody can feel.
fn warn_of_inside(warnings: &mut Vec<String>, all: &[(Member, Inside)]) -> bool {
    let mut said = Vec::new();
    for (group, found) in all {
        let name = named(group);
        match found {
            Inside::Claims(claims, _) => said.extend(claims.iter().map(|claim| {
                format!(
                    "the group {name} holds a login that stands for {}",
                    claim.describe(&access::ClaimSettings::NOT_READ)
                )
            })),
            Inside::NotKnown(_, why) => said.push(format!(
                "who is in the group {name} could not be read ({why}), so it is not known \
                 whether a login that stands for everybody is in it. This is taken as a change \
                 that everybody can feel"
            )),
        }
    }
    if said.is_empty() {
        return false;
    }
    warnings.extend(said);
    warnings.push(FOR_EVERYBODY_IN_GROUP.to_owned());
    true
}

/// What `--yes` alone does not approve when it is a group that holds the login.
const FOR_EVERYBODY_IN_GROUP: &str = "this changes what everybody whom such a login stands for \
can open, or may do so, and so --yes needs --expect-digest with the digest of this plan";

impl Ready {
    async fn draft(
        &self,
        env: &mut Env,
        session: &Session,
        found: &Found,
        above: Option<&Found>,
        what: &str,
    ) -> Result<Draft> {
        let own_login = |member: &Member| {
            member
                .login
                .as_ref()
                .is_some_and(|login| login.to_lowercase().ends_with(&own_ending(session)))
        };
        let below = "It counts for everything below that follows the permissions of the target";
        let mut warnings = Vec::new();
        let mut everyone = false;
        // The SharePoint groups that gain or lose a role, and who is in them.
        let mut groups = Vec::new();
        Ok(match &self.change {
            Change::Grant(who, wanted) => {
                let (member, role, basis, way) =
                    recipient(env, session, &found.web, who, wanted).await?;
                no_link(&member)?;
                // The id is what is sent, so it has to mean one role.
                let mut there = found.given.iter().flat_map(|one| &one.roles);
                if there.any(|other| other.id == role.id && *other != role) {
                    return refuse(
                        "SharePoint gives the role another name there than in the site's list of \
                         roles",
                    );
                }
                let (Some(id), Some(role_id)) = (member.id, role.id) else {
                    return refuse("SharePoint did not give the id of the person or role");
                };
                if member.login.is_none() {
                    return refuse("SharePoint did not give the login name of the person");
                }
                // What is given there already is read with the member that
                // it is given to. If that number is somebody else's there,
                // it is not known whom the role would go to.
                if let Some(why) = another(found, &member) {
                    return refuse(&format!(
                        "{why}, which is what the site gave for {}; it is not plain whom that \
                         number stands for",
                        sanitize(&named(&member))
                    ));
                }
                if found.pairs().contains(&(id, role_id)) {
                    return Err(SpoError::AlreadyExists(format!(
                        "nothing was sent, because {} has the role {} there already",
                        sanitize(&named(&member)),
                        sanitize(&role.name)
                    )));
                }
                let mut effects = vec![
                    format!("Gives {} the role {} on {what}", named(&member), role.name),
                    below.to_owned(),
                ];
                // What was not said is not a group, and not a person either.
                match member.principal_type {
                    Some(1) => {}
                    Some(_) => effects.push(
                        "This is a group: everybody in it gains the access, now and later"
                            .to_owned(),
                    ),
                    None => effects.push(
                        "SharePoint did not say whether this is a person or a group. If it is a \
                         group, everybody in it gains the access, now and later"
                            .to_owned(),
                    ),
                }
                effects.extend(guest_line(
                    member.login.as_deref().unwrap_or_default(),
                    way.as_deref(),
                ));
                effects.push("To undo it, use 'spo access revoke'".to_owned());
                everyone |= warn_of(&mut warnings, &member);
                groups = inside(env, session, &found.web, std::slice::from_ref(&member)).await;
                everyone |= warn_of_inside(&mut warnings, &groups);
                Draft {
                    command: GRANT.command,
                    change: SecurityChange::Grant {
                        principal: id,
                        role: role_id,
                    },
                    goal: {
                        let mut pairs = found.pairs();
                        pairs.insert((id, role_id));
                        Goal {
                            own: true,
                            pairs,
                            whom: Some(member.clone()),
                        }
                    },
                    basis,
                    way,
                    effects,
                    warnings,
                    everyone,
                    groups,
                }
            }
            Change::Revoke(who, wanted) => {
                let Some(one) = holder(found, who) else {
                    return refuse(
                        "they were given nothing there directly. They may have access in another \
                         way: 'spo access show' tells",
                    );
                };
                no_link(&one.member)?;
                let held: Vec<&Role> = roles(one).collect();
                let role = match (wanted, held.as_slice()) {
                    (Some(wanted), _) => pick_role(&held, wanted)?,
                    (None, [only]) => Some(*only),
                    (None, _) => None,
                };
                let Some(role) = role else {
                    return refuse(&if held.is_empty() {
                        "they have only Limited Access there, which SharePoint manages by itself"
                            .to_owned()
                    } else {
                        format!(
                            "--role has to name one of the roles that they have there: {}",
                            listed(&held)
                        )
                    });
                };
                let (Some(id), Some(role_id)) = (one.member.id, role.id) else {
                    return refuse("SharePoint did not give the id of the person or role");
                };
                let mut effects = vec![
                    format!(
                        "Takes the role {} on {what} from {}",
                        role.name,
                        named(&one.member)
                    ),
                    below.to_owned(),
                ];
                // What is given there is read with its kind, or not at all.
                if one.member.principal_type != Some(1) {
                    effects.push(
                        "This is a group: everybody in it loses the access that they have only \
                         through it"
                            .to_owned(),
                    );
                }
                if one.member.principal_type == Some(1) {
                    let left: Vec<Assignment> = found
                        .given
                        .iter()
                        .cloned()
                        .map(|mut other| {
                            if other.member.id == one.member.id {
                                other.roles.retain(|held| held.id != role.id);
                            }
                            other
                        })
                        .collect();
                    let loser = Loser {
                        name: named(&one.member),
                        login: one.member.login.clone(),
                        id: one.member.id,
                        directory_id: None,
                        is_many: false,
                    };
                    effects
                        .extend(other_ways::lines(env, session, &found.web, &left, &[loser]).await);
                }
                effects.push("To undo it, use 'spo access grant'".to_owned());
                everyone |= warn_of(&mut warnings, &one.member);
                groups = inside(env, session, &found.web, std::slice::from_ref(&one.member)).await;
                everyone |= warn_of_inside(&mut warnings, &groups);
                if own_login(&one.member) {
                    warnings.push("this is the account that you are signed in with".to_owned());
                }
                if found.on != Securable::File {
                    warnings.push(format!(
                        "what is below and has permissions of its own does not change: whoever was \
                         given access there keeps it. That was not looked at. 'spo access broken \
                         {}' finds such folders, files and rows, but not in hidden lists or subsites",
                        found.web.address(session.hosts()?)
                    ));
                }
                Draft {
                    command: REVOKE.command,
                    change: SecurityChange::Revoke {
                        principal: id,
                        role: role_id,
                    },
                    goal: {
                        let mut pairs = found.pairs();
                        pairs.remove(&(id, role_id));
                        Goal {
                            own: true,
                            pairs,
                            whom: None,
                        }
                    },
                    basis: Value::Null,
                    way: None,
                    effects,
                    warnings,
                    everyone,
                    groups,
                }
            }
            Change::Break => Draft {
                command: BREAK.command,
                change: SecurityChange::Break,
                goal: Goal {
                    own: true,
                    pairs: found.pairs(),
                    whom: None,
                },
                basis: Value::Null,
                way: None,
                effects: vec![
                    format!("Gives {what} permissions of its own, a copy of those it follows now"),
                    "Nobody gains or loses access now".to_owned(),
                    "Later changes to the permissions above no longer reach it".to_owned(),
                    "To undo it, use 'spo access restore-inheritance'".to_owned(),
                ],
                warnings,
                everyone,
                groups,
            },
            Change::Restore => {
                let Some(above) = above else {
                    return refuse("what holds the target could not be read");
                };
                let holder = format!(
                    "the {} {}",
                    kind_name(above.on),
                    above.place.address(session.hosts()?)
                );
                let mut effects = vec![
                    format!("Makes {what} follow the permissions of {holder}. Its own are lost"),
                    below.to_owned(),
                ];
                // Every permission of its own goes, listed or not. Without a
                // total, "nobody" is only nobody among those listed.
                let no_total = found.no_total || above.no_total;
                let nobody = if no_total {
                    "Nobody who was listed"
                } else {
                    "Nobody"
                };
                let mut say = |verb: &str, changes: Vec<(&Member, Vec<&str>)>| {
                    if changes.is_empty() {
                        effects.push(format!("{nobody} {verb} a role there"));
                    }
                    for (member, names) in changes {
                        effects.push(format!("{} {verb}: {}", named(member), names.join(", ")));
                        everyone |= warn_of(&mut warnings, member);
                        if verb == "loses" && own_login(member) {
                            warnings
                                .push("you lose what was given to you there directly".to_owned());
                        }
                        if verb == "loses" && is_link(member) {
                            warnings.push("a sharing link can stop working".to_owned());
                        }
                    }
                };
                let (loses, gains) = (found.beyond(&above.pairs()), above.beyond(&found.pairs()));
                let mut changed: Vec<Member> = Vec::new();
                for (member, _) in loses.iter().chain(&gains) {
                    if !changed.iter().any(|known| known.id == member.id) {
                        changed.push((*member).clone());
                    }
                }
                say("loses", loses);
                say("gains", gains);
                groups = inside(env, session, &found.web, &changed).await;
                everyone |= warn_of_inside(&mut warnings, &groups);
                // The plan is the only record of what is lost, so it does
                // not pass for more than SharePoint is known to have sent.
                if no_total {
                    warnings.push(
                        "who loses and who gains is what SharePoint listed, to the end of its \
                         lists. It gives no total to compare, so whether that is everybody is \
                         not known. A permission that it did not list is lost as well"
                            .to_owned(),
                    );
                }
                effects.push(
                    "No command puts the old permissions back. Keep this plan, which lists them"
                        .to_owned(),
                );
                Draft {
                    command: RESTORE.command,
                    change: SecurityChange::Restore,
                    goal: Goal {
                        own: false,
                        pairs: above.pairs(),
                        whom: None,
                    },
                    basis: Value::Null,
                    way: None,
                    effects,
                    warnings,
                    everyone,
                    groups,
                }
            }
        })
    }

    /// Whether the target is in the state that the change starts from.
    fn fits(&self, found: &Found) -> Result<()> {
        match (&self.change, found.own) {
            (Change::Grant(..) | Change::Revoke(..), false) => refuse(
                "the target has no permissions of its own: it follows those of what holds it. \
                 'spo access show' tells where they are defined. Change them there, or use 'spo \
                 access break-inheritance' first",
            ),
            (Change::Break | Change::Restore, _) if found.on == Securable::Web => refuse(
                "this command is for a library, list, folder or file, and the target is a site",
            ),
            (Change::Break, true) => refuse("the target has permissions of its own already"),
            (Change::Restore, false) => {
                refuse("the target follows the permissions of what holds it already")
            }
            _ => Ok(()),
        }
    }

    pub async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
        approval: &Approval,
    ) -> Result<Outcome> {
        let unsent = |error: SpoError| error.context("nothing was sent");
        let place = super::file::place(env, session, &self.target).await?;
        let found = Found::read(env, session, place).await.map_err(unsent)?;
        self.fits(&found)?;
        // Who gains access is only known from what the target will follow.
        let above = match (&self.change, found.on) {
            (Change::Restore, Securable::List) => {
                let web = found.web.clone();
                let read = Found::read_as(env, session, web.clone(), web, Securable::Web).await;
                Some(read)
            }
            (Change::Restore, _) => {
                let parent = Place {
                    resource: found.place.resource,
                    path: found.place.path.parent(),
                };
                Some(Found::read(env, session, parent).await)
            }
            _ => None,
        };
        let above = above.transpose().map_err(|error| {
            error.context("nothing was sent, because what holds the target could not be read")
        })?;
        let address = found.place.address(session.hosts()?);
        let what = format!("the {} {address}", kind_at(found.on, &found.place));
        let draft = self
            .draft(env, session, &found, above.as_ref(), &what)
            .await?;
        // Who is in a group that gains or loses a role decides how the change
        // is approved, so it is part of what is approved.
        let states = |found: &Found, above: Option<&Found>, basis: &Value, inside: &Value| {
            stand_in(&json!([
                found.state(),
                above.map(Found::state),
                basis,
                inside
            ]))
        };
        let changed: Vec<Member> = draft
            .groups
            .iter()
            .map(|(group, _)| group.clone())
            .collect();
        let version = states(
            &found,
            above.as_ref(),
            &draft.basis,
            &inside_state(&draft.groups),
        );
        let mut preflight = vec![format!(
            "the target {}",
            if found.own {
                "has permissions of its own"
            } else {
                "follows the permissions of what holds it"
            }
        )];
        preflight.extend(
            found
                .beyond(&BTreeSet::new())
                .into_iter()
                .map(|(member, names)| {
                    format!("before: {} has {}", named(member), names.join(", "))
                }),
        );
        preflight.extend(draft.way.clone());
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: draft.command,
                route: WriteRoute::ChangeSecurity {
                    web: found.web.clone(),
                    on: found.on,
                    path: found.place.path.clone(),
                    change: draft.change,
                },
                body: Value::Null,
                if_match: None,
                // Permissions have no version. What was read stands in.
                version: Some(version.clone()),
                content: None,
                effects: draft.effects,
                warnings: draft.warnings,
                preflight,
            },
        )?;
        // A role of a login that stands for everybody: a person types the
        // address of the target, and --yes needs the digest.
        let plan = match draft.everyone {
            true => plan.affects_everyone(&address),
            false => plan,
        };
        let look = async |env: &mut Env| {
            let mut torn = None;
            let read = async {
                let now = found.again(env, session).await?;
                let above = match &above {
                    Some(above) => Some(above.again(env, session).await?),
                    None => None,
                };
                let basis = match &self.change {
                    Change::Grant(who, wanted) => {
                        let (whom, _, basis, _) =
                            recipient(env, session, &now.web, who, wanted).await?;
                        // All that is given there now, Limited Access too,
                        // which is no part of what an approval is about.
                        torn = another(&now, &whom);
                        basis
                    }
                    _ => Value::Null,
                };
                // The same groups: if others gain or lose a role now, the
                // permissions differ, and that is found first.
                let groups = inside(env, session, &now.web, &changed).await;
                Ok(states(&now, above.as_ref(), &basis, &inside_state(&groups)))
            }
            .await
            .map_err(|error: SpoError| {
                error.context(
                    "nothing was sent, because the permissions could not all be read again",
                )
            })?;
            if let Some(why) = torn {
                return refuse(&format!(
                    "{why}; it is not plain whom that stands for. Run the command again"
                ));
            }
            if read == version {
                return Ok(());
            }
            refuse("the permissions have changed since the plan was made. Run the command again")
        };
        let sent = match safety::begin_after(env, options, session, approval, plan, look).await? {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let after = found.again(env, session).await;
        // A role that was taken away and is not in the list is asked for
        // with its principal alone: the list has no total, so it does not
        // show that the role is gone.
        let removal = match (draft.change, &after) {
            (SecurityChange::Revoke { principal, role }, Ok(now))
                if now.id == found.id && draft.goal.missed(now).is_none() =>
            {
                let asked = now.asked_alone(env, session, principal, role).await;
                let counted = now.has_total;
                let removal = Removal { asked, counted };
                let line = removal.told("what they were given there");
                session.transport.note(&mut env.stderr, &line);
                Some(removal)
            }
            _ => None,
        };
        let check = compare(
            &sent.answer,
            &after,
            found.id,
            &draft.goal,
            removal.as_ref(),
        );
        let fields = vec![
            ("Target", address.clone()),
            (
                "Permissions",
                match &after {
                    Ok(after) if after.own => "its own",
                    Ok(_) => "those of what holds it",
                    Err(_) => "unknown",
                }
                .to_owned(),
            ),
        ];
        let result = after.ok().map(|after| {
            let mut result = after.to_json(&address);
            if let Some(removal) = &removal {
                result["removal"] = removal.to_json();
            }
            result
        });
        safety::report(env, options, sent, &check, result, fields)
    }
}

/// What the permissions after the request say about it. `removal` is what
/// the question about the one principal showed, for a role that was taken
/// away and that the list no longer has.
fn compare(
    answer: &WriteAnswer,
    after: &Result<Found>,
    id: Uuid,
    goal: &Goal,
    removal: Option<&Removal>,
) -> Check {
    let sent = match answer {
        WriteAnswer::Accepted(_) => "SharePoint accepted the request".to_owned(),
        WriteAnswer::Unclear(reason) => format!("the request got no clear answer ({reason})"),
    };
    let accepted = matches!(answer, WriteAnswer::Accepted(_));
    let after = match after {
        Ok(after) => after,
        Err(error) => {
            return Check::Unverified(format!(
                "{sent}, but the permissions could not be read afterwards: {error}"
            ))
        }
    };
    if after.id != id {
        return Check::Unverified(format!("{sent}, but something else is at that path now"));
    }
    if let (None, Some(removal)) = (goal.missed(after), removal) {
        let words = RemovalWords {
            it: "what they were given there",
            list_lacks: "what SharePoint listed there no longer has the role for them",
            gone: "they do not have the role there",
            there: "they still have the role",
        };
        return removal.check(&sent, accepted, &words);
    }
    match (accepted, goal.missed(after)) {
        (true, None) => Check::Verified,
        (true, Some(why)) => Check::Different(format!("{sent}, but {why}")),
        (false, None) => Check::Unverified(format!(
            "{sent}. The permissions are as asked for now. This request may have done it, or \
             someone else"
        )),
        (false, Some(why)) => Check::Unverified(format!(
            "{sent}, and {why}. Look again before you repeat the command"
        )),
    }
}
