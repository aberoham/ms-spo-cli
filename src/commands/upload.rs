//! `file upload`.

use std::path::{Path, PathBuf};

use clap::Args;
use serde_json::json;
use url::Url;

use super::file::ids;
use super::new_place::{holder, name_warnings, NewPlace};
use super::{cell, Session};
use crate::capability::{Need, GRAPH_FILES_WRITE};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::wire::{Item, ItemKind};
use crate::output::OutputOptions;
use crate::routes::WriteRoute;
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};
use crate::surface::graph;
use crate::token::Access;
use crate::transfer::upload::{self, Content, Pinned};

pub const NEED: Need = Need {
    command: "file upload",
    access: Access::Write,
    resources: &[Resource::Graph],
    graph: GRAPH_FILES_WRITE,
    sharepoint: &[],
    role: None,
    per_site: true,
};

#[derive(Debug, Clone, Args)]
pub struct FileUpload {
    #[arg(value_name = "FILE", help = "Local file to send")]
    file: PathBuf,
    #[arg(
        value_name = "PATH",
        help = "Whole path of the file in SharePoint, its name included, or its address"
    )]
    path: String,
    #[arg(
        long,
        help = "If the file exists, add a new version to it. A file that has changed since the plan \
was made is left alone, as far as can be seen just before the last part is sent"
    )]
    replace: bool,
}

pub struct Ready {
    file: PathBuf,
    place: NewPlace,
    replace: bool,
}

impl FileUpload {
    pub fn check(self) -> Result<Ready> {
        // An address can have more after its path, such as `?web=1`, and that
        // of a view names the folder it shows in its query.
        let folder = self.path.ends_with('/')
            || Url::parse(&self.path).is_ok_and(|address| {
                let shown = |value: &str| value.starts_with('/') && value.ends_with('/');
                address.path().ends_with('/')
                    || address.query_pairs().any(|(_, value)| shown(&value))
            });
        if folder {
            return Err(SpoError::message(
                "PATH: it ends with a slash, as a folder does; give the file's own name at the end",
            ));
        }
        let place = NewPlace::parse(&self.path, "file")?;
        // A file that will be refused is refused now.
        upload::open(&self.file)?;
        Ok(Ready {
            file: self.file,
            place,
            replace: self.replace,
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
        let NewPlace { parent, name } = self.place;
        let parent = holder(env, session, parent, "file").await?;
        let (drive, folder) = ids(&parent)?;
        let transport = &session.transport;
        // Only a 404 means that the name is free.
        let there = match graph::child(transport, drive, folder, &name, &mut env.stderr).await {
            Ok(there) => Some(there),
            Err(error) if error.api().is_some_and(|refusal| refusal.status == 404) => None,
            Err(error) => return Err(error.context("checking whether the name is free")),
        };
        if let Some(there) = &there {
            if there.kind != ItemKind::File || !self.replace {
                let hint = if there.kind == ItemKind::File {
                    ". --replace adds a new version to it"
                } else {
                    ""
                };
                return Err(SpoError::AlreadyExists(format!(
                    "nothing was sent, because that name is taken by a {}{hint}",
                    there.kind.as_str()
                )));
            }
            // Paths ignore case, and the plan has to name the file it is for.
            if there.name.as_deref() != Some(name.as_str()) {
                return Err(SpoError::message(
                    "nothing was sent, because SharePoint writes the name of that file in another \
                     way, perhaps with other capitals. Give it as spo file get shows it",
                ));
            }
        }
        let content = upload::measure(&self.file).await?;
        let place = parent.web_url.as_deref().unwrap_or("[no address given]");
        let site = format!(
            "the folder that will hold it exists, in the site {}",
            parent.site_url.as_deref().unwrap_or("[not named]")
        );
        let source = self.file.display();
        let size = content.size;
        let (route, behaviour, pinned, effects, found) = match &there {
            None => (
                WriteRoute::UploadNew {
                    drive: drive.to_owned(),
                    folder: folder.to_owned(),
                    name: name.clone(),
                },
                "fail",
                None,
                vec![
                    format!("Uploads \"{source}\", {size} bytes, as \"{name}\" to {place}"),
                    "To undo it, delete the file, which moves it to the recycle bin".to_owned(),
                ],
                "SharePoint shows nothing there with that name".to_owned(),
            ),
            Some(there) => {
                let (Some(id), Some(e_tag)) = (&there.id, &there.e_tag) else {
                    return Err(SpoError::message(
                        "SharePoint did not say which version of the file is there, so it is not \
                         replaced",
                    ));
                };
                (
                    WriteRoute::UploadVersion {
                        drive: drive.to_owned(),
                        item: id.clone(),
                    },
                    "replace",
                    Some(Pinned {
                        drive: drive.to_owned(),
                        folder: folder.to_owned(),
                        name: name.clone(),
                        id: id.clone(),
                        e_tag: e_tag.clone(),
                    }),
                    vec![
                        format!(
                            "Replaces the content of \"{name}\" in {place} with \"{source}\", \
                             {size} bytes"
                        ),
                        "The old content stays as an earlier version if the library keeps versions"
                            .to_owned(),
                    ],
                    format!(
                        "the file to replace has {} bytes and was last changed at {} by {}",
                        cell(&there.size),
                        there.modified.as_deref().unwrap_or("[not shown]"),
                        there.modified_by.as_deref().unwrap_or("[not shown]"),
                    ),
                )
            }
        };
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: NEED.command,
                route,
                body: json!({"item": {"@microsoft.graph.conflictBehavior": behaviour}}),
                if_match: pinned.as_ref().map(|pinned| pinned.e_tag.clone()),
                version: None,
                content: Some(content.clone()),
                effects,
                warnings: name_warnings(&name, &parent),
                preflight: vec![site, found],
            },
        )?;
        let progress = safety::upload(
            env,
            options,
            session,
            approval,
            plan,
            &self.file,
            pinned.as_ref(),
        )
        .await?;
        let sent = match progress {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let found = graph::child(transport, drive, folder, &name, &mut env.stderr).await;
        let wanted = Wanted {
            drive,
            name: &name,
            replaced: pinned.as_ref(),
            content: &content,
        };
        let (check, compared) = wanted.compare(&sent.answer, &found);
        let made = found.ok();
        let fields = match &made {
            Some(item) => vec![
                ("Site", cell(&item.site_url)),
                ("File", cell(&item.web_url)),
                ("Size", cell(&item.size)),
                ("Id", cell(&item.id)),
                ("Compared", compared.join(", ")),
            ],
            None => Vec::new(),
        };
        let result = made.map(|item| {
            let mut result = item.to_json(None);
            result["compared"] = json!(compared);
            result
        });
        safety::report(env, options, sent, &check, result, fields)
    }
}

/// What should be there after the upload.
struct Wanted<'a> {
    drive: &'a str,
    name: &'a str,
    /// The version that was to be replaced.
    replaced: Option<&'a Pinned>,
    content: &'a Content,
}

impl Wanted<'_> {
    /// What the read after the upload says about it, and what of the content
    /// it was compared by.
    fn compare(&self, answer: &WriteAnswer, found: &Result<Item>) -> (Check, Vec<&'static str>) {
        let missing = |error: &SpoError| error.api().is_some_and(|refusal| refusal.status == 404);
        let item = match found {
            Ok(item) => item,
            Err(error) => {
                let said = match answer {
                    WriteAnswer::Accepted(_) => "SharePoint accepted the file".to_owned(),
                    WriteAnswer::Unclear(reason) => {
                        format!("the end of the upload got no clear answer ({reason})")
                    }
                };
                let check = match answer {
                    WriteAnswer::Accepted(_) if missing(error) => {
                        Check::Different(format!("{said}, but shows no file with that name"))
                    }
                    WriteAnswer::Unclear(_) if missing(error) => Check::Unverified(format!(
                        "{said}, and SharePoint shows no such file. It may still appear, so look \
                         again before you repeat the command"
                    )),
                    _ => Check::Unverified(format!(
                        "{said}, and the file could not be read back: {error}"
                    )),
                };
                return (check, Vec::new());
            }
        };
        let size = item.size.map(|size| size == self.content.size);
        let hash = item
            .quick_xor
            .as_ref()
            .map(|hash| *hash == self.content.quick_xor);
        let named = |wanted: Option<bool>| -> Vec<&'static str> {
            [("size", size), ("quickXorHash", hash)]
                .into_iter()
                .filter(|(_, same)| same.is_some() && (wanted.is_none() || *same == wanted))
                .map(|(name, _)| name)
                .collect()
        };
        let compared = named(None);
        let made = match answer {
            WriteAnswer::Accepted(value) => Item::read(value),
            WriteAnswer::Unclear(reason) => {
                let what = if item.kind != ItemKind::File {
                    format!("a {} with that name", item.kind.as_str())
                } else if size == Some(true) && hash == Some(true) {
                    "a file with that name and the content that was sent".to_owned()
                } else {
                    let same = named(Some(true));
                    let other = named(Some(false));
                    let told = match (same.is_empty(), other.is_empty()) {
                        (true, true) => "SharePoint gives neither its size nor its hash".to_owned(),
                        (false, true) => format!("only its {} could be compared", same.join(", ")),
                        (_, false) => format!("its {} is not what was sent", other.join(" and ")),
                    };
                    format!("a file with that name ({told})")
                };
                return (
                    Check::Unverified(format!(
                        "the end of the upload got no clear answer ({reason}). There is {what} \
                         now. This request may have made it, or someone else"
                    )),
                    compared,
                );
            }
        };
        let check = self.accepted(&made, item, size, hash);
        (check, compared)
    }

    /// `size` and `hash` say whether they are those of the content that was
    /// sent, if SharePoint gave them.
    fn accepted(&self, made: &Item, item: &Item, size: Option<bool>, hash: Option<bool>) -> Check {
        if item.kind != ItemKind::File || item.name.as_deref() != Some(self.name) {
            return Check::Different(format!(
                "SharePoint accepted the file, but what is there is a {} called \"{}\"",
                item.kind.as_str(),
                cell(&item.name)
            ));
        }
        if made.id.is_none() {
            return Check::Unverified(
                "a file with that name is there, but SharePoint's answer did not say which file it \
                 made"
                    .to_owned(),
            );
        }
        let elsewhere = [&item.drive, &made.drive]
            .into_iter()
            .flatten()
            .any(|drive| drive != self.drive);
        let renamed = made.name.as_deref().is_some_and(|name| name != self.name);
        let other = self
            .replaced
            .is_some_and(|pinned| made.id.as_ref() != Some(&pinned.id));
        let kind = matches!(made.kind, ItemKind::Folder | ItemKind::Package);
        if item.id != made.id || elsewhere || renamed || other || kind {
            return Check::Different(format!(
                "SharePoint accepted the file, but the one with that name is not the one it made{}",
                made.name
                    .as_deref()
                    .filter(|_| renamed)
                    .map(|name| format!(". Its answer calls that \"{name}\""))
                    .unwrap_or_default()
            ));
        }
        // Size and hash together show the content, whichever version it is.
        if size == Some(true) && hash == Some(true) {
            return Check::Verified;
        }
        // Without them it matters which version this is: the old one and
        // someone else's later one prove nothing.
        if self.replaced.is_some_and(|pinned| {
            item.e_tag
                .as_ref()
                .is_none_or(|e_tag| *e_tag == pinned.e_tag)
        }) {
            return Check::Unverified(
                "SharePoint accepted the file, but nothing shows that what is there now is the new \
                 version and not the old one"
                    .to_owned(),
            );
        }
        let version = match (&made.e_tag, &item.e_tag) {
            (Some(made), Some(there)) => Some(made == there),
            _ => None,
        };
        if version.is_none() {
            return Check::Unverified(
                "the file was made, but SharePoint did not say which version, so nothing shows that \
                 it is the one that is there now"
                    .to_owned(),
            );
        }
        if version == Some(false) {
            return Check::Unverified(
                "the file was made, but there is a later version of it now, so its content could \
                 not be compared. Someone may have changed it, or SharePoint itself"
                    .to_owned(),
            );
        }
        if size.is_none() && hash.is_none() {
            return Check::Unverified(
                "the file is there, but SharePoint gives neither its size nor its hash, so nothing \
                 shows that it is whole"
                    .to_owned(),
            );
        }
        // What SharePoint said when it made the file counts as well.
        let told = |item: &Item| {
            item.size.is_none_or(|size| size == self.content.size)
                && item
                    .quick_xor
                    .as_ref()
                    .is_none_or(|hash| *hash == self.content.quick_xor)
        };
        // An empty file is a lost one, not a rewritten one.
        let empty = [made.size, item.size].contains(&Some(0));
        if told(made) && told(item) {
            Check::Verified
        } else if is_office(self.name) && !empty {
            Check::Rewritten
        } else {
            Check::Different(
                "the file is there, but its size or hash is not that of the local file. Someone \
                 may have changed it since"
                    .to_owned(),
            )
        }
    }
}

/// Whether SharePoint is known to rewrite such a file (Community).
fn is_office(name: &str) -> bool {
    const KINDS: &[&str] = &[
        "doc", "docm", "docx", "dot", "dotm", "dotx", "pot", "potm", "potx", "pps", "ppsm", "ppsx",
        "ppt", "pptm", "pptx", "xls", "xlsb", "xlsm", "xlsx", "xlt", "xltm", "xltx",
    ];
    Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| KINDS.contains(&extension.to_ascii_lowercase().as_str()))
}
