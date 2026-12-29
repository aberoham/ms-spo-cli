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

/// How far SharePoint is with a list of old versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportState {
    /// None was asked for in that file.
    None,
    InProgress,
    Completed,
    /// With what SharePoint said about it.
    Failed(Option<String>),
}

impl ReportState {
    pub fn word(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::InProgress => "inProgress",
            Self::Completed => "completed",
            Self::Failed(_) => "failed",
        }
    }
}

/// The answer is JSON inside a text (Observed).
pub async fn version_report(
    transport: &Transport,
    site: &str,
    file: &str,
    log: Log<'_>,
) -> Result<ReportState> {
    let route = ReadPost::VersionReport {
        site: site.to_owned(),
        file: file.to_owned(),
    };
    let (answer, correlation) = transport.ask_client(&route, log).await?;
    let told: Value = answer
        .as_ref()
        .and_then(Value::as_str)
        .and_then(|told| serde_json::from_str(told).ok())
        .unwrap_or_default();
    Ok(match told["status"].as_str() {
        Some("no_report_found") => ReportState::None,
        Some("in_progress") => ReportState::InProgress,
        Some("completed") => ReportState::Completed,
        Some("failed") => ReportState::Failed(text(&told, &["error_message"])),
        _ => return Err(changed("the state of the report", &correlation)),
    })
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

/// What the tenant uses of its storage, for each of its regions.
pub async fn storage(transport: &Transport, log: Log<'_>) -> Result<(Vec<Value>, Option<String>)> {
    // The admin center asks for this version (Observed).
    let (mut answer, correlation) = transport
        .get_with_id(&ReadRoute::StorageQuotas, &[("api-version", "1.3.2")], log)
        .await?;
    match answer.get_mut("value").map(Value::take) {
        Some(Value::Array(regions)) if !regions.is_empty() => {
            let more = names_more(&answer)
                || counted(&answer).is_some_and(|count| count > regions.len() as u64);
            Ok((
                regions,
                more.then(|| "SharePoint has more regions than it sent".to_owned()),
            ))
        }
        _ => Err(changed("the tenant's storage", &correlation)),
    }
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
    let page = |start| ReadPost::Sites {
        with_onedrive,
        start,
    };
    all_sites(transport, page, log).await
}

/// The deleted sites, and why they are not all.
pub async fn deleted_sites(
    transport: &Transport,
    log: Log<'_>,
) -> Result<(Vec<Value>, Option<String>)> {
    all_sites(transport, |start| ReadPost::DeletedSites { start }, log).await
}

/// Sites come more than a thousand at a time (Observed), so this is more than
/// a tenant can have.
const MAX_PAGES: usize = 5_000;

/// The entries of one of the two lists of sites, and why they are not all.
///
/// The service walks a stretch of the sites and gives those that fit, so a
/// page can be short, or empty, with more behind it. Only `null` as the start
/// of the next page ends the list. A page that names none at all is not
/// passed off as the last.
async fn all_sites(
    transport: &Transport,
    page: impl Fn(String) -> ReadPost,
    log: Log<'_>,
) -> Result<(Vec<Value>, Option<String>)> {
    const NEXT: &str = "NextStartIndexFromSharePoint";
    let mut all = Vec::new();
    let mut start = "0".to_owned();
    let mut asked = std::collections::HashSet::new();
    let mut known = std::collections::HashSet::new();
    for number in 1..=MAX_PAGES {
        let route = page(start.clone());
        asked.insert(start);
        let (answer, correlation) = match transport.ask_client(&route, &mut *log).await {
            Ok(answer) => answer,
            Err(error) if number == 1 => return Err(error),
            Err(error) => {
                return Ok((
                    all,
                    Some(format!(
                        "page {number} of the list failed, so only the sites before it are here: \
                         {error}"
                    )),
                ))
            }
        };
        let unknown = || changed("the sites", &correlation);
        let mut answer = answer.unwrap_or_default();
        let Some(Value::Array(sites)) = answer.get_mut("_Child_Items_").map(Value::take) else {
            if number == 1 {
                return Err(unknown());
            }
            return Ok((all, Some(unknown().to_string())));
        };
        for mut site in sites {
            plain(&mut site);
            // A site can move to a later page while the list is read, and even
            // get another address. Two deleted sites can have had the same.
            let id = text(&site, &["SiteId"])
                .and_then(|id| Uuid::parse_str(&id).ok())
                .filter(|id| !id.is_nil())
                .map(|id| id.to_string());
            let one = id.or_else(|| text(&site, &["Url"]).map(|url| url.to_lowercase()));
            if one.is_none_or(|one| known.insert(one)) {
                all.push(site);
            }
        }
        start = match answer.get(NEXT) {
            Some(Value::Null) => return Ok((all, None)),
            Some(Value::String(next)) if next.chars().any(char::is_control) => {
                return Ok((all, Some(unknown().to_string())))
            }
            Some(Value::String(next)) if asked.contains(next) => {
                return Ok((
                    all,
                    Some("SharePoint repeated a page before the list ended".to_owned()),
                ))
            }
            Some(Value::String(next)) if !next.is_empty() => next.clone(),
            _ => {
                return Ok((
                    all,
                    Some(
                        "SharePoint did not say whether there are more sites than it sent"
                            .to_owned(),
                    ),
                ))
            }
        };
    }
    Ok((
        all,
        Some(format!("the list did not end within {MAX_PAGES} pages")),
    ))
}

/// What the admin center knows about the use of the sites, and why it is not
/// all. The list holds deleted sites as well.
pub async fn site_use(transport: &Transport, log: Log<'_>) -> Result<(Vec<Value>, Option<String>)> {
    let mut all: Vec<Value> = Vec::new();
    let mut after: Option<String> = None;
    let mut asked = std::collections::HashSet::new();
    let short = loop {
        let first = after.is_none();
        let route = ReadPost::SiteUse {
            after: after.clone(),
        };
        let (mut answer, correlation) = match transport.ask(&route, &mut *log).await {
            Ok(answer) => answer,
            Err(error) if first => return Err(error),
            Err(error) => {
                break Some(format!(
                    "a later page of the use of the sites failed: {error}"
                ))
            }
        };
        match answer.get_mut("Row").map(Value::take) {
            Some(Value::Array(rows)) => all.extend(rows),
            _ if first => return Err(changed("the use of the sites", &correlation)),
            _ => break Some(changed("the use of the sites", &correlation).to_string()),
        }
        match answer.get("NextHref") {
            None | Some(Value::Null) => break None,
            Some(next) => {
                let next = next.as_str().and_then(|next| next.strip_prefix('?'));
                let Some(next) = next.filter(|next| !next.is_empty()) else {
                    break Some(changed("the use of the sites", &correlation).to_string());
                };
                if asked.len() >= MAX_PAGES || !asked.insert(next.to_owned()) {
                    break Some(
                        "SharePoint repeated a page before the use of the sites ended".to_owned(),
                    );
                }
                after = Some(next.to_owned());
            }
        }
    };
    if short.is_some() {
        return Ok((all, short));
    }
    // Two pages that overlap would hide that another entry is missing.
    let different: std::collections::HashSet<String> =
        all.iter().filter_map(|row| text(row, &["ID"])).collect();
    // The list says that it ended, and its own count that nothing is missing.
    let short = match transport.ask(&ReadPost::SiteUseCount, &mut *log).await {
        Err(error) => Some(format!(
            "asking of how many sites SharePoint knows the use failed: {error}"
        )),
        Ok((answer, _)) => {
            let count = answer["value"]
                .as_u64()
                .or_else(|| answer["value"].as_str()?.parse().ok());
            match count {
                Some(count) if count > different.len() as u64 => Some(format!(
                    "SharePoint knows of the use of {count} sites and sent {}",
                    different.len()
                )),
                Some(_) => None,
                None => {
                    Some("SharePoint did not say of how many sites it knows the use".to_owned())
                }
            }
        }
    };
    Ok((all, short))
}

/// Writes GUIDs and times as REST does. The older protocol has `/Guid(…)/`
/// and `/Date(…)/`, with the milliseconds since 1970, or with the parts of a
/// time without a zone, its month counted from 0. The year 1 stands for none
/// (Observed).
fn plain(site: &mut Value) {
    let Some(site) = site.as_object_mut() else {
        return;
    };
    for value in site.values_mut() {
        let Some(text) = value.as_str() else {
            continue;
        };
        let inside = |start: &str| text.strip_prefix(start)?.strip_suffix(")/");
        if let Some(id) = inside("/Guid(") {
            *value = id.into();
        } else if let Some(time) = inside("/Date(") {
            let read = match time.parse().map(jiff::Timestamp::from_millisecond) {
                Ok(time) => time.ok().map(|time| Value::from(time.to_string())),
                Err(_) if time.starts_with("1,0,1,") => Some(Value::Null),
                Err(_) => parts(time).map(|time| time.to_string().into()),
            };
            // Else it stays as it is, which shows that it was not understood.
            *value = read.unwrap_or_else(|| text.into());
        }
    }
}

/// `2026,11,29,7,29,55,927`, which is in December.
fn parts(time: &str) -> Option<jiff::civil::DateTime> {
    let parts: Vec<i32> = time
        .split(',')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    let [year, month, day, hour, minute, second, thousandth] = parts[..] else {
        return None;
    };
    let small = |part: i32| i8::try_from(part).ok();
    jiff::civil::DateTime::new(
        i16::try_from(year).ok()?,
        small(month)?.checked_add(1)?,
        small(day)?,
        small(hour)?,
        small(minute)?,
        small(second)?,
        thousandth.checked_mul(1_000_000)?,
    )
    .ok()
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
