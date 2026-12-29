//! What Graph and SharePoint send, read tolerantly: a field that is
//! missing, null or of another type is absent, and never fails a list.

use serde_json::{json, Value};

/// The text at a path of keys, when it is non-empty.
pub fn text(value: &Value, path: &[&str]) -> Option<String> {
    at(value, path)?
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// Whether an object holds anything besides OData's own remarks.
pub fn says_something(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        object.iter().any(|(key, value)| {
            !key.trim_start_matches('@').starts_with("odata") && !value.is_null()
        })
    })
}

pub fn at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(value, |value, key| value.get(*key))
}

/// A person as Graph names one in `lastModifiedBy`.
fn person(value: &Value, field: &str) -> Option<String> {
    ["user", "application", "device"].iter().find_map(|kind| {
        text(value, &[field, kind, "displayName"]).or_else(|| text(value, &[field, kind, "email"]))
    })
}

/// A site from Graph.
#[derive(Debug, Clone, Default)]
pub struct Site {
    pub id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub web_url: Option<String>,
    pub created: Option<String>,
    pub personal: Option<bool>,
}

impl Site {
    pub fn read(value: &Value) -> Self {
        Self {
            id: text(value, &["id"]),
            title: text(value, &["displayName"]).or_else(|| text(value, &["name"])),
            description: text(value, &["description"]),
            web_url: text(value, &["webUrl"]),
            created: text(value, &["createdDateTime"]),
            personal: value.get("isPersonalSite").and_then(Value::as_bool),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "description": self.description,
            "webUrl": self.web_url,
            "createdAt": self.created,
            "personal": self.personal,
        })
    }
}

/// A site of Graph's whole list, with the ids that SharePoint has for it:
/// Graph's own is `host,site,web`. `None` without an address.
pub fn graph_site(value: &Value) -> Option<Value> {
    let site = Site::read(value);
    let ids: Vec<&str> = site.id.as_deref().unwrap_or_default().split(',').collect();
    let (id, web) = match ids[..] {
        [_, id, web] => (Some(id), Some(web)),
        _ => (None, None),
    };
    Some(json!({
        "id": id,
        "webId": web,
        "webUrl": site.web_url?,
        "title": site.title,
        "createdAt": site.created,
        "personal": site.personal,
    }))
}

/// A document library, which Graph calls a drive.
#[derive(Debug, Clone, Default)]
pub struct Drive {
    pub id: Option<String>,
    pub name: Option<String>,
    pub web_url: Option<String>,
}

impl Drive {
    pub fn read(value: &Value) -> Self {
        Self {
            id: text(value, &["id"]),
            name: text(value, &["name"]),
            web_url: text(value, &["webUrl"]),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    File,
    Folder,
    /// A OneNote notebook, which is a folder that Graph shows as one item.
    Package,
    /// Neither facet was sent.
    Other,
}

impl ItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
            Self::Package => "package",
            Self::Other => "other",
        }
    }
}

/// A file or folder from Graph.
#[derive(Debug, Clone)]
pub struct Item {
    pub id: Option<String>,
    pub drive: Option<String>,
    pub name: Option<String>,
    pub kind: ItemKind,
    /// It is known to be in a folder, and so is not a library itself.
    pub in_folder: bool,
    /// The id of that folder.
    pub parent: Option<String>,
    pub size: Option<u64>,
    pub children: Option<u64>,
    pub mime_type: Option<String>,
    pub quick_xor: Option<String>,
    pub web_url: Option<String>,
    /// The site it is in, from `sharepointIds`.
    pub site_url: Option<String>,
    pub list_item_id: Option<String>,
    pub e_tag: Option<String>,
    pub created: Option<String>,
    pub modified: Option<String>,
    pub modified_by: Option<String>,
}

impl Item {
    /// The fields asked for. Naming them keeps Graph from adding a
    /// pre-authenticated download address to every file.
    pub const SELECT: &'static str =
        "id,name,size,file,folder,package,root,parentReference,webUrl,\
eTag,createdDateTime,lastModifiedDateTime,lastModifiedBy,sharepointIds";

    pub fn read(value: &Value) -> Self {
        let facet = |name: &str| value.get(name).is_some_and(Value::is_object);
        Self {
            id: text(value, &["id"]),
            drive: text(value, &["parentReference", "driveId"]),
            name: text(value, &["name"]),
            kind: if facet("package") {
                ItemKind::Package
            } else if facet("folder") {
                ItemKind::Folder
            } else if facet("file") {
                ItemKind::File
            } else {
                ItemKind::Other
            },
            in_folder: value.get("root").is_none_or(Value::is_null)
                && text(value, &["parentReference", "id"]).is_some(),
            parent: text(value, &["parentReference", "id"]),
            size: value.get("size").and_then(Value::as_u64),
            children: at(value, &["folder", "childCount"]).and_then(Value::as_u64),
            mime_type: text(value, &["file", "mimeType"]),
            quick_xor: text(value, &["file", "hashes", "quickXorHash"]),
            web_url: text(value, &["webUrl"]),
            site_url: text(value, &["sharepointIds", "siteUrl"]),
            list_item_id: text(value, &["sharepointIds", "listItemId"]),
            e_tag: text(value, &["eTag"]),
            created: text(value, &["createdDateTime"]),
            modified: text(value, &["lastModifiedDateTime"]),
            modified_by: person(value, "lastModifiedBy"),
        }
    }

    /// `path` is relative to the folder that was listed.
    pub fn to_json(&self, path: Option<&str>) -> Value {
        let mut value = json!({
            "id": self.id,
            "driveId": self.drive,
            "name": self.name,
            "type": self.kind.as_str(),
            "size": self.size,
            "childCount": self.children,
            "mimeType": self.mime_type,
            "quickXorHash": self.quick_xor,
            "webUrl": self.web_url,
            "eTag": self.e_tag,
            "createdAt": self.created,
            "lastModifiedAt": self.modified,
            "lastModifiedBy": self.modified_by,
        });
        if let (Some(path), Some(object)) = (path, value.as_object_mut()) {
            object.insert("path".into(), path.into());
        }
        value
    }
}

/// One version of a file.
#[derive(Debug, Clone)]
pub struct Version {
    pub id: Option<String>,
    pub size: Option<u64>,
    pub modified: Option<String>,
    pub modified_by: Option<String>,
}

impl Version {
    pub fn read(value: &Value) -> Self {
        Self {
            id: text(value, &["id"]),
            size: value.get("size").and_then(Value::as_u64),
            modified: text(value, &["lastModifiedDateTime"]),
            modified_by: person(value, "lastModifiedBy"),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "size": self.size,
            "lastModifiedAt": self.modified,
            "lastModifiedBy": self.modified_by,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_null_and_mistyped_fields_are_absent() {
        for value in [
            json!({}),
            json!({"id": null, "size": "7", "folder": null, "lastModifiedBy": []}),
            json!("text"),
        ] {
            let item = Item::read(&value);
            assert_eq!(item.id, None);
            assert_eq!(item.size, None);
            assert_eq!(item.kind, ItemKind::Other);
            assert_eq!(item.modified_by, None);
            Site::read(&value);
            Drive::read(&value);
            Version::read(&value);
        }
    }

    #[test]
    fn a_notebook_is_not_an_ordinary_folder() {
        let item = Item::read(&json!({"package": {"type": "oneNote"}, "folder": {}}));
        assert_eq!(item.kind, ItemKind::Package);
    }
}
