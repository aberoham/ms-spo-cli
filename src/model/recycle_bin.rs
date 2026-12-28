//! What a site's recycle bin holds, from SharePoint's REST API.

use serde_json::{json, Value};

use super::wire::text;

#[derive(Debug, Clone, Default)]
pub struct Deleted {
    /// The id that a restore takes.
    pub id: Option<String>,
    pub title: Option<String>,
    pub name: Option<String>,
    /// The folder it was in, as SharePoint writes it.
    pub folder: Option<String>,
    pub item_type: Option<i64>,
    pub state: Option<i64>,
    pub size: Option<u64>,
    pub deleted: Option<String>,
    pub deleted_by: Option<String>,
    pub deleted_by_email: Option<String>,
    pub author: Option<String>,
    pub author_email: Option<String>,
}

impl Deleted {
    pub const SELECT: &'static str = "Id,Title,LeafName,DirName,ItemType,ItemState,Size,\
DeletedDate,DeletedByName,DeletedByEmail,AuthorName,AuthorEmail";

    pub fn read(value: &Value) -> Self {
        let number = |name: &str| value.get(name).and_then(Value::as_i64);
        Self {
            id: text(value, &["Id"]),
            title: text(value, &["Title"]),
            name: text(value, &["LeafName"]),
            folder: text(value, &["DirName"]),
            item_type: number("ItemType"),
            state: number("ItemState"),
            // Clients show it as a number and as text.
            size: value.get("Size").and_then(|size| {
                size.as_u64()
                    .or_else(|| size.as_str().and_then(|size| size.parse().ok()))
            }),
            deleted: text(value, &["DeletedDate"]),
            deleted_by: text(value, &["DeletedByName"]),
            deleted_by_email: text(value, &["DeletedByEmail"]),
            author: text(value, &["AuthorName"]),
            author_email: text(value, &["AuthorEmail"]),
        }
    }

    /// Microsoft's names for the numbers.
    pub fn kind(&self) -> &'static str {
        match self.item_type {
            Some(1) => "file",
            Some(2) => "file version",
            Some(3) => "list item",
            Some(4) => "list",
            Some(5) => "folder",
            Some(6) => "folder with lists",
            Some(7) => "attachment",
            Some(8) => "list item version",
            Some(9) => "cascade parent",
            Some(10) => "web",
            Some(11) => "app",
            _ => "other",
        }
    }

    /// 1 for the site's own bin, 2 for the one that it is emptied into.
    pub fn stage(&self) -> Option<i64> {
        self.state.filter(|state| matches!(state, 1 | 2))
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "name": self.name,
            "folder": self.folder,
            "type": self.kind(),
            "stage": self.stage(),
            "size": self.size,
            "deletedAt": self.deleted,
            "deletedBy": self.deleted_by,
            "deletedByEmail": self.deleted_by_email,
            "author": self.author,
            "authorEmail": self.author_email,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_unknown_numbers_are_read_tolerantly() {
        for (size, read) in [
            (json!(196), Some(196)),
            (json!("196"), Some(196)),
            (json!(null), None),
        ] {
            let item = Deleted::read(&json!({"Size": size, "ItemType": 99, "ItemState": 7}));
            assert_eq!(
                (item.size, item.kind(), item.stage()),
                (read, "other", None)
            );
        }
    }
}
