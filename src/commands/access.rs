//! `access mine`.

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::file::Target;
use super::{deliver, yes_no, Completeness, Human, Session};
use crate::capability::{Need, SHAREPOINT_READ};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::hosts::Resource;
use crate::model::permission::PermissionMask;
use crate::model::wire::text;
use crate::output::OutputOptions;
use crate::path::Place;
use crate::routes::Securable;
use crate::surface::rest;
use crate::token::Access;

pub const NEEDS: &[Need] = &[Need {
    command: "access mine",
    access: Access::Read,
    resources: &[Resource::Tenant],
    graph: &[],
    sharepoint: SHAREPOINT_READ,
    role: None,
    per_site: true,
}];

#[derive(Debug, Clone, Subcommand)]
pub enum AccessCommand {
    #[command(
        about = "Show your own effective permissions on a site, library, folder, file or list",
        long_about = "\
Show what SharePoint says the signed-in account may do on a site, library, \
folder, file or list, whichever way that permission reaches it.

A policy can still refuse what a permission allows: a locked site, \
Conditional Access, a sensitivity label or Restricted Access Control.",
        after_help = "\
Examples:
  spo access mine /sites/finance
  spo access mine '/sites/finance/Shared Documents/Q1 report.xlsx'
  spo access mine --site /sites/finance --library Documents --path 2026 --json"
    )]
    Mine(AccessMine),
}

#[derive(Debug, Clone, Args)]
pub struct AccessMine {
    #[command(flatten)]
    target: super::file::TargetArgs,
}

impl AccessCommand {
    pub fn name(&self) -> &'static str {
        "access mine"
    }

    pub fn check(self) -> Result<Target> {
        let Self::Mine(mine) = self;
        mine.target.check()
    }
}

/// A mask for output, with the raw halves: which numbers SharePoint sends
/// is one of the things the first live session records.
pub fn mask_json(mask: PermissionMask) -> Value {
    json!({
        "summary": mask.summary(),
        "names": mask.names(),
        "everyKnownPermission": mask.holds_every_known_permission(),
        "high": mask.high().to_string(),
        "low": mask.low().to_string(),
    })
}

/// The caller's permissions on `place`, and what kind of thing it is.
pub async fn permissions(
    env: &mut Env,
    session: &Session,
    place: &Place,
) -> Result<(Place, Securable, PermissionMask)> {
    let web = rest::web_of(&session.transport, place, &mut env.stderr)
        .await
        .map_err(|error| error.context("finding the site that holds the target"))?;
    let kinds: &[Securable] = if place
        .path
        .below(&web.path)
        .is_some_and(|rest| rest.is_empty())
    {
        &[Securable::Web]
    } else {
        // SharePoint has no route that takes any of the three.
        &[Securable::File, Securable::Folder, Securable::List]
    };
    let mut last = None;
    for kind in kinds {
        match rest::my_permissions(
            &session.transport,
            &web,
            *kind,
            &place.path,
            &mut env.stderr,
        )
        .await
        {
            Ok(mask) => return Ok((web, *kind, mask)),
            Err(error) => {
                // "Not a file" arrives as not found, or as a success with
                // nothing in it.
                let go_on = error
                    .api()
                    .is_none_or(|e| e.kind == ErrorKind::NotFoundOrHidden || e.status == 400)
                    && matches!(
                        error,
                        SpoError::Api(_) | SpoError::Message(_) | SpoError::TooLarge(_)
                    );
                if !go_on {
                    return Err(error);
                }
                // The first real refusal says most; a later one replaces
                // only an unreadable answer.
                if last
                    .as_ref()
                    .is_none_or(|kept: &SpoError| kept.api().is_none())
                {
                    last = Some(error);
                }
            }
        }
    }
    Err(last.unwrap_or_else(|| SpoError::message("the target has no permissions to read")))
}

pub async fn mine(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &Target,
) -> Result<Outcome> {
    let place = super::file::place(env, session, target).await?;
    let (web, kind, mask) = permissions(env, session, &place).await?;
    let mut completeness = Completeness::default();
    let user = match rest::current_user(&session.transport, &web, &mut env.stderr).await {
        Ok(user) => user,
        Err(error) => {
            completeness.reasons.push(format!(
                "who SharePoint takes you for could not be read: {error}"
            ));
            Value::Null
        }
    };
    let hosts = session.hosts()?;
    let site_admin = user.get("IsSiteAdmin").and_then(Value::as_bool);
    let kind = match kind {
        Securable::Web => "site",
        Securable::File => "file",
        Securable::Folder => "folder",
        Securable::List => "list",
    };
    let login = text(&user, &["LoginName"]);
    let results = json!({
        "site": web.address(hosts),
        "path": place.path.as_str(),
        "type": kind,
        "loginName": login,
        "siteAdmin": site_admin,
        "permissions": mask_json(mask),
    });
    let fields = vec![
        ("Site", web.address(hosts)),
        ("Target", format!("{} ({kind})", place.path)),
        ("You are", login.unwrap_or_else(|| "unknown".to_owned())),
        ("Site admin", yes_no(site_admin)),
        ("You can", mask.summary().to_owned()),
        ("Permissions", mask.names().join(", ")),
        ("Mask", format!("High {}, Low {}", mask.high(), mask.low())),
    ];
    deliver(
        env,
        options,
        results,
        1,
        &completeness,
        Human::Fields(fields),
    )
}
