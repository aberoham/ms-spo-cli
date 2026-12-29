//! `item create`, `item set` and `item delete`, whole, against mock hosts.

mod support;

use ms_spo_cli::model::list::{Column, List};
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const ID: &str = "00000000-0000-4000-8000-000000000071";
const TAG: &str = "\"00000000-0000-4000-8000-0000000000bb,3\"";
const NEWER: &str = "\"00000000-0000-4000-8000-0000000000bb,4\"";

fn list() -> String {
    format!("/sites/finance/_api/web/lists(guid'{ID}')")
}

/// The list, and its columns.
async fn ready(base_type: u8) -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    let by_title = format!(
        "/sites/finance/_api/web/lists/getbytitle('Invoices')?$select={}&$expand=RootFolder",
        List::SELECT.replace('/', "%2F")
    );
    let about = json!({"Id": ID, "Title": "Invoices", "BaseType": base_type});
    harness.json(TENANT, &by_title, about).await;
    let column = |name: &str, kind: &str, read_only: bool| {
        json!({
            "Id": name, "EntityPropertyName": name, "InternalName": name, "Title": name, "TypeAsString": kind,
            "Required": false, "ReadOnlyField": read_only, "Hidden": false,
            "Choices": (kind == "Choice").then(|| json!(["Open", "Paid"])),
        })
    };
    let mut region = column("Region", "Text", false);
    region["Required"] = true.into();
    let columns = json!({"value": [
        region, column("Title", "Text", false), column("Amount", "Number", false),
        column("Status", "Choice", false), column("Paid", "Boolean", false),
        column("Owner", "User", false), column("Modified", "DateTime", true),
    ]});
    let target = format!("{}/fields?$select={}", list(), Column::SELECT);
    harness.json(TENANT, &target, columns).await;
    harness
}

fn row(fields: &Value, e_tag: Option<&str>) -> ResponseTemplate {
    let mut row = json!({"Id": 7, "FileSystemObjectType": 0});
    for (name, value) in fields.as_object().unwrap() {
        row[name] = value.clone();
    }
    let answer = json_response(200, row);
    match e_tag {
        Some(e_tag) => answer.insert_header("ETag", e_tag),
        None => answer,
    }
}

fn run<'a>(command: &'a str, rest: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["item", command, "/sites/finance", "Invoices"];
    args.extend(rest);
    args.extend(["--yes", "--json"]);
    args
}

#[tokio::test]
async fn a_row_is_created_with_the_types_of_its_columns_and_read_back() {
    let sent = json!({"Title": "007", "Amount": 12.5, "Paid": true, "Status": "Lost"});
    for (shown, exit, check) in [
        (sent.clone(), 0, "verified"),
        (
            json!({"Title": "007", "Amount": 12, "Paid": true, "Status": "Lost"}),
            4,
            "different",
        ),
        (json!({"Title": "007"}), 4, "unverified"),
    ] {
        let harness = ready(0).await;
        harness
            .on_write(
                TENANT,
                &format!("{}/items", list()),
                &sent,
                json_response(201, json!({"Id": 7})),
            )
            .await;
        let read = format!(
            "{}/items(7)?$select=Id,Title,Amount,Paid,Status,FileSystemObjectType",
            list()
        );
        harness.on(TENANT, &read, row(&shown, None)).await;
        let args = run(
            "create",
            &[
                "--field",
                "Title=007",
                "--field",
                "Amount=12.5",
                "--field",
                "Paid=true",
                "--field",
                "Status=Lost",
            ],
        );
        let value = harness.run(&args).await.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
        assert_eq!(harness.written(TENANT).await, 1);
        assert_eq!(value["results"]["result"]["id"], 7);
        let warnings = value["results"]["plan"]["warnings"].to_string();
        assert!(warnings.contains("not one of the choices"), "{warnings}");
        // SharePoint takes such a row (Observed), so the plan has to say it.
        assert!(
            warnings.contains("a value in Region, and none"),
            "{warnings}"
        );
    }
}

/// Without a clear answer nobody knows the row's id.
#[tokio::test]
async fn a_row_that_may_have_been_created_is_not_created_again() {
    let harness = ready(0).await;
    harness
        .on_write(
            TENANT,
            &format!("{}/items", list()),
            &json!({"Title": "x"}),
            ResponseTemplate::new(503),
        )
        .await;
    let run = harness.run(&run("create", &["--field", "Title=x"])).await;
    let value = run.expect(4).json();
    assert_eq!(value["results"]["check"], "unverified");
    assert_eq!(harness.written(TENANT).await, 1);
    assert_eq!(value["results"]["applied"], Value::Null);
    let reasons = value["outcome"]["reasons"].to_string();
    assert!(reasons.contains("spo item list"), "{reasons}");
}

#[tokio::test]
async fn a_change_pins_the_version_and_shows_the_old_value() {
    let read = format!(
        "{}/items(7)?$select=Id,Status,Amount,FileSystemObjectType",
        list()
    );
    let target = format!("{}/items(7)", list());
    let body = json!({"Status": "Paid", "Amount": null});
    let args = run(
        "set",
        &["7", "--field", "Status=Paid", "--field", "Amount="],
    );
    let old = json!({"Status": "Open", "Amount": 3});
    for (answer, after, exit, check) in [
        (ResponseTemplate::new(204), &body, 0, "verified"),
        (ResponseTemplate::new(204), &old, 4, "different"),
        (ResponseTemplate::new(503), &body, 4, "unverified"),
    ] {
        let harness = ready(1).await;
        harness.first(TENANT, &read, 1, row(&old, Some(TAG))).await;
        harness.on_patch(TENANT, &target, TAG, &body, answer).await;
        harness.on(TENANT, &read, row(after, Some(NEWER))).await;
        let value = harness.run(&args).await.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
        assert_eq!(harness.written(TENANT).await, 1);
        let effects = value["results"]["plan"]["effects"].to_string();
        assert!(
            effects.contains(r#"Status: from \"Open\" to \"Paid\""#),
            "{effects}"
        );
        assert!(effects.contains("Amount: from 3 to empty"), "{effects}");
    }

    let harness = ready(0).await;
    harness.on(TENANT, &read, row(&old, Some(TAG))).await;
    let refusal = sharepoint_error(412, "-1, Microsoft.SharePoint.Client.InvalidClientQuery");
    harness.on_patch(TENANT, &target, TAG, &body, refusal).await;
    let error = harness.run(&args).await.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("has changed since the plan"), "{message}");
}

#[tokio::test]
async fn a_row_is_recycled_only_in_the_version_of_the_plan() {
    let read = format!("{}/items(7)", list());
    let target = format!("{read}/recycle()");
    let args = run("delete", &["7"]);
    let there = json!({"Title": "INV", "FileSystemObjectType": 0});
    let recycled = || {
        json_response(
            200,
            json!({"value": "00000000-0000-4000-8000-000000000031"}),
        )
    };
    let missing = || sharepoint_error(404, "-2130575338, System.ArgumentException");
    for (answer, after, exit, check) in [
        (recycled(), missing(), 0, "verified"),
        (recycled(), row(&there, Some(TAG)), 4, "different"),
        (ResponseTemplate::new(503), missing(), 4, "unverified"),
        (recycled(), sharepoint_error(403, "-1, X"), 4, "unverified"),
    ] {
        let harness = ready(0).await;
        harness
            .first(TENANT, &read, 2, row(&there, Some(TAG)))
            .await;
        harness
            .on_change("POST", TENANT, &target, None, answer)
            .await;
        harness.on(TENANT, &read, after).await;
        let value = harness.run(&args).await.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
        assert_eq!(harness.written(TENANT).await, 1);
        assert_eq!(value["results"]["plan"]["version"], TAG);
    }

    // Somebody changes it between the plan and the request.
    let harness = ready(0).await;
    harness
        .first(TENANT, &read, 1, row(&there, Some(TAG)))
        .await;
    harness.on(TENANT, &read, row(&there, Some(NEWER))).await;
    let error = harness.run(&args).await.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("nothing was sent"), "{message}");
}

/// No write is mounted: sending one would fail the test.
#[tokio::test]
async fn what_cannot_be_written_safely_is_refused_before_it_is_sent() {
    let there = json!({"Title": "INV", "FileSystemObjectType": 0});
    let folder = json!({"FileSystemObjectType": 1});
    let read = format!("{}/items(7)", list());
    let title = format!("{read}?$select=Id,Title,FileSystemObjectType");
    for (base_type, args, says) in [
        (0, run("create", &["--field", "Titel=x"]), "no column Titel"),
        (0, run("create", &["--field", "Modified=x"]), "may write"),
        (0, run("create", &["--field", "Owner=x"]), "type User"),
        (
            0,
            run("create", &["--field", "Amount=1,5"]),
            "a point for decimals",
        ),
        (1, run("create", &["--field", "Title=x"]), "spo file upload"),
        (1, run("delete", &["7"]), "spo file delete"),
    ] {
        let harness = ready(base_type).await;
        let error = harness.run(&args).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{message}");
    }
    for (target, answer, args, says) in [
        (
            &title,
            row(&there, None),
            run("set", &["7", "--field", "Title=x"]),
            "which version",
        ),
        (
            &title,
            row(&there, Some("*")),
            run("set", &["7", "--field", "Title=x"]),
            "one version",
        ),
        (
            &read,
            row(&folder, Some(TAG)),
            run("delete", &["7"]),
            "be a folder",
        ),
        (
            &title,
            row(&folder, Some(TAG)),
            run("set", &["7", "--field", "Title=x"]),
            "be a folder",
        ),
        (
            &read,
            row(&there, Some("*")),
            run("delete", &["7"]),
            "one version",
        ),
        (
            &read,
            row(&there, Some("W/\"x\"")),
            run("delete", &["7"]),
            "one version",
        ),
    ] {
        let harness = ready(0).await;
        harness.on(TENANT, target, answer).await;
        let error = harness.run(&args).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{message}");
    }
    // Before any sign-in or request.
    let harness = Harness::new().await;
    for (fields, says) in [
        (&["--field", "Title"][..], "NAME=VALUE"),
        (&["--field", "Author/Title=x"], "not a part of one"),
        (&["--field", "Title=a", "--field", "title=b"], "twice"),
    ] {
        let run = harness.run(&run("create", fields)).await.expect(1);
        assert!(run.stdout().contains(says), "{}", run.stdout());
    }
}

/// The options that every command which changes the tenant obeys.
#[tokio::test]
async fn the_safety_options_hold_for_rows() {
    let there = json!({"Title": "INV"});
    let read = format!("{}/items(7)", list());
    let title = format!("{read}?$select=Id,Title,FileSystemObjectType");
    for args in [
        run("create", &["--field", "Title=x"]),
        run("set", &["7", "--field", "Title=x"]),
        run("delete", &["7"]),
    ] {
        // No write is mounted, so none may be sent.
        let harness = ready(0).await;
        for target in [&read, &title] {
            harness.on(TENANT, target, row(&there, Some(TAG))).await;
        }
        let refused = harness.run(&[&args[..], &["--no-write"]].concat()).await;
        assert_eq!(refused.expect(1).json()["error"]["code"], "WriteRefused");
        assert!(harness.asked(TENANT).await.is_empty());
        let plan = harness.run(&[&args[..], &["--dry-run"]].concat()).await;
        assert_eq!(plan.expect(0).json()["results"]["applied"], false);
        let other = "0".repeat(64);
        let other = [&args[..], &["--expect-digest", &other]].concat();
        let shown = harness.run(&other).await.expect(3).json();
        assert_eq!(shown["error"]["code"], "DigestMismatch");
    }
}

#[tokio::test]
async fn only_what_changes_is_sent() {
    let read = format!(
        "{}/items(7)?$select=Id,Status,Amount,FileSystemObjectType",
        list()
    );
    let old = json!({"Status": "Open", "Amount": 3});
    let harness = ready(0).await;
    harness.first(TENANT, &read, 1, row(&old, Some(TAG))).await;
    let target = format!("{}/items(7)", list());
    let sent = json!({"Status": "Paid"});
    harness
        .on_patch(TENANT, &target, TAG, &sent, ResponseTemplate::new(204))
        .await;
    let after = format!("{target}?$select=Id,Status,FileSystemObjectType");
    harness.on(TENANT, &after, row(&sent, Some(NEWER))).await;
    let args = run(
        "set",
        &["7", "--field", "Status=Paid", "--field", "Amount=3"],
    );
    harness.run(&args).await.expect(0);

    for (shown, says) in [
        (json!({"Status": "Paid", "Amount": 3}), "already"),
        (json!({"Status": "Open"}), "did not show what Amount"),
    ] {
        let harness = ready(0).await;
        harness.on(TENANT, &read, row(&shown, Some(TAG))).await;
        let error = harness.run(&args).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{message}");
    }
}
