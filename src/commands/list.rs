//! `list list`, `list get` and `list fields`.

use std::collections::BTreeMap;

use clap::{Args, Subcommand};
use serde_json::{json, Value};
use uuid::Uuid;

use super::{cell, deliver, yes_no, Completeness, Human, Session, NO_TOTAL};
use crate::capability::{Need, SHAREPOINT_READ};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::model::list::{Column, List};
use crate::output::OutputOptions;
use crate::path::{Place, ServerRelativePath, Typed};
use crate::routes::{ListRef, Securable};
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
        long_about = "\
Show the lists and libraries of a site.

MODIFIED is SharePoint's own date for the list. It can be new although no row \
has changed for years. To see when the rows of a list were last changed, use \
'spo item list SITE LIST --field Modified,Created'.",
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
        long_about = "\
Show the columns of a list, with the names that 'spo item list' takes.

BUILT-IN says whether every list of that kind has the column. With --own the \
command leaves those out. SharePoint adds a few others by itself, which are \
shown, and so are columns of unknown origin. LOOKS IN is the list that a \
lookup column takes its values from, or its id if the title cannot be read.

INDEXED says whether the column has an index, and 'unknown' when SharePoint \
does not say. For ID it says 'always': ID is the key of the list, and a \
filter on it can always use an index, although SharePoint itself answers \
'false' for it. --json has what SharePoint said as 'indexed', and 'key', \
which is true for ID alone.

INDEXED matters for 'spo item list --filter' on a list of more than 5,000 \
rows. SharePoint refuses a filter there that would make it look through more \
than 5,000 rows. A filter on a column without an index does that, and spo \
then reads the list in windows of ID instead, each with the filter: one \
request or more for every 4,000 IDs. With an index on the column, SharePoint \
answers the filter itself, which is quick, as long as the filter matches no \
more than 5,000 rows. If it matches more, SharePoint refuses it, and a range \
of IDs does not help. spo then reads a filter that is one range on a column \
of dates or numbers in windows of that column. For any other filter on such \
a column, narrow the filter.",
        after_help = "\
Examples:
  spo list fields /sites/finance Invoices
  spo list fields /sites/finance Invoices --own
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
        help = "Title of the list or library, exactly as the site shows it, or its id; a path \
such as Lists/Tasks is taken if no list has that title"
    )]
    list: String,
}

#[derive(Debug, Clone, Args)]
pub struct ListFields {
    #[command(flatten)]
    target: ListArgs,
    #[arg(long, help = "Show hidden columns as well")]
    include_hidden: bool,
    #[arg(long, help = "Leave out the columns that every list of that kind has")]
    own: bool,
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
        let list = match rest::list(&session.transport, &place, &self.list, &mut env.stderr).await {
            Err(error) if error.is_absent() => self.by_path(env, session, &place, error).await?,
            found => found?,
        };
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

impl ListTarget {
    /// The list for a title or id that SharePoint shows no list for. A title
    /// with a `/` in it may be the path of a list, such as `Lists/Tasks`,
    /// below the site or from the root of the host: SharePoint is then asked
    /// what list is at that path, and that list is read by its id. If the
    /// answer is about a list with another id, or one whose root folder is not
    /// at that path, it is refused: what follows
    /// may write to the list. If SharePoint shows nothing at the path, the
    /// first refusal is the answer, with what names a list. Any other failure
    /// of the second question is reported as itself.
    async fn by_path(
        &self,
        env: &mut Env,
        session: &Session,
        place: &Place,
        first: SpoError,
    ) -> Result<List> {
        const NAMED: &str = "A list is named by its title or its id, as 'spo list list <site>' \
                             shows them";
        let ListRef::Title(title) = &self.list else {
            return Err(first.context(format!("the site shows no list with that id. {NAMED}")));
        };
        if !title.contains('/') {
            return Err(first.context(format!("the site shows no list with that title. {NAMED}")));
        }
        let nothing = |first: SpoError| {
            first.context(format!(
                "the site shows no list with that title, and SharePoint shows no list at that \
                 path. {NAMED}"
            ))
        };
        let path = match title.strip_prefix('/') {
            Some(_) => ServerRelativePath::from_decoded(title),
            None => place.path.join(title),
        };
        let path = match path {
            Ok(path) if path.below(&place.path).is_some() => path,
            // There is nothing to ask.
            _ => {
                return Err(first.context(format!(
                    "the site shows no list with that title. It was not looked for as a path, \
                     because it is not a path below this site. {NAMED}"
                )))
            }
        };
        let transport = &session.transport;
        let id =
            match rest::identity(transport, place, Securable::List, &path, &mut env.stderr).await {
                Ok((id, _)) => ListRef::Id(id),
                Err(error) if error.is_absent() => return Err(nothing(first)),
                Err(error) => return Err(error.context(
                    "the site shows no list with that title, and asking for a list at that path \
                     failed",
                )),
            };
        let list = rest::list(transport, place, &id, &mut env.stderr).await?;
        // What follows may write to the list, so it has to be the one with
        // that id, and its own word for where it is has to be the path that
        // was typed. A root that was not sent is not known to be that path.
        let root = list
            .path
            .as_deref()
            .and_then(|root| ServerRelativePath::from_decoded(root).ok());
        let there = root.is_some_and(|root| root.below(&path).is_some_and(|rest| rest.is_empty()));
        if list.reference()? != id || !there {
            return Err(SpoError::message(
                "SharePoint answered about another list than the one at that path, or did not \
                 say where the list is; run the command again with --trace to record it",
            ));
        }
        Ok(list)
    }
}

fn site(text: &str) -> Result<Typed> {
    Typed::parse("SITE", text)?.site("SITE")
}

pub enum Ready {
    List {
        site: Typed,
        hidden: bool,
    },
    Get {
        target: ListTarget,
    },
    Fields {
        target: ListTarget,
        hidden: bool,
        own: bool,
    },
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
                own: args.own,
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
            Self::Fields {
                target,
                hidden,
                own,
            } => fields(env, options, session, &target, hidden, own).await,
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
        // No total is compared: `/lists` sends every list at once, and no
        // link to more (Observed, `docs/api-notes.md`).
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
    own: bool,
) -> Result<Outcome> {
    let (place, list) = target.open(env, session).await?;
    let listing = rest::columns(
        &session.transport,
        &place,
        list.reference()?,
        hidden,
        true,
        &mut env.stderr,
    )
    .await?;
    let unknown = listing.no_total().then_some(NO_TOTAL);
    let mut columns: Vec<Column> = listing.items.iter().map(Column::read).collect();
    if own {
        // One that says nothing about it stays.
        columns.retain(|column| column.built_in != Some(true));
    }
    name_lookups(env, session, &place, &list, &mut columns).await;
    let rows = columns
        .iter()
        .map(|column| {
            vec![
                cell(&column.name),
                cell(&column.title),
                cell(&column.kind),
                yes_no(column.required),
                yes_no(column.read_only),
                yes_no(column.built_in),
                if column.is_key() {
                    "always".to_owned()
                } else {
                    yes_no(column.indexed)
                },
                cell(&column.looks_in.as_ref().or(column.looks_in_id.as_ref())),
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
            unknown,
            ..Completeness::default()
        },
        Human::Table {
            about: about(session, &place, &list)?,
            headers: &[
                "NAME",
                "TITLE",
                "TYPE",
                "REQUIRED",
                "READ-ONLY",
                "BUILT-IN",
                "INDEXED",
                "LOOKS IN",
            ],
            rows,
        },
    )
}

/// Finds the titles of the lists that lookup columns take their values from.
/// Without one, the id is shown: the list may be in another site, or hidden.
async fn name_lookups(
    env: &mut Env,
    session: &Session,
    place: &Place,
    list: &List,
    columns: &mut [Column],
) {
    let mut known: BTreeMap<Uuid, Option<String>> = BTreeMap::new();
    let itself = list.id.as_deref().and_then(|id| Uuid::parse_str(id).ok());
    if let Some(id) = itself {
        known.insert(id, list.title.clone());
    }
    let mut busy = false;
    for column in columns {
        if column
            .looks_in_id
            .as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case("self"))
        {
            column.looks_in_id = itself.map(|id| id.to_string());
        }
        let Some(id) = column
            .looks_in_id
            .as_deref()
            .and_then(|id| Uuid::parse_str(id).ok())
        else {
            continue;
        };
        if let std::collections::btree_map::Entry::Vacant(new) = known.entry(id) {
            // A server that wants fewer requests is not asked for more titles.
            if busy {
                continue;
            }
            let found =
                rest::list(&session.transport, place, &ListRef::Id(id), &mut env.stderr).await;
            busy = found
                .as_ref()
                .err()
                .and_then(SpoError::api)
                .is_some_and(|refusal| matches!(refusal.status, 429 | 503));
            new.insert(found.ok().and_then(|list| list.title));
        }
        column.looks_in = known.get(&id).cloned().flatten();
    }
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
