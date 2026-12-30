//! `access show`, `access mine` and `access broken`. `access_write.rs` has the
//! commands that write.

use std::io::Write;

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::access_write::{self, GrantArgs, InheritanceArgs, RevokeArgs};
use super::file::Target;
use super::outside::{self, OutsideArgs};
use super::people::{self, PeopleArgs};
use super::{cell, deliver, yes_no, Completeness, Human, Session, NO_TOTAL};
use crate::capability::{scope_holds, Need, SHAREPOINT_ADMIN};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::model::access::{
    is_link, kind as principal_kind, Assignment, ClaimSettings, EveryoneClaim, Report, Via, Way,
};
use crate::model::directory::Claim;
use crate::model::group::Member;
use crate::model::list::List;
use crate::model::permission::PermissionMask;
use crate::model::wire::text;
use crate::odata::ODataField;
use crate::output::OutputOptions;
use crate::path::{Place, Typed};
use crate::routes::{ListRef, Securable};
use crate::safety::Approval;
use crate::surface::rest;

/// Reading who was given what takes full control in the token, and the right
/// on the site (Derived; `docs/api-notes.md`, "Which permission is enough").
const SHOW: Need = Need {
    sharepoint: SHAREPOINT_ADMIN,
    ..super::list::need("access show")
};

pub const NEEDS: &[Need] = &[
    SHOW,
    super::list::need("access mine"),
    super::list::need("access broken"),
    outside::OUTSIDE,
    people::PEOPLE,
    access_write::GRANT,
    access_write::REVOKE,
    access_write::BREAK,
    access_write::RESTORE,
];

/// These take a sharing link or a path with `--library` too, and find what it
/// names through Graph (`file::place`). `access broken` takes a site only.
pub const TAKES_ANY_TARGET: &[&str] = &[
    "access show",
    "access mine",
    "access grant",
    "access revoke",
    "access break-inheritance",
    "access restore-inheritance",
];

/// The long help of `spo access`: which command answers which question.
pub const ABOUT: &str = "\
Show who may do what, give and take away roles, and break or restore inheritance.

Which command answers \"who can get in?\":
  Whom SharePoint lists on a target              spo access show TARGET
    and those with Limited Access as well        spo access show TARGET --include-limited
  The people inside groups of the directory      spo access people SITE
  People from outside the organisation           spo access outside SITE
  Who made the sharing links, and when           spo link made SITE
  My own rights                                  spo access mine TARGET
  Who is in one SharePoint group                 spo group members SITE GROUP
  The administrators of the site                 spo site admins SITE
  The same, as an administrator of the tenant    spo admin site admins SITE

'access show' lists a security group or Microsoft 365 group as one entry. \
'access people' names the people in such groups, for those that have a role \
on the site itself, are in a SharePoint group with one, or administer the site.";

/// Who may read permissions, for the help of `access show`, `access outside`
/// and `access people`: their `Need`s say the same as data.
const WHO_MAY_RUN: &str = "\
Who may run it: three separate things are needed. The account itself must be \
allowed to see permissions on the site, as an owner of the site is; \
SharePoint refuses an account that is not, an ordinary member included, with \
403. The app that spo signs in through must have been granted \
AllSites.FullControl for SharePoint (an app that signs in as itself: \
Sites.FullControl.All, or full control of the selected site). The access \
level of the sign-in ('spo auth login --access'; read, the default, is \
enough) decides which permissions for Microsoft Graph a person's sign-in \
asks for, and which commands spo agrees to run. It is not the account's \
rights on the site, and a higher level gives no more of them.";

/// The states of a group of the directory, as `Looked::state` in
/// `directory.rs` gives them.
const GROUP_STATES: &str = "\
With --json, each group has a 'state':
  read                 everybody in it was read, by name                exit 0
  maybe incomplete     nothing shows that those read are everybody,
                       or some came as ids without a name               exit 0
  incomplete           some are known to be missing or were not read    exit 4
  not known            no permission, or Microsoft Graph refused        exit 0
                       not a group of the directory that spo knows,
                       such as a distribution list: not asked           exit 0
                       the read failed, or spo had stopped asking       exit 4
  not found or hidden  Microsoft Graph answered 'not found'             exit 0
'reasons' says why. Any state but 'read' keeps outcome.complete from being \
true: it is null with exit code 0, and false with exit code 4.";

fn show_about() -> String {
    format!("{SHOW_ABOUT}\n\n{WHO_MAY_RUN}")
}

fn outside_about() -> String {
    format!("{}\n\n{WHO_MAY_RUN}", outside::ABOUT)
}

/// The text of `people.rs`, and what is added here.
fn people_about() -> String {
    format!("{}\n\n{GROUP_STATES}\n\n{WHO_MAY_RUN}", people::ABOUT)
}

const SHOW_ABOUT: &str = "\
Show who can reach a site, library, folder, file or list: their rights, every \
way by which those reach them (given directly, through a SharePoint group, \
through a sharing link, or as an administrator of the site), and where the \
permissions are defined.

A security group or Microsoft 365 group is shown as one entry; the people in \
it are not. A sharing link is an entry of its own, which says who can use it, \
beside the people whom SharePoint lists for it; 'spo link list' shows more. Limited Access, which sharing one item leaves on what holds it, \
is left out unless --include-limited is given.

SharePoint may leave out administrators when it does not treat the sign-in \
as one. When a part could not be read, the command says which and exits 4. A \
policy can still refuse somebody who is shown here.";

#[derive(Debug, Clone, Subcommand)]
pub enum AccessCommand {
    #[command(
        about = "Show who can reach a site, library, folder, file or list, and how",
        long_about = show_about(),
        after_help = "\
Examples:
  spo access show /sites/finance
  spo access show '/sites/finance/Shared Documents/Q1 report.xlsx' --json
  spo access show /sites/finance/Lists/Tasks/91_.000"
    )]
    Show(AccessShow),
    #[command(
        about = "Show your own effective permissions on a site, library, folder, file or list",
        long_about = "\
Show what SharePoint says the signed-in account may do on a site, library, \
folder, file or list, whichever way that permission reaches it. SharePoint \
answers for the sign-in: the account itself can be allowed more than spo was \
granted.

A policy can still refuse what a permission allows: a locked site, \
Conditional Access, a sensitivity label or Restricted Access Control.",
        after_help = "\
Examples:
  spo access mine /sites/finance
  spo access mine '/sites/finance/Shared Documents/Q1 report.xlsx'
  spo access mine --site /sites/finance --library Documents --path 2026 --json"
    )]
    Mine(AccessMine),
    #[command(
        about = "Find what has permissions of its own in a site",
        long_about = "\
Find the lists, folders, files and rows of a site that have stopped \
following the permissions of what holds them. Sharing one file or folder \
can do that as well. The site itself is shown too when it has permissions of \
its own, as a top-level site does.

The command reads every row of every list that is not hidden, 500 at a \
time, so a large site takes minutes. Name one list with --list to read only \
that. It does not look into subsites.

SharePoint leaves out, without a word, what the account may not see. The \
command exits 4 when a list holds more rows than SharePoint sent. It also \
does so for a whole site unless SharePoint treats the sign-in as an \
administrator of it, because whole lists could be missing.",
        after_help = "\
Examples:
  spo access broken /sites/finance
  spo access broken /sites/finance --list Documents --json"
    )]
    Broken(AccessBroken),
    #[command(
        about = "Show what of a site is open to people outside the organisation",
        long_about = outside_about(),
        after_help = "\
Examples:
  spo access outside /sites/finance
  spo access outside /sites/finance --include-organization --json"
    )]
    Outside(OutsideArgs),
    #[command(
        about = "Show the people who get into a site through a group of the directory",
        long_about = people_about(),
        after_help = "\
Examples:
  spo access people /sites/finance
  spo access people /sites/finance --json"
    )]
    People(PeopleArgs),
    #[command(
        about = "Give somebody a role on a site, library, folder, file or list",
        long_about = access_write::GRANT_ABOUT,
        after_help = "\
Examples:
  spo access grant '/sites/finance/Shared Documents/2026' --person sam@contoso.example --role Read --dry-run
  spo access grant /sites/finance --group \"Finance Visitors\" --role Read --yes --json"
    )]
    Grant(GrantArgs),
    #[command(
        about = "Take a role away from somebody",
        long_about = access_write::REVOKE_ABOUT,
        after_help = "\
Examples:
  spo access revoke '/sites/finance/Shared Documents/2026' --person sam@contoso.example --dry-run
  spo access revoke /sites/finance --group \"Finance Visitors\" --role Read --yes --json"
    )]
    Revoke(RevokeArgs),
    #[command(
        about = "Give a library, list, folder or file permissions of its own",
        long_about = access_write::BREAK_ABOUT,
        after_help = "\
Examples:
  spo access break-inheritance '/sites/finance/Shared Documents/2026' --dry-run"
    )]
    BreakInheritance(InheritanceArgs),
    #[command(
        about = "Make a library, list, folder or file follow the permissions above again",
        long_about = access_write::RESTORE_ABOUT,
        after_help = "\
Examples:
  spo access restore-inheritance '/sites/finance/Shared Documents/2026' --dry-run"
    )]
    RestoreInheritance(InheritanceArgs),
}

#[derive(Debug, Clone, Args)]
pub struct AccessShow {
    #[command(flatten)]
    target: super::file::TargetArgs,
    #[arg(long, help = "Show Limited Access as well")]
    include_limited: bool,
}

#[derive(Debug, Clone, Args)]
pub struct AccessBroken {
    #[arg(value_name = "SITE", help = "Address or path of a site or subsite")]
    site: String,
    #[arg(
        long,
        value_name = "LIST",
        help = "Read only this list or library, by its exact title or its id"
    )]
    list: Option<String>,
    #[arg(long, help = "Read hidden lists as well")]
    include_hidden: bool,
}

pub enum Ready {
    Show {
        target: Target,
        limited: bool,
    },
    Mine(Target),
    Write(access_write::Ready),
    Outside(outside::Ready),
    People(people::Ready),
    Broken {
        site: Typed,
        list: Option<ListRef>,
        hidden: bool,
    },
}

#[derive(Debug, Clone, Args)]
pub struct AccessMine {
    #[command(flatten)]
    target: super::file::TargetArgs,
}

impl AccessCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Show(_) => "access show",
            Self::Mine(_) => "access mine",
            Self::Broken(_) => "access broken",
            Self::Outside(_) => outside::OUTSIDE.command,
            Self::People(_) => people::PEOPLE.command,
            Self::Grant(_) => access_write::GRANT.command,
            Self::Revoke(_) => access_write::REVOKE.command,
            Self::BreakInheritance(_) => access_write::BREAK.command,
            Self::RestoreInheritance(_) => access_write::RESTORE.command,
        }
    }

    pub fn check(self) -> Result<Ready> {
        Ok(match self {
            Self::Show(show) => Ready::Show {
                target: show.target.check()?,
                limited: show.include_limited,
            },
            Self::Mine(mine) => Ready::Mine(mine.target.check()?),
            Self::Grant(args) => Ready::Write(args.check()?),
            Self::Revoke(args) => Ready::Write(args.check()?),
            Self::BreakInheritance(args) => Ready::Write(args.check(false)?),
            Self::RestoreInheritance(args) => Ready::Write(args.check(true)?),
            Self::Outside(args) => Ready::Outside(args.check()?),
            Self::People(args) => Ready::People(args.check()?),
            Self::Broken(args) => Ready::Broken {
                site: Typed::parse("SITE", &args.site)?.site("SITE")?,
                list: args.list.as_deref().map(ListRef::parse).transpose()?,
                hidden: args.include_hidden,
            },
        })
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
        match self {
            Self::Write(ready) => ready.run(env, options, session, approval).await,
            Self::Show { target, limited } => show(env, options, session, &target, limited).await,
            Self::Outside(ready) => ready.run(env, options, session).await,
            Self::People(ready) => ready.run(env, options, session).await,
            Self::Mine(target) => mine(env, options, session, &target).await,
            Self::Broken { site, list, hidden } => {
                broken(env, options, session, &site, list.as_ref(), hidden).await
            }
        }
    }
}

/// The permissions that `spo` knows and the mask lacks, for `access mine` and
/// `doctor --site`. Somebody with nearly everything is told what is missing.
/// `None` when nothing is, and when more than five are: for a reader the list
/// would be most of the names.
pub fn not_held(mask: PermissionMask) -> Option<String> {
    let missing = mask.missing();
    if mask.lacks_only_custom_pages() {
        Some(
            "AddAndCustomizePages. Everything else that spo knows is held. A site that does not \
             allow custom scripts takes this one from everybody"
                .to_owned(),
        )
    } else if !missing.is_empty() && missing.len() <= 5 {
        Some(missing.join(", "))
    } else {
        None
    }
}

/// A mask for output, with the raw halves: which numbers SharePoint sends
/// is one of the things the first live session records.
/// `everyKnownPermission` alone would leave a `false` unexplained: `missing`
/// has the permissions that `spo` knows and the mask lacks, and `unnamed` the
/// numbers of those that it holds and `spo` has no name for.
pub fn mask_json(mask: PermissionMask) -> Value {
    json!({
        "summary": mask.summary(),
        "names": mask.names(),
        "everyKnownPermission": mask.holds_every_known_permission(),
        "missing": mask.missing(),
        "unnamed": mask.unnamed(),
        "high": mask.high().to_string(),
        "low": mask.low().to_string(),
    })
}

/// The caller's permissions on `place`, and what kind of thing it is.
pub async fn permissions(
    env: &mut Env,
    session: &Session,
    place: &Place,
) -> Result<(Place, Securable, PermissionMask)> {
    let web = rest::web_of(&session.transport, place, &mut env.stderr)
        .await
        .map_err(|error| error.context("finding the site that holds the target"))?;
    let kinds: &[Securable] = if place
        .path
        .below(&web.path)
        .is_some_and(|rest| rest.is_empty())
    {
        &[Securable::Web]
    } else {
        // SharePoint has no route that takes any of the three.
        &[Securable::File, Securable::Folder, Securable::List]
    };
    let mut last = None;
    for kind in kinds {
        match rest::my_permissions(
            &session.transport,
            &web,
            *kind,
            &place.path,
            &mut env.stderr,
        )
        .await
        {
            Ok(mask) => return Ok((web, *kind, mask)),
            Err(error) => {
                // "Not a file" arrives as not found, or as a success with
                // nothing in it.
                let go_on = error
                    .api()
                    .is_none_or(|e| e.kind == ErrorKind::NotFoundOrHidden || e.status == 400)
                    && matches!(
                        error,
                        SpoError::Api(_) | SpoError::Message(_) | SpoError::TooLarge(..)
                    );
                if !go_on {
                    return Err(error);
                }
                // The first real refusal says most; a later one replaces
                // only an unreadable answer.
                if last
                    .as_ref()
                    .is_none_or(|kept: &SpoError| kept.api().is_none())
                {
                    last = Some(error);
                }
            }
        }
    }
    Err(last.unwrap_or_else(|| SpoError::message("the target has no permissions to read")))
}

pub fn kind_name(kind: Securable) -> &'static str {
    match kind {
        Securable::Web => "site",
        Securable::File => "file",
        Securable::Folder => "folder",
        Securable::List => "list",
    }
}

/// The same, but SharePoint gives each row of a list as a file with a name
/// such as `91_.000` (Observed). A library can hold a file of that name, so
/// a list that is not below `Lists` has its rows called files.
pub fn kind_at(kind: Securable, place: &Place) -> &'static str {
    let row = |name: &str| {
        name.strip_suffix("_.000")
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
    };
    // The row is in a list, which is in `Lists`.
    let parts: Vec<&str> = place.path.segments().collect();
    let in_lists = parts
        .iter()
        .rev()
        .skip(2)
        .any(|part| part.eq_ignore_ascii_case("lists"));
    match kind {
        Securable::File if in_lists && place.path.name().is_some_and(row) => "row",
        kind => kind_name(kind),
    }
}

/// What `FirstUniqueAncestorSecurableObject` is. It has no kind of its own in
/// an answer without metadata, so its properties tell.
fn defined_at(value: &Value) -> Value {
    let kind = if value.get("BaseTemplate").is_some() {
        "list"
    } else if value.get("WebTemplate").is_some() {
        "site"
    } else if value.get("FileSystemObjectType").is_some() {
        match value.get("FileSystemObjectType").and_then(Value::as_i64) {
            Some(1) => "folder",
            _ => "file or row",
        }
    } else {
        "unknown"
    };
    json!({
        "type": kind,
        "title": text(value, &["Title"]),
        "path": text(value, &["ServerRelativeUrl"]),
        "id": value.get("Id").cloned().unwrap_or_default(),
    })
}

async fn show(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &Target,
    limited: bool,
) -> Result<Outcome> {
    const HEADERS: &[&str] = &["NAME", "TYPE", "RIGHTS", "HOW", "LOGIN"];
    crate::output::selected_indices(&options.select, HEADERS)?;
    let place = super::file::place(env, session, target).await?;
    let (web, on, _) = permissions(env, session, &place).await?;
    let transport = &session.transport;
    let path = &place.path;
    // Refused here, there is nothing to show.
    let listing = rest::assignments(transport, &web, on, path, &mut env.stderr).await?;
    // Who was given what, who is in each group and who administers the site
    // each come as a list without a total. One that ended so is enough.
    let mut no_total = listing.no_total();
    let mut reasons: Vec<String> = listing.stopped.into_iter().collect();
    let own = rest::inheritance(transport, &web, on, path, &mut env.stderr).await;
    let own = match own {
        Ok(Some(own)) => Some(own),
        Ok(None) => {
            reasons.push("SharePoint did not say whether it has permissions of its own".to_owned());
            None
        }
        Err(error) => {
            reasons.push(format!(
                "whether it has permissions of its own could not be read: {error}"
            ));
            None
        }
    };
    let above = if own == Some(false) {
        match rest::defined_at(transport, &web, on, path, &mut env.stderr).await {
            Ok(value) => {
                let above = defined_at(&value);
                let named = ["title", "path", "id"]
                    .iter()
                    .any(|key| !above[*key].is_null());
                if above["type"] == "unknown" || !named {
                    reasons.push(
                        "SharePoint named where its permissions are defined in a form this tool \
                         does not know"
                            .to_owned(),
                    );
                }
                Some(above)
            }
            Err(error) => {
                reasons.push(format!(
                    "where its permissions are defined could not be read: {error}"
                ));
                None
            }
        }
    } else {
        None
    };

    let mut report = Report::default();
    let mut groups = Vec::new();
    let (mut hidden, mut unread) = (0, 0);
    // Whether a person is shown with Limited Access and nothing else.
    let mut only_limited = false;
    let mut stopped = false;
    for value in &listing.items {
        let Some(assignment) = Assignment::read(value) else {
            unread += 1;
            continue;
        };
        let roles: Vec<String> = assignment
            .roles
            .iter()
            .filter(|role| limited || !role.limited)
            .map(|role| role.name.clone())
            .collect();
        if roles.is_empty() {
            hidden += 1;
            continue;
        }
        let member = &assignment.member;
        only_limited |= member.kind() == "user" && assignment.roles.iter().all(|role| role.limited);
        if member.kind() != "SharePoint group" {
            let way = Way {
                via: Via::Direct,
                group: None,
                roles,
            };
            report.add(member, way);
            continue;
        }
        let via = if is_link(member) {
            Via::Link
        } else {
            Via::Group
        };
        // Everybody who holds a link can use it, whoever has done so yet.
        if via == Via::Link {
            let way = Way {
                via,
                group: None,
                roles: roles.clone(),
            };
            report.add(member, way);
        }
        let people = match member.id {
            Some(id) if !stopped => rest::members(transport, &web, id, &mut env.stderr).await,
            Some(_) => Err(SpoError::message("not asked, after the failure before")),
            None => Err(SpoError::message("SharePoint gave no id for the group")),
        };
        let count = match people {
            Ok(people) => {
                no_total |= people.no_total();
                if let Some(stopped) = &people.stopped {
                    reasons.push(format!(
                        "the group \"{}\" was not read to the end: {stopped}",
                        cell(&member.title)
                    ));
                }
                for person in &people.items {
                    let way = Way {
                        via,
                        group: member.title.clone(),
                        roles: roles.clone(),
                    };
                    report.add(&Member::read(person), way);
                }
                Some(people.items.len())
            }
            Err(error) => {
                reasons.push(format!(
                    "who is in the group \"{}\" could not be read: {error}",
                    cell(&member.title)
                ));
                // The next one would only fail the same way.
                stopped |= !about_one_list(&error);
                // The group stands for the people in it.
                if via == Via::Group {
                    let way = Way {
                        via: Via::Direct,
                        group: None,
                        roles: roles.clone(),
                    };
                    report.add(member, way);
                }
                None
            }
        };
        groups.push(json!({
            "id": member.id,
            "title": member.title,
            "sharingLink": via == Via::Link,
            "roles": roles,
            "memberCount": count,
        }));
    }
    if unread > 0 {
        reasons.push(format!(
            "{unread} entries do not say who was given what in a form this tool knows"
        ));
    }

    let admins = match super::site::administrators(env, session, &web).await {
        Ok((admins, doubts, untold)) => {
            no_total |= untold;
            reasons.extend(doubts);
            admins
        }
        Err(error) => {
            reasons.push(format!(
                "who administers the site could not be read: {error}"
            ));
            Vec::new()
        }
    };
    for admin in &admins {
        let way = Way {
            via: Via::SiteAdmin,
            group: None,
            roles: vec!["Full Control".to_owned()],
        };
        report.add(admin, way);
    }

    let hosts = session.hosts()?;
    let rows = report
        .reachers
        .iter()
        .map(|reacher| {
            let ways: Vec<String> = reacher
                .ways
                .iter()
                .map(|way| match &way.group {
                    Some(group) if way.via == Via::Group => format!("group {group}"),
                    _ => way.via.as_str().to_owned(),
                })
                .collect();
            vec![
                cell(&reacher.who.title),
                principal_kind(&reacher.who).to_owned(),
                reacher.roles().join(", "),
                ways.join("; "),
                cell(&reacher.who.login),
            ]
        })
        .collect();
    let defined = match (&own, &above) {
        (Some(true), _) => "here".to_owned(),
        (_, Some(above)) => format!(
            "{} {}",
            text(above, &["type"]).unwrap_or_default(),
            text(above, &["path"])
                .or_else(|| text(above, &["title"]))
                .unwrap_or_default()
        ),
        _ => "unknown".to_owned(),
    };
    let mut about = vec![
        ("Site", web.address(hosts)),
        (
            "Target",
            format!("{} ({})", place.path, kind_at(on, &place)),
        ),
        ("Permissions defined", defined),
    ];
    if hidden > 0 {
        about.push((
            "Limited Access only",
            format!("{hidden} entries, not shown"),
        ));
    }
    about.extend(everyone_lines(
        report.reachers.iter().map(|reacher| &reacher.who),
    ));
    let count = report.reachers.len();
    // Only then is there a group that `access people` could look into.
    let in_directory = report
        .reachers
        .iter()
        .any(|reacher| Claim::of(&reacher.who).is_some());
    let results = json!({
        "site": web.address(hosts),
        "path": place.path.as_str(),
        "type": kind_at(on, &place),
        "ownPermissions": own,
        "definedAt": above,
        "limitedAccessNotShown": hidden,
        "principals": report.reachers.iter().map(|one| one.to_json()).collect::<Vec<_>>(),
        "groups": groups,
    });
    deliver(
        env,
        options,
        results,
        count,
        &Completeness {
            reasons,
            note: Some(match (in_directory, only_limited) {
                (true, true) => LIMITED_MAY_BE_INSIDE,
                (true, false) => INSIDE_LISTED_ELSEWHERE,
                (false, _) => INSIDE_NOT_SHOWN,
            }),
            unknown: no_total.then_some(NO_TOTAL),
            ..Completeness::default()
        },
        Human::Table {
            about,
            headers: HEADERS,
            rows,
        },
    )
}

/// The note of `access show`.
const INSIDE_NOT_SHOWN: &str =
    "the people inside a security group or Microsoft 365 group are not shown, and a policy can \
still refuse somebody who is";
/// The same, when one of those shown is such a group.
const INSIDE_LISTED_ELSEWHERE: &str =
    "the people inside a security group or Microsoft 365 group are not shown, and a policy can \
still refuse somebody who is. 'spo access people <site>' lists who is in the groups of the \
directory that have access to the site itself, when the sign-in may ask Microsoft Graph";

/// The same, when somebody is shown with only Limited Access as well: that
/// was read as "no access", and they may get in through such a group. Nothing
/// here says that they do.
const LIMITED_MAY_BE_INSIDE: &str =
    "the people inside a security group or Microsoft 365 group are not shown, and a policy can \
still refuse somebody who is. 'spo access people <site>' lists who is in the groups of the \
directory that have access to the site itself, when the sign-in may ask Microsoft Graph. \
Somebody who is shown with only Limited Access here may have access through such a group: \
Limited Access alone says neither that they have it nor that they do not";

/// A line above a table for each claim in it that stands for everybody,
/// with what is known of guests. No command reads the setting of the tenant
/// that decides it, so each says that it was not read.
pub fn everyone_lines<'a>(
    members: impl Iterator<Item = &'a Member>,
) -> Vec<(&'static str, String)> {
    let mut claims: Vec<EveryoneClaim> = Vec::new();
    for claim in members.filter_map(EveryoneClaim::of_member) {
        if claim.setting().is_some() && !claims.contains(&claim) {
            claims.push(claim);
        }
    }
    claims
        .into_iter()
        .map(|claim| {
            let label = match claim {
                EveryoneClaim::Everyone | EveryoneClaim::ExceptExternal => "Everyone",
                EveryoneClaim::AllUsersWindows => "All users (windows)",
                EveryoneClaim::AllUsersForms => "All users (forms)",
            };
            (label, claim.describe(&ClaimSettings::NOT_READ))
        })
        .collect()
}

async fn mine(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &Target,
) -> Result<Outcome> {
    let place = super::file::place(env, session, target).await?;
    let (web, kind, mask) = permissions(env, session, &place).await?;
    let mut completeness = Completeness::default();
    let user = match rest::current_user(&session.transport, &web, &mut env.stderr).await {
        Ok(user) => user,
        Err(error) => {
            completeness.reasons.push(format!(
                "who SharePoint takes you for could not be read: {error}"
            ));
            Value::Null
        }
    };
    let hosts = session.hosts()?;
    // SharePoint also says no to an administrator whose token lacks full
    // control, so without it a no is not known to be one.
    let credential = session.provider.credential().await;
    let scope = credential.scope(web.resource).unwrap_or_default();
    let full = scope_holds(scope, SHAREPOINT_ADMIN, credential.is_app()) == Some(true);
    let site_admin = user
        .get("IsSiteAdmin")
        .and_then(Value::as_bool)
        .filter(|admin| *admin || full);
    if rest::is_nobody(&user) {
        completeness.reasons.push(
            "SharePoint has no record of you on this site, so it did not name you".to_owned(),
        );
    }
    if !full && site_admin != Some(true) {
        completeness.note = Some(
            "this is what SharePoint allows this sign-in; the account itself can be allowed more \
             than spo was granted, and can be an administrator of the site",
        );
    }
    let kind = kind_at(kind, &place);
    let login = text(&user, &["LoginName"]);
    let results = json!({
        "site": web.address(hosts),
        "path": place.path.as_str(),
        "type": kind,
        "loginName": login,
        "siteAdmin": site_admin,
        "permissions": mask_json(mask),
    });
    let mut fields = vec![
        ("Site", web.address(hosts)),
        ("Target", format!("{} ({kind})", place.path)),
        ("You are", login.unwrap_or_else(|| "unknown".to_owned())),
        ("Site admin", yes_no(site_admin)),
        ("You can", mask.summary().to_owned()),
        ("Permissions", mask.names().join(", ")),
    ];
    if let Some(missing) = not_held(mask) {
        fields.push(("Not held", missing));
    }
    fields.push(("Mask", format!("High {}, Low {}", mask.high(), mask.low())));
    deliver(
        env,
        options,
        results,
        1,
        &completeness,
        Human::Fields(fields),
    )
}

/// Something with permissions of its own.
pub(super) struct Own {
    pub kind: &'static str,
    pub path: Option<String>,
    pub list: Option<String>,
    pub id: Option<u64>,
    /// The list that a row is in, to ask for more about it.
    pub within: Option<ListRef>,
}

impl Own {
    fn to_json(&self) -> Value {
        json!({"type": self.kind, "path": self.path, "list": self.list, "id": self.id})
    }
}

/// What reading one site found, and what it could not tell.
#[derive(Default)]
pub(super) struct Scan {
    pub found: Vec<Own>,
    pub reasons: Vec<String>,
    /// Lists that count more rows than SharePoint sent, each with what it
    /// counted and what came.
    short: Vec<String>,
    /// Whether SharePoint treats the sign-in as an administrator of the
    /// site, when that was read.
    admin: Option<bool>,
    /// How many things came without a clear yes or no.
    unsaid: usize,
    /// Whether it stopped for something that would only happen again.
    pub halted: bool,
}

impl Scan {
    fn add(&mut self, value: &Value, own: Own) {
        match value.get(rest::UNIQUE).and_then(Value::as_bool) {
            Some(true) => self.found.push(own),
            Some(false) => {}
            None => self.unsaid += 1,
        }
    }

    async fn rows(
        &mut self,
        env: &mut Env,
        session: &Session,
        place: &Place,
        list: &List,
        fields: &[ODataField],
    ) -> Result<()> {
        let listing = rest::rows(
            &session.transport,
            place,
            list.reference()?,
            &rest::RowQuery {
                fields,
                library: list.is_library(),
                filter: None,
                limit: None,
            },
            &mut env.stderr,
        )
        .await?;
        let title = cell(&list.title);
        for row in &listing.items {
            let kind = match row.get("FileSystemObjectType").and_then(Value::as_i64) {
                Some(1) => "folder",
                Some(0) if list.is_library() => "file",
                _ => "row",
            };
            self.add(
                row,
                Own {
                    kind,
                    path: text(row, &["FileRef"]),
                    list: list.title.clone(),
                    id: row.get("Id").and_then(Value::as_u64),
                    within: Some(list.reference()?),
                },
            );
        }
        let sent = listing.distinct_rows();
        if let Some(stopped) = &listing.stopped {
            self.reasons.push(format!("list \"{title}\": {stopped}"));
        } else if sent < listing.items.len() {
            self.reasons.push(format!(
                "list \"{title}\" changed while it was read; run the command again"
            ));
        } else if list.items.is_none() {
            self.reasons.push(format!(
                "SharePoint did not say how many rows the list \"{title}\" holds, so hidden ones \
                 would not be noticed"
            ));
        } else if let Some(now) =
            super::item::counted_more(env, session, place, list, sent as u64).await
        {
            // The count when it could not be read again is the first one.
            let counted = now.or(list.items).unwrap_or_default();
            self.short
                .push(format!("{title} (counts {counted}, {sent} came)"));
        }
        Ok(())
    }
}

/// Why the lists of a site may not be all: a whole one can be hidden, and no
/// count gives it away.
pub(super) async fn lists_left_out(
    env: &mut Env,
    session: &Session,
    place: &Place,
) -> Option<String> {
    administers(env, session, place).await.1
}

/// Whether SharePoint treats the sign-in as an administrator of the site,
/// and the reason of `lists_left_out`.
async fn administers(
    env: &mut Env,
    session: &Session,
    place: &Place,
) -> (Option<bool>, Option<String>) {
    let user = rest::current_user(&session.transport, place, &mut env.stderr).await;
    let admin = user
        .ok()
        .and_then(|user| user.get("IsSiteAdmin").and_then(Value::as_bool));
    let reason = match admin {
        Some(true) => None,
        Some(false) => Some(
            "SharePoint does not treat this sign-in as an administrator of the site, so it may \
             have left out whole lists; for an administrator of the site, that can mean that spo \
             was granted less than full control",
        ),
        _ => Some(
            "whether this account is an administrator of the site is not known; if it is not, \
             SharePoint may have left out whole lists",
        ),
    }
    .map(str::to_owned);
    (admin, reason)
}

/// Whether an error says something about one list, and not about the sign-in,
/// the connection or a busy server.
pub(super) fn about_one_list(error: &SpoError) -> bool {
    error
        .api()
        .is_some_and(|refusal| refused_for_one(refusal.kind, refusal.status))
}

/// The same for a refusal of which only the kind and the status are left.
pub(super) fn refused_for_one(kind: ErrorKind, status: u16) -> bool {
    matches!(
        kind,
        ErrorKind::AccessDenied | ErrorKind::NotFoundOrHidden | ErrorKind::ListViewThreshold
    ) || matches!(status, 400 | 500)
}

const HEADERS: &[&str] = &["TYPE", "PATH", "LIST", "ID"];

/// How many lists a reason names before it only counts them.
const NAMED: usize = 10;

/// Reads what has permissions of its own in a site, or in `only` one list.
pub(super) async fn scan(
    env: &mut Env,
    session: &Session,
    place: &Place,
    only: Option<&ListRef>,
    hidden: bool,
) -> Result<Scan> {
    let transport = &session.transport;
    let mut scan = Scan::default();
    let values = if let Some(asked) = only {
        let value = rest::list_with_inheritance(transport, place, asked, &mut env.stderr).await?;
        let answered = List::read(&value).reference()?;
        if matches!(asked, ListRef::Id(_)) && *asked != answered {
            return Err(SpoError::message(
                "SharePoint answered about another list; run the command again with --trace to \
                 record it",
            ));
        }
        vec![value]
    } else {
        let web = rest::own_permissions(transport, place, &mut env.stderr).await?;
        scan.add(
            &json!({ rest::UNIQUE: web }),
            Own {
                kind: "site",
                path: Some(place.path.as_str().to_owned()),
                list: None,
                id: None,
                within: None,
            },
        );
        let listing =
            rest::lists_with_inheritance(transport, place, hidden, &mut env.stderr).await?;
        scan.reasons.extend(listing.stopped);
        let (admin, left_out) = administers(env, session, place).await;
        scan.admin = admin;
        scan.reasons.extend(left_out);
        listing.items
    };
    let lists: Vec<(&Value, List)> = values
        .iter()
        .map(|value| (value, List::read(value)))
        .collect();
    let rows: u64 = lists.iter().filter_map(|(_, list)| list.items).sum();
    if env.stderr_is_terminal && rows > 5000 {
        writeln!(
            env.stderr,
            "note: reading {rows} rows in {} lists; this can take minutes",
            lists.len()
        )?;
    }
    let fields = ["FileRef", "FileSystemObjectType", rest::UNIQUE]
        .into_iter()
        .map(ODataField::parse)
        .collect::<Result<Vec<_>>>()?;
    let count = lists.len();
    for (done, (value, list)) in lists.iter().enumerate() {
        scan.add(
            value,
            Own {
                kind: list.kind(),
                path: list.path.clone(),
                list: list.title.clone(),
                id: None,
                within: None,
            },
        );
        if let Err(error) = scan.rows(env, session, place, list, &fields).await {
            scan.reasons.push(format!(
                "list \"{}\" could not be read: {error}",
                cell(&list.title)
            ));
            // Anything else would only happen again with the next list.
            if !about_one_list(&error) {
                scan.halted = true;
                if done + 1 < count {
                    scan.reasons.push(format!(
                        "stopped there, with {} lists not read",
                        count - done - 1
                    ));
                }
                break;
            }
        }
    }
    if !scan.short.is_empty() {
        let more = scan.short.len().saturating_sub(NAMED);
        // What was counted and what came, and no cause: the read asks for
        // every row and leaves none out itself, folders come with the rows
        // (Observed), and a list has counted more than it sent to an
        // administrator of its site (Observed, cause not known). Rows that the
        // account may not see are left out without a word (Observed), which
        // is not said of a sign-in that SharePoint calls an administrator.
        let cause = match scan.admin {
            Some(true) => {
                "Why is not known: SharePoint treats this sign-in as an administrator of the \
                 site, and a list has been seen to count more than it sends to one"
            }
            _ => {
                "Why is not known: SharePoint leaves out rows that the account may not see, \
                 without a word, and a list has also been seen to count more than it sends to \
                 an administrator of the site"
            }
        };
        scan.reasons.push(format!(
            "{} of {count} lists count more rows than SharePoint sent: {}{}. {cause}",
            scan.short.len(),
            scan.short[..scan.short.len() - more].join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        ));
    }
    if scan.unsaid > 0 {
        scan.reasons.push(format!(
            "for {} of the things read, SharePoint did not say whether they have permissions of \
             their own",
            scan.unsaid
        ));
    }
    Ok(scan)
}

async fn broken(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    site: &Typed,
    only: Option<&ListRef>,
    hidden: bool,
) -> Result<Outcome> {
    // Before minutes of reading, not after.
    crate::output::selected_indices(&options.select, HEADERS)?;
    let place = super::site::place(session, site)?;
    let scan = scan(env, session, &place, only, hidden).await?;
    let table = scan
        .found
        .iter()
        .map(|own| {
            vec![
                own.kind.to_owned(),
                cell(&own.path),
                cell(&own.list),
                cell(&own.id),
            ]
        })
        .collect();
    deliver(
        env,
        options,
        scan.found.iter().map(Own::to_json).collect(),
        scan.found.len(),
        // Totals are compared here: the rows of each list with its
        // `ItemCount` (`Scan::rows`), and `/lists` sends every list at once
        // (Observed, `docs/api-notes.md`).
        &Completeness {
            reasons: scan.reasons,
            note: Some(if only.is_some() {
                "only this list was read"
            } else if hidden {
                "subsites are not looked at"
            } else {
                "hidden lists and subsites are not looked at"
            }),
            ..Completeness::default()
        },
        Human::Table {
            about: vec![("Site", place.address(session.hosts()?))],
            headers: HEADERS,
            rows: table,
        },
    )
}
