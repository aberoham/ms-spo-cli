//! What the tenant administration says about a site. The names of the
//! properties are in the description that the service gives of itself
//! (Community).

use serde_json::{json, Value};

use super::wire::text;

/// What external people can be given, by its number in the service (Docs).
pub fn sharing(value: &Value) -> Option<String> {
    let number = value.get("SharingCapability")?.as_i64()?;
    Some(match number {
        0 => "nobody outside".to_owned(),
        1 => "new and existing guests".to_owned(),
        2 => "anyone with a link".to_owned(),
        3 => "existing guests only".to_owned(),
        other => format!("unknown ({other})"),
    })
}

/// A GUID that says something: SharePoint sends one of zeros for none.
fn id(value: &Value, name: &str) -> Option<String> {
    text(value, &[name]).filter(|id| {
        uuid::Uuid::parse_str(id.trim_matches(['{', '}'])).is_ok_and(|id| !id.is_nil())
    })
}

pub fn site_json(site: &Value) -> Value {
    let one = |name: &str| text(site, &[name]);
    let number = |name: &str| match site.get(name) {
        // SharePoint can send a 64-bit number as text.
        Some(Value::String(text)) => text.parse::<i64>().ok(),
        Some(other) => other.as_i64(),
        None => None,
    };
    let flag = |name: &str| site.get(name).and_then(Value::as_bool);
    json!({
        "id": id(site, "SiteId"),
        "webUrl": one("Url"),
        "title": one("Title"),
        "template": one("Template"),
        "status": one("Status"),
        "owner": one("OwnerName").or_else(|| one("Owner")),
        "ownerEmail": one("OwnerEmail"),
        "ownerLoginName": one("OwnerLoginName"),
        "storageUsedMegabytes": number("StorageUsage"),
        "storageLimitMegabytes": number("StorageMaximumLevel"),
        "storageWarningMegabytes": number("StorageWarningLevel"),
        "sharing": sharing(site),
        "lockState": one("LockState"),
        "lockIssue": one("LockIssue"),
        "archiveStatus": one("ArchiveStatus"),
        "sensitivityLabel": id(site, "SensitivityLabel").or_else(|| id(site, "SensitivityLabel2")),
        "groupId": id(site, "GroupId"),
        "hubSiteId": id(site, "HubSiteId"),
        "isHubSite": flag("IsHubSite"),
        "teamsConnected": flag("IsTeamsConnected"),
        "teamsChannelConnected": flag("IsTeamsChannelConnected"),
        "restrictedAccessControl": flag("RestrictedAccessControl"),
        "hiddenFromOrganizationSearch": flag("RestrictContentOrgWideSearch"),
        "lastContentModified": one("LastContentModifiedDate"),
    })
}

#[derive(Debug, Clone)]
pub struct Administrator {
    pub name: Option<String>,
    pub email: Option<String>,
    pub login: String,
}

impl Administrator {
    /// `None` without a login, which is what tells one from another.
    pub fn read(value: &Value) -> Option<Self> {
        Some(Self {
            name: text(value, &["name"]),
            email: text(value, &["email"]).or_else(|| text(value, &["userPrincipalName"])),
            login: text(value, &["loginName"])?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_group_is_not_a_group_and_an_unknown_level_is_not_none() {
        let site = json!({
            "GroupId": "00000000-0000-0000-0000-000000000000",
            "SharingCapability": 9,
            "StorageUsage": "12",
        });
        let shown = site_json(&site);
        assert_eq!(shown["groupId"], Value::Null);
        assert_eq!(shown["sharing"], "unknown (9)");
        assert_eq!(shown["storageUsedMegabytes"], 12);
        assert_eq!(shown["lockState"], Value::Null);
        assert_eq!(sharing(&json!({})), None);
    }
}
