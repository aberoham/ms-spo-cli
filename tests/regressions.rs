//! One test for each rule of `docs/SPEC.md` section 9.2 that the phases
//! built so far must keep. A rule may not be dropped without editing that
//! table. The harness adds its own checks to every run: no request reaches a
//! host with another host's token, and no secret is printed or left behind.

mod support;

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use ms_spo_cli::auth::IdentityClient;
use ms_spo_cli::hosts::Resource;
use ms_spo_cli::http::HttpClient;
use ms_spo_cli::model::permission::PermissionMask;
use ms_spo_cli::redact::Redactor;
use ms_spo_cli::token::{Access, Credential, SecretString, StoredTokenProvider, TokenProvider};
use serde_json::{json, Value};
use support::*;
use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

const DRIVE: &str = "b!canteen-drive-0001";
const DRIVE_ENCODED: &str = "b%21canteen-drive-0001";

fn share_target(address: &str) -> String {
    format!(
        "/v1.0/shares/{}/driveItem?{ITEM_QUERY}",
        ms_spo_cli::path::share_id(address)
    )
}

fn children_target(item: &str) -> String {
    format!("/v1.0/drives/{DRIVE_ENCODED}/items/{item}/children?{ITEM_QUERY}&$top=200")
}

fn file(id: &str, name: &str, bytes: &[u8]) -> Value {
    json!({
        "id": id,
        "name": name,
        "size": bytes.len(),
        "file": {"mimeType": "application/octet-stream", "hashes": {"quickXorHash": quick_xor(bytes)}},
        "parentReference": {"driveId": DRIVE},
        "webUrl": format!("https://{TENANT}/sites/finance/Docs/{id}"),
        "sharepointIds": {"siteUrl": format!("https://{TENANT}/sites/finance")},
        "lastModifiedDateTime": "2026-01-02T03:04:05Z",
        "lastModifiedBy": {"user": {"displayName": "Sam Rivera"}},
    })
}

fn folder(id: &str, name: &str, children: u64) -> Value {
    json!({
        "id": id,
        "name": name,
        "folder": {"childCount": children},
        "parentReference": {"driveId": DRIVE},
        "webUrl": format!("https://{TENANT}/sites/finance/Docs/{id}"),
        "sharepointIds": {"siteUrl": format!("https://{TENANT}/sites/finance")},
    })
}

fn quick_xor(bytes: &[u8]) -> String {
    let mut hash = ms_spo_cli::transfer::quickxor::QuickXor::default();
    hash.update(bytes);
    hash.finish()
}

const DOCS: &str = "https://contoso.sharepoint.com/sites/finance/Docs";

/// `/sites/finance/Docs` as a folder with id `ROOT`.
async fn mount_docs(harness: &Harness, children: u64) {
    harness
        .json(GRAPH, &share_target(DOCS), folder("ROOT", "Docs", children))
        .await;
}

async fn mount_site(harness: &Harness, path: &str, title: &str) {
    let address = format!("https://{TENANT}{path}");
    harness
        .json(
            GRAPH,
            &format!("/v1.0/sites/{TENANT}:{path}"),
            json!({"id": format!("{TENANT},a,b"), "displayName": title, "webUrl": address}),
        )
        .await;
    harness
        .json(
            TENANT,
            &format!(
                "{path}/_api/web?$select=Id,Title,Url,ServerRelativeUrl,WebTemplate,\
                 Configuration,EffectiveBasePermissions"
            ),
            json!({
                "Title": title, "Url": address, "WebTemplate": "GROUP", "Configuration": 0,
                "EffectiveBasePermissions": {"High": "176", "Low": "138612833"},
            }),
        )
        .await;
    harness
        .json(
            TENANT,
            &format!("{path}/_api/site"),
            json!({"Url": address, "ReadOnly": false, "WriteLocked": false,
                   "GroupId": "00000000-0000-0000-0000-000000000000"}),
        )
        .await;
}

async fn login(harness: &Harness, extra: &[&str]) -> Run {
    let mut args = vec![
        "auth",
        "login",
        "--client-id",
        CLIENT_ID,
        "--tenant-id",
        TENANT_ID,
    ];
    args.extend_from_slice(extra);
    harness.run(&args).await
}

fn root_site() -> Value {
    json!({"id": "root", "webUrl": format!("https://{TENANT}"),
           "siteCollection": {"hostname": TENANT}})
}

#[tokio::test]
async fn r01_a_failed_sign_in_is_a_failure_with_its_code() {
    // The identity platform refuses.
    let harness = Harness::new().await;
    Mock::given(method("POST"))
        .and(Exactly(token_path("devicecode")))
        .respond_with(json_response(
            400,
            json!({"error": "unauthorized_client", "error_codes": [700016],
                   "error_description": "AADSTS700016: Anwendung nicht gefunden."}),
        ))
        .mount(&harness.identity)
        .await;
    let run = login(&harness, &["--json"]).await.expect(1);
    assert_eq!(run.json()["error"]["code"], "unauthorized_client");
    let message = run.json()["error"]["message"].to_string();
    assert!(message.contains("AADSTS700016"), "{message}");
    assert!(message.contains("no app registration"), "{message}");

    // It issues a token that Graph does not accept.
    let harness = Harness::new().await;
    mount_device_code(&harness, &fixture("id-claims-preferred.json")).await;
    harness
        .on(
            GRAPH,
            ROOT_SITE,
            graph_error(401, "InvalidAuthenticationToken"),
        )
        .await;
    let run = login(&harness, &[]).await.expect(1);
    assert!(
        run.stderr().contains("nothing was stored"),
        "{}",
        run.stderr()
    );
    // The same token is not tried twice.
    assert_eq!(harness.asked(GRAPH).await.len(), 1);
    assert!(harness.store.keys().is_empty());
    assert!(!harness.account_file(ALEX).exists());
}

#[tokio::test]
async fn r02_acs_credentials_are_explained() {
    let harness = Harness::new().await;
    let realm_id = format!("{CLIENT_ID}@{TENANT_ID}");
    for args in [
        vec![
            "auth",
            "login",
            "--client-secret",
            "a-pasted-secret",
            "--json",
        ],
        vec!["auth", "login", "--client-secret", "--json"],
        vec!["auth", "login", "--client-id", &realm_id, "--json"],
    ] {
        let run = harness.run(&args).await.expect(1);
        assert_eq!(run.json()["error"]["code"], "AcsNotSupported", "{args:?}");
        assert!(run.stdout().contains("2 April 2026"));
        assert!(!run.stdout().contains("a-pasted-secret"));
    }
    assert!(harness
        .identity
        .received_requests()
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn r03_pending_and_slow_down_are_states() {
    let harness = Harness::new().await;
    Mock::given(method("POST"))
        .and(Exactly(token_path("token")))
        .respond_with(json_response(
            400,
            json!({"error": "slow_down", "error_description": "AADSTS70016: langsamer"}),
        ))
        .up_to_n_times(2)
        .with_priority(1)
        .mount(&harness.identity)
        .await;
    mount_device_code(&harness, &fixture("id-claims-preferred.json")).await;
    mount_redemptions(&harness).await;
    harness.json(GRAPH, ROOT_SITE, root_site()).await;
    let run = login(&harness, &[]).await.expect(0);
    assert!(run.stdout().contains(TENANT), "{}", run.stdout());
    let sleeps = harness.clock.sleeps();
    assert_eq!(sleeps.len(), 4, "{sleeps:?}");
    assert!(
        sleeps[1] > sleeps[0],
        "slow_down lengthens the wait: {sleeps:?}"
    );
    let stored = harness.stored(ALEX).unwrap();
    assert_eq!(stored["tenant_host"], TENANT);
    assert_eq!(stored["access"], "read");
    assert_eq!(
        stored["tokens"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["graph", "my", "tenant"]
    );
}

#[tokio::test]
async fn r04_damaged_saved_state_is_clear_and_can_be_logged_out() {
    use ms_spo_cli::secrets::store_value;
    let without_owner = json!({
        "version": 1, "email": ALEX, "client_id": CLIENT_ID, "tenant_id": TENANT_ID,
        "refresh_token": "canary-refresh-0001",
    });
    for damaged in ["not json", "{}", &without_owner.to_string()] {
        let harness = Harness::signed_in(Access::Read).await;
        store_value(
            harness.store.as_ref(),
            &format!("spo:token:{ALEX}"),
            damaged,
        )
        .unwrap();
        let run = harness.run(&["site", "list"]).await.expect(1);
        assert!(run.stderr().contains("spo auth login"), "{}", run.stderr());
        assert!(harness.asked(GRAPH).await.is_empty());
        harness.run(&["auth", "logout"]).await.expect(0);
        assert!(harness.store.keys().is_empty());
        assert!(!harness.account_file(ALEX).exists());
    }
    // A damaged account file as well, named by its key.
    let harness = Harness::signed_in(Access::Read).await;
    std::fs::write(harness.account_file(ALEX), "not json").unwrap();
    harness
        .run(&["auth", "logout", "--account", ALEX])
        .await
        .expect(0);
    assert!(harness.store.keys().is_empty());
}

/// An id token without an `oid` still signs in, and can sign in again.
#[tokio::test]
async fn r04_the_object_id_claim_is_optional() {
    let harness = Harness::new().await;
    let mut claims = fixture("id-claims-preferred.json");
    claims.as_object_mut().unwrap().remove("oid");
    mount_device_code(&harness, &claims).await;
    mount_redemptions(&harness).await;
    harness.json(GRAPH, ROOT_SITE, root_site()).await;
    login(&harness, &[]).await.expect(0);
    login(&harness, &[]).await.expect(0);
    harness.run(&["auth", "status"]).await.expect(0);
}

#[tokio::test]
async fn r05_token_audience_is_the_host() {
    let harness = Harness::new().await;
    mount_device_code(&harness, &fixture("id-claims-preferred.json")).await;
    mount_redemptions(&harness).await;
    harness.json(GRAPH, ROOT_SITE, root_site()).await;
    login(&harness, &["--access", "admin-read"]).await.expect(0);
    let scopes: Vec<String> = harness
        .identity
        .received_requests()
        .await
        .unwrap()
        .iter()
        .flat_map(form_of)
        .filter(|(key, value)| key == "scope" && value.contains("sharepoint"))
        .map(|(_, value)| value)
        .collect();
    assert_eq!(
        scopes,
        [TENANT, MY, ADMIN].map(|host| format!("https://{host}/.default offline_access"))
    );
    // One command that uses three hosts: the harness checks that each got
    // its own token.
    let current_user = "/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin";
    for host in [TENANT, MY, ADMIN] {
        harness.json(host, current_user, json!({"Id": 1})).await;
    }
    harness
        .json(
            GRAPH,
            "/v1.0/admin/sharepoint/settings",
            json!({"sharingCapability": "disabled"}),
        )
        .await;
    harness.run(&["doctor"]).await.expect(0);
    for host in [TENANT, MY, ADMIN] {
        assert_eq!(harness.asked(host).await, [current_user], "{host}");
    }
}

/// Addresses in answers cannot lead a token, or a download, off the
/// tenant's hosts.
#[tokio::test]
async fn r05_an_address_in_an_answer_never_takes_a_request_elsewhere() {
    let harness = Harness::signed_in(Access::Read).await;
    // `*` is sent as itself.
    harness
        .json(
            GRAPH,
            "/v1.0/sites?search=*",
            json!({"value": [{"displayName": "Finance"}],
                   "@odata.nextLink": format!("https://{FOREIGN}/v1.0/sites?search=*&p=2")}),
        )
        .await;
    let run = harness.run(&["site", "list", "--json"]).await.expect(4);
    assert_eq!(run.json()["count"], 1);
    assert_eq!(run.json()["outcome"]["complete"], false);
    assert!(run.json()["outcome"]["reasons"][0]
        .as_str()
        .unwrap()
        .contains(FOREIGN));

    let address = format!("{DOCS}/a.bin");
    harness
        .json(GRAPH, &share_target(&address), file("F1", "a.bin", b"x"))
        .await;
    harness
        .on(
            GRAPH,
            &format!("/v1.0/drives/{DRIVE_ENCODED}/items/F1/content"),
            ResponseTemplate::new(302)
                .insert_header("location", format!("https://{FOREIGN}/x?t=1").as_str()),
        )
        .await;
    let out = harness.file("a.bin");
    let run = harness
        .run(&[
            "file",
            "download",
            "/sites/finance/Docs/a.bin",
            "--out",
            out.to_str().unwrap(),
            "--json",
        ])
        .await
        .expect(1);
    assert_eq!(run.json()["error"]["code"], "ForeignOrigin");
    assert!(run.stdout().contains(FOREIGN));
    assert!(!out.exists());
}

#[tokio::test]
async fn r06_a_token_that_expires_during_paging_is_renewed() {
    let harness = Harness::signed_in(Access::Read).await;
    let next =
        format!("https://{GRAPH}/v1.0/drives/{DRIVE_ENCODED}/items/ROOT/children?$skiptoken=p2");
    mount_docs(&harness, 2).await;
    harness
        .json(
            GRAPH,
            &children_target("ROOT"),
            json!({"value": [file("A", "a", b"")], "@odata.nextLink": next}),
        )
        .await;
    // The second page answers "busy" for longer than the token lives.
    let page = format!("/v1.0/drives/{DRIVE_ENCODED}/items/ROOT/children?$skiptoken=p2");
    harness
        .first(
            GRAPH,
            &page,
            1,
            graph_error(429, "tooManyRequests").insert_header("retry-after", "50"),
        )
        .await;
    harness
        .json(GRAPH, &page, json!({"value": [file("B", "b", b"")]}))
        .await;
    harness
        .redeem(
            &ms_spo_cli::auth::graph_scope(Access::Read),
            json_response(
                200,
                token(
                    "canary-graph-access-0002",
                    "canary-refresh-0002",
                    "Sites.Read.All",
                ),
            ),
        )
        .await;
    harness.clock.advance(Duration::from_secs(58 * 60 + 30));
    let run = harness
        .run(&["file", "list", "/sites/finance/Docs", "--json"])
        .await
        .expect(0);
    assert_eq!(run.json()["count"], 2);
    let bearers: Vec<String> = harness
        .graph
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| {
            request.headers["authorization"]
                .to_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert!(
        bearers[2].ends_with("0001") && bearers[3].ends_with("0002"),
        "{bearers:?}"
    );
    assert_eq!(
        harness.stored(ALEX).unwrap()["refresh_token"],
        "canary-refresh-0002"
    );
}

/// A token that the host refuses early is renewed once.
#[tokio::test]
async fn r06_a_refused_token_is_renewed_once() {
    let harness = Harness::signed_in(Access::Read).await;
    harness
        .redeem(
            &format!("https://{TENANT}/.default offline_access"),
            json_response(
                200,
                token("canary-tenant-access-0002", "canary-refresh-0002", ""),
            ),
        )
        .await;
    mount_site(&harness, "/sites/finance", "Finance").await;
    harness
        .first(
            TENANT,
            "/sites/finance/_api/site",
            1,
            ResponseTemplate::new(401),
        )
        .await;
    harness
        .run(&["site", "get", "/sites/finance"])
        .await
        .expect(0);
    assert_eq!(harness.identity.received_requests().await.unwrap().len(), 1);
    // Refused again: an error, and no third try.
    let harness = Harness::signed_in(Access::Read).await;
    harness
        .redeem(
            &ms_spo_cli::auth::graph_scope(Access::Read),
            json_response(
                200,
                token("canary-graph-access-0002", "canary-refresh-0002", ""),
            ),
        )
        .await;
    harness
        .on(
            GRAPH,
            "/v1.0/sites?search=*",
            graph_error(401, "InvalidAuthenticationToken"),
        )
        .await;
    let run = harness.run(&["site", "list", "--json"]).await.expect(1);
    assert_eq!(run.json()["error"]["code"], "TokenRefused");
    assert_eq!(harness.asked(GRAPH).await.len(), 2);

    // Refused on the last attempt: a new token is still tried.
    let harness = Harness::signed_in(Access::Read).await;
    harness
        .redeem(
            &ms_spo_cli::auth::graph_scope(Access::Read),
            json_response(
                200,
                token("canary-graph-access-0002", "canary-refresh-0002", ""),
            ),
        )
        .await;
    let list = "/v1.0/sites?search=*";
    harness
        .first(GRAPH, list, 2, graph_error(503, "serviceNotAvailable"))
        .await;
    harness
        .first(
            GRAPH,
            list,
            1,
            graph_error(401, "InvalidAuthenticationToken"),
        )
        .await;
    harness.json(GRAPH, list, json!({"value": []})).await;
    harness.run(&["site", "list"]).await.expect(0);
    assert_eq!(harness.asked(GRAPH).await.len(), 4);
}

/// Names that break naive clients, each as a file called `<name>.txt`.
const AWKWARD: &[&str] = &[
    "it's",
    "a#b",
    "100%",
    "a+b",
    "a & b",
    "why?",
    "star*",
    "~tilde",
    "two  spaces",
    "literal%20twenty",
    "דוח שנתי",
    "📊 report",
    "a;b=c,d@e",
    "ünï",
    "[x]{y}",
];

/// Each name has a harness of its own, so the names run side by side.
#[test]
fn r07_every_name_survives_every_endpoint() {
    let runs: Vec<_> = AWKWARD
        .iter()
        .map(|name| std::thread::spawn(|| one_name(name)))
        .collect();
    for (run, name) in runs.into_iter().zip(AWKWARD) {
        assert!(run.join().is_ok(), "{name}");
    }
}

fn one_name(name: &str) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let harness = Harness::signed_in(Access::Read).await;
        let name = &format!("{name}.txt");
        let typed = format!("/sites/finance/Docs/{name}");
        let encoded = ms_spo_cli::path::encode(name);
        let address = format!("{DOCS}/{encoded}");

        // By address, from typed text and from the address itself.
        harness
            .json(GRAPH, &share_target(&address), file("F1", name, b"x"))
            .await;
        for target in [&typed, &address] {
            let run = harness
                .run(&["file", "get", target, "--json"])
                .await
                .expect(0);
            assert_eq!(run.json()["results"]["name"], **name);
        }

        // By path below a library.
        harness
            .json(
                GRAPH,
                &format!("/v1.0/sites/{TENANT}:/sites/finance"),
                json!({"id": "S1"}),
            )
            .await;
        harness
            .json(
                GRAPH,
                "/v1.0/sites/S1/drives?$select=id,name,driveType,webUrl",
                json!({"value": [{"id": DRIVE, "name": "Documents", "webUrl": DOCS}]}),
            )
            .await;
        harness
            .json(
                GRAPH,
                &format!("/v1.0/drives/{DRIVE_ENCODED}/root:/{encoded}?{ITEM_QUERY}"),
                file("F2", name, b"x"),
            )
            .await;
        let run = harness
            .run(&[
                "file",
                "get",
                "--site",
                "/sites/finance",
                "--library",
                "Documents",
                "--path",
                name,
                "--json",
            ])
            .await
            .expect(0);
        assert_eq!(run.json()["results"]["id"], "F2");

        // SharePoint's own API: the quotes are doubled once, then encoded.
        let literal = |text: &str| ms_spo_cli::path::encode(&text.replace('\'', "''"));
        harness
            .json(
                TENANT,
                &format!(
                    "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27{}%27",
                    literal(&address)
                ),
                json!({"value": format!("https://{TENANT}/sites/finance")}),
            )
            .await;
        harness
            .json(
                TENANT,
                &format!(
                    "/sites/finance/_api/web/GetFileByServerRelativePath(decodedUrl='{}')\
                     /ListItemAllFields/EffectiveBasePermissions",
                    literal(&typed)
                ),
                json!({"High": "176", "Low": "138612833"}),
            )
            .await;
        harness
            .json(
                TENANT,
                "/sites/finance/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin",
                json!({"LoginName": "i:0#.f|membership|alex.wilber@contoso.example"}),
            )
            .await;
        let run = harness
            .run(&["access", "mine", &typed, "--json"])
            .await
            .expect(0);
        assert_eq!(run.json()["results"]["path"], typed);

        // In a search.
        harness
            .json(
                GRAPH,
                &format!(
                    "/v1.0/sites?search={}",
                    encoded.replace("%2C", ",").replace("%2A", "*")
                ),
                json!({"value": []}),
            )
            .await;
        harness.run(&["site", "list", name]).await.expect(0);
    });
}

#[tokio::test]
async fn r08_every_form_of_site_address_reaches_its_site() {
    for (typed, host, path) in [
        ("/", TENANT, ""),
        ("https://contoso.sharepoint.com", TENANT, ""),
        ("/sites/finance", TENANT, "/sites/finance"),
        ("/sites/finance/", TENANT, "/sites/finance"),
        ("/teams/ops", TENANT, "/teams/ops"),
        ("/sites/a", TENANT, "/sites/a"),
        ("/sites/archive", TENANT, "/sites/archive"),
        ("/sites/finance/reports", TENANT, "/sites/finance/reports"),
        (
            "https://CONTOSO.SharePoint.com/Sites/Finance",
            TENANT,
            "/Sites/Finance",
        ),
        (
            "/personal/alex_contoso_example",
            MY,
            "/personal/alex_contoso_example",
        ),
        (
            "https://contoso-my.sharepoint.com/personal/alex_contoso_example/",
            MY,
            "/personal/alex_contoso_example",
        ),
    ] {
        let harness = Harness::signed_in(Access::Read).await;
        let shown = format!("https://{host}{path}");
        let graph = if path.is_empty() {
            format!("/v1.0/sites/{host}")
        } else {
            format!("/v1.0/sites/{host}:{path}")
        };
        harness
            .json(
                GRAPH,
                &graph,
                json!({"id": "S", "webUrl": shown.to_lowercase()}),
            )
            .await;
        harness
            .json(
                host,
                &format!(
                    "{path}/_api/web?$select=Id,Title,Url,ServerRelativeUrl,WebTemplate,\
                     Configuration,EffectiveBasePermissions"
                ),
                json!({"Url": shown}),
            )
            .await;
        harness
            .json(host, &format!("{path}/_api/site"), json!({"Url": shown}))
            .await;
        let run = harness
            .run(&["site", "get", typed, "--json"])
            .await
            .expect(0);
        let found = run.json()["results"]["webUrl"].as_str().unwrap().to_owned();
        assert_eq!(found.trim_end_matches('/'), shown.to_lowercase(), "{typed}");
    }
    let harness = Harness::signed_in(Access::Read).await;
    for foreign in [
        "https://files.contoso.example/sites/a",
        "https://contoso-admin.sharepoint.com/",
    ] {
        harness.run(&["site", "get", foreign]).await.expect(1);
    }
    assert!(harness.asked(GRAPH).await.is_empty());
}

#[tokio::test]
async fn r09_a_subsite_path_reaches_the_subsite_and_is_named() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_site(&harness, "/sites/finance/reports", "Reports").await;
    let run = harness
        .run(&["site", "get", "/sites/finance/reports"])
        .await
        .expect(0);
    assert!(run.stdout().starts_with("Site:"), "{}", run.stdout());
    assert!(run
        .stdout()
        .lines()
        .next()
        .unwrap()
        .ends_with("/sites/finance/reports"));

    // A file in the subsite: the web is asked for, and its own API used.
    let path = "/sites/finance/reports/Docs/a.txt";
    harness
        .json(
            TENANT,
            "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com%2F\
             sites%2Ffinance%2Freports%2FDocs%2Fa.txt%27",
            json!({"value": format!("https://{TENANT}/sites/finance/reports")}),
        )
        .await;
    harness
        .json(
            TENANT,
            "/sites/finance/reports/_api/web/GetFileByServerRelativePath(decodedUrl=\
             '%2Fsites%2Ffinance%2Freports%2FDocs%2Fa.txt')/ListItemAllFields/\
             EffectiveBasePermissions",
            json!({"High": "176", "Low": "138612833"}),
        )
        .await;
    harness
        .json(
            TENANT,
            "/sites/finance/reports/_api/web/currentuser?$select=Id,LoginName,Title,Email,\
             IsSiteAdmin",
            json!({"IsSiteAdmin": false}),
        )
        .await;
    let run = harness.run(&["access", "mine", path]).await.expect(0);
    assert!(run
        .stdout()
        .lines()
        .next()
        .unwrap()
        .ends_with("/sites/finance/reports"));

    // An answer about the parent is not passed off as the subsite.
    let harness = Harness::signed_in(Access::Read).await;
    mount_site(&harness, "/sites/finance/reports", "Reports").await;
    harness
        .first(
            GRAPH,
            &format!("/v1.0/sites/{TENANT}:/sites/finance/reports"),
            1,
            json_response(
                200,
                json!({"id": "S", "webUrl": format!("https://{TENANT}/sites/finance")}),
            ),
        )
        .await;
    let run = harness
        .run(&["site", "get", "/sites/finance/reports"])
        .await
        .expect(4);
    assert!(run.stderr().contains("another address"), "{}", run.stderr());
}

#[tokio::test]
async fn r10_empty_identifiers_are_refused_before_sign_in() {
    // Nobody is signed in, so an error about sign-in would come second.
    let harness = Harness::new().await;
    for args in [
        &["admin", "site", "list", "--template", " "],
        &["site", "get", ""][..],
        &["site", "get", "  "],
        &["site", "list", ""],
        &["file", "list", ""],
        &["file", "get", "--site", "", "--library", "Documents"],
        &["file", "get", "--site", "/sites/a", "--library", ""],
        &[
            "file",
            "get",
            "--site",
            "/sites/a",
            "--library",
            "D",
            "--path",
            "",
        ],
        &["file", "download", "", "--out", "x"],
        &["access", "mine", ""],
        &["doctor", "--site", ""],
        &["file", "list", "/sites//Docs"],
    ] {
        let run = harness.run(args).await.expect(1);
        assert!(
            !run.stderr().contains("signed in"),
            "{args:?}: {}",
            run.stderr()
        );
    }
}

#[tokio::test]
async fn r11_not_found_may_mean_hidden_and_a_file_needs_no_site() {
    // The file answers although its site would not; the site is not asked.
    let harness = Harness::signed_in(Access::Read).await;
    let address = format!("{DOCS}/shared.txt");
    harness
        .json(
            GRAPH,
            &share_target(&address),
            file("F1", "shared.txt", b"x"),
        )
        .await;
    let run = harness
        .run(&["file", "get", "/sites/finance/Docs/shared.txt"])
        .await
        .expect(0);
    assert!(run.stdout().contains("shared.txt"));
    assert_eq!(harness.asked(GRAPH).await.len(), 1);
    assert!(harness.asked(TENANT).await.is_empty());

    // Not found in both ways: the words leave both meanings open.
    let harness = Harness::signed_in(Access::Read).await;
    harness
        .on(
            GRAPH,
            &share_target(&address),
            graph_error(404, "itemNotFound"),
        )
        .await;
    harness
        .on(
            TENANT,
            "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com%2F\
             sites%2Ffinance%2FDocs%2Fshared.txt%27",
            sharepoint_error(404, "-2147024894, System.IO.FileNotFoundException"),
        )
        .await;
    let run = harness
        .run(&["file", "get", "/sites/finance/Docs/shared.txt", "--json"])
        .await
        .expect(1);
    let error = &run.json()["error"];
    assert_eq!(error["code"], "NotFoundOrHidden");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("missing, or hidden from this account"),
        "{message}"
    );
}

/// A read-only sign-in may be refused the lookup by address; the library
/// route then finds the same file.
#[tokio::test]
async fn r11_a_refused_lookup_falls_back_to_the_library() {
    let harness = Harness::signed_in(Access::Read).await;
    let address = format!("{DOCS}/2026/a.txt");
    harness
        .on(
            GRAPH,
            &share_target(&address),
            graph_error(403, "accessDenied"),
        )
        .await;
    harness
        .json(
            TENANT,
            "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com%2F\
             sites%2Ffinance%2FDocs%2F2026%2Fa.txt%27",
            json!({"value": format!("https://{TENANT}/sites/finance")}),
        )
        .await;
    harness
        .json(
            GRAPH,
            &format!("/v1.0/sites/{TENANT}:/sites/finance"),
            json!({"id": "S1"}),
        )
        .await;
    harness
        .json(
            GRAPH,
            "/v1.0/sites/S1/drives?$select=id,name,driveType,webUrl",
            json!({"value": [
                {"id": "other", "name": "Docs2", "webUrl": format!("{DOCS}2")},
                {"id": DRIVE, "name": "Documents", "webUrl": DOCS},
            ]}),
        )
        .await;
    harness
        .json(
            GRAPH,
            &format!("/v1.0/drives/{DRIVE_ENCODED}/root:/2026/a.txt?{ITEM_QUERY}"),
            file("F9", "a.txt", b"x"),
        )
        .await;
    let run = harness
        .run(&["file", "get", "/sites/finance/Docs/2026/a.txt", "--json"])
        .await
        .expect(0);
    assert_eq!(run.json()["results"]["id"], "F9");
}

#[tokio::test]
async fn r12_errors_are_classified_by_code_in_any_language() {
    for (status, code, expected) in [
        (
            403,
            "-2147024891, System.UnauthorizedAccessException",
            "AccessDenied",
        ),
        (
            500,
            "-2147024891, System.UnauthorizedAccessException",
            "AccessDenied",
        ),
        (
            404,
            "-2147024894, System.IO.FileNotFoundException",
            "NotFoundOrHidden",
        ),
        (
            500,
            "-2147024860, Microsoft.SharePoint.SPQueryThrottledException",
            "ListViewThreshold",
        ),
        (
            423,
            "-2147018894, Microsoft.SharePoint.SPFileLockException",
            "FileLocked",
        ),
        (
            423,
            "-2130575306, Microsoft.SharePoint.SPFileCheckOutException",
            "CheckedOut",
        ),
        (
            412,
            "-1, Microsoft.SharePoint.Client.ClientServiceException",
            "Changed",
        ),
        // Only an answer about a site says that the site is locked.
        (423, "notAllowed", "FileLocked"),
    ] {
        let harness = Harness::signed_in(Access::Read).await;
        harness
            .on(
                GRAPH,
                &format!("/v1.0/sites/{TENANT}:/sites/finance"),
                graph_error(404, "itemNotFound"),
            )
            .await;
        // `access mine` shows SharePoint's own refusal. After an "access
        // denied" it asks once more, at the site itself.
        for at in ["", "/sites/finance"] {
            let ask =
                "_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com\
                       %2Fsites%2Ffinance%27";
            let target = format!("{at}/{ask}");
            let refused = sharepoint_error(status, code);
            harness.on(TENANT, &target, refused).await;
        }
        let run = harness
            .run(&["access", "mine", "/sites/finance", "--json"])
            .await
            .expect(1);
        let error = &run.json()["error"];
        assert_eq!(error["code"], expected, "{status} {code}");
        assert_eq!(error["status"], status);
        let message = error["message"].as_str().unwrap();
        assert!(
            message.contains("correlation id: 00000000-0000-4000-8000-000000000032"),
            "{message}"
        );
        assert!(message.contains("Zugriff verweigert"), "{message}");
        if expected == "AccessDenied" {
            assert!(
                message.contains(ALEX) && message.contains(TENANT),
                "{message}"
            );
            assert!(message.contains("Likely causes"), "{message}");
        }
        let mut asked = harness.asked(TENANT).await;
        assert_eq!(asked.len(), 1 + usize::from(expected == "AccessDenied"));
        asked.dedup();
        let all = harness.asked(TENANT).await.len();
        assert_eq!(asked.len(), all, "the same question twice");
    }
    // Conditional Access, by the header alone.
    let harness = Harness::signed_in(Access::Read).await;
    harness
        .on(
            GRAPH,
            "/v1.0/sites?search=*",
            graph_error(401, "InvalidAuthenticationToken").insert_header(
                "www-authenticate",
                "Bearer realm=\"\", error=\"insufficient_claims\", claims=\"e30=\"",
            ),
        )
        .await;
    let run = harness.run(&["site", "list", "--json"]).await.expect(1);
    assert_eq!(run.json()["error"]["code"], "ClaimsChallenge");
    assert_eq!(harness.asked(GRAPH).await.len(), 1);
}

#[tokio::test]
async fn r13_a_page_with_status_200_is_an_error() {
    let page = "<!DOCTYPE html><html><title>Proxy sign-in</title>";
    for (kind, body, shown) in [
        ("text/html; charset=utf-8", page, "Proxy sign-in"),
        ("text/plain", "OK", "OK"),
        ("application/json", page, "Proxy sign-in"),
        ("application/json", "[]", "[]"),
    ] {
        let harness = Harness::signed_in(Access::Read).await;
        harness
            .on(
                GRAPH,
                "/v1.0/sites?search=*",
                ResponseTemplate::new(200).set_body_raw(body, kind),
            )
            .await;
        let run = harness.run(&["site", "list", "--json"]).await.expect(1);
        assert_eq!(run.json()["error"]["code"], "UnexpectedBody", "{kind}");
        assert!(run.stdout().contains(shown), "{}", run.stdout());
    }
}

#[tokio::test]
async fn r14_every_list_reaches_its_end_or_exits_4() {
    let page = |token: &str| {
        format!(
            "https://{GRAPH}/v1.0/drives/{DRIVE_ENCODED}/items/ROOT/children?$skiptoken={token}"
        )
    };
    let target = |token: &str| {
        format!("/v1.0/drives/{DRIVE_ENCODED}/items/ROOT/children?$skiptoken={token}")
    };
    let list = ["file", "list", "/sites/finance/Docs", "--json"];

    // Three pages, one of them empty.
    let harness = Harness::signed_in(Access::Read).await;
    mount_docs(&harness, 2).await;
    harness
        .json(
            GRAPH,
            &children_target("ROOT"),
            json!({"value": [file("A", "a", b"")], "@odata.nextLink": page("2")}),
        )
        .await;
    harness
        .json(
            GRAPH,
            &target("2"),
            json!({"value": [], "@odata.nextLink": page("3")}),
        )
        .await;
    harness
        .json(GRAPH, &target("3"), json!({"value": [file("B", "b", b"")]}))
        .await;
    let run = harness.run(&list).await.expect(0);
    assert_eq!(run.json()["count"], 2);
    assert_eq!(run.json()["outcome"]["complete"], true);

    // A limit is a choice, and is said.
    let run = harness
        .run(&[
            "file",
            "list",
            "/sites/finance/Docs",
            "--limit",
            "1",
            "--json",
        ])
        .await
        .expect(0);
    assert_eq!(run.json()["count"], 1);
    assert_eq!(run.json()["outcome"]["limited"], true);
    assert_eq!(run.json()["outcome"]["complete"], false);

    // Everything else that ends a list early keeps what came and exits 4.
    for (name, count, next) in [
        ("a repeated link", 1, json!(page("2"))),
        (
            "another list",
            1,
            json!(format!("https://{GRAPH}/v1.0/sites?$skiptoken=1")),
        ),
        ("an unreadable link", 1, json!(7)),
        ("a failed page", 1, json!(page("gone"))),
        ("fewer than the folder counts", 9, Value::Null),
    ] {
        let harness = Harness::signed_in(Access::Read).await;
        mount_docs(&harness, count).await;
        harness
            .json(
                GRAPH,
                &children_target("ROOT"),
                json!({"value": [file("A", "a", b"")], "@odata.nextLink": next}),
            )
            .await;
        harness
            .json(
                GRAPH,
                &target("2"),
                json!({"value": [], "@odata.nextLink": page("2")}),
            )
            .await;
        harness
            .on(GRAPH, &target("gone"), graph_error(410, "resyncRequired"))
            .await;
        let run = harness.run(&list).await.expect(4);
        assert_eq!(run.json()["count"], 1, "{name}");
        assert_eq!(run.json()["outcome"]["complete"], false, "{name}");
        assert_eq!(
            run.json()["outcome"]["reasons"].as_array().unwrap().len(),
            1,
            "{name}"
        );
    }
}

/// A folder that cannot be read does not end a recursive list, or pass
/// unnoticed.
#[tokio::test]
async fn r14_a_recursive_list_says_which_folder_it_could_not_read() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_docs(&harness, 3).await;
    harness
        .json(
            GRAPH,
            &children_target("ROOT"),
            json!({"value": [folder("X", "closed", 4), folder("Y", "open", 1), file("A", "a", b"")]}),
        )
        .await;
    harness
        .on(
            GRAPH,
            &children_target("X"),
            graph_error(403, "accessDenied"),
        )
        .await;
    harness
        .json(
            GRAPH,
            &children_target("Y"),
            json!({"value": [file("B", "b", b"")]}),
        )
        .await;
    let args = ["file", "list", "/sites/finance/Docs", "--recursive"];
    let run = harness
        .run(&[&args[..], &["--json"]].concat())
        .await
        .expect(4);
    let paths: Vec<&str> = run.json()["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["path"].as_str().unwrap().to_owned())
        .map(|path| Box::leak(path.into_boxed_str()) as &str)
        .collect();
    assert_eq!(paths, ["closed", "open", "a", "open/b"]);
    assert!(run.json()["outcome"]["reasons"][0]
        .as_str()
        .unwrap()
        .contains("closed"));

    let run = harness
        .run(&[&args[..], &["--jsonl"]].concat())
        .await
        .expect(4);
    let lines: Vec<Value> = run
        .stdout()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[4]["outcome"]["complete"], false);
    assert_eq!(lines[4]["count"], 4);
}

#[tokio::test]
async fn r15_the_list_view_threshold_is_recognised_and_not_retried() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_site(&harness, "/sites/finance", "Finance").await;
    harness
        .first(
            TENANT,
            "/sites/finance/_api/site",
            9,
            sharepoint_error(
                500,
                "-2147024860, Microsoft.SharePoint.SPQueryThrottledException",
            ),
        )
        .await;
    let run = harness
        .run(&["site", "get", "/sites/finance"])
        .await
        .expect(4);
    assert!(run.stderr().contains("indexed column"), "{}", run.stderr());
    let asked = harness.asked(TENANT).await;
    assert_eq!(
        asked
            .iter()
            .filter(|target| target.ends_with("/_api/site"))
            .count(),
        1
    );
    assert!(harness.clock.sleeps().is_empty());

    // Any other 500 may pass, and is tried again.
    let harness = Harness::signed_in(Access::Read).await;
    harness
        .first(
            GRAPH,
            "/v1.0/sites?search=*",
            2,
            graph_error(500, "generalException"),
        )
        .await;
    harness
        .json(GRAPH, "/v1.0/sites?search=*", json!({"value": []}))
        .await;
    harness.run(&["site", "list"]).await.expect(0);
    assert_eq!(harness.asked(GRAPH).await.len(), 3);
}

/// Full control is the mask that SharePoint sent (Observed, Q6). The editor,
/// the reader and the mask with every bit are those the open-source clients
/// record (Community).
#[test]
fn r16_permission_masks_match_server_samples() {
    let mask = |high: &str, low: &str| {
        PermissionMask::from_value(&json!({"High": high, "Low": low})).unwrap()
    };
    // What SharePoint sent an administrator of a site (Observed, Q6;
    // `tests/recordings/reading.json` has it for `access mine`). It is not
    // every bit: the site does not allow custom scripts, and that takes
    // `AddAndCustomizePages` from everybody.
    let full = mask("2147483647", "4294705151");
    assert_eq!((full.high(), full.low()), (2_147_483_647, 4_294_705_151));
    assert_eq!(full.summary(), "manage permissions and the site");
    assert!(full.has("ManagePermissions") && full.has("ManageWeb"));
    assert!(full.has("EnumeratePermissions") && full.has("ManageLists"));
    assert!(!full.has("AddAndCustomizePages"));
    assert!(!full.holds_every_known_permission());
    assert_eq!(full.missing(), ["AddAndCustomizePages"]);
    assert!(full.lacks_only_custom_pages());
    // 34 of the 35 names, and 28 bits that have none.
    assert_eq!(full.names().len(), 34);
    assert_eq!(full.unnamed().len(), 28);
    // What the open-source clients take for full control (Community): the
    // one bit more, and nothing missing.
    let every = mask("2147483647", "4294967295");
    assert!(every.holds_every_known_permission());
    assert!(every.missing().is_empty() && !every.lacks_only_custom_pages());
    assert_eq!(every.unnamed(), full.unnamed());
    assert_ne!(every, full);
    let editor = mask("432", "1011030767");
    assert!(editor.has("EditListItems") && editor.has("DeleteListItems"));
    assert!(!editor.has("ManagePermissions") && !editor.has("ManageWeb"));
    assert_eq!(editor.summary(), "change content and lists");
    let reader = mask("176", "138612833");
    assert_eq!(
        reader.names(),
        [
            "ViewListItems",
            "OpenItems",
            "ViewVersions",
            "ViewFormPages",
            "Open",
            "ViewPages",
            "CreateSSCSite",
            "BrowseUserInfo",
            "UseClientIntegration",
            "UseRemoteAPIs",
            "CreateAlerts",
        ]
    );
    assert_eq!(reader.summary(), "read");
    assert!(reader.unnamed().is_empty() && editor.unnamed().is_empty());
    assert_eq!(reader.missing().len() + reader.names().len(), 35);
    // The halves are not interchangeable.
    assert_ne!(mask("138612833", "176"), reader);
    assert_eq!((reader.high(), reader.low()), (176, 138612833));
}

/// What an administrator of a site is told of the mask that SharePoint sent
/// one (Observed, Q6): that they manage the site, and which one permission
/// they do not hold, in place of a bare `everyKnownPermission: false`.
#[tokio::test]
async fn r16_an_account_with_full_control_is_told_what_its_mask_lacks() {
    let harness = Harness::signed_in(Access::Read).await;
    let target =
        "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com%2F\
         sites%2Ffinance%27";
    let answer = json!({"value": format!("https://{TENANT}/sites/finance")});
    harness.json(TENANT, target, answer).await;
    let mask = json!({"EffectiveBasePermissions": {"High": "2147483647", "Low": "4294705151"}});
    harness
        .json(
            TENANT,
            "/sites/finance/_api/web/EffectiveBasePermissions",
            mask,
        )
        .await;
    harness
        .json(
            TENANT,
            "/sites/finance/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin",
            json!({"Id": 1, "LoginName": format!("i:0#.f|membership|{ALEX}"), "IsSiteAdmin": true}),
        )
        .await;
    let args = ["access", "mine", "/sites/finance", "--json"];
    let value = harness.run(&args).await.expect(0).json();
    assert_eq!(value["results"]["siteAdmin"], true);
    let told = &value["results"]["permissions"];
    assert_eq!(told["summary"], "manage permissions and the site");
    assert_eq!(told["everyKnownPermission"], false);
    assert_eq!(told["missing"], json!(["AddAndCustomizePages"]));
    assert_eq!(told["high"], "2147483647");
    assert_eq!(told["low"], "4294705151");
    let names = told["names"].as_array().unwrap();
    assert_eq!(names.len(), 34);
    assert!(names.contains(&json!("ManagePermissions")) && names.contains(&json!("ManageWeb")));
    assert!(!names.contains(&json!("AddAndCustomizePages")));
    // The bits that SharePoint sets and nobody has named, by their numbers.
    let unnamed: Vec<u64> = [11, 15, 16, 33, 34, 35, 36]
        .into_iter()
        .chain(42..=62)
        .collect();
    assert_eq!(told["unnamed"], json!(unnamed));

    let shown = harness.run(&args[..3]).await.expect(0).stdout();
    for line in [
        "You can:     manage permissions and the site",
        "Not held:    AddAndCustomizePages. Everything else that spo knows is held. A site that \
         does not allow custom scripts takes this one from everybody",
        "Mask:        High 2147483647, Low 4294705151",
    ] {
        assert!(shown.contains(line), "{line}\n{shown}");
    }
}

async fn mount_download(harness: &Harness, item: Value, content: ResponseTemplate) {
    let address = format!("{DOCS}/file");
    harness.json(GRAPH, &share_target(&address), item).await;
    let target =
        "/sites/finance/_layouts/15/download.aspx?UniqueId=1&tempauth=canary-tempauth-0001";
    harness
        .on(
            GRAPH,
            &format!("/v1.0/drives/{DRIVE_ENCODED}/items/F1/content"),
            ResponseTemplate::new(302)
                .insert_header("location", format!("https://{TENANT}{target}").as_str()),
        )
        .await;
    harness.on(TENANT, target, content).await;
}

async fn download(harness: &Harness, name: &str, extra: &[&str]) -> Run {
    let out = harness.file(name);
    let mut args = vec![
        "file",
        "download",
        "/sites/finance/Docs/file",
        "--out",
        out.to_str().unwrap(),
    ];
    args.extend_from_slice(extra);
    harness.run(&args).await
}

fn leftovers(harness: &Harness) -> Vec<String> {
    std::fs::read_dir(harness.root.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(".spo-download"))
        .collect()
}

#[tokio::test]
async fn r17_a_download_keeps_size_and_hash_at_every_boundary() {
    const CHUNK: usize = 64 * 1024;
    for size in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK + 1] {
        let bytes: Vec<u8> = (0..size).map(|at| (at * 31 % 251) as u8).collect();
        let harness = Harness::signed_in(Access::Read).await;
        mount_download(
            &harness,
            file("F1", "file", &bytes),
            ResponseTemplate::new(200).set_body_bytes(bytes.clone()),
        )
        .await;
        let run = download(&harness, "out.bin", &["--json"]).await.expect(0);
        assert_eq!(
            std::fs::read(harness.file("out.bin")).unwrap(),
            bytes,
            "{size}"
        );
        let results = &run.json()["results"];
        assert_eq!(results["size"], size);
        assert_eq!(results["quickXorHash"], quick_xor(&bytes));
        assert_eq!(results["servedFrom"], TENANT);
        assert!(leftovers(&harness).is_empty());
    }
}

/// Bytes that are not the file Graph described are not kept.
#[tokio::test]
async fn r17_a_download_that_does_not_match_is_not_kept() {
    let mut wrong_hash = file("F1", "file", b"abc");
    wrong_hash["file"]["hashes"]["quickXorHash"] = json!(quick_xor(b"abd"));
    for item in [file("F1", "file", b"abcd"), wrong_hash] {
        let harness = Harness::signed_in(Access::Read).await;
        mount_download(
            &harness,
            item,
            ResponseTemplate::new(200).set_body_bytes(b"abc"),
        )
        .await;
        let run = download(&harness, "out.bin", &["--json"]).await.expect(1);
        assert_eq!(run.json()["error"]["code"], "DownloadMismatch");
        assert!(!harness.file("out.bin").exists());
        assert!(leftovers(&harness).is_empty());
    }
}

/// More bytes than Graph gave as the size are not taken to the end.
#[tokio::test]
async fn a_download_stops_when_more_arrives_than_the_size() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_download(
        &harness,
        file("F1", "file", b"abc"),
        ResponseTemplate::new(200).set_body_bytes(vec![7; 300_000]),
    )
    .await;
    let run = download(&harness, "out.bin", &["--json"]).await.expect(1);
    assert_eq!(run.json()["error"]["code"], "DownloadMismatch");
    let message = run.json()["error"]["message"].as_str().unwrap().to_owned();
    assert!(message.contains("was stopped"), "{message}");
    assert!(!harness.file("out.bin").exists());
    assert!(leftovers(&harness).is_empty());
}

/// Whoever names a file in SharePoint does not choose a hidden file here.
#[tokio::test]
async fn a_name_with_a_dot_in_front_is_not_taken_for_a_local_file() {
    let harness = Harness::signed_in(Access::Read).await;
    let address = format!("{DOCS}/file");
    harness
        .json(
            GRAPH,
            &share_target(&address),
            file("F1", ".zshenv", b"abc"),
        )
        .await;
    let folder = harness.root.path().to_str().unwrap().to_owned();
    let run = harness
        .run(&[
            "file",
            "download",
            "/sites/finance/Docs/file",
            "--out",
            &folder,
            "--force",
        ])
        .await
        .expect(1);
    assert!(
        run.stderr().contains("begins with a dot"),
        "{}",
        run.stderr()
    );
    assert!(!harness.root.path().join(".zshenv").exists());
    assert!(leftovers(&harness).is_empty());
}

#[tokio::test]
async fn r18_downloaded_json_is_the_same_bytes() {
    let bytes = b"\xEF\xBB\xBF{ \"b\": 1.0,\r\n  \"a\": 1e5, \"a\": null }\n\n".to_vec();
    let harness = Harness::signed_in(Access::Read).await;
    mount_download(
        &harness,
        file("F1", "file", &bytes),
        ResponseTemplate::new(200).set_body_raw(bytes.clone(), "application/json"),
    )
    .await;
    download(&harness, "data.json", &[]).await.expect(0);
    assert_eq!(std::fs::read(harness.file("data.json")).unwrap(), bytes);
}

/// The writer the binary uses for stdout, into a pipe that is read slowly.
#[tokio::test(flavor = "multi_thread")]
async fn r19_a_megabyte_of_json_survives_a_slow_pipe() {
    use ms_spo_cli::redact::{RedactingWriter, Redactor};
    let harness = Harness::signed_in(Access::Read).await;
    let sites: Vec<Value> = (0..6_000)
        .map(|n| json!({"id": n.to_string(), "displayName": format!("Site {n} {}", "x".repeat(200))}))
        .collect();
    harness
        .json(GRAPH, "/v1.0/sites?search=*", json!({"value": sites}))
        .await;
    let (mut reader, writer) = std::io::pipe().unwrap();
    let slow = std::thread::spawn(move || {
        let mut all = Vec::new();
        let mut part = [0; 16 * 1024];
        loop {
            match reader.read(&mut part).unwrap() {
                0 => return all,
                read => all.extend_from_slice(&part[..read]),
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    let run = harness
        .run_with(&["site", "list", "--json"], |env, _| {
            env.stdout =
                RedactingWriter::new(Box::new(writer), std::sync::Arc::new(Redactor::new()));
        })
        .await;
    assert_eq!(run.code(), 0);
    let all = slow.join().unwrap();
    assert!(all.len() > 1_000_000, "{}", all.len());
    let value: Value = serde_json::from_slice(&all).unwrap();
    assert_eq!(value["count"], 6_000);
}

#[tokio::test]
async fn r31_verbose_and_trace_hold_no_secret() {
    let harness = Harness::signed_in(Access::Read).await;
    let mut item = file("F1", "file", b"abc");
    // Graph may add this, although it is not asked for.
    item["@microsoft.graph.downloadUrl"] =
        json!(format!("https://{TENANT}/x?tempauth=canary-tempauth-0002"));
    // The whole address is the secret, also where nothing marks it as one.
    item["description"] = json!(format!("//{TENANT}/x?tempauth=canary-tempauth-0002"));
    mount_download(
        &harness,
        item,
        ResponseTemplate::new(200).set_body_bytes(b"abc"),
    )
    .await;
    harness.clock.advance(Duration::from_secs(3_600));
    harness
        .redeem(
            &ms_spo_cli::auth::graph_scope(Access::Read),
            json_response(
                200,
                token(
                    "canary-graph-access-0002",
                    "canary-refresh-0002",
                    "Sites.Read.All",
                ),
            ),
        )
        .await;
    let trace = harness.file("trace");
    let run = download(
        &harness,
        "out.bin",
        &["--verbose", "--trace", trace.to_str().unwrap()],
    )
    .await
    .expect(0);
    // The harness has already looked for every canary in both streams and
    // in every file under the root, the trace among them.
    assert!(
        run.stderr().contains("refresh token rotated: yes"),
        "{}",
        run.stderr()
    );
    assert!(run.stderr().contains("[pre-authenticated address]"));
    let files: Vec<_> = std::fs::read_dir(&trace).unwrap().collect();
    assert_eq!(files.len(), 3);
    for file in files {
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        assert!(!text.to_lowercase().contains("bearer"), "{text}");
    }

    // A sharing link can itself be the permission.
    let link = "https://contoso.sharepoint.com/:x:/s/finance/canary-refresh-link-0001?e=abc";
    harness
        .on(GRAPH, &share_target(link), graph_error(403, "accessDenied"))
        .await;
    let trace = harness.file("trace-link");
    let run = harness
        .run(&[
            "file",
            "get",
            link,
            "--verbose",
            "--json",
            "--trace",
            trace.to_str().unwrap(),
        ])
        .await
        .expect(1);
    assert_eq!(run.json()["error"]["code"], "LinkNeedsRedeeming");
    harness.assert_absent(&run, &[&ms_spo_cli::path::share_id(link)]);
}

/// Every option, and the path before it, as one exact string. The other
/// tests mount exact strings too; these are the ones nothing else pins.
#[tokio::test]
async fn r32_query_options_are_exact_strings() {
    let harness = Harness::signed_in(Access::AdminRead).await;
    let address = format!("{DOCS}/a.txt");
    harness
        .json(GRAPH, &share_target(&address), file("F1", "a.txt", b"x"))
        .await;
    harness
        .json(
            GRAPH,
            &format!("/v1.0/drives/{DRIVE_ENCODED}/items/F1/versions"),
            json!({"value": [{"id": "1.0"}]}),
        )
        .await;
    harness
        .json(
            GRAPH,
            "/v1.0/admin/sharepoint/settings",
            json!({"sharingCapability": "disabled"}),
        )
        .await;
    harness
        .json(
            GRAPH,
            "/v1.0/sites?search=q1%20%26%20q2",
            json!({"value": []}),
        )
        .await;
    let args = ["file", "versions", &address, "--json"];
    assert_no_total(
        &harness.run(&args).await.expect(0).json(),
        "Microsoft Graph",
    );
    harness.run(&["admin", "settings", "get"]).await.expect(0);
    harness.run(&["site", "list", "q1 & q2"]).await.expect(0);
    assert_eq!(
        harness.asked(GRAPH).await,
        [
            "/v1.0/shares/u!aHR0cHM6Ly9jb250b3NvLnNoYXJlcG9pbnQuY29tL3NpdGVzL2ZpbmFuY2UvRG9jcy9hLnR4\
             dA/driveItem?$select=id,name,size,file,folder,package,root,parentReference,webUrl,\
             eTag,createdDateTime,lastModifiedDateTime,lastModifiedBy,sharepointIds",
            "/v1.0/drives/b%21canteen-drive-0001/items/F1/versions",
            "/v1.0/admin/sharepoint/settings",
            "/v1.0/sites?search=q1%20%26%20q2",
        ]
    );
}

/// An answer may name the admin host, but no target is ever there, and a
/// sign-in whose level does not use that host never gets a token for it.
#[tokio::test]
async fn r05_an_answer_cannot_lead_to_the_admin_host() {
    let harness = Harness::signed_in(Access::Read).await;
    let link = format!("https://{TENANT}/:x:/s/finance/EcanteenLink0001");
    let mut item = file("F1", "a.xlsx", b"x");
    item["webUrl"] = json!(format!("https://{ADMIN}/sites/finance/Docs/a.xlsx"));
    harness.json(GRAPH, &share_target(&link), item).await;
    harness
        .run(&["access", "mine", &link, "--json"])
        .await
        .expect(1);
    assert!(harness.asked(ADMIN).await.is_empty());

    let provider = provider(&harness);
    let refused = provider
        .token(Resource::Admin, Duration::ZERO)
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("access level read"));
    assert!(provider.refresh(Resource::Admin).await.is_err());
    assert!(harness
        .identity
        .received_requests()
        .await
        .unwrap()
        .is_empty());
}

fn provider(harness: &Harness) -> StoredTokenProvider {
    let redactor = Arc::new(Redactor::new());
    let credential = Credential::load(harness.store.as_ref(), ALEX, &redactor)
        .unwrap()
        .unwrap();
    let identity = IdentityClient::new(
        HttpClient::new(None).unwrap(),
        harness.identity.uri().parse().unwrap(),
        CLIENT_ID,
        TENANT_ID,
        Duration::from_secs(5),
        redactor.clone(),
    )
    .unwrap();
    StoredTokenProvider::new(
        identity,
        harness.store.clone(),
        redactor,
        harness.clock.clone(),
        Some(harness.account_locks()),
        credential,
    )
}

/// Two processes that refresh for different hosts keep each other's token.
#[tokio::test]
async fn r06_concurrent_refreshes_keep_each_others_tokens() {
    let harness = Harness::signed_in(Access::Read).await;
    for (scope, access) in [
        (
            ms_spo_cli::auth::graph_scope(Access::Read),
            "canary-graph-access-0002",
        ),
        (
            format!("https://{TENANT}/.default offline_access"),
            "canary-tenant-access-0002",
        ),
    ] {
        harness
            .redeem(&scope, json_response(200, token(access, "", "")))
            .await;
    }
    let (one, two) = (provider(&harness), provider(&harness));
    one.refresh(Resource::Graph).await.unwrap();
    two.refresh(Resource::Tenant).await.unwrap();
    let tokens = &harness.stored(ALEX).unwrap()["tokens"];
    assert_eq!(tokens["graph"]["access_token"], "canary-graph-access-0002");
    assert_eq!(
        tokens["tenant"]["access_token"],
        "canary-tenant-access-0002"
    );
}

#[tokio::test]
async fn r04_a_named_account_signs_out_past_a_damaged_config() {
    let harness = Harness::signed_in(Access::Read).await;
    let config = harness.config_dir().join("config.json");
    std::fs::write(&config, "{ damaged").unwrap();
    let run = harness
        .run(&["auth", "logout", "--account", ALEX])
        .await
        .expect(0);
    assert!(run.stderr().contains("config.json was left as it is"));
    assert!(harness.store.keys().is_empty());
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "{ damaged");

    // By the other name the account is known under.
    let harness = Harness::signed_in(Access::Read).await;
    let file = harness.account_file(ALEX);
    let mut account: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    account["upn"] = json!("alex@contoso.example");
    std::fs::write(&file, account.to_string()).unwrap();
    std::fs::write(harness.config_dir().join("config.json"), "{ damaged").unwrap();
    harness
        .run(&["auth", "logout", "--account", "alex@contoso.example"])
        .await
        .expect(0);
    assert!(harness.store.keys().is_empty());
}

/// A web page that quotes a long token is cut only after the token has been
/// removed, or the part before the cut would not be recognised.
#[tokio::test]
async fn r13_the_start_of_an_unexpected_body_holds_no_part_of_a_token() {
    let harness = Harness::signed_in(Access::Read).await;
    let long = format!("canary-graph-access-{}", "q".repeat(600));
    let mut credential = Credential::load(harness.store.as_ref(), ALEX, &Redactor::new())
        .unwrap()
        .unwrap();
    credential.tokens.get_mut(&Resource::Graph).unwrap().token = SecretString::new(long.as_str());
    harness.store_credential(&credential);
    harness
        .on(
            GRAPH,
            "/v1.0/sites?search=*",
            ResponseTemplate::new(200)
                .set_body_raw(format!("Authorization: Bearer {long}"), "text/plain"),
        )
        .await;
    let run = harness.run(&["site", "list", "--json"]).await.expect(1);
    assert_eq!(run.json()["error"]["code"], "UnexpectedBody");
    assert!(!format!("{}{}", run.stdout(), run.stderr()).contains("qqqq"));
}

#[tokio::test]
async fn r13_an_error_or_an_empty_answer_with_status_200_is_an_error() {
    let harness = Harness::signed_in(Access::AdminRead).await;
    let settings = "/v1.0/admin/sharepoint/settings";
    harness
        .first(
            GRAPH,
            settings,
            1,
            json_response(200, json!({"error": {"code": "accessDenied"}})),
        )
        .await;
    harness
        .json(GRAPH, settings, json!({"@odata.context": "x"}))
        .await;
    for _ in 0..2 {
        harness.run(&["admin", "settings", "get"]).await.expect(1);
    }
}

#[tokio::test]
async fn r14_a_list_shorter_than_its_own_count_is_incomplete() {
    for value in [
        json!({"@odata.count": 12, "value": [{"id": "S"}]}),
        json!({"@odata.count": "12", "value": [{"id": "S"}]}),
        json!({"odata.count": 12, "value": [{"id": "S"}]}),
        json!({"odata.count": "12", "value": [{"id": "S"}]}),
        json!({"value": [{"id": "S"}, null, 42]}),
        json!({"value": [{"id": ""}]}),
    ] {
        let harness = Harness::signed_in(Access::Read).await;
        harness.json(GRAPH, "/v1.0/sites?search=*", value).await;
        let run = harness.run(&["site", "list", "--json"]).await.expect(4);
        assert_eq!(run.json()["count"], 1);
        assert_eq!(run.json()["outcome"]["complete"], false);
    }
    // A later page that counts more than the first is believed.
    let harness = Harness::signed_in(Access::Read).await;
    let next = "/v1.0/sites?search=*&$skiptoken=2";
    let link = format!("https://{GRAPH}{next}");
    let first = json!({"@odata.count": 2, "value": [{"id": "S"}], "@odata.nextLink": link});
    harness.json(GRAPH, "/v1.0/sites?search=*", first).await;
    let second = json!({"@odata.count": 3, "value": [{"id": "T"}]});
    harness.json(GRAPH, next, second).await;
    let run = harness.run(&["site", "list", "--json"]).await.expect(4);
    assert_eq!(run.json()["count"], 2);
    assert_eq!(run.json()["outcome"]["complete"], false);
    let reasons = run.json()["outcome"]["reasons"].to_string();
    assert!(reasons.contains("counts 3 entries and sent 2"), "{reasons}");
    // And so is an earlier page that counted more than the last.
    let harness = Harness::signed_in(Access::Read).await;
    let first = json!({"@odata.count": 3, "value": [{"id": "S"}], "@odata.nextLink": link});
    harness.json(GRAPH, "/v1.0/sites?search=*", first).await;
    let second = json!({"@odata.count": 2, "value": [{"id": "T"}]});
    harness.json(GRAPH, next, second).await;
    let run = harness.run(&["site", "list", "--json"]).await.expect(4);
    assert_eq!(run.json()["outcome"]["complete"], false);
    let reasons = run.json()["outcome"]["reasons"].to_string();
    assert!(reasons.contains("counts 3 entries and sent 2"), "{reasons}");

    // The same entry on two pages reaches the count, and one that should be
    // there may be missing: the count shows nothing, and nothing is known
    // to be lost.
    // So does the same id with another name beside it.
    for (last, name, complete) in [
        ("S", "a", Value::Null),
        ("S", "b", Value::Null),
        ("T", "a", json!(true)),
    ] {
        let harness = Harness::signed_in(Access::Read).await;
        let first = json!({"@odata.count": 2, "value": [{"id": "S", "displayName": "a"}], "@odata.nextLink": link});
        harness.json(GRAPH, "/v1.0/sites?search=*", first).await;
        let second = json!({"@odata.count": 2, "value": [{"id": last, "displayName": name}]});
        harness.json(GRAPH, next, second).await;
        let args = ["site", "list", "--json", "--verbose"];
        let run = harness.run(&args).await.expect(0);
        let answer = run.json();
        // The repeat is not dropped.
        assert_eq!(answer["count"], 2);
        assert_eq!(answer["outcome"].get("complete"), Some(&complete), "{last}");
        let said = run.stderr().contains("sent 1 entries twice");
        assert_eq!(said, last == "S", "{}", run.stderr());
        if last == "S" {
            assert_no_total(&answer, "Microsoft Graph");
        }
    }
    // A count below what came is not the number of the entries either.
    let harness = Harness::signed_in(Access::Read).await;
    let both = json!({"@odata.count": 1, "value": [{"id": "S"}, {"id": "T"}]});
    harness.json(GRAPH, "/v1.0/sites?search=*", both).await;
    let args = ["site", "list", "--json", "--verbose"];
    let run = harness.run(&args).await.expect(0);
    assert_eq!(run.json()["outcome"]["complete"], Value::Null);
    let said = run.stderr();
    assert!(said.contains("counts 1 entries and sent 2"), "{said}");
    // An entry that could not be read is not hidden by --limit.
    let harness = Harness::signed_in(Access::Read).await;
    harness
        .json(
            GRAPH,
            "/v1.0/sites?search=*",
            json!({"value": [null, {"id": "S"}, {"id": "T"}]}),
        )
        .await;
    harness
        .run(&["site", "list", "--limit", "1"])
        .await
        .expect(4);
}

/// The page without a link to the next shows that the server stopped
/// sending. Only a total shows that nothing is missing.
#[tokio::test]
async fn r14_a_list_without_a_total_is_not_called_complete() {
    let sites = "/v1.0/sites?search=*";
    let harness = Harness::signed_in(Access::Read).await;
    harness
        .json(GRAPH, sites, json!({"value": [{"id": "S"}, {"id": "T"}]}))
        .await;
    let run = harness.run(&["site", "list", "--json"]).await.expect(0);
    assert_eq!(run.json()["count"], 2);
    assert_no_total(&run.json(), "Microsoft Graph");
    // The note that was there before is still said.
    let note = run.json()["outcome"]["note"].to_string();
    assert!(note.contains("search result"), "{note}");
    // A table says it only with `--verbose`: it holds for every answer,
    // and is no warning. The other note is said either way.
    let run = harness.run(&["site", "list"]).await.expect(0);
    let said = run.stderr();
    assert!(!said.contains("sent its list to the end"), "{said}");
    assert!(
        said.contains("note: ") && said.contains("search result"),
        "{said}"
    );
    let run = harness.run(&["site", "list", "--verbose"]).await.expect(0);
    assert!(run
        .stderr()
        .contains("note: Microsoft Graph sent its list to the end"));
    assert!(!run.stderr().contains("incomplete"), "{}", run.stderr());
    // A limit is not the end of the list, so nothing is said of its end.
    let args = ["site", "list", "--limit", "1", "--json"];
    let outcome = harness.run(&args).await.expect(0).json()["outcome"].clone();
    assert_eq!(outcome["complete"], false);
    assert!(
        !outcome["note"].to_string().contains("no total"),
        "{outcome}"
    );

    // A total that the answer carries is compared, and then it is known.
    let harness = Harness::signed_in(Access::Read).await;
    let counted = json!({"@odata.count": 2, "value": [{"id": "S"}, {"id": "T"}]});
    harness.json(GRAPH, sites, counted).await;
    let outcome = harness
        .run(&["site", "list", "--json"])
        .await
        .expect(0)
        .json()["outcome"]
        .clone();
    assert_eq!(outcome["complete"], true);
    assert!(
        !outcome["note"].to_string().contains("no total"),
        "{outcome}"
    );

    // A folder that Graph does not count has nothing to be compared with.
    let harness = Harness::signed_in(Access::Read).await;
    let mut docs = folder("ROOT", "Docs", 0);
    docs["folder"] = json!({});
    harness.json(GRAPH, &share_target(DOCS), docs).await;
    harness
        .json(
            GRAPH,
            &children_target("ROOT"),
            json!({"value": [file("A", "a", b"")]}),
        )
        .await;
    let list = ["file", "list", "/sites/finance/Docs", "--json"];
    let run = harness.run(&list).await.expect(0);
    assert_no_total(&run.json(), "Microsoft Graph");

    // The answer about its children can carry the count that the folder
    // lacks, and that was compared.
    let harness = Harness::signed_in(Access::Read).await;
    let mut docs = folder("ROOT", "Docs", 0);
    docs["folder"] = json!({});
    harness.json(GRAPH, &share_target(DOCS), docs).await;
    harness
        .json(
            GRAPH,
            &children_target("ROOT"),
            json!({"@odata.count": 1, "value": [file("A", "a", b"")]}),
        )
        .await;
    let outcome = harness.run(&list).await.expect(0).json()["outcome"].clone();
    assert_eq!(outcome["complete"], true, "{outcome}");
    assert!(outcome.get("note").is_none(), "{outcome}");
}

#[tokio::test]
async fn r14_a_folder_that_holds_itself_is_read_once() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_docs(&harness, 1).await;
    harness
        .json(
            GRAPH,
            &children_target("ROOT"),
            json!({"value": [folder("ROOT", "again", 1)]}),
        )
        .await;
    let run = harness
        .run(&[
            "file",
            "list",
            "/sites/finance/Docs",
            "--recursive",
            "--json",
        ])
        .await
        .expect(4);
    assert_eq!(run.json()["count"], 1);
}

/// A download may not lead to the admin host, and the threshold error is
/// not tried again there either.
#[tokio::test]
async fn r15_a_refused_download_is_judged_by_its_code() {
    for (host, code) in [(ADMIN, "ForeignOrigin"), (TENANT, "ListViewThreshold")] {
        let harness = Harness::signed_in(Access::Read).await;
        harness
            .json(
                GRAPH,
                &share_target(&format!("{DOCS}/a.bin")),
                file("F1", "a.bin", b"x"),
            )
            .await;
        let served = "/x?tempauth=canary-tempauth-0001";
        harness
            .on(
                GRAPH,
                &format!("/v1.0/drives/{DRIVE_ENCODED}/items/F1/content"),
                ResponseTemplate::new(302)
                    .insert_header("location", format!("https://{host}{served}").as_str()),
            )
            .await;
        harness
            .on(
                TENANT,
                served,
                sharepoint_error(
                    500,
                    "-2147024860, Microsoft.SharePoint.SPQueryThrottledException",
                ),
            )
            .await;
        let out = harness.file("a.bin");
        let run = harness
            .run(&[
                "file",
                "download",
                "/sites/finance/Docs/a.bin",
                "--out",
                out.to_str().unwrap(),
                "--json",
            ])
            .await
            .expect(1);
        assert_eq!(run.json()["error"]["code"], code);
        assert!(harness.asked(ADMIN).await.is_empty());
        assert!(harness.asked(TENANT).await.len() <= 1);
        assert!(!out.exists());
    }
}

const LIST_ID: &str = "00000000-0000-4000-8000-000000000071";
const LIST_QUERY: &str = "$select=Id,Title,BaseType,BaseTemplate,ItemCount,Hidden,Created,\
LastItemModifiedDate,RootFolder%2FServerRelativeUrl&$expand=RootFolder";

/// The list `Invoices` of `/sites/finance`, by its title.
async fn mount_list(harness: &Harness, count: u64) {
    harness
        .json(
            TENANT,
            &list_target(),
            json!({"Id": LIST_ID, "Title": "Invoices", "BaseType": 0, "ItemCount": count}),
        )
        .await;
}

/// The same list by its id, which is how its count is read again.
async fn mount_count(harness: &Harness, count: Value) {
    let target = format!("/sites/finance/_api/web/lists(guid'{LIST_ID}')?{LIST_QUERY}");
    let list = json!({"Id": LIST_ID, "Title": "Invoices", "ItemCount": count});
    harness.json(TENANT, &target, list).await;
}

fn list_target() -> String {
    format!("/sites/finance/_api/web/lists/getbytitle('Invoices')?{LIST_QUERY}")
}

fn rows_target(query: &str) -> String {
    format!("/sites/finance/_api/web/lists(guid'{LIST_ID}')/items?{query}")
}

const ROWS: &[&str] = &["item", "list", "/sites/finance", "Invoices"];

#[tokio::test]
async fn r14_rows_are_read_across_pages_and_compared_with_the_count() {
    // The link as SharePoint writes it: quotes and dollar signs encoded.
    let next = format!(
        "/sites/finance/_api/web/lists(guid%27{LIST_ID}%27)/items?%24skiptoken=Paged%3dTRUE%26p_ID%3d1&%24top=500"
    );
    for (count, exit) in [(2, 0), (3, 4)] {
        let harness = Harness::signed_in(Access::Read).await;
        mount_list(&harness, count).await;
        mount_count(&harness, json!(count)).await;
        harness
            .json(
                TENANT,
                &rows_target("$top=500"),
                json!({"value": [{"Id": 1, "ID": 1, "Title": "007"}],
                       "odata.nextLink": format!("https://{TENANT}{next}")}),
            )
            .await;
        harness
            .json(TENANT, &next, json!({"value": [{"Id": 2, "Title": null}]}))
            .await;
        let run = harness
            .run(&[ROWS, &["--json"]].concat())
            .await
            .expect(exit);
        assert_eq!(run.json()["count"], 2);
        assert_eq!(run.json()["results"][0]["id"], 1);
        assert_eq!(run.json()["results"][0]["fields"]["Title"], "007");
        assert_eq!(run.json()["outcome"]["complete"], exit == 0);
        let reasons = run.json()["outcome"]["reasons"].to_string();
        assert_eq!(reasons.contains("holds 3 rows"), exit == 4, "{reasons}");
    }

    // A list whose rows are all hidden from the account is not empty.
    let harness = Harness::signed_in(Access::Read).await;
    mount_list(&harness, 9).await;
    mount_count(&harness, json!(9)).await;
    harness
        .json(TENANT, &rows_target("$top=500"), json!({"value": []}))
        .await;
    let run = harness.run(ROWS).await.expect(4);
    assert!(run.stderr().contains("holds 9 rows"), "{}", run.stderr());

    // A row sent twice does not make up for one that is missing.
    let harness = Harness::signed_in(Access::Read).await;
    mount_list(&harness, 2).await;
    let twice = json!({"value": [{"Id": 1}, {"Id": 1}]});
    harness.json(TENANT, &rows_target("$top=500"), twice).await;
    harness.run(ROWS).await.expect(4);

    // Without a count, nothing would show that rows are hidden.
    let harness = Harness::signed_in(Access::Read).await;
    let list = json!({"Id": LIST_ID, "Title": "Invoices"});
    harness.json(TENANT, &list_target(), list).await;
    let rows = json!({"value": [{"Id": 1}]});
    harness.json(TENANT, &rows_target("$top=500"), rows).await;
    harness.run(ROWS).await.expect(4);

    // A row deleted during the read is not a hidden one. If the count cannot
    // be read again, nobody knows which it was.
    for (again, exit) in [(json!(1), 0), (Value::Null, 4)] {
        let harness = Harness::signed_in(Access::Read).await;
        mount_list(&harness, 2).await;
        mount_count(&harness, again).await;
        let rows = json!({"value": [{"Id": 1}]});
        harness.json(TENANT, &rows_target("$top=500"), rows).await;
        let run = harness.run(ROWS).await.expect(exit);
        assert_eq!(
            run.stderr().contains("could not be read again"),
            exit == 4,
            "{}",
            run.stderr()
        );
    }

    // The same when SharePoint refuses the second reading.
    let harness = Harness::signed_in(Access::Read).await;
    mount_list(&harness, 2).await;
    let again = format!("/sites/finance/_api/web/lists(guid'{LIST_ID}')?{LIST_QUERY}");
    let refusal = sharepoint_error(404, "-2130575322, Microsoft.SharePoint.SPException");
    harness.on(TENANT, &again, refusal).await;
    let rows = json!({"value": [{"Id": 1}]});
    harness.json(TENANT, &rows_target("$top=500"), rows).await;
    let run = harness.run(ROWS).await.expect(4);
    assert!(run.stderr().contains("could not be read again"));
}

#[tokio::test]
async fn r27_a_page_link_that_drops_the_filter_is_not_followed() {
    let args = [ROWS, &["--filter", "State eq 'a+b'", "--json"]].concat();
    let filter = "&%24filter=State+eq+%27a%2Bb%27";
    let second = format!("{filter}&%24filter=Id+gt+0");
    for (kept, exit, count) in [(filter, 0, 2), ("", 4, 1), (second.as_str(), 4, 1)] {
        let next = format!(
            "/sites/finance/_api/web/lists(guid%27{LIST_ID}%27)/items?%24skiptoken=2{kept}"
        );
        let harness = Harness::signed_in(Access::Read).await;
        mount_list(&harness, 9).await;
        harness
            .json(
                TENANT,
                &rows_target("$top=500&$filter=State%20eq%20%27a%2Bb%27"),
                json!({"value": [{"Id": 1}],
                       "odata.nextLink": format!("https://{TENANT}{next}")}),
            )
            .await;
        harness
            .json(TENANT, &next, json!({"value": [{"Id": 2}]}))
            .await;
        let run = harness.run(&args).await.expect(exit);
        assert_eq!(run.json()["count"], count);
        if exit == 0 {
            // Nothing counts the rows that match a filter.
            let outcome = &run.json()["outcome"];
            assert_eq!(outcome.get("complete"), Some(&Value::Null), "{outcome}");
            let note = outcome["note"].to_string();
            assert!(note.contains("nothing counts the rows"), "{note}");
        }
    }
}

#[tokio::test]
async fn a_general_sharepoint_error_is_tried_again_unless_a_filter_caused_it() {
    let harness = Harness::signed_in(Access::Read).await;
    harness
        .first(
            TENANT,
            &list_target(),
            1,
            sharepoint_error(500, "-2146232832, Microsoft.SharePoint.SPException"),
        )
        .await;
    mount_list(&harness, 1).await;
    let rows = json!({"value": [{"Id": 1}]});
    harness.json(TENANT, &rows_target("$top=500"), rows).await;
    harness.run(ROWS).await.expect(0);
}

#[tokio::test]
async fn a_later_page_of_filtered_rows_is_tried_again() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_list(&harness, 9).await;
    let next = format!(
        "/sites/finance/_api/web/lists(guid%27{LIST_ID}%27)/items?%24skiptoken=2&%24filter=Id+gt+0"
    );
    let first = json!({"value": [{"Id": 1}], "odata.nextLink": format!("https://{TENANT}{next}")});
    harness
        .json(TENANT, &rows_target("$top=500&$filter=Id%20gt%200"), first)
        .await;
    let error = sharepoint_error(500, "-2146232832, Microsoft.SharePoint.SPException");
    harness.first(TENANT, &next, 1, error).await;
    harness
        .json(TENANT, &next, json!({"value": [{"Id": 2}]}))
        .await;
    let args = [ROWS, &["--filter", "Id gt 0", "--json"]].concat();
    assert_eq!(harness.run(&args).await.expect(0).json()["count"], 2);
}

/// Wide columns can take a page over the size limit. Smaller pages follow,
/// from the start, whether it was the first page or a later one.
#[tokio::test]
async fn rows_too_large_for_one_answer_are_read_in_smaller_pages() {
    let large = json!({"value": [{"Id": 1, "Body": "x".repeat(8 * 1024 * 1024)}]});
    let next = format!("/sites/finance/_api/web/lists(guid%27{LIST_ID}%27)/items?%24skiptoken=2");
    let link = json!({"value": [{"Id": 1}], "odata.nextLink": format!("https://{TENANT}{next}")});
    for first in [large.clone(), link] {
        let harness = Harness::signed_in(Access::Read).await;
        mount_list(&harness, 2).await;
        harness.json(TENANT, &rows_target("$top=500"), first).await;
        harness.json(TENANT, &next, large.clone()).await;
        let small = json!({"value": [{"Id": 1}, {"Id": 2}]});
        harness.json(TENANT, &rows_target("$top=100"), small).await;
        let run = harness.run(&[ROWS, &["--json"]].concat()).await.expect(0);
        assert_eq!(run.json()["count"], 2);
    }

    // A limit does not ask for the same page twice, and the smallest pages
    // are tried too.
    for (limit, tops) in [("600", &["500", "100", "10"][..]), ("50", &["50", "10"])] {
        let harness = Harness::signed_in(Access::Read).await;
        mount_list(&harness, 1).await;
        for top in tops {
            let last = *top == "10";
            let page = if last {
                json!({"value": [{"Id": 1}]})
            } else {
                large.clone()
            };
            let target = rows_target(&format!("$top={top}"));
            harness.json(TENANT, &target, page).await;
        }
        let args = [ROWS, &["--limit", limit]].concat();
        harness.run(&args).await.expect(0);
        let asked = harness.asked(TENANT).await;
        assert_eq!(asked.len(), 1 + tops.len(), "{asked:?}");
    }

    // One row that is too large on its own: the way out is named.
    let harness = Harness::signed_in(Access::Read).await;
    mount_list(&harness, 1).await;
    for top in ["$top=500", "$top=100", "$top=10"] {
        harness.json(TENANT, &rows_target(top), large.clone()).await;
    }
    let run = harness.run(&[ROWS, &["--json"]].concat()).await.expect(4);
    let outcome = &run.json()["outcome"];
    assert_eq!(
        (&outcome["complete"], &outcome["limited"]),
        (&json!(false), &json!(false))
    );
    assert!(outcome["reasons"][0].as_str().unwrap().contains("--field"));

    // Rows already read are kept when the smaller pages fail, or get less far.
    let failed = json_response(400, json!({}));
    let shorter = json!({"value": [], "odata.nextLink": format!("https://{TENANT}{next}")});
    for again in [failed, json_response(200, shorter)] {
        let harness = Harness::signed_in(Access::Read).await;
        mount_list(&harness, 2).await;
        let link =
            json!({"value": [{"Id": 1}], "odata.nextLink": format!("https://{TENANT}{next}")});
        harness.json(TENANT, &rows_target("$top=500"), link).await;
        harness.json(TENANT, &next, large.clone()).await;
        for top in ["$top=100", "$top=10"] {
            harness.on(TENANT, &rows_target(top), again.clone()).await;
        }
        let run = harness.run(&[ROWS, &["--json"]].concat()).await.expect(4);
        assert_eq!(run.json()["count"], 1);
    }

    // A second reading that gets less far leaves the first in place, and the
    // smallest pages can still finish the list.
    let page = |ids: &[u64], more: bool| {
        let rows: Vec<Value> = ids.iter().map(|id| json!({ "Id": id })).collect();
        let link = more.then(|| format!("https://{TENANT}{next}"));
        json!({"value": rows, "odata.nextLink": link})
    };
    for (second, third, exit, count) in [
        (page(&[1], false), None, 4, 2),
        (page(&[1, 1], false), None, 4, 2),
        (json!({"value": [{"Id": 1}, {"Id": null}]}), None, 4, 2),
        (page(&[1], true), Some((200, page(&[1, 2, 3], false))), 0, 3),
        (page(&[1], true), Some((400, json!({}))), 4, 2),
    ] {
        let harness = Harness::signed_in(Access::Read).await;
        mount_list(&harness, 3).await;
        let first = page(&[1, 2], true);
        harness.json(TENANT, &rows_target("$top=500"), first).await;
        harness.json(TENANT, &next, large.clone()).await;
        harness.json(TENANT, &rows_target("$top=100"), second).await;
        if let Some((status, third)) = third {
            let third = json_response(status, third);
            harness.on(TENANT, &rows_target("$top=10"), third).await;
        }
        let run = harness
            .run(&[ROWS, &["--json"]].concat())
            .await
            .expect(exit);
        assert_eq!(run.json()["count"], count);
        assert_eq!(run.json()["results"][1]["id"], 2);
        let reasons = run.json()["outcome"]["reasons"].to_string();
        assert_eq!(reasons.contains("got fewer rows"), exit == 4, "{reasons}");
    }
}

#[tokio::test]
async fn the_rows_of_a_library_name_their_files() {
    let harness = Harness::signed_in(Access::Read).await;
    let list = json!({"Id": LIST_ID, "Title": "Invoices", "BaseType": 1, "ItemCount": 1});
    harness.json(TENANT, &list_target(), list).await;
    let rows = json!({"value": [{"Id": 1, "Title": null, "FileLeafRef": "a.docx"}]});
    let target = rows_target("$top=500&$select=*,FileLeafRef,FileRef");
    harness.json(TENANT, &target, rows).await;
    let run = harness.run(&[ROWS, &["--plain"]].concat()).await.expect(0);
    assert_eq!(run.stdout(), "1\ta.docx\t\n");
}

/// Graph names its ids `id`. An entry with another key has none.
#[tokio::test]
async fn r14_an_id_under_sharepoints_name_does_not_count_for_graph() {
    let harness = Harness::signed_in(Access::Read).await;
    let sites = json!({"value": [{"Id": 7, "displayName": "Finance"}]});
    harness.json(GRAPH, "/v1.0/sites?search=*", sites).await;
    harness.run(&["site", "list"]).await.expect(4);
}

#[tokio::test]
async fn a_column_named_like_a_download_address_is_ordinary_data() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_list(&harness, 1).await;
    let rows = json!({"value": [{"Id": 1, "DownloadUrl": "1"}]});
    harness.json(TENANT, &rows_target("$top=500"), rows).await;
    let run = harness.run(&[ROWS, &["--json"]].concat()).await.expect(0);
    assert_eq!(run.json()["results"][0]["fields"]["DownloadUrl"], "1");
}

/// `Run` is checked for the plain form of every secret; this is the other.
#[tokio::test]
async fn r31_an_encoded_secret_in_a_row_is_not_printed() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_list(&harness, 1).await;
    let text =
        "https://contoso.example/r?key=canary%2Drefresh-0001 and /r?key=canary%2Drefresh-0001";
    // Nobody typed this link, so nothing has registered it.
    let link = "https://contoso.sharepoint.com/:x:/s/finance/Eshared0001";
    let rows = json!({"value": [{"Id": 1, "Title": text, "Link": link}]});
    let target = rows_target("$top=500&$select=Id,Title");
    harness.json(TENANT, &target, rows).await;
    for format in ["--json", "--plain", "--verbose"] {
        let run = harness
            .run(&[ROWS, &["--field", "Title", format]].concat())
            .await
            .expect(0);
        assert!(!run.stdout().contains("%2Drefresh"), "{}", run.stdout());
        let shown = "https://contoso.example/r?key=[redacted] and /r?key=[redacted]";
        assert!(run.stdout().contains(shown), "{}", run.stdout());
    }

    let trace = harness.file("trace");
    let args = [
        "--field",
        "Title",
        "--json",
        "--verbose",
        "--trace",
        trace.to_str().unwrap(),
    ];
    let run = harness.run(&[ROWS, &args].concat()).await.expect(0);
    assert!(run.stdout().contains(link), "{}", run.stdout());
    assert!(!run.stderr().contains("Eshared0001"), "{}", run.stderr());
    let files: Vec<_> = std::fs::read_dir(&trace).unwrap().collect();
    assert_eq!(files.len(), 2);
    for file in files {
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        assert!(!text.contains("%2Drefresh"), "{text}");
        assert!(!text.contains("Eshared0001"), "{text}");
    }
}

#[tokio::test]
async fn r27_a_filter_or_field_mistake_cannot_widen_the_rows() {
    // Refused before anything is sent.
    let harness = Harness::signed_in(Access::Read).await;
    for extra in [
        ["--filter", " "],
        ["--field", ""],
        ["--field", "*"],
        ["--field", "Title&$top=1"],
        ["--field", "Title,,Status"],
    ] {
        harness.run(&[ROWS, &extra].concat()).await.expect(1);
    }
    harness
        .run(&["item", "list", "/sites/finance", " "])
        .await
        .expect(1);
    assert!(harness.asked(TENANT).await.is_empty());

    // The whole filter is one value; it cannot add an option. A filtered
    // list may be shorter than the list's own count.
    mount_list(&harness, 9).await;
    harness
        .json(
            TENANT,
            &rows_target(
                "$top=5&$select=Id,Title,Author%2FTitle&$expand=Author\
                 &$filter=Title%20eq%20%27a%26%24top%3D1%23%27",
            ),
            json!({"value": [{"Id": 4, "Title": "x", "Author": {"Title": "Sam Rivera"}}]}),
        )
        .await;
    let run = harness
        .run(
            &[
                ROWS,
                &["--field", "Id,Title,Author/Title", "--limit", "5"],
                &["--filter", "Title eq 'a&$top=1#'", "--plain"],
            ]
            .concat(),
        )
        .await
        .expect(0);
    assert_eq!(run.stdout(), "4\tx\tSam Rivera\n");

    // A column of several people is an array. The id is shown once, although
    // SharePoint calls it `ID` as well.
    let harness = Harness::signed_in(Access::Read).await;
    mount_list(&harness, 1).await;
    let people = json!([{"Title": "Sam Rivera"}, {"Title": "Alex Kim"}]);
    harness
        .json(
            TENANT,
            &rows_target("$top=500&$select=Id,ID,Team%2FTitle&$expand=Team"),
            json!({"value": [{"Id": 4, "ID": 4, "Team": people}]}),
        )
        .await;
    let fields = ["--field", "ID,Team/Title,Team/Title", "--plain"];
    let run = harness.run(&[ROWS, &fields].concat()).await.expect(0);
    assert_eq!(run.stdout(), "4\tSam Rivera, Alex Kim\n");

    // SharePoint answers 500 to a column that does not exist. It would only
    // do so again.
    let harness = Harness::signed_in(Access::Read).await;
    mount_list(&harness, 9).await;
    harness
        .on(
            TENANT,
            &rows_target("$top=500&$filter=Nothing%20eq%201"),
            sharepoint_error(500, "-2146232832, Microsoft.SharePoint.SPException"),
        )
        .await;
    harness
        .run(&[ROWS, &["--filter", "Nothing eq 1"]].concat())
        .await
        .expect(1);
    assert_eq!(harness.asked(TENANT).await.len(), 2);
    assert!(harness.clock.sleeps().is_empty());
}

#[tokio::test]
async fn r20_a_write_is_read_back_and_a_silent_no_op_exits_4() {
    let made = || json_response(201, new_folder("NEW", "2027"));
    let there = |id: &str, name: &str| json_response(200, new_folder(id, name));
    let mut file = new_folder("NEW", "2027");
    file["folder"] = Value::Null;
    file["file"] = json!({});
    let mut unnamed = new_folder("NEW", "2027");
    unnamed["id"] = Value::Null;
    let mut elsewhere = new_folder("NEW", "2027");
    elsewhere["parentReference"]["driveId"] = "D2".into();
    let mut odd = new_folder("NEW", "2027");
    odd["folder"] = false.into();
    let mut other_kind = file.clone();
    other_kind["name"] = "2027".into();
    let renamed = json_response(201, new_folder("NEW", "2027 1"));
    let pending = json_response(202, new_folder("NEW", "2027"));
    for (answer, read, code, check) in [
        (made(), there("NEW", "2027"), 0, "verified"),
        // It said yes and did nothing.
        (made(), graph_error(404, "itemNotFound"), 4, "different"),
        // It made something else.
        (made(), there("OTHER", "2027"), 4, "different"),
        (made(), there("NEW", "2027 1"), 4, "different"),
        (made(), json_response(200, file), 4, "different"),
        (made(), json_response(200, elsewhere), 4, "different"),
        (made(), json_response(200, odd), 4, "different"),
        (renamed, there("NEW", "2027"), 4, "different"),
        (
            json_response(201, other_kind),
            there("NEW", "2027"),
            4,
            "different",
        ),
        // It could not be told.
        (pending, there("NEW", "2027"), 4, "unverified"),
        (made(), graph_error(403, "accessDenied"), 4, "unverified"),
        (
            json_response(201, unnamed),
            there("NEW", "2027"),
            4,
            "unverified",
        ),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        mount_free_name(&harness, "2027").await;
        harness
            .on_write(GRAPH, CREATE, &create_body("2027"), answer)
            .await;
        harness.on(GRAPH, &child_target("2027"), read).await;
        let run = harness
            .run(&["folder", "create", NEW_FOLDER, "--yes", "--json"])
            .await
            .expect(code);
        let shown = run.json();
        assert_eq!(shown["results"]["check"], check, "{shown}");
        let applied = if code == 0 { json!(true) } else { Value::Null };
        assert_eq!(shown["results"]["applied"], applied);
        assert_eq!(shown["outcome"]["complete"], code == 0);
        let reasons = shown["outcome"]["reasons"].as_array().unwrap();
        assert_eq!(reasons.len(), usize::from(code != 0));
        assert_eq!(harness.written(GRAPH).await, 1);
        let requests = harness.graph.received_requests().await.unwrap();
        let write = requests.iter().find(|request| request.method == "POST");
        let bytes = serde_json::to_vec(&create_body("2027")).unwrap();
        assert_eq!(write.unwrap().body, bytes);
    }
}

/// R-21, for `folder create` and with the waits. `tests/write_answers.rs`
/// has the same answers for the other commands that write.
#[tokio::test]
async fn r21_a_write_is_sent_once_whatever_the_answer() {
    let page = ResponseTemplate::new(200).set_body_raw("<html>Sign in</html>", "text/html");
    let late = json_response(201, new_folder("NEW", "2027")).set_delay(Duration::from_secs(5));
    let asked_to_wait = graph_error(429, "activityLimitReached").insert_header("Retry-After", "1");
    let asked_too_long =
        graph_error(503, "serviceNotAvailable").insert_header("Retry-After", "120");
    for (answer, code, waits, error) in [
        // A clear no: nothing changed.
        (graph_error(400, "invalidRequest"), 1, 0, "invalidRequest"),
        (
            graph_error(401, "InvalidAuthenticationToken"),
            1,
            0,
            "TokenRefused",
        ),
        (graph_error(403, "accessDenied"), 1, 0, "AccessDenied"),
        (graph_error(409, "nameAlreadyExists"), 1, 0, "AlreadyExists"),
        // Not a clear answer: it looks, and does not repeat.
        (graph_error(408, "requestTimeout"), 4, 0, ""),
        (asked_to_wait, 4, 1, ""),
        // No longer than any other request waits.
        (asked_too_long, 4, 60, ""),
        (graph_error(500, "generalException"), 4, 0, ""),
        (graph_error(503, "serviceNotAvailable"), 4, 0, ""),
        (page, 4, 0, ""),
        (late, 4, 0, ""),
    ] {
        for appeared in [true, false] {
            let harness = Harness::signed_in(Access::Write).await;
            mount_free_name(&harness, "2027").await;
            harness
                .on_write(GRAPH, CREATE, &create_body("2027"), answer.clone())
                .await;
            let read = if appeared {
                json_response(200, new_folder("NEW", "2027"))
            } else {
                graph_error(404, "itemNotFound")
            };
            harness.on(GRAPH, &child_target("2027"), read).await;
            let args = ["folder", "create", NEW_FOLDER, "--yes", "--json"];
            let run = harness
                .run(&[&args[..], &["--timeout", "1"]].concat())
                .await
                .expect(code);
            assert_eq!(harness.written(GRAPH).await, 1);
            // Only as long as it was asked to, and only before looking.
            let waits: Vec<_> = (waits > 0)
                .then(|| Duration::from_secs(waits))
                .into_iter()
                .collect();
            assert_eq!(harness.clock.sleeps(), waits);
            let shown = run.json();
            let reads = harness.asked(GRAPH).await.len() - 1;
            // What Graph was asked after the write, in the order in which it
            // arrived.
            let all = harness.graph.received_requests().await.unwrap();
            let write = all.iter().position(|one| one.method == "POST");
            let write = write.expect("the write was sent");
            let afterwards: Vec<String> = all[write + 1..]
                .iter()
                .map(|one| format!("{} {}", one.method, sent(one)))
                .collect();
            if code == 1 {
                assert_eq!(shown["error"]["code"], error, "{shown}");
                assert!(shown.get("results").is_none(), "{shown}");
                assert_eq!(reads, 2, "nothing to read back");
                assert!(afterwards.is_empty(), "{afterwards:?}");
            } else {
                // One look at the name, and only after the write.
                let look = format!("GET {}", child_target("2027"));
                assert_eq!(afterwards, [look]);
                let applied = shown["results"].get("applied");
                assert_eq!(applied, Some(&Value::Null), "{shown}");
                assert_eq!(shown["results"]["check"], "unverified");
                assert_eq!(shown["results"]["applied"], Value::Null);
                assert_eq!(shown["results"]["result"].is_object(), appeared);
                assert_eq!(reads, 3);
            }
        }
    }
}

/// R-24: what looks like a number, a truth value or nothing stays the text
/// that was typed.
#[tokio::test]
async fn r24_a_text_is_stored_as_typed() {
    use ms_spo_cli::model::list::{Column, List};
    let list = "/sites/finance/_api/web/lists(guid'00000000-0000-4000-8000-000000000071')";
    for text in ["007", "1.0", "1e5", "true", "null", ""] {
        let harness = Harness::signed_in(Access::Write).await;
        let id = "00000000-0000-4000-8000-000000000071";
        let select = List::SELECT.replace('/', "%2F");
        harness
            .json(
                TENANT,
                &format!("{list}?$select={select}&$expand=RootFolder"),
                json!({"Id": id, "Title": "Invoices", "BaseType": 0}),
            )
            .await;
        harness
            .json(
                TENANT,
                &format!("{list}/fields?$select={}", Column::SELECT),
                json!({"value": [{"Id": "1", "EntityPropertyName": "Title", "Hidden": false,
                                  "TypeAsString": "Text", "ReadOnlyField": false}]}),
            )
            .await;
        let body = json!({ "Title": text });
        let made = json_response(201, json!({"Id": 7}));
        harness
            .on_write(TENANT, &format!("{list}/items"), &body, made)
            .await;
        harness
            .json(
                TENANT,
                &format!("{list}/items(7)?$select=Id,Title,FileSystemObjectType"),
                json!({"Id": 7, "Title": text}),
            )
            .await;
        let field = format!("Title={text}");
        let args = ["item", "create", "/sites/finance", id, "--field", &field];
        let run = harness.run(&[&args[..], &["--yes"]].concat()).await;
        run.expect(0);
        assert_eq!(harness.written(TENANT).await, 1);
    }
}

/// R-29: a filter that matches nothing gives an empty list, and never all.
#[tokio::test]
async fn r29_a_template_that_no_site_has_gives_an_empty_list() {
    let site = |template: Value| {
        json!({"Url": format!("https://{TENANT}/sites/finance"), "Title": "Finance",
               "Template": template})
    };
    for (template, code, complete) in [
        (json!("STS#3"), 0, json!(true)),
        (Value::Null, 4, json!(false)),
        (json!(""), 4, json!(false)),
    ] {
        let harness = Harness::signed_in(Access::AdminRead).await;
        harness
            .on_sites(
                &all_sites(false, "0"),
                sites_page(json!([site(template)]), Value::Null),
            )
            .await;
        let args = ["admin", "site", "list", "--template", "GROUP#0", "--json"];
        let answer = harness.run(&args).await.expect(code).json();
        assert_eq!(answer["count"], 0);
        assert_eq!(answer["results"], json!([]));
        assert_eq!(answer["outcome"]["complete"], complete);
    }
}

/// Every simulated run is searched for secrets. This shows that the search
/// finds one, in the output and in a file, at the end of much else.
#[tokio::test]
async fn the_search_for_secrets_finds_one() {
    let harness = Harness::new().await;
    let run = harness.run(&["version"]).await;
    let finds = |value: &str| {
        let look = std::panic::AssertUnwindSafe(|| {
            harness.assert_absent(&run, &["canary-made-up-0008", value])
        });
        std::panic::catch_unwind(look).is_err()
    };
    assert!(finds(env!("CARGO_PKG_VERSION")));
    assert!(!finds("canary-made-up-0009"));
    let much = "canary-made-up-000 ".repeat(100_000) + "canary-made-up-0009";
    std::fs::write(harness.root.path().join("left"), much).unwrap();
    assert!(finds("canary-made-up-0009"));
}
