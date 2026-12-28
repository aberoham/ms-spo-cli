//! `link create` and `link revoke`, whole, against mock hosts.

mod support;

use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const FILE: &str = "/sites/finance/Docs/a.pdf";
const ITEM: &str = "/v1.0/drives/D1/items/F1";
const LINK: &str = "https://contoso.sharepoint.com/:b:/s/finance/canaryShareId0001";

fn link(id: &str, kind: &str, scope: &str) -> Value {
    json!({"id": id, "roles": ["read"], "link": {"type": kind, "scope": scope, "webUrl": LINK}})
}

async fn ready(folder: bool) -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    let mut item = new_folder("F1", "a.pdf");
    if !folder {
        item["folder"] = Value::Null;
        item["file"] = json!({});
    }
    let address = format!("https://{TENANT}{FILE}");
    let share = ms_spo_cli::path::share_id(&address);
    let target = format!("/v1.0/shares/{share}/driveItem?{ITEM_QUERY}");
    harness.json(GRAPH, &target, item).await;
    harness
}

async fn has(harness: &Harness, links: &[Value]) {
    let target = format!("{ITEM}/permissions");
    harness
        .json(GRAPH, &target, json!({ "value": links }))
        .await;
}

fn one(id: &str) -> String {
    format!("{ITEM}/permissions/{id}")
}

fn create<'a>(rest: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["link", "create", FILE, "--yes", "--json"];
    args.extend(rest);
    args
}

const REVOKE: &[&str] = &["link", "revoke", FILE, "--id", "L1", "--yes", "--json"];

#[tokio::test]
async fn a_link_is_made_for_whom_the_plan_says_and_read_back() {
    let body = json!({"type": "view", "scope": "organization", "retainInheritedPermissions": true});
    let wanted = link("L1", "view", "organization");
    for (status, found, before, exit, check) in [
        (
            201,
            json_response(200, wanted.clone()),
            vec![],
            0,
            "verified",
        ),
        // Graph gave one that was there.
        (
            200,
            json_response(200, wanted.clone()),
            vec![wanted.clone()],
            0,
            "verified",
        ),
        (
            201,
            json_response(200, link("L1", "edit", "organization")),
            vec![],
            4,
            "different",
        ),
        (
            201,
            json_response(200, link("L1", "view", "anonymous")),
            vec![],
            4,
            "different",
        ),
        (
            201,
            json_response(200, link("L2", "view", "organization")),
            vec![],
            4,
            "unverified",
        ),
        (
            201,
            graph_error(404, "itemNotFound"),
            vec![],
            4,
            "unverified",
        ),
    ] {
        let harness = ready(false).await;
        has(&harness, &before).await;
        let made = json_response(status, wanted.clone());
        let target = format!("{ITEM}/createLink");
        harness.on_write(GRAPH, &target, &body, made).await;
        harness.on(GRAPH, &one("L1"), found).await;
        let run = harness.run(&create(&["--scope", "organization"])).await;
        let value = run.expect(exit).json();
        let results = &value["results"];
        assert_eq!(results["check"], check);
        assert_eq!(results["result"]["webUrl"], LINK);
        let existed = !before.is_empty();
        assert_eq!(results["result"]["existedBefore"] == true, existed);
        let warnings = results["plan"]["warnings"].to_string();
        assert_eq!(warnings.contains("exists already"), existed, "{warnings}");
        let effects = results["plan"]["effects"].to_string();
        assert!(effects.contains("anyone signed in to your organisation"));
        assert!(effects.contains("permissions of its own"), "{effects}");
        assert_eq!(harness.written(GRAPH).await, 1);
    }
}

#[tokio::test]
async fn a_link_for_anyone_warns_and_its_end_is_checked() {
    let time = "2027-01-31T09:00:00Z";
    let body = json!({"type": "edit", "scope": "anonymous", "retainInheritedPermissions": true,
                      "expirationDateTime": time});
    for (shown, exit) in [
        (json!(time), 0),
        (json!("2027-01-01T00:00:00Z"), 4),
        (Value::Null, 4),
    ] {
        let harness = ready(true).await;
        has(&harness, &[]).await;
        let mut made = link("L1", "edit", "anonymous");
        made["expirationDateTime"] = shown;
        let target = format!("{ITEM}/createLink");
        let answer = json_response(201, made.clone());
        harness.on_write(GRAPH, &target, &body, answer).await;
        harness.json(GRAPH, &one("L1"), made).await;
        let args = create(&["--scope", "anyone", "--type", "edit", "--expires", time]);
        let plan = harness.run(&args).await.expect(exit).json()["results"]["plan"].clone();
        let warnings = plan["warnings"].to_string();
        assert!(warnings.contains("outside your organisation"), "{warnings}");
        assert!(plan["effects"]
            .to_string()
            .contains("everything in the folder"));
    }
}

#[tokio::test]
async fn a_link_that_may_have_been_made_is_not_made_again() {
    let harness = ready(false).await;
    has(&harness, &[]).await;
    let body = json!({"type": "view", "scope": "organization", "retainInheritedPermissions": true});
    let answer = ResponseTemplate::new(503);
    let target = format!("{ITEM}/createLink");
    harness.on_write(GRAPH, &target, &body, answer).await;
    let run = harness.run(&create(&["--scope", "organization"])).await;
    let value = run.expect(4).json();
    assert_eq!(value["results"]["check"], "unverified");
    assert_eq!(harness.written(GRAPH).await, 1);
}

#[tokio::test]
async fn a_link_is_revoked_once_and_only_a_404_says_that_it_is_gone() {
    let mut there = link("L1", "view", "users");
    there["grantedToIdentitiesV2"] = json!([{"user": {"email": "sam@contoso.example"}}]);
    let missing = || graph_error(404, "itemNotFound");
    for (answer, after, exit, check) in [
        (ResponseTemplate::new(204), missing(), 0, "verified"),
        (
            ResponseTemplate::new(204),
            json_response(200, there.clone()),
            4,
            "different",
        ),
        (
            ResponseTemplate::new(204),
            graph_error(403, "accessDenied"),
            4,
            "unverified",
        ),
        (ResponseTemplate::new(503), missing(), 4, "unverified"),
    ] {
        let harness = ready(false).await;
        let read = json_response(200, there.clone());
        harness.first(GRAPH, &one("L1"), 2, read).await;
        harness
            .on_change("DELETE", GRAPH, &one("L1"), None, answer)
            .await;
        harness.on(GRAPH, &one("L1"), after).await;
        let value = harness.run(REVOKE).await.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
        let effects = value["results"]["plan"]["effects"].to_string();
        assert!(effects.contains("sam@contoso.example"), "{effects}");
        assert!(effects.contains("cannot be brought back"), "{effects}");
        assert_eq!(harness.written(GRAPH).await, 1);
    }
}

/// No write is mounted: sending one would fail the test.
#[tokio::test]
async fn what_is_not_this_items_link_is_not_revoked() {
    let mut inherited = link("L1", "view", "users");
    inherited["inheritedFrom"] = json!({"id": "F0"});
    for (found, says) in [
        (
            json_response(200, json!({"id": "L1", "roles": ["owner"]})),
            "not a link",
        ),
        (
            json_response(200, link("L2", "view", "users")),
            "not about the id",
        ),
        (json_response(200, inherited), "folder above"),
        (graph_error(404, "itemNotFound"), "no link with that id"),
        (graph_error(403, "accessDenied"), "could not be read"),
    ] {
        let harness = ready(false).await;
        harness.on(GRAPH, &one("L1"), found).await;
        let error = harness.run(REVOKE).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{message}");
    }
    // It changes between the plan and the request.
    let harness = ready(false).await;
    let first = json_response(200, link("L1", "view", "users"));
    harness.first(GRAPH, &one("L1"), 1, first).await;
    harness
        .json(GRAPH, &one("L1"), link("L1", "edit", "users"))
        .await;
    let error = harness.run(REVOKE).await.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("has changed since the plan"), "{message}");
}

#[tokio::test]
async fn the_safety_options_hold_for_links() {
    for args in [create(&["--scope", "organization"]), REVOKE.to_vec()] {
        let harness = ready(false).await;
        has(&harness, &[]).await;
        harness
            .json(GRAPH, &one("L1"), link("L1", "view", "users"))
            .await;
        let refused = harness.run(&[&args[..], &["--no-write"]].concat()).await;
        assert_eq!(refused.expect(1).json()["error"]["code"], "WriteRefused");
        assert!(harness.asked(GRAPH).await.is_empty());
        let plan = harness.run(&[&args[..], &["--dry-run"]].concat()).await;
        assert_eq!(plan.expect(0).json()["results"]["applied"], false);
    }
    // Refused before any request.
    let harness = Harness::new().await;
    for (args, says) in [
        (create(&[]), "--scope"),
        (
            create(&["--scope", "anyone", "--expires", "tomorrow"]),
            "in UTC",
        ),
        (
            vec!["link", "revoke", FILE, "--id", LINK, "--json"],
            "not the address",
        ),
    ] {
        let run = harness.run(&args).await.expect(1);
        assert!(run.stdout().contains(says), "{}", run.stdout());
    }
}
