//! `access mine` and `access broken`.

use std::io::Write;

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::file::Target;
use super::{cell, deliver, yes_no, Completeness, Human, Session};
use crate::capability::Need;
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::model::list::List;
use crate::model::permission::PermissionMask;
use crate::model::wire::text;
use crate::odata::ODataField;
use crate::output::OutputOptions;
use crate::path::{Place, Typed};
use crate::routes::{ListRef, Securable};
use crate::surface::rest;

pub const NEEDS: &[Need] = &[
    super::list::need("access mine"),
    super::list::need("access broken"),
];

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
    #[command(
        about = "Find what has permissions of its own in a site",
        long_about = "\
Find the lists, folders, files and rows of a site that have stopped \
following the permissions of what holds them. Sharing one file or folder \
can do that as well. The site itself is shown too when it has permissions of \
its own, as a top-level site does.

The command reads every row of every list that is not hidden, 500 at a \
time, so a large site takes minutes. Name one list with --list to read only \
that. It does not look into subsites.

SharePoint leaves out, without a word, what the account may not see. The \
command exits 4 when a list holds more rows than SharePoint sent. It also \
does so for a whole site unless you are an administrator of it, because \
whole lists could be missing.",
        after_help = "\
Examples:
  spo access broken /sites/finance
  spo access broken /sites/finance --list Documents --json"
    )]
    Broken(AccessBroken),
}

#[derive(Debug, Clone, Args)]
pub struct AccessBroken {
    #[arg(value_name = "SITE", help = "Address or path of a site or subsite")]
    site: String,
    #[arg(
        long,
        value_name = "LIST",
        help = "Read only this list or library, by its exact title or its id"
    )]
    list: Option<String>,
    #[arg(long, help = "Read hidden lists as well")]
    include_hidden: bool,
}

pub enum Ready {
    Mine(Target),
    Broken {
        site: Typed,
        list: Option<ListRef>,
        hidden: bool,
    },
}

#[derive(Debug, Clone, Args)]
pub struct AccessMine {
    #[command(flatten)]
    target: super::file::TargetArgs,
}

impl AccessCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Mine(_) => "access mine",
            Self::Broken(_) => "access broken",
        }
    }

    pub fn check(self) -> Result<Ready> {
        Ok(match self {
            Self::Mine(mine) => Ready::Mine(mine.target.check()?),
            Self::Broken(args) => Ready::Broken {
                site: Typed::parse("SITE", &args.site)?.site("SITE")?,
                list: args.list.as_deref().map(ListRef::parse).transpose()?,
                hidden: args.include_hidden,
            },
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
            Self::Mine(target) => mine(env, options, session, &target).await,
            Self::Broken { site, list, hidden } => {
                broken(env, options, session, &site, list.as_ref(), hidden).await
            }
        }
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

async fn mine(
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

/// Something with permissions of its own.
struct Own {
    kind: &'static str,
    path: Option<String>,
    list: Option<String>,
    id: Option<u64>,
}

impl Own {
    fn to_json(&self) -> Value {
        json!({"type": self.kind, "path": self.path, "list": self.list, "id": self.id})
    }
}

/// What reading one site found, and what it could not tell.
#[derive(Default)]
struct Scan {
    found: Vec<Own>,
    reasons: Vec<String>,
    /// Lists that hold more rows than SharePoint sent.
    short: Vec<String>,
    /// How many things came without a clear yes or no.
    unsaid: usize,
}

impl Scan {
    fn add(&mut self, value: &Value, own: Own) {
        match value.get(rest::UNIQUE).and_then(Value::as_bool) {
            Some(true) => self.found.push(own),
            Some(false) => {}
            None => self.unsaid += 1,
        }
    }

    async fn rows(
        &mut self,
        env: &mut Env,
        session: &Session,
        place: &Place,
        list: &List,
        fields: &[ODataField],
    ) -> Result<()> {
        let listing = rest::rows(
            &session.transport,
            place,
            list.reference()?,
            &rest::RowQuery {
                fields,
                library: list.is_library(),
                filter: None,
                limit: None,
            },
            &mut env.stderr,
        )
        .await?;
        let title = cell(&list.title);
        for row in &listing.items {
            let kind = match row.get("FileSystemObjectType").and_then(Value::as_i64) {
                Some(1) => "folder",
                Some(0) if list.is_library() => "file",
                _ => "row",
            };
            self.add(
                row,
                Own {
                    kind,
                    path: text(row, &["FileRef"]),
                    list: list.title.clone(),
                    id: row.get("Id").and_then(Value::as_u64),
                },
            );
        }
        let sent = listing.distinct_rows();
        if let Some(stopped) = &listing.stopped {
            self.reasons.push(format!("list \"{title}\": {stopped}"));
        } else if sent < listing.items.len() {
            self.reasons.push(format!(
                "list \"{title}\" changed while it was read; run the command again"
            ));
        } else if list.items.is_none() {
            self.reasons.push(format!(
                "SharePoint did not say how many rows the list \"{title}\" holds, so hidden ones \
                 would not be noticed"
            ));
        } else if super::item::shortfall(env, session, place, list, sent as u64)
            .await
            .is_some()
        {
            self.short.push(title);
        }
        Ok(())
    }
}

/// Whether an error says something about one list, and not about the sign-in,
/// the connection or a busy server.
fn about_one_list(error: &SpoError) -> bool {
    error.api().is_some_and(|refusal| {
        matches!(
            refusal.kind,
            ErrorKind::AccessDenied | ErrorKind::NotFoundOrHidden | ErrorKind::ListViewThreshold
        ) || matches!(refusal.status, 400 | 500)
    })
}

const HEADERS: &[&str] = &["TYPE", "PATH", "LIST", "ID"];

/// How many lists a reason names before it only counts them.
const NAMED: usize = 10;

async fn broken(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    site: &Typed,
    only: Option<&ListRef>,
    hidden: bool,
) -> Result<Outcome> {
    // Before minutes of reading, not after.
    crate::output::selected_indices(&options.select, HEADERS)?;
    let place = super::site::place(session, site)?;
    let transport = &session.transport;
    let mut scan = Scan::default();
    let values = if let Some(asked) = only {
        let value = rest::list_with_inheritance(transport, &place, asked, &mut env.stderr).await?;
        let answered = List::read(&value).reference()?;
        if matches!(asked, ListRef::Id(_)) && *asked != answered {
            return Err(SpoError::message(
                "SharePoint answered about another list; run the command again with --trace to \
                 record it",
            ));
        }
        vec![value]
    } else {
        let web = rest::own_permissions(transport, &place, &mut env.stderr).await?;
        scan.add(
            &json!({ rest::UNIQUE: web }),
            Own {
                kind: "site",
                path: Some(place.path.as_str().to_owned()),
                list: None,
                id: None,
            },
        );
        let listing =
            rest::lists_with_inheritance(transport, &place, hidden, &mut env.stderr).await?;
        scan.reasons.extend(listing.stopped);
        // A whole list can be hidden, and no count gives it away.
        let user = rest::current_user(transport, &place, &mut env.stderr).await;
        let admin = user.map(|user| user.get("IsSiteAdmin").and_then(Value::as_bool));
        if !matches!(admin, Ok(Some(true))) {
            scan.reasons.push(
                if matches!(admin, Ok(Some(false))) {
                    "this account is not an administrator of the site, so SharePoint may have \
                     left out whole lists that it may not see"
                } else {
                    "whether this account is an administrator of the site is not known; if it is \
                     not, SharePoint may have left out whole lists"
                }
                .to_owned(),
            );
        }
        listing.items
    };
    let lists: Vec<(&Value, List)> = values
        .iter()
        .map(|value| (value, List::read(value)))
        .collect();
    let rows: u64 = lists.iter().filter_map(|(_, list)| list.items).sum();
    if env.stderr_is_terminal && rows > 5000 {
        writeln!(
            env.stderr,
            "note: reading {rows} rows in {} lists; this can take minutes",
            lists.len()
        )?;
    }
    let fields = ["FileRef", "FileSystemObjectType", rest::UNIQUE]
        .into_iter()
        .map(ODataField::parse)
        .collect::<Result<Vec<_>>>()?;
    let count = lists.len();
    for (done, (value, list)) in lists.iter().enumerate() {
        scan.add(
            value,
            Own {
                kind: list.kind(),
                path: list.path.clone(),
                list: list.title.clone(),
                id: None,
            },
        );
        if let Err(error) = scan.rows(env, session, &place, list, &fields).await {
            scan.reasons.push(format!(
                "list \"{}\" could not be read: {error}",
                cell(&list.title)
            ));
            // Anything else would only happen again with the next list.
            if !about_one_list(&error) {
                if done + 1 < count {
                    scan.reasons.push(format!(
                        "stopped there, with {} lists not read",
                        count - done - 1
                    ));
                }
                break;
            }
        }
    }
    if !scan.short.is_empty() {
        let more = scan.short.len().saturating_sub(NAMED);
        scan.reasons.push(format!(
            "SharePoint did not show every row of {} of {count} lists, probably because this \
             account may not see them: {}{}",
            scan.short.len(),
            scan.short[..scan.short.len() - more].join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        ));
    }
    if scan.unsaid > 0 {
        scan.reasons.push(format!(
            "for {} of the things read, SharePoint did not say whether they have permissions of \
             their own",
            scan.unsaid
        ));
    }
    let table = scan
        .found
        .iter()
        .map(|own| {
            vec![
                own.kind.to_owned(),
                cell(&own.path),
                cell(&own.list),
                cell(&own.id),
            ]
        })
        .collect();
    deliver(
        env,
        options,
        scan.found.iter().map(Own::to_json).collect(),
        scan.found.len(),
        &Completeness {
            reasons: scan.reasons,
            note: Some(if only.is_some() {
                "only this list was read"
            } else if hidden {
                "subsites are not looked at"
            } else {
                "hidden lists and subsites are not looked at"
            }),
            ..Completeness::default()
        },
        Human::Table {
            about: vec![("Site", place.address(session.hosts()?))],
            headers: HEADERS,
            rows: table,
        },
    )
}
