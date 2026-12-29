//! Plays back real conversations with SharePoint Online and Microsoft Graph.
//!
//! `tests/live/run.py` recorded them with the released `spo` on a tenant made for tests, and
//! `tests/live/clean.py` replaced every name and id. Here each command runs again, against mock hosts that
//! answer as Microsoft did. It has to send the same requests, print the same result and end with the same
//! exit code. So a change to `spo` that SharePoint would answer in another way shows up without a tenant.

mod support;

use std::path::Path;

use base64::Engine;
use ms_spo_cli::token::Access;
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

/// Answers this exchange once, for exactly the request that was recorded.
///
/// A read that comes twice in a row was sent again, because a connection
/// broke or the answer looked like a passing fault. The second need not come.
async fn mount(harness: &Harness, exchange: &Value, again: bool) {
    let text = |name: &str| exchange[name].as_str().unwrap().to_owned();
    let (verb, host, target) = (text("method"), text("host"), text("target"));
    if verb != "GET" {
        harness
            .writes
            .lock()
            .unwrap()
            .push((host.clone(), target.clone()));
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
    Mock::given(method(verb.as_str()))
        .and(Exactly(target.clone()))
        .and(move |request: &Request| {
            let same_body = match &sent_body["json"] {
                Value::Null => request.body == bytes(&sent_body),
                json => serde_json::from_slice::<Value>(&request.body).is_ok_and(|it| it == *json),
            };
            let headers = sent_headers.as_object().into_iter().flatten();
            same_body
                && headers.into_iter().all(|(name, value)| {
                    let found = request.headers.get(name.as_str());
                    found.is_some_and(|found| found.to_str().ok() == value.as_str())
                })
        })
        .respond_with(answer)
        .up_to_n_times(1)
        .expect(u64::from(!again)..=1)
        .named(format!("{verb} {host}{target}"))
        .mount(harness.server(&host))
        .await;
}

/// The parts that differ from run to run although nothing changed: a plan's
/// digest and version cover ids, and an error quotes ids and dates.
fn comparable(value: &Value) -> Value {
    match value {
        Value::Object(map) => map
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "digest" | "version"))
            .map(|(key, item)| {
                let item = match item.as_str() {
                    Some(text) if key == "message" => {
                        let end = text.find("; correlation id").or(text.find("; date: "));
                        text[..end.unwrap_or(text.len())].into()
                    }
                    _ => comparable(item),
                };
                (key.clone(), item)
            })
            .collect(),
        Value::Array(items) => items.iter().map(comparable).collect(),
        other => other.clone(),
    }
}

/// With `SPO_UPDATE_RECORDINGS=1` a recording takes on what `spo` prints
/// now. What Microsoft answered never changes that way. Read the difference
/// before you commit it.
async fn play(name: &str) {
    let update = std::env::var_os("SPO_UPDATE_RECORDINGS").is_some();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/recordings")
        .join(format!("{name}.json"));
    let mut steps: Vec<Value> = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for (number, step) in steps.iter_mut().enumerate() {
        let harness = Harness::signed_in(Access::Admin).await;
        let exchanges = step["exchanges"].as_array().unwrap();
        for (at, exchange) in exchanges.iter().enumerate() {
            // The administration's reads are a `POST`.
            let read = exchange["method"] == "GET" || exchange["status"] == 500;
            let again = read && at > 0 && exchanges[at - 1] == *exchange;
            mount(&harness, exchange, again).await;
        }
        let here = harness.root.path().to_str().unwrap().to_owned();
        for (file, text) in step["files"].as_object().unwrap() {
            std::fs::write(harness.file(file), text.as_str().unwrap()).unwrap();
        }
        let args: Vec<String> = step["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arg| arg.as_str().unwrap().replace("{tmp}", &here))
            .collect();
        let shown = format!("{name}, step {}: spo {}", number + 1, step["args"]);
        println!("{shown}");
        let run = harness
            .run(&args.iter().map(String::as_str).collect::<Vec<_>>())
            .await;
        let printed = run.stdout().replace(&here, "{tmp}");
        if update {
            step["exit"] = run.code().into();
            step["stdout"] = serde_json::from_str(&printed).unwrap_or_default();
            continue;
        }
        assert_eq!(
            run.code(),
            step["exit"],
            "{shown}\n{printed}{}",
            run.stderr()
        );
        let printed: Value = serde_json::from_str(&printed).unwrap_or_default();
        assert_same(&comparable(&printed), &comparable(&step["stdout"]), &shown);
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
