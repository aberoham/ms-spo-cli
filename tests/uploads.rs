//! `file upload`: what is sent, in which order, and what is left behind when
//! any step of it fails (R-22).

mod support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ms_spo_cli::env::{test_epoch, Clock, Input, ManualClock, ManualInterrupt};
use ms_spo_cli::token::Access;
use ms_spo_cli::transfer::upload::FRAGMENT_BYTES;
use serde_json::{json, Value};
use support::*;
use wiremock::matchers::{header, method};
use wiremock::{Mock, Request, ResponseTemplate};

const REMOTE: &str = "/sites/finance/Docs/a.pdf";
const NEW: &str = "/v1.0/drives/D1/items/ROOT:/a.pdf:/createUploadSession";
const VERSION: &str = "/v1.0/drives/D1/items/F1/createUploadSession";
const E_TAG: &str = "\"{00000000-0000-4000-8000-000000000081},3\"";

/// The quickXorHash that SharePoint would give, worked out here and not by
/// the code under test: bytes 160 apart meet the same bits, so they are folded
/// first, and each fold is then laid down bit by bit, 11 bits further on each
/// time. `the_hash_of_these_tests_is_the_one_sharepoint_gave` ties it to
/// answers of the service.
fn hash(bytes: &[u8]) -> String {
    use base64::Engine;
    let mut folds = [0_u8; 160];
    for (at, byte) in bytes.iter().enumerate() {
        folds[at % 160] ^= byte;
    }
    let mut bits = [false; 160];
    for (at, fold) in folds.iter().enumerate() {
        for bit in 0..8 {
            bits[(11 * at + bit) % 160] ^= fold >> bit & 1 == 1;
        }
    }
    let mut block = [0_u8; 20];
    for (at, bit) in bits.iter().enumerate() {
        block[at / 8] |= u8::from(*bit) << (at % 8);
    }
    for (at, byte) in (bytes.len() as u64).to_le_bytes().iter().enumerate() {
        block[12 + at] ^= byte;
    }
    base64::engine::general_purpose::STANDARD.encode(block)
}

/// Observed: what SharePoint answered for files with these texts, as
/// `tests/recordings/files.json` holds it.
#[test]
fn the_hash_of_these_tests_is_the_one_sharepoint_gave() {
    for (text, observed) in [
        ("odd name\n", "byADGUDghjC0oQwKCQAAAAAAAAA="),
        ("first text\n", "ZkiDHOZABxDQoQx4q4MCAAAAAAA="),
        ("second text\n", "cyjDGN7gBjKAgA5lzAMdFAAAAAA="),
    ] {
        assert_eq!(hash(text.as_bytes()), observed, "{text:?}");
    }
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
    static BYTES: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let total = 2 * FRAGMENT_BYTES + 7;
    let bytes = BYTES
        .get_or_init(|| (0..total).map(|index| (index % 251) as u8).collect())
        .clone();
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
        let run = harness.run(&args(&file, &["--yes"])).await.expect(0);
        assert_eq!(harness.session().await, wanted);
        let requests = harness.tenant.received_requests().await.unwrap();
        let sent: Vec<u8> = requests.iter().flat_map(|one| one.body.clone()).collect();
        assert!(sent == bytes, "{total}");
        // Each part says which bytes it holds, and holds exactly those.
        let parts = sent_parts(&harness).await;
        assert_eq!(parts.len() as u64, total.div_ceil(part), "{total}");
        for (index, (from, to, of, body)) in parts.iter().enumerate() {
            let starts = index as u64 * part;
            assert_eq!(
                (*from, *to, *of),
                (starts, total.min(starts + part) - 1, total),
                "{total}"
            );
            let (from, to) = (*from as usize, *to as usize);
            assert!(*body == bytes[from..=to], "{total}: part {index}");
        }
        // The plan and the report name the size and the hash of the file, and
        // the hash is not taken from the tool here.
        let results = &run.json()["results"];
        assert_eq!(results["check"], "verified", "{total}");
        assert_eq!(results["plan"]["content"]["size"], total);
        assert_eq!(results["plan"]["content"]["quickXorHash"], hash(&bytes));
        assert_eq!(results["result"]["size"], total);
    }
}

/// The size 0 of R-17: `spo` does not upload an empty file, and says so
/// before it asks SharePoint for anything.
#[tokio::test]
async fn r17_an_empty_file_is_refused_and_nothing_is_asked() {
    for more in [&["--yes"][..], &["--yes", "--replace"], &["--dry-run"], &[]] {
        let harness = Harness::signed_in(Access::Write).await;
        let file = local(&harness, b"");
        let run = harness.run(&args(&file, more)).await.expect(1);
        let said = run.json()["error"]["message"].as_str().unwrap().to_owned();
        assert!(
            said.contains("is empty, and spo does not upload empty files"),
            "{said}"
        );
        for server in harness.servers() {
            assert!(server.received_requests().await.unwrap().is_empty());
        }
    }
}

/// The parts that were sent to the session, in order: the first and the last
/// byte that each names, the size of the whole that it names, and its body.
async fn sent_parts(harness: &Harness) -> Vec<(u64, u64, u64, Vec<u8>)> {
    let requests = harness.tenant.received_requests().await.unwrap();
    let puts = requests.iter().filter(|request| request.method == "PUT");
    puts.map(|request| {
        assert_eq!(sent(request), SESSION);
        let range = request.headers["content-range"].to_str().unwrap();
        let (span, of) = range
            .strip_prefix("bytes ")
            .and_then(|range| range.split_once('/'))
            .unwrap_or_else(|| panic!("{range}"));
        let (from, to) = span.split_once('-').unwrap_or_else(|| panic!("{range}"));
        let number = |text: &str| text.parse::<u64>().unwrap_or_else(|_| panic!("{range}"));
        let length = request.headers["content-length"].to_str().unwrap();
        assert_eq!(number(length), request.body.len() as u64, "{range}");
        assert_eq!(number(to) + 1 - number(from), request.body.len() as u64);
        (number(from), number(to), number(of), request.body.clone())
    })
    .collect()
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
    let change = |env: &mut ms_spo_cli::env::Env, _: &ms_spo_cli::env::Captured| {
        env.host_map.as_mut().unwrap().remove(TENANT);
        if stop {
            let interrupt = Arc::new(ManualInterrupt::default());
            env.interrupt = interrupt.clone();
            env.clock = Arc::new(StopsAtTheFirstWait(
                interrupt,
                ManualClock::new(test_epoch()),
            ));
        }
    };
    harness.run_with(argv, change).await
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

/// Answers to one question, in the order in which it is asked: how often, and
/// what. A question that is asked more often than this fails the test.
type Answers = Vec<(u64, ResponseTemplate)>;

/// Everything SharePoint says while `a.pdf`, which is there, is replaced by a
/// file of three parts. `Default` is a run in which nothing fails.
#[derive(Clone)]
struct Replacing {
    /// The folder that holds the file.
    holder: Answers,
    /// The question to SharePoint which site an address is in, which is put
    /// to the root site and to the site that the path seems to name. It is
    /// asked only when Graph refuses the folder by its address.
    site: Answers,
    /// The file: for the plan, just before the end, and after it.
    child: Answers,
    /// The request that opens the session: its path, the conflict behaviour
    /// in its body, and its answer.
    open: (&'static str, &'static str, ResponseTemplate),
    /// Each of the three parts.
    parts: [Answers; 3],
    /// The question what the session still expects.
    status: Answers,
    cancel: ResponseTemplate,
}

/// `a.pdf` as it is before the upload, 3 bytes at the version `E_TAG`.
fn old() -> ResponseTemplate {
    json_response(200, item("F1", "a.pdf", b"old"))
}

impl Default for Replacing {
    fn default() -> Self {
        static MADE: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
        let made = MADE.get_or_init(|| {
            let mut made = item("F1", "a.pdf", &long().0);
            made["eTag"] = "\"{00000000-0000-4000-8000-000000000081},4\"".into();
            made
        });
        let made = made.clone();
        Self {
            holder: vec![(1, json_response(200, new_folder("ROOT", "Docs")))],
            site: Vec::new(),
            child: vec![(2, old()), (1, json_response(200, made.clone()))],
            open: (VERSION, "replace", opened()),
            parts: [
                vec![(1, next(FRAGMENT_BYTES))],
                vec![(1, next(2 * FRAGMENT_BYTES))],
                vec![(1, json_response(200, made))],
            ],
            status: Vec::new(),
            cancel: ResponseTemplate::new(204),
        }
    }
}

/// What reached Graph and the session, in the order in which it arrived at
/// either: each mock writes its word here as it answers. `spo` sends one
/// request at a time, so this is the order in which it sent them.
type Order = Arc<std::sync::Mutex<Vec<&'static str>>>;

/// Mounts an answer that is given `times` times and writes `word` to `order`.
async fn mount_in_order(
    server: &wiremock::MockServer,
    request: wiremock::MockBuilder,
    (times, answer): &(u64, ResponseTemplate),
    word: &'static str,
    order: &Order,
) {
    let (order, answer) = (order.clone(), answer.clone());
    request
        .respond_with(move |_: &Request| {
            order.lock().unwrap().push(word);
            answer.clone()
        })
        .up_to_n_times(*times)
        .with_priority(1)
        .mount(server)
        .await;
}

impl Replacing {
    /// A harness that answers so, and the local file.
    async fn mount(&self) -> (Harness, String) {
        let (harness, file, _) = self.mount_in_order().await;
        (harness, file)
    }

    /// `mount`, and the order across both hosts of the looks at the file
    /// (`child`), the parts (`put0`, `put1`, `put2`) and the questions to the
    /// session (`ask`).
    async fn mount_in_order(&self) -> (Harness, String, Order) {
        let harness = Harness::signed_in(Access::Write).await;
        let order = Order::default();
        let (bytes, ranges) = long();
        let file = local(&harness, &bytes);
        for (host, target, answers) in [
            (GRAPH, holder_target(), &self.holder),
            (TENANT, SITE_OF_HOLDER.to_owned(), &self.site),
            (
                TENANT,
                format!("/sites/finance{SITE_OF_HOLDER}"),
                &self.site,
            ),
        ] {
            for (times, answer) in answers {
                harness.first(host, &target, *times, answer.clone()).await;
            }
        }
        let get = |target: &str| Mock::given(method("GET")).and(Exactly(target.to_owned()));
        for answer in &self.child {
            let look = get(&child_target("a.pdf"));
            mount_in_order(&harness.graph, look, answer, "child", &order).await;
        }
        for answer in &self.status {
            mount_in_order(&harness.tenant, get(SESSION), answer, "ask", &order).await;
        }
        let (target, behaviour, answer) = &self.open;
        harness
            .on_write(GRAPH, target, &body(behaviour), answer.clone())
            .await;
        let parts: u64 = self.parts.iter().flatten().map(|(times, _)| times).sum();
        let parts = usize::try_from(parts).unwrap();
        harness.expect_write(TENANT, "PUT", SESSION, Sent::Anything, parts);
        let words = ["put0", "put1", "put2"];
        for ((range, answers), word) in ranges.iter().zip(&self.parts).zip(words) {
            for answer in answers {
                let part = Mock::given(method("PUT"))
                    .and(Exactly(SESSION.to_owned()))
                    .and(header("content-range", range.as_str()));
                mount_in_order(&harness.tenant, part, answer, word, &order).await;
            }
        }
        harness
            .on_session("DELETE", None, 1, self.cancel.clone())
            .await;
        (harness, file, order)
    }
}

const SITE_OF_HOLDER: &str = concat!(
    "/_api/SP.Web.GetWebUrlFromPageUrl(@v)",
    "?@v=%27https%3A%2F%2Fcontoso.sharepoint.com%2Fsites%2Ffinance%2FDocs%27"
);

/// What Graph was asked, in order and in short: `holder` and `child` are the
/// reads, `open` asks for a session that replaces, `new` for one that does not.
async fn graph_trace(harness: &Harness) -> String {
    let requests = harness.graph.received_requests().await.unwrap();
    let words = requests.iter().map(|request| {
        let target = sent(request);
        let get = request.method == "GET";
        let word = match target.as_str() {
            target if get && target == holder_target() => "holder",
            target if get && target == child_target("a.pdf") => "child",
            VERSION if request.method == "POST" => "open",
            NEW if request.method == "POST" => "new",
            _ => panic!("{} {target}", request.method),
        };
        // The version of the plan goes with the request that it is for, and
        // with no other.
        let pinned = request
            .headers
            .get("if-match")
            .map(|value| value.to_str().unwrap().to_owned());
        let wanted = (word == "open").then(|| E_TAG.to_owned());
        assert_eq!(pinned, wanted, "If-Match of {word}");
        word
    });
    words.collect::<Vec<_>>().join(" ")
}

/// What the session was sent, in order and in short: `put0`, `put1` and
/// `put2` are the parts of `long()`, `ask` is the question what it expects,
/// and `cancel` drops it. Only `put2` can replace the file.
async fn session_trace(harness: &Harness) -> String {
    let (_, ranges) = long();
    let requests = harness.tenant.received_requests().await.unwrap();
    let to_session = requests.iter().filter(|request| {
        // A read with the tenant's token, which `Harness::run` checks.
        let read = request.method == "GET" && sent(request).ends_with(SITE_OF_HOLDER);
        !read
    });
    let words = to_session.map(|request| {
        assert_eq!(sent(request), SESSION);
        for secret in ["authorization", "if-match"] {
            assert!(!request.headers.contains_key(secret), "{secret}");
        }
        let range = request.headers.get("content-range");
        let range = range.map(|range| range.to_str().unwrap());
        match (request.method.as_str(), range) {
            ("PUT", Some(range)) => {
                let part = ranges.iter().position(|one| one == range);
                format!("put{}", part.unwrap_or_else(|| panic!("{range}")))
            }
            ("GET", None) => "ask".to_owned(),
            ("DELETE", None) => "cancel".to_owned(),
            (verb, range) => panic!("{verb} {range:?}"),
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

const UNAUTHORIZED: &str = "-2147024891, System.UnauthorizedAccessException";
const THEIRS: &str = "\"{00000000-0000-4000-8000-000000000081},7\"";

/// R-22, over a file that is there: every step fails in turn, in every way
/// that the code tells apart. Each line says what SharePoint answers, the
/// exit code, what Graph and the session were then sent, and what `spo` says.
///
/// The mock cannot show the file, so "intact" is read from what was sent: the
/// last part, `put2`, is the only request that replaces the file, and in a
/// run without a fault it is accepted. So where `put2` is not in the trace
/// nothing replaced the file, and where it is, the line says what it was
/// answered. Exit 1 is given only where it was not sent or was refused.
#[tokio::test]
async fn r22_a_fault_at_any_step_of_a_replacement_leaves_the_file() {
    let part = FRAGMENT_BYTES;
    let busy = || graph_error(503, "serviceNotAvailable");
    let denied = || graph_error(403, "accessDenied");
    let gone = || graph_error(404, "itemNotFound");
    let expects = |from: u64| json_response(200, ranges(from));
    let newer = || {
        let mut theirs = item("F1", "a.pdf", b"theirs");
        theirs["eTag"] = THEIRS.into();
        json_response(200, theirs)
    };
    type Change = Box<dyn Fn(&mut Replacing)>;
    let cases: Vec<(&str, Change, i32, &str, &str, &str)> = vec![
        (
            "nothing fails",
            Box::new(|_| {}),
            0,
            "holder child open child child",
            "put0 put1 put2",
            "\"check\": \"verified\"",
        ),
        // The folder that holds the file.
        (
            "the folder is refused",
            Box::new(move |all| {
                all.holder = vec![(1, denied())];
                all.site = vec![(1, sharepoint_error(403, UNAUTHORIZED))];
            }),
            1,
            "holder",
            "",
            "AccessDenied",
        ),
        (
            "the folder is not found",
            Box::new(move |all| {
                all.holder = vec![(1, gone())];
                all.site = vec![(1, sharepoint_error(403, UNAUTHORIZED))];
            }),
            1,
            "holder",
            "",
            "NotFoundOrHidden",
        ),
        (
            "the folder cannot be read",
            Box::new(move |all| all.holder = vec![(3, busy())]),
            1,
            "holder holder holder",
            "",
            "serviceNotAvailable",
        ),
        // The look at the name.
        (
            "the file is refused",
            Box::new(move |all| all.child = vec![(1, denied())]),
            1,
            "holder child",
            "",
            "checking whether the name is free",
        ),
        (
            "the file cannot be read",
            Box::new(move |all| all.child = vec![(3, busy())]),
            1,
            "holder child child child",
            "",
            "checking whether the name is free",
        ),
        (
            "the library is too large to look in",
            Box::new(|all| all.child = vec![(1, sharepoint_error(500, THRESHOLD))]),
            1,
            "holder child",
            "",
            "checking whether the name is free",
        ),
        // Hidden from this look: the session is then asked for in the way
        // that replaces nothing, and SharePoint refuses the name.
        (
            "the file is not shown",
            Box::new(move |all| {
                all.child = vec![(1, gone())];
                all.open = (NEW, "fail", graph_error(409, "nameAlreadyExists"));
            }),
            1,
            "holder child new",
            "",
            "nothing was changed",
        ),
        // The request for a session, which is sent once.
        (
            "the version is no longer the one",
            Box::new(|all| all.open.2 = graph_error(412, "preconditionFailed")),
            1,
            "holder child open",
            "",
            "has changed since the plan was made",
        ),
        (
            "the session is refused",
            Box::new(move |all| all.open.2 = denied()),
            1,
            "holder child open",
            "",
            "nothing was changed",
        ),
        (
            "the file is locked",
            Box::new(|all| all.open.2 = graph_error(423, "resourceLocked")),
            1,
            "holder child open",
            "",
            "nothing was changed",
        ),
        (
            "the request for a session gets no clear answer",
            Box::new(move |all| all.open.2 = busy()),
            1,
            "holder child open",
            "",
            "the upload could not be started",
        ),
        (
            "the session has no address",
            Box::new(|all| all.open.2 = json_response(200, json!({}))),
            1,
            "holder child open",
            "",
            "nothing was changed",
        ),
        // The parts before the last.
        (
            "the first part is refused",
            Box::new(move |all| all.parts[0] = vec![(1, denied())]),
            1,
            "holder child open",
            "put0 cancel",
            "nothing was changed",
        ),
        (
            "the first part never arrives",
            Box::new(move |all| {
                all.parts[0] = vec![(3, busy())];
                all.status = vec![(2, expects(0))];
            }),
            1,
            "holder child open",
            "put0 ask put0 ask put0 cancel",
            "nothing was changed",
        ),
        (
            "the second part is refused",
            Box::new(move |all| all.parts[1] = vec![(1, gone())]),
            1,
            "holder child open",
            "put0 put1 cancel",
            "nothing was changed",
        ),
        (
            "the session lost its place",
            Box::new(|all| all.parts[1] = vec![(1, next(5))]),
            1,
            "holder child open",
            "put0 put1 cancel",
            "which is not where it stopped",
        ),
        // The question after a part without a clear answer.
        (
            "the part had arrived after all",
            Box::new(move |all| {
                all.parts[1] = vec![(1, busy())];
                all.status = vec![(1, expects(2 * part))];
            }),
            0,
            "holder child open child child",
            "put0 put1 ask put2",
            "\"check\": \"verified\"",
        ),
        (
            "the session is gone when it is asked",
            Box::new(move |all| {
                all.parts[1] = vec![(1, busy())];
                all.status = vec![(1, gone())];
            }),
            1,
            "holder child open",
            "put0 put1 ask cancel",
            "SharePoint no longer has the upload",
        ),
        (
            "the question is refused",
            Box::new(move |all| {
                all.parts[1] = vec![(1, busy())];
                all.status = vec![(1, denied())];
            }),
            1,
            "holder child open",
            "put0 put1 ask cancel",
            "nothing was changed",
        ),
        (
            "the session expects something else",
            Box::new(move |all| {
                all.parts[1] = vec![(1, busy())];
                all.status = vec![(1, expects(7))];
            }),
            1,
            "holder child open",
            "put0 put1 ask cancel",
            "which is not where it stopped",
        ),
        (
            "the question gets no answer either",
            Box::new(move |all| {
                all.parts[1] = vec![(3, busy())];
                all.status = vec![(2, busy())];
            }),
            1,
            "holder child open",
            "put0 put1 ask put1 ask put1 cancel",
            "nothing was changed",
        ),
        // The look at the version just before the last part.
        (
            "somebody saved the file meanwhile",
            Box::new(move |all| all.child = vec![(1, old()), (1, newer())]),
            1,
            "holder child open child",
            "put0 put1 cancel",
            "has changed since the plan was made",
        ),
        (
            "the file is gone before the end",
            Box::new(move |all| all.child = vec![(1, old()), (1, gone())]),
            1,
            "holder child open child",
            "put0 put1 cancel",
            "could not be read again just before the end",
        ),
        (
            "the file is refused before the end",
            Box::new(move |all| all.child = vec![(1, old()), (1, denied())]),
            1,
            "holder child open child",
            "put0 put1 cancel",
            "could not be read again just before the end",
        ),
        (
            "the file cannot be read before the end",
            Box::new(move |all| all.child = vec![(1, old()), (3, busy())]),
            1,
            "holder child open child child child",
            "put0 put1 cancel",
            "could not be read again just before the end",
        ),
        // The last part, where the mock refuses it and so replaces nothing.
        (
            "the last part is refused",
            Box::new(move |all| all.parts[2] = vec![(1, denied())]),
            1,
            "holder child open child",
            "put0 put1 put2 cancel",
            "the upload was refused at its end",
        ),
        (
            "the last part meets a newer version",
            Box::new(|all| all.parts[2] = vec![(1, graph_error(412, "preconditionFailed"))]),
            1,
            "holder child open child",
            "put0 put1 put2 cancel",
            "the upload was refused at its end",
        ),
        (
            "the last part meets a lock",
            Box::new(|all| all.parts[2] = vec![(1, graph_error(423, "resourceLocked"))]),
            1,
            "holder child open child",
            "put0 put1 put2 cancel",
            "the upload was refused at its end",
        ),
        // The last part without a clear answer: it may have arrived, so
        // nothing says that the file is as it was, and nothing is cancelled.
        // The version is looked at before each attempt, and once after.
        (
            "the last part never gets a clear answer",
            Box::new(move |all| {
                all.child = vec![(5, old())];
                all.parts[2] = vec![(3, busy())];
                all.status = vec![(2, expects(2 * part))];
            }),
            4,
            "holder child open child child child child",
            "put0 put1 put2 ask put2 ask put2",
            "\"check\": \"unverified\"",
        ),
        (
            "the session is gone after the last part",
            Box::new(move |all| {
                all.child = vec![(3, old())];
                all.parts[2] = vec![(1, busy())];
                all.status = vec![(1, gone())];
            }),
            4,
            "holder child open child child",
            "put0 put1 put2 ask",
            "\"check\": \"unverified\"",
        ),
        // The read after the last part was accepted.
        (
            "the new version is refused to the read",
            Box::new(move |all| all.child = vec![(2, old()), (1, denied())]),
            4,
            "holder child open child child",
            "put0 put1 put2",
            "\"check\": \"unverified\"",
        ),
        (
            "the new version cannot be read",
            Box::new(move |all| all.child = vec![(2, old()), (3, busy())]),
            4,
            "holder child open child child child child",
            "put0 put1 put2",
            "\"check\": \"unverified\"",
        ),
        (
            "nothing is there after the end",
            Box::new(move |all| all.child = vec![(2, old()), (1, gone())]),
            4,
            "holder child open child child",
            "put0 put1 put2",
            "\"check\": \"different\"",
        ),
        (
            "the old version is still there after the end",
            Box::new(move |all| all.child = vec![(3, old())]),
            4,
            "holder child open child child",
            "put0 put1 put2",
            "\"check\": \"unverified\"",
        ),
        // The request that cancels, which is sent once whatever it meets.
        (
            "the session cannot be cancelled",
            Box::new(move |all| {
                all.parts[0] = vec![(1, denied())];
                all.cancel = graph_error(500, "generalException");
            }),
            1,
            "holder child open",
            "put0 cancel",
            "nothing was changed",
        ),
        (
            "the session is gone when it is cancelled",
            Box::new(move |all| {
                all.parts[0] = vec![(1, denied())];
                all.cancel = gone();
            }),
            1,
            "holder child open",
            "put0 cancel",
            "nothing was changed",
        ),
    ];
    for (name, change, code, graph, session, said) in cases {
        let mut answers = Replacing::default();
        change(&mut answers);
        let (harness, file, order) = answers.mount_in_order().await;
        let run = harness.run(&args(&file, &["--yes", "--replace"])).await;
        let (out, notes) = (run.stdout(), run.stderr());
        assert_eq!(run.code(), code, "{name}: {out}{notes}");
        assert_eq!(graph_trace(&harness).await, graph, "{name}");
        let sent = session_trace(&harness).await;
        assert_eq!(sent, session, "{name}");
        assert!(out.contains(said), "{name}: {out}");
        // The two traces above are one per host. Across both: the version is
        // looked at once before anything is sent, then not again until the
        // last part but one has gone, and then immediately before every
        // attempt at the last part, with nothing in between.
        let order = order.lock().unwrap().clone();
        let first = order.iter().position(|word| *word == "put0");
        let last_but_one = order.iter().rposition(|word| *word == "put1");
        if let Some(first) = first {
            let looks = |words: &[&str]| words.iter().filter(|word| **word == "child").count();
            assert_eq!(looks(&order[..first]), 1, "{name}: {order:?}");
            let early = last_but_one.unwrap_or(first);
            assert_eq!(looks(&order[first..early]), 0, "{name}: {order:?}");
        }
        for (at, _) in order
            .iter()
            .enumerate()
            .filter(|(_, word)| **word == "put2")
        {
            assert_eq!(order[at - 1], "child", "{name}: {order:?}");
            assert!(last_but_one.is_some_and(|part| part < at - 1), "{name}");
        }
        // A look at the version that follows the parts was made after the
        // last but one of them, and after the session had said that it has
        // that part, also where the look then stopped the upload.
        let looked_late = graph.matches("child").count() > 1;
        if let (true, Some(part)) = (looked_late, last_but_one) {
            let next = order[part + 1..].iter().find(|word| **word != "ask");
            assert_eq!(next, Some(&"child"), "{name}: {order:?}");
        }
        // Exit 1 says that the file is as it was, so the request that
        // replaces it was not sent, or the mock refused it.
        let ended = sent.contains("put2");
        if code == 1 {
            let refused = sent.ends_with("put2 cancel") && !sent.contains("ask");
            assert!(!ended || refused, "{name}: {sent}");
        }
        // After the request for a session, exit 1 says so in these words, and
        // no other exit does.
        let opened = graph.contains("open") || graph.contains("new");
        let unchanged = out.contains("nothing was changed");
        assert_eq!(unchanged, code == 1 && opened, "{name}: {out}");
        // A session that was opened and not completed is cancelled, and that
        // is said. One that may be complete is left alone.
        let has_address = sent.contains("put0");
        assert_eq!(sent.contains("cancel"), has_address && code == 1, "{name}");
        let cancelled = notes.contains("note: the unfinished upload was cancelled");
        let not_cancelled = notes.contains("could not be cancelled (HTTP 500)");
        let failing = name == "the session cannot be cancelled";
        assert_eq!(cancelled, sent.contains("cancel") && !failing, "{name}");
        assert_eq!(not_cancelled, failing, "{name}: {notes}");
        // The version that the plan pinned is the one that went out.
        if code != 1 {
            assert_eq!(run.json()["results"]["plan"]["ifMatch"], E_TAG, "{name}");
        }
    }
}

/// Answers a part of the upload after `effect`, which stands for whatever
/// happens on this computer while the part is on its way.
async fn on_part_then(
    harness: &Harness,
    range: &str,
    effect: impl Fn() + Send + Sync + 'static,
    answer: ResponseTemplate,
) {
    harness.expect_write(TENANT, "PUT", SESSION, Sent::Anything, 1);
    Mock::given(method("PUT"))
        .and(Exactly(SESSION.to_owned()))
        .and(header("content-range", range))
        .respond_with(move |_: &Request| {
            effect();
            answer.clone()
        })
        .up_to_n_times(1)
        .mount(&harness.tenant)
        .await;
}

/// R-22, for the file on this computer: it is read part by part while it is
/// sent, so it can change after the first part has gone. No byte that the
/// plan does not describe is sent then, the last part is not sent at all, and
/// the session is cancelled.
#[tokio::test]
async fn r22_a_local_file_that_changes_while_it_is_sent_replaces_nothing() {
    let part = FRAGMENT_BYTES as usize;
    let (approved, ranges) = long();
    let flipped = |at: usize| {
        let mut bytes = approved.clone();
        bytes[at] ^= 1;
        bytes
    };
    let grown = [&approved[..], b"!"].concat();
    let shorter = approved[..approved.len() - 1].to_vec();
    for (name, becomes, code, graph, session) in [
        ("the second part", flipped(part), 1, "", "put0 cancel"),
        (
            "the last byte of the second part",
            flipped(2 * part - 1),
            1,
            "",
            "put0 cancel",
        ),
        // Seen before the version is looked at again.
        (
            "the last part",
            flipped(2 * part),
            1,
            "",
            "put0 put1 cancel",
        ),
        ("a byte more", grown, 1, "", "put0 put1 cancel"),
        ("a byte less", shorter, 1, "", "put0 put1 cancel"),
        // The part that has gone was the approved one, and the rest is still
        // what the plan describes: the upload is the approved file.
        (
            "the first part",
            flipped(0),
            0,
            " child child",
            "put0 put1 put2",
        ),
    ] {
        let answers = Replacing {
            parts: [Vec::new(), Vec::new(), Vec::new()],
            ..Replacing::default()
        };
        let (harness, file) = answers.mount().await;
        let path = harness.file("a.pdf");
        on_part_then(
            &harness,
            &ranges[0],
            move || std::fs::write(&path, &becomes).unwrap(),
            next(FRAGMENT_BYTES),
        )
        .await;
        // Whatever is sent after that would be accepted.
        let made = Replacing::default().parts[2][0].1.clone();
        harness
            .on_session("PUT", Some(&ranges[1]), 1, next(2 * FRAGMENT_BYTES))
            .await;
        harness.on_session("PUT", Some(&ranges[2]), 1, made).await;
        let run = harness.run(&args(&file, &["--yes", "--replace"])).await;
        let out = run.stdout();
        assert_eq!(run.code(), code, "{name}: {out}");
        let asked = format!("holder child open{graph}");
        assert_eq!(graph_trace(&harness).await, asked, "{name}");
        assert_eq!(session_trace(&harness).await, session, "{name}");
        // Only bytes of the approved file went out, each where it belongs.
        for (from, to, of, body) in sent_parts(&harness).await {
            assert_eq!(of, approved.len() as u64, "{name}");
            let (from, to) = (from as usize, to as usize);
            assert!(body == approved[from..=to], "{name}: {from}");
        }
        if code == 1 {
            assert!(out.contains("no longer the one that the plan"), "{out}");
            assert!(out.contains("nothing was changed"), "{name}: {out}");
            assert!(run.stderr().contains("upload was cancelled"), "{name}");
        } else {
            assert_eq!(run.json()["results"]["check"], "verified", "{name}");
        }
    }
}

/// The redemption of the refresh token for a new token for Graph, or its
/// refusal.
async fn mount_renewal(harness: &Harness, renewed: bool) {
    let answer = if renewed {
        let scope = graph_scope(Access::Write);
        let token = token("canary-graph-access-0002", "canary-refresh-0002", &scope);
        json_response(200, token)
    } else {
        let refused = json!({"error": "invalid_grant", "error_codes": [700082]});
        json_response(400, refused)
    };
    harness
        .redeem(&ms_spo_cli::auth::graph_scope(Access::Write), answer)
        .await;
}

/// The token that each request to Graph carried: the end of its name.
async fn graph_tokens(harness: &Harness) -> Vec<String> {
    let requests = harness.graph.received_requests().await.unwrap();
    let tokens = requests.iter().map(|request| {
        let bearer = request.headers["authorization"].to_str().unwrap();
        bearer[bearer.len() - 4..].to_owned()
    });
    tokens.collect()
}

const HOUR: Duration = Duration::from_secs(3600);

/// R-06, for an upload. The token ends while the first part is on its way.
/// The address of the session is itself the permission, so the parts and the
/// question what it expects go on without a token, and none is fetched for
/// them. The next read on Graph, the look at the version before the last
/// part, gets a new one, once, and the read after the upload uses it. If no
/// new token can be had, that look cannot be made: the last part is not
/// sent, the session is cancelled, and the file is as it was.
#[tokio::test]
async fn r06_a_token_that_expires_between_two_parts_is_renewed_for_the_next_read() {
    let (_, ranges) = long();
    for renewed in [true, false] {
        let mut answers = Replacing::default();
        answers.parts[0] = Vec::new();
        answers.parts[1].insert(0, (1, graph_error(503, "serviceNotAvailable")));
        answers.status = vec![(1, json_response(200, ranges_from(1)))];
        let (harness, file) = answers.mount().await;
        mount_renewal(&harness, renewed).await;
        let clock = harness.clock.clone();
        on_part_then(
            &harness,
            &ranges[0],
            move || clock.advance(HOUR),
            next(FRAGMENT_BYTES),
        )
        .await;
        let run = harness.run(&args(&file, &["--yes", "--replace"])).await;
        let out = run.stdout();
        let tokens = graph_tokens(&harness).await;
        // `session_trace` checks that none of these carried a token.
        let session = session_trace(&harness).await;
        assert_eq!(harness.identity.received_requests().await.unwrap().len(), 1);
        if renewed {
            assert_eq!(run.code(), 0, "{out}");
            assert_eq!(run.json()["results"]["check"], "verified");
            assert_eq!(graph_trace(&harness).await, "holder child open child child");
            assert_eq!(tokens, ["0001", "0001", "0001", "0002", "0002"]);
            assert_eq!(session, "put0 put1 ask put1 put2");
            assert_eq!(
                harness.stored(ALEX).unwrap()["refresh_token"],
                "canary-refresh-0002"
            );
        } else {
            assert_eq!(run.code(), 1, "{out}");
            assert!(out.contains("nothing was changed"), "{out}");
            // No request went out with the token that had ended.
            assert_eq!(graph_trace(&harness).await, "holder child open");
            assert_eq!(tokens, ["0001", "0001", "0001"]);
            assert_eq!(session, "put0 put1 ask put1 cancel");
        }
    }
}

fn ranges_from(parts: u64) -> Value {
    ranges(parts * FRAGMENT_BYTES)
}

/// R-06, for the read after an upload: the token ends while the last part is
/// on its way. With a new token the file is read back and compared. If no new
/// token can be had, the file was made all the same, and that is what is
/// said: exit 4, and not that nothing was changed.
#[tokio::test]
async fn r06_a_token_that_expires_before_the_read_back_is_renewed() {
    for renewed in [true, false] {
        let harness = ready("a.pdf").await;
        let file = local(&harness, b"hello");
        let made = item("F1", "a.pdf", b"hello");
        mount_renewal(&harness, renewed).await;
        let clock = harness.clock.clone();
        on_part_then(
            &harness,
            "bytes 0-4/5",
            move || clock.advance(HOUR),
            json_response(201, made.clone()),
        )
        .await;
        harness.json(GRAPH, &child_target("a.pdf"), made).await;
        let run = harness.run(&args(&file, &["--yes"])).await;
        let out = run.stdout();
        assert_eq!(harness.session().await, ["PUT bytes 0-4/5"]);
        assert_eq!(harness.identity.received_requests().await.unwrap().len(), 1);
        let tokens = graph_tokens(&harness).await;
        if renewed {
            assert_eq!(run.code(), 0, "{out}");
            assert_eq!(run.json()["results"]["check"], "verified");
            assert_eq!(tokens, ["0001", "0001", "0001", "0002"]);
        } else {
            assert_eq!(run.code(), 4, "{out}");
            assert_eq!(run.json()["results"]["check"], "unverified");
            assert_eq!(run.json()["results"]["applied"], Value::Null);
            assert!(!out.contains("nothing was changed"), "{out}");
            // No request went out with the token that had ended.
            assert_eq!(tokens, ["0001", "0001", "0001"]);
        }
    }
}
