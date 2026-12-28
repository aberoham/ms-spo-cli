//! `file upload`: what is sent, in which order, and what is left behind when
//! any step of it fails (R-22).

mod support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ms_spo_cli::env::{test_epoch, Clock, Input, ManualClock, ManualInterrupt};
use ms_spo_cli::token::Access;
use ms_spo_cli::transfer::quickxor::QuickXor;
use ms_spo_cli::transfer::upload::FRAGMENT_BYTES;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const REMOTE: &str = "/sites/finance/Docs/a.pdf";
const NEW: &str = "/v1.0/drives/D1/items/ROOT:/a.pdf:/createUploadSession";
const VERSION: &str = "/v1.0/drives/D1/items/F1/createUploadSession";
const E_TAG: &str = "\"{00000000-0000-4000-8000-000000000081},3\"";

fn hash(bytes: &[u8]) -> String {
    let mut hash = QuickXor::default();
    hash.update(bytes);
    hash.finish()
}

fn item(id: &str, name: &str, bytes: &[u8]) -> Value {
    json!({
        "id": id, "name": name, "size": bytes.len(), "eTag": E_TAG,
        "file": {"hashes": {"quickXorHash": hash(bytes)}},
        "parentReference": {"driveId": "D1"},
        "webUrl": format!("https://{TENANT}/sites/finance/Docs/{name}"),
    })
}

fn body(behaviour: &str) -> Value {
    json!({"item": {"@microsoft.graph.conflictBehavior": behaviour}})
}

fn opened() -> ResponseTemplate {
    let address = format!("https://{TENANT}{SESSION}");
    json_response(
        200,
        json!({"uploadUrl": address, "expirationDateTime": "2026-01-06T09:00:00Z"}),
    )
}

fn next(from: u64) -> ResponseTemplate {
    json_response(202, ranges(from))
}

fn ranges(from: u64) -> Value {
    json!({"nextExpectedRanges": [format!("{from}-")]})
}

fn local(harness: &Harness, bytes: &[u8]) -> String {
    let path = harness.file("a.pdf");
    std::fs::write(&path, bytes).unwrap();
    path.display().to_string()
}

fn args<'a>(file: &'a str, more: &[&'a str]) -> Vec<&'a str> {
    [&["file", "upload", file, REMOTE, "--json"], more].concat()
}

/// A free name, and a session for it.
async fn ready(name: &str) -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    mount_free_name(&harness, name).await;
    let target = NEW.replace("a.pdf", name);
    harness
        .on_write(GRAPH, &target, &body("fail"), opened())
        .await;
    harness
        .on_session("DELETE", None, 9, ResponseTemplate::new(204))
        .await;
    harness
}

/// A file of two fragments and a bit, and their ranges.
fn long() -> (Vec<u8>, [String; 3]) {
    let total = 2 * FRAGMENT_BYTES + 7;
    let bytes: Vec<u8> = (0..total).map(|index| (index % 251) as u8).collect();
    let range = |from: u64, to: u64| format!("bytes {from}-{to}/{total}");
    let ranges = [
        range(0, FRAGMENT_BYTES - 1),
        range(FRAGMENT_BYTES, 2 * FRAGMENT_BYTES - 1),
        range(2 * FRAGMENT_BYTES, total - 1),
    ];
    (bytes, ranges)
}

#[tokio::test]
async fn a_small_file_is_sent_whole_and_compared() {
    let harness = ready("a.pdf").await;
    let file = local(&harness, b"hello");
    let made = item("F1", "a.pdf", b"hello");
    let range = "bytes 0-4/5";
    harness
        .on_session("PUT", Some(range), 1, json_response(201, made.clone()))
        .await;
    harness.json(GRAPH, &child_target("a.pdf"), made).await;
    let run = harness.run(&args(&file, &["--yes"])).await.expect(0);
    let results = &run.json()["results"];
    assert_eq!(results["check"], "verified");
    assert_eq!(results["applied"], true);
    assert_eq!(
        results["result"]["compared"],
        json!(["size", "quickXorHash"])
    );
    assert_eq!(results["plan"]["content"]["size"], 5);
    assert_eq!(results["plan"]["ifMatch"], Value::Null);
    assert_eq!(harness.session().await, [format!("PUT {range}")]);
    assert_eq!(harness.written(GRAPH).await, 1);
}

#[tokio::test]
async fn a_long_file_goes_in_order() {
    let harness = ready("a.pdf").await;
    let (bytes, parts) = long();
    let file = local(&harness, &bytes);
    let made = item("F1", "a.pdf", &bytes);
    for (range, answer) in [
        (&parts[0], next(FRAGMENT_BYTES)),
        (&parts[1], next(2 * FRAGMENT_BYTES)),
        (&parts[2], json_response(201, made.clone())),
    ] {
        harness.on_session("PUT", Some(range), 1, answer).await;
    }
    harness.json(GRAPH, &child_target("a.pdf"), made).await;
    harness.run(&args(&file, &["--yes"])).await.expect(0);
    let requests = harness.tenant.received_requests().await.unwrap();
    let sent: Vec<u8> = requests
        .iter()
        .flat_map(|request| request.body.clone())
        .collect();
    assert!(sent == bytes, "the bytes arrived in order");
    assert_eq!(FRAGMENT_BYTES % (320 * 1024), 0);
    const { assert!(FRAGMENT_BYTES < 60 * 1024 * 1024) };
}

#[tokio::test]
async fn without_approval_no_session_is_opened() {
    for (more, code) in [(&["--dry-run", "--yes"][..], 0), (&[], 3)] {
        let harness = ready("a.pdf").await;
        let file = local(&harness, b"hello");
        let run = harness.run(&args(&file, more)).await.expect(code);
        assert_eq!(run.json()["results"]["applied"], false);
        assert_eq!(harness.written(GRAPH).await, 0);
        assert!(harness.session().await.is_empty());
    }
    let harness = Harness::signed_in(Access::Read).await;
    let file = local(&harness, b"hello");
    let run = harness.run(&args(&file, &["--yes"])).await.expect(1);
    assert_eq!(run.json()["error"]["code"], "AccessLevelTooLow");
}

#[tokio::test]
async fn the_digest_covers_the_content() {
    let mut digests = Vec::new();
    for bytes in [b"hello", b"hellO"] {
        let harness = ready("a.pdf").await;
        let file = local(&harness, bytes);
        let run = harness.run(&args(&file, &["--dry-run"])).await.expect(0);
        digests.push(run.json()["results"]["plan"]["digest"].clone());
    }
    assert_ne!(digests[0], digests[1]);

    // And the version that it replaces.
    let mut digests = Vec::new();
    for version in ["3", "4"] {
        let harness = taken().await;
        let file = local(&harness, b"hello");
        let mut there = item("F1", "a.pdf", b"old");
        there["eTag"] = format!("\"{{0A}},{version}\"").into();
        harness.json(GRAPH, &child_target("a.pdf"), there).await;
        let run = harness.run(&args(&file, &["--dry-run", "--replace"])).await;
        digests.push(run.expect(0).json()["results"]["plan"]["digest"].clone());
    }
    assert_ne!(digests[0], digests[1]);
}

/// Answers a person's prompt after changing the file.
struct Edits(std::path::PathBuf, Vec<u8>);

#[async_trait::async_trait]
impl Input for Edits {
    async fn read_line(&self) -> std::io::Result<Option<String>> {
        std::fs::write(&self.0, &self.1).unwrap();
        Ok(Some(
            "y
"
            .to_owned(),
        ))
    }
}

#[tokio::test]
async fn a_local_file_that_changes_after_the_approval_is_not_sent() {
    let harness = ready("a.pdf").await;
    let file = local(&harness, b"hello");
    let path = harness.file("a.pdf");
    let run = harness
        .run_with(&args(&file, &[]), |env, _| {
            env.stdin_is_terminal = true;
            env.stderr_is_terminal = true;
            env.input = Arc::new(Edits(path, b"HELLO".to_vec()));
        })
        .await
        .expect(1);
    assert!(
        run.stdout().contains("no longer the one"),
        "{}",
        run.stdout()
    );
    assert_eq!(harness.session().await, ["DELETE"]);
}

/// Not even the first part of a long file goes out once it has changed.
#[tokio::test]
async fn no_byte_that_was_not_approved_is_sent() {
    let harness = ready("a.pdf").await;
    let (mut bytes, _) = long();
    let file = local(&harness, &bytes);
    bytes[0] ^= 1;
    let edits = Edits(harness.file("a.pdf"), bytes);
    harness
        .run_with(&args(&file, &[]), |env, _| {
            env.stdin_is_terminal = true;
            env.stderr_is_terminal = true;
            env.input = Arc::new(edits);
        })
        .await
        .expect(1);
    assert_eq!(harness.session().await, ["DELETE"]);
}

/// Neither a file that grew is sent: every part of the plan still matches.
#[tokio::test]
async fn a_local_file_that_grew_after_the_approval_is_not_sent() {
    let harness = ready("a.pdf").await;
    let file = local(&harness, b"hello");
    let edits = Edits(harness.file("a.pdf"), b"hello, and more".to_vec());
    harness
        .run_with(&args(&file, &[]), |env, _| {
            env.stdin_is_terminal = true;
            env.stderr_is_terminal = true;
            env.input = Arc::new(edits);
        })
        .await
        .expect(1);
    assert_eq!(harness.session().await, ["DELETE"]);
}

/// A local file is refused before anything is asked for.
#[tokio::test]
async fn what_cannot_be_uploaded_is_refused_first() {
    let harness = Harness::signed_in(Access::Write).await;
    let empty = local(&harness, b"");
    let folder = harness.root.path().display().to_string();
    let absent = harness.file("absent").display().to_string();
    let good = harness.file("good");
    std::fs::write(&good, b"x").unwrap();
    let good = good.display().to_string();
    let view =
        |id: &str| format!("https://{TENANT}/sites/finance/Docs/Forms/AllItems.aspx?id={id}");
    for (file, remote) in [
        (&empty, REMOTE),
        (&folder, REMOTE),
        (&absent, REMOTE),
        (&good, "/sites/finance/Docs/"),
        (&good, "/sites/finance/Docs/a.pdf "),
        (
            &good,
            &format!("https://{TENANT}/sites/finance/Docs/Reports/?web=1"),
        ),
        (&good, &view("/sites/finance/Docs/Reports/")),
        (&good, &view("%2Fsites%2Ffinance%2FDocs%2FReports%2F")),
    ] {
        harness
            .run(&["file", "upload", file, remote, "--yes"])
            .await
            .expect(1);
    }
    assert!(harness.asked(GRAPH).await.is_empty());
}

/// A harness where `a.pdf` exists as `F1`.
async fn taken() -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    harness
        .json(GRAPH, &holder_target(), new_folder("ROOT", "Docs"))
        .await;
    harness
        .on_session("DELETE", None, 9, ResponseTemplate::new(204))
        .await;
    harness
}

#[tokio::test]
async fn an_existing_file_needs_replace_and_the_version_in_the_plan() {
    let old = || json_response(200, item("F1", "a.pdf", b"old"));
    // Without --replace nothing is sent. A folder is never replaced.
    for (there, more) in [
        (item("F1", "a.pdf", b"old"), &["--yes"][..]),
        (new_folder("F1", "a.pdf"), &["--yes", "--replace"]),
    ] {
        let harness = taken().await;
        let file = local(&harness, b"hello");
        harness.json(GRAPH, &child_target("a.pdf"), there).await;
        let run = harness.run(&args(&file, more)).await.expect(1);
        assert_eq!(run.json()["error"]["code"], "AlreadyExists");
        assert_eq!(harness.written(GRAPH).await, 0);
    }

    let harness = taken().await;
    let file = local(&harness, b"hello");
    let made = item("F1", "a.pdf", b"hello");
    // Seen for the plan, and again before the last part.
    harness.first(GRAPH, &child_target("a.pdf"), 2, old()).await;
    harness
        .json(GRAPH, &child_target("a.pdf"), made.clone())
        .await;
    harness
        .on_write(GRAPH, VERSION, &body("replace"), opened())
        .await;
    harness
        .on_session("PUT", None, 1, json_response(200, made))
        .await;
    let run = harness
        .run(&args(&file, &["--yes", "--replace"]))
        .await
        .expect(0);
    assert_eq!(run.json()["results"]["plan"]["ifMatch"], E_TAG);
    let requests = harness.graph.received_requests().await.unwrap();
    let post = requests
        .iter()
        .find(|request| request.method == "POST")
        .unwrap();
    assert_eq!(post.headers["if-match"], E_TAG);

    // Somebody saved it meanwhile: seen when the session is opened, or before
    // the last part.
    let mut newer = item("F1", "a.pdf", b"theirs");
    newer["eTag"] = "\"{00000000-0000-4000-8000-000000000081},4\"".into();
    for (session, later, cancelled) in [
        (graph_error(412, "preconditionFailed"), old(), false),
        (opened(), json_response(200, newer), true),
        (opened(), graph_error(404, "itemNotFound"), true),
    ] {
        let harness = taken().await;
        let file = local(&harness, b"hello");
        harness.first(GRAPH, &child_target("a.pdf"), 1, old()).await;
        harness.on(GRAPH, &child_target("a.pdf"), later).await;
        harness
            .on_write(GRAPH, VERSION, &body("replace"), session)
            .await;
        let run = harness
            .run(&args(&file, &["--yes", "--replace"]))
            .await
            .expect(1);
        assert!(
            run.stdout().contains("nothing was changed"),
            "{}",
            run.stdout()
        );
        let expected: &[&str] = if cancelled { &["DELETE"] } else { &[] };
        assert_eq!(harness.session().await, expected);
    }
}

/// Whatever fails before the last part arrives leaves nothing: exit 1, and
/// the session is cancelled.
#[tokio::test]
async fn r22_a_failed_upload_changes_nothing() {
    let (bytes, parts) = long();
    let again = || graph_error(503, "serviceNotAvailable");
    // Which part fails, with what, and how often it is sent.
    for (failing, answer, sent) in [
        (0, graph_error(403, "accessDenied"), 1),
        (1, again(), 3),
        (1, graph_error(404, "itemNotFound"), 1),
        (1, next(5), 1),
        (2, graph_error(409, "nameAlreadyExists"), 1),
        (2, next(5), 1),
    ] {
        let harness = ready("a.pdf").await;
        let file = local(&harness, &bytes);
        for (index, range) in parts.iter().enumerate() {
            let (answer, times) = if index == failing {
                (answer.clone(), 9)
            } else {
                (next((index as u64 + 1) * FRAGMENT_BYTES), 1)
            };
            harness.on_session("PUT", Some(range), times, answer).await;
        }
        let from = failing as u64 * FRAGMENT_BYTES;
        harness
            .on(TENANT, SESSION, json_response(200, ranges(from)))
            .await;
        let run = harness.run(&args(&file, &["--yes"])).await.expect(1);
        assert!(
            run.stdout().contains("nothing was changed"),
            "{}",
            run.stdout()
        );
        assert!(run.stderr().contains("was cancelled"), "{}", run.stderr());
        let session = harness.session().await;
        assert_eq!(session.last().unwrap(), "DELETE");
        let wanted = format!("PUT {}", parts[failing]);
        let count = session.iter().filter(|request| **request == wanted).count();
        assert_eq!(count, sent, "{session:?}");
        // Only the session was opened, once.
        assert_eq!(harness.written(GRAPH).await, 1);
    }
}

#[tokio::test]
async fn a_dropped_part_is_sent_again_only_if_it_is_still_expected() {
    let (bytes, parts) = long();
    let made = item("F1", "a.pdf", &bytes);
    let gone = || graph_error(404, "itemNotFound");
    let at = |from| json_response(200, ranges(from));
    let wait = graph_error(429, "activityLimitReached").insert_header("Retry-After", "7");
    // The part that gets no clear answer, what the session says then, how
    // often the part is sent, the exit code and the check.
    for (failing, first, status, sent, code, check) in [
        (1, wait, at(FRAGMENT_BYTES), 2, 0, "verified"),
        (
            1,
            graph_error(500, "generalException"),
            at(2 * FRAGMENT_BYTES),
            1,
            0,
            "verified",
        ),
        (
            2,
            graph_error(502, "badGateway"),
            at(2 * FRAGMENT_BYTES),
            2,
            0,
            "verified",
        ),
        // The session is gone, perhaps because it is complete.
        (
            2,
            graph_error(504, "gatewayTimeout"),
            gone(),
            1,
            4,
            "unverified",
        ),
        (2, ResponseTemplate::new(201), gone(), 1, 4, "unverified"),
    ] {
        let harness = ready("a.pdf").await;
        let file = local(&harness, &bytes);
        for (index, range) in parts.iter().enumerate() {
            if index == failing {
                harness
                    .on_session("PUT", Some(range), 1, first.clone())
                    .await;
            }
            let answer = if index == 2 {
                json_response(201, made.clone())
            } else {
                next((index as u64 + 1) * FRAGMENT_BYTES)
            };
            harness.on_session("PUT", Some(range), 1, answer).await;
        }
        harness.on(TENANT, SESSION, status).await;
        harness
            .json(GRAPH, &child_target("a.pdf"), made.clone())
            .await;
        let run = harness.run(&args(&file, &["--yes"])).await.expect(code);
        assert_eq!(run.json()["results"]["check"], check);
        let session = harness.session().await;
        let wanted = format!("PUT {}", parts[failing]);
        let count = session.iter().filter(|request| **request == wanted).count();
        assert_eq!(count, sent, "{session:?}");
        assert!(!session.contains(&"DELETE".to_owned()), "{session:?}");
    }
}

const THRESHOLD: &str = "-2147024860, Microsoft.SharePoint.SPQueryThrottledException";

/// What will only fail again is not sent again, and a wait that SharePoint
/// asks for is made, also when it is the question that is refused.
#[tokio::test]
async fn permanent_errors_and_waits_are_respected() {
    let again = || graph_error(503, "serviceNotAvailable");
    let wait = || graph_error(429, "activityLimitReached").insert_header("Retry-After", "31");
    let long_wait = || graph_error(429, "activityLimitReached").insert_header("Retry-After", "300");
    let (bytes, parts) = long();
    let asked = Duration::from_secs(31);
    // The answer to the first part, and to the question what is expected; how
    // often the part is sent, how often it is asked, and whether it waits.
    for (first, status, sent, questions, waits) in [
        (
            sharepoint_error(500, THRESHOLD),
            json_response(200, ranges(0)),
            1,
            0,
            false,
        ),
        (again(), sharepoint_error(500, THRESHOLD), 1, 1, false),
        (again(), graph_error(403, "accessDenied"), 1, 1, false),
        (long_wait(), json_response(200, ranges(0)), 1, 0, false),
        (again(), long_wait(), 1, 1, false),
        (again(), wait(), 3, 2, true),
    ] {
        let harness = ready("a.pdf").await;
        let file = local(&harness, &bytes);
        harness.on_session("PUT", Some(&parts[0]), 9, first).await;
        harness.on(TENANT, SESSION, status).await;
        harness.run(&args(&file, &["--yes"])).await.expect(1);
        let session = harness.session().await;
        let count = |verb: &str| session.iter().filter(|one| one.starts_with(verb)).count();
        assert_eq!(
            (count("PUT"), count("GET")),
            (sent, questions),
            "{session:?}"
        );
        assert_eq!(harness.clock.sleeps().contains(&asked), waits);
    }
    // After the last attempt at the end, before the read that looks.
    let harness = ready("a.pdf").await;
    let file = local(&harness, b"hello");
    harness.on_session("PUT", None, 9, wait()).await;
    harness.json(TENANT, SESSION, ranges(0)).await;
    let there = item("F1", "a.pdf", b"hello");
    harness.json(GRAPH, &child_target("a.pdf"), there).await;
    harness.run(&args(&file, &["--yes"])).await.expect(4);
    let sleeps = harness.clock.sleeps();
    assert_eq!(sleeps.iter().filter(|one| **one == asked).count(), 3);
    // A wait that is too long ends the attempts, whoever asks for it. The read
    // that looks still waits as long as this tool does.
    for (second, status) in [
        (again(), long_wait()),
        (long_wait(), json_response(200, ranges(0))),
    ] {
        let harness = ready("a.pdf").await;
        let file = local(&harness, b"hello");
        harness.on_session("PUT", None, 1, again()).await;
        harness.on_session("PUT", None, 9, second).await;
        harness.on(TENANT, SESSION, status).await;
        let there = item("F1", "a.pdf", b"hello");
        harness.json(GRAPH, &child_target("a.pdf"), there).await;
        let run = harness.run(&args(&file, &["--yes"])).await.expect(4);
        assert!(
            run.stdout().contains("asked for a wait of"),
            "{}",
            run.stdout()
        );
        let longest = Duration::from_secs(60);
        assert_eq!(harness.clock.sleeps().last(), Some(&longest));
    }
}

#[tokio::test]
async fn r17_an_upload_arrives_whole_at_every_boundary() {
    let part = FRAGMENT_BYTES;
    for total in [1, part - 1, part, part + 1, 2 * part, 2 * part + 1] {
        let bytes: Vec<u8> = (0..total).map(|at| (at * 31 % 251) as u8).collect();
        let harness = ready("a.pdf").await;
        let file = local(&harness, &bytes);
        let made = item("F1", "a.pdf", &bytes);
        let mut wanted = Vec::new();
        let mut from = 0;
        while from < total {
            let end = total.min(from + part);
            let range = format!("bytes {from}-{}/{total}", end - 1);
            let answer = if end == total {
                json_response(201, made.clone())
            } else {
                next(end)
            };
            harness.on_session("PUT", Some(&range), 1, answer).await;
            wanted.push(format!("PUT {range}"));
            from = end;
        }
        harness.json(GRAPH, &child_target("a.pdf"), made).await;
        harness.run(&args(&file, &["--yes"])).await.expect(0);
        assert_eq!(harness.session().await, wanted);
        let requests = harness.tenant.received_requests().await.unwrap();
        let sent: Vec<u8> = requests.iter().flat_map(|one| one.body.clone()).collect();
        assert!(sent == bytes, "{total}");
    }
}

/// A clock whose first wait is where the person presses Ctrl-C.
struct StopsAtTheFirstWait(Arc<ManualInterrupt>, ManualClock);

#[async_trait::async_trait]
impl Clock for StopsAtTheFirstWait {
    fn now(&self) -> jiff::Timestamp {
        self.1.now()
    }
    fn elapsed(&self) -> Duration {
        self.1.elapsed()
    }
    async fn sleep(&self, _: Duration) {
        self.0.fire();
        std::future::pending().await
    }
}

/// Runs an upload with no server behind the upload address, so that no part
/// ever arrives.
async fn unreachable(harness: &Harness, argv: &[&str], stop: bool) -> Run {
    let (mut env, captured) = harness.env();
    env.host_map.as_mut().unwrap().remove(TENANT);
    if stop {
        let interrupt = Arc::new(ManualInterrupt::default());
        env.interrupt = interrupt.clone();
        env.clock = Arc::new(StopsAtTheFirstWait(
            interrupt,
            ManualClock::new(test_epoch()),
        ));
    }
    let argv = [&["spo"][..], argv].concat();
    let outcome = ms_spo_cli::cli::execute_with(env, argv).await;
    Run { outcome, captured }
}

#[tokio::test]
async fn an_end_that_never_arrived_leaves_no_doubt() {
    let harness = ready("a.pdf").await;
    let file = local(&harness, b"hello");
    let argv = args(&file, &["--yes"]);
    let run = unreachable(&harness, &argv, true).await.expect(130);
    assert_eq!(run.json()["error"]["code"], "Interrupted");
    assert!(run.stderr().contains("note: nothing was changed\n"));

    // Somebody saves the file before the second attempt.
    let harness = taken().await;
    let file = local(&harness, b"hello");
    let old = json_response(200, item("F1", "a.pdf", b"old"));
    let mut newer = item("F1", "a.pdf", b"theirs");
    newer["eTag"] = "\"{0A},4\"".into();
    harness.first(GRAPH, &child_target("a.pdf"), 2, old).await;
    harness.json(GRAPH, &child_target("a.pdf"), newer).await;
    harness
        .on_write(GRAPH, VERSION, &body("replace"), opened())
        .await;
    let argv = args(&file, &["--yes", "--replace"]);
    let run = unreachable(&harness, &argv, false).await.expect(1);
    assert!(run.stdout().contains("has changed since the plan"));
    assert!(run.stdout().contains("nothing was changed"));
}

/// Somebody saves the file while the last part waits to be sent again.
#[tokio::test]
async fn the_version_is_checked_before_every_attempt_at_the_end() {
    let harness = taken().await;
    let file = local(&harness, b"hello");
    let old = json_response(200, item("F1", "a.pdf", b"old"));
    let mut newer = item("F1", "a.pdf", b"theirs");
    newer["eTag"] = "\"{0A},4\"".into();
    harness.first(GRAPH, &child_target("a.pdf"), 2, old).await;
    harness.json(GRAPH, &child_target("a.pdf"), newer).await;
    harness
        .on_write(GRAPH, VERSION, &body("replace"), opened())
        .await;
    let unclear = graph_error(503, "serviceNotAvailable");
    harness.on_session("PUT", None, 9, unclear).await;
    harness.json(TENANT, SESSION, ranges(0)).await;
    harness
        .run(&args(&file, &["--yes", "--replace"]))
        .await
        .expect(4);
    assert_eq!(harness.session().await, ["PUT bytes 0-4/5", "GET"]);
}

/// A replacement is `verified` only if something shows that it happened.
#[tokio::test]
async fn an_old_version_is_not_taken_for_the_new_one() {
    let bare = |e_tag: &str| {
        let mut item = item("F1", "a.pdf", b"hello");
        item["file"] = json!({});
        item["eTag"] = e_tag.into();
        item
    };
    let whole = item("F1", "a.pdf", b"hello");
    let mut untold = bare("");
    untold["eTag"] = Value::Null;
    let new = || bare("\"{0A},4\"");
    // What the last part is answered, and what is there then.
    for (made, there, code) in [
        (bare(E_TAG), bare(E_TAG), 4),
        (untold, new(), 4),
        (new(), new(), 0),
        (whole.clone(), whole, 0),
    ] {
        let harness = taken().await;
        let file = local(&harness, b"hello");
        let old = json_response(200, item("F1", "a.pdf", b"olden"));
        harness.first(GRAPH, &child_target("a.pdf"), 2, old).await;
        harness.json(GRAPH, &child_target("a.pdf"), there).await;
        harness
            .on_write(GRAPH, VERSION, &body("replace"), opened())
            .await;
        harness
            .on_session("PUT", None, 1, json_response(200, made))
            .await;
        let run = harness.run(&args(&file, &["--yes", "--replace"])).await;
        let run = run.expect(code);
        let check = if code == 0 { "verified" } else { "unverified" };
        assert_eq!(run.json()["results"]["check"], check);
    }
}

/// Neither a name in other letters nor a tag for any version is replaced.
#[tokio::test]
async fn only_the_named_file_and_one_version_are_replaced() {
    let mut any = item("F1", "a.pdf", b"old");
    any["eTag"] = "*".into();
    for (there, said) in [
        (item("F1", "A.pdf", b"old"), "in another way"),
        (any, "does not name one version"),
    ] {
        let harness = taken().await;
        let file = local(&harness, b"hello");
        harness.json(GRAPH, &child_target("a.pdf"), there).await;
        let run = harness.run(&args(&file, &["--yes", "--replace"])).await;
        let run = run.expect(1);
        assert!(run.stdout().contains(said), "{}", run.stdout());
        assert_eq!(harness.written(GRAPH).await, 0);
    }
}

/// Only 200 and 201 say that it is done, and only a 4xx that it is not.
#[tokio::test]
async fn an_odd_answer_to_the_last_part_is_not_a_no() {
    for answer in [
        ResponseTemplate::new(204),
        ResponseTemplate::new(302),
        graph_error(500, "generalException"),
        sharepoint_error(500, THRESHOLD),
        json_response(202, json!({"nextExpectedRanges": ["5-invalid"]})),
        json_response(202, json!({"nextExpectedRanges": ["5-"]})),
    ] {
        let harness = ready("a.pdf").await;
        let file = local(&harness, b"hello");
        harness.on_session("PUT", None, 9, answer).await;
        harness
            .on(TENANT, SESSION, graph_error(404, "itemNotFound"))
            .await;
        let there = item("F1", "a.pdf", b"hello");
        harness.json(GRAPH, &child_target("a.pdf"), there).await;
        let run = harness.run(&args(&file, &["--yes"])).await.expect(4);
        assert_eq!(run.json()["results"]["check"], "unverified");
        let session = harness.session().await;
        let puts = session
            .iter()
            .filter(|request| request.starts_with("PUT"))
            .count();
        assert_eq!(puts, 1, "{session:?}");
        assert!(!session.contains(&"DELETE".to_owned()));
    }
}

/// A refusal is one even if the rest of its answer cannot be read.
#[tokio::test]
async fn a_refusal_with_an_unreadable_body_is_still_a_no() {
    let harness = ready("a.pdf").await;
    let file = local(&harness, b"hello");
    let answer = ResponseTemplate::new(403).set_body_string("x".repeat(9 * 1024 * 1024));
    harness.on_session("PUT", None, 9, answer).await;
    let run = harness.run(&args(&file, &["--yes"])).await.expect(1);
    assert!(run.stdout().contains("nothing was changed"));
    assert_eq!(harness.session().await, ["PUT bytes 0-4/5", "DELETE"]);
}

/// A 201 to a part that is not the last made something, whatever its body is.
#[tokio::test]
async fn an_early_success_is_never_a_no() {
    let (bytes, _) = long();
    for answer in [
        json_response(201, item("F1", "a.pdf", b"")),
        ResponseTemplate::new(201).set_body_string("{\"id\": "),
        ResponseTemplate::new(200).set_body_string("x".repeat(9 * 1024 * 1024)),
    ] {
        let harness = ready("a.pdf").await;
        let file = local(&harness, &bytes);
        harness.on_session("PUT", None, 9, answer).await;
        let run = harness.run(&args(&file, &["--yes"])).await.expect(4);
        let said = format!("{}{}", run.stdout(), run.stderr());
        assert!(!said.contains("nothing was changed"), "{said}");
        assert_eq!(harness.session().await.len(), 1);
    }
}

fn no_trace_of(folder: &str, secret: &str) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!text.contains(secret), "{text}");
    }
}

/// A damaged answer may hold an address that nothing recognised.
#[tokio::test]
async fn a_damaged_answer_with_an_upload_address_is_not_shown() {
    let secret = format!("{{\"uploadUrl\": \"https://{TENANT}/u/canary-tempauth-0005");
    let damaged =
        |status| ResponseTemplate::new(status).set_body_raw(secret.clone(), "application/json");
    let trace = |harness: &Harness| harness.file("trace").display().to_string();
    let harness = Harness::signed_in(Access::Write).await;
    let file = local(&harness, b"hello");
    mount_free_name(&harness, "a.pdf").await;
    harness
        .on_write(GRAPH, NEW, &body("fail"), damaged(200))
        .await;
    let trace_to = trace(&harness);
    let more = ["--yes", "--verbose", "--trace", &trace_to];
    let run = harness.run(&args(&file, &more)).await.expect(1);
    harness.assert_absent(&run, &["canary-tempauth-0005"]);
    no_trace_of(&trace_to, "canary-tempauth-0005");

    // Good JSON, but not an object with the key that is looked for.
    let harness = Harness::signed_in(Access::Write).await;
    let file = local(&harness, b"hello");
    mount_free_name(&harness, "a.pdf").await;
    let bare = json!(format!("https://{TENANT}/u/canary-tempauth-0006"));
    harness
        .on_write(GRAPH, NEW, &body("fail"), json_response(200, bare))
        .await;
    let trace_to = trace(&harness);
    let more = ["--yes", "--verbose", "--trace", &trace_to];
    let run = harness.run(&args(&file, &more)).await.expect(1);
    harness.assert_absent(&run, &["canary-tempauth-0006"]);
    no_trace_of(&trace_to, "canary-tempauth-0006");

    let harness = ready("a.pdf").await;
    let file = local(&harness, b"hello");
    harness.on_session("PUT", None, 9, damaged(201)).await;
    harness.on(TENANT, SESSION, damaged(200)).await;
    let there = item("F1", "a.pdf", b"hello");
    harness.json(GRAPH, &child_target("a.pdf"), there).await;
    let trace_to = trace(&harness);
    let more = ["--yes", "--verbose", "--trace", &trace_to];
    let run = harness.run(&args(&file, &more)).await.expect(4);
    harness.assert_absent(&run, &["canary-tempauth-0005"]);
}

/// The answer that made the file, and the read after it, must not disagree
/// with what was sent. An empty Office file was lost, not rewritten.
#[tokio::test]
async fn what_the_last_answer_says_counts_too() {
    let unhashed = |name: &str, bytes: &[u8]| {
        let mut item = item("F1", name, bytes);
        item["file"] = json!({});
        item
    };
    for (name, made, there, code, check) in [
        (
            "a.pdf",
            item("F1", "a.pdf", b"HELLO"),
            unhashed("a.pdf", b"hello"),
            4,
            "different",
        ),
        (
            "a.pdf",
            unhashed("a.pdf", b"hell"),
            unhashed("a.pdf", b"hello"),
            4,
            "different",
        ),
        (
            "a.pdf",
            item("F1", "a.pdf", b"HELLO"),
            item("F1", "a.pdf", b"hello"),
            0,
            "verified",
        ),
        (
            "a.docx",
            item("F1", "a.docx", b"hello"),
            item("F1", "a.docx", b""),
            4,
            "different",
        ),
        (
            "a.docx",
            item("F1", "a.docx", b"longer"),
            item("F1", "a.docx", b"longer"),
            0,
            "rewritten-by-service",
        ),
    ] {
        let harness = ready(name).await;
        let file = local(&harness, b"hello");
        harness
            .on_session("PUT", None, 1, json_response(201, made))
            .await;
        harness.json(GRAPH, &child_target(name), there).await;
        let remote = format!("/sites/finance/Docs/{name}");
        let run = harness
            .run(&["file", "upload", &file, &remote, "--yes", "--json"])
            .await
            .expect(code);
        assert_eq!(run.json()["results"]["check"], check);
    }
}

/// Once an attempt at the end had no clear answer, a later refusal does not
/// say that nothing was made.
#[tokio::test]
async fn a_refusal_after_an_unclear_end_is_not_a_clear_no() {
    let harness = ready("a.pdf").await;
    let file = local(&harness, b"hello");
    for answer in [
        graph_error(503, "serviceNotAvailable"),
        graph_error(409, "nameAlreadyExists"),
    ] {
        harness.on_session("PUT", None, 1, answer).await;
    }
    harness.json(TENANT, SESSION, ranges(0)).await;
    harness
        .json(GRAPH, &child_target("a.pdf"), item("F1", "a.pdf", b"hello"))
        .await;
    let run = harness.run(&args(&file, &["--yes"])).await.expect(4);
    assert_eq!(run.json()["results"]["applied"], Value::Null);
    let sent = harness.session().await;
    assert_eq!(sent, ["PUT bytes 0-4/5", "GET", "PUT bytes 0-4/5"]);
    let said = format!("{}{}", run.stdout(), run.stderr());
    assert!(!said.contains("nothing was changed"), "{said}");
}

#[tokio::test]
async fn an_interrupt_cancels_the_session_until_the_end_is_sent() {
    let (bytes, parts) = long();
    for (stop_at, code) in [(1, "Interrupted"), (3, "InterruptedWrite")] {
        let harness = ready("a.pdf").await;
        let file = local(&harness, &bytes);
        for (index, range) in parts.iter().enumerate() {
            let mut answer = next((index as u64 + 1) * FRAGMENT_BYTES);
            if index + 1 == stop_at {
                answer = answer.set_delay(Duration::from_secs(30));
            }
            harness.on_session("PUT", Some(range), 1, answer).await;
        }
        let interrupt = Arc::new(ManualInterrupt::default());
        let trigger = interrupt.clone();
        let press = async {
            while harness.session().await.len() < stop_at {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            trigger.fire();
        };
        let more = args(&file, &["--yes"]);
        let run = harness.run_with(&more, |env, _| env.interrupt = interrupt);
        let (run, ()) = tokio::join!(run, press);
        let run = run.expect(130);
        assert_eq!(run.json()["error"]["code"], code);
        let cancelled = harness.session().await.contains(&"DELETE".to_owned());
        assert_eq!(cancelled, code == "Interrupted");
        let unchanged = run.stderr().contains("nothing was changed");
        assert_eq!(unchanged, cancelled, "{}", run.stderr());
    }
}

#[tokio::test]
async fn an_interrupt_while_the_session_is_opened_says_that_nothing_changed() {
    let harness = Harness::signed_in(Access::Write).await;
    let file = local(&harness, b"hello");
    mount_free_name(&harness, "a.pdf").await;
    let slow = opened().set_delay(Duration::from_secs(30));
    harness.on_write(GRAPH, NEW, &body("fail"), slow).await;
    let interrupt = Arc::new(ManualInterrupt::default());
    let trigger = interrupt.clone();
    let press = async {
        while harness.written(GRAPH).await == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        trigger.fire();
    };
    let more = args(&file, &["--yes"]);
    let run = harness.run_with(&more, |env, _| env.interrupt = interrupt);
    let (run, ()) = tokio::join!(run, press);
    let run = run.expect(130);
    assert!(run.stderr().contains("note: nothing was changed\n"));
    assert!(run.stderr().contains("when it expires"));
}

#[tokio::test]
async fn bytes_go_only_to_the_tenants_own_hosts() {
    let harness = Harness::signed_in(Access::Write).await;
    let file = local(&harness, b"hello");
    mount_free_name(&harness, "a.pdf").await;
    let away = json!({"uploadUrl": format!("https://{FOREIGN}/up?tempauth=canary-tempauth-0009")});
    harness
        .on_write(GRAPH, NEW, &body("fail"), json_response(200, away))
        .await;
    let run = harness.run(&args(&file, &["--yes"])).await.expect(1);
    assert_eq!(run.json()["error"]["code"], "ForeignOrigin");
}

#[tokio::test]
async fn the_read_back_tells_a_rewrite_from_a_difference() {
    let other = |name: &str| item("F1", name, b"hello, and more");
    // Someone, or SharePoint, made a later version.
    let later = |name: &str, bytes: &[u8]| {
        let mut later = item("F1", name, bytes);
        later["eTag"] = "\"{0A},9\"".into();
        later
    };
    let mut unhashed = later("a.pdf", b"hellO");
    unhashed["file"] = json!({});
    let mut unversioned = other("a.docx");
    unversioned["eTag"] = Value::Null;
    let mut unsized_later = later("a.pdf", b"hello");
    unsized_later["size"] = Value::Null;
    let mut bare = item("F1", "a.pdf", b"");
    bare["size"] = Value::Null;
    bare["file"] = json!({});
    for (name, there, code, check) in [
        ("a.pdf", other("a.pdf"), 4, "different"),
        ("a.DOCX", other("a.DOCX"), 0, "rewritten-by-service"),
        ("a.pdf", item("F2", "a.pdf", b"hello"), 4, "different"),
        ("a.pdf", item("F1", "a 1.pdf", b"hello"), 4, "different"),
        ("a.pdf", new_folder("F1", "a.pdf"), 4, "different"),
        ("a.pdf", bare, 4, "unverified"),
        ("a.pdf", later("a.pdf", b"hello"), 0, "verified"),
        ("a.pdf", unhashed, 4, "unverified"),
        ("a.pdf", unsized_later, 4, "unverified"),
        ("a.docx", unversioned, 4, "unverified"),
        ("a.docx", later("a.docx", b"theirs"), 4, "unverified"),
    ] {
        let harness = ready(name).await;
        let file = local(&harness, b"hello");
        let made = json_response(201, item("F1", name, b"hello"));
        harness.on_session("PUT", None, 1, made).await;
        harness.json(GRAPH, &child_target(name), there).await;
        let remote = format!("/sites/finance/Docs/{name}");
        let run = harness
            .run(&["file", "upload", &file, &remote, "--yes", "--json"])
            .await
            .expect(code);
        assert_eq!(run.json()["results"]["check"], check);
        assert_eq!(
            run.json()["outcome"]["note"].is_string(),
            check.starts_with("rew")
        );
    }
}

/// A key can be written with escapes, and the secret can be in the path.
#[tokio::test]
async fn an_oddly_written_upload_address_is_a_secret_too() {
    for query in ["", "?guid=1", "?tempauth=canary-tempauth-0004&x"] {
        let address = format!("https://{TENANT}/u/canary-tempauth-0003/s{query}");
        let odd = format!(r#"{{"upload\u0055rl": "{address}"}}"#);
        let harness = Harness::signed_in(Access::Write).await;
        let file = local(&harness, b"hello");
        mount_free_name(&harness, "a.pdf").await;
        let answer = ResponseTemplate::new(200).set_body_raw(odd, "application/json");
        harness.on_write(GRAPH, NEW, &body("fail"), answer).await;
        let trace = harness.file("trace").display().to_string();
        let argv = args(&file, &["--yes", "--verbose", "--trace", &trace]);
        let run = unreachable(&harness, &argv, false).await.expect(1);
        harness.assert_absent(&run, CANARIES);
        for entry in std::fs::read_dir(Path::new(&trace)).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            assert!(!text.contains("canary-tempauth"), "{text}");
        }
    }
}

/// The address of a session is a secret, in a trace too.
#[tokio::test]
async fn the_upload_address_is_not_shown() {
    let harness = ready("a.pdf").await;
    let file = local(&harness, b"hello");
    let made = item("F1", "a.pdf", b"hello");
    harness
        .on_session("PUT", None, 1, json_response(201, made.clone()))
        .await;
    harness.json(GRAPH, &child_target("a.pdf"), made).await;
    let trace = harness.file("trace").display().to_string();
    let more = ["--yes", "--verbose", "--trace", &trace];
    // Every run is checked for the canary, in its files too.
    let run = harness.run(&args(&file, &more)).await.expect(0);
    assert!(run.stderr().contains("[upload address] bytes 0-4/5"));
    let traced = std::fs::read_dir(Path::new(&trace)).unwrap();
    let shown: String = traced
        .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(shown.contains("upload-session"));
}
