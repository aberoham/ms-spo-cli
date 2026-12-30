//! Sites, libraries, files and tenant settings through Microsoft Graph.

use serde_json::Value;
use uuid::Uuid;

use crate::error::{ErrorKind, Result, SpoError};
use crate::http::{Listing, Log, Transport};
use crate::model::directory::{Claim, Entry, Named, Part};
use crate::model::hit::{Hit, Page};
use crate::model::wire::{says_something, Drive, Item, Site, Version};
use crate::path::Place;
use crate::routes::{ReadPost, ReadRoute};

/// The tenant's root site. An answer proves that the token works.
pub async fn root_site(transport: &Transport, log: Log<'_>) -> Result<Value> {
    transport
        .get(
            &ReadRoute::RootSite,
            &[("$select", "id,webUrl,siteCollection")],
            log,
        )
        .await
}

/// Sites found by search. `*` is Graph's own way to ask for as many as it
/// will show (Community). The route takes neither `$top` nor `$select`
/// reliably, so neither is sent.
pub async fn search_sites(
    transport: &Transport,
    words: &str,
    limit: Option<usize>,
    log: Log<'_>,
) -> Result<Listing> {
    transport
        .list(&ReadRoute::SiteSearch, &[("search", words)], limit, log)
        .await
}

/// Every site of the tenant, page by page. Graph refuses it to a person
/// (Docs). No option is documented, so none is sent.
pub async fn all_sites(transport: &Transport, log: Log<'_>) -> Result<Listing> {
    transport.list(&ReadRoute::AllSites, &[], None, log).await
}

pub async fn site(transport: &Transport, place: &Place, log: Log<'_>) -> Result<Site> {
    transport
        .get(&ReadRoute::SiteByPath(place.clone()), &[], log)
        .await
        .map_err(|mut error| {
            if let Some(refusal) = error.api_mut() {
                if refusal.status == 423 && refusal.code == "notAllowed" {
                    refusal.kind = ErrorKind::SiteLocked;
                }
            }
            error
        })
        .map(|value| Site::read(&value))
        .and_then(|site| match site.id {
            Some(_) => Ok(site),
            None => Err(SpoError::message(
                "Graph's answer about the site lacks its id",
            )),
        })
}

/// The site's libraries. A list that stopped early is an error here,
/// because a missing library would be taken for one that does not exist.
pub async fn drives(transport: &Transport, site: &str, log: Log<'_>) -> Result<Vec<Drive>> {
    let listing = transport
        .list(
            &ReadRoute::SiteDrives { site: site.into() },
            &[("$select", "id,name,driveType,webUrl")],
            None,
            log,
        )
        .await?;
    match listing.stopped {
        Some(reason) => Err(SpoError::message(format!(
            "the site's libraries could not all be listed: {reason}"
        ))),
        None => Ok(listing.items.iter().map(Drive::read).collect()),
    }
}

/// An item by its address. Its site is not read, so this works for someone
/// who may open the file and not the site.
pub async fn item_by_address(transport: &Transport, address: &str, log: Log<'_>) -> Result<Item> {
    transport
        .get(
            &ReadRoute::ItemByAddress {
                address: address.into(),
            },
            &[("$select", Item::SELECT)],
            log,
        )
        .await
        .map(|value| Item::read(&value))
}

pub async fn item_by_path(
    transport: &Transport,
    drive: &str,
    parts: Vec<String>,
    log: Log<'_>,
) -> Result<Item> {
    transport
        .get(
            &ReadRoute::ItemByPath {
                drive: drive.into(),
                parts,
            },
            &[("$select", Item::SELECT)],
            log,
        )
        .await
        .map(|value| {
            let mut item = Item::read(&value);
            item.drive.get_or_insert_with(|| drive.to_owned());
            item
        })
}

/// What a folder holds under this name.
pub async fn item(transport: &Transport, drive: &str, item: &str, log: Log<'_>) -> Result<Item> {
    transport
        .get(
            &ReadRoute::Item {
                drive: drive.into(),
                item: item.into(),
            },
            &[("$select", Item::SELECT)],
            log,
        )
        .await
        .map(|value| Item::read(&value))
}

pub async fn child(
    transport: &Transport,
    drive: &str,
    folder: &str,
    name: &str,
    log: Log<'_>,
) -> Result<Item> {
    transport
        .get(
            &ReadRoute::ChildByName {
                drive: drive.into(),
                folder: folder.into(),
                name: name.into(),
            },
            &[("$select", Item::SELECT)],
            log,
        )
        .await
        .map(|value| {
            let mut item = Item::read(&value);
            item.drive.get_or_insert_with(|| drive.to_owned());
            item
        })
}

pub async fn children(
    transport: &Transport,
    drive: &str,
    item: &str,
    limit: Option<usize>,
    log: Log<'_>,
) -> Result<(Vec<Item>, Listing)> {
    let mut listing = transport
        .list(
            &ReadRoute::Children {
                drive: drive.into(),
                item: item.into(),
            },
            &[("$select", Item::SELECT), ("$top", "200")],
            limit,
            log,
        )
        .await?;
    let items = std::mem::take(&mut listing.items)
        .iter()
        .map(|value| {
            let mut item = Item::read(value);
            item.drive.get_or_insert_with(|| drive.to_owned());
            item
        })
        .collect();
    Ok((items, listing))
}

pub async fn versions(
    transport: &Transport,
    drive: &str,
    item: &str,
    log: Log<'_>,
) -> Result<(Vec<Version>, Listing)> {
    let mut listing = transport
        .list(
            &ReadRoute::Versions {
                drive: drive.into(),
                item: item.into(),
            },
            &[],
            None,
            log,
        )
        .await?;
    let versions = std::mem::take(&mut listing.items)
        .iter()
        .map(Version::read)
        .collect();
    Ok((versions, listing))
}

pub async fn permissions(
    transport: &Transport,
    drive: &str,
    item: &str,
    log: Log<'_>,
) -> Result<Listing> {
    let route = ReadRoute::ItemPermissions {
        drive: drive.into(),
        item: item.into(),
    };
    transport.list(&route, &[], None, log).await
}

/// The same for a library by its address, in one request.
pub async fn permissions_by_address(
    transport: &Transport,
    address: &str,
    log: Log<'_>,
) -> Result<Listing> {
    let route = ReadRoute::PermissionsByAddress {
        address: address.into(),
    };
    transport.list(&route, &[], None, log).await
}

/// The same by the row of the file or folder in its library, in one request.
pub async fn permissions_of_row(
    transport: &Transport,
    web: &Place,
    list: Uuid,
    row: u64,
    log: Log<'_>,
) -> Result<Listing> {
    let route = ReadRoute::PermissionsOfRow {
        web: web.clone(),
        list,
        row,
    };
    transport.list(&route, &[], None, log).await
}

/// The apps that have a role on a site.
pub async fn app_grants(transport: &Transport, site: &str, log: Log<'_>) -> Result<Listing> {
    let route = ReadRoute::AppGrants { site: site.into() };
    transport.list(&route, &[], None, log).await
}

/// One role of an app on a site, by the id of the permission, as it came.
pub async fn app_grant(transport: &Transport, site: &str, id: &str, log: Log<'_>) -> Result<Value> {
    let route = ReadRoute::AppGrant {
        site: site.into(),
        id: id.into(),
    };
    transport.get(&route, &[], log).await
}

/// One permission of an item, which may be a link.
pub async fn permission(
    transport: &Transport,
    drive: &str,
    item: &str,
    id: &str,
    log: Log<'_>,
) -> Result<Value> {
    let route = ReadRoute::ItemPermission {
        drive: drive.into(),
        item: item.into(),
        id: id.into(),
    };
    transport.get(&route, &[], log).await
}

pub async fn tenant_settings(transport: &Transport, log: Log<'_>) -> Result<Value> {
    let settings = transport.get(&ReadRoute::TenantSettings, &[], log).await?;
    if says_something(&settings) {
        Ok(settings)
    } else {
        Err(SpoError::message("Graph's answer held no settings"))
    }
}

/// A group of the directory: its name there, and whether it hides who is in
/// it.
pub async fn directory_group(transport: &Transport, id: Uuid, log: Log<'_>) -> Result<Named> {
    let route = ReadRoute::DirectoryGroup { id };
    transport
        .get(&route, &[("$select", Named::SELECT)], log)
        .await
        .map(|value| Named::read(&value))
}

/// The largest page that Graph gives of a group's members (Docs).
const DIRECTORY_PAGE: &str = "999";

/// Who is in a group of the directory directly, or who owns it: at most
/// `most` of them. `$count` goes with the header that the transport adds
/// (Docs), and lets the transport compare what came with what Graph counted.
pub async fn directory_people(
    transport: &Transport,
    claim: Claim,
    most: usize,
    log: Log<'_>,
) -> Result<Listing> {
    let route = match claim.part {
        Part::Members => ReadRoute::DirectoryMembers { group: claim.id },
        Part::Owners => ReadRoute::DirectoryOwners { group: claim.id },
    };
    let query = [
        ("$select", Entry::SELECT),
        ("$top", DIRECTORY_PAGE),
        ("$count", "true"),
    ];
    transport.list(&route, &query, Some(most), log).await
}

/// Microsoft calls 200 a reasonable page (Docs).
const SEARCH_PAGE: usize = 200;
/// Up to 10,000 results. A search that finds more needs a narrower query.
const SEARCH_PAGES: usize = 50;

/// What a search found, and why it may not be all.
#[derive(Debug, Default)]
pub struct Found {
    pub hits: Vec<Hit>,
    pub reasons: Vec<String>,
    pub limited: bool,
    /// Graph said that nothing more is there, and never how many it found.
    pub no_total: bool,
}

/// Everything that a query finds, or the first `limit` results. The next
/// page is asked for by position. By best match, the order changes in between
/// and results are lost (Observed), so a search that does not fit on one page
/// starts again with the last changed first. In that order a new tenant found
/// nothing at all, and said that this was everything (Observed): so the first
/// page is always by best match, and what it held and counted is kept. A
/// result that comes twice is kept once, and the number is compared with the
/// highest one that Graph gave.
pub async fn search(
    transport: &Transport,
    query: &str,
    limit: Option<usize>,
    log: Log<'_>,
) -> Result<Found> {
    let mut found = Found::default();
    let mut seen = std::collections::HashSet::new();
    let mut from = 0;
    let (mut unread, mut changed) = (0, false);
    let mut unread_before = 0;
    let mut total = None;
    // A number of our own making, below, is no total of Graph's.
    let mut said_total = false;
    let mut whole = false;
    let several_pages = limit.is_none_or(|limit| limit > SEARCH_PAGE);
    let mut newest_first = false;
    let mut in_this_order = std::collections::HashSet::new();
    // The page by best match is asked for besides.
    let last = SEARCH_PAGES + usize::from(several_pages);
    for number in 1..=last {
        let route = ReadPost::Search {
            query: query.to_owned(),
            from,
            size: limit.map_or(SEARCH_PAGE, |limit| limit.min(SEARCH_PAGE)),
            newest_first,
        };
        let page = match transport
            .ask(&route, &mut *log)
            .await
            .and_then(|(answer, _)| {
                Page::read(&answer).ok_or_else(|| {
                    SpoError::message(
                        "Graph's answer to the search is not in the form of one search",
                    )
                })
            }) {
            Ok(page) => page,
            Err(error) if number == 1 => return Err(error),
            Err(error) => {
                found.reasons.push(format!("page {number} failed: {error}"));
                break;
            }
        };
        changed |= page.changed;
        // A number that falls on the way does not say that nothing was lost.
        said_total |= page.total.is_some();
        total = total.max(page.total);
        let known = in_this_order.len();
        from += page.hits.len();
        for value in &page.hits {
            let hit = Hit::read(value);
            in_this_order.extend(hit.iter().map(|hit| hit.id.clone()));
            match hit {
                Some(hit) if seen.insert(hit.id.clone()) => found.hits.push(hit),
                Some(_) => {}
                None => unread += 1,
            }
        }
        if let Some(limit) = limit {
            // What is left may be only what the first page had already.
            let others = !several_pages || total.is_none_or(|total| total > limit);
            let reached = found.hits.len() == limit && page.more == Some(true) && others;
            if found.hits.len() > limit || reached {
                found.limited = true;
                found.hits.truncate(limit);
                break;
            }
        }
        match page.more {
            Some(false) => {
                whole = true;
                break;
            }
            Some(true) if several_pages && !newest_first => {
                newest_first = true;
                // There is at least one more, whatever the other order finds.
                total = total.max(Some(in_this_order.len() + unread + 1));
                from = 0;
                unread_before = std::mem::take(&mut unread);
                in_this_order.clear();
            }
            Some(true) if in_this_order.len() > known => {}
            Some(true) => {
                found.reasons.push(format!(
                    "page {number} had nothing new, although Microsoft Graph says that there is more"
                ));
                break;
            }
            None => {
                found
                    .reasons
                    .push("Microsoft Graph did not say whether there is more".to_owned());
                break;
            }
        }
        if number == last {
            found.reasons.push(format!(
                "the search did not end within {SEARCH_PAGES} pages; make the query narrower"
            ));
        }
    }
    found.no_total = whole && !said_total;
    // The same ones may have come in both orders.
    let unread = unread.max(unread_before);
    if unread > 0 {
        found
            .reasons
            .push(format!("{unread} results could not be read"));
    }
    if let Some(total) = total.filter(|total| whole && *total > found.hits.len() + unread) {
        found.reasons.push(format!(
            "Microsoft Graph says that it found {total} results and sent {} different ones",
            found.hits.len() + unread
        ));
    }
    if changed {
        found.reasons.push(
            "Microsoft Graph corrected the spelling of the query, so these are the results of \
             another one"
                .to_owned(),
        );
    }
    Ok(found)
}
