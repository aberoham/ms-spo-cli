//! `link list`.

use clap::{Args, Subcommand};

use super::file::{ids, locate, Target, TargetArgs};
use super::{cell, deliver, yes_no, Completeness, Human, Session};
use crate::capability::{Need, GRAPH_FILES, SHAREPOINT_READ};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::model::link::Link;
use crate::output::OutputOptions;
use crate::path::{Named, Typed};
use crate::surface::graph;
use crate::token::Access;

pub const NEEDS: &[Need] = &[Need {
    command: "link list",
    access: Access::Read,
    resources: &[Resource::Graph, Resource::Tenant],
    graph: GRAPH_FILES,
    sharepoint: SHAREPOINT_READ,
    role: None,
    per_site: true,
}];

#[derive(Debug, Clone, Subcommand)]
pub enum LinkCommand {
    #[command(
        about = "Show the sharing links of a file, folder or library",
        long_about = "\
Show the sharing links of a file, folder or library: what each allows, who \
can use it, and when it ends. A link on a folder above it can open it as \
well; the command does not look for those.

Somebody who does not own the item is shown only the links that apply to \
them. Unless you may manage the permissions of the item, the command says so \
and exits 4.

A link can be all that somebody needs to open the item. Take care where you \
put the output.",
        after_help = "\
Examples:
  spo link list '/sites/finance/Shared Documents/Q1 report.xlsx'
  spo link list --site /sites/finance --library Documents --path 2026 --json"
    )]
    List(LinkList),
}

#[derive(Debug, Clone, Args)]
pub struct LinkList {
    #[command(flatten)]
    target: TargetArgs,
}

impl LinkCommand {
    pub fn name(&self) -> &'static str {
        "link list"
    }

    pub fn check(self) -> Result<Target> {
        let Self::List(list) = self;
        list.target.check()
    }
}

pub async fn list(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &Target,
) -> Result<Outcome> {
    let item = locate(env, session, target).await?;
    let (drive, id) = ids(&item)?;
    let listing = graph::permissions(&session.transport, drive, id, &mut env.stderr).await?;
    let links: Vec<Link> = listing.items.iter().filter_map(Link::read).collect();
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
    // What was typed, when that is enough; else the address that the item
    // came with. Nothing is looked up twice.
    let typed = match (target, item.web_url.as_deref()) {
        (Target::Typed(typed), _) if !matches!(typed.what, Named::Link(_)) => Ok(typed.clone()),
        (_, Some(address)) => Typed::parse("the item's address", address),
        (_, None) => Err(SpoError::message("Microsoft Graph gave no address for it")),
    };
    let place = match typed {
        Ok(typed) => super::file::place(env, session, &Target::Typed(typed)).await,
        Err(error) => Err(error),
    };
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
            let people: Vec<String> = link
                .people
                .iter()
                .map(|person| {
                    let known = person.email.as_ref().or(person.name.as_ref());
                    known.map_or_else(|| "unknown".to_owned(), Clone::clone)
                })
                .collect();
            vec![
                cell(&link.kind),
                link.who(),
                people.join(", "),
                cell(&link.expires),
                yes_no(link.password),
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
            note: Some("a link on a folder above can open this as well; those were not looked for"),
            ..Completeness::default()
        },
        Human::Table {
            about: vec![
                ("Site", cell(&item.site_url)),
                ("Item", cell(&item.web_url)),
            ],
            headers: &["TYPE", "WHO", "PEOPLE", "EXPIRES", "PASSWORD", "LINK"],
            rows,
        },
    )
}
