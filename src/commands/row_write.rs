//! `item create`, `item set` and `item delete`: one row of a list.

use clap::Args;
use serde_json::{json, Map, Value};

use super::group_write::{named, Who};
use super::list::{shown, ListArgs, ListTarget};
use super::Session;
use crate::capability::{Need, SHAREPOINT_WRITE};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::group::Member;
use crate::model::list::{row_json, Column, List, LookupSource};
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
such as 2026-01-31T09:00:00Z. A link is its address, then a space and the text \
to show, which may be left out. A person is the address that they sign in with \
(a guest: the login name that 'spo group members' shows), \
and has to be known to the site already. A lookup is the id of the row in the \
other list. For a column that holds several values, repeat --field with the same \
name; they replace the values that are there. Nothing after the = empties any \
but a yes/no column. spo cannot write other types yet.";

#[derive(Debug, Clone, Args)]
pub struct Values {
    #[arg(
        long = "field",
        value_name = "NAME=VALUE",
        required = true,
        help = "Column to write and its new value; repeat it for more columns, or for more values of one that holds several"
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

/// Names, each with the values typed for it. The types come from the list.
type Typed = Vec<(ODataField, Vec<String>)>;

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
            // Whether the column holds several values is known only later.
            match values
                .iter_mut()
                .find(|(other, _)| other.as_str().eq_ignore_ascii_case(name.as_str()))
            {
                Some((other, all)) if *other == name => all.push(value.to_owned()),
                Some((other, _)) => {
                    return Err(SpoError::message(format!(
                        "--field names one column as {} and as {}",
                        other.as_str(),
                        name.as_str()
                    )))
                }
                None => values.push((name, vec![value.to_owned()])),
            }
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
    /// Its name in a row: people and lookups are ids there, under another one.
    key: ODataField,
    kind: String,
    value: Value,
    /// The new value for a person.
    said: String,
    /// The part of a person or of another row that says who or what it is.
    part: Option<ODataField>,
}

impl Cell {
    /// Whether a row shows what is sent. Only a text may be empty in two ways.
    fn is(&self, found: &Value) -> bool {
        if self.value.is_null() && (is_reference(&self.kind) || self.kind == "URL") {
            found.is_null()
        } else {
            same(&self.value, found)
        }
    }

    /// Whether a value from a row has a form that this type is known to have.
    fn can_hold(&self, found: &Value) -> bool {
        let id = |value: &Value| value.as_u64().is_some_and(|id| id > 0);
        let all = |each: &dyn Fn(&Value) -> bool| {
            found.is_null() || found.as_array().is_some_and(|all| all.iter().all(each))
        };
        match self.kind.as_str() {
            "User" | "Lookup" => found.is_null() || id(found),
            "UserMulti" | "LookupMulti" => all(&id),
            "MultiChoice" => all(&Value::is_string),
            "URL" => {
                let shown = found.get("Description");
                found.is_null()
                    || found.get("Url").is_some_and(Value::is_string)
                        && shown.is_none_or(|shown| shown.is_null() || shown.is_string())
            }
            _ => true,
        }
    }
}

impl Column {
    /// The name under which a row holds what is written.
    fn key(&self) -> Option<String> {
        let name = self.name.as_deref()?;
        let by_id = self.kind.as_deref().is_some_and(is_reference);
        Some(if by_id {
            format!("{name}Id")
        } else {
            name.to_owned()
        })
    }
}

/// Rows and people are named by a whole number.
fn is_reference(kind: &str) -> bool {
    matches!(kind, "User" | "UserMulti" | "Lookup" | "LookupMulti")
}

fn holds_several(kind: &str) -> bool {
    matches!(kind, "MultiChoice" | "UserMulti" | "LookupMulti")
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
            false,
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
        let mut cells: Vec<Cell> = Vec::new();
        let mut sources = None;
        for (name, texts) in values {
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
            // `Owner` is sent as `OwnerId`. Which one SharePoint would write if
            // that is a column too is not known, and reading it back would not
            // show it.
            let key = column.key().unwrap_or_default();
            if let Some(other) = columns.iter().find(|other| {
                other.name != column.name
                    && other
                        .key()
                        .is_some_and(|other| other.eq_ignore_ascii_case(&key))
            }) {
                return refuse(&format!(
                    "{typed} and {} are both {key} to SharePoint, and spo cannot tell which one it \
                     would write",
                    other.name.as_deref().unwrap_or_default()
                ));
            }
            let kind = column.kind.as_deref().unwrap_or_default();
            if texts.len() > 1 && !holds_several(kind) {
                return refuse(&format!(
                    "{typed} holds one value, and --field gives {}",
                    texts.len()
                ));
            }
            if texts.len() > 1 && texts.iter().any(String::is_empty) {
                return refuse(&format!(
                    "--field gives {typed} values and empties it as well"
                ));
            }
            let cell = if is_reference(kind) {
                self.reference(env, column, name, texts, &mut sources)
                    .await?
            } else {
                let value =
                    value(kind, texts).or_else(|reason| refuse(&format!("{typed} {reason}")))?;
                Cell {
                    name: name.clone(),
                    key: name.clone(),
                    kind: kind.to_owned(),
                    said: said(&value),
                    value,
                    part: None,
                }
            };
            if matches!(kind, "Choice" | "MultiChoice") {
                let offered = |text: &String| {
                    let mut choices = column.choices.iter().flatten();
                    choices.any(|choice| choice.as_str() == Some(text))
                };
                for text in texts
                    .iter()
                    .filter(|text| !text.is_empty() && !offered(text))
                {
                    warnings.push(format!(
                        "\"{text}\" is not one of the choices that {typed} offers. SharePoint may \
                         store it all the same"
                    ));
                }
            }
            if column.required == Some(true) && texts.iter().all(String::is_empty) {
                warnings.push(format!("the list requires a value in {typed}"));
            }
            let hidden = hidden_characters(&texts.concat());
            if !hidden.is_empty() {
                warnings.push(format!(
                    "the value of {typed} holds characters that cannot be seen here: {}",
                    hidden.join(", ")
                ));
            }
            cells.push(cell);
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

    /// People and rows of another list, by the ids that a row holds for them.
    async fn reference(
        &self,
        env: &mut Env,
        column: &Column,
        name: &ODataField,
        texts: &[String],
        sources: &mut Option<Vec<LookupSource>>,
    ) -> Result<Cell> {
        let typed = name.as_str();
        let kind = column.kind.as_deref().unwrap_or_default();
        let people = kind.starts_with("User");
        // The column of the other list, and the list.
        let (list, shows) = if people {
            (None, ODataField::parse("Title")?)
        } else {
            let (list, shows) = self.source(env, column, typed, sources).await?;
            (Some(list), shows)
        };
        let mut ids: Vec<u32> = Vec::new();
        let mut names = Vec::new();
        let same_text = |a: &String, b: &String| a.trim().to_lowercase() == b.trim().to_lowercase();
        let repeated =
            |(at, text): (usize, &String)| texts[..at].iter().any(|other| same_text(other, text));
        if texts.iter().enumerate().any(repeated) {
            return refuse(&format!("--field gives {typed} the same value twice"));
        }
        for text in texts.iter().filter(|text| !text.is_empty()) {
            let (id, name) = match &list {
                None => self.person(env, typed, text).await?,
                Some(list) => self.other_row(env, typed, list, &shows, text).await?,
            };
            if ids.contains(&id) {
                return refuse(&format!("--field gives {typed} the same value twice"));
            }
            ids.push(id);
            names.push(name);
        }
        Ok(Cell {
            name: name.clone(),
            key: ODataField::parse(&format!("{typed}Id"))?,
            kind: kind.to_owned(),
            value: if holds_several(kind) {
                json!(ids)
            } else {
                json!(ids.first())
            },
            said: if names.is_empty() {
                "empty".to_owned()
            } else {
                names.join(", ")
            },
            part: Some(ODataField::parse(&format!("{typed}/{}", shows.as_str()))?),
        })
    }

    /// Somebody whom the site knows. Making it know somebody is a change of
    /// its own, which nobody asked for.
    async fn person(&self, env: &mut Env, typed: &str, text: &str) -> Result<(u32, String)> {
        // A guest has a login name of its own. One with another claim is a
        // group's.
        let who = match Who::parse(text) {
            Ok(who) if who.stands_for_a_person() => who,
            _ => {
                return refuse(&format!(
                    "{typed} holds people: give the address that somebody signs in with, such as \
                     sam@contoso.example, or a person's login name as 'spo group members' shows it"
                ))
            }
        };
        let listing = rest::site_user(
            &self.session.transport,
            &self.place,
            &who.login,
            &mut env.stderr,
        )
        .await?;
        let found: Vec<Member> = listing.items.iter().map(Member::read).collect();
        match found.as_slice() {
            [one] if listing.stopped.is_none() && who.is(one) && one.kind() == "user" => {
                match one.id.filter(|id| *id > 0) {
                    Some(id) => Ok((id, named(one))),
                    None => refuse(&format!("SharePoint did not give the id of {text}")),
                }
            }
            [] if listing.stopped.is_none() => refuse(&format!(
                "SharePoint shows you nobody on the site who signs in as {text}. The site may not \
                 know them yet, and spo does not add people to a site. A guest is known by a login \
                 name with #ext# in it, which 'spo group members' shows"
            )),
            _ => refuse(&format!("SharePoint did not say clearly who {text} is")),
        }
    }

    /// The list that a lookup column points to, and the column it shows.
    async fn source(
        &self,
        env: &mut Env,
        column: &Column,
        typed: &str,
        sources: &mut Option<Vec<LookupSource>>,
    ) -> Result<(ListRef, ODataField)> {
        let sources = match sources {
            Some(sources) => sources,
            None => {
                let listing = rest::lookups(
                    &self.session.transport,
                    &self.place,
                    self.id.clone(),
                    &mut env.stderr,
                )
                .await?;
                if let Some(reason) = listing.stopped {
                    return refuse(&format!(
                        "where the lookups of the list point could not all be read: {reason}"
                    ));
                }
                sources.insert(listing.items.iter().map(LookupSource::read).collect())
            }
        };
        let mut named = sources
            .iter()
            .filter(|source| source.name.as_deref() == Some(typed));
        // It has to be the column whose type was read, and the only one.
        let source = match (named.next(), named.next()) {
            (Some(one), None) if one.id.is_some() && one.id == column.id => Some(one),
            _ => None,
        };
        let list = source.and_then(|source| {
            let list = source.list.as_deref()?;
            if list.eq_ignore_ascii_case("self") {
                return Some(self.id.clone());
            }
            ListRef::parse(list)
                .ok()
                .filter(|list| matches!(list, ListRef::Id(_)))
        });
        let shows = source.and_then(|source| {
            let shows = source.shows.clone()?;
            // As in `Column::name`.
            let name = if shows.starts_with('_') {
                format!("OData_{shows}")
            } else {
                shows
            };
            ODataField::parse(&name)
                .ok()
                .filter(|name| name.expanded().is_none())
        });
        match (list, shows) {
            (Some(list), Some(shows)) => Ok((list, shows)),
            _ => refuse(&format!(
                "SharePoint did not say which list {typed} takes its values from"
            )),
        }
    }

    /// A row of the list that a lookup points to. It has to be there: whether
    /// SharePoint would refuse one that is not is not known.
    async fn other_row(
        &self,
        env: &mut Env,
        typed: &str,
        list: &ListRef,
        shows: &ODataField,
        text: &str,
    ) -> Result<(u32, String)> {
        let Some(id) = text
            .parse::<u32>()
            .ok()
            .filter(|id| *id > 0 && id.to_string() == text)
        else {
            return refuse(&format!(
                "{typed} points to a row of another list: give the id of that row, a whole number"
            ));
        };
        let row = rest::row(
            &self.session.transport,
            &self.place,
            list.clone(),
            id,
            std::slice::from_ref(shows),
            false,
            &mut env.stderr,
        )
        .await
        .map_err(|error| {
            let absent = error.is_absent();
            error.context(if absent {
                format!(
                    "nothing was sent, because row {id} of the list that {typed} points to is \
                     missing or hidden, or that list is in another site"
                )
            } else {
                format!("nothing was sent, because the row that {typed} is to point to could not be read")
            })
        })?;
        if row.get("Id").and_then(Value::as_u64) != Some(u64::from(id)) {
            return refuse(&format!("SharePoint's answer is not row {id}"));
        }
        Ok((
            id,
            match row.get(shows.as_str()) {
                Some(what) => format!("{} (row {id})", said(what)),
                None => format!("row {id}, whose {} SharePoint did not show", shows.as_str()),
            },
        ))
    }

    /// With `parts`, also who or what the ids in the row stand for.
    async fn row(
        &self,
        env: &mut Env,
        id: u32,
        cells: &[Cell],
        parts: bool,
    ) -> Result<(Value, Option<String>)> {
        let mut fields: Vec<ODataField> = cells.iter().map(|cell| cell.key.clone()).collect();
        if parts {
            for part in cells.iter().filter_map(|cell| cell.part.as_ref()) {
                if let Some(column) = part.expanded() {
                    fields.push(ODataField::parse(&format!("{column}/Id"))?);
                }
                fields.push(part.clone());
            }
        }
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
        match self.row(env, id, cells, true).await? {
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
                .map(|cell| format!("{} will be {}", cell.name.as_str(), cell.said)),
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
                let found = self.row(env, id, &cells, false).await;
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
            .find(|cell| row.get(cell.key.as_str()).is_none())
        {
            return refuse(&format!(
                "SharePoint did not show what {} holds now",
                cell.name.as_str()
            ));
        }
        // What the plan says about the old values, checked before anybody
        // approves it.
        let mut before = Vec::new();
        for cell in &cells {
            let old = &row[cell.key.as_str()];
            let known = match &cell.part {
                _ if !cell.can_hold(old) => None,
                Some(part) => said_reference(old, &row, part),
                None => Some(said(old)),
            };
            let Some(known) = known else {
                return refuse(&format!(
                    "SharePoint showed what {} holds now in a form that spo does not know",
                    cell.name.as_str()
                ));
            };
            before.push(known);
        }
        let mut before = before.into_iter();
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
            let stays = cell.is(&row[cell.key.as_str()]);
            let before = before.next().unwrap_or_default();
            effects.push(if stays {
                format!("{name} is {before} already and is not sent")
            } else {
                format!("{name}: from {before} to {}", cell.said)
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
        let found = self.row(env, id, &cells, false).await;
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
        let found = self.row(env, id, &[], false).await.map(|_| ());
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
        .map(|cell| (cell.key.as_str().to_owned(), cell.value.clone()))
        .collect::<Map<_, _>>()
        .into()
}

/// A value for a person: text in quotes.
fn said(value: &Value) -> String {
    match value {
        Value::Null => "empty".to_owned(),
        Value::String(text) if text.is_empty() => "empty".to_owned(),
        Value::Array(all) if all.is_empty() => "empty".to_owned(),
        Value::Array(all) => all.iter().map(said).collect::<Vec<_>>().join(", "),
        Value::Object(link) if link.contains_key("Url") => {
            let part = |name: &str| link.get(name).unwrap_or(&Value::Null);
            format!(
                "{} shown as {}",
                said(part("Url")),
                said(part("Description"))
            )
        }
        other => other.to_string(),
    }
}

/// The ids that a row holds, with what they stand for if the row says it.
/// None if the row contradicts itself or says it in an unknown form.
fn said_reference(ids: &Value, row: &Value, part: &ODataField) -> Option<String> {
    let listed = |value: &Value| match value {
        Value::Null => Vec::new(),
        Value::Array(all) => all.clone(),
        one => vec![one.clone()],
    };
    let (column, name) = part.as_str().split_once('/')?;
    let expanded = row.get(column).unwrap_or(&Value::Null);
    if expanded.is_array() && !ids.is_array() && !ids.is_null() {
        return None;
    }
    let ids = listed(ids);
    let mut shown: Vec<(u64, Option<Value>)> = Vec::new();
    for one in listed(expanded) {
        let one = one.as_object()?;
        // Nobody, or somebody of whom nothing is shown.
        if one.values().all(Value::is_null) {
            continue;
        }
        let id = one.get("Id")?.as_u64()?;
        let held = ids.iter().any(|known| known.as_u64() == Some(id));
        if !held || shown.iter().any(|(other, _)| *other == id) {
            return None;
        }
        shown.push((id, one.get(name).cloned()));
    }
    if ids.is_empty() {
        return Some("empty".to_owned());
    }
    let one = |id: &Value| {
        let name = shown
            .iter()
            .find(|(known, _)| Some(*known) == id.as_u64())
            .and_then(|(_, name)| name.as_ref());
        match name {
            Some(name) => format!("{} (id {id})", said(name)),
            None => format!("id {id}"),
        }
    };
    Some(ids.iter().map(one).collect::<Vec<_>>().join(", "))
}

/// The JSON of the values for a column of this type, or why there is none.
/// Only a column of several values gets more than one.
fn value(kind: &str, texts: &[String]) -> std::result::Result<Value, String> {
    if kind == "MultiChoice" {
        let choices: Vec<&String> = texts.iter().filter(|text| !text.is_empty()).collect();
        let twice = |(at, text): (usize, &&String)| choices[..at].contains(text);
        if choices.iter().enumerate().any(twice) {
            return Err("gets the same choice twice".to_owned());
        }
        return Ok(json!(choices));
    }
    let text = texts.first().map_or("", String::as_str);
    match kind {
        "Text" | "Note" | "Choice" => Ok(text.into()),
        "Number" | "Currency" | "DateTime" | "URL" if text.is_empty() => Ok(Value::Null),
        "URL" => link(text).ok_or_else(|| {
            "holds a link: give a full web address, with its https, then a space and the \
             text to show if you want one"
                .to_owned()
        }),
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

/// An address and the text to show, which is the address if there is none.
fn link(text: &str) -> Option<Value> {
    let (address, shown) = text.split_once(' ').unwrap_or((text, ""));
    let url = url::Url::parse(address).ok()?;
    let web = matches!(url.scheme(), "https" | "http") && url.has_host();
    // The parser would also mend `https:/` and turn a backslash.
    let whole = address.split_once("://").is_some_and(|(scheme, rest)| {
        scheme.eq_ignore_ascii_case(url.scheme()) && !rest.starts_with('/')
    });
    // The parser would pass over a line end or a tab inside it.
    let plain = !address
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\');
    let shown = if shown.is_empty() { address } else { shown };
    (web && whole && plain).then(|| json!({"Url": address, "Description": shown}))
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
    // SharePoint may keep several values in an order of its own.
    let several = |value: &Value| match value {
        Value::Null => Some(Vec::new()),
        Value::Array(all) => {
            let mut all: Vec<String> = all.iter().map(Value::to_string).collect();
            all.sort();
            Some(all)
        }
        _ => None,
    };
    match (sent, found) {
        (Value::Array(_), _) => several(found) == several(sent),
        (Value::Object(sent), Value::Object(found)) => ["Url", "Description"]
            .iter()
            .all(|part| sent.get(*part).is_some() && sent.get(*part) == found.get(*part)),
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
    let listed = |wanted: &dyn Fn(&Cell) -> bool| {
        let names: Vec<&str> = cells
            .iter()
            .filter(|cell| wanted(cell))
            .map(|cell| cell.name.as_str())
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    };
    let other = listed(&|cell| {
        row.get(cell.key.as_str())
            .is_some_and(|found| !cell.is(found))
    });
    let silent = listed(&|cell| row.get(cell.key.as_str()).is_none());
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

    fn value(kind: &str, text: &str) -> std::result::Result<Value, String> {
        super::value(kind, &[text.to_owned()])
    }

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
        for kind in ["TaxonomyFieldType", "File", ""] {
            assert!(value(kind, "x").is_err(), "{kind}");
        }
    }

    #[test]
    fn links_and_several_choices_have_a_form_of_their_own() {
        let link = |address: &str, shown: &str| Ok(json!({"Url": address, "Description": shown}));
        let a = "https://contoso.example/a?b=1,2#c";
        assert_eq!(value("URL", a), link(a, a));
        assert_eq!(
            value("URL", &format!("{a} Two  words")),
            link(a, "Two  words")
        );
        assert_eq!(value("URL", ""), Ok(Value::Null));
        for bad in [
            "contoso.example",
            "https:contoso.example/a",
            "https:/contoso.example/a",
            "https:\\\\contoso.example/a",
            "javascript:alert(1)",
            "/sites/a",
            "https://",
            " https://contoso.example/a",
            "https://contoso.example/a\tb",
        ] {
            assert!(value("URL", bad).is_err(), "{bad:?}");
        }
        let several = |all: &[&str]| {
            let all: Vec<String> = all.iter().map(|&text| text.to_owned()).collect();
            super::value("MultiChoice", &all)
        };
        assert_eq!(several(&["Red", "a;#b"]), Ok(json!(["Red", "a;#b"])));
        assert_eq!(several(&[""]), Ok(json!([])));
        assert!(several(&["Red", "Red"]).is_err());
    }

    #[test]
    fn a_value_is_compared_as_what_it_is() {
        for (sent, found) in [
            (json!("a\nb"), json!("a\r\nb")),
            (json!(""), Value::Null),
            (json!(3), json!(3.0)),
            (json!([2, 10]), json!([10, 2])),
            (json!([]), Value::Null),
            (
                json!({"Url": "u", "Description": "d"}),
                json!({"Description": "d", "Url": "u", "x": 1}),
            ),
        ] {
            assert!(same(&sent, &found), "{sent} {found}");
        }
        for (sent, found) in [
            (json!("007"), json!(7)),
            (json!("7"), json!(7)),
            (json!(false), Value::Null),
            (json!(0), Value::Null),
            (json!([1]), json!(1)),
            (json!([1]), json!([1, 2])),
            (json!([1]), Value::Null),
            (json!({"Url": "u", "Description": "d"}), Value::Null),
            (json!({"Url": "u", "Description": "d"}), json!({"Url": "u"})),
            (json!("a"), json!("a ")),
        ] {
            assert!(!same(&sent, &found), "{sent} {found}");
        }
    }
}
