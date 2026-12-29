//! `admin version-limit`: how many old versions a library keeps.

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::access::{about_one_list, lists_left_out};
use super::admin::look;
use super::admin_write::{judge, not_read, unlocked};
use super::group_write::{refuse, stand_in};
use super::{deliver, Completeness, Human, Session};
use crate::capability::{Need, SHAREPOINT_ADMIN};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::admin::site_json;
use crate::model::list::List;
use crate::output::OutputOptions;
use crate::path::{Place, Typed};
use crate::routes::WriteRoute;
use crate::safety::{self, Approval, PlanInput, Progress, WritePlan};
use crate::surface::admin::{self, LibraryLimits, TypeLimit, VersionLimits};
use crate::surface::rest;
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

pub const SHOW: Need = need("admin version-limit show", Access::AdminRead);
/// The site itself is asked for its libraries.
pub const SHOW_ALL: Need = Need {
    resources: &[Resource::Admin, Resource::Tenant],
    per_site: true,
    ..need("admin version-limit show --all", Access::AdminRead)
};
pub const SET: Need = need("admin version-limit set", Access::Admin);

#[derive(Debug, Clone, Subcommand)]
pub enum VersionLimitCommand {
    #[command(
        about = "Show how many old versions a library keeps",
        long_about = "\
Show how many old versions of its files a library keeps, or with --all each \
library of the site. Limits of the tenant or the site are for libraries that \
are made later, so a library can have others than 'spo admin site get' shows.

--all needs a sign-in that can open the site, and exits 4 unless SharePoint \
treats it as an administrator of the site, because libraries could be missing. \
It leaves out hidden libraries and those of subsites.",
        after_help = "\
Examples:
  spo admin version-limit show /sites/finance --library Documents
  spo admin version-limit show /sites/finance --all"
    )]
    Show(ShowArgs),
    #[command(
        about = "Change how many old versions a library keeps",
        long_about = "\
Change how many old versions of its files a library keeps. --keep N keeps the \
newest N of each file, and with --expire-after-days D each new version is also \
deleted when it is D days old. --automatic leaves it to Microsoft, which thins \
out versions as they get older.

A LOWER LIMIT DELETES FOR GOOD, but not at once: each time somebody saves a \
file, SharePoint deletes about 20 of its old versions beyond the limit. They go \
to no recycle bin. Files that nobody saves keep theirs; for those there is \
'spo admin version-trim'.

A library can have other limits for some types of files, such as pst. 'show' \
tells them, and this command does not change them. It works on one library that has versioning turned on. The limits of a whole \
site and of the tenant are not changed.",
        after_help = "\
Examples:
  spo admin version-limit set /sites/finance --library Documents --keep 100 --dry-run
  spo admin version-limit set /sites/finance --library Documents --automatic"
    )]
    Set(SetArgs),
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
        help = "The library, by its title"
    )]
    title: String,
}

#[derive(Debug, Clone, Args)]
pub struct ShowArgs {
    #[arg(
        value_name = "SITE",
        help = "Address or path of a site; not of a subsite"
    )]
    site: String,
    #[command(flatten)]
    which: WhichArgs,
}

#[derive(Debug, Clone, Args)]
#[group(id = "which", required = true, multiple = false)]
pub struct WhichArgs {
    #[arg(
        long = "library",
        value_name = "TITLE",
        help = "One library, by its title"
    )]
    title: Option<String>,
    #[arg(long, help = "Every library of the site that is not hidden")]
    all: bool,
}

#[derive(Debug, Clone, Args)]
#[group(id = "limit", required = true, multiple = false, args = ["keep", "automatic"])]
pub struct SetArgs {
    #[command(flatten)]
    on: WhereArgs,
    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u16).range(1..=50000),
        help = "Keep the newest N old versions of each file"
    )]
    keep: Option<u16>,
    #[arg(
        long,
        value_name = "D",
        requires = "keep",
        conflicts_with = "automatic",
        value_parser = clap::value_parser!(u16).range(30..=36500),
        help = "Keep each new version for D days only (default: without an end)"
    )]
    expire_after_days: Option<u16>,
    #[arg(
        long,
        value_name = "N",
        requires = "keep",
        conflicts_with = "automatic",
        value_parser = clap::value_parser!(u16).range(0..=50000),
        help = "Keep drafts of the newest N published versions only, or 0 for all (default: as now)"
    )]
    drafts_of: Option<u16>,
    #[arg(long, help = "Let Microsoft decide by the age of a version")]
    automatic: bool,
}

pub struct On {
    site: Typed,
    library: String,
}

/// What was asked for.
#[derive(Clone, Copy)]
pub enum Wanted {
    Automatic,
    Count {
        keep: u16,
        days: Option<u16>,
        /// As now if it is `None`.
        drafts: Option<u16>,
    },
}

pub enum Ready {
    Show(On),
    ShowAll(Typed),
    Set(On, Wanted),
}

impl WhereArgs {
    fn check(self) -> Result<On> {
        let library = self.title.trim().to_owned();
        if library.is_empty() {
            return Err(SpoError::message("--library is empty"));
        }
        Ok(On {
            site: Typed::parse("SITE", &self.site)?.site("SITE")?,
            library,
        })
    }
}

impl VersionLimitCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Show(args) if args.which.all => SHOW_ALL.command,
            Self::Show(_) => SHOW.command,
            Self::Set(_) => SET.command,
        }
    }

    pub fn check(self) -> Result<Ready> {
        Ok(match self {
            Self::Show(ShowArgs { site, which }) => match which.title {
                Some(title) => Ready::Show(WhereArgs { site, title }.check()?),
                None => Ready::ShowAll(Typed::parse("SITE", &site)?.site("SITE")?),
            },
            Self::Set(args) => {
                let wanted = args.keep.map_or(Wanted::Automatic, |keep| Wanted::Count {
                    keep,
                    days: args.expire_after_days,
                    drafts: args.drafts_of,
                });
                Ready::Set(args.on.check()?, wanted)
            }
        })
    }
}

fn whole_site(session: &Session, site: &Typed) -> Result<Place> {
    let place = super::site::place(session, site)?;
    if !place.path.is_root() && place.path.site_collection().as_ref() != Some(&place.path) {
        return refuse("SITE must be a whole site, not a subsite or something in one");
    }
    Ok(place)
}

fn address(session: &Session, on: &On) -> Result<String> {
    Ok(whole_site(session, &on.site)?.address(session.hosts()?))
}

fn result(address: &str, library: &str, limits: Option<&LibraryLimits>) -> Value {
    json!({
        "site": address,
        "library": library,
        "limits": limits.map(LibraryLimits::to_json),
    })
}

fn fields(
    address: &str,
    library: &str,
    limits: Option<&LibraryLimits>,
) -> Vec<(&'static str, String)> {
    let mut fields = vec![
        ("Site", address.to_owned()),
        ("Library", library.to_owned()),
    ];
    let Some(limits) = limits else {
        fields.push(("Old versions kept", "not known".to_owned()));
        return fields;
    };
    fields.push(("Old versions kept", limits.limits.in_words()));
    for one in &limits.types {
        fields.push(("Other limit", one.in_words()));
    }
    fields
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
            Self::Show(on) => show(env, options, session, &on).await,
            Self::ShowAll(site) => show_all(env, options, session, &site).await,
            Self::Set(on, wanted) => set(env, options, session, approval, &on, wanted).await,
        }
    }
}

async fn show(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    on: &On,
) -> Result<Outcome> {
    let address = address(session, on)?;
    let limits =
        admin::version_limits(&session.transport, &address, &on.library, &mut env.stderr).await?;
    deliver(
        env,
        options,
        result(&address, &on.library, Some(&limits)),
        1,
        &Completeness::default(),
        Human::Fields(fields(&address, &on.library, Some(&limits))),
    )
}

async fn show_all(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    site: &Typed,
) -> Result<Outcome> {
    let place = whole_site(session, site)?;
    let address = place.address(session.hosts()?);
    let transport = &session.transport;
    let listing = rest::lists(transport, &place, false, &mut env.stderr).await?;
    let mut reasons: Vec<String> = listing.stopped.into_iter().collect();
    reasons.extend(lists_left_out(env, session, &place).await);
    let (mut results, mut rows) = (Vec::new(), Vec::new());
    for library in listing.items.iter().map(List::read) {
        if library.base_type.is_none() {
            reasons.push("SharePoint did not say of a list whether it is a library".to_owned());
        }
        if !library.is_library() {
            continue;
        }
        let Some(title) = library.title else {
            reasons.push("a library came without its title".to_owned());
            continue;
        };
        let limits = match admin::version_limits(transport, &address, &title, &mut env.stderr).await
        {
            Ok(limits) => limits,
            Err(error)
                if about_one_list(&error)
                        // The administration refuses the sign-in, not a library.
                        && error.api().is_some_and(|api| api.kind != ErrorKind::AccessDenied) =>
            {
                reasons.push(format!("library \"{title}\" could not be read: {error}"));
                continue;
            }
            Err(error) => return Err(error),
        };
        let types: Vec<String> = limits.types.iter().map(TypeLimit::in_words).collect();
        rows.push(vec![
            title.clone(),
            limits.limits.in_words(),
            types.join("; "),
        ]);
        results.push(result(&address, &title, Some(&limits)));
    }
    let count = results.len();
    deliver(
        env,
        options,
        results.into(),
        count,
        &Completeness {
            reasons,
            note: Some("hidden libraries and those of subsites are not looked at"),
            ..Completeness::default()
        },
        Human::Table {
            about: vec![("Site", address)],
            headers: &["LIBRARY", "OLD VERSIONS KEPT", "SOME TYPES OF FILES"],
            rows,
        },
    )
}

/// The command that brings the old limits back, where there is one.
fn undo(address: &str, library: &str, before: &LibraryLimits) -> String {
    let library = library.replace('\'', "'\\''");
    let options = match before.limits {
        VersionLimits::Automatic => "--automatic".to_owned(),
        VersionLimits::Count {
            keep: Some(keep),
            days,
            drafts,
        } => {
            let mut options = format!("--keep {keep}");
            if let Some(days) = days {
                options.push_str(&format!(" --expire-after-days {days}"));
            }
            // Also 0, because the new limit may have another number.
            if before.has_drafts {
                options.push_str(&format!(" --drafts-of {drafts}"));
            }
            options
        }
        _ => {
            return "The library has no limit now, and SharePoint takes none back: the most is \
                    --keep 50000"
                .to_owned()
        }
    };
    format!(
        "To put the limit back, though not what was deleted: spo admin version-limit set {address} \
         --library '{library}' {options}"
    )
}

async fn set(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    on: &On,
    wanted: Wanted,
) -> Result<Outcome> {
    let address = address(session, on)?;
    let library = on.library.as_str();
    let transport = &session.transport;
    // The folder tells the library from another that takes its title.
    let read = async |env: &mut Env| -> Result<(LibraryLimits, Value)> {
        let (id, site) = look(env, session, &on.site).await?;
        let (shown, _) = site_json(&site);
        unlocked(&shown, "changes no version limits in a locked site")?;
        let limits = admin::version_limits(transport, &address, library, &mut env.stderr).await?;
        let folder = admin::trim(transport, &address, Some(library), &mut env.stderr)
            .await?
            .folder;
        let pinned = json!([id.to_string(), folder, limits.to_json()]);
        Ok((limits, pinned))
    };
    let (before, seen) = read(env).await?;
    let (old_days, old_drafts) = match before.limits {
        VersionLimits::Off => {
            return refuse("versioning is off in that library, so it keeps no old versions")
        }
        VersionLimits::Count { days, drafts, .. } => (days, drafts),
        VersionLimits::Automatic => (None, 0),
    };
    let after = match wanted {
        Wanted::Count { drafts, .. } if drafts.is_some() && !before.has_drafts => {
            return refuse("the library has no drafts, so --drafts-of would change nothing")
        }
        Wanted::Count { keep, days, drafts } => VersionLimits::Count {
            keep: Some(keep),
            days,
            drafts: drafts.unwrap_or(old_drafts),
        },
        Wanted::Automatic => VersionLimits::Automatic,
    };
    if before.limits == after {
        return refuse("the library has these limits already");
    }
    let folder = seen[1].as_str().unwrap_or("[not shown]");
    let mut warnings = vec![
        "if this keeps fewer versions than before, SharePoint deletes the others of a file for \
         good, about 20 each time somebody saves it. They go to no recycle bin"
            .to_owned(),
    ];
    if let (Some(old), VersionLimits::Count { days: None, .. }) = (old_days, after) {
        warnings.push(format!(
            "new versions no longer end after {old} days. To keep that, add --expire-after-days {old}"
        ));
    }
    if after == VersionLimits::Automatic && old_drafts > 0 {
        warnings.push(format!(
            "the library's own limit for drafts, of {old_drafts} published versions, is lost"
        ));
    }
    let mut effects = vec![
        format!("Changes how many old versions of each file \"{library}\" in {address} keeps"),
        format!("That is the library at {folder}"),
        format!("Until now: {}", before.limits.in_words()),
        format!("From now on: {}", after.in_words()),
        "The current version of a file always stays".to_owned(),
    ];
    for one in &before.types {
        effects.push(format!(
            "Some types of files have a limit of their own, which stays: {}",
            one.in_words()
        ));
    }
    effects.push(undo(&address, library, &before));
    let plan = WritePlan::new(
        session,
        PlanInput {
            command: SET.command,
            route: WriteRoute::SetVersionLimits,
            body: after.request(&address, library),
            if_match: None,
            version: Some(stand_in(&seen)),
            content: None,
            effects,
            warnings,
            preflight: vec!["versioning is on in the library".to_owned()],
        },
    )?
    .affects_everyone(&address);
    let again = async |env: &mut Env| {
        if read(env).await?.1 == seen {
            Ok(())
        } else {
            refuse("the library has changed since the plan was made. Run the command again")
        }
    };
    let mut sent = match safety::begin_after(env, options, session, approval, plan, again).await? {
        Progress::Done(outcome) => return Ok(outcome),
        Progress::Sent(sent) => sent,
    };
    if let WriteAnswer::Accepted(told) = &sent.answer {
        if told["IsComplete"] == false || told["HasTimedout"] == true {
            sent.answer =
                WriteAnswer::Unclear("SharePoint said that it had not finished".to_owned());
        }
    }
    let now = read(env).await;
    let check = match &now {
        Err(error) => not_read(&sent.answer, error),
        Ok((_, pinned)) if pinned[0] != seen[0] || pinned[1] != seen[1] => judge(
            &sent.answer,
            &["another library has that title now".to_owned()],
        ),
        Ok((now, _)) if now.limits != after => judge(
            &sent.answer,
            &[format!("the library now keeps {}", now.limits.in_words())],
        ),
        Ok((now, _)) if now.types != before.types => judge(
            &sent.answer,
            &["the limits for some types of files have changed too".to_owned()],
        ),
        Ok(_) => judge(&sent.answer, &[]),
    };
    let limits = now.ok().map(|(limits, _)| limits);
    let fields = fields(&address, library, limits.as_ref());
    let result = result(&address, library, limits.as_ref());
    safety::report(env, options, sent, &check, Some(result), fields)
}
