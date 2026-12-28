//! The tenant's `-admin` host. Microsoft does not document this API, so
//! what is asked here comes from the clients that use it (Community), and an
//! answer in another form is an error that says so.

use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, SpoError};
use crate::http::{Log, Transport};
use crate::model::wire::text;
use crate::routes::ReadPost;

fn changed(what: &str) -> SpoError {
    SpoError::message(format!(
        "SharePoint's administration API did not send {what} in the form this tool knows; \
         Microsoft does not document that API and may have changed it"
    ))
}

/// What the administration keeps about a site, and the site's id.
pub async fn site(transport: &Transport, address: &str, log: Log<'_>) -> Result<(Uuid, Value)> {
    let route = ReadPost::SiteProperties {
        address: address.to_owned(),
    };
    let site = transport.ask(&route, log).await?;
    let id = text(&site, &["SiteId"])
        .and_then(|id| Uuid::parse_str(&id).ok())
        .filter(|id| !id.is_nil());
    match id {
        Some(id) if text(&site, &["Url"]).is_some() => Ok((id, site)),
        _ => Err(changed("the site's id and address")),
    }
}

pub async fn site_administrators(
    transport: &Transport,
    site: Uuid,
    log: Log<'_>,
) -> Result<Vec<Value>> {
    let answer = transport
        .ask(&ReadPost::SiteAdministrators { site }, log)
        .await?;
    match answer.get("value") {
        Some(Value::Array(all)) => Ok(all.clone()),
        _ => Err(changed("the administrators")),
    }
}
