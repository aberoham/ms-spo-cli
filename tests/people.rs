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

/// One entry of the search for a user, as SharePoint sends it: JSON inside a
/// text.
fn entry(login: &str, name: &str, email: &str, resolved: bool, others: &[Value]) -> Value {
    json!({"Key": login, "DisplayText": name, "IsResolved": resolved, "EntityType": "User",
           "EntityData": {"Email": email, "PrincipalType": "User"},
           "MultipleMatches": others, "ProviderName": "Tenant"})
}

/// The same for what the search says is something else, in its two places.
fn entry_of(login: &str, name: &str, email: &str, kind: &str, in_data: &str) -> Value {
    let mut entry = entry(login, name, email, true, &[]);
    entry["EntityType"] = kind.into();
    entry["EntityData"]["PrincipalType"] = in_data.into();
    entry
}

/// A security group, as the site and as the search have one.
const STAFF: &str = "c:0t.c|tenant|00000000-0000-4000-8000-000000000004";

fn staff_on_site(email: &str) -> Value {
    json!({"Id": 15, "Title": "All Staff", "LoginName": STAFF, "Email": email,
           "PrincipalType": 4, "IsSiteAdmin": false})
}

fn staff_found(email: &str) -> Value {
    entry_of(STAFF, "All Staff", email, "SecGroup", "SecurityGroup")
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

fn write() -> String {
    format!("{BASE}/sitegroups(5)/users")
}

/// Lets the one write through, and answers the members before and after it.
async fn allow(harness: &Harness, login: &str, added: Value) {
    harness.first(TENANT, &members(), 2, list(&[])).await;
    harness
        .on(TENANT, &members(), list(std::slice::from_ref(&added)))
        .await;
    let body = json!({ "LoginName": login });
    harness
        .on_write(TENANT, &write(), &body, json_response(201, added))
        .await;
}

/// Nobody on the site signs in with the address, and these have it as their
/// email.
async fn site(harness: &Harness, address: &str, with_email: &[Value]) {
    harness.on(TENANT, &by_login(address), list(&[])).await;
    harness
        .on(TENANT, &by_email(address), list(with_email))
        .await;
}

fn plan_of(value: &Value) -> (String, String) {
    let plan = &value["results"]["plan"];
    (plan["effects"].to_string(), plan["preflight"].to_string())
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

/// The site knows them by their email, and the search for people is asked
/// whether the address is somebody else's to sign in with.
#[tokio::test]
async fn a_member_is_found_by_an_email_that_is_not_what_they_sign_in_with() {
    // The email is asked for as typed, and compared without regard to case.
    let typed = "Sam.Rivera@contoso.example";
    for (searched, says) in [
        (
            entry(SAM, "Sam Rivera", SAM_MAIL, true, &[]),
            "search for people gave the same login name",
        ),
        (
            json!({"IsResolved": false}),
            "search for people knew nobody by that address",
        ),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &by_login(SAM_MAIL), list(&[])).await;
        harness.on(TENANT, &by_email(typed), list(&[sam()])).await;
        search(&harness, typed, in_text(&searched)).await;
        allow(&harness, SAM, sam()).await;
        let value = harness.run(&add(typed)).await.expect(0).json();
        assert_eq!(value["results"]["check"], "verified");
        assert_eq!(
            value["results"]["plan"]["body"],
            json!({ "LoginName": SAM })
        );
        let (effects, earlier) = plan_of(&value);
        assert!(effects.contains("Sam Rivera"), "{effects}");
        assert!(
            effects.contains("membership|sam@contoso.example"),
            "{effects}"
        );
        assert!(!effects.contains("guest"), "{effects}");
        assert!(earlier.contains("by their email address"), "{earlier}");
        assert!(earlier.contains(says), "{earlier}");
        assert!(!earlier.contains("not said"), "{earlier}");
        // Asked for the plan and again before the write, which is sent once.
        assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    }
}

#[tokio::test]
async fn a_guest_whom_the_site_knows_is_found_by_their_own_address() {
    let harness = ready().await;
    site(&harness, PAT_MAIL, &[pat()]).await;
    let same = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    search(&harness, PAT_MAIL, in_text(&same)).await;
    allow(&harness, PAT, pat()).await;
    let value = harness.run(&add(PAT_MAIL)).await.expect(0).json();
    assert_eq!(value["results"]["check"], "verified");
    assert_eq!(
        value["results"]["plan"]["body"],
        json!({ "LoginName": PAT })
    );
    let (effects, _) = plan_of(&value);
    assert!(effects.contains("Pat Guest"), "{effects}");
    assert!(effects.contains("#ext#@contoso.example"), "{effects}");
    assert!(effects.contains("This is a guest"), "{effects}");
    assert_eq!(value["results"]["result"]["member"]["loginName"], PAT);
    assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
}

/// The email that a site keeps can be old, or somebody else's. If the search
/// names another, or cannot say, nobody is picked. No write is mounted.
#[tokio::test]
async fn the_email_on_a_site_is_not_taken_against_the_search() {
    let other = "i:0#.f|membership|pat.guest@fabrikam.example";
    let two = [
        entry(PAT, "Pat Guest", PAT_MAIL, true, &[]),
        entry(other, "Pat G.", PAT_MAIL, true, &[]),
    ];
    let denied = || sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException");
    for (answer, says) in [
        (
            in_text(&entry(other, "Pat G.", PAT_MAIL, true, &[])),
            vec![
                "do not agree whose address that is",
                "the email of \"Pat Guest\" (i:0#.f|membership|pat.guest_fabrikam.example#ext#",
                "The search answers with \"Pat G.\" (i:0#.f|membership|pat.guest@fabrikam.example)",
            ],
        ),
        // The search says that the same login name is a group's.
        (
            in_text(&entry_of(PAT, "Pat Guest", PAT_MAIL, "SecGroup", "")),
            vec!["search for people says that", "is not a user but: SecGroup"],
        ),
        (
            in_text(&entry("", "", "", false, &two)),
            vec!["knows several by it", "\"Pat G.\" (i:0#.f|"],
        ),
        // It could not be asked: that is not agreement.
        (
            denied(),
            vec![
                "could not be asked whether somebody else signs in with it (HTTP 403)",
                "\"Pat Guest\" (i:0#.f|membership|pat.guest_fabrikam.example#ext#",
                "that is i:0#.f|membership|pat.guest@fabrikam.example",
            ],
        ),
        (
            json_response(200, json!({"value": "<html>"})),
            vec!["could not be asked", "a form that this tool does not know"],
        ),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        site(&harness, PAT_MAIL, &[pat()]).await;
        search(&harness, PAT_MAIL, answer).await;
        let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
        let message = message(&error);
        for part in says {
            assert!(message.contains(part), "{part}: {message}");
        }
        assert_eq!(posts(&harness).await, [SEARCH]);
    }
}

#[tokio::test]
async fn a_guest_whom_the_site_does_not_know_is_found_by_the_search() {
    let harness = ready().await;
    site(&harness, PAT_MAIL, &[]).await;
    let found = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    search(&harness, PAT_MAIL, in_text(&found)).await;
    allow(&harness, PAT, pat()).await;
    let loud = [&add(PAT_MAIL)[..], &["--verbose"]].concat();
    let run = harness.run(&loud).await.expect(0);
    let value = run.json();
    assert_eq!(value["results"]["check"], "verified");
    assert_eq!(
        value["results"]["plan"]["body"],
        json!({ "LoginName": PAT })
    );
    let (effects, earlier) = plan_of(&value);
    assert!(effects.contains("Pat Guest"), "{effects}");
    assert!(effects.contains("This is a guest"), "{effects}");
    assert!(
        earlier.contains("found by SharePoint's search for people"),
        "{earlier}"
    );
    assert!(
        earlier.contains("the site did not know the address"),
        "{earlier}"
    );
    assert!(!earlier.contains("not said"), "{earlier}");
    assert!(
        run.stderr()
            .contains("[verbose] the person was found by SharePoint's search for people"),
        "{}",
        run.stderr()
    );
    // The search comes before the write: for the plan, and again just before
    // it. The write is sent once.
    assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
}

/// Every answer of the search that does not name one user stops the command.
/// No write is mounted, so sending one would fail the test.
#[tokio::test]
async fn nobody_is_added_unless_the_address_stands_for_one_person() {
    let other = "i:0#.f|membership|pat.guest_fabrikam.example#ext#@adatum.example";
    let two = [
        entry(PAT, "Pat Guest", PAT_MAIL, true, &[]),
        entry(other, "Pat G.", PAT_MAIL, true, &[]),
    ];
    let alias = "i:0#.f|membership|pg@contoso.example";
    for (answer, says) in [
        // Several: both are named, with their login names.
        (
            entry("", "", "", false, &two),
            vec![
                "knows several by that address",
                "\"Pat Guest\" (i:0#.f|membership|pat.guest_fabrikam.example#ext#@contoso.example)",
                "\"Pat G.\" (i:0#.f|membership|pat.guest_fabrikam.example#ext#@adatum.example)",
            ],
        ),
        // "Resolved", and other matches beside it: that is several too.
        (
            entry(PAT, "Pat Guest", PAT_MAIL, true, &two[1..]),
            vec![
                "knows several by that address",
                "\"Pat Guest\" (i:0#.f|",
                "\"Pat G.\" (i:0#.f|",
            ],
        ),
        // Nobody, said in three ways. No more is claimed than is known.
        (
            entry(PAT_MAIL, PAT_MAIL, "", false, &[]),
            vec![
                "nobody on the site signs in with the address pat.guest@fabrikam.example",
                "nobody there has it as their email",
                "search for people knows nobody by it",
                "does not prove",
            ],
        ),
        (
            json!({"Key": PAT_MAIL, "IsResolved": false}),
            vec!["search for people knows nobody by it"],
        ),
        // The address came back as it was: that is not a login name.
        (
            entry(PAT_MAIL, PAT_MAIL, PAT_MAIL, true, &[]),
            vec!["search for people knows nobody by it"],
        ),
        // A group, as the search has one.
        (
            staff_found(PAT_MAIL),
            vec![
                "is not a user but: SecGroup",
                "\"All Staff\" (c:0t.c|tenant|",
            ],
        ),
        // The login name looks like a person's, and the search says that it
        // is a group, in one of its two places or in the other.
        (
            entry_of(PAT, "Pat Guest", PAT_MAIL, "SecGroup", "User"),
            vec!["is not a user but: SecGroup", "\"Pat Guest\" (i:0#.f|"],
        ),
        (
            entry_of(PAT, "Pat Guest", PAT_MAIL, "User", "SecurityGroup"),
            vec!["is not a user but: SecurityGroup"],
        ),
        (
            entry_of(PAT, "Pat Guest", PAT_MAIL, "", "UNVALIDATED_EMAIL_ADDRESS"),
            vec!["is not a user but: UNVALIDATED_EMAIL_ADDRESS"],
        ),
        // It says "user", and the login name is not one person's.
        (
            entry(STAFF, "All Staff", PAT_MAIL, true, &[]),
            vec!["not one person", "\"All Staff\" (c:0t.c|tenant|"],
        ),
        // Somebody who has the address in some other way.
        (
            entry(alias, "P. G.", "pg@contoso.example", true, &[]),
            vec![
                "neither that email nor that name",
                "\"P. G.\" (i:0#.f|membership|pg@",
            ],
        ),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        site(&harness, PAT_MAIL, &[]).await;
        search(&harness, PAT_MAIL, in_text(&answer)).await;
        let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
        let message = message(&error);
        for part in says {
            assert!(message.contains(part), "{part}: {message}");
        }
        // Only the search, which reads.
        assert_eq!(posts(&harness).await, [SEARCH]);
    }
    // A refusal that does not mean "this cannot be asked" stops the command.
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[])).await;
    site(&harness, PAT_MAIL, &[]).await;
    let gone = sharepoint_error(404, "-2147024894, System.IO.FileNotFoundException");
    search(&harness, PAT_MAIL, gone).await;
    let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
    assert!(message(&error).contains("nothing was sent"));
    assert_eq!(posts(&harness).await, [SEARCH]);
}

/// What the site says somebody is counts, and not only how the login name
/// begins. Nothing is asked of the search, and nothing is sent.
#[tokio::test]
async fn what_the_site_says_is_not_a_user_is_not_added_as_one() {
    let twin = person(
        14,
        "Pat G.",
        "i:0#.f|membership|pg@contoso.example",
        PAT_MAIL,
    );
    // A login name like a person's, and the site says that it is a group.
    let mut odd = pat();
    odd["PrincipalType"] = 4.into();
    let mut signs_in = odd.clone();
    signs_in["LoginName"] = format!("i:0#.f|membership|{PAT_MAIL}").into();
    for (by_name, by_mail, says, searched) in [
        (
            vec![signs_in],
            vec![],
            "the site says that \"Pat Guest\" (i:0#.f|membership|pat.guest@fabrikam.example) is \
             not a user but: security group",
            false,
        ),
        (
            vec![],
            vec![odd],
            "the site says that \"Pat Guest\" (i:0#.f|membership|pat.guest_fabrikam.example#ext#\
             @contoso.example) is not a user but: security group",
            true,
        ),
        (
            vec![],
            vec![staff_on_site(PAT_MAIL)],
            "the site says that \"All Staff\" (c:0t.c|tenant|",
            true,
        ),
        (
            vec![],
            vec![pat(), twin],
            "the email of several: \"Pat Guest\" (i:0#.f|",
            false,
        ),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        harness
            .on(TENANT, &by_login(PAT_MAIL), list(&by_name))
            .await;
        harness
            .on(TENANT, &by_email(PAT_MAIL), list(&by_mail))
            .await;
        if searched {
            let same = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
            search(&harness, PAT_MAIL, in_text(&same)).await;
        }
        let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
        let message = message(&error);
        assert!(message.contains(says), "{message}");
        assert!(!posts(&harness).await.contains(&write()));
    }
}

/// The names of the fields that say what somebody is are not proven. Where
/// one is missing, the person is taken, and the plan says "not said".
#[tokio::test]
async fn a_kind_that_is_not_said_is_shown_as_not_said() {
    let mut bare = pat();
    bare.as_object_mut().unwrap().remove("PrincipalType");
    let mut found = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    found.as_object_mut().unwrap().remove("EntityType");
    found["EntityData"] = json!({ "Email": PAT_MAIL });
    for (with_email, searched) in [
        (vec![bare], entry(PAT, "Pat Guest", PAT_MAIL, true, &[])),
        (vec![], found),
    ] {
        let harness = ready().await;
        site(&harness, PAT_MAIL, &with_email).await;
        search(&harness, PAT_MAIL, in_text(&searched)).await;
        allow(&harness, PAT, pat()).await;
        let dry = [&add(PAT_MAIL)[..], &["--dry-run"]].concat();
        let value = harness.run(&dry).await.expect(0).json();
        let (_, earlier) = plan_of(&value);
        assert!(
            earlier.contains("what kind of principal this is was not said"),
            "{earlier}"
        );
        assert_eq!(posts(&harness).await, [SEARCH]);
    }
    // A guest may be said to be a guest.
    let harness = ready().await;
    site(&harness, PAT_MAIL, &[]).await;
    let guest = entry_of(PAT, "Pat Guest", PAT_MAIL, "User", "GUEST_USER");
    search(&harness, PAT_MAIL, in_text(&guest)).await;
    harness.on(TENANT, &members(), list(&[])).await;
    let dry = [&add(PAT_MAIL)[..], &["--dry-run"]].concat();
    let value = harness.run(&dry).await.expect(0).json();
    assert!(!plan_of(&value).1.contains("not said"));
}

/// Whether SharePoint filters the people of a site by email is an
/// assumption. If it refuses the question, the search is asked, and the plan,
/// `--verbose` and an error say that the site could not be asked: that is not
/// "the site does not know them". What it answers is compared again here.
#[tokio::test]
async fn a_site_that_cannot_be_searched_by_email_leaves_it_to_the_search() {
    let loose = person(
        16,
        "Somebody Else",
        "i:0#.f|membership|x@contoso.example",
        "x@contoso.example",
    );
    let refusal = || {
        sharepoint_error(
            400,
            "-1, Microsoft.SharePoint.Client.InvalidClientQueryException",
        )
    };
    for (by_mail, refused) in [
        (refusal(), true),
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
        let run = harness.run(&loud).await.expect(0);
        let value = run.json();
        assert_eq!(value["results"]["plan"]["body"]["LoginName"], PAT);
        let (_, earlier) = plan_of(&value);
        let unasked = "the site could not be asked by email, so whether it knows the address is \
                       not known";
        assert_eq!(earlier.contains(unasked), refused, "{earlier}");
        assert_eq!(
            earlier.contains("the site did not know the address"),
            !refused,
            "{earlier}"
        );
        let noted = run
            .stderr()
            .contains("[verbose] the site could not be asked by email (HTTP 400)");
        assert_eq!(noted, refused, "{}", run.stderr());
        assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    }
    // Nobody is found: the error does not say that the site knows nobody by
    // that email.
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[])).await;
    harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
    harness.on(TENANT, &by_email(PAT_MAIL), refusal()).await;
    search(&harness, PAT_MAIL, in_text(&json!({"IsResolved": false}))).await;
    let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
    let text = message(&error);
    assert!(
        text.contains("the site could not be asked by email"),
        "{text}"
    );
    assert!(!text.contains("as their email"), "{text}");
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

/// If the search for people cannot be asked, and the site knows nobody by
/// the address, the command does what it did before anybody was looked up:
/// it sends the login name of whoever signs in with the address, says so,
/// and SharePoint answers.
#[tokio::test]
async fn without_the_search_the_login_name_is_made_from_the_address() {
    let derived = "i:0#.f|membership|pat.guest@fabrikam.example";
    let member = person(21, "Pat Member", derived, PAT_MAIL);
    let denied =
        |status| sharepoint_error(status, "-2147024891, System.UnauthorizedAccessException");
    let odd = |body: Value| json_response(200, body);
    let mut no_flag = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    no_flag["IsResolved"] = "yes".into();
    for (answer, why) in [
        (denied(403), "could not be asked (HTTP 403)"),
        (denied(400), "could not be asked (HTTP 400)"),
        // Forms that this tool does not know are not taken for "nobody".
        (
            odd(json!({"value": "<html>"})),
            "a form that this tool does not know",
        ),
        (
            odd(json!({"value": "[]"})),
            "a form that this tool does not know",
        ),
        (
            odd(json!({"value": null})),
            "a form that this tool does not know",
        ),
        (
            odd(json!({"people": []})),
            "a form that this tool does not know",
        ),
        (in_text(&no_flag), "a form that this tool does not know"),
        (
            in_text(&json!({"Key": PAT})),
            "a form that this tool does not know",
        ),
    ] {
        let harness = ready().await;
        site(&harness, PAT_MAIL, &[]).await;
        search(&harness, PAT_MAIL, answer).await;
        allow(&harness, derived, member.clone()).await;
        let loud = [&add(PAT_MAIL)[..], &["--verbose"]].concat();
        let run = harness.run(&loud).await.expect(0);
        let value = run.json();
        assert_eq!(value["results"]["check"], "verified");
        assert_eq!(
            value["results"]["plan"]["body"],
            json!({ "LoginName": derived })
        );
        let (effects, earlier) = plan_of(&value);
        assert!(effects.contains(&format!("Adds {derived} to")), "{effects}");
        for part in [
            "nobody was found, and nobody was ruled out",
            why,
            "the site did not know the address",
            "The login name is made from the address",
        ] {
            assert!(earlier.contains(part), "{part}: {earlier}");
        }
        assert!(run
            .stderr()
            .contains("[verbose] nobody was found, and nobody was ruled out"));
        assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    }
    // SharePoint knows nobody who signs in with it: its own answer, as before.
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[])).await;
    site(&harness, PAT_MAIL, &[]).await;
    search(&harness, PAT_MAIL, denied(403)).await;
    let nobody = sharepoint_error(404, "-2130575276, Microsoft.SharePoint.SPException");
    let body = json!({ "LoginName": derived });
    harness.on_write(TENANT, &write(), &body, nobody).await;
    let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
    assert_eq!(error["error"]["code"], "PersonNotFound");
    assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    // Neither the site by email nor the search could be asked.
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[])).await;
    harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
    harness.on(TENANT, &by_email(PAT_MAIL), denied(400)).await;
    search(&harness, PAT_MAIL, denied(403)).await;
    let dry = [&add(PAT_MAIL)[..], &["--dry-run"]].concat();
    let value = harness.run(&dry).await.expect(0).json();
    let (_, earlier) = plan_of(&value);
    assert!(
        earlier.contains("the site could not be asked by email"),
        "{earlier}"
    );
    assert!(
        earlier.contains("could not be asked (HTTP 403)"),
        "{earlier}"
    );
    assert_eq!(value["results"]["plan"]["body"]["LoginName"], derived);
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

/// The digest is of whoever was found: the login name, the number that the
/// site has for them, their name, and how they were found. So an approval is
/// for that person and for nobody else whom the address may come to stand for.
#[tokio::test]
async fn an_approval_is_for_the_person_who_was_found() {
    let dry = [&add(PAT_MAIL)[..], &["--dry-run"]].concat();
    let plan_for = async |known: Value, searched: Value| {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        site(&harness, PAT_MAIL, &[known]).await;
        search(&harness, PAT_MAIL, in_text(&searched)).await;
        let plan = harness.run(&dry).await.expect(0).json()["results"]["plan"].clone();
        assert_eq!(posts(&harness).await, [SEARCH]);
        (harness, plan)
    };
    let same = || entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    let (_, first) = plan_for(pat(), same()).await;
    assert_eq!(first["body"]["LoginName"], PAT);
    let other = "i:0#.f|membership|pat.guest_fabrikam.example#ext#@adatum.example";
    let elsewhere = entry(other, "Pat Guest", PAT_MAIL, true, &[]);
    let mut digests = vec![first["digest"].clone()];
    for (known, searched) in [
        // Another login name, another number, another name, another way.
        (person(13, "Pat Guest", other, PAT_MAIL), elsewhere),
        (person(99, "Pat Guest", PAT, PAT_MAIL), same()),
        (person(13, "Somebody", PAT, PAT_MAIL), same()),
        (pat(), json!({"IsResolved": false})),
    ] {
        let (harness, plan) = plan_for(known, searched).await;
        digests.push(plan["digest"].clone());
        // The approval of the first plan does not send this one.
        let digest = first["digest"].as_str().unwrap();
        let approved = [&add(PAT_MAIL)[..], &["--expect-digest", digest]].concat();
        let refused = harness.run(&approved).await.expect(3).json();
        assert_eq!(refused["error"]["code"], "DigestMismatch");
        assert!(!posts(&harness).await.contains(&write()));
    }
    let all = digests.len();
    digests.sort_by_key(Value::to_string);
    digests.dedup();
    assert_eq!(digests.len(), all);
}

/// The address is looked up again just before the write. If it stands for
/// somebody else by then, nothing is sent. No write is mounted.
#[tokio::test]
async fn the_person_is_looked_up_again_before_the_write() {
    let renumbered = person(99, "Pat Guest", PAT, PAT_MAIL);
    let other = "i:0#.f|membership|pat.guest_fabrikam.example#ext#@adatum.example";
    for (then, says) in [
        (list(&[renumbered]), "has changed since the plan was made"),
        (
            list(&[person(13, "Pat Guest", other, PAT_MAIL)]),
            "do not agree whose address that is",
        ),
        (list(&[]), "has changed since the plan was made"),
        (
            sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException"),
            "could not be looked up again",
        ),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
        harness
            .first(TENANT, &by_email(PAT_MAIL), 1, list(&[pat()]))
            .await;
        harness.on(TENANT, &by_email(PAT_MAIL), then).await;
        let same = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
        search(&harness, PAT_MAIL, in_text(&same)).await;
        let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
        let message = message(&error);
        assert!(message.contains(says), "{message}");
        assert!(message.contains("nothing was sent"), "{message}");
        assert!(!posts(&harness).await.contains(&write()));
    }
}

/// Afterwards the member with that login name has to be the one that the
/// plan named, by the number that the site gives each of its people.
#[tokio::test]
async fn somebody_else_under_that_login_name_is_not_verified() {
    for (answer, check) in [
        (json_response(201, pat()), "different"),
        (ResponseTemplate::new(503), "unverified"),
    ] {
        let harness = ready().await;
        site(&harness, PAT_MAIL, &[pat()]).await;
        let same = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
        search(&harness, PAT_MAIL, in_text(&same)).await;
        harness.first(TENANT, &members(), 2, list(&[])).await;
        let renumbered = person(99, "Pat Guest", PAT, PAT_MAIL);
        harness.on(TENANT, &members(), list(&[renumbered])).await;
        let body = json!({ "LoginName": PAT });
        harness.on_write(TENANT, &write(), &body, answer).await;
        let value = harness.run(&add(PAT_MAIL)).await.expect(4).json();
        assert_eq!(value["results"]["check"], check);
        let reason = value["outcome"]["reasons"].to_string();
        assert!(reason.contains("has the number 99 on the site"), "{reason}");
        assert!(reason.contains("the one with 13"), "{reason}");
        assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    }
}

/// Somebody who is in the group already, under the login name that was found.
#[tokio::test]
async fn whoever_is_in_the_group_already_is_not_added_again() {
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[pat()])).await;
    site(&harness, PAT_MAIL, &[pat()]).await;
    let same = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    search(&harness, PAT_MAIL, in_text(&same)).await;
    let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
    assert_eq!(error["error"]["code"], "AlreadyExists");
    assert!(message(&error).contains("\"Pat Guest\" (i:0#.f|"));
    assert_eq!(posts(&harness).await, [SEARCH]);
}
