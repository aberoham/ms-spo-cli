//! `admin`: everything that needs a tenant role, kept under one word so
//! that the role is visible in the command.

use std::collections::HashSet;

use clap::{Args, Subcommand, ValueEnum};
use serde_json::{json, Value};

use super::admin_write::{
    self, OneSite, SettingsSetArgs, SiteAdminCommand, SiteCreateArgs, SiteSetArgs,
};
use super::app_grant::{self, AppGrantCommand};
use super::site_set_listed::{self, SetListedArgs};
use super::version_limit::{self, VersionLimitCommand};
use super::version_report::{self, VersionReportCommand};
use super::version_trim::{self, VersionTrimCommand};
use super::{cell, deliver, yes_no, Completeness, Human, Session};
use crate::capability::{Need, GRAPH_SETTINGS, GRAPH_SITES, SHAREPOINT_ADMIN};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::model::admin::{deleted_site, listed_site, site_json, site_use, storage, Administrator};
use crate::model::wire::{graph_site, text};
use crate::output::OutputOptions;
use crate::path::{Place, Typed};
use crate::safety::Approval;
use crate::surface::{admin, graph};
use crate::token::Access;

/// With `--all` the settings come from another host, so it has a need of its
/// own.
const ALL_SETTINGS: &str = "admin settings get --all";

/// The options for which only the administration has an answer, for an app
/// too. Without them an app asks Graph.
const SITES_WITH_USAGE: &str = "admin site list --usage";

/// What reading through the administration needs.
const fn need(command: &'static str) -> Need {
    Need {
        command,
        access: Access::AdminRead,
        resources: &[Resource::Admin],
        graph: &[],
        sharepoint: SHAREPOINT_ADMIN,
        role: Some("SharePoint Administrator or Global Reader"),
        per_site: false,
    }
}

/// An app asks Graph for the sites, and not the administration.
pub const LIST_FOR_APP: Need = Need {
    command: "admin site list",
    access: Access::Read,
    resources: &[Resource::Graph],
    graph: GRAPH_SITES,
    sharepoint: &[],
    role: None,
    per_site: false,
};

pub const NEEDS: &[Need] = &[
    Need {
        command: "admin settings get",
        access: Access::AdminRead,
        resources: &[Resource::Graph],
        graph: GRAPH_SETTINGS,
        sharepoint: &[],
        role: Some("SharePoint Administrator or Global Reader"),
        per_site: false,
    },
    need(ALL_SETTINGS),
    need("admin storage"),
    need("admin site get"),
    need("admin site admins"),
    need("admin site list"),
    need(SITES_WITH_USAGE),
    need("admin deleted-site list"),
    admin_write::ADMIN_ADD,
    admin_write::ADMIN_REMOVE,
    admin_write::ADMIN_REMOVE_GONE,
    admin_write::SITE_SET,
    site_set_listed::NEED,
    admin_write::SITE_CREATE,
    admin_write::SITE_DELETE,
    admin_write::SITE_RESTORE,
    admin_write::SETTINGS_SET,
    app_grant::LIST,
    app_grant::ADD,
    app_grant::REMOVE,
    version_report::START,
    version_report::STATUS,
    version_trim::START,
    version_trim::STATUS,
    version_trim::CANCEL,
    version_limit::SHOW,
    version_limit::SHOW_ALL,
    version_limit::SET,
];

#[derive(Debug, Clone, Subcommand)]
pub enum AdminCommand {
    #[command(about = "Read and change the tenant's SharePoint and OneDrive settings")]
    Settings {
        #[command(subcommand)]
        command: SettingsCommand,
    },
    #[command(
        about = "Show how much storage the tenant uses, and how much of it is old versions",
        long_about = "\
Show how much of its storage the tenant uses, how much of that is old versions \
of files, and what is kept only for a retention policy or a hold. \
'spo admin site list --sort versions' shows which sites have the old versions.

It uses the SharePoint admin center's own interface, which Microsoft does not \
document.",
        after_help = "\
Examples:
  spo admin storage
  spo admin storage --json"
    )]
    Storage,
    #[command(about = "Look at, make, change and delete sites as an administrator of the tenant")]
    Site {
        #[command(subcommand)]
        command: AdminSiteCommand,
    },
    #[command(
        about = "Look at deleted sites, and restore them, as an administrator of the tenant"
    )]
    DeletedSite {
        #[command(subcommand)]
        command: DeletedSiteCommand,
    },
    #[command(about = "Say which apps with the permission Sites.Selected may use a site")]
    AppGrant {
        #[command(subcommand)]
        command: AppGrantCommand,
    },
    #[command(about = "Have SharePoint list the old versions of the files in a site")]
    VersionReport {
        #[command(subcommand)]
        command: VersionReportCommand,
    },
    #[command(about = "Delete old versions of the files in a site or a library, for good")]
    VersionTrim {
        #[command(subcommand)]
        command: VersionTrimCommand,
    },
    #[command(about = "Show or change how many old versions a library keeps")]
    VersionLimit {
        #[command(subcommand)]
        command: VersionLimitCommand,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum DeletedSiteCommand {
    #[command(
        about = "List the deleted sites that can still be restored",
        long_about = "\
List the deleted sites of the tenant that can still be restored, and for how \
many days. SharePoint sends no title and no owner for them.

It reads every page of the list. If a page after the first fails, or SharePoint does not say \
that the list has ended, the command exits 4. It uses the \
SharePoint admin center's own interface, which Microsoft does not document.",
        after_help = "\
Examples:
  spo admin deleted-site list
  spo admin deleted-site list --json"
    )]
    List,
    #[command(
        about = "Bring a deleted site back",
        long_about = "\
Bring a deleted site back to its old address, with everything in it. \
SharePoint keeps deleted sites for 93 days. No other site may have the address.

A Microsoft 365 group is a separate thing and is not brought back with its \
site. If the site had one, the command shows the id of the group, which is \
restored in Microsoft Entra, within 30 days.",
        after_help = "\
Examples:
  spo admin deleted-site restore /sites/finance --dry-run
  spo admin deleted-site restore /sites/finance --yes"
    )]
    Restore(OneSite),
}

#[derive(Debug, Clone, Args)]
pub struct AdminSites {
    #[arg(
        long,
        value_name = "TEMPLATE",
        help = "Only sites with this template, such as GROUP#0 or SITEPAGEPUBLISHING#0"
    )]
    template: Option<String>,
    #[arg(
        long,
        help = "Ask for OneDrive sites too; a template of OneDrive sites needs this. For a person, if the answer lacks an ordinary site, OneDrive sites are probably missing too, and the command exits 4"
    )]
    with_onedrive: bool,
    #[arg(
        long,
        value_enum,
        value_name = "BY",
        help = "Put the sites that use the most storage first, those with the most in old versions, those with the most files, or those that were last used the longest ago"
    )]
    sort: Option<SiteOrder>,
    #[arg(
        long,
        help = "Add when each site was last used, how many files it has, and who owns it, from the admin center's own list"
    )]
    usage: bool,
    #[arg(
        long,
        value_name = "DAYS",
        value_parser = clap::value_parser!(u16).range(1..),
        help = "Only sites without any known activity in that many days, with --usage"
    )]
    inactive_days: Option<u16>,
}

impl AdminSites {
    /// Whether Graph's list for an app cannot answer it.
    fn of_administration(&self) -> bool {
        self.template.is_some() || self.sort.is_some() || self.needs_usage()
    }

    /// Whether the admin center's own list has to be asked as well.
    fn needs_usage(&self) -> bool {
        self.usage
            || self.inactive_days.is_some()
            || matches!(self.sort, Some(SiteOrder::Activity | SiteOrder::Files))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum SiteOrder {
    Storage,
    Versions,
    Activity,
    Files,
}

#[derive(Debug, Clone, Args)]
pub struct AdminSite {
    #[arg(
        value_name = "SITE",
        help = "Address or path of a site; not of a subsite"
    )]
    site: String,
}

#[derive(Debug, Clone, Subcommand)]
pub enum AdminSiteCommand {
    #[command(
        about = "Show a site's owner, storage, sharing, lock, label and group",
        long_about = "\
Show what the tenant administration keeps about a site: its owner, storage, \
sharing with people outside, lock, sensitivity label, group and hub. It asks \
the administration and not the site, so it should need no permission on the \
site itself.

It uses the SharePoint admin center's own interface, which Microsoft does not \
document. A field that is empty was not sent or has no value; one that came in \
a form this tool does not know is named, and the command exits 4.",
        after_help = "\
Examples:
  spo admin site get /sites/finance
  spo admin site get https://contoso.sharepoint.com/sites/finance --json"
    )]
    Get(AdminSite),
    #[command(
        about = "Show a site's administrators, as an administrator of the tenant",
        long_about = "\
Show the administrators of a site. It asks the administration and not the \
site, so it should need no permission on the site itself. 'spo site admins' \
asks the site, which can hide them.

An administrator can be a group; the people in it are not shown. It uses the \
SharePoint admin center's own interface, which Microsoft does not document.",
        after_help = "\
Examples:
  spo admin site admins /sites/finance
  spo admin site admins /sites/finance --json"
    )]
    Admins(AdminSite),
    #[command(
        about = "List the sites of the tenant",
        long_about = "\
List the sites of the tenant with their owner, storage, the size of old \
versions of files, sharing and lock. The two sizes are counted apart, and the \
versions can be more than what is used. It \
asks the administration, so it also shows sites that the signed-in account \
cannot open. 'spo admin site get' has more about one site.

An app that signs in as itself gets the sites from Microsoft Graph instead: \
their titles, addresses and ids, and whether each is a OneDrive. With \
--template, --sort, --usage or --inactive-days it asks the administration as \
well, and needs full control of all sites for that.

From the administration it reads every page of the list, which takes some seconds for \
each. If a page after the first fails, or SharePoint does not say that the list has ended, the \
sites that came are shown and the command exits 4. Graph does not tell an app \
whether its list is whole, so 'complete' is null in the JSON then.

With --usage it also asks the admin center's own list when each site was last \
used, how many files it has and who owns it. That list can lack a new site for \
an hour or more, and some system sites. What is not known is left empty. So \
--inactive-days also shows sites of which no activity is known, unless they \
were made since.

The list has no owner for the site of a Microsoft 365 group: those are the \
owners of the group. The administration's list comes from the SharePoint admin center's own interface, which \
Microsoft does not document.",
        after_help = "\
Examples:
  spo admin site list
  spo admin site list --sort storage
  spo admin site list --sort versions
  spo admin site list --inactive-days 365 --sort storage
  spo admin site list --template GROUP#0 --json
  spo admin site list --with-onedrive"
    )]
    List(AdminSites),
    #[command(about = "Add or remove an administrator of a site")]
    Admin {
        #[command(subcommand)]
        command: SiteAdminCommand,
    },
    #[command(
        about = "Change a site's sharing, sharing links, lock or storage limit",
        long_about = "\
Change who outside the organisation can be given access to a site, close it \
to changes or to everybody, or limit its storage. Only what you name is \
changed, and the plan has the command that gives the old values back.

Four options are about sharing links. --default-link-type, \
--default-link-permission and --default-link-existing-access choose what \
people are offered first when they share; 'none' follows the tenant. They can \
still choose another kind of link. --company-wide-links says whether the \
site forbids links for everybody in the organisation. The plan shows each \
as the number that SharePoint has, with Microsoft's name for it. SharePoint has newer \
settings beside the first two, which this command does not change, and the \
plan shows them. If SharePoint still shows \
the old value afterwards, or none, the command exits 4 and says so.

It is felt by everybody who uses the site. So you type the address of the \
site to approve it, and --yes works only together with --expect-digest and \
the digest of the plan.

A site cannot share more than the tenant allows. SharePoint takes no notice \
of a storage limit while the tenant manages storage by itself; the command \
then exits 4.",
        after_help = "\
Examples:
  spo admin site set /sites/finance --sharing nobody --dry-run
  spo admin site set /sites/finance --lock read-only
  spo admin site set /sites/finance --lock none
  spo admin site set /sites/finance --default-link-type people --default-link-permission view
  spo admin site set /sites/finance --company-wide-links disabled --dry-run"
    )]
    Set(SiteSetArgs),
    #[command(
        about = "Allow or forbid links for everybody in the organisation, on a list of sites",
        long_about = "\
Change one setting of up to 200 sites under one plan: whether they forbid \
sharing links for everybody in the organisation. It does for a list what \
'spo admin site set --company-wide-links' does for one site.

The file has the address or path of a site on each line; a line that begins \
with # is left out. It can also be the output of 'spo admin site list --json'.

The plan names every site with the value that it has, and what this means for \
links that exist. Sites that are so already are left out. If the file names a \
site that cannot be changed, nothing is sent. Every site is read again before \
the first request and after the last. There is one request for each site, and \
it stops at the first that SharePoint does not clearly accept: the report \
says which sites were changed.

To undo it, run it with --json and keep what it prints. Give it that file \
with the other value, and it changes back the sites that the first run \
changed, or may have changed if an answer was not clear, and no others. Links that people had may not work again. A site \
that had 0 (Unknown) gets 2 (NotDisabled), because 0 cannot be set.

You type 'disable' or 'enable' and the number of sites to approve it, such as \
'disable 12', and --yes works only together with --expect-digest and the \
digest of the plan.",
        after_help = "\
Examples:
  spo admin site set-listed sites.txt --company-wide-links disabled --dry-run
  spo admin site set-listed sites.txt --company-wide-links disabled --yes --expect-digest <DIGEST> --json > done.json
  spo admin site set-listed done.json --company-wide-links enabled --dry-run"
    )]
    SetListed(SetListedArgs),
    #[command(
        about = "Make a new site",
        long_about = "\
Make a communication site, or a team site without a Microsoft 365 group. The \
command waits for about two minutes until the site is there, or longer if \
SharePoint asks for a wait.

It stops if a site or a deleted site has the address already. Sites with a \
group are made by making the group, in Microsoft Teams or Microsoft Entra.",
        after_help = "\
Examples:
  spo admin site create /sites/finance --title Finance --dry-run
  spo admin site create /sites/finance --title Finance --template team --owner sam@contoso.example --yes"
    )]
    Create(SiteCreateArgs),
    #[command(
        about = "Delete a site and everything in it",
        long_about = "\
Delete a site, with its files, lists and subsites. SharePoint keeps it for 93 \
days, and 'spo admin deleted-site restore' brings it back.

You type the address of the site to approve it, and --yes works only together \
with --expect-digest and the digest of the plan. The root site, OneDrive \
sites, hubs, and sites that belong to a Microsoft 365 group or a team are \
refused.",
        after_help = "\
Examples:
  spo admin site delete /sites/finance --dry-run
  spo admin site delete /sites/finance"
    )]
    Delete(OneSite),
}

/// A command whose arguments have been read, before any sign-in.
pub enum Ready {
    Settings(SettingsArgs),
    Storage,
    Site(Typed),
    Admins(Typed),
    Sites(AdminSites),
    DeletedSites,
    Write(admin_write::Ready),
    SetListed(site_set_listed::Listed),
    AppGrant(app_grant::Ready),
    VersionReport(version_report::Ready),
    VersionTrim(version_trim::Ready),
    VersionLimit(version_limit::Ready),
}

#[derive(Debug, Clone, Subcommand)]
pub enum SettingsCommand {
    #[command(
        about = "Show the tenant's SharePoint and OneDrive settings",
        long_about = "\
Show the tenant-wide SharePoint and OneDrive settings that Microsoft Graph \
offers: sharing, site creation, storage limits, sync and retention.

With --all, show the settings that the SharePoint admin center's own interface \
sends instead, which are many more. SharePoint does not say whether they are all. \
Microsoft does not document that interface. Names and values are \
shown as SharePoint sends them, and they differ from Graph's: many choices are \
numbers there.",
        after_help = "\
Examples:
  spo admin settings get
  spo admin settings get --json --results-only
  spo admin settings get --all"
    )]
    Get(SettingsArgs),
    #[command(
        about = "Change settings of the whole tenant",
        long_about = "\
Change one or more of the settings that 'spo admin settings get' shows \
without --all. Only what you name is changed, and the plan has the command \
that gives the old values back. A list takes its values with commas between \
them, and replaces the old list.

It is felt by the whole tenant. So you type the names of the settings to \
approve it, and --yes works only together with --expect-digest and the digest \
of the plan.

The app needs Graph's SharePointTenantSettings.ReadWrite.All. The set-up \
script adds it only with ACCESS=admin TENANT_SETTINGS=write.",
        after_help = "\
Examples:
  spo admin settings set --setting isLoopEnabled=false --dry-run
  spo admin settings set --setting sharingDomainRestrictionMode=allowList \\
      --setting sharingAllowedDomainList=contoso.example,fabrikam.example"
    )]
    Set(SettingsSetArgs),
}

#[derive(Debug, Clone, Args)]
pub struct SettingsArgs {
    #[arg(
        long,
        help = "Show the settings that the SharePoint admin center's own interface sends, and not Graph's few"
    )]
    all: bool,
}

impl AdminCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Settings {
                command: SettingsCommand::Get(which),
            } => {
                if which.all {
                    ALL_SETTINGS
                } else {
                    "admin settings get"
                }
            }
            Self::Settings {
                command: SettingsCommand::Set(_),
            } => admin_write::SETTINGS_SET.command,
            Self::Storage => "admin storage",
            Self::Site { command } => match command {
                AdminSiteCommand::Get(_) => "admin site get",
                AdminSiteCommand::Admins(_) => "admin site admins",
                AdminSiteCommand::List(which) if which.of_administration() => SITES_WITH_USAGE,
                AdminSiteCommand::List(_) => "admin site list",
                AdminSiteCommand::Admin { command } => command.name(),
                AdminSiteCommand::Set(_) => admin_write::SITE_SET.command,
                AdminSiteCommand::SetListed(_) => site_set_listed::NEED.command,
                AdminSiteCommand::Create(_) => admin_write::SITE_CREATE.command,
                AdminSiteCommand::Delete(_) => admin_write::SITE_DELETE.command,
            },
            Self::DeletedSite { command } => match command {
                DeletedSiteCommand::List => "admin deleted-site list",
                DeletedSiteCommand::Restore(_) => admin_write::SITE_RESTORE.command,
            },
            Self::AppGrant { command } => command.name(),
            Self::VersionReport { command } => command.name(),
            Self::VersionTrim { command } => command.name(),
            Self::VersionLimit { command } => command.name(),
        }
    }

    pub fn check(self) -> Result<Ready> {
        let site = |one: AdminSite| Typed::parse("SITE", &one.site)?.site("SITE");
        Ok(match self {
            Self::Settings {
                command: SettingsCommand::Get(which),
            } => Ready::Settings(which),
            Self::Settings {
                command: SettingsCommand::Set(args),
            } => Ready::Write(args.check()?),
            Self::Storage => Ready::Storage,
            Self::Site { command } => match command {
                AdminSiteCommand::Get(one) => Ready::Site(site(one)?),
                AdminSiteCommand::Admins(one) => Ready::Admins(site(one)?),
                AdminSiteCommand::List(mut which) => {
                    if let Some(template) = &mut which.template {
                        *template = template.trim().to_owned();
                        if template.is_empty() {
                            return Err(SpoError::message("--template is empty"));
                        }
                    }
                    Ready::Sites(which)
                }
                AdminSiteCommand::Admin { command } => Ready::Write(command.check()?),
                AdminSiteCommand::Set(args) => Ready::Write(args.check()?),
                AdminSiteCommand::SetListed(args) => Ready::SetListed(args.check()?),
                AdminSiteCommand::Create(args) => Ready::Write(args.check()?),
                AdminSiteCommand::Delete(one) => Ready::Write(one.to_delete()?),
            },
            Self::DeletedSite { command } => match command {
                DeletedSiteCommand::List => Ready::DeletedSites,
                DeletedSiteCommand::Restore(one) => Ready::Write(one.to_restore()?),
            },
            Self::AppGrant { command } => Ready::AppGrant(command.check()?),
            Self::VersionReport { command } => Ready::VersionReport(command.check()?),
            Self::VersionTrim { command } => Ready::VersionTrim(command.check()?),
            Self::VersionLimit { command } => Ready::VersionLimit(command.check()?),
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
            Self::Write(ready) => ready.run(env, options, session, approval).await,
            Self::SetListed(listed) => listed.run(env, options, session, approval).await,
            Self::AppGrant(ready) => ready.run(env, options, session, approval).await,
            Self::VersionReport(ready) => ready.run(env, options, session, approval).await,
            Self::VersionTrim(ready) => ready.run(env, options, session, approval).await,
            Self::VersionLimit(ready) => ready.run(env, options, session, approval).await,
            Self::Settings(which) => settings_get(env, options, session, &which).await,
            Self::Storage => tenant_storage(env, options, session).await,
            Self::Site(typed) => site_get(env, options, session, &typed).await,
            Self::Admins(typed) => site_admins(env, options, session, &typed).await,
            Self::Sites(which) => site_list(env, options, session, &which).await,
            Self::DeletedSites => deleted_sites(env, options, session).await,
        }
    }
}

/// What the administration keeps about the site that was typed, and nothing
/// about another one.
pub(super) async fn look(
    env: &mut Env,
    session: &Session,
    typed: &Typed,
) -> Result<(uuid::Uuid, Value)> {
    let place = super::site::place(session, typed)?;
    let hosts = session.hosts()?;
    let address = place.address(hosts);
    let (id, site) = admin::site(&session.transport, &address, &mut env.stderr).await?;
    let reached = text(&site, &["Url"]).and_then(|url| Place::from_address(&url, hosts));
    let same = reached.is_some_and(|reached| {
        reached.resource == place.resource
            && reached.path.below(&place.path).is_some()
            && place.path.below(&reached.path).is_some()
    });
    if !same {
        return Err(SpoError::message(format!(
            "SharePoint answered about another site than {address}, so nothing is shown; give the \
             address of the site itself, not of a subsite"
        )));
    }
    Ok((id, site))
}

/// What a new library of the site gets. Libraries that are there keep their
/// own limits (Docs).
fn version_limits(limits: &Value) -> String {
    let number = |key: &str| limits[key].as_i64().filter(|number| *number > 0);
    if limits["fromTenant"] == true {
        return NEW_ONLY.replace("{}", "those of the tenant");
    }
    if limits["automatic"] == true {
        return NEW_ONLY.replace("{}", "automatic");
    }
    let most = number("majorVersions").map(|number| format!("{number} major versions"));
    let days = number("expireAfterDays").map(|days| format!("{days} days"));
    let limits = most.into_iter().chain(days).collect::<Vec<_>>().join(", ");
    if limits.is_empty() {
        return limits;
    }
    NEW_ONLY.replace("{}", &limits)
}

/// A library keeps what it had when it was made, whatever the site and the
/// tenant say now (Docs; Observed for the tenant).
const NEW_ONLY: &str =
    "{}, for new libraries. For those that exist: spo admin version-limit show SITE --all";

fn nearest_megabyte(bytes: i64) -> i64 {
    bytes.saturating_add(1 << 19) >> 20
}

/// `1058816 MB (1.0 TB)`.
fn size(megabytes: i64) -> String {
    let larger = |by: f64, unit: &str| {
        let number = megabytes as f64 / by;
        format!("{megabytes} MB ({number:.1} {unit})")
    };
    match megabytes {
        ..1024 => format!("{megabytes} MB"),
        1024..1_048_576 => larger(1024.0, "GB"),
        _ => larger(1_048_576.0, "TB"),
    }
}

const REGIONS_UNTOLD: &str = "SharePoint did not say how many regions the tenant has, so whether \
these numbers are those of all of them is not known";

/// The tenant's storage. The limit is the tenant's, and the rest is told for
/// each region.
async fn tenant_storage(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
) -> Result<Outcome> {
    let (sent, short, counted) = admin::storage(&session.transport, &mut env.stderr).await?;
    // One region was seen, in one entry. That a tenant with several has an
    // entry for each is an Assumption (`docs/api-notes.md`).
    let unknown = (!counted && short.is_none()).then_some(REGIONS_UNTOLD);
    let mut reasons: Vec<String> = short.into_iter().collect();
    // 0 is the only kind that has been seen.
    let other = sent.iter().filter(|region| region["QuotaType"] != 0);
    let other = other.count();
    if other > 0 {
        reasons.push(format!(
            "{other} entries are of a kind this tool does not know, and are left out"
        ));
    }
    let mut regions = Vec::new();
    for region in sent.iter().filter(|region| region["QuotaType"] == 0) {
        let (region, odd) = storage(region);
        if !odd.is_empty() {
            reasons.push(format!(
                "these properties came in a form this tool does not know: {}",
                odd.join(", ")
            ));
        }
        regions.push(region);
    }
    // A number that a region lacks is not passed off as nothing.
    let mut total = |key: &str| -> Option<i64> {
        let known: Vec<i64> = regions.iter().filter_map(|one| one[key].as_i64()).collect();
        if known.len() < regions.len() || known.is_empty() {
            reasons.push(format!("SharePoint did not say {key} for every region"));
            return None;
        }
        Some(known.iter().fold(0, |sum, one| sum.saturating_add(*one)))
    };
    let used = total("usedMegabytes");
    let versions = total("versionsMegabytes");
    let held = total("preservationHoldMegabytes");
    let held_onedrive = total("onedrivePreservationHoldMegabytes");
    let archived = total("archivedMegabytes");
    let mut limits = regions
        .iter()
        .map(|one| one["tenantLimitMegabytes"].as_i64());
    let mut limit = limits.next().flatten();
    if limit.is_none() || limits.any(|other| other != limit) {
        limit = None;
        reasons.push("SharePoint did not give one limit for the tenant".to_owned());
    }
    let shown = |number: Option<i64>| number.map_or_else(String::new, size);
    let left = limit
        .zip(used)
        .map(|(limit, used)| limit.saturating_sub(used));
    let fields = vec![
        ("Limit", shown(limit)),
        ("Used", shown(used)),
        match left {
            Some(left) if left < 0 => ("Over the limit by", size(left.saturating_neg())),
            left => ("Left", shown(left)),
        },
        ("Old versions", shown(versions)),
        ("Kept by a retention policy or hold", shown(held)),
        ("The same in OneDrive", shown(held_onedrive)),
        ("Archived", shown(archived)),
    ];
    let results = json!({
        "limitMegabytes": limit,
        "usedMegabytes": used,
        "leftMegabytes": left,
        "versionsMegabytes": versions,
        "preservationHoldMegabytes": held,
        "onedrivePreservationHoldMegabytes": held_onedrive,
        "archivedMegabytes": archived,
        "regions": regions,
    });
    let completeness = Completeness {
        reasons,
        unknown,
        ..Completeness::default()
    };
    deliver(
        env,
        options,
        results,
        1,
        &completeness,
        Human::Fields(fields),
    )
}

async fn site_get(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    typed: &Typed,
) -> Result<Outcome> {
    let (_, site) = look(env, session, typed).await?;
    let (results, odd) = site_json(&site);
    let word = |key: &str| text(&results, &[key]).unwrap_or_default();
    let flag = |key: &str| yes_no(results[key].as_bool());
    let megabytes = |key: &str| {
        results[key]
            .as_i64()
            .map_or_else(String::new, |number| format!("{number} MB"))
    };
    let mut fields = vec![
        ("Site", word("webUrl")),
        ("Title", word("title")),
        ("Id", word("id")),
        ("Template", word("template")),
        ("Status", word("status")),
        ("Owner", word("owner")),
        ("Owner's address", word("ownerEmail")),
        ("Storage used", megabytes("storageUsedMegabytes")),
        ("Storage limit", megabytes("storageLimitMegabytes")),
        (
            "Old versions",
            results["versionsBytes"]
                .as_i64()
                .map_or_else(String::new, |bytes| size(nearest_megabyte(bytes))),
        ),
        ("Version limits", version_limits(&results["versionLimits"])),
        ("Sharing outside", word("sharing")),
        ("Lock", word("lockState")),
        ("Lock reason", word("lockIssue")),
        ("Archive", word("archiveStatus")),
        ("Sensitivity label", word("sensitivityLabel")),
        ("Microsoft 365 group", word("groupId")),
        ("Hub site", word("hubSiteId")),
        ("Restricted access", flag("restrictedAccessControl")),
        ("Hidden from search", flag("hiddenFromOrganizationSearch")),
        ("Content changed", word("lastContentModified")),
    ];
    // The defaults for sharing, after what may be shared at all: only those
    // that the answer carried.
    let at = fields
        .iter()
        .position(|(label, _)| *label == "Sharing outside")
        .map_or(fields.len(), |at| at + 1);
    let defaults = &results["sharingDefaults"];
    let mut more: Vec<(&str, String)> = Vec::new();
    for (label, key) in [
        ("Default link type", "defaultSharingLinkType"),
        ("Default link permission", "defaultLinkPermission"),
        ("Default share link scope", "defaultShareLinkScope"),
        ("Default share link role", "defaultShareLinkRole"),
        ("Default main link scope", "defaultMainLinkScope"),
        (
            "Organisation links disabled",
            "disableCompanyWideSharingLinks",
        ),
    ] {
        let Some(number) = defaults[key].as_i64() else {
            continue;
        };
        more.push((
            label,
            match defaults["names"][key].as_str() {
                Some(name) => format!("{number}, {name}"),
                None => format!("{number} (number as SharePoint sent it)"),
            },
        ));
    }
    if let Some(existing) = defaults["defaultLinkToExistingAccess"].as_bool() {
        let at = more.len().min(2);
        more.insert(
            at,
            ("Default link to existing access", yes_no(Some(existing))),
        );
    }
    fields.splice(at..at, more);
    let completeness = Completeness {
        reasons: (!odd.is_empty())
            .then(|| {
                format!(
                    "these properties came in a form this tool does not know: {}",
                    odd.join(", ")
                )
            })
            .into_iter()
            .collect(),
        ..Completeness::default()
    };
    deliver(
        env,
        options,
        results,
        1,
        &completeness,
        Human::Fields(fields),
    )
}

/// The readable entries, and why they may not be all.
fn readable(
    sent: &[Value],
    short: Option<String>,
    read: impl FnMut(&Value) -> Option<(Value, Vec<&'static str>)>,
) -> (Vec<Value>, Vec<String>) {
    let mut reasons: Vec<String> = short.into_iter().collect();
    let mut odd = std::collections::BTreeSet::new();
    let mut sites = Vec::new();
    for (site, unread) in sent.iter().filter_map(read) {
        sites.push(site);
        odd.extend(unread);
    }
    if sites.len() < sent.len() {
        reasons.push(format!(
            "{} entries have no address and are left out",
            sent.len() - sites.len()
        ));
    }
    if !odd.is_empty() {
        let odd: Vec<_> = odd.into_iter().collect();
        reasons.push(format!(
            "these properties came in a form this tool does not know: {}",
            odd.join(", ")
        ));
    }
    (sites, reasons)
}

/// Whether sites with this template are somebody's OneDrive.
fn is_personal(template: &str) -> bool {
    template
        .get(..7)
        .is_some_and(|start| start.eq_ignore_ascii_case("SPSPERS"))
}

/// Adds what only the list with OneDrive sites has. SharePoint cuts that list
/// short without a sign (Observed), and gives nothing to ask for the rest
/// with. It has to hold every ordinary site too, so a missing one shows it. A
/// site that was deleted between the two requests looks the same.
fn join(ordinary: &mut Vec<Value>, with_onedrive: Vec<Value>) -> Option<String> {
    // Either one names a site. A GUID of zeros is no id, and is read as none.
    let names = |site: &Value| -> Vec<String> {
        let (read, _) = site_json(site);
        // An entry without an address is not shown, so it stands for no site.
        let Some(address) = text(&read, &["webUrl"]) else {
            return Vec::new();
        };
        let address = address.trim_end_matches('/').to_lowercase();
        text(&read, &["id"]).into_iter().chain([address]).collect()
    };
    let sent: HashSet<String> = with_onedrive.iter().flat_map(names).collect();
    let mut known: HashSet<String> = HashSet::new();
    let mut missing = 0;
    for site in ordinary.iter() {
        let names = names(site);
        if !names.is_empty() && !names.iter().any(|name| sent.contains(name)) {
            missing += 1;
        }
        known.extend(names);
    }
    for site in with_onedrive {
        let names = names(&site);
        if !names.iter().any(|name| known.contains(name)) {
            ordinary.push(site);
        }
        known.extend(names);
    }
    (missing > 0).then(|| {
        format!(
            "the list with the OneDrive sites lacks {missing} of the other sites. SharePoint \
             probably cut it short, so OneDrive sites are probably missing too. The other sites \
             were asked for on their own"
        )
    })
}

fn number(value: &Value) -> String {
    value.as_i64().map_or_else(String::new, |n| n.to_string())
}

/// A long title would push the numbers off the screen of a person. What a
/// program reads keeps it whole.
fn cut_title(title: String, options: &OutputOptions) -> String {
    const LONGEST: usize = 40;
    if options.format != crate::output::OutputFormat::Table || title.chars().count() <= LONGEST {
        return title;
    }
    let mut title: String = title.chars().take(LONGEST - 1).collect();
    title.push('…');
    title
}

async fn site_list(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    which: &AdminSites,
) -> Result<Outcome> {
    if session.credential.is_app() && !which.of_administration() {
        return sites_for_app(env, options, session, which).await;
    }
    const HEADERS: &[&str] = &[
        "TITLE",
        "TEMPLATE",
        "OWNER",
        "USED MB",
        "VERSIONS MB",
        "SHARING",
        "LOCK",
        "URL",
    ];
    const WITH_USAGE: &[&str] = &[
        "TITLE",
        "TEMPLATE",
        "OWNER",
        "USED MB",
        "VERSIONS MB",
        "FILES",
        "LAST USED",
        "SHARING",
        "LOCK",
        "URL",
    ];
    let usage = which.needs_usage();
    let headers = if usage { WITH_USAGE } else { HEADERS };
    crate::output::selected_indices(&options.select, headers)?;
    let template = which.template.as_deref();
    // They are not asked for, so the answer would be none.
    if !which.with_onedrive && template.is_some_and(is_personal) {
        return Err(SpoError::message(
            "this is a template of OneDrive sites. Add --with-onedrive",
        ));
    }
    // Another template leaves out every OneDrive site.
    let with_onedrive = which.with_onedrive && template.is_none_or(is_personal);
    let (mut sent, short) = admin::sites(&session.transport, false, &mut env.stderr).await?;
    let mut also = Vec::new();
    if sent.is_empty() {
        also.push("SharePoint sent no site at all, which is not expected".to_owned());
    }
    if with_onedrive {
        match admin::sites(&session.transport, true, &mut env.stderr).await {
            Ok((all, short)) => {
                also.extend(short);
                also.extend(join(&mut sent, all));
            }
            // Nothing else was asked for.
            Err(error) if template.is_some() => return Err(error),
            Err(error) => also.push(format!(
                "the OneDrive sites are missing, because asking for them failed: {error}"
            )),
        }
    }
    let (mut sites, mut reasons) = readable(&sent, short, listed_site);
    reasons.extend(also);
    // Chosen here and not by SharePoint, whose own filter nobody has tried.
    if let Some(template) = &which.template {
        let unnamed = sites.iter().filter(|site| site["template"].is_null());
        let unnamed = unnamed.count();
        if unnamed > 0 {
            reasons.push(format!(
                "{unnamed} sites came without a template, so --template left them out"
            ));
        }
        sites.retain(|site| {
            text(site, &["template"]).is_some_and(|has| has.eq_ignore_ascii_case(template))
        });
    }
    if usage {
        add_usage(env, session, &mut sites, &mut reasons).await?;
    }
    if let Some(days) = which.inactive_days {
        let since = env.clock.now() - jiff::SignedDuration::from_hours(24 * i64::from(days));
        let before = |site: &Value, key: &str| -> Option<bool> {
            let time: jiff::Timestamp = text(site, &[key])?.parse().ok()?;
            Some(time < since)
        };
        // A site of which no activity is known stays, unless it is younger.
        sites.retain(|site| {
            before(site, "lastActivity")
                .or_else(|| before(site, "createdAt"))
                .unwrap_or(true)
        });
    }
    let by = match which.sort {
        Some(SiteOrder::Storage) => Some("storageUsedMegabytes"),
        Some(SiteOrder::Versions) => Some("versionsBytes"),
        Some(SiteOrder::Files) => Some("fileCount"),
        // Those of which none is known come first: they are what is looked
        // for, and their place says nothing more.
        Some(SiteOrder::Activity) => {
            sites.sort_by_key(|site| text(site, &["lastActivity"]));
            None
        }
        None => None,
    };
    if let Some(by) = by {
        let untold = sites.iter().filter(|site| site[by].as_i64().is_none());
        let untold = untold.count();
        // The admin center does not list every site, and leaves the number
        // of a new one empty (Observed). Both are normal, and seen.
        if untold > 0 && by != "fileCount" {
            reasons.push(format!(
                "{untold} sites came without the number to sort by, and are last"
            ));
        }
        sites.sort_by_key(|site| std::cmp::Reverse(site[by].as_i64().unwrap_or(-1)));
    }
    let rows = sites
        .iter()
        .map(|site| {
            let word = |key: &str| text(site, &[key]).unwrap_or_default();
            let owner = text(site, &["owner"]).or_else(|| text(site, &["ownerEmail"]));
            let mut row = vec![
                cut_title(word("title"), options),
                word("template"),
                owner.unwrap_or_default(),
                number(&site["storageUsedMegabytes"]),
                site["versionsBytes"]
                    .as_i64()
                    .map_or_else(String::new, |bytes| nearest_megabyte(bytes).to_string()),
                word("sharing"),
                word("lockState"),
                word("webUrl"),
            ];
            if usage {
                let used = word("lastActivity");
                let day = used.split('T').next().unwrap_or_default().to_owned();
                row.splice(5..5, [number(&site["fileCount"]), day]);
            }
            row
        })
        .collect();
    let count = sites.len();
    let together = |key: &str| {
        let known = || sites.iter().filter_map(|site| site[key].as_i64());
        let sum = known().fold(0, i64::saturating_add);
        let mut sum = if key.ends_with("Bytes") {
            nearest_megabyte(sum)
        } else {
            sum
        }
        .to_string();
        let untold = count - known().count();
        if untold > 0 {
            sum.push_str(&format!(" (no number came for {untold})"));
        }
        sum
    };
    let mut about = vec![
        ("sites", count.to_string()),
        ("used MB together", together("storageUsedMegabytes")),
        ("old versions MB together", together("versionsBytes")),
    ];
    if usage {
        // Not known is something else than long ago.
        let unknown = sites.iter().filter(|site| site["lastActivity"].is_null());
        about.push(("without a known activity", unknown.count().to_string()));
    }
    deliver(
        env,
        options,
        Value::Array(sites),
        count,
        &Completeness {
            reasons,
            ..Completeness::default()
        },
        Human::Table {
            about,
            headers,
            rows,
        },
    )
}

/// Adds what the admin center's own list knows. It lacks a new site for an
/// hour or more, and sites of some system templates (Observed), so a site
/// that is not in it only stays without.
async fn add_usage(
    env: &mut Env,
    session: &Session,
    sites: &mut [Value],
    reasons: &mut Vec<String>,
) -> Result<()> {
    let (rows, short) = admin::site_use(&session.transport, &mut env.stderr).await?;
    reasons.extend(short);
    let mut unread = std::collections::BTreeSet::new();
    let mut known = std::collections::HashMap::new();
    let mut nameless = 0;
    for row in &rows {
        match site_use(row) {
            Some((id, added, odd)) => {
                unread.extend(odd);
                known.insert(id, added);
            }
            None => nameless += 1,
        }
    }
    if nameless > 0 {
        reasons.push(format!(
            "the use of {nameless} sites came without the id of the site"
        ));
    }
    if !unread.is_empty() {
        let unread: Vec<_> = unread.into_iter().collect();
        reasons.push(format!(
            "these properties came in a form this tool does not know: {}",
            unread.join(", ")
        ));
    }
    for site in sites {
        let found = text(site, &["id"]).and_then(|id| known.get(&id));
        for key in ["lastActivity", "fileCount", "pageViews", "ownerEmail"] {
            site[key] = found.map_or(Value::Null, |added| added[key].clone());
        }
    }
    Ok(())
}

/// Observed: a few minutes after they were made, most sites were not in it.
const NO_WORD: &str =
    "Microsoft Graph sent its list to the end. A site made a short while ago can \
                       still be missing from it";

/// The same from Graph, which has the list for an app alone (Docs).
async fn sites_for_app(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    which: &AdminSites,
) -> Result<Outcome> {
    const HEADERS: &[&str] = &["TITLE", "CREATED", "ONEDRIVE", "URL"];
    crate::output::selected_indices(&options.select, HEADERS)?;
    let listing = graph::all_sites(&session.transport, &mut env.stderr).await?;
    let mut untold = 0;
    let read = |site: &Value| {
        let mut site = graph_site(site)?;
        // Graph may leave the mark out, and the host tells it as well. Each
        // region of a tenant has such a host (Docs).
        let host = text(&site, &["webUrl"])
            .and_then(|url| url::Url::parse(&url).ok())
            .and_then(|url| url.host_str().map(str::to_owned));
        match host {
            Some(host) => {
                let first = host.split('.').next().unwrap_or_default();
                if first.to_lowercase().ends_with("-my") {
                    site["personal"] = true.into();
                }
            }
            None if site["personal"].is_null() => untold += 1,
            None => {}
        }
        Some((site, Vec::new()))
    };
    let (mut sites, mut reasons) = readable(&listing.items, listing.stopped, read);
    if listing.items.is_empty() {
        reasons.push("Microsoft Graph sent no site at all, which is not expected".to_owned());
    }
    if untold > 0 {
        reasons.push(format!(
            "nothing shows whether {untold} of the sites are a OneDrive"
        ));
    }
    if !which.with_onedrive {
        sites.retain(|site| site["personal"] != true);
    }
    let rows = sites
        .iter()
        .map(|site| {
            let word = |key: &str| text(site, &[key]).unwrap_or_default();
            vec![
                word("title"),
                word("createdAt"),
                yes_no(site["personal"].as_bool()),
                word("webUrl"),
            ]
        })
        .collect();
    let count = sites.len();
    deliver(
        env,
        options,
        Value::Array(sites),
        count,
        &Completeness {
            reasons,
            unknown: Some(NO_WORD),
            ..Completeness::default()
        },
        Human::Table {
            about: Vec::new(),
            headers: HEADERS,
            rows,
        },
    )
}

async fn deleted_sites(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
) -> Result<Outcome> {
    const HEADERS: &[&str] = &["DELETED", "DAYS LEFT", "STATUS", "URL"];
    crate::output::selected_indices(&options.select, HEADERS)?;
    let (sent, short) = admin::deleted_sites(&session.transport, &mut env.stderr).await?;
    let (sites, reasons) = readable(&sent, short, deleted_site);
    let rows = sites
        .iter()
        .map(|site| {
            let word = |key: &str| text(site, &[key]).unwrap_or_default();
            vec![
                word("deletedAt"),
                number(&site["daysRemaining"]),
                word("status"),
                word("webUrl"),
            ]
        })
        .collect();
    let count = sites.len();
    deliver(
        env,
        options,
        Value::Array(sites),
        count,
        &Completeness {
            reasons,
            ..Completeness::default()
        },
        Human::Table {
            about: Vec::new(),
            headers: HEADERS,
            rows,
        },
    )
}

async fn site_admins(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    typed: &Typed,
) -> Result<Outcome> {
    const HEADERS: &[&str] = &["NAME", "EMAIL", "OWNER", "LOGIN"];
    crate::output::selected_indices(&options.select, HEADERS)?;
    let (id, site) = look(env, session, typed).await?;
    let (sent, short, counted) =
        admin::site_administrators(&session.transport, id, &mut env.stderr).await?;
    let admins: Vec<Administrator> = sent.iter().filter_map(Administrator::read).collect();
    // The owner's login can be written in another way than here. When nobody
    // matches, who the owner is among these is not known.
    let owner = text(&site, &["OwnerLoginName"]).filter(|owner| {
        admins
            .iter()
            .any(|one| owner.eq_ignore_ascii_case(&one.login))
    });
    let is_owner = |one: &Administrator| {
        let owner = owner.as_deref()?;
        Some(owner.eq_ignore_ascii_case(&one.login))
    };
    // The answer is one array, with no count and no word of more (Observed).
    // That it always holds every administrator is an Assumption.
    // A count shows that they are all only when it is the number of
    // different login names that came.
    let logins: std::collections::HashSet<String> =
        admins.iter().map(|one| one.login.to_lowercase()).collect();
    let agrees = crate::http::total_agrees(counted, sent.len(), logins.len());
    let unknown = (!agrees && short.is_none()).then_some(super::NO_TOTAL);
    let mut reasons: Vec<String> = short.into_iter().collect();
    if admins.len() < sent.len() {
        reasons.push(format!(
            "{} entries have no login, or a form this tool does not know, and are left out",
            sent.len() - admins.len()
        ));
    }
    if sent.is_empty() {
        reasons.push(
            "SharePoint sent no administrator at all, which is not expected of a site".to_owned(),
        );
    }
    let results = admins
        .iter()
        .map(|one| {
            json!({
                "title": one.name,
                "email": one.email,
                "loginName": one.login,
                "siteOwner": is_owner(one),
            })
        })
        .collect();
    let rows = admins
        .iter()
        .map(|one| {
            vec![
                cell(&one.name),
                cell(&one.email),
                yes_no(is_owner(one)),
                one.login.clone(),
            ]
        })
        .collect();
    deliver(
        env,
        options,
        results,
        admins.len(),
        &Completeness {
            reasons,
            note: Some("an administrator can be a group; the people in it are not shown"),
            unknown,
            ..Completeness::default()
        },
        Human::Table {
            about: vec![("Site", text(&site, &["Url"]).unwrap_or_default())],
            headers: HEADERS,
            rows,
        },
    )
}

const NOT_ALL_KNOWN: &str =
    "SharePoint does not say whether the tenant has settings that it did not send";

async fn settings_get(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    which: &SettingsArgs,
) -> Result<Outcome> {
    let mut completeness = Completeness::default();
    let mut settings = if which.all {
        completeness.unknown = Some(NOT_ALL_KNOWN);
        let (settings, reason) = admin::settings(&session.transport, &mut env.stderr).await?;
        if let Some(reason) = reason {
            completeness.reasons.push(reason);
        }
        settings
    } else {
        graph::tenant_settings(&session.transport, &mut env.stderr).await?
    };
    let mut rows = Vec::new();
    if let Some(object) = settings.as_object_mut() {
        object.retain(|key, _| !key.starts_with("odata.") && !key.contains("@odata."));
        for (name, value) in object.iter() {
            let value = match value {
                Value::Null => String::new(),
                Value::String(text) => text.clone(),
                Value::Array(items) => items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .map_or_else(|| item.to_string(), str::to_owned)
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                other => other.to_string(),
            };
            rows.push(vec![name.clone(), value]);
        }
    }
    deliver(
        env,
        options,
        settings,
        1,
        &completeness,
        Human::Table {
            about: Vec::new(),
            headers: &["SETTING", "VALUE"],
            rows,
        },
    )
}
