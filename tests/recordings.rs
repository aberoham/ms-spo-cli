//! Plays back real conversations with SharePoint Online and Microsoft Graph.
//!
//! `tests/live/run.py` recorded them with the released `spo` on a tenant made for tests, and
//! `tests/live/clean.py` replaced every name and id. Here each command runs again, against mock hosts that
//! answer as Microsoft did. It has to send the same requests, print the same result and end with the same
//! exit code. So a change to `spo` that SharePoint would answer in another way shows up without a tenant.

mod support;

use std::path::Path;
use std::sync::{Arc, Mutex};

use base64::Engine;
use ms_spo_cli::hosts::Resource;
use ms_spo_cli::redact::Redactor;
use ms_spo_cli::token::{Access, Credential, SecretString};
use serde_json::Value;
use support::*;
use wiremock::matchers::method;
use wiremock::{Mock, Request, ResponseTemplate};

/// What a part of a recorded message holds, as bytes.
fn bytes(part: &Value) -> Vec<u8> {
    match (&part["json"], &part["base64"]) {
        (Value::Null, Value::Null) => Vec::new(),
        (Value::Null, text) => base64::engine::general_purpose::STANDARD
            .decode(text.as_str().unwrap())
            .unwrap(),
        (json, _) => json.to_string().into_bytes(),
    }
}

/// The headers that change what a request does. They have to be as recorded,
/// and absent where they were absent.
const HEADERS: [&str; 4] = ["content-type", "if-match", "content-range", "x-http-method"];

const IDENTITY: &str = "login.microsoftonline.com";

/// The numbers of the exchanges that took place, in the order of all hosts.
type Log = Arc<Mutex<Vec<usize>>>;

/// Answers this exchange once, for exactly the request that was recorded.
/// It writes its number to `log` when it does.
async fn mount(harness: &Harness, number: usize, exchange: &Value, log: &Log) {
    let text = |name: &str| exchange[name].as_str().unwrap().to_owned();
    let (verb, host, target) = (text("method"), text("host"), text("target"));
    if verb != "GET" && host != IDENTITY {
        // Each exchange is answered once, a read too, and with the body
        // that was recorded. Only the bytes of a file are not compared here:
        // the mock below does that.
        let body = match &exchange["request"]["json"] {
            Value::Null => match String::from_utf8(bytes(&exchange["request"])) {
                Ok(text) if text.is_empty() => Sent::Nothing,
                Ok(text) => Sent::Text(text),
                Err(_) => Sent::Anything,
            },
            json => Sent::Json(json.clone()),
        };
        harness.expect_write(&host, &verb, &target, body, 1);
    }
    let status = u16::try_from(exchange["status"].as_u64().unwrap()).unwrap();
    let mut answer = ResponseTemplate::new(status);
    let kind = exchange["headers"]["content-type"]
        .as_str()
        .unwrap_or_default();
    answer = answer.set_body_raw(bytes(&exchange["response"]), kind);
    for (name, value) in exchange["headers"].as_object().into_iter().flatten() {
        if name != "content-type" {
            answer = answer.insert_header(name.as_str(), value.as_str().unwrap());
        }
    }
    let (sent_body, sent_headers) = (
        exchange["request"].clone(),
        exchange["requestHeaders"].clone(),
    );
    let log = Arc::clone(log);
    Mock::given(method(verb.as_str()))
        .and(Exactly(target.clone()))
        .and(move |request: &Request| {
            let same_body = match &sent_body["json"] {
                // The proof that the app sends is new each time.
                Value::Null if sent_body["form"].is_object() => {
                    let form = form_of(request);
                    let fields = sent_body["form"].as_object().unwrap();
                    form.iter().any(|(name, _)| name == "client_assertion")
                        && form.len() == fields.len() + 1
                        && fields.iter().all(|(name, value)| {
                            form.iter().any(|(key, text)| key == name && text == value)
                        })
                }
                Value::Null => request.body == bytes(&sent_body),
                json => serde_json::from_slice::<Value>(&request.body).is_ok_and(|it| it == *json),
            };
            same_body
                && HEADERS.iter().all(|name| {
                    let found = request.headers.get_all(*name).iter();
                    found.eq(sent_headers[*name].as_str())
                })
        })
        .respond_with(move |_: &Request| {
            log.lock().unwrap().push(number);
            answer.clone()
        })
        .up_to_n_times(1)
        .named(format!("{verb} {host}{target}"))
        .mount(if host == IDENTITY {
            &harness.identity
        } else {
            harness.server(&host)
        })
        .await;
}

/// The steps that were recorded before a removal was read back by asking for
/// the one thing that was removed: the recording, the number of the step, and
/// the host and the whole address of what `spo` now asks besides, with the
/// ids that the step's own exchanges have. Nothing is made up for the answer:
/// the question gets `NOT_RECORDED`, which is no answer of SharePoint or
/// Microsoft Graph, so the step ends `unverified` with exit code 4, as it
/// does whenever that question does not tell. Everything else in the step is
/// still played back as it was recorded.
///
/// These run as a person. What the question is answered with for an app is
/// in the recordings; for a person nobody has seen it.
///
/// **Each of these steps is to be recorded again** (`tests/live/README.md`),
/// and then taken out of this table: a step that has the exchange fails here
/// until it is.
const AWAITED: &[(&str, usize, &str, &str)] = &[
    // `group member remove`: the one member.
    (
        "groups",
        8,
        TENANT,
        "/sites/spo-live/_api/web/sitegroups(4)/users/getbyid(10)\
         ?$select=Id,Title,Email,LoginName,PrincipalType,IsSiteAdmin",
    ),
    (
        "guest",
        7,
        TENANT,
        "/sites/spo-live/_api/web/sitegroups(4)/users/getbyid(34)\
         ?$select=Id,Title,Email,LoginName,PrincipalType,IsSiteAdmin",
    ),
    // `admin site admin remove`: who has the login name at the site.
    (
        "person",
        8,
        TENANT,
        "/sites/spo-live-made/_api/web/siteusers\
         ?$select=Id,Title,Email,LoginName,PrincipalType,IsSiteAdmin\
         &$filter=LoginName%20eq%20%27i%3A0%23.f%7Cmembership%7Ckim.akers%40contoso.example%27",
    ),
    (
        "person",
        50,
        TENANT,
        "/sites/spo-closed/_api/web/siteusers\
         ?$select=Id,Title,Email,LoginName,PrincipalType,IsSiteAdmin\
         &$filter=LoginName%20eq%20%27i%3A0%23.f%7Cmembership%7Calex.wilber%40contoso.example%27",
    ),
    // `admin app-grant remove`: the permission, by its id.
    (
        "person",
        15,
        GRAPH,
        "/v1.0/sites/contoso.sharepoint.com%2C00000000-0000-4000-8000-00000000000d\
         %2C00000000-0000-4000-8000-00000000001d/permissions/\
         aTowaS50fG1zLnNwLmV4dHwwMDAwMDAwMC0wMDAwLTQwMDAtODAwMC0wMDAwMDAwMDAwMWVAMDAwMDAwMDAt\
         MDAwMC00MDAwLTgwMDAtMDAwMDAwMDAwMDAy",
    ),
];

/// The status for a question that no recording has an answer to. Neither
/// service sends it.
const NOT_RECORDED: u16 = 418;

/// Gives `NOT_RECORDED` to a `GET` of exactly `address` on `host`, after
/// every recorded exchange. It notes how many exchanges had taken place when
/// it came. The same address on another host, or another address, is a
/// request that nothing is mounted for, and fails the run.
async fn mount_awaited(
    harness: &Harness,
    host: &str,
    address: &'static str,
    log: &Log,
    came: &Log,
) {
    let (log, came) = (Arc::clone(log), Arc::clone(came));
    Mock::given(method("GET"))
        .and(move |request: &Request| sent(request) == address)
        .respond_with(move |_: &Request| {
            came.lock().unwrap().push(log.lock().unwrap().len());
            let error = serde_json::json!({"code": "notRecorded", "message": "not recorded"});
            json_response(NOT_RECORDED, serde_json::json!({ "error": error }))
        })
        // After what was recorded.
        .with_priority(100)
        .mount(harness.server(host))
        .await;
}

/// Checks that the hosts got the recorded requests, no more and no fewer, in
/// the recorded order, and `besides` as many that are not recorded. So a write that is sent twice fails, and so does a
/// check that is left out or comes only after the write. With `fewer`,
/// requests may be missing. Returns the exchanges that took place.
async fn in_order(
    harness: &Harness,
    all: &[Value],
    log: &Log,
    fewer: bool,
    besides: usize,
) -> Vec<Value> {
    let name = |at: &usize| {
        let part = |key: &str| all[*at][key].as_str().unwrap();
        format!("{} {}{}", part("method"), part("host"), part("target"))
    };
    let took_place = log.lock().unwrap().clone();
    let mut received = harness.identity.received_requests().await.unwrap().len();
    for host in [GRAPH, TENANT, MY, ADMIN] {
        received += harness.asked(host).await.len();
    }
    assert_eq!(
        received,
        took_place.len() + besides,
        "a request that is not recorded"
    );
    if !fewer {
        let recorded: Vec<_> = (0..all.len()).map(|at| name(&at)).collect();
        assert_eq!(took_place.iter().map(name).collect::<Vec<_>>(), recorded);
    }
    assert!(took_place.is_sorted(), "another order: {took_place:?}");
    took_place.iter().map(|at| all[*at].clone()).collect()
}

/// The parts that differ from run to run although nothing changed: a plan's
/// digest and version cover ids, and an error quotes ids and dates.
fn comparable(value: &Value) -> Value {
    match value {
        Value::Object(map) => map
            .iter()
            .map(|(key, item)| {
                let item = match item.as_str() {
                    Some(_) if matches!(key.as_str(), "digest" | "version" | "expiresAt") => {
                        "text".into()
                    }
                    Some(text) if matches!(key.as_str(), "message" | "evidence") => {
                        let ends = ["correlation id: ", "date: "].map(|part| text.find(part));
                        let end = ends.into_iter().flatten().min().unwrap_or(text.len());
                        text[..end].trim_end_matches([' ', ';', '(']).into()
                    }
                    _ => comparable(item),
                };
                (key.clone(), item)
            })
            .collect(),
        Value::Array(items) => items.iter().map(comparable).collect(),
        Value::String(text) => without_details(text).into(),
        other => other.clone(),
    }
}

/// A reason quotes an error in brackets, and goes on after it.
fn without_details(text: &str) -> String {
    let Some(start) = ["; correlation id: ", "; date: "]
        .into_iter()
        .filter_map(|part| text.find(part))
        .min()
    else {
        return text.to_owned();
    };
    let end = text[start..].find(')').map_or(text.len(), |at| start + at);
    format!("{}{}", &text[..start], without_details(&text[end..]))
}

/// A Global Reader in the recordings.
const KIM: &str = "kim.akers@contoso.example";

/// Signs in as an app with a certificate, and not as Alex.
fn as_app(harness: &Harness, account: &str, scope: &str, graph_scope: &str) {
    let made_up = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/auth/made-up-app.pem"
    );
    std::fs::copy(made_up, harness.file("app.pem")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let private = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(harness.file("app.pem"), private).unwrap();
    }
    let store = harness.store.as_ref();
    let stored = Credential::load(store, ALEX, &Redactor::new()).unwrap();
    let mut credential = stored.unwrap();
    credential.email = account.to_owned();
    credential.client_id = account.trim_start_matches("app-").to_owned();
    credential.oid = account.to_owned();
    credential.refresh_token = SecretString::new("");
    credential.certificate = Some(harness.file("app.pem").to_str().unwrap().to_owned());
    for (resource, token) in &mut credential.tokens {
        token.scope = match resource {
            Resource::Graph => graph_scope.to_owned(),
            _ => scope.to_owned(),
        };
    }
    harness.store_credential(&credential);
}

/// With `SPO_UPDATE_RECORDINGS=output` a recording takes on what `spo` prints
/// now. With `requests` it also loses the exchanges that `spo` no longer asks
/// for: be sure that none of them was a check before a write. What Microsoft
/// answered never changes that way. Read the difference before you commit it.
async fn play(name: &str) {
    let (update, fewer) = match std::env::var("SPO_UPDATE_RECORDINGS").as_deref() {
        Err(_) => (false, false),
        Ok("output") => (true, false),
        Ok("requests") => (true, true),
        Ok(other) => panic!("SPO_UPDATE_RECORDINGS is output or requests, not {other}"),
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/recordings")
        .join(format!("{name}.json"));
    let mut steps: Vec<Value> = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    // `{digest}` is that of the plan which the step before showed. It covers
    // ids, so it is not the recorded one.
    let mut digest = String::new();
    for (number, step) in steps.iter_mut().enumerate() {
        let account = step["account"].as_str().unwrap();
        // Kim is the one who may only look.
        let reads = account == KIM;
        let access = if reads {
            Access::AdminRead
        } else {
            Access::Admin
        };
        let harness = Harness::signed_in(access).await;
        if account.starts_with("app-") {
            let scope = step["scope"].as_str().unwrap_or("Sites.FullControl.All");
            let graph_scope = step["graphScope"].as_str().unwrap_or(scope);
            as_app(&harness, account, scope, graph_scope);
        } else if reads {
            let stored = Credential::load(harness.store.as_ref(), ALEX, &Redactor::new());
            let mut credential = stored.unwrap().unwrap();
            credential.email = account.to_owned();
            harness.store_credential(&credential);
        } else {
            assert_eq!(account, ALEX, "only Alex, Kim and apps can be played back");
        }
        let exchanges = step["exchanges"].as_array().unwrap().clone();
        let log = Log::default();
        for (number, exchange) in exchanges.iter().enumerate() {
            mount(&harness, number, exchange, &log).await;
        }
        let awaited = AWAITED
            .iter()
            .find(|(recording, at, ..)| *recording == name && *at == number + 1)
            .map(|(.., host, address)| (*host, *address));
        let came = Log::default();
        if let Some((host, address)) = awaited {
            let recorded = exchanges
                .iter()
                .any(|exchange| exchange["method"] == "GET" && exchange["target"] == address);
            assert!(
                !recorded,
                "{name}, step {}: the question is recorded now. Take the step out of AWAITED",
                number + 1
            );
            mount_awaited(&harness, host, address, &log, &came).await;
        }
        let here = harness.root.path().to_str().unwrap().to_owned();
        for (file, text) in step["files"].as_object().unwrap() {
            std::fs::write(harness.file(file), text.as_str().unwrap()).unwrap();
        }
        let args: Vec<String> = step["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arg| {
                let arg = arg.as_str().unwrap();
                arg.replace("{tmp}", &here).replace("{digest}", &digest)
            })
            .collect();
        let shown = format!("{name}, step {}: spo {}", number + 1, step["args"]);
        println!("{shown}");
        let run = harness
            .run(&args.iter().map(String::as_str).collect::<Vec<_>>())
            .await;
        // JSON writes the backslashes of a path on Windows twice.
        let printed = run
            .stdout()
            .replace(&here.replace('\\', "\\\\"), "{tmp}")
            .replace(&here, "{tmp}")
            // As Windows writes a file below it.
            .replace("{tmp}\\\\", "{tmp}/");
        let result = match printed.trim() {
            "" => Value::Null,
            text => serde_json::from_str(text).unwrap(),
        };
        digest = result["results"]["plan"]["digest"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let besides = came.lock().unwrap().clone();
        if awaited.is_some() {
            // Asked once, after everything that was recorded, and the
            // command says that it does not know.
            assert_eq!(besides, [exchanges.len()], "{shown}\n{printed}");
            assert_eq!(result["results"]["check"], "unverified", "{shown}");
            assert_eq!(run.code(), 4, "{shown}");
        }
        let asked = in_order(&harness, &exchanges, &log, fewer, besides.len()).await;
        if update {
            step["exchanges"] = asked.into();
            step["exit"] = run.code().into();
            step["stdout"] = result;
            continue;
        }
        assert_eq!(
            run.code(),
            step["exit"],
            "{shown}\n{printed}{}",
            run.stderr()
        );
        assert_same(&comparable(&result), &comparable(&step["stdout"]), &shown);
    }
    if update {
        let mut text = Vec::new();
        let indent = serde_json::ser::PrettyFormatter::with_indent(b" ");
        let mut out = serde_json::Serializer::with_formatter(&mut text, indent);
        serde::Serialize::serialize(&steps, &mut out).unwrap();
        text.push(b'\n');
        std::fs::write(path, text).unwrap();
    }
}

fn assert_same(printed: &Value, recorded: &Value, shown: &str) {
    assert!(
        printed == recorded,
        "{shown}\nprinted now: {printed:#}\nrecorded: {recorded:#}"
    );
}

#[tokio::test]
async fn files_and_folders() {
    play("files").await;
}

#[tokio::test]
async fn members_of_a_group() {
    play("groups").await;
}

#[tokio::test]
async fn permissions_of_their_own() {
    play("access").await;
}

#[tokio::test]
async fn sharing_links() {
    play("links").await;
}

#[tokio::test]
async fn rows_with_every_type_of_column() {
    play("rows").await;
}

#[tokio::test]
async fn sites_and_who_may_open_them() {
    play("reading").await;
}

#[tokio::test]
async fn what_an_administrator_reads() {
    play("administration").await;
}

#[tokio::test]
async fn a_private_channel() {
    play("channel").await;
}

#[tokio::test]
async fn sites_that_are_locked() {
    play("locked").await;
}

#[tokio::test]
async fn a_guest() {
    play("guest").await;
}

#[tokio::test]
async fn columns_of_a_file() {
    play("columns").await;
}

#[tokio::test]
async fn a_list_of_old_versions() {
    play("version_report").await;
}

#[tokio::test]
async fn a_recycle_bin_emptied() {
    play("empty_bin").await;
}

#[tokio::test]
async fn an_administrator_whose_account_is_gone() {
    play("gone_admin").await;
}

#[tokio::test]
async fn old_versions_deleted_for_good() {
    play("version_trim").await;
}

#[tokio::test]
async fn what_people_outside_can_open() {
    play("outside").await;
}

#[tokio::test]
async fn a_global_reader() {
    play("reader").await;
}

#[tokio::test]
async fn links_that_a_file_names() {
    play("listed_links").await;
}

#[tokio::test]
async fn links_for_guests_that_are_read_together() {
    play("outside_people").await;
}

#[tokio::test]
async fn an_app_signs_in() {
    play("sign_in").await;
}

#[tokio::test]
async fn a_row_with_permissions_of_its_own() {
    play("row_access").await;
}

#[tokio::test]
async fn how_many_old_versions_a_library_keeps() {
    play("version_limit").await;
}

#[tokio::test]
async fn what_an_administrator_changes() {
    play("tenant").await;
}

#[tokio::test]
async fn settings_of_the_tenant() {
    play("settings").await;
}

#[tokio::test]
async fn an_app_for_selected_sites() {
    play("limited").await;
}

#[tokio::test]
async fn an_app_with_a_certificate() {
    play("app").await;
}

/// The same, and a site that opens only once `--me` has been used.
#[tokio::test]
async fn an_administrator_who_is_signed_in() {
    play("person").await;
}

/// Without an order by date, in which the same tenant found nothing.
#[tokio::test]
async fn what_the_search_finds() {
    play("search").await;
}

/// A refusal with HTTP 500: a row is not kept, and a file is there all the
/// same.
#[tokio::test]
async fn a_list_and_a_library_with_a_rule_of_their_own() {
    play("rules").await;
}

#[tokio::test]
async fn a_site_under_teams() {
    play("teams").await;
}

#[tokio::test]
async fn the_sites_that_the_search_finds() {
    play("site_list").await;
}
