//! `item list`.

use std::collections::HashSet;

use clap::{Args, Subcommand};
use serde_json::Value;

use super::list::{about, need, shown, ListArgs, ListTarget};
use super::{deliver, Completeness, Human, Session};
use crate::capability::Need;
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::Result;
use crate::model::list::{row_json, List};
use crate::odata::{ODataExpr, ODataField};
use crate::output::OutputOptions;
use crate::path::Place;
use crate::surface::rest;

pub const NEEDS: &[Need] = &[need("item list")];

#[derive(Debug, Clone, Subcommand)]
pub enum ItemCommand {
    #[command(
        about = "Read the rows of a list or library",
        long_about = "\
Read the rows of a list or library, to the end. If the command cannot reach \
the end, it prints what it has, says why, and exits 4. It does the same when \
SharePoint shows fewer rows than the list says it holds, which can be told \
only without --filter, and when --limit did not end the read.

Columns go by the names that 'spo list fields' shows. A person or lookup \
column needs the part of it that you want: Author/Title. Without --field, \
SharePoint chooses the columns, and leaves out some that it computes; for a \
library, spo adds the file's name (FileLeafRef) and path (FileRef).",
        after_help = "\
Examples:
  spo item list /sites/finance Invoices --json
  spo item list /sites/finance Invoices --field Title,Status,Author/Title
  spo item list /sites/finance Invoices --filter \"Modified ge datetime'2026-01-31T00:00:00Z'\""
    )]
    List(ItemList),
}

#[derive(Debug, Clone, Args)]
pub struct ItemList {
    #[command(flatten)]
    target: ListArgs,
    #[arg(
        long = "field",
        value_name = "NAME",
        value_delimiter = ',',
        help = "Column to read, by the name 'spo list fields' shows; repeat it or separate names \
with commas (default: those SharePoint sends)"
    )]
    fields: Vec<String>,
    #[arg(
        long,
        value_name = "EXPR",
        help = "OData filter that SharePoint applies, such as \"Status eq 'Open'\""
    )]
    filter: Option<String>,
    #[arg(long, value_name = "N", value_parser = super::file::limit, help = "Stop after N rows")]
    limit: Option<usize>,
}

pub struct Ready {
    target: ListTarget,
    fields: Vec<ODataField>,
    filter: Option<ODataExpr>,
    limit: Option<usize>,
}

impl ItemCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::List(_) => "item list",
        }
    }

    pub fn check(self) -> Result<Ready> {
        let Self::List(args) = self;
        Ok(Ready {
            target: args.target.check()?,
            fields: args
                .fields
                .iter()
                .map(|name| ODataField::parse(name))
                .collect::<Result<_>>()?,
            filter: args.filter.as_deref().map(ODataExpr::parse).transpose()?,
            limit: args.limit,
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
        let (place, list) = self.target.open(env, session).await?;
        let listing = rest::rows(
            &session.transport,
            &place,
            list.reference()?,
            &rest::RowQuery {
                fields: &self.fields,
                library: list.is_library(),
                filter: self.filter.as_ref(),
                limit: self.limit,
            },
            &mut env.stderr,
        )
        .await?;
        let mut reasons: Vec<String> = listing.stopped.into_iter().collect();
        let distinct: HashSet<String> = listing
            .items
            .iter()
            .filter_map(|row| row.get("Id").map(Value::to_string))
            .collect();
        let sent = distinct.len() as u64;
        if distinct.len() < listing.items.len() && reasons.is_empty() {
            reasons.push(
                "SharePoint sent some rows more than once, so the list probably changed while it \
                 was read; run the command again"
                    .to_owned(),
            );
        }
        if self.filter.is_none() && !listing.limited && reasons.is_empty() {
            reasons.extend(shortfall(env, session, &place, &list, sent).await);
        }
        let (headers, rows) = table(&self.fields, list.is_library(), &listing.items);
        let headers: Vec<&str> = headers.iter().map(String::as_str).collect();
        deliver(
            env,
            options,
            listing.items.iter().map(row_json).collect(),
            listing.items.len(),
            &Completeness {
                limited: listing.limited,
                reasons,
                note: None,
            },
            Human::Table {
                about: about(session, &place, &list)?,
                headers: &headers,
                rows,
            },
        )
    }
}

/// Why the rows sent may not be all of them. SharePoint leaves out, without
/// a word, rows that the account may not see, and only the list's own count
/// gives them away. A row deleted during the read lowers that count as well,
/// so a shortfall is checked against a new one. A row added and another
/// hidden at the same time cancel out: nothing SharePoint sends would show it.
async fn shortfall(
    env: &mut Env,
    session: &Session,
    place: &Place,
    list: &List,
    sent: u64,
) -> Option<String> {
    let Some(before) = list.items else {
        return Some(
            "SharePoint did not say how many rows the list holds, so rows hidden from this \
             account would not be noticed"
                .to_owned(),
        );
    };
    if before <= sent {
        return None;
    }
    // By its id: the title may have passed to another list.
    let again = match list.reference() {
        Ok(id) => rest::list(&session.transport, place, &id, &mut env.stderr).await,
        Err(error) => Err(error),
    };
    match again.ok().and_then(|list| list.items) {
        Some(now) if now <= sent => None,
        Some(now) => Some(format!(
            "the list says it holds {now} rows and SharePoint sent {sent}; the others are \
             probably hidden from this account"
        )),
        None => Some(format!(
            "the list said it held {before} rows and SharePoint sent {sent}; its count could not \
             be read again, so the others may be hidden from this account or deleted since"
        )),
    }
}

/// The columns asked for, after the id; or the few that every list has.
fn table(fields: &[ODataField], library: bool, items: &[Value]) -> (Vec<String>, Vec<Vec<String>>) {
    let mut names: Vec<&str> = vec!["Id"];
    if fields.is_empty() {
        names.extend([if library { "FileLeafRef" } else { "Title" }, "Modified"]);
    } else {
        for name in fields.iter().map(ODataField::as_str) {
            // SharePoint sends the id as `ID` too.
            if !name.eq_ignore_ascii_case("Id") && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let rows = items
        .iter()
        .map(|item| {
            names
                .iter()
                .map(|name| {
                    let parts: Vec<&str> = name.split('/').collect();
                    cell(item, &parts)
                })
                .collect()
        })
        .collect();
    (names.into_iter().map(str::to_owned).collect(), rows)
}

/// What `path` leads to in a row. A column that holds several people or
/// lookups is an array, and each of them is shown.
fn cell(value: &Value, path: &[&str]) -> String {
    match (value, path) {
        (value, []) => shown(Some(value)),
        (Value::Array(values), path) => values
            .iter()
            .map(|value| cell(value, path))
            .collect::<Vec<_>>()
            .join(", "),
        (value, [name, rest @ ..]) => value
            .get(*name)
            .map_or_else(String::new, |value| cell(value, rest)),
    }
}
