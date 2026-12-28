//! The tenant's `-admin` host. Microsoft does not document this API, so
//! what is asked here comes from the clients that use it (Community), and an
//! answer in another form is an error that says so.

use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, SpoError};
use crate::http::{Log, Transport};
use crate::model::wire::text;
use crate::routes::ReadPost;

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
    let counted = ["@odata.count", "odata.count"]
        .iter()
        .find_map(|key| answer.get(*key))
        .and_then(|count| count.as_u64().or_else(|| count.as_str()?.parse().ok()));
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
