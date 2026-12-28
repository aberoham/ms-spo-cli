//! `group member add` and `group member remove`, whole, against mock hosts.

mod support;

use ms_spo_cli::model::access::Assignment;
use ms_spo_cli::model::group::{Group, Member};
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const BASE: &str = "/sites/finance/_api/web";
const SAM: &str = "i:0#.f|membership|sam@contoso.example";

fn person(id: u32, login: &str, email: &str) -> Value {
    json!({"Id": id, "Title": "Somebody", "LoginName": login, "Email": email, "PrincipalType": 1,
           "IsSiteAdmin": false})
}

fn sam() -> Value {
    person(11, SAM, "sam@contoso.example")
}

fn alex() -> Value {
    person(12, &format!("i:0#.f|membership|{ALEX}"), ALEX)
}

fn users() -> String {
    format!("{BASE}/sitegroups(5)/users?$select={}", Member::SELECT)
}

fn list(members: &[Value]) -> ResponseTemplate {
    json_response(200, json!({ "value": members }))
}

/// The group, by its name and its id, and what it may do.
async fn ready(title: &str) -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    let group = json!({"Id": 5, "Title": title});
    for by in ["sitegroups/getbyname('Visitors')", "sitegroups(5)"] {
        let target = format!("{BASE}/{by}?$select={}", Group::SELECT);
        harness.json(TENANT, &target, group.clone()).await;
    }
    let select = Assignment::SELECT.replace('/', "%2F");
    let target =
        format!("{BASE}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings");
    let given = json!({"value": [{
        "PrincipalId": 5,
        "Member": {"Id": 5, "Title": title, "LoginName": title, "PrincipalType": 8},
        "RoleDefinitionBindings": [{"Id": 1, "Name": "Read", "RoleTypeKind": 2}]}]});
    harness.json(TENANT, &target, given).await;
    harness
}

fn args<'a>(verb: &'a str, who: &'a str) -> Vec<&'a str> {
    vec![
        "group",
        "member",
        verb,
        "/sites/finance",
        "Visitors",
        who,
        "--yes",
        "--json",
    ]
}

#[tokio::test]
async fn somebody_is_added_once_and_the_plan_says_what_they_get() {
    for (answer, after, exit, check) in [
        (
            json_response(201, sam()),
            list(&[alex(), sam()]),
            0,
            "verified",
        ),
        (json_response(201, sam()), list(&[alex()]), 4, "different"),
        (
            json_response(201, sam()),
            sharepoint_error(403, "-1, X"),
            4,
            "unverified",
        ),
        (
            ResponseTemplate::new(503),
            list(&[alex(), sam()]),
            4,
            "unverified",
        ),
        (ResponseTemplate::new(503), list(&[alex()]), 4, "unverified"),
    ] {
        let harness = ready("Visitors").await;
        harness.first(TENANT, &users(), 2, list(&[alex()])).await;
        harness.on(TENANT, &users(), after).await;
        let target = format!("{BASE}/sitegroups(5)/users");
        let body = json!({ "LoginName": SAM });
        harness.on_write(TENANT, &target, &body, answer).await;
        let run = harness.run(&args("add", "Sam@contoso.example")).await;
        let value = run.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
        let effects = value["results"]["plan"]["effects"].to_string();
        assert!(effects.contains("this on the site: Read"), "{effects}");
        assert!(effects.contains("other places"), "{effects}");
        assert_eq!(harness.written(TENANT).await, 1);
    }
}

#[tokio::test]
async fn somebody_is_removed_by_the_id_that_the_group_shows() {
    for (answer, after, exit, check) in [
        (
            json_response(200, json!({"odata.null": true})),
            list(&[alex()]),
            0,
            "verified",
        ),
        (ResponseTemplate::new(200), list(&[alex()]), 0, "verified"),
        (
            ResponseTemplate::new(200),
            list(&[alex(), sam()]),
            4,
            "different",
        ),
        (
            ResponseTemplate::new(200),
            sharepoint_error(403, "-1, X"),
            4,
            "unverified",
        ),
        (ResponseTemplate::new(503), list(&[alex()]), 4, "unverified"),
    ] {
        let harness = ready("Visitors").await;
        harness
            .first(TENANT, &users(), 2, list(&[alex(), sam()]))
            .await;
        harness.on(TENANT, &users(), after).await;
        let target = format!("{BASE}/sitegroups(5)/users/removebyid(11)");
        harness
            .on_change("POST", TENANT, &target, None, answer)
            .await;
        let run = harness.run(&args("remove", "sam@contoso.example")).await;
        let value = run.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
        assert_eq!(value["results"]["result"]["member"]["loginName"], SAM);
        assert_eq!(harness.written(TENANT).await, 1);
    }
}

/// No write is mounted: sending one would fail the test.
#[tokio::test]
async fn a_change_that_is_not_plainly_the_one_asked_for_is_not_sent() {
    let twin = person(13, "i:0#.f|membership|old", "sam@contoso.example");
    for (verb, members, says) in [
        ("add", list(&[sam()]), "in the group already"),
        ("remove", list(&[alex()]), "nobody in the group"),
        (
            "remove",
            list(&[twin, person(14, "x|y", "sam@contoso.example")]),
            "several members",
        ),
        (
            "add",
            list(&[json!({"Id": 1})]),
            "who one of the members is",
        ),
        ("remove", sharepoint_error(403, "-1, X"), "nothing was sent"),
    ] {
        let harness = ready("Visitors").await;
        harness.on(TENANT, &users(), members).await;
        let run = harness.run(&args(verb, "sam@contoso.example")).await;
        let error = run.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{message}");
    }
    // Somebody else is quicker.
    for (verb, before, now) in [
        ("add", vec![], vec![sam()]),
        ("remove", vec![sam()], vec![]),
    ] {
        let harness = ready("Visitors").await;
        harness.first(TENANT, &users(), 1, list(&before)).await;
        harness.on(TENANT, &users(), list(&now)).await;
        let run = harness.run(&args(verb, "sam@contoso.example")).await;
        let error = run.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("has changed since the plan"), "{message}");
    }
    let harness = Harness::new().await;
    let run = harness.run(&args("add", "Sam Rivera")).await.expect(1);
    assert!(run.stdout().contains("PERSON takes the address"));
}

#[tokio::test]
async fn the_group_behind_a_link_is_left_alone() {
    let harness = Harness::signed_in(Access::Write).await;
    let title = "SharingLinks.x.OrganizationEdit.y";
    let target = format!("{BASE}/sitegroups(5)?$select={}", Group::SELECT);
    harness
        .json(TENANT, &target, json!({"Id": 5, "Title": title}))
        .await;
    let args = [
        "group",
        "member",
        "add",
        "/sites/finance",
        "5",
        "sam@contoso.example",
        "--yes",
    ];
    let run = harness.run(&args).await.expect(1);
    assert!(run.stderr().contains("sharing link"), "{}", run.stderr());
}

#[tokio::test]
async fn the_plan_warns_and_the_safety_options_hold() {
    let everyone = "c:0-.f|rolemanager|spo-grid-all-users/00000000-0000-4000-8000-000000000002";
    for (verb, who, says) in [
        ("add", everyone, "everyone except guests"),
        ("remove", ALEX, "signed in with"),
    ] {
        let harness = ready("Visitors").await;
        harness.on(TENANT, &users(), list(&[alex()])).await;
        let args = args(verb, who);
        let refused = harness.run(&[&args[..], &["--no-write"]].concat()).await;
        assert_eq!(refused.expect(1).json()["error"]["code"], "WriteRefused");
        assert!(harness.asked(TENANT).await.is_empty());
        let plan = harness.run(&[&args[..], &["--dry-run"]].concat()).await;
        let plan = plan.expect(0).json()["results"].clone();
        assert_eq!(plan["applied"], false);
        let warnings = plan["plan"]["warnings"].to_string();
        assert!(warnings.contains(says), "{warnings}");
    }
}
