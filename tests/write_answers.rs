//! R-21 for every command that writes: whatever the answer to its request, the
//! request is sent once, and the command says what the answer was. A plain
//! refusal is an error and exit code 1, because nothing was changed. An answer
//! that is not clear is `unverified` and exit code 4, whatever the read that
//! follows shows, because someone else may have made the same change.
//!
//! `tests/regressions.rs` has the same for `folder create`, with the waits.
//! Each command is set up as its own suite does it: `tests/relocations.rs`,
//! `deletes.rs`, `rows.rs`, `links.rs`, `groups.rs`, `access.rs` and
//! `tenant_writes.rs`. The uploads have `tests/uploads.rs`.
//!
//! The last tests show that the harness itself fails a run that sends what no
//! test expected.

mod support;

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use support::*;
use wiremock::matchers::{body_json, body_string_contains, method};
use wiremock::{Mock, Request, ResponseTemplate};

/// Whether the read that shows the result of a write was answered.
type Seen = Arc<AtomicBool>;

/// One command, ready to run, with an answer mounted for its write.
struct Case {
    harness: Harness,
    args: Vec<String>,
    /// The method and the exact path and query of the write.
    write: (&'static str, String),
    /// Set by the read that shows what is there after the write. `None` for
    /// a command that has nothing to look at without a clear answer.
    looked: Option<Seen>,
}

impl Case {
    fn new(harness: Harness, args: &[&str], verb: &'static str, target: &str) -> Self {
        Self {
            harness,
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            write: (verb, target.to_owned()),
            looked: None,
        }
    }

    fn looks(mut self, seen: Seen) -> Self {
        self.looked = Some(seen);
        self
    }
}

/// Answers `before` to the first `times` reads of `target` and `after` from
/// then on, and notes in `seen` that `after` was given.
async fn then(
    harness: &Harness,
    host: &str,
    target: &str,
    times: u64,
    answers: (ResponseTemplate, ResponseTemplate),
    seen: &Seen,
) {
    let (before, after) = answers;
    if times > 0 {
        harness.first(host, target, times, before).await;
    }
    let seen = seen.clone();
    Mock::given(method("GET"))
        .and(Exactly(target.to_owned()))
        .respond_with(move |_: &Request| {
            seen.store(true, Ordering::SeqCst);
            after.clone()
        })
        .mount(harness.server(host))
        .await;
}

/// The same for a read that is a `POST` with this body.
async fn then_post(
    harness: &Harness,
    target: &str,
    body: &Value,
    times: u64,
    answers: (ResponseTemplate, ResponseTemplate),
    seen: &Seen,
) {
    let (before, after) = answers;
    let entry = (ADMIN.to_owned(), target.to_owned());
    harness.writes.lock().unwrap().push(entry);
    let given = || {
        Mock::given(method("POST"))
            .and(Exactly(target.to_owned()))
            .and(body_json(body))
    };
    if times > 0 {
        given()
            .respond_with(before)
            .up_to_n_times(times)
            .with_priority(1)
            .mount(&harness.admin)
            .await;
    }
    let seen = seen.clone();
    given()
        .respond_with(move |_: &Request| {
            seen.store(true, Ordering::SeqCst);
            after.clone()
        })
        .mount(&harness.admin)
        .await;
}

/// Lets a run send `verb` with this body once. `tests/support` has the same
/// for a `POST`; this is for the `PATCH` that pins no version.
async fn on_plain_patch(
    harness: &Harness,
    host: &str,
    target: &str,
    body: &Value,
    answer: ResponseTemplate,
) {
    let entry = (host.to_owned(), target.to_owned());
    harness.writes.lock().unwrap().push(entry);
    Mock::given(method("PATCH"))
        .and(Exactly(target.to_owned()))
        .and(body_json(body))
        .respond_with(answer)
        .up_to_n_times(1)
        .mount(harness.server(host))
        .await;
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
        answer: ResponseTemplate,
        appeared: bool,
    ) -> Case {
        let harness = ready("D1").await;
        harness
            .on(GRAPH, &child("D1", folder, "b.pdf"), absent())
            .await;
        harness.on_patch(GRAPH, ITEM, TAG, &body, answer).await;
        let now = if appeared {
            file("F1", "b.pdf", folder)
        } else {
            file("F1", "a.pdf", "ROOT")
        };
        let seen = Seen::default();
        then(&harness, GRAPH, &by_id(), 0, (absent(), ok(now)), &seen).await;
        Case::new(harness, args, "PATCH", ITEM).looks(seen)
    }

    pub async fn rename(answer: ResponseTemplate, appeared: bool) -> Case {
        let args = ["file", "rename", "/sites/finance/Docs/a.pdf", "b.pdf"];
        let body = json!({"name": "b.pdf"});
        relocate(&args, "ROOT", body, answer, appeared).await
    }

    pub async fn move_(answer: ResponseTemplate, appeared: bool) -> Case {
        let to = "/sites/finance/Docs/2027/b.pdf";
        let args = ["file", "move", "/sites/finance/Docs/a.pdf", to];
        let body = json!({"name": "b.pdf", "parentReference": {"id": "NEW"}});
        relocate(&args, "NEW", body, answer, appeared).await
    }

    /// The start of a copy to the library `D2`. Without a clear answer there
    /// is no address for its status, and it is looked for in its place.
    pub async fn copy(answer: ResponseTemplate, appeared: bool) -> Case {
        let harness = ready("D2").await;
        let mut made = file("C1", "b.pdf", "NEW");
        made["parentReference"]["driveId"] = "D2".into();
        let found = if appeared { ok(made) } else { absent() };
        let seen = Seen::default();
        let place = child("D2", "NEW", "b.pdf");
        then(&harness, GRAPH, &place, 2, (absent(), found), &seen).await;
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
        answer: ResponseTemplate,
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
            .on_change("DELETE", GRAPH, ITEM, Some(TAG), answer)
            .await;
        let after = if appeared { absent() } else { ok(thing) };
        let seen = Seen::default();
        then(&harness, GRAPH, &by_id(), 0, (absent(), after), &seen).await;
        Case::new(harness, args, "DELETE", ITEM).looks(seen)
    }

    pub async fn delete_file(answer: ResponseTemplate, appeared: bool) -> Case {
        let args = ["file", "delete", "/sites/finance/Docs/a.pdf"];
        delete(&args, "a.pdf", None, answer, appeared).await
    }

    pub async fn delete_folder(answer: ResponseTemplate, appeared: bool) -> Case {
        let args = ["folder", "delete", "/sites/finance/Docs/old"];
        delete(&args, "old", Some(7), answer, appeared).await
    }

    /// An entry of the recycle bin whose old place is free.
    pub async fn restore(answer: ResponseTemplate, appeared: bool) -> Case {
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
        harness.first(TENANT, &in_bin, 2, ok(entry.clone())).await;
        // What a live tenant answered about an entry that was restored.
        let left = sharepoint_error(400, "-2147024809, System.ArgumentException");
        let now = if appeared { left } else { ok(entry) };
        harness.on(TENANT, &in_bin, now).await;
        let old = format!("/v1.0/drives/D1/root:/a.pdf?{ITEM_QUERY}");
        let back = if appeared {
            ok(file("F1", "a.pdf", "ROOT"))
        } else {
            absent()
        };
        let seen = Seen::default();
        then(&harness, GRAPH, &old, 2, (absent(), back), &seen).await;
        let target = format!("{bin}/restore()");
        harness
            .on_change("POST", TENANT, &target, None, answer)
            .await;
        let args = ["recycle-bin", "restore", "/sites/finance", BIN_ID];
        Case::new(harness, &args, "POST", &target).looks(seen)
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
    /// nothing to look at.
    pub async fn create(answer: ResponseTemplate, _appeared: bool) -> Case {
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

    pub async fn set(answer: ResponseTemplate, appeared: bool) -> Case {
        let harness = ready().await;
        let read = format!("{}/items(7)?$select=Id,Title,FileSystemObjectType", list());
        let target = format!("{}/items(7)", list());
        let body = json!({"Title": "new"});
        harness.on_patch(TENANT, &target, TAG, &body, answer).await;
        let after = if appeared {
            row("new", NEWER)
        } else {
            row("old", TAG)
        };
        let seen = Seen::default();
        then(&harness, TENANT, &read, 1, (row("old", TAG), after), &seen).await;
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

    pub async fn delete(answer: ResponseTemplate, appeared: bool) -> Case {
        let harness = ready().await;
        let read = format!("{}/items(7)", list());
        let target = format!("{read}/recycle()");
        harness
            .on_change("POST", TENANT, &target, None, answer)
            .await;
        let after = if appeared {
            sharepoint_error(404, "-2130575338, System.ArgumentException")
        } else {
            row("INV", TAG)
        };
        let seen = Seen::default();
        then(&harness, TENANT, &read, 2, (row("INV", TAG), after), &seen).await;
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
    const LINK: &str = "https://contoso.sharepoint.com/:b:/s/finance/canaryShareId0001";
    const AT: &str = "/sites/finance/_api/web/GetFileByServerRelativePath(decodedUrl=\
                      '%2Fsites%2Ffinance%2FDocs%2Fa.pdf')/ListItemAllFields";

    fn link(kind: &str, scope: &str) -> Value {
        json!({"id": "L1", "roles": ["read"],
               "link": {"type": kind, "scope": scope, "webUrl": LINK}})
    }

    async fn ready() -> Harness {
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

    /// Without a clear answer nobody knows the id of the link, and the list
    /// of links does not say which one a request made.
    pub async fn create(answer: ResponseTemplate, appeared: bool) -> Case {
        let harness = ready().await;
        let links = format!("{ITEM}/permissions");
        let made = link("view", "organization");
        let after = if appeared { vec![made] } else { vec![] };
        harness.first(GRAPH, &links, 2, all(&[])).await;
        harness.on(GRAPH, &links, all(&after)).await;
        let body =
            json!({"type": "view", "scope": "organization", "retainInheritedPermissions": true});
        let target = format!("{ITEM}/createLink");
        harness.on_write(GRAPH, &target, &body, answer).await;
        let args = ["link", "create", FILE, "--scope", "organization"];
        Case::new(harness, &args, "POST", &target)
    }

    pub async fn revoke(answer: ResponseTemplate, appeared: bool) -> Case {
        revocable(answer, appeared, true).await
    }

    pub fn who_has_access() -> String {
        let select = Assignment::SELECT.replace('/', "%2F");
        format!("{AT}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings")
    }

    /// A link that can be revoked. Without `who`, nothing is mounted for who
    /// else has access to the file.
    pub async fn revocable(answer: ResponseTemplate, appeared: bool, who: bool) -> Case {
        let harness = ready().await;
        let own = json!({"Id": 1, "HasUniqueRoleAssignments": true});
        let standing = format!("{AT}?$select=HasUniqueRoleAssignments");
        harness.json(TENANT, &standing, own).await;
        let mut there = link("view", "users");
        there["grantedToIdentitiesV2"] = json!([{"user": {"email": "sam@contoso.example"}}]);
        let one = format!("{ITEM}/permissions/L1");
        let after = if appeared {
            graph_error(404, "itemNotFound")
        } else {
            ok(there.clone())
        };
        let seen = Seen::default();
        then(&harness, GRAPH, &one, 2, (ok(there), after), &seen).await;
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
    async fn ready(before: &[Value], after: &[Value], seen: &Seen) -> Harness {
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
        then(&harness, TENANT, &users, 2, (all(before), all(after)), seen).await;
        harness
    }

    fn args(verb: &'static str) -> [&'static str; 6] {
        let who = "sam@contoso.example";
        ["group", "member", verb, "/sites/finance", "Visitors", who]
    }

    pub async fn add(answer: ResponseTemplate, appeared: bool) -> Case {
        let (without, with) = ([alex()], [alex(), sam()]);
        let after = if appeared { &with[..] } else { &without[..] };
        let seen = Seen::default();
        let harness = ready(&without, after, &seen).await;
        let target = format!("{BASE}/sitegroups(5)/users");
        let body = json!({ "LoginName": SAM });
        harness.on_write(TENANT, &target, &body, answer).await;
        Case::new(harness, &args("add"), "POST", &target).looks(seen)
    }

    pub async fn remove(answer: ResponseTemplate, appeared: bool) -> Case {
        let (without, with) = ([alex()], [alex(), sam()]);
        let after = if appeared { &without[..] } else { &with[..] };
        let seen = Seen::default();
        let harness = ready(&with, after, &seen).await;
        let target = format!("{BASE}/sitegroups(5)/users/removebyid(11)");
        harness
            .on_change("POST", TENANT, &target, None, answer)
            .await;
        Case::new(harness, &args("remove"), "POST", &target).looks(seen)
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

    /// The state of `at` for the first two reads, and then another.
    async fn states(
        harness: &Harness,
        at: &str,
        before: (bool, &[Value]),
        after: (bool, &[Value]),
        seen: &Seen,
    ) {
        let id = if at.ends_with("AllFields") {
            "GUID"
        } else {
            "Id"
        };
        let standing = format!("{at}?$select={id},HasUniqueRoleAssignments");
        harness.first(TENANT, &standing, 2, own(before.0)).await;
        harness.on(TENANT, &standing, own(after.0)).await;
        let select = Assignment::SELECT.replace('/', "%2F");
        let target =
            format!("{at}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings");
        let answers = (all(before.1), all(after.1));
        then(harness, TENANT, &target, 2, answers, seen).await;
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
        answer: ResponseTemplate,
        seen: Seen,
    ) -> Case {
        let target = format!("{}{request}", file());
        harness
            .on_change("POST", TENANT, &target, None, answer)
            .await;
        let args = [&["access", verb, FILE], rest].concat();
        Case::new(harness, &args, "POST", &target).looks(seen)
    }

    const TO_SAM: &[&str] = &["--person", "sam@contoso.example", "--role", "read"];

    pub async fn grant(answer: ResponseTemplate, appeared: bool) -> Case {
        let (without, with) = ([owners()], [owners(), sam(&[READ])]);
        let after = if appeared { &with[..] } else { &without[..] };
        let harness = ready().await;
        let seen = Seen::default();
        states(&harness, &file(), (true, &without), (true, after), &seen).await;
        let request = "/roleassignments/addroleassignment(principalid=11,roledefid=2)";
        change(harness, "grant", TO_SAM, request, answer, seen).await
    }

    pub async fn revoke(answer: ResponseTemplate, appeared: bool) -> Case {
        let (without, with) = ([owners()], [owners(), sam(&[READ])]);
        let after = if appeared { &without[..] } else { &with[..] };
        let harness = ready().await;
        let seen = Seen::default();
        states(&harness, &file(), (true, &with), (true, after), &seen).await;
        let request = "/roleassignments/removeroleassignment(principalid=11,roledefid=2)";
        change(harness, "revoke", TO_SAM, request, answer, seen).await
    }

    pub async fn break_inheritance(answer: ResponseTemplate, appeared: bool) -> Case {
        let one = [owners()];
        let harness = ready().await;
        let seen = Seen::default();
        states(&harness, &file(), (false, &one), (appeared, &one), &seen).await;
        let request = "/breakroleinheritance(copyroleassignments=true,clearsubscopes=false)";
        change(harness, "break-inheritance", &[], request, answer, seen).await
    }

    pub async fn restore_inheritance(answer: ResponseTemplate, appeared: bool) -> Case {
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
        let seen = Seen::default();
        states(&harness, &file(), (true, &mine), after, &seen).await;
        let above = (true, &holder[..]);
        states(&harness, &library(), above, above, &Seen::default()).await;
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

    /// What the administration keeps about the site: `before` for the first
    /// `times` reads.
    async fn sites(
        harness: &Harness,
        times: u64,
        answers: (ResponseTemplate, ResponseTemplate),
        seen: &Seen,
    ) {
        let body = json!({"url": address(), "includeDetail": true});
        let target = "/_api/SPO.Tenant/GetSitePropertiesByUrl";
        then_post(harness, target, &body, times, answers, seen).await;
    }

    /// The digest of the plan, as a dry run shows it.
    async fn digest(harness: &Harness, args: &[&str]) -> String {
        let run = harness
            .run(&[args, &["--dry-run", "--json"]].concat())
            .await;
        let plan = run.expect(0).json()["results"]["plan"].clone();
        plan["digest"].as_str().unwrap().to_owned()
    }

    /// What everybody on the site can feel needs the digest of its plan,
    /// which another harness with the same site gives.
    pub async fn site_set(answer: ResponseTemplate, appeared: bool) -> Case {
        let args = ["admin", "site", "set", SITE, "--lock", "read-only"];
        let asked = Harness::signed_in(Access::Admin).await;
        let unlocked = || site("Unlock");
        sites(&asked, 0, (unlocked(), unlocked()), &Seen::default()).await;
        let known = digest(&asked, &args).await;

        let harness = Harness::signed_in(Access::Admin).await;
        let after = if appeared {
            site("ReadOnly")
        } else {
            unlocked()
        };
        let seen = Seen::default();
        sites(&harness, 2, (unlocked(), after), &seen).await;
        let target = format!("/_api/SPO.Tenant/sites('{ID}')");
        let body = json!({"LockState": "ReadOnly"});
        on_plain_patch(&harness, ADMIN, &target, &body, answer).await;
        let args = [&args[..], &["--expect-digest", known.as_str()]].concat();
        Case::new(harness, &args, "PATCH", &target).looks(seen)
    }

    pub async fn settings_set(answer: ResponseTemplate, appeared: bool) -> Case {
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
        let seen = Seen::default();
        let answers = (settings(true), settings(!appeared));
        then(&harness, GRAPH, SETTINGS, 2, answers, &seen).await;
        let body = json!({"isLoopEnabled": false});
        on_plain_patch(&harness, GRAPH, SETTINGS, &body, answer).await;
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
        answer: ResponseTemplate,
    ) -> Case {
        let harness = Harness::signed_in(Access::Admin).await;
        let unlocked = || site("Unlock");
        sites(&harness, 0, (unlocked(), unlocked()), &Seen::default()).await;
        let target = "/_api/SPO.Tenant/GetSiteAdministrators";
        let body = json!({ "siteId": ID });
        let seen = Seen::default();
        let answers = (admins(before), admins(after));
        then_post(&harness, target, &body, 2, answers, &seen).await;
        let expected = format!(
            "<Parameter Type=\"String\">{}</Parameter><Parameter Type=\"String\">{SAM}</Parameter>\
             <Parameter Type=\"Boolean\">{}</Parameter>",
            address(),
            verb == "add"
        );
        let entry = (ADMIN.to_owned(), XML.to_owned());
        harness.writes.lock().unwrap().push(entry);
        Mock::given(method("POST"))
            .and(Exactly(XML.to_owned()))
            .and(body_string_contains(expected))
            .respond_with(answer)
            .up_to_n_times(1)
            .mount(&harness.admin)
            .await;
        let who = "sam@contoso.example";
        let args = ["admin", "site", "admin", verb, SITE, who];
        Case::new(harness, &args, "POST", XML).looks(seen)
    }

    pub async fn site_admin_add(answer: ResponseTemplate, appeared: bool) -> Case {
        let (alex, both) = (alex(), [alex(), SAM.to_owned()]);
        let both: Vec<&str> = both.iter().map(String::as_str).collect();
        let after = if appeared { &both[..] } else { &both[..1] };
        site_admin("add", &[&alex], after, answer).await
    }

    pub async fn site_admin_remove(answer: ResponseTemplate, appeared: bool) -> Case {
        let both = [alex(), SAM.to_owned()];
        let both: Vec<&str> = both.iter().map(String::as_str).collect();
        let after = if appeared { &both[..1] } else { &both[..] };
        site_admin("remove", &both, after, answer).await
    }

    fn grant() -> Value {
        json!({"id": "P1", "roles": ["read"], "grantedToIdentitiesV2":
               [{"application": {"id": APP, "displayName": "Reader"}}]})
    }

    /// The site, and the apps that have a role on it before and afterwards.
    async fn apps(before: &[Value], after: &[Value], seen: &Seen) -> Harness {
        let harness = Harness::signed_in(Access::Admin).await;
        let place = format!("/v1.0/sites/{TENANT}:{SITE}");
        let found = json!({"id": "S1", "webUrl": address()});
        harness.json(GRAPH, &place, found).await;
        then(&harness, GRAPH, GRANTS, 2, (all(before), all(after)), seen).await;
        harness
    }

    pub async fn app_grant_add(answer: ResponseTemplate, appeared: bool) -> Case {
        let after = if appeared { vec![grant()] } else { vec![] };
        let seen = Seen::default();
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

    pub async fn app_grant_remove(answer: ResponseTemplate, appeared: bool) -> Case {
        let after = if appeared { vec![] } else { vec![grant()] };
        let seen = Seen::default();
        let harness = apps(&[grant()], &after, &seen).await;
        let target = format!("{GRANTS}/P1");
        harness
            .on_change("DELETE", GRAPH, &target, None, answer)
            .await;
        let args = ["admin", "app-grant", "remove", SITE, "--app", APP];
        Case::new(harness, &args, "DELETE", &target).looks(seen)
    }
}

type Setup = fn(ResponseTemplate, bool) -> Pin<Box<dyn Future<Output = Case>>>;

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
    ("item create", TENANT, setup!(rows::create)),
    ("item set", TENANT, setup!(rows::set)),
    ("item delete", TENANT, setup!(rows::delete)),
    ("link create", GRAPH, setup!(links::create)),
    ("link revoke", GRAPH, setup!(links::revoke)),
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
    ("admin settings set", GRAPH, setup!(admin::settings_set)),
    ("admin site admin add", ADMIN, setup!(admin::site_admin_add)),
    (
        "admin site admin remove",
        ADMIN,
        setup!(admin::site_admin_remove),
    ),
    ("admin app-grant add", GRAPH, setup!(admin::app_grant_add)),
    (
        "admin app-grant remove",
        GRAPH,
        setup!(admin::app_grant_remove),
    ),
];

/// How long the answer that comes too late takes, and how long a request of
/// that run waits, in seconds.
const LATE: u64 = 30;
const PATIENCE: &str = "2";

/// The answers of R-21 as `host` gives them: a name, the answer, and the exit
/// code that it has to lead to.
fn answers(host: &str) -> Vec<(&'static str, ResponseTemplate, i32)> {
    let no = |status: u16, graph: &str, sharepoint: &str| {
        if host == GRAPH {
            graph_error(status, graph)
        } else {
            sharepoint_error(status, sharepoint)
        }
    };
    let denied = "-2147024891, System.UnauthorizedAccessException";
    let page = ResponseTemplate::new(200).set_body_raw("<html>Sign in</html>", "text/html");
    let late = ResponseTemplate::new(204).set_delay(Duration::from_secs(LATE));
    vec![
        // A clear no: nothing changed.
        (
            "400",
            no(400, "invalidRequest", "-1, System.ArgumentException"),
            1,
        ),
        ("401", no(401, "InvalidAuthenticationToken", denied), 1),
        ("403", no(403, "accessDenied", denied), 1),
        (
            "409",
            no(
                409,
                "nameAlreadyExists",
                "-1, System.InvalidOperationException",
            ),
            1,
        ),
        // Not a clear answer: it looks, and does not repeat.
        (
            "408",
            no(408, "requestTimeout", "-1, System.TimeoutException"),
            4,
        ),
        (
            "429",
            no(429, "activityLimitReached", "-1, X").insert_header("Retry-After", "1"),
            4,
        ),
        (
            "500",
            no(500, "generalException", "-1, System.Exception"),
            4,
        ),
        ("503", no(503, "serviceNotAvailable", "-1, X"), 4),
        ("a page with 200", page, 4),
        ("late", late, 4),
    ]
}

/// One command against every answer. Returns what was not as it should be.
async fn try_all(name: &str, host: &str, setup: Setup) -> Vec<String> {
    let mut wrong = Vec::new();
    for (answer_name, answer, code) in answers(host) {
        // What a refusal leaves behind is not looked at.
        let states: &[bool] = if code == 1 { &[false] } else { &[false, true] };
        for &appeared in states {
            let case = setup(answer.clone(), appeared).await;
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
                request.method.as_str() == *verb && support::sent(request) == *target
            });
            let sent = sent.count();
            let looked = case.looked.as_ref().map(|seen| seen.load(Ordering::SeqCst));
            let shown: Value = serde_json::from_str(&run.stdout()).unwrap_or_default();
            let said = if code == 1 {
                shown["error"]["code"].is_string() && shown.get("results").is_none()
            } else {
                shown["results"]["check"] == "unverified"
                    && shown["results"]["applied"].is_null()
                    && shown["outcome"]["complete"] == false
                    && looked != Some(false)
            };
            if sent != 1 || run.code() != code || !said {
                wrong.push(format!(
                    "{name}, answer {answer_name}, change {}: sent {sent} times, exit code {} \
                     and not {code}, looked afterwards: {looked:?}\n{}{}",
                    if appeared { "there" } else { "not there" },
                    run.code(),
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

/// A run in a task of its own, and whether the harness failed it.
async fn fails(harness: Harness, args: &'static [&'static str]) -> bool {
    let local = tokio::task::LocalSet::new();
    let run = async move {
        harness.run(args).await;
    };
    let ended = local
        .run_until(async { tokio::task::spawn_local(run).await })
        .await;
    ended.is_err_and(|error| error.is_panic())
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
    let gone = || graph_error(404, "itemNotFound");
    let unread = "this sign-in could not read who has access there";
    // As it should be.
    let case = links::revocable(gone(), false, true).await;
    let run = case.harness.run(REVOKE).await.expect(0);
    assert!(!run.stdout().contains(unread), "{}", run.stdout());

    // Without who has access there, the command says only that this is not
    // known, and ends with 0. Nothing that it prints shows the request.
    let case = links::revocable(gone(), false, false).await;
    case.harness
        .leave_unmounted(TENANT, "GET", &links::who_has_access());
    let run = case.harness.run(REVOKE).await.expect(0);
    assert!(run.stdout().contains(unread), "{}", run.stdout());
    let printed = run.stdout() + &run.stderr();
    assert!(!printed.contains("unexpectedRequest"), "{printed}");

    // The run fails all the same, unless the test said that it expects it.
    let case = links::revocable(gone(), false, false).await;
    assert!(fails(case.harness, REVOKE).await);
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
    harness
        .first(
            GRAPH,
            &child_target("2027"),
            1,
            graph_error(404, "itemNotFound"),
        )
        .await;
    assert!(fails(harness, CREATE_FOLDER).await);

    let mut other = create_body("2027");
    other["@microsoft.graph.conflictBehavior"] = "replace".into();
    assert!(fails(folder_to_create(&other).await, CREATE_FOLDER).await);

    // What a test says that it leaves unmounted is let through.
    let harness = Harness::signed_in(ms_spo_cli::token::Access::Write).await;
    harness.leave_unmounted(GRAPH, "GET", &holder_target());
    let run = harness.run(CREATE_FOLDER).await.expect(1);
    assert!(run.stdout().contains("unexpectedRequest"));
    assert_eq!(harness.written(GRAPH).await, 0);
}
