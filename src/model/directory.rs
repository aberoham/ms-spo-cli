//! Groups of the directory (Entra), and who Microsoft Graph says is in one.
//! `docs/api-notes.md`, "Who is in a group of the directory", labels each
//! claim: a security group has been read as an app, a Microsoft 365 group and
//! its owners as a person, and the rest is from Microsoft's documentation.

use serde_json::Value;
use uuid::Uuid;

use super::group::Member;
use super::wire::text;

/// Which people of a group a login name of SharePoint stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Members,
    /// The owners of a Microsoft 365 group alone: the login ends in `_o`
    /// (Community).
    Owners,
}

impl Part {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Members => "members",
            Self::Owners => "owners",
        }
    }
}

/// A group of the directory, as a login name of SharePoint names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Claim {
    pub id: Uuid,
    pub part: Part,
}

const SECURITY: &str = "c:0t.c|tenant|";
const UNIFIED: &str = "c:0o.c|federateddirectoryclaimprovider|";

impl Claim {
    /// `c:0t.c|tenant|<id>` is a security group, and
    /// `c:0o.c|federateddirectoryclaimprovider|<id>` a Microsoft 365 group,
    /// with `_o` after the id for its owners (Community). Anything else is
    /// `None`, and so is an id that is not a GUID written in full: the id
    /// becomes part of an address.
    pub fn read(login: &str) -> Option<Self> {
        // Letter case does not matter in a login name.
        let login = login.trim().to_lowercase();
        let (id, part) = if let Some(id) = login.strip_prefix(SECURITY) {
            (id, Part::Members)
        } else {
            let id = login.strip_prefix(UNIFIED)?;
            match id.strip_suffix("_o") {
                Some(id) => (id, Part::Owners),
                None => (id, Part::Members),
            }
        };
        let parsed = Uuid::parse_str(id).ok()?;
        // The form with hyphens only: the parser takes others too. A site
        // without a group names the id of all zeros (Observed), which is none.
        let whole = id.len() == 36 && parsed.hyphenated().to_string() == id;
        (whole && !parsed.is_nil()).then_some(Self { id: parsed, part })
    }

    /// Whether a login name is that of a security group, by its form
    /// (Community): `read` takes it, and it is not a Microsoft 365 group's.
    pub fn is_security(login: &str) -> bool {
        Self::read(login).is_some() && login.trim().to_lowercase().starts_with(SECURITY)
    }

    pub fn of(member: &Member) -> Option<Self> {
        // A SharePoint group or a person never is one, whatever it is called.
        if matches!(member.principal_type, Some(1 | 8)) {
            return None;
        }
        Self::read(member.login.as_deref()?)
    }
}

/// What a member of a group is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    User,
    Group,
    /// A device, an app or a contact, by Graph's name for it.
    Other(String),
    /// Graph did not say.
    Unsaid,
}

/// One entry of a group's members or owners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub kind: Kind,
    pub name: Option<String>,
    pub mail: Option<String>,
    /// The name the account signs in with.
    pub principal_name: Option<String>,
    /// `Guest` or `Member`, when Graph sent it.
    pub user_type: Option<String>,
    pub enabled: Option<bool>,
    /// Whether a guest has accepted the invitation, in Graph's own words.
    pub external_state: Option<String>,
}

/// Whether somebody is a guest of the organisation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Guest,
    Member,
    /// Graph sent no `userType`, and the sign-in name is not that of a guest
    /// account.
    Unsaid,
}

impl Standing {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Guest => "guest",
            Self::Member => "member",
            Self::Unsaid => "unknown",
        }
    }
}

impl Entry {
    /// What is asked for about each. Without a permission to read users,
    /// only the id and the kind come back (Docs).
    pub const SELECT: &'static str =
        "id,displayName,mail,userPrincipalName,userType,accountEnabled,externalUserState";

    /// `None` without an id.
    pub fn read(value: &Value) -> Option<Self> {
        let kind = match text(value, &["@odata.type"]) {
            Some(kind) => match kind.to_lowercase().as_str() {
                "#microsoft.graph.user" => Kind::User,
                "#microsoft.graph.group" => Kind::Group,
                _ => Kind::Other(kind.trim_start_matches("#microsoft.graph.").to_owned()),
            },
            // Only a user has these.
            None if text(value, &["userPrincipalName"]).is_some()
                || text(value, &["userType"]).is_some() =>
            {
                Kind::User
            }
            None => Kind::Unsaid,
        };
        Some(Self {
            id: text(value, &["id"])?,
            kind,
            name: text(value, &["displayName"]),
            mail: text(value, &["mail"]),
            principal_name: text(value, &["userPrincipalName"]),
            user_type: text(value, &["userType"]),
            enabled: value.get("accountEnabled").and_then(Value::as_bool),
            external_state: text(value, &["externalUserState"]),
        })
    }

    /// `userType` decides when it came (Docs). Without it, a sign-in name
    /// with `#EXT#` is that of a guest account (Observed for the login names
    /// of SharePoint), and any other says nothing: an account made in the
    /// directory can be a guest too.
    pub fn standing(&self) -> Standing {
        match self.user_type.as_deref().map(str::to_lowercase).as_deref() {
            Some("guest") => Standing::Guest,
            Some("member") => Standing::Member,
            _ => {
                let name = self.principal_name.as_deref().unwrap_or_default();
                if name.to_lowercase().contains("#ext#") {
                    Standing::Guest
                } else {
                    Standing::Unsaid
                }
            }
        }
    }

    /// The kind by the name that the sibling `ms-entra-cli` prints.
    pub fn type_name(&self) -> &str {
        match &self.kind {
            Kind::User => "user",
            Kind::Group => "group",
            Kind::Other(kind) if kind.eq_ignore_ascii_case("orgContact") => "contact",
            Kind::Other(kind) => kind,
            Kind::Unsaid => "unknown",
        }
    }

    /// Whether Graph sent what only a permission to read users opens.
    pub fn has_user_fields(&self) -> bool {
        self.user_type.is_some() && self.enabled.is_some()
    }

    /// The address to show: the mail address, or else the sign-in name.
    pub fn address(&self) -> Option<&str> {
        self.mail.as_deref().or(self.principal_name.as_deref())
    }

    /// Whether Graph sent nothing to tell this person by but the id.
    pub fn is_unnamed(&self) -> bool {
        self.name.is_none() && self.mail.is_none() && self.principal_name.is_none()
    }

    /// Whether this is the account with this id in the directory.
    pub fn is_id(&self, id: &str) -> bool {
        !id.is_empty() && self.id.eq_ignore_ascii_case(id)
    }

    /// Whether this is the account behind a login name of SharePoint, which
    /// ends in the sign-in name: `i:0#.f|membership|<name>` (Derived).
    pub fn is_login(&self, login: &str) -> bool {
        let last = login.rsplit('|').next().unwrap_or_default();
        self.principal_name
            .as_deref()
            .is_some_and(|name| !last.is_empty() && name.eq_ignore_ascii_case(last))
    }
}

/// What Graph says of the group itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Named {
    /// `None` when Graph sent none: it answers 200 with `null` for a group
    /// that has a name, to a sign-in that may list the members and may not
    /// read the group (Observed).
    pub name: Option<String>,
    /// Whether only its members may see who is in it. `None` when Graph did
    /// not say.
    pub hidden: Option<bool>,
}

impl Named {
    pub const SELECT: &'static str = "id,displayName,visibility";

    pub fn read(value: &Value) -> Self {
        let name = text(value, &["displayName"]);
        Self {
            // `null` for a security group (Docs, and Observed), which cannot
            // hide them. But `null` is also what Graph sends for a property
            // that it keeps from the sign-in, the name with it (Observed, for
            // a Microsoft 365 group that has a name): so it says "not hidden"
            // only in an answer that names the group. Anything that is none
            // of the documented values says nothing.
            hidden: match value.get("visibility") {
                Some(Value::Null) if name.is_some() => Some(false),
                Some(Value::Null) => None,
                Some(Value::String(text)) => match text.to_lowercase().as_str() {
                    "hiddenmembership" => Some(true),
                    "public" | "private" => Some(false),
                    _ => None,
                },
                _ => None,
            },
            name,
        }
    }

    /// Whether Graph answered and kept both the name and whether the group
    /// hides its members to itself.
    pub fn is_withheld(&self) -> bool {
        self.name.is_none() && self.hidden.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "00000000-0000-4000-8000-000000000081";

    #[test]
    fn only_a_group_of_the_directory_with_a_whole_id_is_a_claim() {
        let id = Uuid::parse_str(ID).unwrap();
        let members = Some(Claim {
            id,
            part: Part::Members,
        });
        let owners = Some(Claim {
            id,
            part: Part::Owners,
        });
        for (login, wanted) in [
            (format!("c:0t.c|tenant|{ID}"), members),
            (format!("C:0T.C|Tenant|{}", ID.to_uppercase()), members),
            (
                format!("c:0o.c|federateddirectoryclaimprovider|{ID}"),
                members,
            ),
            (
                format!("c:0o.c|federateddirectoryclaimprovider|{ID}_o"),
                owners,
            ),
            // Only a Microsoft 365 group has owners with a login of their own.
            (format!("c:0t.c|tenant|{ID}_o"), None),
            (format!("c:0t.c|tenant|{}", ID.replace('-', "")), None),
            (format!("c:0t.c|tenant|{{{ID}}}"), None),
            (format!("c:0t.c|tenant|{ID}/members"), None),
            (format!("c:0t.c|tenant|../{ID}"), None),
            // What stands for a link, and everyone except guests.
            ("c:0u.c|tenant|a.0123456789abcdef".to_owned(), None),
            (format!("c:0-.f|rolemanager|spo-grid-all-users/{ID}"), None),
            ("c:0(.s|true".to_owned(), None),
            (
                "c:0o.c|federateddirectoryclaimprovider|00000000-0000-0000-0000-000000000000_o"
                    .to_owned(),
                None,
            ),
            (format!("i:0#.f|membership|{ID}"), None),
            (String::new(), None),
        ] {
            assert_eq!(Claim::read(&login), wanted, "{login}");
        }
        let person = Member {
            login: Some(format!("c:0t.c|tenant|{ID}")),
            principal_type: Some(1),
            ..Member::default()
        };
        assert_eq!(Claim::of(&person), None);
    }

    #[test]
    fn an_entry_says_only_what_graph_sent() {
        let full = Entry::read(&json!({
            "@odata.type": "#microsoft.graph.user", "id": "1", "displayName": "Pat",
            "mail": "pat@fabrikam.example",
            "userPrincipalName": "pat_fabrikam.example#EXT#@contoso.onmicrosoft.com",
            "userType": "Guest", "accountEnabled": false,
        }))
        .unwrap();
        assert_eq!(full.standing(), Standing::Guest);
        assert!(full.has_user_fields());
        assert!(
            full.is_login("i:0#.f|membership|pat_fabrikam.example#ext#@contoso.onmicrosoft.com")
        );
        assert!(!full.is_login("i:0#.f|membership|"));
        let bare = Entry::read(&json!({"@odata.type": "#microsoft.graph.user", "id": "2",
            "displayName": null, "userType": null}))
        .unwrap();
        assert_eq!(bare.standing(), Standing::Unsaid);
        assert!(!bare.has_user_fields() && bare.enabled.is_none());
        let by_name = Entry::read(&json!({"id": "3",
            "userPrincipalName": "sam_fabrikam.example#EXT#@contoso.onmicrosoft.com"}))
        .unwrap();
        assert_eq!(
            (by_name.kind.clone(), by_name.standing()),
            (Kind::User, Standing::Guest)
        );
        let member = Entry::read(&json!({"id": "4", "userType": "Member",
            "userPrincipalName": "x#EXT#@contoso.onmicrosoft.com"}))
        .unwrap();
        assert_eq!(member.standing(), Standing::Member);
        let device = Entry::read(&json!({"@odata.type": "#microsoft.graph.device", "id": "5"}));
        assert_eq!(device.unwrap().kind, Kind::Other("device".into()));
        assert_eq!(Entry::read(&json!({"id": "6"})).unwrap().kind, Kind::Unsaid);
        assert!(Entry::read(&json!({"displayName": "x"})).is_none());
    }

    #[test]
    fn a_group_hides_its_members_only_when_it_says_so() {
        let read = |value| Named::read(&value).hidden;
        assert_eq!(read(json!({"visibility": "HiddenMembership"})), Some(true));
        assert_eq!(read(json!({"visibility": "Private"})), Some(false));
        assert_eq!(read(json!({"displayName": "x"})), None);
    }

    /// A security group has no `visibility`. Neither has an answer that
    /// keeps the properties of the group from the sign-in.
    #[test]
    fn no_visibility_says_not_hidden_only_beside_a_name() {
        let named = Named::read(&json!({"displayName": "Sales", "visibility": null}));
        assert_eq!(named.hidden, Some(false));
        assert!(!named.is_withheld());
        for kept in [
            json!({"id": ID, "displayName": null, "visibility": null}),
            json!({"id": ID, "visibility": null}),
            json!({"id": ID, "displayName": "", "visibility": null}),
            json!({"id": ID, "displayName": 7, "visibility": null}),
            json!({"id": ID}),
        ] {
            let named = Named::read(&kept);
            assert_eq!(
                (named.name.as_deref(), named.hidden),
                (None, None),
                "{kept}"
            );
            assert!(named.is_withheld(), "{kept}");
        }
        // What it says in so many words holds without a name.
        let hidden = Named::read(&json!({"displayName": null, "visibility": "HiddenMembership"}));
        assert_eq!(hidden.hidden, Some(true));
        assert!(!hidden.is_withheld());
    }
}
