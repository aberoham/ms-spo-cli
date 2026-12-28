//! SharePoint groups and who is in them, from SharePoint's REST API. The
//! names are in Microsoft's REST reference (Docs).

use serde_json::{json, Value};

use super::wire::text;

#[derive(Debug, Clone, Default)]
pub struct Group {
    pub id: Option<u32>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub owner: Option<String>,
    /// Whether only its members may see who is in it.
    pub members_only: Option<bool>,
}

fn id(value: &Value) -> Option<u32> {
    value.get("Id")?.as_u64()?.try_into().ok()
}

impl Group {
    pub const SELECT: &'static str =
        "Id,Title,Description,OwnerTitle,OnlyAllowMembersViewMembership";

    pub fn read(value: &Value) -> Self {
        Self {
            id: id(value),
            title: text(value, &["Title"]),
            description: text(value, &["Description"]),
            owner: text(value, &["OwnerTitle"]),
            members_only: value
                .get("OnlyAllowMembersViewMembership")
                .and_then(Value::as_bool),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "description": self.description,
            "owner": self.owner,
            "onlyMembersSeeMembers": self.members_only,
        })
    }
}

/// A person or a group of another directory in a SharePoint group.
#[derive(Debug, Clone, Default)]
pub struct Member {
    pub id: Option<u32>,
    pub title: Option<String>,
    pub email: Option<String>,
    pub login: Option<String>,
    pub principal_type: Option<i64>,
    pub site_admin: Option<bool>,
}

impl Member {
    pub const SELECT: &'static str = "Id,Title,Email,LoginName,PrincipalType,IsSiteAdmin";

    pub fn read(value: &Value) -> Self {
        Self {
            id: id(value),
            title: text(value, &["Title"]),
            email: text(value, &["Email"]),
            login: text(value, &["LoginName"]),
            principal_type: value.get("PrincipalType").and_then(Value::as_i64),
            site_admin: value.get("IsSiteAdmin").and_then(Value::as_bool),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self.principal_type {
            Some(1) => "user",
            Some(2) => "distribution list",
            Some(4) => "security group",
            Some(8) => "SharePoint group",
            _ => "other",
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "email": self.email,
            "loginName": self.login,
            "type": self.kind(),
            "siteAdmin": self.site_admin,
        })
    }
}
