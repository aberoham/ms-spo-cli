//! SharePoint's own REST API (`_api`) on the host of a site. The shapes
//! read here are Assumptions until the live checks: each reader accepts the
//! forms that existing clients describe.

use serde_json::Value;
use uuid::Uuid;

use crate::error::{CorrelationId, ErrorKind, Result, SpoError};
use crate::http::{Listing, Log, PageSink, Transport, MAX_PAGES};
use crate::model::access::{Assignment, Role};
use crate::model::group::{Group, Member};
use crate::model::list::{Column, List, LookupSource};
use crate::model::permission::PermissionMask;
use crate::model::recycle_bin::Deleted;
use crate::model::wire::{says_something, text};
use crate::odata::{ODataExpr, ODataField};
use crate::path::{Place, ServerRelativePath};
use crate::routes::{GroupRef, ListRef, ReadPost, ReadRoute, Securable, Security};
use crate::surface::spans::{self, most_windows, Indexes, Window};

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

/// Where the folder with this id is, in the same web.
pub async fn folder_by_id(
    transport: &Transport,
    web: &Place,
    id: Uuid,
    log: Log<'_>,
) -> Result<Place> {
    let answer = transport
        .get(
            &ReadRoute::FolderPath {
                web: web.clone(),
                id,
            },
            &[("$select", "ServerRelativeUrl")],
            log,
        )
        .await?;
    let path = text(&answer, &["ServerRelativeUrl"])
        .and_then(|path| ServerRelativePath::from_decoded(&path).ok())
        .ok_or_else(|| unreadable("where the folder is"))?;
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

/// What one principal was given on something, asked for alone, as it came.
/// A refusal is for the caller to read: after a role was taken away, a 404
/// can be the answer that was hoped for.
pub async fn assignment_of(
    transport: &Transport,
    web: &Place,
    on: Securable,
    path: &ServerRelativePath,
    principal: u32,
    log: Log<'_>,
) -> Result<Value> {
    let query = [
        ("$select", Assignment::SELECT),
        ("$expand", "Member,RoleDefinitionBindings"),
    ];
    let route = security(web, on, path, Security::AssignmentOf(principal));
    transport.get(&route, &query, log).await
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

/// One of the people of a site collection, by their number there, as it
/// came.
pub async fn site_user_by_id(
    transport: &Transport,
    web: &Place,
    id: u32,
    log: Log<'_>,
) -> Result<Value> {
    let route = ReadRoute::SiteUser {
        web: web.clone(),
        id,
    };
    transport
        .get(&route, &[("$select", Member::SELECT)], log)
        .await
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

/// Whoever has this email address among the users of a site collection. A
/// guest has their own address here, and not in their login name (Community).
/// Whether SharePoint compares the letters exactly is not known, so the
/// caller compares again.
pub async fn site_users_by_email(
    transport: &Transport,
    web: &Place,
    email: &str,
    log: Log<'_>,
) -> Result<Listing> {
    let route = ReadRoute::SiteUsers(web.clone());
    // The query is encoded when the request is built.
    let filter = format!("Email eq '{}'", email.replace('\'', "''"));
    let query = [("$select", Member::SELECT), ("$filter", filter.as_str())];
    transport.list(&route, &query, None, log).await
}

/// What SharePoint's search for people answered.
pub enum PersonSearch {
    /// One entry, which says whether it stands for one principal; every
    /// entry below it, at any depth; and the correlation id of the answer,
    /// for an error about what it says.
    Entry {
        entry: Value,
        beside: Vec<Value>,
        correlation: CorrelationId,
    },
    /// A form that this tool does not know: the search was not really asked.
    UnknownForm { correlation: CorrelationId },
}

/// What SharePoint's search for people makes of an address: one entry. It
/// comes as JSON inside a text (Community); an entry that comes as it is, or
/// in the older wrapping, is read too. Anything else is `UnknownForm`, and
/// never "nobody".
pub async fn find_person(
    transport: &Transport,
    web: &Place,
    text: &str,
    log: Log<'_>,
) -> Result<PersonSearch> {
    let route = ReadPost::FindPerson {
        web: web.clone(),
        text: text.to_owned(),
    };
    let (answer, correlation) = transport.ask(&route, log).await?;
    let inner = [
        answer.get("value"),
        answer
            .get("d")
            .and_then(|d| d.get("ClientPeoplePickerResolveUser")),
        Some(&answer),
    ]
    .into_iter()
    .flatten()
    .find_map(|part| match part {
        Value::String(json) => serde_json::from_str::<Value>(json).ok(),
        entry if entry.get("IsResolved").is_some() => Some(entry.clone()),
        _ => None,
    });
    Ok(match inner.as_ref().map(matches_of) {
        Some(Some(beside)) => PersonSearch::Entry {
            entry: inner.unwrap_or_default(),
            beside,
            correlation,
        },
        _ => PersonSearch::UnknownForm { correlation },
    })
}

/// How deep the matches of an entry are followed, and how many are read in
/// all. An answer with more is not understood: it is not read in part.
const MATCH_LEVELS: usize = 4;
const MOST_MATCHES: usize = 100;

/// Every entry below one entry of the search for people: its matches, theirs,
/// and so on. `None` if any part that is used, at any depth, has another form
/// than was seen, or if there is more than is followed. A part in another
/// form is not a part that is missing, and one entry that cannot be read
/// makes the whole answer one that is not understood.
fn matches_of(entry: &Value) -> Option<Vec<Value>> {
    fn walk(entry: &Value, level: usize, all: &mut Vec<Value>) -> Option<()> {
        let absent_or = |name: &str, fits: fn(&Value) -> bool| {
            entry
                .get(name)
                .is_none_or(|part| part.is_null() || fits(part))
        };
        let fits = entry.get("IsResolved").is_some_and(Value::is_boolean)
            && entry.get("Key").is_some_and(Value::is_string)
            && absent_or("EntityData", Value::is_object)
            && absent_or("MultipleMatches", Value::is_array);
        if !fits {
            return None;
        }
        let below = entry.get("MultipleMatches").and_then(Value::as_array);
        for other in below.into_iter().flatten() {
            if level == MATCH_LEVELS || all.len() == MOST_MATCHES {
                return None;
            }
            all.push(other.clone());
            walk(other, level + 1, all)?;
        }
        Some(())
    }
    let mut all = Vec::new();
    walk(entry, 0, &mut all)?;
    Some(all)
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

/// One member of a group, asked for alone, as it came.
pub async fn member(
    transport: &Transport,
    web: &Place,
    group: u32,
    member: u32,
    log: Log<'_>,
) -> Result<Value> {
    let route = ReadRoute::Member {
        web: web.clone(),
        group,
        member,
    };
    transport
        .get(&route, &[("$select", Member::SELECT)], log)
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

/// The rows, held whole. `read_rows` is for a list that may be too long
/// for that, and for a filter that the list view threshold may refuse.
pub async fn rows(
    transport: &Transport,
    web: &Place,
    list: ListRef,
    wanted: &RowQuery<'_>,
    log: Log<'_>,
) -> Result<Listing> {
    let route = ReadRoute::Rows {
        web: web.clone(),
        list,
    };
    rows_at(transport, &route, wanted, log).await
}

/// The same for the rows at `route`.
async fn rows_at(
    transport: &Transport,
    route: &ReadRoute,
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
    let mut tops = PAGES
        .map(|page| wanted.limit.map_or(page, |limit| limit.min(page)))
        .to_vec();
    tops.dedup();
    // The longest part read so far, in case no reading gets to the end.
    let mut best = Listing::default();
    for top in tops {
        let most = most_pages(top);
        let top = top.to_string();
        let mut query = query.clone();
        query.insert(0, ("$top", &top));
        match transport
            .pages(route, &query, wanted.limit, most, None, &mut *log)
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

/// The most items that a list or library holds (Docs: SharePoint limits).
const MOST_ROWS: usize = 30_000_000;

/// The pages after which a read of rows stops, for pages of `top` rows:
/// enough for the largest list that SharePoint allows, and `MAX_PAGES` more
/// for folders, a short page and rows added meanwhile. A read that has not
/// ended by then is not getting anywhere. A fixed number of pages would be
/// a ceiling on rows that nobody chose: 500 pages of 10 are 5,000 rows.
pub fn most_pages(top: usize) -> usize {
    MOST_ROWS / top.max(1) + MAX_PAGES
}

/// The ids in one window when a filter is read in windows of ID. SharePoint
/// refuses a query that has to look through more than 5,000 rows (Docs),
/// and a window of this size cannot hold more than 4,000, whatever the
/// filter does. It is under the threshold and not on it, because nobody
/// has seen on which side of 5,000 the line is, and a window that is
/// refused costs more than a quarter more windows.
pub const WINDOW: u64 = 4000;
/// A refused window is halved down to this size. If SharePoint refuses even
/// this, it is not using the index on ID, and smaller windows would not
/// change that.
pub const SMALLEST_WINDOW: u64 = 500;

/// The highest id that a row can have: SharePoint counts them in 32 bits
/// with a sign (Docs: `SPListItem.ID` is an `Int32`). A newest row above it
/// is not an answer to go by, and would mean windows without end.
pub const HIGHEST_ID: u64 = i32::MAX as u64;

/// How a filtered read went when SharePoint refused it whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Windows {
    /// The id of the newest row, where the read was to end.
    pub highest: u64,
    /// The size of the last window asked for.
    pub size: u64,
    /// Whether every id from 1 to `highest` was in a window that answered
    /// to its end.
    pub whole: bool,
}

/// What `read_rows` read.
#[derive(Debug, Default)]
pub struct RowsRead {
    /// Without the rows when a sink took them.
    pub listing: Listing,
    /// The rows read, wherever they went.
    pub count: usize,
    /// A sink took the rows, and their ids did not rise from one to the next,
    /// so that a row sent twice would not have been noticed.
    pub unordered: bool,
    /// Rows that a sink did not get, because each had the id of the row
    /// before it: the same row, sent twice.
    pub repeated: usize,
    /// Set when the rows were read in windows of ID.
    pub windows: Option<Windows>,
    /// Set when the rows were read in windows of the filter's column, after
    /// windows of ID were refused.
    pub column: Option<ColumnWindows>,
}

/// How a filtered read went when SharePoint refused it whole and in windows
/// of ID, and the filter's column has an index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnWindows {
    pub column: String,
    /// The windows asked for, refused ones included.
    pub asked: usize,
    /// Whether every window of the filter's range answered to its end.
    pub whole: bool,
}

/// The ids that went to the sink, one bit each, so that a row which comes
/// in two windows of a column is given out once. Ids are counted from 1 and
/// are seldom far above the number of rows.
#[derive(Debug, Default)]
struct Seen(Vec<u64>);

impl Seen {
    /// Whether the id is new.
    fn insert(&mut self, id: u64) -> bool {
        let (word, bit) = ((id / 64) as usize, 1 << (id % 64));
        if self.0.len() <= word {
            self.0.resize(word + 1, 0);
        }
        let new = self.0[word] & bit == 0;
        self.0[word] |= bit;
        new
    }
}

/// The rows of a list of any size. With a `sink` they are handed over page
/// by page and never held whole.
///
/// A filter that SharePoint refuses with the list view threshold error is
/// not sent again. The rows are read in windows of ID instead: the same
/// filter, and before it a range of ids, which always have an index. If
/// SharePoint refuses those too and nothing was given out, the columns of
/// the list are read, and a range on one column that has an index is read
/// in windows of that column (`in_windows_of_column`).
pub async fn read_rows(
    transport: &Transport,
    web: &Place,
    list: ListRef,
    wanted: &RowQuery<'_>,
    sink: Option<PageSink<'_>>,
    log: Log<'_>,
) -> Result<RowsRead> {
    let route = ReadRoute::Rows {
        web: web.clone(),
        list,
    };
    read_rows_at(transport, &route, wanted, sink, log).await
}

/// The rows that the site's list of users and groups holds for sharing
/// links, read like the rows of any list: in pages, and in windows of ID
/// when the list view threshold refuses the filter. `wanted` names the
/// filter. The list has no address of its own here, so nothing else of it
/// can be asked for.
pub async fn user_info_rows(
    transport: &Transport,
    web: &Place,
    wanted: &RowQuery<'_>,
    log: Log<'_>,
) -> Result<RowsRead> {
    let route = ReadRoute::SiteUserInfoRows(web.clone());
    read_rows_at(transport, &route, wanted, None, log).await
}

/// `read_rows` for the rows at `route`.
async fn read_rows_at(
    transport: &Transport,
    route: &ReadRoute,
    wanted: &RowQuery<'_>,
    sink: Option<PageSink<'_>>,
    log: Log<'_>,
) -> Result<RowsRead> {
    let options = row_options(wanted.fields, wanted.library);
    let asked = Asked {
        transport,
        route,
        options: &options,
        limit: wanted.limit,
    };
    let mut held = Vec::new();
    let streamed = sink.is_some();
    let mut keep = |rows: Vec<Value>| -> Result<()> {
        held.extend(rows);
        Ok(())
    };
    let whole = match sink {
        // Held whole, a page that is too large is read again from the
        // start, and the longer reading kept.
        None => rows_at(transport, route, wanted, &mut *log)
            .await
            .map(|listing| RowsRead {
                count: listing.items.len(),
                listing,
                ..RowsRead::default()
            }),
        Some(sink) => {
            let mut stream = Stream::new(sink);
            let read = Reading {
                transport,
                route,
                options: &options,
                filter: wanted.filter.map(|filter| filter.as_str().to_owned()),
                limit: wanted.limit,
                within: None,
            };
            let listing = read.run(&mut stream, &mut *log).await;
            // The windows below go on where this left off: nothing, if the
            // threshold refused the first page.
            match listing {
                Ok(listing) => Ok(stream.read(listing, None)),
                Err(error) if stream.count == 0 && refused_by_threshold(&error) => {
                    return match wanted.filter {
                        Some(filter) => in_windows(&asked, filter, stream, error, log).await,
                        None => Err(error),
                    };
                }
                Err(error) => Err(error),
            }
        }
    };
    match (whole, wanted.filter) {
        (Err(error), Some(filter)) if !streamed && refused_by_threshold(&error) => {
            let stream = Stream::new(&mut keep);
            let mut read = in_windows(&asked, filter, stream, error, log).await?;
            // Each row is in one window only; within a window the order is
            // SharePoint's.
            held.sort_by_key(|row| row.get("Id").and_then(Value::as_u64));
            read.listing.items = held;
            // Held whole, a row sent twice is found by counting.
            read.unordered = false;
            Ok(read)
        }
        (whole, _) => whole,
    }
}

fn refused_by_threshold(error: &SpoError) -> bool {
    error.kind() == Some(ErrorKind::ListViewThreshold)
}

/// Where the rows go, and what is known of those that went.
struct Stream<'a> {
    sink: PageSink<'a>,
    count: usize,
    /// The highest id sent on.
    last: Option<u64>,
    /// The id of the row before this one.
    previous: Option<u64>,
    /// Rows that had the id of the row before them. They are not sent on
    /// and not counted.
    repeated: usize,
    unordered: bool,
    /// Every id sent on, kept while the read is in windows of a column:
    /// the ids of one window say nothing about those of the next.
    seen: Option<Seen>,
}

impl<'a> Stream<'a> {
    fn new(sink: PageSink<'a>) -> Self {
        Self {
            sink,
            count: 0,
            last: None,
            previous: None,
            repeated: 0,
            unordered: false,
            seen: None,
        }
    }

    fn read(self, mut listing: Listing, windows: Option<Windows>) -> RowsRead {
        listing.items.clear();
        RowsRead {
            listing,
            count: self.count,
            unordered: self.unordered,
            repeated: self.repeated,
            windows,
            column: None,
        }
    }
}

/// One read of rows to its end, in pages that get smaller when one is too
/// large for an answer.
struct Reading<'a> {
    transport: &'a Transport,
    route: &'a ReadRoute,
    options: &'a [(&'static str, String)],
    filter: Option<String>,
    limit: Option<usize>,
    /// The ids that the filter allows: from the first, and below the second.
    within: Option<(u64, u64)>,
}

impl Reading<'_> {
    /// An error when nothing was read; after that, `Listing::stopped` says
    /// why the read did not get to the end.
    ///
    /// The rows that went to the sink cannot be taken back, and a second
    /// reading from the start may not hold the same rows as the first. So
    /// smaller pages are tried only while this read has sent on nothing.
    /// After that, a page that is too large ends it.
    async fn run(&self, stream: &mut Stream<'_>, log: Log<'_>) -> Result<Listing> {
        let mut query: Vec<(&str, &str)> = self
            .options
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        if let Some(filter) = &self.filter {
            query.push(("$filter", filter));
        }
        let mut tops = PAGES
            .map(|page| self.limit.map_or(page, |limit| limit.min(page)))
            .to_vec();
        tops.dedup();
        let start = stream.count;
        let mut stopped: Option<String> = None;
        for top in tops {
            let most = most_pages(top);
            let top = top.to_string();
            let mut query = query.clone();
            query.insert(0, ("$top", &top));
            let mut outside = None;
            let mut nameless = None;
            let mut sink = |rows: Vec<Value>| -> Result<()> {
                let mut page = Vec::with_capacity(rows.len());
                for row in rows {
                    let id = row.get("Id").and_then(Value::as_u64);
                    let within = self
                        .within
                        .is_none_or(|(from, to)| id.is_some_and(|id| from <= id && id < to));
                    if !within {
                        // Neither sent on nor counted, and no page after it
                        // is asked for.
                        outside = Some(id);
                        break;
                    }
                    let known = id.filter(|id| (1..=HIGHEST_ID).contains(id));
                    if stream.seen.is_some() && known.is_none() {
                        // In windows of a column, a row is told from the
                        // rows of other windows by its id alone. Without
                        // one it is not sent on, and the read ends.
                        nameless = Some(row.get("Id").cloned());
                        break;
                    }
                    if id.is_some() && id == stream.previous {
                        // The same row again. Told without a list of every
                        // id: only the one before is kept.
                        stream.repeated += 1;
                        continue;
                    }
                    // In windows of a column, a row of an earlier window is
                    // told by its id.
                    let again = match (stream.seen.as_mut(), known) {
                        (Some(seen), Some(id)) => !seen.insert(id),
                        _ => false,
                    };
                    if again {
                        stream.repeated += 1;
                        continue;
                    }
                    match (stream.seen.is_some(), known) {
                        (true, Some(id)) => {
                            stream.previous = Some(id);
                            stream.last = stream.last.max(Some(id));
                        }
                        (false, _) if id.is_some_and(|id| stream.last.is_none_or(|l| id > l)) => {
                            stream.previous = id;
                            stream.last = id;
                        }
                        _ => {
                            stream.previous = id;
                            stream.unordered = true;
                        }
                    }
                    stream.count += 1;
                    page.push(row);
                }
                (stream.sink)(page)?;
                match (&outside, &nameless) {
                    (None, None) => Ok(()),
                    _ => Err(SpoError::message("a row outside its window")),
                }
            };
            let read = self
                .transport
                .pages(
                    self.route,
                    &query,
                    self.limit,
                    most,
                    Some(&mut sink),
                    &mut *log,
                )
                .await;
            if let Some(id) = nameless {
                let shown = id.map_or_else(|| "none".to_owned(), |id| id.to_string());
                return Ok(Listing {
                    stopped: Some(format!(
                        "SharePoint sent a row whose ID is not a number that a row can have \
                         ({shown}), so it could not be told whether the row came in another \
                         window too; the row was left out"
                    )),
                    ..Listing::default()
                });
            }
            if let Some(id) = outside {
                let shown = id.map_or_else(|| "without an ID".to_owned(), |id| format!("{id}"));
                return Ok(Listing {
                    stopped: Some(format!(
                        "SharePoint sent a row ({shown}) whose ID is outside the window asked \
                         for, so it did not apply the range of IDs; the row was left out"
                    )),
                    ..Listing::default()
                });
            }
            let sent_on = stream.count > start;
            let earlier = |stopped: Option<String>, error: &SpoError| {
                stopped.map_or_else(
                    || error.to_string(),
                    |earlier| format!("{earlier}; reading in smaller pages failed: {error}"),
                )
            };
            match read {
                Err(error @ SpoError::TooLarge(..)) if !sent_on => {
                    stopped.get_or_insert(error.to_string());
                }
                Err(error) if !sent_on && stopped.is_none() => return Err(error),
                Err(error) => {
                    return Ok(Listing {
                        stopped: Some(earlier(stopped, &error)),
                        ..Listing::default()
                    })
                }
                Ok(listing) if listing.too_large && !sent_on => {
                    stopped = stopped.or(listing.stopped);
                }
                Ok(mut listing) if listing.too_large => {
                    let why = listing.stopped.take().unwrap_or_default();
                    let last = stream
                        .last
                        .map_or_else(String::new, |last| format!(" (the highest ID was {last})"));
                    listing.stopped = Some(format!(
                        "{why}; the rows before that page were already given out{last}, so the \
                         read could not start again in smaller pages; name fewer columns with \
                         --field, or the ones you need, and run the command again"
                    ));
                    return Ok(listing);
                }
                Ok(listing) => return Ok(listing),
            }
        }
        let mut reason = stopped.unwrap_or_default();
        reason.push_str("; name the columns you need with --field");
        Ok(Listing {
            stopped: Some(reason),
            too_large: true,
            ..Listing::default()
        })
    }
}

/// The filtered rows, window of ids by window, from id 1 to the newest row
/// of the list. `refusal` is the threshold error that the whole filter got.
///
/// A row keeps its id for life, so it is in one window and no other: no row
/// is read twice or passed over because the read is in parts. What the
/// result is not is one moment of the list, no more than a read in pages.
async fn in_windows(
    asked: &Asked<'_>,
    filter: &ODataExpr,
    mut stream: Stream<'_>,
    refusal: SpoError,
    log: Log<'_>,
) -> Result<RowsRead> {
    let Asked {
        transport,
        route,
        options,
        limit,
    } = *asked;
    // Whether the columns have an index is not known yet: the columns of
    // the list are read only if the windows are refused too. Nobody can
    // give a column of SharePoint's own list of users an index, so there
    // is nothing to avoid the windows with.
    let advice = match asked.list() {
        Some(_) => Indexes::of(&filter_columns(filter.as_str()), None).advice(),
        None => OWN_LIST.to_owned(),
    };
    // The newest row. Ordering by ID uses the index that every list has.
    let newest = transport
        .pages(
            route,
            &[("$select", "Id"), ("$orderby", "ID desc"), ("$top", "1")],
            Some(1),
            1,
            None,
            &mut *log,
        )
        .await;
    let no_start = |refusal: SpoError, why: &str| {
        refusal.context(format!(
            "the rows could not be read in windows of ID either, because {why}; {advice}"
        ))
    };
    let highest = match newest {
        // One row, or none and no word of more. An answer that stopped for
        // any other reason says nothing about the newest row.
        Ok(listing) if listing.stopped.is_some() => {
            let why = listing.stopped.unwrap_or_default();
            let _ = writeln!(log, "The newest row of the list could not be read: {why}");
            return Err(no_start(refusal, "the newest row could not be read"));
        }
        Ok(listing) => listing
            .items
            .first()
            .map(|row| row.get("Id").and_then(Value::as_u64)),
        Err(error) => {
            let _ = writeln!(log, "The newest row of the list could not be read: {error}");
            return Err(refusal.context(format!(
                "the rows could not be read in windows of ID either, because the newest row \
                 could not be read; {advice}"
            )));
        }
    };
    let highest = match highest {
        // No row that this account can see.
        None => 0,
        // Ids start at 1. A negative one is no `u64`, and is a row without
        // its ID below.
        Some(Some(id)) if id == 0 || id > HIGHEST_ID => {
            return Err(no_start(
                refusal,
                &format!("the newest row has the ID {id}, which no row of a list can have"),
            ))
        }
        Some(Some(id)) => id,
        Some(None) => {
            return Err(refusal.context(format!(
                "the rows could not be read in windows of ID either, because the newest row \
                 came without its ID; {advice}"
            )))
        }
    };
    let _ = writeln!(
        log,
        "The list is over SharePoint's list view threshold, and the filter could not be answered \
         at once. Reading it in windows of ID, up to ID {highest}."
    );
    let mut size = WINDOW;
    let mut from = 1;
    let mut listing = Listing::default();
    let not_read = |from: u64, why: &str| {
        format!("the rows with an ID from {from} to {highest} were not all read: {why}")
    };
    while from <= highest {
        let left = limit.map(|limit| limit.saturating_sub(stream.count));
        if left == Some(0) {
            // The windows left were not looked at, so they may be empty.
            listing.limited = true;
            break;
        }
        let Some((_, to)) = window(from, size, highest) else {
            // Cannot be, while `from` is not above `highest`; and if it
            // were, the loop would not end.
            listing.stopped = Some(not_read(from, "the next window of IDs is empty"));
            break;
        };
        // The ids in this window. The last window of a list is shorter than
        // `size`.
        let span = to - from;
        let read = Reading {
            transport,
            route,
            options,
            filter: Some(format!(
                "(ID ge {from} and ID lt {to}) and ({})",
                filter.as_str()
            )),
            limit: left,
            within: Some((from, to)),
        };
        match read.run(&mut stream, &mut *log).await {
            Err(error) if refused_by_threshold(&error) && span > SMALLEST_WINDOW => {
                // Half of what was refused, so that the next request asks
                // for fewer ids: the same request is never sent again.
                size = (span / 2).max(SMALLEST_WINDOW);
            }
            Err(error) if refused_by_threshold(&error) && stream.count == 0 => {
                // Nothing was given out, so another way can start from
                // the beginning.
                let columns = asked.columns(&mut *log).await;
                if let Some(window) = asked.window(filter, columns.as_deref()) {
                    let _ = writeln!(
                        log,
                        "SharePoint refused the filter within {span} IDs too. The column {} has \
                         an index, so most likely the filter matches more rows than the list \
                         view threshold allows. Reading it in windows of {0}: the range of the \
                         filter in halves, each halved again when SharePoint refuses it, down \
                         to {}, and at most {} windows.",
                        window.column(),
                        window.smallest(),
                        most_windows()
                    );
                    return in_windows_of_column(asked, window, stream, error, log).await;
                }
                let advice = asked.advice(filter, columns.as_deref());
                return Err(error.context(format!(
                    "SharePoint refused the filter even within {span} IDs, so it does not use \
                     the index on ID for it; {advice}"
                )));
            }
            Err(error) if refused_by_threshold(&error) => {
                let columns = asked.columns(&mut *log).await;
                let advice = asked.advice(filter, columns.as_deref());
                listing.stopped = Some(not_read(
                    from,
                    &format!(
                        "SharePoint refused the filter even within {span} IDs ({error}); {advice}"
                    ),
                ));
                break;
            }
            Err(error) => {
                listing.stopped = Some(not_read(from, &error.to_string()));
                break;
            }
            Ok(part) => {
                if let Some(why) = part.stopped {
                    listing.stopped = Some(not_read(from, &why));
                    break;
                }
                if part.limited {
                    listing.limited = true;
                    break;
                }
                from = to;
            }
        }
    }
    let whole = listing.stopped.is_none() && !listing.limited;
    // Said only now: had the windows been refused, the columns would have been
    // read, and one of them might have an index already.
    if whole && highest > 0 && asked.list().is_some() {
        let _ = writeln!(
            log,
            "The windows of ID were answered. To do without them another time, {advice}."
        );
    }
    let windows = Windows {
        highest,
        size,
        whole,
    };
    Ok(stream.read(listing, Some(windows)))
}

/// The window that starts at `from`: the first id in it, and the first
/// above it. It holds `size` ids, or those up to `highest` if they are
/// fewer, and `highest` itself is in the last one. `None` when no id is
/// left.
fn window(from: u64, size: u64, highest: u64) -> Option<(u64, u64)> {
    let to = from.saturating_add(size).min(highest.saturating_add(1));
    (from < to).then_some((from, to))
}

/// What one read of rows asks with, whichever way it goes.
#[derive(Clone, Copy)]
struct Asked<'a> {
    transport: &'a Transport,
    route: &'a ReadRoute,
    options: &'a [(&'static str, String)],
    limit: Option<usize>,
}

/// What is said of a filter that the threshold refuses in SharePoint's own
/// list of users.
const OWN_LIST: &str = "this is SharePoint's own list of the site's users and groups, whose \
                        columns nobody can give an index";

impl Asked<'_> {
    /// The list whose rows are read, when it is one that has an address:
    /// its columns can then be asked for. `None` for SharePoint's own list
    /// of the site's users, of which nothing else is asked.
    fn list(&self) -> Option<(&Place, &ListRef)> {
        match self.route {
            ReadRoute::Rows { web, list } => Some((web, list)),
            _ => None,
        }
    }

    /// The columns of the list, as `list fields` asks for them, or `None`
    /// when they could not be read. Asked once, and only after SharePoint
    /// refused the filter within windows of ID.
    async fn columns(&self, log: Log<'_>) -> Option<Vec<Column>> {
        let (web, list) = self.list()?;
        let read = columns(self.transport, web, list.clone(), false, true, &mut *log).await;
        let why = match read {
            Ok(listing) => match listing.stopped {
                None => return Some(listing.items.iter().map(Column::read).collect()),
                Some(why) => why,
            },
            Err(error) => error.to_string(),
        };
        let _ = writeln!(
            log,
            "The columns of the list could not be read, so which of them has an index is not \
             known: {why}"
        );
        None
    }

    /// What to do about the refusal, with what the columns say.
    fn advice(&self, filter: &ODataExpr, columns: Option<&[Column]>) -> String {
        if self.list().is_none() {
            return OWN_LIST.to_owned();
        }
        let names = filter_columns(filter.as_str());
        let mut advice = Indexes::of(&names, columns).advice();
        let range = crate::odata::Range::parse(filter).is_some();
        if let ([name], false, Some(columns)) = (names.as_slice(), range, columns) {
            let column = spans::column(columns, name);
            if column.is_some_and(|column| column.indexed == Some(true)) {
                advice.push_str(
                    ". spo reads in windows of a column only when the filter is one comparison \
                     with ge, gt, lt or le, or two of them joined by 'and', on one column of \
                     dates or numbers",
                );
            }
        }
        advice
    }

    /// The filter as a window of its column, when it is a range on a column
    /// of dates or numbers that has an index.
    fn window(&self, filter: &ODataExpr, columns: Option<&[Column]>) -> Option<Window> {
        let range = crate::odata::Range::parse(filter)?;
        let column = spans::column(columns?, &range.column)?;
        Window::of(&range, column, self.transport.now())
    }
}

/// The filtered rows, window of the filter's column by window, from the
/// lowest values to the highest. `refusal` is the threshold error that the
/// last window of ids got; the filter whole was refused before it, so the
/// whole range is not asked for again: it is cut at once.
///
/// A window that the threshold refuses is cut in two, and each half is
/// another request, so nothing is sent twice. A window that cannot be cut
/// ends the read, and so do `MOST_WINDOWS` windows. SharePoint answered
/// narrow ranges of an indexed column of dates on one list (Observed); for a
/// column of numbers it is an Assumption. Either answer is taken.
async fn in_windows_of_column(
    asked: &Asked<'_>,
    whole: Window,
    mut stream: Stream<'_>,
    refusal: SpoError,
    log: Log<'_>,
) -> Result<RowsRead> {
    let column = whole.column().to_owned();
    let smallest = whole.smallest();
    let narrow = format!(
        "narrow the filter on {column} to a range that matches fewer rows, or read the list \
         without --filter"
    );
    // `Window::of` gives no window without a cut in it.
    let Some((below, above)) = whole.halves() else {
        return Err(refusal.context(format!(
            "the column {column} has an index, and the range of the filter cannot be read in \
             smaller windows of {column}; read the list without --filter"
        )));
    };
    let most = most_windows();
    stream.seen = Some(Seen::default());
    // The lowest window is on top.
    let mut left = vec![above, below];
    let mut listing = Listing::default();
    let mut windows = 0;
    let not_read = |window: &Window, why: &str| {
        format!(
            "the rows with a {column} from {} on were not all read: {why}",
            window.from()
        )
    };
    while let Some(window) = left.pop() {
        let rest = asked.limit.map(|limit| limit.saturating_sub(stream.count));
        if rest == Some(0) {
            listing.limited = true;
            break;
        }
        if windows == most {
            let why = format!("{most} windows were asked for, which is the most");
            if stream.count == 0 {
                // As at the smallest window: nothing was read, so the
                // refusal is the answer.
                return Err(refusal.context(format!(
                    "the column {column} has an index, and the rows could not be read in \
                     windows of {column} either: {why}, and no row was read; {narrow}"
                )));
            }
            listing.stopped = Some(not_read(&window, &format!("{why}; {narrow}")));
            break;
        }
        windows += 1;
        let read = Reading {
            transport: asked.transport,
            route: asked.route,
            options: asked.options,
            filter: Some(window.filter()),
            limit: rest,
            within: None,
        };
        match read.run(&mut stream, &mut *log).await {
            Err(error) if refused_by_threshold(&error) => {
                if let Some((below, above)) = window.halves() {
                    left.push(above);
                    left.push(below);
                    continue;
                }
                let why = format!(
                    "SharePoint refused the filter even within {smallest} of {column} ({}), so \
                     most likely more rows than the list view threshold allows have a value \
                     there",
                    window.filter()
                );
                if stream.count == 0 {
                    return Err(error.context(format!(
                        "the column {column} has an index, and the rows could not be read in \
                         windows of {column} either: {why}. {windows} windows were asked for \
                         and no row was read; read the list without --filter"
                    )));
                }
                listing.stopped = Some(not_read(&window, &format!("{why} ({error}); {narrow}")));
                break;
            }
            Err(error) => {
                listing.stopped = Some(not_read(&window, &error.to_string()));
                break;
            }
            Ok(part) => {
                if let Some(why) = part.stopped {
                    listing.stopped = Some(not_read(&window, &why));
                    break;
                }
                if part.limited {
                    listing.limited = true;
                    break;
                }
            }
        }
    }
    let whole = listing.stopped.is_none() && !listing.limited;
    let mut read = stream.read(listing, None);
    // Every id was looked up, so a row sent twice was noticed. A row
    // without an id could not be, and `unordered` is then still set.
    read.column = Some(ColumnWindows {
        column,
        asked: windows,
        whole,
    });
    Ok(read)
}

/// The columns that an OData filter names, each once, ID left out: it
/// always has an index. Text in quotes, numbers, operators and the names of
/// functions are passed over; of `Author/Title`, the column is `Author`.
pub fn filter_columns(filter: &str) -> Vec<String> {
    const WORDS: &[&str] = &[
        "eq", "ne", "gt", "ge", "lt", "le", "and", "or", "not", "null", "true", "false", "add",
        "sub", "mul", "div", "mod",
    ];
    let mut columns: Vec<String> = Vec::new();
    let mut rest = filter;
    while let Some(first) = rest.chars().next() {
        if first == '\'' {
            // To the closing quote; two quotes are one inside the text.
            let mut end = 1;
            loop {
                match rest[end..].find('\'') {
                    None => return columns,
                    Some(at) if rest[end + at + 1..].starts_with('\'') => end += at + 2,
                    Some(at) => {
                        end += at + 1;
                        break;
                    }
                }
            }
            rest = &rest[end..];
        } else if first.is_alphanumeric() || first == '_' {
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '/' | '.')))
                .unwrap_or(rest.len());
            let (word, after) = rest.split_at(end);
            rest = after;
            // `startswith(`, and `datetime'…'`.
            let named = after.trim_start().starts_with('(') || after.starts_with('\'');
            let column = word.split('/').next().unwrap_or(word);
            if !named
                && !first.is_numeric()
                && !WORDS.contains(&word.to_lowercase().as_str())
                && !column.eq_ignore_ascii_case("id")
                && !columns.iter().any(|known| known == column)
            {
                columns.push(column.to_owned());
            }
        } else {
            rest = &rest[first.len_utf8()..];
        }
    }
    columns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_columns_of_a_filter_are_found_and_nothing_else() {
        for (filter, columns) in [
            ("Status eq 'Open'", &["Status"][..]),
            ("ID gt 5 and Id lt 9", &[]),
            (
                "Modified ge datetime'2026-01-31T00:00:00Z' and Status ne null",
                &["Modified", "Status"],
            ),
            (
                "startswith(Title,'it''s and Status') or Amount gt 12.5",
                &["Title", "Amount"],
            ),
            ("Author/Title eq 'Megan' and Author/Id eq 7", &["Author"]),
            (
                "(OData__x00dc_ eq true) and not (Status eq 'a')",
                &["OData__x00dc_", "Status"],
            ),
            (
                "substringof('x', Title) and Status eq 'unclosed",
                &["Title", "Status"],
            ),
            ("Größe eq 1", &["Größe"]),
        ] {
            assert_eq!(filter_columns(filter), columns, "{filter}");
        }
    }

    /// Walked from 1, the windows hold every id up to the highest once, the
    /// highest included, also when that is the highest id there is.
    #[test]
    fn the_windows_hold_every_id_once_up_to_the_highest() {
        assert_eq!(window(1, WINDOW, 9000), Some((1, 4001)));
        assert_eq!(window(8001, WINDOW, 9000), Some((8001, 9001)));
        assert_eq!(window(9000, WINDOW, 9000), Some((9000, 9001)));
        assert_eq!(window(9001, WINDOW, 9000), None);
        assert_eq!(window(1, WINDOW, 0), None);
        assert_eq!(window(1, 0, 9000), None);
        // The top edge: the last window ends one above the highest id.
        let top = HIGHEST_ID;
        assert_eq!(window(top - 10, WINDOW, top), Some((top - 10, top + 1)));
        assert_eq!(window(top, SMALLEST_WINDOW, top), Some((top, top + 1)));
        assert_eq!(window(top + 1, WINDOW, top), None);
        assert_eq!(window(u64::MAX, WINDOW, u64::MAX), None);
        for (highest, size) in [(1, WINDOW), (4000, WINDOW), (4001, WINDOW), (12_345, 500)] {
            let (mut from, mut ids) = (1, 0);
            while let Some((first, to)) = window(from, size, highest) {
                assert_eq!(first, from);
                assert!(to - from <= size && to <= highest + 1);
                ids += to - from;
                from = to;
            }
            assert_eq!((from, ids), (highest + 1, highest));
        }
        // The same walk at the top edge, from just below it.
        let mut from = top - 9_000;
        let mut last = 0;
        while let Some((_, to)) = window(from, WINDOW, top) {
            last = to - 1;
            from = to;
        }
        assert_eq!(last, top);
    }

    #[test]
    fn every_id_is_seen_once() {
        let mut seen = Seen::default();
        for id in [1, 63, 64, 65, 9000, HIGHEST_ID / 4096] {
            assert!(seen.insert(id), "{id}");
            assert!(!seen.insert(id), "{id}");
        }
        assert!(seen.insert(2));
    }

    #[test]
    fn a_window_is_under_the_threshold_and_the_ceiling_fits_the_largest_list() {
        const { assert!(WINDOW < 5000 && SMALLEST_WINDOW < WINDOW) };
        for top in PAGES {
            assert!(most_pages(top) * top >= MOST_ROWS);
        }
    }
}
