//! `link create` and `link revoke`, whole, against mock hosts.

mod support;

use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const FILE: &str = "/sites/finance/Docs/a.pdf";
const ITEM: &str = "/v1.0/drives/D1/items/F1";
const TAG: &str = "\"{00000000-0000-4000-8000-0000000000AA},3\"";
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
    item["eTag"] = TAG.into();
    harness.json(GRAPH, &there(), item).await;
    // For whose the links are.
    let web = "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com\
               %2Fsites%2Ffinance%2FDocs%2Fa.pdf%27";
    let site = json!({"value": format!("https://{TENANT}/sites/finance")});
    harness.json(TENANT, web, site).await;
    harness
}

fn there() -> String {
    let share = ms_spo_cli::path::share_id(&format!("https://{TENANT}{FILE}"));
    format!("/v1.0/shares/{share}/driveItem?{ITEM_QUERY}")
}

const OWN: &str = "/sites/finance/_api/web/GetFileByServerRelativePath(decodedUrl=\
                  '%2Fsites%2Ffinance%2FDocs%2Fa.pdf')/ListItemAllFields\
                  ?$select=HasUniqueRoleAssignments";

/// Whether the file has permissions of its own.
async fn owns(harness: &Harness, own: Value) {
    let answer = json!({"Id": 1, "HasUniqueRoleAssignments": own});
    harness.json(TENANT, OWN, answer).await;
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
    let odd = json!({"id": "L1", "link": {"type": "view", "webUrl": LINK}});
    let wide = "anonymous";
    let ours = "organization";
    for (status, found, before, exit, check, scope) in [
        (
            201,
            json_response(200, wanted.clone()),
            vec![],
            0,
            "verified",
            json!(ours),
        ),
        // Graph gave one that was there.
        (
            200,
            json_response(200, wanted.clone()),
            vec![wanted.clone()],
            0,
            "verified",
            json!(ours),
        ),
        (
            201,
            json_response(200, link("L1", "edit", ours)),
            vec![],
            4,
            "different",
            json!(ours),
        ),
        (
            201,
            json_response(200, link("L1", "view", wide)),
            vec![],
            4,
            "different",
            json!(wide),
        ),
        (
            201,
            json_response(200, link("L2", "view", wide)),
            vec![],
            4,
            "unverified",
            json!(ours),
        ),
        (
            201,
            json_response(200, odd),
            vec![],
            4,
            "unverified",
            Value::Null,
        ),
        (
            201,
            graph_error(404, "itemNotFound"),
            vec![],
            4,
            "unverified",
            json!(ours),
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
        assert_eq!(results["result"]["scope"], scope, "as it was read back");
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
    for (shown, exit, check) in [
        (json!(time), 0, "verified"),
        (json!("2027-01-31T09:00:00.0000000Z"), 0, "verified"),
        (json!("2027-01-01T00:00:00Z"), 4, "different"),
        (json!("0001-01-01T00:00:00Z"), 4, "different"),
        (Value::Null, 4, "unverified"),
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
        let results = harness.run(&args).await.expect(exit).json()["results"].clone();
        assert_eq!(results["check"], check);
        let plan = &results["plan"];
        let warnings = plan["warnings"].to_string();
        assert!(warnings.contains("outside your organisation"), "{warnings}");
        assert!(plan["effects"]
            .to_string()
            .contains("everything in the folder"));
    }
}

#[tokio::test]
async fn a_link_that_may_have_been_made_is_looked_for_and_not_made_again() {
    let body = json!({"type": "view", "scope": "organization", "retainInheritedPermissions": true});
    let target = format!("{ITEM}/permissions");
    let made = json!({"value": [link("L1", "view", "organization")]});
    let cut = json!({"value": [], "@odata.nextLink": format!("https://{FOREIGN}/more")});
    for (answer, after, says) in [
        (
            ResponseTemplate::new(503),
            json_response(200, made.clone()),
            "has a new link",
        ),
        (
            ResponseTemplate::new(503),
            json_response(200, json!({"value": []})),
            "no new link",
        ),
        (
            ResponseTemplate::new(503),
            graph_error(403, "accessDenied"),
            "could not be read",
        ),
        // "No new link" would be more than the part that came can say.
        (
            ResponseTemplate::new(503),
            json_response(200, cut),
            "could not all be read",
        ),
        (
            json_response(201, json!({"id": "L1"})),
            json_response(200, made),
            "which link",
        ),
    ] {
        let harness = ready(false).await;
        let none = json_response(200, json!({"value": []}));
        harness.first(GRAPH, &target, 1, none).await;
        harness.on(GRAPH, &target, after).await;
        harness
            .on_write(GRAPH, &format!("{ITEM}/createLink"), &body, answer)
            .await;
        let run = harness.run(&create(&["--scope", "organization"])).await;
        let value = run.expect(4).json();
        assert_eq!(value["results"]["check"], "unverified");
        let reasons = value["outcome"]["reasons"].to_string();
        assert!(reasons.contains(says), "{reasons}");
        assert_eq!(harness.written(GRAPH).await, 1);
    }
}

#[tokio::test]
async fn a_link_for_named_people_says_whom_graph_names() {
    let body = json!({"type": "view", "scope": "users", "retainInheritedPermissions": true,
                      "recipients": [{"email": "sam@contoso.example"},
                                     {"email": "kim@partner.contoso.example"}]});
    let sam = json!({"user": {"email": "Sam@contoso.example"}});
    let kim = json!({"siteUser": {"displayName": "Kim",
                     "loginName": "i:0#.f|membership|kim@partner.contoso.example"}});
    let alias = json!({"user": {"email": "k.lee@partner.contoso.example"}});
    let nameless = json!({"user": {}});
    for (people, scope, exit, check, says) in [
        (json!([sam, kim]), "users", 0, "verified", ""),
        (json!([sam, kim, sam]), "users", 0, "verified", ""),
        (
            json!([sam]),
            "users",
            4,
            "unverified",
            "does not show that it is for kim@partner.contoso.example",
        ),
        // The people were not heeded.
        (json!([]), "users", 4, "unverified", "sam@contoso.example"),
        (Value::Null, "users", 4, "unverified", "sam@contoso.example"),
        (
            json!([sam, alias]),
            "users",
            4,
            "unverified",
            "another address of the same person",
        ),
        // An equal link had somebody already.
        (
            json!([sam, kim, alias]),
            "users",
            4,
            "different",
            "also for k.lee@partner.contoso.example",
        ),
        (
            json!([sam, kim, nameless]),
            "users",
            4,
            "unverified",
            "without saying who",
        ),
        // Whoever is in a group could use it.
        (
            json!([sam, {"group": {"email": "kim@partner.contoso.example"}}]),
            "users",
            4,
            "different",
            "a group or an app",
        ),
        (
            json!([sam, {"siteUser": {"email": "kim@partner.contoso.example",
                                      "loginName": "c:0t.c|tenant|1"}}]),
            "users",
            4,
            "different",
            "a group or an app",
        ),
        // One person for two addresses, and two for one.
        (
            json!([{"user": {"email": "sam@contoso.example"},
                    "siteUser": {"loginName": "i:0#.f|membership|kim@partner.contoso.example"}}]),
            "users",
            4,
            "unverified",
            "one person for each address",
        ),
        (
            json!([kim, {"user": {"email": "sam@contoso.example", "id": "1"}},
                   {"user": {"email": "sam@contoso.example", "id": "2"}}]),
            "users",
            4,
            "unverified",
            "one person for each address",
        ),
        (
            json!([kim, {"siteUser": {"email": "sam@contoso.example", "loginName": "i:1"}},
                   {"siteUser": {"email": "sam@contoso.example", "loginName": "i:2"}}]),
            "users",
            4,
            "unverified",
            "one person for each address",
        ),
        (
            json!([{"user": {"email": "sam@contoso.example", "id": "1"}},
                   {"user": {"email": "kim@partner.contoso.example", "id": "1"}}]),
            "users",
            4,
            "unverified",
            "one person for each address",
        ),
        (
            json!([{"user": {"email": "sam@contoso.example", "id": "1"}, "siteUser": {"id": "7"}},
                   {"user": {"email": "kim@partner.contoso.example", "id": "2"},
                    "siteUser": {"id": "7"}}]),
            "users",
            4,
            "unverified",
            "one person for each address",
        ),
        (
            json!([sam, kim]),
            "organization",
            4,
            "different",
            "who can use it",
        ),
    ] {
        let harness = ready(false).await;
        let mut old = link("L0", "view", "users");
        old["grantedToIdentitiesV2"] = json!([{"user": {"email": "lee@contoso.example"}}]);
        has(&harness, &[old]).await;
        let mut made = link("L1", "view", scope);
        made["grantedToIdentitiesV2"] = people;
        let target = format!("{ITEM}/createLink");
        let answer = json_response(201, made.clone());
        harness.on_write(GRAPH, &target, &body, answer).await;
        harness.json(GRAPH, &one("L1"), made).await;
        let args = create(&[
            "--scope",
            "people",
            "--to",
            "Sam@contoso.example",
            "--to",
            "kim@partner.contoso.example",
            "--to",
            "sam@contoso.example",
        ]);
        let value = harness.run(&args).await.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
        let reasons = value["outcome"]["reasons"].to_string();
        assert!(reasons.contains(says), "{reasons}");
        let plan = &value["results"]["plan"];
        let effects = plan["effects"].to_string();
        assert!(effects.contains("only sam@contoso.example, kim@partner.contoso.example"));
        assert!(effects.contains("does not ask for a mail"), "{effects}");
        let warnings = plan["warnings"].to_string();
        assert!(warnings.contains("outside your organisation: kim@partner.contoso.example"));
        assert!(warnings.contains("already for lee@contoso.example"));
        assert!(warnings.contains("cannot tell whether"), "{warnings}");
        if check == "verified" {
            let people = &value["results"]["result"]["people"];
            assert!(people[1]["loginName"]
                .as_str()
                .unwrap()
                .contains("kim@partner.contoso.example"));
        }
        assert!(warnings.contains("for named people exists"), "{warnings}");
        assert_eq!(harness.written(GRAPH).await, 1);
    }
}

#[tokio::test]
async fn an_approval_for_named_people_covers_the_links_that_exist() {
    let args = create(&["--scope", "people", "--to", "sam#ext#@contoso.example"]);
    let old = |who: Value| {
        let mut old = link("L0", "view", "users");
        old["grantedToIdentitiesV2"] = json!([who]);
        old
    };
    // The address stays, but whom it stands for does not.
    let lee = json!({"user": {"email": "lee@contoso.example", "id": "1"}});
    let changed = [
        json!({"user": {"email": "lee@contoso.example", "id": "2"}}),
        json!({"group": {"email": "lee@contoso.example", "id": "1"}}),
        json!({"group": {"email": "lee@contoso.example", "id": "2"}}),
        json!({"application": {"email": "lee@contoso.example", "id": "1"}}),
        json!({"user": {"email": "kim@contoso.example", "id": "1"}}),
    ];
    let mut digests = Vec::new();
    for who in [&lee].into_iter().chain(&changed) {
        let harness = ready(false).await;
        has(&harness, &[old(who.clone())]).await;
        let run = harness.run(&[&args[..], &["--dry-run"]].concat()).await;
        let plan = run.expect(0).json()["results"]["plan"].clone();
        let warnings = plan["warnings"].to_string();
        assert!(warnings.contains("outside your organisation: sam#ext#"));
        digests.push(plan["digest"].clone());
    }
    let different: std::collections::HashSet<String> =
        digests.iter().map(ToString::to_string).collect();
    assert_eq!(different.len(), digests.len());
    // No write is mounted: sending one would fail the test.
    for who in changed {
        let harness = ready(false).await;
        let target = format!("{ITEM}/permissions");
        let first = json_response(200, json!({"value": [old(lee.clone())]}));
        harness.first(GRAPH, &target, 1, first).await;
        has(&harness, &[old(who)]).await;
        let error = harness.run(&args).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("have changed since"), "{message}");
    }
    let harness = Harness::signed_in(Access::Write).await;
    let mut item = new_folder("F1", "a.pdf");
    item["eTag"] = "*".into();
    harness.json(GRAPH, &there(), item).await;
    has(&harness, &[]).await;
    let error = harness.run(&args).await.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("does not name one version"), "{message}");
}

/// No write is mounted: sending one would fail the test.
#[tokio::test]
async fn no_link_is_made_on_what_changed_or_was_not_read_whole() {
    let args = create(&["--scope", "anyone"]);
    let refused = async |harness: &Harness, says: &str| {
        let error = harness.run(&args).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("nothing was sent"), "{message}");
        assert!(message.contains(says), "{message}");
    };
    // The file is replaced between the plan and the request.
    let harness = Harness::signed_in(Access::Write).await;
    let mut item = new_folder("F1", "a.pdf");
    item["eTag"] = TAG.into();
    harness
        .first(GRAPH, &there(), 1, json_response(200, item.clone()))
        .await;
    item["eTag"] = TAG.replace(",3", ",4").into();
    harness.json(GRAPH, &there(), item).await;
    has(&harness, &[]).await;
    refused(&harness, "has changed since").await;

    // The second page of the links fails.
    let harness = ready(false).await;
    let next = format!("https://{GRAPH}{ITEM}/permissions?$skiptoken=2");
    let page = json!({"value": [], "@odata.nextLink": next});
    harness
        .json(GRAPH, &format!("{ITEM}/permissions"), page)
        .await;
    let second = format!("{ITEM}/permissions?$skiptoken=2");
    harness
        .on(GRAPH, &second, graph_error(403, "accessDenied"))
        .await;
    refused(&harness, "could not all be read").await;

    let harness = ready(false).await;
    has(&harness, &[json!({"id": "1", "link": 7})]).await;
    refused(&harness, "may be a link").await;
}

/// A link can be all that somebody needs, so only the result has it.
#[tokio::test]
async fn the_address_of_a_link_is_only_in_the_result() {
    let body = json!({"type": "view", "scope": "organization", "retainInheritedPermissions": true});
    let made = link("L1", "view", "organization");
    let harness = ready(false).await;
    has(&harness, std::slice::from_ref(&made)).await;
    let target = format!("{ITEM}/createLink");
    let answer = json_response(200, made.clone());
    harness.on_write(GRAPH, &target, &body, answer).await;
    harness.json(GRAPH, &one("L1"), made).await;
    let trace = harness.file("trace");
    let options = [
        "--scope",
        "organization",
        "--verbose",
        "--trace",
        trace.to_str().unwrap(),
    ];
    let run = harness.run(&create(&options)).await.expect(0);
    assert!(run.stdout().contains("canaryShareId0001"));
    assert!(
        !run.stderr().contains("canaryShareId0001"),
        "{}",
        run.stderr()
    );
    let mut files = 0;
    for entry in std::fs::read_dir(&trace).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!text.contains("canaryShareId0001"));
        files += 1;
    }
    assert!(files >= 4, "{files}");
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
        (
            ResponseTemplate::new(204),
            json_response(200, json!({"id": "L1"})),
            4,
            "unverified",
        ),
        (
            ResponseTemplate::new(204),
            json_response(200, link("L2", "view", "users")),
            4,
            "unverified",
        ),
    ] {
        let harness = ready(false).await;
        owns(&harness, true.into()).await;
        let read = json_response(200, there.clone());
        harness.first(GRAPH, &one("L1"), 2, read).await;
        harness
            .on_change("DELETE", GRAPH, &one("L1"), None, answer)
            .await;
        harness.on(GRAPH, &one("L1"), after).await;
        // Who else has access there: nobody.
        let file = OWN.split_once('?').unwrap().0;
        let select = ms_spo_cli::model::access::Assignment::SELECT.replace('/', "%2F");
        let given = format!(
            "{file}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings"
        );
        harness.json(TENANT, &given, json!({"value": []})).await;
        let admins = "/sites/finance/_api/web/siteusers?$select=Id,Title,Email,LoginName,\
                      PrincipalType,IsSiteAdmin&$filter=IsSiteAdmin%20eq%20true";
        let alex = json!({"Id": 1, "Title": "Alex Wilber", "Email": ALEX, "PrincipalType": 1,
                          "LoginName": format!("i:0#.f|membership|{ALEX}"), "IsSiteAdmin": true});
        harness.json(TENANT, admins, json!({"value": [alex]})).await;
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
    inherited["inheritedFrom"] = json!({});
    let mut odd = inherited.clone();
    odd["inheritedFrom"] = json!(false);
    for (found, says) in [
        (
            json_response(200, json!({"id": "L1", "roles": ["owner"]})),
            "is a link and not",
        ),
        (
            json_response(200, json!({"id": "L1", "link": {}})),
            "is a link and not",
        ),
        (
            json_response(200, link("L2", "view", "users")),
            "not about the id",
        ),
        (json_response(200, inherited), "folder above"),
        (json_response(200, odd), "folder above"),
        (graph_error(404, "itemNotFound"), "no link with that id"),
        (graph_error(403, "accessDenied"), "could not be read"),
    ] {
        let harness = ready(false).await;
        harness.on(GRAPH, &one("L1"), found).await;
        let error = harness.run(REVOKE).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{message}");
    }
    // Graph may leave out that a link comes from above.
    for (own, says) in [
        (json!(false), "a folder above"),
        (Value::Null, "did not say whether"),
    ] {
        let harness = ready(false).await;
        harness
            .json(GRAPH, &one("L1"), link("L1", "view", "users"))
            .await;
        owns(&harness, own).await;
        let error = harness.run(REVOKE).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{message}");
    }
    // The file loses its own permissions between the plan and the request.
    let harness = ready(false).await;
    harness
        .json(GRAPH, &one("L1"), link("L1", "view", "users"))
        .await;
    let own = json_response(200, json!({"Id": 1, "HasUniqueRoleAssignments": true}));
    harness.first(TENANT, OWN, 1, own).await;
    owns(&harness, false.into()).await;
    let error = harness.run(REVOKE).await.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("a folder above"), "{message}");
    // The link changes.
    let harness = ready(false).await;
    owns(&harness, true.into()).await;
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
        owns(&harness, true.into()).await;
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
        (create(&["--scope", "people"]), "need each other"),
        (
            create(&["--scope", "anyone", "--to", "sam@contoso.example"]),
            "need each other",
        ),
        (
            create(&[
                "--scope",
                "people",
                "--to",
                "a@contoso.example,b@contoso.example",
            ]),
            "one address",
        ),
        (
            create(&["--scope", "people", "--to", "a\u{200b}b@contoso.example"]),
            "one address",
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

/// A file with what `access outside --json` would say about these links.
fn report(harness: &Harness, ids: &[&str]) -> String {
    let mut access: Vec<Value> = ids
        .iter()
        .map(|id| json!({"path": FILE, "linkId": id, "via": "link"}))
        .collect();
    access.push(json!({"path": "/sites/finance", "linkId": null, "via": "group"}));
    let path = harness.file("links.json");
    let report = json!({"results": {"access": access}, "outcome": {"complete": false}});
    std::fs::write(&path, report.to_string()).unwrap();
    path.to_str().unwrap().to_owned()
}

#[tokio::test]
async fn listed_links_are_revoked_under_one_plan_with_its_digest() {
    let harness = ready(false).await;
    owns(&harness, true.into()).await;
    for id in ["L1", "L2"] {
        let there = json_response(200, link(id, "view", "anonymous"));
        // For two plans, a refusal, the plan that is sent, and the look before it.
        harness.first(GRAPH, &one(id), 4, there).await;
        harness
            .on_change("DELETE", GRAPH, &one(id), None, ResponseTemplate::new(204))
            .await;
        harness
            .on(GRAPH, &one(id), graph_error(404, "itemNotFound"))
            .await;
    }
    harness
        .on(GRAPH, &one("L3"), graph_error(404, "itemNotFound"))
        .await;
    let file = report(&harness, &["L1", "L2", "L3"]);
    let args = ["link", "revoke-listed", &file, "--json"];
    let plan = harness.run(&[&args[..], &["--dry-run"]].concat()).await;
    let plan = plan.expect(0).json()["results"]["plan"].clone();
    assert_eq!(plan["paths"], json!([one("L1"), one("L2")]));
    let warnings = plan["warnings"].to_string();
    assert!(warnings.contains("1 of 3 links"), "{warnings}");
    assert!(warnings.contains("not complete"), "{warnings}");
    // `--yes` alone is not enough for so much.
    let refused = harness.run(&[&args[..], &["--yes"]].concat()).await;
    assert_eq!(refused.expect(3).json()["error"]["code"], "DigestRequired");
    assert_eq!(harness.written(GRAPH).await, 0);
    let digest = plan["digest"].as_str().unwrap();
    let approve = ["--yes", "--expect-digest", digest];
    let value = harness.run(&[&args[..], &approve].concat()).await;
    let value = value.expect(0).json();
    assert_eq!(value["results"]["check"], "verified");
    assert_eq!(value["results"]["result"].as_array().unwrap().len(), 2);
    assert_eq!(harness.written(GRAPH).await, 2);
    // Fewer links are another plan.
    let other = harness.run(&[&args[..], &approve].concat()).await;
    assert_eq!(other.expect(1).json()["results"], Value::Null);
}

#[tokio::test]
async fn revoking_listed_links_stops_at_the_first_unclear_answer() {
    for (answer, after, check) in [
        (
            ResponseTemplate::new(503),
            json_response(200, link("L2", "view", "anonymous")),
            "unverified",
        ),
        (
            graph_error(403, "accessDenied"),
            json_response(200, link("L2", "view", "anonymous")),
            "unverified",
        ),
        (
            ResponseTemplate::new(503),
            graph_error(404, "itemNotFound"),
            "unverified",
        ),
    ] {
        let harness = ready(false).await;
        owns(&harness, true.into()).await;
        for id in ["L1", "L2", "L3"] {
            let there = json_response(200, link(id, "view", "anonymous"));
            harness.first(GRAPH, &one(id), 3, there).await;
        }
        let done = ResponseTemplate::new(204);
        harness
            .on_change("DELETE", GRAPH, &one("L1"), None, done)
            .await;
        harness
            .on(GRAPH, &one("L1"), graph_error(404, "itemNotFound"))
            .await;
        harness
            .on_change("DELETE", GRAPH, &one("L2"), None, answer)
            .await;
        harness.on(GRAPH, &one("L2"), after).await;
        let file = report(&harness, &["L1", "L2", "L3"]);
        let args = ["link", "revoke-listed", &file, "--json"];
        let plan = harness.run(&[&args[..], &["--dry-run"]].concat()).await;
        let plan = plan.expect(0).json();
        let digest = plan["results"]["plan"]["digest"].as_str().unwrap();
        let approve = ["--yes", "--expect-digest", digest];
        let value = harness.run(&[&args[..], &approve].concat()).await;
        let value = value.expect(4).json();
        assert_eq!(value["results"]["check"], check);
        assert_eq!(value["results"]["applied"], Value::Null);
        let reasons = value["outcome"]["reasons"].to_string();
        assert!(reasons.contains("1 of 3 links are revoked"), "{reasons}");
        assert!(reasons.contains("nothing was sent for 1"), "{reasons}");
        assert!(reasons.contains("(link L3)"), "{reasons}");
        let sent: Vec<&Value> = value["results"]["result"]
            .as_array()
            .unwrap()
            .iter()
            .map(|one| &one["sent"])
            .collect();
        assert_eq!(sent, [&json!(true), &Value::Null, &json!(false)]);
        // The third is never asked for, and nothing twice.
        assert_eq!(harness.written(GRAPH).await, 2);
    }
}

/// The digest that was approved is about whom each link is for, too.
#[tokio::test]
async fn a_listed_link_that_changed_is_another_plan() {
    let harness = ready(false).await;
    owns(&harness, true.into()).await;
    // Two people of one name.
    let made_for = |id: &str| {
        let mut link = link("L1", "view", "users");
        link["grantedToIdentitiesV2"] = json!([{"user": {"displayName": "Sam", "id": id}}]);
        link
    };
    let first = json_response(200, made_for("P1"));
    harness.first(GRAPH, &one("L1"), 1, first).await;
    harness.json(GRAPH, &one("L1"), made_for("P2")).await;
    let file = report(&harness, &["L1"]);
    let args = ["link", "revoke-listed", &file, "--json"];
    let plan = harness.run(&[&args[..], &["--dry-run"]].concat()).await;
    let plan = plan.expect(0).json();
    let digest = plan["results"]["plan"]["digest"].as_str().unwrap();
    let approve = ["--yes", "--expect-digest", digest];
    let refused = harness.run(&[&args[..], &approve].concat()).await;
    assert_eq!(refused.expect(3).json()["error"]["code"], "DigestMismatch");
}

/// No write is mounted: sending one would fail the test.
#[tokio::test]
async fn one_link_that_cannot_be_revoked_there_stops_the_whole_list() {
    let mut inherited = link("L2", "view", "users");
    inherited["inheritedFrom"] = json!({});
    for (second, says) in [
        (json_response(200, inherited), "1 of 2 links"),
        (graph_error(403, "accessDenied"), "could not be read"),
    ] {
        let harness = ready(false).await;
        owns(&harness, true.into()).await;
        harness
            .json(GRAPH, &one("L1"), link("L1", "view", "users"))
            .await;
        harness.on(GRAPH, &one("L2"), second).await;
        let file = report(&harness, &["L1", "L2"]);
        let run = harness
            .run(&["link", "revoke-listed", &file, "--dry-run", "--json"])
            .await
            .expect(1);
        assert!(run.stdout().contains(says), "{}", run.stdout());
    }
}

/// `access outside` shows links that are not to be revoked where it shows them.
/// They do not stop the others, and the plan names them.
#[tokio::test]
async fn links_that_are_not_of_the_item_are_left_out_of_a_list() {
    let harness = ready(false).await;
    owns(&harness, true.into()).await;
    harness
        .json(GRAPH, &one("L1"), link("L1", "view", "users"))
        .await;
    let entry = |id: &str, more: Value| {
        let mut entry = json!({"via": "link", "type": "file", "linkId": id, "path": FILE});
        for (name, value) in more.as_object().unwrap() {
            entry[name] = value.clone();
        }
        entry
    };
    let above = entry(
        "L2",
        json!({"fromAbove": true, "path": "/sites/finance/Docs/F/2.txt"}),
    );
    let library = entry(
        "L3",
        json!({"type": "library", "path": "/sites/finance/Docs", "linkId": null}),
    );
    // Written by hand.
    let bare = json!({"type": "library", "path": "/sites/finance/Docs", "linkId": "L4"});
    // This one is in the file at its own place too, and is revoked there.
    let twice = entry(
        "L1",
        json!({"fromAbove": true, "path": "/sites/finance/Docs/G/3.txt"}),
    );
    let path = harness.file("links.json");
    let file = path.to_str().unwrap();
    for (all, code) in [
        (
            vec![
                entry("L1", json!({"fromAbove": null})),
                above.clone(),
                library.clone(),
                bare,
                twice,
            ],
            0,
        ),
        (vec![above, library], 1),
    ] {
        std::fs::write(&path, json!({"results": {"access": all}}).to_string()).unwrap();
        let args = ["link", "revoke-listed", file, "--dry-run", "--json"];
        let run = harness.run(&args).await.expect(code);
        let says = "They are shown at: /sites/finance/Docs, /sites/finance/Docs/F/2.txt";
        assert!(run.stdout().contains(says), "{}", run.stdout());
        assert!(!run.stdout().contains("3.txt"), "{}", run.stdout());
        if code == 0 {
            let plan = &run.json()["results"]["plan"];
            assert_eq!(plan["typeToApprove"], "revoke 1");
        }
    }
}

/// Graph has just shown the link, so SharePoint's 404 does not make it one that
/// can be left out.
#[tokio::test]
async fn a_listed_link_is_gone_only_when_graph_says_so() {
    let harness = ready(false).await;
    let hidden = sharepoint_error(404, "-2147024894, System.IO.FileNotFoundException");
    harness.on(TENANT, OWN, hidden).await;
    harness
        .json(GRAPH, &one("L1"), link("L1", "view", "users"))
        .await;
    let file = report(&harness, &["L1"]);
    let run = harness
        .run(&["link", "revoke-listed", &file, "--dry-run", "--json"])
        .await
        .expect(1);
    assert!(run.stdout().contains("1 of 1 links"), "{}", run.stdout());
}

/// The plan for a link says who still gets in without it, and leaves out the
/// link that goes.
#[tokio::test]
async fn revoking_a_link_says_who_keeps_access() {
    use ms_spo_cli::model::access::Assignment;
    use ms_spo_cli::model::group::Member;
    const API: &str = "/sites/finance/_api/web";
    let harness = ready(false).await;
    owns(&harness, true.into()).await;
    let gone = "00000000-0000-4000-8000-000000000009";
    let person = |login: Option<&str>, email: &str| json!({"siteUser": {"loginName": login, "email": email, "displayName": email}});
    let login = |name: &str| format!("i:0#.f|membership|{name}@contoso.example");
    let mut there = link(gone, "view", "users");
    there["grantedToIdentitiesV2"] = json!([
        person(Some(&login("sam")), "sam@contoso.example"),
        {"siteUser": {"id": "12", "email": "kim@contoso.example"}},
        person(None, "lee@contoso.example"),
        person(Some("i:0#.f|membership|pat_fabrikam.example#ext#@contoso.example"), "pat@fabrikam.example"),
        {"group": {"displayName": "Sales"}},
    ]);
    harness.json(GRAPH, &one(gone), there).await;
    let file = OWN.split_once('?').unwrap().0;
    let given = |id: u32, title: &str, login: &str, kind: u32| {
        json!({"PrincipalId": id,
               "Member": {"Id": id, "Title": title, "LoginName": login, "PrincipalType": kind},
               "RoleDefinitionBindings": [{"Id": 2, "Name": "Read", "RoleTypeKind": 2}]})
    };
    let name = format!("SharingLinks.00000000-0000-4000-8000-000000000008.Flexible.{gone}");
    let assignments = json!({"value": [
        given(7, &name, &name, 8),
        given(5, "Visitors", "Visitors", 8),
        given(6, "Everyone", "c:0(.s|true", 4),
    ]});
    let select = Assignment::SELECT.replace('/', "%2F");
    let target =
        format!("{file}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings");
    harness.json(TENANT, &target, assignments).await;
    let user = |id: u32, name: &str| {
        json!({"Id": id, "Title": name, "Email": format!("{name}@contoso.example"),
               "LoginName": login(name), "PrincipalType": 1, "IsSiteAdmin": id == 1})
    };
    let target = format!(
        "{API}/siteusers?$select={}&$filter=IsSiteAdmin%20eq%20true",
        Member::SELECT
    );
    harness
        .json(TENANT, &target, json!({"value": [user(1, "alex")]}))
        .await;
    let select: Vec<String> = Member::SELECT
        .split(',')
        .map(|name| format!("Users%2F{name}"))
        .collect();
    // Only the group that stays is asked for.
    let target = format!(
        "{API}/sitegroups?$select=Id,{}&$expand=Users&$filter=Id%20eq%205",
        select.join(",")
    );
    let groups = json!({"value": [{"Id": 5, "Users": [user(12, "kim"), user(13, "lee")]}]});
    harness.json(TENANT, &target, groups).await;
    let args = ["link", "revoke", FILE, "--id", gone, "--dry-run", "--json"];
    let value = harness.run(&args).await.expect(0).json();
    let effects = value["results"]["plan"]["effects"].to_string();
    for said in [
        "sam@contoso.example keeps access here: Read, given to everyone",
        "kim@contoso.example keeps access here, and may have more than this: Read, through the group \\\"Visitors\\\"",
        "pat@fabrikam.example keeps access here is not known: access was given to everyone",
        "lee@contoso.example keeps access here is not known: Microsoft Graph did not say which",
        "Whether Sales keeps access here is not known: it is a group",
    ] {
        assert!(effects.contains(said), "{said}\n{effects}");
    }
    assert!(!effects.contains("another link"), "{effects}");
}

/// Graph named each guest of a link twice, once with a login name and once
/// without (Observed, as a person, on one tenant). The plan names each person
/// once, and says once what holds for several of them. `--json` has a line
/// for each. Two with one address and two ids in the directory stay two.
#[tokio::test]
async fn a_plan_names_each_person_of_a_link_once_and_says_the_same_thing_once() {
    use ms_spo_cli::model::access::Assignment;
    use ms_spo_cli::model::group::Member;
    const API: &str = "/sites/finance/_api/web";
    let harness = ready(false).await;
    owns(&harness, true.into()).await;
    let gone = "00000000-0000-4000-8000-000000000009";
    let id = |number: u32| format!("00000000-0000-4000-8000-0000000009{number:02}");
    let guest =
        |name: &str| format!("i:0#.f|membership|{name}_fabrikam.example#ext#@contoso.example");
    let mail = |name: &str| format!("{name}@fabrikam.example");
    // As an account of the site, with the login name.
    let known = |number: u32, name: &str| {
        json!({"user": {"id": id(number), "email": mail(name), "displayName": name},
               "siteUser": {"id": number.to_string(), "loginName": guest(name), "email": mail(name)}})
    };
    let mut there = link(gone, "view", "users");
    there["grantedToIdentitiesV2"] = json!([
        {"siteUser": {"loginName": "i:0#.f|membership|sam@contoso.example", "email": "sam@contoso.example"}},
        known(1, "pat"),
        known(2, "robin"),
        known(3, "lee"),
        known(4, "kay"),
        // Once more, without a login name: by the address alone, in other
        // letters; by the id in the directory, in capitals; and by both.
        {"user": {"email": "Pat@Fabrikam.example", "displayName": "pat"}},
        {"user": {"id": id(2).to_uppercase(), "displayName": "robin"}},
        {"user": {"id": id(3), "email": mail("lee"), "displayName": "lee"}},
        // Two accounts with one address: the ids say that they are two.
        {"user": {"id": id(5), "email": mail("jo"), "displayName": "jo"}},
        {"user": {"id": id(6), "email": mail("jo"), "displayName": "jo"}},
    ]);
    harness.json(GRAPH, &one(gone), there).await;
    let file = OWN.split_once('?').unwrap().0;
    let given = |id: u32, title: &str, login: &str, kind: u32| {
        json!({"PrincipalId": id,
               "Member": {"Id": id, "Title": title, "LoginName": login, "PrincipalType": kind},
               "RoleDefinitionBindings": [{"Id": 2, "Name": "Read", "RoleTypeKind": 2}]})
    };
    let name = format!("SharingLinks.00000000-0000-4000-8000-000000000008.Flexible.{gone}");
    // Two groups that SharePoint does not look into, and no claim that
    // Microsoft Graph could be asked about.
    let assignments = json!({"value": [
        given(7, &name, &name, 8),
        given(8, "Partners", "c:0-.f|rolemanager|partners", 4),
        given(9, "Suppliers", "c:0-.f|rolemanager|suppliers", 4),
        given(6, "Everyone", "c:0(.s|true", 4),
    ]});
    let select = Assignment::SELECT.replace('/', "%2F");
    let target =
        format!("{file}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings");
    harness.json(TENANT, &target, assignments).await;
    let alex = json!({"Id": 1, "Title": "alex", "Email": "alex@contoso.example",
                      "LoginName": "i:0#.f|membership|alex@contoso.example", "PrincipalType": 1,
                      "IsSiteAdmin": true});
    let target = format!(
        "{API}/siteusers?$select={}&$filter=IsSiteAdmin%20eq%20true",
        Member::SELECT
    );
    harness
        .json(TENANT, &target, json!({"value": [alex]}))
        .await;

    let dry = ["link", "revoke", FILE, "--id", gone, "--dry-run"];
    let value = harness
        .run(&[&dry[..], &["--json"]].concat())
        .await
        .expect(0)
        .json();
    let effects: Vec<&str> = value["results"]["plan"]["effects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|effect| effect.as_str().unwrap())
        .collect();
    // The item as the other plans show theirs: an address, encoded.
    assert_eq!(
        effects[0],
        "Revokes a link that lets the people named read the file \
         https://contoso.sharepoint.com/sites/finance/Docs/a.pdf"
    );
    assert_eq!(
        effects[1],
        "It was made for pat@fabrikam.example, jo@fabrikam.example, jo@fabrikam.example, \
         kay@fabrikam.example, lee@fabrikam.example, robin@fabrikam.example, sam@contoso.example"
    );
    // One line for each of the seven, with its own verdict.
    let groups = "SharePoint does not show who is in Partners, Suppliers";
    let everyone = "access was given to everyone, which may or may not count for them";
    let unnamed = "Microsoft Graph did not say which account that is on the site";
    // Graph promises no order, so the people come in that of their names.
    let unknown = |name: &str, why: &str| {
        format!("Whether {name}@fabrikam.example keeps access here is not known: {why}")
    };
    let known = format!("{groups}; {everyone}");
    let unnamed = format!("{unnamed}; {known}");
    let expected = [
        unknown("pat", &known),
        unknown("jo", &unnamed),
        unknown("jo", &unnamed),
        unknown("kay", &known),
        unknown("lee", &known),
        unknown("robin", &known),
        "sam@contoso.example keeps access here, and may have more than this: Read, given to \
         everyone"
            .to_owned(),
    ];
    assert_eq!(
        effects[3],
        "The link's address stops working for everybody, also for those who keep access in \
         another way: send them the address of the file itself"
    );
    assert_eq!(effects[4..], expected, "{effects:#?}");

    // For a person, each reason is there once, with the names below it.
    let run = harness.run(&dry).await.expect(0);
    let text = format!("{}{}", run.stdout(), run.stderr());
    let wanted = format!(
        "  It was made for pat@fabrikam.example, jo@fabrikam.example, jo@fabrikam.example, \
         kay@fabrikam.example, lee@fabrikam.example, robin@fabrikam.example, sam@contoso.example\n  \
         Whoever has access only through this link loses it. The link cannot be brought back\n  \
         The link's address stops working for everybody, also for those who keep access in \
         another way: send them the address of the file itself\n  \
         Whether these 4 keep access here is not known: {known}\n    \
         pat@fabrikam.example\n    kay@fabrikam.example\n    lee@fabrikam.example\n    \
         robin@fabrikam.example\n  \
         Whether these 2 keep access here is not known: {unnamed}\n    \
         jo@fabrikam.example\n    jo@fabrikam.example\n  \
         sam@contoso.example keeps access here, and may have more than this: Read, given to \
         everyone\n"
    );
    assert!(text.contains(&wanted), "{text}");
    assert_eq!(text.matches("Partners").count(), 2, "{text}");
    // Both ways of reading the plan are one plan.
    let digest = value["results"]["plan"]["digest"].as_str().unwrap();
    assert!(text.contains(digest), "{text}");
}

/// A link names people by their id in the directory, which tells them
/// from everybody in a group for certain, whatever they sign in with now.
#[tokio::test]
async fn who_keeps_access_through_a_group_of_the_directory_is_told_by_id() {
    told_by_id(true).await;
}

/// The same group, when Graph keeps back its name and whether it hides its
/// members (Observed: 200, both `null`): who was found in it keeps access,
/// and nobody is said to have no other way in.
#[tokio::test]
async fn nobody_is_out_of_a_group_that_graph_does_not_name() {
    told_by_id(false).await;
}

async fn told_by_id(named_by_graph: bool) {
    use ms_spo_cli::model::access::Assignment;
    use ms_spo_cli::model::group::Member;
    const API: &str = "/sites/finance/_api/web";
    const SALES: &str = "00000000-0000-4000-8000-000000000004";
    let harness = ready(false).await;
    harness.store_sign_in(Access::Write, &directory_scope(Access::Write));
    owns(&harness, true.into()).await;
    let gone = "00000000-0000-4000-8000-000000000009";
    let login = |name: &str| format!("i:0#.f|membership|{name}@contoso.example");
    // What `directory_user` gives, which has no letters in it.
    let id = |number: u32| format!("00000000-0000-4000-8000-0000000009{number:02}");
    const LETTERS: &str = "00000000-0000-4000-8000-0000000000ab";
    let person = |number: Option<u32>, name: &str| {
        let mut person = json!({"siteUser": {"loginName": login(name), "displayName": name}});
        if let Some(number) = number {
            // In capitals: an id is the same in either case.
            person["user"] = json!({"id": id(number).to_uppercase(), "displayName": name});
        }
        person
    };
    let mut there = link(gone, "view", "users");
    there["grantedToIdentitiesV2"] = json!([
        // Sam signs in as Samantha now, and SharePoint has the old name.
        person(Some(1), "sam"),
        person(Some(2), "kim"),
        person(None, "lee"),
        // Robin's name is in the group, with the id of somebody else: the
        // name passed on, and this Robin is not in it.
        person(Some(4), "robin"),
        person(None, "max"),
    ]);
    // Max is known by an id with letters, written in capitals here.
    there["grantedToIdentitiesV2"][4]["user"] =
        json!({"id": LETTERS.to_uppercase(), "displayName": "max"});
    assert_ne!(LETTERS.to_uppercase(), LETTERS);
    harness.json(GRAPH, &one(gone), there).await;
    let file = OWN.split_once('?').unwrap().0;
    let given = |id: u32, title: &str, login: &str, kind: u32| {
        json!({"PrincipalId": id,
               "Member": {"Id": id, "Title": title, "LoginName": login, "PrincipalType": kind},
               "RoleDefinitionBindings": [{"Id": 2, "Name": "Read", "RoleTypeKind": 2}]})
    };
    let name = format!("SharingLinks.00000000-0000-4000-8000-000000000008.Flexible.{gone}");
    let sales = format!("c:0t.c|tenant|{SALES}");
    let assignments = json!({"value": [given(7, &name, &name, 8), given(12, "Sales", &sales, 4)]});
    let select = Assignment::SELECT.replace('/', "%2F");
    let target =
        format!("{file}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings");
    harness.json(TENANT, &target, assignments).await;
    let alex = json!({"Id": 1, "Title": "alex", "LoginName": login("alex"), "PrincipalType": 1,
                      "IsSiteAdmin": true});
    let target = format!(
        "{API}/siteusers?$select={}&$filter=IsSiteAdmin%20eq%20true",
        Member::SELECT
    );
    harness
        .json(TENANT, &target, json!({"value": [alex]}))
        .await;
    let named = match named_by_graph {
        true => json!({"id": SALES, "displayName": "Sales", "visibility": null}),
        false => json!({"id": SALES, "displayName": null, "visibility": null}),
    };
    harness.json(GRAPH, &directory_group(SALES), named).await;
    let in_it = [
        directory_user(1, "Samantha", "samantha@contoso.example", false),
        directory_user(3, "Robin", "robin@contoso.example", false),
        json!({"@odata.type": "#microsoft.graph.user", "id": LETTERS, "displayName": "Maxine",
               "userPrincipalName": "maxine@contoso.example", "userType": "Member",
               "accountEnabled": true}),
    ];
    let target = directory_people(SALES, "members");
    harness
        .json(GRAPH, &target, directory_listing(&in_it))
        .await;

    let args = ["link", "revoke", FILE, "--id", gone, "--dry-run", "--json"];
    let value = harness.run(&args).await.expect(0).json();
    let effects = value["results"]["plan"]["effects"].to_string();
    if !named_by_graph {
        for said in [
            "sam keeps access here, and may have more than this: Read, through the directory group \\\"Sales\\\"",
            "max keeps access here, and may have more than this: Read, through the directory group \\\"Sales\\\"",
            "Whether kim keeps access here is not known: not everybody in \\\"Sales\\\" is known: \
             Microsoft Graph did not send this sign-in the group's name or whether it hides its \
             members",
            "Whether robin keeps access here is not known",
            "Whether lee keeps access here is not known",
        ] {
            assert!(effects.contains(said), "{said}\n{effects}");
        }
        assert!(!effects.contains("no other way in"), "{effects}");
        return;
    }
    for said in [
        "sam keeps access here: Read, through the directory group \\\"Sales\\\"",
        "kim has no other way in here that spo can see",
        "robin has no other way in here that spo can see",
        "max keeps access here: Read, through the directory group \\\"Sales\\\"",
        "Whether lee keeps access here is not known: nobody in \\\"Sales\\\" signs in by the name \
         that SharePoint has for them, which may be an old one, and nothing gave their id in the \
         directory to compare",
    ] {
        assert!(effects.contains(said), "{said}\n{effects}");
    }
}

/// Whom to warn before many links go.
#[tokio::test]
async fn the_plan_for_listed_links_counts_them_by_person() {
    let harness = ready(false).await;
    owns(&harness, true.into()).await;
    let sam = json!({"user": {"email": "sam@contoso.example", "displayName": "Sam Rivera"}});
    let same = json!({"user": {"email": "Sam@contoso.example"},
                      "siteUser": {"loginName": "i:0#.f|membership|sam@contoso.example"}});
    let login = json!({"siteUser": {"loginName": "i:0#.f|membership|sam@contoso.example"}});
    // Two people who had one address, one after the other.
    let pat = |id: &str| json!({"siteUser": {"id": id, "displayName": "Pat", "email": "pat@contoso.example"}});
    for (id, people) in [
        ("L1", json!([pat("1"), sam, same])),
        ("L2", json!([login, pat("2")])),
    ] {
        let mut there = link(id, "view", "users");
        there["grantedToIdentitiesV2"] = people;
        harness.json(GRAPH, &one(id), there).await;
    }
    let file = report(&harness, &["L1", "L2"]);
    let args = ["link", "revoke-listed", &file, "--dry-run", "--json"];
    let value = harness.run(&args).await.expect(0).json();
    let effects = value["results"]["plan"]["effects"].to_string();
    let said = "they are named: Sam@contoso.example on 2, \
                pat@contoso.example on 1, pat@contoso.example on 1. Whether";
    assert!(effects.contains(said), "{effects}");
}
