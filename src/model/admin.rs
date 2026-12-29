//! What the tenant administration says about a site. The names of the
//! properties are in the description that the service gives of itself
//! (Community).

use serde_json::{json, Value};

/// Reads properties, and remembers those that are there in a form that is
/// not known, so that they do not pass for empty.
struct Reader<'a> {
    from: &'a Value,
    odd: Vec<&'static str>,
}

impl Reader<'_> {
    /// `None` for a property that was not sent or is `null`.
    fn one<T>(&mut self, name: &'static str, read: impl Fn(&Value) -> Option<T>) -> Option<T> {
        let value = self.from.get(name).filter(|value| !value.is_null())?;
        let found = read(value);
        if found.is_none() {
            self.odd.push(name);
        }
        found
    }

    fn text(&mut self, name: &'static str) -> Option<String> {
        self.one(name, |value| value.as_str().map(str::to_owned))
            .filter(|text| !text.is_empty())
    }

    /// SharePoint can send a 64-bit number as text.
    fn number(&mut self, name: &'static str) -> Option<i64> {
        self.one(name, |value| {
            value.as_i64().or_else(|| value.as_str()?.parse().ok())
        })
    }

    fn flag(&mut self, name: &'static str) -> Option<bool> {
        self.one(name, Value::as_bool)
    }

    /// SharePoint sends a GUID of zeros, or no text, for none.
    fn id(&mut self, name: &'static str) -> Option<String> {
        self.one(name, |value| match value.as_str()? {
            "" => Some(uuid::Uuid::nil()),
            text => uuid::Uuid::parse_str(text).ok(),
        })
        .filter(|id| !id.is_nil())
        .map(|id| id.to_string())
    }

    /// What external people can be given, by its number (Community).
    fn sharing(&mut self) -> Option<&'static str> {
        self.one("SharingCapability", |value| match value.as_i64()? {
            0 => Some("nobody outside"),
            1 => Some("new and existing guests"),
            2 => Some("anyone with a link"),
            3 => Some("existing guests only"),
            _ => None,
        })
    }
}

/// A site, and the properties that could not be read.
pub fn site_json(site: &Value) -> (Value, Vec<&'static str>) {
    let mut read = Reader {
        from: site,
        odd: Vec::new(),
    };
    let shown = json!({
        "id": read.id("SiteId"),
        "webUrl": read.text("Url"),
        "title": read.text("Title"),
        "template": read.text("Template"),
        "status": read.text("Status"),
        "owner": read.text("OwnerName").or_else(|| read.text("Owner")),
        "ownerEmail": read.text("OwnerEmail"),
        "ownerLoginName": read.text("OwnerLoginName"),
        "storageUsedMegabytes": read.number("StorageUsage"),
        "storageLimitMegabytes": read.number("StorageMaximumLevel"),
        "storageWarningMegabytes": read.number("StorageWarningLevel"),
        "versionsBytes": read.number("VersionSize"),
        "versionCount": read.number("VersionCount"),
        "versionLimits": {
            "fromTenant": read.flag("InheritVersionPolicyFromTenant"),
            "automatic": read.flag("EnableAutoExpirationVersionTrim"),
            "majorVersions": read.number("MajorVersionLimit"),
            "expireAfterDays": read.number("ExpireVersionsAfterDays"),
        },
        "sharing": read.sharing(),
        "lockState": read.text("LockState"),
        "lockIssue": read.text("LockIssue"),
        "archiveStatus": read.text("ArchiveStatus"),
        "sensitivityLabel": read.id("SensitivityLabel").or_else(|| read.id("SensitivityLabel2")),
        "groupId": read.id("GroupId"),
        "hubSiteId": read.id("HubSiteId"),
        "isHubSite": read.flag("IsHubSite"),
        "teamsConnected": read.flag("IsTeamsConnected"),
        "teamsChannelConnected": read.flag("IsTeamsChannelConnected"),
        "restrictedAccessControl": read.flag("RestrictedAccessControl"),
        "hiddenFromOrganizationSearch": read.flag("RestrictContentOrgWideSearch"),
        "lastContentModified": read.text("LastContentModifiedDate"),
    });
    (shown, read.odd)
}

/// One of many sites: what the list was seen to fill in. `None` without an
/// address.
pub fn listed_site(site: &Value) -> Option<(Value, Vec<&'static str>)> {
    let mut read = Reader {
        from: site,
        odd: Vec::new(),
    };
    let shown = json!({
        "id": read.id("SiteId"),
        "webUrl": read.text("Url")?,
        "title": read.text("Title"),
        "template": read.text("Template"),
        "status": read.text("Status"),
        "owner": read.text("OwnerName").or_else(|| read.text("Owner")),
        "storageUsedMegabytes": read.number("StorageUsage"),
        "storageLimitMegabytes": read.number("StorageMaximumLevel"),
        "versionsBytes": read.number("VersionSize"),
        "versionCount": read.number("VersionCount"),
        "sharing": read.sharing(),
        "lockState": read.text("LockState"),
        "archiveStatus": read.text("ArchiveStatus"),
        "sensitivityLabel": read.id("SensitivityLabel").or_else(|| read.id("SensitivityLabel2")),
        "groupId": read.id("GroupId"),
        "hubSiteId": read.id("HubSiteId"),
        "createdAt": read.text("CreatedTime"),
        "lastContentModified": read.text("LastContentModifiedDate"),
    });
    Some((shown, read.odd))
}

/// What the admin center's own list knows about a site: its id, and what is
/// added to it. Everything in that list is text; a number has its plain form
/// under the name with a dot (Observed).
pub fn site_use(row: &Value) -> Option<(String, Value, Vec<&'static str>)> {
    let mut read = Reader {
        from: row,
        odd: Vec::new(),
    };
    let id = read.id("SiteId")?;
    let mut number = |name: &'static str| {
        read.one(name, |value| match value.as_str()? {
            "" => Some(None),
            // Such as `1234.00000000`.
            text => {
                let (whole, rest) = text.split_once('.').unwrap_or((text, ""));
                let whole = i64::from(whole.parse::<u32>().ok()?);
                rest.bytes()
                    .all(|digit| digit == b'0')
                    .then_some(Some(whole))
            }
        })
        .flatten()
    };
    let files = number("NumOfFiles.");
    let views = number("PageViews.");
    let used = read
        .one("LastActivityOn", |value| match value.as_str()? {
            "" => Some(None),
            text => text
                .parse::<jiff::Timestamp>()
                .ok()
                .map(|time| Some(time.to_string())),
        })
        .flatten();
    let added = json!({
        "lastActivity": used,
        "fileCount": files,
        "pageViews": views,
        "ownerEmail": read.text("DesignatedSiteOwnerEmail").or_else(|| read.text("SiteOwnerEmail")),
    });
    Some((id, added, read.odd))
}

/// What a tenant uses in one region, and the properties that could not be
/// read. The names are those that the admin center's own answer has
/// (Observed), and what each stands for is read from them (Derived).
pub fn storage(region: &Value) -> (Value, Vec<&'static str>) {
    let mut read = Reader {
        from: region,
        odd: Vec::new(),
    };
    let shown = json!({
        "region": read.text("GeoLocation"),
        "tenantLimitMegabytes": read.number("TenantStorageMB"),
        "usedMegabytes": read.number("GeoUsedStorageMB"),
        "versionsMegabytes": read.number("GeoUsedVersionSizeStorageMB"),
        "preservationHoldMegabytes": read.number("GeoUsedPreservationHoldTotalSizeStorageMB"),
        "preservationHoldVersionsMegabytes": read.number("GeoUsedPreservationHoldVersionSizeStorageMB"),
        "onedrivePreservationHoldMegabytes": read.number("GeoUsedOneDrivePreservationHoldTotalSizeStorageMB"),
        "archivedMegabytes": read.number("GeoUsedArchiveStorageMB"),
    });
    (shown, read.odd)
}

/// A deleted site. The list has no title and no owner (Observed).
pub fn deleted_site(site: &Value) -> Option<(Value, Vec<&'static str>)> {
    let mut read = Reader {
        from: site,
        odd: Vec::new(),
    };
    let shown = json!({
        "id": read.id("SiteId"),
        "webUrl": read.text("Url")?,
        "status": read.text("Status"),
        "deletedAt": read.text("DeletionTime"),
        "daysRemaining": read.number("DaysRemaining"),
        "storageLimitMegabytes": read.number("StorageMaximumLevel"),
        "archiveStatus": read.text("ArchiveStatus"),
    });
    Some((shown, read.odd))
}

#[derive(Debug, Clone)]
pub struct Administrator {
    pub name: Option<String>,
    pub email: Option<String>,
    pub login: String,
}

impl Administrator {
    /// `None` without a login, which is what tells one from another, or when
    /// a property is there in a form that is not known.
    pub fn read(value: &Value) -> Option<Self> {
        let mut read = Reader {
            from: value,
            odd: Vec::new(),
        };
        let one = Self {
            name: read.text("name"),
            email: read
                .text("email")
                .or_else(|| read.text("userPrincipalName")),
            login: read.text("loginName")?,
        };
        read.odd.is_empty().then_some(one)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_is_told_from_what_cannot_be_read() {
        let (shown, odd) = site_json(&json!({
            "GroupId": "00000000-0000-0000-0000-000000000000",
            "SensitivityLabel": "",
            "SharingCapability": 9,
            "StorageUsage": "12",
            "RestrictedAccessControl": "yes",
            "LockIssue": null,
        }));
        assert_eq!(shown["groupId"], Value::Null);
        assert_eq!(shown["storageUsedMegabytes"], 12);
        assert_eq!(shown["lockState"], Value::Null);
        assert_eq!(odd, ["SharingCapability", "RestrictedAccessControl"]);
    }

    #[test]
    fn a_listed_site_has_its_owner_and_label_by_either_name() {
        let id = "00000000-0000-4000-8000-000000000001";
        for (owner, label) in [
            ("Owner", "SensitivityLabel"),
            ("OwnerName", "SensitivityLabel2"),
        ] {
            let site = json!({"Url": "https://contoso.sharepoint.com", owner: "Alex", label: id});
            let (shown, odd) = listed_site(&site).unwrap();
            assert_eq!(shown["owner"], "Alex");
            assert_eq!(shown["sensitivityLabel"], id);
            assert!(odd.is_empty());
        }
    }
}
