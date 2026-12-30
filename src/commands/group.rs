//! `group list` and `group members`. `group_write.rs` has the commands that
//! write.

use clap::{Args, Subcommand};

use super::group_write::{self, MemberCommand};
use super::{cell, deliver, yes_no, Completeness, Human, Session, NO_TOTAL};
use crate::capability::Need;
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::model::group::{Group, Member};
use crate::output::OutputOptions;
use crate::path::{Place, Typed};
use crate::routes::GroupRef;
use crate::safety::Approval;
use crate::surface::rest;

pub const NEEDS: &[Need] = &[
    super::list::need("group list"),
    super::list::need("group members"),
    group_write::ADD,
    group_write::REMOVE,
];

#[derive(Debug, Clone, Subcommand)]
pub enum GroupCommand {
    #[command(
        about = "Show the SharePoint groups of a site",
        long_about = "\
Show the SharePoint groups of a site. They belong to the whole site \
collection, so a subsite shows the same ones. Microsoft 365 groups and \
security groups are not SharePoint groups, but they can be members of one. \
Access given to a person or group directly does not show here.",
        after_help = "\
Examples:
  spo group list /sites/finance
  spo group list /sites/finance --json"
    )]
    List(SiteArgs),
    #[command(
        about = "Show who is in a SharePoint group",
        long_about = "\
Show who is in a SharePoint group. A security group or Microsoft 365 group \
in it is one member; the people in that group are not shown.

A group can be set so that only its members see who is in it. SharePoint may \
then refuse you.

A GROUP that is a whole number is always taken as an id.",
        after_help = "\
Examples:
  spo group members /sites/finance \"Finance Owners\"
  spo group members /sites/finance 5 --json"
    )]
    Members(MembersArgs),
    #[command(about = "Add somebody to a SharePoint group, or remove them")]
    Member {
        #[command(subcommand)]
        command: MemberCommand,
    },
}

#[derive(Debug, Clone, Args)]
pub struct SiteArgs {
    #[arg(value_name = "SITE", help = "Address or path of a site or subsite")]
    site: String,
}

#[derive(Debug, Clone, Args)]
pub struct MembersArgs {
    #[command(flatten)]
    site: SiteArgs,
    #[arg(
        value_name = "GROUP",
        help = "Name of the group, exactly as 'spo group list' shows it, or its id"
    )]
    group: String,
}

pub enum Ready {
    List { site: Typed },
    Members { site: Typed, group: GroupRef },
    Write(group_write::Ready),
}

impl SiteArgs {
    fn check(&self) -> Result<Typed> {
        Typed::parse("SITE", &self.site)?.site("SITE")
    }
}

impl MembersArgs {
    pub fn check(&self) -> Result<(Typed, GroupRef)> {
        Ok((self.site.check()?, GroupRef::parse(&self.group)?))
    }
}

impl GroupCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::List(_) => "group list",
            Self::Members(_) => "group members",
            Self::Member { command } => command.name(),
        }
    }

    pub fn check(self) -> Result<Ready> {
        Ok(match self {
            Self::List(args) => Ready::List {
                site: args.check()?,
            },
            Self::Members(args) => {
                let (site, group) = args.check()?;
                Ready::Members { site, group }
            }
            Self::Member { command } => Ready::Write(command.check()?),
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
            Self::List { site } => groups(env, options, session, &site).await,
            Self::Members { site, group } => members(env, options, session, &site, &group).await,
        }
    }
}

async fn groups(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    site: &Typed,
) -> Result<Outcome> {
    let place = super::site::place(session, site)?;
    let listing = rest::groups(&session.transport, &place, &mut env.stderr).await?;
    let groups: Vec<Group> = listing.items.iter().map(Group::read).collect();
    let rows = groups
        .iter()
        .map(|group| {
            vec![
                cell(&group.title),
                cell(&group.owner),
                yes_no(group.members_only),
                cell(&group.description),
                cell(&group.id),
            ]
        })
        .collect();
    deliver(
        env,
        options,
        groups.iter().map(Group::to_json).collect(),
        groups.len(),
        // No total is compared: `/sitegroups` sends every group at once, far
        // past the usual page of 100 (Observed, `docs/api-notes.md`).
        &Completeness {
            reasons: listing.stopped.into_iter().collect(),
            ..Completeness::default()
        },
        Human::Table {
            about: vec![("Site", place.address(session.hosts()?))],
            headers: &["NAME", "OWNER", "MEMBERS ONLY", "DESCRIPTION", "ID"],
            rows,
        },
    )
}

/// The site and the group, which is the one that was asked for.
pub async fn open(
    env: &mut Env,
    session: &Session,
    site: &Typed,
    wanted: &GroupRef,
) -> Result<(Place, Group, u32)> {
    let place = super::site::place(session, site)?;
    let (group, id) = find(env, session, &place, wanted).await?;
    Ok((place, group, id))
}

/// A group of a site, which is the one that was asked for.
pub async fn find(
    env: &mut Env,
    session: &Session,
    place: &Place,
    wanted: &GroupRef,
) -> Result<(Group, u32)> {
    let transport = &session.transport;
    let group = rest::group(transport, place, wanted, &mut env.stderr).await?;
    let id = group
        .id
        .ok_or_else(|| SpoError::message("SharePoint's answer about the group lacks its id"))?;
    let same = match wanted {
        GroupRef::Id(asked) => *asked == id,
        // Letter case is SharePoint's to judge.
        GroupRef::Name(asked) => group
            .title
            .as_ref()
            .is_some_and(|title| title.trim().to_lowercase() == asked.to_lowercase()),
    };
    if !same {
        return Err(SpoError::message(
            "SharePoint answered about another group; run the command again with --trace to \
             record it",
        ));
    }
    Ok((group, id))
}

async fn members(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    site: &Typed,
    wanted: &GroupRef,
) -> Result<Outcome> {
    let (place, group, id) = open(env, session, site, wanted).await?;
    let transport = &session.transport;
    let listing = rest::members(transport, &place, id, &mut env.stderr).await?;
    let members: Vec<Member> = listing.items.iter().map(Member::read).collect();
    let rows = members
        .iter()
        .map(|member| {
            vec![
                cell(&member.title),
                member.kind().to_owned(),
                cell(&member.email),
                cell(&member.login),
                yes_no(member.site_admin),
                cell(&member.id),
            ]
        })
        .collect();
    let nested = members.iter().any(|member| member.kind() != "user");
    // That `/users` sends a large group at once is an Assumption.
    let unknown = listing.no_total().then_some(NO_TOTAL);
    deliver(
        env,
        options,
        members.iter().map(Member::to_json).collect(),
        members.len(),
        &Completeness {
            reasons: listing.stopped.into_iter().collect(),
            note: nested.then_some("the people inside a member that is a group are not shown"),
            unknown,
            ..Completeness::default()
        },
        Human::Table {
            about: vec![
                ("Site", place.address(session.hosts()?)),
                ("Group", cell(&group.title)),
            ],
            headers: &["NAME", "TYPE", "EMAIL", "LOGIN", "SITE ADMIN", "ID"],
            rows,
        },
    )
}
