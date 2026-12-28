//! `file delete` and `folder delete`. Both move one thing to the recycle bin.

use serde_json::Value;
use uuid::Uuid;

use super::file::{ids, locate, Target};
use super::{cell, Session};
use crate::capability::{Need, GRAPH_FILES_WRITE};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::wire::{Item, ItemKind};
use crate::output::{hidden_characters, OutputOptions};
use crate::path::{Named, Typed};
use crate::routes::WriteRoute;
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};
use crate::surface::graph;
use crate::token::Access;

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

pub const FILE: Need = need("file delete");
pub const FOLDER: Need = need("folder delete");

/// Deletes what `target` names, if it is of this kind.
pub async fn run(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    target: &Target,
    kind: ItemKind,
) -> Result<Outcome> {
    let item = locate(env, session, target).await?;
    let refuse = |what: &str| {
        Err(SpoError::message(format!(
            "nothing was sent, because {what}"
        )))
    };
    let library = matches!(target, Target::InLibrary { parts, .. } if parts.is_empty());
    if library || !item.in_folder {
        return refuse(
            "that is a whole library, or SharePoint did not name the folder it is in. spo does \
             not delete libraries",
        );
    }
    if item.kind != kind {
        return refuse(&format!(
            "that is a {}, not a {}",
            item.kind.as_str(),
            kind.as_str()
        ));
    }
    let (drive, id) = ids(&item)?;
    let Some(e_tag) = &item.e_tag else {
        return refuse("SharePoint did not say which version is there");
    };
    // The address was turned into a path on the way, and another file may have
    // that path by now. SharePoint's ETag holds the document's id.
    if !is_the_document(target, e_tag) {
        return refuse(
            "nothing shows that the file found is the document in the address. Give its path",
        );
    }
    let what = kind.as_str();
    let place = item.web_url.as_deref().unwrap_or("[no address given]");
    let name = cell(&item.name);
    let mut effects = vec![format!("Deletes the {what} \"{name}\", {place}")];
    let mut warnings = Vec::new();
    if kind == ItemKind::Folder {
        effects.push(match item.children {
            Some(0) => "It is empty".to_owned(),
            Some(count) => format!(
                "Everything in it is deleted too: {count} files and folders directly in it, and \
                 all that those folders hold"
            ),
            None => "Everything in it is deleted too, and SharePoint did not say how much".into(),
        });
        // Whether adding a file changes a folder's ETag is not documented.
        warnings.push(
            "what is added to the folder before the request arrives may be deleted with it"
                .to_owned(),
        );
    }
    effects.push(
        "It goes to the recycle bin of the site. It can be restored from there for 93 days, \
         unless somebody empties the bin first"
            .to_owned(),
    );
    for (what, text) in [("the name", &item.name), ("the address", &item.web_url)] {
        let hidden = text.as_deref().map(hidden_characters).unwrap_or_default();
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
            command: if kind == ItemKind::Folder {
                FOLDER.command
            } else {
                FILE.command
            },
            route: WriteRoute::DeleteItem {
                drive: drive.to_owned(),
                item: id.to_owned(),
            },
            body: Value::Null,
            if_match: Some(e_tag.clone()),
            version: None,
            content: None,
            effects,
            warnings,
            preflight: vec![format!(
                "the {what} is there, in the site {}. It has {} bytes and was last changed at {} \
                 by {}",
                item.site_url.as_deref().unwrap_or("[not named]"),
                item.size
                    .map_or("[not shown]".into(), |size| size.to_string()),
                item.modified.as_deref().unwrap_or("[not shown]"),
                item.modified_by.as_deref().unwrap_or("[not shown]"),
            )],
        },
    )?;
    let progress = safety::begin(env, options, session, approval, plan)
        .await
        .map_err(|error| match error.api() {
            Some(refusal) if refusal.status == 412 => error.context(format!(
                "nothing was deleted, because the {what} has changed since the plan was made. \
                 Look at it, then run the command again"
            )),
            _ => error,
        })?;
    let sent = match progress {
        Progress::Done(outcome) => return Ok(outcome),
        Progress::Sent(sent) => sent,
    };
    let found = graph::item(&session.transport, drive, id, &mut env.stderr).await;
    let check = compare(&sent.answer, &found, what);
    // What was deleted: its place and name are what finds it in the bin.
    let fields = vec![
        ("Site", cell(&item.site_url)),
        (
            if check == Check::Verified {
                "Deleted"
            } else {
                "Target"
            },
            cell(&item.web_url),
        ),
        ("Id", cell(&item.id)),
    ];
    let result = Some(item.to_json(None));
    safety::report(env, options, sent, &check, result, fields)
}

/// Whether an item with this ETag is the document that the address names by
/// its id, if it names one.
pub fn is_the_document(target: &Target, e_tag: &str) -> bool {
    match target {
        Target::Typed(Typed {
            what: Named::Document { id, .. },
            ..
        }) => document_of(e_tag) == Some(*id),
        _ => true,
    }
}

/// The document id in an ETag such as `"{…},3"`.
fn document_of(e_tag: &str) -> Option<Uuid> {
    let (id, _version) = e_tag.strip_prefix("\"{")?.split_once("},")?;
    Uuid::parse_str(id).ok()
}

/// What the read after the request says about it. Only a 404 means gone.
fn compare(answer: &WriteAnswer, found: &Result<Item>, what: &str) -> Check {
    match (answer, found) {
        (WriteAnswer::Accepted(_), Err(error)) if error.is_absent() => Check::Verified,
        (WriteAnswer::Accepted(_), Err(error)) => Check::Unverified(format!(
            "SharePoint accepted the request, but whether the {what} is gone could not be read: \
             {error}"
        )),
        (WriteAnswer::Accepted(_), Ok(_)) => Check::Different(format!(
            "SharePoint accepted the request, but still shows the {what}"
        )),
        (WriteAnswer::Unclear(reason), Err(error)) if error.is_absent() => {
            Check::Unverified(format!(
            "the request got no clear answer ({reason}). SharePoint no longer shows the {what}. \
             This request may have deleted it, or someone else"
        ))
        }
        (WriteAnswer::Unclear(reason), Err(error)) => Check::Unverified(format!(
            "the request got no clear answer ({reason}), and whether the {what} is gone could not \
             be read: {error}"
        )),
        (WriteAnswer::Unclear(reason), Ok(_)) => Check::Unverified(format!(
            "the request got no clear answer ({reason}), and the {what} is still there. It may \
             still go, so look again before you repeat the command"
        )),
    }
}
