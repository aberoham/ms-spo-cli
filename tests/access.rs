//! The `access` commands that change who can reach something, whole, against
//! mock hosts.

mod support;

use ms_spo_cli::env::ScriptedInput;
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
    let id = if at.ends_with("AllFields") {
        "GUID"
    } else {
        "Id"
    };
    format!("{at}?$select={id},HasUniqueRoleAssignments")
}

fn assignments(at: &str) -> String {
    let select = Assignment::SELECT.replace('/', "%2F");
    format!("{at}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings")
}

/// What one principal was given at `at`, asked for alone.
fn alone(at: &str, principal: u32) -> String {
    let select = Assignment::SELECT.replace('/', "%2F");
    format!(
        "{at}/RoleAssignments/getbyprincipalid({principal})?$select={select}\
         &$expand=Member,RoleDefinitionBindings"
    )
}

/// What SharePoint answers about a principal that was given nothing there
/// (Assumption: a 404; the code is its general one).
fn nothing_given() -> ResponseTemplate {
    sharepoint_error(404, "-1, System.ArgumentException")
}

fn own(own: bool) -> ResponseTemplate {
    let id = "00000000-0000-4000-8000-000000000007";
    json_response(
        200,
        json!({"Id": id, "GUID": id, "HasUniqueRoleAssignments": own}),
    )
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

fn role(id: u32, name: &str, kind: u32, low: &str) -> Value {
    json!({"Id": id, "Name": name, "RoleTypeKind": kind,
           "BasePermissions": {"High": "176", "Low": low}})
}

fn roles_target() -> String {
    format!("{API}/roledefinitions?$select={}", Role::SELECT)
}

fn site_roles(read: &str) -> ResponseTemplate {
    all(&[
        role(2, "Read", 2, read),
        role(6, "Edit", 6, "2"),
        role(1, "Limited Access", 1, "0"),
    ])
}

async fn roles_and_people(harness: &Harness) {
    harness.on(TENANT, &roles_target(), site_roles("1")).await;
    harness.on(TENANT, &people_target(), known()).await;
}

/// Sam, as the site knows them.
fn known() -> ResponseTemplate {
    all(&[json!({"Id": 11, "Title": "Sam Rivera", "LoginName": SAM, "PrincipalType": 1})])
}

fn people_target() -> String {
    let who = SAM
        .replace('#', "%23")
        .replace(':', "%3A")
        .replace('|', "%7C")
        .replace('@', "%40");
    format!(
        "{API}/siteusers?$select={}&$filter=LoginName%20eq%20%27{who}%27",
        Member::SELECT
    )
}

async fn ready() -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    found(&harness, FILE, &file()).await;
    roles_and_people(&harness).await;
    harness
}

/// What is asked before somebody loses access, about who else has it: nobody
/// is in the owners' group, and Alex administers the site.
async fn nobody_else(harness: &Harness) {
    let nobody = json!({"Id": 5, "Users": []});
    harness.on(TENANT, &members_target(5), all(&[nobody])).await;
    let alex = json!({"Id": 1, "Title": "Alex Wilber", "PrincipalType": 1, "IsSiteAdmin": true,
                      "LoginName": format!("i:0#.f|membership|{ALEX}")});
    harness.on(TENANT, &admins_target(), all(&[alex])).await;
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
    let more = [owners(), sam(&[READ]), given(9, "Visitors", 8, &[EDIT])];
    for (verb, request, before, after) in [
        ("grant", GRANT, &without[..], &with[..]),
        ("revoke", REVOKE, &with[..], &without[..]),
    ] {
        for (answer, own_after, after, exit, check) in [
            (done(), true, after, 0, "verified"),
            (ResponseTemplate::new(200), true, after, 0, "verified"),
            (done(), true, before, 4, "different"),
            // Somebody else's access changed as well.
            (done(), true, &more[..], 4, "different"),
            (done(), true, &[][..], 4, "different"),
            // Followed again: the role may be there, but it is not its own.
            (done(), false, after, 4, "different"),
            (ResponseTemplate::new(503), true, after, 4, "unverified"),
            (ResponseTemplate::new(503), true, before, 4, "unverified"),
        ] {
            let harness = ready().await;
            nobody_else(&harness).await;
            states(&harness, &file(), (true, before), (own_after, after)).await;
            // Asked only after a revoke that the list no longer shows.
            if verb == "revoke" && own_after && after == &without[..] {
                harness
                    .on(TENANT, &alone(&file(), 11), nothing_given())
                    .await;
            }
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

/// A role that was taken away is verified by asking for what its principal
/// was given, alone. The list of who was given what has no total, so a role
/// that it lacks is not known to be gone (rules 1 and 8). Only a 404 says
/// that nothing is given to them any more; with other roles left, the answer
/// has them and not this one.
#[tokio::test]
async fn a_role_that_was_taken_away_is_asked_for_alone() {
    let before = [owners(), sam(&[READ, EDIT])];
    let after = [owners(), sam(&[EDIT])];
    let listed = || all(&after);
    let counted = || json_response(200, json!({"odata.count": "2", "value": after}));
    let refused = || sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException");
    let mut cut = sam(&[EDIT]);
    // The name of the roles, and after it the sign that more of them follow.
    let more = ["RoleDefinitionBindings", "odata.nextLink"].join("@");
    cut[more.as_str()] = "https://contoso.sharepoint.com/more".into();
    let mut cut_with = sam(&[READ]);
    cut_with[more.as_str()] = "https://contoso.sharepoint.com/more".into();
    let mut crossed = sam(&[EDIT]);
    crossed["Member"]["Id"] = 12.into();
    for (list, asked, exit, check, removal) in [
        (
            listed(),
            nothing_given(),
            0,
            "verified",
            json!({"asked": "notFound", "status": 404, "listHadTotal": false, "proof": "asked",
                   "code": "-1, System.ArgumentException"}),
        ),
        (
            listed(),
            json_response(200, sam(&[EDIT, LIMITED])),
            0,
            "verified",
            json!({"asked": "without", "status": null, "code": null, "listHadTotal": false,
                   "proof": "asked"}),
        ),
        (
            listed(),
            json_response(200, sam(&[READ, EDIT])),
            4,
            "different",
            json!({"asked": "there", "status": null, "code": null, "listHadTotal": false,
                   "proof": null}),
        ),
        (
            listed(),
            refused(),
            4,
            "unverified",
            json!({"asked": "unknown", "status": 403, "listHadTotal": false, "proof": null,
                   "code": "-2147024891, System.UnauthorizedAccessException"}),
        ),
        // A 404 with another code than the one that was seen for a principal
        // with nothing given may be about the file, which can be gone by now.
        (
            listed(),
            sharepoint_error(404, "-2147024894, System.IO.FileNotFoundException"),
            4,
            "unverified",
            json!({"asked": "unknown", "status": 404, "listHadTotal": false, "proof": null,
                   "code": "-2147024894, System.IO.FileNotFoundException"}),
        ),
        (
            listed(),
            sharepoint_error(
                404,
                "-1, Microsoft.SharePoint.Client.ResourceNotFoundException",
            ),
            4,
            "unverified",
            json!({"asked": "unknown", "status": 404, "listHadTotal": false, "proof": null,
                   "code": "-1, Microsoft.SharePoint.Client.ResourceNotFoundException"}),
        ),
        // The same type name with another number is another answer: this
        // one is what a row that is not there gets, and the next one what
        // SharePoint says of an argument that it does not take.
        (
            listed(),
            sharepoint_error(404, "-2130575338, System.ArgumentException"),
            4,
            "unverified",
            json!({"asked": "unknown", "status": 404, "listHadTotal": false, "proof": null,
                   "code": "-2130575338, System.ArgumentException"}),
        ),
        (
            listed(),
            sharepoint_error(404, "-2147024809, System.ArgumentException"),
            4,
            "unverified",
            json!({"asked": "unknown", "status": 404, "listHadTotal": false, "proof": null,
                   "code": "-2147024809, System.ArgumentException"}),
        ),
        // Not known to mean "nothing is given": the code is shown.
        (
            listed(),
            sharepoint_error(400, "-2147024809, System.ArgumentException"),
            4,
            "unverified",
            json!({"asked": "unknown", "status": 400, "listHadTotal": false, "proof": null,
                   "code": "-2147024809, System.ArgumentException"}),
        ),
        (
            listed(),
            ResponseTemplate::new(503),
            4,
            "unverified",
            json!({"asked": "unknown", "status": 503, "listHadTotal": false, "proof": null,
                   "code": ""}),
        ),
        // The principal is theirs and the member inside is somebody else:
        // that is not an answer about them, as in the list.
        (
            listed(),
            json_response(200, crossed.clone()),
            4,
            "unverified",
            json!({"asked": "unknown", "status": null, "code": null, "listHadTotal": false,
                   "proof": null}),
        ),
        // A total that is not the number of what came shows nothing. (An
        // entry that came twice is refused before that: nothing is clear then.)
        (
            json_response(200, json!({"odata.count": "1", "value": after})),
            refused(),
            4,
            "unverified",
            json!({"asked": "unknown", "status": 403, "listHadTotal": false, "proof": null,
                   "code": "-2147024891, System.UnauthorizedAccessException"}),
        ),
        // About somebody else, or with roles that were cut short.
        (
            listed(),
            json_response(200, given(12, "x|y", 1, &[EDIT])),
            4,
            "unverified",
            json!({"asked": "unknown", "status": null, "code": null, "listHadTotal": false,
                   "proof": null}),
        ),
        (
            listed(),
            json_response(200, cut.clone()),
            4,
            "unverified",
            json!({"asked": "unknown", "status": null, "code": null, "listHadTotal": false,
                   "proof": null}),
        ),
        // A role that is left and came twice may stand where the one that
        // was taken away should be: not known, with a counted list as well.
        (
            listed(),
            json_response(200, sam(&[EDIT, EDIT])),
            4,
            "unverified",
            json!({"asked": "unknown", "status": null, "code": null, "listHadTotal": false,
                   "proof": null}),
        ),
        (
            counted(),
            json_response(200, sam(&[EDIT, EDIT])),
            4,
            "unverified",
            json!({"asked": "unknown", "status": null, "code": null, "listHadTotal": true,
                   "proof": null}),
        ),
        // A success that cannot be read is an answer too, and no total
        // makes up for it.
        (
            counted(),
            ResponseTemplate::new(200).set_body_string("<html></html>"),
            4,
            "unverified",
            json!({"asked": "unknown", "status": null, "code": null, "listHadTotal": true,
                   "proof": null}),
        ),
        // A part of an answer is enough to show that the role is there.
        (
            listed(),
            json_response(200, cut_with.clone()),
            4,
            "different",
            json!({"asked": "there", "status": null, "code": null, "listHadTotal": false,
                   "proof": null}),
        ),
        // And a list with a total does not outweigh an answer that has the
        // role, that is a part, or that is about somebody else.
        (
            counted(),
            json_response(200, cut_with),
            4,
            "different",
            json!({"asked": "there", "status": null, "code": null, "listHadTotal": true,
                   "proof": null}),
        ),
        (
            counted(),
            json_response(200, cut.clone()),
            4,
            "unverified",
            json!({"asked": "unknown", "status": null, "code": null, "listHadTotal": true,
                   "proof": null}),
        ),
        (
            counted(),
            json_response(200, crossed),
            4,
            "unverified",
            json!({"asked": "unknown", "status": null, "code": null, "listHadTotal": true,
                   "proof": null}),
        ),
        // A list with a total that agrees shows it by itself.
        (
            counted(),
            refused(),
            0,
            "verified",
            json!({"asked": "unknown", "status": 403, "listHadTotal": true, "proof": "total",
                   "code": "-2147024891, System.UnauthorizedAccessException"}),
        ),
    ] {
        let harness = ready().await;
        nobody_else(&harness).await;
        harness.on(TENANT, &standing(&file()), own(true)).await;
        let target = assignments(&file());
        harness.first(TENANT, &target, 2, all(&before)).await;
        harness.on(TENANT, &target, list).await;
        harness.on(TENANT, &alone(&file(), 11), asked).await;
        allow(&harness, REVOKE, done()).await;
        let value = harness
            .run(&args("revoke", TO_SAM))
            .await
            .expect(exit)
            .json();
        assert_eq!(value["results"]["check"], check, "{removal}");
        assert_eq!(value["results"]["result"]["removal"], removal);
        if check == "unverified" {
            let reasons = value["outcome"]["reasons"].to_string();
            let total = if removal["listHadTotal"] == true {
                "came with a total, but the question"
            } else {
                "without a total"
            };
            assert!(reasons.contains(total), "{reasons}");
            assert_eq!(value["results"]["applied"], Value::Null);
        }
        assert_eq!(harness.written(TENANT).await, 1);
    }
}

#[tokio::test]
async fn only_what_is_plain_is_given_or_taken_away() {
    let two = [owners(), sam(&[READ, EDIT])];
    let limited = [owners(), sam(&[LIMITED])];
    let link = [given(6, "SharingLinks.x.OrganizationEdit.y", 8, &[EDIT])];
    let same = [owners(), owners()];
    let mut torn = sam(&[READ]);
    torn["PrincipalId"] = 12.into();
    let mut nameless = given(6, "x", 8, &[EDIT]);
    nameless["Member"]["Title"] = Value::Null;
    let mut kindless = sam(&[READ]);
    kindless["RoleDefinitionBindings"][0]["RoleTypeKind"] = Value::Null;
    let mut two_names = sam(&[READ, EDIT]);
    two_names["RoleDefinitionBindings"][1]["Id"] = 2.into();
    let renamed = [given(9, "Visitors", 8, &[("Full Control", 2, 5)])];
    let elsewhere = [sam(&[READ]), given(9, "Visitors", 8, &[("Edit", 2, 6)])];
    let twice = [sam(&[READ]), given(12, SAM, 1, &[READ])];
    let person = &["--person", "sam@contoso.example"][..];
    let role = |role: &'static str| [person, &["--role", role]].concat();
    for (verb, rest, there, says) in [
        ("grant", role("Read"), &two[..], "there already"),
        ("grant", role("Read"), &renamed[..], "another name there"),
        ("grant", role("Limited Access"), &two[..], "no such role"),
        ("grant", role("Nothing"), &two[..], "Read (2), Edit (6)"),
        ("grant", role("Read"), &same[..], "who was given what"),
        ("revoke", role("Read"), &twice[..], "who was given what"),
        ("revoke", role("Read"), &[torn][..], "who was given what"),
        (
            "revoke",
            vec!["--group", "6"],
            &[nameless][..],
            "who was given what",
        ),
        (
            "revoke",
            role("Read"),
            &[kindless][..],
            "who was given what",
        ),
        (
            "revoke",
            role("Read"),
            &[two_names][..],
            "who was given what",
        ),
        ("revoke", role("Read"), &elsewhere[..], "who was given what"),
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
    harness.on(TENANT, &roles_target(), site_roles("1")).await;
    harness.on(TENANT, &people_target(), all(&[])).await;
    // SharePoint's search for people knows them, and the site does not.
    let by_email = site_people("Email", "sam@contoso.example");
    harness.on(TENANT, &by_email, all(&[])).await;
    let found = person_found(SAM, "Sam Rivera", "");
    search(&harness, "sam@contoso.example", found).await;
    let error = harness.run(&args("grant", TO_SAM)).await.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    for part in [
        "the site does not know \"Sam Rivera\" (i:0#.f|membership|sam@contoso.example) yet",
        "This command adds nobody to a site",
        "\n  spo group member add SITE GROUP LOGIN\n",
        "\nSITE is https://contoso.sharepoint.com/sites/finance\n",
        "\nLOGIN is i:0#.f|membership|sam@contoso.example\n",
        "How they were looked up: the person was found by SharePoint's search for people",
    ] {
        assert!(message.contains(part), "{part}: {message}");
    }
    // Only the search was a POST, and it reads.
    assert_eq!(posts(&harness).await, [SEARCH]);
}

/// Who is in a SharePoint group, which a plan asks before the group gains or
/// loses a role: a login that stands for everybody could be in it.
async fn in_group(harness: &Harness, group: u32, answer: ResponseTemplate) {
    let target = format!("{API}/sitegroups({group})/users?$select={}", Member::SELECT);
    harness.on(TENANT, &target, answer).await;
}

fn kim() -> Value {
    json!({"Id": 21, "Title": "Kim", "LoginName": "i:0#.f|membership|kim@contoso.example",
           "PrincipalType": 1, "IsSiteAdmin": false})
}

#[tokio::test]
async fn a_group_is_given_a_role() {
    let harness = ready().await;
    in_group(&harness, 9, all(&[kim()])).await;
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
    for (own_after, after, exit, check) in [
        (false, &holder[..], 0, "verified"),
        (true, &holder[..], 4, "different"),
        // It follows, but others have access than the plan says.
        (false, &mine[..], 4, "different"),
    ] {
        let harness = ready().await;
        above(&harness).await;
        in_group(&harness, 9, all(&[kim()])).await;
        states(&harness, &file(), (true, &mine), (own_after, after)).await;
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
        assert!(
            effects[0].contains("follow the permissions of the list"),
            "{effects:?}"
        );
        assert!(effects[1].contains("everything below"), "{effects:?}");
        assert_eq!(effects.len(), 5, "{effects:?}");
    }
    // What would be followed changes, or cannot be read.
    let harness = ready().await;
    above(&harness).await;
    in_group(&harness, 9, all(&[kim()])).await;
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

/// The reset takes every permission of its own away, listed or not. So
/// without a total "nobody" is nobody among those listed, and a plan made
/// from a list with a total is not good for one without.
#[tokio::test]
async fn restoring_inheritance_without_a_total_claims_only_what_was_listed() {
    let same = [owners()];
    let counted = || json_response(200, json!({"value": [owners()], "odata.count": 1}));
    for with_total in [false, true] {
        let harness = ready().await;
        above(&harness).await;
        let list = || if with_total { counted() } else { all(&same) };
        harness
            .first(TENANT, &standing(&file()), 2, own(true))
            .await;
        harness.on(TENANT, &standing(&file()), own(false)).await;
        harness.on(TENANT, &assignments(&file()), list()).await;
        harness.on(TENANT, &standing(&library()), own(true)).await;
        harness.on(TENANT, &assignments(&library()), list()).await;
        allow(&harness, RESTORE, done()).await;
        let run = harness.run(&args("restore-inheritance", &[])).await;
        let plan = run.expect(0).json()["results"]["plan"].clone();
        let effects = plan["effects"].to_string();
        let warnings = plan["warnings"].to_string();
        for verb in ["loses", "gains"] {
            let all_of_them = effects.contains(&format!("\"Nobody {verb} a role there\""));
            let listed = effects.contains(&format!("Nobody who was listed {verb} a role there"));
            assert_eq!(
                (all_of_them, listed),
                (with_total, !with_total),
                "{effects}"
            );
        }
        let warned = warnings.contains("did not list is lost as well");
        assert_eq!(warned, !with_total, "{warnings}");
    }

    // An entry that says itself that a part of it is missing: the roles of
    // somebody, by a link to more or by a count above what came.
    for (key, value) in [
        ("RoleDefinitionBindings odata.nextLink", json!("more")),
        ("RoleDefinitionBindings odata.count", json!(2)),
    ] {
        // Written apart, so that it does not look like an address.
        let key = key.replace(' ', "@");
        let mut cut = owners();
        cut[key.as_str()] = value;
        let harness = ready().await;
        above(&harness).await;
        harness.on(TENANT, &standing(&file()), own(true)).await;
        harness.on(TENANT, &assignments(&file()), all(&[cut])).await;
        let run = harness.run(&args("restore-inheritance", &[])).await;
        let error = run.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("could not all be read"),
            "{key}: {message}"
        );
        assert!(message.contains("only a part"), "{key}: {message}");
        assert_eq!(harness.written(TENANT).await, 0);
    }

    // The plan was made from a list with a total. The list that is read
    // again has none, and says less.
    let harness = ready().await;
    above(&harness).await;
    harness.on(TENANT, &standing(&file()), own(true)).await;
    let target = assignments(&file());
    harness.first(TENANT, &target, 1, counted()).await;
    harness.on(TENANT, &target, all(&same)).await;
    harness.on(TENANT, &standing(&library()), own(true)).await;
    harness
        .on(TENANT, &assignments(&library()), counted())
        .await;
    let run = harness.run(&args("restore-inheritance", &[])).await;
    let error = run.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("have changed since the plan"), "{message}");
    assert_eq!(harness.written(TENANT).await, 0);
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
    let other = json!({"GUID": "00000000-0000-4000-8000-000000000008",
                       "HasUniqueRoleAssignments": true});
    harness.json(TENANT, &standing(&file()), other).await;
    harness
        .first(TENANT, &assignments(&file()), 2, all(&before))
        .await;
    harness.on(TENANT, &assignments(&file()), all(&after)).await;
    allow(&harness, GRANT, done()).await;
    let value = harness.run(&args).await.expect(4).json();
    assert_eq!(value["results"]["check"], "unverified");
}

/// The digest covers whom the site means and what the role allows.
#[tokio::test]
async fn an_approval_is_for_the_role_as_it_was() {
    let there = [owners()];
    let harness = ready().await;
    states(&harness, &file(), (true, &there), (true, &there)).await;
    let args = args("grant", TO_SAM);
    let plan = harness.run(&[&args[..], &["--dry-run"]].concat()).await;
    let digest = plan.expect(0).json()["results"]["plan"]["digest"].clone();
    for (first, exit) in [("1", 1), ("3", 3)] {
        let harness = Harness::signed_in(Access::Write).await;
        found(&harness, FILE, &file()).await;
        harness
            .first(TENANT, &roles_target(), 1, site_roles(first))
            .await;
        // Read lets people do more now.
        harness.on(TENANT, &roles_target(), site_roles("3")).await;
        harness.on(TENANT, &people_target(), known()).await;
        states(&harness, &file(), (true, &there), (true, &there)).await;
        let approved = [&args[..], &["--expect-digest", digest.as_str().unwrap()]].concat();
        harness.run(&approved).await.expect(exit);
        assert_eq!(harness.written(TENANT).await, 0);
    }
}

/// A library follows the site, and the one role somebody has needs no name.
#[tokio::test]
async fn a_library_follows_the_site_and_warnings_are_given() {
    let me = format!("i:0#.f|membership|{ALEX}");
    let everyone = "c:0-.f|rolemanager|spo-grid-all-users/00000000-0000-4000-8000-000000000002";
    let link = "SharingLinks.x.OrganizationEdit.y";
    let mine = [
        owners(),
        given(12, &me, 1, &[READ]),
        given(6, link, 8, &[EDIT]),
    ];
    let site = [
        owners(),
        given(13, everyone, 4, &[READ]),
        given(14, "c:0(.s|true", 4, &[READ]),
        given(15, "c:0!.s|windows", 4, &[READ]),
        given(16, "c:0!.s|forms:membership", 4, &[READ]),
    ];
    let start = async || {
        let harness = Harness::signed_in(Access::Write).await;
        above(&harness).await;
        nobody_else(&harness).await;
        // The group of a link is read like any other: a title proves nothing.
        in_group(&harness, 6, all(&[kim()])).await;
        states(&harness, &library(), (true, &mine), (false, &site)).await;
        states(&harness, API, (true, &site), (true, &site)).await;
        harness
    };
    let args = ["access", "restore-inheritance", LIBRARY, "--yes", "--json"];
    // Logins that stand for everybody gain a role there, so --yes alone
    // does not approve it.
    let harness = start().await;
    let refused = harness.run(&args).await.expect(3).json();
    assert_eq!(refused["error"]["code"], "DigestRequired");
    assert_eq!(harness.written(TENANT).await, 0);
    let digest = refused["results"]["plan"]["digest"].as_str().unwrap();

    let harness = start().await;
    let target = format!("{}{RESTORE}", library());
    harness
        .on_change("POST", TENANT, &target, None, done())
        .await;
    let args = [&args[..], &["--expect-digest", digest]].concat();
    let value = harness.run(&args).await.expect(0).json();
    let plan = &value["results"]["plan"];
    let effects = plan["effects"].to_string();
    assert!(effects.contains("permissions of the site"), "{effects}");
    let warnings = plan["warnings"].to_string();
    for says in [
        "you lose",
        "a sharing link can stop",
        "this login stands for everyone in the organisation except guests",
        // Whether guests count is a setting of the tenant, which is not read.
        "this login stands for everyone in the organisation; whether guests are included depends \
         on a tenant setting that was not read (ShowEveryoneClaim)",
        "this login stands for the older claim \\\"All Users (windows)\\\", which probably stands \
         for everyone in the organisation (not confirmed); whether guests are included depends \
         on a tenant setting that was not read (ShowAllUsersClaim)",
        "the older claim \\\"All Users (membership)\\\", which probably stands for everyone in \
         the organisation (not confirmed); whether guests are included depends on a tenant \
         setting that was not read (ShowAllUsersClaim)",
        // The plan is the only record of what is lost.
        "It gives no total to compare",
    ] {
        assert!(warnings.contains(says), "{warnings}");
    }

    let harness = ready().await;
    nobody_else(&harness).await;
    states(
        &harness,
        &file(),
        (true, &mine),
        (true, &[mine[0].clone(), mine[2].clone()]),
    )
    .await;
    let request = "/roleassignments/removeroleassignment(principalid=12,roledefid=2)";
    allow(&harness, request, done()).await;
    harness
        .on(TENANT, &alone(&file(), 12), nothing_given())
        .await;
    let run = harness
        .run(&[
            "access",
            "revoke",
            FILE,
            "--person",
            ALEX,
            "--yes",
            "--json",
            "--wrap-untrusted",
        ])
        .await;
    let value = run.expect(0).json();
    let warnings = value["results"]["plan"]["warnings"].to_string();
    assert!(warnings.contains("signed in with"), "{warnings}");
    let name = &value["results"]["result"]["given"][0]["title"];
    assert!(name.as_str().unwrap().contains("UNTRUSTED"), "{name}");
}

/// The access that is easiest to forget: rows and folders with their own.
#[tokio::test]
async fn taking_access_away_says_what_keeps_it() {
    let harness = Harness::signed_in(Access::Write).await;
    above(&harness).await;
    nobody_else(&harness).await;
    let held = [owners(), sam(&[READ])];
    states(&harness, &library(), (true, &held), (true, &held)).await;
    let args = [
        "access",
        "revoke",
        LIBRARY,
        "--person",
        SAM,
        "--dry-run",
        "--json",
    ];
    let value = harness.run(&args).await.expect(0).json();
    let warnings = value["results"]["plan"]["warnings"].to_string();
    assert!(
        warnings.contains("spo access broken https://"),
        "{warnings}"
    );
    // A file has nothing below it.
    let harness = ready().await;
    nobody_else(&harness).await;
    states(&harness, &file(), (true, &held), (true, &held)).await;
    let args = [&args[..2], &[FILE], &args[3..]].concat();
    let value = harness.run(&args).await.expect(0).json();
    let warnings = value["results"]["plan"]["warnings"].to_string();
    assert!(!warnings.contains("access broken"), "{warnings}");
}

/// The path names the list. Nothing is sent about all of it.
#[tokio::test]
async fn the_address_of_one_row_changes_nothing() {
    let harness = Harness::signed_in(Access::Write).await;
    let row = format!("https://{TENANT}/sites/finance/Lists/Tasks/DispForm.aspx?ID=91");
    for more in [
        &["show", &row][..],
        &["revoke", &row, "--person", SAM, "--yes"],
    ] {
        let said = harness.run(&[&["access"], more].concat()).await;
        let said = said.expect(1).stderr();
        assert!(said.contains("91_.000"), "{said}");
    }
    assert_eq!(harness.written(TENANT).await, 0);
}

/// A list that stops early decides nothing.
#[tokio::test]
async fn a_part_of_the_permissions_or_roles_is_not_taken_as_whole() {
    let more = |path: &str, first: Value| {
        let next = format!("https://{TENANT}{path}?p=2");
        json_response(200, json!({"value": [first], "odata.nextLink": next}))
    };
    let given_at = format!("{}/RoleAssignments", file());
    let roles_at = format!("{API}/roledefinitions");
    for at in [&given_at, &roles_at] {
        let harness = Harness::signed_in(Access::Write).await;
        found(&harness, FILE, &file()).await;
        harness.on(TENANT, &standing(&file()), own(true)).await;
        if at == &given_at {
            harness
                .on(TENANT, &assignments(&file()), more(at, owners()))
                .await;
        } else {
            harness
                .on(TENANT, &assignments(&file()), all(&[owners()]))
                .await;
            harness
                .on(TENANT, &roles_target(), more(at, role(2, "Read", 2, "1")))
                .await;
        }
        harness
            .on(TENANT, &format!("{at}?p=2"), sharepoint_error(403, "-1, X"))
            .await;
        let error = harness.run(&args("grant", TO_SAM)).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("could not all be read"), "{message}");
        assert_eq!(harness.written(TENANT).await, 0);
    }
}

/// Without its rights, or with two meanings, a role is not given.
#[tokio::test]
async fn a_role_that_is_not_clear_is_not_given() {
    let mut empty = role(2, "Read", 2, "1");
    empty["BasePermissions"] = json!({});
    let mut half = role(2, "Read", 2, "1");
    half["BasePermissions"] = json!({"High": "176"});
    let double = role(2, "Full Control", 5, "4294967295");
    for roles in [
        vec![empty],
        vec![half],
        vec![role(2, "Read", 2, "1"), double],
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        found(&harness, FILE, &file()).await;
        harness.on(TENANT, &standing(&file()), own(true)).await;
        harness
            .on(TENANT, &assignments(&file()), all(&[owners()]))
            .await;
        harness.on(TENANT, &roles_target(), all(&roles)).await;
        let error = harness.run(&args("grant", TO_SAM)).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("which roles there are"), "{message}");
        assert_eq!(harness.written(TENANT).await, 0);
    }
}

/// Graph finds what a sharing link or `--library` names. A sign-in without
/// its permission can still use every other target, and is told which not.
#[tokio::test]
async fn what_only_graph_can_find_needs_a_permission_of_its_own() {
    let words = "Sites.Read.All, for --library";
    let harness = Harness::new().await;
    for command in [
        "show",
        "mine",
        "grant",
        "revoke",
        "break-inheritance",
        "restore-inheritance",
    ] {
        let help = harness.run(&["access", command, "--help"]).await.expect(0);
        assert!(help.stdout().contains(words), "{}", help.stdout());
    }
    let help = harness.run(&["access", "broken", "--help"]).await;
    assert!(!help.expect(0).stdout().contains("Graph   "));
    drop(harness);

    let site = format!("/v1.0/sites/{TENANT}:/sites/finance");
    let args = [
        "access",
        "mine",
        "--site",
        "/sites/finance",
        "--library",
        "Documents",
    ];
    for (scope, told) in [
        ("User.Read", true),
        ("User.Read Files.Read.All", true),
        ("User.Read Sites.Read.All", false),
    ] {
        let harness = Harness::new().await;
        harness.store_sign_in(Access::Read, scope);
        harness
            .on(GRAPH, &site, graph_error(403, "accessDenied"))
            .await;
        let error = harness.run(&args).await.expect(1);
        let error = error.stderr();
        assert_eq!(
            error.contains("does not hold Sites.Read.All"),
            told,
            "{error}"
        );

        let root = json!({"siteCollection": {"hostname": TENANT}});
        harness.json(GRAPH, ROOT_SITE, root).await;
        for host in [TENANT, MY] {
            let user = json!({"Id": 1});
            harness
                .json(
                    host,
                    "/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin",
                    user,
                )
                .await;
        }
        let answer = harness.run(&["doctor", "--json"]).await.expect(0).json();
        let checks = answer["results"]["checks"].as_array().unwrap();
        for (command, takes_a_link) in [("access mine", true), ("access broken", false)] {
            let one = checks.iter().find(|one| one["check"] == command).unwrap();
            assert_eq!(one["status"], "unknown", "{one}");
            let evidence = one["evidence"].as_str().unwrap();
            let library = evidence.contains("--library may not work");
            assert_eq!(library, told && takes_a_link, "{evidence}");
            let link = evidence.contains("a sharing link may not work");
            assert_eq!(link, scope == "User.Read" && takes_a_link, "{evidence}");
        }
    }
}

/// Permission for files is not enough to find a site, which `--library` needs.
/// The other targets work without it.
#[tokio::test]
async fn a_library_needs_more_than_permission_for_files() {
    let site = format!("/v1.0/sites/{TENANT}:/sites/finance");
    let args = [
        "file",
        "list",
        "--site",
        "/sites/finance",
        "--library",
        "Documents",
    ];
    for (scope, told) in [
        ("User.Read Files.Read.All", true),
        ("User.Read Files.Read.All Sites.Read.All", false),
    ] {
        let harness = Harness::new().await;
        harness.store_sign_in(Access::Read, scope);
        harness
            .on(GRAPH, &site, graph_error(403, "accessDenied"))
            .await;
        let error = harness.run(&args).await.expect(1);
        let words =
            "does not hold Sites.Read.All, which matters if the target was given by --library";
        assert_eq!(error.stderr().contains(words), told, "{}", error.stderr());

        let root = json!({"siteCollection": {"hostname": TENANT}});
        harness.json(GRAPH, ROOT_SITE, root).await;
        for host in [TENANT, MY] {
            harness
                .json(
                    host,
                    "/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin",
                    json!({"Id": 1}),
                )
                .await;
        }
        let answer = harness.run(&["doctor", "--json"]).await.expect(0).json();
        let checks = answer["results"]["checks"].as_array().unwrap();
        let one = checks.iter().find(|one| one["check"] == "file list");
        let evidence = one.unwrap()["evidence"].as_str().unwrap();
        let library = evidence.contains("--library may not work");
        assert_eq!(library, told, "{evidence}");
    }
}

/// An app for `Sites.Selected` may open one site and not the first one of the
/// tenant, which is the one that says which site holds a path (Observed).
#[tokio::test]
async fn a_site_is_found_without_the_right_to_open_the_first_one() {
    let harness = Harness::signed_in(Access::Read).await;
    let ask = "_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com%2F\
               sites%2Ffinance%27";
    let no = json!({"odata.error": {"code": "-2147024891, System.UnauthorizedAccessException",
        "message": {"lang": "en-US", "value": "Attempted to perform an unauthorized operation."}}});
    let refused = json_response(403, no);
    harness.on(TENANT, &format!("/{ask}"), refused).await;
    let web = json!({"value": format!("https://{TENANT}/sites/finance")});
    let target = format!("/sites/finance/{ask}");
    harness.json(TENANT, &target, web).await;
    let mask = json!({"EffectiveBasePermissions": {"High": "66096", "Low": "136515681"}});
    let target = format!("{API}/EffectiveBasePermissions");
    harness.json(TENANT, &target, mask).await;
    let app = json!({"Id": 1_073_741_822, "Title": "SharePoint App", "Email": "", "IsSiteAdmin": false,
                     "LoginName": "i:0i.t|00000003-0000-0ff1-ce00-000000000000|app@sharepoint"});
    let target = format!("{API}/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin");
    harness.json(TENANT, &target, app).await;
    let run = harness.run(&["access", "mine", "/sites/finance", "--json"]);
    let value = run.await.expect(0).json();
    assert_eq!(value["results"]["permissions"]["high"], "66096");
}

fn admins_target() -> String {
    format!(
        "{API}/siteusers?$select={}&$filter=IsSiteAdmin%20eq%20true",
        Member::SELECT
    )
}

fn members_target(group: u32) -> String {
    let select: Vec<String> = Member::SELECT
        .split(',')
        .map(|name| format!("Users%2F{name}"))
        .collect();
    let select = select.join(",");
    format!("{API}/sitegroups?$select=Id,{select}&$expand=Users&$filter=Id%20eq%20{group}")
}

/// Taking a role away does not say that somebody is out when they are not, or
/// when that could not be seen.
#[tokio::test]
async fn taking_a_role_away_says_who_keeps_access() {
    let someone = |id: u32, login: &str, kind: u32| json!({"Id": id, "Title": login, "LoginName": login, "PrincipalType": kind, "IsSiteAdmin": id == 1});
    let boss = someone(1, "i:0#.f|membership|alex@contoso.example", 1);
    let me = someone(11, SAM, 1);
    let sales = "c:0t.c|tenant|00000000-0000-4000-8000-000000000004";
    let everyone = "c:0(.s|true";
    let staff = "c:0-.f|rolemanager|spo-grid-all-users/00000000-0000-4000-8000-000000000002";
    let link = |kind: &str| {
        format!("SharingLinks.00000000-0000-4000-8000-000000000008.{kind}.00000000-0000-4000-8000-000000000009")
    };
    let (named_link, open_link) = (link("Flexible"), link("OrganizationView"));
    let none = "has no other way in here that spo can see";
    let unknown = "keeps access here is not known: ";
    let plain = vec![boss.clone()];
    let admin = |mut who: Value| {
        who["IsSiteAdmin"] = true.into();
        who
    };
    let cases = [
        // What else is there, who is in the group 5, the administrators, what is said.
        (
            vec![],
            Some(vec![boss.clone()]),
            plain.clone(),
            none.to_owned(),
        ),
        (
            vec![],
            Some(vec![boss.clone(), me.clone()]),
            plain.clone(),
            "keeps access here: Full Control, through the group \\\"Finance Owners\\\"".into(),
        ),
        (
            vec![],
            Some(vec![]),
            vec![boss.clone(), admin(me.clone())],
            "keeps access here: as an administrator of the site".into(),
        ),
        (
            vec![given(12, staff, 4, &[READ])],
            Some(vec![]),
            plain.clone(),
            "keeps access here: Read, given to everyone".into(),
        ),
        (
            vec![given(12, everyone, 4, &[READ])],
            Some(vec![]),
            plain.clone(),
            "keeps access here: Read, given to everyone".into(),
        ),
        (
            vec![given(12, sales, 4, &[READ])],
            Some(vec![me.clone()]),
            plain.clone(),
            "keeps access here, and may have more than this: Full Control, through".into(),
        ),
        (
            vec![given(12, &open_link, 8, &[EDIT])],
            Some(vec![me.clone()]),
            plain.clone(),
            "keeps access here, and may have more than this: Full Control, through".into(),
        ),
        // That the older claims count for one of the organisation's people
        // was never seen, so they are not called a way in.
        (
            vec![given(12, "c:0!.s|windows", 4, &[READ])],
            Some(vec![]),
            plain.clone(),
            format!("{unknown}access was given to an older claim for all users, which may or"),
        ),
        (
            vec![given(12, "C:0!.S|Forms%3AMembership", 4, &[READ])],
            Some(vec![]),
            plain.clone(),
            format!("{unknown}access was given to an older claim for all users, which may or"),
        ),
        // Nobody has more than an administrator.
        (
            vec![given(12, sales, 4, &[READ])],
            Some(vec![]),
            vec![boss.clone(), admin(me.clone())],
            "keeps access here: as an administrator of the site".into(),
        ),
        // Limited Access opens nothing here.
        (
            vec![given(12, sales, 4, &[LIMITED])],
            Some(vec![]),
            plain.clone(),
            none.into(),
        ),
        (
            vec![given(12, sales, 4, &[READ])],
            Some(vec![]),
            plain.clone(),
            format!("{unknown}SharePoint does not show who is in {sales}"),
        ),
        // A group within the group, and one among the administrators.
        (
            vec![],
            Some(vec![someone(12, sales, 4)]),
            plain.clone(),
            format!("{unknown}SharePoint does not show who is in {sales}"),
        ),
        (
            vec![],
            Some(vec![]),
            vec![boss.clone(), admin(someone(12, sales, 4))],
            format!("{unknown}SharePoint does not show who is in {sales}"),
        ),
        (
            vec![given(12, &open_link, 8, &[READ])],
            Some(vec![]),
            plain.clone(),
            format!("{unknown}another link is open to more than named people"),
        ),
        (
            vec![],
            None,
            plain.clone(),
            format!("{unknown}who is in \\\"Finance Owners\\\" could not be read"),
        ),
        // Not everybody can be told apart.
        (
            vec![],
            Some(vec![json!({"Id": 12, "Title": "?", "PrincipalType": 1})]),
            plain.clone(),
            format!("{unknown}who is in \\\"Finance Owners\\\" could not be read"),
        ),
        // The filter did not count.
        (
            vec![],
            Some(vec![]),
            vec![boss.clone(), me.clone()],
            format!("{unknown}who administers the site could not be read"),
        ),
        // Every site has an administrator.
        (
            vec![],
            Some(vec![]),
            vec![],
            format!("{unknown}who administers the site could not be read"),
        ),
    ];
    for (more, members, admins, said) in cases {
        let harness = ready().await;
        let held = [vec![owners(), sam(&[READ])], more].concat();
        states(&harness, &file(), (true, &held), (true, &held)).await;
        harness.on(TENANT, &admins_target(), all(&admins)).await;
        let one = format!("{API}/sitegroups(5)/users?$select={}", Member::SELECT);
        if let Some(members) = members {
            // Asked again on its own when the first answer is not clear.
            harness.on(TENANT, &one, all(&members)).await;
            let group = json!({"Id": 5, "Users": members});
            harness.on(TENANT, &members_target(5), all(&[group])).await;
        } else {
            // Neither way of asking who is in the group is allowed.
            let no = || sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException");
            harness.on(TENANT, &members_target(5), no()).await;
            harness.on(TENANT, &one, no()).await;
        }
        let run = harness
            .run(&[&["access", "revoke", FILE, "--dry-run", "--json"], TO_SAM].concat())
            .await;
        let effects = run.expect(0).json()["results"]["plan"]["effects"].to_string();
        assert!(effects.contains(&said), "{said}\n{effects}");
        assert_eq!(harness.written(TENANT).await, 0);
    }
    // The group did not come with the others, so it is asked for on its own.
    // When only a part of it comes, nobody seen in it proves nothing.
    let no = || sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException");
    let one = format!("{API}/sitegroups(5)/users?$select={}", Member::SELECT);
    let part = json!({"value": [boss], "odata.nextLink": format!("https://{FOREIGN}/more")});
    let cut = format!("{unknown}who is in \\\"Finance Owners\\\" could not be read");
    let whole = "keeps access here: Full Control, through the group".to_owned();
    for (together, alone, said) in [
        (no(), json_response(200, part.clone()), &cut),
        (all(&[]), json_response(200, part), &cut),
        (all(&[]), all(std::slice::from_ref(&me)), &whole),
    ] {
        let harness = ready().await;
        let held = [owners(), sam(&[READ])];
        states(&harness, &file(), (true, &held), (true, &held)).await;
        harness.on(TENANT, &admins_target(), all(&plain)).await;
        harness.on(TENANT, &members_target(5), together).await;
        harness.on(TENANT, &one, alone).await;
        let args = [&["access", "revoke", FILE, "--dry-run", "--json"], TO_SAM].concat();
        let value = harness.run(&args).await.expect(0).json();
        let effects = value["results"]["plan"]["effects"].to_string();
        assert!(effects.contains(said), "{said}\n{effects}");
        assert!(harness.asked(TENANT).await.contains(&one));
    }
    // Another role, and a link for named people.
    let harness = ready().await;
    let held = [sam(&[READ, EDIT]), given(12, &named_link, 8, &[READ])];
    states(&harness, &file(), (true, &held), (true, &held)).await;
    harness.on(TENANT, &admins_target(), all(&plain)).await;
    let group = json!({"Id": 12, "Users": [me]});
    harness.on(TENANT, &members_target(12), all(&[group])).await;
    let args = [&["access", "revoke", FILE, "--dry-run", "--json"], TO_SAM].concat();
    let value = harness.run(&args).await.expect(0).json();
    let effects = value["results"]["plan"]["effects"].to_string();
    let said = "keeps access here: Edit, given to them directly; Read, through another link";
    assert!(effects.contains(said), "{effects}");
}

/// A role given to, or taken from, a login that stands for everybody is felt
/// by everybody: `--yes` alone sends nothing, and the digest of the plan
/// approves it. An ordinary person's role needs no digest, as before. The
/// prompt has a test of its own below.
#[tokio::test]
async fn a_role_of_everyone_needs_the_digest_of_the_plan() {
    const STAFF: &str =
        "c:0-.f|rolemanager|spo-grid-all-users/00000000-0000-4000-8000-000000000002";
    for login in [
        "c:0(.s|true",
        "c:0!.s|windows",
        "c:0!.s|forms:membership",
        STAFF,
    ] {
        let claim = given(12, login, 4, &[READ]);
        let (without, with) = ([owners()], [owners(), claim.clone()]);
        for (verb, request, before, after) in [
            ("grant", "addroleassignment", &without[..], &with[..]),
            ("revoke", "removeroleassignment", &with[..], &without[..]),
        ] {
            let start = async || {
                let harness = ready().await;
                nobody_else(&harness).await;
                states(&harness, &file(), (true, before), (true, after)).await;
                let who = encoded(login);
                let target = format!(
                    "{API}/siteusers?$select={}&$filter=LoginName%20eq%20%27{who}%27",
                    Member::SELECT
                );
                let known = json!({"Id": 12, "Title": login, "LoginName": login,
                                   "PrincipalType": 4});
                harness.on(TENANT, &target, all(&[known])).await;
                harness
            };
            let args = args(verb, &["--person", login, "--role", "read"]);
            let harness = start().await;
            let refused = harness.run(&args).await.expect(3).json();
            assert_eq!(refused["error"]["code"], "DigestRequired", "{verb} {login}");
            assert_eq!(refused["results"]["applied"], false);
            let plan = &refused["results"]["plan"];
            let warnings = plan["warnings"].to_string();
            assert!(
                warnings.contains("so --yes needs --expect-digest with the digest of this plan"),
                "{warnings}"
            );
            assert_eq!(harness.written(TENANT).await, 0);
            let digest = plan["digest"].as_str().unwrap().to_owned();

            let harness = start().await;
            let request = format!("/roleassignments/{request}(principalid=12,roledefid=2)");
            allow(&harness, &request, done()).await;
            if verb == "revoke" {
                harness
                    .on(TENANT, &alone(&file(), 12), nothing_given())
                    .await;
            }
            let approved = [&args[..], &["--expect-digest", &digest]].concat();
            let value = harness.run(&approved).await.expect(0).json();
            assert_eq!(value["results"]["check"], "verified", "{verb} {login}");
            assert_eq!(harness.written(TENANT).await, 1);
            // Another plan's digest sends nothing either.
            let harness = start().await;
            let zeros = "0".repeat(64);
            let other = [&args[..], &["--expect-digest", &zeros]].concat();
            let value = harness.run(&other).await.expect(3).json();
            assert_eq!(value["error"]["code"], "DigestMismatch");
            assert_eq!(harness.written(TENANT).await, 0);
        }
    }
    // A SharePoint group that somebody called "Everyone" is a group: its
    // role is not everybody's, and it is not called a claim.
    let harness = ready().await;
    nobody_else(&harness).await;
    let named = given(12, "c:0(.s|true", 8, &[READ]);
    let held = [owners(), sam(&[READ]), named];
    states(&harness, &file(), (true, &held), (true, &held)).await;
    let me = json!({"Id": 11, "Title": SAM, "LoginName": SAM, "PrincipalType": 1,
                    "IsSiteAdmin": false});
    let group = json!({"Id": 12, "Users": [me]});
    let both = members_target(5).replace("Id%20eq%205", "Id%20eq%205%20or%20Id%20eq%2012");
    harness
        .on(TENANT, &both, all(&[json!({"Id": 5, "Users": []}), group]))
        .await;
    let args = [&["access", "revoke", FILE, "--dry-run", "--json"], TO_SAM].concat();
    let plan = harness.run(&args).await.expect(0).json()["results"]["plan"].clone();
    let effects = plan["effects"].to_string();
    // Its members were looked at, like those of any group.
    assert!(
        effects.contains("keeps access here: Read, through the group \\\"c:0(.s|true\\\""),
        "{effects}"
    );
    assert!(!effects.contains("given to everyone"), "{effects}");
    assert!(!plan["warnings"].to_string().contains("stands for"));
}

/// At the prompt, a person types the address of the target for such a
/// change. "y" is not enough, and another address is not either.
#[tokio::test]
async fn a_role_of_everyone_is_approved_by_typing_the_address() {
    let address = format!("https://{TENANT}{FILE}");
    let (without, with) = ([owners()], [owners(), given(12, "c:0(.s|true", 4, &[READ])]);
    let args = [
        "access",
        "revoke",
        FILE,
        "--person",
        "c:0(.s|true",
        "--role",
        "read",
    ];
    let start = async || {
        let harness = ready().await;
        nobody_else(&harness).await;
        states(&harness, &file(), (true, &with), (true, &without)).await;
        harness
    };
    let other = format!("https://{TENANT}/sites/finance");
    for typed in ["y", "yes", "", other.as_str(), FILE] {
        let harness = start().await;
        let input = std::sync::Arc::new(ScriptedInput::new(&[typed]));
        let run = harness
            .run_with(&args, |env, _| {
                env.input = input;
                env.stdin_is_terminal = true;
                env.stderr_is_terminal = true;
            })
            .await
            .expect(3);
        let asked = format!("Type {address} to apply");
        assert!(run.stderr().contains(&asked), "{}", run.stderr());
        assert_eq!(harness.written(TENANT).await, 0, "{typed}");
    }
    let harness = start().await;
    let request = "/roleassignments/removeroleassignment(principalid=12,roledefid=2)";
    allow(&harness, request, done()).await;
    harness
        .on(TENANT, &alone(&file(), 12), nothing_given())
        .await;
    let input = std::sync::Arc::new(ScriptedInput::new(&[address.as_str()]));
    harness
        .run_with(&args, |env, _| {
            env.input = input;
            env.stdin_is_terminal = true;
            env.stderr_is_terminal = true;
        })
        .await
        .expect(0);
    assert_eq!(harness.written(TENANT).await, 1);
}

/// A SharePoint group that holds a login for everybody is the same change as
/// the login itself: when such a group gains or loses a role, `--yes` alone
/// sends nothing. A group whose members could not be read, or not in a form
/// that says what they are, is not known to be without one, and is treated
/// the same; the plan says which it was.
#[tokio::test]
async fn a_group_that_holds_everyone_needs_the_digest_of_the_plan() {
    let everyone = json!({"Id": 12, "Title": "Everyone", "LoginName": "c:0(.s|true",
                          "PrincipalType": 4, "IsSiteAdmin": false});
    let staff = json!({"Id": 13, "Title": "Everyone except external users", "PrincipalType": 4,
        "LoginName": "c:0-.f|rolemanager|spo-grid-all-users/00000000-0000-4000-8000-000000000002",
        "IsSiteAdmin": false});
    let holds = "(Visitors) holds a login that stands for everyone in the organisation";
    let not_known = "(Visitors) could not be read";
    let refused = || sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException");
    let visitors = given(9, "Visitors", 8, &[READ]);
    let (without, with) = ([owners()], [owners(), visitors.clone()]);
    let mine = [owners(), sam(&[READ])];
    let other = |id: u32, login: &str| {
        json!({"Id": id, "Title": "?", "LoginName": login, "PrincipalType": 1,
               "IsSiteAdmin": false})
    };
    // A list that stops before its end: the rest could hold anybody.
    let next = format!("https://{TENANT}{API}/sitegroups(9)/users?p=2");
    let cut = json_response(200, json!({"value": [kim()], "odata.nextLink": next}));
    for (members, says) in [
        (all(&[kim(), everyone.clone()]), holds),
        (all(std::slice::from_ref(&staff)), holds),
        (refused(), not_known),
        (cut, "could not all be read"),
        // Somebody whose login name did not come could be anybody, and so
        // could one whose login name is only spaces.
        (all(&[kim(), json!({"Id": 30, "Title": "?"})]), not_known),
        (all(&[kim(), other(30, "  ")]), "who one of the members is"),
        // A member without a kind is not known to be a person, and a login
        // name with spaces around it is not known to be no claim.
        (
            all(&[
                kim(),
                json!({"Id": 30, "Title": "?", "LoginName": "c:0(.s|true"}),
            ]),
            "what kind one of the members is",
        ),
        (
            all(&[
                kim(),
                json!({"Id": 30, "Title": "?", "LoginName": " c:0(.s|true ",
                                "PrincipalType": 4}),
            ]),
            "has spaces around it",
        ),
        // One number for two login names: it is not plain who that is.
        (
            all(&[kim(), other(21, "i:0#.f|membership|x@contoso.example")]),
            "the same member twice",
        ),
    ] {
        for verb in ["grant", "revoke", "gains", "loses"] {
            let start = async || {
                let harness = ready().await;
                in_group(&harness, 9, members.clone()).await;
                let second = format!("{API}/sitegroups(9)/users?p=2");
                harness
                    .on(TENANT, &second, sharepoint_error(403, "-1, X"))
                    .await;
                match verb {
                    "grant" => {
                        states(&harness, &file(), (true, &without), (true, &with)).await;
                    }
                    "revoke" => {
                        states(&harness, &file(), (true, &with), (true, &without)).await;
                    }
                    // Following the library again gives the group its role
                    // there, or takes away the one that it has here.
                    "gains" => {
                        above(&harness).await;
                        states(&harness, &file(), (true, &without), (false, &with)).await;
                        states(&harness, &library(), (true, &with), (true, &with)).await;
                    }
                    _ => {
                        above(&harness).await;
                        states(&harness, &file(), (true, &with), (false, &mine)).await;
                        states(&harness, &library(), (true, &mine), (true, &mine)).await;
                    }
                }
                if verb == "grant" || verb == "revoke" {
                    let target = format!(
                        "{API}/sitegroups/getbyname('Visitors')?$select={}",
                        Group::SELECT
                    );
                    let group = json!({"Id": 9, "Title": "Visitors"});
                    harness.json(TENANT, &target, group).await;
                }
                harness
            };
            let by_group = ["--group", "Visitors", "--role", "2"];
            let (args, request) = match verb {
                "grant" => (
                    args("grant", &by_group),
                    "/roleassignments/addroleassignment(principalid=9,roledefid=2)",
                ),
                "revoke" => (
                    args("revoke", &by_group),
                    "/roleassignments/removeroleassignment(principalid=9,roledefid=2)",
                ),
                _ => (args("restore-inheritance", &[]), RESTORE),
            };
            let harness = start().await;
            let value = harness.run(&args).await.expect(3).json();
            assert_eq!(value["error"]["code"], "DigestRequired", "{verb} {says}");
            let plan = &value["results"]["plan"];
            let warnings = plan["warnings"].to_string();
            assert!(warnings.contains(says), "{verb}: {warnings}");
            assert!(
                warnings.contains("--yes needs --expect-digest with the digest of this plan"),
                "{warnings}"
            );
            if says != holds {
                assert!(
                    warnings.contains("so it is not known whether a login that stands for"),
                    "{warnings}"
                );
            }
            assert_eq!(harness.written(TENANT).await, 0);
            let digest = plan["digest"].as_str().unwrap().to_owned();

            let harness = start().await;
            allow(&harness, request, done()).await;
            if verb == "revoke" {
                harness
                    .on(TENANT, &alone(&file(), 9), nothing_given())
                    .await;
            }
            let approved = [&args[..], &["--expect-digest", &digest]].concat();
            let value = harness.run(&approved).await.expect(0).json();
            assert_eq!(value["results"]["check"], "verified", "{verb} {says}");
            assert_eq!(harness.written(TENANT).await, 1);
        }
    }
}

/// Who is in a group that gains or loses a role is part of what is approved,
/// and is read again before the request. If "Everyone" joins the group after
/// the plan was made, the approval is for another plan: nothing is sent,
/// whether it was given by digest, by `--yes` or at the prompt.
#[tokio::test]
async fn everyone_joining_the_group_after_the_plan_stops_the_change() {
    let everyone = json!({"Id": 12, "Title": "Everyone", "LoginName": "c:0(.s|true",
                          "PrincipalType": 4, "IsSiteAdmin": false});
    let visitors = given(9, "Visitors", 8, &[READ]);
    let (without, with) = ([owners()], [owners(), visitors.clone()]);
    let mine = [owners(), sam(&[READ])];
    let by_group = ["--group", "Visitors", "--role", "2"];
    for verb in ["grant", "revoke", "gains", "loses"] {
        // `plain` is how often the group is read before Everyone is in it.
        let start = async |plain: u64| {
            let harness = ready().await;
            let before = all(&[kim()]);
            let target = format!("{API}/sitegroups(9)/users?$select={}", Member::SELECT);
            harness.first(TENANT, &target, plain, before).await;
            in_group(&harness, 9, all(&[kim(), everyone.clone()])).await;
            match verb {
                "grant" => states(&harness, &file(), (true, &without), (true, &without)).await,
                "revoke" => states(&harness, &file(), (true, &with), (true, &with)).await,
                "gains" => {
                    above(&harness).await;
                    states(&harness, &file(), (true, &without), (true, &without)).await;
                    states(&harness, &library(), (true, &with), (true, &with)).await;
                }
                _ => {
                    above(&harness).await;
                    states(&harness, &file(), (true, &with), (true, &with)).await;
                    states(&harness, &library(), (true, &mine), (true, &mine)).await;
                }
            }
            let target = format!(
                "{API}/sitegroups/getbyname('Visitors')?$select={}",
                Group::SELECT
            );
            let group = json!({"Id": 9, "Title": "Visitors"});
            harness.json(TENANT, &target, group).await;
            harness
        };
        let args = match verb {
            "grant" => args("grant", &by_group),
            "revoke" => args("revoke", &by_group),
            _ => args("restore-inheritance", &[]),
        };
        // No write is mounted in any of these: one that is sent fails the run.
        // Between --dry-run and --yes --expect-digest.
        let harness = start(1).await;
        let dry = [&args[..], &["--dry-run"]].concat();
        let dry: Vec<&str> = dry.into_iter().filter(|arg| *arg != "--yes").collect();
        let value = harness.run(&dry).await.expect(0).json();
        let plan = &value["results"]["plan"];
        assert!(!plan["warnings"].to_string().contains("holds a login"));
        let digest = plan["digest"].as_str().unwrap().to_owned();
        let approved = [&args[..], &["--expect-digest", &digest]].concat();
        let value = harness.run(&approved).await.expect(3).json();
        assert_eq!(value["error"]["code"], "DigestMismatch", "{verb}");
        let warnings = value["results"]["plan"]["warnings"].to_string();
        assert!(warnings.contains("holds a login"), "{verb}: {warnings}");
        assert_eq!(harness.written(TENANT).await, 0);

        // Between the plan and the request, with --yes and with the digest
        // of that very plan.
        for with_digest in [false, true] {
            let harness = start(1).await;
            let all = match with_digest {
                true => [&args[..], &["--expect-digest", &digest]].concat(),
                false => args.clone(),
            };
            let value = harness.run(&all).await.expect(1).json();
            let message = value["error"]["message"].as_str().unwrap();
            assert!(message.contains("changed since the plan"), "{message}");
            assert_eq!(harness.written(TENANT).await, 0);
        }

        // The same at the prompt: "y" was for a plan without Everyone.
        let harness = start(1).await;
        let typed: Vec<&str> = args
            .iter()
            .copied()
            .filter(|arg| *arg != "--yes" && *arg != "--json")
            .collect();
        let input = std::sync::Arc::new(ScriptedInput::new(&["y"]));
        let run = harness
            .run_with(&typed, |env, _| {
                env.input = input;
                env.stdin_is_terminal = true;
                env.stderr_is_terminal = true;
            })
            .await
            .expect(1);
        assert!(
            run.stderr().contains("changed since the plan"),
            "{}",
            run.stderr()
        );
        assert_eq!(harness.written(TENANT).await, 0);
    }
}

/// The digest says whether the stronger approval was asked: the same change
/// to the same permissions has another digest when a group turns out to hold
/// "Everyone", and when its members cannot be read.
#[tokio::test]
async fn the_digest_differs_with_what_is_in_the_group() {
    let everyone = json!({"Id": 12, "Title": "Everyone", "LoginName": "c:0(.s|true",
                          "PrincipalType": 4, "IsSiteAdmin": false});
    let mut digests = Vec::new();
    for members in [
        all(&[kim()]),
        all(&[kim(), everyone]),
        sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException"),
        // Another refusal in other words is the same plan.
        sharepoint_error(403, "-1, Other"),
    ] {
        let harness = ready().await;
        in_group(&harness, 9, members).await;
        let without = [owners()];
        states(&harness, &file(), (true, &without), (true, &without)).await;
        let target = format!(
            "{API}/sitegroups/getbyname('Visitors')?$select={}",
            Group::SELECT
        );
        harness
            .json(TENANT, &target, json!({"Id": 9, "Title": "Visitors"}))
            .await;
        let rest = ["--group", "Visitors", "--role", "2", "--dry-run"];
        let args: Vec<&str> = args("grant", &rest)
            .into_iter()
            .filter(|arg| *arg != "--yes")
            .collect();
        let value = harness.run(&args).await.expect(0).json();
        digests.push(
            value["results"]["plan"]["digest"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    assert_ne!(digests[0], digests[1]);
    assert_ne!(digests[0], digests[2]);
    assert_ne!(digests[1], digests[2]);
    assert_eq!(digests[2], digests[3]);
}

/// The groups that gain a role are under the digest by their ids, not in the
/// order in which SharePoint happened to list them.
#[tokio::test]
async fn the_digest_does_not_depend_on_the_order_of_the_groups() {
    let everyone = json!({"Id": 12, "Title": "Everyone", "LoginName": "c:0(.s|true",
                          "PrincipalType": 4, "IsSiteAdmin": false});
    let (nine, ten) = (
        given(9, "Visitors", 8, &[READ]),
        given(10, "Members", 8, &[EDIT]),
    );
    let mine = [owners()];
    let mut digests = Vec::new();
    for holder in [[owners(), nine.clone(), ten.clone()], [ten, owners(), nine]] {
        let harness = ready().await;
        above(&harness).await;
        in_group(&harness, 9, all(&[kim()])).await;
        in_group(&harness, 10, all(std::slice::from_ref(&everyone))).await;
        states(&harness, &file(), (true, &mine), (true, &mine)).await;
        states(&harness, &library(), (true, &holder), (true, &holder)).await;
        let args = ["access", "restore-inheritance", FILE, "--dry-run", "--json"];
        let value = harness.run(&args).await.expect(0).json();
        let plan = &value["results"]["plan"];
        assert!(plan["warnings"].to_string().contains("holds a login"));
        digests.push(plan["digest"].as_str().unwrap().to_owned());
    }
    assert_eq!(digests[0], digests[1]);
}

/// The members of a group come without a total, as a rule. If they came with
/// one when the plan was made and come without one before the request, what
/// was approved is no longer what is known: nothing is sent.
#[tokio::test]
async fn an_approval_from_counted_members_does_not_hold_without_the_count() {
    let visitors = given(9, "Visitors", 8, &[READ]);
    let (without, with) = ([owners()], [owners(), visitors]);
    let counted = json_response(200, json!({"value": [kim()], "odata.count": 1}));
    let target = format!("{API}/sitegroups(9)/users?$select={}", Member::SELECT);
    let group_at = format!(
        "{API}/sitegroups/getbyname('Visitors')?$select={}",
        Group::SELECT
    );
    let rest = ["--group", "Visitors", "--role", "2"];
    let mut digests = Vec::new();
    // Counted both times, which is sent; then counted only for the plan.
    for (plain_after, exit) in [(false, 0), (true, 1)] {
        let harness = ready().await;
        match plain_after {
            true => {
                harness.first(TENANT, &target, 1, counted.clone()).await;
                in_group(&harness, 9, all(&[kim()])).await;
            }
            false => {
                harness.on(TENANT, &target, counted.clone()).await;
                let request = "/roleassignments/addroleassignment(principalid=9,roledefid=2)";
                allow(&harness, request, done()).await;
            }
        }
        states(&harness, &file(), (true, &without), (true, &with)).await;
        let group = json!({"Id": 9, "Title": "Visitors"});
        harness.json(TENANT, &group_at, group).await;
        let value = harness.run(&args("grant", &rest)).await.expect(exit).json();
        digests.push(
            value["results"]["plan"]["digest"]
                .as_str()
                .map(str::to_owned),
        );
        if plain_after {
            let message = value["error"]["message"].as_str().unwrap();
            assert!(message.contains("changed since the plan"), "{message}");
            assert_eq!(harness.written(TENANT).await, 0);
        } else {
            assert_eq!(harness.written(TENANT).await, 1);
        }
    }
    // The digest of a plan from a list without a count is another one.
    let harness = ready().await;
    in_group(&harness, 9, all(&[kim()])).await;
    states(&harness, &file(), (true, &without), (true, &without)).await;
    let group = json!({"Id": 9, "Title": "Visitors"});
    harness.json(TENANT, &group_at, group).await;
    let dry: Vec<&str> = args("grant", &rest)
        .into_iter()
        .filter(|arg| *arg != "--yes")
        .chain(["--dry-run"])
        .collect();
    let value = harness.run(&dry).await.expect(0).json();
    let plain = value["results"]["plan"]["digest"].as_str().unwrap();
    assert_ne!(digests[0].as_deref(), Some(plain));
}

/// A group that is named as the group of a sharing link is read like any
/// other when it loses a role: anybody can give a group such a title.
#[tokio::test]
async fn a_group_with_the_title_of_a_link_is_read_like_any_other() {
    let everyone = json!({"Id": 12, "Title": "Everyone", "LoginName": "c:0(.s|true",
                          "PrincipalType": 4, "IsSiteAdmin": false});
    let link = given(6, "SharingLinks.x.OrganizationEdit.y", 8, &[EDIT]);
    let (mine, holder) = ([owners(), link], [owners()]);
    let harness = ready().await;
    above(&harness).await;
    in_group(&harness, 6, all(&[everyone])).await;
    states(&harness, &file(), (true, &mine), (true, &mine)).await;
    states(&harness, &library(), (true, &holder), (true, &holder)).await;
    let run = harness.run(&args("restore-inheritance", &[])).await;
    let value = run.expect(3).json();
    assert_eq!(value["error"]["code"], "DigestRequired");
    let warnings = value["results"]["plan"]["warnings"].to_string();
    assert!(
        warnings.contains("holds a login that stands for everyone"),
        "{warnings}"
    );
    assert_eq!(harness.written(TENANT).await, 0);
}

/// Taking a role from "Everyone", or from the older claim, says in the plan
/// whom the login stands for and what is not known of guests.
#[tokio::test]
async fn the_plan_of_a_revoke_names_the_claim_for_everyone() {
    for (login, says) in [
        (
            "c:0(.s|true",
            "this login stands for everyone in the organisation; whether guests are included \
             depends on a tenant setting that was not read (ShowEveryoneClaim)",
        ),
        (
            "c:0!.s|windows",
            "this login stands for the older claim \\\"All Users (windows)\\\", which probably \
             stands for everyone in the organisation (not confirmed); whether guests are \
             included depends on a tenant setting that was not read (ShowAllUsersClaim)",
        ),
    ] {
        let harness = ready().await;
        nobody_else(&harness).await;
        let held = [owners(), given(12, login, 4, &[READ])];
        states(&harness, &file(), (true, &held), (true, &held)).await;
        let args = [
            "access",
            "revoke",
            FILE,
            "--person",
            login,
            "--dry-run",
            "--json",
        ];
        let value = harness.run(&args).await.expect(0).json();
        let warnings = value["results"]["plan"]["warnings"].to_string();
        assert!(warnings.contains(says), "{warnings}");
        assert!(!warnings.contains("guests included"), "{warnings}");
        assert_eq!(harness.written(TENANT).await, 0);
    }
}

/// A sign-in that may ask the directory looks into a group before it says
/// "not known".
#[tokio::test]
async fn who_keeps_access_is_looked_up_inside_a_group_of_the_directory() {
    const ID: &str = "00000000-0000-4000-8000-000000000004";
    let sales = format!("c:0t.c|tenant|{ID}");
    let in_it = || directory_user(1, "Sam", "Sam@contoso.example", false);
    let kim = || directory_user(2, "Kim", "kim@contoso.example", false);
    let named = |visibility: Value| {
        json_response(
            200,
            json!({"id": ID, "displayName": "Sales", "visibility": visibility}),
        )
    };
    let in_sales = "(in the directory: Sales)";
    let cases = [
        (
            named(Value::Null),
            json_response(200, directory_listing(&[kim(), in_it()])),
            format!("keeps access here: Read, through the directory group \\\"{sales} {in_sales}\\\""),
        ),
        (
            named(Value::Null),
            json_response(200, directory_listing(&[kim()])),
            // SharePoint's list gives no id in the directory, and Sam may
            // sign in by another name now: nobody found is not nobody.
            format!("is not known: nobody in \\\"{sales} {in_sales}\\\" signs in by the name that SharePoint has for them"),
        ),
        // Somebody of whom Graph sent an id alone may be Sam.
        (
            named(Value::Null),
            json_response(200, directory_listing(&[kim(), json!({"@odata.type": "#microsoft.graph.user",
                "id": "00000000-0000-4000-8000-000000000097"})])),
            "Microsoft Graph gave only an id for 1 of the people in it".to_owned(),
        ),
        // A count that is reached only because Kim came twice shows nothing:
        // Sam may be whoever did not come.
        (
            named(Value::Null),
            json_response(200, json!({"@odata.count": 2, "value": [kim(), kim()]})),
            "Microsoft Graph sent 1 of its members twice".to_owned(),
        ),
        (
            named(Value::Null),
            json_response(200, json!({"value": []})),
            "gave no count to compare".to_owned(),
        ),
        // An empty group that hides nobody holds nobody.
        (
            named(Value::Null),
            json_response(200, directory_listing(&[])),
            "has no other way in here that spo can see".to_owned(),
        ),
        // Whether it hides anybody is not said.
        (
            graph_error(403, "Authorization_RequestDenied"),
            json_response(200, directory_listing(&[kim()])),
            "did not say whether the group hides some of its members".to_owned(),
        ),
        // Nor is it said by an answer that keeps the name back too: there
        // `null` is not the `visibility` of a security group.
        (
            json_response(200, json!({"id": ID, "displayName": null, "visibility": null})),
            json_response(200, directory_listing(&[kim()])),
            format!("is not known: not everybody in \\\"{sales}\\\" is known: Microsoft Graph did not send this sign-in the group's name or whether it hides its members"),
        ),
        (
            json_response(200, json!({"id": ID, "displayName": null, "visibility": null})),
            json_response(200, directory_listing(&[])),
            "that it named no members does not show that it has none".to_owned(),
        ),
        // Who is hidden may be Sam.
        (
            named("HiddenMembership".into()),
            json_response(200, directory_listing(&[kim()])),
            format!("is not known: not everybody in \\\"{sales} {in_sales}\\\" is known: it hides who is in it"),
        ),
        (
            named(Value::Null),
            graph_error(403, "Authorization_RequestDenied"),
            "is not known: Microsoft Graph refused to say (Authorization_RequestDenied)".to_owned(),
        ),
        (
            graph_error(404, "Request_ResourceNotFound"),
            graph_error(404, "Request_ResourceNotFound"),
            format!("is not known: who is in \\\"{sales}\\\" is not known: group not found in the directory, or hidden from this account"),
        ),
    ];
    for (group, members, said) in cases {
        let harness = ready().await;
        harness.store_sign_in(Access::Write, &directory_scope(Access::Write));
        let held = [owners(), sam(&[READ]), given(12, &sales, 4, &[READ])];
        states(&harness, &file(), (true, &held), (true, &held)).await;
        nobody_else(&harness).await;
        let gone = said.contains("not found");
        harness.on(GRAPH, &directory_group(ID), group).await;
        if !gone {
            let target = directory_people(ID, "members");
            harness.on(GRAPH, &target, members).await;
        }
        let run = harness
            .run(&[&["access", "revoke", FILE, "--dry-run", "--json"], TO_SAM].concat())
            .await;
        let effects = run.expect(0).json()["results"]["plan"]["effects"].to_string();
        assert!(effects.contains(&said), "{said}\n{effects}");
        // Only the empty group that hides nobody lets the plan say that
        // nothing else is seen.
        assert_eq!(
            effects.contains("no other way in"),
            said.contains("no other way in"),
            "{said}\n{effects}"
        );
        assert_eq!(harness.written(TENANT).await, 0);
    }
}

/// Without the permission nothing is asked, and the plan names it.
#[tokio::test]
async fn who_keeps_access_names_the_permission_that_would_tell() {
    let sales = "c:0t.c|tenant|00000000-0000-4000-8000-000000000004";
    let harness = ready().await;
    let held = [owners(), sam(&[READ]), given(12, sales, 4, &[READ])];
    states(&harness, &file(), (true, &held), (true, &held)).await;
    nobody_else(&harness).await;
    let run = harness
        .run(&[&["access", "revoke", FILE, "--dry-run", "--json"], TO_SAM].concat())
        .await;
    let effects = run.expect(0).json()["results"]["plan"]["effects"].to_string();
    let said = format!(
        "is not known: SharePoint does not show who is in {sales}, and this sign-in does not hold \
         GroupMember.ReadBasic.All to ask Microsoft Graph"
    );
    assert!(effects.contains(&said), "{effects}");
    // Graph was not asked: the harness would have failed the run.
    assert!(harness.asked(GRAPH).await.is_empty());
}

/// "Everyone" in a group may count for a guest or not.
#[tokio::test]
async fn whether_a_guest_is_everyone_is_not_known() {
    const PAT: &str = "i:0#.f|membership|pat_fabrikam.example#ext#@contoso.example";
    let harness = ready().await;
    let held = [owners(), given(11, PAT, 1, &[READ])];
    states(&harness, &file(), (true, &held), (true, &held)).await;
    let boss = json!({"Id": 1, "Title": "Alex", "LoginName": "i:0#.f|membership|alex@contoso.example",
                      "PrincipalType": 1, "IsSiteAdmin": true});
    harness.on(TENANT, &admins_target(), all(&[boss])).await;
    let everyone =
        json!({"Id": 12, "Title": "Everyone", "LoginName": "c:0(.s|true", "PrincipalType": 4});
    let group = json!({"Id": 5, "Users": [everyone]});
    harness.on(TENANT, &members_target(5), all(&[group])).await;
    let args = [
        "access",
        "revoke",
        FILE,
        "--person",
        PAT,
        "--dry-run",
        "--json",
    ];
    let value = harness.run(&args).await.expect(0).json();
    let effects = value["results"]["plan"]["effects"].to_string();
    let said = "keeps access here is not known: access was given to everyone, which may";
    assert!(effects.contains(said), "{effects}");
}

/// With only an older claim there, a guest is told of that one, and not of
/// "everyone" as well.
#[tokio::test]
async fn an_older_claim_alone_gives_a_guest_one_reason() {
    const PAT: &str = "i:0#.f|membership|pat_fabrikam.example#ext#@contoso.example";
    let harness = ready().await;
    nobody_else(&harness).await;
    let held = [
        owners(),
        given(11, PAT, 1, &[READ]),
        given(12, "c:0!.s|windows", 4, &[READ]),
    ];
    states(&harness, &file(), (true, &held), (true, &held)).await;
    let args = [
        "access",
        "revoke",
        FILE,
        "--person",
        PAT,
        "--dry-run",
        "--json",
    ];
    let value = harness.run(&args).await.expect(0).json();
    let effects = value["results"]["plan"]["effects"].to_string();
    let said = "keeps access here is not known: access was given to an older claim for all users";
    assert!(effects.contains(said), "{effects}");
    assert!(
        !effects.contains("access was given to everyone"),
        "{effects}"
    );
}

/// Everything but letters, digits and `-._~`, as it is in an address.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// The people of the site with this login name, or with this email.
fn site_people(field: &str, value: &str) -> String {
    let filter = encoded(&format!("{field} eq '{value}'"));
    format!(
        "{API}/siteusers?$select={}&$filter={filter}",
        Member::SELECT
    )
}

/// What SharePoint's search for people answered for a member (Observed, as
/// an app): JSON in a text, `EntityType` `User`, no type in `EntityData`, and
/// no email for somebody without a licence.
fn person_found(login: &str, name: &str, email: &str) -> ResponseTemplate {
    let email = if email.is_empty() {
        Value::Null
    } else {
        email.into()
    };
    let entry = json!({"Key": login, "DisplayText": name, "IsResolved": true,
        "Description": login.rsplit('|').next().unwrap(), "EntityType": "User",
        "EntityData": {"IsAltSecIdPresent": false, "Title": null, "Email": email,
                       "ObjectId": "00000000-0000-4000-8000-000000000021",
                       "UserIdentityType": 0, "IsExternal": false},
        "MultipleMatches": [], "ProviderName": "Tenant", "ProviderDisplayName": "Tenant"});
    json_response(200, json!({"value": entry.to_string()}))
}

/// What it answered for an address that it knew nobody by (Observed, as an
/// app): the typed text comes back, once more among the matches.
fn nobody_found(text: &str) -> Value {
    let mut entry = json!({"Key": text, "DisplayText": "", "IsResolved": false,
        "Description": "We couldn't find an exact match.", "EntityType": "",
        "EntityData": {"AccountName": text, "Email": text, "IsBlocked": true,
                       "PrincipalType": "UNVALIDATED_EMAIL_ADDRESS",
                       "BlockingSharingPolicy": 200},
        "MultipleMatches": [], "ProviderName": "", "ProviderDisplayName": ""});
    entry["MultipleMatches"] = json!([entry.clone()]);
    entry
}

const SEARCH: &str = "/sites/finance/_api/SP.UI.ApplicationPages\
                      .ClientPeoplePickerWebServiceInterface.clientPeoplePickerResolveUser";

/// The search for people, asked with exactly this body. It is a read.
async fn search(harness: &Harness, text: &str, answer: ResponseTemplate) {
    let body = json!({"queryParams": {
        "AllowEmailAddresses": false,
        "AllowMultipleEntities": false,
        "AllUrlZones": false,
        "MaximumEntitySuggestions": 30,
        "PrincipalSource": 15,
        "PrincipalType": 15,
        "QueryString": text,
    }});
    harness.on_read_post(TENANT, SEARCH, &body, answer).await;
}

/// The requests that were not a `GET`, in order.
async fn posts(harness: &Harness) -> Vec<String> {
    let requests = harness.server(TENANT).received_requests().await.unwrap();
    requests
        .iter()
        .filter(|request| request.method != "GET")
        .map(sent)
        .collect()
}

const PAT_MAIL: &str = "pat.guest@fabrikam.example";
const PAT: &str = "i:0#.f|membership|pat.guest_fabrikam.example#ext#@contoso.example";

fn pat() -> Value {
    json!({"Id": 13, "Title": "Pat Guest", "LoginName": PAT, "Email": PAT_MAIL,
           "PrincipalType": 1, "IsSiteAdmin": false})
}

/// A guest whose login name has no form of a guest's is called a guest in the
/// plan when the search for people says so: here in an entry that repeats the
/// first one, as the search repeats entries.
#[tokio::test]
async fn a_guest_by_what_the_search_says_is_called_a_guest_in_the_plan() {
    let login = "i:0#.f|membership|live.com#pat.guest@fabrikam.example";
    let to_pat = &["--person", PAT_MAIL, "--role", "Read", "--dry-run"][..];
    let harness = Harness::signed_in(Access::Write).await;
    found(&harness, FILE, &file()).await;
    harness.on(TENANT, &roles_target(), site_roles("1")).await;
    let typed = site_people("LoginName", &format!("i:0#.f|membership|{PAT_MAIL}"));
    harness.on(TENANT, &typed, all(&[])).await;
    harness
        .on(TENANT, &site_people("Email", PAT_MAIL), all(&[]))
        .await;
    let mut twin = json!({"Key": login, "DisplayText": "Pat Guest", "IsResolved": true,
        "EntityType": "User", "EntityData": {"Email": PAT_MAIL, "PrincipalType": "GUEST_USER"},
        "MultipleMatches": []});
    let mut entry = twin.clone();
    entry["EntityData"]
        .as_object_mut()
        .unwrap()
        .remove("PrincipalType");
    twin["MultipleMatches"] = json!([]);
    entry["MultipleMatches"] = json!([twin]);
    let answer = json_response(200, json!({"value": entry.to_string()}));
    search(&harness, PAT_MAIL, answer).await;
    let known = json!({"Id": 13, "Title": "Pat Guest", "LoginName": login, "Email": PAT_MAIL,
                       "PrincipalType": 1, "IsSiteAdmin": false});
    harness
        .on(TENANT, &site_people("LoginName", login), all(&[known]))
        .await;
    states(&harness, &file(), (true, &[owners()]), (true, &[owners()])).await;
    let value = harness.run(&args("grant", to_pat)).await.expect(0).json();
    let effects = value["results"]["plan"]["effects"].to_string();
    assert!(
        effects.contains("This is a guest") && effects.contains("search for people says"),
        "{effects}"
    );
}

/// A guest is named by their own address, and gets the role by the number
/// that the site has for them.
#[tokio::test]
async fn a_guest_whom_the_site_knows_is_given_a_role_by_their_own_address() {
    let to_pat = &["--person", PAT_MAIL, "--role", "Read"][..];
    let login = site_people("LoginName", &format!("i:0#.f|membership|{PAT_MAIL}"));
    let (before, after) = ([owners()], [owners(), given(13, PAT, 1, &[READ])]);
    let grant = "/roleassignments/addroleassignment(principalid=13,roledefid=2)";
    // Known by their email, or only by the login name that the search gives.
    for by_mail in [true, false] {
        let harness = Harness::signed_in(Access::Write).await;
        found(&harness, FILE, &file()).await;
        harness.on(TENANT, &roles_target(), site_roles("1")).await;
        harness.on(TENANT, &login, all(&[])).await;
        let by_email = site_people("Email", PAT_MAIL);
        let known = if by_mail { vec![pat()] } else { vec![] };
        harness.on(TENANT, &by_email, all(&known)).await;
        // The search does not know a guest by their own address, as it was
        // seen; that it could know another guest is not ruled out.
        let answer = if by_mail {
            json_response(200, json!({"value": nobody_found(PAT_MAIL).to_string()}))
        } else {
            person_found(PAT, "Pat Guest", "")
        };
        search(&harness, PAT_MAIL, answer).await;
        let by_found = site_people("LoginName", PAT);
        harness.on(TENANT, &by_found, all(&[pat()])).await;
        states(&harness, &file(), (true, &before), (true, &after)).await;
        allow(&harness, grant, done()).await;
        let value = harness.run(&args("grant", to_pat)).await.expect(0).json();
        assert_eq!(value["results"]["check"], "verified");
        let plan = &value["results"]["plan"];
        let effects = plan["effects"].to_string();
        assert!(
            effects.contains("Gives \\\"Pat Guest\\\" (i:0#.f|"),
            "{effects}"
        );
        assert!(effects.contains("#ext#@contoso.example"), "{effects}");
        assert!(effects.contains("This is a guest"), "{effects}");
        let earlier = plan["preflight"].to_string();
        let way = if by_mail {
            "by their email address; SharePoint's search for people knew nobody by that address, \
             and the login name holds the address as a guest's does"
        } else {
            "found by SharePoint's search for people, which knew one by that address; the site \
             did not know the address"
        };
        assert!(earlier.contains(way), "{earlier}");
        // In order: the search for the plan, the search again when everything
        // is read again before the write, and the one write.
        let write = format!("{}{grant}", file());
        let sent = posts(&harness).await;
        assert_eq!(sent, [SEARCH, SEARCH, write.as_str()]);
        assert_eq!(sent.iter().filter(|target| **target == SEARCH).count(), 2);
        assert_eq!(sent.iter().filter(|target| **target == write).count(), 1);
        // The site is asked for the login name that the search gave only when
        // it did not know the address.
        let asked = harness.asked(TENANT).await;
        let times = asked.iter().filter(|target| **target == by_found).count();
        assert_eq!(times, if by_mail { 0 } else { 2 });
    }
}

/// Nobody is added to the site for a role, and nobody is guessed. No write is
/// mounted: sending one would fail the test.
#[tokio::test]
async fn a_role_is_not_given_to_somebody_who_was_not_plainly_found() {
    let login = site_people("LoginName", &format!("i:0#.f|membership|{PAT_MAIL}"));
    let several = json!({"Key": "", "IsResolved": false, "MultipleMatches": [
        {"Key": PAT, "DisplayText": "Pat Guest", "IsResolved": true},
        {"Key": "i:0#.f|membership|pat@contoso.example", "DisplayText": "Pat G.",
         "IsResolved": true}]});
    let text = |entry: Value| json_response(200, json!({"value": entry.to_string()}));
    for (who, answer, says, sent) in [
        // A login name that the site does not know is not looked up further.
        (
            PAT,
            None,
            vec![
                "the site does not know i:0#.f|membership|pat.guest_",
                "the login name is as typed",
            ],
            vec![],
        ),
        (
            PAT_MAIL,
            Some(text(several)),
            vec!["\"Pat G.\" (i:0#.f|membership|pat@contoso.example)"],
            vec![SEARCH],
        ),
        (
            PAT_MAIL,
            Some(text(nobody_found(PAT_MAIL))),
            vec!["search for people knows nobody by it"],
            vec![SEARCH],
        ),
        // A group, as the search called the address of a mail-enabled
        // security group (Observed, as a person, on one tenant).
        (
            PAT_MAIL,
            Some(text(
                json!({"Key": "c:0t.c|tenant|00000000-0000-4000-8000-000000000004",
                "DisplayText": "All Staff", "IsResolved": true, "EntityType": "FormsRole",
                "EntityData": {"Email": PAT_MAIL}, "MultipleMatches": []}),
            )),
            vec![
                "is not a user but a security group. Give that login name if you mean it",
                "\"All Staff\" (c:0t.c|tenant|00000000-0000-4000-8000-000000000004)",
            ],
            vec![SEARCH],
        ),
        // An answer in a form that is not known is not "nobody".
        (
            PAT_MAIL,
            Some(json_response(200, json!({"value": 5}))),
            vec!["a form that this tool does not know"],
            vec![SEARCH],
        ),
        // SharePoint refuses the question. As before anybody was looked up,
        // the site has to know whoever signs in with the address, and it
        // does not.
        (
            PAT_MAIL,
            Some(sharepoint_error(
                403,
                "-2147024891, System.UnauthorizedAccessException",
            )),
            vec![
                "the site does not know i:0#.f|membership|pat.guest@fabrikam.example yet",
                "could not be asked (HTTP 403)",
            ],
            vec![SEARCH],
        ),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        found(&harness, FILE, &file()).await;
        let one = [owners()];
        states(&harness, &file(), (true, &one), (true, &one)).await;
        harness.on(TENANT, &roles_target(), site_roles("1")).await;
        harness.on(TENANT, &login, all(&[])).await;
        let known = site_people("LoginName", PAT);
        harness.on(TENANT, &known, all(&[])).await;
        let by_email = site_people("Email", PAT_MAIL);
        harness.on(TENANT, &by_email, all(&[])).await;
        if let Some(answer) = answer {
            search(&harness, PAT_MAIL, answer).await;
        }
        let rest = ["--person", who, "--role", "Read"];
        let error = harness.run(&args("grant", &rest)).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        for part in &says {
            assert!(message.contains(part), "{part}: {message}");
        }
        // "Nobody" and "no person" each have a code that a script can read.
        let code = if says.contains(&"search for people knows nobody by it") {
            "PersonNotFound"
        } else if says[0].contains("is not a user but") {
            "NotAPerson"
        } else {
            "CommandFailed"
        };
        assert_eq!(error["error"]["code"], code, "{message}");
        assert_eq!(error["error"]["status"], 0, "{message}");
        assert_eq!(posts(&harness).await, sent);
    }
    // The search says "user", and the site says that the login name is a group's.
    let harness = Harness::signed_in(Access::Write).await;
    found(&harness, FILE, &file()).await;
    let one = [owners()];
    states(&harness, &file(), (true, &one), (true, &one)).await;
    harness.on(TENANT, &roles_target(), site_roles("1")).await;
    harness.on(TENANT, &login, all(&[])).await;
    let by_email = site_people("Email", PAT_MAIL);
    harness.on(TENANT, &by_email, all(&[])).await;
    search(&harness, PAT_MAIL, person_found(PAT, "Pat Guest", PAT_MAIL)).await;
    let mut group = pat();
    group["PrincipalType"] = 4.into();
    let known = site_people("LoginName", PAT);
    harness.on(TENANT, &known, all(&[group])).await;
    let rest = ["--person", PAT_MAIL, "--role", "Read"];
    let error = harness.run(&args("grant", &rest)).await.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("is not a user but a security group"),
        "{message}"
    );
    assert_eq!(error["error"]["code"], "NotAPerson");
    assert_eq!(posts(&harness).await, [SEARCH]);
}

/// What SharePoint gives is never put into a command line that somebody may
/// paste: a login name can hold a quote, and one could be made to hold more.
#[tokio::test]
async fn a_login_name_from_sharepoint_is_not_put_into_a_command() {
    let typed = "o'neil@contoso.example";
    for found_login in [
        "i:0#.f|membership|o'neil@contoso.example",
        "i:0#.f|membership|o'neil@contoso.example'; echo $(id) #",
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        found(&harness, FILE, &file()).await;
        let one = [owners()];
        states(&harness, &file(), (true, &one), (true, &one)).await;
        harness.on(TENANT, &roles_target(), site_roles("1")).await;
        // A quote is written twice inside the text of a filter.
        let doubled = |text: &str| text.replace('\'', "''");
        let derived = doubled("i:0#.f|membership|o'neil@contoso.example");
        let by_login = site_people("LoginName", &derived);
        harness.on(TENANT, &by_login, all(&[])).await;
        let by_email = site_people("Email", &doubled(typed));
        harness.on(TENANT, &by_email, all(&[])).await;
        let by_found = site_people("LoginName", &doubled(found_login));
        harness.on(TENANT, &by_found, all(&[])).await;
        // Not who signs in with it, so that the search is what names them.
        let other = found_login != "i:0#.f|membership|o'neil@contoso.example";
        if !other {
            // The site was asked for this login name already.
            search(&harness, typed, sharepoint_error(403, "-1, X")).await;
        } else {
            search(&harness, typed, person_found(found_login, "O'Neil", typed)).await;
        }
        let rest = ["--person", typed, "--role", "Read"];
        let error = harness.run(&args("grant", &rest)).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("\n  spo group member add SITE GROUP LOGIN\n"),
            "{message}"
        );
        assert!(
            message.contains(&format!("\nLOGIN is {found_login}\n")),
            "{message}"
        );
        // No line that begins like a command holds anything but placeholders.
        for line in message
            .lines()
            .filter(|line| line.trim_start().starts_with("spo "))
        {
            assert_eq!(line, "  spo group member add SITE GROUP LOGIN");
        }
        assert_eq!(message.matches("spo group member add").count(), 1);
    }
}

/// The number that the site gives for the person is what is sent, and the
/// login name is what the plan shows. What is given on the target is read
/// with the login name of each member: if that number is somebody else's
/// there, nothing is sent, and if it is after the write, the write is not
/// verified.
#[tokio::test]
async fn a_role_goes_only_to_the_one_whose_number_and_login_name_agree() {
    let other = "i:0#.f|membership|pat.other@contoso.example";
    let grant = "/roleassignments/addroleassignment(principalid=13,roledefid=2)";
    let to_pat = &["--person", PAT, "--role", "Read"][..];
    let mut unnamed = given(13, PAT, 1, &[LIMITED]);
    unnamed["Member"]
        .as_object_mut()
        .unwrap()
        .remove("LoginName");
    // Before: the same number under another login name, or under none.
    for (there, says) in [
        (
            given(13, other, 1, &[LIMITED]),
            "the one with the number 13 there has the login name \
             i:0#.f|membership|pat.other@contoso.example, and not i:0#.f|membership|pat.guest_",
        ),
        // Without a login name, what is given there is not read at all.
        (
            unnamed.clone(),
            "SharePoint did not say clearly who was given what",
        ),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        found(&harness, FILE, &file()).await;
        harness.on(TENANT, &roles_target(), site_roles("1")).await;
        let known = site_people("LoginName", PAT);
        harness.on(TENANT, &known, all(&[pat()])).await;
        let before = [owners(), there];
        states(&harness, &file(), (true, &before), (true, &before)).await;
        let error = harness.run(&args("grant", to_pat)).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("nothing was sent"), "{message}");
        assert!(message.contains(says), "{says}: {message}");
        assert!(posts(&harness).await.is_empty());
    }
    // The other way round, and the kind: the planned login name under
    // another number, or the same two as a group. Each of these is refused
    // when the plan is made, and when all is read again before the write,
    // where only Limited Access shows it: that is no part of an approval.
    for (there, says) in [
        (
            given(13, other, 1, &[LIMITED]),
            "the one with the number 13 there has the login name",
        ),
        (
            given(14, PAT, 1, &[LIMITED]),
            "there has the number 14, and not 13",
        ),
        (
            given(13, PAT, 4, &[LIMITED]),
            "is said to be of the kind \"security group\" there, and of the kind \"user\" \
             where they were looked up",
        ),
    ] {
        for at_planning in [true, false] {
            let harness = Harness::signed_in(Access::Write).await;
            found(&harness, FILE, &file()).await;
            harness.on(TENANT, &roles_target(), site_roles("1")).await;
            let known = site_people("LoginName", PAT);
            harness.on(TENANT, &known, all(&[pat()])).await;
            harness.on(TENANT, &standing(&file()), own(true)).await;
            let target = assignments(&file());
            if !at_planning {
                harness.first(TENANT, &target, 1, all(&[owners()])).await;
            }
            let now = [owners(), there.clone()];
            harness.on(TENANT, &target, all(&now)).await;
            let error = harness.run(&args("grant", to_pat)).await.expect(1).json();
            let message = error["error"]["message"].as_str().unwrap();
            assert!(message.contains("nothing was sent"), "{message}");
            assert!(message.contains(says), "{says}: {message}");
            assert!(message.contains("it is not plain whom"), "{message}");
            assert_eq!(
                message.contains("Run the command again"),
                !at_planning,
                "{message}"
            );
            assert!(posts(&harness).await.is_empty());
        }
    }
    // After: the role is with that number, and the login name has to be the
    // planned one too. In other letters it is the same.
    let mut renamed = given(13, PAT, 1, &[READ]);
    renamed["Member"]["LoginName"] = PAT.to_uppercase().into();
    for (after, exit, check, why) in [
        (given(13, PAT, 1, &[READ]), 0, "verified", ""),
        (renamed, 0, "verified", ""),
        (
            given(13, other, 1, &[READ]),
            4,
            "different",
            "the one with the number 13 there has the login name",
        ),
        (
            given(13, PAT, 4, &[READ]),
            4,
            "different",
            "is said to be of the kind",
        ),
        (
            {
                let mut one = unnamed.clone();
                one["RoleDefinitionBindings"] =
                    given(13, PAT, 1, &[READ])["RoleDefinitionBindings"].clone();
                one
            },
            4,
            "unverified",
            "SharePoint did not say clearly who was given what",
        ),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        found(&harness, FILE, &file()).await;
        harness.on(TENANT, &roles_target(), site_roles("1")).await;
        let known = site_people("LoginName", PAT);
        harness.on(TENANT, &known, all(&[pat()])).await;
        let (before, after) = ([owners()], [owners(), after]);
        states(&harness, &file(), (true, &before), (true, &after)).await;
        allow(&harness, grant, done()).await;
        let run = harness.run(&args("grant", to_pat)).await;
        let text = run.expect(exit).json().to_string();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["results"]["check"], check, "{text}");
        assert!(text.contains(why), "{why}: {text}");
        // Sent once, whatever was read afterwards.
        assert_eq!(posts(&harness).await, [format!("{}{grant}", file())]);
    }
}

/// A principal whose kind SharePoint did not say is not called a group, and
/// not a person: the plan says that it was not said.
#[tokio::test]
async fn a_kind_that_was_not_said_is_not_called_a_group() {
    let grant = "/roleassignments/addroleassignment(principalid=13,roledefid=2)";
    let mut unsaid = pat();
    unsaid.as_object_mut().unwrap().remove("PrincipalType");
    let mut group = pat();
    group["PrincipalType"] = 4.into();
    for (on_site, kind, says, not) in [
        (pat(), Some(1), "This is a guest", "a group"),
        (
            unsaid,
            None,
            "SharePoint did not say whether this is a person or a group. If it is a group, \
             everybody in it gains",
            "This is a group",
        ),
        (
            group,
            Some(4),
            "This is a group: everybody in it gains",
            "did not say",
        ),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        found(&harness, FILE, &file()).await;
        harness.on(TENANT, &roles_target(), site_roles("1")).await;
        let known = site_people("LoginName", PAT);
        harness.on(TENANT, &known, all(&[on_site])).await;
        // What is given is read with a kind, or not at all.
        let there = given(13, PAT, kind.unwrap_or(1), &[READ]);
        let (before, after) = ([owners()], [owners(), there]);
        states(&harness, &file(), (true, &before), (true, &after)).await;
        allow(&harness, grant, done()).await;
        let rest = ["--person", PAT, "--role", "Read"];
        let value = harness.run(&args("grant", &rest)).await.expect(0).json();
        let effects = value["results"]["plan"]["effects"].to_string();
        assert!(effects.contains(says), "{says}: {effects}");
        assert!(!effects.contains(not), "{not}: {effects}");
    }
}

/// Where the site does not say what somebody is and the search for people
/// called them a user, that is what the plan is for: it does not say "not
/// said", and what is given afterwards to that login name as a group is not
/// what was planned.
#[tokio::test]
async fn what_the_search_called_a_user_counts_where_the_site_says_nothing() {
    let to_pat = &["--person", PAT_MAIL, "--role", "Read"][..];
    let grant = "/roleassignments/addroleassignment(principalid=13,roledefid=2)";
    let mut unsaid = pat();
    unsaid.as_object_mut().unwrap().remove("PrincipalType");
    for (kind, exit, check) in [(1, 0, "verified"), (4, 4, "different")] {
        let harness = Harness::signed_in(Access::Write).await;
        found(&harness, FILE, &file()).await;
        harness.on(TENANT, &roles_target(), site_roles("1")).await;
        let login = site_people("LoginName", &format!("i:0#.f|membership|{PAT_MAIL}"));
        harness.on(TENANT, &login, all(&[])).await;
        let by_email = site_people("Email", PAT_MAIL);
        harness.on(TENANT, &by_email, all(&[])).await;
        search(&harness, PAT_MAIL, person_found(PAT, "Pat Guest", "")).await;
        let by_found = site_people("LoginName", PAT);
        harness.on(TENANT, &by_found, all(&[unsaid.clone()])).await;
        let (before, after) = ([owners()], [owners(), given(13, PAT, kind, &[READ])]);
        states(&harness, &file(), (true, &before), (true, &after)).await;
        allow(&harness, grant, done()).await;
        let text = harness
            .run(&args("grant", to_pat))
            .await
            .expect(exit)
            .json()
            .to_string();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["results"]["check"], check, "{text}");
        let effects = value["results"]["plan"]["effects"].to_string();
        assert!(!effects.contains("did not say whether"), "{effects}");
        assert!(!effects.contains("This is a group"), "{effects}");
        assert_eq!(
            text.contains("is said to be of the kind"),
            kind == 4,
            "{text}"
        );
    }
    // The same when it is given to a group there already: nothing is sent.
    let harness = Harness::signed_in(Access::Write).await;
    found(&harness, FILE, &file()).await;
    harness.on(TENANT, &roles_target(), site_roles("1")).await;
    let login = site_people("LoginName", &format!("i:0#.f|membership|{PAT_MAIL}"));
    harness.on(TENANT, &login, all(&[])).await;
    let by_email = site_people("Email", PAT_MAIL);
    harness.on(TENANT, &by_email, all(&[])).await;
    search(&harness, PAT_MAIL, person_found(PAT, "Pat Guest", "")).await;
    let by_found = site_people("LoginName", PAT);
    harness.on(TENANT, &by_found, all(&[unsaid])).await;
    let there = [owners(), given(13, PAT, 4, &[LIMITED])];
    states(&harness, &file(), (true, &there), (true, &there)).await;
    let error = harness.run(&args("grant", to_pat)).await.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("is said to be of the kind"), "{message}");
    assert_eq!(posts(&harness).await, [SEARCH]);
}
