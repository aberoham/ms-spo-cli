//! Tokens at runtime (`docs/SPEC.md` sections 5.1, 5.2 and 5.4): the secret
//! newtypes, the stored credential, and the `TokenProvider` that redeems one
//! refresh token for a token per host, when each is first needed.
//!
//! Every secret value seen here is registered with the Redactor as soon as
//! it is received, and stays registered until the process exits, including
//! refresh tokens that a rotation has superseded.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;
use serde::{Deserialize, Deserializer, Serialize};

use crate::auth::{self, IdentityClient, TokenResponse};
use crate::env::Clock;
use crate::error::{Result, SpoError};
use crate::hosts::{self, Resource, TenantHosts};
use crate::redact::{Redactor, REDACTED};
use crate::secrets::{
    entry_exists, find_value, store_value, token_key, AccountLocks, CredentialStore,
};

/// What the entry under an account key says about its owner.
#[derive(Clone, PartialEq, Eq)]
pub enum StoredPrincipal {
    /// Nothing is stored under the key.
    Absent,
    /// The ids the entry records; either may be empty.
    Recorded { tid: String, oid: String },
    /// Something is stored, but it cannot be read as a credential.
    Unreadable,
}

/// Names the case and whether each id is recorded, never the ids: a
/// damaged entry could hold anything in them, a token included.
impl fmt::Debug for StoredPrincipal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Absent => formatter.write_str("Absent"),
            Self::Unreadable => formatter.write_str("Unreadable"),
            Self::Recorded { tid, oid } => formatter
                .debug_struct("Recorded")
                .field("tid_recorded", &!tid.is_empty())
                .field("oid_recorded", &!oid.is_empty())
                .finish(),
        }
    }
}

/// The version of the stored credential's JSON shape.
pub const CREDENTIAL_VERSION: u32 = 1;

/// A secret string. Its `Debug` form is `[redacted]`; it has no `Display`
/// and no `Serialize`. The only place its value is serialised is the stored
/// credential, through `Credential::to_json`.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(Box<str>);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into().into_boxed_str())
    }

    /// The secret itself, for the one request or store write that needs it.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(REDACTED)
    }
}

/// Token endpoint responses deserialise straight into `SecretString`, so
/// the value is never held in a plain `String` field that a derived
/// `Debug` could print.
impl<'de> Deserialize<'de> for SecretString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
    }
}

/// A token for one host, ready to send. It says which resource it is for,
/// and the transport refuses to send it with a route for another.
#[derive(Clone)]
pub struct HostToken {
    pub resource: Resource,
    token: SecretString,
}

impl HostToken {
    pub fn new(resource: Resource, token: SecretString) -> Self {
        Self { resource, token }
    }

    pub fn expose(&self) -> &str {
        self.token.expose()
    }
}

impl fmt::Debug for HostToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "HostToken({}, {REDACTED})",
            self.resource.as_str()
        )
    }
}

/// Supplies tokens to the transport, which never holds one of its own.
#[async_trait]
pub trait TokenProvider: Send + Sync {
    /// A token for `resource` valid for at least `min_validity`, obtained
    /// or refreshed first if there is none.
    async fn token(&self, resource: Resource, min_validity: Duration) -> Result<HostToken>;
    /// Forgets a token the host refused, so the next call obtains another.
    /// False when this provider can give no other.
    async fn invalidate(&self, resource: Resource) -> bool;
    /// What the provider did since the last call, one line each, for
    /// `--verbose`: each redemption, the scope it returned and whether the
    /// refresh token rotated. Never a token.
    fn take_notes(&self) -> Vec<String> {
        Vec::new()
    }
}

/// One access token as stored.
#[derive(Clone)]
pub struct AccessToken {
    pub token: SecretString,
    pub expires_at: Timestamp,
    pub scope: String,
}

impl AccessToken {
    /// From a token endpoint response, expiring `expires_in` seconds after
    /// `now`. A missing scope falls back to the one requested.
    pub fn from_response(response: &TokenResponse, now: Timestamp, requested: &str) -> Self {
        Self {
            token: response.access_token.clone(),
            expires_at: now + jiff::SignedDuration::from_secs(response.lifetime_seconds()),
            scope: if response.scope.trim().is_empty() {
                requested.to_owned()
            } else {
                response.scope.clone()
            },
        }
    }

    fn valid_for(&self, now: Timestamp, min_validity: Duration) -> bool {
        now.checked_add(min_validity)
            .is_ok_and(|deadline| self.expires_at > deadline)
    }

    pub fn expires_at_text(&self) -> String {
        format!("{:.0}", self.expires_at)
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AccessToken")
            .field("token", &self.token)
            .field("expires_at", &self.expires_at)
            .field("scope", &self.scope)
            .finish()
    }
}

/// How much a sign-in may do (`docs/SPEC.md` section 5.1). The tool
/// enforces it before any network call: the identity platform grants every
/// permission already consented to, whatever a sign-in asks for (Observed,
/// in the sibling `ms-purview-cli`), so the level is a safety catch and not
/// a security boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    AdminRead,
    Admin,
}

impl Access {
    pub const ALL: [Self; 4] = [Self::Read, Self::Write, Self::AdminRead, Self::Admin];

    /// The value of `--access`, and the stored form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::AdminRead => "admin-read",
            Self::Admin => "admin",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.as_str() == text)
    }

    /// Whether a sign-in at this level may run a command that needs
    /// `needed`.
    pub fn allows(self, needed: Self) -> bool {
        match needed {
            Self::Read => true,
            Self::Write => matches!(self, Self::Write | Self::Admin),
            Self::AdminRead => matches!(self, Self::AdminRead | Self::Admin),
            Self::Admin => self == Self::Admin,
        }
    }

    /// Whether this level is for changing things.
    pub fn writes(self) -> bool {
        matches!(self, Self::Write | Self::Admin)
    }

    /// The hosts a sign-in at this level is meant to reach.
    pub fn resources(self) -> &'static [Resource] {
        match self {
            Self::Read | Self::Write => &[Resource::Graph, Resource::Tenant, Resource::My],
            Self::AdminRead | Self::Admin => &Resource::ALL,
        }
    }
}

/// The credential stored for one account: whom it belongs to, the app
/// registration that issued it, the tenant's hosts, the newest refresh
/// token, and the last access token for each host.
#[derive(Clone)]
pub struct Credential {
    pub email: String,
    /// The `tid` claim, or the tenant signed in to when there was none.
    pub tid: String,
    /// The `oid` claim; empty when the id token had none.
    pub oid: String,
    pub client_id: String,
    pub tenant_id: String,
    /// `None` when the sign-in could not learn the tenant's host.
    pub hosts: Option<TenantHosts>,
    pub access: Access,
    /// Empty for an app.
    pub refresh_token: SecretString,
    /// For an app that signs in as itself: where its certificate and key
    /// are. They are not stored.
    pub certificate: Option<String>,
    pub tokens: BTreeMap<Resource, AccessToken>,
    /// A random id made at sign-in, which refreshes keep. A refresh stores
    /// its tokens only over the same sign-in, so a session that another
    /// `auth login` replaced while it ran cannot write its older credential
    /// back.
    pub sign_in: String,
}

impl fmt::Debug for Credential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Credential")
            .field("email", &self.email)
            // The principal ids are left out: a damaged entry could hold
            // anything in them, a token included.
            .field("client_id", &self.client_id)
            .field("tenant_id", &self.tenant_id)
            .field("hosts", &self.hosts)
            .field("access", &self.access)
            .field("certificate", &self.certificate)
            .field("refresh_token", &self.refresh_token)
            .field("tokens", &self.tokens)
            .finish_non_exhaustive()
    }
}

/// The stored JSON shape. It borrows the secrets only for the moment of
/// serialisation.
#[derive(Serialize)]
struct StoredRecord<'a> {
    version: u32,
    email: &'a str,
    tid: &'a str,
    oid: &'a str,
    client_id: &'a str,
    tenant_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    tenant_host: Option<String>,
    access: &'static str,
    sign_in: &'a str,
    refresh_token: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    certificate: Option<&'a str>,
    tokens: BTreeMap<&'static str, StoredToken<'a>>,
}

#[derive(Serialize)]
struct StoredToken<'a> {
    access_token: &'a str,
    expires_at: String,
    scope: &'a str,
}

#[derive(Deserialize)]
struct LoadedRecord {
    version: u32,
    email: String,
    #[serde(default)]
    tid: String,
    #[serde(default)]
    oid: String,
    client_id: String,
    tenant_id: String,
    #[serde(default)]
    tenant_host: Option<String>,
    #[serde(default)]
    access: String,
    #[serde(default)]
    sign_in: String,
    refresh_token: SecretString,
    #[serde(default)]
    certificate: Option<String>,
    #[serde(default)]
    tokens: BTreeMap<String, LoadedToken>,
}

#[derive(Deserialize)]
struct LoadedToken {
    access_token: SecretString,
    #[serde(default)]
    expires_at: String,
    #[serde(default)]
    scope: String,
}

impl LoadedToken {
    /// An expiry that cannot be read counts as already passed, so the
    /// token is refreshed rather than trusted.
    fn into_access_token(self) -> AccessToken {
        AccessToken {
            token: self.access_token,
            expires_at: self.expires_at.parse().unwrap_or(Timestamp::UNIX_EPOCH),
            scope: self.scope,
        }
    }
}

impl Credential {
    /// Whether an app signed in as itself, and not a person.
    pub fn is_app(&self) -> bool {
        self.certificate.is_some()
    }

    /// The scope that asks for a token for `resource`.
    pub fn scope_to_ask(&self, resource: Resource) -> Result<String> {
        if self.is_app() {
            return hosts::app_scope(resource, self.hosts.as_ref());
        }
        redemption_scope(self.access, resource, self.hosts.as_ref())
    }

    /// Asks for a token for `resource`, with the refresh token or the
    /// certificate.
    pub async fn ask(
        &self,
        identity: &IdentityClient,
        resource: Resource,
        now: Timestamp,
    ) -> Result<TokenResponse> {
        let scope = self.scope_to_ask(resource)?;
        let operation = format!("getting a token for the {} host", resource.as_str());
        match &self.certificate {
            Some(path) => {
                identity
                    .redeem_certificate(path.as_ref(), &scope, now, &operation)
                    .await
            }
            None => {
                identity
                    .redeem_refresh_token(&self.refresh_token, &scope, &operation)
                    .await
            }
        }
    }

    /// Whether `tid` and `oid` name the identity this credential belongs
    /// to, ignoring case.
    pub fn belongs_to(&self, tid: &str, oid: &str) -> bool {
        self.tid.eq_ignore_ascii_case(tid.trim()) && self.oid.eq_ignore_ascii_case(oid.trim())
    }

    /// Whether `other` belongs to the same principal through the same app
    /// registration.
    pub fn same_owner(&self, other: &Credential) -> bool {
        self.belongs_to(&other.tid, &other.oid)
            && self.client_id.eq_ignore_ascii_case(&other.client_id)
            && self.tenant_id.eq_ignore_ascii_case(&other.tenant_id)
    }

    /// The scope granted on a resource, if it has a token.
    pub fn scope(&self, resource: Resource) -> Option<&str> {
        self.tokens.get(&resource).map(|token| token.scope.as_str())
    }

    /// What is stored under `email`'s key says about its owner, read
    /// leniently, so that a credential this release cannot use still says
    /// whom it belonged to. Existence is checked raw first, so a damaged
    /// entry, or chunks without a header, count as stored. Token fields
    /// are registered with the Redactor as they are seen.
    pub fn stored_principal(
        store: &dyn CredentialStore,
        email: &str,
        redactor: &Redactor,
    ) -> Result<StoredPrincipal> {
        let key = token_key(email);
        if !entry_exists(store, &key)? {
            return Ok(StoredPrincipal::Absent);
        }
        let text = match find_value(store, &key) {
            Ok(Some(text)) => text,
            Ok(None) => return Ok(StoredPrincipal::Unreadable),
            // The store did not answer, which says nothing about the entry.
            Err(error) if error.is_store_failure() => return Err(error),
            Err(_) => return Ok(StoredPrincipal::Unreadable),
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Ok(StoredPrincipal::Unreadable);
        };
        let tokens = value.get("tokens").and_then(serde_json::Value::as_object);
        for secret in tokens
            .into_iter()
            .flat_map(|tokens| tokens.values())
            .filter_map(|token| token.get("access_token"))
            .chain(value.get("refresh_token"))
            .filter_map(serde_json::Value::as_str)
        {
            redactor.register(secret);
        }
        let text_at = |name: &str| {
            value
                .get(name)
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        if text_at("tid").is_empty() {
            return Ok(StoredPrincipal::Unreadable);
        }
        Ok(StoredPrincipal::Recorded {
            tid: text_at("tid"),
            oid: text_at("oid"),
        })
    }

    /// The JSON written to the credential store.
    pub fn to_json(&self) -> Result<String> {
        let record = StoredRecord {
            version: CREDENTIAL_VERSION,
            email: &self.email,
            tid: &self.tid,
            oid: &self.oid,
            client_id: &self.client_id,
            tenant_id: &self.tenant_id,
            tenant_host: self
                .hosts
                .as_ref()
                .map(|hosts| hosts.host(Resource::Tenant)),
            access: self.access.as_str(),
            sign_in: &self.sign_in,
            refresh_token: self.refresh_token.expose(),
            certificate: self.certificate.as_deref(),
            tokens: self
                .tokens
                .iter()
                .map(|(resource, token)| {
                    (
                        resource.as_str(),
                        StoredToken {
                            access_token: token.token.expose(),
                            expires_at: token.expires_at_text(),
                            scope: &token.scope,
                        },
                    )
                })
                .collect(),
        };
        Ok(serde_json::to_string(&record)?)
    }

    /// Parses a stored credential and registers its secrets with the
    /// Redactor. A parse error never quotes the stored text.
    pub fn from_json(text: &str, redactor: &Redactor) -> Result<Self> {
        let damaged = |what: String| {
            SpoError::message(format!(
                "the saved sign-in {what}; run 'spo auth login' again, or 'spo auth logout' to \
                 remove it"
            ))
        };
        let record: LoadedRecord = serde_json::from_str(text).map_err(|error| {
            damaged(format!(
                "could not be read (line {}, column {})",
                error.line(),
                error.column()
            ))
        })?;
        // Before anything can refuse the record: its tokens are secrets
        // whatever else is wrong with it.
        redactor.register(record.refresh_token.expose());
        for token in record.tokens.values() {
            redactor.register(token.access_token.expose());
        }
        if record.version != CREDENTIAL_VERSION {
            return Err(damaged(format!(
                "has version {}, which this release cannot read",
                record.version
            )));
        }
        let credential = Self {
            email: record.email,
            tid: record.tid,
            oid: record.oid,
            client_id: record.client_id,
            tenant_id: record.tenant_id,
            hosts: match record.tenant_host.as_deref() {
                None => None,
                Some(host) => Some(
                    TenantHosts::parse(host)
                        .map_err(|_| damaged("names an unusable tenant host".to_owned()))?,
                ),
            },
            // A level this release does not know may do the least.
            access: Access::parse(&record.access).unwrap_or(Access::Read),
            sign_in: record.sign_in,
            refresh_token: record.refresh_token,
            certificate: record.certificate.filter(|path| !path.is_empty()),
            // A token for an unknown resource, or an empty one, counts as
            // absent, so the provider obtains a new one.
            tokens: record
                .tokens
                .into_iter()
                .filter(|(_, token)| !token.access_token.is_empty())
                .filter_map(|(name, token)| {
                    Some((Resource::parse(&name)?, token.into_access_token()))
                })
                .collect(),
        };
        if credential.email.trim().is_empty() {
            return Err(damaged("names no account".to_owned()));
        }
        // A credential that does not say which registration issued it
        // cannot be redeemed safely, so it is treated as needing sign-in.
        if auth::validate_client_id(&credential.client_id).is_err()
            || auth::validate_tenant_id(&credential.tenant_id).is_err()
        {
            return Err(damaged(
                "does not record the app registration that issued it".to_owned(),
            ));
        }
        if credential.tid.trim().is_empty() {
            return Err(damaged("does not record whom it belongs to".to_owned()));
        }
        if credential.refresh_token.is_empty() && !credential.is_app() {
            return Err(damaged("has no refresh token".to_owned()));
        }
        Ok(credential)
    }

    /// The stored credential for `email`, or `None` when there is none.
    pub fn load(
        store: &dyn CredentialStore,
        email: &str,
        redactor: &Redactor,
    ) -> Result<Option<Self>> {
        let Some(text) = find_value(store, &token_key(email))? else {
            return Ok(None);
        };
        let credential = Self::from_json(&text, redactor)?;
        // `save` writes under the embedded address, so a mismatch would
        // move the credential to another account's key.
        if !credential.email.eq_ignore_ascii_case(email.trim()) {
            return Err(SpoError::message(format!(
                "the credential stored for {} names another account; run 'spo auth login' again",
                crate::output::sanitize(email)
            )));
        }
        Ok(Some(credential))
    }

    pub fn save(&self, store: &dyn CredentialStore) -> Result<()> {
        store_value(store, &token_key(&self.email), &self.to_json()?)
            .map_err(|error| error.context("storing the credential in the credential store"))
    }

    /// `save` for a sign-in the ownership check has authorised to replace
    /// a damaged entry under the key.
    pub fn save_repairing(&self, store: &dyn CredentialStore) -> Result<()> {
        crate::secrets::store_value_repairing(store, &token_key(&self.email), &self.to_json()?)
            .map_err(|error| error.context("storing the credential in the credential store"))
    }

    fn register(&self, redactor: &Redactor) {
        redactor.register(self.refresh_token.expose());
        for token in self.tokens.values() {
            redactor.register(token.token.expose());
        }
    }

    /// Takes a redemption's token for `resource`, and its rotated refresh
    /// token if it carried one.
    pub fn accept(
        &mut self,
        resource: Resource,
        response: &TokenResponse,
        now: Timestamp,
        requested: &str,
    ) {
        self.tokens.insert(
            resource,
            AccessToken::from_response(response, now, requested),
        );
        if let Some(refresh_token) = response.refresh_token.as_ref().filter(|t| !t.is_empty()) {
            self.refresh_token = refresh_token.clone();
        }
    }
}

/// The scope a redemption asks for. Graph's are the access level's own; a
/// SharePoint host's is everything consented on it, because the level's
/// SharePoint permissions differ by host and tenant.
pub fn redemption_scope(
    access: Access,
    resource: Resource,
    hosts: Option<&TenantHosts>,
) -> Result<String> {
    match resource {
        Resource::Graph => Ok(auth::graph_scope(access)),
        _ => hosts::default_scope(resource, hosts),
    }
}

struct State {
    credential: Credential,
    /// Resources the identity platform refused for want of consent in this
    /// process. They are not asked for again.
    refused: BTreeMap<Resource, auth::Refusal>,
    /// A store write reported a failure, and may still have taken effect (a
    /// macOS label failure or a Windows clean-up failure comes after the
    /// item is live). The next call reads the store again.
    uncertain: bool,
    /// Tokens a host refused, until a new one is stored.
    invalidated: BTreeMap<Resource, SecretString>,
}

/// The production `TokenProvider`: one account's stored credential,
/// redeemed through the app registration recorded in it. Every redemption
/// is written to the store before its token is used: it works on a copy,
/// and the copy replaces the provider's state only once the store has
/// accepted it. Before each write, under the account lock, the provider
/// checks that the key still holds the same sign-in, so a concurrent
/// sign-in is never overwritten. Concurrent callers in one process share
/// one redemption, because the state lock is held across the request.
pub struct StoredTokenProvider {
    identity: IdentityClient,
    store: Arc<dyn CredentialStore>,
    redactor: Arc<Redactor>,
    clock: Arc<dyn Clock>,
    account_locks: Option<AccountLocks>,
    state: tokio::sync::Mutex<State>,
    notes: std::sync::Mutex<Vec<String>>,
}

impl fmt::Debug for StoredTokenProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredTokenProvider")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl StoredTokenProvider {
    /// A provider for `credential`. `identity` must be a client for the
    /// registration the credential records.
    pub fn new(
        identity: IdentityClient,
        store: Arc<dyn CredentialStore>,
        redactor: Arc<Redactor>,
        clock: Arc<dyn Clock>,
        account_locks: Option<AccountLocks>,
        credential: Credential,
    ) -> Self {
        // A credential built in memory has not been through `from_json`.
        credential.register(&redactor);
        Self {
            identity,
            store,
            redactor,
            clock,
            account_locks,
            state: tokio::sync::Mutex::new(State {
                credential,
                refused: BTreeMap::new(),
                uncertain: false,
                invalidated: BTreeMap::new(),
            }),
            notes: std::sync::Mutex::default(),
        }
    }

    /// The credential in use now, after any redemption this provider made.
    pub async fn credential(&self) -> Credential {
        self.state.lock().await.credential.clone()
    }

    /// Redeems the refresh token for `resource` now, whatever is cached.
    pub async fn refresh(&self, resource: Resource) -> Result<()> {
        let mut state = self.state.lock().await;
        self.reconcile(&mut state)?;
        self.redeem(&mut state, resource).await
    }

    /// Redeems the refresh token for `resource`, stores the result, then
    /// makes it the provider's state.
    async fn redeem(&self, state: &mut State, resource: Resource) -> Result<()> {
        allowed(state, resource)?;
        if let Some(refusal) = state.refused.get(&resource) {
            return Err(refusal.error());
        }
        let credential = &state.credential;
        let scope = credential.scope_to_ask(resource)?;
        let response = match credential
            .ask(&self.identity, resource, self.clock.now())
            .await
        {
            Ok(response) => response,
            Err(error) => {
                if let Some(refusal) = auth::Refusal::of(&error) {
                    state.refused.insert(resource, refusal);
                }
                return Err(error);
            }
        };
        // The lifetime counts from here, and not from the end of a wait for
        // the lock.
        let received = self.clock.now();
        self.note(resource, &response, credential);
        self.commit(state, resource, &response, received, &scope)
            .await?;
        state.invalidated.remove(&resource);
        Ok(())
    }

    /// Records one redemption for `take_notes`. The scope is the response's
    /// own, or "none" when it sent none; it is not a secret.
    fn note(&self, resource: Resource, response: &TokenResponse, previous: &Credential) {
        let rotated = response
            .refresh_token
            .as_ref()
            .is_some_and(|token| !token.is_empty() && *token != previous.refresh_token);
        let scope = response.scope.trim();
        self.notes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(format!(
                "got a token for the {} host: returned scope {}; {}",
                resource.as_str(),
                if scope.is_empty() { "none" } else { scope },
                match (previous.is_app(), rotated) {
                    (true, _) => "with the app's certificate",
                    (false, true) => "refresh token rotated: yes",
                    (false, false) => "refresh token rotated: no",
                }
            ));
    }

    /// Adds a redemption to the credential the store holds now, which
    /// another process may have refreshed for another host meanwhile, then
    /// makes the result the provider's state. A write the store refuses
    /// leaves the state as it was, to be reconciled by the next call.
    async fn commit(
        &self,
        state: &mut State,
        resource: Resource,
        response: &TokenResponse,
        received: Timestamp,
        scope: &str,
    ) -> Result<()> {
        let expected = &state.credential;
        let _lock = match &self.account_locks {
            Some(locks) => Some(locks.lock(&expected.email).await?),
            None => None,
        };
        let mut redeemed = Credential::load(self.store.as_ref(), &expected.email, &self.redactor)?
            .filter(|stored| stored.same_owner(expected) && stored.sign_in == expected.sign_in)
            .ok_or_else(|| replaced(&expected.email))?;
        redeemed.accept(resource, response, received, scope);
        if let Err(error) = redeemed.save(self.store.as_ref()) {
            state.uncertain = true;
            return Err(error);
        }
        state.credential = redeemed;
        Ok(())
    }

    /// After a write that reported a failure, reads the credential the
    /// store holds now, so the next redemption uses the newest refresh
    /// token it has.
    fn reconcile(&self, state: &mut State) -> Result<()> {
        if !state.uncertain {
            return Ok(());
        }
        let current = &state.credential;
        let loaded = Credential::load(self.store.as_ref(), &current.email, &self.redactor)?
            .filter(|loaded| loaded.same_owner(current) && loaded.sign_in == current.sign_in)
            .ok_or_else(|| replaced(&current.email))?;
        state.credential = loaded;
        state.uncertain = false;
        Ok(())
    }
}

/// The level is kept here too, whatever a command asks for.
fn allowed(state: &State, resource: Resource) -> Result<()> {
    let access = state.credential.access;
    if access.resources().contains(&resource) {
        return Ok(());
    }
    Err(SpoError::message(format!(
        "refusing to get a token for the {} host: access level {} does not use it",
        resource.as_str(),
        access.as_str()
    )))
}

fn replaced(email: &str) -> SpoError {
    SpoError::message(format!(
        "the saved sign-in for {} was replaced or removed by another command while this one \
         ran, so it stopped; run the command again",
        crate::output::sanitize(email)
    ))
}

#[async_trait]
impl TokenProvider for StoredTokenProvider {
    async fn token(&self, resource: Resource, min_validity: Duration) -> Result<HostToken> {
        let mut state = self.state.lock().await;
        allowed(&state, resource)?;
        self.reconcile(&mut state)?;
        let usable = |state: &State| {
            state
                .credential
                .tokens
                .get(&resource)
                .filter(|token| {
                    token.valid_for(self.clock.now(), min_validity)
                        && state.invalidated.get(&resource) != Some(&token.token)
                })
                .map(|token| HostToken::new(resource, token.token.clone()))
        };
        if let Some(token) = usable(&state) {
            return Ok(token);
        }
        self.redeem(&mut state, resource).await?;
        usable(&state).ok_or_else(|| {
            SpoError::message(format!(
                "the new token is valid for less than the {} seconds this request needs, so it \
                 was not sent; try again later",
                min_validity.as_secs()
            ))
        })
    }

    async fn invalidate(&self, resource: Resource) -> bool {
        let mut state = self.state.lock().await;
        if let Some(token) = state
            .credential
            .tokens
            .get(&resource)
            .map(|token| token.token.clone())
        {
            state.invalidated.insert(resource, token);
        }
        true
    }

    fn take_notes(&self) -> Vec<String> {
        std::mem::take(
            &mut *self
                .notes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credential() -> Credential {
        Credential {
            email: "alex@contoso.example".into(),
            tid: "00000000-0000-4000-8000-000000000002".into(),
            oid: String::new(),
            client_id: "00000000-0000-4000-8000-000000000001".into(),
            tenant_id: "00000000-0000-4000-8000-000000000002".into(),
            hosts: Some(TenantHosts::parse("contoso.sharepoint.com").unwrap()),
            access: Access::AdminRead,
            refresh_token: SecretString::new("canary-refresh-0001"),
            certificate: None,
            tokens: BTreeMap::from([(
                Resource::Tenant,
                AccessToken {
                    token: SecretString::new("canary-tenant-0001"),
                    expires_at: crate::env::test_epoch(),
                    scope: "AllSites.Read".into(),
                },
            )]),
            sign_in: "sign-in-0001".into(),
        }
    }

    /// Has an entry, and does not let it be read.
    struct Locked;

    impl CredentialStore for Locked {
        fn get_password(&self, _key: &str) -> Result<Option<String>> {
            let refused = keyring::Error::NoStorageAccess("locked".into());
            Err(SpoError::from(refused).context("retrieving stored credential"))
        }
        fn set_password(&self, _key: &str, _value: &str) -> Result<()> {
            unreachable!("nothing may be written")
        }
        fn get_secret(&self, _key: &str) -> Result<Option<Vec<u8>>> {
            Ok(Some(b"{}".to_vec()))
        }
        fn set_secret(&self, _key: &str, _value: &[u8]) -> Result<()> {
            unreachable!("nothing may be written")
        }
        fn delete(&self, _key: &str) -> Result<bool> {
            unreachable!("nothing may be deleted")
        }
    }

    /// An entry taken for damaged may be replaced, so a store that does not
    /// answer must not make it look so.
    #[test]
    fn a_store_that_does_not_answer_is_not_a_damaged_entry() {
        let read = Credential::stored_principal(&Locked, "a", &Redactor::new());
        assert!(read.unwrap_err().is_store_failure());
    }

    #[test]
    fn the_tokens_of_an_unusable_record_are_registered() {
        let redactor = Redactor::new();
        let text = r#"{"version": 999, "email": "a", "client_id": "c", "tenant_id": "t",
            "refresh_token": "canary-refresh-0009",
            "tokens": {"other": {"access_token": "canary-access-0009"}}}"#;
        assert!(Credential::from_json(text, &redactor).is_err());
        for secret in ["canary-refresh-0009", "canary-access-0009"] {
            assert_eq!(redactor.redact(secret), "[redacted]");
        }
    }

    #[test]
    fn a_credential_reads_back_as_it_was_stored_without_an_oid() {
        let redactor = Redactor::new();
        let stored = credential().to_json().unwrap();
        let loaded = Credential::from_json(&stored, &redactor).unwrap();
        assert!(loaded.same_owner(&credential()));
        assert_eq!(loaded.access, Access::AdminRead);
        assert_eq!(loaded.hosts, credential().hosts);
        assert_eq!(loaded.scope(Resource::Tenant), Some("AllSites.Read"));
        assert_eq!(loaded.to_json().unwrap(), stored);
        assert_eq!(redactor.secret_count(), 2);
    }

    #[test]
    fn debug_shows_no_secret() {
        let shown = format!(
            "{:?} {:?}",
            credential(),
            HostToken::new(Resource::Graph, SecretString::new("canary-x"))
        );
        assert!(!shown.contains("canary"), "{shown}");
    }

    #[test]
    fn an_unknown_level_may_only_read() {
        let stored = credential()
            .to_json()
            .unwrap()
            .replace("admin-read", "everything");
        let loaded = Credential::from_json(&stored, &Redactor::new()).unwrap();
        assert_eq!(loaded.access, Access::Read);
    }

    #[test]
    fn each_level_allows_what_its_name_says() {
        let allowed = |held: Access| -> Vec<&str> {
            Access::ALL
                .into_iter()
                .filter(|needed| held.allows(*needed))
                .map(Access::as_str)
                .collect()
        };
        assert_eq!(allowed(Access::Read), ["read"]);
        assert_eq!(allowed(Access::Write), ["read", "write"]);
        assert_eq!(allowed(Access::AdminRead), ["read", "admin-read"]);
        assert_eq!(
            allowed(Access::Admin),
            ["read", "write", "admin-read", "admin"]
        );
    }
}
