//! `admin version-report`: asking for a list of old versions, following it,
//! and what the finished file says.

mod support;

use ms_spo_cli::routes::{version_report_job, ReadPost};
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::matchers::{body_string, method};
use wiremock::{Mock, ResponseTemplate};

const XML: &str = "/_vti_bin/client.svc/ProcessQuery";
const FILE: &str = "/sites/finance/Shared Documents/versions.csv";

fn addresses() -> (String, String) {
    let site = format!("https://{TENANT}/sites/finance");
    let file = format!("{site}/Shared%20Documents/versions.csv");
    (site, file)
}

fn client(error: &Value, last: &Value) -> ResponseTemplate {
    json_response(200, json!([{"ErrorInfo": error}, 3, last]))
}

fn state(told: &str) -> ResponseTemplate {
    client(&Value::Null, &told.into())
}

/// What the administration says about the report, in turn; the last for good.
async fn states(harness: &Harness, all: Vec<ResponseTemplate>) {
    let (site, file) = addresses();
    let body = ReadPost::VersionReport { site, file }.body();
    mount(harness, body.as_str().unwrap(), all).await;
}

async fn mount(harness: &Harness, body: &str, all: Vec<ResponseTemplate>) {
    harness
        .writes
        .lock()
        .unwrap()
        .push((ADMIN.to_owned(), XML.to_owned()));
    let last = all.len() - 1;
    for (number, answer) in all.into_iter().enumerate() {
        let mock = Mock::given(method("POST"))
            .and(Exactly(XML.to_owned()))
            .and(body_string(body))
            .respond_with(answer);
        let server = harness.server(ADMIN);
        if number == last {
            mock.mount(server).await;
        } else {
            mock.up_to_n_times(1).mount(server).await;
        }
    }
}

async fn start(harness: &Harness, answer: ResponseTemplate) {
    let (site, file) = addresses();
    let body = version_report_job(&site, &file).unwrap();
    mount(harness, body.as_str().unwrap(), vec![answer]).await;
}

const NONE: &str = r#"{"status":"no_report_found"}"#;
const BUSY: &str = r#"{"status":"in_progress"}"#;

#[tokio::test]
async fn the_state_of_a_report_is_told_and_only_a_finished_one_exits_0() {
    for (told, exit, word, reason) in [
        (r#"{"status":"completed"}"#, 0, "completed", ""),
        (BUSY, 4, "inProgress", "still writing"),
        (
            r#"{"status":"failed","error_message":"No room"}"#,
            4,
            "failed",
            "No room",
        ),
    ] {
        let harness = Harness::signed_in(Access::AdminRead).await;
        states(&harness, vec![state(told)]).await;
        let args = ["admin", "version-report", "status", FILE, "--json"];
        let run = harness.run(&args).await.expect(exit).json();
        assert_eq!(run["results"]["state"], word, "{run:#}");
        assert_eq!(run["outcome"]["complete"], exit == 0, "{run:#}");
        assert!(
            run["outcome"]["reasons"].to_string().contains(reason),
            "{run:#}"
        );
    }
    // None, or an answer that nobody knows, is no state.
    for (told, reason) in [
        (NONE, "knows no version report"),
        (r#"{"status":"dreaming"}"#, "the state of the report"),
        ("completed", "the state of the report"),
    ] {
        let harness = Harness::signed_in(Access::AdminRead).await;
        states(&harness, vec![state(told)]).await;
        let args = ["admin", "version-report", "status", FILE];
        let run = harness.run(&args).await.expect(1);
        assert!(run.stderr().contains(reason), "{}", run.stderr());
    }
}

#[tokio::test]
async fn a_report_is_asked_for_once_and_followed() {
    let done = || client(&Value::Null, &json!({"_ObjectType_": "SpoOperation"}));
    for (after, exit, check) in [(BUSY, 0, "verified"), (NONE, 4, "different")] {
        let harness = Harness::signed_in(Access::Admin).await;
        states(&harness, vec![state(NONE), state(NONE), state(after)]).await;
        start(&harness, done()).await;
        let args = ["admin", "version-report", "start", FILE, "--yes", "--json"];
        let run = harness.run(&args).await.expect(exit).json();
        assert_eq!(run["results"]["check"], check, "{run:#}");
    }
    // A plan sends nothing.
    let harness = Harness::signed_in(Access::Admin).await;
    states(&harness, vec![state(NONE)]).await;
    let args = ["admin", "version-report", "start", FILE, "--dry-run"];
    let run = harness.run(&args).await.expect(0);
    assert!(
        run.stdout().contains("few people can open"),
        "{}",
        run.stdout()
    );
    // There is a report already.
    let harness = Harness::signed_in(Access::Admin).await;
    states(&harness, vec![state(BUSY)]).await;
    let args = ["admin", "version-report", "start", FILE, "--yes"];
    let run = harness.run(&args).await.expect(1);
    assert!(
        run.stderr().contains("Choose another name"),
        "{}",
        run.stderr()
    );
}

#[tokio::test]
async fn what_sharepoint_refuses_was_not_done() {
    let exists =
        "Microsoft.SharePoint.Administration.SPFileVersionExpirationReportAlreadyExistException";
    for (code, kind, reason) in [
        (-2_146_232_832_i64, exists, "already there"),
        (
            -1,
            "Microsoft.FileStore.Exceptions.PathNotFoundException",
            "missing, or hidden",
        ),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        states(&harness, vec![state(NONE)]).await;
        let refusal = json!({"ErrorCode": code, "ErrorTypeName": kind, "ErrorMessage": "Nein"});
        start(&harness, client(&refusal, &Value::Null)).await;
        let args = ["admin", "version-report", "start", FILE, "--yes"];
        let run = harness.run(&args).await.expect(1);
        assert!(run.stderr().contains(reason), "{}", run.stderr());
    }
}

#[tokio::test]
async fn a_report_goes_into_a_csv_file_in_a_library() {
    let harness = Harness::signed_in(Access::Admin).await;
    for file in [
        "/sites/finance",
        "/sites/finance/a.csv",
        "/sites/finance/Shared Documents/a.txt",
    ] {
        let args = ["admin", "version-report", "start", file, "--yes"];
        let run = harness.run(&args).await.expect(1);
        assert!(run.stderr().contains("ends in .csv"), "{}", run.stderr());
    }
}

const HEADINGS: &str = "WebId.Compact,DocId.Compact,MajorVersion,MinorVersion,WebUrl.Compact,\
    FileUrl.Compact,Size,ModifiedBy_UserId.Compact,ModifiedBy_DisplayName.Compact,\
    LastModifiedDate,SnapshotDate,IsSnapshotDateEstimated,CurrentExpirationDate,\
    AutomaticPolicyExpirationDate,TargetExpirationDate";

/// The first cells of a file's first row are filled, and those below empty.
fn row(
    document: &str,
    version: &str,
    file: &str,
    size: &str,
    since: &str,
    expires: &str,
) -> String {
    format!(
        ",{document},{version},0,,{file},{size},6,\"Doe, Sam\",2020-01-01T00:00:00Z,{since},False,,{expires},"
    )
}

async fn show(rows: &[String], more: &[&str], exit: i32) -> Value {
    let harness = Harness::new().await;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("versions.csv");
    std::fs::write(&path, format!("{HEADINGS}\r\n{}\r\n", rows.join("\r\n"))).unwrap();
    let mut args = vec![
        "admin",
        "version-report",
        "show",
        path.to_str().unwrap(),
        "--json",
    ];
    args.extend(more);
    // Nobody is signed in, and a request would fail the test.
    harness.run(&args).await.expect(exit).json()
}

#[tokio::test]
async fn a_report_is_added_up_by_rule_by_type_and_by_age() {
    let old = "2022-12-31T00:00:00Z";
    let new = "2100-01-01T00:00:00Z";
    let rows = [
        row("a", "1", "Docs/One.PSD", "100", old, old),
        row("", "2", "", "200", new, new),
        // Not in order, and the empty cells repeat the ones above.
        row("", "10", "", "400", new, ""),
        row("", "9", "", "800", new, ""),
        row("b", "1", "Docs/no ending", "1600", old, ""),
    ];
    let shown = show(&rows, &["--keep", "2", "--older-than-days", "36500"], 0).await;
    // The file cannot tell whether it is finished.
    assert_eq!(shown["outcome"]["complete"], Value::Null);
    let result = &shown["results"];
    assert_eq!(result["versions"], 5);
    assert_eq!(result["bytes"], 3100);
    assert_eq!(result["files"], 2);
    assert_eq!(
        result["rules"],
        json!([
            // From before 2023, whatever the number of days.
            {"olderThanDays": 36500, "versions": 2, "bytes": 1700},
            {"keep": 2, "versions": 2, "bytes": 300},
            {"automatic": true, "versions": 1, "bytes": 100},
        ])
    );
    assert_eq!(
        result["types"],
        json!([
            {"type": "(none)", "versions": 1, "bytes": 1600},
            {"type": "psd", "versions": 4, "bytes": 1500},
        ])
    );
    let ages = result["ages"].as_array().unwrap();
    let all: u64 = ages
        .iter()
        .map(|age| age["versions"].as_u64().unwrap())
        .sum();
    assert_eq!(all, 5);
}

#[tokio::test]
async fn rows_that_cannot_be_read_are_counted_and_said() {
    let day = "2024-01-01T00:00:00Z";
    let rows = [
        // The first row must name its file.
        row("", "1", "", "1", day, ""),
        row("a", "1", "a.txt", "1", day, ""),
        row("", "2", "", "many", day, ""),
        row("", "3", "", "1", "yesterday", ""),
        row("", "4", "", "1", day, "soon"),
        ",,5,0".to_owned(),
        // It could be a row of the file that the broken one named.
        row("", "6", "", "1", day, ""),
        // Another file with the same path, in another web.
        row("b", "1", "c.txt", "1", day, ""),
        row("c", "1", "", "1", day, "").replace("c,1,0", "c,0,1"),
    ];
    let shown = show(&rows, &[], 4).await;
    assert_eq!(shown["results"]["versions"], 3);
    assert_eq!(shown["results"]["files"], 3);
    let reasons = shown["outcome"]["reasons"].to_string();
    assert!(
        reasons.contains("6 rows") && reasons.contains("1 versions are drafts"),
        "{reasons}"
    );

    let harness = Harness::new().await;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("other.csv");
    std::fs::write(&path, "Name,Size\r\na,1\r\n").unwrap();
    let args = ["admin", "version-report", "show", path.to_str().unwrap()];
    let run = harness.run(&args).await.expect(1);
    assert!(run.stderr().contains("columns of a version report"));
}

/// As measured: of these, a rule that keeps two deleted 0.1 and 1.0 when the
/// current version was 4.2. If it is 5.0, one more published version goes.
#[tokio::test]
async fn drafts_go_with_the_published_version_after_them() {
    let day = "2024-01-01T00:00:00Z";
    let versions = [
        "0,1", "1,0", "1,1", "2,0", "2,1", "3,0", "3,1", "4,0", "4,1",
    ];
    let rows: Vec<String> = versions
        .iter()
        .enumerate()
        .map(|(at, version)| {
            let name = if at == 0 { "a.txt" } else { "" };
            let document = if at == 0 { "a" } else { "" };
            row(document, "M", name, "1", day, "").replace("M,0", version)
        })
        .collect();
    let shown = show(&rows, &["--keep", "2", "--keep", "3", "--keep", "4"], 4).await;
    let of = |at: usize| shown["results"]["rules"][3 + at]["versions"].clone();
    // 0.1 to 2.0; 0.1 and 1.0; nothing.
    assert_eq!(
        [of(0), of(1), of(2)],
        [json!(4), json!(2), json!(0)],
        "{shown:#}"
    );
    let reasons = shown["outcome"]["reasons"].to_string();
    assert!(reasons.contains("5 versions are drafts"), "{reasons}");
}
