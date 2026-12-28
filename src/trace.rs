//! `--trace DIR`: one JSON file per exchange (`docs/SPEC.md` section
//! 4.9), for learning response shapes. Traces never become fixtures.
//!
//! - Request headers are never written, so no token reaches a trace.
//! - Of the response headers, only `KEPT_HEADERS` are written.
//! - Every URL, in the request, in a `location` header (resolved against
//!   the request first) and anywhere in any string of a body, passes
//!   through `redact::url`.
//! - The whole record is redacted as a value, then checked again as bytes.
//! - Token endpoint exchanges are never traced: only `http::Transport`
//!   records.
//! - A downloaded file's body is never written; only its length is.
//! - A pre-authenticated download address is a secret: the trace shows its
//!   host and nothing else of it (`TracedBody::Omitted`, `LocationShown`).
//! - New directories are created 0700 and files 0600 on Unix.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};
use url::Url;

use crate::env::Clock;
use crate::error::{Result, SpoError};
use crate::output::sanitize;
use crate::redact::{self, Redactor};

/// The response headers a trace keeps.
pub const KEPT_HEADERS: &[&str] = &[
    "content-type",
    "content-length",
    "location",
    "retry-after",
    "request-id",
    "client-request-id",
    "date",
    "x-ms-ags-diagnostic",
    // SharePoint's correlation id, and what it says about a refused token.
    "sprequestguid",
    "www-authenticate",
    "x-ms-diagnostics",
];

/// How much of a `location` header a trace shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationShown {
    /// The address, with its query redacted.
    Redacted,
    /// The host alone: the address is itself a credential.
    HostOnly,
}

/// The longest part of a trace file name taken from the URL's last path
/// segment.
const NAME_SEGMENT_CHARS: usize = 40;

/// A response, as a trace records it.
#[derive(Debug, Clone, Copy)]
pub struct TracedResponse<'a> {
    pub status: u16,
    pub headers: &'a reqwest::header::HeaderMap,
    pub body: TracedBody<'a>,
    pub location: LocationShown,
}

/// What a trace keeps of a response body.
#[derive(Debug, Clone, Copy)]
pub enum TracedBody<'a> {
    /// A JSON body, with its URLs redacted.
    Json(&'a [u8]),
    /// A downloaded file: only its length is recorded, never its bytes.
    Omitted { bytes: u64 },
}

/// One request and what came back: a response, or the error that took its
/// place.
#[derive(Debug, Clone, Copy)]
pub struct Exchange<'a> {
    pub method: &'a str,
    pub url: &'a Url,
    pub request_body: Option<&'a Value>,
    pub response: Option<TracedResponse<'a>>,
    pub error: Option<&'a str>,
}

/// Writes trace files into one directory.
pub struct TraceSink {
    dir: PathBuf,
    redactor: Arc<Redactor>,
    clock: Arc<dyn Clock>,
    /// The time stamp of the last file name, so names stay unique and in
    /// order when the clock does not move between two exchanges.
    last_nanos: Mutex<i64>,
    /// The exchanges written to a file, and those that could not be.
    written: AtomicU64,
    unwritten: AtomicU64,
}

impl std::fmt::Debug for TraceSink {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TraceSink")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

impl TraceSink {
    /// Opens `dir`, creating it and any missing parents with mode 0700 on
    /// Unix; an existing directory keeps its mode. A link or a
    /// non-directory at `dir` is refused. Warns on `warnings` that traces
    /// hold tenant data, and again when `dir` is inside a git work tree.
    pub fn open(
        dir: &Path,
        redactor: Arc<Redactor>,
        clock: Arc<dyn Clock>,
        warnings: &mut dyn Write,
    ) -> Result<Self> {
        let context = |error: SpoError| {
            error.context(format!(
                "opening the trace directory {}",
                sanitize(&dir.display().to_string())
            ))
        };
        // Normalised first, so a trailing separator cannot make the check
        // follow a link; the check refuses a symlink and, on Windows, any
        // reparse point, as the configuration directory's does.
        let dir = &crate::config::normalise(dir);
        if crate::config::check_dir_kind(dir)
            .map_err(context)?
            .is_none()
        {
            crate::config::ensure_private_dir(dir).map_err(context)?;
        }
        // Before any warning: under --json a failure must leave stderr
        // empty.
        probe_write(dir).map_err(|error| context(error.into()))?;
        let shown = sanitize(&dir.display().to_string());
        writeln!(
            warnings,
            "warning: trace files hold tenant data (site and file names, addresses, people); keep \
             {shown} out of version control"
        )?;
        if inside_git_work_tree(dir) {
            writeln!(
                warnings,
                "warning: the trace directory {shown} is inside a git work tree; add it to \
                 .gitignore or choose a directory outside the repository"
            )?;
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            redactor,
            clock,
            last_nanos: Mutex::new(i64::MIN),
            written: AtomicU64::new(0),
            unwritten: AtomicU64::new(0),
        })
    }

    /// Writes one exchange to a new file and returns its path.
    pub fn record(&self, exchange: &Exchange<'_>) -> Result<PathBuf> {
        let result = self.write(exchange);
        let count = match result {
            Ok(_) => &self.written,
            Err(_) => &self.unwritten,
        };
        count.fetch_add(1, Ordering::Relaxed);
        result
    }

    /// The line a traced run ends with: how many exchanges were recorded,
    /// one file each, and where, so that the operator knows what to remove
    /// afterwards; and how many could not be written, when any.
    pub fn summary(&self) -> String {
        let written = self.written.load(Ordering::Relaxed);
        let unwritten = self.unwritten.load(Ordering::Relaxed);
        let shown = sanitize(&self.dir.display().to_string());
        let mut line = format!(
            "trace: {written} exchange{} recorded in {shown}, one file each",
            if written == 1 { "" } else { "s" }
        );
        if unwritten > 0 {
            line.push_str(&format!("; {unwritten} could not be written"));
        }
        line
    }

    fn write(&self, exchange: &Exchange<'_>) -> Result<PathBuf> {
        let now = self.clock.now();
        let nanos = {
            let mut last = self
                .last_nanos
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let nanos = i64::try_from(now.as_nanosecond())
                .unwrap_or(0)
                .max(last.saturating_add(1));
            *last = nanos;
            nanos
        };
        let mut record = Map::new();
        record.insert("time".into(), Value::from(format!("{now:.3}")));
        record.insert(
            "request".into(),
            json!({
                "method": exchange.method,
                "url": redact::url(exchange.url, &self.redactor),
                "body": exchange
                    .request_body
                    .map(|body| redact_urls(body, &self.redactor))
                    .unwrap_or(Value::Null),
            }),
        );
        record.insert(
            "response".into(),
            exchange.response.map_or(Value::Null, |response| {
                response_value(response, exchange.url, &self.redactor)
            }),
        );
        if let Some(error) = exchange.error {
            record.insert(
                "error".into(),
                Value::from(redact::urls_in_text(error, &self.redactor)),
            );
        }
        let safe = redact::result_value(&Value::Object(record), &self.redactor);
        let mut bytes = serde_json::to_vec_pretty(&safe)?;
        bytes.push(b'\n');
        // A match left outside a string (a number, say) cannot be removed
        // without breaking the JSON; a trace is for reading, so it is
        // removed anyway.
        if self.redactor.recognises_bytes(&bytes) {
            bytes = self.redactor.redact_bytes(&bytes);
        }
        let path = self.dir.join(file_name(
            nanos,
            exchange.method,
            exchange.url,
            &self.redactor,
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            // A file that may be incomplete is not left behind: the
            // summary counts this exchange as not written.
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(error.into());
        }
        Ok(path)
    }
}

/// `<unix-nanos>-<METHOD>-<last path segment, 40 chars>.json`, with every
/// character outside `[A-Za-z0-9._-]` replaced by `_`. The segment is
/// taken from the URL as `redact::url` shows it, so one that holds a
/// registered secret, whole or encoded, is `REDACTED` before it is cut.
fn file_name(nanos: i64, method: &str, url: &Url, redactor: &Redactor) -> String {
    let shown = Url::parse(&redact::url(url, redactor)).unwrap_or_else(|_| url.clone());
    let segment = shown
        .path_segments()
        .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
        .unwrap_or("root");
    let segment = redactor.redact(segment);
    let segment: String = segment.chars().take(NAME_SEGMENT_CHARS).collect();
    let clean = |text: &str| -> String {
        text.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    format!("{nanos}-{}-{}.json", clean(method), clean(&segment))
}

fn response_value(response: TracedResponse<'_>, request: &Url, redactor: &Redactor) -> Value {
    let mut headers = Map::new();
    for name in KEPT_HEADERS {
        let values: Vec<String> = response
            .headers
            .get_all(*name)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .map(|value| {
                if *name == "location" {
                    location_text(request, value, response.location, redactor)
                } else {
                    // Whole secrets first: a rewritten address is no longer
                    // the one that was registered.
                    redact::urls_in_text(&redactor.redact(value), redactor)
                }
            })
            .collect();
        match values.as_slice() {
            [] => {}
            [one] => {
                headers.insert((*name).to_owned(), Value::from(one.clone()));
            }
            _ => {
                headers.insert((*name).to_owned(), Value::from(values));
            }
        }
    }
    let (body, bytes) = match response.body {
        TracedBody::Json(body) => (
            serde_json::from_slice::<Value>(body)
                .map(|value| redact_urls(&value, redactor))
                .unwrap_or(Value::Null),
            body.len() as u64,
        ),
        TracedBody::Omitted { bytes } => (Value::Null, bytes),
    };
    json!({
        "status": response.status,
        "headers": headers,
        "body": body,
        "bytes": bytes,
    })
}

/// What a trace shows for the address of an upload session.
const NO_UPLOAD_ADDRESS: &str = "[upload address not recorded]";

/// What a trace shows for a sharing link.
const NOT_RECORDED: &str = "[sharing link not recorded]";

/// A copy of `value` with every URL inside any string passed through
/// `redact::url`: whole-string links such as `downloadUrl` and
/// `@odata.nextLink`, and links quoted in free text such as an error
/// message. Object keys are strings too, and are redacted the same way.
pub fn redact_urls(value: &Value, redactor: &Redactor) -> Value {
    match value {
        // Graph's search marks the words it found, also inside an address,
        // which would then not be known for one.
        Value::String(text) if text.contains("<c0>") => {
            let text = text.replace("<c0>", "").replace("</c0>", "");
            Value::String(redact::urls_in_text(&redactor.redact(&text), redactor))
        }
        // Whole secrets first, as for a header.
        Value::String(text) => {
            Value::String(redact::urls_in_text(&redactor.redact(text), redactor))
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact_urls(item, redactor))
                .collect(),
        ),
        Value::Object(map) => {
            Value::Object(redact::with_distinct_keys(map.iter().map(|(key, item)| {
                let value = match (key.as_str(), item) {
                    // Whoever has one of these may open the item.
                    ("shareId", Value::String(_)) => NOT_RECORDED.into(),
                    // Any part of it may be the secret, the path too.
                    ("uploadUrl", Value::String(_)) => NO_UPLOAD_ADDRESS.into(),
                    ("link", Value::Object(link)) => {
                        let mut link = link.clone();
                        for secret in ["webUrl", "webHtml"] {
                            if link.get(secret).is_some_and(Value::is_string) {
                                link.insert(secret.to_owned(), NOT_RECORDED.into());
                            }
                        }
                        redact_urls(&Value::Object(link), redactor)
                    }
                    _ => redact_urls(item, redactor),
                };
                (redact::urls_in_text(&redactor.redact(key), redactor), value)
            })))
        }
        other => other.clone(),
    }
}

/// A `location` header as a trace shows it: resolved against the request
/// URL, so a relative, scheme-relative or query-only reference is
/// redacted like an absolute one. A value that does not resolve is left
/// out.
fn location_text(request: &Url, value: &str, shown: LocationShown, redactor: &Redactor) -> String {
    match request.join(value.trim()) {
        Ok(resolved) if shown == LocationShown::HostOnly => format!(
            "{}://{}/[pre-authenticated address not recorded]",
            resolved.scheme(),
            resolved.host_str().unwrap_or("[no host]")
        ),
        Ok(resolved) => redact::url(&resolved, redactor),
        Err(_) => "[location that could not be read]".to_owned(),
    }
}

/// Counts probe files, so each name is new within the process.
static PROBES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Creates and removes a file in `dir`, so a directory the tool cannot
/// write to is refused before any request is sent.
/// The name is unique to the process and the call, and a name already
/// taken (a stale probe, another open) moves on to the next.
fn probe_write(dir: &Path) -> std::io::Result<()> {
    probe_write_counting(dir, &PROBES)
}

/// `probe_write` with the counter given, so a test can know the names.
fn probe_write_counting(dir: &Path, counter: &std::sync::atomic::AtomicU64) -> std::io::Result<()> {
    let mut last = None;
    for _ in 0..8 {
        let count = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let probe = dir.join(format!(".spo-trace-probe-{}-{count}", std::process::id()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&probe) {
            Ok(file) => {
                drop(file);
                return std::fs::remove_file(&probe);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => last = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no free probe name")))
}

/// Whether `dir`, or any directory above it, holds a `.git` entry.
fn inside_git_work_tree(dir: &Path) -> bool {
    let resolved = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    resolved
        .ancestors()
        .any(|ancestor| std::fs::symlink_metadata(ancestor.join(".git")).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::{test_epoch, ManualClock};
    use reqwest::header::{HeaderMap, HeaderValue};

    fn sink(dir: &Path) -> (TraceSink, Arc<Redactor>, Vec<u8>) {
        let redactor = Arc::new(Redactor::new());
        let mut warnings = Vec::new();
        let sink = TraceSink::open(
            dir,
            redactor.clone(),
            Arc::new(ManualClock::new(test_epoch())),
            &mut warnings,
        )
        .unwrap();
        (sink, redactor, warnings)
    }

    fn read(path: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn the_summary_counts_the_files_written_and_those_that_could_not_be() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("trace");
        let (sink, _, _) = sink(&dir);
        let shown = sanitize(&crate::config::normalise(&dir).display().to_string());
        assert_eq!(
            sink.summary(),
            format!("trace: 0 exchanges recorded in {shown}, one file each")
        );
        let url = Url::parse("https://graph.microsoft.com/v1.0/x").unwrap();
        let exchange = Exchange {
            method: "GET",
            url: &url,
            request_body: None,
            response: None,
            error: Some("no response"),
        };
        sink.record(&exchange).unwrap();
        assert_eq!(
            sink.summary(),
            format!("trace: 1 exchange recorded in {shown}, one file each")
        );
        sink.record(&exchange).unwrap();
        // With the directory gone, a file cannot be written.
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(sink.record(&exchange).is_err());
        assert_eq!(
            sink.summary(),
            format!(
                "trace: 2 exchanges recorded in {shown}, one file each; 1 could not be written"
            )
        );
    }

    #[test]
    fn a_record_keeps_only_the_allowed_headers_and_redacts_urls_and_secrets() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("trace");
        let (sink, redactor, warnings) = sink(&dir);
        redactor.register("canary-graph-access-0001");
        // JSON escapes the quote and the backslash, so only redaction of
        // the value, before serialisation, can find this one.
        redactor.register("canary\"escaped\\0001");
        let warnings = String::from_utf8(warnings).unwrap();
        assert!(
            warnings.starts_with("warning: trace files hold tenant data"),
            "{warnings}"
        );
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("content-type", "application/json"),
            ("request-id", "request-0001"),
            ("set-cookie", "canary-cookie-0001"),
            ("x-other", "Bearer canary-graph-access-0001"),
            (
                "location",
                "https://graph.microsoft.com/v1.0/x?$top=1&sig=canary-sig-0001",
            ),
        ] {
            headers.insert(name, HeaderValue::from_static(value));
        }
        let body = serde_json::to_vec(&json!({
            "value": [{
                "description": "canary-graph-access-0001",
                "displayName": "canary\"escaped\\0001",
                "downloadUrl": concat!(
                    "https://contoso.sharepoint.com/_layouts/15/download.aspx",
                    "?action=Report&tempauth=canary-sig-0002",
                ),
            }],
        }))
        .unwrap();
        let url = Url::parse(
            "https://graph.microsoft.com/v1.0/drives/a/items?$top=1&code=canary-code-0001",
        )
        .unwrap();
        let path = sink
            .record(&Exchange {
                method: "GET",
                url: &url,
                request_body: None,
                response: Some(TracedResponse {
                    status: 200,
                    headers: &headers,
                    body: TracedBody::Json(&body),
                    location: LocationShown::Redacted,
                }),
                error: None,
            })
            .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("canary"), "{text}");
        let record = read(&path);
        assert_eq!(
            record["response"]["body"]["value"][0]["displayName"],
            "[redacted]"
        );
        assert_eq!(
            record["request"]["url"],
            "https://graph.microsoft.com/v1.0/drives/a/items?%24top=1&code=REDACTED"
        );
        assert_eq!(record["request"]["body"], Value::Null);
        let kept: Vec<&String> = record["response"]["headers"]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        assert_eq!(kept, ["content-type", "location", "request-id"]);
        assert_eq!(
            record["response"]["headers"]["location"],
            "https://graph.microsoft.com/v1.0/x?%24top=1&sig=REDACTED"
        );
        assert_eq!(
            record["response"]["body"]["value"][0]["description"],
            "[redacted]"
        );
        assert!(record["response"]["body"]["value"][0]["downloadUrl"]
            .as_str()
            .unwrap()
            .ends_with("?action=Report&tempauth=REDACTED"));
        assert_eq!(record["response"]["bytes"], body.len());
        assert_eq!(record["time"], "2026-01-05T09:00:00.000Z");
    }

    #[test]
    fn file_names_are_unique_ordered_and_sanitised() {
        let root = tempfile::tempdir().unwrap();
        let (sink, _, _) = sink(root.path());
        let url =
            Url::parse("https://graph.microsoft.com/v1.0/drives/a/items/a%20b%3Fc%2F..d/").unwrap();
        let exchange = Exchange {
            method: "GET",
            url: &url,
            request_body: None,
            response: None,
            error: Some("the request timed out"),
        };
        let first = sink.record(&exchange).unwrap();
        let second = sink.record(&exchange).unwrap();
        let names: Vec<String> = [&first, &second]
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        let epoch = test_epoch().as_nanosecond();
        assert_eq!(
            names,
            [
                format!("{epoch}-GET-a_20b_3Fc_2F..d.json"),
                format!("{}-GET-a_20b_3Fc_2F..d.json", epoch + 1),
            ]
        );
        assert_eq!(read(&first)["error"], "the request timed out");
        assert_eq!(read(&first)["response"], Value::Null);
        let long = Url::parse(&format!(
            "https://graph.microsoft.com/v1.0/{}",
            "x".repeat(60)
        ))
        .unwrap();
        assert_eq!(
            file_name(1, "GET", &long, &Redactor::new()),
            format!("1-GET-{}.json", "x".repeat(40))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_new_directory_is_0700_files_are_0600_and_a_link_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("a/trace");
        let (sink, _, _) = sink(&dir);
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        let url = Url::parse("https://graph.microsoft.com/v1.0/x").unwrap();
        let path = sink
            .record(&Exchange {
                method: "GET",
                url: &url,
                request_body: None,
                response: None,
                error: None,
            })
            .unwrap();
        assert_eq!(mode(&path), 0o600);
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        let error = TraceSink::open(
            &link,
            Arc::new(Redactor::new()),
            Arc::new(ManualClock::new(test_epoch())),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("is a link"), "{error}");
        // A trailing separator does not make the check follow the link.
        let slashed = PathBuf::from(format!("{}/", link.display()));
        let error = TraceSink::open(
            &slashed,
            Arc::new(Redactor::new()),
            Arc::new(ManualClock::new(test_epoch())),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("is a link"), "{error}");
        // Stale probes under the first three names do not block the probe,
        // and are left alone. The counter is the test's own, so the names
        // are known.
        let counter = std::sync::atomic::AtomicU64::new(0);
        let stale: Vec<PathBuf> = (0..3)
            .map(|count| dir.join(format!(".spo-trace-probe-{}-{count}", std::process::id())))
            .collect();
        for path in &stale {
            std::fs::write(path, b"").unwrap();
        }
        probe_write_counting(&dir, &counter).unwrap();
        assert_eq!(counter.load(std::sync::atomic::Ordering::Relaxed), 4);
        assert!(stale.iter().all(|path| path.exists()));
    }

    #[test]
    fn a_directory_inside_a_git_work_tree_gets_a_second_warning() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".git")).unwrap();
        let (_, _, warnings) = sink(&root.path().join("traces"));
        let warnings = String::from_utf8(warnings).unwrap();
        assert_eq!(warnings.lines().count(), 2, "{warnings}");
        assert!(warnings.contains("inside a git work tree"), "{warnings}");
    }

    #[test]
    fn a_file_name_never_carries_a_registered_secret() {
        let redactor = Redactor::new();
        redactor.register("canary+name/0001");
        let url = Url::parse(
            "https://graph.microsoft.com/v1.0/security/canary%2Bname%2F0001-and-a-long-tail-0123456789",
        )
        .unwrap();
        let name = file_name(1, "GET", &url, &redactor);
        assert_eq!(name, "1-GET-REDACTED.json");
        let url = Url::parse("https://graph.microsoft.com/v1.0/security/canary+name/0001").unwrap();
        assert!(!file_name(1, "GET", &url, &redactor).contains("canary"));
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_that_cannot_be_written_is_refused_at_open() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("read-only");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        // A privileged runner can write regardless of the mode; there is
        // nothing to test then.
        if std::fs::write(dir.join("probe"), b"").is_ok() {
            return;
        }
        let result = TraceSink::open(
            &dir,
            Arc::new(Redactor::new()),
            Arc::new(ManualClock::new(test_epoch())),
            &mut Vec::new(),
        );
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let error = result.unwrap_err();
        assert!(
            error.to_string().contains("opening the trace directory"),
            "{error}"
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn an_address_that_a_search_marked_is_still_one() {
        let marked = "see <c0>https</c0>://files.contoso.example/a?sig=canary-sig-0103 <ddd/>";
        let shown = redact_urls(&serde_json::json!({ "summary": marked }), &Redactor::new());
        assert!(!shown.to_string().contains("canary-sig"), "{shown}");
        assert!(shown.to_string().contains("files.contoso.example"));
    }

    #[test]
    fn keys_that_redact_to_one_keep_every_value() {
        let redactor = Redactor::new();
        let first = ["https://", "files.contoso.example/a?sig=canary-sig-0101"].concat();
        let second = ["https://", "files.contoso.example/a?sig=canary-sig-0102"].concat();
        let value = serde_json::json!({ first: 1, second: 2, "plain": 3 });
        let shown = redact_urls(&value, &redactor);
        let object = shown.as_object().unwrap();
        assert_eq!(object.len(), 3, "{shown}");
        let text = shown.to_string();
        assert!(!text.contains("canary-sig"), "{text}");
        let mut values: Vec<i64> = object.values().map(|v| v.as_i64().unwrap()).collect();
        values.sort();
        assert_eq!(values, [1, 2, 3]);
        assert_eq!(object["plain"], 3);
    }

    #[test]
    fn a_registered_address_in_a_body_leaves_no_path() {
        let redactor = Redactor::default();
        let address = "https://contoso.sharepoint.com/u/a-secret-in-the-path/s?guid=1";
        crate::http::register_address(address, &redactor);
        for text in [
            format!("refused at {address}"),
            format!("<c0>refused</c0> at {address}"),
        ] {
            let body = json!({"message": text, (text.clone()): 1});
            let shown = redact_urls(&body, &redactor).to_string();
            assert!(!shown.contains("a-secret"), "{shown}");
        }
    }
}
