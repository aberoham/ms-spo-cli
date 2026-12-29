//! `admin version-trim`: deletes old versions for good, so what it must not
//! do is tested first.

mod support;

use ms_spo_cli::surface::admin::TrimRule;
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::matchers::{body_json, method};
use wiremock::{Mock, ResponseTemplate};

const SITE: &str = "/sites/finance";
const ONE: &str = "00000000-0000-4000-8000-0000000000a1";
const TWO: &str = "00000000-0000-4000-8000-0000000000a2";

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

/// What SharePoint says about a library.
fn job(id: &str, status: &str, keep: u16) -> ResponseTemplate {
    json_response(
        200,
        json!({
            "BatchDeleteMode": 1, "CompleteTimeInUTC": "0001-01-01T00:00:00",
            "DeleteOlderThan": "0001-01-01T00:00:00", "ErrorMessage": "", "FilesProcessed": 7,
            "MajorVersionLimit": keep, "MajorWithMinorVersionsLimit": 0,
            "RequestTimeInUTC": "2026-01-02T03:04:05", "Status": status,
            "StorageReleasedInBytes": "12000", "VersionsDeleted": 6, "VersionsFailed": 0,
            "WorkItemId": id, "Url": folder(),
        }),
    )
}

fn folder() -> String {
    format!("{}/Shared Documents", address())
}

fn none() -> ResponseTemplate {
    json_response(
        200,
        json!({"Status": "NoRequestFound", "WorkItemId": NO_ID, "Url": folder()}),
    )
}

const NO_ID: &str = "00000000-0000-0000-0000-000000000000";
const LIBRARY_STATE: &str = "GetFileVersionBatchDeleteJobProgressForLibrary";

async fn states(harness: &Harness, all: Vec<ResponseTemplate>) {
    answers(harness, LIBRARY_STATE, &scope(), all).await;
}

fn taken() -> ResponseTemplate {
    json_response(200, json!({"HasTimedout": false, "IsComplete": true}))
}

async fn start(harness: &Harness, rule: TrimRule, answer: ResponseTemplate) {
    let body = rule.request(&address(), Some("Documents"));
    let function = "NewFileVersionBatchDeleteJobForLibrary";
    answers(harness, function, &body, vec![answer]).await;
}

const START: [&str; 6] = [
    "admin",
    "version-trim",
    "start",
    SITE,
    "--library",
    "Documents",
];

fn starting(more: &[&'static str]) -> Vec<&'static str> {
    [&START[..], more].concat()
}

async fn digest(harness: &Harness, args: &[&str]) -> String {
    let args = [args, &["--dry-run", "--json"]].concat();
    let plan = harness.run(&args).await.expect(0).json();
    plan["results"]["plan"]["digest"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn starts(harness: &Harness) -> usize {
    let all = harness.server(ADMIN).received_requests().await.unwrap();
    all.iter()
        .filter(|one| one.url.path().contains("NewFileVersionBatchDeleteJob"))
        .count()
}

#[tokio::test]
async fn nothing_is_deleted_without_a_rule_and_the_digest_of_the_plan() {
    let harness = Harness::signed_in(Access::Admin).await;
    site(&harness, &json!({"HasHolds": true})).await;
    states(&harness, vec![none()]).await;
    let run = harness.run(&starting(&["--keep", "3", "--dry-run"])).await;
    let plan = run.expect(0).stdout();
    for said in [
        "DELETES",
        "newest 3",
        "no recycle bin",
        "13 old versions",
        "Shared Documents",
        "holds the content",
    ] {
        assert!(plan.contains(said), "{said}: {plan}");
    }
    // `--yes` alone is not enough for this.
    let run = harness.run(&starting(&["--keep", "3", "--yes"])).await;
    run.expect(3);
    // No rule, two rules, or less than SharePoint takes.
    for wrong in [
        &["--yes"][..],
        &["--keep", "3", "--automatic"],
        &["--keep", "0"],
        &["--older-than-days", "29"],
    ] {
        harness.run(&starting(wrong)).await.expect(1);
    }
    let subsite = [
        "admin",
        "version-trim",
        "start",
        "/sites/finance/sub",
        "--keep",
        "3",
    ];
    harness.run(&subsite).await.expect(1);
    assert_eq!(starts(&harness).await, 0);
}

#[tokio::test]
async fn versions_are_deleted_once_and_the_job_is_read_back() {
    for (after, exit, check) in [
        (job(TWO, "New", 3), 0, "verified"),
        (job(TWO, "New", 4), 4, "different"),
        (job(TWO, "CompleteWithFailure", 3), 4, "different"),
        // Still the one from before.
        (job(ONE, "CompleteSuccess", 3), 4, "different"),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        site(&harness, &json!({})).await;
        let old = || job(ONE, "CompleteSuccess", 3);
        states(&harness, vec![old(), old(), old(), after]).await;
        start(&harness, TrimRule::Keep(3), taken()).await;
        let args = starting(&["--keep", "3"]);
        let digest = digest(&harness, &args).await;
        let mut args = args;
        args.extend(["--yes", "--json", "--expect-digest", &digest]);
        let run = harness.run(&args).await.expect(exit).json();
        assert_eq!(run["results"]["check"], check, "{run:#}");
        assert_eq!(starts(&harness).await, 1);
    }
}

#[tokio::test]
async fn nothing_begins_in_a_locked_site_or_beside_another_deletion() {
    for (changes, state, reason) in [
        (json!({"LockState": "ReadOnly"}), none(), "locked"),
        (json!({}), job(ONE, "New", 3), "still deleting"),
        // A state that nobody knows is not taken for an end.
        (json!({}), job(ONE, "Resting", 3), "still deleting"),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        site(&harness, &changes).await;
        states(&harness, vec![state]).await;
        let run = harness.run(&starting(&["--keep", "3", "--dry-run"])).await;
        let run = run.expect(1);
        assert!(run.stderr().contains(reason), "{}", run.stderr());
    }
}

#[tokio::test]
async fn a_deletion_is_followed_to_its_end() {
    let args = [
        "admin",
        "version-trim",
        "status",
        SITE,
        "--library",
        "Documents",
        "--json",
    ];
    for (status, exit) in [
        ("CompleteSuccess", 0),
        ("New", 4),
        ("CompleteWithFailure", 4),
        ("Resting", 4),
    ] {
        let harness = Harness::signed_in(Access::AdminRead).await;
        states(&harness, vec![job(ONE, status, 3)]).await;
        let run = harness.run(&args).await.expect(exit).json();
        let job = &run["results"]["job"];
        assert_eq!(job["state"], status);
        assert_eq!(job["rule"], json!({"keep": 3}));
        assert_eq!(job["versionsDeleted"], 6);
        assert_eq!(job["bytesReleased"], 12000);
        assert_eq!(job["requestedAt"], "2026-01-02T03:04:05Z");
        assert_eq!(job["completedAt"], Value::Null);
    }
    let harness = Harness::signed_in(Access::AdminRead).await;
    states(&harness, vec![job(ONE, "InProgress", 3)]).await;
    let run = harness.run(&args[..args.len() - 1]).await.expect(4);
    let said = run.stdout();
    assert!(said.contains("11.7 KB (12000 bytes)"), "{said}");
    let harness = Harness::signed_in(Access::AdminRead).await;
    states(&harness, vec![none()]).await;
    harness.run(&args).await.expect(1);
    // Neither a state nor "none".
    let harness = Harness::signed_in(Access::AdminRead).await;
    states(
        &harness,
        vec![json_response(
            200,
            json!({"Status": "New", "Url": folder()}),
        )],
    )
    .await;
    harness.run(&args).await.expect(1);
}

/// The title went to another library after the request was sent.
#[tokio::test]
async fn another_library_does_not_vouch_for_this_one() {
    let other = |id: &str, status: &str| {
        json_response(
            200,
            json!({"Status": status, "WorkItemId": id, "BatchDeleteMode": 1, "MajorVersionLimit": 3,
                   "MajorWithMinorVersionsLimit": 0, "Url": format!("{}/Other", address())}),
        )
    };
    let harness = Harness::signed_in(Access::Admin).await;
    site(&harness, &json!({})).await;
    states(&harness, vec![none(), none(), none(), other(TWO, "New")]).await;
    start(&harness, TrimRule::Keep(3), taken()).await;
    let args = starting(&["--keep", "3"]);
    let digest = digest(&harness, &args).await;
    let mut args = args;
    args.extend(["--yes", "--json", "--expect-digest", &digest]);
    let run = harness.run(&args).await.expect(4).json();
    assert_eq!(run["results"]["check"], "unverified", "{run:#}");

    let harness = Harness::signed_in(Access::Admin).await;
    let running = || job(ONE, "New", 3);
    states(
        &harness,
        vec![running(), running(), other(NO_ID, "NoRequestFound")],
    )
    .await;
    let function = "RemoveFileVersionBatchDeleteJobForLibrary";
    answers(&harness, function, &scope(), vec![taken()]).await;
    let args = [
        "admin",
        "version-trim",
        "cancel",
        SITE,
        "--library",
        "Documents",
        "--yes",
        "--json",
    ];
    let run = harness.run(&args).await.expect(4).json();
    assert_eq!(run["results"]["check"], "unverified", "{run:#}");
}

/// The approval was for this library, and with this hold on the site.
#[tokio::test]
async fn an_approval_is_not_for_another_library_or_a_site_without_its_hold() {
    let other = json_response(
        200,
        json!({"Status": "NoRequestFound", "Url": format!("{}/Other", address())}),
    );
    for (later, holds) in [(other, true), (none(), false)] {
        let harness = Harness::signed_in(Access::Admin).await;
        let body = json!({"url": address(), "includeDetail": true});
        let with = |holds: bool| {
            json_response(
                200,
                json!({"SiteId": "00000000-0000-4000-8000-000000000021", "Url": address(),
                       "LockState": "Unlock", "HasHolds": holds}),
            )
        };
        let all = vec![with(true), with(true), with(holds)];
        answers(&harness, "GetSitePropertiesByUrl", &body, all).await;
        states(&harness, vec![none(), none(), later]).await;
        let args = starting(&["--keep", "3"]);
        let digest = digest(&harness, &args).await;
        let mut args = args;
        args.extend(["--yes", "--expect-digest", &digest]);
        let run = harness.run(&args).await.expect(1);
        assert!(
            run.stderr().contains("changed since the plan"),
            "{}",
            run.stderr()
        );
        assert_eq!(starts(&harness).await, 0);
    }
}

/// For a whole site the answer is a text with JSON, where everything is a
/// text and the dates have another form.
#[tokio::test]
async fn the_state_of_a_whole_site_has_a_form_of_its_own() {
    let told = json!({
        "WorkItemId": ONE, "BatchDeleteMode": "DeleteOlderThanDays",
        "DeleteOlderThan": "01/02/2025 00:00:00", "MajorVersionLimit": "-1", "Status": "New",
        "ErrorMessage": "", "RequestTimeInUTC": "01/02/2026 03:04:05",
        "CompleteTimeInUTC": "01/01/0001 00:00:00", "FilesProcessed": "0",
        "VersionsDeleted": "2", "VersionsFailed": "0", "StorageReleased": "9",
    });
    let harness = Harness::signed_in(Access::AdminRead).await;
    let answer = json_response(200, json!({"value": told.to_string()}));
    let body = json!({"siteUrl": address()});
    answers(
        &harness,
        "GetFileVersionBatchDeleteJobProgress",
        &body,
        vec![answer],
    )
    .await;
    let args = ["admin", "version-trim", "status", SITE, "--json"];
    let run = harness.run(&args).await.expect(4).json();
    let job = &run["results"]["job"];
    assert_eq!(
        job["rule"],
        json!({"olderThan": "2025-01-02T00:00:00Z"}),
        "{run:#}"
    );
    assert_eq!(job["requestedAt"], "2026-01-02T03:04:05Z");
    assert_eq!(job["bytesReleased"], 9);
    assert_eq!(run["results"]["library"], Value::Null);
}

#[tokio::test]
async fn a_deletion_is_stopped_only_while_it_runs() {
    let args = [
        "admin",
        "version-trim",
        "cancel",
        SITE,
        "--library",
        "Documents",
        "--yes",
        "--json",
    ];
    for (after, exit, check) in [
        (none(), 0, "verified"),
        (job(ONE, "Cancelled", 3), 0, "verified"),
        (job(ONE, "New", 3), 4, "different"),
        (job(ONE, "CompleteSuccess", 3), 4, "different"),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        let running = || job(ONE, "New", 3);
        states(&harness, vec![running(), running(), after]).await;
        let function = "RemoveFileVersionBatchDeleteJobForLibrary";
        answers(&harness, function, &scope(), vec![taken()]).await;
        let run = harness.run(&args).await.expect(exit).json();
        assert_eq!(run["results"]["check"], check, "{run:#}");
    }
    for state in [none(), job(ONE, "CompleteSuccess", 3)] {
        let harness = Harness::signed_in(Access::Admin).await;
        states(&harness, vec![state]).await;
        harness.run(&args).await.expect(1);
    }
}

/// Whether SharePoint sends the time of day or cuts it off, the number of days
/// is the one that was asked for.
#[tokio::test]
async fn the_days_of_a_rule_are_read_back_at_any_hour() {
    for (older, asked) in [
        ("2025-01-02T23:04:05", "2026-01-02T23:04:05"),
        ("2025-01-02T23:59:59", "2026-01-03T00:00:01"),
        ("2025-01-02T00:00:00", "2026-01-02T23:04:05"),
        ("2025-01-02T00:00:00", "2026-01-02T00:00:00"),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        site(&harness, &json!({})).await;
        let after = json!({
            "BatchDeleteMode": 0, "DeleteOlderThan": older, "RequestTimeInUTC": asked,
            "Status": "New", "WorkItemId": TWO, "Url": folder(),
        });
        let after = json_response(200, after);
        states(&harness, vec![none(), none(), none(), after]).await;
        start(&harness, TrimRule::OlderThanDays(365), taken()).await;
        let args = starting(&["--older-than-days", "365"]);
        let digest = digest(&harness, &args).await;
        let mut args = args;
        args.extend(["--yes", "--json", "--expect-digest", &digest]);
        let run = harness.run(&args).await.expect(0).json();
        assert_eq!(run["results"]["check"], "verified", "{older} {asked}");
    }
}
