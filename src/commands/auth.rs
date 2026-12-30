//! `auth`: signing in and out, and what is stored for each account.
//!
//! The storage rules are those of `ms-purview-cli` (`src/cli.rs`), from
//! which this was adapted: one account key belongs to one identity, and a
//! sign-in that stops part way leaves the earlier one usable or says what to
//! do.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::{Completeness, Session};
use crate::auth::{self, IdentityClient};
use crate::cli::{explicit, Globals, Outcome};
use crate::config::{self, AccountRecord, ClientConfig, Config};
use crate::env::{Env, LoginWrite};
use crate::error::{ErrorKind, Result, SpoError};
use crate::hosts::{Resource, TenantHosts};
use crate::http::{Settings, Transport};
use crate::output::{sanitize, write_fields, write_rows, OutputFormat, OutputOptions};
use crate::secrets::{delete_value, entry_exists, token_key, CredentialLock};
use crate::surface::graph;
use crate::token::{
    Access, AccessToken, Credential, HostToken, SecretString, StoredPrincipal, StoredTokenProvider,
    TokenProvider,
};
use crate::trace::TraceSink;

#[derive(Debug, Clone, Subcommand)]
pub enum AuthCommand {
    #[command(
        about = "Sign in and store the account's tokens",
        long_about = "\
Sign in with a device code, or with --browser in the system browser. The \
tokens go to the operating system's credential store.

A sign-in gives a token for Microsoft Graph. spo then asks for a token for \
each SharePoint host the access level uses: the tenant's main host, its -my \
(OneDrive) host and, for the admin levels, its -admin host. A host that \
refuses does not end the sign-in; it is reported, and 'spo doctor' shows it.

spo has no app registration of its own. The first sign-in needs --client-id \
and --tenant-id (or SPO_CLIENT_ID and SPO_TENANT_ID). Both are saved with the \
account, and a later sign-in reuses them. This page says how to get one:
https://github.com/aberoham/ms-spo-cli/blob/main/docs/auth.md

--browser receives the answer on a loopback address \
(http://localhost:<port>/callback), so the browser must run on this computer.

--certificate signs in as the app itself, with no person. The PEM file holds \
the app's certificate and its private key (PKCS#8, no password). spo stores \
the path and reads the file each time it needs a token, so leave it there. \
The app has its own permissions, on every site or on selected ones. There is \
no option for a client secret, because SharePoint refuses such tokens.",
        after_help = "\
Examples:
  spo auth login --client-id <application-client-id> --tenant-id <tenant-id>
  spo auth login --browser --tenant-host contoso.sharepoint.com
  spo auth login --access admin-read
  spo auth login --certificate app.pem --client-id <id> --tenant-id <id> --tenant-host \
contoso.sharepoint.com"
    )]
    Login(AuthLogin),
    #[command(
        about = "Get new tokens for every host the access level uses",
        long_about = "\
Get a new token, with the stored refresh token or the app's certificate, for Microsoft Graph and for \
each SharePoint host the access level uses. If a SharePoint host refuses, the \
others are kept and the command exits 4. The access level does not change; \
'spo auth login --access' changes it."
    )]
    Refresh,
    #[command(
        about = "Check the sign-in with one read, and show what it holds",
        long_about = "\
Check the account's Graph token with one read, and show its access level, \
hosts, permissions and token expiry. A sign-in that no longer works is an \
error. 'spo doctor' checks more."
    )]
    Status,
    #[command(about = "List the signed-in accounts; * marks the default")]
    List,
    #[command(
        about = "Choose the account that commands use without --account",
        after_help = "\
Examples:
  spo auth default alex@contoso.example"
    )]
    Default(AuthDefault),
    #[command(
        about = "Remove an account's stored tokens and account file",
        after_help = "\
Examples:
  spo auth logout
  spo auth logout --account alex@contoso.example"
    )]
    Logout,
}

#[derive(Debug, Clone, Args)]
pub struct AuthDefault {
    #[arg(
        value_name = "EMAIL",
        help = "A signed-in account, by its address or the upn recorded at sign-in"
    )]
    email: String,
}

#[derive(Debug, Clone, Args)]
pub struct AuthLogin {
    #[arg(
        long,
        value_name = "GUID",
        help = "Application (client) id of the app registration [env: SPO_CLIENT_ID]"
    )]
    client_id: Option<String>,
    #[arg(
        long,
        value_name = "GUID",
        help = "Directory (tenant) id [env: SPO_TENANT_ID]"
    )]
    tenant_id: Option<String>,
    #[arg(
        long,
        value_name = "HOST",
        help = "The tenant's SharePoint host, such as contoso.sharepoint.com (default: ask \
Microsoft Graph) [env: SPO_TENANT_HOST]"
    )]
    tenant_host: Option<String>,
    #[arg(
        long,
        value_name = "LEVEL",
        default_value = "read",
        value_parser = ["read", "write", "admin-read", "admin"],
        help = "What the sign-in may be used for"
    )]
    access: String,
    #[arg(
        long,
        help = "Sign in in the system browser on this computer instead of with a device code"
    )]
    browser: bool,
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with = "browser",
        help = "Sign in as the app itself, with this PEM file: its certificate and private key"
    )]
    certificate: Option<PathBuf>,
    // Accepted only to explain why there is none (R-02). The value is
    // never kept or shown.
    #[arg(long, value_name = "SECRET", hide = true, num_args = 0..=1)]
    client_secret: Option<Option<String>>,
}

pub async fn run(
    env: &mut Env,
    options: &OutputOptions,
    globals: &Globals,
    command: AuthCommand,
) -> Result<Outcome> {
    match command {
        AuthCommand::Login(login) => auth_login(env, options, globals, login).await,
        AuthCommand::Refresh => auth_refresh(env, options, globals).await,
        AuthCommand::Status => auth_status(env, options, globals).await,
        AuthCommand::List => auth_list(env, options),
        AuthCommand::Default(chosen) => auth_default(env, options, globals, &chosen.email).await,
        AuthCommand::Logout => auth_logout(env, options, globals).await,
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn configuration_dir(env: &Env) -> Result<PathBuf> {
    config::config_dir(env.config_dir.as_deref())
}

fn load_config(env: &mut Env, dir: &Path) -> Result<Config> {
    Config::load(dir, &mut env.stderr).map_err(|error| error.context("loading config.json"))
}

/// The one Graph token of a sign-in that is not stored yet.
struct NewToken(HostToken);

#[async_trait]
impl TokenProvider for NewToken {
    async fn token(&self, _resource: Resource, _min_validity: Duration) -> Result<HostToken> {
        Ok(self.0.clone())
    }

    async fn invalidate(&self, _resource: Resource) -> bool {
        false
    }
}

/// `auth login`. Arguments are checked, and `--no-input` refused, before
/// any network call. The sign-in ends with a read that Graph must answer,
/// so a token that does not work is never stored (R-01).
async fn auth_login(
    env: &mut Env,
    output: &OutputOptions,
    globals: &Globals,
    login: AuthLogin,
) -> Result<Outcome> {
    if let Some(secret) = login.client_secret {
        env.redactor.register(&secret.unwrap_or_default());
        return Err(SpoError::AcsNotSupported);
    }
    // An explicit flag is checked first, blank included, and only an
    // absent one falls back to its variable.
    fn chosen<T>(
        flag: (&str, Option<&str>),
        variable: (&str, Option<&str>),
        read: impl Fn(&str) -> Result<T>,
    ) -> Result<Option<T>> {
        let (name, value) = match flag.1 {
            Some(value) => (flag.0, explicit(flag.0, value)?),
            None => match variable.1 {
                Some(value) => (variable.0, value.to_owned()),
                None => return Ok(None),
            },
        };
        read(&value).map(Some).map_err(|error| match error {
            // Its message stands alone.
            SpoError::AcsNotSupported => error,
            error => error.context(name.to_owned()),
        })
    }
    let client_flag = chosen(
        ("--client-id", login.client_id.as_deref()),
        ("SPO_CLIENT_ID", globals.client_id.as_deref()),
        auth::validate_client_id,
    )?;
    let tenant_flag = chosen(
        ("--tenant-id", login.tenant_id.as_deref()),
        ("SPO_TENANT_ID", globals.tenant_id.as_deref()),
        auth::validate_tenant_id,
    )?;
    let given_hosts = chosen(
        ("--tenant-host", login.tenant_host.as_deref()),
        ("SPO_TENANT_HOST", globals.tenant_host.as_deref()),
        TenantHosts::parse,
    )?;
    let access = Access::parse(&login.access)
        .ok_or_else(|| SpoError::message("--access must be read, write, admin-read or admin"))?;
    // Read once here, so that a file that cannot be used ends the command
    // before anything is sent. The path is kept whole, because the next
    // command can run in another folder.
    let certificate = login
        .certificate
        .as_deref()
        .map(|path| {
            crate::certificate::Certificate::read(path, &env.redactor)?;
            std::path::absolute(path)?
                .into_os_string()
                .into_string()
                .map_err(|_| SpoError::message("the path of the certificate file is not UTF-8"))
        })
        .transpose()?;
    if globals.no_input && certificate.is_none() {
        return Err(SpoError::message(
            "auth login is interactive (a person signs in in a browser) and --no-input was given",
        ));
    }
    let dir = configuration_dir(env)?;
    let stored = load_config(env, &dir)?;
    let accounts = config::list_accounts(&dir, &mut env.stderr)?;
    let wanted = globals
        .account
        .as_deref()
        .map(|requested| wanted_account(&accounts, requested))
        .transpose()?;
    let registration = login_registration(
        client_flag.as_deref(),
        tenant_flag.as_deref(),
        &stored,
        wanted.as_ref().map(|wanted| wanted.key.as_str()),
    )?;
    let http = globals.http(env)?;
    // Before a person signs in, because a folder that cannot be used ends
    // the command.
    let trace = open_trace(env, globals)?;
    let reused = registration
        .saved_with
        .as_deref()
        .map(|email| format!(", as saved with {}", sanitize(email)))
        .unwrap_or_default();
    writeln!(
        env.stderr,
        "Signing in {} app registration {} in tenant {}{reused}",
        if certificate.is_some() {
            "as"
        } else {
            "through"
        },
        registration.client_id,
        registration.tenant_id
    )?;
    let identity = IdentityClient::new(
        http.clone(),
        env.identity_base.clone(),
        &registration.client_id,
        &registration.tenant_id,
        env.identity_timeout.min(globals.timeout),
        env.redactor.clone(),
    )?;
    let signed_in = if let Some(path) = &certificate {
        app_sign_in(&identity, path, env.clock.now()).await
    } else if login.browser {
        auth::login_browser(
            &identity,
            access,
            env.browser.clone(),
            env.browser_timeout,
            &mut env.stderr,
        )
        .await
    } else {
        auth::login_device_code(&identity, env.clock.as_ref(), access, &mut env.stderr).await
    }
    .map_err(|error| error.context("sign-in failed"))?;
    let claims = &signed_in.claims;
    let now = env.clock.now();
    let record = AccountRecord {
        email: claims.account.clone(),
        upn: claims.upn.clone(),
        oid: claims.oid.clone(),
        display_name: claims.name.clone(),
        tenant_id: if claims.tid.is_empty() {
            registration.tenant_id.clone()
        } else {
            claims.tid.clone()
        },
        client_id: registration.client_id.clone(),
        login_time: format!("{now:.0}"),
        extra: BTreeMap::new(),
    };
    if let Some(wanted) = &wanted {
        if !wanted.is(&record) {
            return Err(SpoError::message(format!(
                "this sign-in is for {}, which is not the account that --account or \
                 SPO_ACCOUNT names; nothing was stored. Sign in as that account, or leave out \
                 --account and SPO_ACCOUNT",
                sanitize(&record.email)
            )));
        }
    }
    let transport = Transport::new(
        http,
        Settings {
            hosts: given_hosts.clone(),
            host_map: env.host_map.clone(),
            timeout: globals.timeout,
            verbose: globals.verbose,
            trace,
            account: record.email.clone(),
        },
        Arc::new(NewToken(HostToken::new(
            Resource::Graph,
            signed_in.token.access_token.clone(),
        ))),
        env.redactor.clone(),
        env.clock.clone(),
    );
    let mut warnings = Vec::new();
    let discovered = match graph::root_site(&transport, &mut env.stderr).await {
        Ok(root) => hosts_in(&root),
        // An answer, although not the one hoped for: the token works, and
        // this person may not read the root site.
        Err(error)
            if matches!(
                error.kind(),
                Some(ErrorKind::AccessDenied | ErrorKind::NotFoundOrHidden)
            ) =>
        {
            None
        }
        Err(error) => {
            return Err(error.context(
                "sign-in failed: Microsoft Graph did not accept the new token, so nothing was \
                 stored",
            ))
        }
    };
    if let (Some(given), Some(found)) = (&given_hosts, &discovered) {
        if given != found {
            warnings.push(format!(
                "Microsoft Graph names the tenant's host as {}, and {} was given; the one given \
                 is used",
                found.host(Resource::Tenant),
                given.host(Resource::Tenant)
            ));
        }
    }
    let mut credential = Credential {
        email: record.email.clone(),
        tid: record.tenant_id.clone(),
        oid: record.oid.clone(),
        client_id: registration.client_id.clone(),
        tenant_id: registration.tenant_id.clone(),
        hosts: given_hosts.or(discovered),
        access,
        refresh_token: signed_in.refresh_token.clone(),
        certificate: certificate.clone(),
        tokens: BTreeMap::from([(
            Resource::Graph,
            AccessToken::from_response(&signed_in.token, now, &signed_in.scope),
        )]),
        sign_in: uuid::Uuid::from_bytes(random_bytes()?).to_string(),
    };
    if credential.hosts.is_none() {
        warnings.push(
            "the tenant's SharePoint host is not known, because Microsoft Graph did not show the \
             root site. Most commands need it: sign in again with --tenant-host \
             <name>.sharepoint.com"
                .to_owned(),
        );
    } else {
        for resource in access.resources() {
            if *resource == Resource::Graph {
                continue;
            }
            let scope = credential.scope_to_ask(*resource)?;
            match credential.ask(&identity, *resource, env.clock.now()).await {
                Ok(response) => credential.accept(*resource, &response, env.clock.now(), &scope),
                Err(error) => warnings.push(format!(
                    "no token for {}: {error}",
                    credential
                        .hosts
                        .as_ref()
                        .map(|hosts| hosts.host(*resource))
                        .unwrap_or_default()
                )),
            }
        }
    }
    store_login(env, &dir, &record, &credential, &registration).await?;
    let completeness = Completeness {
        note: None,
        limited: false,
        reasons: warnings,
        unknown: None,
        also: None,
    };
    // The sign-in succeeded, so what a host refused is a warning and not a
    // reason for exit 4.
    if output.format == OutputFormat::Json {
        let mut result = describe(&credential);
        result["upn"] = json!(record.upn);
        result["warnings"] = json!(completeness.reasons);
        return Ok(Outcome::finished(0, Some(output.json_value(&result, 1)?)));
    }
    let name = record
        .display_name
        .as_deref()
        .map(|name| format!("{name} "))
        .unwrap_or_default();
    write_fields(
        &mut env.stdout,
        &[
            ("Signed in as", format!("{name}({})", record.email)),
            ("Tenant", record.tenant_id.clone()),
            ("SharePoint host", tenant_host(&credential)),
            ("Access level", access.as_str().to_owned()),
            ("Tokens for", hosts_held(&credential)),
        ],
    )?;
    for warning in &completeness.reasons {
        writeln!(env.stderr, "warning: {}", sanitize(warning))?;
    }
    writeln!(
        env.stderr,
        "Next: 'spo doctor' shows what this account can do"
    )?;
    Ok(Outcome::finished(0, None))
}

/// Gets the first token of an app that signs in as itself. The app stands
/// for an account under a name of its own, because it has no address.
async fn app_sign_in(
    identity: &IdentityClient,
    certificate: &str,
    now: jiff::Timestamp,
) -> Result<auth::SignedIn> {
    let scope = crate::hosts::app_scope(Resource::Graph, None)?;
    let token = identity
        .redeem_certificate(certificate.as_ref(), &scope, now, "signing in as the app")
        .await?;
    Ok(auth::SignedIn {
        token,
        refresh_token: SecretString::new(""),
        claims: auth::AccountClaims {
            account: format!("app-{}", identity.client_id()),
            // No person has such an object id, so neither can take the place of
            // the other.
            oid: format!("app-{}", identity.client_id()),
            tid: identity.tenant_id().to_owned(),
            ..auth::AccountClaims::default()
        },
        scope,
    })
}

fn random_bytes() -> Result<[u8; 16]> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| SpoError::message(format!("no random numbers: {error}")))?;
    Ok(bytes)
}

/// The tenant's hosts, from the root site's own address.
fn hosts_in(root: &Value) -> Option<TenantHosts> {
    let address = root
        .pointer("/siteCollection/hostname")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            let url = url::Url::parse(root.get("webUrl")?.as_str()?).ok()?;
            url.host_str().map(str::to_owned)
        })?;
    TenantHosts::parse(&address).ok()
}

fn tenant_host(credential: &Credential) -> String {
    credential.hosts.as_ref().map_or_else(
        || "not known".to_owned(),
        |hosts| hosts.host(Resource::Tenant),
    )
}

fn hosts_held(credential: &Credential) -> String {
    credential
        .tokens
        .keys()
        .map(|resource| resource.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A sign-in as `auth login`, `refresh` and `status` print it.
fn describe(credential: &Credential) -> Value {
    json!({
        "account": credential.email,
        "tenantId": credential.tid,
        "clientId": credential.client_id,
        "tenantHost": credential.hosts.as_ref().map(|hosts| hosts.host(Resource::Tenant)),
        "access": credential.access.as_str(),
        "signIn": sign_in(credential),
        "certificate": credential.certificate,
        "tokens": credential.tokens.iter().map(|(resource, token)| json!({
            "resource": resource.as_str(),
            "host": match resource {
                Resource::Graph => Some(crate::hosts::GRAPH_HOST.to_owned()),
                _ => credential.hosts.as_ref().map(|hosts| hosts.host(*resource)),
            },
            "scope": token.scope,
            "expiresAt": token.expires_at_text(),
        })).collect::<Vec<_>>(),
    })
}

/// Whether a person signed in, or the app as itself.
pub fn sign_in(credential: &Credential) -> &'static str {
    if credential.is_app() {
        "app"
    } else {
        "delegated"
    }
}

fn token_rows(env: &Env, credential: &Credential) -> Vec<Vec<String>> {
    Resource::ALL
        .iter()
        .map(|resource| match credential.tokens.get(resource) {
            Some(token) => vec![
                resource.as_str().to_owned(),
                if token.expires_at <= env.clock.now() {
                    format!("{} (expired; renewed when needed)", token.expires_at_text())
                } else {
                    token.expires_at_text()
                },
                token.scope.clone(),
            ],
            None => vec![
                resource.as_str().to_owned(),
                "no token".to_owned(),
                String::new(),
            ],
        })
        .collect()
}

const TOKEN_COLUMNS: &[&str] = &["HOST", "EXPIRES", "SCOPE"];

/// What the access level is, and is not.
const LEVEL_NOTE: &str = "the access level is a safety catch that spo applies to itself; the \
tokens may allow more, because the identity platform grants every permission already consented to";

/// The account `--account` names for a sign-in. A stored account matches
/// by its key or recorded `upn`, as for every command; a name that matches
/// none is taken as the key of a signed-out account, whose saved
/// registration may still be reused.
#[derive(Debug)]
struct WantedAccount {
    requested: String,
    key: String,
    /// The stored account the name resolved to, if any.
    stored: Option<AccountRecord>,
}

impl WantedAccount {
    /// Whether the signed-in identity is the one asked for. A stored
    /// account is bound by its stable identifiers, the tenant and object
    /// ids recorded at its sign-in, because a name can match more than one
    /// identity (one account's `upn` can be another's address). A stored
    /// account recorded without them, and a name that matched no stored
    /// account, need the returned key or `upn` to be that name exactly.
    fn is(&self, record: &AccountRecord) -> bool {
        match &self.stored {
            Some(stored) if !stored.oid.is_empty() && !stored.tenant_id.is_empty() => {
                stored.oid.eq_ignore_ascii_case(&record.oid)
                    && stored.tenant_id.eq_ignore_ascii_case(&record.tenant_id)
            }
            Some(stored) => record.email.eq_ignore_ascii_case(&stored.email),
            None => record.matches(&self.requested),
        }
    }
}

fn wanted_account(accounts: &[AccountRecord], requested: &str) -> Result<WantedAccount> {
    let stored = match matching_accounts(accounts, requested)?.as_slice() {
        [only] => Some((*only).clone()),
        _ => None,
    };
    Ok(WantedAccount {
        requested: requested.to_owned(),
        key: stored.as_ref().map_or_else(
            || requested.to_ascii_lowercase(),
            |account| account.email.clone(),
        ),
        stored,
    })
}

/// The stored accounts `requested` names: the account whose key it is,
/// else the accounts whose recorded `upn` it is. Several are refused.
fn matching_accounts<'a>(
    accounts: &'a [AccountRecord],
    requested: &str,
) -> Result<Vec<&'a AccountRecord>> {
    let by_key: Vec<&AccountRecord> = accounts
        .iter()
        .filter(|account| account.email.eq_ignore_ascii_case(requested))
        .collect();
    let matches: Vec<&AccountRecord> = if by_key.is_empty() {
        accounts
            .iter()
            .filter(|account| account.matches(requested))
            .collect()
    } else {
        by_key
    };
    if matches.len() > 1 {
        return Err(SpoError::message(format!(
            "the account asked for matches several signed-in accounts ({}); give the address \
             that 'spo auth list' shows",
            matches
                .iter()
                .map(|account| sanitize(&account.email))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Ok(matches)
}

/// Stores a completed sign-in. The credential records the registration
/// that issued it, and every refresh uses that registration, so no order of
/// writes can pair tokens with the wrong app. The writes:
///
/// 1. The credential, replaced in place under its key. The old item is not
///    deleted first: on macOS that would discard its access list, and the
///    user would have to allow access again. If the store refuses the
///    write, the previous sign-in is left as it was. A failure the store
///    reports after the write took effect (a macOS label failure, a Windows
///    clean-up failure) may leave the new credential in place; on a first
///    sign-in everything under the key is then swept, and on a later one
///    the account file still names the previous sign-in, which refresh
///    checks against.
/// 2. `accounts/<email>.json`. If this fails on a first sign-in, the new
///    credential is removed again, so nothing is left that `auth list`
///    cannot show. On a later sign-in the old account file stays; if it
///    names another registration, `auth refresh` refuses and asks for a new
///    sign-in.
/// 3. `config.json`: the registration to offer at the next sign-in, and
///    the account as default when the default names no stored account. If
///    this fails, the account works, but a registration left in
///    `config.json` that differs makes `auth refresh` ask for a new
///    sign-in.
async fn store_login(
    env: &mut Env,
    dir: &Path,
    record: &AccountRecord,
    credential: &Credential,
    registration: &LoginRegistration,
) -> Result<()> {
    config::account_file_path(dir, &record.email)?;
    // Held from the ownership check to the last write or rollback, so a
    // concurrent sign-in under the same key cannot slip in between.
    let _lock = account_lock(env, &record.email).await?;
    let (first_sign_in, repair) = check_key_owner(env, dir, record)?;
    // The injected fault fires after the store has taken the write, as a
    // macOS label failure or a Windows clean-up failure does.
    let saved = if repair {
        credential.save_repairing(env.credentials.as_ref())
    } else {
        credential.save(env.credentials.as_ref())
    };
    if let Err(error) = saved.and_then(|()| fault(env, LoginWrite::Credential)) {
        return Err(credential_write_failed(
            env,
            &record.email,
            first_sign_in,
            error,
        ));
    }
    if let Err(error) = fault(env, LoginWrite::AccountFile)
        .and_then(|()| config::save_account(dir, record, &env.redactor))
    {
        if first_sign_in {
            return Err(remove_new_credential(
                env,
                &record.email,
                error.context("saving the account file"),
            ));
        }
        return Err(error.context(
            "saving the account file; the new tokens were stored, but the account file still \
             describes the previous sign-in. Run 'spo auth login' again",
        ));
    }
    // Read again, with the account list: the sign-in may have taken
    // minutes, and another command may have changed either.
    let _config_lock = config_lock(env).await?;
    let mut stored = load_config(env, dir)?;
    let accounts = config::list_accounts(dir, &mut env.stderr)?;
    stored.set_client(
        &record.email,
        &registration.client_id,
        &registration.tenant_id,
    );
    let default_is_stored = accounts
        .iter()
        .any(|account| account.email.eq_ignore_ascii_case(&stored.default_account));
    if !default_is_stored {
        stored.default_account = record.email.clone();
    }
    fault(env, LoginWrite::Config)
        .and_then(|()| stored.save(dir, &env.redactor))
        .map_err(|error| {
            error.context(
                "saving config.json; the tokens and account file were stored, but config.json \
                 still names the previous registration or default. Run 'spo auth login' \
                 again",
            )
        })
}

/// Refuses to store a sign-in under a key that another identity owns, or
/// whose owner cannot be told. An address can be reassigned, or a rename
/// can land on a key another stored account holds; either way the key
/// keeps its owner until `auth logout` frees it. Each recorded id is
/// compared on its own:
///
/// - the account file at the exact key must be readable and record both
///   ids, each equal to the sign-in's; an unreadable or damaged file counts
///   as owned by someone else;
/// - a credential under the key must record the same two ids;
/// - an unreadable credential counts as owned too, unless the account file
///   matches this sign-in, in which case the sign-in replaces (repairs) it.
///
/// Returns whether nothing at all is stored under the key (a first
/// sign-in), and whether the sign-in is authorised to repair a damaged
/// credential. The caller holds the account lock.
fn check_key_owner(env: &mut Env, dir: &Path, record: &AccountRecord) -> Result<(bool, bool)> {
    // An id token without an `oid` claim still names its tenant, and the
    // key holds the address. Then "no object id" must match too.
    let same = |tid: &str, oid: &str| {
        !tid.trim().is_empty()
            && tid.trim().eq_ignore_ascii_case(&record.tenant_id)
            && oid.trim().eq_ignore_ascii_case(&record.oid)
    };
    let file = config::read_account_file(dir, &record.email, &mut env.stderr);
    let (file_absent, file_matches) = match &file {
        Ok(None) => (true, false),
        Ok(Some(owner)) => (false, same(&owner.tenant_id, &owner.oid)),
        Err(_) => (false, false),
    };
    let stored =
        Credential::stored_principal(env.credentials.as_ref(), &record.email, &env.redactor)?;
    let credential_ok = match &stored {
        StoredPrincipal::Absent => true,
        StoredPrincipal::Recorded { tid, oid } => same(tid, oid),
        StoredPrincipal::Unreadable => file_matches,
    };
    if !(file_absent || file_matches) || !credential_ok {
        let key = sanitize(&record.email);
        return Err(SpoError::message(format!(
            "the account key {key} belongs to another identity, or what is stored under it \
             cannot show whom it belongs to, so nothing was stored. If that address now belongs \
             to the identity that just signed in, run 'spo auth logout --account {key}' to \
             free the key, then sign in again"
        )));
    }
    let repair = file_matches && stored == StoredPrincipal::Unreadable;
    Ok((file_absent && stored == StoredPrincipal::Absent, repair))
}

/// After a credential write that reported a failure. The store may have
/// refused the write outright, or taken it and then failed (a macOS label
/// failure, a Windows clean-up failure). On a first sign-in, everything
/// under the key is swept, the primary entry and every chunk slot, whether
/// or not it can be read back; a sweep that fails is reported with the
/// logout command that finishes it.
fn credential_write_failed(
    env: &Env,
    email: &str,
    first_sign_in: bool,
    error: SpoError,
) -> SpoError {
    let error = error.context("storing the tokens");
    if !first_sign_in {
        return error.context(
            "the stored credential may or may not have been replaced; the account file still \
             describes the previous sign-in. Run 'spo auth login' again",
        );
    }
    remove_new_credential(env, email, error)
}

/// Sweeps what a failed first sign-in may have left under the key. If the
/// sweep fails, the error says how to finish it: `auth logout --account
/// <key>` removes whatever is under a key that has no account file.
fn remove_new_credential(env: &Env, email: &str, error: SpoError) -> SpoError {
    match delete_value(env.credentials.as_ref(), &token_key(email)) {
        Ok(()) => error.context("nothing from this sign-in was kept; run 'spo auth login' again"),
        Err(removal) => {
            let key = sanitize(email);
            error.context(format!(
                "the new tokens may still be in the credential store, and removing them failed \
                 ({}); run 'spo auth logout --account {key}' to remove them",
                sanitize(&removal.to_string())
            ))
        }
    }
}

/// Takes the account lock for `email`, when `Env` has locks.
async fn account_lock(env: &Env, email: &str) -> Result<Option<CredentialLock>> {
    match &env.account_locks {
        Some(locks) => locks.lock(email).await.map(Some),
        None => Ok(None),
    }
}

/// Takes the lock for `config.json`, when `Env` has locks.
async fn config_lock(env: &Env) -> Result<Option<CredentialLock>> {
    match &env.account_locks {
        Some(locks) => locks.lock_config().await.map(Some),
        None => Ok(None),
    }
}

/// The failure a test asked `Env` to inject at this write, if any.
fn fault(env: &Env, write: LoginWrite) -> Result<()> {
    if env.login_write_fault == Some(write) {
        return Err(SpoError::message(format!(
            "injected failure at the {write:?} write"
        )));
    }
    Ok(())
}

/// Refuses a credential whose recorded app registration differs from the
/// one the account file or `config.json` names: a sign-in stopped part
/// way, and the account needs a new one.
fn check_registration(
    credential: &Credential,
    account: &AccountRecord,
    saved: Option<&ClientConfig>,
) -> Result<()> {
    let differs = |client_id: &str, tenant_id: &str| {
        (!client_id.trim().is_empty() && !client_id.eq_ignore_ascii_case(&credential.client_id))
            || (!tenant_id.trim().is_empty()
                && !tenant_id.eq_ignore_ascii_case(&credential.tenant_id))
    };
    let named_by = if differs(&account.client_id, &account.tenant_id) {
        Some("its account file")
    } else if saved.is_some_and(|client| differs(&client.client_id, &client.tenant_id)) {
        Some("config.json")
    } else {
        None
    };
    match named_by {
        Some(source) => Err(SpoError::message(format!(
            "the tokens stored for {} were issued through another app registration than \
             {source} names, so an earlier sign-in did not finish; run 'spo auth login' \
             again",
            sanitize(&account.email)
        ))),
        None => Ok(()),
    }
}

#[derive(Debug, PartialEq)]
struct LoginRegistration {
    client_id: String,
    tenant_id: String,
    /// The stored account whose registration is reused, if any.
    saved_with: Option<String>,
}

/// The app registration to sign in through. `spo` ships with none, so
/// it comes from `--client-id` (or `SPO_CLIENT_ID`) when given, and
/// otherwise from the registration saved at an earlier sign-in: the
/// `--account` named, else the default account, else the one registration
/// every saved account shares. The tenant follows the same order, with an
/// explicit tenant always winning. There is no `common` fallback: the app
/// is single-tenant.
fn login_registration(
    client_flag: Option<&str>,
    tenant_flag: Option<&str>,
    stored: &Config,
    account: Option<&str>,
) -> Result<LoginRegistration> {
    let missing_tenant = || {
        SpoError::message(
            "no tenant id given and none is saved for this app registration; pass --tenant-id \
             <tenant-id> or set SPO_TENANT_ID",
        )
    };
    if let Some(client_id) = client_flag {
        let tenant = match tenant_flag {
            Some(tenant) => tenant.to_owned(),
            None => auth::validate_tenant_id(
                &saved_tenant_for(stored, client_id, account)?.ok_or_else(missing_tenant)?,
            )
            .map_err(|error| error.context("the tenant saved for this app registration"))?,
        };
        return Ok(LoginRegistration {
            client_id: client_id.to_owned(),
            tenant_id: tenant,
            saved_with: None,
        });
    }
    let (email, client) = saved_registration(stored, account)?;
    let tenant = match tenant_flag {
        Some(tenant) => tenant.to_owned(),
        None => auth::validate_tenant_id(&client.tenant_id).map_err(|_| missing_tenant())?,
    };
    Ok(LoginRegistration {
        client_id: auth::validate_client_id(&client.client_id)
            .map_err(|error| error.context("the app registration saved in config.json"))?,
        tenant_id: tenant,
        saved_with: Some(email.to_owned()),
    })
}

/// The saved tenant for an explicitly given client id: the chosen or
/// default account's, when it used that app, else the one tenant every
/// account using that app shares. Several tenants are refused rather than
/// guessed.
fn saved_tenant_for(
    stored: &Config,
    client_id: &str,
    account: Option<&str>,
) -> Result<Option<String>> {
    let tenant_of = |client: &ClientConfig| {
        (client.client_id.eq_ignore_ascii_case(client_id))
            .then(|| non_empty(Some(&client.tenant_id)).map(str::to_owned))
            .flatten()
    };
    let preferred = non_empty(account).or(non_empty(Some(&stored.default_account)));
    if let Some(tenant) = preferred.and_then(|wanted| {
        stored
            .clients
            .iter()
            .find(|(email, _)| email.eq_ignore_ascii_case(wanted))
            .and_then(|(_, client)| tenant_of(client))
    }) {
        return Ok(Some(tenant));
    }
    let mut tenants: Vec<String> = stored.clients.values().filter_map(tenant_of).collect();
    tenants.sort_by_key(|tenant| tenant.to_ascii_lowercase());
    tenants.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
    match tenants.as_slice() {
        [] => Ok(None),
        [only] => Ok(Some(only.clone())),
        // The saved values are not shown: config.json is free to hold
        // anything, and the remedy needs none of them.
        _ => Err(SpoError::message(
            "that app registration is saved against several tenants; pass --tenant-id or \
             --account",
        )),
    }
}

fn saved_registration<'a>(
    stored: &'a Config,
    account: Option<&str>,
) -> Result<(&'a str, &'a ClientConfig)> {
    let usable = |(email, client): (&'a String, &'a ClientConfig)| {
        (!client.client_id.trim().is_empty()).then_some((email.as_str(), client))
    };
    let lookup = |wanted: &str| {
        stored
            .clients
            .iter()
            .find(|(email, _)| email.eq_ignore_ascii_case(wanted))
            .and_then(usable)
    };
    if let Some(account) = non_empty(account) {
        return lookup(account).ok_or_else(|| {
            SpoError::message(
                "no app registration is saved for the --account or SPO_ACCOUNT value; \
                 pass --client-id <application-client-id> and --tenant-id <tenant-id>",
            )
        });
    }
    if let Some(found) = non_empty(Some(&stored.default_account)).and_then(lookup) {
        return Ok(found);
    }
    let saved: Vec<_> = stored.clients.iter().filter_map(usable).collect();
    let first = saved.first().copied();
    let shared = first.filter(|(_, first)| {
        saved.iter().all(|(_, client)| {
            client.client_id.eq_ignore_ascii_case(&first.client_id)
                && client.tenant_id.eq_ignore_ascii_case(&first.tenant_id)
        })
    });
    shared.ok_or_else(|| {
        let reason = if saved.is_empty() {
            "no app registration given and none is saved from an earlier sign-in"
        } else {
            "no app registration given, and the saved accounts use different ones; choose with \
             --account"
        };
        SpoError::message(format!(
            "{reason}; pass --client-id <application-client-id> and --tenant-id <tenant-id>, or \
             set SPO_CLIENT_ID and SPO_TENANT_ID"
        ))
    })
}

/// The one account a command acts as: `--account` (its key or recorded
/// `upn`, ignoring case), else the default account. There is no fallback
/// to another account (`docs/SPEC.md` section 4.2).
fn select_account(
    stored: &Config,
    accounts: &[AccountRecord],
    requested: Option<&str>,
) -> Result<AccountRecord> {
    if accounts.is_empty() {
        return Err(SpoError::message(
            "no account is signed in; run 'spo auth login' first",
        ));
    }
    if let Some(requested) = non_empty(requested) {
        return match matching_accounts(accounts, requested)?.as_slice() {
            [only] => Ok((*only).clone()),
            _ => Err(SpoError::message(
                "no signed-in account matches the --account or SPO_ACCOUNT value; 'spo \
                 auth list' shows the accounts",
            )),
        };
    }
    accounts
        .iter()
        .find(|account| account.email.eq_ignore_ascii_case(&stored.default_account))
        .cloned()
        .ok_or_else(|| {
            SpoError::message(format!(
                "no default account is set; pass --account with one of: {}",
                accounts
                    .iter()
                    .map(|account| sanitize(&account.email))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })
}

/// The account a command acts as and its stored credential, checked
/// against the account file and `config.json` before anything is sent.
pub fn signed_in(env: &mut Env, globals: &Globals) -> Result<(AccountRecord, Credential)> {
    let dir = configuration_dir(env)?;
    let stored = load_config(env, &dir)?;
    signed_in_with(env, globals, &dir, &stored)
}

/// `signed_in` with `config.json` already read, so that a write uses one
/// reading for its settings and its account.
fn signed_in_with(
    env: &mut Env,
    globals: &Globals,
    dir: &Path,
    stored: &Config,
) -> Result<(AccountRecord, Credential)> {
    let dir = dir.to_path_buf();
    let accounts = config::list_accounts(&dir, &mut env.stderr)?;
    let account = select_account(stored, &accounts, globals.account.as_deref())?;
    let credential = Credential::load(env.credentials.as_ref(), &account.email, &env.redactor)?
        .ok_or_else(|| {
            SpoError::message(format!(
                "no stored credential for {}; run 'spo auth login' again",
                sanitize(&account.email)
            ))
        })?;
    check_registration(&credential, &account, stored.client(&account.email))?;
    if !credential.belongs_to(&account.tenant_id, &account.oid) {
        let key = sanitize(&account.email);
        return Err(SpoError::message(format!(
            "the tokens stored for {key} belong to another identity than its account file \
             records, so nothing was sent. Run 'spo auth logout --account {key}' to free the \
             key, then sign in again"
        )));
    }
    Ok((account, credential))
}

/// A token provider for `credential`, redeeming through the registration
/// it records.
pub fn provider(
    env: &Env,
    globals: &Globals,
    credential: Credential,
) -> Result<StoredTokenProvider> {
    let identity = IdentityClient::new(
        globals.http(env)?,
        env.identity_base.clone(),
        &credential.client_id,
        &credential.tenant_id,
        env.identity_timeout.min(globals.timeout),
        env.redactor.clone(),
    )?;
    Ok(StoredTokenProvider::new(
        identity,
        env.credentials.clone(),
        env.redactor.clone(),
        env.clock.clone(),
        env.account_locks.clone(),
        credential,
    ))
}

/// The trace directory, opened when `--trace` was given, which prints its
/// warnings.
pub fn open_trace(env: &mut Env, globals: &Globals) -> Result<Option<Arc<TraceSink>>> {
    Ok(match &globals.trace_dir {
        Some(dir) => {
            let trace = Arc::new(TraceSink::open(
                dir,
                env.redactor.clone(),
                env.clock.clone(),
                &mut env.stderr,
            )?);
            // For the summary that ends the run (`drive`).
            env.trace = Some(trace.clone());
            Some(trace)
        }
        None => None,
    })
}

/// Refuses a wrong `--select` before a token is asked for.
fn check_token_columns(output: &OutputOptions) -> Result<()> {
    if output.format != OutputFormat::Json {
        crate::output::selected_indices(&output.select, TOKEN_COLUMNS)?;
    }
    Ok(())
}

/// `auth refresh`: every host the level uses.
async fn auth_refresh(env: &mut Env, output: &OutputOptions, globals: &Globals) -> Result<Outcome> {
    check_token_columns(output)?;
    let (account, credential) = signed_in(env, globals)?;
    let access = credential.access;
    let provider = provider(env, globals, credential)?;
    let mut completeness = Completeness::default();
    let mut failed = None;
    for resource in access.resources() {
        if let Err(error) = provider.refresh(*resource).await {
            if *resource == Resource::Graph {
                failed = Some(error);
                break;
            }
            completeness.reasons.push(format!(
                "no new token for the {} host: {error}",
                resource.as_str()
            ));
        }
    }
    for note in provider.take_notes() {
        if globals.verbose {
            let _ = writeln!(env.stderr, "[verbose] {}", sanitize(&note));
        }
    }
    if let Some(error) = failed {
        return Err(error.context(format!("refreshing {}", sanitize(&account.email))));
    }
    let credential = provider.credential().await;
    if output.format == OutputFormat::Json {
        let mut result = output.json_value(&describe(&credential), 1)?;
        if !output.results_only {
            result["outcome"] = completeness.to_json();
        } else {
            super::warn(env, output, &completeness)?;
        }
        return Ok(Outcome::finished(completeness.exit_code(), Some(result)));
    }
    let rows = token_rows(env, &credential);
    write_rows(&mut env.stdout, output, TOKEN_COLUMNS, &rows)?;
    super::warn(env, output, &completeness)?;
    Ok(Outcome::finished(completeness.exit_code(), None))
}

/// `auth status`: one Graph read proves the token. A token that cannot be
/// had is the command's error, so that a script that checks only the exit
/// code sees a broken sign-in.
async fn auth_status(env: &mut Env, output: &OutputOptions, globals: &Globals) -> Result<Outcome> {
    check_token_columns(output)?;
    let (account, credential) = signed_in(env, globals)?;
    let session = Session::open(env, globals, account, credential)?;
    let graph = match graph::root_site(&session.transport, &mut env.stderr).await {
        Ok(_) => "ok",
        Err(error) if super::site::is_answer(&error) => "ok",
        Err(error) => {
            return Err(error.context(format!(
                "checking the sign-in of {}",
                sanitize(&session.account.email)
            )))
        }
    };
    let credential = session.provider.credential().await;
    if output.format == OutputFormat::Json {
        let mut result = describe(&credential);
        result["upn"] = json!(session.account.upn);
        result["graph"] = json!(graph);
        result["accessNote"] = json!(LEVEL_NOTE);
        return Ok(Outcome::finished(0, Some(output.json_value(&result, 1)?)));
    }
    if output.format == OutputFormat::Table {
        write_fields(
            &mut env.stdout,
            &[
                ("Account", credential.email.clone()),
                ("Tenant", credential.tid.clone()),
                ("App registration", credential.client_id.clone()),
                ("SharePoint host", tenant_host(&credential)),
                ("Access level", credential.access.as_str().to_owned()),
                ("Microsoft Graph", graph.to_owned()),
            ],
        )?;
        writeln!(env.stdout)?;
    }
    let rows = token_rows(env, &credential);
    write_rows(&mut env.stdout, output, TOKEN_COLUMNS, &rows)?;
    writeln!(env.stderr, "note: {LEVEL_NOTE}")?;
    Ok(Outcome::finished(0, None))
}

const ACCOUNT_COLUMNS: &[&str] = &["EMAIL", "NAME", "DEFAULT"];

/// `auth list`: the account files, with the default marked.
fn auth_list(env: &mut Env, output: &OutputOptions) -> Result<Outcome> {
    let dir = configuration_dir(env)?;
    let stored = load_config(env, &dir)?;
    let accounts = config::list_accounts(&dir, &mut env.stderr)?;
    if output.format == OutputFormat::Json {
        return Ok(Outcome::finished(
            0,
            Some(output.json_value(&accounts, accounts.len())?),
        ));
    }
    let rows: Vec<Vec<String>> = accounts
        .iter()
        .map(|account| {
            vec![
                account.email.clone(),
                account.display_name.clone().unwrap_or_default(),
                if account.email.eq_ignore_ascii_case(&stored.default_account) {
                    "*".to_owned()
                } else {
                    String::new()
                },
            ]
        })
        .collect();
    write_rows(&mut env.stdout, output, ACCOUNT_COLUMNS, &rows)?;
    Ok(Outcome::finished(0, None))
}

/// `auth default`: names the account that commands use when neither
/// `--account` nor `SPO_ACCOUNT` does.
async fn auth_default(
    env: &mut Env,
    output: &OutputOptions,
    globals: &Globals,
    wanted: &str,
) -> Result<Outcome> {
    let dir = configuration_dir(env)?;
    let _config_lock = config_lock(env).await?;
    let mut stored = load_config(env, &dir)?;
    let accounts = config::list_accounts(&dir, &mut env.stderr)?;
    let matches = match non_empty(Some(wanted)) {
        Some(wanted) => matching_accounts(&accounts, wanted)?,
        None => Vec::new(),
    };
    let [chosen] = matches.as_slice() else {
        return Err(SpoError::message(
            "no signed-in account has that address; 'spo auth list' shows the accounts",
        ));
    };
    let email = chosen.email.clone();
    stored.default_account = email.clone();
    stored
        .save(&dir, &env.redactor)
        .map_err(|error| error.context("saving config.json"))?;
    let overridden = globals.account.is_some()
        && !select_account(&stored, &accounts, globals.account.as_deref())
            .is_ok_and(|acting| acting.email.eq_ignore_ascii_case(&email));
    if overridden {
        writeln!(
            env.stderr,
            "note: --account or SPO_ACCOUNT names another account, and goes before the default"
        )?;
    }
    if output.format == OutputFormat::Json {
        let result = json!({"account": email, "default": true});
        return Ok(Outcome::finished(0, Some(output.json_value(&result, 1)?)));
    }
    writeln!(env.stdout, "Default account: {}", sanitize(&email))?;
    Ok(Outcome::finished(0, None))
}

/// `auth logout`: removes the selected account's credential and account
/// file. The saved app registration stays, so signing in again needs no
/// flags. A signed-out default is replaced by the first remaining account.
async fn auth_logout(env: &mut Env, output: &OutputOptions, globals: &Globals) -> Result<Outcome> {
    let dir = configuration_dir(env)?;
    let loaded = load_config(env, &dir);
    let accounts = config::list_accounts(&dir, &mut env.stderr)?;
    // An explicitly named key that exists as a file or a store entry is
    // that key, before any `upn` matching: the printed remedy for an
    // orphan names its exact key, which may be another account's `upn`.
    let exact = match globals.account.as_deref() {
        Some(requested) => {
            let key = requested.to_ascii_lowercase();
            let path = config::account_file_path(&dir, &key)?;
            // Inspected without following links: a link is refused here,
            // before anything is deleted.
            let file_exists = match std::fs::symlink_metadata(&path) {
                Ok(metadata) if config::is_link_like(&metadata) || !metadata.is_file() => {
                    return Err(SpoError::message(
                        "the account file for the --account or SPO_ACCOUNT value is not a \
                         plain file; refusing to sign it out",
                    ));
                }
                Ok(_) => true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => return Err(error.into()),
            };
            let exists = file_exists || entry_exists(env.credentials.as_ref(), &token_key(&key))?;
            exists.then_some(key)
        }
        None => None,
    };
    let email = match exact {
        Some(key) => key,
        None => {
            // Only the default account needs config.json to be readable.
            let stored = match loaded {
                Err(_) if globals.account.is_some() => Config::default(),
                loaded => loaded?,
            };
            select_account(&stored, &accounts, globals.account.as_deref())?.email
        }
    };
    // Checked before the lock is taken and before anything is removed.
    config::account_file_path(&dir, &email)?;
    let _lock = account_lock(env, &email).await?;
    // Read again under the lock: another command may have changed either.
    let _config_lock = config_lock(env).await?;
    // An account named exactly can be signed out although config.json is
    // damaged, or its refresh token could not be removed at all (R-04).
    let stored = match load_config(env, &dir) {
        Ok(stored) => stored,
        Err(error) => {
            writeln!(
                env.stderr,
                "warning: config.json was left as it is: {}",
                sanitize(&error.to_string())
            )?;
            Config::default()
        }
    };
    let accounts = config::list_accounts(&dir, &mut env.stderr)?;
    delete_value(env.credentials.as_ref(), &token_key(&email)).map_err(|error| {
        error.context(format!("deleting the credential for {}", sanitize(&email)))
    })?;
    config::remove_account(&dir, &email)?;
    if stored.default_account.eq_ignore_ascii_case(&email) {
        let mut stored = stored;
        stored.default_account = accounts
            .iter()
            .map(|account| account.email.clone())
            .find(|other| !other.eq_ignore_ascii_case(&email))
            .unwrap_or_default();
        stored
            .save(&dir, &env.redactor)
            .map_err(|error| error.context("saving config.json"))?;
    }
    if output.format == OutputFormat::Json {
        let result = json!({"account": email, "signedOut": true});
        return Ok(Outcome::finished(0, Some(output.json_value(&result, 1)?)));
    }
    writeln!(env.stdout, "Signed out {}", sanitize(&email))?;
    Ok(Outcome::finished(0, None))
}
