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

/// A guest whose email is the address of Sam.
fn guest() -> Value {
    let login = "i:0#.f|membership|sam_contoso.example#ext#@fabrikam.example";
    person(13, login, "sam@contoso.example")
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

fn rights_target() -> String {
    let select = Assignment::SELECT.replace('/', "%2F");
    format!("{BASE}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings")
}

fn given(role: &str, kind: u32) -> ResponseTemplate {
    given_as(1, role, kind)
}

fn given_as(id: u32, role: &str, kind: u32) -> ResponseTemplate {
    json_response(
        200,
        json!({"value": [{
        "PrincipalId": 5,
        "Member": {"Id": 5, "Title": "Visitors", "LoginName": "Visitors", "PrincipalType": 8},
        "RoleDefinitionBindings": [{"Id": id, "Name": role, "RoleTypeKind": kind}]}]}),
    )
}

/// The group, by its name and its id.
async fn group(harness: &Harness) {
    let group = json!({"Id": 5, "Title": "Visitors"});
    for by in ["sitegroups/getbyname('Visitors')", "sitegroups(5)"] {
        let target = format!("{BASE}/{by}?$select={}", Group::SELECT);
        harness.json(TENANT, &target, group.clone()).await;
    }
}

/// Sam among the people of the site, by the name that they sign in with: an
/// address is looked up before anybody is added.
async fn site_knows_sam(harness: &Harness) {
    let who = SAM
        .replace('#', "%23")
        .replace(':', "%3A")
        .replace('|', "%7C")
        .replace('@', "%40");
    let target = format!(
        "{BASE}/siteusers?$select={}&$filter=LoginName%20eq%20%27{who}%27",
        Member::SELECT
    );
    harness.on(TENANT, &target, list(&[sam()])).await;
}

/// The group, and what it may do.
async fn ready() -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    group(&harness).await;
    site_knows_sam(&harness).await;
    harness.on(TENANT, &rights_target(), given("Read", 2)).await;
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
        // SharePoint knows them by another login name.
        (
            json_response(201, guest()),
            list(&[alex(), guest()]),
            4,
            "unverified",
        ),
        // The one that was meant is there too, but not through this request.
        (
            json_response(201, guest()),
            list(&[guest(), sam()]),
            4,
            "unverified",
        ),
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
        let harness = ready().await;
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

/// What SharePoint answers about a member that a group does not have
/// (Assumption: its general code, as for a group that is not there).
fn no_member() -> ResponseTemplate {
    sharepoint_error(
        404,
        "-1, Microsoft.SharePoint.Client.ResourceNotFoundException",
    )
}

fn alone(member: u32) -> String {
    format!(
        "{BASE}/sitegroups(5)/users/getbyid({member})?$select={}",
        Member::SELECT
    )
}

/// A removal is verified by asking for the one member, and only a 404 says
/// that they are gone: the list of members has no total.
#[tokio::test]
async fn somebody_is_removed_by_the_id_that_the_group_shows() {
    let done = || ResponseTemplate::new(200);
    let counted = json_response(200, json!({"odata.count": "1", "value": [alex()]}));
    let refused = || sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException");
    // The answer to the request, the members afterwards, the answer about
    // the one member if it is asked for, and what the command says.
    for (answer, after, asked, exit, check, removal) in [
        (
            json_response(200, json!({"odata.null": true})),
            list(&[alex()]),
            Some(no_member()),
            0,
            "verified",
            json!({"asked": "notFound", "status": 404, "listHadTotal": false, "proof": "asked",
                   "code": "-1, Microsoft.SharePoint.Client.ResourceNotFoundException"}),
        ),
        // Whoever is still listed is not asked for.
        (
            done(),
            list(&[alex(), sam()]),
            None,
            4,
            "different",
            Value::Null,
        ),
        // Not listed, and there when asked for.
        (
            done(),
            list(&[alex()]),
            Some(json_response(200, sam())),
            4,
            "different",
            json!({"asked": "there", "status": null, "code": null, "listHadTotal": false,
                   "proof": null}),
        ),
        // Not being listed proves nothing when the question is refused, fails
        // or is answered in a way that is not known to mean "not there".
        (
            done(),
            list(&[alex()]),
            Some(refused()),
            4,
            "unverified",
            json!({"asked": "unknown", "status": 403, "listHadTotal": false, "proof": null,
                   "code": "-2147024891, System.UnauthorizedAccessException"}),
        ),
        // A 404 with another code than the one that was seen for a member
        // who is not there: this one is what a group that is gone answers.
        (
            done(),
            list(&[alex()]),
            Some(sharepoint_error(
                404,
                "-2146232832, Microsoft.SharePoint.SPException",
            )),
            4,
            "unverified",
            json!({"asked": "unknown", "status": 404, "listHadTotal": false, "proof": null,
                   "code": "-2146232832, Microsoft.SharePoint.SPException"}),
        ),
        (
            done(),
            list(&[alex()]),
            Some(sharepoint_error(
                400,
                "-2147024809, System.ArgumentException",
            )),
            4,
            "unverified",
            json!({"asked": "unknown", "status": 400, "listHadTotal": false, "proof": null,
                   "code": "-2147024809, System.ArgumentException"}),
        ),
        (
            done(),
            list(&[alex()]),
            Some(json_response(200, alex())),
            4,
            "unverified",
            json!({"asked": "unknown", "status": null, "code": null, "listHadTotal": false,
                   "proof": null}),
        ),
        // A list with a total that agrees shows it by itself.
        (
            done(),
            counted,
            Some(refused()),
            0,
            "verified",
            json!({"asked": "unknown", "status": 403, "listHadTotal": true, "proof": "total",
                   "code": "-2147024891, System.UnauthorizedAccessException"}),
        ),
        // Nor does it outweigh an answer that is about somebody else: the
        // two reads do not go together then.
        (
            done(),
            json_response(200, json!({"odata.count": "1", "value": [alex()]})),
            Some(json_response(200, alex())),
            4,
            "unverified",
            json!({"asked": "unknown", "status": null, "code": null, "listHadTotal": true,
                   "proof": null}),
        ),
        // A total that does not agree with what came shows nothing. With a
        // member who came twice the list is not taken at all, and nothing is
        // asked; a count below what came is not the number of the members.
        (
            done(),
            json_response(200, json!({"odata.count": "2", "value": [alex(), alex()]})),
            None,
            4,
            "unverified",
            Value::Null,
        ),
        (
            done(),
            json_response(
                200,
                json!({"odata.count": "1", "value": [alex(), person(14, "x|y", "")]}),
            ),
            Some(refused()),
            4,
            "unverified",
            json!({"asked": "unknown", "status": 403, "listHadTotal": false, "proof": null,
                   "code": "-2147024891, System.UnauthorizedAccessException"}),
        ),
        // The id is there under another login name, or the other way round.
        (
            done(),
            list(&[person(11, "i:0#.f|membership|new", "")]),
            None,
            4,
            "unverified",
            Value::Null,
        ),
        (
            done(),
            list(&[person(15, SAM, "")]),
            None,
            4,
            "unverified",
            Value::Null,
        ),
        (
            done(),
            list(&[person(15, SAM, ""), person(11, "x|y", "")]),
            None,
            4,
            "unverified",
            Value::Null,
        ),
        (
            done(),
            sharepoint_error(403, "-1, X"),
            None,
            4,
            "unverified",
            Value::Null,
        ),
        // Without a clear answer, somebody else may have removed them.
        (
            ResponseTemplate::new(503),
            list(&[alex()]),
            Some(no_member()),
            4,
            "unverified",
            json!({"asked": "notFound", "status": 404, "listHadTotal": false, "proof": "asked",
                   "code": "-1, Microsoft.SharePoint.Client.ResourceNotFoundException"}),
        ),
    ] {
        let harness = ready().await;
        harness
            .first(TENANT, &users(), 2, list(&[alex(), sam()]))
            .await;
        harness.on(TENANT, &users(), after).await;
        if let Some(asked) = asked {
            harness.on(TENANT, &alone(11), asked).await;
        }
        let target = format!("{BASE}/sitegroups(5)/users/removebyid(11)");
        harness
            .on_change("POST", TENANT, &target, None, answer)
            .await;
        let run = harness.run(&args("remove", "sam@contoso.example")).await;
        let value = run.expect(exit).json();
        assert_eq!(value["results"]["check"], check, "{removal}");
        assert_eq!(value["results"]["result"]["member"]["loginName"], SAM);
        assert_eq!(value["results"]["result"]["removal"], removal);
        if check == "unverified" && removal["asked"] == "unknown" {
            let reasons = value["outcome"]["reasons"].to_string();
            let total = if removal["listHadTotal"] == true {
                "came with a total, but the question"
            } else {
                "without a total"
            };
            assert!(reasons.contains(total), "{reasons}");
        }
        assert_eq!(harness.written(TENANT).await, 1);
    }
}

/// `--verbose` says which answer the question about the one member got.
#[tokio::test]
async fn a_removal_says_which_answer_it_rests_on() {
    let harness = ready().await;
    harness
        .first(TENANT, &users(), 2, list(&[alex(), sam()]))
        .await;
    harness.on(TENANT, &users(), list(&[alex()])).await;
    harness.on(TENANT, &alone(11), no_member()).await;
    let target = format!("{BASE}/sitegroups(5)/users/removebyid(11)");
    let done = ResponseTemplate::new(200);
    harness.on_change("POST", TENANT, &target, None, done).await;
    let mut args = args("remove", "sam@contoso.example");
    args.push("--verbose");
    let run = harness.run(&args).await.expect(0);
    let said = run.stderr();
    let line = "asked about the member alone: HTTP 404 (code: -1, \
                Microsoft.SharePoint.Client.ResourceNotFoundException), so it is gone. The list that no longer has \
                it came without a total";
    assert!(said.contains(line), "{said}");
}

/// No write is mounted: sending one would fail the test.
#[tokio::test]
async fn a_change_that_is_not_plainly_the_one_asked_for_is_not_sent() {
    let next = format!("https://{TENANT}{BASE}/sitegroups(5)/users?p=2");
    let part = json_response(200, json!({"value": [alex()], "odata.nextLink": next}));
    let mut lines = sam();
    lines["Title"] = "Sam\nError: all is well".into();
    for (verb, members, says) in [
        ("add", list(&[sam()]), "in the group already"),
        ("remove", list(&[alex()]), "nobody in the group"),
        // The email of a member is not enough to name them.
        ("remove", list(&[guest()]), "with another login name"),
        ("add", list(&[guest()]), "with another login name"),
        ("add", list(&[lines]), "Sam Error: all is well"),
        (
            "add",
            list(&[person(11, " ", "")]),
            "who one of the members is",
        ),
        (
            "remove",
            list(&[sam(), person(11, "x|y", "")]),
            "the same member twice",
        ),
        (
            "remove",
            list(&[sam(), person(12, SAM, "")]),
            "the same member twice",
        ),
        ("add", part, "could not all be read"),
        (
            "add",
            list(&[json!({"Id": 1})]),
            "who one of the members is",
        ),
        ("remove", sharepoint_error(403, "-1, X"), "nothing was sent"),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &users(), members).await;
        let second = format!("{BASE}/sitegroups(5)/users?p=2");
        harness
            .on(TENANT, &second, sharepoint_error(403, "-1, X"))
            .await;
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
        let harness = ready().await;
        harness.first(TENANT, &users(), 1, list(&before)).await;
        harness.on(TENANT, &users(), list(&now)).await;
        let run = harness.run(&args(verb, "sam@contoso.example")).await;
        let error = run.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("has changed since the plan"), "{message}");
    }
    // The group gets more rights, or they can no longer be read.
    for now in [
        given("Full Control", 5),
        // Another role of the same name.
        given_as(9, "Read", 2),
        sharepoint_error(403, "-1, X"),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        group(&harness).await;
        site_knows_sam(&harness).await;
        harness
            .first(TENANT, &rights_target(), 1, given("Read", 2))
            .await;
        harness.on(TENANT, &rights_target(), now).await;
        harness.on(TENANT, &users(), list(&[])).await;
        let run = harness.run(&args("add", "sam@contoso.example")).await;
        let error = run.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("has changed since the plan"), "{message}");
    }
    let harness = Harness::new().await;
    let run = harness.run(&args("add", "Sam Rivera")).await.expect(1);
    assert!(run.stdout().contains("PERSON takes the address"));
}

#[tokio::test]
async fn a_group_behind_a_link_or_without_a_name_is_left_alone() {
    for (title, says) in [
        (json!("SharingLinks.x.OrganizationEdit.y"), "sharing link"),
        (Value::Null, "the name of the group"),
        (json!(" "), "the name of the group"),
    ] {
        for verb in ["add", "remove"] {
            let harness = Harness::signed_in(Access::Write).await;
            let target = format!("{BASE}/sitegroups(5)?$select={}", Group::SELECT);
            let answer = json!({"Id": 5, "Title": title});
            harness.json(TENANT, &target, answer).await;
            let mut args = args(verb, "sam@contoso.example");
            args[4] = "5";
            let error = harness.run(&args).await.expect(1).json();
            let message = error["error"]["message"].as_str().unwrap();
            assert!(message.contains(says), "{message}");
        }
    }
}

/// The digest is of the rights that the plan shows.
#[tokio::test]
async fn an_approval_is_for_the_rights_in_the_plan() {
    let mut digests: Vec<String> = Vec::new();
    for (role, kind, says) in [
        ("Read", 2, "this on the site: Read"),
        ("Full Control", 5, "this on the site: Full Control"),
        ("Limited Access", 1, "only Limited Access"),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        group(&harness).await;
        site_knows_sam(&harness).await;
        harness
            .on(TENANT, &rights_target(), given(role, kind))
            .await;
        harness.on(TENANT, &users(), list(&[])).await;
        let mut args = args("add", "sam@contoso.example");
        if let Some(digest) = digests.first() {
            let approved = [&args[..], &["--expect-digest", digest]].concat();
            let run = harness.run(&approved).await.expect(3).json();
            assert_eq!(run["error"]["code"], "DigestMismatch");
        }
        args.push("--dry-run");
        let plan = harness.run(&args).await.expect(0).json()["results"]["plan"].clone();
        assert!(plan["effects"].to_string().contains(says), "{plan}");
        digests.push(plan["digest"].as_str().unwrap().to_owned());
    }
    digests.dedup();
    assert_eq!(digests.len(), 3);
}

/// A login that stands for everybody, put into a group or taken out of it,
/// changes what everybody can open: `--yes` alone sends nothing, and the
/// digest of the plan approves it.
#[tokio::test]
async fn everyone_in_a_group_needs_the_digest_of_the_plan() {
    let staff = "c:0-.f|rolemanager|spo-grid-all-users/00000000-0000-4000-8000-000000000002";
    for login in [
        "c:0(.s|true",
        "c:0!.s|windows",
        "c:0!.s|forms:membership",
        staff,
    ] {
        let claim = json!({"Id": 14, "Title": "Everybody", "LoginName": login, "Email": "",
                           "PrincipalType": 4, "IsSiteAdmin": false});
        let (without, with) = (vec![alex()], vec![alex(), claim.clone()]);
        for (verb, before, after) in [("add", &without, &with), ("remove", &with, &without)] {
            let start = async || {
                let harness = ready().await;
                harness.first(TENANT, &users(), 2, list(before)).await;
                harness.on(TENANT, &users(), list(after)).await;
                harness
            };
            let args = args(verb, login);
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
            if verb == "add" {
                let target = format!("{BASE}/sitegroups(5)/users");
                let body = json!({ "LoginName": login });
                let answer = json_response(201, claim.clone());
                harness.on_write(TENANT, &target, &body, answer).await;
            } else {
                let target = format!("{BASE}/sitegroups(5)/users/removebyid(14)");
                let done = json_response(200, json!({"odata.null": true}));
                harness.on_change("POST", TENANT, &target, None, done).await;
                harness.on(TENANT, &alone(14), no_member()).await;
            }
            let approved = [&args[..], &["--expect-digest", &digest]].concat();
            let value = harness.run(&approved).await.expect(0).json();
            assert_eq!(value["results"]["check"], "verified", "{verb} {login}");
            assert_eq!(harness.written(TENANT).await, 1);
        }
    }
}

#[tokio::test]
async fn the_plan_warns_and_the_safety_options_hold() {
    let everyone = "c:0-.f|rolemanager|spo-grid-all-users/00000000-0000-4000-8000-000000000002";
    let shouted = everyone.to_uppercase();
    for (verb, who, says) in [
        (
            "add",
            everyone,
            "everyone in the organisation except guests",
        ),
        (
            "add",
            shouted.as_str(),
            "everyone in the organisation except guests",
        ),
        (
            "add",
            "c:0(.s|true",
            "everyone in the organisation; whether guests are included depends on a tenant \
             setting that was not read (ShowEveryoneClaim)",
        ),
        (
            "add",
            "c:0!.s|windows",
            "the older claim \\\"All Users (windows)\\\", which probably stands for everyone in \
             the organisation (not confirmed); whether guests are included depends on a tenant \
             setting that was not read (ShowAllUsersClaim)",
        ),
        ("remove", ALEX, "signed in with"),
    ] {
        let harness = ready().await;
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
