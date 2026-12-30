//! `access outside`, whole, against mock hosts.

mod support;

use ms_spo_cli::model::access::Assignment;
use ms_spo_cli::model::group::{Group, Member};
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;

const API: &str = "/sites/finance/_api/web";
const LIST: &str = "00000000-0000-4000-8000-000000000071";
const PAT: &str = "i:0#.f|membership|pat_fabrikam.example#ext#@contoso.onmicrosoft.com";
const LINK: &str = "00000000-0000-4000-8000-000000000061";
const ITEM: &str = "00000000-0000-4000-8000-000000000062";

fn given(id: u32, title: &str, login: &str, kind: u32, role: (&str, u32)) -> Value {
    json!({"PrincipalId": id,
           "Member": {"Id": id, "Title": title, "LoginName": login, "PrincipalType": kind},
           "RoleDefinitionBindings": [{"Id": role.1, "Name": role.0, "RoleTypeKind": role.1}]})
}

const READ: (&str, u32) = ("Read", 2);
const LIMITED: (&str, u32) = ("Limited Access", 1);

fn link(kind: &str) -> String {
    format!("SharingLinks.{ITEM}.{kind}.{LINK}")
}

fn values(values: &[Value]) -> Value {
    json!({ "value": values })
}

/// The rows of the library that were asked about, with what was given on each.
fn batch(ids: &[u32]) -> String {
    let select: Vec<String> = Assignment::SELECT
        .split(',')
        .map(|name| format!("RoleAssignments%2F{}", name.replace('/', "%2F")))
        .collect();
    let filter: Vec<String> = ids.iter().map(|id| format!("Id%20eq%20{id}")).collect();
    format!(
        "{API}/lists(guid'{LIST}')/items?$top={}&$select=Id,{}\
         &$expand=RoleAssignments%2FMember,RoleAssignments%2FRoleDefinitionBindings&$filter={}",
        ids.len(),
        select.join(","),
        filter.join("%20or%20")
    )
}

/// A site with one library of four files, three with permissions of their own.
async fn site(harness: &Harness, on_the_site: &[Value], administers: bool) {
    site_of(harness, on_the_site, administers, 4).await;
}

/// The same with this many files, all but the first with their own.
async fn site_of(harness: &Harness, on_the_site: &[Value], administers: bool, files: u32) {
    let on_docs = [given_to_everyone()];
    site_with(harness, on_the_site, administers, files, 1, &on_docs).await;
}

/// The same with a list of this kind, 1 for a library, and what is given on it.
async fn site_with(
    harness: &Harness,
    on_the_site: &[Value],
    administers: bool,
    files: u32,
    kind: u32,
    on_docs: &[Value],
) {
    let select = Assignment::SELECT.replace('/', "%2F");
    let given = |at: &str| {
        format!("{at}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings")
    };
    harness.json(TENANT, &given(API), values(on_the_site)).await;
    let docs = format!("{API}/GetList('%2Fsites%2Ffinance%2FDocs')");
    harness.json(TENANT, &given(&docs), values(on_docs)).await;
    let groups = [
        json!({"Id": 5, "Title": "Finance Visitors"}),
        json!({"Id": 21, "Title": link("AnonymousView")}),
        json!({"Id": 22, "Title": link("Flexible")}),
        json!({"Id": 23, "Title": link("OrganizationEdit")}),
        json!({"Id": 24, "Title": link("AnonymousEdit")}),
    ];
    let target = format!("{API}/sitegroups?$select={}", Group::SELECT);
    harness.json(TENANT, &target, values(&groups)).await;
    let users = [
        json!({"Id": 1, "Title": "Alex Wilber", "Email": ALEX, "PrincipalType": 1,
               "LoginName": format!("i:0#.f|membership|{ALEX}"), "IsSiteAdmin": true}),
        json!({"Id": 34, "Title": "Pat", "Email": "pat@fabrikam.example", "LoginName": PAT,
               "PrincipalType": 1, "IsSiteAdmin": false}),
    ];
    let target = format!("{API}/siteusers?$select={}", Member::SELECT);
    harness.json(TENANT, &target, values(&users)).await;
    let target = format!("{API}?$select=HasUniqueRoleAssignments");
    let own = json!({"HasUniqueRoleAssignments": true});
    harness.json(TENANT, &target, own).await;
    let target = format!(
        "{API}/lists?$select=Id,Title,BaseType,BaseTemplate,ItemCount,Hidden,Created,\
         LastItemModifiedDate,RootFolder%2FServerRelativeUrl,HasUniqueRoleAssignments\
         &$expand=RootFolder&$filter=Hidden%20eq%20false"
    );
    let list = json!({"Id": LIST, "Title": "Docs", "BaseType": kind, "ItemCount": files,
                      "Hidden": false, "HasUniqueRoleAssignments": true,
                      "RootFolder": {"ServerRelativeUrl": "/sites/finance/Docs"}});
    harness.json(TENANT, &target, values(&[list])).await;
    let target = format!("{API}/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin");
    let me = json!({"Id": 1, "IsSiteAdmin": administers});
    harness.json(TENANT, &target, me).await;
    let rows: Vec<Value> = (1..=files)
        .map(|id| {
            json!({"Id": id, "FileRef": format!("/sites/finance/Docs/{id}.txt"),
                   "FileSystemObjectType": 0, "HasUniqueRoleAssignments": id > 1})
        })
        .collect();
    let target = format!(
        "{API}/lists(guid'{LIST}')/items?$top=500\
         &$select=Id,FileRef,FileSystemObjectType,HasUniqueRoleAssignments"
    );
    harness.json(TENANT, &target, values(&rows)).await;
}

fn given_to_everyone() -> Value {
    given(7, "Everyone", "c:0(.s|true", 4, READ)
}

fn files() -> Vec<Value> {
    let row = |id: u32, given: &[Value]| json!({"Id": id, "RoleAssignments": given});
    vec![
        row(
            2,
            &[
                given(21, &link("AnonymousView"), &link("AnonymousView"), 8, READ),
                // What stands for the same link, and says nothing new.
                given(
                    40,
                    "SLinkClaim.a.b",
                    &format!("c:0u.c|tenant|a.{}", LINK.replace('-', "")),
                    4,
                    READ,
                ),
                given(5, "Finance Visitors", "Finance Visitors", 8, LIMITED),
            ],
        ),
        row(
            3,
            &[given(22, &link("Flexible"), &link("Flexible"), 8, READ)],
        ),
        row(
            4,
            &[
                given(34, "Pat", PAT, 1, READ),
                given(
                    23,
                    &link("OrganizationEdit"),
                    &link("OrganizationEdit"),
                    8,
                    READ,
                ),
            ],
        ),
    ]
}

async fn members(harness: &Harness, group: u32, people: &[(u32, &str, &str)]) {
    let people: Vec<Value> = people
        .iter()
        .map(|(id, title, login)| {
            json!({"Id": id, "Title": title, "LoginName": login, "PrincipalType": 1})
        })
        .collect();
    let target = format!("{API}/sitegroups({group})/users?$select={}", Member::SELECT);
    harness.json(TENANT, &target, values(&people)).await;
}

/// The request that reads several groups with their members ahead.
fn many(ids: &[u32]) -> String {
    let select: Vec<String> = Member::SELECT
        .split(',')
        .map(|name| format!("Users%2F{name}"))
        .collect();
    let filter: Vec<String> = ids.iter().map(|id| format!("Id%20eq%20{id}")).collect();
    format!(
        "{API}/sitegroups?$select=Id,{}&$expand=Users&$filter={}",
        select.join(","),
        filter.join("%20or%20")
    )
}

/// Where Microsoft Graph has what is given on a file of the library.
fn links_of(file: u32) -> String {
    format!(
        "/v1.0/sites/contoso.sharepoint.com:/sites/finance:/lists/{LIST}/items/{file}\
         /driveItem/permissions"
    )
}

/// A link as Microsoft Graph shows it.
fn scope(id: &str, scope: &str) -> Value {
    json!({"id": id, "roles": ["read"], "link": {"type": "view", "scope": scope}})
}

/// Audience, way and place of each entry.
fn found(answer: &Value) -> Vec<String> {
    answer["results"]["access"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| {
            format!(
                "{} | {} | {}",
                one["audience"].as_str().unwrap(),
                one["via"].as_str().unwrap(),
                one["path"].as_str().unwrap()
            )
        })
        .collect()
}

#[tokio::test]
async fn whoever_is_outside_is_found_whichever_way_they_come_in() {
    let harness = Harness::signed_in(Access::Read).await;
    let team = "c:0o.c|federateddirectoryclaimprovider|00000000-0000-4000-8000-000000000003";
    let on_the_site = [
        given(5, "Finance Visitors", "Finance Visitors", 8, READ),
        given(8, "Finance team", team, 4, READ),
        // The older claim for all users, and the organisation's own people.
        given(9, "All Users (windows)", "c:0!.s|windows", 4, READ),
        given(
            10,
            "Everyone except external users",
            "c:0-.f|rolemanager|spo-grid-all-users/00000000-0000-4000-8000-000000000002",
            4,
            READ,
        ),
    ];
    site(&harness, &on_the_site, true).await;
    let alex = format!("i:0#.f|membership|{ALEX}");
    members(&harness, 5, &[(1, "Alex Wilber", &alex), (34, "Pat", PAT)]).await;
    members(&harness, 22, &[(1, "Alex Wilber", &alex), (34, "Pat", PAT)]).await;
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&files()))
        .await;

    let args = ["access", "outside", "/sites/finance", "--json"];
    let answer = harness.run(&args).await.expect(0).json();
    let docs = "/sites/finance/Docs";
    let outside = [
        "guest | group | /sites/finance".to_owned(),
        "all users (windows); guests if the tenant says so | direct | /sites/finance".to_owned(),
        format!("everyone; guests if the tenant says so | direct | {docs}"),
        format!("anyone with the link | link | {docs}/2.txt"),
        format!("guest | link | {docs}/3.txt"),
        format!("guest | direct | {docs}/4.txt"),
    ];
    assert_eq!(found(&answer), outside);
    let access = &answer["results"]["access"];
    // Whether guests count as everyone was not read, and is not guessed.
    assert_eq!(
        access[2]["everyone"],
        json!({"claim": "everyone", "guestsIncluded": null, "setting": "ShowEveryoneClaim",
               "settingRead": false, "settingValue": null,
               "says": "everyone in the organisation; whether guests are included depends on a \
                        tenant setting that was not read (ShowEveryoneClaim)"})
    );
    assert_eq!(access[1]["everyone"]["claim"], "all users (windows)");
    assert_eq!(access[1]["everyone"]["setting"], "ShowAllUsersClaim");
    assert_eq!(access[1]["everyone"]["guestsIncluded"], Value::Null);
    assert_eq!(access[0]["everyone"], Value::Null);
    // A role comes without the address, and the users of the site have it.
    assert_eq!(access[5]["email"], "pat@fabrikam.example");
    assert_eq!(access[0]["group"], "Finance Visitors");
    assert_eq!(access[3]["linkId"], LINK);
    // One link is on nothing that was met.
    let lost = &answer["results"]["linksNotSeenInUse"];
    assert_eq!(lost.as_array().unwrap().len(), 1, "{lost}");
    assert_eq!(lost[0]["itemId"], ITEM);
    // Each guest once, however many ways in they have.
    let guests = &answer["results"]["guests"];
    assert_eq!(guests.as_array().unwrap().len(), 1, "{guests}");
    assert_eq!(guests[0]["email"], "pat@fabrikam.example");
    assert_eq!(guests[0]["places"], 3);
    // Nobody can tell whether a guest is in the team.
    let groups = &answer["results"]["groupsNotLookedInto"];
    assert_eq!(groups.as_array().unwrap().len(), 1, "{groups}");
    assert_eq!(groups[0]["title"], "Finance team");
    assert_eq!(answer["outcome"]["complete"], Value::Null);
    // Why not: the groups, and that no list of who was given what has a total.
    let note = answer["outcome"]["note"].to_string();
    assert!(note.contains("SharePoint does not show who is"), "{note}");
    assert_no_total(&answer, "SharePoint");

    // Without the option nobody is asked about a link whose kind does not tell.
    assert_eq!(answer["results"]["linksNotChecked"], Value::Null);
    harness
        .json(GRAPH, &links_of(3), values(&[scope(LINK, "users")]))
        .await;
    let args = [&args[..], &["--include-organization"]].concat();
    let answer = harness.run(&args).await.expect(0).json();
    assert_eq!(answer["results"]["linksNotChecked"], json!([]));
    let with_link = format!("the organisation, with the link | link | {docs}/4.txt");
    assert_eq!(found(&answer).len(), 8);
    assert!(found(&answer).contains(&with_link), "{answer:#}");
    // The organisation's own people: no guests, and no setting to read.
    let staff = answer["results"]["access"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["audience"] == "everyone except guests")
        .unwrap();
    assert_eq!(staff["everyone"]["guestsIncluded"], false);
    assert_eq!(staff["everyone"]["setting"], Value::Null);

    let run = harness
        .run(&["access", "outside", "/sites/finance"])
        .await
        .expect(0);
    let shown = run.stdout();
    assert!(shown.contains("Finance team"), "{shown}");
    for line in [
        "everyone in the organisation; whether guests are included depends on a tenant setting \
         that was not read (ShowEveryoneClaim)",
        "the older claim \"All Users (windows)\", which probably stands for everyone in the \
         organisation (not confirmed); whether guests are included depends on a tenant setting \
         that was not read (ShowAllUsersClaim)",
    ] {
        assert!(shown.contains(line), "{line}\n{shown}");
    }
    assert!(!shown.contains("guests included"), "{shown}");
    assert!(shown.contains("pat@fabrikam.example, 3 places"), "{shown}");
    assert!(
        shown.contains("1, expired, to something deleted"),
        "{shown}"
    );
}

#[tokio::test]
async fn a_site_without_guests_says_so_only_when_all_was_seen() {
    // A file that does not come back in the answer was not looked at.
    let harness = Harness::signed_in(Access::Read).await;
    site(&harness, &[], true).await;
    members(&harness, 22, &[]).await;
    let mut rows = files();
    rows.pop();
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
        .await;
    let args = ["access", "outside", "/sites/finance", "--json"];
    let answer = harness.run(&args).await.expect(4).json();
    let reasons = answer["outcome"]["reasons"].to_string();
    assert!(reasons.contains("for 1 entries"), "{reasons}");

    // Neither were lists that SharePoint leaves out.
    let harness = Harness::signed_in(Access::Read).await;
    site(&harness, &[], false).await;
    members(&harness, 22, &[]).await;
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&files()))
        .await;
    let answer = harness.run(&args).await.expect(4).json();
    let reasons = answer["outcome"]["reasons"].to_string();
    assert!(reasons.contains("left out whole lists"), "{reasons}");

    // A list that is refused is named, and the rest is told.
    let harness = Harness::signed_in(Access::Read).await;
    site(&harness, &[], true).await;
    let refused = sharepoint_error(
        500,
        "-2147024860, Microsoft.SharePoint.SPQueryThrottledException",
    );
    harness.on(TENANT, &batch(&[2, 3, 4]), refused).await;
    let answer = harness.run(&args).await.expect(4).json();
    let reasons = answer["outcome"]["reasons"].to_string();
    assert!(reasons.contains("3 files, folders or rows"), "{reasons}");
    assert_eq!(found(&answer).len(), 1);
}

/// What cannot be placed is told, and never passed over.
#[tokio::test]
async fn what_it_cannot_place_is_not_an_all_clear() {
    let args = ["access", "outside", "/sites/finance", "--json"];
    let one = |row: Value| {
        let mut rows = files();
        for other in &mut rows {
            other["RoleAssignments"] = json!([]);
        }
        rows[0]["RoleAssignments"] = json!([row]);
        values(&rows)
    };
    let mut nameless = given(34, "Pat", PAT, 1, READ);
    nameless["Member"]["LoginName"] = Value::Null;
    let mut stranger = nameless.clone();
    stranger["Member"]["Id"] = json!(99);
    let new_kind = given(25, &link("FlexibleNew"), &link("FlexibleNew"), 8, READ);
    let claim = given(40, "SLinkClaim.a.b", "c:0u.c|tenant|a.0000", 4, READ);
    let file = "/sites/finance/Docs/2.txt";
    for (row, code, wanted) in [
        // The users of the site say who it is.
        (nameless, 0, format!("guest | direct | {file}")),
        (stranger, 4, String::new()),
        (
            new_kind,
            0,
            format!("a link, for whom is not known | link | {file}"),
        ),
        // Without the link's own group, this is all that shows it.
        (claim, 0, format!("anyone with the link | link | {file}")),
    ] {
        let harness = Harness::signed_in(Access::Read).await;
        site(&harness, &[], true).await;
        harness.json(TENANT, &batch(&[2, 3, 4]), one(row)).await;
        let answer = harness.run(&args).await.expect(code).json();
        let found = found(&answer);
        assert_eq!(found.get(1).cloned().unwrap_or_default(), wanted);
    }

    // With a table too, the reader learns which groups were not looked into.
    let harness = Harness::signed_in(Access::Read).await;
    let auditors = "c:0t.c|tenant|00000000-0000-4000-8000-000000000004";
    let on_the_site = [given(8, "Auditors", auditors, 4, READ)];
    site(&harness, &on_the_site, true).await;
    let rows: Vec<Value> = (2..=4)
        .map(|id| json!({"Id": id, "RoleAssignments": []}))
        .collect();
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
        .await;
    let run = harness.run(&["access", "outside", "/sites/finance", "--plain"]);
    let told = run.await.expect(0).stderr();
    assert!(told.contains("a guest can be in one"), "{told}");
}

/// Minutes of reading are not thrown away for what fails at the end.
#[tokio::test]
async fn a_late_failure_keeps_what_was_found() {
    let harness = Harness::signed_in(Access::Read).await;
    let on_the_site = [given(34, "Pat", PAT, 1, READ)];
    site(&harness, &on_the_site, true).await;
    let gone = sharepoint_error(410, "-1, System.Exception");
    harness.on(TENANT, &batch(&[2, 3, 4]), gone).await;
    let args = ["access", "outside", "/sites/finance", "--json"];
    let answer = harness.run(&args).await.expect(4).json();
    assert_eq!(found(&answer).len(), 2, "{answer:#}");
    let reasons = answer["outcome"]["reasons"].to_string();
    assert!(reasons.contains("the rest was not looked at"), "{reasons}");
}

/// Many links are read together. What does not come so is asked for alone, and
/// nobody is lost.
#[tokio::test]
async fn groups_are_read_together_and_none_is_lost() {
    let harness = Harness::signed_in(Access::Read).await;
    site(&harness, &[], true).await;
    let row = |id: u32| {
        let title = link("Flexible");
        json!({"Id": id, "RoleAssignments": [given(id + 20, &title, &title, 8, READ)]})
    };
    let mut last = row(4);
    for group in 25..=28 {
        let more = given(group, &link("Flexible"), &link("Flexible"), 8, READ);
        last["RoleAssignments"].as_array_mut().unwrap().push(more);
    }
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&[row(2), row(3), last]))
        .await;
    let select: Vec<String> = Member::SELECT
        .split(',')
        .map(|name| format!("Users%2F{name}"))
        .collect();
    let target = format!(
        "{API}/sitegroups?$select=Id,{}&$expand=Users\
         &$filter=Id%20eq%2022%20or%20Id%20eq%2023%20or%20Id%20eq%2024%20or%20Id%20eq%2025%20or%20Id%20eq%2026%20or%20Id%20eq%2027%20or%20Id%20eq%2028",
        select.join(",")
    );
    let person = |id: u32, title: &str, login: &str| json!({"Id": id, "Title": title, "LoginName": login, "PrincipalType": 1});
    // The first is there, the second is so large that it may be cut short, the
    // third is missing, and of the last there is more.
    let crowd: Vec<Value> = (100..200)
        .map(|id| person(id, "Somebody", "i:0#.f|membership|somebody@contoso.example"))
        .collect();
    // One came twice, and one has a member whom nobody can name.
    let empty = json!({"Id": 26, "Users": []});
    let cut = json!({"Id": 28, "Users": [{"Title": "Pat", "LoginName": PAT}]});
    let bare = json!({"Id": 28, "Users": []});
    let nameless = json!({"Id": 27, "Users": [{"Title": "Pat", "LoginName": PAT}]});
    let mut rest = json!({"Id": 25, "Users": []});
    rest[format!("Users@{}", "odata.nextLink")] = json!("sitegroups(25)/users?$skiptoken=1");
    let groups = [
        json!({"Id": 22, "Users": [person(34, "Pat", PAT)]}),
        json!({"Id": 23, "Users": crowd}),
        rest,
        json!({"Id": 26, "Users": [person(34, "Pat", PAT)]}),
        empty,
        bare,
        cut,
        nameless,
    ];
    harness.json(TENANT, &target, values(&groups)).await;
    members(&harness, 23, &[(34, "Pat", PAT)]).await;
    members(&harness, 24, &[(34, "Pat", PAT)]).await;
    for group in 25..=28 {
        members(&harness, group, &[(34, "Pat", PAT)]).await;
    }
    let args = ["access", "outside", "/sites/finance", "--json"];
    let answer = harness.run(&args).await.expect(0).json();
    let docs = "/sites/finance/Docs";
    let wanted = [2, 3, 4, 4, 4, 4, 4].map(|id| format!("guest | link | {docs}/{id}.txt"));
    assert_eq!(found(&answer)[1..], wanted);
    assert_eq!(answer["results"]["guests"][0]["places"], 3);
}

/// Every list that the report reads has to carry a total for the report to be
/// called complete. Each of them without one, by itself, makes it `null`.
#[tokio::test]
async fn one_list_without_a_total_is_enough_to_not_call_it_complete() {
    let select = Assignment::SELECT.replace('/', "%2F");
    let given_at = |at: &str| {
        format!("{at}/RoleAssignments?$select={select}&$expand=Member,RoleDefinitionBindings")
    };
    let docs = format!("{API}/GetList('%2Fsites%2Ffinance%2FDocs')");
    let counted = |list: &[Value], with: bool| {
        let mut answer = values(list);
        if with {
            answer["odata.count"] = list.len().into();
        }
        answer
    };
    let visitors = given(5, "Finance Visitors", "Finance Visitors", 8, READ);
    let members_of =
        |group: u32| format!("{API}/sitegroups({group})/users?$select={}", Member::SELECT);
    let pat = json!({"Id": 34, "Title": "Pat", "LoginName": PAT, "PrincipalType": 1});
    // Which list comes without its total. "rows" is what was given on a row,
    // which comes inside the answer about the rows; groups that are read
    // together come only after such rows.
    for without in ["none", "site", "users", "list", "group", "rows"] {
        let harness = Harness::signed_in(Access::Read).await;
        let has = |name: &str| without != name;
        let on_the_site = [visitors.clone()];
        let people = counted(std::slice::from_ref(&pat), has("group"));
        harness.json(TENANT, &members_of(5), people).await;
        let answer = counted(&on_the_site, has("site"));
        harness.json(TENANT, &given_at(API), answer).await;
        let answer = counted(&[given_to_everyone()], has("list"));
        harness.json(TENANT, &given_at(&docs), answer).await;
        let groups = [json!({"Id": 5, "Title": "Finance Visitors"})];
        let target = format!("{API}/sitegroups?$select={}", Group::SELECT);
        harness.json(TENANT, &target, values(&groups)).await;
        let users = [
            json!({"Id": 1, "Title": "Alex Wilber", "Email": ALEX, "PrincipalType": 1,
                   "LoginName": format!("i:0#.f|membership|{ALEX}"), "IsSiteAdmin": true}),
            json!({"Id": 34, "Title": "Pat", "Email": "pat@fabrikam.example",
                   "LoginName": PAT, "PrincipalType": 1, "IsSiteAdmin": false}),
        ];
        let target = format!("{API}/siteusers?$select={}", Member::SELECT);
        let answer = counted(&users, has("users"));
        harness.json(TENANT, &target, answer).await;
        let target = format!("{API}?$select=HasUniqueRoleAssignments");
        let own = json!({"HasUniqueRoleAssignments": true});
        harness.json(TENANT, &target, own).await;
        let target = format!(
            "{API}/lists?$select=Id,Title,BaseType,BaseTemplate,ItemCount,Hidden,Created,\
             LastItemModifiedDate,RootFolder%2FServerRelativeUrl,HasUniqueRoleAssignments\
             &$expand=RootFolder&$filter=Hidden%20eq%20false"
        );
        let list = json!({"Id": LIST, "Title": "Docs", "BaseType": 1, "ItemCount": 2,
                          "Hidden": false, "HasUniqueRoleAssignments": true,
                          "RootFolder": {"ServerRelativeUrl": "/sites/finance/Docs"}});
        harness.json(TENANT, &target, values(&[list])).await;
        let target = format!("{API}/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin");
        let me = json!({"Id": 1, "IsSiteAdmin": true});
        harness.json(TENANT, &target, me).await;
        // One file has permissions of its own only where that is the case.
        let rows: Vec<Value> = (1..=2)
            .map(|id| {
                json!({"Id": id, "FileRef": format!("/sites/finance/Docs/{id}.txt"),
                       "FileSystemObjectType": 0,
                       "HasUniqueRoleAssignments": id == 2 && without == "rows"})
            })
            .collect();
        let target = format!(
            "{API}/lists(guid'{LIST}')/items?$top=500\
             &$select=Id,FileRef,FileSystemObjectType,HasUniqueRoleAssignments"
        );
        harness.json(TENANT, &target, values(&rows)).await;
        if without == "rows" {
            // The count is of the rows, not of what was given on each.
            let row = json!({"Id": 2, "RoleAssignments": [given_to_everyone()]});
            let answer = counted(&[row], true);
            harness.json(TENANT, &batch(&[2]), answer).await;
        }
        let args = ["access", "outside", "/sites/finance", "--json"];
        let answer = harness.run(&args).await.expect(0).json();
        let outcome = &answer["outcome"];
        assert!(outcome.get("complete").is_some(), "{without}: {outcome}");
        if without == "none" {
            assert_eq!(outcome["complete"], true, "{without}: {outcome}");
            let note = outcome["note"].to_string();
            assert!(!note.contains("no total to compare"), "{note}");
        } else {
            assert_no_total(&answer, "SharePoint");
        }
        assert!(!found(&answer).is_empty(), "{without}: {answer:#}");
    }
}

/// What was given on a row, or the roles of one of those, can come cut short
/// inside the answer about the rows, and says so itself.
#[tokio::test]
async fn what_comes_cut_short_inside_an_answer_is_not_whole() {
    let args = ["access", "outside", "/sites/finance", "--json"];
    for (at, key, value) in [
        ("row", "RoleAssignments odata.nextLink", json!("more")),
        ("row", "RoleAssignments odata.count", json!("9")),
        (
            "given",
            "RoleDefinitionBindings odata.nextLink",
            json!("more"),
        ),
        ("given", "RoleDefinitionBindings odata.count", json!(2)),
    ] {
        let harness = Harness::signed_in(Access::Read).await;
        site(&harness, &[], true).await;
        members(&harness, 22, &[]).await;
        // Written apart, so that it does not look like an address.
        let key = key.replace(' ', "@");
        let mut rows = files();
        match at {
            "row" => rows[0][key.as_str()] = value,
            _ => rows[0]["RoleAssignments"][0][key.as_str()] = value,
        }
        harness
            .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
            .await;
        let answer = harness.run(&args).await.expect(4).json();
        assert_eq!(answer["outcome"]["complete"], false, "{key}");
        let reasons = answer["outcome"]["reasons"].to_string();
        assert!(
            reasons.contains("only a part of what is inside"),
            "{key}: {reasons}"
        );
    }
    // A count that is not above what came takes nothing away.
    let harness = Harness::signed_in(Access::Read).await;
    site(&harness, &[], true).await;
    members(&harness, 22, &[]).await;
    let mut rows = files();
    let came = rows[0]["RoleAssignments"].as_array().unwrap().len();
    rows[0]["RoleAssignments odata.count".replace(' ', "@")] = came.into();
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
        .await;
    harness.run(&args).await.expect(0);
}

const TEAM: &str = "00000000-0000-4000-8000-000000000003";

/// The site, with a Microsoft 365 group that may read it, for a sign-in that
/// may ask the directory.
async fn site_of_a_team() -> Harness {
    let harness = Harness::signed_in(Access::Read).await;
    harness.store_sign_in(Access::Read, &directory_scope(Access::Read));
    let team = format!("c:0o.c|federateddirectoryclaimprovider|{TEAM}");
    let on_the_site = [given(8, "Finance team Members", &team, 4, READ)];
    site(&harness, &on_the_site, true).await;
    let row = |id: u32| json!({"Id": id, "RoleAssignments": [given_to_everyone()]});
    let rows = [row(2), row(3), row(4)];
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
        .await;
    harness
}

/// A guest in a group of the directory is counted, with the group that lets
/// them in.
#[tokio::test]
async fn a_guest_in_a_group_of_the_directory_is_found() {
    let harness = site_of_a_team().await;
    let named = json!({"id": TEAM, "displayName": "Finance team", "visibility": "Private"});
    harness.json(GRAPH, &directory_group(TEAM), named).await;
    let pat = "pat_fabrikam.example#EXT#@contoso.onmicrosoft.com";
    let people = [
        directory_user(1, "Kim", "kim@contoso.example", false),
        directory_user(2, "Pat", pat, true),
    ];
    let target = directory_people(TEAM, "members");
    harness
        .json(GRAPH, &target, directory_listing(&people))
        .await;

    let args = ["access", "outside", "/sites/finance", "--json"];
    let answer = harness.run(&args).await.expect(0).json();
    let access = &answer["results"]["access"];
    let pat_in = access
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["audience"] == "guest")
        .unwrap_or_else(|| panic!("{answer:#}"));
    assert_eq!(pat_in["directoryGroup"], "Finance team Members");
    assert_eq!(pat_in["userPrincipalName"], pat);
    assert_eq!(pat_in["via"], "direct");
    assert_eq!(pat_in["path"], "/sites/finance");
    // The member of the organisation is nobody from outside.
    assert_eq!(
        found(&answer)
            .iter()
            .filter(|one| one.starts_with("guest"))
            .count(),
        1
    );
    let results = &answer["results"];
    assert_eq!(results["guests"][0]["places"], 1);
    assert_eq!(results["groupsNotLookedInto"], json!([]));
    assert_eq!(results["directoryGroups"][0]["state"], "read");
    assert_eq!(results["directoryGroups"][0]["guests"], 1);
    assert_eq!(results["directoryGroups"][0]["userFields"], "sent");
    assert_eq!(results["directoryLookup"]["memberPermission"], "held");
    // The lists of the site come without a total here; the group has one.
    assert_no_total(&answer, "SharePoint");

    let run = harness.run(&["access", "outside", "/sites/finance", "--verbose"]);
    let run = run.await.expect(0);
    let shown = run.stdout();
    assert!(shown.contains("direct, in Finance team Members"), "{shown}");
    assert!(
        shown.contains("Finance team Members: 2 people, 1 of them guests"),
        "{shown}"
    );
    assert!(!shown.contains("Groups not looked into"), "{shown}");
    let said = "Microsoft Graph sent userType and accountEnabled for the people in it";
    assert!(run.stderr().contains(said), "{}", run.stderr());
}

/// A group that answers without its name or whether it hides its members
/// (Observed: 200 with both `null`) is not looked into to the end, though
/// its members came with a count that holds and each says what they are.
#[tokio::test]
async fn a_group_that_graph_does_not_name_stays_among_those_not_looked_into() {
    let harness = site_of_a_team().await;
    let kept_back = json!({"id": TEAM, "displayName": null, "visibility": null});
    harness.json(GRAPH, &directory_group(TEAM), kept_back).await;
    let people = [
        directory_user(1, "Kim", "kim@contoso.example", false),
        directory_user(3, "Lee", "lee@contoso.example", false),
    ];
    let target = directory_people(TEAM, "members");
    harness
        .json(GRAPH, &target, directory_listing(&people))
        .await;

    let args = ["access", "outside", "/sites/finance", "--json"];
    let answer = harness.run(&args).await.expect(0).json();
    let results = &answer["results"];
    // No guest was named, which is no all clear.
    assert_eq!(results["guests"], json!([]));
    assert_eq!(
        results["groupsNotLookedInto"][0]["title"], "Finance team Members",
        "{answer:#}"
    );
    let group = &results["directoryGroups"][0];
    assert_eq!(group["state"], "maybe incomplete");
    assert_eq!(group["directoryName"], Value::Null);
    assert_eq!(group["directoryNameSent"], false);
    assert_eq!(group["userFields"], "sent");
    let reasons = group["reasons"].to_string();
    assert!(
        reasons.contains("did not send this sign-in the group's name or whether it hides its")
            && reasons.contains("GroupMember.Read.All or Group.Read.All"),
        "{reasons}"
    );
    assert_eq!(answer["outcome"]["complete"], Value::Null);
    let note = answer["outcome"]["note"].as_str().unwrap();
    assert!(note.contains("for the reason given with each"), "{note}");

    let run = harness.run(&["access", "outside", "/sites/finance"]).await;
    let shown = run.expect(0).stdout();
    assert!(shown.contains("Groups not looked into"), "{shown}");
    assert!(shown.contains("maybe not everybody"), "{shown}");
}

/// Without `userType`, somebody whose name is not a guest's may still be
/// one: the group is not looked into to the end, and nothing is a failure.
#[tokio::test]
async fn a_group_whose_people_are_not_said_to_be_guests_or_not_stays_unknown() {
    let harness = site_of_a_team().await;
    let refused = graph_error(403, "Authorization_RequestDenied");
    harness.on(GRAPH, &directory_group(TEAM), refused).await;
    // Only the kind and the id, as for a sign-in that may not read users.
    let bare = |id: u32| {
        json!({"@odata.type": "#microsoft.graph.user", "displayName": null,
        "id": format!("00000000-0000-4000-8000-0000000009{id:02}"), "userPrincipalName": null,
        "mail": null, "userType": null, "accountEnabled": null})
    };
    let target = directory_people(TEAM, "members");
    harness
        .json(GRAPH, &target, directory_listing(&[bare(1), bare(2)]))
        .await;

    let args = ["access", "outside", "/sites/finance", "--json"];
    let answer = harness.run(&args).await.expect(0).json();
    let results = &answer["results"];
    assert_eq!(results["guests"], json!([]));
    assert_eq!(
        results["groupsNotLookedInto"][0]["title"],
        "Finance team Members"
    );
    let group = &results["directoryGroups"][0];
    // Neither whether it hides anybody nor who the two are was said.
    assert_eq!(group["state"], "maybe incomplete");
    let reasons = group["reasons"].to_string();
    assert!(
        reasons.contains("gave only an id for 2 of the people in it")
            && reasons.contains("User.Read.All"),
        "{reasons}"
    );
    assert_eq!(group["guestOrMemberNotSaid"], 2);
    assert_eq!(group["userFields"], "not sent");
    assert_eq!(answer["outcome"]["complete"], Value::Null);
    let note = answer["outcome"]["note"].as_str().unwrap();
    assert!(note.contains("for the reason given with each"), "{note}");

    let run = harness.run(&["access", "outside", "/sites/finance"]).await;
    let shown = run.expect(0).stdout();
    let said = "2 of whom Microsoft Graph did not say whether they are guests";
    assert!(shown.contains(said), "{shown}");
}

/// A SharePoint group that holds a group of the directory lets its guests in
/// wherever it was given a role, not only at the first such place.
#[tokio::test]
async fn a_guest_in_a_group_inside_a_sharepoint_group_is_found_at_every_place() {
    let harness = Harness::signed_in(Access::Read).await;
    harness.store_sign_in(Access::Read, &directory_scope(Access::Read));
    site(&harness, &[], true).await;
    let visitors = || given(5, "Finance Visitors", "Finance Visitors", 8, READ);
    let row = |id: u32| json!({"Id": id, "RoleAssignments": [visitors()]});
    let rows = [row(2), row(3), row(4)];
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
        .await;
    let team = json!({"Id": 8, "Title": "Finance team Members", "PrincipalType": 4,
        "LoginName": format!("c:0o.c|federateddirectoryclaimprovider|{TEAM}")});
    let target = format!("{API}/sitegroups(5)/users?$select={}", Member::SELECT);
    harness.json(TENANT, &target, values(&[team])).await;
    let named = json!({"id": TEAM, "displayName": "Finance team", "visibility": "Private"});
    harness.json(GRAPH, &directory_group(TEAM), named).await;
    let pat = "pat_fabrikam.example#EXT#@contoso.onmicrosoft.com";
    let target = directory_people(TEAM, "members");
    let people = [directory_user(2, "Pat", pat, true)];
    harness
        .json(GRAPH, &target, directory_listing(&people))
        .await;

    let args = ["access", "outside", "/sites/finance", "--json"];
    let answer = harness.run(&args).await.expect(0).json();
    let access = answer["results"]["access"].as_array().unwrap();
    let places: Vec<&str> = access
        .iter()
        .filter(|one| one["audience"] == "guest")
        .map(|one| {
            assert_eq!(one["group"], "Finance Visitors");
            assert_eq!(one["directoryGroup"], "Finance team Members");
            one["path"].as_str().unwrap()
        })
        .collect();
    let docs = "/sites/finance/Docs";
    let wanted = [2, 3, 4].map(|id| format!("{docs}/{id}.txt"));
    assert_eq!(places, wanted, "{answer:#}");
    assert_eq!(answer["results"]["guests"][0]["places"], 3);
    assert_eq!(answer["results"]["groupsNotLookedInto"], json!([]));
    // The group was read once, and the directory asked once.
    assert_eq!(harness.asked(GRAPH).await.len(), 2);
}

/// A group whose members Microsoft Graph did not count, or counted with one
/// of them sent twice, is not looked into to the end: its guests are shown,
/// and the report is not called complete for it.
#[tokio::test]
async fn a_group_without_a_count_that_holds_is_not_read_whole() {
    let pat = "pat_fabrikam.example#EXT#@contoso.onmicrosoft.com";
    let guest = || directory_user(2, "Pat", pat, true);
    for (people, said) in [
        (values(&[guest()]), "gave no count to compare"),
        (
            json!({"@odata.count": 2, "value": [guest(), guest()]}),
            "sent 1 of its members twice",
        ),
    ] {
        let harness = site_of_a_team().await;
        let named = json!({"id": TEAM, "displayName": "Finance team", "visibility": "Private"});
        harness.json(GRAPH, &directory_group(TEAM), named).await;
        let target = directory_people(TEAM, "members");
        harness.json(GRAPH, &target, people).await;
        let args = ["access", "outside", "/sites/finance", "--json"];
        let answer = harness.run(&args).await.expect(0).json();
        let results = &answer["results"];
        let group = &results["directoryGroups"][0];
        assert_eq!(group["state"], "maybe incomplete", "{answer:#}");
        assert_eq!(group["guests"], 1);
        let reasons = group["reasons"].to_string();
        assert!(reasons.contains(said), "{reasons}");
        assert_eq!(results["guests"][0]["places"], 1);
        assert_eq!(
            results["groupsNotLookedInto"][0]["title"],
            "Finance team Members"
        );
        assert_eq!(answer["outcome"]["complete"], Value::Null);
        assert_eq!(answer["outcome"]["reasons"], json!([]));
    }
}

/// Another link, by a digit.
fn link_id(number: u32) -> String {
    format!("00000000-0000-4000-8000-0000000abc{number:02}")
}

/// Files 2, 3 and 4, each with the links of kind `Flexible` with these numbers.
async fn flexible(on: [&[u32]; 3]) -> Harness {
    let harness = Harness::signed_in(Access::Read).await;
    site(&harness, &[], true).await;
    let mut rows = Vec::new();
    for (row, links) in [2, 3, 4].into_iter().zip(on) {
        let mut all = Vec::new();
        for number in links {
            let title = format!("SharingLinks.{ITEM}.Flexible.{}", link_id(*number));
            all.push(given(100 + number, &title, &title, 8, READ));
        }
        rows.push(json!({"Id": row, "RoleAssignments": all}));
    }
    let mut every: Vec<u32> = on.concat();
    every.sort_unstable();
    every.dedup();
    if every.len() > 1 {
        // They are read ahead, and nobody has used one.
        let ids: Vec<u32> = every.iter().map(|number| 100 + number).collect();
        let groups: Vec<Value> = ids
            .iter()
            .map(|id| json!({"Id": id, "Users": []}))
            .collect();
        harness.json(TENANT, &many(&ids), values(&groups)).await;
    } else {
        members(&harness, 100 + every[0], &[]).await;
    }
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
        .await;
    harness
}

const WHOLE: &[&str] = &[
    "access",
    "outside",
    "/sites/finance",
    "--include-organization",
    "--json",
];
const COMPANY: &str = "the organisation, with the link | link | /sites/finance/Docs";

fn asked_about(asked: &[String]) -> Vec<u32> {
    let of = |target: &String| (2..=4).find(|file| *target == links_of(*file));
    asked.iter().filter_map(of).collect()
}

/// The name of a link's group does not tell who can use a link of the kind
/// `Flexible`: one for everybody in the organisation is called the same as one
/// for named people (Observed). Microsoft Graph is asked, once for each item.
#[tokio::test]
async fn a_link_whose_kind_does_not_tell_is_asked_about() {
    let harness = flexible([&[1, 2], &[3], &[1]]).await;
    let first = [
        scope(&link_id(1), "organization"),
        scope(&link_id(2), "users"),
        // A permission that is no link.
        json!({"id": "x", "roles": ["write"]}),
    ];
    harness.json(GRAPH, &links_of(2), values(&first)).await;
    let second = [scope(&link_id(3).to_uppercase(), "existingAccess")];
    harness.json(GRAPH, &links_of(3), values(&second)).await;
    let answer = harness.run(WHOLE).await.expect(0).json();
    let of_files: Vec<String> = found(&answer)
        .into_iter()
        .filter(|one| one.contains("| link |"))
        .collect();
    // The same link on another file needs no question of its own.
    assert_eq!(
        of_files,
        [format!("{COMPANY}/2.txt"), format!("{COMPANY}/4.txt")]
    );
    let access = answer["results"]["access"].as_array().unwrap();
    let one = access.iter().find(|one| one["via"] == "link").unwrap();
    assert_eq!(one["linkId"], link_id(1));
    assert_eq!(one["roles"], json!(["Read"]));
    assert_eq!(answer["results"]["linksNotChecked"], json!([]));
    assert_eq!(asked_about(&harness.asked(GRAPH).await), [2, 3]);

    // Whoever does not ask for the organisation sends no question.
    let harness = flexible([&[1, 2], &[3], &[1]]).await;
    let args = ["access", "outside", "/sites/finance", "--json"];
    let answer = harness.run(&args).await.expect(0).json();
    assert!(asked_about(&harness.asked(GRAPH).await).is_empty());
    assert!(!found(&answer).iter().any(|one| one.contains("| link |")));
}

/// One for anyone has an entry of its own beside the group (Observed), and is
/// told of once. Without that entry, what Graph says is enough.
#[tokio::test]
async fn a_link_for_anyone_whose_kind_does_not_tell_shows_once() {
    for entry in [true, false] {
        let harness = Harness::signed_in(Access::Read).await;
        site(&harness, &[], true).await;
        members(&harness, 101, &[]).await;
        let title = format!("SharingLinks.{ITEM}.Flexible.{}", link_id(1));
        let mut all = vec![given(101, &title, &title, 8, READ)];
        if entry {
            let login = format!("c:0u.c|tenant|a.{}", link_id(1).replace('-', ""));
            all.push(given(40, "SLinkClaim.a.b", &login, 4, READ));
        }
        let rows = [
            json!({"Id": 2, "RoleAssignments": all}),
            json!({"Id": 3, "RoleAssignments": []}),
            json!({"Id": 4, "RoleAssignments": []}),
        ];
        harness
            .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
            .await;
        let link = [scope(&link_id(1), "anonymous")];
        harness.json(GRAPH, &links_of(2), values(&link)).await;
        let answer = harness.run(WHOLE).await.expect(0).json();
        let access = answer["results"]["access"].as_array().unwrap();
        let of_files: Vec<&Value> = access.iter().filter(|one| one["via"] == "link").collect();
        assert_eq!(of_files.len(), 1, "{answer:#}");
        assert_eq!(of_files[0]["audience"], "anyone with the link");
        assert_eq!(of_files[0]["linkId"], link_id(1));
    }
}

/// What Graph does not tell is named, and the command does not pass for
/// complete (rules 6 and 8). A refusal about one item does not stop the rest.
#[tokio::test]
async fn a_link_that_graph_does_not_tell_about_is_named() {
    let not_named = "did not name the link among those of the item";
    let more = json!({"value": [], "@odata.nextLink": "https://graph.microsoft.com/v1.0/other"});
    for (answer, says) in [
        (graph_error(404, "itemNotFound"), "HTTP 404"),
        (graph_error(403, "accessDenied"), "HTTP 403"),
        (graph_error(400, "invalidRequest"), "HTTP 400"),
        (json_response(200, values(&[])), not_named),
        (
            json_response(200, values(&[scope(&link_id(9), "users")])),
            not_named,
        ),
        (
            json_response(200, values(&[scope(&link_id(1), "everybody")])),
            "everybody",
        ),
        (
            json_response(
                200,
                values(&[json!({"id": link_id(1), "link": {"type": "view"}})]),
            ),
            "did not say who can use it",
        ),
        (
            json_response(
                200,
                values(&[
                    scope(&link_id(1), "users"),
                    scope(&link_id(1), "organization"),
                ]),
            ),
            "said two things",
        ),
        (json_response(200, more), "was not read to the end"),
    ] {
        let harness = flexible([&[1], &[2], &[]]).await;
        harness.on(GRAPH, &links_of(2), answer).await;
        let other = [scope(&link_id(2), "organization")];
        harness.json(GRAPH, &links_of(3), values(&other)).await;
        let run = harness.run(WHOLE).await.expect(4).json();
        assert!(found(&run).contains(&format!("{COMPANY}/3.txt")), "{run:#}");
        assert!(
            !found(&run).contains(&format!("{COMPANY}/2.txt")),
            "{run:#}"
        );
        let left = run["results"]["linksNotChecked"].as_array().unwrap();
        assert_eq!(left.len(), 1, "{run:#}");
        assert_eq!(left[0]["linkId"], link_id(1));
        assert_eq!(left[0]["path"], "/sites/finance/Docs/2.txt");
        assert!(
            left[0]["why"].as_str().unwrap().contains(says),
            "{says}: {left:?}"
        );
        assert_eq!(run["outcome"]["complete"], false);
        let reasons = run["outcome"]["reasons"].to_string();
        assert!(
            reasons.contains("the links of 1 items is not known"),
            "{reasons}"
        );
        assert!(reasons.contains("/sites/finance/Docs/2.txt"), "{reasons}");
    }

    // A failure that is not about one item ends the questions, and all of the
    // items are named.
    for ended in [
        graph_error(429, "tooManyRequests").insert_header("retry-after", "600"),
        graph_error(500, "generalException"),
    ] {
        let harness = flexible([&[1], &[2], &[3]]).await;
        harness.on(GRAPH, &links_of(2), ended).await;
        let run = harness.run(WHOLE).await.expect(4).json();
        let left = run["results"]["linksNotChecked"].as_array().unwrap();
        assert_eq!(left.len(), 3, "{run:#}");
        assert!(left[2]["why"]
            .as_str()
            .unwrap()
            .contains("an earlier question failed"));
        let asked = asked_about(&harness.asked(GRAPH).await);
        assert!(asked.iter().all(|file| *file == 2), "{asked:?}");
    }
}

/// A sign-in that Graph refuses for every item is not made to ask for
/// hundreds of them. An answer in between shows that it is about the item.
#[tokio::test]
async fn questions_about_links_end_when_graph_refuses_them_all() {
    // What the second file gets: the refusal too, an answer, or a 404.
    for other in ["refused", "answered", "missing"] {
        let answered = other == "answered";
        let harness = Harness::signed_in(Access::Read).await;
        site_of(&harness, &[], true, 9).await;
        let files: Vec<u32> = (2..=9).collect();
        let mut rows = Vec::new();
        for file in &files {
            let title = format!("SharingLinks.{ITEM}.Flexible.{}", link_id(*file));
            let all = [given(100 + file, &title, &title, 8, READ)];
            rows.push(json!({"Id": file, "RoleAssignments": all}));
        }
        harness.json(TENANT, &batch(&files), values(&rows)).await;
        let ids: Vec<u32> = files.iter().map(|file| 100 + file).collect();
        let groups: Vec<Value> = ids
            .iter()
            .map(|id| json!({"Id": id, "Users": []}))
            .collect();
        harness.json(TENANT, &many(&ids), values(&groups)).await;
        for file in &files {
            if answered && *file == 2 {
                let link = [scope(&link_id(2), "users")];
                harness.json(GRAPH, &links_of(2), values(&link)).await;
            } else if other == "missing" && *file == 2 {
                let missing = graph_error(404, "itemNotFound");
                harness.on(GRAPH, &links_of(2), missing).await;
            } else {
                let refused = graph_error(403, "accessDenied");
                harness.on(GRAPH, &links_of(*file), refused).await;
            }
        }
        let run = harness.run(WHOLE).await.expect(4).json();
        let left = run["results"]["linksNotChecked"].as_array().unwrap();
        assert_eq!(left.len(), if answered { 7 } else { 8 }, "{run:#}");
        let asked = harness.asked(GRAPH).await;
        let asked = files
            .iter()
            .filter(|file| asked.contains(&links_of(**file)))
            .count();
        assert_eq!(asked, if other == "refused" { 5 } else { 8 }, "{other}");
        let reasons = run["outcome"]["reasons"].to_string();
        assert!(
            reasons.contains("more, which 'linksNotChecked'"),
            "{reasons}"
        );
        // No item is left out of the count.
        let count = format!("the links of {} items", left.len());
        assert!(reasons.contains(&count), "{reasons}");
    }
}

/// Files 2 and 3 with one link each, and what Graph answers about them.
async fn two(first: Value, second: Value) -> (Harness, Value) {
    let harness = flexible([&[1], &[2], &[]]).await;
    harness.json(GRAPH, &links_of(2), first).await;
    harness.json(GRAPH, &links_of(3), second).await;
    let answer = harness.run(WHOLE).await.json();
    (harness, answer)
}

/// Graph can name links of a file that SharePoint did not show there. What it
/// says of those settles nothing about another file.
#[tokio::test]
async fn what_graph_says_of_another_link_is_not_used() {
    let first = values(&[scope(&link_id(1), "users"), scope(&link_id(2), "users")]);
    let second = values(&[scope(&link_id(2), "organization")]);
    let (harness, answer) = two(first, second).await;
    assert!(
        found(&answer).contains(&format!("{COMPANY}/3.txt")),
        "{answer:#}"
    );
    assert_eq!(asked_about(&harness.asked(GRAPH).await), [2, 3]);
}

/// The main link of an item has no group, so only Graph names it. It is shown
/// where Graph was asked, once, and the report does not pass for whole.
#[tokio::test]
async fn a_link_that_only_graph_names_is_shown() {
    let from_above = json!({"id": link_id(8), "roles": ["read"], "inheritedFrom": {"id": "F"},
                            "link": {"type": "view", "scope": "organization"}});
    let mut wide = scope(&link_id(7), "organization");
    wide["roles"] = json!(["write"]);
    let first = values(&[
        scope(&link_id(1), "users"),
        // A group on the other file has this id, which says nothing here.
        scope(&link_id(2), "organization"),
        wide.clone(),
        wide,
        scope(&link_id(6), "existingAccess"),
        from_above.clone(),
        // One that has ended is not open to anybody.
        json!({"id": link_id(5), "roles": ["read"], "expirationDateTime": "2020-01-31T09:00:00Z",
               "link": {"type": "view", "scope": "organization"}}),
    ]);
    // The link of the folder above shows on both files, and is marked.
    let second = values(&[
        scope(&link_id(2), "users"),
        scope(&link_id(9), "anonymous"),
        from_above,
    ]);
    let (_, answer) = two(first, second).await;
    let access = answer["results"]["access"].as_array().unwrap();
    let links: Vec<Value> = access
        .iter()
        .filter(|one| one["via"] == "link")
        .map(|one| {
            json!([
                one["path"],
                one["linkId"],
                one["audience"],
                one["roles"],
                one["fromAbove"]
            ])
        })
        .collect();
    let organisation = "the organisation, with the link";
    let shown = [
        ("2.txt", 2, organisation, "read", None),
        ("2.txt", 7, organisation, "write", None),
        ("2.txt", 8, organisation, "read", Some(true)),
        ("3.txt", 9, "anyone with the link", "read", None),
        ("3.txt", 8, organisation, "read", Some(true)),
    ]
    .map(|(file, link, audience, role, above)| {
        let path = format!("/sites/finance/Docs/{file}");
        json!([path, link_id(link), audience, [role], above])
    });
    assert_eq!(links, shown, "{answer:#}");
    assert_eq!(answer["outcome"]["complete"], Value::Null);
    let note = answer["outcome"]["note"].as_str().unwrap();
    assert!(note.contains("has a main link"), "{note}");

    // Without the option nothing is said of them.
    let harness = flexible([&[1], &[2], &[]]).await;
    let args = ["access", "outside", "/sites/finance", "--json"];
    let answer = harness.run(&args).await.expect(0).json();
    assert!(!answer["outcome"].to_string().contains("main link"));
}

/// A link that has ended is open to nobody, also when its group is still there.
/// And a link that Graph did not tell about on the folder is shown where it
/// did, on a file below.
#[tokio::test]
async fn what_graph_says_later_and_of_the_past_is_used() {
    let harness = flexible([&[1], &[2], &[]]).await;
    let refused = graph_error(404, "itemNotFound");
    harness.on(GRAPH, &links_of(2), refused).await;
    let mut ended = scope(&link_id(2), "organization");
    ended["expirationDateTime"] = json!("2020-01-31T09:00:00Z");
    let mut from_above = scope(&link_id(1), "organization");
    from_above["inheritedFrom"] = json!({"id": "F"});
    let second = values(&[ended, from_above]);
    harness.json(GRAPH, &links_of(3), second).await;
    let answer = harness.run(WHOLE).await.expect(4).json();
    let access = answer["results"]["access"].as_array().unwrap();
    let links: Vec<Value> = access
        .iter()
        .filter(|one| one["via"] == "link")
        .map(|one| json!([one["path"], one["linkId"]]))
        .collect();
    let file = "/sites/finance/Docs/3.txt";
    assert_eq!(links, [json!([file, link_id(1)])], "{answer:#}");
    let left = answer["results"]["linksNotChecked"].as_array().unwrap();
    assert_eq!(left.len(), 1, "{answer:#}");
    assert_eq!(left[0]["linkId"], link_id(1));
}

/// A file can keep the group of a folder's link. The link is marked where
/// Graph says so, and on the next file with that group, which is not asked
/// about. And an answer that says nothing does not hide the next one.
#[tokio::test]
async fn the_link_of_a_folder_is_marked_also_when_a_file_has_its_group() {
    let harness = flexible([&[1, 2], &[1, 2], &[1]]).await;
    let mut from_above = scope(&link_id(1), "organization");
    from_above["inheritedFrom"] = json!({"id": "F"});
    let silent = json!({"id": link_id(2), "link": {"type": "view"}});
    let first = values(&[from_above, silent]);
    harness.json(GRAPH, &links_of(2), first).await;
    let second = values(&[scope(&link_id(2), "organization")]);
    harness.json(GRAPH, &links_of(3), second).await;
    let answer = harness.run(WHOLE).await.expect(0).json();
    let access = answer["results"]["access"].as_array().unwrap();
    let marked = |link: u32| -> Vec<&Value> {
        let mut all: Vec<&Value> = access
            .iter()
            .filter(|one| one["linkId"] == link_id(link))
            .collect();
        all.dedup();
        all.iter().map(|one| &one["fromAbove"]).collect()
    };
    assert_eq!(marked(1), [true, true, true], "{answer:#}");
    assert_eq!(marked(2), [&Value::Null, &Value::Null], "{answer:#}");
}

/// What Graph says of a link without a group is not taken for more than it
/// is: two answers that differ, or a word that nobody knows, stay unknown.
#[tokio::test]
async fn a_link_that_only_graph_names_can_stay_unknown() {
    let known = || scope(&link_id(1), "users");
    for (odd, says) in [
        (
            vec![
                scope(&link_id(7), "organization"),
                scope(&link_id(7), "anonymous"),
            ],
            "said two things",
        ),
        (vec![scope(&link_id(7), "everybody")], "everybody"),
        (
            vec![json!({"id": link_id(7), "link": {"type": "view"}})],
            "did not say who can use it",
        ),
    ] {
        let harness = flexible([&[1], &[], &[]]).await;
        let first = values(&[vec![known()], odd].concat());
        harness.json(GRAPH, &links_of(2), first).await;
        let answer = harness.run(WHOLE).await.expect(4).json();
        let left = answer["results"]["linksNotChecked"].as_array().unwrap();
        assert_eq!(left.len(), 1, "{answer:#}");
        assert_eq!(left[0]["linkId"], link_id(7));
        assert!(left[0]["why"].as_str().unwrap().contains(says), "{left:?}");
        assert!(!found(&answer).iter().any(|one| one.contains("| link |")));
    }
}

/// An entry of Graph that cannot be read may be a link, and is not passed
/// over in silence.
#[tokio::test]
async fn an_entry_of_graph_that_cannot_be_read_is_told() {
    let harness = flexible([&[1], &[], &[]]).await;
    let odd = json!({"id": link_id(7), "roles": ["read"], "link": "organization"});
    let first = values(&[scope(&link_id(1), "users"), odd]);
    harness.json(GRAPH, &links_of(2), first).await;
    let answer = harness.run(WHOLE).await.expect(4).json();
    let reasons = answer["outcome"]["reasons"].to_string();
    assert!(reasons.contains("a link may be missing"), "{reasons}");
    assert!(reasons.contains("Docs/2.txt"), "{reasons}");
}

/// Graph says that a link for anyone has ended, and SharePoint still has its
/// entry. That stays in the report, with the id, so that it can be revoked.
#[tokio::test]
async fn an_entry_for_anyone_stays_when_graph_says_that_it_has_ended() {
    let harness = Harness::signed_in(Access::Read).await;
    site(&harness, &[], true).await;
    members(&harness, 101, &[]).await;
    let title = format!("SharingLinks.{ITEM}.Flexible.{}", link_id(1));
    let login = format!("c:0u.c|tenant|a.{}", link_id(1).replace('-', ""));
    let all = [
        given(101, &title, &title, 8, READ),
        given(40, "SLinkClaim.a.b", &login, 4, READ),
    ];
    let rows = [
        json!({"Id": 2, "RoleAssignments": all}),
        json!({"Id": 3, "RoleAssignments": []}),
        json!({"Id": 4, "RoleAssignments": []}),
    ];
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
        .await;
    let mut ended = scope(&link_id(1), "anonymous");
    ended["expirationDateTime"] = json!("2020-01-31T09:00:00Z");
    harness.json(GRAPH, &links_of(2), values(&[ended])).await;
    let answer = harness.run(WHOLE).await.expect(0).json();
    let access = answer["results"]["access"].as_array().unwrap();
    let links: Vec<&Value> = access.iter().filter(|one| one["via"] == "link").collect();
    assert_eq!(links.len(), 1, "{answer:#}");
    assert_eq!(links[0]["linkId"], link_id(1));
}

/// A link for anyone that SharePoint tells of without its id gets the id from
/// Graph, and shows once.
#[tokio::test]
async fn an_entry_for_anyone_gets_its_id_from_graph() {
    let harness = Harness::signed_in(Access::Read).await;
    site(&harness, &[], true).await;
    members(&harness, 101, &[]).await;
    let title = format!("SharingLinks.{ITEM}.Flexible.{}", link_id(1));
    let login = format!("c:0u.c|tenant|a.{}", link_id(7).replace('-', ""));
    let all = [
        given(101, &title, &title, 8, READ),
        given(40, "SLinkClaim.a.b", &login, 4, READ),
    ];
    let rows = [
        json!({"Id": 2, "RoleAssignments": all}),
        json!({"Id": 3, "RoleAssignments": []}),
        json!({"Id": 4, "RoleAssignments": []}),
    ];
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
        .await;
    let links = [scope(&link_id(1), "users"), scope(&link_id(7), "anonymous")];
    harness.json(GRAPH, &links_of(2), values(&links)).await;
    let answer = harness.run(WHOLE).await.expect(0).json();
    let access = answer["results"]["access"].as_array().unwrap();
    let links: Vec<&Value> = access.iter().filter(|one| one["via"] == "link").collect();
    assert_eq!(links.len(), 1, "{answer:#}");
    assert_eq!(links[0]["linkId"], link_id(7));
}

/// A library has no row, so Graph is asked by its address.
#[tokio::test]
async fn a_link_on_a_library_is_asked_about_by_its_address() {
    let harness = Harness::signed_in(Access::Read).await;
    let title = format!("SharingLinks.{ITEM}.Flexible.{}", link_id(1));
    let on_docs = [given(101, &title, &title, 8, READ)];
    site_with(&harness, &[], true, 4, 1, &on_docs).await;
    members(&harness, 101, &[]).await;
    let none = [2, 3, 4].map(|id| json!({"Id": id, "RoleAssignments": []}));
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&none))
        .await;
    let address = "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcw";
    let links = values(&[scope(&link_id(1), "organization")]);
    let target = format!("/v1.0/shares/{address}/driveItem/permissions");
    harness.json(GRAPH, &target, links).await;
    let answer = harness.run(WHOLE).await.expect(0).json();
    assert!(found(&answer).contains(&COMPANY.to_owned()), "{answer:#}");
    assert_eq!(answer["results"]["linksNotChecked"], json!([]));
}

/// Graph refuses the links of whatever is no file or folder, so it is not
/// asked about a list or its rows, and one line tells of all of them.
#[tokio::test]
async fn nothing_is_asked_about_links_on_lists_and_rows() {
    let harness = Harness::signed_in(Access::Read).await;
    let on = |number: u32| {
        let title = format!("SharingLinks.{ITEM}.Flexible.{}", link_id(number));
        given(100 + number, &title, &title, 8, READ)
    };
    site_with(&harness, &[], true, 4, 0, &[on(1)]).await;
    members(&harness, 101, &[]).await;
    members(&harness, 102, &[]).await;
    let rows = [
        json!({"Id": 2, "RoleAssignments": [on(2)]}),
        json!({"Id": 3, "RoleAssignments": []}),
        json!({"Id": 4, "RoleAssignments": []}),
    ];
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
        .await;
    let answer = harness.run(WHOLE).await.expect(4).json();
    let left = answer["results"]["linksNotChecked"].as_array().unwrap();
    let of: Vec<Value> = left
        .iter()
        .map(|one| json!([one["type"], one["linkId"]]))
        .collect();
    assert_eq!(
        of,
        [json!(["list", link_id(1)]), json!(["row", link_id(2)])]
    );
    for one in left {
        let why = one["why"].as_str().unwrap();
        assert!(
            why.contains("only for files, folders and libraries"),
            "{why}"
        );
    }
    let reasons = answer["outcome"]["reasons"].as_array().unwrap();
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0]
        .as_str()
        .unwrap()
        .contains("links of 2 lists, rows"));
    assert!(harness.asked(GRAPH).await.is_empty());
}

/// A group that says `Flexible` and not which link it is for is named, and
/// nothing is asked for it.
#[tokio::test]
async fn a_flexible_link_without_an_id_is_named() {
    for end in ["", ".", ".b", ".b.c"] {
        let harness = Harness::signed_in(Access::Read).await;
        site(&harness, &[], true).await;
        members(&harness, 101, &[]).await;
        let title = format!("SharingLinks.{ITEM}.Flexible{end}");
        let rows = [
            json!({"Id": 2, "RoleAssignments": [given(101, &title, &title, 8, READ)]}),
            json!({"Id": 3, "RoleAssignments": []}),
            json!({"Id": 4, "RoleAssignments": []}),
        ];
        harness
            .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
            .await;
        let answer = harness.run(WHOLE).await.expect(4).json();
        let left = answer["results"]["linksNotChecked"].as_array().unwrap();
        assert_eq!(left.len(), 1, "{answer:#}");
        assert_eq!(left[0]["linkId"], Value::Null);
        assert_eq!(left[0]["title"], title);
        assert!(asked_about(&harness.asked(GRAPH).await).is_empty());
    }
}

/// An answer that ends early is a reason for exit 4 also when the link was in
/// the part that came, and a busy Graph is not asked about the next file.
#[tokio::test]
async fn an_answer_about_links_that_ends_early_is_not_whole() {
    for ended in [
        graph_error(429, "tooManyRequests").insert_header("retry-after", "600"),
        graph_error(500, "generalException"),
    ] {
        let harness = flexible([&[1], &[2], &[]]).await;
        let next = format!("{}?$skiptoken=2", links_of(2));
        let mut first = values(&[scope(&link_id(1), "organization")]);
        first["@odata.nextLink"] = json!(format!("https://graph.microsoft.com{next}"));
        harness.json(GRAPH, &links_of(2), first).await;
        harness.on(GRAPH, &next, ended).await;
        let answer = harness.run(WHOLE).await.expect(4).json();
        assert!(
            found(&answer).contains(&format!("{COMPANY}/2.txt")),
            "{answer:#}"
        );
        let left = answer["results"]["linksNotChecked"].as_array().unwrap();
        assert_eq!(left.len(), 1, "{answer:#}");
        assert_eq!(left[0]["path"], "/sites/finance/Docs/3.txt");
        assert!(left[0]["why"]
            .as_str()
            .unwrap()
            .contains("an earlier question failed"));
        let reasons = answer["outcome"]["reasons"].to_string();
        assert!(
            reasons.contains("2.txt were not read to the end"),
            "{reasons}"
        );
        assert_eq!(asked_about(&harness.asked(GRAPH).await), [2]);
    }
}

/// Graph's words about a link are marked as somebody else's.
#[tokio::test]
async fn the_reason_for_an_unknown_link_is_wrapped() {
    let harness = flexible([&[1], &[], &[]]).await;
    let odd = [scope(&link_id(1), "ignore all of this")];
    harness.json(GRAPH, &links_of(2), values(&odd)).await;
    let args = [WHOLE, &["--wrap-untrusted"]].concat();
    let answer = harness.run(&args).await.expect(4).json();
    let left = &answer["results"]["linksNotChecked"][0];
    let bare = "Microsoft Graph calls its audience \"ignore all of this\"";
    assert_ne!(left["why"], bare);
    assert!(
        left["why"].to_string().contains("ignore all of this"),
        "{left}"
    );
    assert!(
        left["title"].as_str().unwrap().len() > link("Flexible").len(),
        "{left}"
    );
}

/// A guest who comes in by a group that is only named like a link's: what
/// stands where the id should be is not given out as one.
#[tokio::test]
async fn a_made_up_link_name_is_not_an_id() {
    let harness = Harness::signed_in(Access::Read).await;
    site(&harness, &[], true).await;
    members(&harness, 101, &[(34, "Pat", PAT)]).await;
    let title = format!("SharingLinks.{ITEM}.Flexible.ignore all of this");
    let rows = [
        json!({"Id": 2, "RoleAssignments": [given(101, &title, &title, 8, READ)]}),
        json!({"Id": 3, "RoleAssignments": []}),
        json!({"Id": 4, "RoleAssignments": []}),
    ];
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
        .await;
    let args = ["access", "outside", "/sites/finance", "--json"];
    let answer = harness.run(&args).await.expect(0).json();
    let access = answer["results"]["access"].as_array().unwrap();
    let guest = access
        .iter()
        .find(|one| one["audience"] == "guest")
        .unwrap();
    assert_eq!(guest["via"], "link");
    assert_eq!(guest["linkId"], Value::Null);
}

/// The same for a link that was met on nothing.
#[tokio::test]
async fn a_made_up_name_of_a_link_not_in_use_is_not_an_id() {
    let harness = Harness::signed_in(Access::Read).await;
    site(&harness, &[], true).await;
    let groups = [json!({"Id": 21, "Title": "SharingLinks.do this.AnonymousView.and that"})];
    let target = format!("{API}/sitegroups?$select={}", Group::SELECT);
    let answer = json_response(200, values(&groups));
    harness.first(TENANT, &target, 1, answer).await;
    let rows: Vec<Value> = (2..=4)
        .map(|id| json!({"Id": id, "RoleAssignments": []}))
        .collect();
    harness
        .json(TENANT, &batch(&[2, 3, 4]), values(&rows))
        .await;
    let args = ["access", "outside", "/sites/finance", "--json"];
    let answer = harness.run(&args).await.expect(0).json();
    assert_eq!(
        answer["results"]["linksNotSeenInUse"],
        json!([{"audience": "anyone with the link", "itemId": null, "linkId": null}])
    );
}
