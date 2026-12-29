//! `item create`, `item set` and `item delete`: one row of a list.

use clap::Args;
use serde_json::{json, Map, Value};

use super::list::{shown, ListArgs, ListTarget};
use super::Session;
use crate::capability::{Need, SHAREPOINT_WRITE};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::list::{row_json, Column, List};
use crate::odata::{is_moment, ODataField};
use crate::output::{hidden_characters, OutputOptions};
use crate::path::Place;
use crate::routes::{ListRef, WriteRoute};
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};
use crate::surface::rest;
use crate::token::Access;

const fn need(command: &'static str) -> Need {
    Need {
        command,
        access: Access::Write,
        resources: &[Resource::Tenant],
        graph: &[],
        sharepoint: SHAREPOINT_WRITE,
        role: None,
        per_site: true,
    }
}

pub const CREATE: Need = need("item create");
pub const SET: Need = need("item set");
pub const DELETE: Need = need("item delete");

pub const VALUES: &str = "\
Columns go by the names that 'spo list fields' shows. A value is sent as you \
type it, for the type of its column: text and choices as they are, a number \
such as 12.5, true or false for a yes/no column, and a date and time in UTC \
such as 2026-01-31T09:00:00Z. Nothing after the = empties any but a \
yes/no column. spo \
cannot write other types yet, such as people, lookups and links.";

#[derive(Debug, Clone, Args)]
pub struct Values {
    #[arg(
        long = "field",
        value_name = "NAME=VALUE",
        required = true,
        help = "Column to write and its new value; repeat it for more columns"
    )]
    fields: Vec<String>,
}

#[derive(Debug, Clone, Args)]
pub struct ItemCreate {
    #[command(flatten)]
    target: ListArgs,
    #[command(flatten)]
    values: Values,
}

#[derive(Debug, Clone, Args)]
pub struct RowArgs {
    #[command(flatten)]
    target: ListArgs,
    #[arg(
        value_name = "ID",
        value_parser = clap::value_parser!(u32).range(1..),
        help = "Id of the row, a whole number"
    )]
    id: u32,
}

#[derive(Debug, Clone, Args)]
pub struct ItemSet {
    #[command(flatten)]
    row: RowArgs,
    #[command(flatten)]
    values: Values,
}

/// Names and values as typed. The types come from the list.
type Typed = Vec<(ODataField, String)>;

impl Values {
    fn check(self) -> Result<Typed> {
        let mut values: Typed = Vec::new();
        for text in &self.fields {
            let (name, value) = text.split_once('=').ok_or_else(|| {
                SpoError::message("--field takes NAME=VALUE here, such as Title=Report")
            })?;
            let name = ODataField::parse(name)?;
            if name.expanded().is_some() {
                return Err(SpoError::message(
                    "--field takes a column here, not a part of one such as Author/Title",
                ));
            }
            if values
                .iter()
                .any(|(other, _)| other.as_str().eq_ignore_ascii_case(name.as_str()))
            {
                return Err(SpoError::message(format!(
                    "--field names the column {} twice",
                    name.as_str()
                )));
            }
            values.push((name, value.to_owned()));
        }
        Ok(values)
    }
}

pub enum Ready {
    Create {
        target: ListTarget,
        values: Typed,
    },
    Set {
        target: ListTarget,
        id: u32,
        values: Typed,
    },
    Delete {
        target: ListTarget,
        id: u32,
    },
}

impl ItemCreate {
    pub fn check(self) -> Result<Ready> {
        Ok(Ready::Create {
            target: self.target.check()?,
            values: self.values.check()?,
        })
    }
}

impl ItemSet {
    pub fn check(self) -> Result<Ready> {
        Ok(Ready::Set {
            target: self.row.target.check()?,
            id: self.row.id,
            values: self.values.check()?,
        })
    }
}

impl RowArgs {
    pub fn check(self) -> Result<Ready> {
        Ok(Ready::Delete {
            target: self.target.check()?,
            id: self.id,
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
        let (Self::Create { target, .. } | Self::Set { target, .. } | Self::Delete { target, .. }) =
            &self;
        let (place, list) = target.open(env, session).await?;
        let on = On {
            session,
            options,
            approval,
            id: list.reference()?,
            place,
            list,
        };
        match self {
            Self::Create { values, .. } => on.create(env, &values).await,
            Self::Set { id, values, .. } => on.set(env, id, &values).await,
            Self::Delete { id, .. } => on.recycle(env, id).await,
        }
    }
}

fn refuse<T>(what: &str) -> Result<T> {
    Err(SpoError::message(format!(
        "nothing was sent, because {what}"
    )))
}

/// A list that a command writes to.
struct On<'a> {
    session: &'a Session,
    options: &'a OutputOptions,
    approval: &'a Approval,
    place: Place,
    list: List,
    id: ListRef,
}

/// One column and what is sent for it.
struct Cell {
    name: ODataField,
    value: Value,
}

impl On<'_> {
    fn title(&self) -> &str {
        self.list.title.as_deref().unwrap_or("[not named]")
    }

    fn site(&self) -> Result<String> {
        Ok(self.place.address(self.session.hosts()?))
    }

    /// Rows that are not files.
    fn only_a_list(&self, instead: &str) -> Result<()> {
        if self.list.base_type == Some(0) {
            return Ok(());
        }
        refuse(&format!(
            "\"{}\" is not an ordinary list, but a {}. {instead}",
            self.title(),
            self.list.kind()
        ))
    }

    /// The values in the form that each column's type wants (R-24), and what
    /// the plan has to say about them. For a new row also what is left out.
    async fn cells(
        &self,
        env: &mut Env,
        values: &Typed,
        new: bool,
    ) -> Result<(Vec<Cell>, Vec<String>)> {
        let listing = rest::columns(
            &self.session.transport,
            &self.place,
            self.id.clone(),
            true,
            &mut env.stderr,
        )
        .await?;
        if let Some(reason) = &listing.stopped {
            return refuse(&format!(
                "the columns of the list could not all be read: {reason}"
            ));
        }
        let columns: Vec<Column> = listing.items.iter().map(Column::read).collect();
        let mut warnings = Vec::new();
        let mut cells = Vec::new();
        for (name, text) in values {
            let typed = name.as_str();
            let Some(column) = columns
                .iter()
                .find(|column| column.name.as_deref() == Some(typed))
            else {
                return refuse(&format!(
                    "the list has no column {typed}. 'spo list fields' shows the names"
                ));
            };
            if column.read_only != Some(false) || column.hidden != Some(false) {
                return refuse(&format!(
                    "SharePoint does not show {typed} as a column that people may write"
                ));
            }
            let value = value(column.kind.as_deref().unwrap_or_default(), text)
                .or_else(|reason| refuse(&format!("{typed} {reason}")))?;
            if column.kind.as_deref() == Some("Choice")
                && !text.is_empty()
                && !column
                    .choices
                    .iter()
                    .flatten()
                    .any(|choice| choice.as_str() == Some(text))
            {
                warnings.push(format!(
                    "\"{text}\" is not one of the choices that {typed} offers. SharePoint may store \
                     it all the same"
                ));
            }
            if column.required == Some(true) && text.is_empty() {
                warnings.push(format!("the list requires a value in {typed}"));
            }
            let hidden = hidden_characters(text);
            if !hidden.is_empty() {
                warnings.push(format!(
                    "the value of {typed} holds characters that cannot be seen here: {}",
                    hidden.join(", ")
                ));
            }
            cells.push(Cell {
                name: name.clone(),
                value,
            });
        }
        if new {
            let left_out: Vec<String> = columns
                .iter()
                .filter(|column| {
                    column.required == Some(true)
                        && column.read_only == Some(false)
                        && column.hidden == Some(false)
                })
                .filter_map(|column| column.name.clone())
                .filter(|name| !values.iter().any(|(typed, _)| typed.as_str() == name))
                .collect();
            if !left_out.is_empty() {
                warnings.push(format!(
                    "the list requires a value in {}, and none was given. SharePoint may store the \
                     row all the same",
                    left_out.join(", ")
                ));
            }
        }
        Ok((cells, warnings))
    }

    async fn row(&self, env: &mut Env, id: u32, cells: &[Cell]) -> Result<(Value, Option<String>)> {
        let mut fields: Vec<ODataField> = cells.iter().map(|cell| cell.name.clone()).collect();
        // Without columns SharePoint sends its own choice, this one included.
        if !fields.is_empty() {
            fields.push(ODataField::parse("FileSystemObjectType")?);
        }
        let (row, e_tag) = rest::versioned_row(
            &self.session.transport,
            &self.place,
            self.id.clone(),
            id,
            &fields,
            &mut env.stderr,
        )
        .await?;
        if row.get("Id").and_then(Value::as_u64) != Some(u64::from(id)) {
            return Err(SpoError::message(format!(
                "SharePoint's answer is not row {id}; run the command again with --trace to record \
                 it"
            )));
        }
        Ok((row, e_tag))
    }

    /// The row as it is now, with its version.
    async fn current(&self, env: &mut Env, id: u32, cells: &[Cell]) -> Result<(Value, String)> {
        match self.row(env, id, cells).await? {
            // A weak tag may stay the same when the row changes.
            (_, Some(e_tag)) if e_tag.starts_with("W/") => {
                refuse("SharePoint gave a version of the row that does not name one version")
            }
            (row, Some(e_tag)) => match row.get("FileSystemObjectType").and_then(Value::as_u64) {
                Some(0) => Ok((row, e_tag)),
                // 1 is a folder, which a delete would take with all it holds.
                _ => refuse("SharePoint does not show it as one row. It may be a folder"),
            },
            (_, None) => refuse("SharePoint did not say which version of the row is there"),
        }
    }

    async fn create(&self, env: &mut Env, values: &Typed) -> Result<Outcome> {
        self.only_a_list("Use 'spo file upload' for a library")?;
        let (cells, warnings) = self.cells(env, values, true).await?;
        let mut effects = vec![format!(
            "Creates a row in the list \"{}\" of {}",
            self.title(),
            self.site()?
        )];
        effects.extend(
            cells
                .iter()
                .map(|cell| format!("{} will be {}", cell.name.as_str(), said(&cell.value))),
        );
        effects.push("To undo it, delete the row".to_owned());
        let plan = WritePlan::new(
            self.session,
            PlanInput {
                command: CREATE.command,
                route: WriteRoute::CreateRow {
                    web: self.place.clone(),
                    list: self.id.clone(),
                },
                body: body(&cells),
                if_match: None,
                version: None,
                content: None,
                effects,
                warnings,
                preflight: vec!["the list has these columns, and they can be written".to_owned()],
            },
        )?;
        let sent = match safety::begin(env, self.options, self.session, self.approval, plan).await?
        {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let id = match &sent.answer {
            WriteAnswer::Accepted(answer) => answer
                .get("Id")
                .and_then(Value::as_u64)
                .and_then(|id| u32::try_from(id).ok())
                .ok_or_else(|| {
                    "SharePoint accepted the request, but did not say which row it made".to_owned()
                }),
            WriteAnswer::Unclear(reason) => Err(format!(
                "the request got no clear answer ({reason}). The row may be there, so look with \
                 'spo item list' before you repeat the command"
            )),
        };
        let (check, row) = match id {
            Err(reason) => (Check::Unverified(reason), None),
            Ok(id) => {
                let found = self.row(env, id, &cells).await;
                let check = compare(&sent.answer, &found, &cells, id);
                // Its id is known even if it could not be read.
                let row = found.map_or_else(|_| json!({ "Id": id }), |(row, _)| row);
                (check, Some(row))
            }
        };
        self.report(env, sent, &check, row)
    }

    async fn set(&self, env: &mut Env, id: u32, values: &Typed) -> Result<Outcome> {
        let (mut cells, warnings) = self.cells(env, values, false).await?;
        let (row, e_tag) = self.current(env, id, &cells).await?;
        if self.list.base_type != Some(0) && !self.list.is_library() {
            return refuse("that is neither an ordinary list nor a library");
        }
        if let Some(cell) = cells
            .iter()
            .find(|cell| row.get(cell.name.as_str()).is_none())
        {
            return refuse(&format!(
                "SharePoint did not show what {} holds now",
                cell.name.as_str()
            ));
        }
        let mut effects = vec![format!(
            "Changes {} {id} of \"{}\" in {}",
            if self.list.is_library() {
                "the columns of file"
            } else {
                "row"
            },
            self.title(),
            self.site()?
        )];
        // Only what changes is sent.
        cells.retain(|cell| {
            let name = cell.name.as_str();
            let old = &row[name];
            let stays = same(&cell.value, old);
            effects.push(if stays {
                format!("{name} is {} already and is not sent", said(old))
            } else {
                format!("{name}: from {} to {}", said(old), said(&cell.value))
            });
            !stays
        });
        if cells.is_empty() {
            return refuse("the row has these values already");
        }
        effects.push(
            "The old values can be brought back from the row's version history only if the list \
             keeps one"
                .to_owned(),
        );
        let plan = WritePlan::new(
            self.session,
            PlanInput {
                command: SET.command,
                route: WriteRoute::ChangeRow {
                    web: self.place.clone(),
                    list: self.id.clone(),
                    id,
                },
                body: body(&cells),
                if_match: Some(e_tag),
                version: None,
                content: None,
                effects,
                warnings,
                preflight: vec!["the row is there".to_owned()],
            },
        )?;
        let progress = safety::begin(env, self.options, self.session, self.approval, plan)
            .await
            .map_err(|error| match error.api() {
                Some(refusal) if refusal.status == 412 => error.context(
                    "nothing was changed, because the row has changed since the plan was made. \
                     Look at it, then run the command again",
                ),
                _ => error,
            })?;
        let sent = match progress {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let found = self.row(env, id, &cells).await;
        let check = compare(&sent.answer, &found, &cells, id);
        self.report(env, sent, &check, found.ok().map(|(row, _)| row))
    }

    async fn recycle(&self, env: &mut Env, id: u32) -> Result<Outcome> {
        self.only_a_list("Use 'spo file delete' or 'spo folder delete' for a library")?;
        let (row, e_tag) = self.current(env, id, &[]).await?;
        let title = row.get("Title").filter(|title| title.is_string());
        let plan = WritePlan::new(
            self.session,
            PlanInput {
                command: DELETE.command,
                route: WriteRoute::RecycleRow {
                    web: self.place.clone(),
                    list: self.id.clone(),
                    id,
                },
                body: Value::Null,
                // Nothing says that this request obeys an `If-Match`.
                if_match: None,
                version: Some(e_tag.clone()),
                content: None,
                effects: vec![
                    format!(
                        "Deletes row {id}{} of the list \"{}\" in {}, with its attachments",
                        title.map_or_else(String::new, |title| format!(", {},", said(title))),
                        self.title(),
                        self.site()?
                    ),
                    "It goes to the recycle bin of the site for 93 days, unless somebody empties \
                     the bin first. spo cannot restore a row; the site's recycle bin page can"
                        .to_owned(),
                ],
                warnings: vec![
                    "a change that somebody makes to the row in the moment before the request \
                     arrives is not noticed"
                        .to_owned(),
                ],
                preflight: vec![format!(
                    "the row is there, last changed at {}",
                    row.get("Modified")
                        .and_then(Value::as_str)
                        .unwrap_or("[not shown]")
                )],
            },
        )?;
        let look = async |env: &mut Env| {
            let (_, now) = self.current(env, id, &[]).await.map_err(|error| {
                error.context("nothing was sent, because the row could not be read again")
            })?;
            if now == e_tag {
                return Ok(());
            }
            refuse(
                "the row has changed since the plan was made. Look at it, then run the command \
                 again",
            )
        };
        let progress =
            safety::begin_after(env, self.options, self.session, self.approval, plan, look).await?;
        let sent = match progress {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let found = self.row(env, id, &[]).await.map(|_| ());
        let check = gone(&sent.answer, &found);
        self.report(env, sent, &check, Some(row))
    }

    fn report(
        &self,
        env: &mut Env,
        sent: Box<safety::Sent>,
        check: &Check,
        row: Option<Value>,
    ) -> Result<Outcome> {
        let mut fields = vec![("Site", self.site()?), ("List", self.title().to_owned())];
        if let Some(row) = &row {
            fields.push(("Row", shown(row.get("Id"))));
        }
        let result = row.as_ref().map(row_json);
        safety::report(env, self.options, sent, check, result, fields)
    }
}

fn body(cells: &[Cell]) -> Value {
    cells
        .iter()
        .map(|cell| (cell.name.as_str().to_owned(), cell.value.clone()))
        .collect::<Map<_, _>>()
        .into()
}

/// A value for a person: text in quotes.
fn said(value: &Value) -> String {
    match value {
        Value::Null => "empty".to_owned(),
        Value::String(text) if text.is_empty() => "empty".to_owned(),
        other => other.to_string(),
    }
}

/// The JSON of a value for a column of this type, or why there is none.
fn value(kind: &str, text: &str) -> std::result::Result<Value, String> {
    match kind {
        "Text" | "Note" | "Choice" => Ok(text.into()),
        "Number" | "Currency" | "DateTime" if text.is_empty() => Ok(Value::Null),
        "Number" | "Currency" => number(text).ok_or_else(|| {
            "holds numbers: give one with a point for decimals, at most 15 digits, and no exponent or zeros in \
             front, such as 12.5"
                .to_owned()
        }),
        "DateTime" if is_moment(text) => Ok(text.into()),
        "DateTime" => {
            Err("holds a date and time: give it in UTC, such as 2026-01-31T09:00:00Z".to_owned())
        }
        "Boolean" => match text {
            "true" => Ok(true.into()),
            "false" => Ok(false.into()),
            _ => Err("is a yes/no column: give true or false".to_owned()),
        },
        "" => Err("has a type that SharePoint did not name".to_owned()),
        other => Err(format!(
            "is a column of type {other}, which spo cannot write yet"
        )),
    }
}

/// A number that SharePoint, which keeps 15 digits (Docs), can hold as typed.
fn number(text: &str) -> Option<Value> {
    // An exponent can make a number too small to keep.
    if text.contains(['e', 'E']) {
        return None;
    }
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    let value: Value = serde_json::from_str(text).ok()?;
    let finite = value.as_f64().is_some_and(f64::is_finite);
    (digits <= 15 && finite && text.trim() == text).then_some(value)
}

/// Whether SharePoint shows what was sent. It keeps no difference between
/// an empty text and none, and may write line ends in its own way.
fn same(sent: &Value, found: &Value) -> bool {
    let text = |value: &Value| match value {
        Value::Null => Some(String::new()),
        Value::String(text) => Some(text.replace("\r\n", "\n")),
        _ => None,
    };
    match (sent, found) {
        (Value::Number(sent), Value::Number(found)) => sent.as_f64() == found.as_f64(),
        (Value::Bool(sent), Value::Bool(found)) => sent == found,
        _ => text(sent).is_some_and(|sent| text(found) == Some(sent)),
    }
}

/// What the read after a change says about it.
fn compare(
    answer: &WriteAnswer,
    found: &Result<(Value, Option<String>)>,
    cells: &[Cell],
    id: u32,
) -> Check {
    let row = match (answer, found) {
        (_, Ok((row, _))) => row,
        (WriteAnswer::Accepted(_), Err(error)) => {
            return Check::Unverified(format!(
                "SharePoint accepted the request, but row {id} could not be read back: {error}"
            ))
        }
        (WriteAnswer::Unclear(reason), Err(error)) => {
            return Check::Unverified(format!(
                "the request got no clear answer ({reason}), and row {id} could not be read back: \
                 {error}"
            ))
        }
    };
    let named = |wanted: &dyn Fn(&Cell) -> bool| {
        let names: Vec<&str> = cells
            .iter()
            .filter(|cell| wanted(cell))
            .map(|cell| cell.name.as_str())
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    };
    let other = named(&|cell| {
        row.get(cell.name.as_str())
            .is_some_and(|found| !same(&cell.value, found))
    });
    let silent = named(&|cell| row.get(cell.name.as_str()).is_none());
    match (answer, other, silent) {
        (WriteAnswer::Unclear(reason), None, None) => Check::Unverified(format!(
            "the request got no clear answer ({reason}). Row {id} has the new values now. This \
             request may have set them, or someone else"
        )),
        (WriteAnswer::Unclear(reason), ..) => Check::Unverified(format!(
            "the request got no clear answer ({reason}), and row {id} does not show all the new \
             values. They may still appear, so look again before you repeat the command"
        )),
        (WriteAnswer::Accepted(_), Some(other), _) => Check::Different(format!(
            "SharePoint accepted the request, but row {id} has another value in {other}"
        )),
        (WriteAnswer::Accepted(_), None, Some(silent)) => Check::Unverified(format!(
            "SharePoint accepted the request, but did not show the value of {silent} in row {id}"
        )),
        (WriteAnswer::Accepted(_), None, None) => Check::Verified,
    }
}

/// What the read after a delete says about it. Only a 404 means gone.
fn gone(answer: &WriteAnswer, found: &Result<()>) -> Check {
    let absent = found.as_ref().err().is_some_and(SpoError::is_absent);
    match (answer, found) {
        (WriteAnswer::Accepted(_), Err(_)) if absent => Check::Verified,
        (WriteAnswer::Accepted(_), Err(error)) => Check::Unverified(format!(
            "SharePoint accepted the request, but whether the row is gone could not be read: \
             {error}"
        )),
        (WriteAnswer::Accepted(_), Ok(())) => {
            Check::Different("SharePoint accepted the request, but still shows the row".to_owned())
        }
        (WriteAnswer::Unclear(reason), Err(_)) if absent => Check::Unverified(format!(
            "the request got no clear answer ({reason}). SharePoint no longer shows the row. This \
             request may have deleted it, or someone else"
        )),
        (WriteAnswer::Unclear(reason), Err(error)) => Check::Unverified(format!(
            "the request got no clear answer ({reason}), and whether the row is gone could not be \
             read: {error}"
        )),
        (WriteAnswer::Unclear(reason), Ok(())) => Check::Unverified(format!(
            "the request got no clear answer ({reason}), and the row is still there. It may still \
             go, so look again before you repeat the command"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-24: nothing turns one value into another on the way.
    #[test]
    fn a_value_has_the_type_of_its_column_and_not_of_its_look() {
        for text in ["007", "1.0", "1e5", "true", "null", "", " a ", "a=b"] {
            for kind in ["Text", "Note", "Choice"] {
                assert_eq!(value(kind, text), Ok(json!(text)), "{kind} {text:?}");
            }
        }
        assert_eq!(value("Number", "12.5"), Ok(json!(12.5)));
        assert_eq!(value("Currency", "-3"), Ok(json!(-3)));
        assert_eq!(value("Number", ""), Ok(Value::Null));
        for bad in [
            "007",
            "1,5",
            "abc",
            "true",
            "null",
            " 1",
            "\"1\"",
            "1234567890123456",
            "1e999",
            "1e-999",
            "1e5",
            "[1]",
        ] {
            assert!(value("Number", bad).is_err(), "{bad}");
        }
        assert_eq!(value("Boolean", "false"), Ok(json!(false)));
        for bad in ["", "0", "Yes", "TRUE"] {
            assert!(value("Boolean", bad).is_err(), "{bad}");
        }
        let moment = "2026-01-31T09:00:00Z";
        assert_eq!(value("DateTime", moment), Ok(json!(moment)));
        for bad in ["2026-01-31", "31.01.2026", "2026-01-31T09:00:00+01:00"] {
            assert!(value("DateTime", bad).is_err(), "{bad}");
        }
        for kind in ["User", "Lookup", "URL", "MultiChoice", "File", ""] {
            assert!(value(kind, "x").is_err(), "{kind}");
        }
    }

    #[test]
    fn a_value_is_compared_as_what_it_is() {
        for (sent, found) in [
            (json!("a\nb"), json!("a\r\nb")),
            (json!(""), Value::Null),
            (json!(3), json!(3.0)),
        ] {
            assert!(same(&sent, &found), "{sent} {found}");
        }
        for (sent, found) in [
            (json!("007"), json!(7)),
            (json!("7"), json!(7)),
            (json!(false), Value::Null),
            (json!(0), Value::Null),
            (json!("a"), json!("a ")),
        ] {
            assert!(!same(&sent, &found), "{sent} {found}");
        }
    }
}
