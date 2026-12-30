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

/// The numbers of a site's defaults for sharing, as SharePoint names them,
/// with the name of each in `--json`.
pub const SHARING_NUMBERS: &[(&str, &str)] = &[
    ("DefaultSharingLinkType", "defaultSharingLinkType"),
    ("DefaultLinkPermission", "defaultLinkPermission"),
    ("DefaultShareLinkScope", "defaultShareLinkScope"),
    ("DefaultShareLinkRole", "defaultShareLinkRole"),
    ("DefaultMainLinkScope", "defaultMainLinkScope"),
    (
        "DisableCompanyWideSharingLinks",
        "disableCompanyWideSharingLinks",
    ),
];

/// What a number of `DefaultSharingLinkType` or `DefaultLinkPermission`
/// stands for. The names are those of the enumerations `SharingLinkType` and
/// `SharingPermissionType`, which Microsoft's page on `Set-SPOSite` gives with
/// what each means (Docs). That page gives no numbers: that they count from
/// zero in this order is how cli-microsoft365 reads them (Community). For
/// the other numbers the same page names values and no numbers, and nothing
/// else gave any, so they have no name here.
pub fn sharing_name(key: &str, number: i64) -> Option<&'static str> {
    Some(match (key, number) {
        ("defaultSharingLinkType" | "defaultLinkPermission", 0) => {
            "None: the default of the organisation"
        }
        ("defaultSharingLinkType", 1) => "Direct: specific people",
        ("defaultSharingLinkType", 2) => "Internal: the organisation",
        ("defaultSharingLinkType", 3) => "AnonymousAccess: anyone with the link",
        ("defaultLinkPermission", 1) => "View",
        ("defaultLinkPermission", 2) => "Edit",
        _ => return None,
    })
}

/// The defaults for sharing that the answer about a site carries, each as it
/// came: `null` for one that it does not carry. `names` has a name for each
/// number that `sharing_name` knows.
fn sharing_defaults(read: &mut Reader) -> Value {
    let mut shown = serde_json::Map::new();
    let mut names = serde_json::Map::new();
    for (property, key) in SHARING_NUMBERS {
        let number = read.number(property);
        if let Some(name) = number.and_then(|number| sharing_name(key, number)) {
            names.insert((*key).to_owned(), name.into());
        }
        shown.insert((*key).to_owned(), number.into());
    }
    let existing = read.flag("DefaultLinkToExistingAccess");
    shown.insert("defaultLinkToExistingAccess".to_owned(), existing.into());
    shown.insert("names".to_owned(), names.into());
    shown.into()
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
        "sharingDefaults": sharing_defaults(&mut read),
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

    /// Each default for sharing is shown as it came, with a name only where
    /// one is known, and one that did not come is `null`.
    #[test]
    fn the_defaults_for_sharing_are_shown_as_they_came() {
        let (shown, odd) = site_json(&json!({
            "DefaultSharingLinkType": 2,
            "DefaultLinkPermission": 1,
            "DefaultLinkToExistingAccess": false,
            "DefaultShareLinkScope": -1,
            "DefaultMainLinkScope": 1,
            "DisableCompanyWideSharingLinks": 2,
        }));
        assert!(odd.is_empty(), "{odd:?}");
        assert_eq!(
            shown["sharingDefaults"],
            json!({
                "defaultSharingLinkType": 2,
                "defaultLinkPermission": 1,
                "defaultLinkToExistingAccess": false,
                "defaultShareLinkScope": -1,
                "defaultShareLinkRole": null,
                "defaultMainLinkScope": 1,
                "disableCompanyWideSharingLinks": 2,
                "names": {
                    "defaultSharingLinkType": "Internal: the organisation",
                    "defaultLinkPermission": "View",
                },
            })
        );
        // A number that no name is known for has none, and is still shown.
        let (shown, odd) = site_json(&json!({"DefaultSharingLinkType": 7}));
        assert_eq!(shown["sharingDefaults"]["defaultSharingLinkType"], 7);
        assert_eq!(shown["sharingDefaults"]["names"], json!({}));
        assert!(odd.is_empty());
        // What is no number is not passed off as none.
        let (_, odd) = site_json(&json!({"DefaultLinkPermission": "View"}));
        assert_eq!(odd, ["DefaultLinkPermission"]);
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
