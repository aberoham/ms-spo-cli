//! Whom an address stands for, when somebody is added to a group: looked up
//! among the people of the site and then with SharePoint's search for people,
//! whole, against mock hosts. Nothing is guessed, and only the one approved
//! request changes anything.

mod support;

use ms_spo_cli::model::access::Assignment;
use ms_spo_cli::model::group::{Group, Member};
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const BASE: &str = "/sites/finance/_api/web";
/// Sam signs in with one address and gets mail at another.
const SAM: &str = "i:0#.f|membership|sam@contoso.example";
const SAM_MAIL: &str = "sam.rivera@contoso.example";
/// A guest, by their own address and as SharePoint knows them.
const PAT_MAIL: &str = "pat.guest@fabrikam.example";
const PAT: &str = "i:0#.f|membership|pat.guest_fabrikam.example#ext#@contoso.example";
const SEARCH: &str = "/sites/finance/_api/\
    SP.UI.ApplicationPages.ClientPeoplePickerWebServiceInterface.clientPeoplePickerResolveUser";

fn person(id: u32, title: &str, login: &str, email: &str) -> Value {
    json!({"Id": id, "Title": title, "LoginName": login, "Email": email, "PrincipalType": 1,
           "IsSiteAdmin": false})
}

fn sam() -> Value {
    person(11, "Sam Rivera", SAM, SAM_MAIL)
}

fn pat() -> Value {
    person(13, "Pat Guest", PAT, PAT_MAIL)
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
        "{BASE}/siteusers?$select={}&$filter={filter}",
        Member::SELECT
    )
}

fn by_login(address: &str) -> String {
    site_people("LoginName", &format!("i:0#.f|membership|{address}"))
}

fn by_email(address: &str) -> String {
    site_people("Email", address)
}

fn list(members: &[Value]) -> ResponseTemplate {
    json_response(200, json!({ "value": members }))
}

/// The one body that the search for people is asked with. It is a read: the
/// harness lets a `POST` through only where a test mounts it, with its body.
fn question(text: &str) -> Value {
    json!({"queryParams": {
        "AllowEmailAddresses": false,
        "AllowMultipleEntities": false,
        "AllUrlZones": false,
        "MaximumEntitySuggestions": 30,
        "PrincipalSource": 15,
        "PrincipalType": 15,
        "QueryString": text,
    }})
}

/// One entry of the search, as SharePoint sends it: JSON inside a text.
fn entry(login: &str, name: &str, email: &str, resolved: bool, others: &[Value]) -> Value {
    json!({"Key": login, "DisplayText": name, "IsResolved": resolved, "EntityType": "User",
           "EntityData": {"Email": email, "PrincipalType": "User"},
           "MultipleMatches": others, "ProviderName": "Tenant"})
}

fn in_text(entry: &Value) -> ResponseTemplate {
    json_response(200, json!({"value": entry.to_string()}))
}

async fn search(harness: &Harness, text: &str, answer: ResponseTemplate) {
    harness
        .on_write(TENANT, SEARCH, &question(text), answer)
        .await;
}

fn members() -> String {
    format!("{BASE}/sitegroups(5)/users?$select={}", Member::SELECT)
}

/// The group, and what it may do. Nobody is in it.
async fn ready() -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    let group = json!({"Id": 5, "Title": "Visitors"});
    for by in ["sitegroups/getbyname('Visitors')", "sitegroups(5)"] {
        let target = format!("{BASE}/{by}?$select={}", Group::SELECT);
        harness.json(TENANT, &target, group.clone()).await;
    }
    let select = Assignment::SELECT.replace('/', "%2F");
    let rights =
        format!("{BASE}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings");
    let read = json!({"value": [{
        "PrincipalId": 5,
        "Member": {"Id": 5, "Title": "Visitors", "LoginName": "Visitors", "PrincipalType": 8},
        "RoleDefinitionBindings": [{"Id": 2, "Name": "Read", "RoleTypeKind": 2}]}]});
    harness.json(TENANT, &rights, read).await;
    harness
}

fn add(who: &str) -> Vec<&str> {
    vec![
        "group",
        "member",
        "add",
        "/sites/finance",
        "Visitors",
        who,
        "--yes",
        "--json",
    ]
}

/// Lets the one write through, and answers the members before and after it.
async fn allow(harness: &Harness, login: &str, added: Value) {
    harness.first(TENANT, &members(), 2, list(&[])).await;
    harness
        .on(TENANT, &members(), list(std::slice::from_ref(&added)))
        .await;
    let target = format!("{BASE}/sitegroups(5)/users");
    let body = json!({ "LoginName": login });
    harness
        .on_write(TENANT, &target, &body, json_response(201, added))
        .await;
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

fn message(error: &Value) -> String {
    error["error"]["message"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_member_is_found_by_an_email_that_is_not_what_they_sign_in_with() {
    let harness = ready().await;
    harness.on(TENANT, &by_login(SAM_MAIL), list(&[])).await;
    // The email is asked for as typed, and compared without regard to case.
    let typed = "Sam.Rivera@contoso.example";
    harness.on(TENANT, &by_email(typed), list(&[sam()])).await;
    allow(&harness, SAM, sam()).await;
    let value = harness.run(&add(typed)).await;
    let value = value.expect(0).json();
    assert_eq!(value["results"]["check"], "verified");
    let plan = &value["results"]["plan"];
    assert_eq!(plan["body"], json!({ "LoginName": SAM }));
    let effects = plan["effects"].to_string();
    assert!(effects.contains("Sam Rivera"), "{effects}");
    assert!(
        effects.contains("membership|sam@contoso.example"),
        "{effects}"
    );
    assert!(!effects.contains("guest"), "{effects}");
    let earlier = plan["preflight"].to_string();
    assert!(earlier.contains("by their email address"), "{earlier}");
    // The search for people was not needed, and only the write was a POST.
    assert_eq!(
        posts(&harness).await,
        [format!("{BASE}/sitegroups(5)/users")]
    );
}

#[tokio::test]
async fn a_guest_whom_the_site_knows_is_found_by_their_own_address() {
    let harness = ready().await;
    harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
    harness
        .on(TENANT, &by_email(PAT_MAIL), list(&[pat()]))
        .await;
    allow(&harness, PAT, pat()).await;
    let value = harness.run(&add(PAT_MAIL)).await.expect(0).json();
    assert_eq!(value["results"]["check"], "verified");
    let plan = &value["results"]["plan"];
    assert_eq!(plan["body"], json!({ "LoginName": PAT }));
    let effects = plan["effects"].to_string();
    assert!(effects.contains("Pat Guest"), "{effects}");
    assert!(effects.contains("#ext#@contoso.example"), "{effects}");
    assert!(effects.contains("This is a guest"), "{effects}");
    assert_eq!(value["results"]["result"]["member"]["loginName"], PAT);
    assert_eq!(posts(&harness).await.len(), 1);
}

#[tokio::test]
async fn a_guest_whom_the_site_does_not_know_is_found_by_the_search() {
    let harness = ready().await;
    harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
    harness.on(TENANT, &by_email(PAT_MAIL), list(&[])).await;
    let found = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    search(&harness, PAT_MAIL, in_text(&found)).await;
    allow(&harness, PAT, pat()).await;
    let loud = [&add(PAT_MAIL)[..], &["--verbose"]].concat();
    let run = harness.run(&loud);
    let run = run.await.expect(0);
    let value = run.json();
    assert_eq!(value["results"]["check"], "verified");
    let plan = &value["results"]["plan"];
    assert_eq!(plan["body"], json!({ "LoginName": PAT }));
    let effects = plan["effects"].to_string();
    assert!(effects.contains("Pat Guest"), "{effects}");
    assert!(effects.contains("This is a guest"), "{effects}");
    let earlier = plan["preflight"].to_string();
    assert!(
        earlier.contains("SharePoint's search for people"),
        "{earlier}"
    );
    assert!(
        run.stderr()
            .contains("[verbose] the person was found by SharePoint's search for people"),
        "{}",
        run.stderr()
    );
    // The search comes before the write, and each is sent once.
    assert_eq!(
        posts(&harness).await,
        [SEARCH.to_owned(), format!("{BASE}/sitegroups(5)/users")]
    );
}

/// Every answer that does not name one person stops the command. No write is
/// mounted, so sending one would fail the test.
#[tokio::test]
async fn nobody_is_added_unless_the_address_stands_for_one_person() {
    let other = "i:0#.f|membership|pat.guest_fabrikam.example#ext#@adatum.example";
    let two = [
        entry(PAT, "Pat Guest", PAT_MAIL, true, &[]),
        entry(other, "Pat G.", PAT_MAIL, true, &[]),
    ];
    let group = "c:0t.c|tenant|00000000-0000-4000-8000-000000000004";
    let alias = "i:0#.f|membership|pg@contoso.example";
    let mut no_flag = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    no_flag["IsResolved"] = "yes".into();
    let odd = |body: Value| json_response(200, body);
    for (answer, says) in [
        // Several: both are named, with their login names.
        (
            in_text(&entry("", "", "", false, &two)),
            vec![
                "knows several by that address",
                "\"Pat Guest\" (i:0#.f|membership|pat.guest_fabrikam.example#ext#@contoso.example)",
                "\"Pat G.\" (i:0#.f|membership|pat.guest_fabrikam.example#ext#@adatum.example)",
            ],
        ),
        // Nobody, said in three ways. No more is claimed than is known.
        (
            in_text(&entry(PAT_MAIL, PAT_MAIL, "", false, &[])),
            vec!["know anybody by the address", "does not prove"],
        ),
        (
            in_text(&json!({"Key": PAT_MAIL, "IsResolved": false})),
            vec!["know anybody by the address"],
        ),
        // The address came back as it was: that is not a login name.
        (
            in_text(&entry(PAT_MAIL, PAT_MAIL, PAT_MAIL, true, &[])),
            vec!["know anybody by the address"],
        ),
        // A group, and somebody who has the address in some other way.
        (
            in_text(&entry(group, "All Staff", PAT_MAIL, true, &[])),
            vec!["not one person", "\"All Staff\" (c:0t.c|tenant|"],
        ),
        (
            in_text(&entry(alias, "P. G.", "pg@contoso.example", true, &[])),
            vec![
                "neither that email nor that name",
                "\"P. G.\" (i:0#.f|membership|pg@",
            ],
        ),
        // Forms that this tool does not know are not taken for "nobody".
        (odd(json!({"value": "<html>"})), vec!["does not know"]),
        (odd(json!({"value": "[]"})), vec!["does not know"]),
        (odd(json!({"value": null})), vec!["does not know"]),
        (odd(json!({"people": []})), vec!["does not know"]),
        (in_text(&no_flag), vec!["does not know"]),
        (in_text(&json!({"Key": PAT})), vec!["does not know"]),
        // A refusal is not "nobody" either.
        (
            sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException"),
            vec!["nothing was sent", "403"],
        ),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
        harness.on(TENANT, &by_email(PAT_MAIL), list(&[])).await;
        search(&harness, PAT_MAIL, answer).await;
        let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
        let message = message(&error);
        for part in says {
            assert!(message.contains(part), "{part}: {message}");
        }
        // Only the search, which reads.
        assert_eq!(posts(&harness).await, [SEARCH]);
    }
    // Several on the site itself: the search is not asked, and nothing is sent.
    let twin = person(
        14,
        "Pat G.",
        "i:0#.f|membership|pg@contoso.example",
        PAT_MAIL,
    );
    let all = person(15, "All Staff", group, PAT_MAIL);
    for (known, says) in [
        (
            vec![pat(), twin],
            "the email of several: \"Pat Guest\" (i:0#.f|",
        ),
        (vec![all], "which is not one person"),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
        harness.on(TENANT, &by_email(PAT_MAIL), list(&known)).await;
        let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
        let message = message(&error);
        assert!(message.contains(says), "{message}");
        assert_eq!(harness.written(TENANT).await, 0);
    }
}

/// Whether SharePoint filters the people of a site by email is an
/// assumption. If it refuses the question, the search is asked, and
/// `--verbose` says so. What it answers is compared again here.
#[tokio::test]
async fn a_site_that_cannot_be_searched_by_email_leaves_it_to_the_search() {
    let loose = person(
        16,
        "Somebody Else",
        "i:0#.f|membership|x@contoso.example",
        "x@contoso.example",
    );
    for (by_mail, refused) in [
        (
            sharepoint_error(
                400,
                "-1, Microsoft.SharePoint.Client.InvalidClientQueryException",
            ),
            true,
        ),
        // A filter that was not applied finds nobody either.
        (list(&[loose]), false),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
        harness.on(TENANT, &by_email(PAT_MAIL), by_mail).await;
        let found = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
        search(&harness, PAT_MAIL, in_text(&found)).await;
        allow(&harness, PAT, pat()).await;
        let loud = [&add(PAT_MAIL)[..], &["--verbose"]].concat();
        let run = harness.run(&loud);
        let run = run.await.expect(0);
        assert_eq!(run.json()["results"]["plan"]["body"]["LoginName"], PAT);
        let noted = run.stderr().contains("searched by email (HTTP 400)");
        assert_eq!(noted, refused, "{}", run.stderr());
        assert_eq!(posts(&harness).await.len(), 2);
    }
    // Another refusal of that question stops the command.
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[])).await;
    harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
    let denied = sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException");
    harness.on(TENANT, &by_email(PAT_MAIL), denied).await;
    let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
    assert!(message(&error).contains("nothing was sent"));
    assert_eq!(harness.written(TENANT).await, 0);
}

#[tokio::test]
async fn a_login_name_is_sent_as_typed_and_nobody_is_looked_up() {
    let harness = ready().await;
    allow(&harness, PAT, pat()).await;
    let value = harness.run(&add(PAT)).await.expect(0).json();
    assert_eq!(value["results"]["check"], "verified");
    let plan = &value["results"]["plan"];
    assert_eq!(plan["body"], json!({ "LoginName": PAT }));
    assert!(plan["preflight"].to_string().contains("as typed"));
    assert!(plan["effects"].to_string().contains("This is a guest"));
    let asked = harness.asked(TENANT).await;
    assert!(
        !asked
            .iter()
            .any(|target| target.contains("siteusers") || target.contains("PeoplePicker")),
        "{asked:#?}"
    );
}

/// The digest is of the login name that was found, so an approval is for that
/// person and for nobody else whom the address may come to stand for.
#[tokio::test]
async fn an_approval_is_for_the_person_who_was_found() {
    let dry = [&add(PAT_MAIL)[..], &["--dry-run"]].concat();
    let plan_for = async |known: Value| {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
        harness
            .on(TENANT, &by_email(PAT_MAIL), list(&[known]))
            .await;
        let plan = harness.run(&dry).await.expect(0).json()["results"]["plan"].clone();
        assert_eq!(harness.written(TENANT).await, 0);
        (harness, plan)
    };
    let (_, first) = plan_for(pat()).await;
    assert_eq!(first["body"]["LoginName"], PAT);
    let other = "i:0#.f|membership|pat.guest_fabrikam.example#ext#@adatum.example";
    let (harness, second) = plan_for(person(13, "Pat Guest", other, PAT_MAIL)).await;
    assert_eq!(second["body"]["LoginName"], other);
    assert_ne!(first["digest"], second["digest"]);
    // The approval of the first plan does not send the second.
    let digest = first["digest"].as_str().unwrap();
    let approved = [&add(PAT_MAIL)[..], &["--expect-digest", digest]].concat();
    let refused = harness.run(&approved).await.expect(3).json();
    assert_eq!(refused["error"]["code"], "DigestMismatch");
    assert_eq!(harness.written(TENANT).await, 0);
}

/// Somebody who is in the group already, under the login name that was found.
#[tokio::test]
async fn whoever_is_in_the_group_already_is_not_added_again() {
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[pat()])).await;
    harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
    harness
        .on(TENANT, &by_email(PAT_MAIL), list(&[pat()]))
        .await;
    let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
    assert_eq!(error["error"]["code"], "AlreadyExists");
    assert!(message(&error).contains("\"Pat Guest\" (i:0#.f|"));
    assert_eq!(harness.written(TENANT).await, 0);
}
