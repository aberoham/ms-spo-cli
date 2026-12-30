//! Sharing links, from Graph's `permission` and `sharingLink` (Docs).

use jiff::Timestamp;
use serde_json::{json, Value};

use super::wire::text;

/// Who can use a link for the organisation, in the one wording that every
/// plan and table has for it. `audience` in `--json` keeps a short value.
pub const ORGANISATION: &str = "anyone signed in to your organisation who has the link";

/// Somebody whom a link was made for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Person {
    pub name: Option<String>,
    pub email: Option<String>,
    /// How SharePoint names them, with the address that they sign in with.
    pub login: Option<String>,
    /// Their id in the directory, and the one in the site.
    pub ids: [Option<String>; 2],
    /// All that Graph said of them.
    pub whole: Value,
    /// Whether Graph calls it a group or an app, which is never one person.
    pub is_many: bool,
}

impl Person {
    /// Whether this address is that of this one person, as far as Graph says.
    pub fn is(&self, address: &str) -> bool {
        let same = |known: &str| known.to_lowercase() == address.to_lowercase();
        let login = self.login.as_ref().map(|login| login.to_lowercase());
        !self.is_many
            && (self.email.as_deref().is_some_and(same)
                || login
                    .as_deref()
                    .and_then(|login| login.strip_prefix("i:0#.f|membership|"))
                    .is_some_and(same))
    }

    pub fn shown(&self) -> Option<String> {
        self.email
            .clone()
            .or(self.name.clone())
            .or(self.login.clone())
    }
}

#[derive(Debug, Clone, Default)]
pub struct Link {
    pub id: Option<String>,
    /// `view` or `edit`.
    pub kind: Option<String>,
    /// `anonymous`, `organization`, `users` or `existingAccess`.
    pub scope: Option<String>,
    /// Graph leaves it out for somebody who could not have made the link.
    pub address: Option<String>,
    pub roles: Vec<String>,
    pub expires: Option<String>,
    pub password: Option<bool>,
    pub prevents_download: Option<bool>,
    pub people: Vec<Person>,
    /// Whether Graph says that it comes from a folder above. That it says so
    /// for SharePoint is Observed, against the documentation, so silence
    /// proves nothing.
    pub from_above: bool,
}

/// Whether this moment has passed. One that cannot be read has not.
pub fn has_passed(ends: Option<&str>, now: Timestamp) -> bool {
    ends.and_then(|date| date.parse::<Timestamp>().ok())
        .is_some_and(|end| end <= now)
}

impl Link {
    /// Whether an entry is neither a link nor a permission of another kind.
    pub fn unreadable(value: &Value) -> bool {
        !value.is_object()
            || value
                .get("link")
                .is_some_and(|link| !link.is_object() && !link.is_null())
    }

    /// `None` for a permission that is not a link.
    pub fn read(value: &Value) -> Option<Self> {
        let link = value.get("link").filter(|link| link.is_object())?;
        let list = |name: &str| {
            value
                .get(name)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        };
        // One identity can come as a user of the directory and of the site.
        let person = |identity: &Value| {
            let find = |name: &str| {
                ["user", "siteUser", "group", "siteGroup", "application"]
                    .iter()
                    .find_map(|kind| text(identity, &[kind, name]))
            };
            let login = text(identity, &["siteUser", "loginName"]);
            Person {
                name: find("displayName"),
                email: find("email"),
                // The login name of a group has another claim than "i:".
                is_many: ["group", "siteGroup", "application"]
                    .iter()
                    .any(|kind| identity.get(kind).is_some_and(|value| !value.is_null()))
                    || login
                        .as_ref()
                        .is_some_and(|login| !login.to_lowercase().starts_with("i:")),
                ids: ["user", "siteUser"].map(|kind| {
                    let id = identity.get(kind)?.get("id")?;
                    id.as_str()
                        .map(str::to_owned)
                        .or(id.as_i64().map(|id| id.to_string()))
                }),
                whole: identity.clone(),
                login,
            }
        };
        Some(Self {
            id: text(value, &["id"]),
            kind: text(link, &["type"]),
            scope: text(link, &["scope"]),
            address: text(link, &["webUrl"]),
            roles: list("roles")
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            // The first moment of the calendar means none (Docs).
            expires: text(value, &["expirationDateTime"])
                .filter(|date| !date.starts_with("0001-01-01")),
            password: value.get("hasPassword").and_then(Value::as_bool),
            prevents_download: link.get("preventsDownload").and_then(Value::as_bool),
            people: list("grantedToIdentitiesV2").map(person).collect(),
            from_above: value.get("inheritedFrom").is_some_and(Value::is_object),
        })
    }

    /// What it lets them do with the item.
    pub fn may(&self) -> &'static str {
        match self.kind.as_deref() {
            Some("view") => "read",
            Some("edit") => "read and change",
            _ => "use",
        }
    }

    /// Who can use it, in plain words.
    pub fn who(&self) -> String {
        match self.scope.as_deref() {
            Some("anonymous") => "anyone with the link".to_owned(),
            Some("organization") => ORGANISATION.to_owned(),
            Some("existingAccess") => "people who already have access".to_owned(),
            Some("users") if self.people.is_empty() => {
                "specific people, not named by Microsoft Graph".to_owned()
            }
            Some("users") => "the people named".to_owned(),
            Some(other) => other.to_owned(),
            None => "unknown".to_owned(),
        }
    }

    /// The people that it is for, as far as Graph names them.
    pub fn named(&self) -> Vec<String> {
        self.people
            .iter()
            .map(|person| person.shown().unwrap_or_else(|| "unknown".to_owned()))
            .collect()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "type": self.kind,
            "scope": self.scope,
            "webUrl": self.address,
            "roles": self.roles,
            "expiresAt": self.expires,
            "hasPassword": self.password,
            "preventsDownload": self.prevents_download,
            "fromAbove": self.from_above.then_some(true),
            "people": self.people.iter()
                .map(|person| json!({
                    "displayName": person.name,
                    "email": person.email,
                    "loginName": person.login,
                }))
                .collect::<Vec<_>>(),
        })
    }
}
