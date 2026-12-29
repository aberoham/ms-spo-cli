//! The tenant's `-admin` host. Microsoft does not document this API, so
//! what is asked here comes from the clients that use it (Community) or from
//! what a tenant answered (Observed), and an answer in another form is an
//! error that says so.

use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, SpoError};
use crate::http::{Log, Transport};
use crate::model::wire::text;
use crate::routes::{ReadPost, ReadRoute};

fn changed(what: &str, correlation: &str) -> SpoError {
    let id = if correlation.is_empty() {
        String::new()
    } else {
        format!(" (correlation id {correlation})")
    };
    SpoError::message(format!(
        "SharePoint's administration API did not send {what} in the form this tool knows{id}; \
         Microsoft does not document that API and may have changed it"
    ))
}

/// What the administration keeps about a site, and the site's id.
pub async fn site(transport: &Transport, address: &str, log: Log<'_>) -> Result<(Uuid, Value)> {
    let route = ReadPost::SiteProperties {
        address: address.to_owned(),
    };
    let (site, correlation) = transport.ask(&route, log).await?;
    let id = text(&site, &["SiteId"])
        .and_then(|id| Uuid::parse_str(&id).ok())
        .filter(|id| !id.is_nil());
    match id {
        Some(id) if text(&site, &["Url"]).is_some() => Ok((id, site)),
        _ => Err(changed("the site's id and address", &correlation)),
    }
}

/// The settings of the tenant that the administration sends, in one object,
/// and why they are not all.
pub async fn settings(transport: &Transport, log: Log<'_>) -> Result<(Value, Option<String>)> {
    let (settings, correlation) = transport
        .get_with_id(&ReadRoute::AllSettings, &[], log)
        .await?;
    // A site has the first too, but not the second (Assumption).
    let known = ["SharingCapability", "StorageQuota"].iter().all(|key| {
        matches!(
            settings.get(*key),
            Some(Value::Number(_) | Value::String(_))
        )
    });
    if !known {
        return Err(changed("the tenant's settings", &correlation));
    }
    let reason = names_more(&settings).then(|| {
        "SharePoint has more settings than it sent, and this tool does not know how to ask for the \
         rest"
            .to_owned()
    });
    Ok((settings, reason))
}

/// Whether an answer names a next page.
fn names_more(answer: &Value) -> bool {
    answer.as_object().is_some_and(|answer| {
        answer.iter().any(|(key, value)| {
            let key = key.to_ascii_lowercase();
            (key.contains("nextstartindex") || key.ends_with("nextlink"))
                && !value.is_null()
                && value != ""
        })
    })
}

/// The service's own count, if it sends one.
fn counted(answer: &Value) -> Option<u64> {
    let count = ["@odata.count", "odata.count"]
        .iter()
        .find_map(|key| answer.get(*key))?;
    count.as_u64().or_else(|| count.as_str()?.parse().ok())
}

/// The sites of the tenant, and why they are not all.
pub async fn sites(
    transport: &Transport,
    with_onedrive: bool,
    log: Log<'_>,
) -> Result<(Vec<Value>, Option<String>)> {
    all_sites(transport, &ReadPost::Sites { with_onedrive }, log).await
}

/// The deleted sites, and why they are not all.
pub async fn deleted_sites(
    transport: &Transport,
    log: Log<'_>,
) -> Result<(Vec<Value>, Option<String>)> {
    all_sites(transport, &ReadPost::DeletedSites, log).await
}

/// The entries of one of the two lists of sites, and why they are not all.
/// Such an answer held nothing but the entries (Observed), so the page size
/// is not known. An answer that has more, or that looks like a full page, is
/// not passed off as whole.
async fn all_sites(
    transport: &Transport,
    route: &ReadPost,
    log: Log<'_>,
) -> Result<(Vec<Value>, Option<String>)> {
    let (answer, correlation) = transport.ask(route, log).await?;
    let Some(Value::Array(all)) = answer.get("value") else {
        return Err(changed("the sites", &correlation));
    };
    let more =
        names_more(&answer) || counted(&answer).is_some_and(|count| count > all.len() as u64);
    let reason = if more {
        Some(format!(
            "SharePoint has more than the {} sites it sent, and this tool does not know how to ask \
             for the rest",
            all.len()
        ))
    } else if !all.is_empty() && all.len() % 100 == 0 {
        Some(format!(
            "SharePoint sent exactly {} sites, which can be a full page with more behind it",
            all.len()
        ))
    } else {
        None
    };
    Ok((all.clone(), reason))
}

/// The administrators, and why they may not be all of them.
pub async fn site_administrators(
    transport: &Transport,
    site: Uuid,
    log: Log<'_>,
) -> Result<(Vec<Value>, Option<String>)> {
    let route = ReadPost::SiteAdministrators { site };
    let (answer, correlation) = transport.ask(&route, log).await?;
    let Some(Value::Array(all)) = answer.get("value") else {
        return Err(changed("the administrators", &correlation));
    };
    // Not seen to happen. Nobody knows how this list would go on.
    let more = ["@odata.nextLink", "odata.nextLink"]
        .iter()
        .any(|key| answer.get(*key).is_some_and(|link| !link.is_null()));
    let counted = counted(&answer);
    let short = more || counted.is_some_and(|count| count > all.len() as u64);
    let reason = short.then(|| {
        format!(
            "SharePoint has more administrators than the {} it sent, and this tool does not know \
             how to ask for the rest",
            all.len()
        )
    });
    Ok((all.clone(), reason))
}
