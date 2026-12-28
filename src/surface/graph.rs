//! Sites, libraries, files and tenant settings through Microsoft Graph.

use serde_json::Value;

use crate::error::{Result, SpoError};
use crate::http::{Listing, Log, Transport};
use crate::model::wire::{says_something, Drive, Item, Site, Version};
use crate::path::Place;
use crate::routes::ReadRoute;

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

pub async fn site(transport: &Transport, place: &Place, log: Log<'_>) -> Result<Site> {
    transport
        .get(&ReadRoute::SiteByPath(place.clone()), &[], log)
        .await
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

pub async fn tenant_settings(transport: &Transport, log: Log<'_>) -> Result<Value> {
    let settings = transport.get(&ReadRoute::TenantSettings, &[], log).await?;
    if says_something(&settings) {
        Ok(settings)
    } else {
        Err(SpoError::message("Graph's answer held no settings"))
    }
}
