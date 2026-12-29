//! Who can reach something, from SharePoint's role assignments.

use serde_json::{json, Value};

use super::group::Member;
use super::wire::text;

/// One role on something: Full Control, Edit, Read and the like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    pub id: Option<i64>,
    pub name: String,
    /// Limited Access: what sharing one item leaves on everything above it.
    pub limited: bool,
}

impl Role {
    pub const SELECT: &'static str = "Id,Name,RoleTypeKind,BasePermissions";

    pub fn read(role: &Value) -> Option<Self> {
        let name = text(role, &["Name"]);
        let kind = role.get("RoleTypeKind").and_then(Value::as_i64);
        // With neither, it does not say what was given.
        (name.is_some() || kind.is_some()).then(|| Self {
            id: role.get("Id").and_then(Value::as_i64),
            name: name.unwrap_or_else(|| "[no name given]".to_owned()),
            // `Guest` and `RestrictedGuest` of `RoleType` (Docs).
            limited: matches!(kind, Some(1 | 9)),
        })
    }
}

/// What one principal was given.
#[derive(Debug, Clone)]
pub struct Assignment {
    pub member: Member,
    pub roles: Vec<Role>,
}

impl Assignment {
    /// The properties that every kind of principal has.
    pub const SELECT: &'static str = "PrincipalId,Member/Id,Member/Title,Member/LoginName,\
Member/PrincipalType,RoleDefinitionBindings/Id,RoleDefinitionBindings/Name,\
RoleDefinitionBindings/RoleTypeKind";

    /// `None` when the principal or the roles are not there to be read.
    pub fn read(value: &Value) -> Option<Self> {
        let member = Member::read(value.get("Member").filter(|member| member.is_object())?);
        // Without its type, a group would pass for a person.
        if member.id.is_none() || member.principal_type.is_none() {
            return None;
        }
        let roles: Vec<Role> = value
            .get("RoleDefinitionBindings")?
            .as_array()?
            .iter()
            .map(Role::read)
            .collect::<Option<_>>()?;
        // Nobody is given nothing.
        (!roles.is_empty()).then_some(Self { member, roles })
    }
}

/// How somebody comes to have access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Direct,
    Group,
    Link,
    SiteAdmin,
}

impl Via {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Group => "group",
            Self::Link => "link",
            Self::SiteAdmin => "site admin",
        }
    }
}

/// One way in.
#[derive(Debug, Clone)]
pub struct Way {
    pub via: Via,
    /// The SharePoint group, when it is one.
    pub group: Option<String>,
    pub roles: Vec<String>,
}

/// Somebody with access, and every way that they have it.
#[derive(Debug, Clone)]
pub struct Reacher {
    pub who: Member,
    pub ways: Vec<Way>,
}

impl Reacher {
    pub fn roles(&self) -> Vec<&str> {
        let mut roles: Vec<&str> = Vec::new();
        for role in self.ways.iter().flat_map(|way| &way.roles) {
            if !roles.contains(&role.as_str()) {
                roles.push(role);
            }
        }
        roles
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.who.id,
            "title": self.who.title,
            "email": self.who.email,
            "loginName": self.who.login,
            "type": kind(&self.who),
            "roles": self.roles(),
            "ways": self.ways.iter().map(|way| json!({
                "via": way.via.as_str(),
                "group": way.group,
                "roles": way.roles,
            })).collect::<Vec<_>>(),
        })
    }
}

/// What kind of principal it is. The logins that mean "everyone" matter most
/// in a report like this one (Community, from the clients' source).
pub fn kind(member: &Member) -> &'static str {
    // Letter case does not matter in a login name.
    let login = member.login.as_deref().unwrap_or_default().to_lowercase();
    if is_link(member) {
        return link_audience(member.title.as_deref().unwrap_or_default());
    }
    if login == "c:0(.s|true" {
        "everyone, guests included"
    } else if login.contains("|spo-grid-all-users/") {
        "everyone except guests"
    } else if login.contains("|federateddirectoryclaimprovider|") {
        if login.ends_with("_o") {
            "Microsoft 365 group owners"
        } else {
            "Microsoft 365 group"
        }
    } else {
        member.kind()
    }
}

/// Whether a SharePoint group is the one behind a sharing link: SharePoint
/// names them so (Observed).
pub fn is_link(member: &Member) -> bool {
    // Anybody can have such a display name, so it must be a SharePoint group.
    member.principal_type == Some(8)
        && member
            .title
            .as_deref()
            .is_some_and(|title| title.starts_with("SharingLinks."))
}

/// Who can use the link that a group stands for, from the part of its name
/// that says so (Community). The members of the group are only those who have
/// used it, or whom it was made for.
fn link_audience(title: &str) -> &'static str {
    let kind = title.split('.').nth(2).unwrap_or_default();
    if kind.starts_with("Anonymous") {
        "link for anyone"
    } else if matches!(kind, "OrganizationView" | "OrganizationEdit") {
        "link for the organization"
    } else if matches!(kind, "Flexible" | "Direct" | "DirectView" | "DirectEdit") {
        "link for specific people"
    } else {
        "link, audience unknown"
    }
}

/// What the name of a link's group says:
/// `SharingLinks.<id of the item>.<kind>.<id of the link>` (Observed).
#[derive(Debug)]
pub struct LinkName {
    pub item: String,
    pub link: String,
}

impl LinkName {
    pub fn read(title: &str) -> Option<Self> {
        let mut parts = title.strip_prefix("SharingLinks.")?.split('.');
        let (item, _, link) = (parts.next()?, parts.next()?, parts.next()?);
        Some(Self {
            item: item.to_owned(),
            link: link.to_owned(),
        })
    }
}

/// Who can come in through an entry that is not simply one of the people of
/// the organisation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Guest,
    Anyone,
    Everyone,
    EveryoneExceptGuests,
    Organization,
    /// A link of a kind that this tool does not know.
    UnknownLink,
}

impl Audience {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Guest => "guest",
            Self::Anyone => "anyone with the link",
            Self::Everyone => "everyone, guests included",
            Self::EveryoneExceptGuests => "everyone except guests",
            Self::Organization => "the organization, with the link",
            Self::UnknownLink => "a link, for whom is not known",
        }
    }

    pub fn is_outside(self) -> bool {
        // An unknown one could be for anybody.
        matches!(
            self,
            Self::Guest | Self::Anyone | Self::Everyone | Self::UnknownLink
        )
    }
}

/// Whether an entry only stands for a link for anyone, whose own group is
/// there as well (Observed).
pub fn stands_for_a_link(member: &Member) -> bool {
    let login = member.login.as_deref().unwrap_or_default();
    login.to_lowercase().starts_with("c:0u.c|tenant|a.")
}

/// `None` for one of the organisation's own people, for a link for named
/// people, and for a group whose members would have to be asked for.
pub fn audience(member: &Member) -> Option<Audience> {
    match kind(member) {
        "link for anyone" => return Some(Audience::Anyone),
        "link for the organization" => return Some(Audience::Organization),
        "link, audience unknown" => return Some(Audience::UnknownLink),
        "everyone, guests included" => return Some(Audience::Everyone),
        "everyone except guests" => return Some(Audience::EveryoneExceptGuests),
        _ => {}
    }
    let login = member.login.as_deref().unwrap_or_default().to_lowercase();
    // A guest account (Observed). Somebody who proves an address with a code,
    // or came with a Microsoft account before there were guest accounts
    // (Community).
    [
        "#ext#",
        "urn%3aspo%3aguest#",
        "urn:spo:guest#",
        "|live.com#",
    ]
    .iter()
    .any(|sign| login.contains(sign))
    .then_some(Audience::Guest)
}

#[derive(Debug, Default)]
pub struct Report {
    pub reachers: Vec<Reacher>,
}

impl Report {
    /// Adds one way in for `who`, whom the login or else the id tells from
    /// others.
    pub fn add(&mut self, who: &Member, way: Way) {
        let same = |known: &Member| match (&known.login, &who.login) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => known.id.is_some() && known.id == who.id,
        };
        match self.reachers.iter_mut().find(|known| same(&known.who)) {
            Some(known) => {
                if known.who.email.is_none() {
                    known.who.email.clone_from(&who.email);
                }
                known.ways.push(way);
            }
            None => self.reachers.push(Reacher {
                who: who.clone(),
                ways: vec![way],
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyone_is_told_from_a_group() {
        for (login, wanted) in [
            ("c:0(.s|true", "everyone, guests included"),
            ("C:0(.S|True", "everyone, guests included"),
            (
                "c:0-.f|rolemanager|spo-grid-all-users/00000000-0000-4000-8000-000000000002",
                "everyone except guests",
            ),
            (
                "c:0o.c|federateddirectoryclaimprovider|00000000-0000-4000-8000-000000000003_o",
                "Microsoft 365 group owners",
            ),
            (
                "c:0o.c|federateddirectoryclaimprovider|00000000-0000-4000-8000-000000000003",
                "Microsoft 365 group",
            ),
            (
                "c:0t.c|tenant|00000000-0000-4000-8000-000000000004",
                "security group",
            ),
        ] {
            let member = Member {
                login: Some(login.into()),
                principal_type: Some(4),
                ..Member::default()
            };
            assert_eq!(kind(&member), wanted, "{login}");
        }
    }

    #[test]
    fn a_links_group_says_who_can_use_it() {
        for (kind, wanted) in [
            ("AnonymousView", "link for anyone"),
            ("OrganizationEdit", "link for the organization"),
            ("Flexible", "link for specific people"),
            ("New", "link, audience unknown"),
        ] {
            let member = Member {
                title: Some(format!("SharingLinks.a.{kind}.b")),
                principal_type: Some(8),
                ..Member::default()
            };
            assert_eq!(super::kind(&member), wanted);
            let person = Member {
                principal_type: Some(1),
                ..member
            };
            assert!(!is_link(&person));
        }
    }

    #[test]
    fn an_assignment_that_cannot_be_read_is_not_nobody() {
        for value in [
            json!({}),
            json!({"Member": {"Title": "x"}, "RoleDefinitionBindings": []}),
            json!({"Member": {"Id": 1, "PrincipalType": 1}, "RoleDefinitionBindings": null}),
            json!({"Member": {"Id": 1, "PrincipalType": 1}, "RoleDefinitionBindings": []}),
            json!({"Member": {"Id": 1}, "RoleDefinitionBindings": [{"Name": "Read"}]}),
            json!({"Member": {"Id": 1, "PrincipalType": 1},
                   "RoleDefinitionBindings": [{"Name": "Read"}, {}]}),
        ] {
            assert!(Assignment::read(&value).is_none(), "{value}");
        }
    }
}
