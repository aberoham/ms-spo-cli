//! `search`.

use clap::Args;

use super::{cell, deliver, Completeness, Human, Session, NO_TOTAL_GRAPH};
use crate::capability::{Need, GRAPH_SITES};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::model::hit::Hit;
use crate::output::OutputOptions;
use crate::surface::graph;
use crate::token::Access;

pub const NEEDS: &[Need] = &[Need {
    command: "search",
    access: Access::Read,
    resources: &[Resource::Graph],
    graph: GRAPH_SITES,
    sharepoint: &[],
    role: None,
    per_site: false,
}];

pub const LONG_ABOUT: &str = "\
Search files, folders, rows, lists and sites through Microsoft Graph, with a \
query in Keyword Query Language (KQL): words, and conditions such as \
filetype:docx or author:\"Sam Rivera\". To search one site, add path: with \
its address, as in the example below.

This is a search result and not an inventory. Search shows only what the \
account can open, takes a while to notice a change, and leaves out what was \
hidden from it. Something that is missing here may still exist.

The best matches come first. When they do not fit on one page of up to 200, \
the rest have the last changed first, because Microsoft Graph loses results \
between the pages of a long search by best match.

Without a --limit that cuts it short, the command exits 4 when Microsoft Graph \
sends fewer results than it says it found. It also exits 4 when the search \
does not end within 50 pages, which hold up to 10,000 results.";

pub const EXAMPLES: &str = "\
Examples:
  spo search 'budget filetype:xlsx'
  spo search 'path:\"https://contoso.sharepoint.com/sites/finance\" budget' --json
  spo search 'author:\"Sam Rivera\"' --limit 20";

#[derive(Debug, Clone, Args)]
pub struct SearchArgs {
    #[arg(value_name = "KQL", help = "What to search for")]
    query: String,
    #[arg(long, value_name = "N", value_parser = super::file::limit, help = "Stop after N results")]
    limit: Option<usize>,
}

impl SearchArgs {
    pub fn check(self) -> Result<Self> {
        if self.query.trim().is_empty() {
            return Err(SpoError::message(
                "KQL is empty; give something to search for",
            ));
        }
        Ok(self)
    }

    pub async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
    ) -> Result<Outcome> {
        const HEADERS: &[&str] = &["TYPE", "NAME", "MODIFIED", "BY", "URL"];
        crate::output::selected_indices(&options.select, HEADERS)?;
        // Microsoft Graph then wants the region of the tenant (Docs).
        if session.credential.is_app() && NEEDS.iter().any(Need::person_only) {
            return Err(SpoError::message(
                "search does not work for an app that signs in as itself; sign in as a person",
            ));
        }
        let found =
            graph::search(&session.transport, &self.query, self.limit, &mut env.stderr).await?;
        let rows = found
            .hits
            .iter()
            .map(|hit| {
                vec![
                    hit.kind.to_owned(),
                    cell(&hit.name),
                    cell(&hit.last_modified),
                    cell(&hit.last_modified_by),
                    cell(&hit.web_url),
                ]
            })
            .collect();
        deliver(
            env,
            options,
            found.hits.iter().map(Hit::to_json).collect(),
            found.hits.len(),
            &Completeness {
                unknown: found.no_total.then_some(NO_TOTAL_GRAPH),
                limited: found.limited,
                reasons: found.reasons,
                note: Some(
                    "this is a search result, trimmed to what the account can see; something \
                     that is missing here may still exist",
                ),
                also: None,
            },
            Human::Table {
                about: Vec::new(),
                headers: HEADERS,
                rows,
            },
        )
    }
}
