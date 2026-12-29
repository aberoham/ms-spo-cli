//! `recycle-bin restore`.

use clap::Args;
use serde_json::Value;
use uuid::Uuid;

use super::file::{in_library, locate, Target, Within};
use super::{cell, Session};
use crate::capability::{Need, GRAPH_SITES, SHAREPOINT_WRITE};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::recycle_bin::Deleted;
use crate::model::wire::{Item, ItemKind};
use crate::output::{hidden_characters, OutputOptions};
use crate::path::{Place, ServerRelativePath, Typed};
use crate::routes::WriteRoute;
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};
use crate::surface::{graph, rest};
use crate::token::Access;

pub const NEED: Need = Need {
    command: "recycle-bin restore",
    access: Access::Write,
    resources: &[Resource::Tenant, Resource::Graph],
    // Graph is only read, and the site is found by its path.
    graph: GRAPH_SITES,
    sharepoint: SHAREPOINT_WRITE,
    role: None,
    per_site: true,
};

#[derive(Debug, Clone, Args)]
pub struct RestoreArgs {
    #[arg(value_name = "SITE", help = "Address or path of the site or subsite")]
    site: String,
    #[arg(
        value_name = "ID",
        help = "Id of what to restore, as 'spo recycle-bin list' shows it"
    )]
    id: String,
}

pub struct Ready {
    site: Typed,
    id: Uuid,
}

impl RestoreArgs {
    pub fn check(self) -> Result<Ready> {
        let id = Uuid::parse_str(self.id.trim()).map_err(|_| {
            SpoError::message("ID: give the id that 'spo recycle-bin list' shows, not a name")
        })?;
        Ok(Ready {
            site: Typed::parse("SITE", &self.site)?.site("SITE")?,
            id,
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
        let site = super::site::place(session, &self.site)?;
        let transport = &session.transport;
        // An ordinary member is refused the bin of the whole site collection
        // (Observed), and may use the one of the web.
        let mut whole = true;
        let mut found = rest::deleted(transport, &site, whole, self.id, &mut env.stderr).await;
        if found.as_ref().err().and_then(SpoError::kind) == Some(ErrorKind::AccessDenied) {
            let own = rest::deleted(transport, &site, false, self.id, &mut env.stderr).await;
            // Of two refusals the first is the one to explain.
            if own.as_ref().err().and_then(SpoError::kind) != Some(ErrorKind::AccessDenied) {
                whole = false;
                found = own.map_err(|error| {
                    error.context(
                        "SharePoint refused the recycle bin of the whole site collection, and \
                         this is its answer about the one of this site alone",
                    )
                });
            }
        }
        let deleted = found.map_err(|error| {
            if not_in_bin(&error) {
                error.context(
                    "the recycle bin shows no entry with that id. It may have been restored already",
                )
            } else {
                error
            }
        })?;
        let refuse = |what: &str| {
            Err(SpoError::message(format!(
                "nothing was sent, because {what}"
            )))
        };
        if deleted
            .id
            .as_deref()
            .and_then(|id| Uuid::parse_str(id).ok())
            != Some(self.id)
        {
            return refuse("SharePoint's answer is not about the id that was asked for");
        }
        let kind = match deleted.kind() {
            "file" => ItemKind::File,
            "folder" => ItemKind::Folder,
            other => {
                return refuse(&format!(
                    "that is a {other}, and spo restores only files and folders"
                ))
            }
        };
        let (Some(folder), Some(name)) = (&deleted.folder, &deleted.name) else {
            return refuse("SharePoint did not say where it was");
        };
        // One name, not a path: joining would split it.
        if name.contains('/') {
            return refuse("SharePoint gave a name with a slash in it");
        }
        let place = Place {
            resource: site.resource,
            path: ServerRelativePath::from_decoded(&format!(
                "/{}/{name}",
                folder.trim_matches('/')
            ))?,
        };
        let address = place.address(session.hosts()?);
        let old = Target::Typed(Typed::at(&place, session.hosts()?));
        free(env, session, &place).await?;
        let what = kind.as_str();
        let mut warnings = vec![
            "if somebody uses the name again in the moment before the request arrives, what \
             SharePoint does is not documented"
                .to_owned(),
        ];
        let hidden = hidden_characters(&address);
        if !hidden.is_empty() {
            warnings.push(format!(
                "its address holds characters that cannot be seen here: {}",
                hidden.join(", ")
            ));
        }
        let mut effects = vec![format!("Restores the {what} \"{name}\" to {address}")];
        if kind == ItemKind::Folder {
            effects.push("What was deleted with the folder comes back with it".to_owned());
        }
        effects.push(
            "If the folder that held it was deleted too, SharePoint makes that folder again"
                .to_owned(),
        );
        effects.push("To undo it, delete it again".to_owned());
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: NEED.command,
                route: WriteRoute::Restore {
                    web: site.clone(),
                    whole,
                    id: self.id,
                },
                body: Value::Null,
                // The recycle bin has no versions.
                if_match: None,
                version: None,
                content: None,
                effects,
                warnings,
                preflight: vec![
                    format!(
                        "it is in the recycle bin, deleted at {} by {}",
                        deleted.deleted.as_deref().unwrap_or("[not shown]"),
                        deleted.deleted_by.as_deref().unwrap_or("[not shown]"),
                    ),
                    "SharePoint shows nothing in its old place with that name".to_owned(),
                ],
            },
        )?;
        // There is no version to name, so both are looked at again.
        let look = async |env: &mut Env| {
            let again = rest::deleted(transport, &site, whole, self.id, &mut env.stderr)
                .await
                .map_err(|error| {
                    error.context("nothing was sent, because the entry could not be read again")
                })?;
            let same = |entry: &Deleted| {
                (
                    entry.id.clone(),
                    entry.item_type,
                    entry.folder.clone(),
                    entry.name.clone(),
                )
            };
            if same(&again) != same(&deleted) {
                return Err(SpoError::message("nothing was sent, because the entry in the recycle bin is no longer the one in the plan"));
            }
            free(env, session, &place).await
        };
        let progress = safety::begin_after(env, options, session, approval, plan, look).await?;
        let sent = match progress {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let found = locate(env, session, &old).await;
        let mut check = compare(&sent.answer, &found, kind, name);
        if check == Check::Verified {
            // The file in the old place could be somebody else's.
            let left = rest::deleted(transport, &site, whole, self.id, &mut env.stderr).await;
            check = has_left(&left, what);
        }
        let made = found.ok();
        let fields = match &made {
            Some(item) => vec![
                ("Site", cell(&item.site_url)),
                (
                    if check == Check::Verified {
                        "Restored"
                    } else {
                        "There now"
                    },
                    cell(&item.web_url),
                ),
                ("Id", cell(&item.id)),
            ],
            None => Vec::new(),
        };
        let result = made.map(|item| item.to_json(None));
        safety::report(env, options, sent, &check, result, fields)
    }
}

/// Whether the old place is free. What a restore does to something with the
/// same name is not documented. Only a 404 for the path in its library means
/// that the name is free: an address by itself can get one for other reasons.
async fn free(env: &mut Env, session: &Session, old: &Place) -> Result<()> {
    let checking = |error: SpoError| error.context("checking whether the name it had is free");
    let (drive, parts) =
        match in_library(env, session, old).await.map_err(checking)? {
            Within::Library(drive, parts) => (drive, parts),
            Within::Site(_) => {
                return Err(SpoError::AlreadyExists(
                    "nothing was sent, because a site is in its old place now".to_owned(),
                ))
            }
            Within::Nothing => return Err(SpoError::message(
                "nothing was sent, because Microsoft Graph shows no library that holds its old \
                 place, so whether the name it had is free could not be checked",
            )),
        };
    match graph::item_by_path(&session.transport, &drive, parts, &mut env.stderr).await {
        Ok(there) => Err(SpoError::AlreadyExists(format!(
            "nothing was sent, because a {} with that name is there again. Rename or move it first",
            there.kind.as_str()
        ))),
        Err(error) if error.is_absent() => Ok(()),
        Err(error) => Err(checking(error)),
    }
}

/// Whether SharePoint's answer is the one for an id that the bin does not hold:
/// a 404, or 400 with this code, which was seen for an entry that had just been
/// restored. That it always means this is an Assumption.
fn not_in_bin(error: &SpoError) -> bool {
    error.is_absent() || names_no_entry(error)
}

/// The same, without a 404, which can also be about the site.
pub(super) fn names_no_entry(error: &SpoError) -> bool {
    const NO_SUCH_ENTRY: &str = "-2147024809, System.ArgumentException";
    error
        .api()
        .is_some_and(|refusal| refusal.status == 400 && refusal.code == NO_SUCH_ENTRY)
}

/// Whether the entry has left the recycle bin, once something is in its old
/// place.
fn has_left(entry: &Result<Deleted>, what: &str) -> Check {
    match entry {
        Err(error) if not_in_bin(error) => Check::Verified,
        Err(error) => Check::Unverified(format!(
            "a {what} with that name is there now, but whether the entry has left the recycle bin \
             could not be read: {error}"
        )),
        Ok(_) => Check::Different(format!(
            "SharePoint accepted the request, and a {what} with that name is there now, but the \
             entry is still in the recycle bin"
        )),
    }
}

/// What the read after the request says about it.
fn compare(answer: &WriteAnswer, found: &Result<Item>, kind: ItemKind, name: &str) -> Check {
    let what = kind.as_str();
    match (answer, found) {
        (WriteAnswer::Accepted(_), Ok(item))
            if item.kind == kind && item.name.as_deref() == Some(name) =>
        {
            Check::Verified
        }
        (WriteAnswer::Accepted(_), Ok(item)) => Check::Different(format!(
            "SharePoint accepted the request, but what is there is a {} called \"{}\"",
            item.kind.as_str(),
            cell(&item.name)
        )),
        (WriteAnswer::Accepted(_), Err(error)) if error.is_absent() => Check::Different(format!(
            "SharePoint accepted the request, but shows no {what} in the old place"
        )),
        (WriteAnswer::Accepted(_), Err(error)) => Check::Unverified(format!(
            "SharePoint accepted the request, but the {what} could not be read back: {error}"
        )),
        (WriteAnswer::Unclear(reason), Ok(item)) => Check::Unverified(format!(
            "the request got no clear answer ({reason}). A {} with that name is there now, and \
             was not before. This request may have restored it, or someone else",
            item.kind.as_str()
        )),
        (WriteAnswer::Unclear(reason), Err(error)) if error.is_absent() => {
            Check::Unverified(format!(
            "the request got no clear answer ({reason}), and SharePoint shows no such {what}. It \
             may still appear, so look again before you repeat the command"
        ))
        }
        (WriteAnswer::Unclear(reason), Err(error)) => Check::Unverified(format!(
            "the request got no clear answer ({reason}), and the {what} could not be read back: \
             {error}"
        )),
    }
}
