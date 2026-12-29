//! `admin version-trim`: has SharePoint delete old versions for good, in one
//! site or one library. What it deletes is in no recycle bin.

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::admin::look;
use super::admin_write::{judge, not_read, unlocked, word};
use super::empty_bin::amount;
use super::group_write::{refuse, stand_in};
use super::{deliver, Completeness, Human, Session};
use crate::capability::{Need, SHAREPOINT_ADMIN};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::model::admin::site_json;
use crate::output::OutputOptions;
use crate::path::Typed;
use crate::routes::WriteRoute;
use crate::safety::{self, Approval, PlanInput, Progress, WritePlan};
use crate::surface::admin::{self, Trim, TrimRule, TrimState};
use crate::token::Access;

const fn need(command: &'static str, access: Access) -> Need {
    Need {
        command,
        access,
        resources: &[Resource::Admin],
        graph: &[],
        sharepoint: SHAREPOINT_ADMIN,
        role: Some("SharePoint Administrator"),
        per_site: false,
    }
}

pub const START: Need = need("admin version-trim start", Access::Admin);
pub const STATUS: Need = need("admin version-trim status", Access::AdminRead);
pub const CANCEL: Need = need("admin version-trim cancel", Access::Admin);

#[derive(Debug, Clone, Subcommand)]
pub enum VersionTrimCommand {
    #[command(
        about = "Delete old versions of files for good, in a site or a library",
        long_about = "\
Have SharePoint delete old versions of the files in one site, or with --library \
in one library of it. THIS CANNOT BE UNDONE: the versions go to no recycle bin. \
The current version of a file always stays.

Choose one rule. --keep N keeps the newest N old versions of each file; \
in a library with drafts it counts published versions, and keeps the drafts that \
were made since the last deleted one. \
--older-than-days N deletes versions older than that, and always every version \
from before 2023 as well. SharePoint seems to count from when a newer version \
replaced one; SharePoint takes no less than 30 days. --automatic \
applies Microsoft's automatic limits: it deletes what they have let expire, and \
sets a date for the rest.

Look first: 'spo admin version-report' shows what each rule would delete. \
SharePoint does the work in the background, which can take days on a large \
site. 'spo admin version-trim status' follows it, and 'cancel' stops it.",
        after_help = "\
Examples:
  spo admin version-trim start /sites/finance --library Documents --keep 50 --dry-run
  spo admin version-trim start /sites/finance --older-than-days 365"
    )]
    Start(StartArgs),
    #[command(
        about = "Show how far the deletion of old versions is",
        long_about = "\
Show the last deletion of old versions that was asked for in a site, or with \
--library in one library: its rule, how many versions it has deleted, and how \
much storage that gave back. It exits 4 until everything is done, and also when \
it ended with a failure: the state tells.

A large site can take hours. SharePoint calls it New at first, then \
InProgress. The numbers rise in steps, and can stand still for minutes. 'spo admin site get' can show sooner how much storage the site uses now. \
The number for the whole tenant in 'spo admin storage' can be behind.",
        after_help = "\
Examples:
  spo admin version-trim status /sites/finance --library Documents"
    )]
    Status(WhereArgs),
    #[command(
        about = "Stop the deletion of old versions",
        long_about = "\
Stop a deletion of old versions that is not finished. What was deleted before \
does not come back.",
        after_help = "\
Examples:
  spo admin version-trim cancel /sites/finance --library Documents --yes"
    )]
    Cancel(WhereArgs),
}

#[derive(Debug, Clone, Args)]
pub struct WhereArgs {
    #[arg(
        value_name = "SITE",
        help = "Address or path of a site; not of a subsite"
    )]
    site: String,
    #[arg(
        long = "library",
        value_name = "TITLE",
        help = "One library of the site, by its title, instead of all of them"
    )]
    title: Option<String>,
}

#[derive(Debug, Clone, Args)]
#[group(id = "rule", required = true, multiple = false, args = ["keep", "older_than_days", "automatic"])]
pub struct StartArgs {
    #[command(flatten)]
    on: WhereArgs,
    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u16).range(1..=50000),
        help = "Delete all but the newest N old versions of each file"
    )]
    keep: Option<u16>,
    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u16).range(30..=36500),
        help = "Delete versions older than N days, and all from before 2023"
    )]
    older_than_days: Option<u16>,
    #[arg(
        long,
        help = "Delete what Microsoft's automatic limits have let expire"
    )]
    automatic: bool,
}

pub struct On {
    site: Typed,
    library: Option<String>,
}

pub enum Ready {
    Start(On, TrimRule),
    Status(On),
    Cancel(On),
}

impl WhereArgs {
    fn check(self) -> Result<On> {
        let library = self.title.map(|title| title.trim().to_owned());
        if library.as_ref().is_some_and(String::is_empty) {
            return Err(SpoError::message("--library is empty"));
        }
        Ok(On {
            site: Typed::parse("SITE", &self.site)?.site("SITE")?,
            library,
        })
    }
}

impl VersionTrimCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Start(_) => START.command,
            Self::Status(_) => STATUS.command,
            Self::Cancel(_) => CANCEL.command,
        }
    }

    pub fn check(self) -> Result<Ready> {
        Ok(match self {
            Self::Start(args) => {
                let rule = match (args.keep, args.older_than_days) {
                    (Some(keep), _) => TrimRule::Keep(keep),
                    (None, Some(days)) => TrimRule::OlderThanDays(days),
                    (None, None) => TrimRule::Automatic,
                };
                Ready::Start(args.on.check()?, rule)
            }
            Self::Status(on) => Ready::Status(on.check()?),
            Self::Cancel(on) => Ready::Cancel(on.check()?),
        })
    }
}

/// `4.2 TB (4578000000000 bytes)`.
fn size(bytes: u64) -> String {
    match amount(bytes) {
        short if bytes < 1024 => short,
        short => format!("{short} ({bytes} bytes)"),
    }
}

/// The site, and what the deletion is about: its address, or a library.
struct Scope {
    address: String,
    library: Option<String>,
}

impl Scope {
    fn new(session: &Session, on: &On) -> Result<Self> {
        let place = super::site::place(session, &on.site)?;
        if !place.path.is_root() && place.path.site_collection().as_ref() != Some(&place.path) {
            return refuse("SITE must be a whole site, not a subsite or something in one");
        }
        Ok(Self {
            address: place.address(session.hosts()?),
            library: on.library.clone(),
        })
    }

    fn name(&self) -> String {
        match &self.library {
            Some(library) => format!("the library \"{library}\" in {}", self.address),
            None => format!("all libraries of {}", self.address),
        }
    }

    /// The rest of a command about the same.
    fn typed(&self) -> String {
        match &self.library {
            Some(library) => format!(
                "{} --library '{}'",
                self.address,
                library.replace('\'', "'\\''")
            ),
            None => self.address.clone(),
        }
    }

    async fn state(&self, env: &mut Env, session: &Session) -> Result<TrimState> {
        let library = self.library.as_deref();
        admin::trim(&session.transport, &self.address, library, &mut env.stderr).await
    }

    /// The last deletion, if this is still the same library.
    async fn last_of(
        &self,
        env: &mut Env,
        session: &Session,
        folder: &Option<String>,
    ) -> Result<Option<Trim>> {
        let state = self.state(env, session).await?;
        if state.folder != *folder {
            return refuse("another library has that title now, so this tells nothing about it");
        }
        Ok(state.last)
    }

    fn to_json(&self, trim: Option<&Trim>) -> Value {
        json!({
            "site": self.address,
            "library": self.library,
            "job": trim.map(Trim::to_json),
        })
    }

    fn fields(&self, trim: Option<&Trim>) -> Vec<(&'static str, String)> {
        let mut fields = vec![("Site", self.address.clone())];
        if let Some(library) = &self.library {
            fields.push(("Library", library.clone()));
        }
        let Some(trim) = trim else {
            fields.push(("State", "none".to_owned()));
            return fields;
        };
        let shown = trim.to_json();
        fields.push(("State", trim.status.clone()));
        fields.push(("Rule", trim.rule_in_words()));
        for (label, key) in [
            ("Asked for", "requestedAt"),
            ("Finished", "completedAt"),
            ("Files looked at", "filesProcessed"),
            ("Versions deleted", "versionsDeleted"),
            ("Versions failed", "versionsFailed"),
            ("Storage given back", "bytesReleased"),
        ] {
            if !shown[key].is_null() {
                let text = match shown[key].as_u64() {
                    Some(bytes) if key == "bytesReleased" => size(bytes),
                    _ => word(&shown[key]),
                };
                fields.push((label, text));
            }
        }
        fields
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
            Self::Start(on, rule) => start(env, options, session, approval, &on, rule).await,
            Self::Status(on) => status(env, options, session, &on).await,
            Self::Cancel(on) => cancel(env, options, session, approval, &on).await,
        }
    }
}

async fn status(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    on: &On,
) -> Result<Outcome> {
    let scope = Scope::new(session, on)?;
    let Some(trim) = scope.state(env, session).await?.last else {
        return Err(SpoError::message(format!(
            "SharePoint knows no deletion of old versions for {}. One for the whole site and one \
             for a library are asked for separately",
            scope.name()
        )));
    };
    let mut reasons = Vec::new();
    if trim.is_running() {
        reasons.push("SharePoint is not finished with it".to_owned());
    }
    reasons.extend(trim.trouble());
    deliver(
        env,
        options,
        scope.to_json(Some(&trim)),
        1,
        &Completeness {
            reasons,
            ..Completeness::default()
        },
        Human::Fields(scope.fields(Some(&trim))),
    )
}

async fn start(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    on: &On,
    rule: TrimRule,
) -> Result<Outcome> {
    let scope = Scope::new(session, on)?;
    let (id, site) = look(env, session, &on.site).await?;
    let (shown, _) = site_json(&site);
    unlocked(&shown, "deletes no versions in a locked site")?;
    let free = |state: &TrimState| -> Result<()> {
        if state.last.as_ref().is_some_and(Trim::is_running) {
            return refuse(&format!(
                "SharePoint is still deleting old versions in {}. See 'spo admin version-trim \
                 status {}'",
                scope.name(),
                scope.typed()
            ));
        }
        Ok(())
    };
    let before = scope.state(env, session).await?;
    free(&before)?;
    let last = before.last.as_ref().map(|trim| trim.id.clone());
    // What a person weighs before they approve it, and which library it is.
    let pinned = |id: &dyn std::fmt::Display, site: &Value, state: &TrimState| {
        json!([
            id.to_string(),
            site["LockState"],
            site["HasHolds"],
            state.folder,
            state.last.as_ref().map(|trim| &trim.id),
        ])
    };
    let seen = pinned(&id, &site, &before);
    let mut warnings =
        vec!["the versions go to no recycle bin. Nobody can bring them back".to_owned()];
    if site["HasHolds"] == true {
        warnings.push(
            "something holds the content of the site, such as a retention policy. SharePoint \
             should then keep what it holds"
                .to_owned(),
        );
    }
    let extent = format!(
        "How many go is not known before: 'spo admin version-report' can estimate it. SharePoint last \
         counted {} old versions in the whole site, {} together. That count can be old, and \
         more can go",
        word(&shown["versionCount"]),
        shown["versionsBytes"]
            .as_u64()
            .map_or_else(|| "[size not known]".to_owned(), size),
    );
    let mut effects = vec![
        format!("DELETES old versions for good in {}", scope.name()),
        match &before.folder {
            Some(folder) => format!("That is the library at {folder}"),
            None => "That is every library, in the subsites too".to_owned(),
        },
        match rule {
            TrimRule::Keep(keep) => {
                format!(
                    "Of each file, all but the current version and the newest {keep} old ones. Where \
                     a library has drafts, that counts published versions, and the drafts made since \
                     the last deleted one stay"
                )
            }
            TrimRule::OlderThanDays(days) => format!(
                "Versions older than {days} days, it seems counted from when a newer one \
                 replaced them, and every old version from before 2023. The current version of a file stays"
            ),
            TrimRule::Automatic => "What Microsoft's automatic limits have let expire. The other \
                                    old versions get a date on which they expire"
                .to_owned(),
        },
        extent,
        "SharePoint works on it in the background, for minutes or for days".to_owned(),
    ];
    effects.push(format!(
        "To stop it before it is finished: spo admin version-trim cancel {}",
        scope.typed()
    ));
    let library = scope.library.is_some();
    let plan = WritePlan::new(
        session,
        PlanInput {
            command: START.command,
            route: WriteRoute::StartTrim { library },
            body: rule.request(&scope.address, scope.library.as_deref()),
            if_match: None,
            version: Some(stand_in(&seen)),
            content: None,
            effects,
            warnings,
            preflight: vec!["no other deletion of old versions is running there".to_owned()],
        },
    )?
    .affects_everyone(&scope.address);
    let again = async |env: &mut Env| {
        let (now, site) = look(env, session, &on.site).await?;
        let state = scope.state(env, session).await?;
        free(&state)?;
        if pinned(&now, &site, &state) == seen {
            Ok(())
        } else {
            refuse("the site has changed since the plan was made. Run the command again")
        }
    };
    let sent = match safety::begin_after(env, options, session, approval, plan, again).await? {
        Progress::Done(outcome) => return Ok(outcome),
        Progress::Sent(sent) => sent,
    };
    let after = scope.last_of(env, session, &before.folder).await;
    let check = match &after {
        Err(error) => not_read(&sent.answer, error),
        Ok(Some(trim)) if Some(&trim.id) != last.as_ref() && trim.rule == Some(rule) => judge(
            &sent.answer,
            &trim.trouble().into_iter().collect::<Vec<_>>(),
        ),
        Ok(Some(trim)) if Some(&trim.id) != last.as_ref() => judge(
            &sent.answer,
            &[format!(
                "SharePoint has another rule: {}",
                trim.rule_in_words()
            )],
        ),
        Ok(_) => judge(
            &sent.answer,
            &["SharePoint knows no new deletion there".to_owned()],
        ),
    };
    let after = after.ok().flatten();
    let mut fields = scope.fields(after.as_ref());
    fields.push((
        "Follow it",
        format!("spo admin version-trim status {}", scope.typed()),
    ));
    let result = scope.to_json(after.as_ref());
    safety::report(env, options, sent, &check, Some(result), fields)
}

async fn cancel(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    on: &On,
) -> Result<Outcome> {
    let scope = Scope::new(session, on)?;
    let running = |state: TrimState| -> Result<Trim> {
        match state.last.filter(Trim::is_running) {
            Some(trim) => Ok(trim),
            None => refuse(&format!(
                "no deletion of old versions is running for {}",
                scope.name()
            )),
        }
    };
    let state = scope.state(env, session).await?;
    let folder = state.folder.clone();
    let trim = running(state)?;
    let library = scope.library.is_some();
    let plan = WritePlan::new(
        session,
        PlanInput {
            command: CANCEL.command,
            route: WriteRoute::CancelTrim { library },
            body: admin::trim_scope(&scope.address, scope.library.as_deref()),
            if_match: None,
            version: Some(stand_in(&json!([folder, trim.id]))),
            content: None,
            effects: vec![
                format!("Stops the deletion of old versions in {}", scope.name()),
                format!("Its rule was: {}", trim.rule_in_words()),
                "What it has deleted until now does not come back".to_owned(),
            ],
            warnings: Vec::new(),
            preflight: vec!["a deletion is running there".to_owned()],
        },
    )?;
    let again = async |env: &mut Env| {
        let state = scope.state(env, session).await?;
        let same = state.folder == folder;
        if running(state)?.id == trim.id && same {
            Ok(())
        } else {
            refuse("another deletion has begun since the plan was made. Run the command again")
        }
    };
    let sent = match safety::begin_after(env, options, session, approval, plan, again).await? {
        Progress::Done(outcome) => return Ok(outcome),
        Progress::Sent(sent) => sent,
    };
    let after = scope.last_of(env, session, &folder).await;
    let check = match &after {
        Err(error) => not_read(&sent.answer, error),
        Ok(None) => judge(&sent.answer, &[]),
        Ok(Some(now)) if now.id == trim.id && now.is_cancelled() => judge(&sent.answer, &[]),
        Ok(Some(now)) if now.is_running() => {
            judge(&sent.answer, &["a deletion is still running".to_owned()])
        }
        Ok(Some(now)) => judge(
            &sent.answer,
            &[format!(
                "SharePoint had ended it already, as {}",
                now.status
            )],
        ),
    };
    let after = after.ok().flatten();
    let fields = scope.fields(after.as_ref());
    let result = scope.to_json(after.as_ref());
    safety::report(env, options, sent, &check, Some(result), fields)
}
