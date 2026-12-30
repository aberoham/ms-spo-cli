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
use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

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

/// One entry of the search for a user, as SharePoint sent it for a member
/// (Observed, as an app): JSON inside a text, `EntityType` `User`, and no
/// `PrincipalType` in `EntityData`. Somebody without a licence has no email.
/// Not resolved, it has only the parts that are given here.
fn entry(login: &str, name: &str, email: &str, resolved: bool, others: &[Value]) -> Value {
    if !resolved {
        return json!({"Key": login, "DisplayText": name, "IsResolved": false,
                      "EntityType": "", "EntityData": {}, "MultipleMatches": others});
    }
    let email = if email.is_empty() {
        Value::Null
    } else {
        email.into()
    };
    json!({"Key": login, "DisplayText": name, "IsResolved": true,
           "Description": login.rsplit('|').next().unwrap(), "EntityType": "User",
           "EntityData": {"IsAltSecIdPresent": false,
                          "UserKey": "i:0h.f|membership|100320000000000a@live.example",
                          "Title": null, "Email": email, "MobilePhone": null,
                          "ObjectId": "00000000-0000-4000-8000-000000000021",
                          "UserIdentityType": 0, "IsExternal": false, "Department": null},
           "MultipleMatches": others, "ProviderName": "Tenant",
           "ProviderDisplayName": "Tenant"})
}

/// A guest as the search names one that it finds: `GUEST_USER`, as the type
/// of the entry or as the `PrincipalType` in its data.
fn as_guest(in_data: bool) -> Value {
    let mut found = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    if in_data {
        found["EntityData"]["PrincipalType"] = "GUEST_USER".into();
    } else {
        found["EntityType"] = "GUEST_USER".into();
    }
    found
}

/// What the search answered for an address that it knew nobody by, a guest's
/// own address among them (Observed, as an app): not resolved, the typed text
/// as `Key`, and the same entry once more as the only one of
/// `MultipleMatches`.
fn nobody(text: &str) -> Value {
    let mut entry = json!({"Key": text, "DisplayText": "", "IsResolved": false,
        "Description": "We couldn't find an exact match.", "EntityType": "",
        "EntityData": {"AccountName": text, "Email": text, "IsBlocked": true,
                       "PrincipalType": "UNVALIDATED_EMAIL_ADDRESS",
                       "BlockingSharingPolicy": 200},
        "MultipleMatches": [], "ProviderName": "", "ProviderDisplayName": ""});
    entry["MultipleMatches"] = json!([entry.clone()]);
    entry
}

/// `inner` as a match of a match of `top`, and so on: `levels` below it. Each
/// entry on the way down is `top` once more.
fn deep(top: Value, levels: usize, inner: Value) -> Value {
    let mut below = inner;
    for _ in 1..levels {
        let mut step = top.clone();
        step["MultipleMatches"] = json!([below]);
        below = step;
    }
    let mut all = top;
    all["MultipleMatches"] = json!([below]);
    all
}

/// The same for what the search says is something else, in its two places.
/// How it names a group has not been seen: these names are made up.
fn entry_of(login: &str, name: &str, email: &str, kind: &str, in_data: &str) -> Value {
    let mut entry = entry(login, name, email, true, &[]);
    entry["EntityType"] = kind.into();
    if !in_data.is_empty() {
        entry["EntityData"]["PrincipalType"] = in_data.into();
    }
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
        .on_read_post(TENANT, SEARCH, &question(text), answer)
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

/// One answer for the first request to the search, and `on_write` for the
/// rest: for answers that differ from one time to the next.
async fn search_first(harness: &Harness, answer: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(Exactly(SEARCH.to_owned()))
        .respond_with(answer)
        .up_to_n_times(1)
        .with_priority(1)
        .mount(harness.server(TENANT))
        .await;
}

fn denied() -> ResponseTemplate {
    sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException")
}

/// The site knows them by their email, under a login name that does not hold
/// the address. That is taken only if the search for people gives the same
/// login name.
#[tokio::test]
async fn a_member_is_found_by_an_email_that_is_not_what_they_sign_in_with() {
    // The site compares the letters of an email exactly (Observed), so it is
    // asked as typed and in small letters.
    let typed = "Sam.Rivera@contoso.example";
    let harness = ready().await;
    harness.on(TENANT, &by_login(SAM_MAIL), list(&[])).await;
    harness.on(TENANT, &by_email(typed), list(&[])).await;
    harness
        .on(TENANT, &by_email(SAM_MAIL), list(&[sam()]))
        .await;
    let same = entry(SAM, "Sam Rivera", SAM_MAIL, true, &[]);
    search(&harness, typed, in_text(&same)).await;
    allow(&harness, SAM, sam()).await;
    let loud = [&add(typed)[..], &["--verbose"]].concat();
    let run = harness.run(&loud).await.expect(0);
    let value = run.json();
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
    assert!(
        earlier.contains("search for people gave the same login name"),
        "{earlier}"
    );
    assert!(!earlier.contains("not said"), "{earlier}");
    assert!(
        run.stderr()
            .contains("[verbose] the site was asked for the email as typed and in small letters"),
        "{}",
        run.stderr()
    );
    // Asked for the plan and again before the write, which is sent once.
    assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
}

/// As it was seen: the site has the guest's own address as their email, the
/// search for people knows nobody by it, and the login name holds it.
#[tokio::test]
async fn a_guest_whom_the_site_knows_is_found_by_their_own_address() {
    for (typed, searched) in [
        (PAT_MAIL, nobody(PAT_MAIL)),
        (
            "Pat.Guest@Fabrikam.example",
            nobody("Pat.Guest@Fabrikam.example"),
        ),
        (PAT_MAIL, entry(PAT, "Pat Guest", "", true, &[])),
        // On another tenant the search found guests and called them
        // `GUEST_USER` (Observed there, as a person; in which of the two
        // places is an Assumption, so both are taken).
        (PAT_MAIL, as_guest(false)),
        (PAT_MAIL, as_guest(true)),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
        if typed != PAT_MAIL {
            harness.on(TENANT, &by_email(typed), list(&[])).await;
        }
        harness
            .on(TENANT, &by_email(PAT_MAIL), list(&[pat()]))
            .await;
        search(&harness, typed, in_text(&searched)).await;
        allow(&harness, PAT, pat()).await;
        let value = harness.run(&add(typed)).await.expect(0).json();
        assert_eq!(value["results"]["check"], "verified");
        assert_eq!(
            value["results"]["plan"]["body"],
            json!({ "LoginName": PAT })
        );
        let (effects, earlier) = plan_of(&value);
        assert!(effects.contains("Pat Guest"), "{effects}");
        assert!(effects.contains("#ext#@contoso.example"), "{effects}");
        assert!(effects.contains("This is a guest"), "{effects}");
        let says = if searched["IsResolved"] == true {
            "gave the same login name"
        } else {
            "knew nobody by that address, and the login name holds the address as a guest's does"
        };
        assert!(earlier.contains(says), "{earlier}");
        assert_eq!(value["results"]["result"]["member"]["loginName"], PAT);
        assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    }
}

/// The email that a site keeps can be old, or somebody else's. Unless the
/// search gives the same login name, or the login name itself holds the
/// address, nobody is picked. No write is mounted.
#[tokio::test]
async fn the_email_on_a_site_is_not_taken_against_the_search() {
    let other = "i:0#.f|membership|pat.guest@fabrikam.example";
    let two = [
        entry(PAT, "Pat Guest", PAT_MAIL, true, &[]),
        entry(other, "Pat G.", PAT_MAIL, true, &[]),
    ];
    // Somebody whose login name does not hold the address.
    let plain = person(
        17,
        "P. Guest",
        "i:0#.f|membership|pg@contoso.example",
        PAT_MAIL,
    );
    let odd = json_response(200, json!({"value": "<html>"}))
        .insert_header("sprequestguid", "00000000-0000-4000-8000-000000000032");
    for (known, answer, says) in [
        (
            pat(),
            in_text(&entry(other, "Pat G.", PAT_MAIL, true, &[])),
            vec![
                "do not agree whose address that is",
                "the email of \"Pat Guest\" (i:0#.f|membership|pat.guest_fabrikam.example#ext#",
                "The search answers with \"Pat G.\" (i:0#.f|membership|pat.guest@fabrikam.example)",
            ],
        ),
        // Only the email says so, and the search knows nobody.
        (
            plain.clone(),
            in_text(&nobody(PAT_MAIL)),
            vec![
                "the email of \"P. Guest\" (i:0#.f|membership|pg@contoso.example)",
                "nothing else says that it is theirs",
                "Give that login name if that is who you mean",
            ],
        ),
        // The search says that the same login name is a group's.
        (
            pat(),
            in_text(&entry_of(PAT, "Pat Guest", PAT_MAIL, "SecGroup", "")),
            vec![
                "search for people says that",
                "is not a user but a security group",
            ],
        ),
        (
            pat(),
            in_text(&entry("", "", "", false, &two)),
            vec!["knows several by that address", "\"Pat G.\" (i:0#.f|"],
        ),
        // A guest whom the site knows, with a login name that holds the
        // address: only the form in which "nobody" was seen lets that stand.
        // Here the search does not settle, and names somebody else.
        (
            pat(),
            in_text(&entry(other, "Pat G.", "", false, &[])),
            vec![
                "the email of \"Pat Guest\" (i:0#.f|membership|pat.guest_fabrikam.example#ext#",
                "did not settle on anybody for that address",
                "names \"Pat G.\" (i:0#.f|membership|pat.guest@fabrikam.example)",
            ],
        ),
        // "Resolved" to what is no login name, or nothing that was seen.
        (
            pat(),
            in_text(&json!({"Key": PAT_MAIL, "IsResolved": true, "EntityType": "User"})),
            vec!["a form that this tool does not know"],
        ),
        (
            pat(),
            in_text(&entry("", "", "", false, &[])),
            vec!["a form that this tool does not know"],
        ),
        // It could not be asked: that is not agreement, even for a login
        // name that holds the address.
        (
            pat(),
            denied(),
            vec![
                "could not be asked whether it is theirs (HTTP 403)",
                "\"Pat Guest\" (i:0#.f|membership|pat.guest_fabrikam.example#ext#",
                "that is i:0#.f|membership|pat.guest@fabrikam.example",
            ],
        ),
        (
            pat(),
            odd,
            vec![
                "a form that this tool does not know",
                "correlation id: 00000000-0000-4000-8000-000000000032",
            ],
        ),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        site(&harness, PAT_MAIL, &[known]).await;
        search(&harness, PAT_MAIL, answer).await;
        let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
        let message = message(&error);
        for part in says {
            assert!(message.contains(part), "{part}: {message}");
        }
        assert_eq!(posts(&harness).await, [SEARCH]);
    }
}

/// A member who has never been to the site, as the search answered for one:
/// by the address that they sign in with, in any letter case, and without an
/// email.
#[tokio::test]
async fn somebody_whom_the_site_does_not_know_is_found_by_the_search() {
    let alex = "i:0#.f|membership|alex@contoso.example";
    let typed = "Alex@Contoso.example";
    let harness = ready().await;
    harness
        .on(TENANT, &by_login("alex@contoso.example"), list(&[]))
        .await;
    harness.on(TENANT, &by_email(typed), list(&[])).await;
    harness
        .on(TENANT, &by_email("alex@contoso.example"), list(&[]))
        .await;
    let found = entry(alex, "Alex Wilber", "", true, &[]);
    search(&harness, typed, in_text(&found)).await;
    let added = person(31, "Alex Wilber", alex, "");
    allow(&harness, alex, added).await;
    let loud = [&add(typed)[..], &["--verbose"]].concat();
    let run = harness.run(&loud).await.expect(0);
    let value = run.json();
    assert_eq!(value["results"]["check"], "verified");
    assert_eq!(
        value["results"]["plan"]["body"],
        json!({ "LoginName": alex })
    );
    let (effects, earlier) = plan_of(&value);
    assert!(effects.contains("Alex Wilber"), "{effects}");
    assert!(!effects.contains("guest"), "{effects}");
    assert!(
        earlier.contains("found by SharePoint's search for people"),
        "{earlier}"
    );
    assert!(
        earlier.contains("the site did not know the address"),
        "{earlier}"
    );
    // `EntityType` said "User"; that `EntityData` has no type is as seen.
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

/// Somebody new to the site has no number in the plan: the one in the answer
/// to the write has to be the one that the group then shows.
#[tokio::test]
async fn the_number_in_the_answer_has_to_be_the_one_in_the_group() {
    let alex = "i:0#.f|membership|alex@contoso.example";
    let typed = "alex@contoso.example";
    // The answer may give the number without the login name.
    for said in [person(31, "Alex Wilber", alex, ""), json!({ "Id": 31 })] {
        let harness = ready().await;
        harness.on(TENANT, &by_login(typed), list(&[])).await;
        harness.on(TENANT, &by_email(typed), list(&[])).await;
        let found = entry(alex, "Alex Wilber", "", true, &[]);
        search(&harness, typed, in_text(&found)).await;
        harness.first(TENANT, &members(), 2, list(&[])).await;
        let there = person(99, "Alex Wilber", alex, "");
        harness.on(TENANT, &members(), list(&[there])).await;
        let body = json!({ "LoginName": alex });
        harness
            .on_write(TENANT, &write(), &body, json_response(201, said))
            .await;
        let value = harness.run(&add(typed)).await.expect(4).json();
        assert_eq!(value["results"]["check"], "different");
        let reason = value["outcome"]["reasons"].to_string();
        assert!(
            reason.contains("in the group has the number 99, and not 31"),
            "{reason}"
        );
        assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    }
    // A number alone that the group confirms is enough; a number with another
    // kind is not, although the group shows the user under it.
    for (said, check) in [
        (json!({ "Id": 31 }), "verified"),
        (json!({ "Id": 31, "PrincipalType": 4 }), "different"),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &by_login(typed), list(&[])).await;
        harness.on(TENANT, &by_email(typed), list(&[])).await;
        let found = entry(alex, "Alex Wilber", "", true, &[]);
        search(&harness, typed, in_text(&found)).await;
        harness.first(TENANT, &members(), 2, list(&[])).await;
        let there = person(31, "Alex Wilber", alex, "");
        harness.on(TENANT, &members(), list(&[there])).await;
        let body = json!({ "LoginName": alex });
        harness
            .on_write(TENANT, &write(), &body, json_response(201, said))
            .await;
        let exit = if check == "verified" { 0 } else { 4 };
        let value = harness.run(&add(typed)).await.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
    }
}

/// A guest whose login name has neither form of a guest's is still called
/// one in the plan, when the search for people said so.
#[tokio::test]
async fn a_guest_by_what_the_search_says_is_called_a_guest_in_the_plan() {
    let login = "i:0#.f|membership|live.com#pat.guest@fabrikam.example";
    let harness = ready().await;
    harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
    harness.on(TENANT, &by_email(PAT_MAIL), list(&[])).await;
    let mut found = entry(login, "Pat Guest", PAT_MAIL, true, &[]);
    found["EntityData"]["PrincipalType"] = "GUEST_USER".into();
    search(&harness, PAT_MAIL, in_text(&found)).await;
    allow(&harness, login, person(31, "Pat Guest", login, PAT_MAIL)).await;
    let value = harness.run(&add(PAT_MAIL)).await.expect(0).json();
    assert_eq!(value["results"]["check"], "verified");
    let (effects, earlier) = plan_of(&value);
    assert!(
        effects.contains("This is a guest") && effects.contains("search for people says"),
        "{effects}"
    );
    assert!(earlier.contains("calls them a guest"), "{earlier}");
}

/// An older guest has their own address in the login name after
/// `urn:spo:guest#` (Observed on another tenant): that says whose it is, as
/// the form with `#ext#` does.
#[tokio::test]
async fn an_older_guest_is_found_by_their_own_address_too() {
    for start in ["urn%3aspo%3aguest#", "urn:spo:guest#"] {
        let login = format!("i:0#.f|membership|{start}{PAT_MAIL}");
        let old = person(13, "Pat Guest", &login, PAT_MAIL);
        let harness = ready().await;
        harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
        harness
            .on(
                TENANT,
                &by_email(PAT_MAIL),
                list(std::slice::from_ref(&old)),
            )
            .await;
        search(&harness, PAT_MAIL, in_text(&nobody(PAT_MAIL))).await;
        allow(&harness, &login, old).await;
        let value = harness.run(&add(PAT_MAIL)).await.expect(0).json();
        assert_eq!(value["results"]["check"], "verified");
        assert_eq!(
            value["results"]["plan"]["body"],
            json!({ "LoginName": login })
        );
        let (effects, earlier) = plan_of(&value);
        assert!(effects.contains("This is a guest"), "{effects}");
        assert!(
            earlier.contains("the login name holds the address as a guest's does"),
            "{earlier}"
        );
        // Somebody else's address after that start says nothing about this
        // one: the email that the site keeps is not enough.
        let login = format!("i:0#.f|membership|{start}other@fabrikam.example");
        let other = person(13, "Pat Guest", &login, PAT_MAIL);
        let harness = ready().await;
        harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
        harness
            .on(
                TENANT,
                &by_email(PAT_MAIL),
                list(std::slice::from_ref(&other)),
            )
            .await;
        search(&harness, PAT_MAIL, in_text(&nobody(PAT_MAIL))).await;
        harness.on(TENANT, &members(), list(&[])).await;
        let run = harness.run(&add(PAT_MAIL)).await.expect(1);
        assert!(
            run.stdout().contains("their login name does not hold it"),
            "{}",
            run.stdout()
        );
        assert_eq!(posts(&harness).await, [SEARCH]);
    }
}

/// The address of a mail-enabled security group: the search for people gave
/// `EntityType` `FormsRole` and no `PrincipalType` in `EntityData` (Observed,
/// as a person, on one tenant). The refusal says what it is in plain words,
/// `--verbose` has the word of the search, and the code is not that of
/// "nobody was found". The login name stays in the hint. No write is mounted.
#[tokio::test]
async fn the_address_of_a_group_is_refused_in_plain_words_with_a_code_of_its_own() {
    const MAIL: &str = "all.staff@contoso.example";
    let role = "c:0-.f|rolemanager|all.staff@contoso.example";
    for (login, plain) in [
        // The form of the login name says that it is a security group.
        (STAFF, "is not a user but a security group."),
        // Without that, only what the search calls it is known.
        (
            role,
            "is not a user but a group or role, which SharePoint's search calls FormsRole.",
        ),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        site(&harness, MAIL, &[]).await;
        let found = entry_of(login, "All Staff", MAIL, "FormsRole", "");
        search(&harness, MAIL, in_text(&found)).await;
        let loud = [&add(MAIL)[..], &["--verbose"]].concat();
        let run = harness.run(&loud).await.expect(1);
        let said = run.stderr();
        let error = run.json();
        assert_eq!(error["error"]["code"], "NotAPerson", "{error}");
        assert_eq!(error["error"]["status"], 0);
        let message = message(&error);
        assert!(
            message.starts_with("nothing was sent, because"),
            "{message}"
        );
        assert!(message.contains(plain), "{message}");
        let hint = format!("\"All Staff\" ({login})");
        assert!(message.contains(&hint), "{message}");
        assert!(
            message.contains("Give that login name if you mean it"),
            "{message}"
        );
        // The word itself is in the message only where nothing better is known.
        assert_eq!(message.contains("FormsRole"), login == role, "{message}");
        let word = "[verbose] SharePoint's search for people gave EntityType FormsRole";
        assert!(said.contains(word), "{said}");
        assert_eq!(posts(&harness).await, [SEARCH]);
    }
    // In the other place of the answer, it is said from where.
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[])).await;
    site(&harness, MAIL, &[]).await;
    let found = entry_of(STAFF, "All Staff", MAIL, "", "FormsRole");
    search(&harness, MAIL, in_text(&found)).await;
    let loud = [&add(MAIL)[..], &["--verbose"]].concat();
    let run = harness.run(&loud).await.expect(1);
    let word = "[verbose] SharePoint's search for people gave EntityData.PrincipalType FormsRole";
    assert!(run.stderr().contains(word), "{}", run.stderr());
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
    // Not resolved themselves, and each names somebody.
    let named = [
        json!({"Key": PAT, "DisplayText": "Pat Guest", "IsResolved": false}),
        json!({"Key": other, "DisplayText": "Pat G.", "IsResolved": false}),
    ];
    let alias = "i:0#.f|membership|pg@contoso.example";
    let mut word = nobody(PAT_MAIL);
    word["EntityData"] = json!({});
    word["MultipleMatches"][0]["EntityData"] = json!({});
    let nobody_says = vec![
        "nobody on the site signs in with the address pat.guest@fabrikam.example",
        "nobody there has it as their email",
        "search for people knows nobody by it",
        "does not prove",
    ];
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
        (
            entry(PAT_MAIL, "", "", false, &named),
            vec!["knows several by that address", "\"Pat G.\" (i:0#.f|"],
        ),
        // "Resolved", and another match beside it: that is several too.
        (
            entry(PAT, "Pat Guest", PAT_MAIL, true, &two[1..]),
            vec![
                "knows several by that address",
                "\"Pat Guest\" (i:0#.f|",
                "\"Pat G.\" (i:0#.f|",
            ],
        ),
        // Nobody, as it was seen: the typed text comes back once more among
        // the matches, and that is not a match.
        (nobody(PAT_MAIL), nobody_says.clone()),
        (word, nobody_says.clone()),
        (entry(PAT_MAIL, PAT_MAIL, "", false, &[]), nobody_says),
        (
            json!({"Key": PAT_MAIL, "IsResolved": false}),
            vec!["search for people knows nobody by it"],
        ),
        // "Resolved", and the key is no login name: that form was never
        // seen, and it is not "nobody".
        (
            json!({"Key": PAT_MAIL, "IsResolved": true, "EntityType": "User"}),
            vec!["a form that this tool does not know"],
        ),
        (
            entry("Pat Guest", "Pat Guest", PAT_MAIL, true, &[]),
            vec!["a form that this tool does not know"],
        ),
        // Not resolved, and it names one login name all the same: that is
        // somebody, and nothing says that it is who is meant.
        (
            entry(other, "Pat G.", "", false, &[]),
            vec![
                "did not settle on anybody for that address",
                "names \"Pat G.\" (i:0#.f|membership|pat.guest_fabrikam.example#ext#@adatum",
            ],
        ),
        (
            entry(PAT_MAIL, "", "", false, &named[1..]),
            vec!["did not settle on anybody", "names \"Pat G.\" (i:0#.f|"],
        ),
        // A login name below a match of a match is somebody too, however
        // deep: "nobody" on top does not hide it.
        (
            deep(nobody(PAT_MAIL), 3, entry(other, "Pat G.", "", true, &[])),
            { vec!["did not settle on anybody", "names \"Pat G.\" (i:0#.f|"] },
        ),
        (
            deep(
                entry(PAT, "Pat Guest", PAT_MAIL, true, &[]),
                4,
                entry(other, "Pat G.", "", false, &[]),
            ),
            vec!["knows several by that address", "\"Pat G.\" (i:0#.f|"],
        ),
        // The same login name once more among the matches is not another
        // one, and what it is said to be there counts: here a group.
        (
            entry(
                PAT,
                "Pat Guest",
                PAT_MAIL,
                true,
                &[entry_of(PAT, "Pat Guest", PAT_MAIL, "SecGroup", "")],
            ),
            vec!["is not a user but a security group", "\"Pat Guest\" (i:0#.f|"],
        ),
        (
            deep(
                entry(PAT, "Pat Guest", PAT_MAIL, true, &[]),
                2,
                entry_of(PAT, "Pat Guest", PAT_MAIL, "User", "SecurityGroup"),
            ),
            vec!["is not a user but a security group"],
        ),
        // Not resolved, and neither the typed text nor a login name comes
        // back: not the form in which "nobody" was seen.
        (
            entry("", "", "", false, &[]),
            vec!["a form that this tool does not know"],
        ),
        (
            entry("somebody else", "", "", false, &[]),
            vec!["a form that this tool does not know"],
        ),
        (
            entry(
                PAT_MAIL,
                "",
                "",
                false,
                &[json!({"Key": "somebody else", "IsResolved": false})],
            ),
            vec!["a form that this tool does not know"],
        ),
        // The typed text in other letters is the typed text.
        (
            entry(&PAT_MAIL.to_uppercase(), "", "", false, &[]),
            vec!["search for people knows nobody by it"],
        ),
        // A group, as the search may have one.
        (
            staff_found(PAT_MAIL),
            vec![
                "is not a user but a security group",
                "\"All Staff\" (c:0t.c|tenant|",
            ],
        ),
        // The login name looks like a person's, and the search says that it
        // is something else, in one of its two places or in the other.
        (
            entry_of(PAT, "Pat Guest", PAT_MAIL, "SecGroup", "User"),
            vec!["is not a user but a security group", "\"Pat Guest\" (i:0#.f|"],
        ),
        (
            entry_of(PAT, "Pat Guest", PAT_MAIL, "User", "SecurityGroup"),
            vec!["is not a user but a security group"],
        ),
        (
            entry_of(PAT, "Pat Guest", PAT_MAIL, "", "UNVALIDATED_EMAIL_ADDRESS"),
            vec!["is not a user but something that SharePoint's search calls UNVALIDATED_EMAIL_ADDRESS"],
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
        for part in &says {
            assert!(message.contains(part), "{part}: {message}");
        }
        // A script can tell "nobody" from "it is no person", and both from
        // an answer that did not settle on anybody.
        let code = if says.contains(&"search for people knows nobody by it") {
            "PersonNotFound"
        } else if says.iter().any(|part| part.contains("is not a user but") || *part == "not one person") {
            "NotAPerson"
        } else {
            "CommandFailed"
        };
        assert_eq!(error["error"]["code"], code, "{message}");
        assert_eq!(error["error"]["status"], 0, "{message}");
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

/// An answer in a form that is not known is not "nobody", and no reason to
/// send a login name that was made from the address: somebody may be named in
/// it. A part in another form than expected is not a part that is missing.
#[tokio::test]
async fn an_answer_in_an_unknown_form_sends_nothing() {
    let odd = |body: Value| json_response(200, body);
    let found = || entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    let with = |name: &str, part: Value| {
        let mut entry = found();
        entry[name] = part;
        in_text(&entry)
    };
    let mut no_flag = found();
    no_flag.as_object_mut().unwrap().remove("IsResolved");
    for answer in [
        odd(json!({"value": "<html>"})),
        odd(json!({"value": "[]"})),
        odd(json!({"value": null})),
        odd(json!({"value": 5})),
        odd(json!({"people": []})),
        in_text(&no_flag),
        with("IsResolved", "yes".into()),
        with("IsResolved", Value::Null),
        with("MultipleMatches", "none".into()),
        with("MultipleMatches", json!({})),
        with("MultipleMatches", json!(["x"])),
        with("MultipleMatches", json!([{"Key": 5, "IsResolved": true}])),
        // An entry beside it is read as strictly as the entry itself.
        with("MultipleMatches", json!([{"Key": PAT}])),
        with("MultipleMatches", json!([{"IsResolved": false}])),
        with("MultipleMatches", json!([{"Key": PAT, "IsResolved": "no"}])),
        with(
            "MultipleMatches",
            json!([{"Key": null, "IsResolved": false}]),
        ),
        with(
            "MultipleMatches",
            json!([{"Key": PAT, "IsResolved": true, "EntityData": 5}]),
        ),
        with("Key", Value::Null),
        // Below a match, as far down as it is followed.
        in_text(&deep(found(), 4, json!({"Key": PAT}))),
        in_text(&deep(found(), 3, json!({"Key": 5, "IsResolved": true}))),
        // Further down than is followed, and more than are read: not read
        // in part.
        in_text(&deep(found(), 5, found())),
        in_text(&deep(nobody(PAT_MAIL), 5, nobody(PAT_MAIL))),
        with("MultipleMatches", Value::Array(vec![found(); 101])),
        with("Key", 5.into()),
        with("EntityData", "User".into()),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        site(&harness, PAT_MAIL, &[]).await;
        let id = "00000000-0000-4000-8000-000000000032";
        search(
            &harness,
            PAT_MAIL,
            answer.insert_header("sprequestguid", id),
        )
        .await;
        let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
        let message = message(&error);
        for part in [
            "nothing was sent",
            "a form that this tool does not know",
            "correlation id: 00000000-0000-4000-8000-000000000032",
        ] {
            assert!(message.contains(part), "{part}: {message}");
        }
        // Said once, and at the start.
        assert!(
            message.starts_with("nothing was sent, because"),
            "{message}"
        );
        assert_eq!(message.matches("nothing was sent").count(), 1, "{message}");
        assert_eq!(error["error"]["correlationId"], id);
        assert_eq!(posts(&harness).await, [SEARCH]);
    }
    // The same for the people of the site. Every part that is used has to
    // have its form, in every row: one that does not is not left out beside
    // one that does.
    let with = |name: &str, part: Value| {
        let mut row = pat();
        row[name] = part;
        row
    };
    let without = |name: &str| {
        let mut row = pat();
        row.as_object_mut().unwrap().remove(name);
        row
    };
    let signs_in = |mut row: Value| {
        row["LoginName"] = format!("i:0#.f|membership|{PAT_MAIL}").into();
        row
    };
    // Somebody else than was asked for: the filter was not applied.
    let loose = person(
        16,
        "Somebody Else",
        "i:0#.f|membership|x@contoso.example",
        "x@contoso.example",
    );
    for (by_name, by_mail) in [
        (vec![signs_in(with("PrincipalType", "User".into()))], vec![]),
        (vec![signs_in(with("Id", "13".into()))], vec![]),
        (vec![signs_in(without("Id"))], vec![]),
        (vec![signs_in(with("Email", 5.into()))], vec![]),
        (vec![loose.clone()], vec![]),
        (vec![], vec![with("PrincipalType", "User".into())]),
        (vec![], vec![with("PrincipalType", Value::Null)]),
        (vec![], vec![with("Id", "13".into())]),
        (vec![], vec![with("Id", Value::Null)]),
        (vec![], vec![with("LoginName", 5.into())]),
        (vec![], vec![without("LoginName")]),
        (vec![], vec![pat(), with("Id", "14".into())]),
        (vec![], vec![pat(), with("Email", json!([PAT_MAIL]))]),
        (vec![], vec![pat(), without("Email")]),
        (vec![], vec![pat(), loose]),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        harness
            .on(TENANT, &by_login(PAT_MAIL), list(&by_name))
            .await;
        harness
            .on(TENANT, &by_email(PAT_MAIL), list(&by_mail))
            .await;
        let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
        let message = message(&error);
        // Either the row is refused when the list is read, or here.
        assert!(
            message.contains("the people of the site has a form that this tool does not know")
                || message.contains("the people of the site could not all be read"),
            "{message}"
        );
        assert!(message.contains("nothing was sent"), "{message}");
        assert_eq!(harness.written(TENANT).await, 0);
        assert!(posts(&harness).await.is_empty());
    }
}

/// What the site says somebody is counts, and not only how the login name
/// begins. Nothing is sent.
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
             not a user but a security group",
            false,
        ),
        (
            vec![],
            vec![odd],
            "the site says that \"Pat Guest\" (i:0#.f|membership|pat.guest_fabrikam.example#ext#\
             @contoso.example) is not a user but a security group",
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
            search(&harness, PAT_MAIL, in_text(&nobody(PAT_MAIL))).await;
        }
        let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
        let message = message(&error);
        assert!(message.contains(says), "{message}");
        assert!(!posts(&harness).await.contains(&write()));
    }
}

/// Where nothing says what kind of principal somebody is, the person is
/// taken, and the plan says "not said".
#[tokio::test]
async fn a_kind_that_is_not_said_is_shown_as_not_said() {
    let mut bare = pat();
    bare.as_object_mut().unwrap().remove("PrincipalType");
    let mut found = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    found["EntityType"] = "".into();
    let dry = [&add(PAT_MAIL)[..], &["--dry-run"]].concat();
    for (with_email, searched, unsaid) in [
        (vec![bare], nobody(PAT_MAIL), true),
        (vec![], found, true),
        // As it was seen for a member: `User`, and no type in `EntityData`.
        (vec![], entry(PAT, "Pat Guest", "", true, &[]), false),
        (vec![pat()], nobody(PAT_MAIL), false),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        site(&harness, PAT_MAIL, &with_email).await;
        search(&harness, PAT_MAIL, in_text(&searched)).await;
        let value = harness.run(&dry).await.expect(0).json();
        let (_, earlier) = plan_of(&value);
        let says = earlier.contains("what kind of principal this is was not said");
        assert_eq!(says, unsaid, "{earlier}");
        assert_eq!(posts(&harness).await, [SEARCH]);
    }
}

/// If the site refuses to be asked by email, the search is asked, and the
/// plan, `--verbose` and an error say that the site could not be asked: that
/// is not "the site does not know them". What it answers is compared again.
#[tokio::test]
async fn a_site_that_cannot_be_searched_by_email_leaves_it_to_the_search() {
    let refusal = || {
        sharepoint_error(
            400,
            "-1, Microsoft.SharePoint.Client.InvalidClientQueryException",
        )
    };
    for (by_mail, refused) in [(refusal(), true), (list(&[]), false)] {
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
    search(&harness, PAT_MAIL, in_text(&nobody(PAT_MAIL))).await;
    let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
    let text = message(&error);
    assert!(
        text.contains("the site could not be asked by email"),
        "{text}"
    );
    assert!(!text.contains("as their email"), "{text}");
    // Whether the site knows the address is not known, so this is not "nobody found".
    assert_eq!(error["error"]["code"], "CommandFailed", "{error}");
    assert_eq!(text.matches("nothing was sent").count(), 1, "{text}");
    // Another refusal of that question stops the command.
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[])).await;
    harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
    harness.on(TENANT, &by_email(PAT_MAIL), denied()).await;
    let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
    assert!(message(&error).contains("nothing was sent"));
    assert_eq!(harness.written(TENANT).await, 0);
}

/// If SharePoint refuses the question to the search for people, and nothing
/// at all was found, the command does what it did before anybody was looked
/// up: it sends the login name of whoever signs in with the address, says so,
/// and SharePoint answers.
#[tokio::test]
async fn without_the_search_the_login_name_is_made_from_the_address() {
    let derived = "i:0#.f|membership|pat.guest@fabrikam.example";
    let member = person(21, "Pat Member", derived, PAT_MAIL);
    let refused =
        |status| sharepoint_error(status, "-2147024891, System.UnauthorizedAccessException");
    for status in [400, 403] {
        let harness = ready().await;
        site(&harness, PAT_MAIL, &[]).await;
        search(&harness, PAT_MAIL, refused(status)).await;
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
            &format!("could not be asked (HTTP {status})"),
            "the site did not know the address",
            "The login name is made from the address",
        ] {
            assert!(earlier.contains(part), "{part}: {earlier}");
        }
        // No id of an answer is in what an approval covers.
        assert!(!earlier.contains("00000000-0000-4000-8000-000000000032"));
        assert!(run
            .stderr()
            .contains("[verbose] nobody was found, and nobody was ruled out"));
        assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    }
    // SharePoint knows nobody who signs in with it: its own answer, as before.
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[])).await;
    site(&harness, PAT_MAIL, &[]).await;
    search(&harness, PAT_MAIL, refused(403)).await;
    let unknown = sharepoint_error(404, "-2130575276, Microsoft.SharePoint.SPException");
    let body = json!({ "LoginName": derived });
    harness.on_write(TENANT, &write(), &body, unknown).await;
    let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
    assert_eq!(error["error"]["code"], "PersonNotFound");
    assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    // Neither the site by email nor the search could be asked.
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[])).await;
    harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
    harness.on(TENANT, &by_email(PAT_MAIL), refused(400)).await;
    search(&harness, PAT_MAIL, refused(403)).await;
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
    let (_, first) = plan_for(pat(), nobody(PAT_MAIL)).await;
    assert_eq!(first["body"]["LoginName"], PAT);
    let other = "i:0#.f|membership|pat.guest_fabrikam.example#ext#@adatum.example";
    let mut digests = vec![first["digest"].clone()];
    for (known, searched) in [
        // Another login name, another number, another name, another way.
        (person(13, "Pat Guest", other, PAT_MAIL), nobody(PAT_MAIL)),
        (person(99, "Pat Guest", PAT, PAT_MAIL), nobody(PAT_MAIL)),
        (person(13, "Somebody", PAT, PAT_MAIL), nobody(PAT_MAIL)),
        (pat(), entry(PAT, "Pat Guest", "", true, &[])),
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

/// SharePoint gives every answer an id of its own. Two answers that say the
/// same are the same for an approval: the digest of a plan is good for the
/// next run, and the look before the write does not stop it.
#[tokio::test]
async fn the_id_of_an_answer_is_no_part_of_what_is_approved() {
    let derived = "i:0#.f|membership|pat.guest@fabrikam.example";
    let ids = [
        "00000000-0000-4000-8000-0000000000a1",
        "00000000-0000-4000-8000-0000000000a2",
        "00000000-0000-4000-8000-0000000000a3",
    ];
    let found = entry(PAT, "Pat Guest", "", true, &[]);
    let refusal = json!({"odata.error": {"code": "-2147024891, System.UnauthorizedAccessException",
        "message": {"lang": "en-US", "value": "Access denied."}}});
    for (answer, known, login, added) in [
        (in_text(&found), vec![], PAT, pat()),
        (in_text(&nobody(PAT_MAIL)), vec![pat()], PAT, pat()),
        (
            json_response(403, refusal),
            vec![],
            derived,
            person(21, "Pat Member", derived, PAT_MAIL),
        ),
    ] {
        let numbered = |id: &str| {
            answer
                .clone()
                .insert_header("sprequestguid", id)
                .insert_header("request-id", id)
        };
        // The plan, with the first id.
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        site(&harness, PAT_MAIL, &known).await;
        search(&harness, PAT_MAIL, numbered(ids[0])).await;
        let dry = [&add(PAT_MAIL)[..], &["--dry-run"]].concat();
        let plan = harness.run(&dry).await.expect(0).json()["results"]["plan"].clone();
        assert!(!plan.to_string().contains("0000000000a1"), "{plan}");
        // Another run: the answers have the second id, and then the third.
        let harness = ready().await;
        site(&harness, PAT_MAIL, &known).await;
        search_first(&harness, numbered(ids[1])).await;
        search(&harness, PAT_MAIL, numbered(ids[2])).await;
        allow(&harness, login, added).await;
        let digest = plan["digest"].as_str().unwrap();
        let approved = [&add(PAT_MAIL)[..], &["--expect-digest", digest]].concat();
        let value = harness.run(&approved).await.expect(0).json();
        assert_eq!(value["results"]["check"], "verified");
        assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    }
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
        (denied(), "could not be looked up again"),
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
        search(&harness, PAT_MAIL, in_text(&nobody(PAT_MAIL))).await;
        harness.first(TENANT, &members(), 2, list(&[])).await;
        // Without an email: with it, the look before the write would stop.
        let renumbered = person(99, "Pat Guest", PAT, "");
        harness.on(TENANT, &members(), list(&[renumbered])).await;
        let body = json!({ "LoginName": PAT });
        harness.on_write(TENANT, &write(), &body, answer).await;
        let value = harness.run(&add(PAT_MAIL)).await.expect(4).json();
        assert_eq!(value["results"]["check"], check);
        let reason = value["outcome"]["reasons"].to_string();
        assert!(
            reason.contains("in the group has the number 99, and not 13"),
            "{reason}"
        );
        assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    }
}

/// A member of the group who has the address as their email, under another
/// login name, stops the command before anybody is looked up, whatever would
/// be found: put back as it was before addresses were looked up. Somebody who
/// is in the group under the login name that was found is not added again.
#[tokio::test]
async fn whoever_is_in_the_group_already_is_not_added_again() {
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[pat()])).await;
    let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
    let text = message(&error);
    assert!(
        text.contains(
            "that address is the email of a member with another login name, \"Pat Guest\""
        ),
        "{text}"
    );
    let asked = harness.asked(TENANT).await;
    assert!(!asked.iter().any(|target| target.contains("siteusers")));
    assert_eq!(harness.written(TENANT).await, 0);
    // In the group without an email there, and found on the site.
    let harness = ready().await;
    let in_group = person(13, "Pat Guest", PAT, "");
    harness.on(TENANT, &members(), list(&[in_group])).await;
    site(&harness, PAT_MAIL, &[pat()]).await;
    search(&harness, PAT_MAIL, in_text(&nobody(PAT_MAIL))).await;
    let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
    assert_eq!(error["error"]["code"], "AlreadyExists");
    assert!(message(&error).contains("\"Pat Guest\" (i:0#.f|"));
    assert_eq!(posts(&harness).await, [SEARCH]);
    // It is so when the login name is made from the address as well.
    let harness = ready().await;
    harness.first(TENANT, &members(), 1, list(&[])).await;
    harness.on(TENANT, &members(), list(&[pat()])).await;
    site(&harness, PAT_MAIL, &[]).await;
    search(&harness, PAT_MAIL, denied()).await;
    let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
    let text = message(&error);
    assert!(
        text.contains("the email of a member with another login name"),
        "{text}"
    );
    assert!(!posts(&harness).await.contains(&write()));
}

/// Matches are followed as far down as four levels, and a hundred are read:
/// that much is still an answer.
#[tokio::test]
async fn matches_are_read_at_every_depth_that_is_followed() {
    let found = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    let mut many = found.clone();
    many["MultipleMatches"] = Value::Array(vec![found.clone(); 100]);
    for answer in [deep(found.clone(), 4, found.clone()), many] {
        let harness = ready().await;
        site(&harness, PAT_MAIL, &[]).await;
        search(&harness, PAT_MAIL, in_text(&answer)).await;
        allow(&harness, PAT, pat()).await;
        let value = harness.run(&add(PAT_MAIL)).await.expect(0).json();
        assert_eq!(value["results"]["check"], "verified");
        assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    }
}

/// Whoever is in the group may not have the number of the person who was
/// found under another login name, their login name under another number, or
/// both as another kind of principal: when the plan is made, and when the
/// group is read again before the write. No write is mounted.
#[tokio::test]
async fn nothing_in_the_group_may_say_that_it_is_somebody_else() {
    let other = "i:0#.f|membership|somebody@contoso.example";
    let mut group = person(13, "Pat Guest", PAT, "");
    group["PrincipalType"] = 4.into();
    let cases = [
        (
            person(13, "Somebody", other, "somebody@contoso.example"),
            "the one with the number 13 in the group has the login name \
             i:0#.f|membership|somebody@contoso.example, and not i:0#.f|membership|pat.guest_",
        ),
        (
            person(99, "Pat Guest", PAT, ""),
            "in the group has the number 99, and not 13",
        ),
        (
            group,
            "is said to be of the kind \"security group\" in the group, and of the kind \
             \"user\" where they were looked up",
        ),
    ];
    for (member, says) in &cases {
        for at_planning in [true, false] {
            let harness = ready().await;
            if !at_planning {
                harness.first(TENANT, &members(), 1, list(&[])).await;
            }
            let there = list(std::slice::from_ref(member));
            harness.on(TENANT, &members(), there).await;
            site(&harness, PAT_MAIL, &[pat()]).await;
            search(&harness, PAT_MAIL, in_text(&nobody(PAT_MAIL))).await;
            let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
            // Not "is in the group already": that is not known.
            assert_eq!(error["error"]["code"], "CommandFailed", "{error}");
            let message = message(&error);
            assert!(message.contains("nothing was sent"), "{message}");
            assert!(message.contains(says), "{says}: {message}");
            assert!(message.contains("it is not plain who that is"), "{message}");
            let searches = if at_planning { 1 } else { 2 };
            assert_eq!(posts(&harness).await, vec![SEARCH; searches]);
        }
    }
}

/// The site is asked for an email in two spellings. A row of the second
/// answer is left out as the same one only if its kind is the same too.
#[tokio::test]
async fn the_same_row_as_another_kind_is_not_left_out() {
    let typed = "Pat.Guest@Fabrikam.example";
    let mut group = pat();
    group["PrincipalType"] = 4.into();
    let renumbered = person(99, "Pat Guest", PAT, PAT_MAIL);
    for (second, says) in [
        (
            group,
            "is said to be of the kind \"security group\" in a second answer",
        ),
        (
            renumbered,
            "in a second answer has the number 99, and not 13",
        ),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
        harness.on(TENANT, &by_email(typed), list(&[pat()])).await;
        harness
            .on(TENANT, &by_email(PAT_MAIL), list(&[second]))
            .await;
        let error = harness.run(&add(typed)).await.expect(1).json();
        let message = message(&error);
        assert!(
            message.contains("the site does not say clearly whose email that address is"),
            "{message}"
        );
        assert!(message.contains(says), "{says}: {message}");
        assert!(posts(&harness).await.is_empty());
    }
}

/// What the search for people called a user is kept for the plan. If the
/// group then shows that login name as something else, when the plan is
/// made, before the write or after it, that is not the one who was found.
#[tokio::test]
async fn what_the_search_called_a_user_is_not_taken_for_a_group_later() {
    let found = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    let mut group = person(13, "Pat Guest", PAT, "");
    group["PrincipalType"] = 4.into();
    let says = "is said to be of the kind \"security group\" in the group, and of the kind \
                \"user\" where they were looked up";
    // When the plan is made, and when the group is read again.
    for first in [0, 1] {
        let harness = ready().await;
        if first > 0 {
            harness.first(TENANT, &members(), first, list(&[])).await;
        }
        let there = list(std::slice::from_ref(&group));
        harness.on(TENANT, &members(), there).await;
        site(&harness, PAT_MAIL, &[]).await;
        search(&harness, PAT_MAIL, in_text(&found)).await;
        let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
        assert_eq!(error["error"]["code"], "CommandFailed", "{error}");
        let message = message(&error);
        assert!(message.contains(says), "{message}");
        assert!(!posts(&harness).await.contains(&write()));
    }
    // Afterwards: sent once, and not verified.
    for (answer, check) in [
        // The answer names the user, and the read afterwards does not.
        (
            json_response(201, person(13, "Pat Guest", PAT, "")),
            "different",
        ),
        (ResponseTemplate::new(503), "unverified"),
    ] {
        let harness = ready().await;
        site(&harness, PAT_MAIL, &[]).await;
        search(&harness, PAT_MAIL, in_text(&found)).await;
        harness.first(TENANT, &members(), 2, list(&[])).await;
        let there = list(std::slice::from_ref(&group));
        harness.on(TENANT, &members(), there).await;
        let body = json!({ "LoginName": PAT });
        harness.on_write(TENANT, &write(), &body, answer).await;
        let value = harness.run(&add(PAT_MAIL)).await.expect(4).json();
        assert_eq!(value["results"]["check"], check);
        let reason = value["outcome"]["reasons"]
            .to_string()
            .replace("\\\"", "\"");
        assert!(reason.contains(says), "{reason}");
        assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    }
}

/// The site is asked for an email in two spellings. If it refuses the second
/// after it answered the first, the answer is not whole: somebody found by
/// the first is not taken, and with nobody found the site counts as not asked.
#[tokio::test]
async fn a_refusal_of_the_second_spelling_leaves_the_email_unasked() {
    let typed = "Pat.Guest@Fabrikam.example";
    let refusal = || {
        sharepoint_error(
            400,
            "-1, Microsoft.SharePoint.Client.InvalidClientQueryException",
        )
    };
    // Somebody was found by the first spelling: nothing is sent.
    let harness = ready().await;
    harness.on(TENANT, &members(), list(&[])).await;
    harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
    let mut as_typed = pat();
    as_typed["Email"] = typed.into();
    harness
        .on(TENANT, &by_email(typed), list(&[as_typed]))
        .await;
    harness.on(TENANT, &by_email(PAT_MAIL), refusal()).await;
    let error = harness.run(&add(typed)).await.expect(1).json();
    let text = message(&error);
    assert!(text.contains("nothing was sent"), "{text}");
    assert!(
        text.contains("refused the other (HTTP 400)") && text.contains("\"Pat Guest\" (i:0#.f|"),
        "{text}"
    );
    assert!(posts(&harness).await.is_empty());
    // Nobody was found by the first: the plan says that the site could not
    // be asked, and not that it did not know the address.
    let harness = ready().await;
    harness.on(TENANT, &by_login(PAT_MAIL), list(&[])).await;
    harness.on(TENANT, &by_email(typed), list(&[])).await;
    harness.on(TENANT, &by_email(PAT_MAIL), refusal()).await;
    let found = entry(PAT, "Pat Guest", PAT_MAIL, true, &[]);
    search(&harness, typed, in_text(&found)).await;
    allow(&harness, PAT, pat()).await;
    let value = harness.run(&add(typed)).await.expect(0).json();
    let (_, earlier) = plan_of(&value);
    assert!(
        earlier.contains("the site could not be asked by email"),
        "{earlier}"
    );
    assert!(
        !earlier.contains("the site did not know the address"),
        "{earlier}"
    );
}

/// Letter case does not matter in a login name: the same one in other
/// letters among the matches is one principal, and is named once.
#[tokio::test]
async fn a_login_name_in_other_letters_is_the_same_one() {
    let other = "i:0#.f|membership|pat.guest_fabrikam.example#ext#@adatum.example";
    let loud = other.to_uppercase();
    let unsettled =
        |login: &str| json!({"Key": login, "DisplayText": "Pat G.", "IsResolved": false});
    for (answer, says) in [
        (
            entry(
                PAT_MAIL,
                "",
                "",
                false,
                &[unsettled(other), unsettled(&loud)],
            ),
            "did not settle on anybody for that address, and names",
        ),
        (
            entry(
                PAT,
                "Pat Guest",
                PAT_MAIL,
                true,
                &[unsettled(other), unsettled(&loud)],
            ),
            "knows several by that address",
        ),
    ] {
        let harness = ready().await;
        harness.on(TENANT, &members(), list(&[])).await;
        site(&harness, PAT_MAIL, &[]).await;
        search(&harness, PAT_MAIL, in_text(&answer)).await;
        let error = harness.run(&add(PAT_MAIL)).await.expect(1).json();
        let message = message(&error);
        assert!(message.contains(says), "{message}");
        let times = message
            .to_lowercase()
            .matches("#ext#@adatum.example")
            .count();
        assert_eq!(times, 1, "{message}");
    }
}

/// What SharePoint answers to the request itself has to be whom the plan
/// named too: its number and its kind, and not only its login name. If it
/// is not, the write is `different`, whatever is read afterwards.
#[tokio::test]
async fn the_answer_to_the_write_has_to_be_whom_the_plan_named() {
    let mut group = person(99, "Pat Guest", PAT, "");
    group["PrincipalType"] = 4.into();
    let mut as_group = person(13, "Pat Guest", PAT, "");
    as_group["PrincipalType"] = 4.into();
    for (said, why) in [
        (
            group,
            "in SharePoint's answer has the number 99, and not 13",
        ),
        (
            as_group,
            "is said to be of the kind \"security group\" in SharePoint's answer",
        ),
    ] {
        let harness = ready().await;
        site(&harness, PAT_MAIL, &[pat()]).await;
        search(&harness, PAT_MAIL, in_text(&nobody(PAT_MAIL))).await;
        harness.first(TENANT, &members(), 2, list(&[])).await;
        // The read afterwards shows the user who was planned.
        let there = person(13, "Pat Guest", PAT, "");
        harness.on(TENANT, &members(), list(&[there])).await;
        let body = json!({ "LoginName": PAT });
        let answer = json_response(201, said);
        harness.on_write(TENANT, &write(), &body, answer).await;
        let value = harness.run(&add(PAT_MAIL)).await.expect(4).json();
        assert_eq!(value["results"]["check"], "different");
        let reason = value["outcome"]["reasons"]
            .to_string()
            .replace("\\\"", "\"");
        assert!(reason.contains(why), "{reason}");
        assert_eq!(posts(&harness).await, [SEARCH, SEARCH, &write()]);
    }
}
