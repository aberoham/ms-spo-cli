//! `access people`, whole, against mock hosts: who Microsoft Graph says is
//! in the groups of the directory that have access to a site.

mod support;

use ms_spo_cli::model::access::Assignment;
use ms_spo_cli::model::group::Member;
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::matchers::{header, method};
use wiremock::Mock;

const API: &str = "/sites/finance/_api/web";
const ARGS: [&str; 4] = ["access", "people", "/sites/finance", "--json"];

/// The id of a made-up group.
fn id(number: u32) -> String {
    format!("00000000-0000-4000-8000-0000000008{number:02}")
}

fn security(number: u32) -> String {
    format!("c:0t.c|tenant|{}", id(number))
}

fn team(number: u32) -> String {
    format!("c:0o.c|federateddirectoryclaimprovider|{}", id(number))
}

fn given(principal: u32, title: &str, login: &str, kind: u32, role: &str) -> Value {
    json!({"PrincipalId": principal,
           "Member": {"Id": principal, "Title": title, "LoginName": login, "PrincipalType": kind},
           "RoleDefinitionBindings": [{"Id": 2, "Name": role, "RoleTypeKind": 2}]})
}

fn values(values: &[Value]) -> Value {
    json!({ "value": values })
}

/// A list of SharePoint's that says how many entries it has.
fn counted(values: &[Value]) -> Value {
    json!({"odata.count": values.len(), "value": values})
}

fn named(number: u32, name: &str, visibility: Value) -> Value {
    json!({"id": id(number), "displayName": name, "visibility": visibility})
}

fn nested(number: u32, name: &str) -> Value {
    json!({"@odata.type": "#microsoft.graph.group", "id": id(number), "displayName": name,
           "mail": null})
}

/// A site where these were given a role, with these administrators besides
/// Alex, for a sign-in with this scope for Graph.
async fn site(scope: &str, on_the_site: &[Value], admins: &[Value]) -> Harness {
    site_with(scope, on_the_site, admins, counted).await
}

/// The same, with the lists of SharePoint made by `list`: with their total,
/// or without.
async fn site_with(
    scope: &str,
    on_the_site: &[Value],
    admins: &[Value],
    list: fn(&[Value]) -> Value,
) -> Harness {
    let harness = Harness::signed_in(Access::Read).await;
    harness.store_sign_in(Access::Read, scope);
    let select = Assignment::SELECT.replace('/', "%2F");
    let target =
        format!("{API}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings");
    harness.json(TENANT, &target, list(on_the_site)).await;
    let alex = json!({"Id": 1, "Title": "Alex Wilber", "Email": ALEX, "PrincipalType": 1,
                      "LoginName": format!("i:0#.f|membership|{ALEX}"), "IsSiteAdmin": true});
    let admins = [&[alex][..], admins].concat();
    let target = format!(
        "{API}/siteusers?$select={}&$filter=IsSiteAdmin%20eq%20true",
        Member::SELECT
    );
    harness.json(TENANT, &target, list(&admins)).await;
    let target = format!("{API}/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin");
    let me = json!({"Id": 1, "IsSiteAdmin": true});
    harness.json(TENANT, &target, me).await;
    harness
}

/// The same, for a sign-in that may look inside, with one group that may
/// read the site.
async fn site_of_sales() -> Harness {
    let sales = [given(8, "Sales", &security(1), 4, "Read")];
    site(&directory_scope(Access::Read), &sales, &[]).await
}

async fn members(harness: &Harness, number: u32, people: &[Value]) {
    let target = directory_people(&id(number), "members");
    harness
        .json(GRAPH, &target, directory_listing(people))
        .await;
}

/// Name, kind, account, the group and what leads to them inside it.
fn listed(answer: &Value) -> Vec<String> {
    answer["results"]["people"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| {
            format!(
                "{} | {} | {} | {} {} {}",
                one["displayName"].as_str().unwrap_or("-"),
                one["kind"].as_str().unwrap(),
                one["accountEnabled"],
                one["group"].as_str().unwrap(),
                one["part"].as_str().unwrap(),
                one["nestedIn"]
            )
        })
        .collect()
}

#[tokio::test]
async fn everybody_in_the_groups_of_a_site_is_listed_with_the_group_that_lets_them_in() {
    let pat = "pat_fabrikam.example#EXT#@contoso.onmicrosoft.com";
    let on_the_site = [
        given(8, "Sales", &security(1), 4, "Read"),
        given(5, "Finance Owners", "Finance Owners", 8, "Full Control"),
        // A link, and a person, are nobody's group.
        given(
            11,
            "Sam",
            "i:0#.f|membership|sam@contoso.example",
            1,
            "Read",
        ),
        given(7, "Everyone", "c:0(.s|true", 4, "Read"),
        // Nor is a claim for all users, older ones included: it is not a
        // group of the directory, and nothing is asked about it.
        given(13, "All Users (windows)", "c:0!.s|windows", 4, "Read"),
        given(
            14,
            "Everyone except external users",
            "c:0-.f|rolemanager|spo-grid-all-users/00000000-0000-4000-8000-000000000002",
            4,
            "Read",
        ),
    ];
    let owners = json!({"Id": 9, "Title": "Finance team Owners", "PrincipalType": 4,
                        "LoginName": format!("{}_o", team(3)), "IsSiteAdmin": true});
    let harness = site(&directory_scope(Access::Read), &on_the_site, &[owners]).await;
    let in_owners = json!({"Id": 10, "Title": "Finance team Members", "LoginName": team(3),
                           "PrincipalType": 4});
    let target = format!("{API}/sitegroups(5)/users?$select={}", Member::SELECT);
    harness.json(TENANT, &target, counted(&[in_owners])).await;

    // The group was renamed in the directory since it was given the role.
    harness
        .json(
            GRAPH,
            &directory_group(&id(1)),
            named(1, "Sales EMEA", Value::Null),
        )
        .await;
    let mut gone = directory_user(2, "Pat", pat, true);
    gone["accountEnabled"] = false.into();
    gone["mail"] = "pat@fabrikam.example".into();
    let sales = [
        directory_user(1, "Kim", "kim@contoso.example", false),
        gone,
        nested(2, "Contractors"),
        json!({"@odata.type": "#microsoft.graph.device", "id": id(90), "displayName": "PC"}),
    ];
    // The header that Microsoft documents for `$select` on this list.
    Mock::given(method("GET"))
        .and(Exactly(directory_people(&id(1), "members")))
        .and(header("ConsistencyLevel", "eventual"))
        .respond_with(json_response(200, directory_listing(&sales)))
        .mount(harness.server(GRAPH))
        .await;
    harness
        .json(
            GRAPH,
            &directory_group(&id(2)),
            named(2, "Contractors", Value::Null),
        )
        .await;
    let sam = directory_user(
        3,
        "Sam",
        "sam_adatum.example#EXT#@contoso.onmicrosoft.com",
        true,
    );
    // Kim is in both, and is listed once for the group.
    let kim = directory_user(1, "Kim", "kim@contoso.example", false);
    members(&harness, 2, &[sam, kim.clone()]).await;
    let private = || named(3, "Finance team", "Private".into());
    harness
        .json(GRAPH, &directory_group(&id(3)), private())
        .await;
    members(&harness, 3, &[kim]).await;
    let target = directory_people(&id(3), "owners");
    let alex = directory_user(4, "Alex Wilber", ALEX, false);
    harness
        .json(GRAPH, &target, directory_listing(&[alex]))
        .await;

    let answer = harness.run(&ARGS).await.expect(0).json();
    assert_eq!(
        listed(&answer),
        [
            "Kim | member | true | Finance team Members members []",
            "Alex Wilber | member | true | Finance team Owners owners []",
            "Kim | member | true | Sales members []",
            "Pat | guest | false | Sales members []",
            "Sam | guest | true | Sales members [\"Contractors\"]",
        ],
        "{answer:#}"
    );
    let people = &answer["results"]["people"];
    assert_eq!(people[0]["ways"][0]["how"], "group Finance Owners");
    assert_eq!(people[0]["roles"], json!(["Full Control"]));
    assert_eq!(people[1]["ways"][0]["how"], "site admin");
    assert_eq!(people[3]["mail"], "pat@fabrikam.example");
    assert_eq!(people[3]["userPrincipalName"], pat);
    assert_eq!(people[3]["directoryName"], "Sales EMEA");
    assert_eq!(people[3]["ways"][0]["how"], "direct");
    // The names that `ms-entra-cli` gives the same facts.
    assert_eq!(
        (&people[3]["type"], &people[3]["userType"]),
        (&json!("user"), &json!("Guest"))
    );
    assert_eq!(people[3]["externalUserState"], "Accepted");
    assert_eq!(people[3]["membership"], "direct");
    assert_eq!(people[4]["membership"], "nested");
    assert!(people[1].get("membership").is_none(), "an owner has none");
    let groups = &answer["results"]["groups"];
    assert_eq!(groups.as_array().unwrap().len(), 3, "{groups:#}");
    assert_eq!(groups[2]["title"], "Sales");
    assert_eq!(groups[2]["directoryName"], "Sales EMEA");
    assert_eq!(groups[2]["state"], "read");
    assert_eq!(
        (&groups[2]["people"], &groups[2]["guests"]),
        (&json!(3), &json!(2))
    );
    assert_eq!(groups[2]["otherMembers"], 1);
    assert_eq!(groups[2]["userFields"], "sent");
    assert_eq!(answer["results"]["directoryLookup"]["groupsAsked"], 4);
    // Every list came with a total that held.
    assert_eq!(answer["outcome"]["complete"], true);
    let note = answer["outcome"]["note"].as_str().unwrap();
    assert!(!note.contains("no total to compare"), "{note}");
    // Each group was asked about once.
    let asked = harness.asked(GRAPH).await;
    assert_eq!(asked.len(), 7, "{asked:#?}");

    // What the directory and its people call things is somebody's text.
    let args = [&ARGS[..], &["--wrap-untrusted"]].concat();
    let wrapped = harness.run(&args).await.expect(0).json();
    let pat_in = &wrapped["results"]["people"][3];
    let sam_in = &wrapped["results"]["people"][4];
    for text in [
        &pat_in["displayName"],
        &pat_in["mail"],
        &pat_in["userPrincipalName"],
        &pat_in["directoryName"],
        &pat_in["group"],
        &pat_in["ways"][0]["how"],
        &sam_in["nestedIn"][0],
        &wrapped["results"]["groups"][2]["directoryName"],
        &wrapped["results"]["groups"][2]["title"],
        &wrapped["results"]["groups"][0]["ways"][0]["how"],
    ] {
        let text = text.as_str().unwrap_or_else(|| panic!("{wrapped:#}"));
        assert!(text.starts_with("[UNTRUSTED:"), "{text}");
    }
    // What this tool says itself is not.
    assert_eq!(pat_in["userType"], "Guest");
    assert_eq!(pat_in["membership"], "direct");

    let run = harness.run(&ARGS[..3]).await.expect(0);
    let shown = run.stdout();
    for said in [
        "Sales (in the directory: Sales EMEA): 3 people, 2 of them guests",
        "Finance team Owners: 1 owners, 0 of them guests",
        "pat@fabrikam.example",
        "disabled",
        "Sales (in the directory: Sales EMEA) > Contractors",
        "Finance team Owners > as an owner",
        "group Finance Owners",
    ] {
        assert!(shown.contains(said), "{said}\n{shown}");
    }
    // An account that can sign in is not called a person who works there.
    assert!(!shown.to_lowercase().contains("active"), "{shown}");
    assert!(run.stderr().contains("still works for the organisation"));
}

#[tokio::test]
async fn a_sign_in_without_the_permission_is_told_which_one_and_nothing_fails() {
    let sales = [given(8, "Sales", &security(1), 4, "Read")];
    let harness = site(&graph_scope(Access::Read), &sales, &[]).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    assert_eq!(answer["results"]["people"], json!([]));
    let group = &answer["results"]["groups"][0];
    assert_eq!(group["state"], "not known");
    assert_eq!(group["people"], Value::Null);
    let reason = group["reasons"][0].as_str().unwrap();
    assert!(reason.contains("GroupMember.ReadBasic.All"), "{reason}");
    assert_eq!(
        answer["results"]["directoryLookup"]["memberPermission"],
        "not held"
    );
    assert_eq!(answer["outcome"]["complete"], Value::Null);
    let note = answer["outcome"]["note"].as_str().unwrap();
    assert!(
        note.contains("GroupMember.ReadBasic.All") && note.contains("User.Read.All"),
        "{note}"
    );
    // Graph was never asked.
    assert!(harness.asked(GRAPH).await.is_empty());

    let run = harness.run(&[&ARGS[..3], &["--verbose"]].concat()).await;
    let run = run.expect(0);
    let said = "Sales: not known, this sign-in does not hold GroupMember.ReadBasic.All";
    assert!(run.stdout().contains(said), "{}", run.stdout());
    let said = "not asking who is in groups of the directory";
    assert!(run.stderr().contains(said), "{}", run.stderr());
}

/// A token that does not name its permissions is tried. The first refusal
/// names the permission, and the next group is not asked about.
#[tokio::test]
async fn a_refusal_names_the_permission_and_is_not_asked_for_again() {
    let on_the_site = [
        given(8, "Sales", &security(1), 4, "Read"),
        given(9, "Staff", &security(2), 4, "Read"),
    ];
    let harness = site("", &on_the_site, &[]).await;
    let refused = || graph_error(403, "Authorization_RequestDenied");
    harness.on(GRAPH, &directory_group(&id(1)), refused()).await;
    let target = directory_people(&id(1), "members");
    harness.on(GRAPH, &target, refused()).await;

    let answer = harness.run(&ARGS).await.expect(0).json();
    let groups = &answer["results"]["groups"];
    for group in [&groups[0], &groups[1]] {
        assert_eq!(group["state"], "not known");
        let reason = group["reasons"][0].as_str().unwrap();
        assert!(
            reason.contains("Authorization_RequestDenied")
                && reason.contains("probably lacks GroupMember.ReadBasic.All"),
            "{reason}"
        );
    }
    let lookup = &answer["results"]["directoryLookup"];
    assert_eq!(lookup["memberPermission"], "not named by the token");
    assert_eq!(lookup["groupsAsked"], 1);
    assert_eq!(answer["outcome"]["complete"], Value::Null);
    assert_eq!(harness.asked(GRAPH).await.len(), 2);
}

/// With the permission in the token, a refusal is about that group, and the
/// next one is still read.
#[tokio::test]
async fn a_group_that_graph_refuses_does_not_close_the_others() {
    let on_the_site = [
        given(8, "Board", &security(1), 4, "Read"),
        given(9, "Staff", &security(2), 4, "Read"),
    ];
    let harness = site(&directory_scope(Access::Read), &on_the_site, &[]).await;
    harness
        .json(
            GRAPH,
            &directory_group(&id(1)),
            named(1, "Board", Value::Null),
        )
        .await;
    let refused = graph_error(403, "Authorization_RequestDenied");
    let target = directory_people(&id(1), "members");
    harness.on(GRAPH, &target, refused).await;
    harness
        .json(
            GRAPH,
            &directory_group(&id(2)),
            named(2, "Staff", Value::Null),
        )
        .await;
    members(
        &harness,
        2,
        &[directory_user(1, "Kim", "kim@contoso.example", false)],
    )
    .await;

    let answer = harness.run(&ARGS).await.expect(0).json();
    let groups = &answer["results"]["groups"];
    assert_eq!(groups[0]["state"], "not known");
    let reason = groups[0]["reasons"][0].as_str().unwrap();
    // The group said that it hides nobody, so that is not given as the cause.
    let said = "although the token holds a permission for it";
    assert!(reason.contains(said), "{reason}");
    assert!(!reason.contains("Member.Read.Hidden"), "{reason}");
    assert_eq!(groups[0]["directoryNameSent"], true);
    assert_eq!(groups[1]["state"], "read");
    assert_eq!(listed(&answer).len(), 1);
    assert_eq!(answer["outcome"]["complete"], Value::Null);
}

/// A group that SharePoint still lists and the directory does not show is
/// not an empty one, and is not called deleted: a 404 is what a hidden one
/// gets too.
#[tokio::test]
async fn a_group_that_the_directory_does_not_have_is_not_found_and_not_empty() {
    let gone = || graph_error(404, "Request_ResourceNotFound");
    // The group itself says so, or its members do when it may not be read.
    for of_the_group in [gone(), graph_error(403, "Authorization_RequestDenied")] {
        let harness = site_of_sales().await;
        harness
            .on(GRAPH, &directory_group(&id(1)), of_the_group)
            .await;
        let target = directory_people(&id(1), "members");
        harness.on(GRAPH, &target, gone()).await;
        let answer = harness.run(&ARGS).await.expect(0).json();
        let group = &answer["results"]["groups"][0];
        assert_eq!(group["state"], "not found or hidden", "{answer:#}");
        assert_eq!(group["people"], Value::Null);
        let reason = group["reasons"][0].as_str().unwrap();
        assert!(
            reason.starts_with(
                "group not found in the directory, or hidden from this account (a deleted group"
            ),
            "{reason}"
        );
        assert_eq!(answer["outcome"]["complete"], Value::Null);
        let shown = harness.run(&ARGS[..3]).await.expect(0).stdout();
        assert!(
            shown.contains("Sales: group not found in the directory"),
            "{shown}"
        );
    }
}

fn many(from: u32, count: u32) -> Vec<Value> {
    (from..from + count)
        .map(|number| {
            json!({"@odata.type": "#microsoft.graph.user", "displayName": format!("P{number}"),
                   "id": format!("00000000-0000-4000-8000-{number:012}"),
                   "userPrincipalName": format!("p{number}@contoso.example"),
                   "userType": "Member", "accountEnabled": true})
        })
        .collect()
}

/// The pages of one group, each with a link to the next but the last.
async fn pages(harness: &Harness, pages: u32, more: bool) {
    let first = directory_people(&id(1), "members");
    for page in 0..pages {
        let target = match page {
            0 => first.clone(),
            page => format!("{first}&$skiptoken=p{page}"),
        };
        let mut body = values(&many(page * 999, 999));
        // Graph counts on the first page.
        if page == 0 {
            body["@odata.count"] = (pages * 999 + u32::from(more)).into();
        }
        if page + 1 < pages || more {
            let next = format!("https://{GRAPH}{first}&$skiptoken=p{}", page + 1);
            body["@odata.nextLink"] = next.into();
        }
        harness.json(GRAPH, &target, body).await;
    }
}

#[tokio::test]
async fn a_long_group_is_read_page_by_page_and_only_so_far() {
    let harness = site_of_sales().await;
    let sales = || named(1, "Sales", Value::Null);
    harness.json(GRAPH, &directory_group(&id(1)), sales()).await;
    pages(&harness, 3, false).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    assert_eq!(answer["count"], 2997);
    assert_eq!(answer["results"]["groups"][0]["state"], "read");
    assert_eq!(answer["outcome"]["complete"], true);

    // More than the ceiling is not a smaller whole.
    let harness = site_of_sales().await;
    harness.json(GRAPH, &directory_group(&id(1)), sales()).await;
    pages(&harness, 6, true).await;
    let answer = harness.run(&ARGS).await.expect(4).json();
    assert_eq!(answer["count"], 5000);
    let group = &answer["results"]["groups"][0];
    assert_eq!(group["state"], "incomplete");
    let reason = answer["outcome"]["reasons"][0].as_str().unwrap();
    assert_eq!(
        reason,
        "the group \"Sales\": it has more than 5000 members, and the rest were not read"
    );
    assert_eq!(harness.asked(GRAPH).await.len(), 7);

    // A link that leads elsewhere is not followed, and Graph's own count
    // is believed over what it sent.
    for (extra, said) in [
        (
            json!({"@odata.nextLink": format!("https://{GRAPH}/v1.0/groups/{}/members", id(2))}),
            "the link to the next page leads to another list",
        ),
        (
            json!({"@odata.count": 5}),
            "the server counts 5 entries and sent 2",
        ),
    ] {
        let harness = site_of_sales().await;
        harness.json(GRAPH, &directory_group(&id(1)), sales()).await;
        let mut body = values(&many(1, 2));
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let target = directory_people(&id(1), "members");
        harness.json(GRAPH, &target, body).await;
        let answer = harness.run(&ARGS).await.expect(4).json();
        let reason = answer["outcome"]["reasons"][0].as_str().unwrap();
        assert!(reason.contains(said), "{reason}");
        assert_eq!(answer["results"]["groups"][0]["state"], "incomplete");
    }
}

/// A group that hides its members is never shown as empty or as whole.
#[tokio::test]
async fn hidden_members_are_not_nobody() {
    for people in [vec![], many(1, 1)] {
        let harness = site_of_sales().await;
        let hidden = named(1, "Sales", "HiddenMembership".into());
        harness.json(GRAPH, &directory_group(&id(1)), hidden).await;
        members(&harness, 1, &people).await;
        let answer = harness.run(&ARGS).await.expect(4).json();
        let group = &answer["results"]["groups"][0];
        assert_eq!(group["state"], "incomplete", "{answer:#}");
        let reason = answer["outcome"]["reasons"][0].as_str().unwrap();
        assert!(
            reason.contains("it hides who is in it") && reason.contains("Member.Read.Hidden"),
            "{reason}"
        );
        assert_eq!(answer["outcome"]["complete"], false);
        // Nobody named is no count of nobody.
        let shown = harness.run(&ARGS[..3]).await.expect(4).stdout();
        if people.is_empty() {
            for count in ["people", "guests", "guestOrMemberNotSaid", "otherMembers"] {
                assert_eq!(group[count], Value::Null, "{count}");
            }
            assert!(
                shown.contains("Sales: no people named; incomplete"),
                "{shown}"
            );
            assert!(!shown.contains("0 people"), "{shown}");
        } else {
            assert_eq!(group["people"], 1);
        }
    }
}

/// A group that says it hides its members and then refuses to list them is
/// still one with people in it who are hidden: not "not known", and not a
/// success.
#[tokio::test]
async fn a_refusal_after_hidden_membership_stays_incomplete() {
    let harness = site_of_sales().await;
    let hidden = named(1, "Sales", "HiddenMembership".into());
    harness.json(GRAPH, &directory_group(&id(1)), hidden).await;
    let refused = graph_error(403, "Authorization_RequestDenied");
    let target = directory_people(&id(1), "members");
    harness.on(GRAPH, &target, refused).await;
    let answer = harness.run(&ARGS).await.expect(4).json();
    let group = &answer["results"]["groups"][0];
    assert_eq!(group["state"], "incomplete", "{answer:#}");
    assert_eq!(group["people"], Value::Null);
    assert_eq!(group["directoryName"], "Sales");
    let reason = answer["outcome"]["reasons"][0].as_str().unwrap();
    assert!(
        reason.contains("it hides who is in it")
            && reason.contains("Authorization_RequestDenied")
            && reason.contains("Member.Read.Hidden"),
        "{reason}"
    );
    assert_eq!(answer["outcome"]["complete"], false);
}

/// Where Graph does not say whether a group hides its members, what came is
/// not called everybody: neither after a refusal of the group itself, nor
/// for a value that Microsoft does not document. The next group is still
/// asked for itself.
#[tokio::test]
async fn a_group_that_does_not_say_whether_it_hides_anybody_is_not_read_whole() {
    let refused = || graph_error(403, "Authorization_RequestDenied");
    for (of_the_group, people) in [
        (refused(), vec![]),
        (refused(), many(1, 2)),
        (json_response(200, named(1, "Sales", 7.into())), many(1, 2)),
        (
            json_response(200, named(1, "Sales", "Odd".into())),
            many(1, 2),
        ),
        (
            json_response(200, json!({"id": id(1), "displayName": "Sales"})),
            many(1, 2),
        ),
    ] {
        let on_the_site = [
            given(8, "Sales", &security(1), 4, "Read"),
            given(9, "Staff", &security(2), 4, "Read"),
        ];
        let harness = site(&directory_scope(Access::Read), &on_the_site, &[]).await;
        harness
            .on(GRAPH, &directory_group(&id(1)), of_the_group)
            .await;
        members(&harness, 1, &people).await;
        let staff = named(2, "Staff", Value::Null);
        harness.json(GRAPH, &directory_group(&id(2)), staff).await;
        members(&harness, 2, &many(5, 1)).await;

        let answer = harness.run(&ARGS).await.expect(0).json();
        let groups = &answer["results"]["groups"];
        assert_eq!(groups[0]["state"], "maybe incomplete", "{answer:#}");
        let reason = groups[0]["reasons"][0].as_str().unwrap();
        if people.is_empty() {
            assert_eq!(groups[0]["people"], Value::Null);
            let said = "named no members, and did not say whether the group hides them";
            assert!(reason.contains(said), "{reason}");
        } else {
            assert_eq!(groups[0]["people"], 2);
            let said = "did not say whether the group hides some of its members";
            assert!(reason.contains(said), "{reason}");
        }
        assert_eq!(groups[1]["state"], "read");
        assert_eq!(groups[1]["directoryName"], "Staff");
        // Not a failure, and not a whole answer.
        assert_eq!(answer["outcome"]["complete"], Value::Null);
        assert_eq!(answer["outcome"]["reasons"], json!([]));
        let note = answer["outcome"]["note"].as_str().unwrap();
        assert!(note.contains("not known to be everybody"), "{note}");
        let shown = harness.run(&ARGS[..3]).await.expect(0).stdout();
        assert!(shown.contains("maybe not everybody"), "{shown}");
        assert_eq!(
            shown.contains("Sales: no people named"),
            people.is_empty(),
            "{shown}"
        );
    }
    // An empty group that says it hides nobody is empty.
    let harness = site_of_sales().await;
    let open = named(1, "Sales", Value::Null);
    harness.json(GRAPH, &directory_group(&id(1)), open).await;
    members(&harness, 1, &[]).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    assert_eq!(answer["results"]["groups"][0]["state"], "read");
    assert_eq!(answer["results"]["groups"][0]["people"], 0);
    // A person is told that it was read, so that 0 is not taken for a failure.
    let shown = harness.run(&ARGS[..3]).await.expect(0).stdout();
    assert!(shown.contains("Sales: read, nobody in it"), "{shown}");
    assert!(!shown.contains("0 people"), "{shown}");

    // A group that holds only a device has no people in it, and is not empty.
    let harness = site_of_sales().await;
    let open = named(1, "Sales", Value::Null);
    harness.json(GRAPH, &directory_group(&id(1)), open).await;
    let device =
        json!({"@odata.type": "#microsoft.graph.device", "id": id(90), "displayName": "PC"});
    members(&harness, 1, &[device]).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    let group = &answer["results"]["groups"][0];
    assert_eq!(group["state"], "read");
    assert_eq!(
        (&group["people"], &group["otherMembers"]),
        (&json!(0), &json!(1))
    );
    let shown = harness.run(&ARGS[..3]).await.expect(0).stdout();
    let said = "Sales: read, no people in it (1 other member that is not a person)";
    assert!(shown.contains(said), "{shown}");
    assert!(!shown.contains("nobody in it"), "{shown}");
}

/// Graph answers 200 for a group that it does not let the sign-in read, with
/// `null` for its name and for `visibility` (Observed, for a Microsoft 365
/// group that has a name). That `null` is not the one of a security group:
/// nothing says that the group hides nobody.
#[tokio::test]
async fn a_group_whose_name_graph_keeps_back_is_not_read_whole() {
    let kept_back = || json!({"id": id(1), "displayName": null, "visibility": null});
    for people in [many(1, 2), vec![]] {
        let on_the_site = [
            given(8, "Finance team Members", &team(1), 4, "Read"),
            given(9, "Staff", &security(2), 4, "Read"),
        ];
        let harness = site(&directory_scope(Access::Read), &on_the_site, &[]).await;
        harness
            .json(GRAPH, &directory_group(&id(1)), kept_back())
            .await;
        members(&harness, 1, &people).await;
        // A security group: a name, and no `visibility`.
        let staff = named(2, "Staff", Value::Null);
        harness.json(GRAPH, &directory_group(&id(2)), staff).await;
        members(&harness, 2, &many(5, 1)).await;

        let answer = harness.run(&ARGS).await.expect(0).json();
        let groups = &answer["results"]["groups"];
        let kept = &groups[0];
        assert_eq!(kept["title"], "Finance team Members", "{answer:#}");
        assert_eq!(kept["state"], "maybe incomplete", "{answer:#}");
        // No name is not "the same name as in SharePoint".
        assert_eq!(kept["directoryName"], Value::Null);
        assert_eq!(kept["directoryNameSent"], false);
        let reasons = kept["reasons"].as_array().unwrap();
        assert_eq!(reasons.len(), 1, "{reasons:?}");
        let reason = reasons[0].as_str().unwrap();
        let said = "Microsoft Graph did not send this sign-in the group's name or whether it \
                    hides its members";
        assert!(reason.contains(said), "{reason}");
        let would_show = "Microsoft documents GroupMember.Read.All or Group.Read.All for reading \
                          the group itself";
        assert!(reason.contains(would_show), "{reason}");
        if people.is_empty() {
            // Nobody named is not nobody.
            assert_eq!(kept["people"], Value::Null);
            assert!(
                reason.contains("does not show that it has none"),
                "{reason}"
            );
        } else {
            assert_eq!(kept["people"], 2);
            assert!(
                reason.contains("those that came may not be all"),
                "{reason}"
            );
        }
        // The same `null` beside a name says that nobody is hidden.
        assert_eq!(groups[1]["state"], "read");
        assert_eq!(groups[1]["directoryName"], "Staff");
        assert_eq!(groups[1]["directoryNameSent"], true);
        assert_eq!(groups[1]["reasons"], json!([]));
        // Not a failure, and not a whole answer.
        assert_eq!(answer["outcome"]["complete"], Value::Null);
        assert_eq!(answer["outcome"]["reasons"], json!([]));
        let note = answer["outcome"]["note"].as_str().unwrap();
        assert!(note.contains("not known to be everybody"), "{note}");

        let run = harness.run(&[&ARGS[..3], &["--verbose"]].concat()).await;
        let run = run.expect(0);
        let shown = run.stdout();
        assert!(shown.contains("maybe not everybody"), "{shown}");
        assert!(
            shown.contains("did not send this sign-in the group's name"),
            "{shown}"
        );
        assert_eq!(
            shown.contains("Finance team Members: no people named"),
            people.is_empty(),
            "{shown}"
        );
        let said = "without its name or whether it hides its members";
        assert!(run.stderr().contains(said), "{}", run.stderr());
    }
}

/// A group of which nothing was read sent no name, and none was kept back.
#[tokio::test]
async fn whether_a_name_came_is_said_only_of_a_group_that_answered() {
    let harness = site_of_sales().await;
    let gone = || graph_error(404, "Request_ResourceNotFound");
    harness.on(GRAPH, &directory_group(&id(1)), gone()).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    let group = &answer["results"]["groups"][0];
    assert_eq!(group["state"], "not found or hidden");
    assert_eq!(group["directoryNameSent"], Value::Null, "{group:#}");
    // Graph refused the group itself and listed who is in it.
    let harness = site_of_sales().await;
    let refused = graph_error(403, "Authorization_RequestDenied");
    harness.on(GRAPH, &directory_group(&id(1)), refused).await;
    members(&harness, 1, &many(1, 2)).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    let group = &answer["results"]["groups"][0];
    assert_eq!(group["state"], "maybe incomplete");
    assert_eq!(group["directoryNameSent"], false, "{group:#}");
}

/// The owners of a Microsoft 365 group were read by a sign-in whose token
/// named GroupMember.ReadBasic.All and not GroupMember.Read.All (Observed).
/// So they are asked for whatever the token names, nothing calls that a lack,
/// and a refusal is about the one group.
#[tokio::test]
async fn owners_are_asked_for_without_the_permission_that_microsoft_documents() {
    let owners = |number: u32, principal: u32, title: &str| {
        given(
            principal,
            title,
            &format!("{}_o", team(number)),
            4,
            "Full Control",
        )
    };
    let on_the_site = [
        owners(1, 8, "Finance team Owners"),
        owners(2, 9, "Sales team Owners"),
        owners(3, 10, "Staff team Owners"),
    ];
    let harness = site(&directory_scope(Access::Read), &on_the_site, &[]).await;
    for (number, name) in [(1, "Finance team"), (2, "Sales team"), (3, "Staff team")] {
        let itself = named(number, name, "Private".into());
        harness
            .json(GRAPH, &directory_group(&id(number)), itself)
            .await;
    }
    let alex = [directory_user(4, "Alex Wilber", ALEX, false)];
    let target = directory_people(&id(1), "owners");
    harness.json(GRAPH, &target, directory_listing(&alex)).await;
    // One group refuses, and the next is asked all the same.
    let refused = graph_error(403, "Authorization_RequestDenied");
    harness
        .on(GRAPH, &directory_people(&id(2), "owners"), refused)
        .await;
    let target = directory_people(&id(3), "owners");
    harness.json(GRAPH, &target, directory_listing(&alex)).await;

    let answer = harness.run(&ARGS).await.expect(0).json();
    let lookup = &answer["results"]["directoryLookup"];
    assert_eq!(lookup["memberPermission"], "held");
    assert_eq!(
        lookup["ownerPermission"],
        "not named by the token, owners are asked for all the same"
    );
    assert_eq!(lookup["groupsAsked"], 3);
    let groups = &answer["results"]["groups"];
    let state = |title: &str| {
        let group = groups
            .as_array()
            .unwrap()
            .iter()
            .find(|group| group["title"] == title)
            .unwrap_or_else(|| panic!("{title}: {groups:#}"));
        (group["state"].clone(), group["reasons"].to_string())
    };
    for read in ["Finance team Owners", "Staff team Owners"] {
        let (state, reasons) = state(read);
        assert_eq!(state, "read", "{read}");
        // No permission is named where nothing was refused.
        assert_eq!(reasons, "[]", "{read}");
    }
    let (refused, reasons) = state("Sales team Owners");
    assert_eq!(refused, "not known");
    let said = "Microsoft Graph refused to say (Authorization_RequestDenied): Microsoft \
                documents GroupMember.Read.All for the owners of a group, and the token does not \
                name it";
    assert!(reasons.contains(said), "{reasons}");
    assert_eq!(harness.asked(GRAPH).await.len(), 6);
    // What the group answered for itself stays, though its owners did not
    // come: the name, and that a name was sent.
    let sales = groups
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["title"] == "Sales team Owners")
        .unwrap();
    assert_eq!(sales["directoryName"], "Sales team");
    assert_eq!(sales["directoryNameSent"], true, "{sales:#}");
    assert_eq!(sales["people"], Value::Null);
}

/// The same for members: the group said that it hides nobody, so a refusal
/// to a token with the permission is not put down to hidden members.
#[tokio::test]
async fn a_refusal_of_the_people_keeps_what_the_group_said_of_itself() {
    for (visibility, said, not_said) in [
        (
            Value::Null,
            "does not say that it hides who is in it",
            "may hide",
        ),
        // A value that says nothing leaves that open.
        ("Odd".into(), "may hide who is in it", "does not say"),
    ] {
        let harness = site_of_sales().await;
        let itself = named(1, "Sales EMEA", visibility);
        harness.json(GRAPH, &directory_group(&id(1)), itself).await;
        let refused = graph_error(403, "Authorization_RequestDenied");
        let target = directory_people(&id(1), "members");
        harness.on(GRAPH, &target, refused).await;
        let answer = harness.run(&ARGS).await.expect(0).json();
        let group = &answer["results"]["groups"][0];
        assert_eq!(group["state"], "not known");
        assert_eq!(group["directoryName"], "Sales EMEA");
        assert_eq!(group["directoryNameSent"], true);
        let reasons = group["reasons"].to_string();
        assert!(reasons.contains(said), "{reasons}");
        assert!(!reasons.contains(not_said), "{reasons}");
        let shown = harness.run(&ARGS[..3]).await.expect(0).stdout();
        let line = "Sales (in the directory: Sales EMEA): not known";
        assert!(shown.contains(line), "{shown}");
    }
}

/// One rule: where the members of a group are asked for, the owners of one
/// are asked for too, each group for itself. A token that names no
/// permission is tried, and a refusal of owners is about that group.
#[tokio::test]
async fn a_token_without_scopes_asks_for_the_owners_of_every_group() {
    let owners = |number: u32, principal: u32, title: &str| {
        let login = format!("{}_o", team(number));
        given(principal, title, &login, 4, "Full Control")
    };
    let on_the_site = [
        owners(1, 8, "Finance team Owners"),
        owners(2, 9, "Sales team Owners"),
    ];
    let harness = site("", &on_the_site, &[]).await;
    for (number, name) in [(1, "Finance team"), (2, "Sales team")] {
        let itself = named(number, name, "Private".into());
        harness
            .json(GRAPH, &directory_group(&id(number)), itself)
            .await;
    }
    let refused = graph_error(403, "Authorization_RequestDenied");
    harness
        .on(GRAPH, &directory_people(&id(1), "owners"), refused)
        .await;
    let alex = [directory_user(4, "Alex Wilber", ALEX, false)];
    let target = directory_people(&id(2), "owners");
    harness.json(GRAPH, &target, directory_listing(&alex)).await;

    let answer = harness.run(&ARGS).await.expect(0).json();
    let lookup = &answer["results"]["directoryLookup"];
    assert_eq!(lookup["ownerPermission"], "not named by the token");
    assert_eq!(lookup["groupsAsked"], 2);
    let groups = &answer["results"]["groups"];
    assert_eq!(groups[0]["state"], "not known", "{groups:#}");
    assert_eq!(groups[1]["state"], "read", "{groups:#}");
    assert_eq!(groups[1]["people"], 1);
    assert_eq!(harness.asked(GRAPH).await.len(), 4);
}

/// The one stop: a token that names no permission and is refused the members
/// of a group holds nothing for the directory, as far as anyone can tell, and
/// is asked nothing more, about owners either. The reason given for the
/// owners is the refusal that was seen, and names no permission for owners:
/// they were not asked for.
#[tokio::test]
async fn after_a_refusal_of_members_a_token_without_scopes_is_not_asked_for_owners() {
    let on_the_site = [
        given(8, "Sales team Members", &team(1), 4, "Read"),
        given(9, "Zeta team Owners", &format!("{}_o", team(2)), 4, "Read"),
    ];
    let harness = site("", &on_the_site, &[]).await;
    let refused = || graph_error(403, "Authorization_RequestDenied");
    harness.on(GRAPH, &directory_group(&id(1)), refused()).await;
    let target = directory_people(&id(1), "members");
    harness.on(GRAPH, &target, refused()).await;

    let answer = harness.run(&ARGS).await.expect(0).json();
    let groups = answer["results"]["groups"].as_array().unwrap();
    let owners = groups
        .iter()
        .find(|group| group["part"] == "owners")
        .unwrap();
    assert_eq!(owners["state"], "not known");
    let reason = owners["reasons"].to_string();
    assert!(
        reason.contains("probably lacks GroupMember.ReadBasic.All"),
        "{reason}"
    );
    assert!(!reason.contains("GroupMember.Read.All"), "{reason}");
    assert_eq!(answer["results"]["directoryLookup"]["groupsAsked"], 1);
    // Nothing was asked about the second group.
    assert_eq!(harness.asked(GRAPH).await.len(), 2);
}

/// A token that names its permissions, and none for the directory, is asked
/// nothing: neither for members nor for owners.
#[tokio::test]
async fn a_token_without_the_permission_for_members_is_not_asked_for_owners_either() {
    let on_the_site = [
        given(8, "Sales", &security(1), 4, "Read"),
        given(
            9,
            "Finance team Owners",
            &format!("{}_o", team(2)),
            4,
            "Read",
        ),
    ];
    let harness = site(&graph_scope(Access::Read), &on_the_site, &[]).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    for group in answer["results"]["groups"].as_array().unwrap() {
        assert_eq!(group["state"], "not known", "{group:#}");
        let reason = group["reasons"].to_string();
        assert!(
            reason.contains("does not hold GroupMember.ReadBasic.All"),
            "{reason}"
        );
    }
    let lookup = &answer["results"]["directoryLookup"];
    assert_eq!(lookup["memberPermission"], "not held");
    assert_eq!(lookup["ownerPermission"], "not held");
    assert!(harness.asked(GRAPH).await.is_empty());
}

async fn holds(harness: &Harness, number: u32, inside: &[Value]) {
    let name = format!("G{number}");
    let itself = named(number, &name, Value::Null);
    harness
        .json(GRAPH, &directory_group(&id(number)), itself)
        .await;
    members(harness, number, inside).await;
}

/// Groups inside groups are followed five levels down.
#[tokio::test]
async fn nesting_ends_at_a_ceiling() {
    let harness = site_of_sales().await;
    // 1 holds 2, which holds 3, and so on to 7.
    for number in 1..=6 {
        let person = many(number, 1).remove(0);
        let inner = nested(number + 1, &format!("G{}", number + 1));
        holds(&harness, number, &[person, inner]).await;
    }
    let answer = harness.run(&ARGS).await.expect(4).json();
    assert_eq!(answer["count"], 6, "{answer:#}");
    let deepest = &answer["results"]["people"][5];
    assert_eq!(deepest["nestedIn"], json!(["G2", "G3", "G4", "G5", "G6"]));
    let reason = answer["outcome"]["reasons"][0].as_str().unwrap();
    assert_eq!(
        reason,
        "the group \"Sales (in the directory: G1)\": groups more than 5 levels inside it were \
         not looked into"
    );
    // Six groups, each by itself and by its members, and the seventh not.
    assert_eq!(harness.asked(GRAPH).await.len(), 12);
}

/// Two groups that hold each other, far above the ceiling: only that each
/// group is walked once ends it.
#[tokio::test]
async fn a_circle_of_groups_is_walked_once() {
    let harness = site_of_sales().await;
    let person = |number: u32| many(number, 1).remove(0);
    holds(&harness, 1, &[person(1), nested(2, "G2")]).await;
    holds(&harness, 2, &[person(2), nested(1, "G1"), nested(3, "G3")]).await;
    holds(&harness, 3, &[person(3), nested(2, "G2")]).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    assert_eq!(answer["count"], 3, "{answer:#}");
    assert_eq!(answer["results"]["groups"][0]["state"], "read");
    assert_eq!(answer["outcome"]["reasons"], json!([]));
    assert_eq!(
        answer["results"]["people"][2]["nestedIn"],
        json!(["G2", "G3"])
    );
    assert_eq!(harness.asked(GRAPH).await.len(), 6);
}

/// A group inside two others is asked about once, and counts once towards
/// the most that a command asks.
#[tokio::test]
async fn a_group_inside_two_others_is_read_once() {
    let on_the_site = [
        given(8, "G1", &security(1), 4, "Read"),
        given(9, "G2", &security(2), 4, "Read"),
        given(10, "G3", &security(3), 4, "Read"),
    ];
    let harness = site(&directory_scope(Access::Read), &on_the_site, &[]).await;
    let person = |number: u32| many(number, 1).remove(0);
    holds(&harness, 1, &[person(1), nested(3, "G3")]).await;
    holds(&harness, 2, &[person(2), nested(3, "G3")]).await;
    holds(&harness, 3, &[person(3)]).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    // One in each of the first two, with the one inside, and that one alone.
    assert_eq!(answer["count"], 5, "{answer:#}");
    assert_eq!(answer["results"]["directoryLookup"]["groupsAsked"], 3);
    assert_eq!(harness.asked(GRAPH).await.len(), 6);
}

/// One command asks about 200 groups. The next is not an empty one.
#[tokio::test]
async fn the_most_groups_of_one_command_is_a_ceiling_that_is_said() {
    let on_the_site: Vec<Value> = (1..=201)
        .map(|number| {
            let login = format!("c:0t.c|tenant|00000000-0000-4000-8000-000000007{number:03}");
            given(100 + number, &format!("T{number:03}"), &login, 4, "Read")
        })
        .collect();
    let harness = site(&directory_scope(Access::Read), &on_the_site, &[]).await;
    for number in 1..=200 {
        let id = format!("00000000-0000-4000-8000-000000007{number:03}");
        let itself = json!({"id": id, "displayName": format!("T{number:03}"), "visibility": null});
        harness.json(GRAPH, &directory_group(&id), itself).await;
        let target = directory_people(&id, "members");
        harness.json(GRAPH, &target, directory_listing(&[])).await;
    }
    let answer = harness.run(&ARGS).await.expect(4).json();
    let groups = answer["results"]["groups"].as_array().unwrap();
    let read = groups.iter().filter(|group| group["state"] == "read");
    assert_eq!(read.count(), 200);
    let left: Vec<&Value> = groups
        .iter()
        .filter(|group| group["state"] == "not known")
        .collect();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["people"], Value::Null);
    let reason = answer["outcome"]["reasons"][0].as_str().unwrap();
    assert!(
        reason.contains("spo looks into 200 groups in one command at most"),
        "{reason}"
    );
    assert_eq!(answer["results"]["directoryLookup"]["groupsAsked"], 200);
    assert_eq!(harness.asked(GRAPH).await.len(), 400);
}

/// A list is called whole only when a total shows it: SharePoint's lists of
/// who has a role and who administers the site, and Graph's list of who is
/// in a group. A member that came twice takes the place of another, so a
/// count that is reached with it shows nothing.
#[tokio::test]
async fn a_list_without_a_total_that_holds_is_not_called_whole() {
    // SharePoint gives none.
    let sales = [given(8, "Sales", &security(1), 4, "Read")];
    let harness = site_with(&directory_scope(Access::Read), &sales, &[], values).await;
    holds(&harness, 1, &many(1, 2)).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    assert_eq!(answer["results"]["groups"][0]["state"], "read");
    assert_no_total(&answer, "SharePoint");

    // Graph gives none for the members of the group.
    let harness = site_of_sales().await;
    let itself = named(1, "Sales", Value::Null);
    harness.json(GRAPH, &directory_group(&id(1)), itself).await;
    let target = directory_people(&id(1), "members");
    harness.json(GRAPH, &target, values(&many(1, 2))).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    let group = &answer["results"]["groups"][0];
    assert_eq!(group["state"], "maybe incomplete", "{answer:#}");
    assert_eq!(group["people"], 2);
    let reason = group["reasons"][0].as_str().unwrap();
    assert!(reason.contains("gave no count to compare"), "{reason}");
    assert_no_total(&answer, "Microsoft Graph");

    // Graph counts 2, and sends the same member on two pages.
    let harness = site_of_sales().await;
    let itself = named(1, "Sales", Value::Null);
    harness.json(GRAPH, &directory_group(&id(1)), itself).await;
    let first = directory_people(&id(1), "members");
    let mut page = json!({"@odata.count": 2, "value": many(1, 1)});
    page["@odata.nextLink"] = format!("https://{GRAPH}{first}&$skiptoken=p1").into();
    harness.json(GRAPH, &first, page).await;
    let second = format!("{first}&$skiptoken=p1");
    harness.json(GRAPH, &second, values(&many(1, 1))).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    let group = &answer["results"]["groups"][0];
    assert_eq!(group["state"], "maybe incomplete", "{answer:#}");
    assert_eq!(group["people"], 1);
    assert_eq!(answer["count"], 1);
    let reason = group["reasons"][0].as_str().unwrap();
    assert_eq!(
        reason,
        "Microsoft Graph sent 1 of its members twice, so its count does not show that all of \
         them came"
    );
    assert_no_total(&answer, "Microsoft Graph");
    let shown = harness.run(&ARGS[..3]).await.expect(0).stdout();
    assert!(
        shown.contains("maybe not everybody: Microsoft Graph sent 1"),
        "{shown}"
    );

    // Somebody in two groups, one inside the other, is one person and no
    // doubt.
    let harness = site_of_sales().await;
    holds(&harness, 1, &[many(1, 1).remove(0), nested(2, "G2")]).await;
    holds(&harness, 2, &many(1, 1)).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    assert_eq!(answer["count"], 1);
    assert_eq!(answer["results"]["groups"][0]["state"], "read");
    assert_eq!(answer["outcome"]["complete"], true);
}

/// A token that Graph refuses, or a challenge for more proof of who signs
/// in, is about the sign-in and not about one group: no further group is
/// asked about, whether it came for the group itself or for its members.
#[tokio::test]
async fn a_refused_sign_in_in_the_middle_asks_no_more() {
    let refused = || graph_error(401, "InvalidAuthenticationToken");
    let challenge = |status: u16| {
        graph_error(status, "InvalidAuthenticationToken").insert_header(
            "www-authenticate",
            "Bearer realm=\"\", error=\"insufficient_claims\", claims=\"e30=\"",
        )
    };
    for (failure, for_the_group, renewed) in [
        (refused(), false, true),
        (refused(), true, true),
        (challenge(401), false, false),
        (challenge(403), false, false),
        (challenge(403), true, false),
    ] {
        let on_the_site = [
            given(8, "G1", &security(1), 4, "Read"),
            given(9, "G2", &security(2), 4, "Read"),
            given(10, "G3", &security(3), 4, "Read"),
        ];
        let harness = site(&directory_scope(Access::Read), &on_the_site, &[]).await;
        holds(&harness, 1, &many(1, 1)).await;
        // A refused token is renewed once, and the new one refused too.
        if renewed {
            let new = token("canary-graph-access-0002", "canary-refresh-0002", "");
            let scope = ms_spo_cli::auth::graph_scope(Access::Read);
            harness.redeem(&scope, json_response(200, new)).await;
        }
        if for_the_group {
            harness.on(GRAPH, &directory_group(&id(2)), failure).await;
        } else {
            let itself = named(2, "G2", Value::Null);
            harness.json(GRAPH, &directory_group(&id(2)), itself).await;
            let target = directory_people(&id(2), "members");
            harness.on(GRAPH, &target, failure).await;
        }
        let answer = harness.run(&ARGS).await.expect(4).json();
        let groups = &answer["results"]["groups"];
        assert_eq!(groups[0]["state"], "read", "{answer:#}");
        assert_eq!(groups[1]["state"], "not known");
        assert_eq!(groups[2]["state"], "not known");
        let reasons = answer["outcome"]["reasons"].to_string();
        assert!(
            reasons.contains("who is in the group \\\"G2\\\" could not be read"),
            "{reasons}"
        );
        assert!(
            reasons.contains("\\\"G3\\\" could not be read: not asked, after the failure before"),
            "{reasons}"
        );
        assert_eq!(answer["outcome"]["complete"], false);
        let asked = harness.asked(GRAPH).await;
        assert!(!asked.iter().any(|one| one.contains(&id(3))), "{asked:#?}");
        // Nor were the members of a group asked for that could not be asked
        // about itself.
        if for_the_group {
            assert!(!asked
                .iter()
                .any(|one| one.contains(&format!("{}/members", id(2)))));
        }
    }
}

/// The same on a later page of one group's members: what came on the first
/// page is kept, the group is incomplete, and the next group is not asked
/// about.
#[tokio::test]
async fn a_refused_sign_in_on_a_later_page_asks_no_more() {
    let challenge = graph_error(403, "InvalidAuthenticationToken").insert_header(
        "www-authenticate",
        "Bearer realm=\"\", error=\"insufficient_claims\", claims=\"e30=\"",
    );
    // So does a busy or a broken Graph.
    let busy = graph_error(429, "tooManyRequests").insert_header("retry-after", "600");
    for (failure, renewed) in [
        (graph_error(401, "InvalidAuthenticationToken"), true),
        (challenge, false),
        (busy, false),
        (graph_error(503, "serviceNotAvailable"), false),
    ] {
        let on_the_site = [
            given(8, "G1", &security(1), 4, "Read"),
            given(9, "G2", &security(2), 4, "Read"),
        ];
        let harness = site(&directory_scope(Access::Read), &on_the_site, &[]).await;
        if renewed {
            let new = token("canary-graph-access-0002", "canary-refresh-0002", "");
            let scope = ms_spo_cli::auth::graph_scope(Access::Read);
            harness.redeem(&scope, json_response(200, new)).await;
        }
        let itself = named(1, "G1", Value::Null);
        harness.json(GRAPH, &directory_group(&id(1)), itself).await;
        let first = directory_people(&id(1), "members");
        let mut page = json!({"@odata.count": 2, "value": many(1, 1)});
        page["@odata.nextLink"] = format!("https://{GRAPH}{first}&$skiptoken=p1").into();
        harness.json(GRAPH, &first, page).await;
        harness
            .on(GRAPH, &format!("{first}&$skiptoken=p1"), failure)
            .await;
        let answer = harness.run(&ARGS).await.expect(4).json();
        let groups = &answer["results"]["groups"];
        assert_eq!(groups[0]["state"], "incomplete", "{answer:#}");
        assert_eq!(groups[0]["people"], 1);
        assert_eq!(groups[1]["state"], "not known");
        assert_eq!(answer["count"], 1);
        let reasons = answer["outcome"]["reasons"].to_string();
        assert!(
            reasons.contains("the group \\\"G1\\\": page 2 failed"),
            "{reasons}"
        );
        assert!(
            reasons.contains("\\\"G2\\\" could not be read: not asked, after the failure before"),
            "{reasons}"
        );
        let asked = harness.asked(GRAPH).await;
        assert!(!asked.iter().any(|one| one.contains(&id(2))), "{asked:#?}");
    }
}

/// Somebody in two groups is one person, also when Graph writes their id in
/// capitals in one of them.
#[tokio::test]
async fn one_person_in_two_groups_is_listed_once_whatever_the_case_of_the_id() {
    let harness = site_of_sales().await;
    let who = |id: &str| {
        json!({"@odata.type": "#microsoft.graph.user", "id": id,
        "displayName": "Kim", "userPrincipalName": "kim@contoso.example",
        "userType": "Member", "accountEnabled": true})
    };
    let lower = "00000000-0000-4000-8000-0000000000ab";
    holds(&harness, 1, &[who(lower), nested(2, "G2")]).await;
    holds(&harness, 2, &[who(&lower.to_uppercase())]).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    assert_eq!(answer["count"], 1, "{answer:#}");
    assert_eq!(answer["results"]["people"][0]["id"], lower);
    assert_eq!(answer["results"]["groups"][0]["people"], 1);
    assert_eq!(answer["results"]["groups"][0]["state"], "read");
}

/// A busy or broken Graph in the middle is a failure that is said, keeps
/// what was read, and is not asked again for the next group.
#[tokio::test]
async fn a_failure_in_the_middle_keeps_what_was_read_and_asks_no_more() {
    for failure in [
        graph_error(503, "serviceNotAvailable"),
        graph_error(429, "tooManyRequests").insert_header("retry-after", "600"),
    ] {
        let on_the_site = [
            given(8, "G1", &security(1), 4, "Read"),
            given(9, "G2", &security(2), 4, "Read"),
            given(10, "G3", &security(3), 4, "Read"),
        ];
        let harness = site(&directory_scope(Access::Read), &on_the_site, &[]).await;
        holds(&harness, 1, &many(1, 1)).await;
        let itself = named(2, "G2", Value::Null);
        harness.json(GRAPH, &directory_group(&id(2)), itself).await;
        let target = directory_people(&id(2), "members");
        harness.on(GRAPH, &target, failure).await;
        let answer = harness.run(&ARGS).await.expect(4).json();
        let groups = &answer["results"]["groups"];
        assert_eq!(groups[0]["state"], "read", "{answer:#}");
        assert_eq!(groups[1]["state"], "not known");
        assert_eq!(groups[2]["state"], "not known");
        assert_eq!(answer["count"], 1);
        let reasons = answer["outcome"]["reasons"].to_string();
        assert!(
            reasons.contains("who is in the group \\\"G2\\\" could not be read"),
            "{reasons}"
        );
        assert!(
            reasons.contains("who is in the group \\\"G3\\\" could not be read: not asked, after the failure before"),
            "{reasons}"
        );
        assert_eq!(answer["outcome"]["complete"], false);
        // The third group was never asked about.
        let asked = harness.asked(GRAPH).await;
        assert!(!asked.iter().any(|one| one.contains(&id(3))), "{asked:#?}");
    }
}

/// Without a permission to read users, Graph sends an id and a kind. Nobody
/// is then called a member of the organisation, or enabled, and a list of
/// ids is not a whole answer.
#[tokio::test]
async fn what_graph_does_not_say_of_somebody_is_unknown() {
    let bare = |number: u32| {
        json!({"@odata.type": "#microsoft.graph.user", "id": id(number),
        "displayName": null, "mail": null, "userPrincipalName": null, "userType": null,
        "accountEnabled": null})
    };
    // A sign-in that holds the permission for groups and not that for users.
    let scope = format!("{} GroupMember.ReadBasic.All", graph_scope(Access::Read));
    let sales = [given(8, "Sales", &security(1), 4, "Read")];
    let harness = site(&scope, &sales, &[]).await;
    let itself = named(1, "Sales", Value::Null);
    harness.json(GRAPH, &directory_group(&id(1)), itself).await;
    members(&harness, 1, &[bare(91), bare(93)]).await;
    let answer = harness.run(&ARGS).await.expect(0).json();
    assert_eq!(answer["count"], 2);
    let group = &answer["results"]["groups"][0];
    assert_eq!(group["state"], "maybe incomplete", "{answer:#}");
    assert_eq!(group["userFields"], "not sent");
    let reason = group["reasons"][0].as_str().unwrap();
    assert_eq!(
        reason,
        "Microsoft Graph gave only an id for 2 of the people in it, and not who they are: this \
         sign-in does not hold User.Read.All"
    );
    assert_eq!(
        answer["results"]["directoryLookup"]["userPermission"],
        "not held"
    );
    assert_eq!(answer["outcome"]["complete"], Value::Null);
    let note = answer["outcome"]["note"].as_str().unwrap();
    assert!(note.contains("or by name"), "{note}");
    let shown = harness.run(&ARGS[..3]).await.expect(0).stdout();
    assert!(
        shown.contains("this sign-in does not hold User.Read.All"),
        "{shown}"
    );

    // The same from a token that names the permission, with an entry that
    // does not say what it is: that one is a failure to read.
    let harness = site_of_sales().await;
    let itself = named(1, "Sales", Value::Null);
    harness.json(GRAPH, &directory_group(&id(1)), itself).await;
    let unsaid = json!({"id": id(92)});
    // Somebody of whom Graph says all but `externalUserState` is listed.
    let mut kim = directory_user(1, "Kim", "kim@contoso.example", false);
    kim.as_object_mut().unwrap().remove("externalUserState");
    members(&harness, 1, &[bare(91), unsaid, kim]).await;
    let answer = harness.run(&ARGS).await.expect(4).json();
    assert_eq!(
        listed(&answer),
        [
            "- | unknown | null | Sales members []",
            "Kim | member | true | Sales members []"
        ],
        "{answer:#}"
    );
    assert_eq!(
        answer["results"]["people"][1]["externalUserState"],
        Value::Null
    );
    let group = &answer["results"]["groups"][0];
    assert_eq!(group["state"], "incomplete");
    assert_eq!(group["userFields"], "not sent");
    assert_eq!(group["guestOrMemberNotSaid"], 1);
    let reasons = group["reasons"].to_string();
    assert!(reasons.contains("which takes User.Read.All"), "{reasons}");
    let reason = answer["outcome"]["reasons"][0].as_str().unwrap();
    assert!(
        reason.ends_with("Microsoft Graph did not say what 1 of its members are"),
        "{reason}"
    );
    let run = harness.run(&[&ARGS[..3], &["--verbose"]].concat()).await;
    let run = run.expect(4);
    let said = "Microsoft Graph did not send userType and accountEnabled";
    assert!(run.stderr().contains(said), "{}", run.stderr());
    assert!(run.stdout().contains("unknown"), "{}", run.stdout());
    // The address in the trace keeps the switch for a count.
    assert!(run.stderr().contains("%24count=true"), "{}", run.stderr());
}

/// `access show` and `site admins` name a group of the directory and not who
/// is in it: they say which command does, and only when there is such a
/// group. Neither asks Graph.
#[tokio::test]
async fn what_shows_a_group_of_the_directory_points_to_the_command_that_looks_inside() {
    const POINTS: &str = "'spo access people <site>' lists who is in";
    let owners = given(5, "Finance Owners", "Finance Owners", 8, "Full Control");
    let sales = given(8, "Sales", &security(1), 4, "Read");
    let team = json!({"Id": 9, "Title": "Finance team Owners", "PrincipalType": 4,
                      "LoginName": format!("{}_o", team(3)), "IsSiteAdmin": true});
    // A group that is not of the directory: everyone.
    let everyone = json!({"Id": 7, "Title": "Everyone", "PrincipalType": 4,
                          "LoginName": "c:0(.s|true", "IsSiteAdmin": true});
    for (on_the_site, admin, in_directory) in [
        (vec![owners.clone(), sales], team, true),
        (vec![owners], everyone, false),
    ] {
        let harness = site(&directory_scope(Access::Read), &on_the_site, &[admin]).await;
        let target = format!(
            "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2F{TENANT}%2F\
             sites%2Ffinance%27"
        );
        let web = json!({"value": format!("https://{TENANT}/sites/finance")});
        harness.json(TENANT, &target, web).await;
        let mask = json!({"EffectiveBasePermissions": {"High": "432", "Low": "1011030767"}});
        let target = format!("{API}/EffectiveBasePermissions");
        harness.json(TENANT, &target, mask).await;
        let target = format!("{API}/sitegroups(5)/users?$select={}", Member::SELECT);
        harness.json(TENANT, &target, counted(&[])).await;
        let target = format!("{API}?$select=HasUniqueRoleAssignments");
        let own = json!({"HasUniqueRoleAssignments": true});
        harness.json(TENANT, &target, own).await;

        for command in [["access", "show"], ["site", "admins"]] {
            let args = [&command[..], &["/sites/finance", "--json"]].concat();
            let answer = harness.run(&args).await.expect(0).json();
            let note = answer["outcome"]["note"].as_str().unwrap();
            assert!(note.contains("are not shown"), "{command:?}: {note}");
            assert_eq!(note.contains(POINTS), in_directory, "{command:?}: {note}");
            let run = harness.run(&args[..3]).await.expect(0);
            let said = run.stderr();
            assert!(said.contains("note: the people inside"), "{said}");
            assert_eq!(said.contains(POINTS), in_directory, "{command:?}: {said}");
        }
        assert!(harness.asked(GRAPH).await.is_empty());
    }
}

/// `doctor` says whether the token lets a command look inside, with the
/// permission named, and asks Graph nothing for it.
#[tokio::test]
async fn doctor_shows_whether_groups_of_the_directory_can_be_looked_into() {
    const CURRENT_USER: &str = "/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin";
    let read = graph_scope(Access::Write);
    for (scope, status, evidence, of_the_command) in [
        (
            directory_scope(Access::Write),
            "have",
            "the Graph token holds GroupMember.ReadBasic.All, and User.Read.All; it does not name \
             GroupMember.Read.All, which Microsoft documents for the owners of a Microsoft 365 \
             group: spo asks for them all the same, and they have been read without it",
            None,
        ),
        (
            format!("{read} GroupMember.Read.All"),
            "have",
            "the Graph token holds GroupMember.Read.All, but not User.Read.All, so who is a \
             guest and whose account is disabled may stay unknown",
            None,
        ),
        (
            read.clone(),
            "missing",
            "the Graph token holds neither GroupMember.ReadBasic.All nor GroupMember.Read.All; an \
             administrator can consent to one, and to User.Read.All, for the app. Until then \
             such a group stays 'not known'",
            Some("the graph token does not hold GroupMember.ReadBasic.All"),
        ),
        (
            String::new(),
            "unknown",
            "the Graph token does not show whether it holds GroupMember.ReadBasic.All or \
             GroupMember.Read.All",
            None,
        ),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        harness.store_sign_in(Access::Write, &scope);
        let root = json!({"siteCollection": {"hostname": TENANT}});
        harness.json(GRAPH, ROOT_SITE, root).await;
        for host in [TENANT, MY] {
            harness.json(host, CURRENT_USER, json!({"Id": 1})).await;
        }
        let answer = harness.run(&["doctor", "--json"]).await.expect(0).json();
        let checks = answer["results"]["checks"].as_array().unwrap();
        let check = |name: &str| {
            checks
                .iter()
                .find(|check| check["check"] == name)
                .unwrap_or_else(|| panic!("{name}: {answer:#}"))
        };
        let inside = check("look inside directory groups");
        assert_eq!(inside["section"], "Directory");
        assert_eq!(inside["status"], status, "{scope}");
        assert_eq!(inside["evidence"], evidence, "{scope}");
        // The command works either way, so it is never "missing" for this.
        let revoke = check("link revoke");
        assert_ne!(revoke["status"], "missing");
        let said = revoke["evidence"].as_str().unwrap();
        match of_the_command {
            Some(lacks) => assert!(said.contains(lacks), "{said}"),
            None => assert!(!said.contains("GroupMember"), "{said}"),
        }
        assert_eq!(harness.asked(GRAPH).await.len(), 1);
    }
}

/// No recording has this command. Who was given access, who is in a group of
/// the site and who administers it: each list is cut short once.
#[tokio::test]
async fn a_list_of_the_site_that_was_cut_short_is_not_whole() {
    let select = Assignment::SELECT.replace('/', "%2F");
    let given_there =
        format!("{API}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings");
    let in_the_group = format!("{API}/sitegroups(5)/users?$select={}", Member::SELECT);
    let admins = format!(
        "{API}/siteusers?$select={}&$filter=IsSiteAdmin%20eq%20true",
        Member::SELECT
    );
    let visitors = [given(5, "Visitors", "Visitors", 8, "Read")];
    let alex = json!({"Id": 1, "Title": "Alex Wilber", "Email": ALEX, "PrincipalType": 1,
                      "LoginName": format!("i:0#.f|membership|{ALEX}"), "IsSiteAdmin": true});
    for (cut, items) in [
        (None, vec![]),
        (Some(&given_there), visitors.to_vec()),
        (Some(&in_the_group), vec![]),
        (Some(&admins), vec![alex]),
    ] {
        let harness = site(&directory_scope(Access::Read), &visitors, &[]).await;
        harness.json(TENANT, &in_the_group, counted(&[])).await;
        if let Some(target) = cut {
            let mut part = values(&items);
            part["odata.nextLink"] = format!("https://{FOREIGN}/more").into();
            let answer = json_response(200, part);
            harness.first(TENANT, target, 1, answer).await;
        }
        let code = if cut.is_some() { 4 } else { 0 };
        let outcome = harness.run(&ARGS).await.expect(code).json()["outcome"].clone();
        let reasons = outcome["reasons"].to_string();
        assert_eq!(outcome["complete"], cut.is_none(), "{cut:?}: {outcome}");
        assert_eq!(
            reasons.contains("leads to another host"),
            cut.is_some(),
            "{reasons}"
        );
    }
}
