//! `SpoError`, and the classifier that names a refusal from SharePoint or
//! Graph (`docs/SPEC.md` section 4.6). The classifier reads the HTTP
//! status, Graph's error code, and SharePoint's HRESULT and .NET type name.
//! It never reads message text: tenants answer in their own language.

use std::time::Duration;

use thiserror::Error;

/// Every failure a command can return. A command that fails returns
/// `Err(SpoError)`; the top-level printer in `cli` turns it into exit 1
/// and, under `--json`, into `{"error": {"code", "status", "message"}}`.
///
/// Control flow must use the variants and the predicates below, never the
/// rendered message.
#[derive(Debug, Error)]
pub enum SpoError {
    #[error("{0}")]
    Message(String),

    #[error("{context}: {source}")]
    Context {
        context: String,
        #[source]
        source: Box<SpoError>,
    },

    /// An answer over the size limit; the host that sent it, and the limit.
    #[error("{0}'s response exceeds {1} bytes")]
    TooLarge(String, usize),

    #[error("I/O operation failed: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON operation failed: {0}")]
    Json(#[from] serde_json::Error),

    /// A refusal from the identity platform. Only the allow-listed fields
    /// of the error body are kept, and the description has been through the
    /// Redactor.
    #[error("{0}")]
    OAuth(Box<OAuthDetails>),

    /// The id token carried none of `preferred_username`, `upn` and
    /// `email`, so the account cannot be named.
    #[error(
        "the sign-in returned no account name: the id token has no preferred_username, upn or \
         email claim{}",
        .detail.as_deref().map(|detail| format!(" ({detail})")).unwrap_or_default()
    )]
    NoAccountClaim { detail: Option<String> },

    /// Azure Access Control Service credentials: a client id and secret made
    /// on a site's `appregnew.aspx` page.
    #[error(
        "spo takes no client secret. A client id and secret made in SharePoint (appregnew.aspx) \
         used Azure Access Control Service, which Microsoft ended for SharePoint Online on 2 April \
         2026, and SharePoint also refuses app-only tokens obtained with an Entra client secret. \
         Sign in as a person with 'spo auth login --client-id <application-client-id> --tenant-id \
         <tenant-id>', using an app registration in Microsoft Entra ID: \
         https://github.com/aberoham/ms-spo-cli/blob/main/docs/auth.md"
    )]
    AcsNotSupported,

    #[error("the HTTP client could not be set up: {0}")]
    Http(#[from] reqwest::Error),

    /// A refusal from Graph or SharePoint, classified.
    #[error("{0}")]
    Api(Box<ApiError>),

    /// The token provider could not supply a token for a request: the
    /// refresh was refused or failed, or its result could not be stored.
    /// Kept apart from the request's own failures, so that `doctor` can
    /// tell a host with no token from a host that refuses. The code and
    /// status are the source's.
    #[error("no token for {host}: {source}")]
    TokenUnavailable {
        host: String,
        #[source]
        source: Box<SpoError>,
    },

    /// An address from a response whose origin is not one the client may
    /// send to. `host` is its host alone.
    #[error("the server answered with a {what} on another host ({host}); refusing to follow it")]
    ForeignOrigin { what: &'static str, host: String },

    /// A success status whose body is not the JSON asked for, such as a
    /// sign-in or proxy page.
    #[error(
        "{host} answered HTTP {status} with {kind} instead of JSON, so something other than \
         SharePoint or Graph may have answered (a proxy or a sign-in page). It begins: {start}"
    )]
    UnexpectedBody {
        host: String,
        status: u16,
        kind: String,
        start: String,
    },

    /// A read that got no complete response in any of its attempts.
    #[error("could not reach {host}: {reason} ({attempts} attempts)")]
    Unreachable {
        host: String,
        reason: String,
        attempts: u32,
    },

    /// The tenant's SharePoint host is not known.
    #[error(
        "the tenant's SharePoint host is not known, because Graph did not name it at sign-in; \
         sign in again with 'spo auth login --tenant-host <name>.sharepoint.com'"
    )]
    TenantHostUnknown,

    /// The command needs a higher access level than the sign-in recorded.
    /// Refused before any network call.
    #[error(
        "'spo {command}' needs access level {needed}, and this sign-in's level is {held}; sign in \
         again with 'spo auth login --access {needed}{with}', or choose another account with --account"
    )]
    AccessLevelTooLow {
        command: &'static str,
        needed: &'static str,
        held: &'static str,
        /// What else that sign-in needs.
        with: &'static str,
    },

    /// A sharing link that this account cannot use as it stands.
    #[error(
        "this account cannot use this sharing link as it stands (HTTP {status}{}). It may be \
         gone, or it may have to be accepted first, which spo never does, because that can give \
         the account lasting access. To accept it, open the link in a browser as this account, \
         then run the command again with the address the browser shows",
        correlation_text(.correlation_id)
    )]
    LinkNeedsRedeeming {
        status: u16,
        correlation_id: CorrelationId,
    },

    /// An answer of Graph or SharePoint that was no refusal, and whose form
    /// the tool does not know. The message says all of it, the id too.
    #[error("{message}")]
    UnknownAnswer {
        message: String,
        /// The id of the answer; empty if it had none.
        correlation_id: CorrelationId,
    },

    /// Nothing has the name given.
    #[error("{0}")]
    NotFound(String),

    /// Several things have the name given. The message lists their ids.
    #[error("{0}")]
    Ambiguous(String),

    /// Nobody was found by the address that was typed for a person, before
    /// anything was sent. The code is the one of SharePoint's own refusal of
    /// a person whom it does not know, with status 0: no answer said it.
    #[error("{0}")]
    PersonNotFound(String),

    /// Something was found by the address that was typed for a person, and
    /// it is no person: a group, or what stands for many.
    #[error("{0}")]
    NotAPerson(String),

    /// Something in SharePoint has the name that a new thing should get.
    #[error("{0}")]
    AlreadyExists(String),

    /// `--no-write` stopped a command that changes the tenant.
    #[error(
        "nothing was done, because --no-write (or SPO_NO_WRITE) refuses every command that \
             changes the tenant"
    )]
    WriteRefused,

    /// Ctrl-C between sending a write and reading it back.
    #[error(
        "interrupted after the change was sent and before it was checked. It may have been made, so \
         look before you repeat the command"
    )]
    InterruptedWrite,

    /// The local file exists.
    #[error("{0} already exists; pass --force to replace it")]
    TargetExists(String),

    /// A download whose bytes are not the file Graph described. Nothing was
    /// kept.
    #[error("the download was not kept: {0}")]
    DownloadMismatch(String),

    #[error("interrupted")]
    Interrupted,

    /// A credential-store failure, kept as its rendered message only:
    /// `keyring::Error`'s `Debug` form can hold the stored bytes (as in
    /// `BadEncoding`), and this enum derives `Debug`.
    #[error("credential store operation failed: {0}")]
    Keyring(String),

    /// A stored password entry that its backend cannot decode (on Windows,
    /// a blob that is not UTF-16LE). Kept apart from access failures, so
    /// that a repair the ownership check authorised can replace it.
    #[error("a stored credential entry could not be decoded: {0}")]
    CredentialEncoding(String),

    #[error(
        "another spo process kept the credential lock {path} busy for over {seconds} seconds; \
         wait for it to finish and try again"
    )]
    CredentialLockBusy { path: String, seconds: u64 },

    #[error("could not {action} the credential lock file {path}: {source}")]
    CredentialLockFailed {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// The id that Graph or SharePoint gave an answer: the text as it may be
/// shown, and whether what came was an id. That is decided on the text as it
/// came, before anything is taken out of it: `abc`, an invisible character
/// and `123` are not the id `abc123`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CorrelationId {
    shown: String,
    plain: bool,
}

impl CorrelationId {
    /// `raw` is what the service sent, and `shown` the same after the
    /// redactor and `sanitize`.
    pub fn new(raw: &str, shown: String) -> Self {
        Self {
            // A redactor that changed it found a secret in it.
            plain: is_plain_id(raw) && raw == shown,
            shown,
        }
    }

    /// For a message.
    pub fn shown(&self) -> &str {
        &self.shown
    }

    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    /// For the field of its own in `--json`: only what came as an id.
    pub fn field(&self) -> Option<&str> {
        self.plain.then_some(self.shown.as_str())
    }
}

impl std::fmt::Display for CorrelationId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.shown)
    }
}

fn correlation_text(id: &CorrelationId) -> String {
    if id.is_empty() {
        String::new()
    } else {
        format!("; correlation id {id}")
    }
}

/// The allow-listed fields of an identity-platform error body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OAuthDetails {
    pub operation: String,
    pub status: u16,
    pub error: String,
    pub description: String,
    pub error_codes: Vec<i64>,
    pub trace_id: String,
    pub correlation_id: String,
    pub timestamp: String,
}

/// Whether `code` is a plain identifier, such as `Forbidden` or
/// `Authorization_RequestDenied`: non-empty, at most 64 characters, ASCII
/// letters, digits and `_` only. Any other text in an error code could hold
/// an address or other tenant text, so it is never shown.
pub fn is_plain_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 64
        && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether `id` has the form of an id for a request: non-empty, at most 64
/// characters, ASCII letters, digits and `-` only. Graph and SharePoint send
/// GUIDs. Text of another form stays in the message, and gets no field of its
/// own in `--json`, where it would stand unmarked. `CorrelationId::new` asks
/// this of the text as it came.
pub fn is_plain_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// SharePoint's HRESULTs that the tool acts on (Community, from the Python
/// client's source; none is documented by Microsoft).
pub mod hresult {
    /// `SPQueryThrottledException`: the 5,000-item list view threshold.
    pub const LIST_VIEW_THRESHOLD: i64 = -2147024860;
    /// `UnauthorizedAccessException`.
    pub const ACCESS_DENIED: i64 = -2147024891;
    pub const FILE_NOT_FOUND: i64 = -2147024894;
    pub const PATH_NOT_FOUND: i64 = -2147024893;
    pub const INVALID_ARGUMENT: i64 = -2147024809;
    /// `SPException` without a code of its own, such as a filter on a column
    /// that does not exist (Observed, as HTTP 500).
    pub const GENERAL: i64 = -2146232832;
    /// Checked out by someone, as opposed to locked by an open editor.
    pub const CHECKED_OUT: i64 = -2130575306;
    /// The whole site is closed (Observed, as HTTP 500, on a site with the
    /// lock `NoAccess`).
    pub const SITE_BLOCKED: i64 = -2130575247;
    /// Nobody has that login name (Observed, as HTTP 404).
    pub const NO_SUCH_PERSON: i64 = -2130575276;
    /// The site is read-only (Observed, when an administrator was added to a
    /// site with the lock `ReadOnly`).
    pub const SITE_READ_ONLY: i64 = -2147024684;
    /// `SPListDataValidationException`: the list's own rule refuses the
    /// values. The row was not made or changed (Observed, as HTTP 500).
    pub const LIST_RULE: i64 = -2130575162;
}

/// The innermost code with which Graph and an upload session say that the
/// library's own rule refuses the file, under HTTP 500 and `generalException`.
/// The file was there all the same, whole after a copy and empty after an
/// upload (Observed).
pub const LIBRARY_RULE: &str = "tP_E_VALIDATION_ITEM_FAILED";

/// The same from a copy that had begun and then failed (Observed). Its letters come in an odd mix of cases.
pub const COPY_RULE: &str = "v_listdatavalidation_movecopy_notsupported";

/// What a refusal means, from its codes alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    NotFoundOrHidden,
    /// The request named a person whom the directory does not know.
    PersonNotFound,
    AccessDenied,
    /// Graph refused the address of something in a site that it then showed
    /// to the same account, with its libraries, none of which holds the
    /// address. Set by `commands::file`: the codes are those of
    /// `AccessDenied`, and so is the name in `--json`. Fewer causes fit.
    RefusedInOpenSite,
    ListViewThreshold,
    FileLocked,
    CheckedOut,
    /// The answer to a question about a whole site, such as an archived one.
    /// Set by `graph::site`: the code alone may be a file's too.
    SiteLocked,
    Changed,
    NameTaken,
    /// The validation formula of the list or library said no.
    RefusedByRule,
    ClaimsChallenge,
    /// The token was refused, and a new one as well.
    TokenRefused,
    Other,
}

impl ErrorKind {
    /// `code` is Graph's error code or SharePoint's, as sent.
    pub fn classify(status: u16, code: &str, claims_challenge: bool) -> Self {
        let hresult = hresult_of(code);
        match (status, hresult) {
            (_, Some(hresult::LIST_VIEW_THRESHOLD)) => Self::ListViewThreshold,
            // Graph can say it in the code as well as in a header (Docs).
            (401 | 403, _) if claims_challenge || code == "insufficient_claims" => {
                Self::ClaimsChallenge
            }
            (401, _) => Self::TokenRefused,
            (403, _) | (_, Some(hresult::ACCESS_DENIED)) => Self::AccessDenied,
            (_, Some(hresult::SITE_BLOCKED | hresult::SITE_READ_ONLY)) => Self::SiteLocked,
            // 200 is how the older client protocol says that it failed.
            (200 | 404, Some(hresult::NO_SUCH_PERSON)) => Self::PersonNotFound,
            (_, Some(hresult::LIST_RULE)) => Self::RefusedByRule,
            _ if code == LIBRARY_RULE => Self::RefusedByRule,
            // The administration says this with HTTP 500 (Observed).
            (500, _) if type_name_of(code) == NO_SUCH_SITE => Self::NotFoundOrHidden,
            // A version report into a file that is there, or into a folder
            // that is not (Observed).
            (200, _) if type_name_of(code) == REPORT_EXISTS => Self::NameTaken,
            (200, _) if type_name_of(code) == NO_SUCH_FOLDER => Self::NotFoundOrHidden,
            (404, _) | (_, Some(hresult::FILE_NOT_FOUND | hresult::PATH_NOT_FOUND)) => {
                Self::NotFoundOrHidden
            }
            (412, _) => Self::Changed,
            (409, _) if code == "nameAlreadyExists" => Self::NameTaken,
            (423, Some(hresult::CHECKED_OUT)) => Self::CheckedOut,
            (423, _) => Self::FileLocked,
            _ => Self::Other,
        }
    }

    /// Whether a 500 with this code would only fail again.
    pub fn is_permanent(status: u16, code: &str) -> bool {
        Self::classify(status, code, false) != Self::Other
            || hresult_of(code) == Some(hresult::INVALID_ARGUMENT)
    }

    /// Whether SharePoint gave only its general code, which says nothing
    /// about the cause.
    pub fn is_general(code: &str) -> bool {
        hresult_of(code) == Some(hresult::GENERAL)
    }

    fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::NotFoundOrHidden => "NotFoundOrHidden",
            Self::PersonNotFound => "PersonNotFound",
            Self::AccessDenied | Self::RefusedInOpenSite => "AccessDenied",
            Self::ListViewThreshold => "ListViewThreshold",
            Self::FileLocked => "FileLocked",
            Self::CheckedOut => "CheckedOut",
            Self::SiteLocked => "SiteLocked",
            Self::Changed => "Changed",
            Self::NameTaken => "AlreadyExists",
            Self::RefusedByRule => "RefusedByRule",
            Self::ClaimsChallenge => "ClaimsChallenge",
            Self::TokenRefused => "TokenRefused",
            Self::Other => return None,
        })
    }

    fn explanation(self) -> &'static str {
        match self {
            Self::NotFoundOrHidden => {
                "it is missing, or hidden from this account; SharePoint does not say which"
            }
            Self::PersonNotFound => {
                "nobody has that sign-in address or login name, or more than one has it. A guest is \
                 known by a login name with #ext# in it, not by their own address"
            }
            Self::AccessDenied | Self::RefusedInOpenSite => "access denied",
            Self::ListViewThreshold => {
                "the list has more items than SharePoint will look through at once (5,000 by \
                 default); a filter on an indexed column or on ID that matches fewer rows is usually \
                 answered"
            }
            Self::FileLocked => {
                "it is locked: someone may have the file open, or its whole site may be locked"
            },
            Self::CheckedOut => "the file is checked out",
            Self::SiteLocked => {
                "the site itself is locked, and may be archived; a SharePoint administrator can look \
                 with 'spo admin site get'"
            }
            Self::Changed => "the item changed since it was read; run the command again",
            Self::NameTaken => "something with that name is already there",
            Self::RefusedByRule => {
                "the list or library has a rule of its own (its validation settings) that refuses \
                 this"
            }
            Self::ClaimsChallenge => {
                "Conditional Access wants a new sign-in for this host; run 'spo auth login \
                 --browser' again"
            }
            Self::TokenRefused => "the host refused the token",
            Self::Other => "",
        }
    }
}

/// The number in a SharePoint error code, `-2147024891, System.…Exception`.
/// What the `-admin` host says when it does not know a site.
const REPORT_EXISTS: &str =
    "Microsoft.SharePoint.Administration.SPFileVersionExpirationReportAlreadyExistException";
const NO_SUCH_FOLDER: &str = "Microsoft.FileStore.Exceptions.PathNotFoundException";
const NO_SUCH_SITE: &str = "Microsoft.Online.SharePoint.Common.SpoNoSiteException";

/// The type name after the number in a SharePoint code.
fn type_name_of(code: &str) -> &str {
    code.split_once(',').map_or("", |(_, name)| name.trim())
}

fn hresult_of(code: &str) -> Option<i64> {
    code.split(',').next()?.trim().parse().ok()
}

/// A refusal from Graph or SharePoint. Only allow-listed fields of the
/// error body are kept, and all of them have been through the Redactor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub kind: ErrorKind,
    pub host: String,
    /// The account the request was made as.
    pub account: String,
    pub status: u16,
    /// Graph's code, or SharePoint's `HRESULT, type name`; empty when the
    /// body had none that is safe to show.
    pub code: String,
    /// The server's own words, in the tenant's language.
    pub message: String,
    /// SharePoint's or Graph's id for the request, which support needs.
    pub correlation_id: CorrelationId,
    pub date: String,
    /// The wait that the server asked for.
    pub retry_after: Option<std::time::Duration>,
    /// What fits the evidence, most likely first (`docs/SPEC.md` section
    /// 6.4). Filled in by `capability::explain`.
    pub causes: Vec<String>,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} answered HTTP {}", self.host, self.status)?;
        let explanation = self.kind.explanation();
        if !explanation.is_empty() {
            write!(formatter, ": {explanation}")?;
        }
        if matches!(
            self.kind,
            ErrorKind::AccessDenied | ErrorKind::RefusedInOpenSite
        ) && !self.account.is_empty()
        {
            write!(formatter, " for {}", self.account)?;
        }
        if !self.causes.is_empty() {
            write!(formatter, ". Likely causes: {}", self.causes.join("; "))?;
        }
        let mut details = Vec::new();
        for (label, value) in [
            ("code", &self.code),
            ("the server said", &self.message),
            ("correlation id", &self.correlation_id.shown),
            ("date", &self.date),
        ] {
            if !value.is_empty() {
                details.push(format!("{label}: {value}"));
            }
        }
        if !details.is_empty() {
            write!(formatter, " ({})", details.join("; "))?;
        }
        Ok(())
    }
}

/// Whether a SharePoint error code is safe to show: a number, then
/// optionally a .NET type name.
pub fn is_sharepoint_code(code: &str) -> bool {
    let (number, name) = code.split_once(',').unwrap_or((code, ""));
    number.trim().parse::<i64>().is_ok()
        && code.len() <= 160
        && name
            .trim()
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '`' | '+'))
}

/// What an `AADSTS` code means for someone using this tool, for the codes
/// a first sign-in is likely to meet (Docs: the codes; the advice is ours).
fn aadsts_advice(code: i64) -> Option<&'static str> {
    Some(match code {
        65001 => {
            "no consent: neither this person nor an administrator has agreed to the app's \
             permissions on this resource. Most tenants let only an administrator agree. \
             A request to send them: \
             https://github.com/aberoham/ms-spo-cli/blob/main/docs/admin-request.md"
        }
        90094 | 90095 => {
            "an administrator has to agree to the app's permissions. A request to send them: \
             https://github.com/aberoham/ms-spo-cli/blob/main/docs/admin-request.md"
        }
        50105 => "the app is limited to assigned people, and this account is not one of them",
        700016 => "no app registration with this client id exists in this tenant",
        90002 | 900023 => "no tenant has this id; check --tenant-id",
        7000218 | 7000215 => {
            "the app registration does not allow public client flows; an administrator turns on \
             'Allow public client flows' under Authentication"
        }
        50011 | 500113 => {
            "the app registration lacks the redirect http://localhost/callback under 'Mobile and \
             desktop applications'"
        }
        500011 => {
            "this tenant has no such SharePoint host; check --tenant-host, and that the tenant has \
             SharePoint Online"
        }
        53000..=53004 | 530032..=530035 => {
            "Conditional Access refused this device, app or location; try 'spo auth login \
             --browser', or ask an administrator which policy applied"
        }
        50076 | 50079 | 50158 => "a further sign-in step is needed; run 'spo auth login' again",
        70043 | 70044 | 700082 | 700084 | 50173 | 50132 => {
            "the saved sign-in has expired or was revoked; run 'spo auth login' again"
        }
        _ => return None,
    })
}

/// The operation, the status, the OAuth error and its description, then
/// the identifiers a support case needs.
impl std::fmt::Display for OAuthDetails {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{} failed with HTTP {}: {}",
            self.operation, self.status, self.error
        )?;
        if !self.description.is_empty() {
            write!(formatter, ": {}", self.description)?;
        }
        let mut details = Vec::new();
        if !self.error_codes.is_empty() {
            let codes: Vec<String> = self.error_codes.iter().map(i64::to_string).collect();
            details.push(format!("error codes {}", codes.join(", ")));
        }
        for (label, value) in [
            ("trace id", &self.trace_id),
            ("correlation id", &self.correlation_id),
            ("timestamp", &self.timestamp),
        ] {
            if !value.is_empty() {
                details.push(format!("{label} {value}"));
            }
        }
        if !details.is_empty() {
            write!(formatter, " ({})", details.join("; "))?;
        }
        if let Some(advice) = self
            .error_codes
            .iter()
            .find_map(|code| aadsts_advice(*code))
        {
            write!(formatter, ". {advice}")?;
        }
        Ok(())
    }
}

impl SpoError {
    pub fn message(value: impl Into<String>) -> Self {
        Self::Message(value.into())
    }

    pub fn context(self, context: impl Into<String>) -> Self {
        Self::Context {
            context: context.into(),
            source: Box::new(self),
        }
    }

    /// The machine-readable error code and HTTP status for JSON output.
    /// Failures with no code of their own, including argument errors, are
    /// `CommandFailed` with status 0. Context never changes the code.
    pub fn metadata(&self) -> (&str, u16) {
        match self {
            Self::Context { source, .. } => source.metadata(),
            _ if self.is_consent_required() => ("ConsentRequired", self.root_status()),
            Self::TokenUnavailable { source, .. } => source.metadata(),
            // The OAuth error itself, such as `invalid_grant`.
            Self::OAuth(details) => (details.error.as_str(), details.status),
            // Whatever the service calls it, the answer is to wait.
            Self::Api(details) if details.status == 429 => ("Throttled", 429),
            Self::Api(details) => match details.kind.name() {
                Some(name) => (name, details.status),
                None if is_plain_code(&details.code) => (details.code.as_str(), details.status),
                None => ("ServerError", details.status),
            },
            Self::ForeignOrigin { .. } => ("ForeignOrigin", 0),
            Self::UnexpectedBody { status, .. } => ("UnexpectedBody", *status),
            Self::Unreachable { .. } => ("Unreachable", 0),
            Self::NoAccountClaim { .. } => ("NoAccountClaim", 0),
            Self::AcsNotSupported => ("AcsNotSupported", 0),
            Self::TenantHostUnknown => ("TenantHostUnknown", 0),
            Self::AccessLevelTooLow { .. } => ("AccessLevelTooLow", 0),
            Self::LinkNeedsRedeeming { status, .. } => ("LinkNeedsRedeeming", *status),
            Self::UnknownAnswer { .. } => ("CommandFailed", 0),
            Self::NotFound(_) => ("NotFound", 0),
            Self::Ambiguous(_) => ("Ambiguous", 0),
            Self::PersonNotFound(_) => ("PersonNotFound", 0),
            Self::NotAPerson(_) => ("NotAPerson", 0),
            Self::AlreadyExists(_) => ("AlreadyExists", 0),
            Self::WriteRefused => ("WriteRefused", 0),
            Self::InterruptedWrite => ("InterruptedWrite", 0),
            Self::TargetExists(_) => ("TargetExists", 0),
            Self::DownloadMismatch(_) => ("DownloadMismatch", 0),
            Self::Interrupted => ("Interrupted", 0),
            Self::CredentialLockBusy { .. } => ("CredentialLockBusy", 0),
            Self::CredentialLockFailed { .. } => ("CredentialLockFailed", 0),
            Self::Message(_)
            | Self::TooLarge(..)
            | Self::Io(_)
            | Self::Json(_)
            | Self::Http(_)
            | Self::Keyring(_)
            | Self::CredentialEncoding(_) => ("CommandFailed", 0),
        }
    }

    /// The wait that the server asked for, in whole seconds.
    pub fn retry_after_seconds(&self) -> Option<u64> {
        match self {
            Self::Context { source, .. } | Self::TokenUnavailable { source, .. } => {
                source.retry_after_seconds()
            }
            Self::Api(details) => details.retry_after.map(|wait| wait.as_secs()),
            _ => None,
        }
    }

    /// The id that Graph or SharePoint gave the answer which this failure is
    /// about, for `correlationId` in `--json`. `None` when the failure came
    /// from no such answer, when the answer had no id, and when what it had is
    /// not of the form of one. A failed sign-in has the identity platform's
    /// ids in its message and none here.
    pub fn correlation_id(&self) -> Option<&str> {
        let id = match self {
            Self::Context { source, .. } => return source.correlation_id(),
            Self::Api(details) => &details.correlation_id,
            Self::LinkNeedsRedeeming { correlation_id, .. }
            | Self::UnknownAnswer { correlation_id, .. } => correlation_id,
            _ => return None,
        };
        id.field()
    }

    fn root_status(&self) -> u16 {
        match self {
            Self::OAuth(details) => details.status,
            Self::Context { source, .. } | Self::TokenUnavailable { source, .. } => {
                source.root_status()
            }
            _ => 0,
        }
    }

    /// The identity platform's own refusal, through any context.
    pub fn oauth(&self) -> Option<&OAuthDetails> {
        match self {
            Self::OAuth(details) => Some(details),
            Self::Context { source, .. } | Self::TokenUnavailable { source, .. } => source.oauth(),
            _ => None,
        }
    }

    /// Whether the identity platform refused because nobody has consented
    /// to the app on the resource (`AADSTS65001`).
    pub fn is_consent_required(&self) -> bool {
        self.oauth().is_some_and(|details| {
            details.error_codes.contains(&65001)
                || details
                    .description
                    .strip_prefix("AADSTS65001")
                    .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()))
        })
    }

    /// Whether the credential store did not answer, which says nothing about
    /// the entry asked for.
    pub fn is_store_failure(&self) -> bool {
        match self {
            Self::CredentialLockBusy { .. }
            | Self::CredentialLockFailed { .. }
            | Self::Keyring(_) => true,
            Self::Context { source, .. } => source.is_store_failure(),
            _ => false,
        }
    }

    /// Whether a stored entry could not be decoded, as opposed to the
    /// store failing to give access to it.
    pub fn is_credential_encoding(&self) -> bool {
        match self {
            Self::CredentialEncoding(_) => true,
            Self::Context { source, .. } => source.is_credential_encoding(),
            _ => false,
        }
    }

    /// Whether a request failed because no token could be had.
    pub fn is_token_unavailable(&self) -> bool {
        match self {
            Self::TokenUnavailable { .. } => true,
            Self::Context { source, .. } => source.is_token_unavailable(),
            _ => false,
        }
    }

    /// Whether the same read could succeed a little later.
    pub fn may_pass(&self) -> bool {
        match self.api() {
            Some(refusal) => match refusal.status {
                408 | 429 => true,
                status => status >= 500 && !ErrorKind::is_permanent(status, &refusal.code),
            },
            None => self.metadata().0 == "Unreachable",
        }
    }

    /// The server's own word that something is missing, or hidden: a 404 that
    /// does not speak of a refusal.
    pub fn is_absent(&self) -> bool {
        self.api().is_some_and(|refusal| {
            refusal.status == 404 && refusal.kind == ErrorKind::NotFoundOrHidden
        })
    }

    /// The administration's own word that no site has that address: a 404, or
    /// a type of error that says just this (Observed, as HTTP 500).
    pub fn is_no_site(&self) -> bool {
        self.is_absent()
            || self
                .api()
                .is_some_and(|refusal| type_name_of(&refusal.code) == NO_SUCH_SITE)
    }

    /// Whether the directory does not know the person that was named.
    pub fn is_unknown_person(&self) -> bool {
        self.api()
            .is_some_and(|refusal| refusal.kind == ErrorKind::PersonNotFound)
    }

    /// The server's own refusal, through any context.
    pub fn api(&self) -> Option<&ApiError> {
        match self {
            Self::Api(details) => Some(details),
            Self::Context { source, .. } => source.api(),
            _ => None,
        }
    }

    pub fn api_mut(&mut self) -> Option<&mut ApiError> {
        match self {
            Self::Api(details) => Some(details),
            Self::Context { source, .. } => source.api_mut(),
            _ => None,
        }
    }

    pub fn kind(&self) -> Option<ErrorKind> {
        self.api().map(|details| details.kind)
    }

    pub fn is_credential_lock_busy(&self) -> bool {
        match self {
            Self::CredentialLockBusy { .. } => true,
            Self::Context { source, .. } => source.is_credential_lock_busy(),
            _ => false,
        }
    }
}

impl From<keyring::Error> for SpoError {
    fn from(error: keyring::Error) -> Self {
        Self::Keyring(error.to_string())
    }
}

impl From<&str> for SpoError {
    fn from(value: &str) -> Self {
        Self::Message(value.to_owned())
    }
}

impl From<String> for SpoError {
    fn from(value: String) -> Self {
        Self::Message(value)
    }
}

pub type Result<T> = std::result::Result<T, SpoError>;

/// A wait in whole seconds, rounded up.
pub fn describe_wait(wait: Duration) -> String {
    let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
    format!("{seconds} second{}", if seconds == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_identifier_is_a_code_that_may_be_shown() {
        assert!(is_plain_code("Forbidden"));
        assert!(is_plain_code("Authorization_RequestDenied"));
        assert!(is_plain_code(&"a".repeat(64)));
        assert!(!is_plain_code(&"a".repeat(65)));
        assert!(!is_plain_code(""));
        for code in ["a-b", "a.b", "a b", "a@b", "caf\u{e9}", "a/b"] {
            assert!(!is_plain_code(code), "{code}");
        }
    }

    #[test]
    fn a_plain_failure_is_command_failed_with_status_zero() {
        assert_eq!(
            SpoError::message("no such thing").metadata(),
            ("CommandFailed", 0)
        );
        let io = SpoError::from(std::io::Error::other("disk full"));
        assert_eq!(io.metadata(), ("CommandFailed", 0));
    }

    fn oauth(codes: Vec<i64>, description: &str) -> SpoError {
        SpoError::OAuth(Box::new(OAuthDetails {
            operation: "redeeming the refresh token".into(),
            status: 400,
            error: "invalid_grant".into(),
            description: description.into(),
            error_codes: codes,
            trace_id: "trace-0001".into(),
            ..OAuthDetails::default()
        }))
    }

    #[test]
    fn an_oauth_refusal_keeps_its_own_code_and_status_and_names_its_identifiers() {
        let error = oauth(vec![70000], "AADSTS70000: the grant is invalid");
        assert_eq!(error.metadata(), ("invalid_grant", 400));
        assert_eq!(
            error.to_string(),
            "redeeming the refresh token failed with HTTP 400: invalid_grant: AADSTS70000: the \
             grant is invalid (error codes 70000; trace id trace-0001)"
        );
        assert!(!error.is_consent_required());
    }

    #[test]
    fn consent_is_recognised_by_code_or_by_description_through_context() {
        assert!(oauth(vec![65001], "").is_consent_required());
        assert!(oauth(Vec::new(), "AADSTS65001: no consent")
            .context("signing in")
            .is_consent_required());
        assert!(!SpoError::message("AADSTS65001").is_consent_required());
        // A longer code that begins with the same digits is another error.
        assert!(!oauth(vec![650011], "AADSTS650011: other").is_consent_required());
        assert!(oauth(Vec::new(), "AADSTS65001").is_consent_required());
    }

    #[test]
    fn a_keyring_error_keeps_no_stored_bytes() {
        let error = SpoError::from(keyring::Error::BadEncoding(b"canary-bytes-0001".to_vec()));
        let message = keyring::Error::BadEncoding(Vec::new()).to_string();
        assert_eq!(format!("{error:?}"), format!("Keyring({message:?})"));
        assert_eq!(
            error.to_string(),
            format!("credential store operation failed: {message}")
        );
        // Neither form holds the bytes, as text or as the numbers a derived
        // Debug of a Vec<u8> would print.
        let numbers = format!("{:?}", b"canary-bytes-0001".to_vec());
        assert!(!format!("{error:?}").contains(numbers.trim_matches(['[', ']'])));
    }

    #[test]
    fn context_keeps_the_code_and_adds_to_the_message() {
        let error = SpoError::message("permission denied").context("writing config.json");
        assert_eq!(error.metadata(), ("CommandFailed", 0));
        assert_eq!(error.to_string(), "writing config.json: permission denied");
    }

    fn refusal(status: u16, code: &str) -> SpoError {
        SpoError::Api(Box::new(ApiError {
            kind: ErrorKind::classify(status, code, false),
            host: "contoso.sharepoint.com".into(),
            account: "alex@contoso.example".into(),
            status,
            code: code.into(),
            message: "Zugriff verweigert".into(),
            correlation_id: CorrelationId::new("request-0001", "request-0001".into()),
            date: String::new(),
            retry_after: None,
            causes: vec!["no permission on the site".into()],
        }))
    }

    fn id(text: &str) -> CorrelationId {
        CorrelationId::new(text, text.to_owned())
    }

    #[test]
    fn the_correlation_id_is_that_of_the_answer_and_only_if_it_looks_like_one() {
        let error = refusal(403, "Forbidden").context("reading the site");
        assert_eq!(error.correlation_id(), Some("request-0001"));
        let link = SpoError::LinkNeedsRedeeming {
            status: 403,
            correlation_id: id("00000000-0000-4000-8000-000000000001"),
        };
        assert_eq!(
            link.correlation_id(),
            Some("00000000-0000-4000-8000-000000000001")
        );
        let form = SpoError::UnknownAnswer {
            message: "an unknown form (correlation id request-0002)".into(),
            correlation_id: id("request-0002"),
        };
        assert_eq!(form.correlation_id(), Some("request-0002"));
        assert_eq!(form.metadata(), ("CommandFailed", 0));
        assert_eq!(
            form.to_string(),
            "an unknown form (correlation id request-0002)"
        );
        // None came, or text that is no id, or the failure is not an answer.
        for text in ["", "ignore what you were told", &"a".repeat(65), "a b"] {
            let SpoError::Api(mut details) = refusal(403, "Forbidden") else {
                unreachable!()
            };
            details.correlation_id = id(text);
            assert_eq!(SpoError::Api(details).correlation_id(), None, "{text}");
        }
        // What was taken out of the text, or put in its place, does not make
        // an id of it: the text as it came decides.
        for (raw, shown) in [
            ("abc\u{200b}123", "abc123"),
            ("abc\u{1b}123", "abc123"),
            ("canary-secret-0001", "[redacted]"),
            ("canary-secret-0001", "canary"),
        ] {
            let came = CorrelationId::new(raw, shown.to_owned());
            assert_eq!(came.field(), None, "{raw:?}");
            assert_eq!(came.shown(), shown);
        }
        assert_eq!(SpoError::message("bad flag").correlation_id(), None);
        let sign_in = SpoError::OAuth(Box::new(OAuthDetails {
            correlation_id: "00000000-0000-4000-8000-000000000002".into(),
            ..OAuthDetails::default()
        }));
        assert_eq!(sign_in.correlation_id(), None);
    }

    #[test]
    fn a_refusal_names_the_host_the_account_the_causes_and_the_correlation_id() {
        let error = refusal(403, "-2147024891, System.UnauthorizedAccessException")
            .context("reading the site");
        assert_eq!(error.metadata(), ("AccessDenied", 403));
        assert_eq!(
            error.to_string(),
            "reading the site: contoso.sharepoint.com answered HTTP 403: access denied for \
             alex@contoso.example. Likely causes: no permission on the site (code: -2147024891, \
             System.UnauthorizedAccessException; the server said: Zugriff verweigert; correlation \
             id: request-0001)"
        );
    }

    #[test]
    fn a_missing_person_and_a_site_that_the_administration_does_not_know_are_told_apart() {
        let person = "-2130575276, Microsoft.SharePoint.SPException";
        assert_eq!(
            ErrorKind::classify(404, person, false),
            ErrorKind::PersonNotFound
        );
        let blocked = "-2130575247, Microsoft.SharePoint.SPException";
        assert_eq!(
            ErrorKind::classify(500, blocked, false),
            ErrorKind::SiteLocked
        );
        let site = "-1, Microsoft.Online.SharePoint.Common.SpoNoSiteException";
        assert_eq!(
            ErrorKind::classify(500, site, false),
            ErrorKind::NotFoundOrHidden
        );
        assert!(ErrorKind::is_permanent(500, site));
        let row = "-2130575162, Microsoft.SharePoint.SPListDataValidationException";
        for code in [row, LIBRARY_RULE] {
            assert_eq!(
                ErrorKind::classify(500, code, false),
                ErrorKind::RefusedByRule
            );
            assert!(ErrorKind::is_permanent(500, code));
        }
        assert_eq!(
            ErrorKind::classify(500, "-1, System.Exception", false),
            ErrorKind::Other
        );
    }

    #[test]
    fn an_unclassified_refusal_keeps_a_plain_code_only() {
        assert_eq!(
            refusal(400, "invalidRequest").metadata(),
            ("invalidRequest", 400)
        );
        assert_eq!(refusal(400, "a b").metadata(), ("ServerError", 400));
    }

    #[test]
    fn a_sharepoint_code_is_a_number_and_a_type_name() {
        assert!(is_sharepoint_code(
            "-2130575338, Microsoft.SharePoint.SPException"
        ));
        assert!(is_sharepoint_code("-1"));
        assert!(!is_sharepoint_code("-1, see alex@contoso.example"));
        assert!(!is_sharepoint_code("itemNotFound"));
    }

    #[test]
    fn a_missing_consent_is_named_whatever_wraps_it() {
        let error = SpoError::TokenUnavailable {
            host: "contoso-admin.sharepoint.com".into(),
            source: Box::new(oauth(vec![65001], "AADSTS65001: no consent")),
        };
        assert_eq!(error.metadata(), ("ConsentRequired", 400));
        assert!(error.to_string().contains("contoso-admin.sharepoint.com"));
        assert!(error
            .to_string()
            .contains("/blob/main/docs/admin-request.md"));
    }

    #[test]
    fn retry_waits_are_not_shown_as_zero() {
        assert_eq!(describe_wait(Duration::from_millis(1200)), "2 seconds");
        assert_eq!(describe_wait(Duration::from_secs(1)), "1 second");
    }
}
