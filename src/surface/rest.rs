//! SharePoint's own REST API (`_api`) on the host of a site. The shapes
//! read here are Assumptions until the live checks: each reader accepts the
//! forms that existing clients describe.

use serde_json::Value;
use uuid::Uuid;

use crate::error::{ErrorKind, Result, SpoError};
use crate::http::{Listing, Log, Transport};
use crate::model::access::{Assignment, Role};
use crate::model::group::{Group, Member};
use crate::model::list::{Column, List, LookupSource};
use crate::model::permission::PermissionMask;
use crate::model::recycle_bin::Deleted;
use crate::model::wire::{says_something, text};
use crate::odata::{ODataExpr, ODataField};
use crate::path::{Place, ServerRelativePath};
use crate::routes::{GroupRef, ListRef, ReadRoute, Securable, Security};

/// `answer`, unless it holds nothing.
fn filled(answer: Value, what: &str) -> Result<Value> {
    if says_something(&answer) {
        Ok(answer)
    } else {
        Err(unreadable(what))
    }
}

fn unreadable(what: &str) -> SpoError {
    SpoError::message(format!(
        "SharePoint's answer about {what} has none of the forms this tool knows; run the command \
         again with --trace to record it"
    ))
}

/// The web that contains `place`, asked for and never guessed from the
/// path.
pub async fn web_of(transport: &Transport, place: &Place, log: Log<'_>) -> Result<Place> {
    let answer = match transport
        .get(&ReadRoute::WebOf(place.clone()), &[], &mut *log)
        .await
    {
        // The first site of the tenant answers this, and may be closed to
        // somebody who can open the site that is asked about.
        Err(error)
            if error.kind() == Some(ErrorKind::AccessDenied)
                && place.path.site_collection().is_some() =>
        {
            transport
                .get(&ReadRoute::WebOfInSite(place.clone()), &[], log)
                .await?
        }
        answer => answer?,
    };
    let address = ["value", "GetWebUrlFromPageUrl"]
        .iter()
        .find_map(|key| text(&answer, &[key]))
        .ok_or_else(|| unreadable("which site holds the path"))?;
    let web = transport
        .hosts()
        .and_then(|hosts| Place::from_address(&address, hosts))
        .filter(|web| web.resource == place.resource && place.path.below(&web.path).is_some());
    web.ok_or_else(|| {
        SpoError::message("SharePoint named a site that does not contain the path asked about")
    })
}

/// What REST says about a web and its site collection.
pub async fn web(transport: &Transport, place: &Place, log: Log<'_>) -> Result<Value> {
    transport
        .get(
            &ReadRoute::Web(place.clone()),
            &[(
                "$select",
                "Id,Title,Url,ServerRelativeUrl,WebTemplate,Configuration,EffectiveBasePermissions",
            )],
            log,
        )
        .await
        .and_then(|answer| filled(answer, "the site"))
}

/// The whole object, without `$select`: a property that this tenant does
/// not have would otherwise turn the read into an error.
pub async fn site_collection(transport: &Transport, place: &Place, log: Log<'_>) -> Result<Value> {
    transport
        .get(&ReadRoute::SiteCollection(place.clone()), &[], log)
        .await
        .and_then(|answer| filled(answer, "the site collection"))
}

/// How SharePoint says that it has no record of you on a site, as on a
/// read-only one where you have not been (Observed).
pub fn is_nobody(user: &Value) -> bool {
    user.get("odata.null").and_then(Value::as_bool) == Some(true)
}

/// You, as the site knows you. The answer can be `is_nobody`.
pub async fn current_user(transport: &Transport, place: &Place, log: Log<'_>) -> Result<Value> {
    transport
        .get(
            &ReadRoute::CurrentUser(place.clone()),
            &[("$select", "Id,LoginName,Title,Email,IsSiteAdmin")],
            log,
        )
        .await
        .and_then(|answer| {
            let known = |key: &str, right: fn(&Value) -> bool| {
                answer.get(key).filter(|value| !value.is_null()).map(right)
            };
            let facts = [
                known("Id", Value::is_u64),
                known("LoginName", |name| {
                    name.as_str().is_some_and(|name| !name.is_empty())
                }),
                known("IsSiteAdmin", Value::is_boolean),
            ];
            // Either somebody or nobody, and nothing in between.
            let somebody = facts.contains(&Some(true)) && !facts.contains(&Some(false));
            if is_nobody(&answer) == says_something(&answer) || is_nobody(&answer) == somebody {
                Err(unreadable("you"))
            } else {
                Ok(answer)
            }
        })
}

pub async fn document(transport: &Transport, web: &Place, id: Uuid, log: Log<'_>) -> Result<Place> {
    let answer = transport
        .get(
            &ReadRoute::DocumentPath {
                web: web.clone(),
                id,
            },
            &[("$select", "ServerRelativeUrl")],
            log,
        )
        .await?;
    let path = text(&answer, &["ServerRelativeUrl"])
        .and_then(|path| ServerRelativePath::from_decoded(&path).ok())
        .ok_or_else(|| unreadable("where the document is"))?;
    Ok(Place {
        resource: web.resource,
        path,
    })
}

/// The caller's own permissions on one thing.
pub async fn my_permissions(
    transport: &Transport,
    web: &Place,
    on: Securable,
    path: &ServerRelativePath,
    log: Log<'_>,
) -> Result<PermissionMask> {
    let answer = transport
        .get(
            &ReadRoute::MyPermissions {
                web: web.clone(),
                on,
                path: path.clone(),
            },
            &[],
            log,
        )
        .await?;
    mask(&answer).ok_or_else(|| unreadable("your permissions"))
}

/// The mask in an answer: the object itself, or under the property's name.
pub fn mask(answer: &Value) -> Option<PermissionMask> {
    PermissionMask::from_value(answer).or_else(|| {
        ["EffectiveBasePermissions", "value"]
            .iter()
            .find_map(|key| PermissionMask::from_value(answer.get(key)?))
    })
}

/// On a web, a list or a row: whether it has stopped following the
/// permissions of what holds it.
pub const UNIQUE: &str = "HasUniqueRoleAssignments";

/// Rows in one page, and in the smaller pages tried when one passes the
/// limit on the size of an answer, as wide columns can make it.
const PAGES: [usize; 3] = [500, 100, 10];

/// The lists of a web. No `$top`: SharePoint would send that many and no
/// link to the rest (Observed).
pub async fn lists(
    transport: &Transport,
    web: &Place,
    hidden: bool,
    log: Log<'_>,
) -> Result<Listing> {
    let mut query = vec![("$select", List::SELECT), ("$expand", "RootFolder")];
    if !hidden {
        query.push(("$filter", "Hidden eq false"));
    }
    transport
        .list(&ReadRoute::Lists(web.clone()), &query, None, log)
        .await
}

/// Whether the web has permissions of its own. A top-level one always has.
pub async fn own_permissions(
    transport: &Transport,
    web: &Place,
    log: Log<'_>,
) -> Result<Option<bool>> {
    let route = ReadRoute::Web(web.clone());
    transport
        .get(&route, &[("$select", UNIQUE)], log)
        .await
        .map(|answer| answer.get(UNIQUE).and_then(Value::as_bool))
}

/// The lists of a web, each with `UNIQUE`, which
/// SharePoint sends only when asked.
pub async fn lists_with_inheritance(
    transport: &Transport,
    web: &Place,
    hidden: bool,
    log: Log<'_>,
) -> Result<Listing> {
    let select = format!("{},{UNIQUE}", List::SELECT);
    let mut query = vec![("$select", select.as_str()), ("$expand", "RootFolder")];
    if !hidden {
        query.push(("$filter", "Hidden eq false"));
    }
    transport
        .list(&ReadRoute::Lists(web.clone()), &query, None, log)
        .await
}

/// One list with `UNIQUE`.
pub async fn list_with_inheritance(
    transport: &Transport,
    web: &Place,
    list: &ListRef,
    log: Log<'_>,
) -> Result<Value> {
    let select = format!("{},{UNIQUE}", List::SELECT);
    let route = ReadRoute::List {
        web: web.clone(),
        list: list.clone(),
    };
    let query = [("$select", select.as_str()), ("$expand", "RootFolder")];
    transport
        .get(&route, &query, log)
        .await
        .and_then(|answer| filled(answer, "the list"))
}

pub async fn list(
    transport: &Transport,
    web: &Place,
    list: &ListRef,
    log: Log<'_>,
) -> Result<List> {
    transport
        .get(
            &ReadRoute::List {
                web: web.clone(),
                list: list.clone(),
            },
            &[("$select", List::SELECT), ("$expand", "RootFolder")],
            log,
        )
        .await
        .and_then(|answer| filled(answer, "the list"))
        .map(|answer| List::read(&answer))
}

pub async fn columns(
    transport: &Transport,
    web: &Place,
    list: ListRef,
    hidden: bool,
    origin: bool,
    log: Log<'_>,
) -> Result<Listing> {
    let select = if origin {
        Column::SELECT_WITH_ORIGIN
    } else {
        Column::SELECT
    };
    let mut query = vec![("$select", select)];
    if !hidden {
        query.push(("$filter", "Hidden eq false"));
    }
    let route = ReadRoute::Columns {
        web: web.clone(),
        list,
    };
    transport.list(&route, &query, None, log).await
}

/// Where the lookup columns of a list get their values.
pub async fn lookups(
    transport: &Transport,
    web: &Place,
    list: ListRef,
    log: Log<'_>,
) -> Result<Listing> {
    let route = ReadRoute::Columns {
        web: web.clone(),
        list,
    };
    let query = [("$select", LookupSource::SELECT)];
    transport.list(&route, &query, None, log).await
}

/// The recycle bin of the site collection, or of the web alone. No `$top`:
/// for lists, SharePoint then sends no link to the rest.
pub async fn recycle_bin(
    transport: &Transport,
    place: &Place,
    whole: bool,
    stage: Option<u8>,
    log: Log<'_>,
) -> Result<Listing> {
    let route = if whole {
        ReadRoute::SiteRecycleBin(place.clone())
    } else {
        ReadRoute::WebRecycleBin(place.clone())
    };
    let filter = stage.map(|stage| format!("ItemState eq {stage}"));
    let mut query = vec![("$select", Deleted::SELECT)];
    if let Some(filter) = &filter {
        query.push(("$filter", filter));
    }
    transport.list(&route, &query, None, log).await
}

/// One entry of a recycle bin.
pub async fn deleted(
    transport: &Transport,
    place: &Place,
    whole: bool,
    id: Uuid,
    log: Log<'_>,
) -> Result<Deleted> {
    let route = ReadRoute::RecycleBinEntry {
        web: place.clone(),
        whole,
        id,
    };
    transport
        .get(&route, &[("$select", Deleted::SELECT)], log)
        .await
        .map(|value| Deleted::read(&value))
}

/// Whether something has permissions of its own.
pub async fn inheritance(
    transport: &Transport,
    web: &Place,
    on: Securable,
    path: &ServerRelativePath,
    log: Log<'_>,
) -> Result<Option<bool>> {
    let route = security(web, on, path, Security::Inheritance);
    transport
        .get(&route, &[("$select", UNIQUE)], log)
        .await
        .map(|answer| answer.get(UNIQUE).and_then(Value::as_bool))
}

/// What tells something from anything else that is at its path later, and
/// whether it has permissions of its own. Both, or an error.
pub async fn identity(
    transport: &Transport,
    web: &Place,
    on: Securable,
    path: &ServerRelativePath,
    log: Log<'_>,
) -> Result<(Uuid, bool)> {
    let route = security(web, on, path, Security::Inheritance);
    // The number of a row is that of another row in another library.
    let (id, select) = match on {
        Securable::File | Securable::Folder => ("GUID", "GUID,HasUniqueRoleAssignments"),
        Securable::List | Securable::Web => ("Id", "Id,HasUniqueRoleAssignments"),
    };
    let answer = transport.get(&route, &[("$select", select)], log).await?;
    let id = text(&answer, &[id]).and_then(|id| Uuid::parse_str(&id).ok());
    match (id, answer.get(UNIQUE).and_then(Value::as_bool)) {
        (Some(id), Some(own)) => Ok((id, own)),
        _ => Err(unreadable("whether it has permissions of its own")),
    }
}

/// The roles that can be given in a site.
pub async fn roles(transport: &Transport, web: &Place, log: Log<'_>) -> Result<Listing> {
    let route = ReadRoute::Roles(web.clone());
    transport
        .list(&route, &[("$select", Role::SELECT)], None, log)
        .await
}

/// The nearest thing with permissions of its own, whatever kind it is.
pub async fn defined_at(
    transport: &Transport,
    web: &Place,
    on: Securable,
    path: &ServerRelativePath,
    log: Log<'_>,
) -> Result<Value> {
    transport
        .get(&security(web, on, path, Security::DefinedAt), &[], log)
        .await
        .and_then(|answer| filled(answer, "where the permissions are defined"))
}

/// Who was given which rights, inherited ones included.
pub async fn assignments(
    transport: &Transport,
    web: &Place,
    on: Securable,
    path: &ServerRelativePath,
    log: Log<'_>,
) -> Result<Listing> {
    let query = [
        ("$select", Assignment::SELECT),
        ("$expand", "Member,RoleDefinitionBindings"),
    ];
    let route = security(web, on, path, Security::Assignments);
    transport.list(&route, &query, None, log).await
}

/// Some rows of a list, each with who was given which rights on it.
pub async fn assignments_of_rows(
    transport: &Transport,
    web: &Place,
    list: &ListRef,
    ids: &[u64],
    log: Log<'_>,
) -> Result<Listing> {
    let filter: Vec<String> = ids.iter().map(|id| format!("Id eq {id}")).collect();
    let select: Vec<String> = Assignment::SELECT
        .split(',')
        .map(|name| format!("RoleAssignments/{name}"))
        .collect();
    let query = [
        ("$top", &*ids.len().to_string()),
        ("$select", &*format!("Id,{}", select.join(","))),
        (
            "$expand",
            "RoleAssignments/Member,RoleAssignments/RoleDefinitionBindings",
        ),
        ("$filter", &*filter.join(" or ")),
    ];
    let route = ReadRoute::Rows {
        web: web.clone(),
        list: list.clone(),
    };
    transport.list(&route, &query, None, log).await
}

fn security(web: &Place, on: Securable, path: &ServerRelativePath, what: Security) -> ReadRoute {
    ReadRoute::SecurityOf {
        web: web.clone(),
        on,
        path: path.clone(),
        what,
    }
}

/// The administrators among the users of a site collection.
pub async fn site_admins(transport: &Transport, web: &Place, log: Log<'_>) -> Result<Listing> {
    let route = ReadRoute::SiteUsers(web.clone());
    let query = [
        ("$select", Member::SELECT),
        ("$filter", "IsSiteAdmin eq true"),
    ];
    transport.list(&route, &query, None, log).await
}

/// Everybody whom a site collection knows.
pub async fn site_users(transport: &Transport, web: &Place, log: Log<'_>) -> Result<Listing> {
    let route = ReadRoute::SiteUsers(web.clone());
    transport
        .list(&route, &[("$select", Member::SELECT)], None, log)
        .await
}

/// Whoever has this login name among the users of a site collection.
pub async fn site_user(
    transport: &Transport,
    web: &Place,
    login: &str,
    log: Log<'_>,
) -> Result<Listing> {
    let route = ReadRoute::SiteUsers(web.clone());
    // The query is encoded when the request is built.
    let filter = format!("LoginName eq '{}'", login.replace('\'', "''"));
    let query = [("$select", Member::SELECT), ("$filter", filter.as_str())];
    transport.list(&route, &query, None, log).await
}

pub async fn groups(transport: &Transport, web: &Place, log: Log<'_>) -> Result<Listing> {
    let route = ReadRoute::Groups(web.clone());
    transport
        .list(&route, &[("$select", Group::SELECT)], None, log)
        .await
}

/// These groups and who is in each, in one request.
pub async fn groups_with_members(
    transport: &Transport,
    web: &Place,
    ids: &[u32],
    log: Log<'_>,
) -> Result<Listing> {
    let filter: Vec<String> = ids.iter().map(|id| format!("Id eq {id}")).collect();
    let select: Vec<String> = Member::SELECT
        .split(',')
        .map(|name| format!("Users/{name}"))
        .collect();
    let query = [
        ("$select", &*format!("Id,{}", select.join(","))),
        ("$expand", "Users"),
        ("$filter", &*filter.join(" or ")),
    ];
    let route = ReadRoute::Groups(web.clone());
    transport.list(&route, &query, None, log).await
}

pub async fn group(
    transport: &Transport,
    web: &Place,
    group: &GroupRef,
    log: Log<'_>,
) -> Result<Group> {
    let route = ReadRoute::Group {
        web: web.clone(),
        group: group.clone(),
    };
    transport
        .get(&route, &[("$select", Group::SELECT)], log)
        .await
        .and_then(|answer| filled(answer, "the group"))
        .map(|answer| Group::read(&answer))
}

pub async fn members(
    transport: &Transport,
    web: &Place,
    group: u32,
    log: Log<'_>,
) -> Result<Listing> {
    let route = ReadRoute::Members {
        web: web.clone(),
        group,
    };
    transport
        .list(&route, &[("$select", Member::SELECT)], None, log)
        .await
}

/// Which rows to read, and what of them.
pub struct RowQuery<'a> {
    /// When empty, the columns that SharePoint sends unasked.
    pub fields: &'a [ODataField],
    /// Whether the rows are files, whose names SharePoint sends only when
    /// asked.
    pub library: bool,
    pub filter: Option<&'a ODataExpr>,
    pub limit: Option<usize>,
}

/// The `$select` and `$expand` that read `fields`, and always the id, so that
/// every row can be told from another.
fn row_options(fields: &[ODataField], library: bool) -> Vec<(&'static str, String)> {
    let mut names = vec!["Id"];
    let mut expanded: Vec<&str> = Vec::new();
    for field in fields {
        if !names.contains(&field.as_str()) {
            names.push(field.as_str());
        }
        if let Some(column) = field.expanded().filter(|column| !expanded.contains(column)) {
            expanded.push(column);
        }
    }
    let mut options = Vec::new();
    if !fields.is_empty() {
        options.push(("$select", names.join(",")));
    } else if library {
        options.push(("$select", "*,FileLeafRef,FileRef".to_owned()));
    }
    if !expanded.is_empty() {
        options.push(("$expand", expanded.join(",")));
    }
    options
}

/// One row by its id.
pub async fn row(
    transport: &Transport,
    web: &Place,
    list: ListRef,
    id: u32,
    fields: &[ODataField],
    library: bool,
    log: Log<'_>,
) -> Result<Value> {
    let options = row_options(fields, library);
    let query: Vec<(&str, &str)> = options
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    let route = ReadRoute::Row {
        web: web.clone(),
        list,
        id,
    };
    transport
        .get(&route, &query, log)
        .await
        .and_then(|answer| filled(answer, "the row"))
}

/// One row with its version.
pub async fn versioned_row(
    transport: &Transport,
    web: &Place,
    list: ListRef,
    id: u32,
    fields: &[ODataField],
    log: Log<'_>,
) -> Result<(Value, Option<String>)> {
    let options = row_options(fields, false);
    let query: Vec<(&str, &str)> = options
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    let route = ReadRoute::Row {
        web: web.clone(),
        list,
        id,
    };
    transport.get_versioned(&route, &query, log).await
}

pub async fn rows(
    transport: &Transport,
    web: &Place,
    list: ListRef,
    wanted: &RowQuery<'_>,
    log: Log<'_>,
) -> Result<Listing> {
    let options = row_options(wanted.fields, wanted.library);
    let mut query: Vec<(&str, &str)> = options
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    if let Some(filter) = wanted.filter {
        query.push(("$filter", filter.as_str()));
    }
    let route = ReadRoute::Rows {
        web: web.clone(),
        list,
    };
    let mut tops = PAGES
        .map(|page| wanted.limit.map_or(page, |limit| limit.min(page)))
        .to_vec();
    tops.dedup();
    // The longest part read so far, in case no reading gets to the end.
    let mut best = Listing::default();
    for top in tops {
        let top = top.to_string();
        let mut query = query.clone();
        query.insert(0, ("$top", &top));
        match transport
            .list(&route, &query, wanted.limit, &mut *log)
            .await
        {
            Err(error @ SpoError::TooLarge(..)) => {
                best.stopped.get_or_insert(error.to_string());
            }
            Err(error) if best.items.is_empty() => return Err(error),
            Err(error) => {
                let earlier = best.stopped.take().unwrap_or_default();
                best.stopped = Some(format!(
                    "{earlier}; reading in smaller pages failed: {error}"
                ));
                return Ok(best);
            }
            Ok(listing) if listing.distinct_rows() < best.distinct_rows() => {
                let why = listing.stopped.unwrap_or_else(|| {
                    "the list probably changed; run the command again".to_owned()
                });
                best.stopped = Some(format!(
                    "a second reading, in smaller pages, got fewer rows: {why}"
                ));
                if !listing.too_large {
                    return Ok(best);
                }
            }
            Ok(listing) if listing.too_large => best = listing,
            Ok(listing) => return Ok(listing),
        }
    }
    best.stopped = best
        .stopped
        .map(|reason| format!("{reason}; name the columns you need with --field"));
    Ok(best)
}
