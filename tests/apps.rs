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

/// `doctor`'s answers for one set of permissions, as an administrator's
/// level.
async fn judged(roles: &[&str]) -> impl Fn(&str) -> (String, String) {
    let harness = Harness::new().await;
    mount_tokens(&harness, roles).await;
    mount_root(&harness).await;
    login(&harness, &["--access", "admin-read"]).await.expect(0);
    for host in [TENANT, MY, ADMIN] {
        let me = "/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin";
        harness.json(host, me, json!({"Id": 1})).await;
    }
    let settings = "/v1.0/admin/sharepoint/settings";
    harness
        .on(GRAPH, settings, graph_error(403, "accessDenied"))
        .await;
    let value = harness.run(&["doctor", "--json"]).await.expect(0).json();
    move |name| {
        let checks = value["results"]["checks"].as_array().unwrap();
        let check = checks.iter().find(|check| check["check"] == name).unwrap();
        let text = |key: &str| check[key].as_str().unwrap().to_owned();
        (text("status"), text("evidence"))
    }
}

#[tokio::test]
async fn doctor_does_not_guess_what_an_app_may_do() {
    let all = judged(&["Sites.FullControl.All", "SharePointTenantSettings.Read.All"]).await;
    assert_eq!(all("search").0, "missing");
    assert_eq!(all("site list").0, "have");
    assert_eq!(all("admin site list").0, "have", "through Graph");
    // An app with this permission did all of it (Observed).
    assert_eq!(all("admin site get").0, "have");
    assert_eq!(all("admin app-grant list").0, "have");
    assert!(all("admin site get").1.contains("holds the permission"));
    assert!(all("read settings").1.contains("does hold"));

    let selected = judged(&["Sites.Selected"]).await;
    assert_eq!(selected("site list").0, "missing");
    assert_eq!(selected("admin site list").0, "missing");
    // With full control of one site it can give other apps a role there.
    assert_eq!(selected("admin app-grant list").0, "unknown");
    let (status, evidence) = selected("admin site get");
    assert_eq!(status, "missing");
    assert!(evidence.contains("Sites.FullControl.All"), "{evidence}");

    // Neither every site nor selected ones, whatever the site says.
    let reader = judged(&["Sites.Read.All"]).await;
    assert_eq!(reader("admin app-grant list").0, "missing");

    // The token names no permission.
    let silent = judged(&[]).await;
    for command in ["site list", "admin site list", "admin site get"] {
        let (status, evidence) = silent(command);
        assert_eq!(status, "unknown", "{command}");
        assert!(evidence.contains("does not show"), "{evidence}");
    }
}

#[tokio::test]
async fn an_app_lists_the_sites_through_graph() {
    let id = |number: usize| {
        format!(
            "{TENANT},00000000-0000-4000-8000-{number:012},00000000-0000-4000-8000-{:012}",
            number + 10
        )
    };
    let site = |number: usize| {
        json!({"id": id(number), "name": "Finance", "isPersonalSite": false,
               "webUrl": format!("https://{TENANT}/sites/{number}")})
    };
    let mut marked = site(3);
    marked["isPersonalSite"] = true.into();
    // Without the mark, its host tells what it is.
    let unmarked = json!({"id": id(4), "webUrl": format!("https://{MY}/personal/sam")});
    let all = "/v1.0/sites/getAllSites";
    let second = "/v1.0/sites/oneDrive.getAllSites?$skiptoken=2";
    let ready = async |first: Value, next: Option<wiremock::ResponseTemplate>| {
        let harness = Harness::new().await;
        mount_tokens(&harness, &["Sites.Read.All"]).await;
        mount_root(&harness).await;
        // The level for reading is enough.
        login(&harness, &[]).await.expect(0);
        harness.json(GRAPH, all, first).await;
        if let Some(next) = next {
            harness.on(GRAPH, second, next).await;
        }
        harness
    };
    let link = format!("https://{GRAPH}{second}");
    let first = json!({"value": [site(1), marked], "@odata.nextLink": link});
    let rest = || json_response(200, json!({"value": [site(2), unmarked]}));
    let list = ["admin", "site", "list", "--json"];

    let harness = ready(first.clone(), Some(rest())).await;
    let value = harness.run(&list).await.expect(0).json();
    assert_eq!(value["count"], 2);
    let one = &value["results"][0];
    assert_eq!(one["id"], "00000000-0000-4000-8000-000000000001");
    assert_eq!(one["webId"], "00000000-0000-4000-8000-000000000011");
    assert_eq!(one["title"], "Finance");
    assert_eq!(value["outcome"]["complete"], Value::Null);
    assert!(harness.asked(ADMIN).await.is_empty());

    let with = [&list[..], &["--with-onedrive"]].concat();
    let run = harness.run(&with);
    let value = run.await.expect(0).json();
    assert_eq!(value["count"], 4);
    assert_eq!(value["results"][3]["personal"], true);
    let note = value["outcome"]["note"].as_str().unwrap();
    assert!(note.contains("made a short while ago"), "{note}");

    // Graph knows no template, so that needs the administration.
    let asked = harness.asked(GRAPH).await.len();
    let chosen = [&list[..], &["--template", "GROUP#0"]].concat();
    let error = harness.run(&chosen).await.expect(1).json();
    assert_eq!(error["error"]["code"], "AccessLevelTooLow");
    assert_eq!(harness.asked(GRAPH).await.len(), asked);
    let harness = Harness::new().await;
    mount_tokens(&harness, &["Sites.FullControl.All"]).await;
    mount_root(&harness).await;
    login(&harness, &["--access", "admin-read"]).await.expect(0);
    let made = json!([
        {"Url": format!("https://{TENANT}/sites/1"), "Template": "GROUP#0"},
        {"Url": format!("https://{TENANT}/sites/2"), "Template": "STS#3"},
    ]);
    harness
        .on_sites(&all_sites(false, "0"), sites_page(made, Value::Null))
        .await;
    let value = harness.run(&chosen).await.expect(0).json();
    assert_eq!(value["count"], 1);

    // What is not whole is not passed off as whole.
    let elsewhere = format!("https://{GRAPH}/v1.0/sites?$skiptoken=2");
    let refused = graph_error(403, "accessDenied");
    for (first, next, says) in [
        (first, Some(refused), "403"),
        (
            json!({"value": [site(1)], "@odata.nextLink": elsewhere}),
            None,
            "another list",
        ),
        (
            json!({"value": [site(1), {"id": id(5)}]}),
            None,
            "no address",
        ),
        (
            json!({"value": [site(1), {"id": id(5), "webUrl": "sites/5"}]}),
            None,
            "are a OneDrive",
        ),
        (json!({"value": []}), None, "no site at all"),
    ] {
        let harness = ready(first, next).await;
        let value = harness.run(&list).await.expect(4).json();
        assert_eq!(value["outcome"]["complete"], false);
        let reasons = value["outcome"]["reasons"].to_string();
        assert!(reasons.contains(says), "{reasons}");
    }

    // An app that may not read the root site knows no host, and needs none. A
    // path that spo cannot read does not hide whose site it is.
    let harness = Harness::new().await;
    mount_tokens(&harness, &["Sites.Read.All"]).await;
    harness
        .on(GRAPH, ROOT_SITE, graph_error(403, "accessDenied"))
        .await;
    login(&harness, &[]).await.expect(0);
    let odd = json!({"id": id(5), "webUrl": format!("https://{MY}/personal/%ff")});
    harness
        .json(GRAPH, all, json!({"value": [site(1), odd]}))
        .await;
    assert_eq!(harness.run(&list).await.expect(0).json()["count"], 1);
    let run = harness.run(&with).await.expect(0);
    assert_eq!(run.json()["results"][1]["personal"], true);

    // A refusal names what Graph wants, and nothing of the administration.
    let harness = Harness::new().await;
    mount_tokens(&harness, &["Files.Read.All"]).await;
    mount_root(&harness).await;
    login(&harness, &[]).await.expect(0);
    harness
        .on(GRAPH, all, graph_error(403, "accessDenied"))
        .await;
    let run = harness.run(&["admin", "site", "list"]).await.expect(1);
    assert!(run.stderr().contains("Sites.Read.All"), "{}", run.stderr());
    assert!(!run.stderr().contains("FullControl"), "{}", run.stderr());
}

#[tokio::test]
async fn a_refused_app_is_told_of_permissions_and_not_of_roles() {
    for (roles, says, not) in [
        (vec!["Files.Read.All"], "Sites.FullControl.All", "role"),
        (vec!["Sites.Selected"], "Sites.FullControl.All", "role"),
        (vec!["Sites.FullControl.All"], "workload", "does not hold"),
    ] {
        let harness = Harness::new().await;
        mount_tokens(&harness, &roles).await;
        mount_root(&harness).await;
        login(&harness, &["--access", "admin-read"]).await.expect(0);
        harness
            .on_sites(
                &bin_of_sites("0"),
                sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException"),
            )
            .await;
        let run = harness.run(&["admin", "deleted-site", "list"]).await;
        let run = run.expect(1);
        assert!(run.stderr().contains(says), "{}", run.stderr());
        assert!(!run.stderr().contains(not), "{}", run.stderr());
    }
}

/// A person whose name is that of the app, in a token without an object id.
#[tokio::test]
async fn a_person_and_an_app_cannot_take_each_others_place() {
    let person = Harness::new().await;
    person.store_credential(&ms_spo_cli::token::Credential {
        email: APP.into(),
        tid: TENANT_ID.into(),
        oid: String::new(),
        client_id: CLIENT_ID.into(),
        tenant_id: TENANT_ID.into(),
        hosts: None,
        access: ms_spo_cli::token::Access::Read,
        refresh_token: ms_spo_cli::token::SecretString::new("canary-refresh-0001"),
        certificate: None,
        tokens: std::collections::BTreeMap::new(),
        sign_in: "sign-in-0001".into(),
    });
    mount_tokens(&person, &["Sites.Read.All"]).await;
    mount_root(&person).await;
    let run = login(&person, &[]).await.expect(1);
    assert!(
        run.stderr().contains("another identity"),
        "{}",
        run.stderr()
    );
    assert!(person.stored(APP).unwrap().get("certificate").is_none());
}
