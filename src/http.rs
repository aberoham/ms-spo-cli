//! The one transport (`docs/SPEC.md` section 4.5). No other file sends an
//! HTTP request, which `tests/routes.rs` checks.
//!
//! - A request goes only to the exact origin of the resource its route
//!   declares, with that resource's token. Paging links are held to the
//!   same origin and the same collection. Redirects are disabled.
//! - A write is an approved plan (`safety.rs`), sent once whatever comes back.
//! - Every other request is a read, a `GET` or a `ReadPost`, made at most `MAX_ATTEMPTS` times: again
//!   after a connection error, a timeout, a cut-off body, HTTP 429, 502,
//!   503 or 504, or a 500 whose code is not a known permanent one. The wait
//!   is `Retry-After` (seconds or a date, up to `MAX_READ_WAIT`), or
//!   exponential back-off with jitter.
//! - The first 401 makes the token provider obtain a new token, unless it
//!   carries a claims challenge, which only a new sign-in can answer.
//! - A success is checked for its content type before it is parsed.
//! - A download's 302 is followed by hand, once, to one of the tenant's own
//!   hosts, without the token. The address is a secret.
//! - The bytes of an upload go to the address of a session that an approved
//!   write opened, on one of the tenant's own hosts, without the token. That
//!   address is a secret too.
//! - So is the address that tells how far a copy is. It is asked on one of the
//!   tenant's own hosts only, without the token.
//! - Certificates are checked against the system's trust store, plus
//!   `--ca-bundle`. Nothing turns the check off.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::{
    HeaderMap, ACCEPT, ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, IF_MATCH,
    LOCATION, RETRY_AFTER,
};
use reqwest::Method;
use serde_json::{json, Value};
use url::Url;

use crate::env::Clock;
use crate::error::{
    describe_wait, is_plain_code, is_sharepoint_code, ApiError, CorrelationId, ErrorKind, Result,
    SpoError, COPY_RULE, LIBRARY_RULE,
};
use crate::hosts::{self, Resource, TenantHosts};
use crate::model::wire::text;
use crate::origin::Origin;
use crate::output::sanitize;
use crate::quiet::Quiet;
use crate::redact::{self, Redactor};
use crate::routes::{Query, ReadPost, ReadRoute};
use crate::safety::{ApprovedWrite, WritePlan};
use crate::token::{HostToken, TokenProvider};
use crate::trace::{Exchange, LocationShown, TraceSink, TracedBody, TracedResponse};

/// The most read of a refused download's answer.
const MAX_ERROR_BYTES: usize = 64 * 1024;
/// The largest JSON body read.
pub const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// The same for the `-admin` host. It sends the list of a tenant's sites as
/// one answer, with about 130 properties for each site (Observed).
const MAX_ADMIN_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
/// Attempts for one read, the first included.
pub const MAX_ATTEMPTS: u32 = 3;
/// Pages followed for one list.
pub const MAX_PAGES: usize = 500;
/// The longest `Retry-After` that a read waits for, with a line that says so
/// if it is long. Graph has asked for 73 seconds in the middle of a long list
/// (Observed). A longer one ends the read with the server's error.
pub const MAX_READ_WAIT: Duration = Duration::from_secs(300);
/// Once a run has waited this long, a read waits no longer than
/// `MAX_RETRY_AFTER` again: a command can make thousands of them.
pub const MAX_WAITED: Duration = Duration::from_secs(900);
/// The longest wait for a download, an upload, a copy, and the look at what a
/// write did.
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
/// A wait of this length is announced.
const LONG_WAIT: Duration = Duration::from_secs(20);
/// A token must stay valid at least this long when a read is sent.
pub const TOKEN_VALIDITY: Duration = Duration::from_secs(60);
/// `--timeout 0`, and no `--timeout`, mean this.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
/// The largest `--timeout`.
pub const MAX_TIMEOUT_SECONDS: u64 = 600;
/// Microsoft asks for `NONISV|company|application/version` (Docs).
pub const USER_AGENT: &str = concat!("NONISV|ms-spo-cli|spo/", env!("CARGO_PKG_VERSION"));

/// Where a command's log lines go: its redacted stderr.
pub type Log<'a> = &'a mut (dyn Write + Send);

/// Takes the pages of a list one by one, so that the list is never held
/// whole.
pub type PageSink<'a> = &'a mut (dyn FnMut(Vec<Value>) -> Result<()> + Send);

/// A change to the client's settings before `HttpClient` adds its own.
pub type PrepareHttp = fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder;

/// The HTTP client, made once per run and used for sign-in and for
/// everything else.
#[derive(Debug, Clone)]
pub struct HttpClient(reqwest::Client);

impl HttpClient {
    /// `ca_bundle` is a PEM file of certificates to trust besides the
    /// system's.
    pub fn new(ca_bundle: Option<&Path>) -> Result<Self> {
        Self::prepared(ca_bundle, None)
    }

    /// As `new`, from a builder that `prepare` has changed first: see
    /// `Env::prepare_http`.
    pub(crate) fn prepared(ca_bundle: Option<&Path>, prepare: Option<PrepareHttp>) -> Result<Self> {
        let plain = reqwest::Client::builder();
        let mut builder = match prepare {
            Some(change) => change(plain),
            None => plain,
        };
        builder = builder
            .redirect(reqwest::redirect::Policy::none())
            // Reads are tried again here, where it can be seen, and writes
            // never are.
            .retry(reqwest::retry::never())
            .user_agent(USER_AGENT);
        if let Some(path) = ca_bundle {
            let refused = |why: &str| SpoError::message(format!("the --ca-bundle file {why}"));
            let pem = std::fs::read(path)
                .map_err(|error| refused(&format!("could not be read: {error}")))?;
            let certificates = reqwest::Certificate::from_pem_bundle(&pem)
                .map_err(|_| refused("is not a PEM file of certificates"))?;
            if certificates.is_empty() {
                return Err(refused("holds no certificate"));
            }
            for certificate in certificates {
                builder = builder.add_root_certificate(certificate);
            }
        }
        Ok(Self(builder.build()?))
    }

    /// One form `POST` to the identity platform, never retried here. The
    /// error is a short reason, without the address.
    pub(crate) async fn post_form(
        &self,
        url: Url,
        form: &[(&str, &str)],
        timeout: Duration,
        maximum: usize,
    ) -> std::result::Result<(u16, Vec<u8>), String> {
        let response = self
            .0
            .post(url)
            .timeout(timeout)
            .form(form)
            .send()
            .await
            .map_err(|error| transport_failure(&error))?;
        let status = response.status().as_u16();
        match read_body(response, maximum).await {
            Ok(body) => Ok((status, body)),
            Err(BodyFailure::TooLarge) => Err(format!("the response exceeds {maximum} bytes")),
            Err(BodyFailure::Cut(reason)) => Err(reason),
        }
    }
}

enum BodyFailure {
    TooLarge,
    Cut(String),
}

async fn read_body(
    mut response: reqwest::Response,
    maximum: usize,
) -> std::result::Result<Vec<u8>, BodyFailure> {
    if response
        .content_length()
        .is_some_and(|length| length > maximum as u64)
    {
        return Err(BodyFailure::TooLarge);
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if body.len().saturating_add(chunk.len()) > maximum => {
                return Err(BodyFailure::TooLarge)
            }
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            Ok(None) => return Ok(body),
            Err(error) if error.is_timeout() => {
                return Err(BodyFailure::Cut("the response timed out".to_owned()))
            }
            Err(_) => return Err(BodyFailure::Cut("the response was cut off".to_owned())),
        }
    }
}

/// A request that got no response. reqwest's own message names the
/// address, which could carry a secret, so only the kind is kept.
fn transport_failure(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "the request timed out"
    } else if error.is_connect() {
        "the connection failed (no network, a proxy, or a certificate that is not trusted)"
    } else {
        "the request failed"
    }
    .to_owned()
}

/// In practice a stored token that is not a valid header value, which fails
/// the same way again.
fn damaged_token() -> SpoError {
    SpoError::message(
        "the request could not be built, because the saved token is damaged; run 'spo auth login' \
         again",
    )
}

/// How a transport is set up, from `Env`, the global flags and the
/// sign-in.
pub struct Settings {
    pub hosts: Option<TenantHosts>,
    /// `Env::host_map`.
    pub host_map: Option<BTreeMap<String, Url>>,
    /// Per request, the body included; for a download, per wait for data.
    pub timeout: Duration,
    /// Log each request and its outcome.
    pub verbose: bool,
    pub trace: Option<Arc<TraceSink>>,
    /// The account named in a refusal.
    pub account: String,
}

/// The transport. It holds the token provider, never a token.
pub struct Transport {
    http: HttpClient,
    settings: Settings,
    tokens: Arc<dyn TokenProvider>,
    redactor: Arc<Redactor>,
    clock: Arc<dyn Clock>,
    trace_failed: AtomicBool,
    waited: Mutex<Duration>,
    pub quiet: Quiet,
}

impl std::fmt::Debug for Transport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Transport")
            .field("hosts", &self.settings.hosts)
            .finish_non_exhaustive()
    }
}

/// The failed request that ended a list on a later page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The server refused, with this kind of error and this status.
    Refused(ErrorKind, u16),
    /// No answer came: no token, or no connection.
    Unanswered,
}

/// The elements of a collection, across pages. Each stays raw JSON, so one
/// odd element cannot fail the list.
#[derive(Debug, Default)]
pub struct Listing {
    pub items: Vec<Value>,
    /// Why the list stopped before its last page, if it did.
    pub stopped: Option<String>,
    /// What stopped it on a later page, when a failed request did: what to
    /// tell a refused sign-in or a busy server by, which the words of
    /// `stopped` are not for.
    pub stopped_by: Option<Stop>,
    /// `--limit` left something out.
    pub limited: bool,
    /// It stopped because a page was over the size limit.
    pub too_large: bool,
    /// The answer carried a count of its own, which was compared with what
    /// came. No request asks for one.
    pub counted: bool,
}

impl Listing {
    /// Whether it ran to a page without a link to the next and nothing said
    /// how many entries there are. That shows that the server stopped
    /// sending, not that nothing is missing.
    pub fn no_total(&self) -> bool {
        !self.counted && self.stopped.is_none() && !self.limited
    }

    /// Whether it came whole and the server's own count agrees with what
    /// came. Only then does it show that something is not in it.
    pub fn has_total(&self) -> bool {
        self.counted && self.stopped.is_none() && !self.limited
    }

    /// How many different rows of a list it holds.
    pub fn distinct_rows(&self) -> usize {
        let ids: HashSet<String> = self
            .items
            .iter()
            .filter_map(|row| row.get("Id"))
            .filter(|id| id.is_number() || id.is_string())
            .map(Value::to_string)
            .collect();
        ids.len()
    }
}

/// A complete response.
struct Reply {
    status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
}

/// What came of sending a write. A refusal, and a request that was never
/// sent, are errors instead: both mean that nothing changed.
#[derive(Debug)]
pub enum WriteAnswer {
    Accepted(Value),
    /// It may or may not have been carried out, and why that is not known.
    Unclear(String),
}

/// What one attempt produced.
enum Attempt {
    Reply(Reply),
    /// No complete response. Tried again.
    Transient(String),
    /// Refused without another attempt.
    Refused(SpoError),
}

impl Transport {
    pub fn new(
        http: HttpClient,
        settings: Settings,
        tokens: Arc<dyn TokenProvider>,
        redactor: Arc<Redactor>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            http,
            settings,
            tokens,
            redactor,
            clock,
            trace_failed: AtomicBool::new(false),
            waited: Mutex::default(),
            quiet: Quiet::default(),
        }
    }

    pub fn hosts(&self) -> Option<&TenantHosts> {
        self.settings.hosts.as_ref()
    }

    /// The present, by the clock that the run was given.
    pub fn now(&self) -> jiff::Timestamp {
        self.clock.now()
    }

    /// How long this run waited because a server asked it to, or between
    /// attempts.
    pub fn waited(&self) -> Duration {
        *self
            .waited
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// One read whose answer must be a JSON object.
    pub async fn get(&self, route: &ReadRoute, query: Query<'_>, log: Log<'_>) -> Result<Value> {
        let url = route.url(self.hosts(), query)?;
        let reply = self.fetch(route.resource(), &url, None, log).await?;
        self.json(&url, reply)
    }

    /// One read, with the correlation id of the answer, for an error about its
    /// form.
    pub async fn get_with_id(
        &self,
        route: &ReadRoute,
        query: Query<'_>,
        log: Log<'_>,
    ) -> Result<(Value, CorrelationId)> {
        let url = route.url(self.hosts(), query)?;
        let reply = self.fetch(route.resource(), &url, None, log).await?;
        let correlation = self.id_of(&correlation_id(&reply.headers));
        Ok((self.json(&url, reply)?, correlation))
    }

    /// One read, with the version that the answer names: in its `ETag`, or in
    /// the object (either is an Assumption for a row).
    pub async fn get_versioned(
        &self,
        route: &ReadRoute,
        query: Query<'_>,
        log: Log<'_>,
    ) -> Result<(Value, Option<String>)> {
        let url = route.url(self.hosts(), query)?;
        let reply = self.fetch(route.resource(), &url, None, log).await?;
        let e_tag = header(&reply.headers, reqwest::header::ETAG.as_str());
        let value = self.json(&url, reply)?;
        let e_tag = e_tag.or_else(|| value.get("odata.etag")?.as_str().map(str::to_owned));
        Ok((value, e_tag))
    }

    /// One read that is a `POST`. It is repeated like any other read. The
    /// correlation id comes with the answer, for an error about its form.
    pub async fn ask(&self, route: &ReadPost, log: Log<'_>) -> Result<(Value, CorrelationId)> {
        let url = route.url(self.hosts())?;
        let reply = self
            .fetch(route.resource(), &url, Some(&route.body()), log)
            .await?;
        let correlation = self.id_of(&correlation_id(&reply.headers));
        Ok((self.json(&url, reply)?, correlation))
    }

    /// The same over the older client protocol: a list whose first element
    /// has `ErrorInfo`, and whose last is the answer (Observed). A refusal
    /// comes with HTTP 200. `None` stands for another form.
    pub async fn ask_client(
        &self,
        route: &ReadPost,
        log: Log<'_>,
    ) -> Result<(Option<Value>, CorrelationId)> {
        let url = route.url(self.hosts())?;
        let reply = self
            .fetch(route.resource(), &url, Some(&route.body()), log)
            .await?;
        let correlation = self.id_of(&correlation_id(&reply.headers));
        let mut answer = self.any_json(&url, &reply)?;
        let Some(info) = answer.get(0).and_then(|first| first.get("ErrorInfo")) else {
            return Ok((None, correlation));
        };
        if !info.is_null() {
            let refusal = self.client_refusal(&host_of(&url), reply, info)?;
            return Err(SpoError::Api(Box::new(refusal)));
        }
        let last = answer.as_array_mut().and_then(Vec::pop);
        Ok((
            last.filter(|last| last.is_object() || last.is_string()),
            correlation,
        ))
    }

    /// Every page of a collection, or the first `limit` elements. It
    /// follows only links to the same collection, and stops at a repeated
    /// link and after `MAX_PAGES` pages. A failure after the first page
    /// keeps what was read and says so in `Listing::stopped`.
    pub async fn list(
        &self,
        route: &ReadRoute,
        query: Query<'_>,
        limit: Option<usize>,
        log: Log<'_>,
    ) -> Result<Listing> {
        self.pages(route, query, limit, MAX_PAGES, None, log).await
    }

    /// `list`, for a collection that can be longer than `MAX_PAGES` pages
    /// or than memory: it stops after `most` pages, and hands each page to
    /// `sink` as it arrives when there is one. `Listing::items` is then
    /// empty. An error from the sink ends the read.
    pub async fn pages(
        &self,
        route: &ReadRoute,
        query: Query<'_>,
        limit: Option<usize>,
        most: usize,
        mut sink: Option<PageSink<'_>>,
        log: Log<'_>,
    ) -> Result<Listing> {
        let own = route.url(self.hosts(), query)?;
        let origin = Origin::of(&own);
        // Entries that could not be read, and entries that hold a part of
        // what the server has for them.
        let unreadable = |odd: usize, cut: usize| {
            (odd > 0)
                .then(|| format!("{odd} entries of the list could not be read"))
                .or_else(|| {
                    (cut > 0).then(|| {
                        format!(
                            "{cut} entries of the list came with only a part of what is inside \
                             them: the server says that it has more, and the rest was not asked for"
                        )
                    })
                })
        };
        let mut listing = Listing::default();
        let mut seen = HashSet::new();
        let mut sent = 0;
        let mut odd = 0;
        let mut cut = 0;
        let mut total = None;
        // What each entry hashes to, kept only when the first page brought a
        // count: a count is compared with the entries that differ, and a long
        // list without one costs no memory for it.
        let mut distinct: Option<HashSet<u64>> = None;
        let mut url = own.clone();
        let mut kept = 0;
        for page in 0..most {
            seen.insert(url.as_str().to_owned());
            let read = match self.fetch(route.resource(), &url, None, &mut *log).await {
                Ok(reply) => self.json(&url, reply),
                Err(error) => Err(error),
            };
            let mut body = match read {
                Ok(body) => body,
                Err(error) if page == 0 => return Err(error),
                Err(error) => {
                    listing.too_large = matches!(error, SpoError::TooLarge(..));
                    listing.stopped_by = match error.api() {
                        Some(refusal) => Some(Stop::Refused(refusal.kind, refusal.status)),
                        None if listing.too_large => None,
                        None => Some(Stop::Unanswered),
                    };
                    listing.stopped = Some(format!("page {} failed: {error}", page + 1));
                    return Ok(listing);
                }
            };
            let mut items: Vec<Value> = match body.get_mut("value").map(Value::take) {
                Some(Value::Array(items)) => {
                    // Everything this tool lists is an object with an id.
                    sent += items.len();
                    odd += items
                        .iter()
                        .filter(|item| !has_id(route.resource(), item))
                        .count();
                    cut += items.iter().filter(|item| cut_inside(item)).count();
                    items.into_iter().filter(Value::is_object).collect()
                }
                _ if page == 0 => {
                    return Err(SpoError::message("the server's list has no value array"))
                }
                _ => {
                    listing.stopped = Some(format!("page {} has no value array", page + 1));
                    return Ok(listing);
                }
            };
            kept += items.len();
            // A number that falls on the way does not say that nothing was
            // lost, so the highest one counts.
            total = total.max(counted(&body));
            if page == 0 && total.is_some() {
                distinct = Some(HashSet::new());
            }
            if let Some(distinct) = distinct.as_mut() {
                distinct.extend(items.iter().map(fingerprint));
            }
            let next = body
                .get("@odata.nextLink")
                .or_else(|| body.get("odata.nextLink"))
                .filter(|link| !link.is_null());
            let over = limit.filter(|limit| kept > *limit || (kept == *limit && next.is_some()));
            if let Some(limit) = over {
                items.truncate(items.len().saturating_sub(kept - limit));
            }
            match sink.as_mut() {
                Some(sink) => sink(items)?,
                None => listing.items.extend(items),
            }
            if over.is_some() {
                listing.limited = true;
                listing.stopped = unreadable(odd, cut);
                return Ok(listing);
            }
            let Some(next) = next else {
                // An entry that came twice may stand where another should
                // be, so a count that is reached with it proves nothing. Nor
                // does one that came after entries that were not looked at.
                let twice = distinct.as_ref().map(|distinct| kept - distinct.len());
                let differ = distinct.as_ref().map_or(0, HashSet::len);
                listing.counted = total_agrees(total, kept, differ);
                if let Some(total) = total.filter(|total| *total < differ as u64) {
                    let line = format!(
                        "the server counts {total} entries and sent {differ}, so its count does \
                         not show that the list is whole"
                    );
                    self.log(&mut *log, &line);
                }
                if let (Some(total), Some(twice @ 1..)) = (total, twice) {
                    let line = format!(
                        "the server sent {twice} entries twice, so its count of {total} does \
                         not show that the list is whole"
                    );
                    self.log(&mut *log, &line);
                }
                listing.stopped = unreadable(odd, cut).or_else(|| {
                    total
                        .filter(|total| *total > sent as u64)
                        .map(|total| format!("the server counts {total} entries and sent {sent}"))
                });
                return Ok(listing);
            };
            let next = next.as_str().and_then(|text| Url::parse(text).ok());
            listing.stopped = match next {
                None => Some("the link to the next page could not be read".to_owned()),
                Some(next) if Origin::of(&next) != origin => Some(format!(
                    "the link to the next page leads to another host ({}), so it was not followed",
                    host_of(&next)
                )),
                Some(next) if !ReadRoute::same_collection(&own, &next) => {
                    Some("the link to the next page leads to another list".to_owned())
                }
                Some(next) if filters_of(&own) != filters_of(&next) => Some(
                    "the link to the next page does not keep the filter, so it was not followed"
                        .to_owned(),
                ),
                Some(next) if seen.contains(next.as_str()) => {
                    Some("the server repeated a page link before the list ended".to_owned())
                }
                Some(next) => {
                    url = next;
                    continue;
                }
            };
            return Ok(listing);
        }
        listing.stopped = Some(format!("the list did not end within {most} pages"));
        Ok(listing)
    }

    /// The retry loop for one read. A 2xx or a 3xx is a reply; anything
    /// else becomes an error here.
    ///
    /// With a body, which only `ask` gives, it is a `POST`.
    async fn fetch(
        &self,
        resource: Resource,
        url: &Url,
        body: Option<&Value>,
        log: Log<'_>,
    ) -> Result<Reply> {
        self.admit(resource, url)?;
        has_a_body(body)?;
        let host = host_of(url);
        let shown = self.shown(url);
        let mut attempt = 1;
        let maximum = match resource {
            Resource::Admin => MAX_ADMIN_RESPONSE_BYTES,
            _ => MAX_RESPONSE_BYTES,
        };
        let mut renewed = false;
        loop {
            let token = self.token(resource, &host, &mut *log).await?;
            self.log(&mut *log, &format!("{} {shown}", read_method(body)));
            let started = self.clock.elapsed();
            let asked = self.attempt(url, Some(token.expose()), body, maximum);
            let outcome = self.quiet.watch(asked, &mut *log).await;
            drop(token);
            let took = self.clock.elapsed().saturating_sub(started).as_millis();
            self.record(url, body, &outcome, &mut *log);
            let reply = match outcome {
                Attempt::Reply(reply) => reply,
                Attempt::Refused(error) => return Err(error),
                Attempt::Transient(reason) => {
                    self.log(&mut *log, &format!("{reason} after {took} ms"));
                    if attempt >= MAX_ATTEMPTS {
                        return Err(SpoError::Unreachable {
                            host,
                            reason,
                            attempts: attempt,
                        });
                    }
                    self.wait(backoff(attempt)?, attempt, &mut *log).await;
                    attempt += 1;
                    continue;
                }
            };
            self.log_reply(&reply, took, &mut *log);
            if (200..400).contains(&reply.status) {
                return Ok(reply);
            }
            let error = self.refusal(&host, &reply);
            // Once, and even after the last attempt: only a new token can tell
            // whether the old one was the trouble.
            if error.kind == ErrorKind::TokenRefused
                && !renewed
                && self.tokens.invalidate(resource).await
            {
                renewed = true;
                self.log(&mut *log, "getting a new token after HTTP 401");
                attempt += 1;
                continue;
            }
            if attempt >= MAX_ATTEMPTS {
                return Err(SpoError::Api(Box::new(error)));
            }
            let again = match reply.status {
                429 | 502 | 503 | 504 => true,
                500 => {
                    !ErrorKind::is_permanent(500, &error.code) && !refuses_filter(url, &error.code)
                }
                _ => false,
            };
            if !again {
                return Err(SpoError::Api(Box::new(error)));
            }
            let wait = match header(&reply.headers, RETRY_AFTER.as_str())
                .and_then(|value| retry_after(&value, self.clock.now()))
            {
                Some(asked)
                    if asked > MAX_READ_WAIT
                        || (asked > MAX_RETRY_AFTER
                            && self.waited().saturating_add(asked) > MAX_WAITED) =>
                {
                    let longest = if asked > MAX_READ_WAIT {
                        describe_wait(MAX_READ_WAIT)
                    } else {
                        // Each wait before it was allowed.
                        format!("rest of the {}", describe_wait(MAX_WAITED))
                    };
                    return Err(SpoError::Api(Box::new(error)).context(format!(
                        "the server asked for a wait of {}, longer than the {} this tool waits",
                        describe_wait(asked),
                        longest
                    )));
                }
                Some(asked) => {
                    if asked >= LONG_WAIT {
                        // Without it, the command would seem to hang.
                        let _ = writeln!(
                            log,
                            "Waiting {}, because {host} asked for it",
                            describe_wait(asked)
                        );
                        self.quiet.spoke();
                    }
                    asked
                }
                None => backoff(attempt)?,
            };
            self.wait(wait, attempt, &mut *log).await;
            attempt += 1;
        }
    }

    /// Refuses an address that is not on the resource's own host.
    fn admit(&self, resource: Resource, url: &Url) -> Result<()> {
        let origin = Origin::of(&hosts::base(resource, self.hosts())?);
        if origin.is_none() || Origin::of(url) != origin {
            return Err(SpoError::ForeignOrigin {
                what: "request address",
                host: host_of(url),
            });
        }
        Ok(())
    }

    async fn token(&self, resource: Resource, host: &str, log: Log<'_>) -> Result<HostToken> {
        let token = self.tokens.token(resource, TOKEN_VALIDITY).await;
        // What the provider tried before it failed is worth showing too.
        self.log_notes(log);
        let token = token.map_err(|error| SpoError::TokenUnavailable {
            host: host.to_owned(),
            source: Box::new(error),
        })?;
        if token.resource != resource {
            return Err(SpoError::message(
                "refusing to send a token to a host it was not issued for",
            ));
        }
        Ok(token)
    }

    /// Sends an approved write once: the method, address and bytes of its
    /// plan. It is never sent again, whatever comes back (R-21).
    ///
    /// Any 4xx but 408 and 429 is a refusal. A connection that could not be
    /// opened carried nothing. Everything else that is not a readable success
    /// leaves the outcome unclear, and the caller has to look. The plan comes
    /// back for the report; it cannot be sent again.
    pub async fn send(
        &self,
        write: ApprovedWrite,
        log: Log<'_>,
    ) -> Result<(WritePlan, WriteAnswer, Option<Monitor>)> {
        let plan = write.into_plan();
        let route = plan.route();
        let url = route.url(self.hosts())?;
        self.admit(route.resource(), &url)?;
        let host = host_of(&url);
        let unreachable = |reason: String| SpoError::Unreachable {
            host: host.clone(),
            reason,
            attempts: 1,
        };
        let token = self.token(route.resource(), &host, &mut *log).await?;
        // A delete and a restore have none.
        let body: Option<Value> = match plan.body() {
            [] => None,
            bytes if route.sends_xml() => {
                Some(Value::String(String::from_utf8_lossy(bytes).into_owned()))
            }
            bytes => Some(serde_json::from_slice(bytes)?),
        };
        let method = route.method();
        self.log(&mut *log, &format!("{method} {}", self.shown(&url)));
        let Some(wire) = self.wire(&url) else {
            return Err(unreachable("the connection failed".to_owned()));
        };
        let started = self.clock.elapsed();
        let request = match method {
            "DELETE" => self.http.0.delete(wire),
            "PATCH" => self.http.0.patch(wire),
            _ => self.http.0.post(wire),
        };
        let mut request = request
            .timeout(self.settings.timeout)
            .header(ACCEPT, accept_for(&url))
            .bearer_auth(token.expose())
            .body(plan.body().to_vec());
        if route.sends_xml() {
            request = request.header(CONTENT_TYPE, "text/xml");
        } else if body.is_some() {
            request = request.header(CONTENT_TYPE, "application/json");
        } else if method == "POST" {
            // SharePoint answers 411 to a `POST` without it (Observed).
            request = request.header(CONTENT_LENGTH, "0");
        }
        if let Some(e_tag) = plan.if_match() {
            request = request.header(IF_MATCH, e_tag);
        }
        let sent = self.quiet.watch(request.send(), &mut *log).await;
        drop(token);
        let failed = |reason: &str, log: Log<'_>| {
            self.log(&mut *log, reason);
            self.record_exchange(method, &url, body.as_ref(), None, Some(reason), log);
        };
        let response = match sent {
            Ok(response) => response,
            Err(error) if error.is_builder() => return Err(damaged_token()),
            Err(error) => {
                let reason = transport_failure(&error);
                failed(&reason, log);
                return if error.is_connect() {
                    Err(unreachable(reason))
                } else {
                    Ok((plan, WriteAnswer::Unclear(reason), None))
                };
            }
        };
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let read = read_body(response, MAX_RESPONSE_BYTES);
        let (received, cut) = match self.quiet.watch(read, &mut *log).await {
            Ok(received) => (received, None),
            Err(BodyFailure::Cut(reason)) => (Vec::new(), Some(reason)),
            Err(BodyFailure::TooLarge) => (Vec::new(), Some("the answer was too large".to_owned())),
        };
        self.register_secrets(&headers, &received);
        let reply = Reply {
            status,
            headers,
            body: received,
        };
        // It holds the address of an upload session, whatever its form is, and
        // could repeat the status address of a copy.
        let opens = !route.is_the_change() || route.is_a_start();
        let traced = if opens && (200..300).contains(&status) {
            TracedBody::Omitted {
                bytes: reply.body.len() as u64,
            }
        } else {
            TracedBody::Json(&reply.body)
        };
        let took = self.clock.elapsed().saturating_sub(started).as_millis();
        self.record_exchange(
            method,
            &url,
            body.as_ref(),
            Some(TracedResponse {
                status,
                headers: &reply.headers,
                body: traced,
                location: LocationShown::HostOnly,
            }),
            cut.as_deref(),
            &mut *log,
        );
        self.log_reply(&reply, took, &mut *log);
        match status {
            408 | 429 => {}
            400..=499 => return Err(SpoError::Api(Box::new(self.refusal(&host, &reply)))),
            200..=299 => {
                let expected = route.success();
                if route.sends_xml() && status == expected && cut.is_none() {
                    let answer = self.client_answer(&host, reply)?;
                    return Ok((plan, answer, None));
                }
                let monitor = if route.is_a_start() && status == expected {
                    self.monitor(&reply.headers, log)
                } else {
                    None
                };
                let nothing = reply.body.is_empty() && route.may_say_nothing();
                if cut.is_none() && route.is_done(status) && nothing {
                    return Ok((plan, WriteAnswer::Accepted(Value::Null), monitor));
                }
                let read = if route.is_the_change() && !route.is_a_start() {
                    self.json(&url, reply)
                } else {
                    self.session_json(&url, reply)
                };
                let answer = match (cut, read) {
                    (Some(reason), _) => WriteAnswer::Unclear(reason),
                    // 202, say, would mean that it is still to be done.
                    (None, Ok(_)) if !route.is_done(status) => WriteAnswer::Unclear(format!(
                        "{host} answered HTTP {status} where HTTP {expected} means that it was done"
                    )),
                    (None, Ok(value)) => WriteAnswer::Accepted(value),
                    (None, Err(error)) => WriteAnswer::Unclear(error.to_string()),
                };
                return Ok((plan, answer, monitor));
            }
            _ => {}
        }
        let refusal = self.refusal(&host, &reply);
        // A list looks at its rule before it keeps a row.
        if route.is_a_row() && refusal.kind == ErrorKind::RefusedByRule {
            return Err(SpoError::Api(Box::new(refusal)));
        }
        let reason = refusal.to_string();
        // For the read that follows; the write is not repeated.
        if plan.route().is_the_change() {
            self.wait_to_look(self.asked_wait(&reply.headers), log)
                .await;
        }
        Ok((plan, WriteAnswer::Unclear(reason), None))
    }

    /// The refusal that the older client protocol gives as `ErrorInfo`.
    fn client_refusal(&self, host: &str, reply: Reply, info: &Value) -> Result<ApiError> {
        let code = info["ErrorCode"].as_i64().unwrap_or_default();
        let kind = info["ErrorTypeName"].as_str().unwrap_or_default();
        // `TraceCorrelationId` is the protocol's own id for the request
        // (Docs, MS-CSOM). `refusal` takes it if no header has one.
        let body = json!({"error": {
            "code": format!("{code}, {kind}"),
            "message": info["ErrorMessage"],
            "innerError": {"request-id": info["TraceCorrelationId"]},
        }});
        let reply = Reply {
            body: serde_json::to_vec(&body)?,
            ..reply
        };
        Ok(self.refusal(host, &reply))
    }

    /// What the older client protocol says with HTTP 200: a list that starts
    /// with an object, whose `ErrorInfo` is null if everything was done
    /// (Observed). Only a code that is known to come before any change is a
    /// refusal.
    fn client_answer(&self, host: &str, reply: Reply) -> Result<WriteAnswer> {
        let answer: Value = serde_json::from_slice(&reply.body).unwrap_or_default();
        let Some(info) = answer.get(0).and_then(|first| first.get("ErrorInfo")) else {
            return Ok(WriteAnswer::Unclear(format!(
                "{host} answered in a form that this tool does not know"
            )));
        };
        if info.is_null() {
            return Ok(WriteAnswer::Accepted(answer));
        }
        let refusal = self.client_refusal(host, reply, info)?;
        match refusal.kind {
            ErrorKind::PersonNotFound
            | ErrorKind::NameTaken
            | ErrorKind::SiteLocked
            | ErrorKind::NotFoundOrHidden
            | ErrorKind::AccessDenied => Err(SpoError::Api(Box::new(refusal))),
            _ => Ok(WriteAnswer::Unclear(refusal.to_string())),
        }
    }

    /// Where to ask how far a copy is, if that is on one of the tenant's own
    /// hosts. The address is a secret, which `send` has registered.
    fn monitor(&self, headers: &HeaderMap, log: Log<'_>) -> Option<Monitor> {
        let address = header(headers, LOCATION.as_str()).and_then(|text| Url::parse(&text).ok());
        let why = match address {
            Some(address) if self.hosts().is_some_and(|hosts| hosts.owns(&address)) => {
                return Some(Monitor(address))
            }
            Some(address) => format!("is on {}, not on a host of the tenant", host_of(&address)),
            None => "is missing".to_owned(),
        };
        self.log(
            log,
            &format!("the address for the status of the copy {why}, so it is not asked"),
        );
        None
    }

    /// How far a copy is. Asked once, without a token.
    pub async fn copy_status(&self, monitor: &Monitor, log: Log<'_>) -> CopyStatus {
        let address = Unsigned {
            address: &monitor.0,
            shown: "status address",
            public: "copy-status",
            keep_body: false,
        };
        let reply = match self
            .ask_unsigned(Method::GET, address, None, &mut *log)
            .await
        {
            Ok(reply) => reply,
            Err(_) => return CopyStatus::Working(None),
        };
        let asked = self.asked_wait(&reply.headers);
        match reply.status {
            200 | 202 => {}
            408 | 429 => return CopyStatus::Working(asked),
            500..=599 => {
                let error = self.refusal(&host_of(&monitor.0), &reply);
                return if ErrorKind::is_permanent(reply.status, &error.code) {
                    CopyStatus::Lost
                } else {
                    CopyStatus::Working(asked)
                };
            }
            // A redirect can lead to what was made (Community) and to a page to
            // sign in, so it says nothing.
            _ => return CopyStatus::Lost,
        }
        // Read as it is: `json` takes a success that holds an `error` for a
        // failed request, and here it says why the copy failed.
        let Ok(value) = serde_json::from_slice::<Value>(&reply.body) else {
            return CopyStatus::Lost;
        };
        let status = text(&value, &["status"]).map(|status| status.to_ascii_lowercase());
        self.log(
            log,
            // Only a word that is known: the text is the server's.
            match status.as_deref() {
                Some("completed") => "the copy is completed",
                Some("failed") => "the copy has failed",
                Some("notstarted" | "inprogress" | "waiting" | "updating") => {
                    "the copy is in progress"
                }
                _ => "the copy is in a state that this tool does not know",
            },
        );
        match status.as_deref() {
            Some("completed") => CopyStatus::Done(text(&value, &["resourceId"])),
            Some("failed")
                if value
                    .get("error")
                    .and_then(innermost_code)
                    .is_some_and(|code| code.eq_ignore_ascii_case(COPY_RULE)) =>
            {
                CopyStatus::Failed(
                    "the library has a rule of its own, its validation settings".to_owned(),
                )
            }
            Some("failed") => CopyStatus::Failed(
                text(&value, &["error", "code"])
                    .filter(|code| is_plain_code(code) || is_sharepoint_code(code))
                    .map_or_else(|| "no reason given".to_owned(), |code| self.clean(&code)),
            ),
            Some(_) => CopyStatus::Working(asked),
            None => CopyStatus::Lost,
        }
    }

    /// Where a file's content is served from: the address in the 302 that
    /// Graph answers. The address is a secret from here on.
    pub async fn content_address(&self, route: &ReadRoute, log: Log<'_>) -> Result<ContentAddress> {
        let url = route.url(self.hosts(), &[])?;
        let reply = self.fetch(route.resource(), &url, None, log).await?;
        let location = header(&reply.headers, LOCATION.as_str())
            .filter(|_| reply.status == 302)
            .and_then(|text| Url::parse(&text).ok())
            .ok_or_else(|| {
                SpoError::message(format!(
                    "Graph answered HTTP {} instead of a redirect to the file's content",
                    reply.status
                ))
            })?;
        let owned = self.hosts().is_some_and(|hosts| hosts.owns(&location));
        if !owned {
            return Err(SpoError::ForeignOrigin {
                what: "download address",
                host: host_of(&location),
            }
            .context(
                "the file was not downloaded, because spo expects downloads to come from the \
                 tenant's own hosts. If the host below belongs to Microsoft, please report it at \
                 https://github.com/aberoham/ms-spo-cli/issues because this rule has not been \
                 checked against a live tenant",
            ));
        }
        Ok(ContentAddress(location))
    }

    /// Starts reading a file's content, without a token. A failure before
    /// the first byte is `Attempted::Again` when it could pass.
    pub async fn open_content(&self, address: &ContentAddress, log: Log<'_>) -> Opened {
        let host = address.host();
        self.log(
            &mut *log,
            &format!("GET https://{host}/[pre-authenticated address]"),
        );
        let sent = match self.wire(&address.0) {
            None => Err("the connection failed".to_owned()),
            Some(wire) => {
                let request = self
                    .http
                    .0
                    .get(wire)
                    // The bytes as stored: a compressed answer would hide
                    // their length.
                    .header(ACCEPT_ENCODING, "identity")
                    .send();
                let request = tokio::time::timeout(self.settings.timeout, request);
                match self.quiet.watch(request, &mut *log).await {
                    Ok(Ok(response)) => Ok(response),
                    Ok(Err(error)) => Err(transport_failure(&error)),
                    Err(_) => Err("the request timed out".to_owned()),
                }
            }
        };
        // What the trace shows for the address: its host alone.
        let public = Url::parse(&format!("https://{host}/pre-authenticated"));
        match sent {
            Err(reason) => {
                if let Ok(url) = &public {
                    self.record_exchange("GET", url, None, None, Some(&reason), &mut *log);
                }
                Opened::Again(
                    SpoError::Unreachable {
                        host,
                        reason,
                        attempts: 1,
                    },
                    None,
                )
            }
            Ok(response) => {
                let status = response.status().as_u16();
                if let Ok(url) = &public {
                    self.record_exchange(
                        "GET",
                        url,
                        None,
                        Some(TracedResponse {
                            status,
                            headers: response.headers(),
                            body: TracedBody::Omitted {
                                bytes: response.content_length().unwrap_or(0),
                            },
                            location: LocationShown::HostOnly,
                        }),
                        None,
                        &mut *log,
                    );
                }
                self.log(&mut *log, &format!("HTTP {status}"));
                if status == 200 {
                    return Opened::Content(Content {
                        length: response.content_length(),
                        response,
                        idle: self.settings.timeout,
                    });
                }
                let headers = response.headers().clone();
                // Only for the code in it, so a body that does not arrive
                // is no error of its own.
                let read = tokio::time::timeout(
                    self.settings.timeout,
                    read_body(response, MAX_ERROR_BYTES),
                );
                let body = self
                    .quiet
                    .watch(read, &mut *log)
                    .await
                    .ok()
                    .and_then(|read| read.ok())
                    .unwrap_or_default();
                let asked = header(&headers, RETRY_AFTER.as_str())
                    .and_then(|value| retry_after(&value, self.clock.now()));
                let error = self.refusal(
                    &host,
                    &Reply {
                        status,
                        headers,
                        body,
                    },
                );
                let permanent = status == 500 && ErrorKind::is_permanent(500, &error.code);
                let error = SpoError::Api(Box::new(error)).context("downloading the content");
                if asked.is_some_and(|asked| asked > MAX_RETRY_AFTER) {
                    return Opened::Refused(
                        error.context("the server asked for a longer wait than this tool makes"),
                    );
                }
                // The address lives for minutes, so a refused one is worth
                // asking for again.
                if !permanent && matches!(status, 401 | 403 | 404 | 408 | 410 | 429 | 500..=599) {
                    Opened::Again(error, asked)
                } else {
                    Opened::Refused(error)
                }
            }
        }
    }

    /// Waits as long as the server asked, but no longer than this tool waits,
    /// before a read that finds out what a write did.
    pub async fn wait_to_look(&self, asked: Option<Duration>, log: Log<'_>) {
        if let Some(asked) = asked.map(|asked| asked.min(MAX_RETRY_AFTER)) {
            self.log(
                &mut *log,
                &format!("waiting {} ms before looking", asked.as_millis()),
            );
            self.pause(asked, log).await;
        }
    }

    /// The wait a server asked for. It may be longer than this tool waits.
    fn asked_wait(&self, headers: &HeaderMap) -> Option<Duration> {
        header(headers, RETRY_AFTER.as_str())
            .and_then(|value| retry_after(&value, self.clock.now()))
    }

    /// Where to send a file's bytes, from the answer to an approved write.
    /// The address is a secret, which `send` has registered.
    pub fn upload_session(&self, answer: &Value) -> Result<UploadSession> {
        let address = text(answer, &["uploadUrl"])
            .and_then(|address| Url::parse(&address).ok())
            .ok_or_else(|| SpoError::message("Graph gave no address to upload to"))?;
        if !self.hosts().is_some_and(|hosts| hosts.owns(&address)) {
            return Err(SpoError::ForeignOrigin {
                what: "upload address",
                host: host_of(&address),
            });
        }
        Ok(UploadSession(address))
    }

    /// Sends the bytes from `offset` on. Not repeated here.
    pub async fn put_fragment(
        &self,
        session: &UploadSession,
        bytes: &[u8],
        offset: u64,
        total: u64,
        log: Log<'_>,
    ) -> Fragment {
        let end = offset + bytes.len() as u64;
        let range = format!("bytes {offset}-{}/{total}", end.saturating_sub(1));
        self.quiet.moved("sent", offset, Some(total));
        let sent = self
            .ask_unsigned(Method::PUT, session.unsigned(), Some((bytes, range)), log)
            .await;
        self.quiet.arrived();
        let reply = match sent {
            Ok(reply) => reply,
            Err(NoAnswer {
                reason, done: true, ..
            }) => return Fragment::Complete(Err(reason)),
            Err(NoAnswer {
                reason, arrived, ..
            }) => {
                return Fragment::Unclear {
                    reason,
                    asked: None,
                    arrived,
                    again: true,
                }
            }
        };
        let unclear = |reason: String, asked: Option<Duration>| Fragment::Unclear {
            reason,
            asked,
            arrived: true,
            again: true,
        };
        let asked = self.asked_wait(&reply.headers);
        match reply.status {
            200 | 201 => match self.session_json(&session.0, reply) {
                Ok(value) => Fragment::Complete(Ok(value)),
                Err(error) => Fragment::Complete(Err(error.to_string())),
            },
            202 => match self
                .session_json(&session.0, reply)
                .map(|value| expected(&value))
            {
                Ok(Some(next)) => Fragment::Next(next),
                Ok(None) => unclear(
                    "SharePoint did not say what it expects next".to_owned(),
                    None,
                ),
                Err(error) => unclear(error.to_string(), None),
            },
            // 416: it already has these bytes (Docs), so it has to be asked.
            400..=499 if !matches!(reply.status, 408 | 416 | 429) => Fragment::Refused(
                SpoError::Api(Box::new(self.refusal(&session.host(), &reply))),
            ),
            // No other success, and no redirect, is a clear answer.
            status => {
                let error = self.refusal(&session.host(), &reply);
                let too_long = too_long(asked);
                Fragment::Unclear {
                    again: too_long.is_none() && !ErrorKind::is_permanent(status, &error.code),
                    reason: format!("{}{error}", too_long.unwrap_or_default()),
                    asked,
                    arrived: true,
                }
            }
        }
    }

    /// What a session still expects. Asked once.
    pub async fn upload_status(&self, session: &UploadSession, log: Log<'_>) -> Expects {
        match self
            .ask_unsigned(Method::GET, session.unsigned(), None, log)
            .await
        {
            Ok(reply) if reply.status == 200 => self
                .session_json(&session.0, reply)
                .ok()
                .and_then(|value| expected(&value))
                .map_or(Expects::Unknown(None), Expects::From),
            Ok(reply) if reply.status == 404 => Expects::Gone,
            Ok(reply) => {
                let error = self.refusal(&session.host(), &reply);
                let refused =
                    matches!(reply.status, 400..=499) && !matches!(reply.status, 408 | 416 | 429);
                if refused || ErrorKind::is_permanent(reply.status, &error.code) {
                    return Expects::Never(error.to_string(), None);
                }
                let asked = self.asked_wait(&reply.headers);
                match too_long(asked) {
                    Some(too_long) => Expects::Never(format!("{too_long}{error}"), asked),
                    None => Expects::Unknown(asked),
                }
            }
            Err(_) => Expects::Unknown(None),
        }
    }

    /// Drops a session and the bytes it holds, and says what came of it. It
    /// borrows nothing, so that it can run after its command was stopped.
    pub fn cancel_upload(
        &self,
        session: &UploadSession,
    ) -> impl std::future::Future<Output = String> + Send + 'static {
        let request = self.wire(&session.0).map(|wire| {
            self.http
                .0
                .request(Method::DELETE, wire)
                .timeout(self.settings.timeout)
        });
        let trace = self.settings.trace.clone();
        let public = session.public();
        async move {
            let sent = match request {
                Some(request) => request
                    .send()
                    .await
                    .map_err(|error| transport_failure(&error)),
                None => Err("the connection failed".to_owned()),
            };
            if let (Some(trace), Some(url)) = (trace, public) {
                // A trace that cannot be written is counted by its summary.
                let _ = trace.record(&Exchange {
                    method: "DELETE",
                    url: &url,
                    request_body: None,
                    response: sent.as_ref().ok().map(|response| TracedResponse {
                        status: response.status().as_u16(),
                        headers: response.headers(),
                        body: TracedBody::Omitted { bytes: 0 },
                        location: LocationShown::HostOnly,
                    }),
                    error: sent.as_ref().err().map(String::as_str),
                });
            }
            let why = match sent {
                // 404: it is gone already.
                Ok(response) if matches!(response.status().as_u16(), 200..=299 | 404) => {
                    return "the unfinished upload was cancelled".to_owned()
                }
                Ok(response) => format!("HTTP {}", response.status().as_u16()),
                Err(reason) => reason,
            };
            format!(
                "the unfinished upload could not be cancelled ({why}). SharePoint drops it when \
                 it expires"
            )
        }
    }

    /// One request to an address that is itself the permission, without a
    /// token.
    async fn ask_unsigned(
        &self,
        method: Method,
        to: Unsigned<'_>,
        fragment: Option<(&[u8], String)>,
        log: Log<'_>,
    ) -> std::result::Result<Reply, NoAnswer> {
        let host = host_of(to.address);
        self.log(
            &mut *log,
            &format!(
                "{method} https://{host}/[{}]{}",
                to.shown,
                fragment
                    .as_ref()
                    .map(|(_, range)| format!(" {range}"))
                    .unwrap_or_default()
            ),
        );
        let Some(wire) = self.wire(to.address) else {
            return Err(NoAnswer {
                reason: "the connection failed".to_owned(),
                arrived: false,
                done: false,
            });
        };
        let mut request = self
            .http
            .0
            .request(method.clone(), wire)
            .timeout(self.settings.timeout)
            .header(ACCEPT, "application/json");
        if let Some((bytes, range)) = fragment {
            request = request.header(CONTENT_RANGE, range).body(bytes.to_vec());
        }
        let public = Url::parse(&format!("https://{host}/{}", to.public)).ok();
        let record = |response: Option<TracedResponse<'_>>, error: Option<&str>, log: Log<'_>| {
            if let Some(url) = &public {
                self.record_exchange(method.as_str(), url, None, response, error, log);
            }
        };
        let started = self.clock.elapsed();
        let response = match self.quiet.watch(request.send(), &mut *log).await {
            Ok(response) => response,
            Err(error) => {
                let reason = transport_failure(&error);
                self.log(&mut *log, &reason);
                record(None, Some(&reason), log);
                return Err(NoAnswer {
                    reason,
                    arrived: !error.is_connect(),
                    done: false,
                });
            }
        };
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let read = read_body(response, MAX_RESPONSE_BYTES);
        let body = match self.quiet.watch(read, &mut *log).await {
            Ok(body) => body,
            // The status and the headers of a refusal are what matters.
            Err(_) if !(200..300).contains(&status) => Vec::new(),
            Err(failure) => {
                let reason = match failure {
                    BodyFailure::Cut(reason) => reason,
                    BodyFailure::TooLarge => "the answer was too large".to_owned(),
                };
                record(None, Some(&reason), log);
                return Err(NoAnswer {
                    reason,
                    arrived: true,
                    done: matches!(status, 200 | 201),
                });
            }
        };
        self.register_secrets(&headers, &body);
        let reply = Reply {
            status,
            headers,
            body,
        };
        let took = self.clock.elapsed().saturating_sub(started).as_millis();
        record(
            Some(TracedResponse {
                status,
                headers: &reply.headers,
                body: if to.keep_body {
                    TracedBody::Json(&reply.body)
                } else {
                    TracedBody::Omitted {
                        bytes: reply.body.len() as u64,
                    }
                },
                location: LocationShown::HostOnly,
            }),
            None,
            &mut *log,
        );
        self.log_reply(&reply, took, log);
        Ok(reply)
    }

    /// Waits between two attempts of a download or an upload.
    pub async fn wait_again(
        &self,
        attempt: u32,
        asked: Option<Duration>,
        log: Log<'_>,
    ) -> Result<()> {
        let wait = match asked {
            Some(asked) => asked,
            None => backoff(attempt)?,
        };
        self.wait(wait, attempt, log).await;
        Ok(())
    }

    /// Where the request really goes: the address itself in production, the
    /// host's mock server in tests, and nowhere for a host without one.
    fn wire(&self, url: &Url) -> Option<Url> {
        let Some(map) = &self.settings.host_map else {
            return Some(url.clone());
        };
        let mock = map.get(url.host_str()?)?;
        let mut wire = url.clone();
        wire.set_scheme(mock.scheme()).ok()?;
        wire.set_host(mock.host_str()).ok()?;
        wire.set_port(mock.port()).ok()?;
        Some(wire)
    }

    /// Sends one read, a `POST` if it has a body, and reads its answer. For a success, a body that is
    /// cut off is transient and one over the limit is refused. For any
    /// other status, the status and headers are what matter, so a body that
    /// cannot be read in full is dropped.
    async fn attempt(
        &self,
        url: &Url,
        token: Option<&str>,
        body: Option<&Value>,
        maximum: usize,
    ) -> Attempt {
        let Some(wire) = self.wire(url) else {
            return Attempt::Transient("the connection failed".to_owned());
        };
        let request = match body {
            None => self.http.0.get(wire),
            Some(body) => {
                let (kind, body) = match body {
                    Value::String(xml) => ("text/xml", xml.clone()),
                    json => ("application/json", json.to_string()),
                };
                let request = self.http.0.post(wire);
                request.header(CONTENT_TYPE, kind).body(body)
            }
        };
        let mut request = request
            .timeout(self.settings.timeout)
            .header(ACCEPT, accept_for(url));
        if ReadRoute::asks_the_directory(url) {
            request = request.header("ConsistencyLevel", "eventual");
        }
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = match request.send().await {
            Ok(response) => response,
            Err(error) if error.is_builder() => return Attempt::Refused(damaged_token()),
            Err(error) => return Attempt::Transient(transport_failure(&error)),
        };
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = match read_body(response, maximum).await {
            Ok(body) => body,
            Err(_) if !(200..300).contains(&status) => Vec::new(),
            Err(BodyFailure::Cut(reason)) => return Attempt::Transient(reason),
            Err(BodyFailure::TooLarge) => {
                return Attempt::Refused(SpoError::TooLarge(host_of(url), maximum))
            }
        };
        let from_graph = url.host_str() == Some(hosts::GRAPH_HOST);
        self.register_secrets(&headers, if from_graph { &body } else { &[] });
        Attempt::Reply(Reply {
            status,
            headers,
            body,
        })
    }

    /// Registers every pre-authenticated address in an answer, before
    /// anything is logged or traced: a redirect's `Location`, and the
    /// `@microsoft.graph.downloadUrl` that Graph adds to files, and the
    /// `uploadUrl` of an upload session. `body` is
    /// empty for SharePoint, where such a key is a column someone named.
    fn register_secrets(&self, headers: &HeaderMap, body: &[u8]) {
        fn walk(value: &Value, found: &mut Vec<String>) {
            match value {
                Value::Object(object) => {
                    for (key, member) in object {
                        match member {
                            Value::String(text)
                                if key.ends_with("ownloadUrl") || key == "uploadUrl" =>
                            {
                                found.push(text.clone());
                            }
                            other => walk(other, found),
                        }
                    }
                }
                Value::Array(items) => items.iter().for_each(|item| walk(item, found)),
                _ => {}
            }
        }
        let mut found: Vec<String> = header(headers, LOCATION.as_str()).into_iter().collect();
        // A key can also be written with escapes, such as `\u0055`.
        let could_hold_one = |part: &[u8]| part == b"loadUrl" || part.starts_with(b"\\u");
        if body.windows(7).any(could_hold_one) {
            if let Ok(value) = serde_json::from_slice(body) {
                walk(&value, &mut found);
            }
        }
        for address in found {
            register_address(&address, &self.redactor);
        }
    }

    /// The JSON object in a success: status first, then content type, then
    /// the parse (R-13).
    fn json(&self, url: &Url, reply: Reply) -> Result<Value> {
        match self.any_json(url, &reply)? {
            // An error sent as a success: Graph's and SharePoint's have a
            // code, which is a text. A row of a list can have a column called
            // `error`, and a link, a person or a lookup in it is an object
            // of another form (Assumption: nobody has read such a row from a
            // tenant).
            Value::Object(object)
                if ["error", "odata.error"].iter().any(|key| {
                    object
                        .get(*key)
                        .is_some_and(|error| error.get("code").is_some_and(Value::is_string))
                }) =>
            {
                Err(SpoError::Api(Box::new(self.refusal(&host_of(url), &reply))))
            }
            value @ Value::Object(_) => Ok(value),
            _ => Err(self.unexpected(url, &reply, "something".to_owned())),
        }
    }

    /// The JSON of an answer, and not a redirect or a page of a proxy.
    fn any_json(&self, url: &Url, reply: &Reply) -> Result<Value> {
        let kind = header(&reply.headers, CONTENT_TYPE.as_str()).unwrap_or_default();
        let kind = kind.split(';').next().unwrap_or_default().trim().to_owned();
        if reply.status >= 300 {
            return Err(self.unexpected(url, reply, "a redirect".to_owned()));
        }
        if !kind.is_empty() && !kind.to_ascii_lowercase().contains("json") {
            return Err(self.unexpected(url, reply, self.clean(&kind)));
        }
        serde_json::from_slice(&reply.body)
            .map_err(|_| self.unexpected(url, reply, "something".to_owned()))
    }

    fn unexpected(&self, url: &Url, reply: &Reply, kind: String) -> SpoError {
        // Redacted whole, and only then cut: a secret cut in half would no
        // longer be recognised.
        let start: String = self
            .clean(&String::from_utf8_lossy(&reply.body))
            .chars()
            .take(80)
            .collect();
        SpoError::UnexpectedBody {
            host: host_of(url),
            status: reply.status,
            kind,
            start: if start.trim().is_empty() {
                "(nothing)".to_owned()
            } else {
                start
            },
        }
    }

    /// `json` for an answer that may hold the address of an upload session. An
    /// error shows none of its text: in a damaged answer the address would not
    /// have been found and registered.
    fn session_json(&self, url: &Url, reply: Reply) -> Result<Value> {
        self.json(url, reply).map_err(|error| match error {
            SpoError::UnexpectedBody {
                host, status, kind, ..
            } => SpoError::UnexpectedBody {
                host,
                status,
                kind,
                start: "(not shown, because it may hold a secret)".to_owned(),
            },
            other => other,
        })
    }

    /// A refusal, from the allow-listed fields of its body and headers.
    fn refusal(&self, host: &str, reply: &Reply) -> ApiError {
        let body: Value = serde_json::from_slice(&reply.body).unwrap_or_default();
        // Graph: `error.code`, `error.message`. SharePoint: `odata.error`
        // (or `error`) with `message.value`.
        let error = body
            .get("error")
            .or_else(|| body.get("odata.error"))
            .cloned()
            .unwrap_or_default();
        let shown = |value: Option<&Value>| -> String {
            value
                .and_then(Value::as_str)
                .map(|text| self.clean(text))
                .unwrap_or_default()
        };
        let message = match error.get("message") {
            Some(Value::Object(message)) => shown(message.get("value")),
            other => shown(other),
        };
        let code = error
            .get("code")
            .and_then(Value::as_str)
            // A code that is not of a known form could hold tenant text.
            .filter(|code| is_plain_code(code) || is_sharepoint_code(code))
            .map(|code| self.clean(code))
            .unwrap_or_default();
        let inner = inner_error(&error);
        // The one inner code that says more than the outer one.
        let code = match innermost_code(&error) {
            Some(LIBRARY_RULE) => LIBRARY_RULE.to_owned(),
            _ => code,
        };
        // The headers first. Graph repeats its id in the body (Docs), and
        // the older client protocol has one only there when a refusal comes
        // without SharePoint's header.
        // Whether it is an id is asked of the text as it came.
        let correlation_id = match correlation_id(&reply.headers) {
            id if id.is_empty() => ["request-id", "client-request-id"]
                .iter()
                .filter_map(|name| inner?.get(name)?.as_str())
                .find(|id| !id.trim().is_empty())
                .map(|id| self.id_of(id))
                .unwrap_or_default(),
            id => self.id_of(&id),
        };
        let challenge = reply
            .headers
            .get_all("www-authenticate")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .any(|value| value.contains("insufficient_claims") || value.contains("claims=\""));
        ApiError {
            kind: ErrorKind::classify(reply.status, &code, challenge),
            host: host.to_owned(),
            account: self.settings.account.clone(),
            status: reply.status,
            code,
            message: message.chars().take(500).collect(),
            correlation_id,
            date: header(&reply.headers, "date")
                .map(|date| self.clean(&date))
                .unwrap_or_default(),
            retry_after: header(&reply.headers, RETRY_AFTER.as_str())
                .and_then(|value| retry_after(&value, self.clock.now())),
            causes: Vec::new(),
        }
    }

    /// The id of an answer, as it may be shown, and whether it came as one.
    fn id_of(&self, raw: &str) -> CorrelationId {
        CorrelationId::new(raw, self.clean(raw))
    }

    /// Server text as it may be shown on one line.
    fn clean(&self, text: &str) -> String {
        sanitize(&redact::shown(text, &self.redactor))
    }

    fn shown(&self, url: &Url) -> String {
        sanitize(&self.redactor.redact(&redact::url(url, &self.redactor)))
    }

    fn record(&self, url: &Url, body: Option<&Value>, outcome: &Attempt, log: Log<'_>) {
        let method = read_method(body);
        match outcome {
            Attempt::Reply(reply) => self.record_exchange(
                method,
                url,
                body,
                Some(TracedResponse {
                    status: reply.status,
                    headers: &reply.headers,
                    body: TracedBody::Json(&reply.body),
                    location: LocationShown::HostOnly,
                }),
                None,
                log,
            ),
            Attempt::Transient(reason) => {
                self.record_exchange(method, url, body, None, Some(reason), log);
            }
            Attempt::Refused(error) => {
                self.record_exchange(method, url, body, None, Some(&error.to_string()), log);
            }
        }
    }

    /// Writes an exchange to the trace, if one is open. A trace that cannot
    /// be written is reported once, and the command goes on.
    fn record_exchange(
        &self,
        method: &str,
        url: &Url,
        request_body: Option<&Value>,
        response: Option<TracedResponse<'_>>,
        error: Option<&str>,
        log: Log<'_>,
    ) {
        let Some(trace) = &self.settings.trace else {
            return;
        };
        let exchange = Exchange {
            method,
            url,
            request_body,
            response,
            error,
        };
        if let Err(error) = trace.record(&exchange) {
            if !self.trace_failed.swap(true, Ordering::Relaxed) {
                let _ = writeln!(
                    log,
                    "warning: could not write a trace file: {}",
                    sanitize(&error.to_string())
                );
            }
        }
    }

    fn log(&self, log: Log<'_>, line: &str) {
        if self.settings.verbose {
            let _ = writeln!(log, "[verbose] {line}");
            self.quiet.spoke();
        }
    }

    /// A line for `--verbose` about what a command concluded from its reads.
    pub fn note(&self, log: Log<'_>, line: &str) {
        self.log(log, &sanitize(&self.redactor.redact(line)));
    }

    fn log_reply(&self, reply: &Reply, took: u128, log: Log<'_>) {
        self.quiet.answered();
        let correlation = correlation_id(&reply.headers);
        self.log(
            log,
            &format!(
                "HTTP {} in {took} ms{}",
                reply.status,
                if correlation.is_empty() {
                    String::new()
                } else {
                    format!(", correlation id {}", self.clean(&correlation))
                }
            ),
        );
    }

    /// Writes what the token provider did, before the request it was for.
    fn log_notes(&self, log: Log<'_>) {
        for note in self.tokens.take_notes() {
            self.log(&mut *log, &sanitize(&self.redactor.redact(&note)));
        }
    }

    async fn wait(&self, wait: Duration, attempt: u32, log: Log<'_>) {
        self.log(
            &mut *log,
            &format!(
                "waiting {} ms before attempt {} of {MAX_ATTEMPTS}",
                wait.as_millis(),
                attempt + 1
            ),
        );
        self.pause(wait, log).await;
    }

    /// A wait for a busy server, which the summary of the run counts.
    pub async fn pause(&self, wait: Duration, log: Log<'_>) {
        *self
            .waited
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) += wait;
        self.quiet.watch(self.clock.sleep(wait), log).await;
    }
}

/// A pre-authenticated address. It can be used only through the transport,
/// and only its host can be shown.
pub struct ContentAddress(Url);

impl ContentAddress {
    pub fn host(&self) -> String {
        host_of(&self.0)
    }
}

impl std::fmt::Debug for ContentAddress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "ContentAddress({}, …)", self.host())
    }
}

/// Where the bytes of one upload go. The address is itself the permission.
pub struct UploadSession(Url);

impl UploadSession {
    pub fn host(&self) -> String {
        host_of(&self.0)
    }

    fn unsigned(&self) -> Unsigned<'_> {
        Unsigned {
            address: &self.0,
            shown: "upload address",
            public: "upload-session",
            keep_body: true,
        }
    }

    /// What a trace shows for the address: its host alone.
    fn public(&self) -> Option<Url> {
        Url::parse(&format!("https://{}/upload-session", self.host())).ok()
    }
}

/// Graph nests what a refusal means, each layer with a code of its own.
fn inner_error(error: &Value) -> Option<&Value> {
    error.get("innerError").or_else(|| error.get("innererror"))
}

fn innermost_code(error: &Value) -> Option<&str> {
    let mut innermost = error;
    while let Some(deeper) = inner_error(innermost) {
        innermost = deeper;
    }
    innermost.get("code")?.as_str()
}

/// Where to ask how far a copy is. The address is itself the permission.
pub struct Monitor(Url);

impl std::fmt::Debug for Monitor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Monitor({}, …)", host_of(&self.0))
    }
}

/// What the status address of a copy says.
#[derive(Debug)]
pub enum CopyStatus {
    /// Not finished, or not known. The wait is the one the server asked for.
    Working(Option<Duration>),
    /// Finished, with the id of what was made if it was given.
    Done(Option<String>),
    /// SharePoint could not make it: its code.
    Failed(String),
    /// The address says nothing that can be used.
    Lost,
}

/// An address that takes no token, and what the log and a trace show for it.
struct Unsigned<'a> {
    address: &'a Url,
    shown: &'static str,
    public: &'static str,
    /// Whether a trace keeps what it answers.
    keep_body: bool,
}

impl std::fmt::Debug for UploadSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "UploadSession({}, …)", self.host())
    }
}

/// What came of sending a part of a file.
#[derive(Debug)]
pub enum Fragment {
    /// The session goes on at this byte.
    Next(u64),
    /// The file was made: what SharePoint says of it, or why that cannot be
    /// read.
    Complete(std::result::Result<Value, String>),
    /// The server's own no.
    Refused(SpoError),
    /// The session has to be asked, after the wait the server asked for.
    Unclear {
        reason: String,
        asked: Option<Duration>,
        /// Whether the bytes may have arrived.
        arrived: bool,
        /// Whether sending them again could help.
        again: bool,
    },
}

/// What an upload session still expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expects {
    From(u64),
    Gone,
    /// Asking again would only fail again, or not before a wait that is longer
    /// than this tool makes: why, and that wait.
    Never(String, Option<Duration>),
    /// It did not say, and may have asked for a wait.
    Unknown(Option<Duration>),
}

/// Why a session gave no answer.
struct NoAnswer {
    reason: String,
    arrived: bool,
    /// Its status said that the file was made, and the rest was lost.
    done: bool,
}

/// What to say before an error if the server asked for a longer wait than
/// this tool makes.
fn too_long(asked: Option<Duration>) -> Option<String> {
    asked.filter(|asked| *asked > MAX_RETRY_AFTER).map(|asked| {
        format!(
            "the server asked for a wait of {}, longer than the {} this tool waits: ",
            describe_wait(asked),
            describe_wait(MAX_RETRY_AFTER)
        )
    })
}

/// The first byte in `nextExpectedRanges`, such as `["26-"]` or `["0-25"]`.
fn expected(answer: &Value) -> Option<u64> {
    let number = |text: &str| -> Option<u64> {
        let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        digits.then(|| text.parse().ok()).flatten()
    };
    let (first, last) = answer
        .get("nextExpectedRanges")?
        .get(0)?
        .as_str()?
        .split_once('-')?;
    let first = number(first)?;
    (last.is_empty() || number(last)? >= first).then_some(first)
}

/// How many entries a collection has, by the server's own count: a number
/// from Graph, and from SharePoint under another name and perhaps as text.
/// Whether a server's own count shows that what came is everything: it is
/// there, `came` entries came, all of them differ, and it is their number.
/// A count that is reached with an entry that came twice proves nothing,
/// because that entry may stand where another should be, and neither does a
/// count that is not the number of what came.
pub fn total_agrees(total: Option<u64>, came: usize, distinct: usize) -> bool {
    came == distinct && total == Some(distinct as u64)
}

fn counted(body: &Value) -> Option<u64> {
    let count = body
        .get("@odata.count")
        .or_else(|| body.get("odata.count"))?;
    count
        .as_u64()
        .or_else(|| count.as_str().and_then(|text| text.parse().ok()))
}

/// A number for an entry, to tell whether one came twice: for its `id`
/// where it has one, so that the same thing with another name on a later
/// page is still the same thing, and else for the whole entry as it was sent.
fn fingerprint(entry: &Value) -> u64 {
    let named = entry.as_object().and_then(|fields| {
        fields
            .iter()
            .find(|(key, value)| {
                key.eq_ignore_ascii_case("id") && (value.is_string() || value.is_number())
            })
            .map(|(_, value)| value)
    });
    let entry = named.unwrap_or(entry);
    use std::hash::Hasher;
    struct Into(std::collections::hash_map::DefaultHasher);
    impl std::io::Write for Into {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.write(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut hasher = Into(std::collections::hash_map::DefaultHasher::new());
    // Writing into a hasher cannot fail.
    let _ = serde_json::to_writer(&mut hasher, entry);
    hasher.0.finish()
}

/// Whether something inside an entry says itself that it was cut short: a
/// collection that came expanded, with a link to the rest of it or a count
/// above what arrived, under the name of the collection with `@odata.nextLink`
/// or `@odata.count` after it. The link is text from an answer and is never
/// followed.
pub fn cut_inside(value: &Value) -> bool {
    match value {
        Value::Array(all) => all.iter().any(cut_inside),
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            let named = |end: &str| key.strip_suffix(end).filter(|name| !name.is_empty());
            let more = ["@odata.nextLink", "@nextLink"]
                .iter()
                .any(|end| named(end).is_some())
                && !value.is_null();
            let short = ["@odata.count", "@count"]
                .iter()
                .find_map(|end| named(end))
                .is_some_and(|name| {
                    let count = value
                        .as_u64()
                        .or_else(|| value.as_str().and_then(|text| text.parse().ok()));
                    let came = fields.get(name).and_then(Value::as_array).map(Vec::len);
                    // A count of something that did not come says nothing here.
                    matches!((count, came), (Some(count), Some(came)) if count > came as u64)
                });
            more || short || cut_inside(value)
        }),
        _ => false,
    }
}

/// What came of asking for a file's content.
pub enum Opened {
    Content(Content),
    /// It failed in a way another attempt may not, after the wait the
    /// server asked for, if it did.
    Again(SpoError, Option<Duration>),
    Refused(SpoError),
}

/// A file's content as it arrives.
pub struct Content {
    response: reqwest::Response,
    /// `Content-Length`, when the server gave one.
    pub length: Option<u64>,
    idle: Duration,
}

impl Content {
    /// The next bytes, `None` at the end, or why there are none.
    pub async fn chunk(&mut self) -> std::result::Result<Option<impl AsRef<[u8]>>, String> {
        match tokio::time::timeout(self.idle, self.response.chunk()).await {
            Ok(Ok(chunk)) => Ok(chunk),
            Ok(Err(_)) => Err("the download was cut off".to_owned()),
            Err(_) => Err("no data arrived in time".to_owned()),
        }
    }
}

/// Registers an address that is itself a credential: whole, and each part
/// long enough to be the secret in it.
pub fn register_address(address: &str, redactor: &Redactor) {
    redactor.register(address);
    let Ok(url) = Url::parse(address) else { return };
    redactor.register(url.as_str());
    for (_, value) in url.query_pairs() {
        if value.len() >= 16 {
            redactor.register(&value);
        }
    }
    // Also as they are written, because decoding changes `%2B` and `+`.
    for pair in url.query().unwrap_or_default().split('&') {
        if let Some((_, value)) = pair.split_once('=').filter(|(_, value)| value.len() >= 16) {
            redactor.register(value);
        }
    }
}

/// Whether an entry carries an id: Graph's `id`, or SharePoint's `Id`, which
/// is a number on a row of a list. A role assignment has the id of whom it is
/// for.
fn has_id(resource: Resource, entry: &Value) -> bool {
    if resource == Resource::Graph {
        return text(entry, &["id"]).is_some();
    }
    text(entry, &["Id"]).is_some()
        || ["Id", "PrincipalId"]
            .iter()
            .any(|name| entry.get(*name).is_some_and(Value::is_number))
}

/// Every filter in a request's address, decoded. A request of `spo` has one
/// at most.
fn filters_of(url: &Url) -> Vec<String> {
    url.query_pairs()
        .filter(|(name, _)| name.eq_ignore_ascii_case("$filter"))
        .map(|(_, filter)| filter.into_owned())
        .collect()
}

/// Whether a 500 is SharePoint's way to say that the filter on a list's rows
/// names a column that does not exist (Observed). The code is a general one,
/// so on any other request it may pass. A later page shows that the filter
/// is a good one.
fn refuses_filter(url: &Url, code: &str) -> bool {
    url.path().ends_with("/items")
        && !filters_of(url).is_empty()
        && !url
            .query_pairs()
            .any(|(name, _)| name.eq_ignore_ascii_case("$skiptoken"))
        && ErrorKind::is_general(code)
}

/// The `Accept` header for a JSON request. SharePoint adds metadata to every
/// object unless it is told not to, in a form that Graph answers with 400.
fn accept_for(url: &Url) -> &'static str {
    if url.host_str() == Some(hosts::GRAPH_HOST) {
        "application/json"
    } else {
        "application/json;odata=nometadata"
    }
}

/// A `POST` that reads has a body. A route gives `null` for one that it could
/// not write, and that is never sent in its place.
fn has_a_body(body: Option<&Value>) -> Result<()> {
    if body.is_some_and(Value::is_null) {
        return Err(SpoError::message(
            "nothing was sent, because the request could not be written: a text in it holds a \
             character that it cannot carry",
        ));
    }
    Ok(())
}

fn read_method(body: Option<&Value>) -> &'static str {
    if body.is_some() {
        "POST"
    } else {
        "GET"
    }
}

fn host_of(url: &Url) -> String {
    sanitize(url.host_str().unwrap_or("[no host]"))
}

/// SharePoint's id for a request, else Graph's, else the one that Graph
/// says the client gave. `spo` gives none, and Graph then makes one up
/// (Docs), so the last is a fallback for an answer without the second.
/// Header names are compared without regard to case: `SPRequestGuid` is
/// the first.
fn correlation_id(headers: &HeaderMap) -> String {
    ["sprequestguid", "request-id", "client-request-id"]
        .iter()
        .filter_map(|name| header(headers, name))
        .find(|id| !id.trim().is_empty())
        .unwrap_or_default()
}

fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// Between half and all of 500 ms × 2^(attempt − 1), so that several
/// clients turned away together do not come back together.
fn backoff(attempt: u32) -> Result<Duration> {
    let full = 500_u64 << attempt.saturating_sub(1).min(6);
    let random = getrandom::u32()
        .map_err(|error| SpoError::message(format!("no random numbers: {error}")))?;
    let half = full / 2;
    Ok(Duration::from_millis(half + u64::from(random) % (half + 1)))
}

/// A `Retry-After` value: whole seconds, or an HTTP date, counted from
/// `now`. A date in the past means no wait. Anything else is ignored.
fn retry_after(value: &str, now: jiff::Timestamp) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = jiff::fmt::rfc2822::parse(value).ok()?;
    Some(Duration::try_from(date.timestamp().duration_since(now)).unwrap_or(Duration::ZERO))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `fetch` asks this before a token is taken. A route's own address is
    /// refused first, so only a caller that skipped it gets this far.
    #[test]
    fn a_request_whose_body_could_not_be_written_is_not_sent() {
        use crate::routes::ReadPost;
        for start in ["a\u{1}b", "a\nb"] {
            let pages = [
                ReadPost::Sites {
                    with_onedrive: false,
                    start: start.to_owned(),
                },
                ReadPost::DeletedSites {
                    start: start.to_owned(),
                },
                ReadPost::VersionReport {
                    site: "https://contoso.sharepoint.com/sites/finance".to_owned(),
                    file: start.to_owned(),
                },
            ];
            for route in pages {
                let body = route.body();
                assert!(body.is_null(), "{route:?}");
                let refused = has_a_body(Some(&body)).unwrap_err().to_string();
                assert!(refused.contains("nothing was sent"), "{refused}");
            }
        }
        // A `GET`, and every body that a route can write.
        assert!(has_a_body(None).is_ok());
        let site = "https://contoso.sharepoint.com/sites/finance".to_owned();
        for route in [
            ReadPost::Sites {
                with_onedrive: true,
                start: "0".to_owned(),
            },
            ReadPost::DeletedSites {
                start: "0".to_owned(),
            },
            ReadPost::VersionReport {
                site: site.clone(),
                file: format!("{site}/Docs/versions.csv"),
            },
            ReadPost::SiteProperties {
                address: site.clone(),
            },
            ReadPost::SiteAdministrators {
                site: uuid::Uuid::nil(),
            },
            ReadPost::SiteUse { after: None },
            ReadPost::SiteUseCount,
            ReadPost::VersionLimits {
                site: site.clone(),
                library: "Documents".to_owned(),
            },
            ReadPost::TrimState {
                site: site.clone(),
                library: None,
            },
            ReadPost::Search {
                query: "x".to_owned(),
                from: 0,
                size: 1,
                newest_first: false,
            },
        ] {
            assert!(has_a_body(Some(&route.body())).is_ok(), "{route:?}");
        }
    }

    #[test]
    fn backoff_grows_and_stays_within_its_jitter() {
        for attempt in 1..=3 {
            let full = 500 << (attempt - 1);
            for _ in 0..50 {
                let wait = backoff(attempt).unwrap().as_millis();
                assert!((full / 2..=full).contains(&wait), "{attempt}: {wait}");
            }
        }
        assert!(backoff(u32::MAX).is_ok());
    }

    #[test]
    fn retry_after_takes_seconds_or_an_http_date() {
        let now = crate::env::test_epoch();
        assert_eq!(retry_after("7", now), Some(Duration::from_secs(7)));
        assert_eq!(
            retry_after("Mon, 05 Jan 2026 09:00:12 GMT", now),
            Some(Duration::from_secs(12))
        );
        assert_eq!(
            retry_after("Mon, 05 Jan 2026 08:00:00 GMT", now),
            Some(Duration::ZERO)
        );
        assert_eq!(retry_after("soon", now), None);
        assert_eq!(retry_after("-1", now), None);
    }

    #[test]
    fn a_ca_bundle_must_hold_certificates() {
        let file = tempfile::NamedTempFile::new().unwrap();
        for text in ["", "not a certificate"] {
            std::fs::write(file.path(), text).unwrap();
            let error = HttpClient::new(Some(file.path())).unwrap_err().to_string();
            assert!(error.contains("--ca-bundle"), "{error}");
        }
        assert!(HttpClient::new(Some(Path::new("/nonexistent"))).is_err());
        assert!(HttpClient::new(None).is_ok());
    }

    #[test]
    fn an_address_that_is_a_credential_is_registered_whole_and_in_its_long_parts() {
        let redactor = Redactor::new();
        register_address(
            "https://contoso.sharepoint.com/x?UniqueId=1&tempauth=canary-tempauth-0001",
            &redactor,
        );
        assert_eq!(redactor.redact("canary-tempauth-0001"), "[redacted]");
        assert_eq!(redactor.redact("UniqueId=1"), "UniqueId=1");
        register_address(
            "https://contoso.sharepoint.com/x?sig=canary%2Bsignature%2F0001",
            &redactor,
        );
        for form in ["canary%2Bsignature%2F0001", "canary+signature/0001"] {
            assert_eq!(redactor.redact(form), "[redacted]");
        }
    }
}
