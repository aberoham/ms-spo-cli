//! R-21 for every command that writes: whatever the answer to its request, the
//! request is sent once, and the command says what the answer was. A plain
//! refusal is an error and exit code 1, because nothing was changed. An answer
//! that is not clear is `unverified` and exit code 4, whatever the read that
//! follows shows, because someone else may have made the same change.
//!
//! `tests/regressions.rs` has the same for `folder create`, with the waits.
//! Each command is set up as its own suite does it: `tests/relocations.rs`,
//! `deletes.rs`, `empty_bin.rs`, `rows.rs`, `links.rs`, `groups.rs`,
//! `access.rs`, `tenant_writes.rs`, `version_reports.rs`, `version_trims.rs`
//! and `version_limits.rs`. The uploads have `tests/uploads.rs`.
//!
//! Where a command reads afterwards what is there, the read has to come after
//! the answer to the write: both are noted in one list as the mocks give
//! them.
//!
//! The last tests show that the harness itself fails a run that sends what no
//! test expected.

mod support;

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use support::*;
use wiremock::matchers::method;
use wiremock::{Mock, Request, Respond, ResponseTemplate};

/// The write of a run and the reads that show its result, in the order in
/// which they were answered, on whichever hosts.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<&'static str>>>);

impl Log {
    fn note(&self, what: &'static str) {
        self.0.lock().unwrap().push(what);
    }

    /// Whether the write has been answered, clearly or not.
    fn written(&self) -> bool {
        self.0.lock().unwrap().contains(&"write")
    }

    /// Whether the result was read after the write was answered.
    fn looked_afterwards(&self) -> bool {
        let all = self.0.lock().unwrap();
        let write = all.iter().position(|what| *what == "write");
        write.is_some_and(|write| all[write + 1..].contains(&"look"))
    }

    /// Whether the one thing that was removed was asked for, and in its
    /// turn: after the write, and after the list that no longer has it was
    /// read. `None` if it was never asked for.
    fn asked_in_turn(&self) -> Option<bool> {
        let all = self.0.lock().unwrap();
        let asked = all.iter().position(|what| *what == "asked")?;
        let write = all.iter().position(|what| *what == "write");
        Some(write.is_some_and(|write| write < asked && all[write + 1..asked].contains(&"look")))
    }
}

/// The answer to the write of a run, which notes when it is given.
#[derive(Clone)]
struct Written {
    answer: ResponseTemplate,
    log: Log,
}

impl Respond for Written {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        self.log.note("write");
        self.answer.clone()
    }
}

/// One command, ready to run, with an answer mounted for its write.
struct Case {
    harness: Harness,
    args: Vec<String>,
    /// The method and the exact path and query of the write.
    write: (&'static str, String),
    /// Its body, where a read is sent to the same address.
    body: Sent,
    /// Where the read that shows what is there after the write is noted.
    /// `None` for a command that has nothing to look at without a clear
    /// answer.
    looked: Option<Log>,
    /// Whether the command asks for the one thing that it removed, once the
    /// list no longer has it.
    asks: bool,
}

impl Case {
    fn new(harness: Harness, args: &[&str], verb: &'static str, target: &str) -> Self {
        Self {
            harness,
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            write: (verb, target.to_owned()),
            body: Sent::Anything,
            looked: None,
            asks: false,
        }
    }

    fn with(mut self, body: Sent) -> Self {
        self.body = body;
        self
    }

    fn asks(mut self) -> Self {
        self.asks = true;
        self
    }

    fn looks(mut self, seen: Log) -> Self {
        self.looked = Some(seen);
        self
    }
}

/// The answer to a read that the write of a run changes: `before` until the
/// write has been answered, and `after` from then on. It goes by what `seen`
/// holds and not by how many reads came, so a read that is sent again on a
/// slow machine gets the same answer as the first time.
struct Turning {
    before: ResponseTemplate,
    after: ResponseTemplate,
    seen: Log,
    /// What is noted when `after` is given: "look" for the read that shows
    /// what the write did, "asked" for the question about the one thing that
    /// was removed, and nothing for a read beside them.
    notes: Option<&'static str>,
}

impl Respond for Turning {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        if !self.seen.written() {
            return self.before.clone();
        }
        if let Some(what) = self.notes {
            self.seen.note(what);
        }
        self.after.clone()
    }
}

/// Answers `before` to the reads of `target` that come before the write
/// which notes itself in `seen`, and `after` to those that come after it,
/// and notes in `seen` each time that `after` was given.
async fn then(
    harness: &Harness,
    host: &str,
    target: &str,
    answers: (ResponseTemplate, ResponseTemplate),
    seen: &Log,
) {
    let (before, after) = answers;
    let turning = Turning {
        before,
        after,
        seen: seen.clone(),
        notes: Some("look"),
    };
    harness.on(host, target, turning).await;
}

/// The same for a read beside the one that shows what the write did, which
/// is not noted.
async fn then_quietly(
    harness: &Harness,
    host: &str,
    target: &str,
    answers: (ResponseTemplate, ResponseTemplate),
    seen: &Log,
) {
    let (before, after) = answers;
    let turning = Turning {
        before,
        after,
        seen: seen.clone(),
        notes: None,
    };
    harness.on(host, target, turning).await;
}

/// The same for the question about the one thing that a removal took away,
/// which has a mark of its own: the list that no longer has the thing must
/// not pass for it.
async fn then_alone(
    harness: &Harness,
    host: &str,
    target: &str,
    answers: (ResponseTemplate, ResponseTemplate),
    seen: &Log,
) {
    let (before, after) = answers;
    let turning = Turning {
        before,
        after,
        seen: seen.clone(),
        notes: Some("asked"),
    };
    harness.on(host, target, turning).await;
}

/// As `then`, for a read of the administration that is a `POST` with this
/// body.
async fn then_post(
    harness: &Harness,
    target: &str,
    body: &Sent,
    answers: (ResponseTemplate, ResponseTemplate),
    seen: &Log,
) {
    let (before, after) = answers;
    harness.expect_read(ADMIN, "POST", target, body.clone());
    Mock::given(method("POST"))
        .and(Exactly(target.to_owned()))
        .and(body.clone())
        .respond_with(Turning {
            before,
            after,
            seen: seen.clone(),
            notes: Some("look"),
        })
        .mount(&harness.admin)
        .await;
}

/// Lets a run send this write once: one that the helpers of `tests/support`
/// do not have, a `PATCH` that pins no version or a request in XML.
async fn on_other_write(
    harness: &Harness,
    verb: &str,
    host: &str,
    target: &str,
    body: Sent,
    answer: Written,
) {
    harness.expect_write(host, verb, target, body.clone(), 1);
    Mock::given(method(verb))
        .and(Exactly(target.to_owned()))
        .and(body)
        .respond_with(answer)
        .up_to_n_times(1)
        .mount(harness.server(host))
        .await;
}

/// The digest of the plan, as a dry run shows it.
async fn digest(harness: &Harness, args: &[&str]) -> String {
    let run = harness
        .run(&[args, &["--dry-run", "--json"]].concat())
        .await;
    let plan = run.expect(0).json()["results"]["plan"].clone();
    plan["digest"].as_str().unwrap().to_owned()
}

fn ok(body: Value) -> ResponseTemplate {
    json_response(200, body)
}

fn all(items: &[Value]) -> ResponseTemplate {
    json_response(200, json!({ "value": items }))
}

/// As `tests/relocations.rs` and `tests/deletes.rs` set their commands up.
mod files {
    use super::*;
    use ms_spo_cli::token::Access;

    const TAG: &str = "\"{00000000-0000-4000-8000-0000000000AA},3\"";
    const ITEM: &str = "/v1.0/drives/D1/items/F1";
    const COPY: &str = "/v1.0/drives/D1/items/F1/copy?@microsoft.graph.conflictBehavior=fail";
    const BIN_ID: &str = "00000000-0000-4000-8000-000000000031";
    const BIN_SELECT: &str = "$select=Id,Title,LeafName,DirName,ItemType,ItemState,Size,\
                              DeletedDate,DeletedByName,DeletedByEmail,AuthorName,AuthorEmail";

    fn file(id: &str, name: &str, folder: &str) -> Value {
        let mut item = new_folder(id, name);
        item["folder"] = Value::Null;
        item["file"] = json!({"hashes": {"quickXorHash": "HASH"}});
        item["parentReference"]["id"] = folder.into();
        item["eTag"] = TAG.into();
        item["size"] = 42.into();
        item["lastModifiedDateTime"] = "2026-12-01T10:00:00Z".into();
        item
    }

    fn at(path: &str) -> String {
        let address = format!("https://{TENANT}/sites/finance/Docs/{path}");
        let id = ms_spo_cli::path::share_id(&address);
        format!("/v1.0/shares/{id}/driveItem?{ITEM_QUERY}")
    }

    fn child(drive: &str, folder: &str, name: &str) -> String {
        format!("/v1.0/drives/{drive}/items/{folder}:/{name}?{ITEM_QUERY}")
    }

    fn by_id() -> String {
        format!("{ITEM}?{ITEM_QUERY}")
    }

    fn absent() -> ResponseTemplate {
        graph_error(404, "itemNotFound")
    }

    /// `a.pdf` in the library, and a folder `2027` in the library `drive`.
    async fn ready(drive: &str) -> Harness {
        let harness = Harness::signed_in(Access::Write).await;
        harness
            .json(GRAPH, &at("a.pdf"), file("F1", "a.pdf", "ROOT"))
            .await;
        let mut folder = new_folder("NEW", "2027");
        folder["parentReference"]["driveId"] = drive.into();
        harness.json(GRAPH, &at("2027"), folder).await;
        harness
    }

    async fn relocate(
        args: &[&str],
        folder: &str,
        body: Value,
        answer: Written,
        appeared: bool,
    ) -> Case {
        let harness = ready("D1").await;
        harness
            .on(GRAPH, &child("D1", folder, "b.pdf"), absent())
            .await;
        harness
            .on_patch(GRAPH, ITEM, TAG, &body, answer.clone())
            .await;
        let now = if appeared {
            file("F1", "b.pdf", folder)
        } else {
            file("F1", "a.pdf", "ROOT")
        };
        let seen = answer.log.clone();
        // Only what is there afterwards is ever asked for by id.
        then(&harness, GRAPH, &by_id(), (ok(now.clone()), ok(now)), &seen).await;
        Case::new(harness, args, "PATCH", ITEM).looks(seen)
    }

    pub async fn rename(answer: Written, appeared: bool) -> Case {
        let args = ["file", "rename", "/sites/finance/Docs/a.pdf", "b.pdf"];
        let body = json!({"name": "b.pdf"});
        relocate(&args, "ROOT", body, answer, appeared).await
    }

    pub async fn move_(answer: Written, appeared: bool) -> Case {
        let to = "/sites/finance/Docs/2027/b.pdf";
        let args = ["file", "move", "/sites/finance/Docs/a.pdf", to];
        let body = json!({"name": "b.pdf", "parentReference": {"id": "NEW"}});
        relocate(&args, "NEW", body, answer, appeared).await
    }

    /// The start of a copy to the library `D2`. Without a clear answer there
    /// is no address for its status, and it is looked for in its place.
    pub async fn copy(answer: Written, appeared: bool) -> Case {
        let harness = ready("D2").await;
        let mut made = file("C1", "b.pdf", "NEW");
        made["parentReference"]["driveId"] = "D2".into();
        let found = if appeared { ok(made) } else { absent() };
        let seen = answer.log.clone();
        let place = child("D2", "NEW", "b.pdf");
        then(&harness, GRAPH, &place, (absent(), found), &seen).await;
        let body = json!({"name": "b.pdf", "parentReference": {"driveId": "D2", "id": "NEW"}});
        harness.on_write(GRAPH, COPY, &body, answer).await;
        harness
            .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
            .await;
        let to = "/sites/finance/Docs/2027/b.pdf";
        let args = ["file", "copy", "/sites/finance/Docs/a.pdf", to];
        Case::new(harness, &args, "POST", COPY).looks(seen)
    }

    async fn delete(
        args: &[&str],
        name: &str,
        folder: Option<u64>,
        answer: Written,
        appeared: bool,
    ) -> Case {
        let mut thing = file("F1", name, "ROOT");
        if let Some(count) = folder {
            thing["file"] = Value::Null;
            thing["folder"] = json!({ "childCount": count });
        }
        let harness = Harness::signed_in(Access::Write).await;
        harness.json(GRAPH, &at(name), thing.clone()).await;
        harness
            .on_change("DELETE", GRAPH, ITEM, Some(TAG), answer.clone())
            .await;
        let after = if appeared { absent() } else { ok(thing) };
        let seen = answer.log.clone();
        then(&harness, GRAPH, &by_id(), (after.clone(), after), &seen).await;
        Case::new(harness, args, "DELETE", ITEM).looks(seen)
    }

    pub async fn delete_file(answer: Written, appeared: bool) -> Case {
        let args = ["file", "delete", "/sites/finance/Docs/a.pdf"];
        delete(&args, "a.pdf", None, answer, appeared).await
    }

    pub async fn delete_folder(answer: Written, appeared: bool) -> Case {
        let args = ["folder", "delete", "/sites/finance/Docs/old"];
        delete(&args, "old", Some(7), answer, appeared).await
    }

    /// An entry of the recycle bin whose old place is free.
    pub async fn restore(answer: Written, appeared: bool) -> Case {
        let harness = Harness::signed_in(Access::Write).await;
        let site = format!("https://{TENANT}/sites/finance");
        // The address by itself gets 403, as on a live tenant when nothing is
        // there.
        harness
            .on(GRAPH, &at("a.pdf"), graph_error(403, "accessDenied"))
            .await;
        let web =
            "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com\
                   %2Fsites%2Ffinance%2FDocs%2Fa.pdf%27";
        harness.json(TENANT, web, json!({ "value": site })).await;
        let by_path = "/v1.0/sites/contoso.sharepoint.com:/sites/finance";
        let found = json!({"id": "S1", "webUrl": site});
        harness.json(GRAPH, by_path, found).await;
        let drives = "/v1.0/sites/S1/drives?$select=id,name,driveType,webUrl";
        let docs = json!({"id": "D1", "name": "Docs", "webUrl": format!("{site}/Docs")});
        harness.json(GRAPH, drives, json!({"value": [docs]})).await;

        let bin = format!("/sites/finance/_api/site/RecycleBin('{BIN_ID}')");
        let entry = json!({
            "Id": BIN_ID, "LeafName": "a.pdf", "DirName": "sites/finance/Docs", "ItemType": 1,
            "ItemState": 1, "DeletedDate": "2026-12-02T10:00:00Z", "DeletedByName": "Alex Example",
        });
        let in_bin = format!("{bin}?{BIN_SELECT}");
        // What a live tenant answered about an entry that was restored.
        let left = sharepoint_error(400, "-2147024809, System.ArgumentException");
        let now = if appeared { left } else { ok(entry.clone()) };
        let seen = answer.log.clone();
        then_quietly(&harness, TENANT, &in_bin, (ok(entry), now), &seen).await;
        let old = format!("/v1.0/drives/D1/root:/a.pdf?{ITEM_QUERY}");
        let back = if appeared {
            ok(file("F1", "a.pdf", "ROOT"))
        } else {
            absent()
        };
        let seen = answer.log.clone();
        then(&harness, GRAPH, &old, (absent(), back), &seen).await;
        let target = format!("{bin}/restore()");
        harness
            .on_change("POST", TENANT, &target, None, answer)
            .await;
        let args = ["recycle-bin", "restore", "/sites/finance", BIN_ID];
        Case::new(harness, &args, "POST", &target).looks(seen)
    }
}

/// As `tests/empty_bin.rs` sets its command up, for a bin that one request
/// empties.
mod bin {
    use super::*;
    use ms_spo_cli::token::Access;

    const SITE: &str = "/sites/finance";
    const DELETE: &str = "/sites/finance/_api/site/RecycleBin/DeleteByIds";
    const LIST: &str =
        "/sites/finance/_api/site/RecycleBin?$select=Id,Title,LeafName,DirName,ItemType,\
         ItemState,Size,DeletedDate,DeletedByName,DeletedByEmail,AuthorName,AuthorEmail";
    const USER: &str =
        "/sites/finance/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin";

    fn id(number: usize) -> String {
        format!("00000000-0000-4000-8000-{number:012x}")
    }

    fn entry(number: usize) -> Value {
        json!({
            "Id": id(number), "LeafName": format!("{number}.txt"),
            "Title": format!("{number}.txt"), "DirName": "sites/finance/Shared Documents",
            "ItemType": 1, "ItemState": 1, "Size": "1024",
            "DeletedDate": "2025-11-05T10:00:00Z", "DeletedByName": "Alex Wilber",
        })
    }

    /// An administrator of the site asks.
    async fn ready() -> Harness {
        let harness = Harness::signed_in(Access::Write).await;
        let user = json!({"Id": 9, "IsSiteAdmin": true});
        harness.json(TENANT, USER, user).await;
        harness
    }

    pub async fn empty(answer: Written, appeared: bool) -> Case {
        let args = ["recycle-bin", "empty", SITE];
        let was = [entry(1), entry(2)];
        let asked = ready().await;
        asked.on(TENANT, LIST, all(&was)).await;
        let known = digest(&asked, &args).await;

        let harness = ready().await;
        let after = if appeared { all(&[]) } else { all(&was) };
        let seen = answer.log.clone();
        then(&harness, TENANT, LIST, (all(&was), after), &seen).await;
        let body = json!({"ids": [id(1), id(2)]});
        harness.on_write(TENANT, DELETE, &body, answer).await;
        let args = [&args[..], &["--expect-digest", known.as_str()]].concat();
        Case::new(harness, &args, "POST", DELETE).looks(seen)
    }
}

/// As `tests/rows.rs` sets its commands up.
mod rows {
    use super::*;
    use ms_spo_cli::model::list::{Column, List};
    use ms_spo_cli::token::Access;

    const ID: &str = "00000000-0000-4000-8000-000000000071";
    const TAG: &str = "\"00000000-0000-4000-8000-0000000000bb,3\"";
    const NEWER: &str = "\"00000000-0000-4000-8000-0000000000bb,4\"";

    fn list() -> String {
        format!("/sites/finance/_api/web/lists(guid'{ID}')")
    }

    /// The list, and two of its columns.
    async fn ready() -> Harness {
        let harness = Harness::signed_in(Access::Write).await;
        let by_title = format!(
            "/sites/finance/_api/web/lists/getbytitle('Invoices')?$select={}&$expand=RootFolder",
            List::SELECT.replace('/', "%2F")
        );
        let about = json!({"Id": ID, "Title": "Invoices", "BaseType": 0});
        harness.json(TENANT, &by_title, about).await;
        let column = |name: &str, kind: &str| {
            json!({
                "Id": name, "EntityPropertyName": name, "InternalName": name, "Title": name,
                "TypeAsString": kind, "Required": false, "ReadOnlyField": false, "Hidden": false,
            })
        };
        let columns = json!({"value": [column("Title", "Text"), column("Amount", "Number")]});
        let target = format!("{}/fields?$select={}", list(), Column::SELECT);
        harness.json(TENANT, &target, columns).await;
        harness
    }

    fn row(title: &str, e_tag: &str) -> ResponseTemplate {
        let row = json!({"Id": 7, "FileSystemObjectType": 0, "Title": title});
        json_response(200, row).insert_header("ETag", e_tag)
    }

    /// Without a clear answer nobody knows the id of the row, so there is
    /// nothing to look at, and one case only.
    pub async fn create(answer: Written, _appeared: bool) -> Case {
        let harness = ready().await;
        let target = format!("{}/items", list());
        let body = json!({"Title": "x"});
        harness.on_write(TENANT, &target, &body, answer).await;
        let args = [
            "item",
            "create",
            "/sites/finance",
            "Invoices",
            "--field",
            "Title=x",
        ];
        Case::new(harness, &args, "POST", &target)
    }

    pub async fn set(answer: Written, appeared: bool) -> Case {
        let harness = ready().await;
        let read = format!("{}/items(7)?$select=Id,Title,FileSystemObjectType", list());
        let target = format!("{}/items(7)", list());
        let body = json!({"Title": "new"});
        harness
            .on_patch(TENANT, &target, TAG, &body, answer.clone())
            .await;
        let after = if appeared {
            row("new", NEWER)
        } else {
            row("old", TAG)
        };
        let seen = answer.log.clone();
        then(&harness, TENANT, &read, (row("old", TAG), after), &seen).await;
        let args = [
            "item",
            "set",
            "/sites/finance",
            "Invoices",
            "7",
            "--field",
            "Title=new",
        ];
        Case::new(harness, &args, "PATCH", &target).looks(seen)
    }

    pub async fn delete(answer: Written, appeared: bool) -> Case {
        let harness = ready().await;
        let read = format!("{}/items(7)", list());
        let target = format!("{read}/recycle()");
        harness
            .on_change("POST", TENANT, &target, None, answer.clone())
            .await;
        let after = if appeared {
            sharepoint_error(404, "-2130575338, System.ArgumentException")
        } else {
            row("INV", TAG)
        };
        let seen = answer.log.clone();
        then(&harness, TENANT, &read, (row("INV", TAG), after), &seen).await;
        let args = ["item", "delete", "/sites/finance", "Invoices", "7"];
        Case::new(harness, &args, "POST", &target).looks(seen)
    }
}

/// As `tests/links.rs` sets its commands up.
mod links {
    use super::*;
    use ms_spo_cli::model::access::Assignment;
    use ms_spo_cli::token::Access;

    const FILE: &str = "/sites/finance/Docs/a.pdf";
    const ITEM: &str = "/v1.0/drives/D1/items/F1";
    const TAG: &str = "\"{00000000-0000-4000-8000-0000000000AA},3\"";
    pub const LINK: &str = "https://contoso.sharepoint.com/:b:/s/finance/canaryShareId0001";
    const AT: &str = "/sites/finance/_api/web/GetFileByServerRelativePath(decodedUrl=\
                      '%2Fsites%2Ffinance%2FDocs%2Fa.pdf')/ListItemAllFields";

    fn link(kind: &str, scope: &str) -> Value {
        json!({"id": "L1", "roles": ["read"],
               "link": {"type": kind, "scope": scope, "webUrl": LINK}})
    }

    /// The file has permissions of its own.
    pub async fn owns(harness: &Harness) {
        let own = json!({"Id": 1, "HasUniqueRoleAssignments": true});
        let standing = format!("{AT}?$select=HasUniqueRoleAssignments");
        harness.json(TENANT, &standing, own).await;
    }

    pub async fn ready() -> Harness {
        let harness = Harness::signed_in(Access::Write).await;
        let mut item = new_folder("F1", "a.pdf");
        item["folder"] = Value::Null;
        item["file"] = json!({});
        item["eTag"] = TAG.into();
        let share = ms_spo_cli::path::share_id(&format!("https://{TENANT}{FILE}"));
        let there = format!("/v1.0/shares/{share}/driveItem?{ITEM_QUERY}");
        harness.json(GRAPH, &there, item).await;
        // For whose the links are.
        let web =
            "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com\
                   %2Fsites%2Ffinance%2FDocs%2Fa.pdf%27";
        let site = json!({"value": format!("https://{TENANT}/sites/finance")});
        harness.json(TENANT, web, site).await;
        harness
    }

    /// Without a clear answer nobody knows the id of the link. The command
    /// looks at the list of links, which does not say who made one.
    pub async fn create(answer: Written, appeared: bool) -> Case {
        let harness = ready().await;
        let links = format!("{ITEM}/permissions");
        let made = link("view", "organization");
        let after = if appeared { vec![made] } else { vec![] };
        let seen = answer.log.clone();
        then(&harness, GRAPH, &links, (all(&[]), all(&after)), &seen).await;
        let body =
            json!({"type": "view", "scope": "organization", "retainInheritedPermissions": true});
        let target = format!("{ITEM}/createLink");
        harness.on_write(GRAPH, &target, &body, answer).await;
        let args = ["link", "create", FILE, "--scope", "organization"];
        Case::new(harness, &args, "POST", &target).looks(seen)
    }

    pub async fn revoke(answer: Written, appeared: bool) -> Case {
        revocable(answer, appeared, true).await
    }

    pub fn who_has_access() -> String {
        let select = Assignment::SELECT.replace('/', "%2F");
        format!("{AT}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings")
    }

    /// A link that can be revoked. Without `who`, nothing is mounted for who
    /// else has access to the file.
    pub async fn revocable(answer: Written, appeared: bool, who: bool) -> Case {
        let harness = ready().await;
        owns(&harness).await;
        let mut there = link("view", "users");
        there["grantedToIdentitiesV2"] = json!([{"user": {"email": "sam@contoso.example"}}]);
        let one = format!("{ITEM}/permissions/L1");
        let after = if appeared {
            graph_error(404, "itemNotFound")
        } else {
            ok(there.clone())
        };
        let seen = answer.log.clone();
        then(&harness, GRAPH, &one, (ok(there), after), &seen).await;
        harness.on_change("DELETE", GRAPH, &one, None, answer).await;
        let args = ["link", "revoke", FILE, "--id", "L1"];
        if !who {
            return Case::new(harness, &args, "DELETE", &one).looks(seen);
        }
        // Who else has access there: nobody, and Alex administers the site.
        harness.on(TENANT, &who_has_access(), all(&[])).await;
        let admins = "/sites/finance/_api/web/siteusers?$select=Id,Title,Email,LoginName,\
                      PrincipalType,IsSiteAdmin&$filter=IsSiteAdmin%20eq%20true";
        let alex = json!({"Id": 1, "Title": "Alex Wilber", "Email": ALEX, "PrincipalType": 1,
                          "LoginName": format!("i:0#.f|membership|{ALEX}"), "IsSiteAdmin": true});
        harness.on(TENANT, admins, all(&[alex])).await;
        Case::new(harness, &args, "DELETE", &one).looks(seen)
    }
}

/// As `tests/links.rs` sets `link revoke-listed` up, for a report of one
/// link.
mod listed {
    use super::*;

    const FILE: &str = "/sites/finance/Docs/a.pdf";
    const ONE: &str = "/v1.0/drives/D1/items/F1/permissions/L1";

    /// The file with a link for anyone, and the report that lists it.
    async fn ready(after: ResponseTemplate, seen: &Log) -> (Harness, String) {
        let harness = links::ready().await;
        links::owns(&harness).await;
        let there = json!({"id": "L1", "roles": ["read"], "link":
                           {"type": "view", "scope": "anonymous", "webUrl": links::LINK}});
        then(&harness, GRAPH, ONE, (ok(there), after), seen).await;
        let access = json!([{"path": FILE, "linkId": "L1", "via": "link"}]);
        let report = json!({"results": {"access": access}, "outcome": {"complete": true}});
        let path = harness.file("links.json");
        std::fs::write(&path, report.to_string()).unwrap();
        (harness, path.to_str().unwrap().to_owned())
    }

    /// The plan and the run are on one harness, because the digest of the
    /// plan is for the report at its place on this computer.
    pub async fn revoke(answer: Written, appeared: bool) -> Case {
        let after = if appeared {
            graph_error(404, "itemNotFound")
        } else {
            ok(json!({"id": "L1", "roles": ["read"], "link":
                      {"type": "view", "scope": "anonymous", "webUrl": links::LINK}}))
        };
        let seen = answer.log.clone();
        let (harness, file) = ready(after, &seen).await;
        let args = ["link", "revoke-listed", file.as_str()];
        let known = digest(&harness, &args).await;
        harness.on_change("DELETE", GRAPH, ONE, None, answer).await;
        let args = [&args[..], &["--expect-digest", known.as_str()]].concat();
        Case::new(harness, &args, "DELETE", ONE).looks(seen)
    }
}

/// As `tests/groups.rs` sets its commands up.
mod groups {
    use super::*;
    use ms_spo_cli::model::access::Assignment;
    use ms_spo_cli::model::group::{Group, Member};
    use ms_spo_cli::token::Access;

    const BASE: &str = "/sites/finance/_api/web";
    const SAM: &str = "i:0#.f|membership|sam@contoso.example";

    fn person(id: u32, login: &str, email: &str) -> Value {
        json!({"Id": id, "Title": "Somebody", "LoginName": login, "Email": email,
               "PrincipalType": 1, "IsSiteAdmin": false})
    }

    fn sam() -> Value {
        person(11, SAM, "sam@contoso.example")
    }

    fn alex() -> Value {
        person(12, &format!("i:0#.f|membership|{ALEX}"), ALEX)
    }

    /// The group, what it may do, and who is in it before and afterwards.
    async fn ready(before: &[Value], after: &[Value], seen: &Log) -> Harness {
        let harness = Harness::signed_in(Access::Write).await;
        let group = json!({"Id": 5, "Title": "Visitors"});
        for by in ["sitegroups/getbyname('Visitors')", "sitegroups(5)"] {
            let target = format!("{BASE}/{by}?$select={}", Group::SELECT);
            harness.json(TENANT, &target, group.clone()).await;
        }
        let select = Assignment::SELECT.replace('/', "%2F");
        let rights = format!(
            "{BASE}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings"
        );
        let given = json!({
            "PrincipalId": 5,
            "Member": {"Id": 5, "Title": "Visitors", "LoginName": "Visitors", "PrincipalType": 8},
            "RoleDefinitionBindings": [{"Id": 1, "Name": "Read", "RoleTypeKind": 2}]});
        harness.on(TENANT, &rights, all(&[given])).await;
        let users = format!("{BASE}/sitegroups(5)/users?$select={}", Member::SELECT);
        then(&harness, TENANT, &users, (all(before), all(after)), seen).await;
        harness
    }

    fn args(verb: &'static str) -> [&'static str; 6] {
        let who = "sam@contoso.example";
        ["group", "member", verb, "/sites/finance", "Visitors", who]
    }

    pub async fn add(answer: Written, appeared: bool) -> Case {
        let (without, with) = ([alex()], [alex(), sam()]);
        let after = if appeared { &with[..] } else { &without[..] };
        let seen = answer.log.clone();
        let harness = ready(&without, after, &seen).await;
        // Whose address it is: the site knows who signs in with it.
        let who = SAM
            .replace('#', "%23")
            .replace(':', "%3A")
            .replace('|', "%7C")
            .replace('@', "%40");
        let people = format!(
            "{BASE}/siteusers?$select={}&$filter=LoginName%20eq%20%27{who}%27",
            Member::SELECT
        );
        harness.on(TENANT, &people, all(&[sam()])).await;
        let target = format!("{BASE}/sitegroups(5)/users");
        let body = json!({ "LoginName": SAM });
        harness.on_write(TENANT, &target, &body, answer).await;
        Case::new(harness, &args("add"), "POST", &target).looks(seen)
    }

    pub async fn remove(answer: Written, appeared: bool) -> Case {
        let (without, with) = ([alex()], [alex(), sam()]);
        let after = if appeared { &without[..] } else { &with[..] };
        let seen = answer.log.clone();
        let harness = ready(&with, after, &seen).await;
        // Whoever is no longer listed is asked for alone, after the write.
        let one = format!(
            "{BASE}/sitegroups(5)/users/getbyid(11)?$select={}",
            Member::SELECT
        );
        let gone = sharepoint_error(
            404,
            "-1, Microsoft.SharePoint.Client.ResourceNotFoundException",
        );
        then_alone(&harness, TENANT, &one, (ok(sam()), gone), &seen).await;
        let target = format!("{BASE}/sitegroups(5)/users/removebyid(11)");
        harness
            .on_change("POST", TENANT, &target, None, answer)
            .await;
        Case::new(harness, &args("remove"), "POST", &target)
            .looks(seen)
            .asks()
    }
}

/// As `tests/access.rs` sets its commands up.
mod access {
    use super::*;
    use ms_spo_cli::model::access::{Assignment, Role};
    use ms_spo_cli::model::group::Member;
    use ms_spo_cli::token::Access;

    const API: &str = "/sites/finance/_api/web";
    const FILE: &str = "/sites/finance/Docs/f.txt";
    const LIBRARY: &str = "/sites/finance/Docs";
    const SAM: &str = "i:0#.f|membership|sam@contoso.example";
    const READ: (&str, u32, u32) = ("Read", 2, 2);
    const EDIT: (&str, u32, u32) = ("Edit", 6, 6);

    fn quoted(path: &str) -> String {
        format!("'{}'", path.replace('/', "%2F"))
    }

    fn file() -> String {
        let at = quoted(FILE);
        format!("{API}/GetFileByServerRelativePath(decodedUrl={at})/ListItemAllFields")
    }

    fn library() -> String {
        format!("{API}/GetList({})", quoted(LIBRARY))
    }

    /// One principal with these roles: name, id, kind.
    fn given(id: u32, login: &str, kind: u32, roles: &[(&str, u32, u32)]) -> Value {
        let roles: Vec<Value> = roles
            .iter()
            .map(|(name, id, kind)| json!({"Id": id, "Name": name, "RoleTypeKind": kind}))
            .collect();
        json!({"PrincipalId": id,
               "Member": {"Id": id, "Title": login, "LoginName": login, "PrincipalType": kind},
               "RoleDefinitionBindings": roles})
    }

    fn owners() -> Value {
        given(5, "Finance Owners", 8, &[("Full Control", 5, 5)])
    }

    fn sam(roles: &[(&str, u32, u32)]) -> Value {
        given(11, SAM, 1, roles)
    }

    fn own(own: bool) -> ResponseTemplate {
        let id = "00000000-0000-4000-8000-000000000007";
        ok(json!({"Id": id, "GUID": id, "HasUniqueRoleAssignments": own}))
    }

    /// The web that holds `path`, and what kind of thing is there.
    async fn found(harness: &Harness, path: &str, at: &str) {
        let address = format!("https://{TENANT}{path}")
            .replace(':', "%3A")
            .replace('/', "%2F");
        let target = format!("/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27{address}%27");
        let web = json!({"value": format!("https://{TENANT}/sites/finance")});
        harness.json(TENANT, &target, web).await;
        let mask = json!({"EffectiveBasePermissions": {"High": "432", "Low": "1011030767"}});
        let target = format!("{at}/EffectiveBasePermissions");
        harness.json(TENANT, &target, mask).await;
    }

    /// The state of `at` before the write, and another after it.
    async fn states(
        harness: &Harness,
        at: &str,
        before: (bool, &[Value]),
        after: (bool, &[Value]),
        seen: &Log,
    ) {
        let id = if at.ends_with("AllFields") {
            "GUID"
        } else {
            "Id"
        };
        let standing = format!("{at}?$select={id},HasUniqueRoleAssignments");
        let standings = (own(before.0), own(after.0));
        then_quietly(harness, TENANT, &standing, standings, seen).await;
        let select = Assignment::SELECT.replace('/', "%2F");
        let target =
            format!("{at}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings");
        let answers = (all(before.1), all(after.1));
        then(harness, TENANT, &target, answers, seen).await;
    }

    /// The file, the roles of the site, Sam, and who else has access: nobody
    /// is in the owners' group, and Alex administers the site.
    async fn ready() -> Harness {
        let harness = Harness::signed_in(Access::Write).await;
        found(&harness, FILE, &file()).await;
        let role = |id: u32, name: &str, low: &str| {
            json!({"Id": id, "Name": name, "RoleTypeKind": id,
                   "BasePermissions": {"High": "176", "Low": low}})
        };
        let roles = [
            role(2, "Read", "1"),
            role(6, "Edit", "2"),
            role(1, "Limited Access", "0"),
        ];
        let target = format!("{API}/roledefinitions?$select={}", Role::SELECT);
        harness.on(TENANT, &target, all(&roles)).await;
        let who = SAM
            .replace('#', "%23")
            .replace(':', "%3A")
            .replace('|', "%7C")
            .replace('@', "%40");
        let people = format!(
            "{API}/siteusers?$select={}&$filter=LoginName%20eq%20%27{who}%27",
            Member::SELECT
        );
        let known = json!({"Id": 11, "Title": "Sam Rivera", "LoginName": SAM, "PrincipalType": 1});
        harness.on(TENANT, &people, all(&[known])).await;
        let users: Vec<String> = Member::SELECT
            .split(',')
            .map(|name| format!("Users%2F{name}"))
            .collect();
        let members = format!(
            "{API}/sitegroups?$select=Id,{}&$expand=Users&$filter=Id%20eq%205",
            users.join(",")
        );
        let nobody = json!({"Id": 5, "Users": []});
        harness.on(TENANT, &members, all(&[nobody])).await;
        let admins = format!(
            "{API}/siteusers?$select={}&$filter=IsSiteAdmin%20eq%20true",
            Member::SELECT
        );
        let alex = json!({"Id": 1, "Title": "Alex Wilber", "PrincipalType": 1, "IsSiteAdmin": true,
                          "LoginName": format!("i:0#.f|membership|{ALEX}")});
        harness.on(TENANT, &admins, all(&[alex])).await;
        harness
    }

    async fn change(
        harness: Harness,
        verb: &'static str,
        rest: &[&'static str],
        request: &str,
        answer: Written,
        seen: Log,
    ) -> Case {
        let target = format!("{}{request}", file());
        harness
            .on_change("POST", TENANT, &target, None, answer)
            .await;
        let args = [&["access", verb, FILE], rest].concat();
        Case::new(harness, &args, "POST", &target).looks(seen)
    }

    const TO_SAM: &[&str] = &["--person", "sam@contoso.example", "--role", "read"];

    pub async fn grant(answer: Written, appeared: bool) -> Case {
        let (without, with) = ([owners()], [owners(), sam(&[READ])]);
        let after = if appeared { &with[..] } else { &without[..] };
        let harness = ready().await;
        let seen = answer.log.clone();
        states(&harness, &file(), (true, &without), (true, after), &seen).await;
        let request = "/roleassignments/addroleassignment(principalid=11,roledefid=2)";
        change(harness, "grant", TO_SAM, request, answer, seen).await
    }

    pub async fn revoke(answer: Written, appeared: bool) -> Case {
        let (without, with) = ([owners()], [owners(), sam(&[READ])]);
        let after = if appeared { &without[..] } else { &with[..] };
        let harness = ready().await;
        let seen = answer.log.clone();
        states(&harness, &file(), (true, &with), (true, after), &seen).await;
        // What Sam was given is asked for alone, after the write, once the
        // list no longer has the role.
        let select = Assignment::SELECT.replace('/', "%2F");
        let one = format!(
            "{}/RoleAssignments/getbyprincipalid(11)?$select={select}\
             &$expand=Member,RoleDefinitionBindings",
            file()
        );
        let gone = sharepoint_error(404, "-1, System.ArgumentException");
        then_alone(&harness, TENANT, &one, (ok(sam(&[READ])), gone), &seen).await;
        let request = "/roleassignments/removeroleassignment(principalid=11,roledefid=2)";
        let case = change(harness, "revoke", TO_SAM, request, answer, seen).await;
        case.asks()
    }

    pub async fn break_inheritance(answer: Written, appeared: bool) -> Case {
        let one = [owners()];
        let harness = ready().await;
        let seen = answer.log.clone();
        states(&harness, &file(), (false, &one), (appeared, &one), &seen).await;
        let request = "/breakroleinheritance(copyroleassignments=true,clearsubscopes=false)";
        change(harness, "break-inheritance", &[], request, answer, seen).await
    }

    pub async fn restore_inheritance(answer: Written, appeared: bool) -> Case {
        let mine = [owners(), sam(&[READ, EDIT])];
        let holder = [owners(), sam(&[READ]), given(9, "Visitors", 8, &[READ])];
        let harness = ready().await;
        // The library that holds the file: neither a file nor a folder.
        found(&harness, LIBRARY, &library()).await;
        let at = quoted(LIBRARY);
        for route in [
            "GetFileByServerRelativePath",
            "GetFolderByServerRelativePath",
        ] {
            let target = format!(
                "{API}/{route}(decodedUrl={at})/ListItemAllFields/EffectiveBasePermissions"
            );
            harness
                .on(TENANT, &target, sharepoint_error(404, "-1, X"))
                .await;
        }
        let after = if appeared {
            (false, &holder[..])
        } else {
            (true, &mine[..])
        };
        let seen = answer.log.clone();
        states(&harness, &file(), (true, &mine), after, &seen).await;
        let above = (true, &holder[..]);
        states(&harness, &library(), above, above, &Log::default()).await;
        // Who is in the group that gains a role: nobody who stands for everybody.
        let users = format!("{API}/sitegroups(9)/users?$select={}", Member::SELECT);
        harness.json(TENANT, &users, json!({"value": []})).await;
        let request = "/resetroleinheritance()";
        change(harness, "restore-inheritance", &[], request, answer, seen).await
    }
}

/// As `tests/tenant_writes.rs` sets its commands up.
mod admin {
    use super::*;
    use ms_spo_cli::token::Access;

    const SITE: &str = "/sites/finance";
    const ID: &str = "00000000-0000-4000-8000-000000000021";
    const APP: &str = "00000000-0000-4000-8000-000000000022";
    const NO_ID: &str = "00000000-0000-0000-0000-000000000000";
    const SAM: &str = "i:0#.f|membership|sam@contoso.example";
    const XML: &str = "/_vti_bin/client.svc/ProcessQuery";
    const SETTINGS: &str = "/v1.0/admin/sharepoint/settings";
    const GRANTS: &str = "/v1.0/sites/S1/permissions";

    fn address() -> String {
        format!("https://{TENANT}{SITE}")
    }

    fn alex() -> String {
        format!("i:0#.f|membership|{ALEX}")
    }

    fn site(lock: &str) -> ResponseTemplate {
        ok(json!({
            "SiteId": ID, "Url": address(), "Lcid": "1033", "Title": "Finance",
            "Template": "STS#3", "Status": "Active", "LockState": lock, "SharingCapability": 1,
            "StorageMaximumLevel": "1024", "StorageWarningLevel": "900", "StorageUsage": "12",
            "GroupId": NO_ID, "HubSiteId": NO_ID, "IsHubSite": false, "IsTeamsConnected": false,
            "IsTeamsChannelConnected": false, "OwnerLoginName": alex(),
            "LastContentModifiedDate": "2026-01-01T00:00:00Z",
        }))
    }

    /// What the administration keeps about the site: `before` until the
    /// write that `seen` notes.
    async fn sites(harness: &Harness, answers: (ResponseTemplate, ResponseTemplate), seen: &Log) {
        let body = Sent::Json(json!({"url": address(), "includeDetail": true}));
        let target = "/_api/SPO.Tenant/GetSitePropertiesByUrl";
        then_post(harness, target, &body, answers, seen).await;
    }

    /// What everybody on the site can feel needs the digest of its plan,
    /// which another harness with the same site gives.
    pub async fn site_set(answer: Written, appeared: bool) -> Case {
        let args = ["admin", "site", "set", SITE, "--lock", "read-only"];
        let asked = Harness::signed_in(Access::Admin).await;
        let unlocked = || site("Unlock");
        sites(&asked, (unlocked(), unlocked()), &Log::default()).await;
        let known = digest(&asked, &args).await;

        let harness = Harness::signed_in(Access::Admin).await;
        let after = if appeared {
            site("ReadOnly")
        } else {
            unlocked()
        };
        let seen = answer.log.clone();
        sites(&harness, (unlocked(), after), &seen).await;
        let target = format!("/_api/SPO.Tenant/sites('{ID}')");
        let body = json!({"LockState": "ReadOnly"});
        on_other_write(&harness, "PATCH", ADMIN, &target, Sent::Json(body), answer).await;
        let args = [&args[..], &["--expect-digest", known.as_str()]].concat();
        Case::new(harness, &args, "PATCH", &target).looks(seen)
    }

    /// The same for a list of one site.
    pub async fn sites_listed(answer: Written, appeared: bool) -> Case {
        let has = |links: i64| {
            ok(json!({
                "SiteId": ID, "Url": address(), "Title": "Finance", "Status": "Active",
                "SharingCapability": 1, "DisableCompanyWideSharingLinks": links,
            }))
        };
        let harness = Harness::signed_in(Access::Admin).await;
        let after = has(if appeared { 1 } else { 2 });
        let seen = answer.log.clone();
        sites(&harness, (has(2), after), &seen).await;
        let path = harness.file("sites.txt");
        std::fs::write(&path, SITE).unwrap();
        let file = path.to_str().unwrap();
        let args = [
            "admin",
            "site",
            "set-listed",
            file,
            "--company-wide-links",
            "disabled",
        ];
        let known = digest(&harness, &args).await;
        let target = format!("/_api/SPO.Tenant/sites('{ID}')");
        let body = json!({"DisableCompanyWideSharingLinks": 1});
        on_other_write(&harness, "PATCH", ADMIN, &target, Sent::Json(body), answer).await;
        let args = [&args[..], &["--expect-digest", known.as_str()]].concat();
        Case::new(harness, &args, "PATCH", &target).looks(seen)
    }

    /// The same for the settings for sharing links, all four in one request.
    pub async fn site_links(answer: Written, appeared: bool) -> Case {
        let args = [
            "admin",
            "site",
            "set",
            SITE,
            "--default-link-type",
            "people",
            "--default-link-permission",
            "view",
            "--default-link-existing-access",
            "on",
            "--company-wide-links",
            "disabled",
        ];
        let with = |kind: u8, permission: u8, existing: bool, links: u8| {
            ok(json!({
                "SiteId": ID, "Url": address(), "Title": "Finance", "Template": "STS#3",
                "Status": "Active", "LockState": "Unlock", "SharingCapability": 1,
                "StorageMaximumLevel": "1024", "StorageWarningLevel": "900",
                "DefaultSharingLinkType": kind, "DefaultLinkPermission": permission,
                "DefaultLinkToExistingAccess": existing, "DisableCompanyWideSharingLinks": links,
                "DefaultShareLinkScope": -1, "DefaultShareLinkRole": 0,
            }))
        };
        let before = || with(0, 0, false, 2);
        let asked = Harness::signed_in(Access::Admin).await;
        sites(&asked, (before(), before()), &Log::default()).await;
        let known = digest(&asked, &args).await;

        let harness = Harness::signed_in(Access::Admin).await;
        let after = if appeared {
            with(1, 1, true, 1)
        } else {
            before()
        };
        let seen = answer.log.clone();
        sites(&harness, (before(), after), &seen).await;
        let target = format!("/_api/SPO.Tenant/sites('{ID}')");
        let body = json!({
            "DefaultSharingLinkType": 1, "DefaultLinkPermission": 1,
            "DefaultLinkToExistingAccess": true, "DisableCompanyWideSharingLinks": 1,
        });
        on_other_write(&harness, "PATCH", ADMIN, &target, Sent::Json(body), answer).await;
        let args = [&args[..], &["--expect-digest", known.as_str()]].concat();
        Case::new(harness, &args, "PATCH", &target).looks(seen)
    }

    pub async fn settings_set(answer: Written, appeared: bool) -> Case {
        let args = [
            "admin",
            "settings",
            "set",
            "--setting",
            "isLoopEnabled=false",
        ];
        let settings = |on: bool| ok(json!({"isLoopEnabled": on, "isMacSyncAppEnabled": true}));
        let asked = Harness::signed_in(Access::Admin).await;
        asked.on(GRAPH, SETTINGS, settings(true)).await;
        let known = digest(&asked, &args).await;

        let harness = Harness::signed_in(Access::Admin).await;
        let seen = answer.log.clone();
        let answers = (settings(true), settings(!appeared));
        then(&harness, GRAPH, SETTINGS, answers, &seen).await;
        let body = json!({"isLoopEnabled": false});
        on_other_write(&harness, "PATCH", GRAPH, SETTINGS, Sent::Json(body), answer).await;
        let args = [&args[..], &["--expect-digest", known.as_str()]].concat();
        Case::new(harness, &args, "PATCH", SETTINGS).looks(seen)
    }

    fn admins(logins: &[&str]) -> ResponseTemplate {
        let people: Vec<Value> = logins
            .iter()
            .map(|login| {
                json!({"loginName": login, "name": "Somebody", "email": "",
                       "userPrincipalName": ""})
            })
            .collect();
        all(&people)
    }

    /// The request of the older client protocol, which says with HTTP 200
    /// whether it was done.
    async fn site_admin(
        verb: &'static str,
        before: &[&str],
        after: &[&str],
        answer: Written,
    ) -> Case {
        let harness = Harness::signed_in(Access::Admin).await;
        let unlocked = || site("Unlock");
        sites(&harness, (unlocked(), unlocked()), &Log::default()).await;
        let target = "/_api/SPO.Tenant/GetSiteAdministrators";
        let body = Sent::Json(json!({ "siteId": ID }));
        let seen = answer.log.clone();
        let answers = (admins(before), admins(after));
        then_post(&harness, target, &body, answers, &seen).await;
        // The whole request, so that it does nothing else as well.
        let expected = Sent::Text(set_site_admin_xml(&address(), SAM, verb == "add"));
        on_other_write(&harness, "POST", ADMIN, XML, expected.clone(), answer).await;
        let who = "sam@contoso.example";
        let args = ["admin", "site", "admin", verb, SITE, who];
        Case::new(harness, &args, "POST", XML)
            .with(expected)
            .looks(seen)
    }

    pub async fn site_admin_add(answer: Written, appeared: bool) -> Case {
        let (alex, both) = (alex(), [alex(), SAM.to_owned()]);
        let both: Vec<&str> = both.iter().map(String::as_str).collect();
        let after = if appeared { &both[..] } else { &both[..1] };
        site_admin("add", &[&alex], after, answer).await
    }

    pub async fn site_admin_remove(answer: Written, appeared: bool) -> Case {
        let both = [alex(), SAM.to_owned()];
        let both: Vec<&str> = both.iter().map(String::as_str).collect();
        let after = if appeared { &both[..1] } else { &both[..] };
        let seen = answer.log.clone();
        let case = site_admin("remove", &both, after, answer).await;
        // Once the administration no longer lists Sam, the site is asked
        // about them, after the write.
        let who = SAM
            .replace('#', "%23")
            .replace(':', "%3A")
            .replace('|', "%7C")
            .replace('@', "%40");
        let one = format!(
            "{SITE}/_api/web/siteusers?$select=Id,Title,Email,LoginName,PrincipalType,\
             IsSiteAdmin&$filter=LoginName%20eq%20%27{who}%27"
        );
        let sam = |is: bool| all(&[json!({"Id": 18, "LoginName": SAM, "IsSiteAdmin": is})]);
        then_alone(&case.harness, TENANT, &one, (sam(true), sam(false)), &seen).await;
        case.asks()
    }

    fn no_site() -> ResponseTemplate {
        let code = "-1, Microsoft.Online.SharePoint.Common.SpoNoSiteException";
        sharepoint_error(500, code)
    }

    /// The deleted sites of the tenant, which is asked for in XML.
    async fn deleted_sites(harness: &Harness, ids: &[&str]) {
        let entries: Vec<Value> = ids
            .iter()
            .map(|id| {
                json!({"SiteId": id, "Url": address(), "Status": "Recycled",
                       "DaysRemaining": 92, "DeletionTime": "2026-01-02T00:00:00"})
            })
            .collect();
        let body = Sent::Text(bin_of_sites("0").body().as_str().unwrap().to_owned());
        let page = sites_page(entries, Value::Null);
        harness
            .reads_in_turn("POST", ADMIN, XML, &body, vec![page])
            .await;
    }

    /// The site is made by SharePoint itself, on the tenant's host. Without
    /// a clear answer the administration is asked whether it is there.
    pub async fn site_create(answer: Written, appeared: bool) -> Case {
        let harness = Harness::signed_in(Access::Admin).await;
        let after = if appeared { site("Unlock") } else { no_site() };
        let seen = answer.log.clone();
        sites(&harness, (no_site(), after), &seen).await;
        deleted_sites(&harness, &[]).await;
        let body = json!({"request": {
            "Title": "Finance", "Url": address(), "Lcid": 1033, "ShareByEmailEnabled": false,
            "WebTemplate": "STS#3", "Owner": ALEX}});
        let target = "/_api/SPSiteManager/create";
        harness.on_write(TENANT, target, &body, answer).await;
        let args = [
            "admin",
            "site",
            "create",
            SITE,
            "--title",
            "Finance",
            "--template",
            "team",
        ];
        Case::new(harness, &args, "POST", target).looks(seen)
    }

    pub async fn site_delete(answer: Written, appeared: bool) -> Case {
        let args = ["admin", "site", "delete", SITE];
        let there = || site("Unlock");
        let asked = Harness::signed_in(Access::Admin).await;
        sites(&asked, (there(), there()), &Log::default()).await;
        let known = digest(&asked, &args).await;

        let harness = Harness::signed_in(Access::Admin).await;
        let after = if appeared { no_site() } else { there() };
        let seen = answer.log.clone();
        sites(&harness, (there(), after), &seen).await;
        let in_bin: &[&str] = if appeared { &[ID] } else { &[] };
        deleted_sites(&harness, in_bin).await;
        let target = "/_api/SPO.Tenant/RemoveSite";
        let body = Sent::Json(json!({"siteUrl": address()}));
        on_other_write(&harness, "POST", ADMIN, target, body, answer).await;
        let args = [&args[..], &["--expect-digest", known.as_str()]].concat();
        Case::new(harness, &args, "POST", target).looks(seen)
    }

    pub async fn site_restore(answer: Written, appeared: bool) -> Case {
        let harness = Harness::signed_in(Access::Admin).await;
        let after = if appeared { site("Unlock") } else { no_site() };
        let seen = answer.log.clone();
        sites(&harness, (no_site(), after), &seen).await;
        deleted_sites(&harness, &[ID]).await;
        let target = "/_api/SPO.Tenant/RestoreDeletedSite";
        let body = Sent::Json(json!({"siteUrl": address()}));
        on_other_write(&harness, "POST", ADMIN, target, body, answer).await;
        let args = ["admin", "deleted-site", "restore", SITE];
        Case::new(harness, &args, "POST", target).looks(seen)
    }

    /// Somebody whose account is gone is removed by the entry of the site.
    pub async fn site_admin_gone(answer: Written, appeared: bool) -> Case {
        let harness = Harness::signed_in(Access::Admin).await;
        let unlocked = || site("Unlock");
        sites(&harness, (unlocked(), unlocked()), &Log::default()).await;
        let (alex, sam) = (alex(), SAM);
        let both = [alex.as_str(), sam];
        let after = if appeared { &both[..1] } else { &both[..] };
        let target = "/_api/SPO.Tenant/GetSiteAdministrators";
        let body = Sent::Json(json!({ "siteId": ID }));
        let seen = answer.log.clone();
        let answers = (admins(&both), admins(after));
        then_post(&harness, target, &body, answers, &seen).await;
        let users = format!(
            "{SITE}/_api/web/siteusers?$select=Id,Title,Email,LoginName,PrincipalType,\
             IsSiteAdmin&$filter=IsSiteAdmin%20eq%20true"
        );
        let entry =
            |id: u32, login: &str| json!({"Id": id, "LoginName": login, "IsSiteAdmin": true});
        let known = all(&[entry(6, &alex), entry(18, SAM)]);
        harness.on(TENANT, &users, known).await;
        let change = format!("{SITE}/_api/web/siteusers/getbyid(18)");
        // The entry that was changed is asked for alone, after the write.
        let one = format!("{change}?$select=Id,Title,Email,LoginName,PrincipalType,IsSiteAdmin");
        let now = |is: bool| ok(json!({"Id": 18, "LoginName": SAM, "IsSiteAdmin": is}));
        then_alone(&harness, TENANT, &one, (now(true), now(false)), &seen).await;
        let body = Sent::Json(json!({"IsSiteAdmin": false}));
        on_other_write(&harness, "PATCH", TENANT, &change, body, answer).await;
        let who = "sam@contoso.example";
        let args = ["admin", "site", "admin", "remove", SITE, who, "--gone"];
        Case::new(harness, &args, "PATCH", &change)
            .looks(seen)
            .asks()
    }

    fn grant() -> Value {
        json!({"id": "P1", "roles": ["read"], "grantedToIdentitiesV2":
               [{"application": {"id": APP, "displayName": "Reader"}}]})
    }

    /// The site, and the apps that have a role on it before and afterwards.
    async fn apps(before: &[Value], after: &[Value], seen: &Log) -> Harness {
        let harness = Harness::signed_in(Access::Admin).await;
        let place = format!("/v1.0/sites/{TENANT}:{SITE}");
        let found = json!({"id": "S1", "webUrl": address()});
        harness.json(GRAPH, &place, found).await;
        then(&harness, GRAPH, GRANTS, (all(before), all(after)), seen).await;
        harness
    }

    pub async fn app_grant_add(answer: Written, appeared: bool) -> Case {
        let after = if appeared { vec![grant()] } else { vec![] };
        let seen = answer.log.clone();
        let harness = apps(&[], &after, &seen).await;
        let body = json!({"roles": ["read"], "grantedToIdentities":
                          [{"application": {"id": APP, "displayName": "Reader"}}]});
        harness.on_write(GRAPH, GRANTS, &body, answer).await;
        let args = [
            "admin",
            "app-grant",
            "add",
            SITE,
            "--app",
            APP,
            "--name",
            "Reader",
            "--role",
            "read",
        ];
        Case::new(harness, &args, "POST", GRANTS).looks(seen)
    }

    pub async fn app_grant_remove(answer: Written, appeared: bool) -> Case {
        let after = if appeared { vec![] } else { vec![grant()] };
        let seen = answer.log.clone();
        let harness = apps(&[grant()], &after, &seen).await;
        let target = format!("{GRANTS}/P1");
        // The permission is asked for by its id, after the write, once the
        // list no longer has it.
        let gone = graph_error(404, "itemNotFound");
        then_alone(&harness, GRAPH, &target, (ok(grant()), gone), &seen).await;
        harness
            .on_change("DELETE", GRAPH, &target, None, answer)
            .await;
        let args = ["admin", "app-grant", "remove", SITE, "--app", APP];
        Case::new(harness, &args, "DELETE", &target)
            .looks(seen)
            .asks()
    }
}

/// As `tests/version_reports.rs`, `version_trims.rs` and `version_limits.rs`
/// set their commands up.
mod versions {
    use super::*;
    use ms_spo_cli::routes::{version_report_job, ReadPost};
    use ms_spo_cli::surface::admin::TrimRule;
    use ms_spo_cli::token::Access;

    const SITE: &str = "/sites/finance";
    const XML: &str = "/_vti_bin/client.svc/ProcessQuery";
    const REPORT: &str = "/sites/finance/Shared Documents/versions.csv";
    const ONE: &str = "00000000-0000-4000-8000-0000000000a1";
    const TWO: &str = "00000000-0000-4000-8000-0000000000a2";
    const JOB: &str = "/_api/SPO.Tenant/GetFileVersionBatchDeleteJobProgressForLibrary";

    fn address() -> String {
        format!("https://{TENANT}{SITE}")
    }

    fn function(name: &str) -> String {
        format!("/_api/SPO.Tenant/{name}")
    }

    /// What the report is, as the older client protocol says it.
    fn state(told: &str) -> ResponseTemplate {
        ok(json!([{"ErrorInfo": null}, 3, told]))
    }

    pub async fn report_start(answer: Written, appeared: bool) -> Case {
        let harness = Harness::signed_in(Access::Admin).await;
        let site = address();
        let file = format!("{site}/Shared%20Documents/versions.csv");
        let none = || state(r#"{"status":"no_report_found"}"#);
        let after = if appeared {
            state(r#"{"status":"in_progress"}"#)
        } else {
            none()
        };
        let asking = ReadPost::VersionReport {
            site: site.clone(),
            file: file.clone(),
        };
        let asking = Sent::Text(asking.body().as_str().unwrap().to_owned());
        let seen = answer.log.clone();
        then_post(&harness, XML, &asking, (none(), after), &seen).await;
        let job = version_report_job(&site, &file).unwrap();
        let job = Sent::Text(job.as_str().unwrap().to_owned());
        on_other_write(&harness, "POST", ADMIN, XML, job.clone(), answer).await;
        let args = ["admin", "version-report", "start", REPORT];
        Case::new(harness, &args, "POST", XML).with(job).looks(seen)
    }

    async fn site(harness: &Harness) {
        let site = json!({
            "SiteId": "00000000-0000-4000-8000-000000000021", "Url": address(),
            "Title": "Finance", "Status": "Active", "LockState": "Unlock",
            "VersionCount": "13", "VersionSize": "5000",
        });
        let body = json!({"url": address(), "includeDetail": true});
        let target = function("GetSitePropertiesByUrl");
        harness.on_read_post(ADMIN, &target, &body, ok(site)).await;
    }

    fn scope() -> Value {
        json!({"siteUrl": address(), "listParams": {"Title": "Documents"}})
    }

    fn folder() -> String {
        format!("{}/Shared Documents", address())
    }

    /// What SharePoint says about the deletion in a library.
    fn job(id: &str, status: &str) -> ResponseTemplate {
        ok(json!({
            "BatchDeleteMode": 1, "CompleteTimeInUTC": "0001-01-01T00:00:00",
            "DeleteOlderThan": "0001-01-01T00:00:00", "ErrorMessage": "", "FilesProcessed": 7,
            "MajorVersionLimit": 3, "MajorWithMinorVersionsLimit": 0,
            "RequestTimeInUTC": "2026-01-02T03:04:05", "Status": status,
            "StorageReleasedInBytes": "12000", "VersionsDeleted": 6, "VersionsFailed": 0,
            "WorkItemId": id, "Url": folder(),
        }))
    }

    fn no_job() -> ResponseTemplate {
        let none = "00000000-0000-0000-0000-000000000000";
        ok(json!({"Status": "NoRequestFound", "WorkItemId": none, "Url": folder()}))
    }

    pub async fn trim_start(answer: Written, appeared: bool) -> Case {
        let args = [
            "admin",
            "version-trim",
            "start",
            SITE,
            "--library",
            "Documents",
            "--keep",
            "3",
        ];
        let old = || job(ONE, "CompleteSuccess");
        let asking = Sent::Json(scope());
        let asked = Harness::signed_in(Access::Admin).await;
        site(&asked).await;
        asked.on_read_post(ADMIN, JOB, &scope(), old()).await;
        let known = digest(&asked, &args).await;

        let harness = Harness::signed_in(Access::Admin).await;
        site(&harness).await;
        let after = if appeared { job(TWO, "New") } else { old() };
        let seen = answer.log.clone();
        then_post(&harness, JOB, &asking, (old(), after), &seen).await;
        let body = TrimRule::Keep(3).request(&address(), Some("Documents"));
        let target = function("NewFileVersionBatchDeleteJobForLibrary");
        harness.on_write(ADMIN, &target, &body, answer).await;
        let args = [&args[..], &["--expect-digest", known.as_str()]].concat();
        Case::new(harness, &args, "POST", &target).looks(seen)
    }

    pub async fn trim_cancel(answer: Written, appeared: bool) -> Case {
        let harness = Harness::signed_in(Access::Admin).await;
        let running = || job(ONE, "New");
        let after = if appeared { no_job() } else { running() };
        let seen = answer.log.clone();
        let asking = Sent::Json(scope());
        then_post(&harness, JOB, &asking, (running(), after), &seen).await;
        let target = function("RemoveFileVersionBatchDeleteJobForLibrary");
        harness.on_write(ADMIN, &target, &scope(), answer).await;
        let args = [
            "admin",
            "version-trim",
            "cancel",
            SITE,
            "--library",
            "Documents",
        ];
        Case::new(harness, &args, "POST", &target).looks(seen)
    }

    fn limits(keep: u16, days: u16) -> ResponseTemplate {
        ok(json!({
            "EnableAutoExpirationVersionTrim": false, "ExpireVersionsAfterDays": days,
            "MajorVersionLimit": keep, "MajorWithMinorVersionsLimit": 7,
            "MinorVersionsEnabled": true, "VersioningEnabled": true,
        }))
    }

    pub async fn limit_set(answer: Written, appeared: bool) -> Case {
        let args = [
            "admin",
            "version-limit",
            "set",
            SITE,
            "--library",
            "Documents",
            "--keep",
            "100",
            "--expire-after-days",
            "60",
        ];
        let old = || limits(500, 0);
        let policy = function("GetFileVersionPolicyForLibrary");
        let asked = Harness::signed_in(Access::Admin).await;
        site(&asked).await;
        asked.on_read_post(ADMIN, &policy, &scope(), old()).await;
        asked.on_read_post(ADMIN, JOB, &scope(), no_job()).await;
        let known = digest(&asked, &args).await;

        let harness = Harness::signed_in(Access::Admin).await;
        site(&harness).await;
        harness.on_read_post(ADMIN, JOB, &scope(), no_job()).await;
        let after = if appeared { limits(100, 60) } else { old() };
        let seen = answer.log.clone();
        let asking = Sent::Json(scope());
        then_post(&harness, &policy, &asking, (old(), after), &seen).await;
        let mut body = scope();
        body["versionPolicyParams"] = json!({
            "EnableAutoExpirationVersionTrim": false, "MajorVersionLimit": 100,
            "ExpireVersionsAfterDays": 60, "MajorWithMinorVersionsLimit": 7,
        });
        let target = function("SetFileVersionPolicyForLibrary");
        harness.on_write(ADMIN, &target, &body, answer).await;
        let args = [&args[..], &["--expect-digest", known.as_str()]].concat();
        Case::new(harness, &args, "POST", &target).looks(seen)
    }
}

type Setup = fn(Written, bool) -> Pin<Box<dyn Future<Output = Case>>>;

macro_rules! setup {
    ($function:path) => {
        |answer, appeared| Box::pin($function(answer, appeared))
    };
}

/// Each command, the host of its write, and what sets it up with an answer
/// to that write and with or without the change in what is read afterwards.
const COMMANDS: &[(&str, &str, Setup)] = &[
    ("file rename", GRAPH, setup!(files::rename)),
    ("file move", GRAPH, setup!(files::move_)),
    ("file copy", GRAPH, setup!(files::copy)),
    ("file delete", GRAPH, setup!(files::delete_file)),
    ("folder delete", GRAPH, setup!(files::delete_folder)),
    ("recycle-bin restore", TENANT, setup!(files::restore)),
    ("recycle-bin empty", TENANT, setup!(bin::empty)),
    ("item create", TENANT, setup!(rows::create)),
    ("item set", TENANT, setup!(rows::set)),
    ("item delete", TENANT, setup!(rows::delete)),
    ("link create", GRAPH, setup!(links::create)),
    ("link revoke", GRAPH, setup!(links::revoke)),
    ("link revoke-listed", GRAPH, setup!(listed::revoke)),
    ("group member add", TENANT, setup!(groups::add)),
    ("group member remove", TENANT, setup!(groups::remove)),
    ("access grant", TENANT, setup!(access::grant)),
    ("access revoke", TENANT, setup!(access::revoke)),
    (
        "access break-inheritance",
        TENANT,
        setup!(access::break_inheritance),
    ),
    (
        "access restore-inheritance",
        TENANT,
        setup!(access::restore_inheritance),
    ),
    ("admin site set", ADMIN, setup!(admin::site_set)),
    (
        "admin site set (sharing links)",
        ADMIN,
        setup!(admin::site_links),
    ),
    ("admin site set-listed", ADMIN, setup!(admin::sites_listed)),
    ("admin site create", TENANT, setup!(admin::site_create)),
    ("admin site delete", ADMIN, setup!(admin::site_delete)),
    (
        "admin deleted-site restore",
        ADMIN,
        setup!(admin::site_restore),
    ),
    ("admin settings set", GRAPH, setup!(admin::settings_set)),
    ("admin site admin add", ADMIN, setup!(admin::site_admin_add)),
    (
        "admin site admin remove",
        ADMIN,
        setup!(admin::site_admin_remove),
    ),
    (
        "admin site admin remove --gone",
        TENANT,
        setup!(admin::site_admin_gone),
    ),
    ("admin app-grant add", GRAPH, setup!(admin::app_grant_add)),
    (
        "admin app-grant remove",
        GRAPH,
        setup!(admin::app_grant_remove),
    ),
    (
        "admin version-report start",
        ADMIN,
        setup!(versions::report_start),
    ),
    (
        "admin version-trim start",
        ADMIN,
        setup!(versions::trim_start),
    ),
    (
        "admin version-trim cancel",
        ADMIN,
        setup!(versions::trim_cancel),
    ),
    (
        "admin version-limit set",
        ADMIN,
        setup!(versions::limit_set),
    ),
];

/// How long the answer that comes too late takes, and how long a request of
/// that run waits, in seconds.
const LATE: u64 = 30;
const PATIENCE: &str = "2";

/// One answer of R-21: a name, the answer, the exit code that it has to lead
/// to, and for a refusal the code of the error.
type Answer = (&'static str, ResponseTemplate, i32, &'static str);

/// The answers of R-21 as `host` gives them.
fn answers(host: &str) -> Vec<Answer> {
    let graph = host == GRAPH;
    let no = |status: u16, from_graph: &str, sharepoint: &str| {
        if graph {
            graph_error(status, from_graph)
        } else {
            sharepoint_error(status, sharepoint)
        }
    };
    // Graph's own code is shown for what has no name here, and SharePoint's
    // is a number.
    let named = |from_graph: &'static str| if graph { from_graph } else { "ServerError" };
    let denied = "-2147024891, System.UnauthorizedAccessException";
    let page = ResponseTemplate::new(200).set_body_raw("<html>Sign in</html>", "text/html");
    let late = ResponseTemplate::new(204).set_delay(Duration::from_secs(LATE));
    vec![
        // A clear no: nothing changed.
        (
            "400",
            no(400, "invalidRequest", "-1, System.ArgumentException"),
            1,
            named("invalidRequest"),
        ),
        (
            "401",
            no(401, "InvalidAuthenticationToken", denied),
            1,
            "TokenRefused",
        ),
        ("403", no(403, "accessDenied", denied), 1, "AccessDenied"),
        (
            "409",
            no(
                409,
                "nameAlreadyExists",
                "-1, System.InvalidOperationException",
            ),
            1,
            named("AlreadyExists"),
        ),
        // Not a clear answer: it looks, and does not repeat.
        (
            "408",
            no(408, "requestTimeout", "-1, System.TimeoutException"),
            4,
            "",
        ),
        (
            "429",
            no(429, "activityLimitReached", "-1, X").insert_header("Retry-After", "1"),
            4,
            "",
        ),
        (
            "500",
            no(500, "generalException", "-1, System.Exception"),
            4,
            "",
        ),
        ("503", no(503, "serviceNotAvailable", "-1, X"), 4, ""),
        ("a page with 200", page, 4, ""),
        ("late", late, 4, ""),
    ]
}

/// One command against every answer. Returns what was not as it should be.
async fn try_all(name: &str, host: &str, setup: Setup) -> Vec<String> {
    let mut wrong = Vec::new();
    for (answer_name, answer, code, error) in answers(host) {
        // What a refusal leaves behind is not looked at.
        let states: &[bool] = if code == 1 { &[false] } else { &[false, true] };
        for &appeared in states {
            let log = Log::default();
            let answer = Written {
                answer: answer.clone(),
                log: log.clone(),
            };
            let case = setup(answer, appeared).await;
            // A command that has nothing to look at has one case only.
            if appeared && case.looked.is_none() {
                continue;
            }
            let mut args: Vec<&str> = case.args.iter().map(String::as_str).collect();
            args.extend(["--yes", "--json"]);
            if answer_name == "late" {
                args.extend(["--timeout", PATIENCE]);
            }
            let run = case.harness.run(&args).await;
            let all = case.harness.server(host).received_requests().await;
            let (verb, target) = &case.write;
            let all = all.unwrap();
            let sent = all.iter().filter(|request| {
                request.method.as_str() == *verb
                    && support::sent(request) == *target
                    && wiremock::Match::matches(&case.body, request)
            });
            let sent = sent.count();
            // In the order in which the mocks answered: the write, and then
            // the read that shows what is there.
            let looked = case.looked.as_ref().map(Log::looked_afterwards);
            // And the question about the one thing that was removed: after
            // the write and after that read, and only when the thing is no
            // longer listed.
            let asked = log.asked_in_turn();
            let in_turn = if case.asks && appeared && code != 1 {
                asked == Some(true)
            } else {
                asked.is_none()
            };
            let shown: Value = serde_json::from_str(&run.stdout()).unwrap_or_default();
            let results = shown["results"].as_object();
            let said = if code == 1 {
                shown["error"]["code"] == error && results.is_none() && looked != Some(true)
            } else {
                shown["results"]["check"] == "unverified"
                    && results.and_then(|results| results.get("applied")) == Some(&Value::Null)
                    && shown["outcome"]["complete"] == false
                    && looked != Some(false)
            };
            if sent != 1 || run.code() != code || !said || !in_turn {
                wrong.push(format!(
                    "{name}, answer {answer_name}, change {}: sent {sent} times, exit code {} \
                     and not {code}, error code {} and not \"{error}\", looked afterwards: \
                     {looked:?}, asked for the one thing in its turn: {asked:?}\n{}{}",
                    if appeared { "there" } else { "not there" },
                    run.code(),
                    shown["error"]["code"],
                    run.stdout(),
                    run.stderr(),
                ));
            }
        }
    }
    wrong
}

#[tokio::test]
async fn every_write_is_sent_once_and_says_what_its_answer_was() {
    // At once, because each command waits for one answer that comes late.
    let local = tokio::task::LocalSet::new();
    let wrong = local
        .run_until(async {
            let running: Vec<_> = COMMANDS
                .iter()
                .map(|&(name, host, setup)| tokio::task::spawn_local(try_all(name, host, setup)))
                .collect();
            let mut wrong = Vec::new();
            for (one, (name, ..)) in running.into_iter().zip(COMMANDS) {
                match one.await {
                    Ok(found) => wrong.extend(found),
                    Err(error) => wrong.push(format!("{name}: {error}")),
                }
            }
            wrong
        })
        .await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A run in a task of its own, and what the harness said when it failed it.
async fn fails(harness: Harness, args: &'static [&'static str]) -> String {
    let local = tokio::task::LocalSet::new();
    let run = async move {
        harness.run(args).await;
    };
    let ended = local
        .run_until(async { tokio::task::spawn_local(run).await })
        .await;
    let panic = ended.expect_err("the harness lets it pass").into_panic();
    match panic.downcast::<String>() {
        Ok(text) => *text,
        Err(_) => "a failure without words".to_owned(),
    }
}

/// An answer that no log is kept of.
fn plain(answer: ResponseTemplate) -> Written {
    let log = Log::default();
    Written { answer, log }
}

const CREATE_FOLDER: &[&str] = &["folder", "create", NEW_FOLDER, "--yes", "--json"];

async fn folder_to_create(body: &Value) -> Harness {
    let harness = Harness::signed_in(ms_spo_cli::token::Access::Write).await;
    mount_free_name(&harness, "2027").await;
    let made = json_response(201, new_folder("NEW", "2027"));
    harness.on_write(GRAPH, CREATE, body, made).await;
    let there = child_target("2027");
    harness.json(GRAPH, &there, new_folder("NEW", "2027")).await;
    harness
}

/// The harness: a read that nothing is mounted for fails the run, although
/// the command goes on without it and prints nothing about it.
#[tokio::test]
async fn a_read_that_no_test_mounted_fails_the_run_whatever_was_printed() {
    const REVOKE: &[&str] = &[
        "link",
        "revoke",
        "/sites/finance/Docs/a.pdf",
        "--id",
        "L1",
        "--dry-run",
        "--json",
    ];
    let gone = || plain(graph_error(404, "itemNotFound"));
    let unread = "this sign-in could not read who has access there";
    // As it should be.
    let case = links::revocable(gone(), false, true).await;
    let run = case.harness.run(REVOKE).await.expect(0);
    assert!(!run.stdout().contains(unread), "{}", run.stdout());

    // When SharePoint refuses to say who has access there, the command says
    // only that this is not known, and ends with 0.
    let case = links::revocable(gone(), false, false).await;
    let refusal = sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException");
    let who = links::who_has_access();
    case.harness.on(TENANT, &who, refusal).await;
    let run = case.harness.run(REVOKE).await.expect(0);
    assert!(run.stdout().contains(unread), "{}", run.stdout());

    // With nothing mounted for it, it prints the same and the run fails.
    let case = links::revocable(gone(), false, false).await;
    let said = fails(case.harness, REVOKE).await;
    assert!(said.contains("nothing is mounted for GET"), "{said}");
    assert!(said.contains(&who), "{said}");
    assert!(said.contains(unread), "{said}");
    assert!(!said.contains("unexpectedRequest"), "{said}");
}

/// The harness: the second of two writes that are alike fails the run, and
/// so does a write with another body than the one that the test mounted.
#[tokio::test]
async fn a_write_that_no_test_expected_fails_the_run() {
    let harness = folder_to_create(&create_body("2027")).await;
    harness.run(CREATE_FOLDER).await.expect(0);
    // The name is taken now, so nothing more is sent.
    harness.run(CREATE_FOLDER).await.expect(1);
    assert_eq!(harness.written(GRAPH).await, 1);

    // The same request again, as a command that repeats its write would
    // send it.
    let harness = folder_to_create(&create_body("2027")).await;
    harness.run(CREATE_FOLDER).await.expect(0);
    let free = graph_error(404, "itemNotFound");
    harness.first(GRAPH, &child_target("2027"), 1, free).await;
    let said = fails(harness, CREATE_FOLDER).await;
    assert!(said.contains("more often than the test let it"), "{said}");

    let mut other = create_body("2027");
    other["@microsoft.graph.conflictBehavior"] = "replace".into();
    let said = fails(folder_to_create(&other).await, CREATE_FOLDER).await;
    assert!(said.contains("no test expected POST"), "{said}");
}

/// The harness counts a write even if a test mounts an answer of its own
/// that would be given any number of times.
#[tokio::test]
async fn a_write_is_counted_whatever_answers_it() {
    let harness = Harness::signed_in(ms_spo_cli::token::Access::Write).await;
    mount_free_name(&harness, "2027").await;
    let there = child_target("2027");
    harness.json(GRAPH, &there, new_folder("NEW", "2027")).await;
    let body = Sent::Json(create_body("2027"));
    harness.expect_write(GRAPH, "POST", CREATE, body.clone(), 1);
    Mock::given(method("POST"))
        .and(Exactly(CREATE.to_owned()))
        .and(body)
        .respond_with(json_response(201, new_folder("NEW", "2027")))
        .mount(&harness.graph)
        .await;
    harness.run(CREATE_FOLDER).await.expect(0);
    let free = graph_error(404, "itemNotFound");
    harness.first(GRAPH, &there, 1, free).await;
    let said = fails(harness, CREATE_FOLDER).await;
    assert!(said.contains("more often than the test let it"), "{said}");
}

/// What the harness says when it ends and fails the test.
fn at_the_end(harness: Harness) -> String {
    let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(harness)));
    let said = found.expect_err("the end of the harness lets it pass");
    *said.downcast::<String>().unwrap()
}

/// The harness: what is sent after the last run returned is checked when
/// the harness ends. Here another task sends it, as a command would that
/// left a request behind.
#[tokio::test]
async fn a_request_after_the_last_run_is_found_at_the_end() {
    // One that nothing is mounted for.
    let harness = folder_to_create(&create_body("2027")).await;
    harness.run(CREATE_FOLDER).await.expect(0);
    let late = format!("{}/v1.0/late", harness.graph.uri());
    let asks = async move { reqwest::get(late).await.unwrap().status() };
    assert_eq!(tokio::spawn(asks).await.unwrap(), 418);
    let said = at_the_end(harness);
    assert!(
        said.contains("nothing is mounted for GET graph.microsoft.com/v1.0/late"),
        "{said}"
    );

    // The write once more, which a mock of the test's own answers as often
    // as it is asked. Nothing is unmounted, and still it was not allowed.
    let harness = Harness::signed_in(ms_spo_cli::token::Access::Write).await;
    mount_free_name(&harness, "2027").await;
    let there = child_target("2027");
    harness.json(GRAPH, &there, new_folder("NEW", "2027")).await;
    let body = create_body("2027");
    harness.expect_write(GRAPH, "POST", CREATE, Sent::Json(body.clone()), 1);
    Mock::given(method("POST"))
        .and(Exactly(CREATE.to_owned()))
        .and(Sent::Json(body.clone()))
        .respond_with(json_response(201, new_folder("NEW", "2027")))
        .mount(&harness.graph)
        .await;
    harness.run(CREATE_FOLDER).await.expect(0);
    let late = format!("{}{CREATE}", harness.graph.uri());
    let writes = async move {
        let sent = reqwest::Client::new().post(late).json(&body).send();
        sent.await.unwrap().status()
    };
    assert_eq!(tokio::spawn(writes).await.unwrap(), 201);
    let said = at_the_end(harness);
    assert!(said.contains("more often than the test let it"), "{said}");
}
