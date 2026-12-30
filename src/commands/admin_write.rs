//! The `admin` commands that change a site or the tenant: `admin site admin`,
//! `admin site set`, `create` and `delete`, `admin deleted-site restore` and
//! `admin settings set`.

use std::collections::BTreeSet;
use std::io::Write;
use std::time::Duration;

use clap::{Args, Subcommand, ValueEnum};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::admin::look;
use super::group_write::{refuse, stand_in, Who};
use super::Session;
use crate::capability::{Need, GRAPH_SETTINGS_WRITE, SHAREPOINT_ADMIN};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::admin::{deleted_site, sharing_name, site_json, Administrator};
use crate::model::group::Member;
use crate::model::wire::text;
use crate::output::{sanitize, OutputOptions};
use crate::path::{Place, Typed};
use crate::routes::WriteRoute;
use crate::safety::{
    self, Approval, Asked, Check, GoneCode, PlanInput, Progress, Removal, RemovalWords, WritePlan,
};
use crate::surface::{admin, graph, rest};
use crate::token::Access;

const fn need(command: &'static str, resources: &'static [Resource]) -> Need {
    Need {
        command,
        access: Access::Admin,
        resources,
        graph: &[],
        sharepoint: SHAREPOINT_ADMIN,
        role: Some("SharePoint Administrator"),
        per_site: false,
    }
}

pub const ADMIN_ADD: Need = need("admin site admin add", &[Resource::Admin]);
pub const ADMIN_REMOVE: Need = need("admin site admin remove", &[Resource::Admin]);
/// Somebody whose account is gone, for which the site itself is asked.
pub const ADMIN_REMOVE_GONE: Need = Need {
    per_site: true,
    ..need(
        "admin site admin remove --gone",
        &[Resource::Admin, Resource::Tenant],
    )
};
pub const SITE_SET: Need = need("admin site set", &[Resource::Admin]);
pub const SITE_CREATE: Need = need("admin site create", &[Resource::Admin, Resource::Tenant]);
pub const SITE_DELETE: Need = need("admin site delete", &[Resource::Admin]);
pub const SITE_RESTORE: Need = need("admin deleted-site restore", &[Resource::Admin]);
pub const SETTINGS_SET: Need = Need {
    command: "admin settings set",
    access: Access::Admin,
    resources: &[Resource::Graph],
    graph: GRAPH_SETTINGS_WRITE,
    sharepoint: &[],
    role: Some("SharePoint Administrator"),
    per_site: false,
};

const NOT_READY: &str = "SharePoint is not done with it yet. Look again with 'spo admin site get'";

/// How long a site that is being made or brought back is looked for.
const SITE_WAIT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Subcommand)]
pub enum SiteAdminCommand {
    #[command(
        about = "Make somebody an administrator of a site",
        long_about = "\
Make one person or group an administrator of a site. They then have full \
control of everything in it. The others stay as they are.

PERSON is the address that somebody signs in with, or a login name as \
'spo admin site admins' shows it. --me names the account that you are signed \
in with: it is how an administrator of the tenant gets into a site that they \
cannot open. The plan has the command that undoes it.

It uses the interface of Microsoft's older client libraries, because \
SharePoint's newer one can only replace all the administrators at once.",
        after_help = "\
Examples:
  spo admin site admin add /sites/finance sam@contoso.example --dry-run
  spo admin site admin add /sites/finance --me --yes"
    )]
    Add(SiteAdminArgs),
    #[command(
        about = "Take somebody away from the administrators of a site",
        long_about = "\
Take one person or group away from the administrators of a site. The others \
stay as they are. They keep the access that they have in any other way. The \
last administrator of a site is never taken away.

SharePoint does not do it for an account that was deleted or disabled, and says \
that it does not know the person. For that there is --gone, which changes the entry \
that the site itself keeps. For that you have to be an administrator of the \
site: add yourself first with 'spo admin site admin add SITE --me'. Somebody \
whose account was deleted cannot be added again. SharePoint does not find a \
disabled one either, so expect the same until somebody enables it.

Afterwards the site itself is asked whether they are still an administrator: \
the administration's list of them has no total, so it does not show that \
somebody is gone. A site does not answer an account that may not open it. When \
you take yourself away, the site is asked just before as well: if it called \
you an administrator then and refuses you afterwards, that shows that it \
worked. On a site that you cannot open, the result for somebody else is \
unverified and the exit code 4, with the reason.",
        after_help = "\
Examples:
  spo admin site admin remove /sites/finance sam@contoso.example --dry-run
  spo admin site admin remove /sites/finance --me --yes
  spo admin site admin remove /sites/finance sam@contoso.example --gone --dry-run"
    )]
    Remove(RemoveAdminArgs),
}

#[derive(Debug, Clone, Args)]
pub struct RemoveAdminArgs {
    #[command(flatten)]
    who: SiteAdminArgs,
    #[arg(
        long,
        conflicts_with = "me",
        help = "Their account was deleted or disabled. Changes the site's own entry, and needs you to be \
                an administrator of the site"
    )]
    gone: bool,
}

#[derive(Debug, Clone, Args)]
pub struct SiteAdminArgs {
    #[arg(
        value_name = "SITE",
        help = "Address or path of a site; not of a subsite"
    )]
    site: String,
    #[arg(
        value_name = "PERSON",
        required_unless_present = "me",
        conflicts_with = "me",
        help = "The address that somebody signs in with, or a login name"
    )]
    person: Option<String>,
    #[arg(long, help = "The account that you are signed in with")]
    me: bool,
}

/// What people outside the organisation can be given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Sharing {
    /// Nobody outside the organisation
    Nobody,
    /// Only guests that the organisation has already
    ExistingGuests,
    /// New guests too, who have to sign in
    Guests,
    /// Anyone who has a link, without signing in
    Anyone,
}

impl Sharing {
    /// The administration's number for it (Community; 0 and 2 Observed).
    fn number(self) -> i64 {
        match self {
            Self::Nobody => 0,
            Self::Guests => 1,
            Self::Anyone => 2,
            Self::ExistingGuests => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Lock {
    /// No lock
    None,
    /// Everybody can read and nobody can change anything
    ReadOnly,
    /// Nobody can open the site
    NoAccess,
}

impl Lock {
    fn state(self) -> &'static str {
        match self {
            Self::None => "Unlock",
            Self::ReadOnly => "ReadOnly",
            Self::NoAccess => "NoAccess",
        }
    }
}

/// The kind of link that is offered first when somebody shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LinkType {
    /// What the tenant has set
    None,
    /// For the people that the link names
    People,
    /// For everybody in the organisation who has the link
    Organization,
    /// For anyone who has the link, without signing in
    Anyone,
}

/// What a link that is offered first allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LinkPermission {
    /// What the tenant has set
    None,
    /// Read only
    View,
    /// Read and change
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CompanyLinks {
    /// The site does not forbid links for everybody in the organisation
    Enabled,
    /// It forbids them
    Disabled,
}

impl LinkType {
    /// The administration's number for it: the place of Microsoft's name
    /// among None, Direct, Internal and AnonymousAccess, as
    /// `model::admin::sharing_name` reads it (Community).
    fn number(self) -> i64 {
        match self {
            Self::None => 0,
            Self::People => 1,
            Self::Organization => 2,
            Self::Anyone => 3,
        }
    }
}

impl LinkPermission {
    /// The same among None, View and Edit (Community).
    fn number(self) -> i64 {
        match self {
            Self::None => 0,
            Self::View => 1,
            Self::Edit => 2,
        }
    }
}

/// The name of its setting, as `admin site get` has it.
pub(super) const COMPANY_LINKS: &str = "disableCompanyWideSharingLinks";

impl CompanyLinks {
    pub(super) fn number(self) -> i64 {
        match self {
            Self::Disabled => 1,
            Self::Enabled => 2,
        }
    }
}

/// Microsoft's name for a number of `DisableCompanyWideSharingLinks`. The
/// names are those of `Set-SPOSite`, where Unknown cannot be set (Docs). The
/// numbers are those of PnP Core's `CompanyWideSharingLinksPolicy`
/// (Community); 0 and 2 were seen on sites, without their meaning.
fn company_links_name(number: i64) -> Option<&'static str> {
    Some(match number {
        0 => "Unknown",
        1 => "Disabled",
        2 => "NotDisabled",
        _ => return None,
    })
}

/// The settings for sharing links, by the names that `admin site get` has
/// for them in `sharingDefaults`, each with its option here.
const LINK_SETTINGS: [(&str, &str); 4] = [
    ("defaultSharingLinkType", "--default-link-type"),
    ("defaultLinkPermission", "--default-link-permission"),
    (
        "defaultLinkToExistingAccess",
        "--default-link-existing-access",
    ),
    ("disableCompanyWideSharingLinks", "--company-wide-links"),
];

fn is_link_setting(name: &str) -> bool {
    LINK_SETTINGS.iter().any(|(known, _)| *known == name)
}

#[derive(Debug, Clone, Args)]
#[group(required = true, multiple = true, args = [
    "sharing", "lock", "storage_limit_mb", "storage_warning_mb", "default_link_type",
    "default_link_permission", "default_link_existing_access", "company_wide_links",
])]
pub struct SiteSetArgs {
    #[arg(
        value_name = "SITE",
        help = "Address or path of a site; not of a subsite"
    )]
    site: String,
    #[arg(
        long,
        value_enum,
        help = "Who outside the organisation can be given access"
    )]
    sharing: Option<Sharing>,
    #[arg(
        long,
        value_enum,
        help = "Close the site to changes or to everybody, or open it"
    )]
    lock: Option<Lock>,
    #[arg(
        long,
        value_name = "MB",
        value_parser = clap::value_parser!(i64).range(1..),
        help = "The most that the site may hold, in megabytes"
    )]
    storage_limit_mb: Option<i64>,
    #[arg(
        long,
        value_name = "MB",
        value_parser = clap::value_parser!(i64).range(0..),
        help = "When its administrators are warned, in megabytes"
    )]
    storage_warning_mb: Option<i64>,
    #[arg(
        long,
        value_enum,
        value_name = "KIND",
        help = "The kind of link that is offered first when somebody shares"
    )]
    default_link_type: Option<LinkType>,
    #[arg(
        long,
        value_enum,
        value_name = "PERMISSION",
        help = "What a link that is offered first allows"
    )]
    default_link_permission: Option<LinkPermission>,
    #[arg(
        long,
        value_enum,
        value_name = "ON|OFF",
        help = "Offer first a link for people who have access already, which gives nobody access"
    )]
    default_link_existing_access: Option<Switch>,
    #[arg(
        long,
        value_enum,
        value_name = "ENABLED|DISABLED",
        help = "Whether the site forbids links for everybody in the organisation"
    )]
    company_wide_links: Option<CompanyLinks>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Template {
    /// A communication site
    Communication,
    /// A team site without a Microsoft 365 group
    Team,
}

impl Template {
    fn name(self) -> &'static str {
        match self {
            Self::Communication => "SITEPAGEPUBLISHING#0",
            Self::Team => "STS#3",
        }
    }
}

#[derive(Debug, Clone, Args)]
pub struct SiteCreateArgs {
    #[arg(
        value_name = "SITE",
        help = "Address or path of the new site, such as /sites/finance"
    )]
    site: String,
    #[arg(long, value_name = "TITLE", help = "The name that people see")]
    title: String,
    #[arg(
        long,
        value_enum,
        default_value = "communication",
        help = "What kind of site"
    )]
    template: Template,
    #[arg(
        long,
        value_name = "PERSON",
        help = "Who owns it: an address that somebody signs in with. Without it, you do; an app has to name somebody"
    )]
    owner: Option<String>,
    #[arg(
        long,
        value_name = "LCID",
        default_value_t = 1033,
        value_parser = clap::value_parser!(u32).range(1..=0xffff),
        help = "Its language, by Microsoft's number: 1033 is English. It cannot be changed later"
    )]
    language: u32,
}

#[derive(Debug, Clone, Args)]
pub struct OneSite {
    #[arg(
        value_name = "SITE",
        help = "Address or path of a site; not of a subsite"
    )]
    site: String,
}

#[derive(Debug, Clone, Args)]
pub struct SettingsSetArgs {
    #[arg(
        long = "setting",
        value_name = "NAME=VALUE",
        required = true,
        help = "A setting as 'spo admin settings get' names it, and its new value; can be repeated"
    )]
    settings: Vec<String>,
}

/// A command whose arguments have been read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminChange {
    Add,
    Remove,
    /// The same by the site's own entry, for an account that is gone.
    RemoveGone,
}

pub enum Ready {
    SiteAdmin {
        site: Typed,
        /// Nobody means whoever is signed in.
        who: Option<Who>,
        change: AdminChange,
    },
    SiteSet(Typed, SiteSetArgs),
    Create {
        site: Typed,
        owner: Option<String>,
        args: SiteCreateArgs,
    },
    Delete(Typed),
    Restore(Typed),
    Settings(Vec<(&'static str, Value)>),
}

fn site(text: &str) -> Result<Typed> {
    Typed::parse("SITE", text)?.site("SITE")
}

impl SiteAdminCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Add(_) => ADMIN_ADD.command,
            Self::Remove(args) if args.gone => ADMIN_REMOVE_GONE.command,
            Self::Remove(_) => ADMIN_REMOVE.command,
        }
    }

    pub fn check(self) -> Result<Ready> {
        let (args, change) = match self {
            Self::Add(args) => (args, AdminChange::Add),
            Self::Remove(args) if args.gone => (args.who, AdminChange::RemoveGone),
            Self::Remove(args) => (args.who, AdminChange::Remove),
        };
        Ok(Ready::SiteAdmin {
            site: site(&args.site)?,
            who: args.person.as_deref().map(Who::parse).transpose()?,
            change,
        })
    }
}

impl SiteSetArgs {
    pub fn check(self) -> Result<Ready> {
        if let (Some(limit), Some(warning)) = (self.storage_limit_mb, self.storage_warning_mb) {
            if warning > limit {
                return Err(SpoError::message(
                    "--storage-warning-mb is more than --storage-limit-mb",
                ));
            }
        }
        Ok(Ready::SiteSet(site(&self.site)?, self))
    }
}

impl SiteCreateArgs {
    pub fn check(mut self) -> Result<Ready> {
        self.title = self.title.trim().to_owned();
        if self.title.is_empty() {
            return Err(SpoError::message("--title is empty"));
        }
        let owner = match self.owner.as_deref().map(str::trim) {
            Some(owner) if owner.contains('|') => {
                return Err(SpoError::message(
                    "--owner takes the address that somebody signs in with",
                ))
            }
            // For its check of the form.
            Some(owner) => Who::parse(owner).map(|_| Some(owner.to_owned()))?,
            None => None,
        };
        Ok(Ready::Create {
            site: site(&self.site)?,
            owner,
            args: self,
        })
    }
}

impl OneSite {
    pub fn to_delete(self) -> Result<Ready> {
        Ok(Ready::Delete(site(&self.site)?))
    }

    pub fn to_restore(self) -> Result<Ready> {
        Ok(Ready::Restore(site(&self.site)?))
    }
}

/// What a setting holds, from Microsoft's reference (Docs).
enum Kind {
    Flag,
    Number,
    Text,
    Words(&'static [&'static str]),
    List,
}

const SHARING_WORDS: Kind = Kind::Words(&[
    "disabled",
    "existingExternalUserSharingOnly",
    "externalUserSharingOnly",
    "externalUserAndGuestSharing",
]);

/// The settings that Graph lets an administrator change (Docs), without
/// `idleSessionSignOut`, which has parts of its own.
const SETTINGS: &[(&str, Kind)] = &[
    ("allowedDomainGuidsForSyncApp", Kind::List),
    ("deletedUserPersonalSiteRetentionPeriodInDays", Kind::Number),
    ("excludedFileExtensionsForSyncApp", Kind::List),
    (
        "imageTaggingOption",
        Kind::Words(&["disabled", "basic", "enhanced"]),
    ),
    ("isCommentingOnSitePagesEnabled", Kind::Flag),
    ("isFileActivityNotificationEnabled", Kind::Flag),
    ("isLegacyAuthProtocolsEnabled", Kind::Flag),
    ("isLoopEnabled", Kind::Flag),
    ("isMacSyncAppEnabled", Kind::Flag),
    (
        "isRequireAcceptingUserToMatchInvitedUserEnabled",
        Kind::Flag,
    ),
    ("isResharingByExternalUsersEnabled", Kind::Flag),
    ("isSharePointMobileNotificationEnabled", Kind::Flag),
    ("isSharePointNewsfeedEnabled", Kind::Flag),
    ("isSiteCreationEnabled", Kind::Flag),
    ("isSiteCreationUIEnabled", Kind::Flag),
    ("isSitePagesCreationEnabled", Kind::Flag),
    ("isSitesStorageLimitAutomatic", Kind::Flag),
    ("isSyncButtonHiddenOnPersonalSite", Kind::Flag),
    ("isUnmanagedSyncAppForTenantRestricted", Kind::Flag),
    ("personalSiteDefaultStorageLimitInMB", Kind::Number),
    ("sharingAllowedDomainList", Kind::List),
    ("sharingBlockedDomainList", Kind::List),
    ("sharingCapability", SHARING_WORDS),
    (
        "sharingDomainRestrictionMode",
        Kind::Words(&["none", "allowList", "blockList"]),
    ),
    ("siteCreationDefaultManagedPath", Kind::Text),
    ("siteCreationDefaultStorageLimitInMB", Kind::Number),
    ("tenantDefaultTimezone", Kind::Text),
];

impl Kind {
    fn read(&self, name: &str, value: &str) -> Result<Value> {
        let wrong = |what: &str| Err(SpoError::message(format!("{name} takes {what}")));
        match self {
            Self::Flag => match value {
                "true" => Ok(true.into()),
                "false" => Ok(false.into()),
                _ => wrong("true or false"),
            },
            Self::Number => match value.parse::<u32>() {
                Ok(number) => Ok(number.into()),
                Err(_) => wrong("a whole number"),
            },
            Self::Text if value.is_empty() => wrong("a value that is not empty"),
            Self::Text => Ok(value.into()),
            Self::Words(words) => match words.iter().find(|word| **word == value) {
                Some(word) => Ok((*word).into()),
                None => wrong(&format!("one of {}", words.join(", "))),
            },
            Self::List if value.is_empty() => Ok(json!([])),
            Self::List => {
                let parts: Vec<&str> = value.split(',').map(str::trim).collect();
                if parts.iter().any(|part| part.is_empty()) {
                    return wrong("values with a comma between them, or nothing for an empty list");
                }
                Ok(json!(parts))
            }
        }
    }
}

impl SettingsSetArgs {
    pub fn check(self) -> Result<Ready> {
        let mut settings: Vec<(&'static str, Value)> = Vec::new();
        for setting in &self.settings {
            let Some((name, value)) = setting.split_once('=') else {
                return Err(SpoError::message("--setting takes NAME=VALUE"));
            };
            let name = name.trim();
            if name == "idleSessionSignOut" {
                return Err(SpoError::message(
                    "spo cannot set idleSessionSignOut, because it has several parts. Use the \
                     SharePoint admin center",
                ));
            }
            let Some((name, kind)) = SETTINGS.iter().find(|(known, _)| *known == name) else {
                return Err(SpoError::message(format!(
                    "{} is not a setting that can be changed here. These are: {}",
                    sanitize(name),
                    SETTINGS
                        .iter()
                        .map(|(name, _)| *name)
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            };
            if settings.iter().any(|(given, _)| given == name) {
                return Err(SpoError::message(format!("{name} is given twice")));
            }
            settings.push((name, kind.read(name, value.trim())?));
        }
        Ok(Ready::Settings(settings))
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
        let run = Run {
            options,
            session,
            approval,
        };
        match self {
            Self::SiteAdmin { site, who, change } => run.site_admin(env, &site, who, change).await,
            Self::SiteSet(site, args) => run.site_set(env, &site, &args).await,
            Self::Create { site, owner, args } => run.create(env, &site, owner, &args).await,
            Self::Delete(site) => run.delete_site(env, &site).await,
            Self::Restore(site) => run.restore_site(env, &site).await,
            Self::Settings(settings) => run.settings(env, &settings).await,
        }
    }
}

struct Run<'a> {
    options: &'a OutputOptions,
    session: &'a Session,
    approval: &'a Approval,
}

/// How SharePoint took the request, to begin a sentence with.
pub(super) fn taken(answer: &WriteAnswer) -> String {
    match answer {
        WriteAnswer::Accepted(_) => "SharePoint accepted the request".to_owned(),
        WriteAnswer::Unclear(reason) => format!("the request got no clear answer ({reason})"),
    }
}

/// What a look afterwards says: `wrong` is what is not as it was asked for.
pub(super) fn judge(answer: &WriteAnswer, wrong: &[String]) -> Check {
    let sent = taken(answer);
    match (answer, wrong) {
        (WriteAnswer::Accepted(_), []) => Check::Verified,
        (WriteAnswer::Accepted(_), wrong) => {
            Check::Different(format!("{sent}, but {}", wrong.join("; ")))
        }
        (WriteAnswer::Unclear(_), []) => Check::Unverified(format!(
            "{sent}. Everything is as it was asked for now. This request may have done it, or \
             someone else"
        )),
        (WriteAnswer::Unclear(_), wrong) => Check::Unverified(format!(
            "{sent}, and {}. Look again before you repeat the command",
            wrong.join("; ")
        )),
    }
}

pub(super) fn not_read(answer: &WriteAnswer, error: &SpoError) -> Check {
    Check::Unverified(format!(
        "{}, but it could not be read afterwards: {error}",
        taken(answer)
    ))
}

/// The request that Microsoft's client libraries send for
/// `Tenant.SetSiteAdmin` (Community; Observed).
fn set_site_admin(address: &str, login: &str, add: bool) -> Result<String> {
    Ok(format!(
        "<Request AddExpandoFieldTypeSuffix=\"true\" SchemaVersion=\"15.0.0.0\" \
         LibraryVersion=\"16.0.0.0\" ApplicationName=\"spo\" \
         xmlns=\"http://schemas.microsoft.com/sharepoint/clientquery/2009\"><Actions>\
         <ObjectPath Id=\"2\" ObjectPathId=\"1\" /><ObjectPath Id=\"4\" ObjectPathId=\"3\" />\
         </Actions><ObjectPaths>\
         <Constructor Id=\"1\" TypeId=\"{{268004ae-ef6b-4e9b-8425-127220d84719}}\" />\
         <Method Id=\"3\" ParentId=\"1\" Name=\"SetSiteAdmin\"><Parameters>\
         <Parameter Type=\"String\">{}</Parameter><Parameter Type=\"String\">{}</Parameter>\
         <Parameter Type=\"Boolean\">{add}</Parameter></Parameters></Method></ObjectPaths>\
         </Request>",
        crate::routes::xml(address)?,
        crate::routes::xml(login)?
    ))
}

/// The login names of a site's administrators, in lower case, and whether
/// the administration counted them. A part of them is an error.
async fn administrators(
    env: &mut Env,
    session: &Session,
    id: Uuid,
) -> Result<(BTreeSet<String>, bool)> {
    let (sent, short, counted) =
        admin::site_administrators(&session.transport, id, &mut env.stderr).await?;
    let read: Vec<Administrator> = sent.iter().filter_map(Administrator::read).collect();
    if let Some(short) = short {
        return Err(SpoError::message(short));
    }
    if read.is_empty() || read.len() < sent.len() {
        return Err(SpoError::message(
            "SharePoint did not send the administrators in the form this tool knows",
        ));
    }
    // The count is judged against what was sent, before a login name that
    // came twice becomes one: such an entry may stand where another should be.
    let logins: BTreeSet<String> = read.iter().map(|one| one.login.to_lowercase()).collect();
    let counted = crate::http::total_agrees(counted, sent.len(), logins.len());
    Ok((logins, counted))
}

/// What the site itself says about somebody who was taken away from its
/// administrators: the one entry with `user` as its number, or else whoever
/// has the login name among the people of the site. Only the first is a
/// question that a 404 answers: without a number, a 404 is about the site.
/// `was_let_in`: the site called this very account an administrator just
/// before the request, so that being shut out now is an answer too. `shut` is
/// what to say when the site refuses the question for want of access.
async fn asked_alone(
    env: &mut Env,
    session: &Session,
    web: &Place,
    user: Option<u32>,
    login: &str,
    was_let_in: bool,
    shut: &str,
) -> Asked {
    let transport = &session.transport;
    // Not for a demand to sign in again.
    let explained = |error: SpoError| match error.kind() {
        Some(ErrorKind::AccessDenied) => error.context(shut),
        _ => error,
    };
    let is_them = |one: &Member| {
        one.login
            .as_ref()
            .is_some_and(|name| name.to_lowercase() == login.to_lowercase())
    };
    let found = match user {
        Some(user) => match rest::site_user_by_id(transport, web, user, &mut env.stderr).await {
            Ok(value) => Some(Member::read(&value)).filter(|one| one.id == Some(user)),
            Err(error) => return Asked::refused(&explained(error), GoneCode::NoSuchUser),
        },
        None => {
            match rest::site_user(transport, web, login, &mut env.stderr).await {
                Ok(listing) if listing.stopped.is_some() => {
                    return Asked::unclear(&listing.stopped.unwrap_or_default())
                }
                Ok(listing) => {
                    let mut same = listing.items.iter().map(Member::read).filter(is_them);
                    match (same.next(), same.next()) {
                        (None, _) => return Asked::unclear(
                            "the site does not show them among its people, and that list has no \
                             total either",
                        ),
                        (one, None) => one,
                        (_, Some(_)) => None,
                    }
                }
                Err(error) if was_let_in => return Asked::shut_out(&explained(error)),
                Err(error) => return Asked::failed(&explained(error)),
            }
        }
    };
    match found.filter(is_them).and_then(|one| one.site_admin) {
        Some(true) => Asked::There,
        Some(false) => Asked::Without,
        None => Asked::unclear(
            "the site's answer did not say plainly whether they are an administrator",
        ),
    }
}

/// Whether the site calls the account that is signed in an administrator of
/// it, under this login name. A question that fails is not a yes.
async fn calls_me_administrator(
    env: &mut Env,
    session: &Session,
    web: &Place,
    login: &str,
) -> bool {
    match rest::current_user(&session.transport, web, &mut env.stderr).await {
        Ok(me) => {
            let me = Member::read(&me);
            me.site_admin == Some(true) && me.login.is_some_and(|name| name.to_lowercase() == login)
        }
        Err(_) => false,
    }
}

/// The number of an administrator among the users that the site itself keeps.
/// It has them after their account is gone (Observed).
async fn own_entry(env: &mut Env, session: &Session, web: &Place, login: &str) -> Result<u32> {
    let listing = rest::site_admins(&session.transport, web, &mut env.stderr)
        .await
        .map_err(|error| {
            error.context(
                "nothing was sent, because the site did not show its own administrators. Only one \
                 of them can use --gone: 'spo admin site admin add SITE --me' makes you one",
            )
        })?;
    if let Some(short) = listing.stopped {
        return Err(SpoError::message(short));
    }
    let mut known: Vec<(u32, String)> = Vec::new();
    for one in listing.items.iter().map(Member::read) {
        let (Some(id), Some(name), Some(true)) = (one.id, one.login, one.site_admin) else {
            return refuse("the site did not send its administrators in the form this tool knows");
        };
        let name = name.to_lowercase();
        if known
            .iter()
            .any(|(other, with)| *other == id || *with == name)
        {
            return refuse("the site sent one administrator twice, or two with the same number");
        }
        known.push((id, name));
    }
    let Some((id, _)) = known.iter().find(|(_, name)| name == login) else {
        return refuse("the site itself does not show them among its administrators");
    };
    if known.len() == 1 {
        return refuse("the site itself shows no other administrator");
    }
    Ok(*id)
}

/// A site in the administration, or `None` if it says that there is none.
async fn find(env: &mut Env, session: &Session, address: &str) -> Result<Option<(Uuid, Value)>> {
    match admin::site(&session.transport, address, &mut env.stderr).await {
        Ok(found) => Ok(Some(found)),
        Err(error) if error.is_no_site() => Ok(None),
        Err(error) => Err(error),
    }
}

fn same_address(one: &str, other: &str) -> bool {
    let plain = |text: &str| text.trim_end_matches('/').to_lowercase();
    plain(one) == plain(other)
}

/// The deleted sites with this address, newest first as SharePoint sent them,
/// and why there may be more.
async fn deleted_at(
    env: &mut Env,
    session: &Session,
    address: &str,
) -> Result<(Vec<Value>, Option<String>)> {
    let (all, mut short) = admin::deleted_sites(&session.transport, &mut env.stderr).await?;
    let nameless = all.iter().filter(|site| deleted_site(site).is_none());
    let nameless = nameless.count();
    if nameless > 0 && short.is_none() {
        short = Some(format!("{nameless} deleted sites came without an address"));
    }
    let here = all
        .iter()
        .filter_map(deleted_site)
        .map(|(site, _)| site)
        .filter(|site| text(site, &["webUrl"]).is_some_and(|url| same_address(&url, address)))
        .collect();
    Ok((here, short))
}

/// Refuses a locked site for what SharePoint does not do there (Observed with
/// both locks).
pub(super) fn unlocked(shown: &Value, rule: &str) -> Result<()> {
    match text(shown, &["lockState"]) {
        Some(lock) if lock != "Unlock" => refuse(&format!(
            "the site is locked ({}), and SharePoint {rule}. Unlock it with 'spo admin site set'",
            sanitize(&lock)
        )),
        _ => Ok(()),
    }
}

/// What a plan says when it stops because something moved under it.
pub(super) const CHANGED: &str =
    "the site has changed since the plan was made. Look at it, then run the command again";

pub(super) fn nothing_sent(error: SpoError) -> SpoError {
    error.context("nothing was sent, because the site could not be read again")
}

pub(super) fn word(value: &Value) -> String {
    match value {
        Value::Null => "nothing".to_owned(),
        Value::String(text) => text.clone(),
        Value::Array(items) => match items.as_slice() {
            [] => "an empty list".to_owned(),
            items => items.iter().map(word).collect::<Vec<_>>().join(", "),
        },
        other => other.to_string(),
    }
}

impl Run<'_> {
    async fn site_admin(
        &self,
        env: &mut Env,
        typed: &Typed,
        who: Option<Who>,
        change: AdminChange,
    ) -> Result<Outcome> {
        let session = self.session;
        let add = change == AdminChange::Add;
        let gone = change == AdminChange::RemoveGone;
        let myself = who.is_none();
        let who = match who {
            Some(who) => who,
            None if session.credential.is_app() => {
                return refuse("--me is for a person, and an app is signed in")
            }
            None => Who::parse(&session.account.email)?,
        };
        let address = super::site::place(session, typed)?.address(session.hosts()?);
        let (id, site) = look(env, session, typed).await?;
        let (shown, _) = site_json(&site);
        unlocked(&shown, "changes no administrators of a locked site")?;
        let (before, _) = administrators(env, session, id)
            .await
            .map_err(|error| error.context("nothing was sent"))?;
        let login = who.login.to_lowercase();
        if add == before.contains(&login) {
            if add {
                return Err(SpoError::AlreadyExists(format!(
                    "nothing was sent, because {} is an administrator of the site already",
                    sanitize(&who.login)
                )));
            }
            return refuse(
                "that person or group is not among the administrators of the site. 'spo admin site \
                 admins' shows their login names",
            );
        }
        if !add && before.len() == 1 {
            return refuse("it is the only administrator of the site. Add another one first");
        }
        let command = match change {
            AdminChange::Add => ADMIN_ADD,
            AdminChange::Remove => ADMIN_REMOVE,
            AdminChange::RemoveGone => ADMIN_REMOVE_GONE,
        }
        .command;
        let web = super::site::place(session, typed)?;
        let entry = if gone {
            Some(own_entry(env, session, &web, &login).await?)
        } else {
            None
        };
        let back = if add { "remove" } else { "add" };
        let shell = who.login.replace('\'', "'\\''");
        let effects = vec![
            if add {
                format!("Makes {} an administrator of {address}", who.login)
            } else {
                format!(
                    "Takes {} away from the administrators of {address}",
                    who.login
                )
            },
            if add {
                "They get full control of everything in the site".to_owned()
            } else {
                "They keep the access that they have in any other way".to_owned()
            },
            format!(
                "Administrators now: {}",
                before.iter().cloned().collect::<Vec<_>>().join(", ")
            ),
            if gone {
                "This cannot be undone while SharePoint does not find the account: it adds nobody \
                 whom it does not find"
                    .to_owned()
            } else {
                format!("To undo it: spo admin site admin {back} {address} '{shell}'")
            },
        ];
        let mut warnings = Vec::new();
        if !who.stands_for_a_person() {
            warnings.push(
                "this login name does not look like one person's. It counts for everybody it stands \
                 for"
                    .to_owned(),
            );
        }
        // Also when the account is named without --me.
        let own =
            Who::parse(&session.account.email).is_ok_and(|me| me.login.to_lowercase() == login);
        let leaving = own && !add;
        if leaving {
            warnings.push("this is the account that you are signed in with".to_owned());
        }
        if text(&site, &["OwnerLoginName"]).is_some_and(|owner| owner.to_lowercase() == login)
            && !add
        {
            warnings.push("the administration names them as the owner of the site".to_owned());
        }
        let plan = WritePlan::new(
            session,
            PlanInput {
                command,
                route: match entry {
                    Some(user) => WriteRoute::ChangeUser {
                        web: web.clone(),
                        user,
                    },
                    None => WriteRoute::SetSiteAdmin,
                },
                body: match entry {
                    Some(_) => json!({"IsSiteAdmin": false}),
                    None => set_site_admin(&address, &who.login, add)?.into(),
                },
                if_match: None,
                version: Some(stand_in(&json!([id.to_string(), before, entry]))),
                content: None,
                effects,
                warnings,
                preflight: vec![format!(
                    "SharePoint listed {} administrators of the site",
                    before.len()
                )],
            },
        )?;
        // Whether the site called this account an administrator just before it
        // takes itself away.
        let mut was_let_in = false;
        let again = async |env: &mut Env| {
            let (now, _) = look(env, session, typed).await.map_err(nothing_sent)?;
            let (admins, _) = administrators(env, session, now)
                .await
                .map_err(nothing_sent)?;
            let same = match entry {
                Some(user) => own_entry(env, session, &web, &login).await? == user,
                None => true,
            };
            if now != id || admins != before || !same {
                return refuse(CHANGED);
            }
            if leaving {
                was_let_in = calls_me_administrator(env, session, &web, &login).await;
            }
            Ok(())
        };
        let sent = match safety::begin_after(env, self.options, session, self.approval, plan, again)
            .await
            .map_err(|error| {
                if change == AdminChange::Remove && !myself && error.is_unknown_person() {
                    error.context(
                        "nothing was changed. They are an administrator of the site, but \
                         SharePoint does not find their account, so it was probably deleted or \
                         disabled. Run the command again with --gone",
                    )
                } else {
                    error
                }
            })? {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let after = administrators(env, session, id).await;
        let counted = after.as_ref().is_ok_and(|(_, counted)| *counted);
        let after = after.map(|(all, _)| all);
        let mut wanted = before.clone();
        if add {
            wanted.insert(login.clone());
        } else {
            wanted.remove(&login);
        }
        // Somebody who was taken away and is not in the administration's list
        // is asked for at the site itself: that list has no total, so it does
        // not show that they are gone.
        let removal = match &after {
            Ok(now) if !add && *now == wanted => {
                let shut = format!(
                    "a site does not answer an account that may not open it{} ('spo admin site \
                     admins {address}' shows who is listed now)",
                    if leaving {
                        ", which is expected after you took yourself away"
                    } else {
                        ""
                    }
                );
                let who = &who.login;
                let asked = asked_alone(env, session, &web, entry, who, was_let_in, &shut).await;
                let removal = Removal { asked, counted };
                let line = removal.told("them at the site");
                session.transport.note(&mut env.stderr, &line);
                Some(removal)
            }
            _ => None,
        };
        let check = match (&after, &removal) {
            (Err(error), _) => not_read(&sent.answer, error),
            (Ok(_), Some(removal)) => {
                let words = RemovalWords {
                    it: "them",
                    list_lacks: "the administrators that SharePoint listed no longer include them",
                    gone: "they are no administrator of the site",
                    there: "the site still calls them an administrator",
                };
                let accepted = matches!(sent.answer, WriteAnswer::Accepted(_));
                removal.check(&taken(&sent.answer), accepted, &words)
            }
            (Ok(after), None) => {
                let mut wrong = Vec::new();
                if after.contains(&login) != add {
                    let now = if add { "not among" } else { "still among" };
                    wrong.push(format!("they are {now} the administrators"));
                }
                let mut others: Vec<String> = wanted
                    .symmetric_difference(after)
                    .filter(|other| **other != login)
                    .cloned()
                    .collect();
                if !others.is_empty() {
                    others.sort();
                    wrong.push(format!(
                        "other administrators have changed too: {}",
                        others.join(", ")
                    ));
                }
                judge(&sent.answer, &wrong)
            }
        };
        let after: Vec<String> = after.map_or_else(|_| Vec::new(), |all| all.into_iter().collect());
        let fields = vec![
            ("Site", address.clone()),
            (
                if check != Check::Verified {
                    "Target"
                } else if add {
                    "Added"
                } else {
                    "Removed"
                },
                who.login.clone(),
            ),
            ("Administrators", after.join(", ")),
        ];
        let mut result = json!({
            "webUrl": address,
            "loginName": who.login,
            "signedInAccount": own,
            "administrators": after,
        });
        if let Some(removal) = &removal {
            result["removal"] = removal.to_json();
        }
        safety::report(env, self.options, sent, &check, Some(result), fields)
    }

    async fn site_set(&self, env: &mut Env, typed: &Typed, args: &SiteSetArgs) -> Result<Outcome> {
        let session = self.session;
        let address = super::site::place(session, typed)?.address(session.hosts()?);
        let (id, site) = settled(env, session, typed).await?;
        let (before, _) = site_json(&site);
        if text(&before, &["status"]).as_deref() != Some("Active") {
            return refuse(
                "the site is not active: SharePoint may still be busy with an earlier change. Look \
                 with 'spo admin site get' and try again",
            );
        }
        // The name that is shown, the property, and its value.
        let mut changes: Vec<(&'static str, &'static str, Value)> = Vec::new();
        if let Some(sharing) = args.sharing {
            changes.push(("sharing", "SharingCapability", sharing.number().into()));
        }
        if let Some(lock) = args.lock {
            changes.push(("lockState", "LockState", lock.state().into()));
        }
        // As text: SharePoint refuses a number here (Observed).
        for (name, property, megabytes) in [
            (
                "storageLimitMegabytes",
                "StorageMaximumLevel",
                args.storage_limit_mb,
            ),
            (
                "storageWarningMegabytes",
                "StorageWarningLevel",
                args.storage_warning_mb,
            ),
        ] {
            if let Some(megabytes) = megabytes {
                changes.push((name, property, megabytes.to_string().into()));
            }
        }
        // SharePoint took these here from an app, two and four in one
        // request (Observed).
        if let Some(kind) = args.default_link_type {
            let number = kind.number().into();
            changes.push(("defaultSharingLinkType", "DefaultSharingLinkType", number));
        }
        if let Some(permission) = args.default_link_permission {
            let number = permission.number().into();
            changes.push(("defaultLinkPermission", "DefaultLinkPermission", number));
        }
        if let Some(switch) = args.default_link_existing_access {
            changes.push((
                "defaultLinkToExistingAccess",
                "DefaultLinkToExistingAccess",
                (switch == Switch::On).into(),
            ));
        }
        if let Some(links) = args.company_wide_links {
            changes.push((
                "disableCompanyWideSharingLinks",
                "DisableCompanyWideSharingLinks",
                links.number().into(),
            ));
        }
        let links_asked: Vec<&'static str> = changes
            .iter()
            .map(|(name, _, _)| *name)
            .filter(|name| is_link_setting(name))
            .collect();
        let mut asked = Map::new();
        for (_, property, value) in &changes {
            asked.insert((*property).to_owned(), value.clone());
        }
        let (wanted, _) = site_json(&Value::Object(asked.clone()));
        if let Some((name, _, _)) = changes
            .iter()
            .find(|(name, _, _)| at(&before, name).is_null())
        {
            return refuse(&format!(
                "SharePoint did not say what the site has now for {name}"
            ));
        }
        changes.retain(|(name, _, _)| at(&before, name) != at(&wanted, name));
        if changes.is_empty() {
            return Err(SpoError::AlreadyExists(
                "nothing was sent, because the site is set like that already".to_owned(),
            ));
        }
        let body: Map<String, Value> = changes
            .iter()
            .map(|(_, property, value)| ((*property).to_owned(), value.clone()))
            .collect();
        let mut effects = vec![format!("Changes {address} for everybody who uses it")];
        let mut warnings = Vec::new();
        for (name, _, value) in &changes {
            effects.push(format!(
                "{name}: {} -> {}",
                said(name, at(&before, name)),
                said(name, at(&wanted, name))
            ));
            match (*name, value.as_str(), value.as_i64()) {
                ("lockState", Some("NoAccess"), _) => warnings.push(
                    "nobody will be able to open the site, its administrators included".to_owned(),
                ),
                ("lockState", Some("ReadOnly"), _) => {
                    warnings.push("nobody will be able to change anything in the site".to_owned());
                }
                ("sharing", _, Some(0)) => warnings.push(
                    "people outside the organisation may lose the access that they have".to_owned(),
                ),
                ("sharing", _, Some(2)) => warnings.push(
                    "links that open for anyone, without signing in, will be possible".to_owned(),
                ),
                _ => {}
            }
        }
        let names: Vec<&str> = changes.iter().map(|(name, _, _)| *name).collect();
        // The site as the request would leave it.
        let mut will = site.clone();
        for (property, value) in &body {
            will[property.as_str()] = value.clone();
        }
        let (will_be, _) = site_json(&will);
        let (said_too, warned) = link_words(&names, &before, &will_be, capability(&will));
        effects.extend(said_too);
        warnings.extend(warned);
        effects.push(format!("To undo it: {}", undo(&address, &changes, &site)));
        // What the plan stands on: the values that it changes, and for a
        // setting for sharing links everything that its sentences rest on,
        // changed or not. The other options keep the digest that they had.
        let with_links = names.iter().any(|name| is_link_setting(name));
        let seen = |now: &Value| -> Value {
            let (site, _) = site_json(now);
            let mut all: Vec<Value> = changes
                .iter()
                .map(|(name, _, _)| at(&site, name).clone())
                .collect();
            if with_links {
                all.push(json!([capability(now), site["sharingDefaults"]]));
            }
            all.into()
        };
        let state = seen(&site);
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: SITE_SET.command,
                route: WriteRoute::ChangeSite { site: id },
                body: Value::Object(body),
                if_match: None,
                version: Some(stand_in(&json!([address, state]))),
                content: None,
                effects,
                warnings,
                preflight: vec!["the site is there and active".to_owned()],
            },
        )?
        .affects_everyone(&address);
        let again = async |env: &mut Env| {
            let (now, site) = settled(env, session, typed).await.map_err(nothing_sent)?;
            let active = text(&site, &["Status"]).as_deref() == Some("Active");
            if now == id && active && seen(&site) == state {
                Ok(())
            } else {
                refuse(CHANGED)
            }
        };
        let sent = match safety::begin_after(env, self.options, session, self.approval, plan, again)
            .await?
        {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let (check, after) = match look(env, session, typed).await {
            Err(error) => (not_read(&sent.answer, &error), Value::Null),
            Ok((now, _)) if now != id => (
                Check::Unverified(format!(
                    "{}, but another site has the address now",
                    taken(&sent.answer)
                )),
                Value::Null,
            ),
            Ok((_, site)) => {
                let (after, _) = site_json(&site);
                // Only what was sent is judged. What SharePoint did not
                // send, or sent in a form that cannot be read, is not known.
                let sent_names = || changes.iter().map(|(name, _, _)| *name);
                let unread: Vec<&str> = sent_names()
                    .filter(|name| at(&after, name).is_null())
                    .collect();
                let differs = |name: &str| {
                    !at(&after, name).is_null() && at(&after, name) != at(&wanted, name)
                };
                let mut wrong: Vec<String> = sent_names()
                    .filter(|name| differs(name))
                    .map(|name| format!("{name} is {}", said(name, at(&after, name))))
                    .collect();
                if sent_names().any(|name| is_link_setting(name) && differs(name)) {
                    wrong.push(
                        "when it was tried, SharePoint showed a new setting for sharing links at \
                         once. Look with 'spo admin site get' before you run the command again: it \
                         sends nothing if the site is as asked by then"
                            .to_owned(),
                    );
                }
                if wrong.iter().any(|name| name.starts_with("storage")) {
                    wrong.push(
                        "SharePoint takes no notice of a limit while the tenant manages the storage \
                         of its sites by itself (isSitesStorageLimitAutomatic in 'spo admin settings \
                         get')"
                            .to_owned(),
                    );
                }
                let check = if unread.is_empty() {
                    judge(&sent.answer, &wrong)
                } else {
                    let mut reason = format!(
                        "{}, but SharePoint did not say afterwards what the site has for {}, or \
                         said it in a form that this tool cannot read",
                        taken(&sent.answer),
                        unread.join(", ")
                    );
                    for one in &wrong {
                        reason.push_str("; ");
                        reason.push_str(one);
                    }
                    Check::Unverified(reason)
                };
                (check, after)
            }
        };
        let now = |name: &str| {
            if after.is_null() {
                String::new()
            } else {
                word(&after[name])
            }
        };
        let mut fields = vec![
            ("Site", address),
            ("Sharing outside", now("sharing")),
            ("Lock", now("lockState")),
            ("Storage limit", now("storageLimitMegabytes")),
            ("Storage warning", now("storageWarningMegabytes")),
        ];
        // What was asked about, as `admin site get` calls it. `before` and
        // `after` have every setting for sharing links in `sharingDefaults`,
        // as SharePoint sent it.
        for (name, label) in [
            ("defaultSharingLinkType", "Default link type"),
            ("defaultLinkPermission", "Default link permission"),
            (
                "defaultLinkToExistingAccess",
                "Default link to existing access",
            ),
            (
                "disableCompanyWideSharingLinks",
                "Organisation links disabled",
            ),
        ] {
            if links_asked.contains(&name) {
                let value = at(&after, name);
                let shown = if value.is_null() {
                    String::new()
                } else {
                    said(name, value)
                };
                fields.push((label, shown));
            }
        }
        let result = json!({"before": before, "after": after});
        safety::report(env, self.options, sent, &check, Some(result), fields)
    }

    async fn create(
        &self,
        env: &mut Env,
        typed: &Typed,
        owner: Option<String>,
        args: &SiteCreateArgs,
    ) -> Result<Outcome> {
        let session = self.session;
        let place = super::site::place(session, typed)?;
        let segments: Vec<&str> = place.path.segments().collect();
        let known = matches!(segments.as_slice(), ["sites" | "teams", name] if !name.is_empty());
        if place.resource != Resource::Tenant || !known {
            return refuse(
                "a new site is at /sites/<name> or /teams/<name> of the tenant's own host",
            );
        }
        let owner = match owner {
            Some(owner) => owner,
            None if session.credential.is_app() => {
                return refuse("an app cannot own a site. Name somebody with --owner")
            }
            None => session.account.email.clone(),
        };
        let address = place.address(session.hosts()?);
        free(env, session, &address).await?;
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: SITE_CREATE.command,
                route: WriteRoute::CreateSite,
                body: json!({"request": {
                    "Title": args.title,
                    "Url": address,
                    "Lcid": args.language,
                    "ShareByEmailEnabled": false,
                    "WebTemplate": args.template.name(),
                    "Owner": owner,
                }}),
                if_match: None,
                version: None,
                content: None,
                effects: vec![
                    format!("Creates the site \"{}\" at {address}", args.title),
                    format!("Its owner is {owner}"),
                    "Its sharing starts as the tenant sets it for new sites".to_owned(),
                    format!("To undo it: spo admin site delete {address}"),
                ],
                warnings: Vec::new(),
                preflight: vec!["neither a site nor a deleted site has that address".to_owned()],
            },
        )?;
        let again = async |env: &mut Env| free(env, session, &address).await;
        let sent = match safety::begin_after(env, self.options, session, self.approval, plan, again)
            .await?
        {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        // 3 is a failure (Docs), with HTTP 200 and no address (Observed).
        let said = match &sent.answer {
            WriteAnswer::Accepted(value) => value.clone(),
            WriteAnswer::Unclear(_) => Value::Null,
        };
        let failed = said["SiteStatus"].as_i64() == Some(3);
        let found = if failed {
            find(env, session, &address).await
        } else {
            appear(env, session, &address).await
        };
        let check = match &found {
            Err(error) => not_read(&sent.answer, error),
            Ok(None) if failed => Check::Different(
                "SharePoint answered that it could not make the site, and it is not there".into(),
            ),
            Ok(None) => judge(&sent.answer, &["the site is not there yet".to_owned()]),
            Ok(Some((id, site))) => {
                let owned = text(site, &["OwnerLoginName"]).is_some_and(|login| {
                    let ending = format!("|{}", owner.to_lowercase());
                    login.to_lowercase().ends_with(&ending)
                });
                let language = text(site, &["Lcid"])
                    .or_else(|| site["Lcid"].as_u64().map(|number| number.to_string()))
                    .is_some_and(|number| number == args.language.to_string());
                let (site, _) = site_json(site);
                let mut wrong = Vec::new();
                if !owned {
                    wrong.push(format!("its owner is {}", word(&site["owner"])));
                }
                if !language {
                    wrong.push("it is in another language".to_owned());
                }
                if site["status"] != "Active" {
                    wrong.push(NOT_READY.to_owned());
                }
                let same_id = text(&said, &["SiteId"])
                    .and_then(|said| Uuid::parse_str(&said).ok())
                    .is_some_and(|said| said == *id);
                if !same_id && matches!(sent.answer, WriteAnswer::Accepted(_)) {
                    wrong.push("the site there may be another one than it made".to_owned());
                }
                for (name, asked) in [
                    ("title", args.title.as_str()),
                    ("template", args.template.name()),
                ] {
                    if text(&site, &[name]).as_deref() != Some(asked) {
                        wrong.push(format!("its {name} is {}", word(&site[name])));
                    }
                }
                judge(&sent.answer, &wrong)
            }
        };
        let shown = match &found {
            Ok(Some((_, site))) => site_json(site).0,
            _ => Value::Null,
        };
        let now = |name: &str| text(&shown, &[name]).unwrap_or_default();
        let fields = vec![
            ("Site", address),
            ("Title", now("title")),
            ("Id", now("id")),
            ("Template", now("template")),
            ("Owner", now("owner")),
            ("Sharing outside", now("sharing")),
        ];
        safety::report(env, self.options, sent, &check, Some(shown), fields)
    }

    async fn delete_site(&self, env: &mut Env, typed: &Typed) -> Result<Outcome> {
        let session = self.session;
        let place = super::site::place(session, typed)?;
        let address = place.address(session.hosts()?);
        if place.resource != Resource::Tenant || place.path.is_root() {
            return refuse("spo does not delete the root site or a OneDrive");
        }
        let (id, site) = look(env, session, typed).await?;
        let (shown, _) = site_json(&site);
        let plain = |site: &Value| -> Result<()> {
            // Zeros mean "no group". Nothing at all does not.
            let text_of_id = site["GroupId"].as_str().is_some_and(|id| !id.is_empty());
            let (site, odd) = site_json(site);
            // Nothing is taken for "no group" that could not be read.
            let known = ["teamsConnected", "teamsChannelConnected", "isHubSite"];
            let told = text_of_id && known.iter().all(|name| !site[*name].is_null());
            // A default for sharing that could not be read says nothing about a group.
            let odd = odd.iter().any(|name| !name.contains("Link"));
            if odd || !told {
                return refuse(
                    "SharePoint did not say clearly whether the site belongs to a group, a team or \
                     a hub",
                );
            }
            if !site["groupId"].is_null()
                || site["teamsConnected"] == true
                || site["teamsChannelConnected"] == true
            {
                return refuse(
                    "the site belongs to a Microsoft 365 group or a team, which has more than the \
                     site: a mailbox, a calendar, its people. Delete the group where it is managed, \
                     and its site goes with it",
                );
            }
            if site["isHubSite"] == true {
                return refuse(
                    "the site is a hub, and other sites may depend on it. End the hub in the \
                     SharePoint admin center first",
                );
            }
            Ok(())
        };
        plain(&site)?;
        unlocked(&shown, "deletes no locked site")?;
        let title = text(&shown, &["title"]).unwrap_or_default();
        let used = word(&shown["storageUsedMegabytes"]);
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: SITE_DELETE.command,
                route: WriteRoute::DeleteSite,
                body: json!({"siteUrl": address}),
                if_match: None,
                version: Some(stand_in(&json!([
                    id.to_string(),
                    shown["title"],
                    shown["lastContentModified"]
                ]))),
                content: None,
                effects: vec![
                    format!("Deletes the site \"{title}\" at {address}, for everybody"),
                    format!("With everything in it: {used} MB, and its subsites"),
                    "It is not connected to a Microsoft 365 group, so no group is touched"
                        .to_owned(),
                    "Deleted sites are kept for 93 days".to_owned(),
                    format!("To undo it: spo admin deleted-site restore {address}"),
                ],
                warnings: (site["HasHolds"] == true)
                    .then(|| {
                        "something holds the content of the site, such as a retention policy. \
                         SharePoint should then refuse to delete it"
                            .to_owned()
                    })
                    .into_iter()
                    .collect(),
                preflight: vec!["the site is there, and has no group, team or hub".to_owned()],
            },
        )?
        .affects_everyone(&address);
        let again = async |env: &mut Env| {
            let (now, then) = look(env, session, typed).await.map_err(nothing_sent)?;
            plain(&then)?;
            let (then, _) = site_json(&then);
            unlocked(&then, "deletes no locked site")?;
            let same = ["title", "lastContentModified"]
                .iter()
                .all(|name| then[*name] == shown[*name]);
            if now == id && same {
                Ok(())
            } else {
                refuse(CHANGED)
            }
        };
        let sent = match safety::begin_after(env, self.options, session, self.approval, plan, again)
            .await?
        {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let there = find(env, session, &address).await;
        let kept = deleted_at(env, session, &address).await;
        let entry = kept.as_ref().ok().and_then(|(sites, _)| {
            sites
                .iter()
                .find(|site| text(site, &["id"]).as_deref() == Some(&id.to_string()))
                .cloned()
        });
        let check = match (&there, &kept) {
            (Err(error), _) | (_, Err(error)) => not_read(&sent.answer, error),
            (Ok(there), Ok(_)) => {
                let mut wrong = Vec::new();
                if there.is_some() {
                    wrong.push("a site is still there".to_owned());
                }
                if entry.is_none() {
                    wrong.push("it is not among the deleted sites".to_owned());
                }
                judge(&sent.answer, &wrong)
            }
        };
        let entry = entry.unwrap_or_default();
        let fields = vec![
            ("Site", address.clone()),
            ("Days left", word(&entry["daysRemaining"])),
            ("Microsoft 365 group", "none".to_owned()),
        ];
        let result = json!({
            "webUrl": address,
            "id": id.to_string(),
            "deletedSite": entry,
            "group": {"id": null, "state": "none"},
        });
        safety::report(env, self.options, sent, &check, Some(result), fields)
    }

    async fn restore_site(&self, env: &mut Env, typed: &Typed) -> Result<Outcome> {
        let session = self.session;
        let address = super::site::place(session, typed)?.address(session.hosts()?);
        let taken = |site: &Option<_>| -> Result<()> {
            if site.is_some() {
                return refuse("there is a site at that address now");
            }
            Ok(())
        };
        let (sites, short) = deleted_at(env, session, &address).await?;
        let entry = match sites.as_slice() {
            // Only its address can be sent, so a second one must not be hidden.
            [_] if short.is_some() => {
                return refuse(&format!(
                    "another deleted site may have that address: {}",
                    short.unwrap_or_default()
                ))
            }
            [one] => one.clone(),
            [] => {
                return refuse(&match short {
                    Some(short) => {
                        format!("no deleted site with that address was found, and {short}")
                    }
                    None => "there is no deleted site with that address. 'spo admin deleted-site \
                             list' shows them"
                        .to_owned(),
                })
            }
            _ => return refuse(
                "several deleted sites have that address, and spo cannot tell SharePoint which \
                     one to bring back. Use the SharePoint admin center",
            ),
        };
        let Some(id) = text(&entry, &["id"]) else {
            return refuse("SharePoint did not give the id of the deleted site");
        };
        taken(&find(env, session, &address).await?)?;
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: SITE_RESTORE.command,
                route: WriteRoute::RestoreSite,
                body: json!({"siteUrl": address}),
                if_match: None,
                version: Some(stand_in(&json!([id, entry["deletedAt"]]))),
                content: None,
                effects: vec![
                    format!("Brings back the site at {address}, with everything in it"),
                    "Whoever had access when it was deleted has it again".to_owned(),
                    "A Microsoft 365 group is not brought back with it".to_owned(),
                    format!(
                        "To undo it: spo admin site delete {address}. That refuses a site which \
                         belongs to a group"
                    ),
                ],
                warnings: Vec::new(),
                preflight: vec![
                    format!("it was deleted at {}", word(&entry["deletedAt"])),
                    "no site has that address now".to_owned(),
                ],
            },
        )?;
        let again = async |env: &mut Env| {
            let (sites, short) = deleted_at(env, session, &address)
                .await
                .map_err(nothing_sent)?;
            taken(&find(env, session, &address).await.map_err(nothing_sent)?)?;
            match sites.as_slice() {
                _ if short.is_some() => refuse(&format!(
                    "another deleted site may have that address: {}",
                    short.unwrap_or_default()
                )),
                [one] if one["id"] == entry["id"] && one["deletedAt"] == entry["deletedAt"] => {
                    Ok(())
                }
                _ => refuse("the deleted site has changed since the plan was made"),
            }
        };
        let sent = match safety::begin_after(env, self.options, session, self.approval, plan, again)
            .await?
        {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let found = appear(env, session, &address).await;
        let check = match &found {
            Err(error) => not_read(&sent.answer, error),
            Ok(None) => judge(&sent.answer, &["the site is not there yet".to_owned()]),
            Ok(Some((now, _))) if now.to_string() != id => {
                judge(&sent.answer, &["another site is there".to_owned()])
            }
            Ok(Some((_, site))) if text(site, &["Status"]).as_deref() != Some("Active") => {
                judge(&sent.answer, &[NOT_READY.to_owned()])
            }
            Ok(Some(_)) => judge(&sent.answer, &[]),
        };
        let shown = match &found {
            Ok(Some((_, site))) => site_json(site).0,
            _ => Value::Null,
        };
        // The site and its group are two things (m365#3186).
        let group = text(&shown, &["groupId"]);
        let state = match (&group, shown.is_null()) {
            (_, true) => "not known",
            (None, _) => "none",
            (Some(_), _) => "not checked",
        };
        let fields = vec![
            ("Site", address),
            ("Title", text(&shown, &["title"]).unwrap_or_default()),
            ("Id", text(&shown, &["id"]).unwrap_or_default()),
            (
                "Microsoft 365 group",
                match &group {
                    Some(group) => format!(
                        "{group}, not checked: a deleted group is restored in Microsoft Entra, \
                         within 30 days"
                    ),
                    None => state.to_owned(),
                },
            ),
        ];
        let result = json!({"site": shown, "group": {"id": group, "state": state}});
        safety::report(env, self.options, sent, &check, Some(result), fields)
    }

    async fn settings(&self, env: &mut Env, settings: &[(&'static str, Value)]) -> Result<Outcome> {
        let session = self.session;
        let before = graph::tenant_settings(&session.transport, &mut env.stderr).await?;
        let changes: Vec<&(&'static str, Value)> = settings
            .iter()
            .filter(|(name, value)| !same_setting(&before[*name], value))
            .collect();
        if changes.is_empty() {
            return Err(SpoError::AlreadyExists(
                "nothing was sent, because the tenant is set like that already".to_owned(),
            ));
        }
        let body: Map<String, Value> = changes
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect();
        let mut effects = vec!["Changes settings of the whole tenant".to_owned()];
        effects.extend(
            changes.iter().map(|(name, value)| {
                format!("{name}: {} -> {}", word(&before[*name]), word(value))
            }),
        );
        if changes.iter().all(|(name, _)| !before[*name].is_null()) {
            let old: Vec<String> = changes
                .iter()
                .map(|(name, _)| {
                    let value = match &before[*name] {
                        Value::Array(items) if items.is_empty() => String::new(),
                        Value::Array(items) => items.iter().map(word).collect::<Vec<_>>().join(","),
                        value => word(value),
                    };
                    format!("--setting '{name}={}'", value.replace('\'', "'\\''"))
                })
                .collect();
            effects.push(format!(
                "To undo it: spo admin settings set {}",
                old.join(" ")
            ));
        }
        let mut warnings = Vec::new();
        if changes.iter().any(|(name, _)| before[*name].is_null()) {
            warnings.push("Microsoft Graph did not say what a setting is now".to_owned());
        }
        if let Some((_, value)) = changes
            .iter()
            .find(|(name, _)| *name == "sharingCapability")
        {
            warnings.push(
                if value == "externalUserAndGuestSharing" {
                    "links that open for anyone, without signing in, will be possible on sites that \
                     allow them"
                } else {
                    "a site cannot allow more than the tenant. People outside the organisation may \
                     lose the access that they have"
                }
                .to_owned(),
            );
        }
        let state: Vec<Value> = changes
            .iter()
            .map(|(name, _)| before[*name].clone())
            .collect();
        // With their names: the body has them in another order.
        let version: Vec<Value> = changes
            .iter()
            .map(|(name, _)| json!([name, before[*name]]))
            .collect();
        let names: Vec<&str> = changes.iter().map(|(name, _)| *name).collect();
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: SETTINGS_SET.command,
                route: WriteRoute::ChangeSettings,
                body: Value::Object(body),
                if_match: None,
                version: Some(stand_in(&json!(version))),
                content: None,
                effects,
                warnings,
                preflight: vec!["the settings of the tenant were read".to_owned()],
            },
        )?
        .affects_everyone(&names.join(" "));
        let again = async |env: &mut Env| {
            let now = graph::tenant_settings(&session.transport, &mut env.stderr)
                .await
                .map_err(|error| {
                    error.context("nothing was sent, because the settings could not be read again")
                })?;
            if names
                .iter()
                .zip(&state)
                .all(|(name, old)| now[*name] == *old)
            {
                Ok(())
            } else {
                refuse("the settings have changed since the plan was made. Run the command again")
            }
        };
        let sent = match safety::begin_after(env, self.options, session, self.approval, plan, again)
            .await?
        {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let after = graph::tenant_settings(&session.transport, &mut env.stderr).await;
        let check = match &after {
            Err(error) => not_read(&sent.answer, error),
            Ok(after) => {
                let wrong: Vec<String> = changes
                    .iter()
                    .filter(|(name, value)| !same_setting(&after[*name], value))
                    .map(|(name, _)| format!("{name} is {}", word(&after[*name])))
                    .collect();
                judge(&sent.answer, &wrong)
            }
        };
        let pick = |all: &Value| -> Value {
            names
                .iter()
                .map(|name| ((*name).to_owned(), all[*name].clone()))
                .collect::<Map<_, _>>()
                .into()
        };
        let after = after.map_or(Value::Null, |after| pick(&after));
        let mut fields = Vec::new();
        for name in &names {
            if !after.is_null() {
                fields.push((*name, word(&after[*name])));
            }
        }
        let result = json!({"before": pick(&before), "after": after});
        safety::report(env, self.options, sent, &check, Some(result), fields)
    }
}

/// Whether a setting has a value. SharePoint may give a list in another
/// order (Assumption).
fn same_setting(now: &Value, wanted: &Value) -> bool {
    match (now, wanted) {
        (Value::Array(now), Value::Array(wanted)) => {
            let set = |all: &[Value]| all.iter().map(word).collect::<BTreeSet<_>>();
            now.len() == wanted.len() && set(now) == set(wanted)
        }
        (now, wanted) => now == wanted,
    }
}

/// What a site may share with people outside, by the administration's
/// number, which can come as text. The one reading of it for the warnings of
/// a plan, its version and the last check before the request.
pub(super) fn capability(site: &Value) -> Option<i64> {
    let sent = &site["SharingCapability"];
    sent.as_i64().or_else(|| sent.as_str()?.parse().ok())
}

/// A setting of a site as `site_json` shows it: one for sharing links is in
/// `sharingDefaults`.
pub(super) fn at<'a>(shown: &'a Value, name: &str) -> &'a Value {
    if is_link_setting(name) {
        &shown["sharingDefaults"][name]
    } else {
        &shown[name]
    }
}

/// A value for a plan. A setting for sharing links is the number or the flag
/// that SharePoint has, with Microsoft's name for it in brackets where one is
/// known.
pub(super) fn said(name: &str, value: &Value) -> String {
    if !is_link_setting(name) {
        return word(value);
    }
    if let Some(on) = value.as_bool() {
        return format!("{on} ({})", if on { "on" } else { "off" });
    }
    let Some(number) = value.as_i64() else {
        return word(value);
    };
    let known = match name {
        "disableCompanyWideSharingLinks" => company_links_name(number),
        name => sharing_name(name, number),
    };
    match known {
        Some(known) => format!("{number} ({known})"),
        None => format!("{number} (number as SharePoint sent it)"),
    }
}

/// What a plan says about new settings for sharing links: lines for what it
/// does, and warnings. `had` is the site as it is and `will` as the request
/// would leave it, both as `site_json` reads them, and `sharing` is what it
/// may then share (`capability`): the plan's version is made of the same
/// readings, so that what changes a warning changes the approval. The
/// warnings are about all the settings together, whichever of them the
/// request names. Nothing is taken for a value that SharePoint did not send.
pub(super) fn link_words(
    names: &[&str],
    had: &Value,
    will: &Value,
    sharing: Option<i64>,
) -> (Vec<String>, Vec<String>) {
    let mut effects = Vec::new();
    let mut warnings = Vec::new();
    let has = |name: &str| names.contains(&name);
    let (kind, permission, existing, company) = (
        "defaultSharingLinkType",
        "defaultLinkPermission",
        "defaultLinkToExistingAccess",
        "disableCompanyWideSharingLinks",
    );
    if !(has(kind) || has(permission) || has(existing) || has(company)) {
        return (effects, warnings);
    }
    let to = |name: &str| at(will, name).as_i64();
    let raw = |key: &str| word(&had["sharingDefaults"][key]);
    let mut warn = |text: &str| warnings.push(text.to_owned());
    if has(kind) || has(permission) || has(existing) {
        effects.push(
            "It changes what people on the site are offered first when they share. They can still \
             choose another kind of link that the site allows"
                .to_owned(),
        );
    }
    // What comes first, said once: a link to existing access goes before the
    // default link type (Docs).
    let kind_to = to(kind);
    if has(kind) || has(existing) {
        let by_kind = match kind_to {
            Some(0) => {
                "new links will be of the kind that the tenant has set by default".to_owned()
            }
            Some(1) => "new links will be for the people that they name by default".to_owned(),
            Some(2) => format!(
                "new links will be for {} by default",
                crate::model::link::ORGANISATION
            ),
            Some(3) => "new links will be for anyone who has the link, without signing in, by \
                        default"
                .to_owned(),
            _ => "which kind of link new links will be by default is not known: SharePoint did \
                  not say what the default link type of the site is, or this tool has no name \
                  for it"
                .to_owned(),
        };
        match at(will, existing).as_bool() {
            Some(true) if has(kind) => warn(
                "people will be offered first a link for those who have access already, which \
                 gives nobody access (defaultLinkToExistingAccess is true): SharePoint puts that \
                 before the default link type, so the new default link type is not what they \
                 are offered first",
            ),
            Some(true) => warn(
                "people will be offered first a link for those who have access already, which \
                 gives nobody access. SharePoint puts that before the default link type",
            ),
            Some(false) if has(kind) => warn(&by_kind),
            Some(false) => warn(&format!(
                "people will no longer be offered first a link for those who have access already: \
                 {by_kind}"
            )),
            None => warn(&format!(
                "{by_kind}, unless the site offers first a link for people who have access \
                 already: SharePoint did not say whether it does"
            )),
        }
    }
    if has(kind) {
        effects.push(format!(
            "Microsoft is replacing DefaultSharingLinkType with DefaultShareLinkScope, which spo \
             does not set. The site has {} there. Which of the two SharePoint follows is not known",
            raw("defaultShareLinkScope")
        ));
    }
    // A default that the site may not allow.
    if kind_to == Some(3) {
        warn(match sharing {
            Some(2) => {
                "the tenant has to allow links for anyone as well as the site. If it does not, \
                 what SharePoint offers first is not known"
            }
            Some(_) => {
                "the site will not allow links for anyone (see 'sharing'), and they are the \
                 default link type. What SharePoint offers first then is not known"
            }
            None => {
                "whether the site allows links for anyone is not known, because SharePoint did \
                 not say what its 'sharing' is. If it does not, what SharePoint offers first is \
                 not known either"
            }
        });
    }
    let company_to = to(company);
    if kind_to == Some(2) {
        match company_to {
            Some(1) => warn(
                "the default link type will be a link for the organisation, and the site will \
                 forbid such links (disableCompanyWideSharingLinks 1, Disabled). What SharePoint \
                 offers first then is not known",
            ),
            Some(_) => {}
            None => warn(
                "the default link type will be a link for the organisation, and whether the \
                 site forbids such links is not known: SharePoint did not say",
            ),
        }
    }
    if has(permission) {
        warn(match to(permission) {
            Some(1) => "new links will let people read by default",
            Some(2) => "new links will let people change things by default",
            _ => "new links will allow what the tenant has set by default",
        });
        effects.push(format!(
            "Microsoft is replacing DefaultLinkPermission with DefaultShareLinkRole, which spo \
             does not set. The site has {} there. Which of the two SharePoint follows is not known",
            raw("defaultShareLinkRole")
        ));
    }
    if has(company) {
        if company_to == Some(1) {
            warn(
                "people on this site can no longer make links for everybody in the organisation. \
                 They may have to name people, at most 50 for a link. Links for the \
                 organisation that exist were seen to stop working within a minute for people \
                 who have no other access, though SharePoint still lists them. Whether they work \
                 again once this is undone is not known: Microsoft's documentation does not say",
            );
        } else {
            warn(
                "the site will no longer forbid links for everybody in the organisation. That \
                 does not promise that people can make them: a part of the site may still not \
                 allow them",
            );
        }
        if at(had, company).as_i64() == Some(0) {
            warn(
                "this cannot be undone with spo: the site has 0 (Unknown) for \
                 disableCompanyWideSharingLinks now, and Microsoft says that this value cannot be \
                 set. Whether 0 means the same for the people of the site as 2 (NotDisabled) is \
                 not known",
            );
        }
    }
    (effects, warnings)
}

/// The command that gives a site the values it had.
fn undo(address: &str, changes: &[(&'static str, &'static str, Value)], site: &Value) -> String {
    let mut command = format!("spo admin site set {address}");
    // What no option puts back.
    let mut lost = "";
    for (name, property, _) in changes {
        let old = &site[*property];
        let number = old.as_i64().or_else(|| old.as_str()?.parse().ok());
        // Microsoft says that 0 cannot be set, and nothing shows that 2 is
        // the same.
        if *name == "disableCompanyWideSharingLinks" && number == Some(0) {
            lost = "disableCompanyWideSharingLinks cannot be put back to 0 (Unknown): no option \
                    sets that value";
            continue;
        }
        let word = |options: &[(&'static str, bool)]| {
            options
                .iter()
                .find(|(_, is)| *is)
                .map(|(word, _)| (*word).to_owned())
        };
        let (option, value) = match *name {
            "sharing" => (
                "--sharing",
                word(&[
                    ("nobody", number == Some(0)),
                    ("guests", number == Some(1)),
                    ("anyone", number == Some(2)),
                    ("existing-guests", number == Some(3)),
                ]),
            ),
            "lockState" => (
                "--lock",
                word(&[
                    ("none", old == "Unlock"),
                    ("read-only", old == "ReadOnly"),
                    ("no-access", old == "NoAccess"),
                ]),
            ),
            "storageLimitMegabytes" => ("--storage-limit-mb", number.map(|n| n.to_string())),
            "defaultSharingLinkType" => (
                "--default-link-type",
                word(&[
                    ("none", number == Some(0)),
                    ("people", number == Some(1)),
                    ("organization", number == Some(2)),
                    ("anyone", number == Some(3)),
                ]),
            ),
            "defaultLinkPermission" => (
                "--default-link-permission",
                word(&[
                    ("none", number == Some(0)),
                    ("view", number == Some(1)),
                    ("edit", number == Some(2)),
                ]),
            ),
            "defaultLinkToExistingAccess" => (
                "--default-link-existing-access",
                word(&[("on", old == true), ("off", old == false)]),
            ),
            "disableCompanyWideSharingLinks" => (
                "--company-wide-links",
                word(&[
                    ("enabled", number == Some(2)),
                    ("disabled", number == Some(1)),
                ]),
            ),
            _ => ("--storage-warning-mb", number.map(|n| n.to_string())),
        };
        match value {
            Some(value) => command.push_str(&format!(" {option} {value}")),
            None => return "in the SharePoint admin center".to_owned(),
        }
    }
    match (lost, changes.len()) {
        ("", _) => command,
        (lost, 1) => format!("not possible. {lost}"),
        (lost, _) => format!("{command}. {lost}"),
    }
}

/// Refuses an address that a site or a deleted site has.
async fn free(env: &mut Env, session: &Session, address: &str) -> Result<()> {
    if find(env, session, address).await?.is_some() {
        return Err(SpoError::AlreadyExists(
            "nothing was sent, because a site has that address already".to_owned(),
        ));
    }
    let (deleted, short) = deleted_at(env, session, address).await?;
    if !deleted.is_empty() {
        return refuse(
            "a deleted site still has that address. Bring it back with 'spo admin deleted-site \
             restore', or choose another address",
        );
    }
    // SharePoint refuses it by itself then (Observed), so this is no danger.
    if let Some(short) = short {
        let line = format!("note: {short}, so a deleted site may have that address\n");
        env.stderr.write_all(line.as_bytes())?;
    }
    Ok(())
}

/// A site, once SharePoint is done with an earlier change to it. It answers
/// 503 to another change until then, for a few seconds (Observed).
pub(super) async fn settled(
    env: &mut Env,
    session: &Session,
    typed: &Typed,
) -> Result<(Uuid, Value)> {
    let mut pause = Duration::from_secs(1);
    loop {
        let (id, site) = look(env, session, typed).await?;
        let busy = text(&site, &["Status"]).as_deref() == Some("Updating");
        if !busy || pause > Duration::from_secs(16) {
            return Ok((id, site));
        }
        env.clock.sleep(pause).await;
        pause *= 2;
    }
}

/// Waits for a site to be there and active.
async fn appear(env: &mut Env, session: &Session, address: &str) -> Result<Option<(Uuid, Value)>> {
    let started = env.clock.elapsed();
    let mut pause = Duration::from_secs(2);
    loop {
        let found = find(env, session, address).await?;
        let active = found
            .as_ref()
            .is_some_and(|(_, site)| text(site, &["Status"]).as_deref() == Some("Active"));
        let waited = env.clock.elapsed().saturating_sub(started);
        if active || waited + pause > SITE_WAIT {
            return Ok(found);
        }
        env.clock.sleep(pause).await;
        pause = (pause * 2).min(Duration::from_secs(15));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_takes_only_what_microsoft_names() {
        let read = |setting: &str| {
            SettingsSetArgs {
                settings: vec![setting.to_owned()],
            }
            .check()
            .map(|ready| match ready {
                Ready::Settings(all) => all[0].1.clone(),
                _ => Value::Null,
            })
        };
        for (setting, value) in [
            ("isLoopEnabled=true", json!(true)),
            ("personalSiteDefaultStorageLimitInMB=1024", json!(1024)),
            ("sharingCapability=disabled", json!("disabled")),
            ("sharingAllowedDomainList=", json!([])),
            (
                "sharingAllowedDomainList=contoso.example, fabrikam.example",
                json!(["contoso.example", "fabrikam.example"]),
            ),
        ] {
            assert_eq!(read(setting).unwrap(), value, "{setting}");
        }
        for bad in [
            "isLoopEnabled=yes",
            "isLoopEnabled",
            "personalSiteDefaultStorageLimitInMB=-1",
            "sharingCapability=Disabled",
            "sharingAllowedDomainList=a,,b",
            "siteCreationDefaultManagedPath=",
            "availableManagedPathsForSiteCreation=x",
            "idleSessionSignOut=x",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn what_goes_into_the_xml_cannot_leave_its_place() {
        let body = set_site_admin(
            "https://contoso.sharepoint.com/sites/a&b",
            "x</Parameter>",
            true,
        );
        let body = body.unwrap();
        assert!(body.contains(">https://contoso.sharepoint.com/sites/a&amp;b</Parameter>"));
        assert!(body.contains(">x&lt;/Parameter&gt;</Parameter>"));
        assert!(set_site_admin("x", "a\nb", true).is_err());
    }

    /// The texts of the three parameters, as a reader of XML finds them, and
    /// every element by its depth, name and attributes.
    fn read(body: &str) -> std::result::Result<(Vec<String>, Vec<String>), roxmltree::Error> {
        let document = roxmltree::Document::parse(body)?;
        let elements = document.descendants().filter(roxmltree::Node::is_element);
        let shape = elements.clone().map(|node| {
            let attributes: Vec<String> = node
                .attributes()
                .map(|one| format!("{}={:?}", one.name(), one.value()))
                .collect();
            let depth = node.ancestors().count();
            format!(
                "{depth} {} {}",
                node.tag_name().name(),
                attributes.join(" ")
            )
        });
        let texts = elements
            .clone()
            .filter(|node| node.has_tag_name((CLIENT_QUERY, "Parameter")))
            .map(|node| node.children().filter_map(|child| child.text()).collect());
        Ok((shape.collect(), texts.collect()))
    }

    const CLIENT_QUERY: &str = "http://schemas.microsoft.com/sharepoint/clientquery/2009";

    proptest::proptest! {
        /// Either nothing is built, because XML cannot carry the text, or a
        /// reader of XML finds the address and the login name whole, each in
        /// its own parameter, among the same elements as for plain words.
        #[test]
        fn an_administrator_is_refused_or_arrives_whole(
            address in proptest::prelude::any::<String>(),
            login in "[&<>\"'|#:@.a-z0-9 \\\\\n\r\u{1}\u{7f}\u{85}\u{fffe}\u{5d0}]{0,24}",
            add in proptest::prelude::any::<bool>(),
        ) {
            // Unicode's control characters, and two code points that are none.
            let lost = |text: &str| text.chars().any(|c| {
                matches!(u32::from(c), 0..=0x1F | 0x7F..=0x9F | 0xFFFE | 0xFFFF)
            });
            let built = set_site_admin(&address, &login, add);
            proptest::prop_assert_eq!(built.is_err(), lost(&address) || lost(&login));
            if let Ok(body) = built {
                let plain = set_site_admin("x", "y", add).unwrap();
                let (shape, _) = read(&plain).unwrap();
                let read = read(&body).map_err(|error| error.to_string());
                proptest::prop_assert_eq!(read, Ok((shape, vec![address, login, add.to_string()])));
            }
        }
    }
}
