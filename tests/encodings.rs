//! What goes onto the wire for awkward text, written out by hand, and what
//! comes back as an error inside a success.
//!
//! The expected addresses here are literals. None is made with
//! `path::encode`, `share_id` or `ODataLiteral`, so a mistake in one of them
//! cannot agree with itself. (Two `/shares/` ids cannot be written here, and
//! `share_of` says why.) They follow RFC 3986 (everything but letters,
//! digits and `-._~` is `%XX` of its UTF-8 bytes), the rule of OData for a
//! text in quotes (a quote is doubled, and then encoded like the rest), and
//! Graph's rule for `/shares/` (`u!` and unpadded base64url of the address).

mod support;

use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::matchers::method;
use wiremock::{Mock, Request, ResponseTemplate};

const SITE: &str = "/sites/finance";
const ID: &str = "00000000-0000-4000-8000-000000000021";
const NO_ID: &str = "00000000-0000-0000-0000-000000000000";
const XML: &str = "/_vti_bin/client.svc/ProcessQuery";
const ADDRESS: &str = "https://contoso.sharepoint.com/sites/finance";

/// The whole request of `Tenant.SetSiteAdmin` that adds somebody, around the
/// login name as XML has it.
fn set_site_admin(login_as_xml: &str) -> String {
    format!(
        "<Request AddExpandoFieldTypeSuffix=\"true\" SchemaVersion=\"15.0.0.0\" \
         LibraryVersion=\"16.0.0.0\" ApplicationName=\"spo\" \
         xmlns=\"http://schemas.microsoft.com/sharepoint/clientquery/2009\"><Actions>\
         <ObjectPath Id=\"2\" ObjectPathId=\"1\" /><ObjectPath Id=\"4\" ObjectPathId=\"3\" />\
         </Actions><ObjectPaths>\
         <Constructor Id=\"1\" TypeId=\"{{268004ae-ef6b-4e9b-8425-127220d84719}}\" />\
         <Method Id=\"3\" ParentId=\"1\" Name=\"SetSiteAdmin\"><Parameters>\
         <Parameter Type=\"String\">https://contoso.sharepoint.com/sites/finance</Parameter>\
         <Parameter Type=\"String\">{login_as_xml}</Parameter>\
         <Parameter Type=\"Boolean\">true</Parameter></Parameters></Method></ObjectPaths>\
         </Request>"
    )
}

/// The request for the state of a version report, around its two addresses.
fn report_state(function: &str) -> String {
    format!(
        "<Request AddExpandoFieldTypeSuffix=\"true\" SchemaVersion=\"15.0.0.0\" \
         LibraryVersion=\"16.0.0.0\" ApplicationName=\"spo\" \
         xmlns=\"http://schemas.microsoft.com/sharepoint/clientquery/2009\"><Actions>\
         <Method Name=\"{function}\" Id=\"3\" ObjectPathId=\"1\"><Parameters>\
         <Parameter Type=\"String\">https://contoso.sharepoint.com/sites/finance</Parameter>\
         <Parameter Type=\"String\">https://contoso.sharepoint.com/sites/finance/Shared%20Documents/versions.csv</Parameter>\
         </Parameters></Method></Actions><ObjectPaths>\
         <Constructor Id=\"1\" TypeId=\"{{268004ae-ef6b-4e9b-8425-127220d84719}}\" />\
         </ObjectPaths></Request>"
    )
}

fn function(name: &str) -> String {
    format!("/_api/SPO.Tenant/{name}")
}

/// Lets a run send a `POST` to `target` with this body, text or JSON, and
/// answers in turn. The last answer is given for good.
async fn answers(
    harness: &Harness,
    host: &str,
    target: &str,
    body: &Value,
    all: Vec<ResponseTemplate>,
) {
    harness
        .writes
        .lock()
        .unwrap()
        .push((host.to_owned(), target.to_owned()));
    let last = all.len() - 1;
    for (number, answer) in all.into_iter().enumerate() {
        let wanted = match body {
            Value::String(text) => text.clone().into_bytes(),
            other => serde_json::to_vec(other).unwrap(),
        };
        let json = !body.is_string();
        let mock = Mock::given(method("POST"))
            .and(Exactly(target.to_owned()))
            .and(move |sent: &Request| {
                if json {
                    let sent: Option<Value> = serde_json::from_slice(&sent.body).ok();
                    sent == serde_json::from_slice(&wanted).ok()
                } else {
                    sent.body == wanted
                }
            })
            .respond_with(answer);
        let server = harness.server(host);
        if number == last {
            mock.mount(server).await;
        } else {
            mock.up_to_n_times(1).mount(server).await;
        }
    }
}

/// The bodies of the requests to the older client protocol, in order.
async fn sent_as_xml(harness: &Harness) -> Vec<String> {
    let all = harness.server(ADMIN).received_requests().await.unwrap();
    all.iter()
        .filter(|one| sent(one) == XML)
        .map(|one| String::from_utf8(one.body.clone()).unwrap())
        .collect()
}

/// Every `POST` that the administration got, in order: its address and its
/// body.
async fn posts(harness: &Harness) -> Vec<(String, String)> {
    let all = harness.server(ADMIN).received_requests().await.unwrap();
    all.iter()
        .filter(|one| one.method.as_str() == "POST")
        .map(|one| (sent(one), String::from_utf8(one.body.clone()).unwrap()))
        .collect()
}

/// The site, as the administration answers for it.
fn site() -> ResponseTemplate {
    json_response(
        200,
        json!({
            "SiteId": ID, "Url": ADDRESS, "Lcid": "1033", "Title": "Finance",
            "Template": "STS#3", "Status": "Active", "LockState": "Unlock",
            "SharingCapability": 1, "StorageMaximumLevel": "1024", "StorageWarningLevel": "900",
            "StorageUsage": "12", "GroupId": NO_ID, "HubSiteId": NO_ID, "IsHubSite": false,
            "IsTeamsConnected": false, "IsTeamsChannelConnected": false,
            "OwnerLoginName": "i:0#.f|membership|alex.wilber@contoso.example",
            "LastContentModifiedDate": "2026-01-01T00:00:00Z",
        }),
    )
}

async fn mount_site(harness: &Harness) {
    let body = json!({"url": ADDRESS, "includeDetail": true});
    let target = function("GetSitePropertiesByUrl");
    answers(harness, ADMIN, &target, &body, vec![site()]).await;
}

/// The administrators of the site, read after read.
async fn mount_admins(harness: &Harness, reads: &[&[&str]]) {
    let all = reads
        .iter()
        .map(|logins| {
            let people: Vec<Value> = logins
                .iter()
                .map(|login| json!({"loginName": login, "name": "Somebody", "email": "", "userPrincipalName": ""}))
                .collect();
            json_response(200, json!({ "value": people }))
        })
        .collect();
    let target = function("GetSiteAdministrators");
    answers(harness, ADMIN, &target, &json!({"siteId": ID}), all).await;
}

/// What the older client protocol answers with HTTP 200: its first element
/// says whether it failed.
fn client(error: &Value, last: &Value) -> ResponseTemplate {
    json_response(
        200,
        json!([{"SchemaVersion": "15.0.0.0", "ErrorInfo": error}, 3, last]),
    )
}

const ALEX_LOGIN: &str = "i:0#.f|membership|alex.wilber@contoso.example";

/// R-25: the five signs that XML gives a meaning to arrive as text, in the
/// one parameter that is theirs, and the request around them is the same.
#[tokio::test]
async fn r25_a_login_name_with_the_signs_of_xml_is_sent_as_text() {
    let login = "i:0#.f|membership|o'brien&co<x>\"y\"@contoso.example";
    let as_xml = "i:0#.f|membership|o'brien&amp;co&lt;x&gt;&quot;y&quot;@contoso.example";
    let harness = Harness::signed_in(Access::Admin).await;
    mount_site(&harness).await;
    let before: &[&str] = &[ALEX_LOGIN];
    mount_admins(&harness, &[before, before, &[ALEX_LOGIN, login]]).await;
    let body = set_site_admin(as_xml);
    let done = client(&Value::Null, &json!({"IsNull": false}));
    answers(&harness, ADMIN, XML, &body.clone().into(), vec![done]).await;
    let args = [
        "admin", "site", "admin", "add", SITE, login, "--yes", "--json",
    ];
    let run = harness.run(&args).await.expect(0).json();
    assert_eq!(run["results"]["check"], "verified", "{run:#}");
    assert_eq!(run["results"]["plan"]["body"], body);

    // Exactly one request, and a reader of XML finds the name whole.
    let sent = sent_as_xml(&harness).await;
    assert_eq!(sent, [body]);
    let document = roxmltree::Document::parse(&sent[0]).unwrap();
    let parameters: Vec<&str> = document
        .descendants()
        .filter(|node| {
            node.has_tag_name((
                "http://schemas.microsoft.com/sharepoint/clientquery/2009",
                "Parameter",
            ))
        })
        .map(|node| node.text().unwrap_or_default())
        .collect();
    assert_eq!(parameters, [ADDRESS, login, "true"]);
    let methods = document
        .descendants()
        .filter(|node| {
            node.has_tag_name((
                "http://schemas.microsoft.com/sharepoint/clientquery/2009",
                "Method",
            ))
        })
        .count();
    assert_eq!(methods, 1);
}

/// R-25: XML cannot carry a control character, and a line break would not
/// arrive as it left. Such a name is refused, and nothing is sent.
#[tokio::test]
async fn r25_a_login_name_that_xml_cannot_carry_sends_nothing() {
    for bad in ["\u{1}", "\u{1b}[2J", "\u{7f}", "\u{9b}", "\u{fffe}"] {
        let login = format!("i:0#.f|membership|sam{bad}@contoso.example");
        let harness = Harness::signed_in(Access::Admin).await;
        mount_site(&harness).await;
        mount_admins(&harness, &[&[ALEX_LOGIN]]).await;
        let args = [
            "admin", "site", "admin", "add", SITE, &login, "--yes", "--json",
        ];
        let run = harness.run(&args).await.expect(1).json();
        let message = run["error"]["message"].as_str().unwrap();
        assert!(message.contains("control character"), "{bad:?}: {message}");
        assert!(sent_as_xml(&harness).await.is_empty(), "{bad:?}");
    }
    // A line break or a tab never gets as far: it is no login name.
    for bad in ["\t", "\n", "\r", "\u{85}"] {
        let login = format!("i:0#.f|membership|sam{bad}@contoso.example");
        let harness = Harness::signed_in(Access::Admin).await;
        let args = ["admin", "site", "admin", "add", SITE, &login, "--yes"];
        // Nothing is mounted, so any request at all would fail the run.
        let run = harness.run(&args).await.expect(1);
        assert!(run.stderr().contains("PERSON takes"), "{}", run.stderr());
    }
}

/// A refusal of the older client protocol, in German. Only the number and
/// the type name say what it is.
fn refusal(code: i64, kind: &str, message: &str) -> ResponseTemplate {
    client(
        &json!({"ErrorMessage": message, "ErrorValue": null,
                "TraceCorrelationId": "00000000-0000-4000-8000-000000000041",
                "ErrorCode": code, "ErrorTypeName": kind}),
        &Value::Null,
    )
}

const DENIED: i64 = -2147024891;
const DENIED_KIND: &str = "System.UnauthorizedAccessException";
const GERMAN: &str = "Zugriff verweigert. Sie haben keine Berechtigung.";
const REPORT: &str = "/sites/finance/Shared Documents/versions.csv";

/// R-26: every command that reads over the older client protocol takes an
/// `ErrorInfo` inside HTTP 200 for a failure, by its code. None gives an
/// empty list, a state, or a success.
#[tokio::test]
async fn r26_an_error_inside_http_200_fails_every_read_of_the_older_protocol() {
    let first_sites = all_sites(false, "0").body();
    let first_deleted = bin_of_sites("0").body();
    let state: Value = report_state("GetFileVersionExpirationReportJobProgress").into();
    let cases: [(&[&str], &Value); 5] = [
        (&["admin", "site", "list"], &first_sites),
        (&["admin", "site", "list", "--with-onedrive"], &first_sites),
        (&["admin", "deleted-site", "list"], &first_deleted),
        (&["admin", "version-report", "status", REPORT], &state),
        // Before a write: nothing is sent after it.
        (
            &["admin", "version-report", "start", REPORT, "--yes"],
            &state,
        ),
    ];
    for (args, body) in cases {
        // The same code under any words, and words that mislead.
        for (code, kind, message, wanted) in [
            (DENIED, DENIED_KIND, GERMAN, "AccessDenied"),
            (DENIED, DENIED_KIND, "", "AccessDenied"),
            (
                -1,
                "Microsoft.SharePoint.SPException",
                "Access denied.",
                "ServerError",
            ),
        ] {
            let harness = Harness::signed_in(Access::Admin).await;
            let answer = refusal(code, kind, message);
            answers(&harness, ADMIN, XML, body, vec![answer]).await;
            let run = harness.run(&[args, &["--json"]].concat()).await;
            let run = run.expect(1).json();
            assert_eq!(run["error"]["code"], wanted, "{args:?}: {run:#}");
            assert!(run.get("results").is_none(), "{args:?}: {run:#}");
            assert_eq!(sent_as_xml(&harness).await.len(), 1, "{args:?}");
        }
    }

    // A later page: the sites before it are kept, and the run says that they
    // are not all (exit 4).
    for (args, first, second) in [
        (
            ["admin", "site", "list", "--json"],
            all_sites(false, "0").body(),
            all_sites(false, "a").body(),
        ),
        (
            ["admin", "deleted-site", "list", "--json"],
            bin_of_sites("0").body(),
            bin_of_sites("a").body(),
        ),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        let one = json!({"Url": "https://contoso.sharepoint.com/sites/1",
                         "SiteId": "/Guid(00000000-0000-4000-8000-000000000001)/",
                         "Title": "One", "Template": "STS#3", "Status": "Recycled",
                         "DaysRemaining": 90, "DeletionTime": "/Date(2026,11,1,7,29,55,927)/"});
        let page = sites_page(json!([one]), "a");
        answers(&harness, ADMIN, XML, &first, vec![page]).await;
        let failed = refusal(DENIED, DENIED_KIND, GERMAN);
        answers(&harness, ADMIN, XML, &second, vec![failed]).await;
        let run = harness.run(&args).await.expect(4).json();
        assert_eq!(run["count"], 1, "{run:#}");
        assert_eq!(run["outcome"]["complete"], false, "{run:#}");
        let reasons = run["outcome"]["reasons"].to_string();
        assert!(reasons.contains("page 2 of the list failed"), "{reasons}");
    }

    // The second read of `--with-onedrive`: the sites of the first are kept,
    // and the run says that the others are missing.
    let harness = Harness::signed_in(Access::Admin).await;
    let one = json!({"Url": "https://contoso.sharepoint.com/sites/1",
                     "SiteId": "/Guid(00000000-0000-4000-8000-000000000001)/",
                     "Title": "One", "Template": "STS#3"});
    let page = sites_page(json!([one]), Value::Null);
    answers(&harness, ADMIN, XML, &first_sites, vec![page]).await;
    let failed = refusal(DENIED, DENIED_KIND, GERMAN);
    let with_onedrive = all_sites(true, "0").body();
    answers(&harness, ADMIN, XML, &with_onedrive, vec![failed]).await;
    let args = ["admin", "site", "list", "--with-onedrive", "--json"];
    let run = harness.run(&args).await.expect(4).json();
    assert_eq!(run["count"], 1, "{run:#}");
    let reasons = run["outcome"]["reasons"].to_string();
    assert!(reasons.contains("OneDrive sites are missing"), "{reasons}");

    // The deleted sites are also read before a site is restored.
    let harness = Harness::signed_in(Access::Admin).await;
    let no_site = sharepoint_error(
        500,
        "-1, Microsoft.Online.SharePoint.Common.SpoNoSiteException",
    );
    let body = json!({"url": ADDRESS, "includeDetail": true});
    let target = function("GetSitePropertiesByUrl");
    answers(&harness, ADMIN, &target, &body, vec![no_site]).await;
    let failed = refusal(DENIED, DENIED_KIND, GERMAN);
    answers(&harness, ADMIN, XML, &first_deleted, vec![failed]).await;
    let args = ["admin", "deleted-site", "restore", SITE, "--yes", "--json"];
    let run = harness.run(&args).await.expect(1).json();
    assert_eq!(run["error"]["code"], "AccessDenied", "{run:#}");
    let restore = function("RestoreDeletedSite");
    let all = harness.server(ADMIN).received_requests().await.unwrap();
    assert!(all.iter().all(|one| sent(one) != restore));
}

/// R-26: the two writes over the older client protocol. A code that is known
/// to come before any change is a refusal. Any other may have changed
/// something, so the run reads again and never says that it worked.
#[tokio::test]
async fn r26_an_error_inside_http_200_is_never_a_write_that_worked() {
    let sam = "i:0#.f|membership|sam@contoso.example";
    let add = [
        "admin", "site", "admin", "add", SITE, sam, "--yes", "--json",
    ];
    let state: Value = report_state("GetFileVersionExpirationReportJobProgress").into();
    let job: Value = report_state("NewFileVersionExpirationReportJob").into();
    let start = [
        "admin",
        "version-report",
        "start",
        REPORT,
        "--yes",
        "--json",
    ];
    let none = || client(&Value::Null, &r#"{"status":"no_report_found"}"#.into());
    let busy = || client(&Value::Null, &r#"{"status":"in_progress"}"#.into());
    for (code, kind, message, exit, wanted) in [
        // Known to come first, whatever the words.
        (DENIED, DENIED_KIND, GERMAN, 1, "AccessDenied"),
        (
            -2130575276,
            "Microsoft.SharePoint.SPException",
            "Der Benutzer ist nicht vorhanden.",
            1,
            "PersonNotFound",
        ),
        // Nobody knows this one, and its words are not read.
        (
            -1,
            "Microsoft.SharePoint.SPException",
            "Access denied.",
            4,
            "unverified",
        ),
    ] {
        // `SetSiteAdmin`: afterwards Sam is an administrator, or is not.
        for (after, says) in [
            (&[ALEX_LOGIN][..], "they are not among the administrators"),
            (&[ALEX_LOGIN, sam], "Everything is as it was asked for now"),
        ] {
            let harness = Harness::signed_in(Access::Admin).await;
            mount_site(&harness).await;
            let before: &[&str] = &[ALEX_LOGIN];
            mount_admins(&harness, &[before, before, after]).await;
            let body: Value = set_site_admin(sam).into();
            let answer = refusal(code, kind, message);
            answers(&harness, ADMIN, XML, &body, vec![answer]).await;
            let run = harness.run(&add).await.expect(exit).json();
            let admins = function("GetSiteAdministrators");
            let order = posts(&harness).await;
            let order: Vec<&str> = order.iter().map(|(target, _)| target.as_str()).collect();
            let write = order.iter().position(|target| *target == XML);
            if exit == 1 {
                assert_eq!(run["error"]["code"], wanted, "{run:#}");
            } else {
                assert_eq!(run["results"]["check"], wanted, "{run:#}");
                assert_eq!(run["outcome"]["complete"], false, "{run:#}");
                // The administrators were read again, after the write, and
                // the report shows what that read found, not what was asked
                // for.
                let write = write.expect("the write was sent");
                assert_eq!(order[write + 1..], [admins.as_str()], "{order:?}");
                assert_eq!(run["results"]["result"]["administrators"], json!(after));
                let reasons = run["outcome"]["reasons"].to_string();
                assert!(reasons.contains(says), "{reasons}");
                assert!(reasons.contains("no clear answer"), "{reasons}");
            }
            // Sent once, whatever came back, and after both reads.
            assert_eq!(sent_as_xml(&harness).await.len(), 1);
            assert_eq!(
                order[..write.unwrap()]
                    .iter()
                    .filter(|one| **one == admins)
                    .count(),
                2
            );
        }

        // `NewFileVersionExpirationReportJob`: afterwards there is a report,
        // or none.
        if wanted == "PersonNotFound" {
            continue;
        }
        for (after, word, says) in [
            (none(), "none", "SharePoint knows no report in that file"),
            (
                busy(),
                "inProgress",
                "Everything is as it was asked for now",
            ),
        ] {
            let harness = Harness::signed_in(Access::Admin).await;
            answers(&harness, ADMIN, XML, &state, vec![none(), none(), after]).await;
            let answer = refusal(code, kind, message);
            answers(&harness, ADMIN, XML, &job, vec![answer]).await;
            let run = harness.run(&start).await.expect(exit).json();
            let sent = sent_as_xml(&harness).await;
            let (asks, starts) = (state.as_str().unwrap(), job.as_str().unwrap());
            if exit == 1 {
                assert_eq!(run["error"]["code"], wanted, "{run:#}");
                assert_eq!(sent, [asks, asks, starts]);
            } else {
                assert_eq!(run["results"]["check"], wanted, "{run:#}");
                assert_eq!(run["outcome"]["complete"], false, "{run:#}");
                // The state was asked for again, after the write, and the
                // report shows that state.
                assert_eq!(sent, [asks, asks, starts, asks]);
                assert_eq!(run["results"]["result"]["state"], word, "{run:#}");
                let reasons = run["outcome"]["reasons"].to_string();
                assert!(reasons.contains(says), "{reasons}");
                assert!(reasons.contains("no clear answer"), "{reasons}");
            }
        }
    }
}

/// One awkward name, and how it has to look on the wire.
struct Name {
    name: &'static str,
    /// As one part of a path: RFC 3986, nothing left but `A-Z a-z 0-9 - . _ ~`.
    encoded: &'static str,
    /// Inside the quotes of an OData text: the quote doubled, then the same.
    quoted: &'static str,
    /// `encoded`, encoded once more: an address inside an OData text.
    twice: &'static str,
    /// Graph's `/shares/` id of
    /// `https://contoso.sharepoint.com/sites/finance/Docs/<encoded>`. Empty
    /// for a name with a `%` in it: `tests/fixture_lint.rs` refuses an
    /// address whose path holds an encoded `%`, in base64 too, so `share_of`
    /// makes those two when the test runs.
    share: &'static str,
}

/// The `/shares/` id of the name: the one written in the table, which also
/// has to be what the rule gives, or for an empty one what the rule gives.
/// The rule is written here again, with the address made from the name as the
/// table encodes it.
fn share_of(case: &Name) -> String {
    use base64::Engine;
    let address = format!(
        "https://contoso.sharepoint.com/sites/finance/Docs/{}",
        case.encoded
    );
    let made = format!(
        "u!{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(address)
    );
    assert!(case.share.is_empty() || case.share == made, "{}", case.name);
    made
}

/// Typed by hand. The base64 was made with Python's `base64`, and the
/// escapes were checked against Python's `urllib.parse.quote(…, safe="")`:
/// neither is the code under test.
const NAMES: &[Name] = &[
    Name {
        name: "it's",
        encoded: "it%27s",
        quoted: "it%27%27s",
        twice: "it%2527s",
        share: "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcy9pdCUyN3M",
    },
    Name {
        name: "a#b",
        encoded: "a%23b",
        quoted: "a%23b",
        twice: "a%2523b",
        share: "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcy9hJTIzYg",
    },
    Name {
        name: "50%",
        encoded: "50%25",
        quoted: "50%25",
        twice: "50%2525",
        share: "",
    },
    Name {
        name: "a+b",
        encoded: "a%2Bb",
        quoted: "a%2Bb",
        twice: "a%252Bb",
        share: "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcy9hJTJCYg",
    },
    Name {
        name: "R&D",
        encoded: "R%26D",
        quoted: "R%26D",
        twice: "R%2526D",
        share: "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcy9SJTI2RA",
    },
    Name {
        name: "what?",
        encoded: "what%3F",
        quoted: "what%3F",
        twice: "what%253F",
        share: "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcy93aGF0JTNG",
    },
    Name {
        name: "a*b",
        encoded: "a%2Ab",
        quoted: "a%2Ab",
        twice: "a%252Ab",
        share: "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcy9hJTJBYg",
    },
    Name {
        name: "~tmp",
        encoded: "~tmp",
        quoted: "~tmp",
        twice: "~tmp",
        share: "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcy9-dG1w",
    },
    Name {
        name: "a b",
        encoded: "a%20b",
        quoted: "a%20b",
        twice: "a%2520b",
        share: "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcy9hJTIwYg",
    },
    // Three characters and no space: the `%` is one of them.
    Name {
        name: "a%20b.txt",
        encoded: "a%2520b.txt",
        quoted: "a%2520b.txt",
        twice: "a%252520b.txt",
        share: "",
    },
    Name {
        name: "דוח שנתי",
        encoded: "%D7%93%D7%95%D7%97%20%D7%A9%D7%A0%D7%AA%D7%99",
        quoted: "%D7%93%D7%95%D7%97%20%D7%A9%D7%A0%D7%AA%D7%99",
        twice: "%25D7%2593%25D7%2595%25D7%2597%2520%25D7%25A9%25D7%25A0%25D7%25AA%25D7%2599",
        share: "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcy8lRDclOTMlRDclOTUlRDclOTclMjAlRDclQTklRDclQTAlRDclQUElRDclOTk",
    },
    Name {
        name: "📊 report",
        encoded: "%F0%9F%93%8A%20report",
        quoted: "%F0%9F%93%8A%20report",
        twice: "%25F0%259F%2593%258A%2520report",
        share: "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcy8lRjAlOUYlOTMlOEElMjByZXBvcnQ",
    },
];

/// What is asked for about a file or a folder.
const ITEM: &str = "$select=id,name,size,file,folder,package,root,parentReference,webUrl,eTag,\
                    createdDateTime,lastModifiedDateTime,lastModifiedBy,sharepointIds";
/// `https://contoso.sharepoint.com/sites/finance/Docs`, for `/shares/`.
const DOCS_SHARE: &str = "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcw";
/// The same for `…/Docs/a.pdf`.
const A_PDF_SHARE: &str =
    "u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcy9hLnBkZg";
const TAG: &str = "\"{00000000-0000-4000-8000-0000000000AA},3\"";

/// A folder in the library, or the library itself, as Graph answers.
fn folder(id: &str, name: &str, in_address: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "folder": {"childCount": 1},
        "parentReference": {"driveId": "D1", "id": "ROOT"},
        "webUrl": format!("https://contoso.sharepoint.com/sites/finance/Docs{in_address}"),
        "sharepointIds": {"siteUrl": "https://contoso.sharepoint.com/sites/finance"},
    })
}

fn file(id: &str, name: &str, in_address: &str) -> Value {
    let mut item = folder(id, name, in_address);
    item["folder"] = Value::Null;
    item["file"] = json!({"hashes": {"quickXorHash": "HASH"}});
    item["eTag"] = TAG.into();
    item["size"] = 42.into();
    item
}

/// Each name has harnesses of its own, so the names run side by side.
#[test]
fn r07_the_address_of_every_request_is_the_one_written_here() {
    let runs: Vec<_> = NAMES
        .iter()
        .map(|name| std::thread::spawn(|| one_name(name)))
        .collect();
    for (run, name) in runs.into_iter().zip(NAMES) {
        assert!(run.join().is_ok(), "{}", name.name);
    }
}

fn one_name(case: &Name) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        reads(case).await;
        folder_create(case).await;
        file_rename(case).await;
    });
}

async fn reads(case: &Name) {
    let Name {
        name,
        encoded,
        quoted,
        twice,
        ..
    } = case;
    let share = share_of(case);
    let harness = Harness::signed_in(Access::Read).await;
    let typed = format!("/sites/finance/Docs/{name}");
    let in_address = format!("/{encoded}");

    // `file get` and `file list`, by a path that was typed: Graph is asked
    // for the address, which holds the name encoded once.
    let by_address = format!("/v1.0/shares/{share}/driveItem?{ITEM}");
    harness
        .json(GRAPH, &by_address, folder("F1", name, &in_address))
        .await;
    let run = harness.run(&["file", "get", &typed, "--json"]).await;
    assert_eq!(run.expect(0).json()["results"]["name"], *name);
    // The address itself names the same thing.
    let address = format!("https://contoso.sharepoint.com/sites/finance/Docs/{encoded}");
    let run = harness.run(&["file", "get", &address, "--json"]).await;
    assert_eq!(run.expect(0).json()["results"]["name"], *name);
    let children = format!("/v1.0/drives/D1/items/F1/children?{ITEM}&$top=200");
    let inside = file("F2", "inside.txt", &format!("/{encoded}/inside.txt"));
    harness
        .json(GRAPH, &children, json!({ "value": [inside] }))
        .await;
    let run = harness.run(&["file", "list", &typed, "--json"]).await;
    let run = run.expect(0).json();
    assert_eq!(run["count"], 1, "{run:#}");
    assert_eq!(run["results"][0]["name"], "inside.txt");

    // `file get` by site, library and path: the name is one part of a path.
    harness
        .json(
            GRAPH,
            "/v1.0/sites/contoso.sharepoint.com:/sites/finance",
            json!({"id": "S1"}),
        )
        .await;
    let library = json!({"id": "D1", "name": "Documents",
                         "webUrl": "https://contoso.sharepoint.com/sites/finance/Docs"});
    harness
        .json(
            GRAPH,
            "/v1.0/sites/S1/drives?$select=id,name,driveType,webUrl",
            json!({ "value": [library] }),
        )
        .await;
    let by_path = format!("/v1.0/drives/D1/root:/{encoded}?{ITEM}");
    harness
        .json(GRAPH, &by_path, file("F3", name, &in_address))
        .await;
    let args = [
        "file",
        "get",
        "--site",
        SITE,
        "--library",
        "Documents",
        "--path",
        name,
        "--json",
    ];
    assert_eq!(
        harness.run(&args).await.expect(0).json()["results"]["id"],
        "F3"
    );

    // SharePoint's own API, by the path of the file: first the web that holds
    // the address (encoded once in the address, and again as a text), then
    // the file by its decoded path as a text.
    let web = format!(
        "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com\
         %2Fsites%2Ffinance%2FDocs%2F{twice}%27"
    );
    harness.json(TENANT, &web, json!({"value": ADDRESS})).await;
    let rights = format!(
        "/sites/finance/_api/web/GetFileByServerRelativePath(decodedUrl=\
         '%2Fsites%2Ffinance%2FDocs%2F{quoted}')/ListItemAllFields/EffectiveBasePermissions"
    );
    harness
        .json(TENANT, &rights, json!({"High": "176", "Low": "138612833"}))
        .await;
    harness
        .json(
            TENANT,
            "/sites/finance/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin",
            json!({ "LoginName": ALEX_LOGIN }),
        )
        .await;
    let run = harness.run(&["access", "mine", &typed, "--json"]).await;
    assert_eq!(run.expect(0).json()["results"]["path"], typed);

    // `list get`, by title.
    let by_title = format!(
        "/sites/finance/_api/web/lists/getbytitle('{quoted}')?$select=Id,Title,BaseType,\
         BaseTemplate,ItemCount,Hidden,Created,LastItemModifiedDate,\
         RootFolder%2FServerRelativeUrl&$expand=RootFolder"
    );
    let list = json!({"Id": "00000000-0000-4000-8000-000000000071", "Title": name,
                      "BaseType": 0, "BaseTemplate": 100, "ItemCount": 3, "Hidden": false,
                      "RootFolder": {"ServerRelativeUrl": "/sites/finance/Lists/L"}});
    harness.json(TENANT, &by_title, list).await;
    let run = harness.run(&["list", "get", SITE, name, "--json"]).await;
    let run = run.expect(0).json();
    assert_eq!(run["results"]["title"], *name, "{run:#}");
    assert_eq!(run["results"]["itemCount"], 3);

    // `group members`, by the name of the group.
    let select = "$select=Id,Title,Description,OwnerTitle,OnlyAllowMembersViewMembership";
    let by_name = format!("/sites/finance/_api/web/sitegroups/getbyname('{quoted}')?{select}");
    let group = json!({"Id": 5, "Title": name, "OwnerTitle": "Owners",
                       "OnlyAllowMembersViewMembership": false});
    harness.json(TENANT, &by_name, group).await;
    let sam = json!({"Id": 11, "Title": "Sam Rivera", "Email": "sam@contoso.example",
                     "LoginName": "i:0#.f|membership|sam@contoso.example",
                     "PrincipalType": 1, "IsSiteAdmin": false});
    harness
        .json(
            TENANT,
            "/sites/finance/_api/web/sitegroups(5)/users\
             ?$select=Id,Title,Email,LoginName,PrincipalType,IsSiteAdmin",
            json!({ "value": [sam] }),
        )
        .await;
    let run = harness
        .run(&["group", "members", SITE, name, "--json"])
        .await;
    let run = run.expect(0).json();
    assert_eq!(run["count"], 1, "{run:#}");
}

/// `folder create`: the name is looked for as one part of a path, and goes
/// into the body as it was typed.
async fn folder_create(case: &Name) {
    let Name { name, encoded, .. } = case;
    let harness = Harness::signed_in(Access::Write).await;
    let holder = format!("/v1.0/shares/{DOCS_SHARE}/driveItem?{ITEM}");
    harness
        .json(GRAPH, &holder, folder("ROOT", "Docs", ""))
        .await;
    let child = format!("/v1.0/drives/D1/items/ROOT:/{encoded}?{ITEM}");
    harness
        .first(GRAPH, &child, 1, graph_error(404, "itemNotFound"))
        .await;
    let mut made = folder("NEW", name, &format!("/{encoded}"));
    made["folder"] = json!({"childCount": 0});
    let body = json!({"name": name, "folder": {}, "@microsoft.graph.conflictBehavior": "fail"});
    let create = "/v1.0/drives/D1/items/ROOT/children";
    harness
        .on_write(GRAPH, create, &body, json_response(201, made.clone()))
        .await;
    harness.json(GRAPH, &child, made).await;
    let typed = format!("/sites/finance/Docs/{name}");
    let args = ["folder", "create", &typed, "--yes", "--json"];
    let run = harness.run(&args).await.expect(0).json();
    assert_eq!(run["results"]["check"], "verified", "{run:#}");
    assert_eq!(run["results"]["plan"]["body"]["name"], *name);
    assert_eq!(harness.written(GRAPH).await, 1);
}

/// `file rename`: the same for the new name.
async fn file_rename(case: &Name) {
    let Name { name, encoded, .. } = case;
    let harness = Harness::signed_in(Access::Write).await;
    let source = format!("/v1.0/shares/{A_PDF_SHARE}/driveItem?{ITEM}");
    harness
        .json(GRAPH, &source, file("F1", "a.pdf", "/a.pdf"))
        .await;
    let child = format!("/v1.0/drives/D1/items/ROOT:/{encoded}?{ITEM}");
    harness
        .on(GRAPH, &child, graph_error(404, "itemNotFound"))
        .await;
    let made = file("F1", name, &format!("/{encoded}"));
    let item = "/v1.0/drives/D1/items/F1";
    let body = json!({ "name": name });
    harness
        .on_patch(GRAPH, item, TAG, &body, json_response(200, made.clone()))
        .await;
    harness.json(GRAPH, &format!("{item}?{ITEM}"), made).await;
    let args = [
        "file",
        "rename",
        "/sites/finance/Docs/a.pdf",
        name,
        "--yes",
        "--json",
    ];
    let run = harness.run(&args).await.expect(0).json();
    assert_eq!(run["results"]["check"], "verified", "{run:#}");
    assert_eq!(run["results"]["plan"]["body"], body);
    assert_eq!(harness.written(GRAPH).await, 1);
}

/// R-07 for a login name in a filter: the quote is doubled, and `#`, `|`, `%`
/// and the rest are encoded once, so the filter stays one option and names
/// one person. The site answers with two people of that name, which the run
/// can only say if the answer to exactly this request was read.
#[tokio::test]
async fn r07_a_login_name_in_a_filter_is_one_text() {
    let login = "i:0#.f|membership|o'brien%20x@contoso.example";
    let filter = "LoginName%20eq%20%27i%3A0%23.f%7Cmembership%7Co%27%27brien%2520x\
                  %40contoso.example%27";
    let harness = Harness::signed_in(Access::Write).await;
    let web = "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com\
               %2Fsites%2Ffinance%2FDocs%2Ff.txt%27";
    harness.json(TENANT, web, json!({ "value": ADDRESS })).await;
    let at = "/sites/finance/_api/web/GetFileByServerRelativePath(decodedUrl=\
              '%2Fsites%2Ffinance%2FDocs%2Ff.txt')/ListItemAllFields";
    let mask = json!({"EffectiveBasePermissions": {"High": "432", "Low": "1011030767"}});
    harness
        .json(TENANT, &format!("{at}/EffectiveBasePermissions"), mask)
        .await;
    let id = "00000000-0000-4000-8000-000000000007";
    harness
        .json(
            TENANT,
            &format!("{at}?$select=GUID,HasUniqueRoleAssignments"),
            json!({"Id": id, "GUID": id, "HasUniqueRoleAssignments": true}),
        )
        .await;
    let owners = json!({"PrincipalId": 5,
        "Member": {"Id": 5, "Title": "Owners", "LoginName": "Owners", "PrincipalType": 8},
        "RoleDefinitionBindings": [{"Id": 5, "Name": "Full Control", "RoleTypeKind": 5}]});
    harness
        .json(
            TENANT,
            &format!(
                "{at}/RoleAssignments?$select=PrincipalId,Member%2FId,Member%2FTitle,\
                 Member%2FLoginName,Member%2FPrincipalType,RoleDefinitionBindings%2FId,\
                 RoleDefinitionBindings%2FName,RoleDefinitionBindings%2FRoleTypeKind\
                 &$expand=Member,RoleDefinitionBindings"
            ),
            json!({ "value": [owners] }),
        )
        .await;
    let role = json!({"Id": 2, "Name": "Read", "RoleTypeKind": 2,
                      "BasePermissions": {"High": "176", "Low": "1"}});
    harness
        .json(
            TENANT,
            "/sites/finance/_api/web/roledefinitions?$select=Id,Name,RoleTypeKind,BasePermissions",
            json!({ "value": [role] }),
        )
        .await;
    let people = format!(
        "/sites/finance/_api/web/siteusers?$select=Id,Title,Email,LoginName,PrincipalType,\
         IsSiteAdmin&$filter={filter}"
    );
    let one =
        |id: u32| json!({"Id": id, "Title": "O'Brien", "LoginName": login, "PrincipalType": 1});
    harness
        .json(TENANT, &people, json!({ "value": [one(11), one(12)] }))
        .await;
    let args = [
        "access",
        "grant",
        "/sites/finance/Docs/f.txt",
        "--person",
        login,
        "--role",
        "read",
        "--yes",
        "--json",
    ];
    let run = harness.run(&args).await.expect(1).json();
    let message = run["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("several people by that login name"),
        "{message}"
    );
    assert!(harness.asked(TENANT).await.contains(&people));
    assert_eq!(harness.written(TENANT).await, 0);
}

const ROW: &str = "/sites/finance/_api/web/lists(guid'00000000-0000-4000-8000-000000000071')\
                   /items(7)?$select=*,FileLeafRef,FileRef";

async fn mount_list(harness: &Harness) {
    let by_title = "/sites/finance/_api/web/lists/getbytitle('Papers')?$select=Id,Title,BaseType,\
                    BaseTemplate,ItemCount,Hidden,Created,LastItemModifiedDate,\
                    RootFolder%2FServerRelativeUrl&$expand=RootFolder";
    let list = json!({"Id": "00000000-0000-4000-8000-000000000071", "Title": "Papers",
                      "BaseType": 1, "BaseTemplate": 101, "ItemCount": 3, "Hidden": false,
                      "RootFolder": {"ServerRelativeUrl": "/sites/finance/Papers"}});
    harness.json(TENANT, by_title, list).await;
}

/// A row is an object whose members are the columns of its list, and a list
/// can have a column called `error`. A link column, a person and a lookup
/// answer with an object. That is a row, and not a failure.
///
/// One case is left: a lookup that shows a column called `code` of the other
/// list, as a text, has the form of an error and is taken for one.
#[tokio::test]
async fn a_column_called_error_is_a_column_and_not_a_failure() {
    for column in [
        json!({"Description": "The log", "Url": "https://contoso.sharepoint.com/sites/finance/log"}),
        json!({"Title": "Sam Rivera"}),
        json!({"Id": 3, "Title": "A lookup"}),
        json!({"code": 7}),
        json!({"message": "The words of a person"}),
        json!({}),
    ] {
        let harness = Harness::signed_in(Access::Read).await;
        mount_list(&harness).await;
        let row = json!({"Id": 7, "ID": 7, "Title": "A row", "error": column});
        harness.json(TENANT, ROW, row).await;
        let args = ["item", "get", SITE, "Papers", "7", "--json"];
        let run = harness.run(&args).await.expect(0).json();
        assert_eq!(run["results"]["id"], 7, "{run:#}");
        assert_eq!(run["results"]["fields"]["error"], column, "{run:#}");
    }
}

/// An error that is sent as a success is still one: Graph's and SharePoint's
/// have a code, with a message or without. The code and the status in the
/// report are those of the answer itself, which only `http.rs` can give: a
/// command that finds no row or no site in the answer says something else.
#[tokio::test]
async fn an_error_sent_as_a_success_is_still_an_error() {
    let german = json!({"lang": "de-DE", "value": "Zugriff verweigert."});
    let denied = "-2147024891, System.UnauthorizedAccessException";
    // SharePoint's two forms, for a row.
    for failure in [
        json!({"error": {"code": denied, "message": german}}),
        json!({"odata.error": {"code": denied, "message": german}}),
        json!({"odata.error": {"code": denied}}),
    ] {
        let harness = Harness::signed_in(Access::Read).await;
        mount_list(&harness).await;
        harness.json(TENANT, ROW, failure.clone()).await;
        let args = ["item", "get", SITE, "Papers", "7", "--json"];
        let run = harness.run(&args).await.expect(1).json();
        assert!(run.get("results").is_none(), "{failure}: {run:#}");
        assert_eq!(run["error"]["code"], "AccessDenied", "{failure}: {run:#}");
        assert_eq!(run["error"]["status"], 200, "{failure}: {run:#}");
        let message = run["error"]["message"].as_str().unwrap();
        assert!(message.contains("-2147024891"), "{failure}: {message}");
    }
    // Graph's form, for a list of sites and for one file.
    let share = format!("/v1.0/shares/{DOCS_SHARE}/driveItem?{ITEM}");
    for failure in [
        json!({"error": {"code": "accessDenied", "message": "Zugriff verweigert."}}),
        json!({"error": {"code": "accessDenied"}}),
    ] {
        for (target, args) in [
            ("/v1.0/sites?search=*", &["site", "list", "--json"][..]),
            (&share, &["file", "get", "/sites/finance/Docs", "--json"]),
        ] {
            let harness = Harness::signed_in(Access::Read).await;
            harness.json(GRAPH, target, failure.clone()).await;
            let run = harness.run(args).await.expect(1).json();
            assert!(run.get("results").is_none(), "{failure}: {run:#}");
            assert_eq!(run["error"]["code"], "accessDenied", "{failure}: {run:#}");
            assert_eq!(run["error"]["status"], 200, "{failure}: {run:#}");
            let message = run["error"]["message"].as_str().unwrap();
            assert!(
                message.contains("code: accessDenied"),
                "{failure}: {message}"
            );
        }
    }
}
