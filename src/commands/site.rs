//! `site list`, `site get` and `site admins`.

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::{cell, deliver, yes_no, Completeness, Human, Session, NO_TOTAL, NO_TOTAL_GRAPH};
use crate::capability::{Need, GRAPH_SITES, SHAREPOINT_READ};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::hosts::Resource;
use crate::model::directory::Claim;
use crate::model::group::Member;
use crate::model::wire::{text, Site};
use crate::output::OutputOptions;
use crate::path::{Named, Place, Typed};
use crate::surface::{graph, rest};
use crate::token::Access;

pub const NEEDS: &[Need] = &[
    Need {
        command: "site list",
        access: Access::Read,
        resources: &[Resource::Graph],
        graph: GRAPH_SITES,
        sharepoint: &[],
        role: None,
        per_site: false,
    },
    Need {
        command: "site get",
        access: Access::Read,
        resources: &[Resource::Graph, Resource::Tenant],
        graph: GRAPH_SITES,
        sharepoint: SHAREPOINT_READ,
        role: None,
        per_site: true,
    },
    super::list::need("site admins"),
];

#[derive(Debug, Clone, Subcommand)]
pub enum SiteCommand {
    #[command(
        about = "Find sites by search",
        long_about = "\
Find sites through Microsoft Graph's search, by words in their name, address \
or description, or as many as search will show when no word is given.

This is a search result and not an inventory. Search leaves out sites that \
the account cannot open, sites created minutes ago, and sites hidden by \
Restricted Content Discovery. A site that is missing here may still exist, and \
may still be open to you. Graph cannot list every site for a signed-in \
person, not even for an administrator.",
        after_help = "\
Examples:
  spo site list
  spo site list finance --json
  spo site list --limit 20 --plain --select URL"
    )]
    List(SiteList),
    #[command(
        about = "Show one site: its ids, lock, group, label and your permissions on it",
        after_help = "\
Examples:
  spo site get /sites/finance
  spo site get https://contoso.sharepoint.com/sites/finance/reports --json"
    )]
    Get(SiteGet),
    #[command(
        about = "Show the administrators of a site",
        long_about = "\
Show the administrators of a site. They belong to the whole site collection, \
so a subsite shows the same ones, and they can open everything in it, also \
where the owners of the site cannot.

An administrator can be a group. The owners of a connected Microsoft 365 \
group usually are one. The people in it are not shown. SharePoint \
administrators of the tenant do not show here unless they were added.

SharePoint may leave them out when it does not treat the sign-in as one. That can \
happen to an administrator too, when spo was granted less than full control. \
The command then prints what it got, says so, and exits 4.",
        after_help = "\
Examples:
  spo site admins /sites/finance
  spo site admins /sites/finance --json"
    )]
    Admins(SiteGet),
}

#[derive(Debug, Clone, Args)]
pub struct SiteList {
    #[arg(value_name = "WORDS", help = "Words to search for (default: any site)")]
    words: Option<String>,
    #[arg(long, value_name = "N", value_parser = super::file::limit, help = "Stop after N sites")]
    limit: Option<usize>,
}

#[derive(Debug, Clone, Args)]
pub struct SiteGet {
    #[arg(value_name = "SITE", help = "Address or path of a site or subsite")]
    site: String,
}

impl SiteCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::List(_) => "site list",
            Self::Get(_) => "site get",
            Self::Admins(_) => "site admins",
        }
    }
}

/// A command whose arguments have been read, before any sign-in.
pub enum Ready {
    List { words: String, limit: Option<usize> },
    Get(Typed),
    Admins(Typed),
}

impl SiteCommand {
    pub fn check(self) -> Result<Ready> {
        Ok(match self {
            Self::List(list) => Ready::List {
                words: match list.words {
                    None => "*".to_owned(),
                    Some(words) if words.trim().is_empty() => {
                        return Err(SpoError::message(
                            "WORDS is empty; leave it out to find any site",
                        ))
                    }
                    Some(words) => words.trim().to_owned(),
                },
                limit: list.limit,
            },
            Self::Get(get) => Ready::Get(Typed::parse("SITE", &get.site)?.site("SITE")?),
            Self::Admins(get) => Ready::Admins(Typed::parse("SITE", &get.site)?.site("SITE")?),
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
            Self::List { words, limit } => list(env, options, session, &words, limit).await,
            Self::Get(typed) => get(env, options, session, &typed).await,
            Self::Admins(typed) => admins(env, options, session, &typed).await,
        }
    }
}

const TRIMMED: &str = "this is a search result, trimmed to what the account can see; a site that \
is missing here may still exist";

async fn list(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    words: &str,
    limit: Option<usize>,
) -> Result<Outcome> {
    let listing = graph::search_sites(&session.transport, words, limit, &mut env.stderr).await?;
    let sites: Vec<Site> = listing.items.iter().map(Site::read).collect();
    let completeness = Completeness {
        limited: listing.limited,
        unknown: listing.no_total().then_some(NO_TOTAL_GRAPH),
        reasons: listing.stopped.into_iter().collect(),
        note: Some(TRIMMED),
        also: None,
    };
    let rows = sites
        .iter()
        .map(|site| vec![cell(&site.title), cell(&site.web_url), cell(&site.created)])
        .collect();
    deliver(
        env,
        options,
        sites.iter().map(Site::to_json).collect(),
        sites.len(),
        &completeness,
        Human::Table {
            about: Vec::new(),
            headers: &["TITLE", "URL", "CREATED"],
            rows,
        },
    )
}

/// The place a typed site names.
pub fn place(session: &Session, typed: &Typed) -> Result<Place> {
    let resource = typed.resource(session.hosts()?)?;
    match &typed.what {
        Named::Path(path) => Ok(Place {
            resource,
            path: path.clone(),
        }),
        _ => Err(SpoError::message("the address is not that of a site")),
    }
}

/// What both APIs say about one site. Either may refuse while the other
/// answers.
pub struct Seen {
    pub graph: Result<Site>,
    pub web: Result<Value>,
    pub collection: Result<Value>,
}

impl Seen {
    pub async fn look(env: &mut Env, session: &Session, place: &Place) -> Self {
        let transport = &session.transport;
        let graph = graph::site(transport, place, &mut env.stderr).await;
        let web = rest::web(transport, place, &mut env.stderr).await;
        let collection = match &web {
            Ok(_) => rest::site_collection(transport, place, &mut env.stderr).await,
            // The same host and the same site would only refuse again.
            Err(_) => Err(SpoError::message("not asked, because the site was refused")),
        };
        Self {
            graph,
            web,
            collection,
        }
    }

    /// The fields that REST adds. A property the tenant did not send is
    /// `null`: not known.
    pub fn details(&self) -> Value {
        let web = self.web.as_ref().unwrap_or(&Value::Null);
        let site = self.collection.as_ref().unwrap_or(&Value::Null);
        let flag = |name: &str| site.get(name).and_then(Value::as_bool);
        let id = |name: &str| {
            text(site, &[name]).filter(|id| id != "00000000-0000-0000-0000-000000000000")
        };
        let template = text(web, &["WebTemplate"]).map(|template| {
            match web.get("Configuration").and_then(Value::as_i64) {
                Some(configuration) => format!("{template}#{configuration}"),
                None => template,
            }
        });
        let known = |present: bool| self.collection.is_ok() && present;
        json!({
            "webId": text(web, &["Id"]),
            "siteCollectionId": text(site, &["Id"]),
            "siteCollectionUrl": text(site, &["Url"]),
            "channelSite": template.as_ref().map(|t| t.starts_with("TEAMCHANNEL")),
            "template": template,
            "readOnly": flag("ReadOnly"),
            "writeLocked": flag("WriteLocked"),
            "lockIssue": text(site, &["LockIssue"]),
            "groupId": id("GroupId"),
            "groupConnected": known(site.get("GroupId").is_some()).then(|| id("GroupId").is_some()),
            "sensitivityLabel": id("SensitivityLabelId")
                .or_else(|| id("SensitivityLabel"))
                .or_else(|| text(site, &["SensitivityLabelInfo", "DisplayName"])),
            "permissions": rest::mask(web).map(super::access::mask_json),
        })
    }
}

async fn get(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    typed: &Typed,
) -> Result<Outcome> {
    let place = place(session, typed)?;
    let seen = Seen::look(env, session, &place).await;
    let details = seen.details();
    let mut completeness = Completeness::default();
    let site = match (seen.graph, &seen.web) {
        (Ok(site), _) => site,
        (Err(error), Err(_)) => return Err(error),
        (Err(error), Ok(web)) => {
            completeness
                .reasons
                .push(format!("Microsoft Graph did not show the site: {error}"));
            Site {
                title: text(web, &["Title"]),
                web_url: text(web, &["Url"]),
                ..Site::default()
            }
        }
    };
    if let Err(error) = &seen.web {
        completeness.reasons.push(format!(
            "SharePoint's own API did not show the site, so its lock, group, label and your \
             permissions are not known: {error}"
        ));
    } else if let Err(error) = &seen.collection {
        completeness.reasons.push(format!(
            "the lock, group and label could not be read: {error}"
        ));
    }
    // A path must reach the site it names, and not one above it, nor an
    // address outside the tenant's sites.
    let hosts = session.hosts()?;
    let elsewhere = site.web_url.as_deref().is_some_and(|address| {
        Place::from_address(address, hosts).is_none_or(|reached| {
            reached.resource != place.resource
                || reached.path.below(&place.path).is_none()
                || place.path.below(&reached.path).is_none()
        })
    });
    if elsewhere {
        completeness.reasons.push(format!(
            "the answer is about another address than the one asked for ({})",
            place.address(session.hosts()?)
        ));
    }
    let mut results = site.to_json();
    if let (Some(all), Value::Object(details)) = (results.as_object_mut(), &details) {
        all.extend(details.clone());
    }
    let word = |key: &str| text(&details, &[key]).unwrap_or_default();
    let flag = |key: &str| yes_no(details.get(key).and_then(Value::as_bool));
    let fields = vec![
        ("Site", cell(&site.web_url)),
        ("Title", cell(&site.title)),
        ("Description", cell(&site.description)),
        ("Id", cell(&site.id)),
        ("Created", cell(&site.created)),
        ("Template", word("template")),
        ("Read-only", flag("readOnly")),
        ("Write locked", flag("writeLocked")),
        ("Lock reason", word("lockIssue")),
        ("Microsoft 365 group", {
            let id = word("groupId");
            if id.is_empty() {
                flag("groupConnected")
            } else {
                id
            }
        }),
        ("Teams channel site", flag("channelSite")),
        ("Sensitivity label", word("sensitivityLabel")),
        (
            "Your permissions",
            text(&details, &["permissions", "summary"]).unwrap_or_else(|| "unknown".to_owned()),
        ),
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

/// The administrators of a site, why they may not be all of them, and
/// whether nothing tells: the list ended, and SharePoint gives no total.
pub async fn administrators(
    env: &mut Env,
    session: &Session,
    place: &Place,
) -> Result<(Vec<Member>, Vec<String>, bool)> {
    let listing = rest::site_admins(&session.transport, place, &mut env.stderr).await?;
    let no_total = listing.no_total();
    let mut admins: Vec<Member> = listing.items.iter().map(Member::read).collect();
    let mut reasons: Vec<String> = listing.stopped.into_iter().collect();
    // Never call somebody an administrator because a filter was ignored.
    let sent = admins.len();
    admins.retain(|user| user.site_admin == Some(true));
    if admins.len() < sent {
        reasons.push(format!(
            "SharePoint also sent {} entries that it does not say are administrators; they are \
             left out",
            sent - admins.len()
        ));
    }
    let user = rest::current_user(&session.transport, place, &mut env.stderr).await;
    match user.map(|user| user.get("IsSiteAdmin").and_then(Value::as_bool)) {
        // The one who asks is an administrator, so the list cannot be empty.
        Ok(Some(true)) if admins.is_empty() => reasons.push(
            "SharePoint calls this account an administrator of the site, but listed none"
                .to_owned(),
        ),
        Ok(Some(true)) => {}
        Ok(Some(false)) => reasons.push(
            "SharePoint does not treat this sign-in as an administrator of the site, so some \
             administrators may be missing"
                .to_owned(),
        ),
        Ok(None) => reasons.push(
            "SharePoint did not say whether this account is an administrator of the site; if it \
             is not, administrators may be missing"
                .to_owned(),
        ),
        Err(error) => reasons.push(format!(
            "whether this account is an administrator of the site could not be read, and if it is \
             not, administrators may be missing: {error}"
        )),
    }
    Ok((admins, reasons, no_total))
}

async fn admins(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    typed: &Typed,
) -> Result<Outcome> {
    let place = place(session, typed)?;
    let (admins, reasons, no_total) = administrators(env, session, &place).await?;
    let rows = admins
        .iter()
        .map(|user| {
            vec![
                cell(&user.title),
                user.kind().to_owned(),
                cell(&user.email),
                cell(&user.login),
                cell(&user.id),
            ]
        })
        .collect();
    let nested = admins.iter().any(|user| user.kind() != "user");
    let in_directory = admins.iter().any(|user| Claim::of(user).is_some());
    deliver(
        env,
        options,
        admins.iter().map(Member::to_json).collect(),
        admins.len(),
        &Completeness {
            reasons,
            note: match (nested, in_directory) {
                (_, true) => Some(
                    "the people inside an administrator that is a group are not shown. 'spo \
                     access people <site>' lists who is in a group of the directory, when the \
                     sign-in may ask Microsoft Graph",
                ),
                (true, false) => {
                    Some("the people inside an administrator that is a group are not shown")
                }
                (false, false) => None,
            },
            unknown: no_total.then_some(NO_TOTAL),
            ..Completeness::default()
        },
        Human::Table {
            about: vec![("Site", place.address(session.hosts()?))],
            headers: &["NAME", "TYPE", "EMAIL", "LOGIN", "ID"],
            rows,
        },
    )
}

/// Whether an error is the server's own "no", as opposed to a failure to
/// ask.
pub fn is_answer(error: &SpoError) -> bool {
    matches!(
        error.kind(),
        Some(ErrorKind::NotFoundOrHidden | ErrorKind::AccessDenied)
    )
}
