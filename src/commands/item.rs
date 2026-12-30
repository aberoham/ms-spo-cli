//! `item list` and `item get`. `row_write.rs` has the commands that write.

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::list::{about, need, shown, ListArgs, ListTarget};
use super::row_write::{self, ItemCreate, ItemSet, RowArgs};
use super::{deliver, Completeness, Human, Session};
use crate::capability::Need;
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::model::list::{row_json, List};
use crate::odata::{ODataExpr, ODataField};
use crate::output::{untrusted_id, untrusted_notice, write_json_line, OutputOptions};
use crate::path::Place;
use crate::safety::Approval;
use crate::surface::rest;

pub const NEEDS: &[Need] = &[
    need("item list"),
    need("item get"),
    row_write::CREATE,
    row_write::SET,
    row_write::DELETE,
];

#[derive(Debug, Clone, Subcommand)]
pub enum ItemCommand {
    #[command(
        about = "Read the rows of a list or library",
        long_about = "\
Read the rows of a list or library, to the end. If the command cannot reach \
the end, it prints what it has, says why, and exits 4. It does the same when \
SharePoint shows fewer rows than the list says it holds, which can be told \
only without --filter, and when --limit did not end the read.

A list of any size is read, page by page. With --jsonl each row is printed \
as its page arrives, and the rows are never all in memory.

SharePoint refuses a filter that would make it look through more than 5,000 \
rows: one on a column without an index, in a list that has more. spo does \
not send that filter again. It reads the list in windows of ID, each with \
your filter, from the first row to the newest, and says so. That takes one \
request or more for every 4,000 IDs; an index on the column takes one. If \
SharePoint refuses a window too, spo says which IDs it did not read, and \
reads the columns of the list to say which of those in the filter have an \
index. 'spo list fields' shows the same under INDEXED.

A filter on a column that has an index is refused as well when it matches \
more than 5,000 rows, and a range of IDs does not change that. If no row has \
been printed, spo then reads in windows of that column, when the filter is \
one comparison with ge, gt, lt or le, or two of them joined by 'and', on one \
column of dates or numbers: Modified ge datetime'2026-01-31T00:00:00Z'. It \
cuts the range of the filter in two, and each window that SharePoint refuses \
in two again, down to one second or one whole number, and asks for at most \
20,000 windows. No request is sent twice. If the smallest window is refused \
too, it prints what it has and exits 4. Any other filter on such a column \
has to be narrowed by hand.

With a filter, --json and --jsonl say in outcome.read how the rows were \
read: 'whole', 'windows of ID' or 'windows of the column NAME'. --verbose \
says it on stderr.

Columns go by the names that 'spo list fields' shows. A person or lookup \
column needs the part of it that you want: Author/Title. Without --field, \
SharePoint chooses the columns, and leaves out some that it computes; for a \
library, spo adds the file's name (FileLeafRef) and path (FileRef).",
        after_help = "\
Examples:
  spo item list /sites/finance Invoices --json
  spo item list /sites/finance Invoices --field Title,Status,Author/Title
  spo item list /sites/finance Invoices --filter \"Modified ge datetime'2026-01-31T00:00:00Z'\"
  spo item list /sites/finance Invoices --field Title,Status --jsonl"
    )]
    List(ItemList),
    #[command(
        about = "Show one row of a list or library",
        long_about = "\
Show one row of a list or library, by the id that 'spo item list' shows.

Columns go by the names that 'spo list fields' shows. A person or lookup \
column needs the part of it that you want: Author/Title. Without --field, \
SharePoint chooses the columns, and leaves out some that it computes; for a \
library, spo adds the file's name (FileLeafRef) and path (FileRef).",
        after_help = "\
Examples:
  spo item get /sites/finance Invoices 7
  spo item get /sites/finance Invoices 7 --field Title,Status,Author/Title --json"
    )]
    Get(ItemGet),
    #[command(
        about = "Create a row in a list",
        long_about = format!("Create a row in a list. A library's rows are its files: use 'spo file upload'.\n\n{}", row_write::VALUES),
        after_help = "\
Examples:
  spo item create /sites/finance Invoices --field Title=INV-007 --field Amount=12.5 --dry-run
  spo item create /sites/finance Invoices --field Title=INV-007 --yes --json"
    )]
    Create(ItemCreate),
    #[command(
        about = "Change columns of one row",
        long_about = format!("Change the columns that you name in one row, and no others. The request names the version in the plan, so that SharePoint can refuse it if the row has changed since. It works in a library too, for the columns of a file.\n\n{}", row_write::VALUES),
        after_help = "\
Examples:
  spo item set /sites/finance Invoices 7 --field Status=Paid --dry-run
  spo item set /sites/finance Invoices 7 --field Status=Paid --field Note= --yes"
    )]
    Set(ItemSet),
    #[command(
        about = "Move one row of a list to the recycle bin",
        long_about = "\
Move one row of a list to the recycle bin of the site, with its attachments. \
A library's rows are its files: use 'spo file delete'. spo cannot restore a \
row yet; the site's recycle bin page can.",
        after_help = "\
Examples:
  spo item delete /sites/finance Invoices 7 --dry-run
  spo item delete /sites/finance Invoices 7 --yes"
    )]
    Delete(RowArgs),
}

#[derive(Debug, Clone, Args)]
pub struct ItemGet {
    #[command(flatten)]
    target: ListArgs,
    #[arg(
        value_name = "ID",
        value_parser = clap::value_parser!(u32).range(1..),
        help = "Id of the row, a whole number"
    )]
    id: u32,
    #[command(flatten)]
    columns: Columns,
}

/// The columns to read, as typed.
#[derive(Debug, Clone, Args)]
pub struct Columns {
    #[arg(
        long = "field",
        value_name = "NAME",
        value_delimiter = ',',
        help = "Column to read, by the name 'spo list fields' shows; repeat it or separate names \
with commas (default: those SharePoint sends)"
    )]
    fields: Vec<String>,
}

impl Columns {
    fn check(&self) -> Result<Vec<ODataField>> {
        self.fields
            .iter()
            .map(|name| ODataField::parse(name))
            .collect()
    }
}

#[derive(Debug, Clone, Args)]
pub struct ItemList {
    #[command(flatten)]
    target: ListArgs,
    #[command(flatten)]
    columns: Columns,
    #[arg(
        long,
        value_name = "EXPR",
        help = "OData filter that SharePoint applies, such as \"Status eq 'Open'\""
    )]
    filter: Option<String>,
    #[arg(long, value_name = "N", value_parser = super::file::limit, help = "Stop after N rows")]
    limit: Option<usize>,
    #[arg(
        long,
        help = "Print one JSON object per line as the rows are read, then one with the outcome; \
wins over --json and --plain"
    )]
    jsonl: bool,
}

pub enum Ready {
    List(Rows),
    Get {
        target: ListTarget,
        id: u32,
        fields: Vec<ODataField>,
    },
    Write(row_write::Ready),
}

pub struct Rows {
    target: ListTarget,
    fields: Vec<ODataField>,
    filter: Option<ODataExpr>,
    limit: Option<usize>,
    jsonl: bool,
}

/// What a read in windows of ID claims when every window answered.
pub(super) const WINDOWS_WHOLE: &str = "\
read in windows of ID, because the list is over the list view threshold and SharePoint refused \
the filter whole. Every window from ID 1 to the newest row answered to its end. Rows added \
during the read are not in it, and nothing counts the rows that match a filter";
const WINDOWS_PART: &str = "\
read in windows of ID, because the list is over the list view threshold and SharePoint refused \
the filter whole";
/// The same for windows of the filter's column.
const COLUMN_WHOLE: &str = "\
read in windows of the filter's column, because the list is over the list view threshold and \
SharePoint refused the filter whole and within windows of ID. Every window of the filter's range \
answered to its end. A row whose value in that column changed during the read may be missing, \
rows added during the read may not be in it, and nothing counts the rows that match a filter";
const COLUMN_PART: &str = "\
read in windows of the filter's column, because the list is over the list view threshold and \
SharePoint refused the filter whole and within windows of ID";
const FILTERED: &str = "\
SharePoint sent the rows to the end, and nothing counts the rows that match a filter, so whether \
any is missing is not known";
const UNORDERED: &str = "\
SharePoint did not send the rows in the order of their IDs, so a row sent twice would not have \
been noticed";

impl ItemCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::List(_) => "item list",
            Self::Get(_) => "item get",
            Self::Create(_) => row_write::CREATE.command,
            Self::Set(_) => row_write::SET.command,
            Self::Delete(_) => row_write::DELETE.command,
        }
    }

    pub fn check(self) -> Result<Ready> {
        Ok(match self {
            Self::List(args) => Ready::List(Rows {
                target: args.target.check()?,
                fields: args.columns.check()?,
                filter: args.filter.as_deref().map(ODataExpr::parse).transpose()?,
                limit: args.limit,
                jsonl: args.jsonl,
            }),
            Self::Get(args) => Ready::Get {
                target: args.target.check()?,
                id: args.id,
                fields: args.columns.check()?,
            },
            Self::Create(args) => Ready::Write(args.check()?),
            Self::Set(args) => Ready::Write(args.check()?),
            Self::Delete(args) => Ready::Write(args.check()?),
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
            Self::List(rows) => rows.run(env, options, session).await,
            Self::Get { target, id, fields } => {
                get(env, options, session, &target, id, &fields).await
            }
        }
    }
}

async fn get(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &ListTarget,
    id: u32,
    fields: &[ODataField],
) -> Result<Outcome> {
    let (place, list) = target.open(env, session).await?;
    let row = rest::row(
        &session.transport,
        &place,
        list.reference()?,
        id,
        fields,
        list.is_library(),
        &mut env.stderr,
    )
    .await?;
    if row.get("Id").and_then(Value::as_u64) != Some(u64::from(id)) {
        return Err(SpoError::message(format!(
            "SharePoint's answer is not row {id}; run the command again with --trace to record it"
        )));
    }
    let names: Vec<String> = if fields.is_empty() {
        let sent = row.as_object().into_iter().flat_map(|row| row.keys());
        // The id is sent twice, as `Id` and `ID`.
        sent.filter(|name| *name != "ID" || row.get("ID") != row.get("Id"))
            .cloned()
            .collect()
    } else {
        table(fields, false, &[]).0
    };
    let rows = names
        .into_iter()
        .map(|name| {
            let value = cell(&row, &name.split('/').collect::<Vec<_>>());
            vec![name, value]
        })
        .collect();
    deliver(
        env,
        options,
        row_json(&row),
        1,
        &Completeness::default(),
        Human::Table {
            about: about(session, &place, &list)?,
            headers: &["NAME", "VALUE"],
            rows,
        },
    )
}

impl Rows {
    async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
    ) -> Result<Outcome> {
        let (place, list) = self.target.open(env, session).await?;
        let marker = if self.jsonl && options.wrap_untrusted {
            let id = untrusted_id()?;
            use std::io::Write;
            writeln!(env.stderr, "{}", untrusted_notice(&id))?;
            Some(id)
        } else {
            None
        };
        let wanted = rest::RowQuery {
            fields: &self.fields,
            library: list.is_library(),
            filter: self.filter.as_ref(),
            limit: self.limit,
        };
        let mut left_out = false;
        let read = if self.jsonl {
            // Each page is printed and dropped, so the rows are never all
            // here.
            let (stdout, redactor) = (&mut env.stdout, &env.redactor);
            let mut print = |rows: Vec<Value>| -> Result<()> {
                for row in &rows {
                    let record = row_json(row);
                    left_out |=
                        !write_json_line(stdout, redactor, marker.as_deref(), record, &["id"])?;
                }
                Ok(())
            };
            rest::read_rows(
                &session.transport,
                &place,
                list.reference()?,
                &wanted,
                Some(&mut print),
                &mut env.stderr,
            )
            .await
            .map_err(|error| self.hint(error))?
        } else {
            rest::read_rows(
                &session.transport,
                &place,
                list.reference()?,
                &wanted,
                None,
                &mut env.stderr,
            )
            .await
            .map_err(|error| self.hint(error))?
        };
        let listing = read.listing;
        // Printed row by row, the rows are told apart by their rising ids.
        let distinct = if self.jsonl {
            read.count
        } else {
            listing.distinct_rows()
        };
        let no_total = listing.no_total();
        let mut reasons: Vec<String> = listing.stopped.into_iter().collect();
        if let (Some(_), true) = (&read.column, read.repeated > 0) {
            reasons.push(format!(
                "SharePoint sent {} rows in more than one window of the column; each is here \
                 once. A row that changed while the list was read does that, so run the command \
                 again",
                read.repeated
            ));
        } else if read.repeated > 0 {
            reasons.push(format!(
                "SharePoint sent {} rows twice, one after the other; each is here once, and \
                 the list probably changed while it was read, so run the command again",
                read.repeated
            ));
        }
        if left_out {
            reasons.push("a row held a secret and was left out".to_owned());
        }
        if distinct < listing.items.len() && reasons.is_empty() {
            reasons.push(
                "SharePoint sent some rows more than once, so the list probably changed while it \
                 was read; run the command again"
                    .to_owned(),
            );
        }
        if self.filter.is_none() && !listing.limited && reasons.is_empty() {
            reasons.extend(shortfall(env, session, &place, &list, distinct as u64).await);
        }
        // What is claimed of a read in windows: that each window ended, and
        // no more. So it is not called complete.
        let by_id = read.windows.as_ref().map(|windows| {
            let note = if windows.whole {
                WINDOWS_WHOLE
            } else {
                WINDOWS_PART
            };
            (note, windows.whole)
        });
        let by_column = read.column.as_ref().map(|windows| {
            let note = if windows.whole {
                COLUMN_WHOLE
            } else {
                COLUMN_PART
            };
            (note, windows.whole)
        });
        let windows = by_column.or(by_id);
        // Which way the filter was answered. Windows of ID
        // and of a column of dates were answered on one list (Observed); of
        // a column of numbers it is an Assumption. The output says which it
        // was.
        let way = self.filter.as_ref().map(|_| match &read.column {
            Some(windows) => format!("windows of the column {}", windows.column),
            None if read.windows.is_some() => "windows of ID".to_owned(),
            None => "whole".to_owned(),
        });
        if let (true, Some(way)) = (options.verbose, &way) {
            use std::io::Write;
            let asked = read.column.as_ref().map_or_else(String::new, |windows| {
                format!(" ({} windows asked for)", windows.asked)
            });
            writeln!(env.stderr, "The filter was read: {way}{asked}.")?;
        }
        let completeness = Completeness {
            limited: listing.limited,
            reasons,
            note: windows.map(|(note, _)| note),
            unknown: windows
                .and_then(|(note, whole)| whole.then_some(note))
                .or(read.unordered.then_some(UNORDERED))
                .or((self.filter.is_some() && no_total).then_some(FILTERED)),
            also: None,
        };
        if self.jsonl {
            write_json_line(
                &mut env.stdout,
                &env.redactor,
                marker.as_deref(),
                json!({ "outcome": outcome_json(&completeness, way.as_deref()), "count": read.count }),
                &[],
            )?;
            return Ok(Outcome::finished(completeness.exit_code(), None));
        }
        let (headers, rows) = table(&self.fields, list.is_library(), &listing.items);
        let headers: Vec<&str> = headers.iter().map(String::as_str).collect();
        let mut outcome = deliver(
            env,
            options,
            listing.items.iter().map(row_json).collect(),
            listing.items.len(),
            &completeness,
            Human::Table {
                about: about(session, &place, &list)?,
                headers: &headers,
                rows,
            },
        )?;
        // Bare results have no outcome to put it in.
        let said = outcome.stdout_value.as_mut();
        let said = said.and_then(|document| document.get_mut("outcome")?.as_object_mut());
        if let (Some(said), Some(way)) = (said, way) {
            said.insert("read".into(), way.into());
        }
        Ok(outcome)
    }
}

/// The outcome, and with a filter the way it was read: `whole`,
/// `windows of ID` or `windows of the column <name>`.
fn outcome_json(completeness: &Completeness, way: Option<&str>) -> Value {
    let mut outcome = completeness.to_json();
    if let (Some(object), Some(way)) = (outcome.as_object_mut(), way) {
        object.insert("read".into(), way.into());
    }
    outcome
}

impl Rows {
    /// Says where the column names are, when SharePoint refuses a read that
    /// named columns and its code does not say why. A filter on a column
    /// that the list does not have gets SharePoint's general code under HTTP
    /// 500, and a `$select` of one gets `-1` under HTTP 400 (Observed). So
    /// do other mistakes, and so the cause is not claimed.
    fn hint(&self, error: SpoError) -> SpoError {
        let unexplained = error.api().is_some_and(|refusal| {
            refusal.kind == ErrorKind::Other && matches!(refusal.status, 400 | 500)
        });
        let what = match (self.filter.is_some(), self.fields.is_empty()) {
            _ if !unexplained => return error,
            (false, true) => return error,
            (true, true) => "--filter takes",
            (false, false) => "--field takes",
            (true, false) => "--filter and --field take",
        };
        error.context(format!(
            "SharePoint refused the request, and its code does not say why. If it names a column \
             that the list does not have: 'spo list fields <site> <list>' shows the names that \
             {what}"
        ))
    }
}

/// Why the rows sent may not be all of them. SharePoint leaves out, without
/// a word, rows that the account may not see, and only the list's own count
/// gives them away. A row deleted during the read lowers that count as well,
/// so a shortfall is checked against a new one. A row added and another
/// hidden at the same time cancel out: nothing SharePoint sends would show it.
pub async fn shortfall(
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
    match counted_more(env, session, place, list, sent).await? {
        Some(now) => Some(format!(
            "the list says it holds {now} rows and SharePoint sent {sent}; the others may be \
             hidden from this account, or be something that SharePoint counts and does not list"
        )),
        None => Some(format!(
            "the list said it held {before} rows and SharePoint sent {sent}; its count could not \
             be read again, so the others may be hidden from this account or deleted since"
        )),
    }
}

/// Whether a list counts more rows than the `sent` ones, also when its count
/// is read again: `Some(Some(count))` with the new count, `Some(None)` when
/// it could not be read again, and `None` when nothing is short, or the list
/// gave no count at all.
pub async fn counted_more(
    env: &mut Env,
    session: &Session,
    place: &Place,
    list: &List,
    sent: u64,
) -> Option<Option<u64>> {
    if list.items? <= sent {
        return None;
    }
    // By its id: the title may have passed to another list.
    let again = match list.reference() {
        Ok(id) => rest::list(&session.transport, place, &id, &mut env.stderr).await,
        Err(error) => Err(error),
    };
    match again.ok().and_then(|list| list.items) {
        Some(now) if now <= sent => None,
        now => Some(now),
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
