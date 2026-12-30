//! `admin app-grant`: which apps may use one site. It matters for apps with
//! the permission `Sites.Selected`, which reach no site without such a grant.

use clap::{Args, Subcommand, ValueEnum};
use serde_json::{json, Value};
use uuid::Uuid;

use super::group_write::{refuse, stand_in};
use super::{deliver, Completeness, Human, Session, NO_TOTAL_GRAPH};
use crate::capability::{Need, GRAPH_FULL_CONTROL};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::wire::text;
use crate::output::OutputOptions;
use crate::path::Typed;
use crate::routes::WriteRoute;
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};
use crate::surface::graph;
use crate::token::Access;

const fn need(command: &'static str, access: Access) -> Need {
    Need {
        command,
        access,
        resources: &[Resource::Graph],
        graph: GRAPH_FULL_CONTROL,
        sharepoint: &[],
        role: Some("SharePoint Administrator"),
        per_site: false,
    }
}

pub const LIST: Need = need("admin app-grant list", Access::AdminRead);
pub const ADD: Need = need("admin app-grant add", Access::Admin);
pub const REMOVE: Need = need("admin app-grant remove", Access::Admin);

#[derive(Debug, Clone, Subcommand)]
pub enum AppGrantCommand {
    #[command(
        about = "List the apps that were given a role on a site",
        long_about = "\
List the apps that were given a role on one site. An app whose permission is \
Sites.Selected can use only the sites that it has a role on.

Apps with a permission for every site are not in this list. A person \
needs the role SharePoint Administrator and full control of the site. An app \
needs the permission Sites.FullControl.All, or Sites.Selected and the role \
full-control on the site.",
        after_help = "\
Examples:
  spo admin app-grant list /sites/finance
  spo admin app-grant list /sites/finance --json"
    )]
    List(OnSite),
    #[command(
        about = "Give an app a role on a site",
        long_about = "\
Give an app with the permission Sites.Selected a role on one site. The \
permission itself is given in Microsoft Entra, and without this role it opens \
nothing. An app that has a role on the site already is refused: remove that \
one first.

A person needs the role SharePoint Administrator and full control of the site. \
An app needs the permission Sites.FullControl.All, or Sites.Selected and the \
role full-control on the site. Such an app can let other apps in.",
        after_help = "\
Examples:
  spo admin app-grant add /sites/finance --app 00000000-0000-4000-8000-000000000007 \\
      --name \"Invoice reader\" --role read --dry-run"
    )]
    Add(AddArgs),
    #[command(
        about = "Take the role of an app on a site away",
        long_about = "\
Take away the role that an app has on one site. It then keeps only what other \
permissions give it.

A person needs the role SharePoint Administrator and full control of the site. \
An app needs the permission Sites.FullControl.All, or Sites.Selected and the \
role full-control on the site.",
        after_help = "\
Examples:
  spo admin app-grant remove /sites/finance --app 00000000-0000-4000-8000-000000000007 --yes"
    )]
    Remove(RemoveArgs),
}

#[derive(Debug, Clone, Args)]
pub struct OnSite {
    #[arg(value_name = "SITE", help = "Address or path of a site")]
    site: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Role {
    /// Read everything
    Read,
    /// Read and change files and rows
    Write,
    /// Also change lists and libraries
    Manage,
    /// Everything, permissions and the roles of other apps included
    FullControl,
}

impl Role {
    /// Graph's word for it (Docs).
    fn word(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Manage => "manage",
            Self::FullControl => "fullcontrol",
        }
    }
}

#[derive(Debug, Clone, Args)]
pub struct AddArgs {
    #[command(flatten)]
    on: OnSite,
    #[arg(long, value_name = "ID", help = "The app's application (client) id")]
    app: Uuid,
    #[arg(
        long,
        value_name = "NAME",
        help = "The app's name, which the list will show. Nothing checks it"
    )]
    name: String,
    #[arg(long, value_enum, help = "What the app may do on the site")]
    role: Role,
}

#[derive(Debug, Clone, Args)]
pub struct RemoveArgs {
    #[command(flatten)]
    on: OnSite,
    #[arg(long, value_name = "ID", help = "The app's application (client) id")]
    app: Uuid,
}

pub enum Ready {
    List(Typed),
    Add(Typed, AddArgs),
    Remove(Typed, Uuid),
}

impl AppGrantCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::List(_) => LIST.command,
            Self::Add(_) => ADD.command,
            Self::Remove(_) => REMOVE.command,
        }
    }

    pub fn check(self) -> Result<Ready> {
        let site = |on: &OnSite| Typed::parse("SITE", &on.site)?.site("SITE");
        Ok(match self {
            Self::List(on) => Ready::List(site(&on)?),
            Self::Add(mut args) => {
                args.name = args.name.trim().to_owned();
                if args.name.is_empty() {
                    return Err(SpoError::message("--name is empty"));
                }
                Ready::Add(site(&args.on)?, args)
            }
            Self::Remove(args) => Ready::Remove(site(&args.on)?, args.app),
        })
    }
}

/// What a site gives an app.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Grant {
    id: String,
    app: Uuid,
    name: Option<String>,
    roles: Vec<String>,
}

impl Grant {
    /// `None` for what is not clearly one app's. Graph sends the app in two
    /// places, of which the older is going away (Docs).
    fn read(value: &Value) -> Option<Self> {
        let identities = ["grantedToIdentitiesV2", "grantedToIdentities"]
            .iter()
            .find_map(|key| value.get(*key)?.as_array().filter(|all| !all.is_empty()))?;
        let [one] = identities.as_slice() else {
            return None;
        };
        let app = one.get("application")?;
        let mut roles = value
            .get("roles")?
            .as_array()?
            .iter()
            .map(|role| role.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        roles.sort();
        Some(Self {
            id: text(value, &["id"])?,
            app: Uuid::parse_str(app.get("id")?.as_str()?).ok()?,
            name: text(app, &["displayName"]),
            roles,
        })
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "appId": self.app.to_string(),
            "displayName": self.name,
            "roles": self.roles,
        })
    }
}

/// The grants of a site, why they may not be all, and whether nothing tells:
/// the list ended, and Microsoft Graph gives no total.
async fn grants(
    env: &mut Env,
    session: &Session,
    site: &str,
) -> Result<(Vec<Grant>, Vec<String>, bool)> {
    let listing = graph::app_grants(&session.transport, site, &mut env.stderr).await?;
    let no_total = listing.no_total();
    let read: Vec<Grant> = listing.items.iter().filter_map(Grant::read).collect();
    let mut reasons: Vec<String> = listing.stopped.into_iter().collect();
    if read.len() < listing.items.len() {
        reasons.push(format!(
            "{} entries are not an app's, or came in a form that this tool does not know",
            listing.items.len() - read.len()
        ));
    }
    Ok((read, reasons, no_total))
}

/// The grants of a site, where a part of them is not enough.
async fn all(env: &mut Env, session: &Session, site: &str) -> Result<Vec<Grant>> {
    let (grants, reasons, _) = grants(env, session, site).await?;
    if reasons.is_empty() {
        return Ok(grants);
    }
    Err(SpoError::message(format!(
        "not all the apps of the site could be read: {}",
        reasons.join("; ")
    )))
}

/// The site's id for Graph, and its address.
async fn find(env: &mut Env, session: &Session, typed: &Typed) -> Result<(String, String)> {
    let place = super::site::place(session, typed)?;
    let site = graph::site(&session.transport, &place, &mut env.stderr).await?;
    match site.id {
        Some(id) => Ok((id, place.address(session.hosts()?))),
        None => refuse("SharePoint did not give the id of the site"),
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
            Self::List(typed) => list(env, options, session, &typed).await,
            Self::Add(typed, args) => {
                let (app, wanted) = (args.app, Some(&args));
                change(env, options, session, approval, &typed, app, wanted).await
            }
            Self::Remove(typed, app) => {
                change(env, options, session, approval, &typed, app, None).await
            }
        }
    }
}

async fn list(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    typed: &Typed,
) -> Result<Outcome> {
    const HEADERS: &[&str] = &["APP", "NAME", "ROLES"];
    crate::output::selected_indices(&options.select, HEADERS)?;
    let (site, address) = find(env, session, typed).await?;
    let (grants, reasons, no_total) = grants(env, session, &site).await?;
    let rows = grants
        .iter()
        .map(|grant| {
            vec![
                grant.app.to_string(),
                grant.name.clone().unwrap_or_default(),
                grant.roles.join(", "),
            ]
        })
        .collect();
    deliver(
        env,
        options,
        grants.iter().map(Grant::to_json).collect(),
        grants.len(),
        &Completeness {
            reasons,
            note: Some("apps with a permission for every site are not in this list"),
            unknown: no_total.then_some(NO_TOTAL_GRAPH),
            ..Completeness::default()
        },
        Human::Table {
            about: vec![("Site", address)],
            headers: HEADERS,
            rows,
        },
    )
}

/// Gives the app a role, or takes the one away that it has.
async fn change(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    typed: &Typed,
    app: Uuid,
    wanted: Option<&AddArgs>,
) -> Result<Outcome> {
    let (site, address) = find(env, session, typed).await?;
    let before = all(env, session, &site)
        .await
        .map_err(|error| error.context("nothing was sent"))?;
    let of_app = |grants: &[Grant]| -> Vec<Grant> {
        grants
            .iter()
            .filter(|grant| grant.app == app)
            .cloned()
            .collect()
    };
    let has = of_app(&before);
    let told = |grant: &Grant| match &grant.name {
        Some(name) => format!(
            "\"{name}\" ({app}), with the role {}",
            grant.roles.join(", ")
        ),
        None => format!("{app}, with the role {}", grant.roles.join(", ")),
    };
    let (command, route, body, effects) = match (wanted, has.as_slice()) {
        (Some(_), [first, ..]) => {
            return Err(SpoError::AlreadyExists(format!(
                "nothing was sent, because the app has a role on the site already: {}. Remove it \
                 first with 'spo admin app-grant remove'",
                first.roles.join(", ")
            )))
        }
        (Some(args), []) => (
            ADD.command,
            WriteRoute::GrantApp { site: site.clone() },
            json!({
                "roles": [args.role.word()],
                "grantedToIdentities": [
                    {"application": {"id": app.to_string(), "displayName": args.name}}
                ],
            }),
            vec![
                format!(
                    "Gives the app \"{}\" ({app}) the role {} on {address}",
                    args.name,
                    args.role.word()
                ),
                "The app can then use everything in the site in that way, without a person"
                    .to_owned(),
                format!("To undo it: spo admin app-grant remove {address} --app {app}"),
            ],
        ),
        (None, []) => return refuse("the app has no role on the site"),
        (None, [one]) => (
            REMOVE.command,
            WriteRoute::RevokeApp {
                site: site.clone(),
                grant: one.id.clone(),
            },
            Value::Null,
            vec![
                format!("Takes away what the app {} has on {address}", told(one)),
                "It keeps what other permissions give it".to_owned(),
                "To undo it, give the role again with 'spo admin app-grant add'".to_owned(),
            ],
        ),
        (None, _) => {
            return refuse("the app has more than one role on the site, and spo takes one away")
        }
    };
    let mut warnings = Vec::new();
    if wanted.is_some_and(|args| args.role == Role::FullControl) {
        warnings.push("the app will be able to change who has access to the site".to_owned());
    }
    let plan = WritePlan::new(
        session,
        PlanInput {
            command,
            route,
            body,
            if_match: None,
            version: Some(stand_in(
                &before.iter().map(Grant::to_json).collect::<Value>(),
            )),
            content: None,
            effects,
            warnings,
            preflight: vec![format!(
                "Microsoft Graph listed {} apps with a role on the site",
                before.len()
            )],
        },
    )?;
    let look = async |env: &mut Env| {
        let now = all(env, session, &site).await.map_err(|error| {
            error.context("nothing was sent, because the site could not be read again")
        })?;
        if now == before {
            Ok(())
        } else {
            refuse(
                "the apps of the site have changed since the plan was made. Run the command again",
            )
        }
    };
    let sent = match safety::begin_after(env, options, session, approval, plan, look).await? {
        Progress::Done(outcome) => return Ok(outcome),
        Progress::Sent(sent) => sent,
    };
    let after = all(env, session, &site).await.map(|grants| of_app(&grants));
    let said = match &sent.answer {
        WriteAnswer::Accepted(_) => "SharePoint accepted the request".to_owned(),
        WriteAnswer::Unclear(reason) => format!("the request got no clear answer ({reason})"),
    };
    let accepted = matches!(sent.answer, WriteAnswer::Accepted(_));
    let check = match &after {
        Err(error) => Check::Unverified(format!("{said}, but {error}")),
        Ok(after) => {
            let right = match (wanted, after.as_slice()) {
                (Some(args), [one]) => one.roles == [args.role.word()],
                (None, []) => true,
                _ => false,
            };
            let now = match after.as_slice() {
                [] => "the app has no role on the site now".to_owned(),
                all => format!(
                    "the app has this on the site now: {}",
                    all.iter()
                        .map(|one| one.roles.join(", "))
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            };
            match (accepted, right) {
                (true, true) => Check::Verified,
                (true, false) => Check::Different(format!("{said}, but {now}")),
                (false, _) => Check::Unverified(format!(
                    "{said}. {now}. Look again before you repeat the command"
                )),
            }
        }
    };
    let now = after.unwrap_or_default();
    let fields = vec![
        ("Site", address),
        ("App", app.to_string()),
        (
            "Roles now",
            now.iter()
                .flat_map(|one| one.roles.clone())
                .collect::<Vec<_>>()
                .join(", "),
        ),
    ];
    let result = json!({
        "appId": app.to_string(),
        "before": has.iter().map(Grant::to_json).collect::<Vec<_>>(),
        "after": now.iter().map(Grant::to_json).collect::<Vec<_>>(),
    });
    safety::report(env, options, sent, &check, Some(result), fields)
}
