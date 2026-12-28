//! The `access` commands that change who can reach something, whole, against
//! mock hosts.

mod support;

use ms_spo_cli::model::access::{Assignment, Role};
use ms_spo_cli::model::group::{Group, Member};
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const API: &str = "/sites/finance/_api/web";
const FILE: &str = "/sites/finance/Docs/f.txt";
const LIBRARY: &str = "/sites/finance/Docs";
const SAM: &str = "i:0#.f|membership|sam@contoso.example";
const GRANT: &str = "/roleassignments/addroleassignment(principalid=11,roledefid=2)";
const REVOKE: &str = "/roleassignments/removeroleassignment(principalid=11,roledefid=2)";
const BREAK: &str = "/breakroleinheritance(copyroleassignments=true,clearsubscopes=false)";
const RESTORE: &str = "/resetroleinheritance()";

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

const READ: (&str, u32, u32) = ("Read", 2, 2);
const EDIT: (&str, u32, u32) = ("Edit", 6, 6);
const LIMITED: (&str, u32, u32) = ("Limited Access", 1, 1);

fn owners() -> Value {
    given(5, "Finance Owners", 8, &[("Full Control", 5, 5)])
}

fn sam(roles: &[(&str, u32, u32)]) -> Value {
    given(11, SAM, 1, roles)
}

fn standing(at: &str) -> String {
    format!("{at}?$select=Id,HasUniqueRoleAssignments")
}

fn assignments(at: &str) -> String {
    let select = Assignment::SELECT.replace('/', "%2F");
    format!("{at}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings")
}

fn own(own: bool) -> ResponseTemplate {
    json_response(200, json!({"Id": 7, "HasUniqueRoleAssignments": own}))
}

fn all(value: &[Value]) -> ResponseTemplate {
    json_response(200, json!({ "value": value }))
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
async fn states(harness: &Harness, at: &str, before: (bool, &[Value]), after: (bool, &[Value])) {
    harness.first(TENANT, &standing(at), 2, own(before.0)).await;
    harness.on(TENANT, &standing(at), own(after.0)).await;
    let target = assignments(at);
    harness.first(TENANT, &target, 2, all(before.1)).await;
    harness.on(TENANT, &target, all(after.1)).await;
}

async fn roles_and_people(harness: &Harness) {
    let target = format!("{API}/roledefinitions?$select={}", Role::SELECT);
    let roles = json!({"value": [
        {"Id": 2, "Name": "Read", "RoleTypeKind": 2},
        {"Id": 6, "Name": "Edit", "RoleTypeKind": 6},
        {"Id": 1, "Name": "Limited Access", "RoleTypeKind": 1}]});
    harness.json(TENANT, &target, roles).await;
    let who = SAM
        .replace('#', "%23")
        .replace(':', "%3A")
        .replace('|', "%7C")
        .replace('@', "%40");
    let target = format!(
        "{API}/siteusers?$select={}&$filter=LoginName%20eq%20%27{who}%27",
        Member::SELECT
    );
    let sam = json!({"value": [{"Id": 11, "Title": "Sam Rivera", "LoginName": SAM,
                                "PrincipalType": 1}]});
    harness.json(TENANT, &target, sam).await;
}

async fn ready() -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    found(&harness, FILE, &file()).await;
    roles_and_people(&harness).await;
    harness
}

fn args<'a>(verb: &'a str, rest: &[&'a str]) -> Vec<&'a str> {
    [&["access", verb, FILE, "--yes", "--json"], rest].concat()
}

const TO_SAM: &[&str] = &["--person", "sam@contoso.example", "--role", "read"];

async fn allow(harness: &Harness, request: &str, answer: ResponseTemplate) {
    let target = format!("{}{request}", file());
    harness
        .on_change("POST", TENANT, &target, None, answer)
        .await;
}

fn done() -> ResponseTemplate {
    json_response(200, json!({"odata.null": true}))
}

/// R-28: a grant to what follows the permissions above sends nothing. It
/// does not break inheritance to get there.
#[tokio::test]
async fn r28_granting_access_never_breaks_inheritance() {
    for (verb, rest) in [("grant", TO_SAM), ("revoke", TO_SAM)] {
        let harness = ready().await;
        states(
            &harness,
            &file(),
            (false, &[owners()]),
            (false, &[owners()]),
        )
        .await;
        let error = harness.run(&args(verb, rest)).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("break-inheritance"), "{message}");
        assert_eq!(harness.written(TENANT).await, 0);
    }
    // It stops having its own between the plan and the request.
    let harness = ready().await;
    harness
        .first(TENANT, &standing(&file()), 1, own(true))
        .await;
    harness.on(TENANT, &standing(&file()), own(false)).await;
    harness
        .on(TENANT, &assignments(&file()), all(&[owners()]))
        .await;
    let error = harness.run(&args("grant", TO_SAM)).await.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("have changed since the plan"), "{message}");
    assert_eq!(harness.written(TENANT).await, 0);
}

#[tokio::test]
async fn a_role_is_given_and_taken_away_once() {
    let (without, with) = ([owners()], [owners(), sam(&[READ])]);
    for (verb, request, before, after) in [
        ("grant", GRANT, &without[..], &with[..]),
        ("revoke", REVOKE, &with[..], &without[..]),
    ] {
        for (answer, own_after, after, exit, check) in [
            (done(), true, after, 0, "verified"),
            (ResponseTemplate::new(200), true, after, 0, "verified"),
            (done(), true, before, 4, "different"),
            // Followed again: the role may be there, but it is not its own.
            (done(), false, after, 4, "different"),
            (ResponseTemplate::new(503), true, after, 4, "unverified"),
            (ResponseTemplate::new(503), true, before, 4, "unverified"),
        ] {
            let harness = ready().await;
            states(&harness, &file(), (true, before), (own_after, after)).await;
            allow(&harness, request, answer).await;
            let value = harness.run(&args(verb, TO_SAM)).await.expect(exit).json();
            assert_eq!(value["results"]["check"], check);
            let plan = &value["results"]["plan"];
            let earlier = plan["preflight"].to_string();
            assert!(earlier.contains("Finance Owners"), "{earlier}");
            assert!(earlier.contains("Full Control"), "{earlier}");
            assert!(plan["effects"].to_string().contains("sam@contoso.example"));
            assert_eq!(harness.written(TENANT).await, 1);
        }
    }
}

#[tokio::test]
async fn only_what_is_plain_is_given_or_taken_away() {
    let two = [owners(), sam(&[READ, EDIT])];
    let limited = [owners(), sam(&[LIMITED])];
    let link = [given(6, "SharingLinks.x.OrganizationEdit.y", 8, &[EDIT])];
    let same = [owners(), owners()];
    let person = &["--person", "sam@contoso.example"][..];
    let role = |role: &'static str| [person, &["--role", role]].concat();
    for (verb, rest, there, says) in [
        ("grant", role("Read"), &two[..], "there already"),
        ("grant", role("Limited Access"), &two[..], "no such role"),
        ("grant", role("Nothing"), &two[..], "Read (2), Edit (6)"),
        ("grant", role("Read"), &same[..], "who was given what"),
        ("revoke", person.to_vec(), &two[..], "Read (2), Edit (6)"),
        (
            "revoke",
            role("Full Control"),
            &two[..],
            "Read (2), Edit (6)",
        ),
        (
            "revoke",
            person.to_vec(),
            &limited[..],
            "only Limited Access",
        ),
        (
            "revoke",
            person.to_vec(),
            &[owners()][..],
            "nothing there directly",
        ),
        ("revoke", vec!["--group", "6"], &link[..], "sharing link"),
    ] {
        let harness = ready().await;
        states(&harness, &file(), (true, there), (true, there)).await;
        let run = harness.run(&args(verb, &rest)).await;
        let error = run.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{message}");
        assert_eq!(harness.written(TENANT).await, 0);
    }
    // Nobody is added to the site on the way.
    let harness = Harness::signed_in(Access::Write).await;
    found(&harness, FILE, &file()).await;
    let one = [owners()];
    states(&harness, &file(), (true, &one), (true, &one)).await;
    let target = format!("{API}/roledefinitions?$select={}", Role::SELECT);
    let roles = json!({"value": [{"Id": 2, "Name": "Read", "RoleTypeKind": 2}]});
    harness.json(TENANT, &target, roles).await;
    let target = format!(
        "{API}/siteusers?$select={}&$filter=LoginName%20eq%20%27\
         i%3A0%23.f%7Cmembership%7Csam%40contoso.example%27",
        Member::SELECT
    );
    harness.json(TENANT, &target, json!({"value": []})).await;
    let error = harness.run(&args("grant", TO_SAM)).await.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("does not know"), "{message}");
}

#[tokio::test]
async fn a_group_is_given_a_role() {
    let harness = ready().await;
    let visitors = given(9, "Visitors", 8, &[READ]);
    let (before, after) = ([owners()], [owners(), visitors]);
    states(&harness, &file(), (true, &before), (true, &after)).await;
    let target = format!(
        "{API}/sitegroups/getbyname('Visitors')?$select={}",
        Group::SELECT
    );
    let group = json!({"Id": 9, "Title": "Visitors"});
    harness.json(TENANT, &target, group).await;
    let request = "/roleassignments/addroleassignment(principalid=9,roledefid=2)";
    allow(&harness, request, done()).await;
    let rest = ["--group", "Visitors", "--role", "2"];
    let value = harness.run(&args("grant", &rest)).await.expect(0).json();
    let effects = value["results"]["plan"]["effects"].to_string();
    assert!(effects.contains("everybody in it gains"), "{effects}");
    let after = &value["results"]["result"]["given"][1];
    assert_eq!(after["roles"], json!(["Read"]));
}

#[tokio::test]
async fn breaking_inheritance_keeps_who_has_access() {
    let (one, two) = ([owners()], [owners(), sam(&[READ])]);
    for (own_after, after, exit, check) in [
        (true, &one[..], 0, "verified"),
        (true, &two[..], 4, "different"),
        (true, &[][..], 4, "different"),
        (false, &one[..], 4, "different"),
    ] {
        let harness = ready().await;
        states(&harness, &file(), (false, &one), (own_after, after)).await;
        allow(&harness, BREAK, done()).await;
        let run = harness.run(&args("break-inheritance", &[])).await;
        assert_eq!(run.expect(exit).json()["results"]["check"], check);
        assert_eq!(harness.written(TENANT).await, 1);
    }
}

/// The library that holds the file: neither a file nor a folder.
async fn above(harness: &Harness) {
    found(harness, LIBRARY, &library()).await;
    let at = quoted(LIBRARY);
    for route in [
        "GetFileByServerRelativePath",
        "GetFolderByServerRelativePath",
    ] {
        let target =
            format!("{API}/{route}(decodedUrl={at})/ListItemAllFields/EffectiveBasePermissions");
        harness
            .on(TENANT, &target, sharepoint_error(404, "-1, X"))
            .await;
    }
}

#[tokio::test]
async fn restoring_inheritance_says_who_loses_and_who_gains() {
    let mine = [owners(), sam(&[READ, EDIT])];
    let holder = [owners(), sam(&[READ]), given(9, "Visitors", 8, &[READ])];
    for (own_after, exit, check) in [(false, 0, "verified"), (true, 4, "different")] {
        let harness = ready().await;
        above(&harness).await;
        states(&harness, &file(), (true, &mine), (own_after, &holder)).await;
        states(&harness, &library(), (true, &holder), (true, &holder)).await;
        allow(&harness, RESTORE, done()).await;
        let run = harness.run(&args("restore-inheritance", &[])).await;
        let value = run.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
        let effects: Vec<String> =
            serde_json::from_value(value["results"]["plan"]["effects"].clone()).unwrap();
        let has = |end: &str| effects.iter().any(|effect| effect.ends_with(end));
        assert!(
            has("(i:0#.f|membership|sam@contoso.example) loses: Edit"),
            "{effects:?}"
        );
        assert!(has("(Visitors) gains: Read"), "{effects:?}");
        assert_eq!(effects.len(), 4, "{effects:?}");
    }
    // What would be followed changes, or cannot be read.
    let harness = ready().await;
    above(&harness).await;
    states(&harness, &file(), (true, &mine), (true, &mine)).await;
    harness.on(TENANT, &standing(&library()), own(true)).await;
    let target = assignments(&library());
    harness.first(TENANT, &target, 1, all(&holder)).await;
    harness.on(TENANT, &target, all(&[owners()])).await;
    let run = harness.run(&args("restore-inheritance", &[])).await;
    let error = run.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("have changed since the plan"), "{message}");
    let harness = ready().await;
    above(&harness).await;
    states(&harness, &file(), (true, &mine), (true, &mine)).await;
    harness
        .on(
            TENANT,
            &standing(&library()),
            sharepoint_error(403, "-1, X"),
        )
        .await;
    let run = harness.run(&args("restore-inheritance", &[])).await;
    assert!(run.expect(1).stdout().contains("nothing was sent"));
}

#[tokio::test]
async fn inheritance_is_not_changed_twice_or_for_a_site() {
    for (verb, there, says) in [
        ("break-inheritance", true, "of its own already"),
        ("restore-inheritance", false, "follows the permissions"),
    ] {
        let harness = ready().await;
        let one = [owners()];
        states(&harness, &file(), (there, &one), (there, &one)).await;
        let run = harness.run(&args(verb, &[])).await.expect(1);
        assert!(run.stdout().contains(says), "{}", run.stdout());
        let harness = Harness::signed_in(Access::Write).await;
        found(&harness, "/sites/finance", API).await;
        states(&harness, API, (there, &one), (there, &one)).await;
        let run = harness
            .run(&["access", verb, "/sites/finance", "--yes"])
            .await;
        assert!(run.expect(1).stderr().contains("the target is a site"));
    }
}

#[tokio::test]
async fn the_safety_options_hold_and_something_else_is_not_the_target() {
    let harness = ready().await;
    let (before, after) = ([owners()], [owners(), sam(&[READ])]);
    let args = args("grant", TO_SAM);
    let refused = harness.run(&[&args[..], &["--no-write"]].concat()).await;
    assert_eq!(refused.expect(1).json()["error"]["code"], "WriteRefused");
    assert!(harness.asked(TENANT).await.is_empty());
    harness.on(TENANT, &standing(&file()), own(true)).await;
    harness
        .on(TENANT, &assignments(&file()), all(&before))
        .await;
    let plan = harness.run(&[&args[..], &["--dry-run"]].concat()).await;
    assert_eq!(plan.expect(0).json()["results"]["applied"], false);
    assert_eq!(harness.written(TENANT).await, 0);
    // Another file is at the path when it is read back.
    let harness = ready().await;
    harness
        .first(TENANT, &standing(&file()), 2, own(true))
        .await;
    let other = json!({"Id": 8, "HasUniqueRoleAssignments": true});
    harness.json(TENANT, &standing(&file()), other).await;
    harness
        .first(TENANT, &assignments(&file()), 2, all(&before))
        .await;
    harness.on(TENANT, &assignments(&file()), all(&after)).await;
    allow(&harness, GRANT, done()).await;
    let value = harness.run(&args).await.expect(4).json();
    assert_eq!(value["results"]["check"], "unverified");
}
