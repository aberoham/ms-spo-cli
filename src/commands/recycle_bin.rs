//! `recycle-bin list`, and the way to `recycle-bin restore`.

use clap::{Args, Subcommand};
use serde_json::Value;

use super::restore::{self, RestoreArgs};
use super::{cell, deliver, Completeness, Human, Session};
use crate::capability::Need;
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result};
use crate::model::recycle_bin::Deleted;
use crate::output::OutputOptions;
use crate::path::Typed;
use crate::safety::Approval;
use crate::surface::rest;

pub const NEEDS: &[Need] = &[super::list::need("recycle-bin list"), restore::NEED];

#[derive(Debug, Clone, Subcommand)]
pub enum RecycleBinCommand {
    #[command(
        about = "List what is in the recycle bin of a site",
        long_about = "\
List what is in the recycle bin of a site: files, folders, rows and lists, \
with who deleted each and when. The bin belongs to the whole site \
collection, so a subsite shows the same one. If SharePoint refuses that, the \
command shows the first stage of the bin of the site you named, says so, and \
exits 4. That bin has no second stage, so with --stage 2 a refusal is an \
error.

What is deleted goes to the first stage. What is deleted from there goes to \
the second.

SharePoint may leave out what other people deleted unless you are an \
administrator of the site, and does not say so. The command then prints what \
it got, says so, and exits 4.",
        after_help = "\
Examples:
  spo recycle-bin list /sites/finance
  spo recycle-bin list /sites/finance --stage 2 --json"
    )]
    List(BinArgs),
    #[command(
        about = "Restore a file or folder from the recycle bin",
        long_about = "\
Put one deleted file or folder back where it was. 'spo recycle-bin list' \
shows the ids. Without --yes, the command shows its plan and asks first. It \
sends the request once, then reads what is in the old place.

If something with the same name is there again, the command changes nothing \
and fails. It looks just before it sends the request. What SharePoint does if \
the name is taken in the moment after that is not documented. It restores only files and folders, not rows, lists or old \
versions.",
        after_help = "\
Examples:
  spo recycle-bin restore /sites/finance 00000000-0000-4000-8000-000000000031 --dry-run
  spo recycle-bin restore /sites/finance 00000000-0000-4000-8000-000000000031"
    )]
    Restore(RestoreArgs),
}

#[derive(Debug, Clone, Args)]
pub struct BinArgs {
    #[arg(value_name = "SITE", help = "Address or path of a site or subsite")]
    site: String,
    #[arg(
        long,
        value_name = "1|2",
        value_parser = clap::value_parser!(u8).range(1..=2),
        help = "Show only this stage of the recycle bin (default: both)"
    )]
    stage: Option<u8>,
}

pub enum Ready {
    List(List),
    Restore(restore::Ready),
}

pub struct List {
    site: Typed,
    stage: Option<u8>,
}

impl RecycleBinCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::List(_) => "recycle-bin list",
            Self::Restore(_) => restore::NEED.command,
        }
    }

    pub fn changes_tenant(&self) -> bool {
        matches!(self, Self::Restore(_))
    }

    pub fn check(self) -> Result<Ready> {
        Ok(match self {
            Self::List(args) => Ready::List(List {
                site: Typed::parse("SITE", &args.site)?.site("SITE")?,
                stage: args.stage,
            }),
            Self::Restore(args) => Ready::Restore(args.check()?),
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
            Self::List(list) => list.run(env, options, session).await,
            Self::Restore(restore) => restore.run(env, options, session, approval).await,
        }
    }
}

impl List {
    async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
    ) -> Result<Outcome> {
        let place = super::site::place(session, &self.site)?;
        let transport = &session.transport;
        let whole = rest::recycle_bin(transport, &place, true, self.stage, &mut env.stderr).await;
        let mut reasons = Vec::new();
        let listing = match whole {
            // An ordinary member is refused here (Observed). The bin of the
            // web is the other one there is; it has no second stage.
            Err(error)
                if error.kind() == Some(ErrorKind::AccessDenied) && self.stage != Some(2) =>
            {
                let own =
                    rest::recycle_bin(transport, &place, false, self.stage, &mut env.stderr).await;
                let own = match own {
                    Ok(own) => own,
                    // Two refusals: the first is the one to explain.
                    Err(second) if super::site::is_answer(&second) => return Err(error),
                    Err(second) => return Err(second),
                };
                reasons.push(
                    "SharePoint refused the recycle bin of the whole site collection, so this is \
                     the one of this site alone, without the second stage"
                        .to_owned(),
                );
                own
            }
            answer => answer?,
        };
        reasons.extend(listing.stopped);
        let user = rest::current_user(transport, &place, &mut env.stderr).await;
        match user.map(|user| user.get("IsSiteAdmin").and_then(Value::as_bool)) {
            Ok(Some(true)) => {}
            Ok(Some(false)) => reasons.push(
                "this account is not an administrator of the site, so SharePoint may have left \
                 out what other people deleted"
                    .to_owned(),
            ),
            Ok(None) => reasons.push(
                "SharePoint did not say whether this account is an administrator of the site; if \
                 it is not, what other people deleted may be missing"
                    .to_owned(),
            ),
            Err(error) => reasons.push(format!(
                "whether this account is an administrator of the site could not be read, and if \
                 it is not, what other people deleted may be missing: {error}"
            )),
        }
        let mut items: Vec<Deleted> = listing.items.iter().map(Deleted::read).collect();
        if let Some(stage) = self.stage {
            let sent = items.len();
            items.retain(|item| item.stage() == Some(i64::from(stage)));
            if items.len() < sent {
                reasons.push(format!(
                    "SharePoint also sent {} entries that it does not say are in stage {stage}; \
                     they are left out",
                    sent - items.len()
                ));
            }
        }
        let rows = items
            .iter()
            .map(|item| {
                vec![
                    cell(&item.name.as_ref().or(item.title.as_ref())),
                    item.kind().to_owned(),
                    cell(&item.folder),
                    cell(&item.deleted),
                    cell(&item.deleted_by),
                    cell(&item.stage()),
                    cell(&item.id),
                ]
            })
            .collect();
        deliver(
            env,
            options,
            items.iter().map(Deleted::to_json).collect(),
            items.len(),
            &Completeness {
                reasons,
                ..Completeness::default()
            },
            Human::Table {
                about: vec![("Site", place.address(session.hosts()?))],
                headers: &[
                    "NAME",
                    "TYPE",
                    "FOLDER",
                    "DELETED",
                    "DELETED BY",
                    "STAGE",
                    "ID",
                ],
                rows,
            },
        )
    }
}
