//! An app that signs in as itself, with a certificate (`docs/SPEC.md`
//! section 5.3).

mod support;

use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};
use support::*;
use wiremock::matchers::{method, path};
use wiremock::Mock;

const APP: &str = "app-00000000-0000-4000-8000-000000000001";
const SITES: &str = "/v1.0/sites?search=*";

/// The made-up certificate with its key, as private as the real one has to
/// be.
fn certificate(harness: &Harness) -> PathBuf {
    let file = harness.file("app.pem");
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/auth/made-up-app.pem"
        ),
        &file,
    )
    .unwrap();
    open_to(&file, 0o600);
    file
}

fn open_to(file: &PathBuf, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = (file, mode);
}

/// Hands out tokens with these permissions in them, one for each host.
async fn mount_tokens(harness: &Harness, roles: &[&str]) {
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(json!({ "roles": roles }).to_string());
    for (host, name) in [
        (GRAPH, "graph"),
        (TENANT, "tenant"),
        (MY, "my"),
        (ADMIN, "admin"),
    ] {
        Mock::given(method("POST"))
            .and(path(token_path("token")))
            .and(Form::new(&[
                ("grant_type", "client_credentials"),
                ("client_id", CLIENT_ID),
                (
                    "client_assertion_type",
                    "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
                ),
                ("scope", &format!("https://{host}/.default")),
            ]))
            .respond_with(json_response(
                200,
                json!({"token_type": "Bearer", "expires_in": 3599,
                       "access_token": format!("canary-{name}-access.{payload}.x")}),
            ))
            .mount(&harness.identity)
            .await;
    }
}

async fn login(harness: &Harness, extra: &[&str]) -> Run {
    let file = certificate(harness);
    let mut args = vec![
        "auth",
        "login",
        "--no-input",
        "--client-id",
        CLIENT_ID,
        "--tenant-id",
        TENANT_ID,
        "--certificate",
        file.to_str().unwrap(),
    ];
    args.extend_from_slice(extra);
    harness.run(&args).await
}

async fn mount_root(harness: &Harness) {
    let root = json!({"id": "root", "webUrl": format!("https://{TENANT}"),
                      "siteCollection": {"hostname": TENANT}});
    harness.json(GRAPH, ROOT_SITE, root).await;
}

/// The assertions that were sent, without their signatures.
async fn assertions(harness: &Harness) -> Vec<Value> {
    let requests = harness.identity.received_requests().await.unwrap();
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    requests
        .iter()
        .map(|request| {
            let form = form_of(request);
            assert!(!form.iter().any(|(name, _)| name == "client_secret"));
            let (_, jwt) = form
                .iter()
                .find(|(name, _)| name == "client_assertion")
                .unwrap();
            let claims = engine.decode(jwt.split('.').nth(1).unwrap()).unwrap();
            serde_json::from_slice(&claims).unwrap()
        })
        .collect()
}

#[tokio::test]
async fn an_app_signs_in_with_its_certificate_and_renews_without_a_person() {
    let harness = Harness::new().await;
    mount_tokens(&harness, &["Sites.Read.All"]).await;
    mount_root(&harness).await;
    let result = login(&harness, &["--json"]).await.expect(0).json()["results"].clone();
    assert_eq!(result["account"], APP);
    assert_eq!(result["signIn"], "app");
    assert_eq!(result["tokens"].as_array().unwrap().len(), 3);
    assert_eq!(result["tokens"][0]["scope"], "Sites.Read.All");

    // The path is stored, and nothing of the key.
    let stored = harness.stored(APP).unwrap();
    let file = harness.file("app.pem");
    assert_eq!(stored["certificate"], file.to_str().unwrap());
    let pem = std::fs::read_to_string(&file).unwrap();
    assert!(!stored.to_string().contains(pem.lines().nth(3).unwrap()));
    assert!(harness.account_file(APP).exists());

    let sent = assertions(&harness).await;
    assert_eq!(sent.len(), 3);
    assert_ne!(sent[0]["jti"], sent[1]["jti"]);
    assert_eq!(sent[0]["iss"], CLIENT_ID);
    assert!(sent[0]["aud"]
        .as_str()
        .unwrap()
        .ends_with(&token_path("token")));

    // The token serves until it expires, and then the certificate does.
    harness.json(GRAPH, SITES, json!({"value": []})).await;
    harness.run(&["site", "list", "--json"]).await.expect(0);
    assert_eq!(assertions(&harness).await.len(), 3);
    harness.clock.advance(Duration::from_secs(4_000));
    harness.run(&["site", "list", "--json"]).await.expect(0);
    assert_eq!(assertions(&harness).await.len(), 4);
    harness.run(&["auth", "refresh"]).await.expect(0);

    // Without the file there is no new token, and the error says why.
    std::fs::remove_file(&file).unwrap();
    harness.clock.advance(Duration::from_secs(4_000));
    let run = harness.run(&["site", "list"]).await.expect(1);
    assert!(run.stderr().contains("app.pem"), "{}", run.stderr());
    let run = harness.run(&["auth", "logout"]).await.expect(0);
    assert!(harness.store.keys().is_empty(), "{}", run.stderr());
}

#[tokio::test]
async fn a_certificate_that_is_not_accepted_stores_nothing() {
    let harness = Harness::new().await;
    Mock::given(method("POST"))
        .and(path(token_path("token")))
        .respond_with(json_response(
            401,
            json!({"error": "invalid_client", "error_codes": [700_027],
                   "error_description": "AADSTS700027: Zertifikat nicht registriert."}),
        ))
        .mount(&harness.identity)
        .await;
    let error = login(&harness, &["--json"]).await.expect(1).json()["error"].clone();
    let message = error["message"].as_str().unwrap();
    assert_eq!(error["code"], "invalid_client");
    assert!(message.contains("does not accept this certificate"));
    assert!(harness.store.keys().is_empty());

    // What is wrong here is told before anything is sent.
    let harness = Harness::new().await;
    login(&harness, &["--browser"]).await.expect(1);
    let file = certificate(&harness);
    let args = |file: &'static str| ["auth", "login", "--certificate", file];
    harness.run(&args("missing.pem")).await.expect(1);
    #[cfg(unix)]
    {
        open_to(&file, 0o644);
        let mut args = args("").to_vec();
        args[3] = file.to_str().unwrap();
        let run = harness.run(&args).await.expect(1);
        assert!(run.stderr().contains("chmod 600"), "{}", run.stderr());
    }
    let _ = file;
    let asked = harness.identity.received_requests().await.unwrap();
    assert!(asked.is_empty());
}

#[tokio::test]
async fn an_app_is_judged_by_its_own_permissions() {
    let harness = Harness::new().await;
    mount_tokens(&harness, &["Sites.Selected"]).await;
    // An app for selected sites may not read the root site, so its host has
    // to be given.
    harness
        .on(GRAPH, ROOT_SITE, graph_error(403, "accessDenied"))
        .await;
    login(
        &harness,
        &["--tenant-host", TENANT, "--access", "admin-read"],
    )
    .await
    .expect(0);
    for host in [TENANT, MY, ADMIN] {
        harness
            .json(
                host,
                "/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin",
                json!({"Id": 1}),
            )
            .await;
    }
    harness
        .on(
            GRAPH,
            "/v1.0/admin/sharepoint/settings",
            graph_error(403, "accessDenied"),
        )
        .await;
    let value = harness.run(&["doctor", "--json"]).await.expect(0).json();
    assert_eq!(value["results"]["signIn"], "app");
    let status = |name: &str| {
        let checks = value["results"]["checks"].as_array().unwrap();
        let check = checks.iter().find(|check| check["check"] == name).unwrap();
        check["status"].clone()
    };
    // Which sites were selected cannot be asked.
    assert_eq!(status("file list"), "unknown");
    assert_eq!(status("admin settings get"), "missing");

    let run = harness.run(&["search", "budget"]).await.expect(1);
    assert!(run.stderr().contains("as a person"), "{}", run.stderr());
}
