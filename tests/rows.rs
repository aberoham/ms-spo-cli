//! `item create`, `item set` and `item delete`, whole, against mock hosts.

mod support;

use ms_spo_cli::model::group::Member;
use ms_spo_cli::model::list::{Column, List, LookupSource};
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const ID: &str = "00000000-0000-4000-8000-000000000071";
const TAG: &str = "\"00000000-0000-4000-8000-0000000000bb,3\"";
const NEWER: &str = "\"00000000-0000-4000-8000-0000000000bb,4\"";

fn list() -> String {
    format!("/sites/finance/_api/web/lists(guid'{ID}')")
}

/// The list, and its columns.
async fn ready(base_type: u8) -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    let by_title = format!(
        "/sites/finance/_api/web/lists/getbytitle('Invoices')?$select={}&$expand=RootFolder",
        List::SELECT.replace('/', "%2F")
    );
    let about = json!({"Id": ID, "Title": "Invoices", "BaseType": base_type});
    harness.json(TENANT, &by_title, about).await;
    let column = |name: &str, kind: &str, read_only: bool| {
        json!({
            "Id": name, "EntityPropertyName": name, "InternalName": name, "Title": name, "TypeAsString": kind,
            "Required": false, "ReadOnlyField": read_only, "Hidden": false,
            "Choices": kind.ends_with("Choice").then(|| json!(["Open", "Paid"])),
        })
    };
    let mut region = column("Region", "Text", false);
    region["Required"] = true.into();
    let columns = json!({"value": [
        region, column("Title", "Text", false), column("Amount", "Number", false),
        column("Status", "Choice", false), column("Paid", "Boolean", false),
        column("Owner", "User", false), column("Team", "UserMulti", false),
        column("Project", "Lookup", false), column("Parts", "LookupMulti", false),
        column("Site", "URL", false), column("Tags", "MultiChoice", false),
        column("Term", "TaxonomyFieldType", false), column("Keeper", "User", false), column("KeeperId", "Number", false), column("Modified", "DateTime", true),
    ]});
    let target = format!("{}/fields?$select={}", list(), Column::SELECT);
    harness.json(TENANT, &target, columns).await;
    harness
}

fn row(fields: &Value, e_tag: Option<&str>) -> ResponseTemplate {
    let mut row = json!({"Id": 7, "FileSystemObjectType": 0});
    for (name, value) in fields.as_object().unwrap() {
        row[name] = value.clone();
    }
    let answer = json_response(200, row);
    match e_tag {
        Some(e_tag) => answer.insert_header("ETag", e_tag),
        None => answer,
    }
}

fn run<'a>(command: &'a str, rest: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["item", command, "/sites/finance", "Invoices"];
    args.extend(rest);
    args.extend(["--yes", "--json"]);
    args
}

#[tokio::test]
async fn a_row_is_created_with_the_types_of_its_columns_and_read_back() {
    let sent = json!({"Title": "007", "Amount": 12.5, "Paid": true, "Status": "Lost"});
    for (shown, exit, check) in [
        (sent.clone(), 0, "verified"),
        (
            json!({"Title": "007", "Amount": 12, "Paid": true, "Status": "Lost"}),
            4,
            "different",
        ),
        (json!({"Title": "007"}), 4, "unverified"),
    ] {
        let harness = ready(0).await;
        harness
            .on_write(
                TENANT,
                &format!("{}/items", list()),
                &sent,
                json_response(201, json!({"Id": 7})),
            )
            .await;
        let read = format!(
            "{}/items(7)?$select=Id,Title,Amount,Paid,Status,FileSystemObjectType",
            list()
        );
        harness.on(TENANT, &read, row(&shown, None)).await;
        let args = run(
            "create",
            &[
                "--field",
                "Title=007",
                "--field",
                "Amount=12.5",
                "--field",
                "Paid=true",
                "--field",
                "Status=Lost",
            ],
        );
        let value = harness.run(&args).await.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
        assert_eq!(harness.written(TENANT).await, 1);
        assert_eq!(value["results"]["result"]["id"], 7);
        let warnings = value["results"]["plan"]["warnings"].to_string();
        assert!(warnings.contains("not one of the choices"), "{warnings}");
        // SharePoint takes such a row (Observed), so the plan has to say it.
        assert!(
            warnings.contains("a value in Region, and none"),
            "{warnings}"
        );
    }
}

/// Without a clear answer nobody knows the row's id.
#[tokio::test]
async fn a_row_that_may_have_been_created_is_not_created_again() {
    let harness = ready(0).await;
    harness
        .on_write(
            TENANT,
            &format!("{}/items", list()),
            &json!({"Title": "x"}),
            ResponseTemplate::new(503),
        )
        .await;
    let run = harness.run(&run("create", &["--field", "Title=x"])).await;
    let value = run.expect(4).json();
    assert_eq!(value["results"]["check"], "unverified");
    assert_eq!(harness.written(TENANT).await, 1);
    assert_eq!(value["results"]["applied"], Value::Null);
    let reasons = value["outcome"]["reasons"].to_string();
    assert!(reasons.contains("spo item list"), "{reasons}");
}

#[tokio::test]
async fn a_change_pins_the_version_and_shows_the_old_value() {
    let read = format!(
        "{}/items(7)?$select=Id,Status,Amount,FileSystemObjectType",
        list()
    );
    let target = format!("{}/items(7)", list());
    let body = json!({"Status": "Paid", "Amount": null});
    let args = run(
        "set",
        &["7", "--field", "Status=Paid", "--field", "Amount="],
    );
    let old = json!({"Status": "Open", "Amount": 3});
    for (answer, after, exit, check) in [
        (ResponseTemplate::new(204), &body, 0, "verified"),
        (ResponseTemplate::new(204), &old, 4, "different"),
        (ResponseTemplate::new(503), &body, 4, "unverified"),
    ] {
        let harness = ready(1).await;
        harness.first(TENANT, &read, 1, row(&old, Some(TAG))).await;
        harness.on_patch(TENANT, &target, TAG, &body, answer).await;
        harness.on(TENANT, &read, row(after, Some(NEWER))).await;
        let value = harness.run(&args).await.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
        assert_eq!(harness.written(TENANT).await, 1);
        let effects = value["results"]["plan"]["effects"].to_string();
        assert!(
            effects.contains(r#"Status: from \"Open\" to \"Paid\""#),
            "{effects}"
        );
        assert!(effects.contains("Amount: from 3 to empty"), "{effects}");
    }

    let harness = ready(0).await;
    harness.on(TENANT, &read, row(&old, Some(TAG))).await;
    let refusal = sharepoint_error(412, "-1, Microsoft.SharePoint.Client.InvalidClientQuery");
    harness.on_patch(TENANT, &target, TAG, &body, refusal).await;
    let error = harness.run(&args).await.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("has changed since the plan"), "{message}");
}

#[tokio::test]
async fn a_row_is_recycled_only_in_the_version_of_the_plan() {
    let read = format!("{}/items(7)", list());
    let target = format!("{read}/recycle()");
    let args = run("delete", &["7"]);
    let there = json!({"Title": "INV", "FileSystemObjectType": 0});
    let recycled = || {
        json_response(
            200,
            json!({"value": "00000000-0000-4000-8000-000000000031"}),
        )
    };
    let missing = || sharepoint_error(404, "-2130575338, System.ArgumentException");
    for (answer, after, exit, check) in [
        (recycled(), missing(), 0, "verified"),
        (recycled(), row(&there, Some(TAG)), 4, "different"),
        (ResponseTemplate::new(503), missing(), 4, "unverified"),
        (recycled(), sharepoint_error(403, "-1, X"), 4, "unverified"),
    ] {
        let harness = ready(0).await;
        harness
            .first(TENANT, &read, 2, row(&there, Some(TAG)))
            .await;
        harness
            .on_change("POST", TENANT, &target, None, answer)
            .await;
        harness.on(TENANT, &read, after).await;
        let value = harness.run(&args).await.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
        assert_eq!(harness.written(TENANT).await, 1);
        assert_eq!(value["results"]["plan"]["version"], TAG);
    }

    // Somebody changes it between the plan and the request.
    let harness = ready(0).await;
    harness
        .first(TENANT, &read, 1, row(&there, Some(TAG)))
        .await;
    harness.on(TENANT, &read, row(&there, Some(NEWER))).await;
    let error = harness.run(&args).await.expect(1).json();
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("nothing was sent"), "{message}");
}

/// No write is mounted: sending one would fail the test.
#[tokio::test]
async fn what_cannot_be_written_safely_is_refused_before_it_is_sent() {
    let there = json!({"Title": "INV", "FileSystemObjectType": 0});
    let folder = json!({"FileSystemObjectType": 1});
    let read = format!("{}/items(7)", list());
    let title = format!("{read}?$select=Id,Title,FileSystemObjectType");
    for (base_type, args, says) in [
        (0, run("create", &["--field", "Titel=x"]), "no column Titel"),
        (0, run("create", &["--field", "Modified=x"]), "may write"),
        (
            0,
            run("create", &["--field", "Term=x"]),
            "type TaxonomyFieldType",
        ),
        (
            0,
            run("create", &["--field", "Owner=Sam Example"]),
            "signs in with",
        ),
        (
            0,
            run("create", &["--field", "Site=contoso.example"]),
            "a full web address",
        ),
        (
            0,
            run("create", &["--field", "Title=a", "--field", "Title=b"]),
            "Title holds one value",
        ),
        (
            0,
            run("create", &["--field", "Tags=Open", "--field", "Tags="]),
            "empties it as well",
        ),
        (
            0,
            run("create", &["--field", "Amount=1,5"]),
            "a point for decimals",
        ),
        (1, run("create", &["--field", "Title=x"]), "spo file upload"),
        (1, run("delete", &["7"]), "spo file delete"),
    ] {
        let harness = ready(base_type).await;
        let error = harness.run(&args).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{message}");
    }
    for (target, answer, args, says) in [
        (
            &title,
            row(&there, None),
            run("set", &["7", "--field", "Title=x"]),
            "which version",
        ),
        (
            &title,
            row(&there, Some("*")),
            run("set", &["7", "--field", "Title=x"]),
            "one version",
        ),
        (
            &read,
            row(&folder, Some(TAG)),
            run("delete", &["7"]),
            "be a folder",
        ),
        (
            &title,
            row(&folder, Some(TAG)),
            run("set", &["7", "--field", "Title=x"]),
            "be a folder",
        ),
        (
            &read,
            row(&there, Some("*")),
            run("delete", &["7"]),
            "one version",
        ),
        (
            &read,
            row(&there, Some("W/\"x\"")),
            run("delete", &["7"]),
            "one version",
        ),
    ] {
        let harness = ready(0).await;
        harness.on(TENANT, target, answer).await;
        let error = harness.run(&args).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{message}");
    }
    // Before any sign-in or request.
    let harness = Harness::new().await;
    for (fields, says) in [
        (&["--field", "Title"][..], "NAME=VALUE"),
        (&["--field", "Author/Title=x"], "not a part of one"),
        (
            &["--field", "Title=a", "--field", "title=b"],
            "as Title and as title",
        ),
    ] {
        let run = harness.run(&run("create", fields)).await.expect(1);
        assert!(run.stdout().contains(says), "{}", run.stdout());
    }
}

/// The options that every command which changes the tenant obeys.
#[tokio::test]
async fn the_safety_options_hold_for_rows() {
    let there = json!({"Title": "INV"});
    let read = format!("{}/items(7)", list());
    let title = format!("{read}?$select=Id,Title,FileSystemObjectType");
    for args in [
        run("create", &["--field", "Title=x"]),
        run("set", &["7", "--field", "Title=x"]),
        run("delete", &["7"]),
    ] {
        // No write is mounted, so none may be sent.
        let harness = ready(0).await;
        for target in [&read, &title] {
            harness.on(TENANT, target, row(&there, Some(TAG))).await;
        }
        let refused = harness.run(&[&args[..], &["--no-write"]].concat()).await;
        assert_eq!(refused.expect(1).json()["error"]["code"], "WriteRefused");
        assert!(harness.asked(TENANT).await.is_empty());
        let plan = harness.run(&[&args[..], &["--dry-run"]].concat()).await;
        assert_eq!(plan.expect(0).json()["results"]["applied"], false);
        let other = "0".repeat(64);
        let other = [&args[..], &["--expect-digest", &other]].concat();
        let shown = harness.run(&other).await.expect(3).json();
        assert_eq!(shown["error"]["code"], "DigestMismatch");
    }
}

#[tokio::test]
async fn only_what_changes_is_sent() {
    let read = format!(
        "{}/items(7)?$select=Id,Status,Amount,FileSystemObjectType",
        list()
    );
    let old = json!({"Status": "Open", "Amount": 3});
    let harness = ready(0).await;
    harness.first(TENANT, &read, 1, row(&old, Some(TAG))).await;
    let target = format!("{}/items(7)", list());
    let sent = json!({"Status": "Paid"});
    harness
        .on_patch(TENANT, &target, TAG, &sent, ResponseTemplate::new(204))
        .await;
    let after = format!("{target}?$select=Id,Status,FileSystemObjectType");
    harness.on(TENANT, &after, row(&sent, Some(NEWER))).await;
    let args = run(
        "set",
        &["7", "--field", "Status=Paid", "--field", "Amount=3"],
    );
    harness.run(&args).await.expect(0);

    for (shown, says) in [
        (json!({"Status": "Paid", "Amount": 3}), "already"),
        (json!({"Status": "Open"}), "did not show what Amount"),
    ] {
        let harness = ready(0).await;
        harness.on(TENANT, &read, row(&shown, Some(TAG))).await;
        let error = harness.run(&args).await.expect(1).json();
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(says), "{message}");
    }
}

const OTHER: &str = "00000000-0000-4000-8000-000000000072";

/// Somebody whom the site knows, or nobody.
async fn known(harness: &Harness, address: &str, id: Option<u32>) {
    let login = format!("i:0#.f|membership|{address}");
    let found: Vec<Value> = id
        .map(|id| json!({"Id": id, "Title": address.split('@').next(), "LoginName": login, "PrincipalType": 1}))
        .into_iter()
        .collect();
    harness
        .json(TENANT, &by_login(&login), json!({ "value": found }))
        .await;
}

/// The question who on the site has this login name.
fn by_login(login: &str) -> String {
    format!(
        "/sites/finance/_api/web/siteusers?$select={}&$filter=LoginName%20eq%20%27{}%27",
        Member::SELECT,
        login
            .replace('#', "%23")
            .replace('|', "%7C")
            .replace(':', "%3A")
            .replace('@', "%40")
    )
}

/// Where the lookups point, and one row there.
async fn other_list(harness: &Harness, id: u32, answer: ResponseTemplate) {
    let source = |name: &str| {
        json!({"Id": name, "EntityPropertyName": name, "InternalName": name,
               "LookupList": format!("{{{OTHER}}}"), "LookupField": "Title"})
    };
    let columns = json!({"value": [{"Id": "Title", "InternalName": "Title"},
                                   source("Project"), source("Parts")]});
    let target = format!("{}/fields?$select={}", list(), LookupSource::SELECT);
    harness.json(TENANT, &target, columns).await;
    let target =
        format!("/sites/finance/_api/web/lists(guid'{OTHER}')/items({id})?$select=Id,Title");
    harness.on(TENANT, &target, answer).await;
}

/// People and lookups are sent as ids under names of their own, and the plan
/// says who and what they are.
#[tokio::test]
async fn people_lookups_links_and_several_choices_are_written() {
    let sent = json!({
        "OwnerId": 5, "TeamId": [5, 9], "ProjectId": 12, "PartsId": [12],
        "Site": {"Url": "https://contoso.example/a", "Description": "The report"},
        "Tags": ["Open", "Odd"],
    });
    let mut shown = sent.clone();
    shown["TeamId"] = json!([9, 5]);
    let mut other = sent.clone();
    other["TeamId"] = json!([5]);
    for (after, exit, check) in [(&shown, 0, "verified"), (&other, 4, "different")] {
        let harness = ready(0).await;
        known(&harness, "sam@contoso.example", Some(5)).await;
        known(&harness, "alex@contoso.example", Some(9)).await;
        let there = json_response(200, json!({"Id": 12, "Title": "Alpha"}));
        other_list(&harness, 12, there).await;
        let made = json_response(201, json!({"Id": 7}));
        harness
            .on_write(TENANT, &format!("{}/items", list()), &sent, made)
            .await;
        let read = format!(
            "{}/items(7)?$select=Id,OwnerId,TeamId,ProjectId,PartsId,Site,Tags,FileSystemObjectType",
            list()
        );
        harness.on(TENANT, &read, row(after, None)).await;
        let args = run(
            "create",
            &[
                "--field",
                "Owner=sam@contoso.example",
                "--field",
                "Team=Sam@contoso.example",
                "--field",
                "Project=12",
                "--field",
                "Parts=12",
                "--field",
                "Site=https://contoso.example/a The report",
                "--field",
                "Tags=Open",
                "--field",
                "Tags=Odd",
                "--field",
                "Team=alex@contoso.example",
            ],
        );
        let value = harness.run(&args).await.expect(exit).json();
        assert_eq!(value["results"]["check"], check);
        assert_eq!(harness.written(TENANT).await, 1);
        let effects = value["results"]["plan"]["effects"].to_string();
        for says in [
            r#"Owner will be \"sam\" (i:0#.f|membership|sam@contoso.example)"#,
            r#"Project will be \"Alpha\" (row 12)"#,
            r#"Site will be \"https://contoso.example/a\" shown as \"The report\""#,
            r#"Tags will be \"Open\", \"Odd\""#,
        ] {
            assert!(effects.contains(says), "{says}: {effects}");
        }
        let warnings = value["results"]["plan"]["warnings"].to_string();
        assert!(warnings.contains(r#"\"Odd\" is not one"#), "{warnings}");
        assert!(!warnings.contains(r#"\"Open\" is not one"#), "{warnings}");
    }
}

/// The old values are shown by name too, and are emptied in the form that
/// each type has.
#[tokio::test]
async fn people_and_lookups_are_changed_and_emptied() {
    let harness = ready(0).await;
    let item = format!("{}/items(7)", list());
    let before = format!(
        "{item}?$select=Id,OwnerId,TeamId,ProjectId,Site,Tags,Owner%2FId,Owner%2FTitle,\
         Team%2FId,Team%2FTitle,Project%2FId,Project%2FTitle,FileSystemObjectType&$expand=Owner,Team,Project"
    );
    let old = json!({
        "OwnerId": 5, "Owner": {"Id": 5, "Title": "Sam"}, "TeamId": [5, 9],
        "Team": [{"Id": 9, "Title": "Alex"}, {"Id": 5, "Title": "Sam"}], "ProjectId": 12,
        "Project": {"Id": 12, "Title": "Alpha"}, "Tags": ["Open"],
        "Site": {"Url": "https://contoso.example/a", "Description": "A"},
    });
    harness
        .first(TENANT, &before, 1, row(&old, Some(TAG)))
        .await;
    let source = json!({"value": [{"Id": "Project", "EntityPropertyName": "Project",
                                   "LookupList": "Self", "LookupField": "Title"}]});
    let target = format!("{}/fields?$select={}", list(), LookupSource::SELECT);
    harness.json(TENANT, &target, source).await;
    let sent = json!({"OwnerId": null, "TeamId": [], "ProjectId": null, "Site": null, "Tags": []});
    harness
        .on_patch(TENANT, &item, TAG, &sent, ResponseTemplate::new(204))
        .await;
    let after =
        format!("{item}?$select=Id,OwnerId,TeamId,ProjectId,Site,Tags,FileSystemObjectType");
    let empty =
        json!({"OwnerId": null, "TeamId": null, "ProjectId": null, "Site": null, "Tags": null});
    harness.on(TENANT, &after, row(&empty, Some(NEWER))).await;
    let args = run(
        "set",
        &[
            "7", "--field", "Owner=", "--field", "Team=", "--field", "Project=", "--field",
            "Site=", "--field", "Tags=",
        ],
    );
    let value = harness.run(&args).await.expect(0).json();
    assert_eq!(value["results"]["check"], "verified");
    let effects = value["results"]["plan"]["effects"].to_string();
    for says in [
        r#"Owner: from \"Sam\" (id 5) to empty"#,
        r#"Team: from \"Sam\" (id 5), \"Alex\" (id 9) to empty"#,
        r#"Project: from \"Alpha\" (id 12) to empty"#,
    ] {
        assert!(effects.contains(says), "{says}: {effects}");
    }
}

/// A guest has a login name of their own, and no address to find them by. The
/// login name of a group or an app is refused before anybody is looked up.
#[tokio::test]
async fn a_guest_is_written_by_login_name() {
    let guest = "pat.guest_fabrikam.example#ext#@contoso.example";
    let harness = ready(0).await;
    known(&harness, guest, Some(34)).await;
    let field = format!("Owner=i:0#.f|membership|{guest}");
    let args = run("create", &["--field", &field, "--dry-run"]);
    let args: Vec<&str> = args.into_iter().filter(|arg| *arg != "--yes").collect();
    let value = harness.run(&args).await.expect(0).json();
    let effects = value["results"]["plan"]["effects"].to_string();
    assert!(
        effects.contains(&format!("(i:0#.f|membership|{guest})")),
        "{effects}"
    );

    let harness = ready(0).await;
    for claim in [
        "c:0(.s|true",
        "c:0t.c|tenant|00000000-0000-4000-8000-000000000004",
        "i:0i.t|00000003-0000-0ff1-ce00-000000000000|app@sharepoint",
    ] {
        let field = format!("Owner={claim}");
        let error = harness.run(&run("create", &["--field", &field])).await;
        let error = error.expect(1).json()["error"]["message"].to_string();
        assert!(error.contains("holds people"), "{error}");
    }
}

/// No write is mounted: sending one would fail the test.
#[tokio::test]
async fn a_person_or_row_that_is_not_there_is_not_written() {
    let create = |field: &'static str| run("create", &["--field", field]);
    let message = async |harness: &Harness, args: &[&str]| {
        let error = harness.run(args).await.expect(1).json();
        error["error"]["message"].as_str().unwrap().to_owned()
    };
    let harness = ready(0).await;
    known(&harness, "sam@contoso.example", None).await;
    let said = message(&harness, &create("Owner=sam@contoso.example")).await;
    assert!(
        said.contains("nobody on the site who signs in as sam@contoso.example"),
        "{said}"
    );
    // Nobody in the part that came is not "nobody".
    let harness = ready(0).await;
    let login = "i:0#.f|membership|sam@contoso.example";
    let cut = json!({"value": [], "odata.nextLink": format!("https://{FOREIGN}/more")});
    harness.json(TENANT, &by_login(login), cut).await;
    let said = message(&harness, &create("Owner=sam@contoso.example")).await;
    assert!(said.contains("did not say clearly who"), "{said}");

    let harness = ready(0).await;
    let missing = sharepoint_error(404, "-2130575338, System.ArgumentException");
    other_list(&harness, 12, missing).await;
    let said = message(&harness, &create("Project=12")).await;
    assert!(said.contains("missing or hidden"), "{said}");
    for bad in ["Project=Alpha", "Project=0", "Project=012"] {
        let said = message(&harness, &create(bad)).await;
        assert!(said.contains("a whole number"), "{said}");
    }

    let harness = ready(0).await;
    let there = json_response(200, json!({"Id": 12, "Title": "Alpha"}));
    other_list(&harness, 12, there).await;
    let twice = run("create", &["--field", "Parts=12", "--field", "Parts=12"]);
    let said = message(&harness, &twice).await;
    assert!(said.contains("the same value twice"), "{said}");

    let harness = ready(0).await;
    let target = format!("{}/fields?$select={}", list(), LookupSource::SELECT);
    harness
        .json(
            TENANT,
            &target,
            json!({"value": [{"Id": "1", "EntityPropertyName": "Project"}]}),
        )
        .await;
    let said = message(&harness, &create("Project=12")).await;
    assert!(said.contains("which list Project"), "{said}");
}

/// Answers that contradict themselves or are not whole. No write is mounted.
#[tokio::test]
async fn an_unclear_answer_about_people_and_lookups_stops_the_write() {
    let message = async |harness: &Harness, args: &[&str]| {
        let error = harness.run(args).await.expect(1).json();
        error["error"]["message"].as_str().unwrap().to_owned()
    };
    // `Keeper` is sent as `KeeperId`, which is a column too.
    for fields in [
        &["--field", "Keeper=sam@contoso.example"][..],
        &["--field", "KeeperId=12"],
        &["--field", "KeeperId=12", "--field", "Keeper="],
    ] {
        let harness = ready(0).await;
        let said = message(&harness, &run("create", fields)).await;
        assert!(said.contains("both KeeperId to SharePoint"), "{said}");
        let set = [&["7"], fields].concat();
        let said = message(&harness, &run("set", &set)).await;
        assert!(said.contains("both KeeperId to SharePoint"), "{said}");
    }
    let harness = ready(0).await;
    let group = "Owner=c:0t.c|tenant|00000000-0000-4000-8000-000000000004";
    let said = message(&harness, &run("create", &["--field", group])).await;
    assert!(said.contains("signs in with"), "{said}");
    let twice = [
        "--field",
        "Team=sam@contoso.example",
        "--field",
        "Team=Sam@contoso.example",
    ];
    let said = message(&harness, &run("create", &twice)).await;
    assert!(said.contains("the same value twice"), "{said}");

    let source = |id: &str| {
        json!({"Id": id, "EntityPropertyName": "Project", "LookupList": format!("{{{OTHER}}}"),
               "LookupField": "Title"})
    };
    let target = format!("{}/fields?$select={}", list(), LookupSource::SELECT);
    for answer in [
        json!({"value": [source("Project"), source("Project")]}),
        json!({"value": [source("another")]}),
        json!({"value": [source("Project"), 42]}),
    ] {
        let harness = ready(0).await;
        harness.json(TENANT, &target, answer).await;
        let said = message(&harness, &run("create", &["--field", "Project=12"])).await;
        assert!(said.contains("nothing was sent"), "{said}");
    }

    let item = format!("{}/items(7)", list());
    let owner = format!(
        "{item}?$select=Id,OwnerId,Owner%2FId,Owner%2FTitle,FileSystemObjectType&$expand=Owner"
    );
    let plain = |name: &str| format!("{item}?$select=Id,{name},FileSystemObjectType");
    for (target, old, field) in [
        (
            owner.clone(),
            json!({"OwnerId": 5, "Owner": {"Id": 9, "Title": "Alex"}}),
            "Owner=",
        ),
        (
            owner.clone(),
            json!({"OwnerId": {"results": [5]}}),
            "Owner=",
        ),
        (
            owner.clone(),
            json!({"OwnerId": null, "Owner": {"Title": "Alex"}}),
            "Owner=",
        ),
        (
            owner.clone(),
            json!({"OwnerId": 5, "Owner": "Alex"}),
            "Owner=",
        ),
        (
            owner.clone(),
            json!({"OwnerId": 5, "Owner": {"results": [{"Id": 5}]}}),
            "Owner=",
        ),
        (
            owner.clone(),
            json!({"OwnerId": 5, "Owner": [{"Id": 5, "Title": "Sam"}]}),
            "Owner=",
        ),
        (owner, json!({"OwnerId": ""}), "Owner="),
        (
            plain("Site"),
            json!({"Site": "https://contoso.example/a, A"}),
            "Site=",
        ),
        (plain("Tags"), json!({"Tags": "Open"}), "Tags="),
    ] {
        let harness = ready(0).await;
        harness.on(TENANT, &target, row(&old, Some(TAG))).await;
        let said = message(&harness, &run("set", &["7", "--field", field])).await;
        assert!(said.contains("in a form that spo does not know"), "{said}");
    }
}

/// An empty text is not how a person is shown to be gone.
#[tokio::test]
async fn an_emptied_person_has_to_be_null() {
    let harness = ready(0).await;
    let item = format!("{}/items(7)", list());
    let before = format!(
        "{item}?$select=Id,OwnerId,Owner%2FId,Owner%2FTitle,FileSystemObjectType&$expand=Owner"
    );
    // The name may be missing: the person can have been deleted.
    let old = json!({"OwnerId": 5});
    harness.on(TENANT, &before, row(&old, Some(TAG))).await;
    harness
        .on_patch(
            TENANT,
            &item,
            TAG,
            &json!({"OwnerId": null}),
            ResponseTemplate::new(204),
        )
        .await;
    let after = format!("{item}?$select=Id,OwnerId,FileSystemObjectType");
    harness
        .on(TENANT, &after, row(&json!({"OwnerId": ""}), Some(NEWER)))
        .await;
    let run = harness.run(&run("set", &["7", "--field", "Owner="])).await;
    let value = run.expect(4).json();
    assert_eq!(value["results"]["check"], "different");
    let effects = value["results"]["plan"]["effects"].to_string();
    assert!(effects.contains("Owner: from id 5 to empty"), "{effects}");
}
