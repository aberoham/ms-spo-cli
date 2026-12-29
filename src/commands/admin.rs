//! `admin`: everything that needs a tenant role, kept under one word so
//! that the role is visible in the command.

use std::collections::HashSet;

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::{cell, deliver, yes_no, Completeness, Human, Session};
use crate::capability::{Need, GRAPH_SETTINGS, GRAPH_SITES, SHAREPOINT_ADMIN};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::model::admin::{deleted_site, listed_site, site_json, Administrator};
use crate::model::wire::{graph_site, text};
use crate::output::OutputOptions;
use crate::path::{Place, Typed};
use crate::surface::{admin, graph};
use crate::token::Access;

/// With `--all` the settings come from another host, so it has a need of its
/// own.
const ALL_SETTINGS: &str = "admin settings get --all";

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
    need("admin site get"),
    need("admin site admins"),
    need("admin site list"),
    need("admin deleted-site list"),
];

#[derive(Debug, Clone, Subcommand)]
pub enum AdminCommand {
    #[command(about = "Read the tenant's SharePoint and OneDrive settings")]
    Settings {
        #[command(subcommand)]
        command: SettingsCommand,
    },
    #[command(about = "Look at a site as an administrator of the tenant")]
    Site {
        #[command(subcommand)]
        command: AdminSiteCommand,
    },
    #[command(about = "Look at deleted sites as an administrator of the tenant")]
    DeletedSite {
        #[command(subcommand)]
        command: DeletedSiteCommand,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum DeletedSiteCommand {
    #[command(
        about = "List the deleted sites that can still be restored",
        long_about = "\
List the deleted sites of the tenant that can still be restored, and for how \
many days. SharePoint sends no title and no owner for them.

SharePoint does not say whether there are more than it sent. When it says so \
after all, or the number looks like a full page, the command exits 4. It uses the \
SharePoint admin center's own interface, which Microsoft does not document.",
        after_help = "\
Examples:
  spo admin deleted-site list
  spo admin deleted-site list --json"
    )]
    List,
}

#[derive(Debug, Clone, Args)]
pub struct AdminSites {
    #[arg(
        long,
        value_name = "TEMPLATE",
        help = "Only sites with this template, such as GROUP#0 or SITEPAGEPUBLISHING#0; not for an app"
    )]
    template: Option<String>,
    #[arg(
        long,
        help = "Ask for OneDrive sites too; a template of OneDrive sites needs this. For a person, if the answer lacks an ordinary site, OneDrive sites are probably missing too, and the command exits 4"
    )]
    with_onedrive: bool,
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
List the sites of the tenant with their owner, storage, sharing and lock. It \
asks the administration, so it also shows sites that the signed-in account \
cannot open. 'spo admin site get' has more about one site.

An app that signs in as itself gets the sites from Microsoft Graph instead: \
their titles, addresses and ids, and whether each is a OneDrive. Graph says \
nothing of templates, so --template does not work there.

SharePoint does not say whether there are more sites than it sent, so \
'complete' is null in the JSON. For a person, \
when it says so after all, or the number looks like a full page, the command \
exits 4. \
For a person it uses the SharePoint admin center's own interface, which \
Microsoft does not document.",
        after_help = "\
Examples:
  spo admin site list
  spo admin site list --template GROUP#0 --json
  spo admin site list --with-onedrive"
    )]
    List(AdminSites),
}

/// A command whose arguments have been read, before any sign-in.
pub enum Ready {
    Settings(SettingsArgs),
    Site(Typed),
    Admins(Typed),
    Sites(AdminSites),
    DeletedSites,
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
            Self::Site { command } => match command {
                AdminSiteCommand::Get(_) => "admin site get",
                AdminSiteCommand::Admins(_) => "admin site admins",
                AdminSiteCommand::List(_) => "admin site list",
            },
            Self::DeletedSite { .. } => "admin deleted-site list",
        }
    }

    pub fn check(self) -> Result<Ready> {
        let site = |one: AdminSite| Typed::parse("SITE", &one.site)?.site("SITE");
        Ok(match self {
            Self::Settings {
                command: SettingsCommand::Get(which),
            } => Ready::Settings(which),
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
            },
            Self::DeletedSite { .. } => Ready::DeletedSites,
        })
    }
}

impl Ready {
    pub async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
    ) -> Result<Outcome> {
        match self {
            Self::Settings(which) => settings_get(env, options, session, &which).await,
            Self::Site(typed) => site_get(env, options, session, &typed).await,
            Self::Admins(typed) => site_admins(env, options, session, &typed).await,
            Self::Sites(which) => site_list(env, options, session, &which).await,
            Self::DeletedSites => deleted_sites(env, options, session).await,
        }
    }
}

/// What the administration keeps about the site that was typed, and nothing
/// about another one.
async fn look(env: &mut Env, session: &Session, typed: &Typed) -> Result<(uuid::Uuid, Value)> {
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
    let fields = vec![
        ("Site", word("webUrl")),
        ("Title", word("title")),
        ("Id", word("id")),
        ("Template", word("template")),
        ("Status", word("status")),
        ("Owner", word("owner")),
        ("Owner's address", word("ownerEmail")),
        ("Storage used", megabytes("storageUsedMegabytes")),
        ("Storage limit", megabytes("storageLimitMegabytes")),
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

const NO_END: &str = "SharePoint does not say whether there are more sites than it sent";
const NO_END_WITH_ONEDRIVE: &str =
    "SharePoint does not say whether there are more sites than it sent, and has been seen to leave \
     out OneDrive sites. Its list with them holds every site that it sent without them, but that does \
     not show that it is whole";

fn number(value: &Value) -> String {
    value.as_i64().map_or_else(String::new, |n| n.to_string())
}

async fn site_list(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    which: &AdminSites,
) -> Result<Outcome> {
    if session.credential.is_app() {
        return sites_for_app(env, options, session, which).await;
    }
    const HEADERS: &[&str] = &[
        "TITLE", "TEMPLATE", "OWNER", "USED MB", "SHARING", "LOCK", "URL",
    ];
    crate::output::selected_indices(&options.select, HEADERS)?;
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
    let rows = sites
        .iter()
        .map(|site| {
            let word = |key: &str| text(site, &[key]).unwrap_or_default();
            vec![
                word("title"),
                word("template"),
                word("owner"),
                number(&site["storageUsedMegabytes"]),
                word("sharing"),
                word("lockState"),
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
            unknown: Some(if with_onedrive {
                NO_END_WITH_ONEDRIVE
            } else {
                NO_END
            }),
            ..Completeness::default()
        },
        Human::Table {
            about: Vec::new(),
            headers: HEADERS,
            rows,
        },
    )
}

const NO_WORD: &str =
    "Microsoft Graph sent its list to the end. Microsoft does not say whether that holds \
                       every kind of site";
const NO_WORD_WITH_ONEDRIVE: &str =
    "Microsoft Graph sent its list to the end. Microsoft does not say whether that holds OneDrive sites";

/// The same from Graph, which has the list for an app alone (Docs).
async fn sites_for_app(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    which: &AdminSites,
) -> Result<Outcome> {
    const HEADERS: &[&str] = &["TITLE", "CREATED", "ONEDRIVE", "URL"];
    crate::output::selected_indices(&options.select, HEADERS)?;
    if which.template.is_some() {
        return Err(SpoError::message(
            "an app gets the sites from Microsoft Graph, which does not say which template a site \
             has. Leave out --template, or sign in as a person",
        ));
    }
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
            unknown: Some(if which.with_onedrive {
                NO_WORD_WITH_ONEDRIVE
            } else {
                NO_WORD
            }),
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
            unknown: Some(NO_END),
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
    let (sent, short) = admin::site_administrators(&session.transport, id, &mut env.stderr).await?;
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
