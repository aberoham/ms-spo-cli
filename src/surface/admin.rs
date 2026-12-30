//! The tenant's `-admin` host. Microsoft does not document this API, so
//! what is asked here comes from the clients that use it (Community) or from
//! what a tenant answered (Observed), and an answer in another form is an
//! error that says so.

use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::error::{CorrelationId, Result, SpoError};
use crate::http::{Log, Transport};
use crate::model::wire::text;
use crate::routes::{ReadPost, ReadRoute};

fn changed(what: &str, correlation: &CorrelationId) -> SpoError {
    let id = if correlation.is_empty() {
        String::new()
    } else {
        format!(" (correlation id {correlation})")
    };
    SpoError::UnknownAnswer {
        message: format!(
            "SharePoint's administration API did not send {what} in the form this tool knows{id}; \
             Microsoft does not document that API and may have changed it"
        ),
        correlation_id: correlation.clone(),
    }
}

/// Which old versions go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimRule {
    /// All but the newest ones of each file.
    Keep(u16),
    OlderThanDays(u16),
    /// By Microsoft's automatic limits.
    Automatic,
}

/// The site, and the library if it is about one.
pub fn trim_scope(site: &str, library: Option<&str>) -> Value {
    let mut scope = json!({ "siteUrl": site });
    if let Some(title) = library {
        scope["listParams"] = json!({ "Title": title });
    }
    scope
}

impl TrimRule {
    /// The numbers of the modes, and which of the others has to be 0 or -1,
    /// are Observed.
    pub fn request(self, site: &str, library: Option<&str>) -> Value {
        let (mode, days, major, minor) = match self {
            Self::OlderThanDays(days) => (0, i32::from(days), -1, -1),
            Self::Keep(keep) => (1, -1, i32::from(keep), 0),
            Self::Automatic => (2, -1, -1, -1),
        };
        let mut request = trim_scope(site, library);
        request["batchDeleteParams"] = json!({
            "BatchDeleteMode": mode,
            "DeleteOlderThanDays": days,
            "MajorVersionLimit": major,
            "MajorWithMinorVersionsLimit": minor,
        });
        request
    }
}

/// The last deletion of old versions in a site or a library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trim {
    pub id: String,
    /// SharePoint's own word.
    pub status: String,
    pub error: Option<String>,
    /// `None` if SharePoint tells one that this tool does not know. The days
    /// come back as a date, so they are counted from the request.
    pub rule: Option<TrimRule>,
    older_than: Option<Timestamp>,
    requested: Option<Timestamp>,
    completed: Option<Timestamp>,
    files: Option<i64>,
    deleted: Option<i64>,
    failed: Option<i64>,
    released: Option<i64>,
}

impl Trim {
    pub fn is_done(&self) -> bool {
        self.status == "CompleteSuccess"
    }

    /// Whether versions could not be deleted, or it ended in another way.
    pub fn trouble(&self) -> Option<String> {
        let failed = self.failed.is_some_and(|failed| failed > 0);
        if self.is_running() || (self.is_done() && !failed) {
            return None;
        }
        let mut told = format!("SharePoint calls it {}", self.status);
        if let Some(failed) = self.failed.filter(|_| failed) {
            told.push_str(&format!(", and {failed} versions could not be deleted"));
        }
        if let Some(error) = &self.error {
            told.push_str(&format!(": {error}"));
        }
        Some(told)
    }

    pub fn is_cancelled(&self) -> bool {
        self.status.starts_with("Cancel")
    }

    /// Observed: `New` until SharePoint begins. Whatever does not say that it
    /// has ended counts as running.
    pub fn is_running(&self) -> bool {
        !["Complete", "Fail", "Cancel"]
            .iter()
            .any(|end| self.status.starts_with(end))
    }

    pub fn rule_in_words(&self) -> String {
        match (self.rule, self.older_than) {
            (Some(TrimRule::Keep(keep)), _) => format!("all but the newest {keep} of each file"),
            (Some(TrimRule::OlderThanDays(_)), Some(day)) => {
                format!("older than {}", day.strftime("%Y-%m-%d"))
            }
            (Some(TrimRule::OlderThanDays(days)), None) => format!("older than {days} days"),
            (Some(TrimRule::Automatic), _) => "Microsoft's automatic limits".to_owned(),
            (None, _) => "one that this tool does not know".to_owned(),
        }
    }

    pub fn to_json(&self) -> Value {
        let day = |time: &Option<Timestamp>| time.map(|time| time.to_string());
        json!({
            "id": self.id,
            "state": self.status,
            "error": self.error,
            "rule": match self.rule {
                Some(TrimRule::Keep(keep)) => json!({"keep": keep}),
                Some(TrimRule::OlderThanDays(_)) => json!({"olderThan": day(&self.older_than)}),
                Some(TrimRule::Automatic) => json!({"automatic": true}),
                None => Value::Null,
            },
            "requestedAt": day(&self.requested),
            "completedAt": day(&self.completed),
            "filesProcessed": self.files,
            "versionsDeleted": self.deleted,
            "versionsFailed": self.failed,
            "bytesReleased": self.released,
        })
    }

    fn read(told: &Value) -> Option<Self> {
        let number = |key: &str| match &told[key] {
            Value::Number(number) => number.as_i64(),
            Value::String(text) => text.parse().ok(),
            _ => None,
        };
        // For a library `2026-12-29T17:25:11`, for a site `12/29/2026
        // 17:34:39`, both in UTC (Observed). The year 1 stands for none.
        let time = |key: &str| {
            let text = told[key].as_str()?.trim_end_matches('Z');
            let form = if text.contains('/') {
                "%m/%d/%Y %H:%M:%S"
            } else {
                "%Y-%m-%dT%H:%M:%S%.f"
            };
            let time = DateTime::strptime(form, text).ok()?;
            let time = TimeZone::UTC.to_timestamp(time).ok()?;
            (time > Timestamp::UNIX_EPOCH).then_some(time)
        };
        let id = text(told, &["WorkItemId"])?;
        let id = Uuid::parse_str(&id).ok().filter(|id| !id.is_nil())?;
        let (older_than, requested) = (time("DeleteOlderThan"), time("RequestTimeInUTC"));
        // A number for a library, a word for a site (Observed; the words for
        // age and automatic are from Microsoft's client, Community).
        let mode = match &told["BatchDeleteMode"] {
            Value::Number(mode) => mode.as_i64(),
            Value::String(mode) => match mode.as_str() {
                "DeleteOlderThanDays" => Some(0),
                "CountLimits" => Some(1),
                "AutomaticTrim" => Some(2),
                _ => None,
            },
            _ => None,
        };
        let rule = match mode {
            Some(0) => older_than
                .zip(requested)
                .and_then(|(day, asked)| days_between(day, asked))
                .map(TrimRule::OlderThanDays),
            // Another number there would delete drafts that this tool keeps.
            Some(1) if number("MajorWithMinorVersionsLimit") == Some(0) => {
                number("MajorVersionLimit")
                    .and_then(|keep| u16::try_from(keep).ok())
                    .map(TrimRule::Keep)
            }
            Some(2) => Some(TrimRule::Automatic),
            _ => None,
        };
        Some(Self {
            id: id.to_string(),
            status: text(told, &["Status"])?,
            error: text(told, &["ErrorMessage"]),
            rule,
            older_than,
            requested,
            completed: time("CompleteTimeInUTC"),
            files: number("FilesProcessed"),
            deleted: number("VersionsDeleted"),
            failed: number("VersionsFailed"),
            released: number("StorageReleasedInBytes").or_else(|| number("StorageReleased")),
        })
    }
}

/// The number of days that a rule was asked for with. SharePoint gives the
/// time of the request on that day (Observed), so the two are whole days
/// apart, but for a moment. If it should cut the time off, the dates count.
fn days_between(day: Timestamp, asked: Timestamp) -> Option<u16> {
    const DAY: i64 = 24 * 60 * 60;
    let (from, to) = (day.as_second(), asked.as_second());
    let days = if from % DAY == 0 {
        to.div_euclid(DAY) - from / DAY
    } else {
        (to - from + DAY / 2).div_euclid(DAY)
    };
    u16::try_from(days).ok().filter(|days| *days > 0)
}

/// Where old versions are deleted, and the last time that was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrimState {
    /// The address of the library's folder. It stays when somebody renames
    /// the library, and so tells it from another that takes its title.
    pub folder: Option<String>,
    pub last: Option<Trim>,
}

/// For a site the answer is JSON inside a text (Observed).
pub async fn trim(
    transport: &Transport,
    site: &str,
    library: Option<&str>,
    log: Log<'_>,
) -> Result<TrimState> {
    let route = ReadPost::TrimState {
        site: site.to_owned(),
        library: library.map(str::to_owned),
    };
    let (answer, correlation) = transport.ask(&route, log).await?;
    let told = match answer["value"].as_str() {
        Some(inner) => serde_json::from_str(inner).unwrap_or_default(),
        None => answer,
    };
    let folder = text(&told, &["Url"]).filter(|_| library.is_some());
    if library.is_some() && folder.is_none() {
        return Err(changed("the address of the library", &correlation));
    }
    let last = match Trim::read(&told) {
        _ if told["Status"] == "NoRequestFound" => None,
        Some(trim) => Some(trim),
        None => return Err(changed("the state of the deletion", &correlation)),
    };
    Ok(TrimState { folder, last })
}

/// Which old versions a library keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionLimits {
    /// The library keeps none.
    Off,
    /// Microsoft decides, by the age of a version.
    Automatic,
    /// The newest `keep`, or all if it is `None`, and those only for so many
    /// days if there is a number.
    Count {
        keep: Option<u16>,
        days: Option<u16>,
        /// Of how many published versions the drafts stay too; 0 is all.
        drafts: u16,
    },
}

/// A limit that a library has for some types of files, whatever its own is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeLimit {
    pub extensions: Vec<String>,
    automatic: bool,
    keep: Option<u64>,
    /// As SharePoint writes it, such as `P60D`.
    expire_after: Option<String>,
}

impl TypeLimit {
    fn read(entry: &Value) -> Option<Self> {
        let extensions = entry["Extensions"].as_array()?.iter();
        Some(Self {
            extensions: extensions
                .map(|one| one.as_str().map(str::to_owned))
                .collect::<Option<_>>()?,
            automatic: entry["EnableAutoExpirationVersionTrim"].as_bool()?,
            keep: Some(entry["MajorVersionLimit"].as_u64()?).filter(|keep| *keep > 0),
            expire_after: Some(entry["ExpireVersionsAfter"].as_str()?)
                .filter(|after| *after != "PT0S")
                .map(str::to_owned),
        })
    }

    fn to_json(&self) -> Value {
        json!({
            "extensions": self.extensions,
            "automatic": self.automatic,
            "keep": self.keep.filter(|_| !self.automatic),
            "expireAfter": self.expire_after,
        })
    }

    pub fn in_words(&self) -> String {
        let limit = match self.keep {
            _ if self.automatic => "Microsoft's automatic limits".to_owned(),
            Some(keep) => format!("the newest {keep}"),
            None => "all of them".to_owned(),
        };
        let after = self.expire_after.as_ref();
        let after = after.map_or(String::new(), |after| format!(", each new one for {after}"));
        format!("{}: {limit}{after}", self.extensions.join(", "))
    }
}

/// What SharePoint says about a library's old versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryLimits {
    pub limits: VersionLimits,
    /// Whether the library has drafts at all.
    pub has_drafts: bool,
    pub types: Vec<TypeLimit>,
}

impl LibraryLimits {
    fn read(answer: &Value) -> Option<Self> {
        let types = match &answer["VersionPolicyFileTypeOverride"] {
            Value::Null => Vec::new(),
            types => types
                .as_array()?
                .iter()
                .map(TypeLimit::read)
                .collect::<Option<_>>()?,
        };
        Some(Self {
            limits: VersionLimits::read(answer)?,
            has_drafts: answer["MinorVersionsEnabled"].as_bool()?,
            types,
        })
    }

    pub fn to_json(&self) -> Value {
        let mut limits = self.limits.to_json();
        limits["hasDrafts"] = self.has_drafts.into();
        limits["fileTypes"] = self.types.iter().map(TypeLimit::to_json).collect();
        limits
    }
}

impl VersionLimits {
    fn read(answer: &Value) -> Option<Self> {
        let number = |key: &str| answer[key].as_u64().and_then(|n| u16::try_from(n).ok());
        let some = |key: &str| number(key).map(|number| (number > 0).then_some(number));
        if !answer["VersioningEnabled"].as_bool()? {
            return Some(Self::Off);
        }
        if answer["EnableAutoExpirationVersionTrim"].as_bool()? {
            return Some(Self::Automatic);
        }
        Some(Self::Count {
            keep: some("MajorVersionLimit")?,
            days: some("ExpireVersionsAfterDays")?,
            drafts: number("MajorWithMinorVersionsLimit")?,
        })
    }

    /// The limit for drafts is always sent: SharePoint takes a request without
    /// it as 0 (Observed).
    pub fn request(self, site: &str, library: &str) -> Value {
        let mut request = trim_scope(site, Some(library));
        request["versionPolicyParams"] = match self {
            Self::Off | Self::Automatic => json!({"EnableAutoExpirationVersionTrim": true}),
            Self::Count { keep, days, drafts } => json!({
                "EnableAutoExpirationVersionTrim": false,
                "MajorVersionLimit": keep.unwrap_or(0),
                "ExpireVersionsAfterDays": days.unwrap_or(0),
                "MajorWithMinorVersionsLimit": drafts,
            }),
        };
        request
    }

    pub fn to_json(self) -> Value {
        let (keep, days, drafts) = match self {
            Self::Count { keep, days, drafts } => (keep, days, (drafts > 0).then_some(drafts)),
            _ => (None, None, None),
        };
        json!({
            "versioning": self != Self::Off,
            "automatic": self == Self::Automatic,
            "keep": keep,
            "expireAfterDays": days,
            "draftsOfVersions": drafts,
        })
    }

    pub fn in_words(self) -> String {
        match self {
            Self::Off => "none: versioning is off".to_owned(),
            Self::Automatic => "Microsoft's automatic limits".to_owned(),
            Self::Count { keep, days, drafts } => {
                let mut text = match keep {
                    Some(keep) => format!("the newest {keep}"),
                    None => "all of them".to_owned(),
                };
                if let Some(days) = days {
                    text.push_str(&format!(", each new one for {days} days"));
                }
                if drafts > 0 {
                    text.push_str(&format!(", drafts of {drafts} published versions"));
                }
                text
            }
        }
    }
}

pub async fn version_limits(
    transport: &Transport,
    site: &str,
    library: &str,
    log: Log<'_>,
) -> Result<LibraryLimits> {
    let route = ReadPost::VersionLimits {
        site: site.to_owned(),
        library: library.to_owned(),
    };
    let (answer, correlation) = transport.ask(&route, log).await?;
    LibraryLimits::read(&answer).ok_or_else(|| changed("the version limits", &correlation))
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

/// What the tenant uses of its storage, for each of its regions, why they are
/// not all, and whether the answer carried a count of its own.
pub async fn storage(
    transport: &Transport,
    log: Log<'_>,
) -> Result<(Vec<Value>, Option<String>, bool)> {
    // The admin center asks for this version (Observed).
    let (mut answer, correlation) = transport
        .get_with_id(&ReadRoute::StorageQuotas, &[("api-version", "1.3.2")], log)
        .await?;
    match answer.get_mut("value").map(Value::take) {
        Some(Value::Array(regions)) if !regions.is_empty() => {
            let count = counted(&answer);
            let more =
                names_more(&answer) || count.is_some_and(|count| count > regions.len() as u64);
            Ok((
                regions,
                more.then(|| "SharePoint has more regions than it sent".to_owned()),
                count.is_some(),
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
/// The administrators, why they are not all, and whether the answer carried
/// a count of its own. Without one, nothing tells whether they are all.
pub async fn site_administrators(
    transport: &Transport,
    site: Uuid,
    log: Log<'_>,
) -> Result<(Vec<Value>, Option<String>, bool)> {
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
    Ok((all.clone(), reason, counted.is_some()))
}
