//! SharePoint's own REST API (`_api`) on the host of a site. The shapes
//! read here are Assumptions until the live checks: each reader accepts the
//! forms that existing clients describe.

use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, SpoError};
use crate::http::{Log, Transport};
use crate::model::permission::PermissionMask;
use crate::model::wire::{says_something, text};
use crate::path::{Place, ServerRelativePath};
use crate::routes::{ReadRoute, Securable};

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
    let answer = transport
        .get(&ReadRoute::WebOf(place.clone()), &[], log)
        .await?;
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

pub async fn current_user(transport: &Transport, place: &Place, log: Log<'_>) -> Result<Value> {
    transport
        .get(
            &ReadRoute::CurrentUser(place.clone()),
            &[("$select", "Id,LoginName,Title,Email,IsSiteAdmin")],
            log,
        )
        .await
        .and_then(|answer| filled(answer, "you"))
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
