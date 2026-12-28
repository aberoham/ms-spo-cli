//! `list list`, `list get` and `list fields`.

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::{cell, deliver, yes_no, Completeness, Human, Session};
use crate::capability::{Need, SHAREPOINT_READ};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::model::list::{Column, List};
use crate::output::OutputOptions;
use crate::path::{Place, Typed};
use crate::routes::ListRef;
use crate::surface::rest;
use crate::token::Access;

/// What every command that reads lists needs.
pub const fn need(command: &'static str) -> Need {
    Need {
        command,
        access: Access::Read,
        resources: &[Resource::Tenant],
        graph: &[],
        sharepoint: SHAREPOINT_READ,
        role: None,
        per_site: true,
    }
}

pub const NEEDS: &[Need] = &[need("list list"), need("list get"), need("list fields")];

#[derive(Debug, Clone, Subcommand)]
pub enum ListCommand {
    #[command(
        about = "Show the lists and libraries of a site",
        after_help = "\
Examples:
  spo list list /sites/finance
  spo list list /sites/finance --include-hidden --json"
    )]
    List(SiteLists),
    #[command(
        about = "Show one list or library",
        after_help = "\
Examples:
  spo list get /sites/finance Invoices
  spo list get /sites/finance 00000000-0000-4000-8000-000000000071 --json"
    )]
    Get(ListArgs),
    #[command(
        about = "Show the columns of a list, with the names that 'item list' takes",
        after_help = "\
Examples:
  spo list fields /sites/finance Invoices
  spo list fields /sites/finance Invoices --plain --select NAME,TYPE"
    )]
    Fields(ListFields),
}

#[derive(Debug, Clone, Args)]
pub struct SiteLists {
    #[arg(value_name = "SITE", help = "Address or path of a site or subsite")]
    site: String,
    #[arg(long, help = "Show hidden lists as well")]
    include_hidden: bool,
}

/// A site and one of its lists, as typed.
#[derive(Debug, Clone, Args)]
pub struct ListArgs {
    #[arg(value_name = "SITE", help = "Address or path of a site or subsite")]
    site: String,
    #[arg(
        value_name = "LIST",
        help = "Title of the list or library, exactly as the site shows it, or its id"
    )]
    list: String,
}

#[derive(Debug, Clone, Args)]
pub struct ListFields {
    #[command(flatten)]
    target: ListArgs,
    #[arg(long, help = "Show hidden columns as well")]
    include_hidden: bool,
}

/// `ListArgs`, read before any sign-in.
#[derive(Debug, Clone)]
pub struct ListTarget {
    site: Typed,
    list: ListRef,
}

impl ListArgs {
    pub fn check(&self) -> Result<ListTarget> {
        Ok(ListTarget {
            site: site(&self.site)?,
            list: ListRef::parse(&self.list)?,
        })
    }
}

impl ListTarget {
    /// The site, and the list as SharePoint describes it. Everything after
    /// this names the list by its id.
    pub async fn open(&self, env: &mut Env, session: &Session) -> Result<(Place, List)> {
        let place = super::site::place(session, &self.site)?;
        let list = rest::list(&session.transport, &place, &self.list, &mut env.stderr).await?;
        let answered = list.reference()?;
        if matches!(self.list, ListRef::Id(_)) && self.list != answered {
            return Err(SpoError::message(
                "SharePoint answered about another list; run the command again with --trace to \
                 record it",
            ));
        }
        Ok((place, list))
    }
}

fn site(text: &str) -> Result<Typed> {
    Typed::parse("SITE", text)?.site("SITE")
}

pub enum Ready {
    List { site: Typed, hidden: bool },
    Get { target: ListTarget },
    Fields { target: ListTarget, hidden: bool },
}

impl ListCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::List(_) => "list list",
            Self::Get(_) => "list get",
            Self::Fields(_) => "list fields",
        }
    }

    pub fn check(self) -> Result<Ready> {
        Ok(match self {
            Self::List(args) => Ready::List {
                site: site(&args.site)?,
                hidden: args.include_hidden,
            },
            Self::Get(args) => Ready::Get {
                target: args.check()?,
            },
            Self::Fields(args) => Ready::Fields {
                target: args.target.check()?,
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
    ) -> Result<Outcome> {
        match self {
            Self::List { site, hidden } => lists(env, options, session, &site, hidden).await,
            Self::Get { target } => get(env, options, session, &target).await,
            Self::Fields { target, hidden } => fields(env, options, session, &target, hidden).await,
        }
    }
}

async fn lists(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    site: &Typed,
    hidden: bool,
) -> Result<Outcome> {
    let place = super::site::place(session, site)?;
    let listing = rest::lists(&session.transport, &place, hidden, &mut env.stderr).await?;
    let lists: Vec<List> = listing.items.iter().map(List::read).collect();
    let rows = lists
        .iter()
        .map(|list| {
            vec![
                cell(&list.title),
                list.kind().to_owned(),
                cell(&list.items),
                cell(&list.modified),
                cell(&list.id),
            ]
        })
        .collect();
    deliver(
        env,
        options,
        lists.iter().map(List::to_json).collect(),
        lists.len(),
        &Completeness {
            reasons: listing.stopped.into_iter().collect(),
            ..Completeness::default()
        },
        Human::Table {
            about: vec![("Site", place.address(session.hosts()?))],
            headers: &["TITLE", "TYPE", "ITEMS", "MODIFIED", "ID"],
            rows,
        },
    )
}

async fn get(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &ListTarget,
) -> Result<Outcome> {
    let (place, list) = target.open(env, session).await?;
    let mut fields = about(session, &place, &list)?;
    fields.extend([
        ("Path", cell(&list.path)),
        ("Type", list.kind().to_owned()),
        ("Template", cell(&list.template)),
        // SharePoint counts the rows it hides from the caller, and folders.
        ("Items", cell(&list.items)),
        ("Hidden", yes_no(list.hidden)),
        ("Created", cell(&list.created)),
        ("Modified", cell(&list.modified)),
        ("ID", cell(&list.id)),
    ]);
    deliver(
        env,
        options,
        list.to_json(),
        1,
        &Completeness::default(),
        Human::Fields(fields),
    )
}

async fn fields(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &ListTarget,
    hidden: bool,
) -> Result<Outcome> {
    let (place, list) = target.open(env, session).await?;
    let listing = rest::columns(
        &session.transport,
        &place,
        list.reference()?,
        hidden,
        &mut env.stderr,
    )
    .await?;
    let columns: Vec<Column> = listing.items.iter().map(Column::read).collect();
    let rows = columns
        .iter()
        .map(|column| {
            vec![
                cell(&column.name),
                cell(&column.title),
                cell(&column.kind),
                yes_no(column.required),
                yes_no(column.read_only),
            ]
        })
        .collect();
    deliver(
        env,
        options,
        columns.iter().map(Column::to_json).collect(),
        columns.len(),
        &Completeness {
            reasons: listing.stopped.into_iter().collect(),
            ..Completeness::default()
        },
        Human::Table {
            about: about(session, &place, &list)?,
            headers: &["NAME", "TITLE", "TYPE", "REQUIRED", "READ-ONLY"],
            rows,
        },
    )
}

/// The lines that say which list a name reached.
pub fn about(session: &Session, place: &Place, list: &List) -> Result<Vec<(&'static str, String)>> {
    Ok(vec![
        ("Site", place.address(session.hosts()?)),
        ("List", cell(&list.title)),
    ])
}

/// One value of a row in a table cell: text as it is, anything with a shape
/// of its own as JSON.
pub fn shown(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => json!(other).to_string(),
    }
}

/// A list without an id cannot be asked about any further.
pub fn without_id() -> SpoError {
    SpoError::message("SharePoint's answer about the list lacks its id")
}
