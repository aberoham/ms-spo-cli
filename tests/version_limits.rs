//! `admin version-limit`: a lower limit has SharePoint delete versions for good
//! when a file is next saved.

mod support;

use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::matchers::{body_json, method};
use wiremock::{Mock, ResponseTemplate};

const SITE: &str = "/sites/finance";

fn address() -> String {
    format!("https://{TENANT}{SITE}")
}

async fn answers(harness: &Harness, function: &str, body: &Value, all: Vec<ResponseTemplate>) {
    let target = format!("/_api/SPO.Tenant/{function}");
    harness
        .writes
        .lock()
        .unwrap()
        .push((ADMIN.to_owned(), target.clone()));
    let last = all.len() - 1;
    for (number, answer) in all.into_iter().enumerate() {
        let mock = Mock::given(method("POST"))
            .and(Exactly(target.clone()))
            .and(body_json(body))
            .respond_with(answer);
        let server = harness.server(ADMIN);
        if number == last {
            mock.mount(server).await;
        } else {
            mock.up_to_n_times(1).mount(server).await;
        }
    }
}

async fn site(harness: &Harness, changes: &Value) {
    let mut site = json!({
        "SiteId": "00000000-0000-4000-8000-000000000021", "Url": address(), "Title": "Finance",
        "Status": "Active", "LockState": "Unlock", "VersionCount": "13", "VersionSize": "5000",
    });
    for (name, value) in changes.as_object().unwrap() {
        site[name] = value.clone();
    }
    let body = json!({"url": address(), "includeDetail": true});
    let answer = vec![json_response(200, site)];
    answers(harness, "GetSitePropertiesByUrl", &body, answer).await;
}

fn scope() -> Value {
    json!({"siteUrl": address(), "listParams": {"Title": "Documents"}})
}

fn limits(automatic: bool, keep: u16, days: u16, drafts: u16) -> ResponseTemplate {
    with_drafts(automatic, keep, days, drafts, drafts > 0)
}

fn with_drafts(automatic: bool, keep: u16, days: u16, drafts: u16, on: bool) -> ResponseTemplate {
    json_response(
        200,
        json!({
            "EnableAutoExpirationVersionTrim": automatic, "ExpireVersionsAfterDays": days,
            "MajorVersionLimit": keep, "MajorWithMinorVersionsLimit": drafts,
            "MinorVersionsEnabled": on, "VersioningEnabled": true,
            "VersionPolicyFileTypeOverride": [{
                "EnableAutoExpirationVersionTrim": false, "ExpireVersionsAfter": "PT0S",
                "Extensions": ["pst"], "MajorVersionLimit": 30, "Name": "OutlookPST",
            }],
        }),
    )
}

async fn library(harness: &Harness, folders: &[&str], all: Vec<ResponseTemplate>) {
    answers(harness, "GetFileVersionPolicyForLibrary", &scope(), all).await;
    let states = folders
        .iter()
        .map(|folder| {
            let url = format!("{}/{folder}", address());
            json_response(200, json!({"Status": "NoRequestFound", "Url": url}))
        })
        .collect();
    let function = "GetFileVersionBatchDeleteJobProgressForLibrary";
    answers(harness, function, &scope(), states).await;
}

const CHANGE: &str = "SetFileVersionPolicyForLibrary";

async fn change(harness: &Harness, params: Value) {
    change_with(harness, params, true).await;
}

async fn change_with(harness: &Harness, params: Value, complete: bool) {
    let mut body = scope();
    body["versionPolicyParams"] = params;
    let taken = json_response(
        200,
        json!({"HasTimedout": !complete, "IsComplete": complete}),
    );
    answers(harness, CHANGE, &body, vec![taken]).await;
}

async fn changes(harness: &Harness) -> usize {
    let all = harness.server(ADMIN).received_requests().await.unwrap();
    all.iter()
        .filter(|one| one.url.path().ends_with(CHANGE))
        .count()
}

fn setting(more: &[&'static str]) -> Vec<&'static str> {
    let args = [
        "admin",
        "version-limit",
        "set",
        SITE,
        "--library",
        "Documents",
    ];
    [&args[..], more].concat()
}

/// Plans, then approves with the digest of that plan.
async fn approved(harness: &Harness, more: &[&'static str], exit: i32) -> Value {
    let plan = [&setting(more)[..], &["--dry-run", "--json"]].concat();
    let plan = harness.run(&plan).await.expect(0).json();
    let digest = plan["results"]["plan"]["digest"].as_str().unwrap();
    let args = setting(more);
    let args = [&args[..], &["--yes", "--json", "--expect-digest", digest]].concat();
    harness.run(&args).await.expect(exit).json()
}

#[tokio::test]
async fn the_limits_are_shown_as_they_are() {
    let off = json_response(
        200,
        json!({
            "EnableAutoExpirationVersionTrim": false, "ExpireVersionsAfterDays": 0,
            "MajorVersionLimit": 0, "MajorWithMinorVersionsLimit": 0,
            "MinorVersionsEnabled": false, "VersioningEnabled": false,
        }),
    );
    for (answer, words, keep, versioning) in [
        (limits(false, 100, 0, 0), "the newest 100", json!(100), true),
        (
            limits(false, 100, 60, 7),
            "for 60 days, drafts of 7",
            json!(100),
            true,
        ),
        (
            limits(true, 500, 0, 0),
            "automatic limits",
            json!(null),
            true,
        ),
        // Site Pages.
        (limits(false, 0, 0, 0), "all of them", json!(null), true),
        (off, "versioning is off", json!(null), false),
    ] {
        let harness = Harness::signed_in(Access::AdminRead).await;
        library(&harness, &["Shared Documents"], vec![answer]).await;
        let args = [
            "admin",
            "version-limit",
            "show",
            SITE,
            "--library",
            "Documents",
        ];
        let shown = harness.run(&args).await.expect(0).stdout();
        assert!(shown.contains(words), "{words}: {shown}");
        let args = [&args[..], &["--json"]].concat();
        let shown = harness.run(&args).await.expect(0).json();
        assert_eq!(shown["results"]["limits"]["keep"], keep, "{shown:#}");
        assert_eq!(shown["results"]["limits"]["versioning"], versioning);
    }
}

#[tokio::test]
async fn an_answer_without_the_limits_is_not_taken_for_no_limit() {
    let harness = Harness::signed_in(Access::AdminRead).await;
    let part = json_response(
        200,
        json!({"VersioningEnabled": true, "EnableAutoExpirationVersionTrim": false}),
    );
    library(&harness, &["Shared Documents"], vec![part]).await;
    let args = [
        "admin",
        "version-limit",
        "show",
        SITE,
        "--library",
        "Documents",
    ];
    harness.run(&args).await.expect(1);
}

#[tokio::test]
async fn nothing_changes_without_the_digest_of_a_plan_that_warns() {
    let harness = Harness::signed_in(Access::Admin).await;
    site(&harness, &json!({})).await;
    library(
        &harness,
        &["Shared Documents"],
        vec![limits(false, 500, 0, 0)],
    )
    .await;
    let run = harness.run(&setting(&["--keep", "5", "--dry-run"])).await;
    let plan = run.expect(0).stdout();
    for said in [
        "for good",
        "no recycle bin",
        "Shared Documents",
        "Until now: the newest 500",
        "From now on: the newest 5",
        "--library 'Documents' --keep 500",
        "limit of their own, which stays: pst: the newest 30",
    ] {
        assert!(plan.contains(said), "{said}: {plan}");
    }
    harness
        .run(&setting(&["--keep", "5", "--yes"]))
        .await
        .expect(3);
    for wrong in [
        &["--yes"][..],
        &["--keep", "5", "--automatic"],
        &["--keep", "0"],
        &["--keep", "50001"],
        &["--expire-after-days", "60"],
        &["--automatic", "--expire-after-days", "60"],
        &["--keep", "5", "--expire-after-days", "29"],
        // It has no drafts.
        &["--keep", "5", "--drafts-of", "3", "--dry-run"],
        &["--automatic", "--drafts-of", "3"],
        // What it has already.
        &["--keep", "500", "--dry-run"],
    ] {
        harness.run(&setting(wrong)).await.expect(1);
    }
    assert_eq!(changes(&harness).await, 0);
}

#[tokio::test]
async fn a_limit_is_set_once_and_read_back_and_the_drafts_keep_theirs() {
    for (after, folder, exit, check) in [
        (limits(false, 100, 60, 7), "Shared Documents", 0, "verified"),
        (limits(false, 500, 0, 7), "Shared Documents", 4, "different"),
        (
            limits(false, 100, 60, 0),
            "Shared Documents",
            4,
            "different",
        ),
        // Another library has the title now.
        (limits(false, 100, 60, 7), "Other", 4, "different"),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        site(&harness, &json!({})).await;
        let old = || limits(false, 500, 0, 7);
        let same = "Shared Documents";
        library(
            &harness,
            &[same, same, same, folder],
            vec![old(), old(), old(), after],
        )
        .await;
        change(
            &harness,
            json!({
                "EnableAutoExpirationVersionTrim": false, "MajorVersionLimit": 100,
                "ExpireVersionsAfterDays": 60, "MajorWithMinorVersionsLimit": 7,
            }),
        )
        .await;
        let args = ["--keep", "100", "--expire-after-days", "60"];
        let run = approved(&harness, &args, exit).await;
        assert_eq!(run["results"]["check"], check, "{run:#}");
        assert_eq!(changes(&harness).await, 1);
    }
}

#[tokio::test]
async fn automatic_limits_say_that_the_limit_for_drafts_is_lost() {
    let harness = Harness::signed_in(Access::Admin).await;
    site(&harness, &json!({})).await;
    let old = || limits(false, 500, 0, 7);
    let all = vec![old(), old(), old(), old(), limits(true, 500, 0, 0)];
    library(&harness, &["Shared Documents"], all).await;
    change(&harness, json!({"EnableAutoExpirationVersionTrim": true})).await;
    let run = harness.run(&setting(&["--automatic", "--dry-run"])).await;
    let plan = run.expect(0).stdout();
    assert!(plan.contains("of 7 published versions, is lost"), "{plan}");
    // So the way back names it.
    assert!(plan.contains("--keep 500 --drafts-of 7"), "{plan}");
    let run = approved(&harness, &["--automatic"], 0).await;
    assert_eq!(run["results"]["check"], "verified", "{run:#}");
}

#[tokio::test]
async fn a_change_since_the_plan_or_a_lock_stops_it() {
    let old = || limits(false, 500, 0, 0);
    // The library changed between the approval and the request.
    let harness = Harness::signed_in(Access::Admin).await;
    site(&harness, &json!({})).await;
    let all = vec![old(), old(), limits(false, 300, 0, 0)];
    library(&harness, &["Shared Documents"], all).await;
    approved_fails(&harness).await;
    // Another library took its title.
    let harness = Harness::signed_in(Access::Admin).await;
    site(&harness, &json!({})).await;
    let folders = ["Shared Documents", "Shared Documents", "Other"];
    library(&harness, &folders, vec![old()]).await;
    approved_fails(&harness).await;

    let harness = Harness::signed_in(Access::Admin).await;
    site(&harness, &json!({"LockState": "ReadOnly"})).await;
    library(&harness, &["Shared Documents"], vec![old()]).await;
    let run = harness.run(&setting(&["--keep", "5", "--dry-run"])).await;
    let said = run.expect(1).stderr();
    assert!(said.contains("locked"), "{said}");
}

#[tokio::test]
async fn an_end_that_is_dropped_is_said_and_versioning_that_is_off_refuses() {
    let harness = Harness::signed_in(Access::Admin).await;
    site(&harness, &json!({})).await;
    library(
        &harness,
        &["Shared Documents"],
        vec![limits(false, 500, 60, 0)],
    )
    .await;
    let run = harness.run(&setting(&["--keep", "5", "--dry-run"])).await;
    let plan = run.expect(0).stdout();
    assert!(plan.contains("no longer end after 60 days"), "{plan}");
    assert!(plan.contains("--keep 500 --expire-after-days 60"), "{plan}");

    let harness = Harness::signed_in(Access::Admin).await;
    site(&harness, &json!({})).await;
    let off = json!({
        "EnableAutoExpirationVersionTrim": false, "ExpireVersionsAfterDays": 0,
        "MajorVersionLimit": 0, "MajorWithMinorVersionsLimit": 0,
        "MinorVersionsEnabled": false, "VersioningEnabled": false,
    });
    library(
        &harness,
        &["Shared Documents"],
        vec![json_response(200, off)],
    )
    .await;
    let run = harness.run(&setting(&["--keep", "5", "--yes"])).await;
    let said = run.expect(1).stderr();
    assert!(said.contains("versioning is off"), "{said}");
    assert_eq!(changes(&harness).await, 0);
}

#[tokio::test]
async fn drafts_without_a_limit_can_be_put_back_and_have_to_be_on_still() {
    let harness = Harness::signed_in(Access::Admin).await;
    site(&harness, &json!({})).await;
    let on = || with_drafts(false, 500, 0, 0, true);
    let all = vec![on(), on(), on(), limits(false, 500, 0, 0)];
    library(&harness, &["Shared Documents"], all).await;
    let more = ["--keep", "5", "--drafts-of", "3"];
    let run = harness
        .run(&setting(&[&more[..], &["--dry-run"]].concat()))
        .await;
    let plan = run.expect(0).stdout();
    assert!(plan.contains("--keep 500 --drafts-of 0"), "{plan}");
    // Somebody turns drafts off between the approval and the request.
    let run = approved(&harness, &more, 1).await;
    let said = run["error"].to_string();
    assert!(said.contains("changed since the plan"), "{run:#}");
    assert_eq!(changes(&harness).await, 0);
}

#[tokio::test]
async fn an_answer_that_says_unfinished_is_not_called_verified() {
    let harness = Harness::signed_in(Access::Admin).await;
    site(&harness, &json!({})).await;
    let old = || limits(false, 500, 0, 7);
    let all = vec![old(), old(), old(), limits(false, 100, 0, 2)];
    library(&harness, &["Shared Documents"], all).await;
    let params = json!({
        "EnableAutoExpirationVersionTrim": false, "MajorVersionLimit": 100,
        "ExpireVersionsAfterDays": 0, "MajorWithMinorVersionsLimit": 2,
    });
    change_with(&harness, params, false).await;
    let run = approved(&harness, &["--keep", "100", "--drafts-of", "2"], 4).await;
    assert_eq!(run["results"]["check"], "unverified", "{run:#}");
}

async fn approved_fails(harness: &Harness) {
    let plan = setting(&["--keep", "5", "--dry-run", "--json"]);
    let plan = harness.run(&plan).await.expect(0).json();
    let digest = plan["results"]["plan"]["digest"].as_str().unwrap();
    let args = setting(&["--keep", "5", "--yes"]);
    let args = [&args[..], &["--expect-digest", digest]].concat();
    let said = harness.run(&args).await.expect(1).stderr();
    assert!(said.contains("changed since the plan"), "{said}");
    assert_eq!(changes(harness).await, 0);
}
