//! Looking inside a group of the directory that has access in SharePoint.
//!
//! SharePoint names such a group and never says who is in it. Microsoft
//! Graph does, to a sign-in that holds a permission for it, which most do
//! not: so a group that cannot be read is an ordinary answer here, "not
//! known" with the permission that would tell, and never an error of the
//! command. It has worked as an app, for a security group with another
//! inside, and as a person, for a Microsoft 365 group and its owners; of a
//! hidden and a deleted group nothing has been seen yet (`docs/api-notes.md`,
//! "Who is in a group of the directory").

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{json, Value};
use uuid::Uuid;

use super::Session;
use crate::capability::{scope_holds, GRAPH_DIRECTORY, GRAPH_DIRECTORY_OWNERS, GRAPH_USERS};
use crate::env::Env;
use crate::error::{ErrorKind, SpoError};
use crate::hosts::Resource;
use crate::http::Stop;
use crate::model::directory::{Claim, Entry, Kind, Named, Part, Standing};
use crate::surface::graph;

/// The commands that look inside, when the token for Graph lets them.
pub const LOOK_INSIDE: &[&str] = &[
    "access people",
    "access outside",
    "access revoke",
    "link revoke",
];

/// How many members or owners of one group are read.
pub const MOST_PEOPLE: usize = 5000;
/// How many levels of groups inside a group are followed.
pub const MOST_DEPTH: usize = 5;
/// How many groups one command asks about, those inside others included.
pub const MOST_GROUPS: usize = 200;

/// Two of the permissions that Microsoft lists for reading a group itself
/// (Docs, "Get group"). The least for its members is not among them.
pub const FOR_THE_GROUP: &str = "GroupMember.Read.All or Group.Read.All";

/// What the note of a command says when the sign-in cannot look inside.
pub const NO_PERMISSION: &str =
    "this sign-in does not hold GroupMember.ReadBasic.All for Microsoft Graph, \
which lets spo look inside a group of the directory. An administrator can consent to it, and to \
User.Read.All, for the app that spo signs in through; 'spo doctor' shows whether the token holds \
them";

/// `directoryLookup.ownerPermission` for a token that names a permission for
/// members and none that Microsoft documents for owners.
pub const OWNERS_ASKED_ANYWAY: &str = "not named by the token, owners are asked for all the same";

/// Somebody in a group, and the groups inside it that lead to them,
/// outermost first.
#[derive(Debug, Clone)]
pub struct Inside {
    pub who: Entry,
    pub through: Vec<String>,
}

/// Why nothing is known of who is in a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// The token names its permissions, and none of them is for this. Graph
    /// was not asked.
    NoPermission,
    /// Graph answered 403.
    Refused {
        code: String,
        part: Part,
        /// Whether the token names a permission that Microsoft documents as
        /// enough.
        held: bool,
        /// What the group said of itself before, when it answered.
        hides: Option<bool>,
    },
    /// Graph answered 404, which a group that is hidden from the account
    /// gets as one that is not there.
    NotFound,
    /// Not asked, after something that would only happen again.
    NotAsked(String),
    Failed(String),
}

impl Why {
    /// The words after "not known: ", or after the name of the group.
    pub fn sentence(&self) -> String {
        match self {
            Self::NoPermission => format!(
                "this sign-in does not hold {} for Microsoft Graph",
                GRAPH_DIRECTORY[0]
            ),
            Self::Refused {
                code,
                part,
                held,
                hides,
            } => {
                let hint = match (part, held) {
                    // Only what Microsoft documents: owners have been read
                    // without it.
                    (Part::Owners, false) => format!(
                        "Microsoft documents {} for the owners of a group, and the token does \
                         not name it",
                        GRAPH_DIRECTORY_OWNERS[0]
                    ),
                    (Part::Members, false) => {
                        format!("the sign-in probably lacks {}", GRAPH_DIRECTORY[0])
                    }
                    // The group said that it hides nobody.
                    (Part::Members, true) if *hides == Some(false) => {
                        "although the token holds a permission for it, and the group does not \
                         say that it hides who is in it"
                            .to_owned()
                    }
                    (Part::Members, true) => "the token holds a permission for it, so the group \
                                              may hide who is in it, which takes \
                                              Member.Read.Hidden"
                        .to_owned(),
                    (Part::Owners, true) => {
                        "although the token holds a permission for it".to_owned()
                    }
                };
                format!("Microsoft Graph refused to say ({code}): {hint}")
            }
            Self::NotFound => "group not found in the directory, or hidden from this account \
                               (a deleted group, or a directory role, answers like this)"
                .to_owned(),
            Self::NotAsked(reason) | Self::Failed(reason) => reason.clone(),
        }
    }

    /// Whether the token itself says that the sign-in lacks the permission.
    pub fn is_no_permission(&self) -> bool {
        *self == Self::NoPermission
    }

    /// Whether the read failed, which makes a result incomplete. The others
    /// are answers: the result is then neither whole nor a failure.
    pub fn is_failure(&self) -> bool {
        matches!(self, Self::Failed(_) | Self::NotAsked(_))
    }
}

/// What looking inside one group gave.
#[derive(Debug, Clone)]
pub struct Looked {
    pub claim: Claim,
    /// The name that the directory has for it, when Graph said.
    pub name: Option<String>,
    /// Whether Graph sent a name. `None` when the group itself was not
    /// asked or did not answer. It stays when the list of its members or
    /// owners was refused afterwards.
    pub name_sent: Option<bool>,
    pub people: Vec<Inside>,
    /// Members that are neither people nor groups: devices, apps, contacts.
    pub others: usize,
    /// Why `people` is not all of them.
    pub partial: Vec<String>,
    /// Why nobody can tell whether `people` is all of them, or who they
    /// are. No failure, and never a whole answer.
    pub doubts: Vec<String>,
    /// One of its lists ended without a count from Microsoft Graph that
    /// shows it whole (`Listing::no_total`). One of the `doubts` says so.
    pub no_total: bool,
    /// Why nothing is known. `people` is then empty.
    pub unknown: Option<Why>,
}

impl Looked {
    fn new(claim: Claim) -> Self {
        Self {
            claim,
            name: None,
            name_sent: None,
            people: Vec::new(),
            others: 0,
            partial: Vec::new(),
            doubts: Vec::new(),
            no_total: false,
            unknown: None,
        }
    }

    /// Whether `people` is everybody in it, each of them named.
    pub fn is_whole(&self) -> bool {
        self.unknown.is_none() && self.partial.is_empty() && self.doubts.is_empty()
    }

    pub fn state(&self) -> &'static str {
        match &self.unknown {
            Some(Why::NotFound) => "not found or hidden",
            Some(_) => "not known",
            None if !self.partial.is_empty() => "incomplete",
            None if !self.doubts.is_empty() => "maybe incomplete",
            None => "read",
        }
    }

    /// Whether a number of people can be given: not when nothing is known,
    /// and not "none" when some may only be hidden.
    pub fn is_counted(&self) -> bool {
        self.unknown.is_none() && (self.is_whole() || !self.people.is_empty())
    }

    /// Whether Graph sent, for the people, what only a permission to read
    /// users opens. `None` when it named nobody.
    pub fn user_fields(&self) -> Option<bool> {
        (!self.people.is_empty()).then(|| self.people.iter().all(|one| one.who.has_user_fields()))
    }

    /// How many of the people are guests, and of how many nothing says.
    pub fn standings(&self) -> (usize, usize) {
        let count = |wanted| {
            self.people
                .iter()
                .filter(|one| one.who.standing() == wanted)
                .count()
        };
        (count(Standing::Guest), count(Standing::Unsaid))
    }

    /// The name in SharePoint, with the one in the directory when that is
    /// another. SharePoint calls the two halves of a Microsoft 365 group
    /// "… Members" and "… Owners" (Community), which is no other name.
    pub fn label(&self, title: &Option<String>) -> String {
        let title = title.clone().unwrap_or_else(|| self.claim.id.to_string());
        let same = |name: &str| {
            let (name, title) = (name.trim().to_lowercase(), title.trim().to_lowercase());
            title == name || title == format!("{name} members") || title == format!("{name} owners")
        };
        match &self.name {
            Some(name) if !same(name) => format!("{title} (in the directory: {name})"),
            _ => title,
        }
    }

    /// One line about it for a person.
    pub fn line(&self, title: &Option<String>) -> String {
        let label = self.label(title);
        if let Some(why) = &self.unknown {
            return match why {
                Why::NotFound => format!("{label}: {}", why.sentence()),
                _ => format!("{label}: not known, {}", why.sentence()),
            };
        }
        let (guests, unsaid) = self.standings();
        let what = if self.claim.part == Part::Owners {
            "owners"
        } else {
            "people"
        };
        // "0 people" alone leaves a reader to wonder whether the read failed.
        if self.is_whole() && self.people.is_empty() {
            // A device, an app or a contact is in it, and is no person.
            let others = match self.others {
                0 => String::new(),
                1 => " (1 other member that is not a person)".to_owned(),
                others => format!(" ({others} other members that are not people)"),
            };
            return match (self.claim.part, self.others) {
                (Part::Owners, 0) => format!("{label}: read, it has no owners"),
                (Part::Owners, _) => format!("{label}: read, no people own it{others}"),
                (Part::Members, 0) => format!("{label}: read, nobody in it"),
                (Part::Members, _) => format!("{label}: read, no people in it{others}"),
            };
        }
        let mut line = match self.is_counted() {
            true => format!(
                "{label}: {} {what}, {guests} of them guests",
                self.people.len()
            ),
            // Nobody named is not nobody.
            false => format!("{label}: no {what} named"),
        };
        if unsaid > 0 {
            line.push_str(&format!(
                ", {unsaid} of whom Microsoft Graph did not say whether they are guests"
            ));
        }
        if !self.partial.is_empty() {
            line.push_str(&format!("; incomplete: {}", self.partial.join("; ")));
        }
        if !self.doubts.is_empty() {
            line.push_str(&format!(
                "; maybe not everybody: {}",
                self.doubts.join("; ")
            ));
        }
        line
    }

    pub fn to_json(&self, title: &Option<String>, login: &Option<String>) -> Value {
        let (guests, unsaid) = self.standings();
        let mut reasons = self.partial.clone();
        reasons.extend(self.doubts.iter().cloned());
        reasons.extend(self.unknown.as_ref().map(Why::sentence));
        let counted = self.is_counted();
        json!({
            "title": title,
            "loginName": login,
            "id": self.claim.id.to_string(),
            "part": self.claim.part.as_str(),
            "directoryName": self.name,
            // `directoryName` is null also for a name that Graph kept back.
            "directoryNameSent": self.name_sent,
            "state": self.state(),
            "reasons": reasons,
            "people": counted.then_some(self.people.len()),
            "guests": counted.then_some(guests),
            "guestOrMemberNotSaid": counted.then_some(unsaid),
            "otherMembers": counted.then_some(self.others),
            "userFields": self.user_fields().map(|sent| if sent { "sent" } else { "not sent" }),
        })
    }
}

/// What one request for the members of one group gave.
#[derive(Clone)]
struct One {
    name: Option<String>,
    entries: Vec<Entry>,
    partial: Vec<String>,
    doubts: Vec<String>,
    no_total: bool,
}

/// The lookups of one command. A group is asked about once.
pub struct Lookup {
    /// What the token for Graph says of the permission for members, for
    /// owners and for users.
    held: Option<bool>,
    owners_held: Option<bool>,
    users_held: Option<bool>,
    done: BTreeMap<Claim, Looked>,
    /// Every group that was read, those inside others too: a group in two
    /// others is asked about once.
    read: BTreeMap<Claim, Result<One, Why>>,
    /// `None` for a group that Graph does not show by itself.
    names: BTreeMap<Uuid, Option<Named>>,
    /// How many groups were asked about.
    asked: usize,
    /// Graph's code when it refused the members of a group to a token that
    /// does not name the permission: the next group would only be refused
    /// too. A refusal of owners is kept nowhere: it is about that group.
    refused: Option<String>,
    /// A failure that has nothing to do with one group.
    failed: Option<String>,
    said: bool,
}

impl Lookup {
    pub async fn new(session: &Session) -> Self {
        let credential = session.provider.credential().await;
        let scope = credential.scope(Resource::Graph).unwrap_or_default();
        let holds = |sufficient| scope_holds(scope, sufficient, credential.is_app());
        Self {
            held: holds(GRAPH_DIRECTORY),
            owners_held: holds(GRAPH_DIRECTORY_OWNERS),
            users_held: holds(GRAPH_USERS),
            done: BTreeMap::new(),
            read: BTreeMap::new(),
            names: BTreeMap::new(),
            asked: 0,
            refused: None,
            failed: None,
            said: false,
        }
    }

    /// Whether the token says that it cannot look inside. Nothing is asked
    /// then.
    pub fn lacks_permission(&self) -> bool {
        self.held == Some(false)
    }

    /// What was asked and with what, for `--json`.
    pub fn to_json(&self) -> Value {
        let held = |held: Option<bool>| match held {
            Some(true) => "held",
            Some(false) => "not held",
            None => "not named by the token",
        };
        // A token with the permission for members alone lacks nothing that is
        // known: owners are asked for, and have been read so (Observed).
        let owners = match (self.held, self.owners_held) {
            (Some(true), Some(false)) => OWNERS_ASKED_ANYWAY,
            (_, owners) => held(owners),
        };
        json!({
            "groupsAsked": self.asked,
            "memberPermission": held(self.held),
            "ownerPermission": owners,
            "userPermission": held(self.users_held),
            "needs": GRAPH_DIRECTORY[0],
        })
    }

    /// Why a group is not asked about, if it is not. One rule for both
    /// parts: where the members of a group would be asked for, the owners of
    /// one are asked for too, each group for itself. So this does not look at
    /// the part, and no permission for owners decides anything here.
    fn gate(&self) -> Option<Why> {
        if self.held == Some(false) {
            return Some(Why::NoPermission);
        }
        if let Some(reason) = &self.failed {
            return Some(Why::NotAsked(format!(
                "not asked, after the failure before: {reason}"
            )));
        }
        // Only a refusal of members stops the questions, and only for a token
        // that does not name the permission for them (a token without scopes,
        // or `.default`): that sign-in most likely holds nothing for the
        // directory, and up to 200 more requests would each be refused. The
        // reason is the one of the refusal that was seen, about members, for
        // owners too: nothing was asked about them.
        if let Some(code) = &self.refused {
            return Some(Why::Refused {
                code: code.clone(),
                part: Part::Members,
                held: false,
                hides: None,
            });
        }
        (self.asked >= MOST_GROUPS).then(|| {
            Why::NotAsked(format!(
                "not asked: spo looks into {MOST_GROUPS} groups in one command at most"
            ))
        })
    }

    fn judge(&mut self, error: &SpoError, part: Part, hides: Option<bool>) -> Why {
        let Some(refusal) = error.api() else {
            // No token, or no connection.
            self.failed = Some(error.to_string());
            return Why::Failed(error.to_string());
        };
        // The sign-in is refused, not a group: the next would fare the same.
        if matches!(
            refusal.kind,
            ErrorKind::TokenRefused | ErrorKind::ClaimsChallenge
        ) {
            self.failed = Some(error.to_string());
            return Why::Failed(error.to_string());
        }
        if refusal.status == 404 && refusal.kind == ErrorKind::NotFoundOrHidden {
            return Why::NotFound;
        }
        if refusal.kind == ErrorKind::AccessDenied {
            let held = match part {
                Part::Members => self.held,
                // That the permission for members is not enough is from the
                // documentation alone.
                Part::Owners => self.owners_held,
            } == Some(true);
            // Owners were read by a token that does not name the permission
            // documented for them (Observed): a refusal of owners is about
            // this group, whatever the token names, and stops nothing.
            if part == Part::Members && !held {
                self.refused = Some(refusal.code.clone());
            }
            return Why::Refused {
                code: refusal.code.clone(),
                part,
                held,
                hides,
            };
        }
        if refusal.status == 429 || refusal.status >= 500 {
            self.failed = Some(error.to_string());
        }
        Why::Failed(error.to_string())
    }

    /// The name of a group and whether it hides who is in it. `Ok(None)`
    /// when Graph does not tell this sign-in: Microsoft does not list the
    /// least permission for members among those for the group itself (Docs).
    /// What one group answers says nothing of the next, so each is asked.
    async fn named(
        &mut self,
        env: &mut Env,
        session: &Session,
        id: Uuid,
    ) -> Result<Option<Named>, Why> {
        if let Some(known) = self.names.get(&id) {
            return Ok(known.clone());
        }
        let named = match graph::directory_group(&session.transport, id, &mut env.stderr).await {
            Ok(named) => {
                if named.is_withheld() {
                    session.transport.note(
                        &mut env.stderr,
                        &format!(
                            "Microsoft Graph answered for the directory group {id} without its \
                             name or whether it hides its members, so both stay unknown"
                        ),
                    );
                }
                Some(named)
            }
            Err(error) => match error.api() {
                Some(refusal)
                    if refusal.status == 404 && refusal.kind == ErrorKind::NotFoundOrHidden =>
                {
                    return Err(Why::NotFound);
                }
                Some(refusal) if refusal.kind == ErrorKind::AccessDenied => {
                    session.transport.note(
                        &mut env.stderr,
                        &format!(
                            "Microsoft Graph does not show this sign-in the directory group {id} \
                             itself, so its name there and whether it hides its members stay \
                             unknown"
                        ),
                    );
                    None
                }
                Some(refusal)
                    if refusal.status < 500
                        && refusal.status != 429
                        && !matches!(
                            refusal.kind,
                            ErrorKind::TokenRefused | ErrorKind::ClaimsChallenge
                        ) =>
                {
                    None
                }
                _ => {
                    self.failed = Some(error.to_string());
                    return Err(Why::Failed(error.to_string()));
                }
            },
        };
        self.names.insert(id, named.clone());
        Ok(named)
    }

    /// The members or the owners of one group, as Graph lists them.
    async fn one(&mut self, env: &mut Env, session: &Session, claim: Claim) -> Result<One, Why> {
        if let Some(known) = self.read.get(&claim) {
            return known.clone();
        }
        // What was not asked may be asked for another group.
        if let Some(why) = self.gate() {
            return Err(why);
        }
        self.asked += 1;
        let one = self.ask(env, session, claim).await;
        self.read.insert(claim, one.clone());
        one
    }

    async fn ask(&mut self, env: &mut Env, session: &Session, claim: Claim) -> Result<One, Why> {
        let named = self.named(env, session, claim.id).await?;
        let transport = &session.transport;
        let listing = graph::directory_people(transport, claim, MOST_PEOPLE, &mut env.stderr).await;
        let part = claim.part.as_str();
        let hides = named.as_ref().and_then(|named| named.hidden) == Some(true);
        let listing = match listing {
            Ok(listing) => listing,
            // What the group said of itself stays: it has people, and they
            // are hidden.
            Err(error)
                if hides
                    && error
                        .api()
                        .is_some_and(|refusal| refusal.kind == ErrorKind::AccessDenied) =>
            {
                let code = error.api().map(|refusal| refusal.code.clone());
                return Ok(One {
                    name: named.and_then(|named| named.name),
                    entries: Vec::new(),
                    partial: vec![format!(
                        "it hides who is in it, and Microsoft Graph refused to list its {part} \
                         ({}): that takes the permission Member.Read.Hidden, and spo does not \
                         ask for it",
                        code.unwrap_or_default()
                    )],
                    doubts: Vec::new(),
                    no_total: false,
                });
            }
            Err(error) => {
                let hides = named.as_ref().and_then(|named| named.hidden);
                return Err(self.judge(&error, claim.part, hides));
            }
        };
        let (mut partial, mut doubts) = (Vec::new(), Vec::new());
        // What ends the lookup on the first page ends it on a later one: a
        // refused sign-in, a busy or broken server, or no answer at all. What
        // came before is kept.
        let ends = match listing.stopped_by {
            Some(Stop::Refused(kind, status)) => {
                matches!(kind, ErrorKind::TokenRefused | ErrorKind::ClaimsChallenge)
                    || status == 429
                    || status >= 500
            }
            Some(Stop::Unanswered) => true,
            None => false,
        };
        if ends {
            self.failed = listing.stopped.clone();
        }
        if listing.limited {
            partial.push(format!(
                "it has more than {MOST_PEOPLE} {part}, and the rest were not read"
            ));
        }
        partial.extend(listing.stopped.clone());
        let entries: Vec<Entry> = listing.items.iter().filter_map(Entry::read).collect();
        // The transport believes a count only when no entry came twice, and
        // a list that it does not call counted is not known to be whole.
        let mut ids = BTreeSet::new();
        let twice = entries
            .iter()
            .filter(|entry| !ids.insert(entry.id.to_lowercase()))
            .count();
        let no_total = listing.no_total();
        if twice > 0 {
            doubts.push(format!(
                "Microsoft Graph sent {twice} of its {part} twice, so its count does not show \
                 that all of them came"
            ));
        } else if no_total {
            doubts.push(format!(
                "Microsoft Graph sent the list of its {part} to the end and gave no count to \
                 compare, so whether one is missing is not known"
            ));
        }
        let withheld = named.as_ref().is_some_and(Named::is_withheld);
        match named.as_ref().and_then(|named| named.hidden) {
            Some(true) => partial.push(
                "it hides who is in it, which takes the permission Member.Read.Hidden, and spo \
                 does not ask for that"
                    .to_owned(),
            ),
            Some(false) => {}
            // Graph answered for the group and kept its properties back: no
            // name, and nothing on whether it hides anybody.
            None if withheld => doubts.push(format!(
                "Microsoft Graph did not send this sign-in the group's name or whether it hides \
                 its {part}, so {}: Microsoft documents {FOR_THE_GROUP} for reading the group \
                 itself",
                match entries.is_empty() {
                    true => format!("that it named no {part} does not show that it has none"),
                    false => "those that came may not be all".to_owned(),
                }
            )),
            // Those that came may be the ones that Graph did not leave out.
            None if entries.is_empty() => doubts.push(format!(
                "Microsoft Graph named no {part}, and did not say whether the group hides them"
            )),
            None => doubts.push(format!(
                "Microsoft Graph did not say whether the group hides some of its {part}"
            )),
        }
        Ok(One {
            name: named.and_then(|named| named.name),
            entries,
            partial,
            doubts,
            no_total: no_total || twice > 0,
        })
    }

    /// Who is in a group, those in the groups inside it included. Asked once
    /// in a command.
    pub async fn look(&mut self, env: &mut Env, session: &Session, claim: Claim) -> Looked {
        if let Some(known) = self.done.get(&claim) {
            return known.clone();
        }
        if self.lacks_permission() && !self.said {
            self.said = true;
            session.transport.note(
                &mut env.stderr,
                &format!(
                    "not asking who is in groups of the directory: the token for Microsoft Graph \
                     does not hold {}",
                    GRAPH_DIRECTORY[0]
                ),
            );
        }
        let mut looked = Looked::new(claim);
        let mut queue = VecDeque::from([(claim, Vec::<String>::new())]);
        let mut groups = BTreeSet::from([claim.id]);
        let mut people = BTreeSet::new();
        let (mut unsaid, mut too_deep) = (0, false);
        while let Some((group, path)) = queue.pop_front() {
            let top = path.is_empty();
            let one = match self.one(env, session, group).await {
                Ok(one) => one,
                Err(why) if top => {
                    // What the group answered for itself stays, though the
                    // list of its people did not come.
                    if let Some(Some(named)) = self.names.get(&group.id) {
                        looked.name_sent = Some(named.name.is_some());
                        looked.name = named.name.clone();
                    }
                    looked.unknown = Some(why);
                    break;
                }
                Err(why) => {
                    looked.partial.push(format!(
                        "the group \"{}\" inside it: {}",
                        path.join(" > "),
                        why.sentence()
                    ));
                    continue;
                }
            };
            if top {
                looked.name_sent = Some(one.name.is_some());
                looked.name = one.name;
            }
            let of = |reason: String| match top {
                true => reason,
                false => format!("the group \"{}\" inside it: {reason}", path.join(" > ")),
            };
            looked.partial.extend(one.partial.into_iter().map(of));
            looked.doubts.extend(one.doubts.into_iter().map(of));
            looked.no_total |= one.no_total;
            for entry in one.entries {
                match &entry.kind {
                    Kind::User => {
                        // An id is the same in capitals.
                        if people.insert(entry.id.to_lowercase()) {
                            looked.people.push(Inside {
                                who: entry,
                                through: path.clone(),
                            });
                        }
                    }
                    // Only the members of a group can be groups.
                    Kind::Group if group.part == Part::Members => {
                        let Ok(id) = Uuid::parse_str(&entry.id) else {
                            unsaid += 1;
                            continue;
                        };
                        // Seen already, by another way or in a circle.
                        if !groups.insert(id) {
                            continue;
                        }
                        if path.len() >= MOST_DEPTH {
                            too_deep = true;
                            continue;
                        }
                        let mut path = path.clone();
                        path.push(entry.name.clone().unwrap_or_else(|| entry.id.clone()));
                        let inner = Claim {
                            id,
                            part: Part::Members,
                        };
                        queue.push_back((inner, path));
                    }
                    Kind::Group | Kind::Other(_) => looked.others += 1,
                    Kind::Unsaid => unsaid += 1,
                }
            }
        }
        if too_deep {
            looked.partial.push(format!(
                "groups more than {MOST_DEPTH} levels inside it were not looked into"
            ));
        }
        if unsaid > 0 {
            looked.partial.push(format!(
                "Microsoft Graph did not say what {unsaid} of its members are"
            ));
        }
        let unnamed = looked
            .people
            .iter()
            .filter(|one| one.who.is_unnamed())
            .count();
        if unnamed > 0 {
            let lacks = match self.users_held {
                Some(false) => format!("this sign-in does not hold {}", GRAPH_USERS[0]),
                _ => format!("which takes {}", GRAPH_USERS[0]),
            };
            looked.doubts.push(format!(
                "Microsoft Graph gave only an id for {unnamed} of the people in it, and not who \
                 they are: {lacks}"
            ));
        }
        if let Some(sent) = looked.user_fields() {
            session.transport.note(
                &mut env.stderr,
                &format!(
                    "directory group {}: Microsoft Graph {} userType and accountEnabled for the \
                     people in it",
                    claim.id,
                    if sent { "sent" } else { "did not send" }
                ),
            );
        }
        self.done.insert(claim, looked.clone());
        looked
    }
}
