//! `recycle-bin list`, and the way to `restore` and `empty`.

use clap::{Args, Subcommand};
use serde_json::Value;

use super::empty_bin::{self, amount, EmptyArgs};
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

pub const NEEDS: &[Need] = &[
    super::list::need("recycle-bin list"),
    restore::NEED,
    empty_bin::NEED,
];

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

What is deleted goes to the first stage. What somebody deletes from there in \
the browser goes to the second. After 93 days SharePoint deletes it for good.

SharePoint may leave out what other people deleted unless it treats the \
sign-in as an administrator of the site, and does not say so. The command then prints what \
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
    #[command(
        about = "Delete what is in the recycle bin of a site, for good",
        long_about = "\
Delete what is in the recycle bin of a site, for good. Nobody can bring it \
back. The bin belongs to the site with all its subsites, so the command \
takes the address of the site and not of a subsite. You have to be an \
administrator of the site. What is in the first stage counts toward the \
storage of the site. What is in the second does not, except deleted subsites.

The plan shows how many entries there are, how much space they take and what \
the largest are. Only the entries that the plan counts are deleted: what \
somebody deletes after that stays in the bin. If one of them has left the bin \
by then, SharePoint refuses the request that names it.

Afterwards the command reads the bin again and says whether the entries are \
gone. More than 1,000 are deleted in several requests. If SharePoint refuses \
the first, nothing was deleted. If a later one fails, the rest is not sent, \
and the command says how many are left and exits 4.

It needs the digest of the plan, or a person who types the address of the \
site.",
        after_help = "\
Examples:
  spo recycle-bin empty /sites/finance --dry-run
  spo recycle-bin empty /sites/finance --older-than-days 30
  spo recycle-bin empty /sites/finance --stage 2 --yes --expect-digest DIGEST"
    )]
    Empty(EmptyArgs),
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
    Empty(empty_bin::Ready),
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
            Self::Empty(_) => empty_bin::NEED.command,
        }
    }

    pub fn check(self) -> Result<Ready> {
        Ok(match self {
            Self::List(args) => Ready::List(List {
                site: Typed::parse("SITE", &args.site)?.site("SITE")?,
                stage: args.stage,
            }),
            Self::Restore(args) => Ready::Restore(args.check()?),
            Self::Empty(args) => Ready::Empty(args.check()?),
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
            Self::Empty(empty) => empty.run(env, options, session, approval).await,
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
        // No total is compared, and none is needed: SharePoint sends the bin
        // at once, thousands of entries with no link to more (Observed, on one
        // site, `docs/api-notes.md` Q15), and whole to an administrator of the
        // site and to an app with full control (Observed). Anybody else gets a
        // reason below, and so exit code 4.
        let user = rest::current_user(transport, &place, &mut env.stderr).await;
        match user.map(|user| user.get("IsSiteAdmin").and_then(Value::as_bool)) {
            Ok(Some(true)) => {}
            Ok(Some(false)) => reasons.push(
                "SharePoint does not treat this sign-in as an administrator of the site, so it \
                 may have left out what other people deleted"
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
        let mut about = vec![("Site", place.address(session.hosts()?))];
        for (stage, label) in [(1, "First stage"), (2, "Second stage")] {
            let held = items.iter().filter(|item| item.stage() == Some(stage));
            let (count, bytes, unsaid) = held.fold((0, 0u64, 0), |(count, bytes, unsaid), item| {
                let size = item.size.unwrap_or(0);
                let unsaid = unsaid + usize::from(item.size.is_none());
                (count + 1, bytes.saturating_add(size), unsaid)
            });
            if count > 0 {
                let mut text = format!("{count} entries, {}", amount(bytes));
                if unsaid > 0 {
                    text.push_str(&format!(", and {unsaid} without a size"));
                }
                about.push((label, text));
            }
        }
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
                about,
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
