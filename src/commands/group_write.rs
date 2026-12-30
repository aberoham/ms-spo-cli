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
use crate::error::{CorrelationId, Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::access::{self, Assignment};
use crate::model::directory::{Claim, Part};
use crate::model::group::{Group, Member};
use crate::output::{hidden_characters, sanitize, OutputOptions};
use crate::path::{Place, Typed};
use crate::routes::{GroupRef, Securable, WriteRoute};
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

PERSON is an address or a login name. An address is looked up, and nothing \
is guessed: first among the people of the site, by the name that they sign \
in with and then by their email address, and then with SharePoint's own \
search for people. So a guest can be named by their own address. The plan \
shows the login name that was found and whose it is. If several people fit, \
or nobody, or what was found does not agree, nothing is sent. If the search \
cannot be asked, the address is taken as the name that somebody signs in \
with, as before, and the plan says so. A login name, as 'spo group members' \
shows it, is sent as typed; a security group needs one.

A login that stands for everybody, such as \"Everyone\" or \"Everyone except \
external users\", is felt by everybody. Then you type the address of the site \
to approve it, and --yes works only together with --expect-digest and the \
digest of the plan.",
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
address is not enough.

A login that stands for everybody, such as \"Everyone\" or \"Everyone except \
external users\", is felt by everybody. Then you type the address of the site \
to approve it, and --yes works only together with --expect-digest and the \
digest of the plan.",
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
        help = "Their address, or a login name as 'spo group members' shows it"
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
    /// The login name that was typed, or the one that a member of the
    /// directory has who signs in with the address that was typed.
    pub login: String,
    /// Whether an address was typed, which can be somebody's email instead.
    address: bool,
}

/// How it became known whom an address stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// A login name was typed, and is used as it is.
    Typed,
    SiteLogin,
    SiteEmail,
    Search,
    /// The search for people could not be asked, so the login name is made
    /// from the address, as it was before anybody was looked up.
    Derived,
}

/// Somebody as SharePoint knows them.
pub struct Person {
    /// With an id only if the site knows them.
    pub member: Member,
    pub way: Way,
    /// For the plan and for `--verbose`: how they were found, what was not
    /// said about them, and what could not be asked.
    pub how: String,
}

impl Person {
    /// All that an approval of them is about.
    pub fn state(&self) -> Value {
        let member = &self.member;
        json!([
            member.login,
            member.id,
            member.title,
            member.principal_type,
            self.how
        ])
    }
}

const TYPED: &str = "the login name is as typed; nobody was looked up by an address";
const NOT_SAID: &str = "; what kind of principal this is was not said";
const EMAIL_UNASKED: &str = "the site could not be asked by email";
/// In how somebody was found, when the search said so. The plan's line on a
/// guest goes by it as well as by the login name.
pub const SEARCH_GUEST: &str = "SharePoint's search for people calls them a guest";

/// Whether the search for people calls an entry a guest.
fn search_guest(value: &Value) -> bool {
    [
        value.get("EntityType"),
        value
            .get("EntityData")
            .and_then(|data| data.get("PrincipalType")),
    ]
    .into_iter()
    .flatten()
    .any(|one| {
        one.as_str()
            .is_some_and(|text| text.trim().eq_ignore_ascii_case("GUEST_USER"))
    })
}

/// What a plan says of a guest, or nothing: by the form of the login name, or
/// because the search for people said so when they were looked up.
pub fn guest_line(login: &str, how: Option<&str>) -> Option<String> {
    let start = "This is a guest: an account from outside the organisation, as";
    if is_guest(login) {
        Some(format!("{start} the form of its login name says"))
    } else if how.is_some_and(|how| how.contains(SEARCH_GUEST)) {
        Some(format!("{start} SharePoint's search for people says"))
    } else {
        None
    }
}

/// The start of the name in an older guest's login name, before their own
/// address (Observed on one tenant, in this escaped form).
const OLD_GUEST: [&str; 2] = ["urn%3aspo%3aguest#", "urn:spo:guest#"];

/// Whether a login name is that of a guest (Observed: it holds `#ext#`, or
/// for an older guest `urn:spo:guest#`).
pub fn is_guest(login: &str) -> bool {
    let login = login.to_lowercase();
    login.contains("#ext#") || OLD_GUEST.iter().any(|start| login.contains(start))
}

/// Several people or groups, for an error: each with its login name.
fn listed(found: &[Member]) -> String {
    let all: Vec<String> = found.iter().map(|one| sanitize(&named(one))).collect();
    all.join("; ")
}

/// What the search for people says about one principal. Every part may be
/// missing.
fn entry(value: &Value) -> Member {
    let text = |value: &Value, name: &str| {
        let text = value.get(name)?.as_str()?.trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    Member {
        login: text(value, "Key"),
        title: text(value, "DisplayText"),
        email: value.get("EntityData").and_then(|data| text(data, "Email")),
        ..Member::default()
    }
}

/// Whether a principal is said to be a user: `Ok(false)` when nothing is
/// said, and `Err` with what it is said to be instead.
type Kind = std::result::Result<bool, Other>;

/// What a principal is said to be that is no user.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Other {
    /// In plain words, to follow "is not a user but".
    plain: String,
    /// Where it was said and the word that was said, when the plain words
    /// are not just that: for `--verbose`.
    said: Option<String>,
}

/// What the site says somebody is.
fn site_kind(member: &Member) -> Kind {
    let plain = match member.principal_type {
        Some(1) => return Ok(true),
        None => return Ok(false),
        Some(2) => "a distribution list".to_owned(),
        Some(4) => "a security group".to_owned(),
        Some(8) => "a SharePoint group".to_owned(),
        Some(other) => format!("something that the site gives the principal type {other}"),
    };
    Err(Other { plain, said: None })
}

/// The word of SharePoint's search for people for a group or a role of the
/// directory. It gave this as `EntityType` for the address of a mail-enabled
/// security group, with no `PrincipalType` in `EntityData` (Observed, as a
/// person, on one tenant).
const FORMS_ROLE: &str = "FormsRole";

/// In plain words, what the search for people calls something that is no
/// user. `word` is what it said, and `login` the login name that it gave.
/// The login name of a group of the directory says which kind it is
/// (Community, as `Claim::read` has it), and so do the words that the search
/// has for a security group, a SharePoint group and a distribution list
/// (Community; none was seen). `FormsRole` alone says only "a group or role".
/// Any other word is given as it came.
/// The words of the search that spo knows. Only these are repeated.
const KNOWN_KINDS: [&str; 7] = [
    FORMS_ROLE,
    "UNVALIDATED_EMAIL_ADDRESS",
    "SecGroup",
    "SecurityGroup",
    "SPGroup",
    "SharePointGroup",
    "DistributionList",
];

fn plain_kind(word: &str, login: Option<&str>) -> String {
    let is = |names: &[&str]| names.iter().any(|name| word.eq_ignore_ascii_case(name));
    let known = match login.and_then(Claim::read) {
        Some(_) if login.is_some_and(Claim::is_security) => Some("a security group"),
        Some(Claim {
            part: Part::Owners, ..
        }) => Some("the owners of a Microsoft 365 group"),
        Some(_) => Some("a Microsoft 365 group"),
        None if is(&["SecGroup", "SecurityGroup"]) => Some("a security group"),
        None if is(&["SPGroup", "SharePointGroup"]) => Some("a SharePoint group"),
        None if is(&["DistributionList"]) => Some("a distribution list"),
        None => None,
    };
    match known {
        Some(known) => known.to_owned(),
        None if is(&[FORMS_ROLE]) => {
            format!("a group or role, which SharePoint's search calls {FORMS_ROLE}")
        }
        // A word that spo does not know is the server's text, and is not
        // repeated.
        None if KNOWN_KINDS
            .iter()
            .any(|known| word.eq_ignore_ascii_case(known)) =>
        {
            format!("something that SharePoint's search calls {word}")
        }
        None => {
            "something that SharePoint's search calls by a name that spo does not know".to_owned()
        }
    }
}

/// What the search for people says an entry is. For a member it gave
/// `EntityType` `User`, and no `PrincipalType` in `EntityData` (Observed, as
/// an app); for a guest whom it finds it says `GUEST_USER` (Observed on
/// another tenant, as a person); for a mail-enabled security group it gave
/// `EntityType` `FormsRole` (Observed on a third, as a person). Anything else
/// that is said in either place is taken as "not a user", and `plain_kind`
/// has the words for it.
fn search_kind(value: &Value) -> Kind {
    let said = [
        ("EntityType", value.get("EntityType")),
        (
            "EntityData.PrincipalType",
            value
                .get("EntityData")
                .and_then(|data| data.get("PrincipalType")),
        ),
    ];
    let login = value.get("Key").and_then(Value::as_str);
    let mut any = false;
    for (place, one) in said {
        let word = match one {
            None | Some(Value::Null) => continue,
            Some(Value::String(text)) => text.trim().to_owned(),
            Some(other) => other.to_string(),
        };
        // A guest is a user: the search calls them this (Observed).
        if word.eq_ignore_ascii_case("user") || word.eq_ignore_ascii_case("GUEST_USER") {
            any = true;
        } else if !word.is_empty() {
            return Err(Other {
                plain: plain_kind(&word, login),
                // Only a word that spo knows is repeated: anything else is
                // the server's text.
                said: Some(
                    if KNOWN_KINDS
                        .iter()
                        .any(|known| word.eq_ignore_ascii_case(known))
                    {
                        format!("SharePoint's search for people gave {place} {word}")
                    } else {
                        format!(
                            "SharePoint's search for people gave a {place} that spo does not know"
                        )
                    },
                ),
            });
        }
    }
    Ok(any)
}

/// Whether a login name is the one that a guest with this address gets: the
/// address with `_` for `@`, then `#ext#@` (Observed), or for an older guest
/// `urn:spo:guest#` and then the address itself (Observed).
fn is_guest_form(login: &str, typed: &str) -> bool {
    let login = login.to_lowercase();
    let typed = typed.to_lowercase();
    let name = login.rsplit('|').next().unwrap_or_default();
    name.starts_with(&format!("{}#ext#@", typed.replace('@', "_")))
        || OLD_GUEST
            .iter()
            .any(|start| name.strip_prefix(start) == Some(typed.as_str()))
}

/// Whether what was found has the address that was typed: as its email, as
/// the name it signs in with, or as a guest's own address in its login name.
/// The search can also find somebody by a second address of theirs, and that
/// is not taken without a person saying so.
fn has_address(found: &Member, typed: &str) -> bool {
    let typed = typed.to_lowercase();
    let login = found.login.as_deref().unwrap_or_default().to_lowercase();
    let name = login.rsplit('|').next().unwrap_or_default();
    same_text(&found.email, &typed) || name == typed || is_guest_form(&login, &typed)
}

/// The one decision about whom a plan names: whether anything in what was
/// read says that its number, its login name or its kind belong to somebody
/// else. `None` if nothing does, or else what does. It runs on every list of
/// principals that a command reads for somebody it looked up: the people of a
/// site, the members of a group and whoever was given something, when the
/// plan is made, before the write and afterwards. `place` says where the
/// list is from, such as "in the group".
///
/// A site gives each of its principals one number and knows each login name
/// once (Derived), so these do not go together: the planned number under
/// another login name, the planned login name under another number, and the
/// same number and login name as another kind of principal.
pub fn says_otherwise<'a>(
    planned: &Member,
    read: impl IntoIterator<Item = &'a Member>,
    place: &str,
) -> Option<String> {
    let login = planned.login.as_deref().unwrap_or_default();
    for one in read {
        let same_id = planned.id.is_some() && one.id == planned.id;
        let same_login = !login.is_empty() && same_text(&one.login, login);
        match (same_id, same_login) {
            (false, false) => {}
            (true, false) => {
                return Some(match &one.login {
                    Some(there) => format!(
                        "the one with the number {} {place} has the login name {}, and not {}",
                        cell(&planned.id),
                        sanitize(there),
                        sanitize(login)
                    ),
                    None => format!(
                        "SharePoint did not give the login name of the one with the number {} \
                         {place}",
                        cell(&planned.id)
                    ),
                })
            }
            // Nobody has a number before the site knows them.
            (false, true) if planned.id.is_some() => {
                return Some(format!(
                    "the one with the login name {} {place} has the number {}, and not {}",
                    sanitize(login),
                    cell(&one.id),
                    cell(&planned.id)
                ))
            }
            _ => {
                if let (Some(planned_kind), Some(kind)) =
                    (planned.principal_type, one.principal_type)
                {
                    if planned_kind != kind {
                        return Some(format!(
                            "{} is said to be of the kind \"{}\" {place}, and of the kind \
                             \"{}\" where they were looked up",
                            sanitize(&named(one)),
                            one.kind(),
                            planned.kind()
                        ));
                    }
                }
            }
        }
    }
    None
}

/// One of the people of a site, if every part that is used has the form
/// that was seen: a number as `Id`, a text as `LoginName`, a number as
/// `PrincipalType` or none, and a text or nothing as `Email`.
fn site_row(item: &Value) -> Option<Member> {
    let fits = item.get("Id").is_some_and(Value::is_u64)
        && item.get("LoginName").is_some_and(Value::is_string)
        && item.get("PrincipalType").is_none_or(Value::is_i64)
        && item
            .get("Email")
            .is_none_or(|email| email.is_null() || email.is_string());
    let member = Member::read(item);
    (fits && member.id.is_some() && member.login.is_some()).then_some(member)
}

/// The people in an answer of a site, all of whom have to be readable and to
/// be what was asked for. One row that is not makes the whole answer one that
/// is not understood: it is never left out, and never taken for "nobody".
fn site_rows(items: &[Value], asked_for: impl Fn(&Member) -> bool) -> Result<Vec<Member>> {
    let rows: Option<Vec<Member>> = items.iter().map(site_row).collect();
    match rows {
        Some(rows) if rows.iter().all(asked_for) => Ok(rows),
        _ => refuse(
            "SharePoint's answer about the people of the site has a form that this tool does \
             not know, or holds somebody who was not asked for; run the command again with \
             --trace to record it",
        ),
    }
}

/// The one among the people of the site with this login name, if it knows them.
async fn on_site(
    env: &mut Env,
    session: &Session,
    web: &Place,
    login: &str,
) -> Result<Option<Member>> {
    let listing = rest::site_user(&session.transport, web, login, &mut env.stderr).await?;
    if let Some(reason) = listing.stopped {
        return Err(SpoError::message(format!(
            "the people of the site could not all be read: {reason}"
        )));
    }
    let found = site_rows(&listing.items, |member| same_text(&member.login, login))?;
    match found.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one.clone())),
        several => refuse(&format!(
            "the site knows several people by that login name: {}",
            listed(several)
        )),
    }
}

/// What the search for people made of an address.
enum Searched {
    /// One principal with a login name, what it is said to be, and whether
    /// it is called a guest.
    One(Member, Kind, bool),
    /// One or more whom it names without settling on one: nothing says who
    /// is meant.
    Named(Vec<Member>),
    Nobody,
    /// It could not be asked, and why: SharePoint refused the question. That
    /// is not "nobody".
    Unasked(String),
}

async fn search(env: &mut Env, session: &Session, web: &Place, who: &Who) -> Result<Searched> {
    let asked = rest::find_person(&session.transport, web, &who.typed, &mut env.stderr).await;
    let answer = match asked {
        Ok(rest::PersonSearch::Entry {
            entry,
            beside,
            correlation,
        }) => (entry, beside, correlation),
        Ok(rest::PersonSearch::UnknownForm { correlation }) => return unknown_form(&correlation),
        // The question was not taken, or this account may not ask it. Only
        // the status is kept: an id of the answer is new every time.
        Err(SpoError::Api(refusal)) if [400, 401, 403].contains(&refusal.status) => {
            return Ok(Searched::Unasked(format!("HTTP {}", refusal.status)))
        }
        Err(error) => return Err(error),
    };
    let (answer, beside, correlation) = answer;
    let key = |value: &Value| {
        let key = value.get("Key").and_then(Value::as_str).unwrap_or_default();
        key.trim().to_owned()
    };
    let resolved = |value: &Value| value.get("IsResolved") == Some(&Value::Bool(true));
    // A login name has a claim before its bars.
    let names = |value: &Value| key(value).contains('|') && !same(&key(value), &who.typed);
    // How "nobody" comes (Observed): not resolved, with the typed text as
    // its key, once and then once more among the matches.
    let echoes = |value: &Value| !resolved(value) && same(&key(value), &who.typed);
    // Every entry below the answer, at any depth: a login name anywhere in
    // there is somebody.
    let beside: Vec<&Value> = beside.iter().collect();
    if resolved(&answer) {
        // Resolved to something that is no login name: not a form that was seen.
        if !names(&answer) {
            return unknown_form(&correlation);
        }
        // The entry itself among its matches is not another one. What it is
        // said to be there counts all the same, before it is left out: the
        // same login name as a group is not a user.
        let (twins, others): (Vec<&Value>, Vec<&Value>) = beside
            .into_iter()
            .partition(|other| same(&key(other), &key(&answer)));
        if !others.iter().all(|other| names(other)) {
            return unknown_form(&correlation);
        }
        let mut kind = search_kind(&answer);
        let mut guest = search_guest(&answer);
        for twin in twins {
            guest |= search_guest(twin);
            kind = match (kind, search_kind(twin)) {
                (Err(what), _) | (_, Err(what)) => Err(what),
                (Ok(said), Ok(too)) => Ok(said || too),
            };
        }
        let one = entry(&answer);
        return Ok(if others.is_empty() {
            Searched::One(one, kind, guest)
        } else {
            // "Resolved" beside other matches is not one answer.
            let mut named = vec![one];
            for other in others.into_iter().map(entry) {
                add_once(&mut named, other);
            }
            Searched::Named(named)
        });
    }
    // Not resolved. Every login name in the answer is somebody whom the
    // address may stand for, and that is not "nobody", also when it is one.
    let mut named: Vec<Member> = Vec::new();
    for value in std::iter::once(&answer).chain(beside.iter().copied()) {
        if names(value) {
            add_once(&mut named, entry(value));
        }
    }
    if !named.is_empty() {
        return Ok(Searched::Named(named));
    }
    if echoes(&answer) && beside.iter().all(|other| echoes(other)) {
        return Ok(Searched::Nobody);
    }
    unknown_form(&correlation)
}

/// Adds somebody whom the search names, unless they are there already.
/// Letter case does not matter in a login name.
fn add_once(named: &mut Vec<Member>, one: Member) {
    let login = one.login.as_deref().unwrap_or_default();
    if !named.iter().any(|known| same_text(&known.login, login)) {
        named.push(one);
    }
}

/// Somebody as the search for people found them, with what it said they
/// are: a user, if it said so. That is kept, so that anything read later
/// that calls the same login name something else is seen to disagree.
fn as_said(mut member: Member, user: bool) -> Member {
    if user && member.principal_type.is_none() {
        member.principal_type = Some(1);
    }
    member
}

fn same(one: &str, other: &str) -> bool {
    one.trim().to_lowercase() == other.trim().to_lowercase()
}

/// Not "nobody", and no reason to go on without it: somebody may be named in
/// there.
fn unknown_form<T>(correlation: &CorrelationId) -> Result<T> {
    Err(SpoError::UnknownAnswer {
        message: format!(
            "nothing was sent, because SharePoint's search for people answered in a form that \
             this tool does not know, so it is not known whom the address stands for{}; run the \
             command again with --trace to record it. If you know their login name, give that",
            if correlation.is_empty() {
                String::new()
            } else {
                format!(" (correlation id: {})", sanitize(correlation.shown()))
            }
        ),
        correlation_id: correlation.clone(),
    })
}

/// The refusal of an address that stands for something which is no person.
/// Its code is `NotAPerson`: nothing in its words is for a script.
fn no_person<T>(what: &str) -> Result<T> {
    Err(SpoError::NotAPerson(format!(
        "nothing was sent, because {what}"
    )))
}

/// `no_person` for what the site or the search for people calls something
/// else than a user. `--verbose` has the word that was said, where the plain
/// words are not that word.
fn not_a_user<T>(
    env: &mut Env,
    session: &Session,
    one: &Member,
    by: &str,
    what: &Other,
) -> Result<T> {
    if let Some(said) = &what.said {
        session.transport.note(&mut env.stderr, said);
    }
    no_person(&format!(
        "{by} says that {} is not a user but {}. Give that login name if you mean it",
        listed(std::slice::from_ref(one)),
        sanitize(&what.plain)
    ))
}

/// What the search names without settling on one, for an error.
fn names_text(named: &[Member]) -> String {
    match named {
        [one] => format!(
            "did not settle on anybody for that address, and names {}",
            listed(std::slice::from_ref(one))
        ),
        several => format!("knows several by that address: {}", listed(several)),
    }
}

/// Whom an address stands for. Only reads: nobody is added to the site.
/// Whoever signs in with the address comes first, as PERSON always meant
/// that; then whoever has it as their email on the site, if the search for
/// people does not name somebody else; then the search for people alone.
/// Several, nobody, or evidence that does not agree is an error.
async fn resolve(env: &mut Env, session: &Session, web: &Place, who: &Who) -> Result<Person> {
    const SEARCH: &str = "SharePoint's search for people";
    let unsaid = |said: bool| if said { "" } else { NOT_SAID };
    if let Some(member) = on_site(env, session, web, &who.login).await? {
        let said = match site_kind(&member) {
            Ok(said) => said,
            Err(what) => return not_a_user(env, session, &member, "the site", &what),
        };
        return Ok(Person {
            member,
            way: Way::SiteLogin,
            how: format!(
                "the person was found among the people of the site, by the name that they sign \
                 in with{}",
                unsaid(said)
            ),
        });
    }
    // The site compares the letters of an email exactly (Observed), so the
    // address is asked for as typed and in small letters.
    let small = who.typed.to_lowercase();
    let mut spellings = vec![who.typed.as_str()];
    if small != who.typed {
        spellings.push(&small);
    }
    let mut by_email: Vec<Member> = Vec::new();
    let mut asked_email = true;
    for spelling in &spellings {
        let asked =
            rest::site_users_by_email(&session.transport, web, spelling, &mut env.stderr).await;
        match asked {
            Ok(listing) => {
                if let Some(reason) = listing.stopped {
                    return Err(SpoError::message(format!(
                        "the people of the site could not all be read: {reason}"
                    )));
                }
                let rows = site_rows(&listing.items, |member| {
                    same_text(&member.email, &who.typed)
                })?;
                // A row that came before is left out only if it is the same
                // in everything that says who it is. The same number or
                // login name with anything else beside it is looked at first.
                for member in rows {
                    if let Some(first) = by_email.first() {
                        if let Some(why) = says_otherwise(first, [&member], "in a second answer") {
                            return refuse(&format!(
                                "the site does not say clearly whose email that address is: {why}"
                            ));
                        }
                    }
                    let twin = |known: &Member| {
                        known.id == member.id
                            && same_text(&known.login, member.login.as_deref().unwrap_or_default())
                            && known.principal_type == member.principal_type
                    };
                    if !by_email.iter().any(twin) {
                        by_email.push(member);
                    }
                }
            }
            // If SharePoint does not take the question, it says so with a
            // 400. Whether the site knows the address is then not known.
            Err(SpoError::Api(refusal)) if refusal.status == 400 => {
                session.transport.note(
                    &mut env.stderr,
                    &format!("{EMAIL_UNASKED} (HTTP 400); asking SharePoint's search for people"),
                );
                // What an earlier spelling found is then part of an answer
                // and not all of it: it is not kept as if it were whole.
                if let Some(found) = by_email.first() {
                    return refuse(&format!(
                        "the site answered one spelling of the address with {} as whose email \
                         it is, and refused the other (HTTP 400), so it is not known whether \
                         somebody else has it too. Give the login name of the one that you mean",
                        listed(std::slice::from_ref(found))
                    ));
                }
                asked_email = false;
                break;
            }
            Err(error) => return Err(error),
        }
    }
    if asked_email && spellings.len() > 1 {
        session.transport.note(
            &mut env.stderr,
            "the site was asked for the email as typed and in small letters, because it compares \
             the letters exactly",
        );
    }
    let on_the_site = match by_email.as_slice() {
        [] => None,
        [one] => Some(one),
        several => {
            return refuse(&format!(
                "on the site that address is the email of several: {}. Give the login name of \
                 the one that you mean",
                listed(several)
            ))
        }
    };
    let site = if asked_email {
        "the site did not know the address".to_owned()
    } else {
        format!("{EMAIL_UNASKED}, so whether it knows the address is not known")
    };
    let searched = search(env, session, web, who).await?;
    if let Some(known) = on_the_site {
        let said = match site_kind(known) {
            Ok(said) => said,
            Err(what) => return not_a_user(env, session, known, "the site", &what),
        };
        if !Who::is_person(known.login.as_deref().unwrap_or_default()) {
            return no_person(&format!(
                "on the site that address is the email of {}, which is not one person. Give \
                 that login name if you mean it",
                listed(std::slice::from_ref(known))
            ));
        }
        // The email that a site keeps can be old, or somebody else's, while
        // whoever signs in with the address has not been to the site.
        let mut user_in_search = false;
        let agrees = match searched {
            Searched::One(one, kind, guest)
                if same_text(&one.login, known.login.as_deref().unwrap_or_default()) =>
            {
                match kind {
                    Ok(said) => user_in_search = said,
                    Err(what) => return not_a_user(env, session, &one, SEARCH, &what),
                }
                if guest {
                    "SharePoint's search for people gave the same login name; SharePoint's \
                     search for people calls them a guest"
                } else {
                    "SharePoint's search for people gave the same login name"
                }
            }
            Searched::One(one, _, _) => {
                return refuse(&format!(
                    "the site and SharePoint's search for people do not agree whose address that \
                     is. On the site it is the email of {}. The search answers with {}. Give the \
                     login name of the one that you mean",
                    listed(std::slice::from_ref(known)),
                    listed(std::slice::from_ref(&one))
                ))
            }
            Searched::Named(named) => {
                return refuse(&format!(
                    "on the site that address is the email of {}, and SharePoint's search for \
                     people {}. Give the login name of the one that you mean",
                    listed(std::slice::from_ref(known)),
                    names_text(&named)
                ))
            }
            // The search did not find a guest by their own address
            // (Observed). The login name of a guest holds that address, and
            // that is what says whose it is. Without it, only an email that
            // the site keeps says so, and that is not enough.
            Searched::Nobody
                if is_guest_form(known.login.as_deref().unwrap_or_default(), &who.typed) =>
            {
                "SharePoint's search for people knew nobody by that address, and the login name \
                 holds the address as a guest's does"
            }
            Searched::Nobody => {
                return refuse(&format!(
                    "on the site that address is the email of {}, and nothing else says that it \
                     is theirs: SharePoint's search for people knows nobody by it, and their \
                     login name does not hold it. Give that login name if that is who you mean",
                    listed(std::slice::from_ref(known))
                ))
            }
            Searched::Unasked(why) => {
                return refuse(&format!(
                    "on the site that address is the email of {}, and SharePoint's search for \
                     people could not be asked whether it is theirs ({}). Give the login name of \
                     the one that you mean. For somebody who signs in with the address, that is \
                     {}",
                    listed(std::slice::from_ref(known)),
                    sanitize(&why),
                    sanitize(&who.login)
                ))
            }
        };
        return Ok(Person {
            member: as_said(known.clone(), user_in_search),
            way: Way::SiteEmail,
            how: format!(
                "the person was found among the people of the site, by their email address{}; \
                 {agrees}",
                unsaid(said || user_in_search)
            ),
        });
    }
    match searched {
        Searched::One(one, kind, guest) => {
            let said = match kind {
                Ok(said) => said,
                Err(what) => return not_a_user(env, session, &one, SEARCH, &what),
            };
            if !Who::is_person(one.login.as_deref().unwrap_or_default()) {
                return no_person(&format!(
                    "SharePoint's search for people takes that address for {}, which is not one \
                     person. Give that login name if you mean it",
                    listed(std::slice::from_ref(&one))
                ));
            }
            if !has_address(&one, &who.typed) {
                return refuse(&format!(
                    "SharePoint's search for people answered with {}, who has neither that email \
                     nor that name to sign in with. Give that login name if you mean them",
                    listed(std::slice::from_ref(&one))
                ));
            }
            Ok(Person {
                member: as_said(one, said),
                way: Way::Search,
                how: format!(
                    "the person was found by SharePoint's search for people, which knew one by \
                     that address{}; {site}{}",
                    unsaid(said),
                    if guest {
                        format!("; {SEARCH_GUEST}")
                    } else {
                        String::new()
                    }
                ),
            })
        }
        Searched::Named(named) => refuse(&format!(
            "SharePoint's search for people {}. Give the login name of the one that you mean",
            names_text(&named)
        )),
        // No more is said than is known: the search can leave somebody out.
        // The code is that of a person who was not found.
        Searched::Nobody => {
            let message = format!(
            "nothing was sent, because nobody on the site signs in with the address {}, {}, and \
             SharePoint's search for people knows nobody by it. That does not prove that nobody \
             has it: the search can leave somebody out, such as a guest who was invited a moment \
             ago. If you know their login name, give that",
            sanitize(&who.typed),
            if asked_email {
                "nobody there has it as their email"
            } else {
                EMAIL_UNASKED
            }
        );
            // If the site refused the question about the email, whether it knows
            // the address is not known, and that is not "nobody".
            if asked_email {
                Err(SpoError::PersonNotFound(message))
            } else {
                Err(SpoError::message(message))
            }
        }
        // As it was before anybody was looked up: SharePoint decides.
        Searched::Unasked(why) => Ok(Person {
            member: Member {
                login: Some(who.login.clone()),
                ..Member::default()
            },
            way: Way::Derived,
            how: format!(
                "nobody was found, and nobody was ruled out: SharePoint's search for people \
                 could not be asked ({}), and {site}. The login name is made from the address, \
                 as for somebody who signs in with it, and SharePoint says whether it knows it",
                sanitize(&why)
            ),
        }),
    }
}

/// Whom to add to a group. A login name is sent as typed, and SharePoint
/// says whether it knows it.
async fn newcomer(env: &mut Env, session: &Session, web: &Place, who: &Who) -> Result<Person> {
    let person = if who.address {
        resolve(env, session, web, who).await?
    } else {
        Person {
            member: Member {
                login: Some(who.login.clone()),
                ..Member::default()
            },
            way: Way::Typed,
            how: TYPED.to_owned(),
        }
    };
    session.transport.note(&mut env.stderr, &person.how);
    Ok(person)
}

/// Whom a role is for: they must be among the people of the site, because
/// SharePoint takes the number that the site gave them. Nobody is added to
/// the site for it: that would be a second change, which no plan showed.
pub async fn known(env: &mut Env, session: &Session, web: &Place, who: &Who) -> Result<Person> {
    let person = newcomer(env, session, web, who).await?;
    let login = person.member.login.clone().unwrap_or_default();
    let member = match (person.member.id, person.way) {
        (Some(_), _) => Some(person.member.clone()),
        // The site was asked for this login name already.
        (None, Way::Derived) => None,
        (None, _) => on_site(env, session, web, &login).await?,
    };
    let Some(member) = member else {
        // What SharePoint gave is never put into a command line: it could
        // hold a quote, or more.
        return refuse(&format!(
            "the site does not know {} yet. A role is given to the number that a site gives each \
             of its people, and they have none there. This command adds nobody to a site. Add \
             them to a SharePoint group of the site, which gives them what that group has:\n  \
             spo group member add SITE GROUP LOGIN\nSITE is {}\nLOGIN is {}\nHow they were looked \
             up: {}",
            sanitize(&named(&person.member)),
            sanitize(&web.address(session.hosts()?)),
            sanitize(&login),
            sanitize(&person.how),
        ));
    };
    // Found by an address, they have to be a user for the site as well.
    if person.way == Way::Search {
        if let Err(what) = site_kind(&member) {
            return no_person(&format!(
                "SharePoint's search for people takes that address for a user, and the site says \
                 that {} is not a user but {}. Give that login name if you mean it",
                listed(std::slice::from_ref(&member)),
                sanitize(&what.plain)
            ));
        }
    }
    // What the search said they are is kept where the site does not say.
    let member = as_said(member, person.member.principal_type == Some(1));
    Ok(Person {
        member,
        way: person.way,
        how: person.how,
    })
}

impl Who {
    pub fn parse(text: &str) -> Result<Self> {
        let typed = text.trim();
        let spaced = typed.chars().any(char::is_whitespace);
        // A login name has a claim before its bars.
        let is_login = typed.contains('|') && !spaced;
        let login = if is_login {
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
            address: !is_login,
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
    whole(&listing).map_err(|why| SpoError::message(why.text()))
}

/// Why the members that were read do not say who is in a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unclear {
    /// The list stopped before its end.
    Cut(String),
    /// A member came without an id, or without a login name.
    Unnamed,
    /// Two members have the same id, or the same login name.
    Twice,
}

impl Unclear {
    /// A word for it that does not change with the tenant's language.
    pub fn word(&self) -> &'static str {
        match self {
            Self::Cut(_) => "cut",
            Self::Unnamed => "unnamed",
            Self::Twice => "twice",
        }
    }

    pub fn text(&self) -> String {
        match self {
            Self::Cut(reason) => {
                format!("the members of the group could not all be read: {reason}")
            }
            Self::Unnamed => "SharePoint did not say who one of the members is".to_owned(),
            Self::Twice => "SharePoint gave the same member twice, so who is in the group is not \
                            clear"
                .to_owned(),
        }
    }
}

/// The members of a group as they were listed, if the list is whole and each
/// one is plain: an id and a login name that is more than spaces, and neither
/// of them twice.
pub fn whole(listing: &crate::http::Listing) -> std::result::Result<Vec<Member>, Unclear> {
    if let Some(reason) = &listing.stopped {
        return Err(Unclear::Cut(reason.to_string()));
    }
    let members: Vec<Member> = listing.items.iter().map(Member::read).collect();
    let mut ids = HashSet::new();
    let mut logins = HashSet::new();
    for member in &members {
        let login = member.login.as_deref().unwrap_or_default().trim();
        let (Some(id), false) = (member.id, login.is_empty()) else {
            return Err(Unclear::Unnamed);
        };
        // Otherwise an id could name somebody else than its login does.
        if !ids.insert(id) || !logins.insert(login.to_lowercase()) {
            return Err(Unclear::Twice);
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
        let already = |member: &Member| {
            Err(SpoError::AlreadyExists(format!(
                "nothing was sent, because {} is in the group already",
                sanitize(&named(member))
            )))
        };
        // For an addition: whom it is for, as an approval has them.
        let mut found = None;
        let wanted = if self.add {
            // Whoever signs in with what was typed needs no looking up. A
            // member who has the address only as their email, under another
            // login name, stops the command here, whatever is found later.
            if let Some(member) = pick(&before, &self.who)? {
                return already(member);
            }
            // A refusal of ours says already that nothing was sent; this is
            // our own text, not an answer of the service.
            let person = newcomer(env, session, &place, &self.who)
                .await
                .map_err(|error| match error {
                    SpoError::Message(text) if text.starts_with("nothing was sent") => {
                        SpoError::Message(text)
                    }
                    // These say it too, and keep their codes.
                    SpoError::PersonNotFound(_) | SpoError::NotAPerson(_) => error,
                    SpoError::UnknownAnswer {
                        message,
                        correlation_id,
                    } if message.starts_with("nothing was sent") => SpoError::UnknownAnswer {
                        message,
                        correlation_id,
                    },
                    other => other.context("nothing was sent"),
                })?;
            if let Some(why) = says_otherwise(&person.member, &before, "in the group") {
                return refuse(&format!(
                    "{why}, which is what was found for {}; it is not plain who that is",
                    sanitize(&named(&person.member))
                ));
            }
            if let Some(member) = before.iter().find(|member| is_same(member, &person.member)) {
                return already(member);
            }
            let member = person.member.clone();
            found = Some(person);
            member
        } else {
            match pick(&before, &self.who)?.cloned() {
                Some(member) => member,
                None => {
                    return refuse("nobody in the group has that sign-in address or login name")
                }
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
        if self.add {
            let how = found.as_ref().map(|person| person.how.as_str());
            effects.extend(guest_line(&login, how));
        }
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
        // Everybody gains or loses what the group has: a person types the
        // address of the site, and --yes needs the digest.
        let everyone = access::EveryoneClaim::of_member(&wanted);
        if let Some(claim) = everyone {
            let whom = claim.describe(&access::ClaimSettings::NOT_READ);
            warnings.push(format!("this login stands for {whom}"));
            warnings.push(super::access_write::FOR_EVERYBODY.to_owned());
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
                    json!({ "LoginName": login })
                } else {
                    Value::Null
                },
                if_match: None,
                // A group has no version. What was read of it stands in, so
                // that an approval is for these rights only.
                // So is who was found for an address: the login name is in
                // the body, and the rest of them is here.
                version: Some(stand_in(&match &found {
                    Some(person) => {
                        json!([title, rights_now.text, rights_now.roles, person.state()])
                    }
                    None => json!([title, rights_now.text, rights_now.roles]),
                })),
                content: None,
                effects,
                warnings,
                preflight: std::iter::once(format!(
                    "the group is there, and SharePoint listed {} members",
                    before.len()
                ))
                .chain(found.as_ref().map(|person| person.how.clone()))
                .collect(),
            },
        )?;
        let plan = match everyone {
            Some(_) => plan.affects_everyone(&place.address(session.hosts()?)),
            None => plan,
        };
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
            // The address is looked up again: it must still stand for the
            // same person, found in the same way.
            if let Some(planned) = &found {
                let again = newcomer(env, session, &place, &self.who)
                    .await
                    .map_err(|error| {
                        error.context(
                            "nothing was sent, because the person could not be looked up again",
                        )
                    })?;
                if again.state() != planned.state() {
                    return refuse(
                        "whom the address stands for, or how that is known, has changed since \
                         the plan was made. Run the command again",
                    );
                }
            }
            // The members as they are now may not say that the number, the
            // login name or the kind is somebody else's.
            if let Some(why) = says_otherwise(&wanted, &members, "in the group") {
                return refuse(&format!(
                    "{why}; it is not plain who that is. Run the command again"
                ));
            }
            let there = match pick(&members, &self.who)? {
                None if self.add => members.iter().find(|member| is_same(member, &wanted)),
                there => there,
            };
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
        let listed = rest::members(&session.transport, &place, id, &mut env.stderr).await;
        let counted = listed.as_ref().is_ok_and(crate::http::Listing::has_total);
        let after =
            listed.and_then(|listing| whole(&listing).map_err(|why| SpoError::message(why.text())));
        // Somebody who was removed and is not in the list is asked for alone:
        // the list has no total, so it does not show that they are gone.
        let removal = match (&after, self.add, wanted.id) {
            (Ok(members), false, Some(member)) if is_missing(members, &wanted) => {
                let alone =
                    rest::member(&session.transport, &place, id, member, &mut env.stderr).await;
                let asked = match alone {
                    Err(error) => Asked::refused(&error, GoneCode::NoSuchUser),
                    Ok(value) if Member::read(&value).id == Some(member) => Asked::There,
                    Ok(_) => Asked::unclear(
                        "SharePoint's answer was not about the member that was asked for",
                    ),
                };
                let removal = Removal { asked, counted };
                let line = removal.told("the member");
                session.transport.note(&mut env.stderr, &line);
                Some(removal)
            }
            _ => None,
        };
        let check = compare(&sent.answer, &after, &wanted, self.add, removal.as_ref());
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
        let mut result = json!({"group": Group::to_json(&group), "member": shown.to_json()});
        if let Some(removal) = &removal {
            result["removal"] = removal.to_json();
        }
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

/// Whether the members that were listed have neither the login name nor the
/// id of `wanted`, and nothing about them is torn.
fn is_missing(members: &[Member], wanted: &Member) -> bool {
    !members.iter().any(|member| is_same(member, wanted))
        && says_otherwise(wanted, members, "in the group").is_none()
}

/// What the members after the request say about it. `removal` is what the
/// question about the one member showed, for a removal after which the list
/// no longer has them.
fn compare(
    answer: &WriteAnswer,
    after: &Result<Vec<Member>>,
    wanted: &Member,
    add: bool,
    removal: Option<&Removal>,
) -> Check {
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
    let torn = says_otherwise(wanted, members, "in the group");
    if !add && torn.is_some() {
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
            // What SharePoint says it added has to be whom the plan named,
            // whatever is read afterwards.
            if add {
                // What the answer leaves out is taken from the plan, so that
                // all it does say is compared: with the plan, and with what
                // the group then shows. Somebody new to the site gets their
                // number with this answer, and the plan had none.
                let added = Member {
                    id: said.id.or(wanted.id),
                    login: said.login.clone().or_else(|| wanted.login.clone()),
                    principal_type: said.principal_type.or(wanted.principal_type),
                    ..wanted.clone()
                };
                if let Some(why) = says_otherwise(wanted, [&added], "in SharePoint's answer") {
                    return Check::Different(format!(
                        "{sent}, but {why}: that is not plainly whom the plan named. Look at \
                         the group with 'spo group members'"
                    ));
                }
                if let Some(why) = says_otherwise(&added, members, "in the group") {
                    return Check::Different(format!(
                        "{sent} and named whom it added, but {why}. Look at the group with \
                         'spo group members'"
                    ));
                }
            }
            true
        }
        WriteAnswer::Unclear(_) => false,
    };
    // The login name that was added has to be the person whom the plan
    // named: the site gives each of its people one number.
    if let Some(why) = torn {
        let text = format!(
            "{sent}, but {why}: that is not plainly whom the plan named. Look at the group with \
             'spo group members'"
        );
        return if accepted {
            Check::Different(text)
        } else {
            Check::Unverified(text)
        };
    }
    if !add && !there {
        // Not being listed is no proof (rule 8).
        let Some(removal) = removal else {
            return Check::Unverified(format!(
                "{sent}, and the members that SharePoint listed no longer include them, but that \
                 list has no total and they were not asked for alone"
            ));
        };
        let words = RemovalWords {
            it: "the member",
            list_lacks: "the members that SharePoint listed no longer include them",
            gone: "they are not in the group",
            there: "they are still in the group",
        };
        return removal.check(&sent, accepted, &words);
    }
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
