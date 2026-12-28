//! What Graph's search answers.

use serde_json::{json, Value};

use super::wire::{at, text};

/// One page of results.
#[derive(Debug)]
pub struct Page {
    pub hits: Vec<Value>,
    pub total: Option<usize>,
    pub more: Option<bool>,
    /// Graph searched for something else than was asked.
    pub changed: bool,
}

impl Page {
    /// `None` when the answer is not that of one search. A search that finds
    /// nothing may leave `hits` out, but then says that the total is 0.
    pub fn read(answer: &Value) -> Option<Self> {
        // One search was asked for. More than one answer would be results
        // that nobody shows.
        fn only<'a>(holder: &'a Value, key: &str) -> Option<&'a Value> {
            match holder.get(key)?.as_array()?.as_slice() {
                [one] => Some(one),
                _ => None,
            }
        }
        let response = only(answer, "value")?;
        let container = only(response, "hitsContainers")?;
        let total = container
            .get("total")
            .and_then(Value::as_u64)
            .and_then(|total| usize::try_from(total).ok());
        let hits = match container.get("hits") {
            Some(Value::Array(hits)) => hits.clone(),
            None | Some(Value::Null) if total == Some(0) => Vec::new(),
            _ => return None,
        };
        let altered = |holder: &Value| {
            text(holder, &["queryAlterationResponse", "queryAlterationType"])
                .is_some_and(|kind| kind.eq_ignore_ascii_case("modification"))
        };
        Some(Self {
            hits,
            total,
            more: container
                .get("moreResultsAvailable")
                .and_then(Value::as_bool),
            changed: altered(answer) || altered(response),
        })
    }
}

/// One result.
#[derive(Debug, Clone)]
pub struct Hit {
    pub id: String,
    pub kind: &'static str,
    pub name: Option<String>,
    pub web_url: Option<String>,
    pub size: Option<u64>,
    pub last_modified: Option<String>,
    pub last_modified_by: Option<String>,
    pub summary: Option<String>,
}

impl Hit {
    /// `None` when it has neither a name nor an address to find it by.
    pub fn read(value: &Value) -> Option<Self> {
        let resource = value.get("resource")?;
        let one = |path: &[&str]| text(resource, path);
        let name = one(&["displayName"])
            .or_else(|| one(&["name"]))
            .or_else(|| one(&["title"]));
        let web_url = one(&["webUrl"]);
        // An id is only unique among results of its kind.
        let kind = one(&["@odata.type"]).unwrap_or_default();
        let id = text(value, &["hitId"]).or_else(|| web_url.clone())?;
        if name.is_none() && web_url.is_none() {
            return None;
        }
        Some(Self {
            id: format!("{kind} {id}"),
            kind: match kind.trim_start_matches("#microsoft.graph.") {
                "driveItem" if resource.get("folder").is_some_and(Value::is_object) => "folder",
                "driveItem" if resource.get("file").is_some_and(Value::is_object) => "file",
                "driveItem" => "file or folder",
                "listItem" => "row",
                "list" => "list",
                "site" => "site",
                _ => "unknown",
            },
            name,
            web_url,
            size: at(resource, &["size"]).and_then(Value::as_u64),
            last_modified: one(&["lastModifiedDateTime"]),
            last_modified_by: one(&["lastModifiedBy", "user", "displayName"]),
            summary: text(value, &["summary"]).map(|text| plain(&text)),
        })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "type": self.kind,
            "name": self.name,
            "webUrl": self.web_url,
            "size": self.size,
            "lastModified": self.last_modified,
            "lastModifiedBy": self.last_modified_by,
            "summary": self.summary,
        })
    }
}

/// A summary without the marks around the words that were found (Docs, from
/// the examples).
fn plain(summary: &str) -> String {
    summary
        .replace("<c0>", "")
        .replace("</c0>", "")
        .replace("<ddd/>", "…")
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_found_is_told_from_an_answer_that_cannot_be_read() {
        let page =
            |container: Value| Page::read(&json!({"value": [{"hitsContainers": [container]}]}));
        let none = page(json!({"total": 0, "moreResultsAvailable": false})).unwrap();
        assert!(none.hits.is_empty());
        assert!(page(json!({"total": 3, "moreResultsAvailable": false})).is_none());
        assert!(page(json!({})).is_none());
        assert!(Page::read(&json!({"value": []})).is_none());
        let two = json!({"total": 0, "moreResultsAvailable": false});
        assert!(Page::read(&json!({"value": [{"hitsContainers": [two, two]}]})).is_none());
    }

    #[test]
    fn a_summary_loses_its_marks() {
        assert_eq!(plain("<c0>Budget</c0> 2027 <ddd/>"), "Budget 2027 …");
    }
}
