//! Shared harness for in-process flows: an injected `Env` with an in-memory
//! credential store, a manual clock, and one mock server for each host. A
//! request that reaches the wrong host, carries another host's token, or was
//! not expected fails the test that made it.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use ms_spo_cli::cli::{execute_with, Outcome};
use ms_spo_cli::config::{self, AccountRecord, Config};
use ms_spo_cli::env::{test_epoch, BrowserOpener, Captured, Env, ManualClock};
use ms_spo_cli::hosts::{Resource, TenantHosts};
use ms_spo_cli::redact::Redactor;
use ms_spo_cli::secrets::{AccountLocks, MemoryStore};
use ms_spo_cli::token::{Access, AccessToken, Credential, SecretString};
use serde_json::{json, Value};
use url::form_urlencoded;
use wiremock::matchers::{any, body_json, header, method};
use wiremock::{Match, Mock, MockServer, Request, Respond, ResponseTemplate};

pub const CLIENT_ID: &str = "00000000-0000-4000-8000-000000000001";
pub const TENANT_ID: &str = "00000000-0000-4000-8000-000000000002";
pub const ALEX_OID: &str = "00000000-0000-4000-8000-000000000011";
pub const ALEX: &str = "alex.wilber@contoso.example";
pub const TENANT: &str = "contoso.sharepoint.com";
pub const MY: &str = "contoso-my.sharepoint.com";
pub const ADMIN: &str = "contoso-admin.sharepoint.com";
pub const GRAPH: &str = "graph.microsoft.com";
/// A host outside the tenant. Nothing may ever reach it.
pub const FOREIGN: &str = "files.contoso.example";

/// Every secret the mock servers hand out. None may appear in output or in
/// any file of a run.
pub const CANARIES: &[&str] = &[
    "canary-device-code-0001",
    "canary-auth-code-0001",
    "canary-graph-access",
    "canary-tenant-access",
    "canary-my-access",
    "canary-admin-access",
    "canary-refresh",
    "canary-tempauth",
];

pub fn fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/auth")
        .join(name);
    serde_json::from_slice(&std::fs::read(&path).unwrap())
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// An unsigned JSON Web Token carrying the claims.
pub fn id_token(claims: &Value) -> String {
    let encode =
        |value: &Value| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.to_string());
    format!(
        "{}.{}.",
        encode(&json!({"alg": "none", "typ": "JWT"})),
        encode(claims)
    )
}

/// `token-graph.json` with an id token for the claims.
pub fn graph_token(claims: &Value) -> Value {
    let mut body = fixture("token-graph.json");
    body["id_token"] = Value::from(id_token(claims));
    body
}

/// A token response with the given values.
pub fn token(access: &str, refresh: &str, scope: &str) -> Value {
    json!({
        "token_type": "Bearer",
        "scope": scope,
        "expires_in": 3599,
        "access_token": access,
        "refresh_token": refresh,
    })
}

pub fn token_path(leaf: &str) -> String {
    format!("/{TENANT_ID}/oauth2/v2.0/{leaf}")
}

/// Matches a form body holding every given pair.
pub struct Form(pub Vec<(&'static str, String)>);

impl Form {
    pub fn new(pairs: &[(&'static str, &str)]) -> Self {
        Self(
            pairs
                .iter()
                .map(|(key, value)| (*key, (*value).to_owned()))
                .collect(),
        )
    }
}

impl Match for Form {
    fn matches(&self, request: &Request) -> bool {
        let pairs: Vec<(String, String)> =
            form_urlencoded::parse(&request.body).into_owned().collect();
        self.0.iter().all(|(key, value)| {
            pairs
                .iter()
                .any(|(name, found)| name == key && found == value)
        })
    }
}

/// The form fields of a recorded request.
pub fn form_of(request: &Request) -> Vec<(String, String)> {
    form_urlencoded::parse(&request.body).into_owned().collect()
}

/// Matches the whole path and query, byte for byte as sent.
pub struct Exactly(pub String);

impl Match for Exactly {
    fn matches(&self, request: &Request) -> bool {
        sent(request) == self.0
    }
}

/// A request's path and query as sent.
pub fn sent(request: &Request) -> String {
    match request.url.query() {
        Some(query) => format!("{}?{query}", request.url.path()),
        None => request.url.path().to_owned(),
    }
}

/// The scope that goes with each access level on Graph.
pub fn graph_scope(access: Access) -> String {
    let scope = ms_spo_cli::auth::graph_permissions(access).join(" ");
    // As in a tenant that let the app change its settings.
    match access {
        Access::Admin => scope.replace("Settings.Read.All", "Settings.ReadWrite.All"),
        _ => scope,
    }
}

/// One user's machine, and mock servers for every host it could reach.
pub struct Harness {
    pub store: Arc<MemoryStore>,
    pub clock: Arc<ManualClock>,
    pub root: tempfile::TempDir,
    pub identity: MockServer,
    pub graph: MockServer,
    pub tenant: MockServer,
    pub my: MockServer,
    pub admin: MockServer,
    pub foreign: MockServer,
    /// The requests other than `GET` that a test expects, and how often.
    /// Every run counts what was sent against them.
    allowed: Mutex<Vec<Allowance>>,
    /// How many requests of each host the runs have looked at.
    looked_at: Mutex<BTreeMap<&'static str, usize>>,
    /// The requests that no mock matched, which got the answer of
    /// `refuse_the_unexpected`: a name for the host, the method, and the
    /// path and query. A run takes them out and fails if there are any, and
    /// so does the end of the harness.
    pub unmounted: Unmounted,
}

/// What a request other than `GET` has to carry to be the one that a test
/// expects.
#[derive(Clone, Debug)]
pub enum Sent {
    Anything,
    Nothing,
    /// This JSON, whatever its spacing and the order of its members.
    Json(Value),
    /// Exactly this text.
    Text(String),
}

impl Match for Sent {
    fn matches(&self, request: &Request) -> bool {
        match self {
            Self::Anything => true,
            Self::Nothing => request.body.is_empty(),
            Self::Json(value) => {
                serde_json::from_slice::<Value>(&request.body).is_ok_and(|sent| sent == *value)
            }
            Self::Text(text) => request.body == text.as_bytes(),
        }
    }
}

/// One request other than `GET` that a test expects. A write has a number of
/// times that it may still be sent. A read that is a `POST` has none.
struct Allowance {
    host: String,
    verb: String,
    target: String,
    body: Sent,
    left: Option<usize>,
}

/// The address of the older client protocol, for reads and writes alike.
pub const PROCESS_QUERY: &str = "/_vti_bin/client.svc/ProcessQuery";

/// The whole request of `Tenant.SetSiteAdmin`, written out: `login` as XML
/// has it, and whether it makes an administrator or unmakes one.
pub fn set_site_admin_xml(site: &str, login: &str, add: bool) -> String {
    format!(
        "<Request AddExpandoFieldTypeSuffix=\"true\" SchemaVersion=\"15.0.0.0\" \
         LibraryVersion=\"16.0.0.0\" ApplicationName=\"spo\" \
         xmlns=\"http://schemas.microsoft.com/sharepoint/clientquery/2009\"><Actions>\
         <ObjectPath Id=\"2\" ObjectPathId=\"1\" /><ObjectPath Id=\"4\" ObjectPathId=\"3\" />\
         </Actions><ObjectPaths>\
         <Constructor Id=\"1\" TypeId=\"{{268004ae-ef6b-4e9b-8425-127220d84719}}\" />\
         <Method Id=\"3\" ParentId=\"1\" Name=\"SetSiteAdmin\"><Parameters>\
         <Parameter Type=\"String\">{site}</Parameter>\
         <Parameter Type=\"String\">{login}</Parameter>\
         <Parameter Type=\"Boolean\">{add}</Parameter></Parameters></Method></ObjectPaths>\
         </Request>"
    )
}

pub type Unmounted = Arc<Mutex<Vec<(&'static str, String, String)>>>;

/// The name `Harness::unmounted` gives the identity platform, which has no
/// host name of its own here.
pub const IDENTITY: &str = "identity";

impl Harness {
    pub async fn new() -> Self {
        Self::with_store(MemoryStore::default()).await
    }

    pub async fn with_store(store: MemoryStore) -> Self {
        let harness = Self {
            store: Arc::new(store),
            clock: Arc::new(ManualClock::new(test_epoch())),
            root: tempfile::tempdir().unwrap(),
            identity: MockServer::start().await,
            graph: MockServer::start().await,
            tenant: MockServer::start().await,
            my: MockServer::start().await,
            admin: MockServer::start().await,
            foreign: MockServer::start().await,
            allowed: Mutex::default(),
            looked_at: Mutex::default(),
            unmounted: Arc::default(),
        };
        // wiremock answers 404 to what it does not know, which the tool
        // would take for SharePoint's own answer.
        let names = [IDENTITY, GRAPH, TENANT, MY, ADMIN, FOREIGN];
        for (server, name) in harness.servers().into_iter().zip(names) {
            refuse_the_unexpected(server, name, harness.unmounted.clone()).await;
        }
        harness
    }

    /// A harness with Alex signed in at this level, a token for each host.
    pub async fn signed_in(access: Access) -> Self {
        let harness = Self::new().await;
        harness.store_sign_in(access, &graph_scope(access));
        harness
    }

    pub fn store_sign_in(&self, access: Access, graph_scope: &str) {
        self.store_sign_in_of(ALEX_OID, access, graph_scope);
    }

    /// The same address, for the person with this object id.
    pub fn store_sign_in_of(&self, oid: &str, access: Access, graph_scope: &str) {
        let expires_at = self.now() + jiff::SignedDuration::from_mins(60);
        let token = |name: &str, scope: &str| AccessToken {
            token: SecretString::new(format!("canary-{name}-access-0001")),
            expires_at,
            scope: scope.to_owned(),
        };
        let sharepoint = ms_spo_cli::auth::sharepoint_permission(access);
        let mut tokens = BTreeMap::from([
            (Resource::Graph, token("graph", graph_scope)),
            (Resource::Tenant, token("tenant", sharepoint)),
            (Resource::My, token("my", sharepoint)),
        ]);
        if access.resources().contains(&Resource::Admin) {
            tokens.insert(Resource::Admin, token("admin", sharepoint));
        }
        self.store_credential(&Credential {
            email: ALEX.into(),
            tid: TENANT_ID.into(),
            oid: oid.into(),
            client_id: CLIENT_ID.into(),
            tenant_id: TENANT_ID.into(),
            hosts: Some(TenantHosts::parse(TENANT).unwrap()),
            access,
            refresh_token: SecretString::new("canary-refresh-0001"),
            certificate: None,
            tokens,
            sign_in: "sign-in-0001".into(),
        });
    }

    pub fn store_credential(&self, credential: &Credential) {
        credential.save(self.store.as_ref()).unwrap();
        // The real redactor would refuse to write a registered secret.
        let redactor = Redactor::new();
        let dir = self.config_dir();
        config::save_account(
            &dir,
            &AccountRecord {
                email: credential.email.clone(),
                upn: None,
                oid: credential.oid.clone(),
                display_name: Some("Alex Wilber".into()),
                tenant_id: credential.tid.clone(),
                client_id: credential.client_id.clone(),
                login_time: "2026-01-05T09:00:00Z".into(),
                extra: BTreeMap::new(),
            },
            &redactor,
        )
        .unwrap();
        let mut stored = Config::load(&dir, &mut std::io::sink()).unwrap();
        stored.default_account = credential.email.clone();
        stored.set_client(
            &credential.email,
            &credential.client_id,
            &credential.tenant_id,
        );
        stored.save(&dir, &redactor).unwrap();
    }

    pub fn now(&self) -> jiff::Timestamp {
        use ms_spo_cli::env::Clock;
        self.clock.now()
    }

    pub fn servers(&self) -> [&MockServer; 6] {
        [
            &self.identity,
            &self.graph,
            &self.tenant,
            &self.my,
            &self.admin,
            &self.foreign,
        ]
    }

    pub fn server(&self, host: &str) -> &MockServer {
        match host {
            GRAPH => &self.graph,
            TENANT => &self.tenant,
            MY => &self.my,
            ADMIN => &self.admin,
            FOREIGN => &self.foreign,
            _ => panic!("no mock server for {host}"),
        }
    }

    /// Answers `GET https://<host><target>`, where `target` is the exact
    /// path and query.
    pub async fn on(&self, host: &str, target: &str, response: impl Respond + 'static) {
        Mock::given(method("GET"))
            .and(Exactly(target.to_owned()))
            .respond_with(response)
            .mount(self.server(host))
            .await;
    }

    pub async fn json(&self, host: &str, target: &str, body: Value) {
        self.on(host, target, json_response(200, body)).await;
    }

    /// As `on`, for the first `times` requests; a later mount answers the
    /// rest.
    pub async fn first(&self, host: &str, target: &str, times: u64, response: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(Exactly(target.to_owned()))
            .respond_with(response)
            .up_to_n_times(times)
            .with_priority(1)
            .mount(self.server(host))
            .await;
    }

    /// Lets a run send this write `times` more times. The helpers below
    /// call it; a test that mounts a write of its own has to.
    pub fn expect_write(&self, host: &str, verb: &str, target: &str, body: Sent, times: usize) {
        self.allow(host, verb, target, body, Some(times));
    }

    /// Lets a run ask this as often as it likes: a read that is not a `GET`
    /// (`routes::ReadPost`). Where a write goes to the same address, as with
    /// `ProcessQuery`, give the body.
    pub fn expect_read(&self, host: &str, verb: &str, target: &str, body: Sent) {
        self.allow(host, verb, target, body, None);
    }

    fn allow(&self, host: &str, verb: &str, target: &str, body: Sent, left: Option<usize>) {
        assert_ne!(verb, "GET", "a GET needs no allowance");
        let any = matches!(body, Sent::Anything);
        // A read that would take any body would take a write for a read.
        assert!(
            left.is_some() || !any,
            "a read of {target} that is a {verb} has to name its body"
        );
        // Reads and writes go to this one address, and only the whole body
        // tells them apart, and one write from another.
        assert!(
            !target.ends_with(PROCESS_QUERY) || matches!(body, Sent::Text(_)),
            "a request to {target} has to name its whole body"
        );
        self.allowed.lock().unwrap().push(Allowance {
            host: host.to_owned(),
            verb: verb.to_owned(),
            target: target.to_owned(),
            body,
            left,
        });
    }

    /// Counts a request other than `GET` against what the test expects.
    /// An allowance that names a body goes before one that takes any.
    fn count(&self, host: &str, request: &Request) -> std::result::Result<(), String> {
        let target = sent(request);
        let verb = request.method.as_str();
        let mut allowed = self.allowed.lock().unwrap();
        let mut fitting: Vec<&mut Allowance> = allowed
            .iter_mut()
            .filter(|one| one.host == host && one.verb == verb && one.target == target)
            .filter(|one| one.body.matches(request))
            .collect();
        fitting.sort_by_key(|one| matches!(one.body, Sent::Anything));
        if fitting.is_empty() {
            return Err(format!(
                "no test expected {verb} {host}{target} with this body"
            ));
        }
        match fitting.iter_mut().find(|one| one.left != Some(0)) {
            Some(one) => {
                one.left = one.left.map(|left| left - 1);
                Ok(())
            }
            None => Err(format!(
                "{verb} {host}{target} was sent more often than the test let it"
            )),
        }
    }

    /// Answers a `POST` with exactly this body, and lets a run send it once.
    /// Any other `POST` fails the test, and so does the same one with
    /// another body, or sent again. A test that expects it twice mounts it
    /// twice.
    pub async fn on_write(
        &self,
        host: &str,
        target: &str,
        body: &Value,
        response: impl Respond + 'static,
    ) {
        self.expect_write(host, "POST", target, Sent::Json(body.clone()), 1);
        Mock::given(method("POST"))
            .and(Exactly(target.to_owned()))
            .and(header("content-type", "application/json"))
            .and(body_json(body))
            .respond_with(response)
            .up_to_n_times(1)
            .mount(self.server(host))
            .await;
    }

    /// Answers a read that is a `POST` (`routes::ReadPost`) with exactly this
    /// body, as often as it is asked. Never for a write.
    pub async fn on_read_post(
        &self,
        host: &str,
        target: &str,
        body: &Value,
        response: ResponseTemplate,
    ) {
        self.expect_read(host, "POST", target, Sent::Json(body.clone()));
        Mock::given(method("POST"))
            .and(Exactly(target.to_owned()))
            .and(header("content-type", "application/json"))
            .and(body_json(body))
            .respond_with(response)
            .mount(self.server(host))
            .await;
    }

    /// Answers a read in turn, the last answer for good. For a read that is
    /// a `POST`, with exactly this body.
    pub async fn reads_in_turn(
        &self,
        verb: &str,
        host: &str,
        target: &str,
        body: &Sent,
        all: Vec<ResponseTemplate>,
    ) {
        if verb != "GET" {
            self.expect_read(host, verb, target, body.clone());
        }
        let last = all.len() - 1;
        for (number, answer) in all.into_iter().enumerate() {
            let mock = Mock::given(method(verb))
                .and(Exactly(target.to_owned()))
                .and(body.clone())
                .respond_with(answer);
            if number == last {
                mock.mount(self.server(host)).await;
            } else {
                mock.up_to_n_times(1).mount(self.server(host)).await;
            }
        }
    }

    /// Answers a write with this body in turn, each answer once, and lets a
    /// run send it as often as there are answers.
    pub async fn writes_in_turn(
        &self,
        verb: &str,
        host: &str,
        target: &str,
        body: &Sent,
        all: Vec<ResponseTemplate>,
    ) {
        self.expect_write(host, verb, target, body.clone(), all.len());
        for answer in all {
            Mock::given(method(verb))
                .and(Exactly(target.to_owned()))
                .and(body.clone())
                .respond_with(answer)
                .up_to_n_times(1)
                .mount(self.server(host))
                .await;
        }
    }

    /// Answers for one page of a list of sites, which is asked for with
    /// exactly the body of `route`. `tests/routes.rs` pins its text.
    pub async fn on_sites(&self, route: &ms_spo_cli::routes::ReadPost, response: ResponseTemplate) {
        let target = "/_vti_bin/client.svc/ProcessQuery".to_owned();
        let body = Sent::Text(route.body().as_str().unwrap().to_owned());
        self.expect_read(ADMIN, "POST", &target, body.clone());
        Mock::given(method("POST"))
            .and(Exactly(target))
            .and(header("content-type", "text/xml"))
            .and(body)
            .respond_with(response)
            .mount(&self.admin)
            .await;
    }

    /// Answers a `PATCH` with exactly this body, which has to pin this
    /// version, and lets a run send it once.
    pub async fn on_patch(
        &self,
        host: &str,
        target: &str,
        e_tag: &str,
        body: &Value,
        response: impl Respond + 'static,
    ) {
        self.expect_write(host, "PATCH", target, Sent::Json(body.clone()), 1);
        // `header` would split it at its comma.
        let e_tag = e_tag.to_owned();
        Mock::given(method("PATCH"))
            .and(Exactly(target.to_owned()))
            .and(header("content-type", "application/json"))
            .and(body_json(body))
            .and(move |request: &Request| {
                let sent = request.headers.get("if-match");
                sent.is_some_and(|sent| *sent == *e_tag)
            })
            .respond_with(response)
            .up_to_n_times(1)
            .mount(self.server(host))
            .await;
    }

    /// Answers a change that has no body, and lets a run send it once. A
    /// `DELETE` has to pin this version.
    pub async fn on_change(
        &self,
        verb: &str,
        host: &str,
        target: &str,
        e_tag: Option<&str>,
        response: impl Respond + 'static,
    ) {
        self.expect_write(host, verb, target, Sent::Nothing, 1);
        let mut mock = Mock::given(method(verb))
            .and(Exactly(target.to_owned()))
            .and(Sent::Nothing);
        if verb == "POST" {
            mock = mock.and(header("content-length", "0"));
        }
        if let Some(e_tag) = e_tag {
            // `header` would split it at its comma.
            let e_tag = e_tag.to_owned();
            mock = mock.and(move |request: &Request| {
                request
                    .headers
                    .get("if-match")
                    .is_some_and(|sent| *sent == *e_tag)
            });
        }
        mock.respond_with(response)
            .up_to_n_times(1)
            .mount(self.server(host))
            .await;
    }

    /// Lets a run send bytes to `SESSION`, and cancel it, `times` times.
    pub async fn on_session(
        &self,
        verb: &str,
        range: Option<&str>,
        times: u64,
        response: ResponseTemplate,
    ) {
        let often = usize::try_from(times).unwrap();
        self.expect_write(TENANT, verb, SESSION, Sent::Anything, often);
        let mut mock = Mock::given(method(verb)).and(Exactly(SESSION.to_owned()));
        if let Some(range) = range {
            mock = mock.and(header("content-range", range));
        }
        mock.respond_with(response)
            .up_to_n_times(times)
            .mount(&self.tenant)
            .await;
    }

    /// The methods of the requests to `SESSION`, in order, with the range of
    /// those that have one.
    pub async fn session(&self) -> Vec<String> {
        let requests = self.tenant.received_requests().await.unwrap();
        let to_session = requests.iter().filter(|request| sent(request) == SESSION);
        to_session
            .map(|request| match request.headers.get("content-range") {
                Some(range) => format!("{} {}", request.method, range.to_str().unwrap()),
                None => request.method.to_string(),
            })
            .collect()
    }

    /// How many writes a host was sent.
    pub async fn written(&self, host: &str) -> usize {
        let requests = self.server(host).received_requests().await.unwrap();
        let sent = requests.iter().filter(|request| request.method != "GET");
        sent.count()
    }

    /// Answers the redemption of a refresh token for `host`.
    pub async fn redeem(&self, scope: &str, response: ResponseTemplate) {
        Mock::given(method("POST"))
            .and(Exactly(token_path("token")))
            .and(Form::new(&[
                ("grant_type", "refresh_token"),
                ("scope", scope),
            ]))
            .respond_with(response)
            .mount(&self.identity)
            .await;
    }

    /// The paths and queries a host was asked for, in order.
    pub async fn asked(&self, host: &str) -> Vec<String> {
        self.server(host)
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(sent)
            .collect()
    }

    pub fn account_locks(&self) -> AccountLocks {
        AccountLocks {
            dir: self.root.path().join("locks"),
            wait: Duration::from_secs(5),
        }
    }

    pub fn config_dir(&self) -> PathBuf {
        self.root.path().join("spo")
    }

    /// A path in the run's own directory, for `--out` and `--trace`.
    pub fn file(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    pub fn env(&self) -> (Env, Captured) {
        let (mut env, captured) = Env::in_memory();
        env.credentials = self.store.clone();
        env.clock = self.clock.clone();
        env.config_dir = Some(self.config_dir());
        env.identity_base = url::Url::parse(&self.identity.uri()).unwrap();
        env.host_map = Some(
            [GRAPH, TENANT, MY, ADMIN, FOREIGN]
                .into_iter()
                .map(|host| {
                    (
                        host.to_owned(),
                        url::Url::parse(&self.server(host).uri()).unwrap(),
                    )
                })
                .collect(),
        );
        env.prepare_http = Some(|builder| builder.tls_built_in_root_certs(false));
        env.account_locks = Some(self.account_locks());
        (env, captured)
    }

    pub async fn run(&self, args: &[&str]) -> Run {
        self.run_with(args, |_, _| {}).await
    }

    /// `run`, with the `Env` changed first. Every run is checked: no host
    /// got a write that no test expected or more often than it expected, a
    /// request that carries another host's token, or one that nothing was
    /// mounted for; and no secret was printed or left in a file.
    pub async fn run_with(
        &self,
        args: &[&str],
        configure: impl FnOnce(&mut Env, &Captured),
    ) -> Run {
        let (mut env, captured) = self.env();
        configure(&mut env, &captured);
        let mut argv = vec!["spo"];
        argv.extend_from_slice(args);
        // A command that waits for something that never comes fails the
        // test rather than hanging it.
        let outcome = tokio::time::timeout(Duration::from_secs(60), execute_with(env, argv))
            .await
            .expect("the command finished within 60 seconds");
        let run = Run { outcome, captured };
        self.check_requests(&run).await;
        self.assert_absent(&run, CANARIES);
        run
    }

    async fn check_requests(&self, run: &Run) {
        let printed = format!("{}{}", run.stdout(), run.stderr());
        self.check_new(&printed).await;
        // A `MockServer` that is dropped waits for its lock without the
        // runtime. If this task has used up what tokio lets one poll do, as
        // the reads above can, that wait never ends. Yielding starts anew,
        // and lets a request that is still on its way arrive.
        tokio::task::yield_now().await;
        // Last, so that nothing that came meanwhile is missed. What comes
        // later still, the next run finds, or the end of the harness.
        if let Some(why) = self.unmounted() {
            panic!("{why}\n{printed}");
        }
        assert!(
            !printed.contains("unexpectedRequest"),
            "a request no test expected:\n{printed}"
        );
    }

    /// Checks the requests that have arrived at any host since this last
    /// looked. `printed` is what the run said, for the message of a failure.
    async fn check_new(&self, printed: &str) {
        let agent = concat!("NONISV|ms-spo-cli|spo/", env!("CARGO_PKG_VERSION"));
        let before = |name: &'static str| self.looked_at.lock().unwrap().get(name).copied();
        let all = self.identity.received_requests().await.unwrap();
        for request in all.iter().skip(before(IDENTITY).unwrap_or(0)) {
            let target = sent(request);
            assert_eq!(request.headers["user-agent"], agent, "{target}");
            // A token for a host is not for the one that gives them out.
            let bearer = request.headers.get("authorization");
            assert_eq!(bearer, None, "a token went to the sign-in for {target}");
            assert!(
                matches!(request.method.as_str(), "GET" | "POST"),
                "{} to the sign-in for {target}",
                request.method
            );
        }
        self.looked_at.lock().unwrap().insert(IDENTITY, all.len());
        for (host, name) in [
            (GRAPH, "graph"),
            (TENANT, "tenant"),
            (MY, "my"),
            (ADMIN, "admin"),
            (FOREIGN, "none"),
        ] {
            let all = self.server(host).received_requests().await.unwrap();
            // Each request once, because a write uses up what the test let.
            for request in all.iter().skip(before(host).unwrap_or(0)) {
                let target = sent(request);
                assert_ne!(host, FOREIGN, "a request left the tenant: {target}");
                match request.method.as_str() {
                    "GET" => {}
                    "POST" | "PUT" | "PATCH" | "DELETE" => {
                        if let Err(why) = self.count(host, request) {
                            panic!("{why}\n{printed}");
                        }
                    }
                    other => panic!("{other} {host}{target}"),
                }
                assert_eq!(request.headers["user-agent"], agent);
                assert!(
                    !request.headers.contains_key("prefer"),
                    "no request may ask Graph to redeem a link"
                );
                let bearer = request
                    .headers
                    .get("authorization")
                    .map(|value| value.to_str().unwrap().to_owned());
                if target.contains("tempauth=") {
                    assert_eq!(bearer, None, "a token went to a pre-authenticated address");
                } else {
                    assert!(
                        bearer.as_deref().is_some_and(
                            |value| value.starts_with(&format!("Bearer canary-{name}-access"))
                        ),
                        "{host} got a token that is not its own for {target}"
                    );
                    // Graph answers 400 to SharePoint's older form of the
                    // metadata parameter.
                    let accept = if host == GRAPH {
                        "application/json"
                    } else {
                        "application/json;odata=nometadata"
                    };
                    let sent: Vec<_> = request.headers.get_all("accept").iter().collect();
                    assert_eq!(sent, [accept], "{host}{target}");
                }
            }
            self.looked_at.lock().unwrap().insert(host, all.len());
        }
    }

    /// Takes out the requests that nothing was mounted for, and says which
    /// they were.
    fn unmounted(&self) -> Option<String> {
        // A test that failed in a server's thread says so itself.
        let mut found = self.unmounted.lock().ok()?;
        let all: Vec<String> = std::mem::take(&mut *found)
            .into_iter()
            .map(|(host, verb, target)| format!("nothing is mounted for {verb} {host}{target}"))
            .collect();
        (!all.is_empty()).then(|| all.join("\n"))
    }

    /// The stored credential for an account, parsed.
    pub fn stored(&self, email: &str) -> Option<Value> {
        let key = format!("spo:token:{email}");
        let text = ms_spo_cli::secrets::find_value(self.store.as_ref(), &key)
            .unwrap_or_else(|error| panic!("reading {key}: {error}"))?;
        Some(serde_json::from_str(&text).unwrap())
    }

    pub fn config(&self) -> Value {
        let path = self.config_dir().join("config.json");
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    pub fn account_file(&self, email: &str) -> PathBuf {
        self.config_dir()
            .join("accounts")
            .join(format!("{email}.json"))
    }

    /// Fails if any of `values` is in the output or in the name or contents
    /// of any file under the harness's directory. The failure names the
    /// value's position in `values`, never the value.
    pub fn assert_absent(&self, run: &Run, values: &[&str]) {
        let mut sources = vec![
            ("stdout".to_owned(), run.captured.stdout.bytes()),
            ("stderr".to_owned(), run.captured.stderr.bytes()),
        ];
        // Names too, of files and directories: a name built from an
        // account claim could carry a token.
        for (index, path) in paths_under(self.root.path()).into_iter().enumerate() {
            sources.push((
                format!("the name of file {index}"),
                path.display().to_string().into_bytes(),
            ));
            if path.is_file() {
                sources.push((format!("file {index}"), std::fs::read(&path).unwrap()));
            }
        }
        for (name, bytes) in sources {
            for (index, value) in values.iter().enumerate() {
                assert!(
                    memchr::memmem::find(&bytes, value.as_bytes()).is_none(),
                    "value {index} found in {name}"
                );
            }
        }
    }
}

/// A request that came after the last run looked, or outside any run, is
/// checked like any other: against what the test let be sent, and for
/// whether anything was mounted for it.
impl Drop for Harness {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        // On a thread of its own: this one may be in a runtime that has no
        // more turns to give, and then reading what a server got never ends.
        if let Some(why) = self.unmounted() {
            panic!("{why}");
        }
        let harness = &*self;
        let checked = std::thread::scope(|scope| {
            let check = || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap();
                runtime.block_on(harness.check_new(""));
            };
            scope.spawn(check).join()
        });
        if let Err(why) = checked {
            std::panic::resume_unwind(why);
        }
        if let Some(why) = self.unmounted() {
            panic!("{why}");
        }
    }
}

/// Answers 418 to what no other mock matches, and keeps what it was.
async fn refuse_the_unexpected(server: &MockServer, name: &'static str, unmounted: Unmounted) {
    Mock::given(any())
        .respond_with(move |request: &Request| {
            let entry = (name, request.method.to_string(), sent(request));
            unmounted.lock().unwrap().push(entry);
            json_response(
                418,
                json!({"error": {"code": "unexpectedRequest", "message": "no mock for this"}}),
            )
        })
        .with_priority(255)
        .mount(server)
        .await;
}

pub struct Run {
    pub outcome: Outcome,
    pub captured: Captured,
}

impl Run {
    pub fn code(&self) -> i32 {
        self.outcome.exit_code
    }

    /// Fails unless the exit code is `code`, showing what was printed.
    pub fn expect(self, code: i32) -> Self {
        assert_eq!(self.code(), code, "{}{}", self.stdout(), self.stderr());
        self
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.captured.stdout.text())
            .unwrap_or_else(|error| panic!("{error}: {}", self.captured.stdout.text()))
    }

    pub fn stderr(&self) -> String {
        self.captured.stderr.text()
    }

    pub fn stdout(&self) -> String {
        self.captured.stdout.text()
    }
}

/// A list that ended without a total to compare: `complete` is `null`, not
/// `true`, a note says why, and nothing calls it incomplete.
pub fn assert_no_total(answer: &Value, service: &str) {
    let outcome = &answer["outcome"];
    // A key that is not there reads as null too.
    assert_eq!(outcome.get("complete"), Some(&Value::Null), "{outcome}");
    assert_eq!(outcome["reasons"], serde_json::json!([]), "{outcome}");
    let note = outcome["note"].as_str().unwrap_or_default();
    let said = format!("{service} sent its list to the end and gives no total to compare");
    assert!(note.contains(&said), "{outcome}");
}

pub fn json_response(status: u16, body: Value) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(body)
}

/// A refusal as Graph sends one.
pub fn graph_error(status: u16, code: &str) -> ResponseTemplate {
    json_response(
        status,
        json!({"error": {
            "code": code,
            "message": "The server's own words.",
            "innerError": {"request-id": "00000000-0000-4000-8000-000000000031"},
        }}),
    )
}

/// A refusal as SharePoint sends one, from a tenant whose language is
/// German.
pub fn sharepoint_error(status: u16, code: &str) -> ResponseTemplate {
    json_response(
        status,
        json!({"odata.error": {
            "code": code,
            "message": {"lang": "de-DE", "value": "Zugriff verweigert. Sie haben keine Berechtigung."},
        }}),
    )
    .insert_header("sprequestguid", "00000000-0000-4000-8000-000000000032")
}

/// Mounts a device-code sign-in: the device code, one pending poll, then
/// the Graph token with the given claims.
pub async fn mount_device_code(harness: &Harness, claims: &Value) {
    Mock::given(method("POST"))
        .and(Exactly(token_path("devicecode")))
        .respond_with(json_response(200, fixture("device-code.json")))
        .mount(&harness.identity)
        .await;
    let grant = || {
        Form::new(&[
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", "canary-device-code-0001"),
            ("client_id", CLIENT_ID),
        ])
    };
    Mock::given(method("POST"))
        .and(Exactly(token_path("token")))
        .and(grant())
        .respond_with(json_response(400, fixture("authorization-pending.json")))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&harness.identity)
        .await;
    Mock::given(method("POST"))
        .and(Exactly(token_path("token")))
        .and(grant())
        .respond_with(json_response(200, graph_token(claims)))
        .with_priority(2)
        .mount(&harness.identity)
        .await;
}

pub const ROOT_SITE: &str = "/v1.0/sites/root?$select=id,webUrl,siteCollection";

/// The redemptions of a sign-in at any level.
pub async fn mount_redemptions(harness: &Harness) {
    for (host, name) in [(TENANT, "tenant"), (MY, "my"), (ADMIN, "admin")] {
        harness
            .redeem(
                &format!("https://{host}/.default offline_access"),
                json_response(
                    200,
                    token(
                        &format!("canary-{name}-access-0001"),
                        "canary-refresh-0002",
                        "AllSites.Read",
                    ),
                ),
            )
            .await;
    }
}

/// Every file and directory under `dir`, not following links.
fn paths_under(dir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return paths;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        paths.push(path.clone());
        if std::fs::symlink_metadata(&path).unwrap().is_dir() {
            paths.extend(paths_under(&path));
        }
    }
    paths
}

/// Plays the browser for `auth login --browser`: given the sign-in
/// address, it sends each visit to the loopback listener that the
/// address's `redirect_uri` names, over IPv4, as a browser following the
/// identity platform's redirect would. `{state}` in a visit becomes the
/// address's `state`. A visit of `<idle>` opens a connection that sends
/// nothing and stays open until the visits end, as a browser's speculative
/// connection does. It records the address and the status line of each
/// answer.
#[derive(Default)]
pub struct ScriptedBrowser {
    pub visits: Vec<String>,
    /// Report that the browser could not be opened, then make the visits
    /// once the command has printed its warning, as a person who opened the
    /// printed address would. Needs `stderr`.
    pub fail_open: bool,
    /// The command's stderr, which a `fail_open` browser watches.
    pub stderr: Mutex<Option<ms_spo_cli::env::SharedBuffer>>,
    pub opened: Mutex<Vec<url::Url>>,
    /// Each answer's status line, and how long after the browser opened it
    /// arrived, recorded together.
    pub answers: Arc<Mutex<Vec<(String, Duration)>>>,
}

impl ScriptedBrowser {
    pub fn new(visits: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            visits: visits.iter().map(|visit| (*visit).to_owned()).collect(),
            ..Self::default()
        })
    }

    /// The one address the command asked the browser to open.
    pub fn opened(&self) -> url::Url {
        let opened = self.opened.lock().unwrap();
        assert_eq!(opened.len(), 1, "{opened:?}");
        opened[0].clone()
    }

    /// The status lines the listener answered with, once `count` have
    /// arrived. The browser runs on its own thread, and a command that
    /// fails at once can return before the browser has read its page.
    pub fn answers(&self, count: usize) -> Vec<String> {
        self.timed_answers(count)
            .into_iter()
            .map(|(status, _)| status)
            .collect()
    }

    /// `answers`, each with how long after the browser opened it arrived.
    pub fn timed_answers(&self, count: usize) -> Vec<(String, Duration)> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let answers = self.answers.lock().unwrap().clone();
            if answers.len() >= count || std::time::Instant::now() > deadline {
                return answers;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// A query parameter of a URL, which must appear exactly once.
pub fn query_value(url: &url::Url, name: &str) -> String {
    let values: Vec<String> = url
        .query_pairs()
        .filter(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .collect();
    assert_eq!(values.len(), 1, "{name} in {url}");
    values[0].clone()
}

impl BrowserOpener for ScriptedBrowser {
    fn open(&self, url: &url::Url) -> std::io::Result<()> {
        self.opened.lock().unwrap().push(url.clone());
        let redirect = url::Url::parse(&query_value(url, "redirect_uri")).unwrap();
        let port = redirect.port().expect("a loopback redirect names its port");
        let state = query_value(url, "state");
        let visits = self.visits.clone();
        let answers = self.answers.clone();
        let opened_at = std::time::Instant::now();
        let play = move || {
            let mut idle = Vec::new();
            for visit in visits {
                if visit == "<idle>" {
                    idle.push(std::net::TcpStream::connect(("127.0.0.1", port)).unwrap());
                    continue;
                }
                let target = visit.replace("{state}", &state);
                let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                write!(
                    stream,
                    "GET {target} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"
                )
                .unwrap();
                let mut answer = String::new();
                stream.read_to_string(&mut answer).unwrap();
                answers.lock().unwrap().push((
                    answer.lines().next().unwrap_or_default().to_owned(),
                    opened_at.elapsed(),
                ));
            }
        };
        if self.fail_open {
            let stderr = self
                .stderr
                .lock()
                .unwrap()
                .clone()
                .expect("a fail_open browser watches the command's stderr");
            std::thread::spawn(move || {
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                // Without the warning there is no visit, and the command's
                // own timeout fails the test.
                while !stderr.text().contains("could not open the browser") {
                    if std::time::Instant::now() > deadline {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                play();
            });
            return Err(std::io::Error::other("no browser found"));
        }
        play();
        Ok(())
    }
}

pub const ITEM_QUERY: &str = "$select=id,name,size,file,folder,package,root,parentReference,\
webUrl,eTag,createdDateTime,lastModifiedDateTime,lastModifiedBy,sharepointIds";

/// The folder that `folder create` puts `/sites/finance/Docs/<name>` in, and
/// the requests about it.
/// The path of an upload session, with a secret in it.
pub const SESSION: &str =
    "/_api/v2.0/drives/D1/items/U1/uploadSession?guid=1&tempauth=canary-tempauth-upload-0001";

pub const NEW_FOLDER: &str = "/sites/finance/Docs/2027";
pub const CREATE: &str = "/v1.0/drives/D1/items/ROOT/children";

pub fn holder_target() -> String {
    let address = format!("https://{TENANT}/sites/finance/Docs");
    let id = ms_spo_cli::path::share_id(&address);
    format!("/v1.0/shares/{id}/driveItem?{ITEM_QUERY}")
}

pub fn child_target(name: &str) -> String {
    let name = ms_spo_cli::path::encode(name);
    format!("/v1.0/drives/D1/items/ROOT:/{name}?{ITEM_QUERY}")
}

pub fn new_folder(id: &str, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "folder": {"childCount": 0},
        "parentReference": {"driveId": "D1", "id": "ROOT"},
        "webUrl": format!("https://{TENANT}/sites/finance/Docs/{}", ms_spo_cli::path::encode(name)),
        "sharepointIds": {"siteUrl": format!("https://{TENANT}/sites/finance")},
    })
}

pub fn create_body(name: &str) -> Value {
    json!({"name": name, "folder": {}, "@microsoft.graph.conflictBehavior": "fail"})
}

/// The library exists, and holds nothing called `name` the first time.
pub async fn mount_free_name(harness: &Harness, name: &str) {
    let mut library = new_folder("ROOT", "Docs");
    library["webUrl"] = format!("https://{TENANT}/sites/finance/Docs").into();
    harness.json(GRAPH, &holder_target(), library).await;
    harness
        .first(
            GRAPH,
            &child_target(name),
            1,
            graph_error(404, "itemNotFound"),
        )
        .await;
}

/// One page of a list of sites, as the older client protocol sends it, with
/// the start of the next page. `null` ends the list.
pub fn sites_page(sites: impl Into<Value>, next: impl Into<Value>) -> ResponseTemplate {
    json_response(
        200,
        json!([
            {"SchemaVersion": "15.0.0.0", "ErrorInfo": null}, 2, {"IsNull": false}, 4,
            {"IsNull": false}, 5,
            {"NextStartIndex": -1, "NextStartIndexFromSharePoint": next.into(),
             "_Child_Items_": sites.into()}
        ]),
    )
}

/// The page of the tenant's sites that starts here.
pub fn all_sites(with_onedrive: bool, start: &str) -> ms_spo_cli::routes::ReadPost {
    ms_spo_cli::routes::ReadPost::Sites {
        with_onedrive,
        start: start.to_owned(),
    }
}

/// The same for the deleted sites.
pub fn bin_of_sites(start: &str) -> ms_spo_cli::routes::ReadPost {
    ms_spo_cli::routes::ReadPost::DeletedSites {
        start: start.to_owned(),
    }
}

/// What a token for Graph names when an administrator has consented to
/// looking inside the groups of the directory.
pub fn directory_scope(access: Access) -> String {
    format!(
        "{} GroupMember.ReadBasic.All User.Read.All",
        graph_scope(access)
    )
}

/// The request for a group of the directory itself.
pub fn directory_group(id: &str) -> String {
    format!("/v1.0/groups/{id}?$select=id,displayName,visibility")
}

/// The request for its `members` or its `owners`.
pub fn directory_people(id: &str, part: &str) -> String {
    format!(
        "/v1.0/groups/{id}/{part}?$select=id,displayName,mail,userPrincipalName,userType,\
         accountEnabled,externalUserState&$top=999&$count=true"
    )
}

/// The members or owners of a group as Graph sends them when asked to count:
/// with how many there are.
pub fn directory_listing(people: &[Value]) -> Value {
    json!({"@odata.count": people.len(), "value": people})
}

/// Somebody as Graph lists them in a group, to a sign-in that may read
/// users.
pub fn directory_user(id: u32, name: &str, principal_name: &str, guest: bool) -> Value {
    json!({
        "@odata.type": "#microsoft.graph.user",
        "id": format!("00000000-0000-4000-8000-0000000009{id:02}"),
        "displayName": name,
        "mail": null,
        "userPrincipalName": principal_name,
        "userType": if guest { "Guest" } else { "Member" },
        "accountEnabled": true,
        "externalUserState": if guest { json!("Accepted") } else { Value::Null },
    })
}
