//! `file delete`, `folder delete` and `recycle-bin restore`, whole, against
//! mock hosts.

mod support;

use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const TAG: &str = "\"{00000000-0000-4000-8000-0000000000AA},3\"";
const ITEM: &str = "/v1.0/drives/D1/items/F1";
const FILE: &[&str] = &[
    "file",
    "delete",
    "/sites/finance/Docs/a.pdf",
    "--yes",
    "--json",
];
const FOLDER: &[&str] = &[
    "folder",
    "delete",
    "/sites/finance/Docs/old",
    "--yes",
    "--json",
];

fn thing(name: &str, folder: Option<u64>) -> Value {
    let mut item = new_folder("F1", name);
    item["eTag"] = TAG.into();
    item["size"] = 42.into();
    item["lastModifiedDateTime"] = "2026-12-01T10:00:00Z".into();
    match folder {
        Some(count) => item["folder"] = json!({"childCount": count}),
        None => {
            item["folder"] = Value::Null;
            item["file"] = json!({});
        }
    }
    item
}

fn at(name: &str) -> String {
    let address = format!("https://{TENANT}/sites/finance/Docs/{name}");
    let id = ms_spo_cli::path::share_id(&address);
    format!("/v1.0/shares/{id}/driveItem?{ITEM_QUERY}")
}

/// What is there, the answer to the delete, and what is there afterwards.
async fn ready(
    name: &str,
    folder: Option<u64>,
    answer: ResponseTemplate,
    after: ResponseTemplate,
) -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    harness.json(GRAPH, &at(name), thing(name, folder)).await;
    harness
        .on_change("DELETE", GRAPH, ITEM, Some(TAG), answer)
        .await;
    harness
        .on(GRAPH, &format!("{ITEM}?{ITEM_QUERY}"), after)
        .await;
    harness
}

fn gone() -> ResponseTemplate {
    graph_error(404, "itemNotFound")
}

#[tokio::test]
async fn a_delete_names_the_loss_pins_the_version_and_looks_again() {
    for (args, name, folder, texts) in [
        (
            FILE,
            "a.pdf",
            None,
            &["Deletes the file \"a.pdf\"", "93 days"][..],
        ),
        (
            FOLDER,
            "old",
            Some(7),
            &[
                "Deletes the folder \"old\"",
                "7 files and folders directly in it",
            ],
        ),
        (FOLDER, "old", Some(0), &["It is empty"]),
    ] {
        let harness = ready(name, folder, ResponseTemplate::new(204), gone()).await;
        let run = harness.run(args).await.expect(0);
        let shown = &run.json()["results"];
        assert_eq!(
            (&shown["applied"], &shown["check"]),
            (&json!(true), &json!("verified"))
        );
        assert_eq!(shown["result"]["id"], "F1");
        let plan = &shown["plan"];
        assert_eq!(
            (&plan["method"], &plan["path"]),
            (&json!("DELETE"), &json!(ITEM))
        );
        assert_eq!(
            (&plan["ifMatch"], &plan["body"]),
            (&json!(TAG), &Value::Null)
        );
        for text in texts {
            assert!(
                plan["effects"]
                    .to_string()
                    .contains(&text.replace('"', "\\\"")),
                "{text}: {plan}"
            );
        }
        assert_eq!(harness.written(GRAPH).await, 1);
    }
}

#[tokio::test]
async fn nothing_is_deleted_without_a_yes_or_at_level_read() {
    for (option, code) in [("--dry-run", 0), ("--json", 3), ("--no-write", 1)] {
        let harness = ready("a.pdf", None, ResponseTemplate::new(204), gone()).await;
        harness
            .run(&[&FILE[..3], &[option]].concat())
            .await
            .expect(code);
        assert_eq!(harness.written(GRAPH).await, 0, "{option}");
    }
    let harness = Harness::signed_in(Access::Read).await;
    for args in [FILE, FOLDER, &restore_args()[..]] {
        let run = harness.run(args).await.expect(1);
        assert_eq!(run.json()["error"]["code"], "AccessLevelTooLow");
    }
    assert!(harness.asked(GRAPH).await.is_empty());
}

#[tokio::test]
async fn the_wrong_kind_a_library_and_an_unknown_version_are_left_alone() {
    let mut library = thing("a.pdf", Some(3));
    library["root"] = json!({});
    let mut nowhere = thing("a.pdf", Some(3));
    nowhere["parentReference"] = json!({"driveId": "D1"});
    let mut notebook = thing("a.pdf", Some(3));
    notebook["package"] = json!({"type": "oneNote"});
    let mut unknown = thing("a.pdf", None);
    unknown["eTag"] = Value::Null;
    let mut any = thing("a.pdf", None);
    any["eTag"] = "*".into();
    let on_folder = ["folder", "delete", "/sites/finance/Docs/a.pdf", "--yes"];
    for (args, item) in [
        (FILE, thing("a.pdf", Some(3))),
        (&on_folder[..], thing("a.pdf", None)),
        (&on_folder[..], library),
        (&on_folder[..], nowhere),
        (&on_folder[..], notebook.clone()),
        (FILE, notebook),
        (FILE, unknown),
        (FILE, any),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        harness.json(GRAPH, &at("a.pdf"), item).await;
        harness.run(args).await.expect(1);
        assert_eq!(harness.written(GRAPH).await, 0);
    }
}

#[tokio::test]
async fn a_delete_that_was_refused_or_not_seen_to_work_is_not_called_done() {
    // Refused: nothing is read back.
    let harness = ready("a.pdf", None, graph_error(412, "resourceModified"), gone()).await;
    let run = harness.run(FILE).await.expect(1);
    let message = run.json()["error"]["message"].as_str().unwrap().to_owned();
    assert!(message.contains("changed since the plan"), "{message}");
    let harness = ready("a.pdf", None, graph_error(423, "resourceLocked"), gone()).await;
    harness.run(FILE).await.expect(1);

    let there = || json_response(200, thing("a.pdf", None));
    for (answer, after, check) in [
        (ResponseTemplate::new(204), there(), "different"),
        (
            ResponseTemplate::new(204),
            graph_error(403, "accessDenied"),
            "unverified",
        ),
        (graph_error(500, "generalException"), gone(), "unverified"),
        (graph_error(500, "generalException"), there(), "unverified"),
        // Not the status that says it was done.
        (ResponseTemplate::new(202), gone(), "unverified"),
    ] {
        let harness = ready("a.pdf", None, answer, after).await;
        let run = harness.run(FILE).await.expect(4);
        let shown = run.json();
        assert_eq!(shown["results"]["check"], check);
        assert_eq!(shown["results"]["applied"], Value::Null);
        assert_eq!(harness.written(GRAPH).await, 1);
    }
}

const ID: &str = "00000000-0000-4000-8000-000000000031";
const SELECT: &str = "$select=Id,Title,LeafName,DirName,ItemType,ItemState,Size,DeletedDate,\
DeletedByName,DeletedByEmail,AuthorName,AuthorEmail";

fn restore_args() -> [&'static str; 6] {
    [
        "recycle-bin",
        "restore",
        "/sites/finance",
        ID,
        "--yes",
        "--json",
    ]
}

fn bin(of: &str) -> String {
    format!("/sites/finance/_api/{of}/RecycleBin('{ID}')")
}

fn entry(kind: u8, name: &str) -> Value {
    json!({
        "Id": ID, "LeafName": name, "DirName": "sites/finance/Docs", "ItemType": kind,
        "ItemState": 1, "DeletedDate": "2026-12-02T10:00:00Z", "DeletedByName": "Alex Example",
    })
}

/// The old place, asked by path.
const OLD_PATH: &str = "/v1.0/drives/D1/root:/a.pdf";

fn old() -> String {
    format!("{OLD_PATH}?{ITEM_QUERY}")
}

/// What leads to the old place. The address by itself gets 403, as on a live
/// tenant when nothing is there.
async fn leads_to_the_old_place(harness: &Harness) {
    let refusal = graph_error(403, "accessDenied");
    harness.on(GRAPH, &at("a.pdf"), refusal).await;
    let site = format!("https://{TENANT}/sites/finance");
    harness
        .json(
            TENANT,
            "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com\
             %2Fsites%2Ffinance%2FDocs%2Fa.pdf%27",
            json!({"value": site}),
        )
        .await;
    harness
        .json(
            GRAPH,
            "/v1.0/sites/contoso.sharepoint.com:/sites/finance",
            json!({"id": "S1", "webUrl": site}),
        )
        .await;
    harness
        .json(
            GRAPH,
            "/v1.0/sites/S1/drives?$select=id,name,driveType,webUrl",
            json!({"value": [{"id": "D1", "name": "Docs", "webUrl": format!("{site}/Docs")}]}),
        )
        .await;
}

/// An entry in the bin whose old place is free until the request, and what
/// both are like after it.
async fn deleted(
    of: &str,
    entry: Value,
    answer: ResponseTemplate,
    after: ResponseTemplate,
    left: ResponseTemplate,
) -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    leads_to_the_old_place(&harness).await;
    if of == "web" {
        let refusal = sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException");
        harness
            .on(TENANT, &format!("{}?{SELECT}", bin("site")), refusal)
            .await;
    }
    let in_bin = format!("{}?{SELECT}", bin(of));
    let there = json_response(200, entry);
    harness.first(TENANT, &in_bin, 2, there).await;
    harness.on(TENANT, &in_bin, left).await;
    harness.first(GRAPH, &old(), 2, gone()).await;
    harness.on(GRAPH, &old(), after).await;
    let target = format!("{}/restore()", bin(of));
    harness
        .on_change("POST", TENANT, &target, None, answer)
        .await;
    harness
}

/// What a live tenant answered about an entry that was restored.
fn left() -> ResponseTemplate {
    sharepoint_error(400, "-2147024809, System.ArgumentException")
}

#[tokio::test]
async fn a_restore_uses_the_bin_it_may_and_looks_in_the_old_place() {
    let null = || json_response(200, json!({"odata.null": true}));
    for (of, kind, folder, answer) in [
        ("site", 1, None, null()),
        ("web", 1, None, ResponseTemplate::new(200)),
        ("site", 5, Some(2), null()),
    ] {
        let there = json_response(200, thing("a.pdf", folder));
        let harness = deleted(of, entry(kind, "a.pdf"), answer, there, left()).await;
        let run = harness.run(&restore_args()).await.expect(0);
        let shown = &run.json()["results"];
        assert_eq!(shown["check"], "verified");
        assert_eq!(shown["result"]["name"], "a.pdf");
        let plan = shown["plan"].to_string();
        assert!(plan.contains("sites/finance/Docs/a.pdf"), "{plan}");
        assert_eq!(harness.written(TENANT).await, 1);
    }
}

#[tokio::test]
async fn a_restore_does_not_replace_and_refuses_what_it_cannot_check() {
    let harness = Harness::signed_in(Access::Write).await;
    leads_to_the_old_place(&harness).await;
    harness
        .json(
            TENANT,
            &format!("{}?{SELECT}", bin("site")),
            entry(1, "a.pdf"),
        )
        .await;
    harness.json(GRAPH, &old(), thing("a.pdf", None)).await;
    let run = harness.run(&restore_args()).await.expect(1);
    assert_eq!(run.json()["error"]["code"], "AlreadyExists");

    // A failed look is no sign that the name is free.
    let harness = Harness::signed_in(Access::Write).await;
    leads_to_the_old_place(&harness).await;
    harness
        .json(
            TENANT,
            &format!("{}?{SELECT}", bin("site")),
            entry(1, "a.pdf"),
        )
        .await;
    harness
        .on(GRAPH, &old(), graph_error(403, "accessDenied"))
        .await;
    let run = harness.run(&restore_args()).await.expect(1);
    assert_eq!(run.json()["error"]["code"], "AccessDenied");

    // Neither is a 404 for the address when its library was not looked into.
    let site = "/v1.0/sites/contoso.sharepoint.com:/sites/finance";
    for (failing, answer) in [
        (site, graph_error(404, "itemNotFound")),
        (
            "/v1.0/sites/S1/drives?$select=id,name,driveType,webUrl",
            json_response(200, json!({"value": []})),
        ),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        harness.first(GRAPH, failing, 9, answer).await;
        harness
            .first(GRAPH, &at("a.pdf"), 9, graph_error(404, "itemNotFound"))
            .await;
        leads_to_the_old_place(&harness).await;
        let in_bin = format!("{}?{SELECT}", bin("site"));
        harness.json(TENANT, &in_bin, entry(1, "a.pdf")).await;
        harness.run(&restore_args()).await.expect(1);
        assert_eq!(harness.written(TENANT).await, 0);
    }

    let mut another = entry(1, "a.pdf");
    another["Id"] = "00000000-0000-4000-8000-000000000032".into();
    let mut nowhere = entry(1, "a.pdf");
    nowhere["DirName"] = Value::Null;
    for entry in [
        entry(3, "a.pdf"),
        entry(4, "a.pdf"),
        entry(1, "b/a.pdf"),
        another,
        nowhere,
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        harness
            .json(TENANT, &format!("{}?{SELECT}", bin("site")), entry)
            .await;
        harness.run(&restore_args()).await.expect(1);
        assert!(harness.asked(GRAPH).await.is_empty());
        assert_eq!(harness.written(TENANT).await, 0);
    }
    harness
        .run(&["recycle-bin", "restore", "/sites/finance", "a.pdf"])
        .await
        .expect(1);
}

#[tokio::test]
async fn a_restore_that_was_not_seen_to_work_is_not_called_done() {
    let null = || json_response(200, json!({"odata.null": true}));
    let failed = || sharepoint_error(500, "-1, System.Exception");
    let there = |folder| json_response(200, thing("a.pdf", folder));
    let still = || json_response(200, entry(1, "a.pdf"));
    for (answer, after, bin, check) in [
        (null(), gone(), left(), "different"),
        (null(), there(Some(1)), left(), "different"),
        (
            null(),
            graph_error(403, "accessDenied"),
            left(),
            "unverified",
        ),
        // Something is in the old place, and it is not from the bin.
        (null(), there(None), still(), "different"),
        (null(), there(None), failed(), "unverified"),
        // Another 400 says nothing about the entry.
        (
            null(),
            there(None),
            sharepoint_error(
                400,
                "-1, Microsoft.SharePoint.Client.InvalidClientQueryException",
            ),
            "unverified",
        ),
        // A 404 that speaks of a refusal does not say that it has gone.
        (
            null(),
            there(None),
            sharepoint_error(404, "-2147024891, System.UnauthorizedAccessException"),
            "unverified",
        ),
        (failed(), there(None), left(), "unverified"),
        (failed(), gone(), left(), "unverified"),
    ] {
        let harness = deleted("site", entry(1, "a.pdf"), answer, after, bin).await;
        let run = harness.run(&restore_args()).await.expect(4);
        assert_eq!(run.json()["results"]["check"], check);
        assert_eq!(harness.written(TENANT).await, 1);
    }
}

#[tokio::test]
async fn a_restore_looks_again_after_the_yes() {
    // The name is taken, or the entry has gone, while the plan is read.
    for taken in [true, false] {
        let harness = Harness::signed_in(Access::Write).await;
        leads_to_the_old_place(&harness).await;
        let in_bin = format!("{}?{SELECT}", bin("site"));
        let there = json_response(200, entry(1, "a.pdf"));
        let looks = if taken { 2 } else { 1 };
        harness.first(TENANT, &in_bin, looks, there).await;
        harness.on(TENANT, &in_bin, left()).await;
        harness.first(GRAPH, &old(), 1, gone()).await;
        harness.json(GRAPH, &old(), thing("a.pdf", None)).await;
        let run = harness.run(&restore_args()).await.expect(1);
        let code = if taken {
            "AlreadyExists"
        } else {
            "ServerError"
        };
        assert_eq!(run.json()["error"]["code"], code);
        assert_eq!(harness.written(TENANT).await, 0);
    }
}

/// Its place in the bin, read again, is not the one in the plan.
#[tokio::test]
async fn a_restore_of_another_entry_than_the_plan_s_is_not_sent() {
    let harness = Harness::signed_in(Access::Write).await;
    leads_to_the_old_place(&harness).await;
    let in_bin = format!("{}?{SELECT}", bin("site"));
    let first = json_response(200, entry(1, "a.pdf"));
    harness.first(TENANT, &in_bin, 1, first).await;
    harness.json(TENANT, &in_bin, entry(1, "b.pdf")).await;
    harness.on(GRAPH, &old(), gone()).await;
    harness.run(&restore_args()).await.expect(1);
    assert_eq!(harness.written(TENANT).await, 0);
}

/// The address of an open document names it by id, and is looked up by path.
#[tokio::test]
async fn a_document_address_deletes_only_that_document() {
    let id = |end: &str| format!("00000000-0000-4000-8000-0000000000{end}");
    for (asked, code, sent) in [(id("aa"), 0, 1), (id("bb"), 1, 0)] {
        let harness = ready("a.pdf", None, ResponseTemplate::new(204), gone()).await;
        let found = json!({"ServerRelativeUrl": "/sites/finance/Docs/a.pdf"});
        harness
            .json(
                TENANT,
                &format!(
                    "/sites/finance/_api/web/GetFileById('{asked}')?$select=ServerRelativeUrl"
                ),
                found,
            )
            .await;
        let address = format!(
            "https://{TENANT}/sites/finance/_layouts/15/Doc.aspx?sourcedoc=%7B{asked}%7D&file=a.pdf"
        );
        harness
            .run(&["file", "delete", &address, "--yes"])
            .await
            .expect(code);
        assert_eq!(harness.written(GRAPH).await, sent);
    }
}
