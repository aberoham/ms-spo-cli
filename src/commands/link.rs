//! `link list`. `link_write.rs` has the commands that write.

use clap::{Args, Subcommand};
use jiff::Timestamp;

use super::file::{ids, locate, Target, TargetArgs};
use super::link_made::{self, MadeArgs};
use super::link_revoke_listed::{self, Listed, RevokeListed};
use super::link_write::{self, LinkCreate, LinkRevoke};
use super::{cell, deliver, yes_no, Completeness, Human, Session, NO_TOTAL_GRAPH};
use crate::capability::{Need, GRAPH_FILES, SHAREPOINT_READ};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::model::link::Link;
use crate::model::wire::Item;
use crate::output::{OutputFormat, OutputOptions};
use crate::path::{Named, Place, Typed};
use crate::safety::Approval;
use crate::surface::graph;
use crate::token::Access;

pub const NEEDS: &[Need] = &[
    Need {
        command: "link list",
        access: Access::Read,
        resources: &[Resource::Graph, Resource::Tenant],
        graph: GRAPH_FILES,
        sharepoint: SHAREPOINT_READ,
        role: None,
        per_site: true,
    },
    link_made::NEED,
    link_write::CREATE,
    link_write::REVOKE,
    link_revoke_listed::NEED,
];

#[derive(Debug, Clone, Subcommand)]
pub enum LinkCommand {
    #[command(
        about = "Show the sharing links of a file, folder or library",
        long_about = "\
Show the sharing links of a file, folder or library: what each allows, who \
can use it, and when it ends. A link on a folder above it can open it as \
well. The command marks those that Microsoft Graph says come from above, and \
does not look for others.

Somebody who does not own the item is shown only the links that apply to \
them. Unless you may manage the permissions of the item, the command says so \
and exits 4. Microsoft Graph does not say when a link was made or by whom: \
'spo link made' shows what the site records of that.

A link can be all that somebody needs to open the item. Take care where you \
put the output.",
        after_help = "\
Examples:
  spo link list '/sites/finance/Shared Documents/Q1 report.xlsx'
  spo link list --site /sites/finance --library Documents --path 2026 --json"
    )]
    List(LinkList),
    #[command(
        about = "Show when the sharing links of a site were made, and by whom",
        long_about = link_made::ABOUT,
        after_help = "\
Examples:
  spo link made /sites/finance
  spo link made /sites/finance --with-paths --json
  spo link made /sites/finance --json | jq '.results.links[] | select(.madeBy.namesAPerson == false)'"
    )]
    Made(MadeArgs),
    #[command(
        about = "Create a sharing link",
        long_about = "\
Create a link that opens a file or folder, for the people that you name, for \
anyone in your organisation, or for anyone at all. You always say which: spo never uses the organisation's \
default. If an equal link exists already, Microsoft Graph may give that one \
instead of a new one. spo does not ask for a mail to the people named.

A link can be all that somebody needs to open the item. Take care where you \
put the output.",
        after_help = "\
Examples:
  spo link create '/sites/finance/Shared Documents/Q1 report.xlsx' --scope organization --dry-run
  spo link create /sites/finance/Docs/a.pdf --scope organization --type edit --expires 2027-01-31T09:00:00Z
  spo link create /sites/finance/Docs/a.pdf --scope people --to sam@contoso.example --to kim@contoso.example"
    )]
    Create(LinkCreate),
    #[command(
        about = "Revoke a sharing link, for good",
        long_about = "\
Revoke one sharing link of a file or folder. Whoever has access only through \
that link loses it. A revoked link cannot be brought back, and its address \
stops working for everybody, also for those who keep access in another way: \
send them the address of the file itself. A link on a folder is revoked on \
that folder.",
        after_help = "\
Examples:
  spo link list /sites/finance/Docs/a.pdf --json
  spo link revoke /sites/finance/Docs/a.pdf --id 00000000-0000-4000-8000-000000000061"
    )]
    Revoke(LinkRevoke),
    #[command(
        about = "Revoke the sharing links that a file names, for good",
        long_about = "\
Revoke several sharing links under one plan. FILE is the output of 'spo access \
outside --json', cut down to the links that shall go, or a list of objects \
with path and linkId. Access that is not a link stays. A revoked link cannot \
be brought back.

The plan names every link. In a terminal you type 'revoke' and their number to \
approve it; --yes also needs --expect-digest, with the digest that --dry-run \
shows. Links are revoked one after the other. It stops at the first \
that is not clearly accepted, exits 4 and says which are still open. Run it \
again to go on: links that are gone already are left out. One plan holds 200 \
links at most.",
        after_help = "\
Examples:
  spo access outside /sites/finance --json > outside.json
  jq '[.results.access[] | select(.linkId and .audience == \"anyone with the link\")]' outside.json > links.json
  spo link revoke-listed links.json --dry-run
  spo link revoke-listed links.json --yes --expect-digest <DIGEST>"
    )]
    RevokeListed(RevokeListed),
}

#[derive(Debug, Clone, Args)]
pub struct LinkList {
    #[command(flatten)]
    target: TargetArgs,
}

pub enum Ready {
    List(Target),
    Made(link_made::Ready),
    Write(link_write::Ready),
    RevokeListed(Listed),
}

impl LinkCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::List(_) => "link list",
            Self::Made(_) => link_made::NEED.command,
            Self::Create(_) => link_write::CREATE.command,
            Self::Revoke(_) => link_write::REVOKE.command,
            Self::RevokeListed(_) => link_revoke_listed::NEED.command,
        }
    }

    pub fn check(self) -> Result<Ready> {
        Ok(match self {
            Self::List(list) => Ready::List(list.target.check()?),
            Self::Made(args) => Ready::Made(args.check()?),
            Self::Create(args) => Ready::Write(args.check()?),
            Self::Revoke(args) => Ready::Write(args.check()?),
            Self::RevokeListed(args) => Ready::RevokeListed(args.check()?),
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
            Self::List(target) => list(env, options, session, &target).await,
            Self::Made(ready) => ready.run(env, options, session).await,
            Self::Write(ready) => ready.run(env, options, session, approval).await,
            Self::RevokeListed(listed) => listed.run(env, options, session, approval).await,
        }
    }
}

/// The path of an item that `target` named: what was typed, when that is
/// enough; else the address that the item came with. Nothing is looked up
/// twice.
pub async fn place_of(
    env: &mut Env,
    session: &Session,
    target: &Target,
    item: &Item,
) -> Result<Place> {
    let typed = match (target, item.web_url.as_deref()) {
        (Target::Typed(typed), _) if !matches!(typed.what, Named::Link(_)) => typed.clone(),
        (_, Some(address)) => Typed::parse("the item's address", address)?,
        (_, None) => {
            return Err(SpoError::message("Microsoft Graph gave no address for it"));
        }
    };
    super::file::place(env, session, &Target::Typed(typed)).await
}

/// When a link ends, and whether that has passed. Graph goes on listing a link
/// that has expired (Observed).
fn expiry(ends: &Option<String>, now: Timestamp) -> String {
    let past = ends
        .as_deref()
        .and_then(|date| date.parse::<Timestamp>().ok())
        .is_some_and(|end| end <= now);
    let shown = cell(ends);
    if past {
        format!("{shown} (expired)")
    } else {
        shown
    }
}

async fn list(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &Target,
) -> Result<Outcome> {
    let item = locate(env, session, target).await?;
    let (drive, id) = ids(&item)?;
    let listing = graph::permissions(&session.transport, drive, id, &mut env.stderr).await?;
    let links: Vec<Link> = listing.items.iter().filter_map(Link::read).collect();
    let unknown = listing.no_total().then_some(NO_TOTAL_GRAPH);
    let mut reasons: Vec<String> = listing.stopped.into_iter().collect();
    let unreadable = listing
        .items
        .iter()
        .filter(|entry| Link::unreadable(entry))
        .count();
    if unreadable > 0 {
        reasons.push(format!(
            "{unreadable} of the permissions that Microsoft Graph sent could not be read, and may \
             be links"
        ));
    }
    let place = place_of(env, session, target, &item).await;
    let mask = match place {
        Ok(place) => super::access::permissions(env, session, &place).await,
        Err(error) => Err(error),
    };
    match mask {
        Ok((_, _, mask)) if mask.has("ManagePermissions") => {}
        Ok(_) => reasons.push(
            "this account may not manage the permissions of the item, and Microsoft Graph then \
             shows only the links that apply to it"
                .to_owned(),
        ),
        Err(error) => reasons.push(format!(
            "whether this account may manage the permissions of the item could not be read, and \
             if it may not, links are missing: {error}"
        )),
    }
    let rows = links
        .iter()
        .map(|link| {
            vec![
                cell(&link.kind),
                link.who(),
                link.named().join(", "),
                match options.format {
                    OutputFormat::Table => expiry(&link.expires, env.clock.now()),
                    // A script reads a date here.
                    _ => cell(&link.expires),
                },
                yes_no(link.password),
                if link.from_above { "yes" } else { "-" }.to_owned(),
                cell(&link.address),
            ]
        })
        .collect();
    deliver(
        env,
        options,
        links.iter().map(Link::to_json).collect(),
        links.len(),
        &Completeness {
            reasons,
            note: Some(
                "a link on a folder above can open this as well; only those that Microsoft Graph \
                 sent with the item are shown. 'spo link made' shows when the links of a site \
                 were made and by whom, as far as the site tells",
            ),
            unknown,
            ..Completeness::default()
        },
        Human::Table {
            about: vec![
                ("Site", cell(&item.site_url)),
                ("Item", cell(&item.web_url)),
            ],
            headers: &[
                "TYPE",
                "WHO",
                "PEOPLE",
                "EXPIRES",
                "PASSWORD",
                "FROM ABOVE",
                "LINK",
            ],
            rows,
        },
    )
}
