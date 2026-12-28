//! `folder create`.

use clap::{Args, Subcommand};
use serde_json::json;

use super::file::{ids, locate, Target};
use super::{cell, Session};
use crate::capability::{Need, GRAPH_FILES_WRITE};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::wire::{Item, ItemKind};
use crate::output::{hidden_characters, OutputOptions};
use crate::path::{decode, Typed};
use crate::routes::WriteRoute;
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};
use crate::surface::graph;
use crate::token::Access;

const CREATE: &str = "folder create";

pub const NEEDS: &[Need] = &[Need {
    command: CREATE,
    access: Access::Write,
    resources: &[Resource::Graph],
    graph: GRAPH_FILES_WRITE,
    sharepoint: &[],
    role: None,
    per_site: true,
}];

#[derive(Debug, Clone, Subcommand)]
pub enum FolderCommand {
    #[command(
        about = "Create a folder",
        long_about = "\
Create one folder. Without --yes, the command shows its plan and asks \
first. It sends the request once, then reads the folder back.

The folder that holds the new one must exist: folder create makes no other \
folder. If the name is taken, it changes nothing and fails.",
        after_help = "\
Examples:
  spo folder create '/sites/finance/Shared Documents/2027' --dry-run
  spo folder create '/sites/finance/Shared Documents/2027'
  spo folder create '/sites/finance/Shared Documents/2027' --yes --json"
    )]
    Create(FolderCreate),
}

#[derive(Debug, Clone, Args)]
pub struct FolderCreate {
    #[arg(
        value_name = "PATH",
        help = "Whole path of the new folder, such as '/sites/finance/Shared Documents/2027', or \
its address"
    )]
    path: String,
}

/// A new folder's place, read before any sign-in.
pub struct Ready {
    parent: Typed,
    name: String,
}

impl FolderCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Create(_) => CREATE,
        }
    }

    pub fn check(self) -> Result<Ready> {
        let Self::Create(create) = self;
        // Trimming could drop the last part, and so create another folder.
        if create.path.trim() != create.path {
            return Err(SpoError::message(
                "PATH: it begins or ends with a space; leave the space out",
            ));
        }
        let (parent, name) = Typed::parse("PATH", &create.path)?.split("PATH")?;
        // The plan would not show it, and SharePoint may drop it (Assumption).
        if name.trim() != name {
            return Err(SpoError::message(
                "PATH: the new folder's name begins or ends with a space; leave the space out",
            ));
        }
        Ok(Ready { parent, name })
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
        let name = self.name;
        let parent = locate(env, session, &Target::Typed(self.parent))
            .await
            .map_err(|error| match error.kind() {
                Some(ErrorKind::NotFoundOrHidden) => error.context(
                    "the folder that should hold the new one was not found, and spo does not \
                     create it",
                ),
                _ => error,
            })?;
        if parent.kind != ItemKind::Folder {
            return Err(SpoError::message(format!(
                "a folder can be created only in a library or a folder, and what should hold \
                 this one is a {}",
                parent.kind.as_str()
            )));
        }
        let (drive, folder) = ids(&parent)?;
        let transport = &session.transport;
        // Only a 404 means that the name is free.
        match graph::child(transport, drive, folder, &name, &mut env.stderr).await {
            Ok(there) => {
                return Err(SpoError::AlreadyExists(format!(
                    "nothing was sent, because that name is taken by a {}",
                    there.kind.as_str()
                )))
            }
            Err(error) if error.api().is_some_and(|refusal| refusal.status == 404) => {}
            Err(error) => return Err(error.context("checking whether the name is free")),
        }
        let mut warnings = Vec::new();
        if decode(&name).is_some_and(|decoded| decoded != name) {
            warnings.push(
                "the name holds a % code, such as %20, and will have it as written: a path is \
                 not decoded"
                    .to_owned(),
            );
        }
        for (what, text) in [
            ("the name", Some(&name)),
            (
                "the address of the folder that will hold it",
                parent.web_url.as_ref(),
            ),
            ("the address of the site", parent.site_url.as_ref()),
        ] {
            let hidden = text.map(|text| hidden_characters(text)).unwrap_or_default();
            if !hidden.is_empty() {
                warnings.push(format!(
                    "{what} holds characters that cannot be seen here: {}",
                    hidden.join(", ")
                ));
            }
        }
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: CREATE,
                route: WriteRoute::CreateChild {
                    drive: drive.to_owned(),
                    folder: folder.to_owned(),
                },
                body: json!({
                    "name": name,
                    "folder": {},
                    "@microsoft.graph.conflictBehavior": "fail",
                }),
                effects: vec![
                    format!(
                        "Creates the folder \"{name}\" in {}",
                        parent.web_url.as_deref().unwrap_or("[no address given]")
                    ),
                    "To undo it, delete the folder, which moves it to the recycle bin".to_owned(),
                ],
                warnings,
                preflight: vec![
                    format!(
                        "the folder that will hold it exists, in the site {}",
                        parent.site_url.as_deref().unwrap_or("[not named]")
                    ),
                    "SharePoint shows nothing there with that name".to_owned(),
                ],
            },
        )?;
        let sent = match safety::begin(env, options, session, approval, plan).await? {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let found = graph::child(transport, drive, folder, &name, &mut env.stderr).await;
        let check = compare(&sent.answer, &found, drive, &name);
        let made = found.ok();
        let fields = match &made {
            Some(item) => vec![
                ("Site", cell(&item.site_url)),
                ("Folder", cell(&item.web_url)),
                ("Id", cell(&item.id)),
            ],
            None => Vec::new(),
        };
        let result = made.map(|item| item.to_json(None));
        safety::report(env, options, sent, &check, result, fields)
    }
}

/// What the read after the write says about it.
fn compare(answer: &WriteAnswer, found: &Result<Item>, drive: &str, name: &str) -> Check {
    let missing = |error: &SpoError| error.api().is_some_and(|refusal| refusal.status == 404);
    let made = match answer {
        WriteAnswer::Accepted(value) => Item::read(value),
        WriteAnswer::Unclear(reason) => {
            return Check::Unverified(match found {
                Ok(item) => format!(
                    "the request got no clear answer ({reason}). A {} with that name is there \
                     now, and was not before. This request may have made it, or someone else",
                    item.kind.as_str()
                ),
                Err(error) if missing(error) => format!(
                    "the request got no clear answer ({reason}), and SharePoint shows no such \
                     folder. It may still appear, so look again before you repeat the command"
                ),
                Err(error) => format!(
                    "the request got no clear answer ({reason}), and the folder could not be \
                     read back: {error}"
                ),
            })
        }
    };
    let called = made
        .name
        .as_deref()
        .filter(|made| *made != name)
        .map(|made| format!(". SharePoint's answer calls what it made \"{made}\""))
        .unwrap_or_default();
    match found {
        Err(error) if missing(error) => Check::Different(format!(
            "SharePoint accepted the request, but shows no folder with that name{called}"
        )),
        Err(error) => Check::Unverified(format!(
            "SharePoint accepted the request, but the folder could not be read back: {error}"
        )),
        Ok(item) if item.kind != ItemKind::Folder || item.name.as_deref() != Some(name) => {
            Check::Different(format!(
                "SharePoint accepted the request, but what is there is a {} called \"{}\"",
                item.kind.as_str(),
                cell(&item.name)
            ))
        }
        Ok(_) if made.id.is_none() => Check::Unverified(
            "a folder with that name is there, but SharePoint's answer did not say which folder \
             it made"
                .to_owned(),
        ),
        Ok(item)
            if item.id != made.id
                || !called.is_empty()
                || matches!(made.kind, ItemKind::File | ItemKind::Package)
                || [&item.drive, &made.drive]
                    .into_iter()
                    .flatten()
                    .any(|found| found != drive) =>
        {
            Check::Different(format!(
                "SharePoint accepted the request, but the folder with that name is not the one it \
             made{called}"
            ))
        }
        Ok(_) => Check::Verified,
    }
}
