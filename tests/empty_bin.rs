//! `recycle-bin empty`: deletes for good, so what it must not do is tested
//! first.

mod support;

use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::matchers::{body_json, method};
use wiremock::{Mock, ResponseTemplate};

const SITE: &str = "/sites/finance";
const EMPTY: &[&str] = &["recycle-bin", "empty", SITE, "--json"];
const DELETE: &str = "/sites/finance/_api/site/RecycleBin/DeleteByIds";
const LIST: &str =
    "/sites/finance/_api/site/RecycleBin?$select=Id,Title,LeafName,DirName,ItemType,\
ItemState,Size,DeletedDate,DeletedByName,DeletedByEmail,AuthorName,AuthorEmail";

fn id(number: usize) -> String {
    format!("00000000-0000-4000-8000-{number:012x}")
}

/// The mock's clock says 5 January 2026.
fn entry(number: usize, stage: u8, deleted: &str) -> Value {
    json!({
        "Id": id(number), "LeafName": format!("{number}.txt"), "Title": format!("{number}.txt"),
        "DirName": "sites/finance/Shared Documents", "ItemType": 1, "ItemState": stage,
        "Size": "1024", "DeletedDate": deleted, "DeletedByName": "Alex Wilber",
    })
}

const OLD: &str = "2025-11-05T10:00:00Z";
const NEW: &str = "2026-01-04T10:00:00Z";

const USER: &str =
    "/sites/finance/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin";

/// The bin, one answer after the other; the last one stays. An administrator
/// of the site asks.
async fn bin(harness: &Harness, all: Vec<ResponseTemplate>) {
    let user = json!({"Id": 9, "IsSiteAdmin": true});
    harness.json(TENANT, USER, user).await;
    let last = all.len() - 1;
    for (number, answer) in all.into_iter().enumerate() {
        let mock = Mock::given(method("GET"))
            .and(Exactly(LIST.to_owned()))
            .respond_with(answer);
        if number == last {
            mock.mount(harness.server(TENANT)).await;
        } else {
            mock.up_to_n_times(1).mount(harness.server(TENANT)).await;
        }
    }
}

/// Expects one request for these entries.
async fn deletes(harness: &Harness, ids: &[String], answer: ResponseTemplate) {
    harness
        .writes
        .lock()
        .unwrap()
        .push((TENANT.to_owned(), DELETE.to_owned()));
    Mock::given(method("POST"))
        .and(Exactly(DELETE.to_owned()))
        .and(body_json(json!({"ids": ids})))
        .respond_with(answer)
        .expect(1)
        .mount(harness.server(TENANT))
        .await;
}

fn done() -> ResponseTemplate {
    json_response(200, json!({"odata.null": true}))
}

fn list(entries: &[Value]) -> ResponseTemplate {
    json_response(200, json!({"value": entries}))
}

async fn plan(harness: &Harness, more: &[&str]) -> Value {
    let args = [EMPTY, more, &["--dry-run"]].concat();
    harness.run(&args).await.expect(0).json()["results"]["plan"].clone()
}

async fn go(harness: &Harness, more: &[&str], digest: &Value, exit: i32) -> Value {
    let approval = ["--yes", "--expect-digest", digest.as_str().unwrap()];
    let args = [EMPTY, more, &approval].concat();
    harness.run(&args).await.expect(exit).json()
}

#[tokio::test]
async fn only_the_entries_of_the_plan_are_deleted() {
    let harness = Harness::signed_in(Access::Write).await;
    let was = [entry(1, 2, OLD), entry(2, 1, NEW), entry(3, 1, OLD)];
    // Somebody deletes a fourth file at the same time. It stays.
    let after = [entry(4, 1, NEW)];
    bin(&harness, vec![list(&was), list(&was), list(&after)]).await;
    deletes(&harness, &[id(1), id(3), id(2)], done()).await;
    let shown = plan(&harness, &[]).await;
    assert_eq!(shown["typeToApprove"], format!("https://{TENANT}{SITE}"));
    let effects = shown["effects"].to_string();
    for part in [
        "3 entries, 3.0 KB",
        "first stage: 2",
        "second stage: 1",
        "Nobody can bring them back",
    ] {
        assert!(effects.contains(part), "{part}: {effects}");
    }
    let run = go(&harness, &[], &shown["digest"], 0).await;
    assert_eq!(run["results"]["check"], "verified");
    assert_eq!(run["results"]["result"]["gone"], 3);
}

#[tokio::test]
async fn a_stage_and_an_age_leave_the_rest_alone() {
    let mut undated = entry(5, 1, OLD);
    undated["DeletedDate"] = Value::Null;
    let was = [
        entry(1, 2, OLD),
        entry(2, 1, NEW),
        entry(3, 1, OLD),
        undated,
    ];
    for (more, ids) in [
        (&["--stage", "2"][..], vec![id(1)]),
        (&["--older-than-days", "30"], vec![id(1), id(3)]),
        (&["--older-than-days", "30", "--stage", "1"], vec![id(3)]),
        // Sixty-one days ago, so just too new for this.
        (&["--older-than-days", "62"], vec![]),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        bin(&harness, vec![list(&was)]).await;
        if ids.is_empty() {
            let args = [EMPTY, more, &["--dry-run"]].concat();
            let run = harness.run(&args).await.expect(1).json();
            assert!(
                run["error"].to_string().contains("none of the 4"),
                "{run:#}"
            );
            continue;
        }
        let shown = plan(&harness, more).await;
        assert_eq!(shown["body"], json!({"ids": ids}));
        let age = more.contains(&"--older-than-days");
        assert_eq!(shown["warnings"].to_string().contains("no date"), age);
    }
}

#[tokio::test]
async fn nothing_is_sent_without_the_whole_bin_and_a_digest() {
    let two = [entry(1, 1, OLD), entry(1, 1, OLD)];
    let mut unnamed = entry(1, 1, OLD);
    unnamed["Id"] = Value::Null;
    let elsewhere = json!({"value": [entry(1, 1, OLD)],
        "odata.nextLink": format!("https://{TENANT}/sites/hr/_api/site/RecycleBin")});
    for (answer, exit) in [
        (list(&[]), 1),
        (list(&two), 1),
        (list(&[unnamed]), 1),
        (json_response(200, elsewhere), 1),
        (
            sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException"),
            1,
        ),
        // --yes alone is not enough.
        (list(&two[..1]), 3),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        bin(&harness, vec![answer]).await;
        let args = [EMPTY, &["--yes"]].concat();
        harness.run(&args).await.expect(exit);
        assert_eq!(times(&harness).await, 0);
    }
}

/// How often something was asked to be deleted.
async fn times(harness: &Harness) -> usize {
    let all = harness.server(TENANT).received_requests().await.unwrap();
    all.iter()
        .filter(|request| request.method.as_str() == "POST")
        .count()
}

#[tokio::test]
async fn a_subsite_and_somebody_who_may_not_see_everything_are_refused() {
    let harness = Harness::signed_in(Access::Write).await;
    let args = ["recycle-bin", "empty", "/sites/finance/team", "--yes"];
    let run = harness.run(&args).await.expect(1);
    assert!(run.stderr().contains("all its subsites"));
    for user in [json!({"Id": 9, "IsSiteAdmin": false}), json!({"Id": 9})] {
        let harness = Harness::signed_in(Access::Write).await;
        harness.json(TENANT, USER, user).await;
        let run = harness.run(&[EMPTY, &["--yes"]].concat()).await.expect(1);
        let error = run.json()["error"].to_string();
        assert!(error.contains("administrator of the site"), "{error}");
    }
}

/// An empty bin shown to somebody who is no administrator any more says
/// nothing.
#[tokio::test]
async fn it_is_not_verified_for_somebody_who_lost_the_site() {
    let harness = Harness::signed_in(Access::Write).await;
    for (number, administrator) in [(2, true), (1, false)] {
        Mock::given(method("GET"))
            .and(Exactly(USER.to_owned()))
            .respond_with(json_response(
                200,
                json!({"Id": 9, "IsSiteAdmin": administrator}),
            ))
            .up_to_n_times(number)
            .mount(harness.server(TENANT))
            .await;
    }
    let was = [entry(1, 1, OLD)];
    bin(&harness, vec![list(&was), list(&was), list(&[])]).await;
    deletes(&harness, &[id(1)], done()).await;
    let digest = plan(&harness, &[]).await["digest"].clone();
    let run = go(&harness, &[], &digest, 4).await;
    assert_eq!(run["results"]["check"], "unverified");
    assert_eq!(run["results"]["result"]["gone"], Value::Null);
}

/// The digest is about every request, not only the first.
#[tokio::test]
async fn another_entry_in_the_last_request_is_another_plan() {
    let was: Vec<Value> = (1..=1001).map(|number| entry(number, 1, OLD)).collect();
    let mut now = was.clone();
    now[1000] = entry(1002, 1, OLD);
    let harness = Harness::signed_in(Access::Write).await;
    bin(&harness, vec![list(&was), list(&now)]).await;
    let digest = plan(&harness, &[]).await["digest"].clone();
    let run = go(&harness, &[], &digest, 3).await;
    assert_eq!(run["error"]["code"], "DigestMismatch");
    assert_eq!(times(&harness).await, 0);
}

#[tokio::test]
async fn the_bin_says_afterwards_what_is_gone() {
    let was = [entry(1, 1, OLD), entry(2, 1, OLD)];
    let moved = [entry(1, 2, OLD), entry(2, 2, OLD)];
    let mut unnamed = entry(1, 1, OLD);
    unnamed["Id"] = "not an id".into();
    let gone_from_bin = || sharepoint_error(400, "-2147024809, System.ArgumentException");
    for (answer, after, exit, check, left) in [
        (done(), list(&was[..1]), 4, "different", json!(1)),
        (done(), list(&moved), 4, "different", json!(2)),
        (
            ResponseTemplate::new(503),
            list(&was),
            4,
            "unverified",
            json!(2),
        ),
        (
            ResponseTemplate::new(503),
            list(&[]),
            4,
            "unverified",
            json!(0),
        ),
        (
            done(),
            ResponseTemplate::new(403),
            4,
            "unverified",
            Value::Null,
        ),
        // An answer that cannot be trusted is not taken for an empty bin.
        (done(), list(&[unnamed]), 4, "unverified", Value::Null),
        (
            done(),
            list(&[entry(1, 1, OLD), entry(1, 1, OLD)]),
            4,
            "unverified",
            Value::Null,
        ),
        (gone_from_bin(), list(&was), 1, "", Value::Null),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        bin(&harness, vec![list(&was), list(&was), after]).await;
        deletes(&harness, &[id(1), id(2)], answer).await;
        let digest = plan(&harness, &[]).await["digest"].clone();
        let run = go(&harness, &[], &digest, exit).await;
        if exit == 1 {
            let error = run["error"].to_string();
            assert!(error.contains("nothing was deleted"), "{error}");
            continue;
        }
        assert_eq!(run["results"]["check"], check, "{run:#}");
        assert_eq!(run["results"]["result"]["left"], left);
        let second = run["outcome"]["reasons"].to_string();
        assert_eq!(
            second.contains("second stage"),
            left == json!(2) && check == "different"
        );
    }
}

#[tokio::test]
async fn a_large_bin_takes_several_requests_and_stops_at_the_first_that_fails() {
    let was: Vec<Value> = (1..=2100).map(|number| entry(number, 1, OLD)).collect();
    let ids: Vec<String> = (1..=2100).map(id).collect();
    let refused = || sharepoint_error(400, "-2147024809, System.ArgumentException");
    for (second, exit, check, gone) in [
        (done(), 0, "verified", 2100),
        (refused(), 4, "unverified", 1000),
        (ResponseTemplate::new(429), 4, "unverified", 1000),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        bin(&harness, vec![list(&was), list(&was), list(&was[gone..])]).await;
        deletes(&harness, &ids[..1000], done()).await;
        deletes(&harness, &ids[1000..2000], second).await;
        if exit == 0 {
            deletes(&harness, &ids[2000..], done()).await;
        }
        let shown = plan(&harness, &[]).await;
        assert_eq!(shown["body"].as_array().unwrap().len(), 3);
        let run = go(&harness, &[], &shown["digest"], exit).await;
        assert_eq!(run["results"]["check"], check);
        assert_eq!(run["results"]["result"]["gone"], gone);
        assert_eq!(times(&harness).await, if exit == 0 { 3 } else { 2 });
        if exit != 0 {
            let said = run["outcome"]["reasons"].to_string();
            assert!(said.contains("request 2 of 3"), "{said}");
        }
    }
}
