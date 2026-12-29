//! Lists, columns and rows from SharePoint's REST API. The names and types
//! were Observed on 28 December 2026.

use serde_json::{json, Value};
use uuid::Uuid;

use super::wire::{at, text};
use crate::error::Result;
use crate::routes::ListRef;

/// A list, or a library, which is a list of files.
#[derive(Debug, Clone, Default)]
pub struct List {
    pub id: Option<String>,
    pub title: Option<String>,
    pub path: Option<String>,
    /// 0 for a list, 1 for a library; surveys and the like have others.
    pub base_type: Option<i64>,
    pub template: Option<i64>,
    /// How many rows it holds, whether or not the caller may see them.
    pub items: Option<u64>,
    pub hidden: Option<bool>,
    pub created: Option<String>,
    pub modified: Option<String>,
}

impl List {
    pub const SELECT: &'static str = "Id,Title,BaseType,BaseTemplate,ItemCount,Hidden,Created,\
LastItemModifiedDate,RootFolder/ServerRelativeUrl";

    pub fn read(value: &Value) -> Self {
        let number = |name: &str| value.get(name).and_then(Value::as_i64);
        Self {
            id: text(value, &["Id"]),
            title: text(value, &["Title"]),
            path: text(value, &["RootFolder", "ServerRelativeUrl"]),
            base_type: number("BaseType"),
            template: number("BaseTemplate"),
            items: value.get("ItemCount").and_then(Value::as_u64),
            hidden: value.get("Hidden").and_then(Value::as_bool),
            created: text(value, &["Created"]),
            modified: text(value, &["LastItemModifiedDate"]),
        }
    }

    pub fn is_library(&self) -> bool {
        self.base_type == Some(1)
    }

    pub fn kind(&self) -> &'static str {
        match self.base_type {
            Some(0) => "list",
            Some(1) => "library",
            _ => "other",
        }
    }

    /// The list by its id, which a renamed list keeps.
    pub fn reference(&self) -> Result<ListRef> {
        self.id
            .as_deref()
            .and_then(|id| Uuid::parse_str(id).ok())
            .map(ListRef::Id)
            .ok_or_else(crate::commands::list::without_id)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "path": self.path,
            "type": self.kind(),
            "template": self.template,
            "itemCount": self.items,
            "hidden": self.hidden,
            "createdAt": self.created,
            "lastItemModifiedAt": self.modified,
        })
    }
}

/// A column, which SharePoint calls a field.
#[derive(Debug, Clone, Default)]
pub struct Column {
    pub id: Option<String>,
    /// The name in a row, which filters and `--field` take. It is the
    /// internal name, with `OData_` before one that starts with `_`.
    pub name: Option<String>,
    pub internal_name: Option<String>,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub required: Option<bool>,
    pub read_only: Option<bool>,
    pub hidden: Option<bool>,
    /// What a choice column offers; absent for any other.
    pub choices: Option<Vec<Value>>,
}

impl Column {
    pub const SELECT: &'static str =
        "Id,InternalName,EntityPropertyName,Title,TypeAsString,Required,ReadOnlyField,Hidden,Choices";

    pub fn read(value: &Value) -> Self {
        let flag = |name: &str| value.get(name).and_then(Value::as_bool);
        // An array, or the array inside `results`, as older answers have it.
        let choices = value.get("Choices").and_then(|choices| {
            choices
                .as_array()
                .or_else(|| at(choices, &["results"])?.as_array())
        });
        Self {
            id: text(value, &["Id"]),
            name: text(value, &["EntityPropertyName"]).or_else(|| text(value, &["InternalName"])),
            internal_name: text(value, &["InternalName"]),
            title: text(value, &["Title"]),
            kind: text(value, &["TypeAsString"]),
            required: flag("Required"),
            read_only: flag("ReadOnlyField"),
            hidden: flag("Hidden"),
            choices: choices.cloned(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "internalName": self.internal_name,
            "title": self.title,
            "type": self.kind,
            "required": self.required,
            "readOnly": self.read_only,
            "hidden": self.hidden,
            "choices": self.choices,
        })
    }
}

/// Where a lookup column gets its values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookupSource {
    /// The id of the column, as in `Column`.
    pub id: Option<String>,
    pub name: Option<String>,
    /// The id of the other list in braces, or `Self`.
    pub list: Option<String>,
    /// The column of the other list that is shown.
    pub shows: Option<String>,
}

impl LookupSource {
    /// Asked for only when a lookup is written.
    pub const SELECT: &'static str = "Id,InternalName,EntityPropertyName,LookupList,LookupField";

    pub fn read(value: &Value) -> Self {
        Self {
            id: text(value, &["Id"]),
            name: text(value, &["EntityPropertyName"]).or_else(|| text(value, &["InternalName"])),
            list: text(value, &["LookupList"]),
            shows: text(value, &["LookupField"]),
        }
    }
}

/// A row: its id, and its columns exactly as SharePoint sent them.
pub fn row_json(row: &Value) -> Value {
    json!({
        "id": row.get("Id").or_else(|| row.get("ID")),
        "fields": row,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_null_and_mistyped_fields_are_absent() {
        for value in [
            json!({}),
            json!({"Id": 7, "ItemCount": "9", "Choices": {}}),
            json!([]),
        ] {
            let list = List::read(&value);
            assert_eq!((list.items, list.kind()), (None, "other"));
            assert!(list.reference().is_err());
            assert_eq!(Column::read(&value).choices, None);
        }
    }

    #[test]
    fn choices_are_read_in_both_forms() {
        for choices in [json!(["A", "B"]), json!({"results": ["A", "B"]})] {
            let column = Column::read(&json!({ "Choices": choices }));
            assert_eq!(column.to_json()["choices"], json!(["A", "B"]));
        }
    }
}
