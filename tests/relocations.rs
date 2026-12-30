//! `file rename`, `file move` and `file copy`, whole, against mock hosts.

mod support;

use std::time::Duration;

use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const TAG: &str = "\"{00000000-0000-4000-8000-0000000000AA},3\"";
const ITEM: &str = "/v1.0/drives/D1/items/F1";
const COPY: &str = "/v1.0/drives/D1/items/F1/copy?@microsoft.graph.conflictBehavior=fail";
const MONITOR: &str = "/_api/v2.0/monitor/copy?tempauth=canary-copy-status-address";
const RENAME: &[&str] = &[
    "file",
    "rename",
    "/sites/finance/Docs/a.pdf",
    "b.pdf",
    "--yes",
    "--json",
];
const MOVE: &[&str] = &[
    "file",
    "move",
    "/sites/finance/Docs/a.pdf",
    "/sites/finance/Docs/2027/b.pdf",
    "--yes",
    "--json",
];
const COPY_ARGS: &[&str] = &[
    "file",
    "copy",
    "/sites/finance/Docs/a.pdf",
    "/sites/finance/Docs/2027/b.pdf",
    "--yes",
    "--json",
];

fn file(id: &str, name: &str, folder: &str) -> Value {
    let mut item = new_folder(id, name);
    item["folder"] = Value::Null;
    item["file"] = json!({"hashes": {"quickXorHash": "HASH"}});
    item["parentReference"]["id"] = folder.into();
    item["eTag"] = TAG.into();
    item["size"] = 42.into();
    item
}

fn at(path: &str) -> String {
    let id = ms_spo_cli::path::share_id(&format!("https://{TENANT}/sites/finance/Docs/{path}"));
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

fn ok(item: Value) -> ResponseTemplate {
    json_response(200, item)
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

fn message(run: &Run) -> String {
    run.json()["error"]["message"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_rename_and_a_move_send_only_what_changes_and_pin_the_version() {
    let elsewhere = "/sites/finance/Docs/2027/a.pdf";
    for (args, folder, name, body) in [
        (RENAME.to_vec(), "ROOT", "b.pdf", json!({"name": "b.pdf"})),
        (
            MOVE.to_vec(),
            "NEW",
            "b.pdf",
            json!({"name": "b.pdf", "parentReference": {"id": "NEW"}}),
        ),
        (
            [&MOVE[..3], &[elsewhere], &MOVE[4..]].concat(),
            "NEW",
            "a.pdf",
            json!({"parentReference": {"id": "NEW"}}),
        ),
    ] {
        let harness = ready("D1").await;
        harness
            .on(GRAPH, &child("D1", folder, name), absent())
            .await;
        let made = file("F1", name, folder);
        harness
            .on_patch(GRAPH, ITEM, TAG, &body, ok(made.clone()))
            .await;
        harness.json(GRAPH, &by_id(), made).await;
        let run = harness.run(&args).await.expect(0);
        let shown = &run.json()["results"];
        assert_eq!(
            (&shown["applied"], &shown["check"]),
            (&json!(true), &json!("verified"))
        );
        let plan = &shown["plan"];
        assert_eq!(plan["method"], "PATCH");
        assert_eq!((&plan["ifMatch"], &plan["body"]), (&json!(TAG), &body));
        assert_eq!(harness.written(GRAPH).await, 1);
    }
}

#[tokio::test]
async fn nothing_is_sent_without_a_yes_or_at_level_read() {
    for args in [RENAME, MOVE, COPY_ARGS] {
        let short = &args[..4];
        for (option, code) in [("--dry-run", 0), ("--json", 3), ("--no-write", 1)] {
            let harness = ready("D1").await;
            for folder in ["ROOT", "NEW"] {
                harness
                    .on(GRAPH, &child("D1", folder, "b.pdf"), absent())
                    .await;
            }
            harness.run(&[short, &[option]].concat()).await.expect(code);
            assert_eq!(harness.written(GRAPH).await, 0, "{args:?} {option}");
        }
        let harness = Harness::signed_in(Access::Read).await;
        let run = harness.run(args).await.expect(1);
        assert_eq!(run.json()["error"]["code"], "AccessLevelTooLow");
        assert!(harness.asked(GRAPH).await.is_empty());
    }
}

#[tokio::test]
async fn a_name_that_is_wrong_is_refused_before_any_request() {
    let from = "/sites/finance/Docs/a.pdf";
    let harness = Harness::signed_in(Access::Write).await;
    for args in [
        ["file", "rename", from, "2027/b.pdf"],
        ["file", "rename", from, " b.pdf"],
        ["file", "rename", from, ".."],
        ["file", "rename", from, ""],
        ["file", "move", from, "/sites/finance/Docs/2027/"],
        ["file", "copy", from, "/sites/finance/Docs/2027/"],
        ["file", "copy", from, "/sites/finance/Docs/b.pdf "],
        ["file", "move", from, "b.pdf"],
    ] {
        harness.run(&args).await.expect(1);
        assert!(harness.asked(GRAPH).await.is_empty(), "{args:?}");
    }
}

#[tokio::test]
async fn a_taken_name_a_missing_folder_and_a_failed_check_send_nothing() {
    for args in [RENAME, MOVE, COPY_ARGS] {
        let folder = if args == RENAME { "ROOT" } else { "NEW" };
        let mut other_folder = new_folder("X", "b.pdf");
        other_folder["eTag"] = TAG.into();
        for (there, code, text) in [
            (
                ok(file("X", "b.pdf", folder)),
                "AlreadyExists",
                "taken by a file",
            ),
            (ok(other_folder), "AlreadyExists", "add the file's own name"),
            (graph_error(403, "accessDenied"), "AccessDenied", "is free"),
        ] {
            let harness = ready("D1").await;
            harness
                .on(GRAPH, &child("D1", folder, "b.pdf"), there)
                .await;
            let run = harness.run(args).await.expect(1);
            assert_eq!(run.json()["error"]["code"], code);
            assert!(message(&run).contains(text), "{}", message(&run));
            assert_eq!(harness.written(GRAPH).await, 0);
        }
    }
}

#[tokio::test]
async fn a_rename_may_change_capitals_alone_but_has_to_change_something() {
    let harness = ready("D1").await;
    // Paths ignore case, so the new name finds the file itself.
    harness
        .json(
            GRAPH,
            &child("D1", "ROOT", "A.pdf"),
            file("F1", "a.pdf", "ROOT"),
        )
        .await;
    let made = file("F1", "A.pdf", "ROOT");
    harness
        .on_patch(
            GRAPH,
            ITEM,
            TAG,
            &json!({"name": "A.pdf"}),
            ok(made.clone()),
        )
        .await;
    harness.json(GRAPH, &by_id(), made).await;
    let args = |name: &'static str| [&RENAME[..3], &[name], &RENAME[4..]].concat();
    harness.run(&args("A.pdf")).await.expect(0);

    let harness = ready("D1").await;
    let run = harness.run(&args("a.pdf")).await.expect(1);
    assert!(message(&run).contains("already"), "{}", message(&run));
}

#[tokio::test]
async fn a_folder_an_unknown_version_and_another_library_are_refused() {
    let mut unknown = file("F1", "a.pdf", "ROOT");
    unknown["eTag"] = Value::Null;
    let mut nowhere = file("F1", "a.pdf", "ROOT");
    nowhere["parentReference"] = json!({"driveId": "D1"});
    let mut notebook = new_folder("F1", "a.pdf");
    notebook["package"] = json!({"type": "oneNote"});
    for item in [new_folder("F1", "a.pdf"), notebook, unknown, nowhere] {
        for args in [RENAME, MOVE, COPY_ARGS] {
            let harness = Harness::signed_in(Access::Write).await;
            harness.json(GRAPH, &at("a.pdf"), item.clone()).await;
            harness.run(args).await.expect(1);
            assert_eq!(harness.written(GRAPH).await, 0);
        }
    }
    let harness = ready("D2").await;
    let run = harness.run(MOVE).await.expect(1);
    assert!(message(&run).contains("another library"));
    assert_eq!(harness.written(GRAPH).await, 0);
}

#[tokio::test]
async fn the_name_is_looked_at_again_just_before_the_request() {
    for args in [RENAME, MOVE, COPY_ARGS] {
        let folder = if args == RENAME { "ROOT" } else { "NEW" };
        let harness = ready("D1").await;
        let target = child("D1", folder, "b.pdf");
        harness.first(GRAPH, &target, 1, absent()).await;
        harness
            .json(GRAPH, &target, file("X", "b.pdf", folder))
            .await;
        harness
            .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
            .await;
        let run = harness.run(args).await.expect(1);
        assert_eq!(run.json()["error"]["code"], "AlreadyExists");
        assert_eq!(harness.written(GRAPH).await, 0);
    }
}

#[tokio::test]
async fn a_move_that_was_refused_or_not_seen_to_work_is_not_called_done() {
    let body = json!({"name": "b.pdf", "parentReference": {"id": "NEW"}});
    let moved = || ok(file("F1", "b.pdf", "NEW"));
    let old = || ok(file("F1", "a.pdf", "ROOT"));
    let mut a_folder = new_folder("F1", "b.pdf");
    a_folder["parentReference"]["id"] = "NEW".into();
    let mut vague = file("F1", "b.pdf", "NEW");
    vague["parentReference"] = json!({"driveId": "D1"});
    for (answer, after, code, check) in [
        (graph_error(412, "resourceModified"), old(), 1, ""),
        (graph_error(409, "nameAlreadyExists"), old(), 1, ""),
        (graph_error(423, "resourceLocked"), old(), 1, ""),
        // Success that did nothing (py#183).
        (moved(), old(), 4, "different"),
        (moved(), ok(file("F1", "b.pdf", "ROOT")), 4, "different"),
        (moved(), absent(), 4, "different"),
        (moved(), ok(vague), 4, "unverified"),
        // An answer about something else.
        (moved(), ok(file("X", "b.pdf", "NEW")), 4, "unverified"),
        (moved(), ok(a_folder), 4, "unverified"),
        (moved(), graph_error(403, "accessDenied"), 4, "unverified"),
        (graph_error(500, "generalException"), old(), 4, "unverified"),
        (
            graph_error(500, "generalException"),
            moved(),
            4,
            "unverified",
        ),
        (json_response(202, json!({})), moved(), 4, "unverified"),
    ] {
        let harness = ready("D1").await;
        harness
            .on(GRAPH, &child("D1", "NEW", "b.pdf"), absent())
            .await;
        harness.on_patch(GRAPH, ITEM, TAG, &body, answer).await;
        harness.on(GRAPH, &by_id(), after).await;
        let run = harness.run(MOVE).await.expect(code);
        if code == 4 {
            assert_eq!(run.json()["results"]["check"], check);
            assert_eq!(run.json()["results"]["applied"], Value::Null);
        }
        assert_eq!(harness.written(GRAPH).await, 1);
    }
}

fn started(host: &str) -> ResponseTemplate {
    ResponseTemplate::new(202).insert_header("location", format!("https://{host}{MONITOR}"))
}

/// A copy that has not ended. Assumption: nobody has seen this answer on a
/// live tenant, where every copy had ended when it was first asked about
/// (`docs/api-notes.md` has only the two ends). The 202 and the fields are
/// those of Microsoft's documentation for other long operations.
/// `a_copy_is_followed_whether_its_status_comes_with_200_or_202` holds both.
fn state(status: &str) -> ResponseTemplate {
    working(202, status)
}

fn working(http: u16, status: &str) -> ResponseTemplate {
    json_response(http, json!({"status": status, "percentageComplete": 50.0}))
}

/// A copy that has ended well. Observed: 200 and `completed`. Docs:
/// `resourceId`.
fn done(id: &str) -> ResponseTemplate {
    json_response(200, json!({"status": "completed", "resourceId": id}))
}

/// A copy to the library `D2`, up to its request and with its answer.
async fn copying(name: &str, answer: ResponseTemplate, found: ResponseTemplate) -> Harness {
    let harness = ready("D2").await;
    let target = child("D2", "NEW", name);
    harness.first(GRAPH, &target, 2, absent()).await;
    harness.on(GRAPH, &target, found).await;
    let body = json!({"name": name, "parentReference": {"driveId": "D2", "id": "NEW"}});
    harness.on_write(GRAPH, COPY, &body, answer).await;
    harness
}

fn copy_of(name: &str) -> Value {
    let mut item = file("C1", name, "NEW");
    item["parentReference"]["driveId"] = "D2".into();
    item
}

#[tokio::test]
async fn a_copy_is_followed_with_reads_and_leaves_the_source_in_place() {
    let harness = copying("b.pdf", started(TENANT), ok(copy_of("b.pdf"))).await;
    harness.first(TENANT, MONITOR, 2, state("inProgress")).await;
    harness.on(TENANT, MONITOR, done("C1")).await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
        .await;
    let run = harness
        .run(&[COPY_ARGS, &["--verbose"]].concat())
        .await
        .expect(0);
    let shown = &run.json()["results"];
    assert_eq!(shown["check"], "verified");
    assert_eq!(shown["result"]["id"], "C1");
    assert_eq!(shown["result"]["compared"], json!(["size", "quickXorHash"]));
    assert!(shown["plan"]["path"].as_str().unwrap().ends_with("=fail"));
    assert_eq!(harness.written(GRAPH).await, 1);
    // The status address is itself a permission.
    harness.assert_absent(&run, &["canary-copy-status-address"]);
    let asked = harness.server(TENANT).received_requests().await.unwrap();
    assert_eq!(asked.len(), 3);
    assert!(asked
        .iter()
        .all(|request| request.method == "GET" && !request.headers.contains_key("authorization")));
}

#[tokio::test]
async fn a_copy_without_a_usable_status_address_is_looked_for_in_its_place() {
    for (answer, status) in [
        (started(FOREIGN), None),
        (ResponseTemplate::new(202), None),
        (started(TENANT), Some(graph_error(404, "itemNotFound"))),
        (started(TENANT), Some(json_response(200, json!({})))),
        // It could lead to a page to sign in.
        (
            started(TENANT),
            Some(ResponseTemplate::new(302).insert_header("location", "/_layouts/15/a.aspx")),
        ),
    ] {
        let harness = copying("b.pdf", answer, ok(copy_of("b.pdf"))).await;
        if let Some(status) = status {
            harness.on(TENANT, MONITOR, status).await;
        }
        harness
            .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
            .await;
        let run = harness.run(COPY_ARGS).await.expect(0);
        assert_eq!(run.json()["results"]["check"], "verified");
        assert!(harness.asked(FOREIGN).await.is_empty());
    }
}

#[tokio::test]
async fn a_copy_that_is_not_seen_to_be_whole_is_not_called_done() {
    let source = || ok(file("F1", "a.pdf", "ROOT"));
    let good = || ok(copy_of("b.pdf"));
    let with = |change: fn(&mut Value)| {
        let mut item = copy_of("b.pdf");
        change(&mut item);
        ok(item)
    };
    let edited = || {
        let mut item = file("F1", "a.pdf", "ROOT");
        item["eTag"] = "\"{00000000-0000-4000-8000-0000000000AA},4\"".into();
        ok(item)
    };
    let other = || with(|item| item["size"] = 7.into());
    let unsaid = |field: &[&str]| {
        let mut item = file("F1", "a.pdf", "ROOT");
        let last = field.iter().fold(&mut item, |item, key| &mut item[*key]);
        *last = Value::Null;
        ok(item)
    };
    let failed = json_response(
        200,
        json!({"status": "failed", "error": {"code": "nameAlreadyExists"}}),
    );
    for (status, found, after, check) in [
        (failed, absent(), source(), "different"),
        (done("C1"), absent(), source(), "different"),
        (
            done("C1"),
            graph_error(403, "accessDenied"),
            source(),
            "unverified",
        ),
        (done("C1"), other(), source(), "different"),
        (done("C1"), other(), edited(), "unverified"),
        (done("OTHER"), other(), source(), "unverified"),
        // The size alone.
        (
            done("C1"),
            with(|item| item["file"] = json!({})),
            source(),
            "unverified",
        ),
        // The same content, and not the file that was made.
        (done("OTHER"), good(), source(), "unverified"),
        (
            done("C1"),
            with(|item| item["id"] = Value::Null),
            source(),
            "unverified",
        ),
        (
            done("C1"),
            with(|item| item["parentReference"]["id"] = "X".into()),
            source(),
            "unverified",
        ),
        (
            done("C1"),
            good(),
            ok(file("X", "a.pdf", "ROOT")),
            "unverified",
        ),
        (
            done("C1"),
            with(|item| {
                item["size"] = Value::Null;
                item["file"] = json!({});
            }),
            source(),
            "unverified",
        ),
        (
            done("C1"),
            with(|item| item["id"] = "F1".into()),
            source(),
            "different",
        ),
        // What is not said is not known.
        (
            done("C1"),
            with(|item| item["parentReference"]["id"] = Value::Null),
            source(),
            "unverified",
        ),
        (done("C1"), good(), unsaid(&["file"]), "unverified"),
        (
            done("C1"),
            with(|item| item["name"] = Value::Null),
            source(),
            "unverified",
        ),
        (
            done("C1"),
            with(|item| item["file"] = Value::Null),
            source(),
            "unverified",
        ),
        (done("C1"), good(), unsaid(&["name"]), "unverified"),
        (
            done("C1"),
            good(),
            unsaid(&["parentReference", "id"]),
            "unverified",
        ),
        // The original has to be where it was (py#162).
        (done("C1"), good(), absent(), "different"),
        (
            done("C1"),
            good(),
            ok(file("F1", "b.pdf", "NEW")),
            "different",
        ),
        (
            done("C1"),
            good(),
            graph_error(403, "accessDenied"),
            "unverified",
        ),
        // Never finished.
        (state("inProgress"), good(), source(), "unverified"),
        (state("inProgress"), absent(), source(), "unverified"),
    ] {
        let harness = copying("b.pdf", started(TENANT), found).await;
        harness.on(TENANT, MONITOR, status).await;
        // The first read is the check just before the request.
        harness.first(GRAPH, &by_id(), 1, source()).await;
        harness.on(GRAPH, &by_id(), after).await;
        let run = harness.run(COPY_ARGS).await.expect(4);
        let shown = run.json();
        assert_eq!(shown["results"]["check"], check, "{shown}");
        assert_eq!(shown["results"]["applied"], Value::Null);
        assert_eq!(harness.written(GRAPH).await, 1);
    }
}

#[tokio::test]
async fn an_office_copy_with_another_hash_says_that_it_was_not_verified() {
    let harness = ready("D2").await;
    harness
        .json(GRAPH, &at("a.docx"), file("F1", "a.docx", "ROOT"))
        .await;
    let target = child("D2", "NEW", "b.docx");
    harness.first(GRAPH, &target, 2, absent()).await;
    let mut made = copy_of("b.docx");
    made["size"] = 50.into();
    harness.json(GRAPH, &target, made).await;
    let body = json!({"name": "b.docx", "parentReference": {"driveId": "D2", "id": "NEW"}});
    harness.on_write(GRAPH, COPY, &body, started(TENANT)).await;
    harness.on(TENANT, MONITOR, done("C1")).await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.docx", "ROOT"))
        .await;
    let args = [
        &COPY_ARGS[..2],
        &[
            "/sites/finance/Docs/a.docx",
            "/sites/finance/Docs/2027/b.docx",
        ],
        &COPY_ARGS[4..],
    ]
    .concat();
    let run = harness.run(&args).await.expect(0);
    assert_eq!(run.json()["results"]["check"], "rewritten-by-service");
    assert!(run.stdout().contains("was not verified"));
}

#[tokio::test]
async fn a_copy_that_was_refused_or_got_no_clear_answer() {
    let harness = copying("b.pdf", graph_error(403, "accessDenied"), absent()).await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
        .await;
    harness.run(COPY_ARGS).await.expect(1);

    for found in [ok(copy_of("b.pdf")), absent()] {
        let harness = copying("b.pdf", graph_error(500, "generalException"), found).await;
        harness
            .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
            .await;
        let run = harness.run(COPY_ARGS).await.expect(4);
        assert_eq!(run.json()["results"]["check"], "unverified");
        assert_eq!(harness.written(GRAPH).await, 1);
    }
}

/// A library's own rule refuses with HTTP 500, three codes deep, and leaves
/// the copy there (Observed). The rule is named, and so is what is there.
#[tokio::test]
async fn a_copy_that_the_library_refuses_by_its_rule() {
    let refusal = json!({"error": {"code": "generalException", "message": "General exception",
        "innerError": {"code": "spException",
                       "innerError": {"code": "tP_E_VALIDATION_ITEM_FAILED"}}}});
    let harness = copying("b.pdf", json_response(500, refusal), ok(copy_of("b.pdf"))).await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
        .await;
    let run = harness.run(COPY_ARGS).await.expect(4);
    assert_eq!(run.json()["results"]["check"], "unverified");
    let reasons = run.json()["outcome"]["reasons"].to_string();
    assert!(reasons.contains("rule of its own"), "{reasons}");
    assert!(reasons.contains("is there now"), "{reasons}");
    assert_eq!(harness.written(GRAPH).await, 1);
}

#[tokio::test]
async fn a_file_that_changes_before_the_copy_is_not_copied() {
    let harness = ready("D2").await;
    harness
        .on(GRAPH, &child("D2", "NEW", "b.pdf"), absent())
        .await;
    let mut edited = file("F1", "a.pdf", "ROOT");
    edited["eTag"] = "\"{00000000-0000-4000-8000-0000000000AA},4\"".into();
    harness.json(GRAPH, &by_id(), edited).await;
    let run = harness.run(COPY_ARGS).await.expect(1);
    assert!(message(&run).contains("has changed since the plan"));
    assert_eq!(harness.written(GRAPH).await, 0);
}

#[tokio::test]
async fn an_approval_of_a_copy_is_for_one_version() {
    let mut digests = Vec::new();
    for version in [3, 4] {
        let harness = Harness::signed_in(Access::Write).await;
        let mut item = file("F1", "a.pdf", "ROOT");
        item["eTag"] = format!("\"{{00000000-0000-4000-8000-0000000000AA}},{version}\"").into();
        harness.json(GRAPH, &at("a.pdf"), item).await;
        harness
            .json(GRAPH, &at("2027"), new_folder("NEW", "2027"))
            .await;
        harness
            .on(GRAPH, &child("D1", "NEW", "b.pdf"), absent())
            .await;
        let run = harness
            .run(&[&COPY_ARGS[..4], &["--dry-run", "--json"]].concat())
            .await
            .expect(0);
        digests.push(run.json()["results"]["plan"]["digest"].clone());
    }
    assert_ne!(digests[0], digests[1]);
}

#[tokio::test]
async fn a_start_that_cannot_be_read_counts_only_if_the_status_address_confirms_it() {
    // Near its start, because an error quotes the first characters of a body.
    let address = format!(r"https:\/\/{TENANT}\/early-secret\/monitor");
    for body in [
        address.as_str(),
        "{\"error\": {\"code\": \"generalException\"}}",
        "null",
    ] {
        for (status, code, check) in [
            (done("C1"), 0, "verified"),
            (graph_error(404, "itemNotFound"), 4, "unverified"),
        ] {
            let answer = started(TENANT).set_body_raw(body, "application/json");
            let harness = copying("b.pdf", answer, ok(copy_of("b.pdf"))).await;
            harness.on(TENANT, MONITOR, status).await;
            harness
                .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
                .await;
            let run = harness.run(COPY_ARGS).await.expect(code);
            assert_eq!(run.json()["results"]["check"], check);
            harness.assert_absent(&run, &["early-secret"]);
        }
    }
}

/// The wait ends, whatever is asked for, and a refusal that will not pass ends
/// it at once.
#[tokio::test]
async fn the_wait_for_a_copy_has_an_end() {
    let threshold = || {
        sharepoint_error(
            500,
            "-2147024860, Microsoft.SharePoint.SPQueryThrottledException",
        )
    };
    let long = state("inProgress").insert_header("retry-after", "18446744073709551615");
    for (status, found, polls) in [
        (long, absent(), 1),
        (threshold(), graph_error(403, "accessDenied"), 1),
    ] {
        let harness = copying("b.pdf", started(TENANT), found).await;
        harness.on(TENANT, MONITOR, status).await;
        harness
            .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
            .await;
        let run = harness.run(COPY_ARGS).await.expect(4);
        assert_eq!(run.json()["results"]["check"], "unverified");
        assert_eq!(harness.asked(TENANT).await.len(), polls);
    }
}

#[tokio::test]
async fn a_trace_of_a_copy_does_not_hold_its_status_address() {
    const SECRET: &str = "canary-secret-in-the-path-of-the-address";
    let target = format!("/_api/v2.0/monitor/{SECRET}?tempauth=canary-copy-status-address");
    let address = format!("https://{TENANT}{target}");
    let answer = ResponseTemplate::new(202).insert_header("location", address.as_str());
    let harness = copying("b.pdf", answer, ok(copy_of("b.pdf"))).await;
    let echo = |status: &str| {
        json_response(
            202,
            json!({"status": status, "resourceId": "C1", "at": address}),
        )
        .insert_header("x-ms-diagnostics", format!("at {address}").as_str())
    };
    harness.first(TENANT, &target, 1, echo(&address)).await;
    harness.on(TENANT, &target, echo("completed")).await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
        .await;
    let dir = harness.file("trace");
    let args = [COPY_ARGS, &["--verbose", "--trace", dir.to_str().unwrap()]].concat();
    let run = harness.run(&args).await.expect(0);
    assert!(run.stderr().contains("the copy is completed"));
    assert!(!run.stderr().contains("busy"), "{}", run.stderr());
    harness.assert_absent(&run, &[SECRET]);
    let mut files = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        assert!(!path.to_string_lossy().contains(SECRET));
        assert!(!std::fs::read_to_string(&path).unwrap().contains(SECRET));
        files += 1;
    }
    assert!(files > 5);
}

#[tokio::test]
async fn without_a_status_address_the_copy_is_the_file_that_was_seen_first() {
    let harness = ready("D2").await;
    let target = child("D2", "NEW", "b.pdf");
    let body = json!({"name": "b.pdf", "parentReference": {"driveId": "D2", "id": "NEW"}});
    harness.first(GRAPH, &target, 2, absent()).await;
    harness.first(GRAPH, &target, 1, ok(copy_of("b.pdf"))).await;
    let mut other = copy_of("b.pdf");
    other["id"] = "C2".into();
    harness.json(GRAPH, &target, other).await;
    harness
        .on_write(GRAPH, COPY, &body, ResponseTemplate::new(202))
        .await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
        .await;
    let run = harness.run(COPY_ARGS).await.expect(4);
    assert_eq!(run.json()["results"]["check"], "unverified");
}

/// R-15, for the place where a copy is looked for.
#[tokio::test]
async fn a_new_place_that_cannot_be_read_is_asked_for_once() {
    let refused = graph_error(403, "accessDenied");
    let harness = copying("b.pdf", ResponseTemplate::new(202), refused).await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
        .await;
    let run = harness.run(COPY_ARGS).await.expect(4);
    assert_eq!(run.json()["results"]["check"], "unverified");
    let target = child("D2", "NEW", "b.pdf");
    let asked = harness.asked(GRAPH).await;
    let looks = asked.iter().filter(|asked| **asked == target).count();
    // Twice before the request, and once after it.
    assert_eq!(looks, 3);
}

#[tokio::test]
async fn a_version_that_names_no_version_is_not_approved() {
    let harness = Harness::signed_in(Access::Write).await;
    let mut any = file("F1", "a.pdf", "ROOT");
    any["eTag"] = "*".into();
    harness.json(GRAPH, &at("a.pdf"), any).await;
    harness
        .json(GRAPH, &at("2027"), new_folder("NEW", "2027"))
        .await;
    harness
        .on(GRAPH, &child("D1", "NEW", "b.pdf"), absent())
        .await;
    harness.run(COPY_ARGS).await.expect(1);
    assert_eq!(harness.written(GRAPH).await, 0);
}

#[tokio::test]
async fn the_plan_of_a_copy_shows_its_version_to_a_person() {
    let harness = ready("D1").await;
    harness
        .on(GRAPH, &child("D1", "NEW", "b.pdf"), absent())
        .await;
    let run = harness
        .run(&[&COPY_ARGS[..4], &["--dry-run"]].concat())
        .await
        .expect(0);
    let shown = format!("{}{}", run.stdout(), run.stderr());
    assert!(shown.contains(TAG), "{shown}");
}

#[tokio::test]
async fn a_copy_that_shows_late_and_an_outage_while_waiting_are_waited_for() {
    let target = child("D2", "NEW", "b.pdf");
    let body = json!({"name": "b.pdf", "parentReference": {"driveId": "D2", "id": "NEW"}});
    for (answer, first) in [
        // Finished, and not shown yet.
        (started(TENANT), absent()),
        // No status address, and the service fails for a while.
        (
            ResponseTemplate::new(202),
            graph_error(503, "serviceNotAvailable"),
        ),
    ] {
        let harness = ready("D2").await;
        harness.first(GRAPH, &target, 2, absent()).await;
        harness.first(GRAPH, &target, 4, first).await;
        harness.json(GRAPH, &target, copy_of("b.pdf")).await;
        harness.on_write(GRAPH, COPY, &body, answer).await;
        harness.on(TENANT, MONITOR, done("C1")).await;
        harness
            .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
            .await;
        let run = harness.run(COPY_ARGS).await.expect(0);
        assert_eq!(run.json()["results"]["check"], "verified");
    }
}

/// A busy new place is asked no sooner than it wants, and not at all if that
/// is after the end of the wait.
#[tokio::test]
async fn a_busy_new_place_is_asked_no_sooner_than_it_wants() {
    let target = child("D2", "NEW", "b.pdf");
    let body = json!({"name": "b.pdf", "parentReference": {"driveId": "D2", "id": "NEW"}});
    for (asked, reads, waited) in [
        // Two waits of two minutes fit, and a third does not.
        ("120", 3, "240 seconds"),
        // Two within a read, and one after it. The second read leaves less
        // than a minute, and was started with more.
        ("50", 6, "250 seconds"),
    ] {
        let harness = ready("D2").await;
        harness.first(GRAPH, &target, 2, absent()).await;
        let busy = graph_error(429, "tooManyRequests").insert_header("retry-after", asked);
        harness.on(GRAPH, &target, busy).await;
        harness
            .on_write(GRAPH, COPY, &body, ResponseTemplate::new(202))
            .await;
        harness
            .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
            .await;
        let run = harness.run(COPY_ARGS).await.expect(4);
        assert_eq!(run.json()["results"]["check"], "unverified");
        let looks = harness.asked(GRAPH).await;
        let looks = looks.iter().filter(|line| line.contains(&target)).count();
        assert_eq!(looks, 2 + reads, "{asked}");
        assert!(run.stderr().contains(waited), "{asked}: {}", run.stderr());
    }
}

/// A request names the folder by its id, which would follow it to another place.
#[tokio::test]
async fn a_folder_that_was_moved_or_replaced_after_the_plan_gets_nothing() {
    let mut elsewhere = new_folder("NEW", "2027");
    elsewhere["parentReference"]["driveId"] = "D9".into();
    for args in [MOVE, COPY_ARGS] {
        for (now, said) in [
            (ok(new_folder("OTHER", "2027")), "leads to another folder"),
            (ok(elsewhere.clone()), "leads to another folder"),
            (absent(), "could not be found again"),
        ] {
            let harness = Harness::signed_in(Access::Write).await;
            harness
                .json(GRAPH, &at("a.pdf"), file("F1", "a.pdf", "ROOT"))
                .await;
            harness
                .first(GRAPH, &at("2027"), 1, ok(new_folder("NEW", "2027")))
                .await;
            harness.on(GRAPH, &at("2027"), now).await;
            // What a folder that Graph does not find is looked for with.
            let web =
                "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com\
                       %2Fsites%2Ffinance%2FDocs%2F2027%27";
            let gone = sharepoint_error(404, "-2147024894, System.IO.FileNotFoundException");
            harness.on(TENANT, web, gone).await;
            harness
                .on(GRAPH, &child("D1", "NEW", "b.pdf"), absent())
                .await;
            let run = harness.run(args).await.expect(1);
            assert!(message(&run).contains(said), "{}", message(&run));
            assert_eq!(harness.written(GRAPH).await, 0);
        }
    }
}

#[tokio::test]
async fn the_original_of_a_copy_is_looked_at_last() {
    let harness = copying("b.pdf", started(TENANT), ok(copy_of("b.pdf"))).await;
    harness.on(TENANT, MONITOR, done("C1")).await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
        .await;
    harness.run(COPY_ARGS).await.expect(0);
    let asked = harness.asked(GRAPH).await;
    let sent = asked
        .iter()
        .position(|line| line.ends_with(COPY))
        .unwrap_or_else(|| panic!("{asked:?}"));
    assert!(asked[sent - 1].contains(&by_id()), "{asked:?}");
}

/// Only an Office file that stays one can be rewritten, and only a size that
/// is known shows it.
#[tokio::test]
async fn another_file_that_is_given_an_office_name_is_not_called_rewritten() {
    let harness = ready("D2").await;
    harness
        .first(GRAPH, &child("D2", "NEW", "b.docx"), 2, absent())
        .await;
    let mut made = copy_of("b.docx");
    made["size"] = 7.into();
    harness
        .json(GRAPH, &child("D2", "NEW", "b.docx"), made)
        .await;
    let body = json!({"name": "b.docx", "parentReference": {"driveId": "D2", "id": "NEW"}});
    harness.on_write(GRAPH, COPY, &body, started(TENANT)).await;
    harness.on(TENANT, MONITOR, done("C1")).await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
        .await;
    let args = [
        &COPY_ARGS[..3],
        &["/sites/finance/Docs/2027/b.docx"],
        &COPY_ARGS[4..],
    ]
    .concat();
    let run = harness.run(&args).await.expect(4);
    assert_eq!(run.json()["results"]["check"], "different");
}

#[tokio::test]
async fn a_rename_and_an_office_copy_with_something_unsaid_are_not_verified() {
    let harness = ready("D1").await;
    harness
        .on(GRAPH, &child("D1", "ROOT", "b.pdf"), absent())
        .await;
    let mut unnamed = file("F1", "b.pdf", "ROOT");
    unnamed["name"] = Value::Null;
    let body = json!({"name": "b.pdf"});
    harness
        .on_patch(GRAPH, ITEM, TAG, &body, ok(unnamed.clone()))
        .await;
    harness.json(GRAPH, &by_id(), unnamed).await;
    let run = harness.run(RENAME).await.expect(4);
    assert_eq!(run.json()["results"]["check"], "unverified");

    let harness = ready("D2").await;
    harness
        .json(GRAPH, &at("a.docx"), file("F1", "a.docx", "ROOT"))
        .await;
    let target = child("D2", "NEW", "b.docx");
    harness.first(GRAPH, &target, 2, absent()).await;
    let mut made = copy_of("b.docx");
    made["size"] = Value::Null;
    made["file"]["hashes"]["quickXorHash"] = "OTHER".into();
    harness.json(GRAPH, &target, made).await;
    let body = json!({"name": "b.docx", "parentReference": {"driveId": "D2", "id": "NEW"}});
    harness.on_write(GRAPH, COPY, &body, started(TENANT)).await;
    harness.on(TENANT, MONITOR, done("C1")).await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.docx", "ROOT"))
        .await;
    let args = [
        "file",
        "copy",
        "/sites/finance/Docs/a.docx",
        "/sites/finance/Docs/2027/b.docx",
        "--yes",
        "--json",
    ];
    let run = harness.run(&args).await.expect(4);
    assert_eq!(run.json()["results"]["check"], "different");
}

/// The requests to a host: the method of each, and whether it had a token.
async fn methods(harness: &Harness, host: &str) -> Vec<(String, bool)> {
    let requests = harness.server(host).received_requests().await.unwrap();
    let all = requests.iter().map(|request| {
        let signed = request.headers.contains_key("authorization");
        (request.method.to_string(), signed)
    });
    all.collect()
}

/// The length of the wait for a copy, and of its longest pause: `COPY_WAIT`
/// and `LONGEST_PAUSE` in `src/commands/relocate.rs`.
const COPY_WAIT: Duration = Duration::from_secs(300);
const LONGEST_PAUSE: Duration = Duration::from_secs(10);

/// R-23, the wait. A copy that never ends is asked about with reads alone,
/// without a token, each pause twice the one before up to ten seconds, and
/// not beyond five minutes. Then the new place and the original are looked
/// at, and the copy is not called done.
#[tokio::test]
async fn r23_a_copy_is_polled_with_reads_until_a_deadline() {
    // The pauses that fit: 1, 2, 4 and 8 seconds, and then 28 of ten. One
    // more would end at 305 seconds.
    let mut pauses: Vec<Duration> = [1, 2, 4, 8].map(Duration::from_secs).to_vec();
    pauses.extend([LONGEST_PAUSE; 28]);
    let whole: Duration = pauses.iter().sum();
    assert_eq!(whole, Duration::from_secs(295));
    assert!(whole < COPY_WAIT && whole + LONGEST_PAUSE > COPY_WAIT);

    let harness = copying("b.pdf", started(TENANT), absent()).await;
    harness.on(TENANT, MONITOR, state("inProgress")).await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
        .await;
    let run = harness.run(COPY_ARGS).await.expect(4);
    assert_eq!(run.json()["results"]["check"], "unverified");
    assert_eq!(run.json()["results"]["applied"], Value::Null);
    assert_eq!(harness.clock.sleeps(), pauses);
    // A question before each pause, and one after the last.
    let polls = methods(&harness, TENANT).await;
    assert_eq!(polls.len(), pauses.len() + 1);
    assert!(
        polls.iter().all(|poll| *poll == ("GET".to_owned(), false)),
        "{polls:?}"
    );
    // One request changed something: the copy itself. Everything after it
    // was a read, and the last of them asked for the original.
    let graph = harness.asked(GRAPH).await;
    let verbs = methods(&harness, GRAPH).await;
    let sent = verbs.iter().position(|(verb, _)| verb == "POST").unwrap();
    assert!(graph[sent].ends_with(COPY), "{graph:?}");
    assert!(
        verbs[sent + 1..].iter().all(|(verb, _)| verb == "GET"),
        "{verbs:?}"
    );
    assert_eq!(harness.written(GRAPH).await, 1);
    assert_eq!(
        graph[sent + 1..],
        [child("D2", "NEW", "b.pdf"), by_id()],
        "{graph:?}"
    );
}

/// R-23, the wait that SharePoint asks for: it is made as long as it fits in
/// the five minutes, and the question is not put again after them.
#[tokio::test]
async fn r23_a_wait_that_the_status_address_asks_for_ends_at_the_deadline_too() {
    let harness = copying("b.pdf", started(TENANT), absent()).await;
    let slow = state("inProgress").insert_header("retry-after", "120");
    harness.on(TENANT, MONITOR, slow).await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
        .await;
    let run = harness.run(COPY_ARGS).await.expect(4);
    assert_eq!(run.json()["results"]["check"], "unverified");
    let asked = Duration::from_secs(120);
    assert_eq!(harness.clock.sleeps(), [asked, asked]);
    let polls = methods(&harness, TENANT).await;
    assert_eq!(polls, vec![("GET".to_owned(), false); 3]);
    assert_eq!(harness.written(GRAPH).await, 1);
}

/// R-23, the deadline to the second. After a pause of 150 seconds half of
/// the wait is left. A second pause of 150 would end at the deadline and not
/// before it, so it is not made. One of 149 ends a second before it, and is
/// made. A deadline of 299 seconds would not make the second, and one of 301
/// would make the first.
#[tokio::test]
async fn r23_the_deadline_for_a_copy_is_five_minutes_to_the_second() {
    let half = COPY_WAIT / 2;
    let short = half - Duration::from_secs(1);
    for (then, pauses) in [(half, vec![half]), (short, vec![half, short])] {
        let harness = copying("b.pdf", started(TENANT), absent()).await;
        let asks = |wait: Duration| {
            state("inProgress").insert_header("retry-after", wait.as_secs().to_string().as_str())
        };
        harness.first(TENANT, MONITOR, 1, asks(half)).await;
        harness.on(TENANT, MONITOR, asks(then)).await;
        harness
            .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
            .await;
        let run = harness.run(COPY_ARGS).await.expect(4);
        assert_eq!(run.json()["results"]["check"], "unverified");
        assert_eq!(harness.clock.sleeps(), pauses, "{then:?}");
        // A question before each pause, and one before the pause that was
        // not made.
        let polls = methods(&harness, TENANT).await;
        assert_eq!(polls.len(), pauses.len() + 1, "{then:?}");
    }
}

/// R-23, the original. After a copy that ended well the original is asked
/// for by its id, with a read, and has to be the file that it was, in the
/// place where it was. Otherwise the copy is not called verified.
#[tokio::test]
async fn r23_a_copy_leaves_the_source_in_place() {
    let moved = file("F1", "a.pdf", "NEW");
    let renamed = file("F1", "b.pdf", "ROOT");
    // An answer with the old name and place that is about something else:
    // another file, or one in another library.
    let another = file("F9", "a.pdf", "ROOT");
    let mut elsewhere = file("F1", "a.pdf", "ROOT");
    elsewhere["parentReference"]["driveId"] = "D9".into();
    for (after, code, check) in [
        (ok(file("F1", "a.pdf", "ROOT")), 0, "verified"),
        (ok(another), 4, "unverified"),
        (ok(elsewhere), 4, "unverified"),
        (absent(), 4, "different"),
        (ok(moved), 4, "different"),
        (ok(renamed), 4, "different"),
        (graph_error(403, "accessDenied"), 4, "unverified"),
    ] {
        let harness = copying("b.pdf", started(TENANT), ok(copy_of("b.pdf"))).await;
        harness.on(TENANT, MONITOR, done("C1")).await;
        // Before the request, and after the copy.
        let before = ok(file("F1", "a.pdf", "ROOT"));
        harness.first(GRAPH, &by_id(), 1, before).await;
        harness.on(GRAPH, &by_id(), after).await;
        let run = harness.run(COPY_ARGS).await.expect(code);
        assert_eq!(run.json()["results"]["check"], check);
        // The copy is the only write: nothing deletes, moves or renames the
        // original, and nothing is sent to its address but reads.
        let graph = harness.asked(GRAPH).await;
        let verbs = methods(&harness, GRAPH).await;
        let writes: Vec<&String> = graph
            .iter()
            .zip(&verbs)
            .filter(|(_, (verb, _))| verb != "GET")
            .map(|(target, _)| target)
            .collect();
        assert_eq!(writes, [COPY], "{graph:?}");
        assert_eq!(graph.last().unwrap(), &by_id(), "{graph:?}");
        assert_eq!(graph.iter().filter(|one| **one == by_id()).count(), 2);
        let polls = methods(&harness, TENANT).await;
        assert_eq!(polls, [("GET".to_owned(), false)]);
    }
}

/// Observed: a copy that has ended answers 200. Assumption: one that has not
/// answers 202, as Microsoft documents for other long operations. `spo` reads
/// the `status` in the body under either, so that it does not matter which
/// of them SharePoint sends.
#[tokio::test]
async fn a_copy_is_followed_whether_its_status_comes_with_200_or_202() {
    let ended = |http: u16| json_response(http, json!({"status": "completed", "resourceId": "C1"}));
    let failed = |http: u16| {
        let error = json!({"code": "nameAlreadyExists"});
        json_response(http, json!({"status": "failed", "error": error}))
    };
    for (waiting, end, found, code, check) in [
        (200, ended(200), ok(copy_of("b.pdf")), 0, "verified"),
        (202, ended(200), ok(copy_of("b.pdf")), 0, "verified"),
        (200, ended(202), ok(copy_of("b.pdf")), 0, "verified"),
        (202, ended(202), ok(copy_of("b.pdf")), 0, "verified"),
        (200, failed(200), absent(), 4, "different"),
        (202, failed(202), absent(), 4, "different"),
    ] {
        let harness = copying("b.pdf", started(TENANT), found).await;
        let working = working(waiting, "inProgress");
        harness.first(TENANT, MONITOR, 2, working).await;
        harness.on(TENANT, MONITOR, end).await;
        harness
            .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
            .await;
        let run = harness
            .run(&[COPY_ARGS, &["--verbose"]].concat())
            .await
            .expect(code);
        assert_eq!(run.json()["results"]["check"], check, "{waiting}");
        // Two that say it works, with a pause after each, and the end.
        assert_eq!(methods(&harness, TENANT).await.len(), 3, "{waiting}");
        let pauses = [1, 2].map(Duration::from_secs);
        assert_eq!(harness.clock.sleeps(), pauses, "{waiting}");
        let notes = run.stderr();
        assert_eq!(notes.matches("the copy is in progress").count(), 2);
        let end = if code == 0 { "completed" } else { "has failed" };
        assert!(notes.contains(end), "{notes}");
    }
}

/// R-06, for the wait for a copy. The token ends while the copy is waited
/// for. The status address is itself the permission and gets no token, so
/// nothing is renewed for it. The first read on Graph after the wait gets a
/// new token, once, and the look at the original uses it too.
#[tokio::test]
async fn r06_a_token_that_expires_while_a_copy_is_waited_for_is_renewed() {
    let harness = copying("b.pdf", started(TENANT), ok(copy_of("b.pdf"))).await;
    // Six pauses, 35 seconds together.
    harness.first(TENANT, MONITOR, 6, state("inProgress")).await;
    harness.on(TENANT, MONITOR, done("C1")).await;
    harness
        .json(GRAPH, &by_id(), file("F1", "a.pdf", "ROOT"))
        .await;
    let renewed = token(
        "canary-graph-access-0002",
        "canary-refresh-0002",
        &graph_scope(Access::Write),
    );
    harness
        .redeem(
            &ms_spo_cli::auth::graph_scope(Access::Write),
            json_response(200, renewed),
        )
        .await;
    // The token is good for an hour, and is not used in its last minute.
    harness.clock.advance(Duration::from_secs(58 * 60 + 30));
    let run = harness.run(COPY_ARGS).await.expect(0);
    assert_eq!(run.json()["results"]["check"], "verified");
    let waited: Duration = harness.clock.sleeps().iter().sum();
    assert_eq!(waited, Duration::from_secs(35));

    let requests = harness.graph.received_requests().await.unwrap();
    let tokens: Vec<(String, String)> = requests
        .iter()
        .map(|request| {
            let bearer = request.headers["authorization"].to_str().unwrap();
            let verb = request.method.to_string();
            (verb, bearer[bearer.len() - 4..].to_owned())
        })
        .collect();
    let sent = tokens.iter().position(|(verb, _)| verb == "POST").unwrap();
    let (before, after) = tokens.split_at(sent + 1);
    assert!(
        before.iter().all(|(_, token)| token == "0001"),
        "{tokens:?}"
    );
    // The new place, and the original.
    assert_eq!(after.len(), 2, "{tokens:?}");
    assert!(after.iter().all(|(_, token)| token == "0002"), "{tokens:?}");
    let polls = methods(&harness, TENANT).await;
    assert_eq!(polls, vec![("GET".to_owned(), false); 7]);
    assert_eq!(harness.identity.received_requests().await.unwrap().len(), 1);
    assert_eq!(
        harness.stored(ALEX).unwrap()["refresh_token"],
        "canary-refresh-0002"
    );
}
