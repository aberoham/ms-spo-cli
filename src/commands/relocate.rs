//! `file rename`, `file move` and `file copy`: one file gets another name,
//! another folder, or a second copy.

use std::time::Duration;

use clap::Args;
use serde_json::json;

use super::delete::is_the_document;
use super::file::{ids, locate, Target};
use super::new_place::{hidden_warning, holder, name_warnings, names_a_folder, NewPlace};
use super::upload::is_office;
use super::{cell, Session};
use crate::capability::{Need, GRAPH_FILES_WRITE};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::http::{CopyStatus, Monitor, WriteAnswer};
use crate::model::wire::{Item, ItemKind};
use crate::output::OutputOptions;
use crate::path::{ServerRelativePath, Typed};
use crate::routes::WriteRoute;
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};
use crate::surface::graph;
use crate::token::Access;

/// How long a copy is waited for. SharePoint goes on with it afterwards.
const COPY_WAIT: Duration = Duration::from_secs(300);
const LONGEST_PAUSE: Duration = Duration::from_secs(10);
/// How often a finished copy that does not show yet is looked for again.
const LATER_LOOKS: u32 = 5;
const BETWEEN_LOOKS: Duration = Duration::from_secs(2);

const fn need(command: &'static str) -> Need {
    Need {
        command,
        access: Access::Write,
        resources: &[Resource::Graph],
        graph: GRAPH_FILES_WRITE,
        sharepoint: &[],
        role: None,
        per_site: true,
    }
}

pub const RENAME: Need = need("file rename");
pub const MOVE: Need = need("file move");
pub const COPY: Need = need("file copy");

#[derive(Debug, Clone, Args)]
pub struct FileRename {
    #[arg(value_name = "PATH", help = "Path or address of the file")]
    path: String,
    #[arg(value_name = "NAME", help = "New name, its extension included")]
    name: String,
}

#[derive(Debug, Clone, Args)]
pub struct FileRelocate {
    #[arg(value_name = "PATH", help = "Path or address of the file")]
    path: String,
    #[arg(
        value_name = "NEW_PATH",
        help = "Whole new path of the file, its name included, or its address"
    )]
    new_path: String,
}

pub enum Ready {
    Rename { source: Typed, name: String },
    Move { source: Typed, place: NewPlace },
    Copy { source: Typed, place: NewPlace },
}

impl FileRename {
    pub fn check(self) -> Result<Ready> {
        let refuse = |why: &str| Err(SpoError::message(format!("NAME: {why}")));
        if self.name.contains('/') {
            return refuse(
                "it holds a slash; give the new name alone. 'spo file move' puts a file in \
                 another folder",
            );
        }
        // The plan would not show it, and SharePoint may drop it (Assumption).
        if self.name.trim() != self.name {
            return refuse("it begins or ends with a space; leave the space out");
        }
        if self.name.is_empty() {
            return refuse("it is empty");
        }
        // What may not be in a path may not be in a name.
        ServerRelativePath::root()
            .join(&self.name)
            .map_err(|error| error.context("NAME"))?;
        Ok(Ready::Rename {
            source: Typed::parse("PATH", &self.path)?,
            name: self.name,
        })
    }
}

impl FileRelocate {
    fn places(self) -> Result<(Typed, NewPlace)> {
        if names_a_folder(&self.new_path) {
            return Err(SpoError::message(
                "NEW_PATH: it ends with a slash, as a folder does; give the file's own name at \
                 the end",
            ));
        }
        Ok((
            Typed::parse("PATH", &self.path)?,
            NewPlace::parse("NEW_PATH", &self.new_path, "file")?,
        ))
    }

    pub fn check_move(self) -> Result<Ready> {
        let (source, place) = self.places()?;
        Ok(Ready::Move { source, place })
    }

    pub fn check_copy(self) -> Result<Ready> {
        let (source, place) = self.places()?;
        Ok(Ready::Copy { source, place })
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
            Self::Rename { source, name } => {
                let source = Source::find(env, session, source).await?;
                let folder = source.folder.clone();
                let effects = vec![
                    format!(
                        "Renames the file \"{}\" to \"{name}\", {}",
                        source.name,
                        source.address()
                    ),
                    "To undo it, rename it back".to_owned(),
                ];
                let to = Destination {
                    typed: None,
                    drive: source.drive.clone(),
                    folder,
                    warnings: name_warnings(&name, "the address it has now", &source.item),
                    name,
                };
                update(
                    env,
                    options,
                    session,
                    approval,
                    RENAME.command,
                    source,
                    to,
                    effects,
                )
                .await
            }
            Self::Move { source, place } => {
                let source = Source::find(env, session, source).await?;
                let (to, holder) = Destination::find(env, session, place).await?;
                if to.drive != source.drive {
                    return refuse(
                        "the new place is in another library, and a file can be moved only within \
                         its own. 'spo file copy' can put a copy there",
                    );
                }
                let effects = vec![
                    format!("Moves the file \"{}\", {}", source.name, source.address()),
                    format!("Its new place is \"{}\" in {holder}", to.name),
                    "Unless it has permissions of its own, whoever can open the new folder can \
                     then open it, and those who could open only the old folder no longer can"
                        .to_owned(),
                    "To undo it, move it back".to_owned(),
                ];
                update(
                    env,
                    options,
                    session,
                    approval,
                    MOVE.command,
                    source,
                    to,
                    effects,
                )
                .await
            }
            Self::Copy { source, place } => {
                let source = Source::find(env, session, source).await?;
                let (to, holder) = Destination::find(env, session, place).await?;
                copy(env, options, session, approval, source, to, &holder).await
            }
        }
    }
}

fn refuse<T>(what: &str) -> Result<T> {
    Err(SpoError::message(format!(
        "nothing was sent, because {what}"
    )))
}

/// The file as it was when the plan was made.
struct Source {
    drive: String,
    id: String,
    folder: String,
    name: String,
    e_tag: String,
    item: Item,
}

impl Source {
    async fn find(env: &mut Env, session: &Session, typed: Typed) -> Result<Self> {
        let target = Target::Typed(typed);
        let item = locate(env, session, &target).await?;
        if item.kind != ItemKind::File {
            return refuse(&format!("that is a {}, not a file", item.kind.as_str()));
        }
        let (drive, id) = ids(&item)?;
        let (drive, id) = (drive.to_owned(), id.to_owned());
        let (Some(folder), Some(name)) = (item.parent.clone(), item.name.clone()) else {
            return refuse("SharePoint did not say what the file is called and where it is");
        };
        let Some(e_tag) = item.e_tag.clone() else {
            return refuse("SharePoint did not say which version is there");
        };
        if !is_the_document(&target, &e_tag) {
            return refuse(
                "nothing shows that the file found is the document in the address. Give its path",
            );
        }
        Ok(Self {
            drive,
            id,
            folder,
            name,
            e_tag,
            item,
        })
    }

    fn address(&self) -> &str {
        self.item.web_url.as_deref().unwrap_or("[no address given]")
    }

    fn found(&self) -> String {
        format!(
            "the file is there, in the site {}. It has {} bytes and was last changed at {} by {}",
            self.item.site_url.as_deref().unwrap_or("[not named]"),
            self.item
                .size
                .map_or("[not shown]".into(), |size| size.to_string()),
            self.item.modified.as_deref().unwrap_or("[not shown]"),
            self.item.modified_by.as_deref().unwrap_or("[not shown]"),
        )
    }

    /// What looking at the plan does not show about its old name and address.
    fn warnings(&self) -> Vec<String> {
        [
            hidden_warning("the name it has now", Some(&self.name)),
            hidden_warning("the address it has now", self.item.web_url.as_deref()),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// Whether an answer about its id is about this file. One that says too
    /// little is not.
    fn is(&self, item: &Item) -> bool {
        item.kind == ItemKind::File
            && item.id.as_ref() == Some(&self.id)
            && item.drive.as_ref() == Some(&self.drive)
    }

    fn is_at(&self, item: &Item) -> bool {
        self.is(item)
            && item.name.as_ref() == Some(&self.name)
            && item.parent.as_ref() == Some(&self.folder)
    }
}

struct Destination {
    /// What the plan calls the folder, unless it is the file's own.
    typed: Option<Typed>,
    drive: String,
    folder: String,
    name: String,
    warnings: Vec<String>,
}

impl Destination {
    /// The place, and the address of the folder in it.
    async fn find(env: &mut Env, session: &Session, place: NewPlace) -> Result<(Self, String)> {
        let NewPlace { parent, name } = place;
        let typed = Some(parent.clone());
        let parent = holder(env, session, parent, "file").await?;
        let (drive, folder) = ids(&parent)?;
        let address = parent
            .web_url
            .clone()
            .unwrap_or_else(|| "[no address given]".to_owned());
        let to = Self {
            typed,
            drive: drive.to_owned(),
            folder: folder.to_owned(),
            warnings: name_warnings(
                &name,
                "the address of the folder that will hold it",
                &parent,
            ),
            name,
        };
        Ok((to, address))
    }

    async fn look(&self, env: &mut Env, session: &Session) -> Result<Item> {
        graph::child(
            &session.transport,
            &self.drive,
            &self.folder,
            &self.name,
            &mut env.stderr,
        )
        .await
    }

    /// Whether the path in the plan still leads to the folder in the plan. The
    /// request names the folder by its id, and so would follow it elsewhere.
    async fn still_there(&self, env: &mut Env, session: &Session) -> Result<()> {
        let Some(typed) = &self.typed else {
            return Ok(());
        };
        let now = holder(env, session, typed.clone(), "file")
            .await
            .map_err(|error| {
                error.context(
                    "nothing was sent, because the folder in the plan could not be found again",
                )
            })?;
        if ids(&now)? != (self.drive.as_str(), self.folder.as_str()) {
            return refuse(
                "the new path leads to another folder than when the plan was made. Look at it, \
                 then run the command again",
            );
        }
        Ok(())
    }

    /// Only a 404 means that the name is free. `own` is the file that may have
    /// it already: paths ignore case, so a file found by its new name can be
    /// the one that is renamed.
    async fn free(&self, env: &mut Env, session: &Session, own: Option<&str>) -> Result<()> {
        match self.look(env, session).await {
            Ok(there) if own.is_some() && there.id.as_deref() == own => Ok(()),
            Ok(there) => {
                let hint = if there.kind == ItemKind::Folder {
                    ". To put the file into that folder, add the file's own name to the new path"
                } else {
                    ""
                };
                Err(SpoError::AlreadyExists(format!(
                    "nothing was sent, because that name is taken by a {}{hint}",
                    there.kind.as_str()
                )))
            }
            Err(error) if error.is_absent() => Ok(()),
            Err(error) => Err(error.context("checking whether the name is free")),
        }
    }
}

/// Makes a refusal say what it means for the file.
fn explain(error: SpoError) -> SpoError {
    match error.api() {
        Some(refusal) if refusal.status == 412 => error.context(
            "nothing was changed, because the file has changed since the plan was made. Look at \
             it, then run the command again",
        ),
        Some(refusal) if refusal.code == "nameAlreadyExists" => {
            error.context("nothing was changed, because that name has been taken in the meantime")
        }
        _ => error,
    }
}

/// A rename and a move are the same request.
#[allow(clippy::too_many_arguments)]
async fn update(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    command: &'static str,
    source: Source,
    to: Destination,
    effects: Vec<String>,
) -> Result<Outcome> {
    // Only what changes is sent.
    let mut body = json!({});
    if to.name != source.name {
        body["name"] = to.name.as_str().into();
    }
    if to.folder != source.folder {
        body["parentReference"] = json!({"id": to.folder});
    }
    if body == json!({}) {
        return refuse("the file has that name and that place already");
    }
    to.free(env, session, Some(&source.id)).await?;
    let mut warnings = source.warnings();
    warnings.extend(to.warnings.iter().cloned());
    // A rename looks at the same address twice.
    let mut seen = std::collections::HashSet::new();
    warnings.retain(|warning| seen.insert(warning.clone()));
    if extension(&source.name) != extension(&to.name) {
        warnings.push(
            "the new name has another extension. That does not change what is in the file, and \
             programs may no longer open it"
                .to_owned(),
        );
    }
    warnings.push(
        "if somebody uses the name in the moment before the request arrives, what SharePoint does \
         is not documented"
            .to_owned(),
    );
    let plan = WritePlan::new(
        session,
        PlanInput {
            command,
            route: WriteRoute::UpdateItem {
                drive: source.drive.clone(),
                item: source.id.clone(),
            },
            body,
            if_match: Some(source.e_tag.clone()),
            version: None,
            content: None,
            effects,
            warnings,
            preflight: vec![
                source.found(),
                "SharePoint shows no other file or folder with the new name there".to_owned(),
            ],
        },
    )?;
    let look = async |env: &mut Env| {
        to.still_there(env, session).await?;
        to.free(env, session, Some(&source.id)).await
    };
    let progress = safety::begin_after(env, options, session, approval, plan, look)
        .await
        .map_err(explain)?;
    let sent = match progress {
        Progress::Done(outcome) => return Ok(outcome),
        Progress::Sent(sent) => sent,
    };
    let found = graph::item(
        &session.transport,
        &source.drive,
        &source.id,
        &mut env.stderr,
    )
    .await;
    let check = compare_update(&sent.answer, &found, &source, &to);
    let made = found.ok();
    let fields = made.as_ref().map(about).unwrap_or_default();
    let result = made.map(|item| item.to_json(None));
    safety::report(env, options, sent, &check, result, fields)
}

fn extension(name: &str) -> Option<String> {
    name.rsplit_once('.')
        .map(|(_, extension)| extension.to_lowercase())
}

fn about(item: &Item) -> Vec<(&'static str, String)> {
    vec![
        ("Site", cell(&item.site_url)),
        ("File", cell(&item.web_url)),
        ("Id", cell(&item.id)),
    ]
}

/// What the read after a rename or a move says about it. It asks for the file
/// by its id, so it finds it wherever it is.
fn compare_update(
    answer: &WriteAnswer,
    found: &Result<Item>,
    source: &Source,
    to: &Destination,
) -> Check {
    let said = match answer {
        WriteAnswer::Accepted(_) => "SharePoint accepted the request".to_owned(),
        WriteAnswer::Unclear(reason) => format!("the request got no clear answer ({reason})"),
    };
    let accepted = matches!(answer, WriteAnswer::Accepted(_));
    let item = match found {
        Ok(item) => item,
        Err(error) if accepted && error.is_absent() => {
            return Check::Different(format!("{said}, but no longer shows the file"))
        }
        Err(error) => {
            return Check::Unverified(format!("{said}, and the file could not be read: {error}"))
        }
    };
    if !source.is(item) {
        return Check::Unverified(format!(
            "{said}, but the answer to the read afterwards is not about that file"
        ));
    }
    if item.name.is_none() || item.parent.is_none() {
        return Check::Unverified(format!(
            "{said}, but the answer to the read afterwards does not say what the file is called \
             and where it is"
        ));
    }
    let there = item.name.as_ref() == Some(&to.name) && item.parent.as_ref() == Some(&to.folder);
    match (accepted, there) {
        (true, true) => Check::Verified,
        (false, true) => Check::Unverified(format!(
            "{said}. The file has the new name and place now. This request may have done it, or \
             someone else"
        )),
        (false, false) => Check::Unverified(format!(
            "{said}, and the file does not have the new name and place. That may still change, so \
             look again before you repeat the command"
        )),
        (true, false) if item.name.is_none() || item.parent.is_none() => {
            Check::Unverified(format!("{said}, but does not say where the file is now"))
        }
        (true, false) if source.is_at(item) => Check::Different(format!(
            "{said}, but the file still has its old name and place"
        )),
        (true, false) => Check::Different(format!(
            "{said}, but the file is called \"{}\" now, or is in another folder than the one in \
             the plan",
            cell(&item.name)
        )),
    }
}

async fn copy(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    source: Source,
    to: Destination,
    holder: &str,
) -> Result<Outcome> {
    to.free(env, session, None).await?;
    let mut warnings = source.warnings();
    warnings.extend(to.warnings.iter().cloned());
    warnings.push(
        "the copy holds only the latest version. The earlier versions, the permissions that the \
         file has of its own and the values in the library's columns may not come with it"
            .to_owned(),
    );
    let plan = WritePlan::new(
        session,
        PlanInput {
            command: COPY.command,
            route: WriteRoute::CopyItem {
                drive: source.drive.clone(),
                item: source.id.clone(),
            },
            body: json!({
                "name": to.name,
                "parentReference": {"driveId": to.drive, "id": to.folder},
            }),
            // A version is not documented for a copy, so `look` reads it again.
            if_match: None,
            version: Some(source.e_tag.clone()),
            content: None,
            effects: vec![
                format!("Copies the file \"{}\", {}", source.name, source.address()),
                format!("The copy will be \"{}\" in {holder}", to.name),
                "Whoever can open that folder can open the copy".to_owned(),
                "To undo it, delete the copy, which moves it to the recycle bin".to_owned(),
            ],
            warnings,
            preflight: vec![
                source.found(),
                "SharePoint shows nothing in the new place with that name".to_owned(),
            ],
        },
    )?;
    let look = async |env: &mut Env| {
        to.still_there(env, session).await?;
        to.free(env, session, None).await?;
        // Last, because the request cannot name the version. SharePoint itself
        // refuses a name that has been taken.
        let now = source.read(env, session).await.map_err(|error| {
            error.context("nothing was sent, because the file could not be read again")
        })?;
        if now.e_tag.as_ref() != Some(&source.e_tag) || !source.is_at(&now) {
            return refuse(
                "the file has changed since the plan was made. Look at it, then run the command \
                 again",
            );
        }
        Ok(())
    };
    let progress = safety::begin_after(env, options, session, approval, plan, look)
        .await
        .map_err(explain)?;
    let mut sent = match progress {
        Progress::Done(outcome) => return Ok(outcome),
        Progress::Sent(sent) => sent,
    };
    let monitor = sent.monitor.take();
    let end = match &sent.answer {
        WriteAnswer::Accepted(_) => follow(env, session, monitor, true, &source, &to).await,
        // The status address is about this copy alone, so what it says counts
        // even if the rest of the answer could not be read.
        WriteAnswer::Unclear(reason) if monitor.is_some() => {
            match follow(env, session, monitor, false, &source, &to).await {
                Ok(end @ (End::Done(_) | End::Failed(_))) => Ok(end),
                _ => Ok(End::NoAnswer(reason.clone())),
            }
        }
        WriteAnswer::Unclear(reason) => Ok(End::NoAnswer(reason.clone())),
    };
    let (end, found) = match end {
        Ok(end) => {
            let mut found = to.look(env, session).await;
            // A finished copy can take a moment to show (Community).
            if matches!(end, End::Done(_)) {
                for _ in 0..LATER_LOOKS {
                    if !found.as_ref().is_err_and(SpoError::is_absent) {
                        break;
                    }
                    env.clock.sleep(BETWEEN_LOOKS).await;
                    found = to.look(env, session).await;
                }
            }
            (end, found)
        }
        // It was refused, so it is not asked for again (R-15).
        Err(error) => (End::Blind, Err(error)),
    };
    let after = source.read(env, session).await;
    let (check, compared) = compare_copy(&end, &found, &after, &source, &to);
    let made = found.ok();
    let mut fields = made.as_ref().map(about).unwrap_or_default();
    if !fields.is_empty() {
        fields.push(("Compared", compared.join(", ")));
    }
    let result = made.map(|item| {
        let mut result = item.to_json(None);
        result["compared"] = json!(compared);
        result
    });
    safety::report(env, options, sent, &check, result, fields)
}

impl Source {
    async fn read(&self, env: &mut Env, session: &Session) -> Result<Item> {
        graph::item(&session.transport, &self.drive, &self.id, &mut env.stderr).await
    }

    /// Whether the size and the hash are those of this file, where both are
    /// known.
    fn same(&self, item: &Item) -> (Option<bool>, Option<bool>) {
        fn both<T: PartialEq>(one: Option<&T>, other: Option<&T>) -> Option<bool> {
            Some(one? == other?)
        }
        (
            both(self.item.size.as_ref(), item.size.as_ref()),
            both(self.item.quick_xor.as_ref(), item.quick_xor.as_ref()),
        )
    }
}

/// How a copy that SharePoint had accepted ended.
enum End {
    /// Finished, with the id of the copy if SharePoint gave it.
    Done(Option<String>),
    Failed(String),
    /// Not known to have finished in the time that was waited for.
    Late,
    /// The new place cannot be read.
    Blind,
    /// The request itself got no clear answer.
    NoAnswer(String),
}

/// Waits for a copy, with reads alone. The status address is asked, and where
/// there is none that can be used, the new place. An error means that this
/// place cannot be read. `in_place` says whether the new place may be asked.
async fn follow(
    env: &mut Env,
    session: &Session,
    mut monitor: Option<Monitor>,
    in_place: bool,
    source: &Source,
    to: &Destination,
) -> Result<End> {
    let transport = &session.transport;
    let started = env.clock.elapsed();
    let mut pause = Duration::from_secs(1);
    loop {
        let left =
            |env: &Env| COPY_WAIT.saturating_sub(env.clock.elapsed().saturating_sub(started));
        let remaining = left(env);
        let ask = async {
            match &monitor {
                Some(address) => Ok(transport.copy_status(address, &mut env.stderr).await),
                None => match to.look(env, session).await {
                    Ok(item) if source.same(&item) == (Some(true), Some(true)) => {
                        Ok(CopyStatus::Done(item.id))
                    }
                    Ok(_) => Ok(CopyStatus::Working(None)),
                    Err(error) if error.is_absent() => Ok(CopyStatus::Working(None)),
                    Err(error) => Err(error),
                },
            }
        };
        let status = match tokio::time::timeout(remaining, ask).await {
            Ok(Ok(status)) => status,
            Ok(Err(error)) if error.may_pass() => {
                let asked = error.api().and_then(|refusal| refusal.retry_after);
                let wait = asked.unwrap_or(pause).max(Duration::from_secs(1));
                // The read itself took time. If the wait does not fit any
                // more, the new place is not asked again.
                if wait >= left(env) {
                    return Err(error);
                }
                transport.pause(wait, &mut env.stderr).await;
                pause = (pause * 2).min(LONGEST_PAUSE);
                continue;
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => return Ok(End::Late),
        };
        let asked = match status {
            CopyStatus::Done(id) => return Ok(End::Done(id)),
            CopyStatus::Failed(code) => return Ok(End::Failed(code)),
            CopyStatus::Lost if !in_place => return Ok(End::Late),
            CopyStatus::Lost => {
                monitor = None;
                continue;
            }
            CopyStatus::Working(asked) => asked,
        };
        let wait = asked.unwrap_or(pause).max(Duration::from_secs(1));
        if wait >= left(env) {
            return Ok(End::Late);
        }
        // Not a wait for a busy server, which is reported at the end.
        let sleep = env.clock.sleep(wait);
        transport.quiet.watch(sleep, &mut env.stderr).await;
        pause = (pause * 2).min(LONGEST_PAUSE);
    }
}

/// What the reads after a copy say about it, and what of the content they
/// compared.
fn compare_copy(
    end: &End,
    found: &Result<Item>,
    after: &Result<Item>,
    source: &Source,
    to: &Destination,
) -> (Check, Vec<&'static str>) {
    let (size, hash) = match found {
        Ok(item) => source.same(item),
        Err(_) => (None, None),
    };
    let compared = [("size", size), ("quickXorHash", hash)]
        .into_iter()
        .filter_map(|(name, same)| same.map(|_| name))
        .collect();
    let made = compare_made(end, found, after, source, to, (size, hash));
    if !matches!(made, Check::Verified | Check::Rewritten) {
        return (made, compared);
    }
    // A copy leaves the original where it is (R-23).
    let check = match after {
        Ok(item) if source.is_at(item) => made,
        Ok(item) if !source.is(item) => Check::Unverified(
            "the copy is there, but the answer to the read of the original is not about that file"
                .to_owned(),
        ),
        Ok(item) if item.name.is_none() || item.parent.is_none() => Check::Unverified(
            "the copy is there, but the answer to the read of the original does not say what it \
             is called and where it is"
                .to_owned(),
        ),
        Ok(_) => Check::Different(
            "the copy is there, but the original no longer has its old name and place".to_owned(),
        ),
        Err(error) if error.is_absent() => Check::Different(
            "the copy is there, but SharePoint no longer shows the original: it is missing, or \
             hidden from this account"
                .to_owned(),
        ),
        Err(error) => Check::Unverified(format!(
            "the copy is there, but the original could not be read again: {error}"
        )),
    };
    (check, compared)
}

fn compare_made(
    end: &End,
    found: &Result<Item>,
    after: &Result<Item>,
    source: &Source,
    to: &Destination,
    (size, hash): (Option<bool>, Option<bool>),
) -> Check {
    let same = size == Some(true) && hash == Some(true);
    let id = match end {
        End::Done(id) => id,
        End::Failed(code) => {
            let there = match found {
                Err(error) if error.is_absent() => "Nothing with the new name is there",
                Err(_) => "Whether something with the new name is there could not be read",
                Ok(_) => "Something with the new name is there now, and was not before",
            };
            return Check::Different(format!(
                "SharePoint began the copy and then said that it failed ({code}). {there}"
            ));
        }
        End::Blind => {
            return Check::Unverified(match found {
                Err(error) => format!(
                    "SharePoint accepted the copy, but the new place could not be read: {error}"
                ),
                Ok(_) => "SharePoint accepted the copy, but the new place could not be read".into(),
            })
        }
        End::Late | End::NoAnswer(_) => {
            let said = match end {
                End::NoAnswer(reason) => format!("the request got no clear answer ({reason})"),
                _ => format!(
                    "SharePoint accepted the copy, but nothing showed within {} minutes that it \
                     is finished",
                    COPY_WAIT.as_secs() / 60
                ),
            };
            return Check::Unverified(match found {
                Ok(_) if same => format!(
                    "{said}. A file with the new name and the same content is there now. This \
                     request may have made it, or someone else"
                ),
                Ok(_) => format!(
                    "{said}. Something with the new name is there now, but nothing shows that it \
                     is a whole copy"
                ),
                Err(error) if error.is_absent() => format!(
                    "{said}, and SharePoint shows no copy. It may still appear, so look again \
                     before you repeat the command"
                ),
                Err(error) => format!("{said}, and the new place could not be read: {error}"),
            });
        }
    };
    let item = match found {
        Ok(item) => item,
        Err(error) if error.is_absent() => return Check::Different(
            "SharePoint said that the copy is finished, but still shows no file with the new name"
                .to_owned(),
        ),
        Err(error) => {
            return Check::Unverified(format!(
                "SharePoint said that the copy is finished, but it could not be read back: {error}"
            ))
        }
    };
    if item.kind == ItemKind::Other || item.name.is_none() {
        return Check::Unverified(
            "SharePoint said that the copy is finished, but does not say what is there now"
                .to_owned(),
        );
    }
    if item.kind != ItemKind::File || item.name.as_ref() != Some(&to.name) {
        return Check::Different(format!(
            "SharePoint said that the copy is finished, but what is there is a {} called \"{}\"",
            item.kind.as_str(),
            cell(&item.name)
        ));
    }
    if item.id.as_ref() == Some(&source.id) {
        return Check::Different(
            "SharePoint said that the copy is finished, but what is there is the original"
                .to_owned(),
        );
    }
    let elsewhere =
        item.drive.as_ref() != Some(&to.drive) || item.parent.as_ref() != Some(&to.folder);
    let another = id.is_some() && *id != item.id;
    if item.id.is_none() || elsewhere || another {
        return Check::Unverified(
            "SharePoint said that the copy is finished, but the file with the new name is not \
             shown to be the one it made. Someone else may have put it there"
                .to_owned(),
        );
    }
    if same {
        return Check::Verified;
    }
    // From here on it matters whether this is the file that was made.
    if id.is_none() {
        return Check::Unverified(
            "a file with the new name is there, but nothing shows that it is the copy".to_owned(),
        );
    }
    let changed = !after
        .as_ref()
        .is_ok_and(|item| item.e_tag.as_ref() == Some(&source.e_tag));
    if changed {
        return Check::Unverified(
            "the copy is there, but the original has changed since the plan was made, or could \
             not be read again, so nothing shows which version was copied"
                .to_owned(),
        );
    }
    // The size alone would not show a later edit.
    if size != Some(false) && hash != Some(false) {
        return Check::Unverified(
            "the copy is there, but SharePoint does not give both the size and the hash of both \
             files, so nothing shows that the content is the same"
                .to_owned(),
        );
    }
    // That a copy is rewritten as an upload is has not been seen.
    let could_be_rewritten = is_office(&source.name) && is_office(&to.name);
    if could_be_rewritten && size.is_some() && item.size != Some(0) {
        Check::Rewritten
    } else {
        Check::Different(
            "the copy is there, but its size or hash is not that of the original. Someone may \
             have changed it since"
                .to_owned(),
        )
    }
}
