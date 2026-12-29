//! Paths in SharePoint, and what a person may type or paste to name one
//! (`docs/SPEC.md` sections 3.4 and 4.7).
//!
//! `ServerRelativePath` holds only the decoded form. A pasted address is
//! decoded once, on entry; a path typed as text is not decoded, so a file
//! really called `a%20b.txt` can be named. `encode` is the only function
//! that percent-encodes, and it runs when a request is built.

use std::fmt;

use base64::Engine;
use url::Url;
use uuid::Uuid;

use crate::error::{Result, SpoError};
use crate::hosts::{Resource, TenantHosts};

/// Percent-encodes everything except RFC 3986's unreserved characters.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Decodes percent-encoding once. `None` for a malformed escape, or bytes
/// that are not UTF-8.
pub fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let digit = |offset: usize| {
                bytes
                    .get(at + offset)
                    .and_then(|byte| (*byte as char).to_digit(16))
            };
            out.push((digit(1)? * 16 + digit(2)?) as u8);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A path from the root of a SharePoint host, decoded: `/sites/finance`,
/// or `/` for the root itself. It has no empty, `.` or `..` part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerRelativePath(String);

impl ServerRelativePath {
    pub fn root() -> Self {
        Self("/".to_owned())
    }

    /// From decoded text that starts with `/`. A slash at the end is
    /// dropped. Nothing is decoded.
    pub fn from_decoded(text: &str) -> Result<Self> {
        let refuse = |why: &str| {
            Err(SpoError::message(format!(
                "not a path in SharePoint: {why}"
            )))
        };
        let Some(rest) = text.strip_prefix('/') else {
            return refuse(
                "it must start with /, as /sites/finance does, or be a full https address",
            );
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        if rest.is_empty() {
            return Ok(Self::root());
        }
        for part in rest.split('/') {
            if part.trim().is_empty() {
                return refuse("it has an empty part");
            }
            if part == "." || part == ".." {
                return refuse("it has a . or .. part");
            }
            if part.chars().any(|c| c.is_control() || c == '\\') {
                return refuse("it has a control character or a backslash");
            }
        }
        Ok(Self(format!("/{rest}")))
    }

    /// From the path of an address, decoded once.
    pub fn from_encoded(text: &str) -> Result<Self> {
        let decoded = decode(text).ok_or_else(|| {
            SpoError::message(
                "the address has a % that is not followed by two hexadecimal digits, or does \
                 not decode to text. If the name really holds a %, give the path itself, such \
                 as '/sites/finance/Shared Documents/100%.txt', instead of an address",
            )
        })?;
        Self::from_decoded(&decoded)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_root(&self) -> bool {
        self.0 == "/"
    }

    /// The site collection that a path below `/sites`, `/teams` or
    /// `/personal` is in, which is always one level down.
    pub fn site_collection(&self) -> Option<Self> {
        let mut segments = self.segments();
        let (kind, name) = (segments.next()?, segments.next()?);
        let kinds = ["sites", "teams", "personal"];
        let known = kinds.iter().any(|known| kind.eq_ignore_ascii_case(known));
        known.then(|| Self(format!("/{kind}/{name}")))
    }

    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/').filter(|part| !part.is_empty())
    }

    pub fn name(&self) -> Option<&str> {
        self.segments().last()
    }

    /// The path percent-encoded, part by part, with its slashes kept. The
    /// root is empty, so that `/_api` can follow it.
    pub fn encoded(&self) -> String {
        self.segments()
            .map(|part| format!("/{}", encode(part)))
            .collect()
    }

    /// The parts of this path below `base`: empty when they are the same,
    /// `None` when it is not inside. Whole parts are compared, ignoring
    /// case as SharePoint does, so `/sites/archive` is not inside
    /// `/sites/a`.
    pub fn below(&self, base: &Self) -> Option<Vec<&str>> {
        let mut own = self.segments();
        for expected in base.segments() {
            if own.next()?.to_lowercase() != expected.to_lowercase() {
                return None;
            }
        }
        Some(own.collect())
    }

    /// The path of what holds this one; the root holds itself.
    pub fn parent(&self) -> Self {
        self.up(1)
    }

    /// The path with `count` parts taken off its end.
    fn up(&self, count: usize) -> Self {
        let parts: Vec<&str> = self.segments().collect();
        let kept = &parts[..parts.len().saturating_sub(count)];
        if kept.is_empty() {
            Self::root()
        } else {
            Self(format!("/{}", kept.join("/")))
        }
    }

    /// The path with `parts` added: the parts must be ones `from_decoded`
    /// accepts.
    pub fn join(&self, parts: &str) -> Result<Self> {
        let base = if self.is_root() { "" } else { self.as_str() };
        Self::from_decoded(&format!("{base}/{}", parts.trim_start_matches('/')))
    }
}

impl fmt::Display for ServerRelativePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A place on one of the tenant's hosts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub resource: Resource,
    pub path: ServerRelativePath,
}

impl Place {
    /// The address, encoded, as a browser would show it.
    pub fn address(&self, hosts: &TenantHosts) -> String {
        format!(
            "https://{}{}",
            hosts.host(self.resource),
            self.path.encoded()
        )
    }

    /// From an address SharePoint or Graph sent, which must be on the
    /// tenant's main or personal host.
    pub fn from_address(text: &str, hosts: &TenantHosts) -> Option<Self> {
        let url = Url::parse(text).ok()?;
        if !hosts.owns(&url) {
            return None;
        }
        Some(Self {
            resource: hosts.resource_of(url.host_str()?)?,
            path: ServerRelativePath::from_encoded(url.path()).ok()?,
        })
    }
}

/// How Graph names an address in `/shares/{id}`: `u!` and unpadded
/// base64url (Docs).
pub fn share_id(address: &str) -> String {
    format!(
        "u!{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(address)
    )
}

/// What a person typed or pasted, read without any network call. Its host
/// is checked against the tenant's later, by `resource`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typed {
    /// The host of an address; `None` for a path.
    host: Option<String>,
    pub what: Named,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Named {
    /// A site, library, folder, file or list by its path.
    Path(ServerRelativePath),
    /// A sharing link, whose address says nothing about where it leads. It
    /// may itself be the permission, so it is a secret.
    Link(Url),
    /// A document open in the browser (`Doc.aspx?sourcedoc=…`): the web it
    /// belongs to, and its id.
    Document { web: ServerRelativePath, id: Uuid },
}

/// The pages under `_layouts` that are about the site itself. Any other is
/// refused: SharePoint has hundreds, and most are about one thing in it.
const PAGES_OF_A_SITE: [&str; 9] = [
    "adminrecyclebin.aspx",
    "people.aspx",
    "recyclebin.aspx",
    "settings.aspx",
    "sharepoint.aspx",
    "siteanalytics.aspx",
    "start.aspx",
    "user.aspx",
    "viewlsts.aspx",
];

const ONE_ROW: &str = "\
that address shows one row or file by its number, and its path names only the list. For the \
values of a row use 'spo item get SITE LIST NUMBER'. For its permissions give its path, such as \
/sites/finance/Lists/Tasks/91_.000, which 'spo access broken' and the field FileRef show";

fn from_end(parts: &[String], count: usize) -> Option<&str> {
    let at = parts.len().checked_sub(count)?;
    parts.get(at).map(String::as_str)
}

impl Typed {
    /// The address of a place, whose host is known.
    pub fn at(place: &Place, hosts: &TenantHosts) -> Self {
        Self {
            host: Some(hosts.host(place.resource).to_owned()),
            what: Named::Path(place.path.clone()),
        }
    }

    /// Reads an address copied from a browser, or a path. `what` names the
    /// argument in an error; the value itself is never repeated.
    pub fn parse(what: &str, text: &str) -> Result<Self> {
        let text = text.trim();
        if text.is_empty() {
            return Err(SpoError::message(format!(
                "{what} is empty; give an address or a path such as /sites/finance"
            )));
        }
        let lower = text.to_ascii_lowercase();
        let parsed = if lower.starts_with("https://") {
            Self::from_url(text)
        } else if lower.contains("://") {
            Err(SpoError::message("the address must start with https://"))
        } else {
            ServerRelativePath::from_decoded(text).map(|path| Self {
                host: None,
                what: Named::Path(path),
            })
        };
        parsed.map_err(|error| error.context(what.to_owned()))
    }

    fn from_url(text: &str) -> Result<Self> {
        let url =
            Url::parse(text).map_err(|_| SpoError::message("the address could not be read"))?;
        if !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
            return Err(SpoError::message(
                "the address holds a user name, password or port, which no SharePoint address has",
            ));
        }
        let host = url
            .host_str()
            .ok_or_else(|| SpoError::message("the address has no host"))?
            .to_owned();
        Ok(Self {
            what: Self::named(&url)?,
            host: Some(host),
        })
    }

    fn named(url: &Url) -> Result<Named> {
        let mut path = ServerRelativePath::from_encoded(url.path())?;
        // `/:w:/r/sites/…` is a direct address with the path in it. `/:w:/s/…`,
        // `/:f:/g/…` and the like are sharing links.
        let parts: Vec<&str> = path.segments().collect();
        if let [marker, kind, rest @ ..] = parts.as_slice() {
            let is_marker = marker.len() == 3 && marker.starts_with(':') && marker.ends_with(':');
            if is_marker {
                if !kind.eq_ignore_ascii_case("r") {
                    return Ok(Named::Link(url.clone()));
                }
                path = ServerRelativePath::from_decoded(&format!("/{}", rest.join("/")))?;
            }
        }
        let query = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.into_owned())
        };
        let parts: Vec<String> = path.segments().map(str::to_ascii_lowercase).collect();
        let is_page = parts.last().is_some_and(|last| last.ends_with(".aspx"));
        if url.fragment().is_some_and(|text| !text.is_empty()) && !is_page {
            return Err(SpoError::message(
                "the address holds a #, and what follows a # is not part of an address. If the \
                 # belongs to a name, write it as %23, or give the path instead",
            ));
        }
        // Such an address is about something in the list or site that its path
        // names. A command must not take the whole list for one row of it.
        let has_id = query("id").is_some_and(|id| id.trim().parse::<u64>().is_ok());
        let form = matches!(from_end(&parts, 1), Some("dispform.aspx" | "editform.aspx"));
        let page_library = matches!(from_end(&parts, 2), Some("sitepages" | "pages"));
        if form && has_id && !page_library {
            return Err(SpoError::message(ONE_ROW));
        }
        let layouts = parts.iter().position(|part| part == "_layouts");
        if let Some(at) = layouts {
            let web = path.up(parts.len() - at);
            if let Some(id) = query("sourcedoc") {
                let id = Uuid::parse_str(id.trim_matches(['{', '}'])).map_err(|_| {
                    SpoError::message("the sourcedoc in the address is not a document id")
                })?;
                return Ok(Named::Document { web, id });
            }
            if has_id {
                return Err(SpoError::message(ONE_ROW));
            }
            let inside = ["list", "listid", "obj", "uniqueid"]
                .into_iter()
                .any(|name| query(name).is_some())
                || query("membershipgroupid").is_some_and(|id| id != "0");
            let elsewhere = url.fragment().is_some_and(|text| text.starts_with('/'));
            let of_site =
                !is_page || from_end(&parts, 1).is_some_and(|page| PAGES_OF_A_SITE.contains(&page));
            return match Self::shown_folder(&query)? {
                Some(folder) if !inside => Ok(Named::Path(folder)),
                None if of_site && !inside && !elsewhere => Ok(Named::Path(web)),
                _ => Err(SpoError::message(
                    "that address is a page of SharePoint that can be about one thing in the site, \
                     and its path does not say which. Give the address of the thing itself, or its \
                     path",
                )),
            };
        }
        // A view of a library (`…/Forms/AllItems.aspx`) or of a list
        // (`…/Lists/Tasks/AllItems.aspx`) shows the library or list, or the
        // folder its query names.
        let view = match (is_page, from_end(&parts, 2), from_end(&parts, 3)) {
            (true, Some("forms"), Some(_)) => Some(2),
            (true, Some(_), Some("lists")) => Some(1),
            _ => None,
        };
        if let Some(count) = view {
            if has_id {
                return Err(SpoError::message(ONE_ROW));
            }
            if let Some(folder) = Self::shown_folder(&query)? {
                return Ok(Named::Path(folder));
            }
            return Ok(Named::Path(path.up(count)));
        }
        Ok(Named::Path(path))
    }

    /// The folder or file a view's query names. The query decoding is the
    /// one decoding it gets.
    fn shown_folder(query: &impl Fn(&str) -> Option<String>) -> Result<Option<ServerRelativePath>> {
        // An `id` that is not a path names a list item, not a folder.
        ["id", "RootFolder"]
            .into_iter()
            .filter_map(query)
            .find(|value| value.starts_with('/'))
            .map(|value| ServerRelativePath::from_decoded(&value))
            .transpose()
    }

    /// Which of the tenant's hosts this is on. A path has no host of its
    /// own: `/personal/…` is on the OneDrive host and all else on the main
    /// one.
    pub fn resource(&self, hosts: &TenantHosts) -> Result<Resource> {
        let Some(host) = &self.host else {
            let personal = match &self.what {
                Named::Path(path) => path
                    .segments()
                    .next()
                    .is_some_and(|first| first.eq_ignore_ascii_case("personal")),
                _ => false,
            };
            return Ok(if personal {
                Resource::My
            } else {
                Resource::Tenant
            });
        };
        match hosts.resource_of(host) {
            Some(Resource::Admin) => Err(SpoError::message(
                "that address is in the SharePoint admin center, which holds no files or sites \
                 to read; give the address of the site itself",
            )),
            Some(resource) => Ok(resource),
            None => Err(SpoError::message(format!(
                "that address is not on this tenant's SharePoint hosts ({} and {}), so nothing \
                 was sent",
                hosts.host(Resource::Tenant),
                hosts.host(Resource::My)
            ))),
        }
    }

    /// The place that holds this one, and this one's own name, for a command
    /// that makes something new.
    pub fn split(self, what: &str, kind: &str) -> Result<(Self, String)> {
        let refuse = |why: &str| Err(SpoError::message(format!("{what}: {why}")));
        let Named::Path(path) = &self.what else {
            return refuse(&format!(
                "that is a link to something that exists; give the path of the new {kind}"
            ));
        };
        let Some(name) = path.name().map(str::to_owned) else {
            return refuse(&format!(
                "give the path of the new {kind}, not of the root site"
            ));
        };
        let what = Named::Path(path.parent());
        Ok((Self { what, ..self }, name))
    }

    /// The path, for a command that takes only a site.
    pub fn site(self, what: &str) -> Result<Self> {
        match self.what {
            Named::Path(_) => Ok(self),
            _ => Err(SpoError::message(format!(
                "{what} is a link to a document, not the address of a site"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn path(text: &str) -> ServerRelativePath {
        ServerRelativePath::from_decoded(text).unwrap()
    }

    fn typed(text: &str) -> Named {
        Typed::parse("<target>", text).unwrap().what
    }

    #[test]
    fn a_path_that_could_navigate_or_is_empty_is_refused() {
        for text in [
            "",
            "sites/a",
            "/sites//a",
            "/sites/../a",
            "/./a",
            "/a/ /b",
            "/a\\b",
            "/a\nb",
        ] {
            assert!(ServerRelativePath::from_decoded(text).is_err(), "{text:?}");
        }
        assert!(path("/").is_root());
        assert_eq!(path("/").encoded(), "");
    }

    #[test]
    fn typed_text_is_not_decoded_and_an_address_is_decoded_once() {
        let at = |path: &str| format!("https://contoso.sharepoint.com{path}");
        assert_eq!(
            typed("/sites/a/Docs/a%20b.txt"),
            Named::Path(path("/sites/a/Docs/a%20b.txt"))
        );
        assert_eq!(
            typed(&at("/sites/a/Docs/a%2520b.txt?web=1")),
            Named::Path(path("/sites/a/Docs/a%20b.txt"))
        );
        assert!(Typed::parse("x", &at("/sites/a/100%.txt")).is_err());
        assert!(Typed::parse("x", &at("/sites/a/C#.txt")).is_err());
    }

    #[test]
    fn browser_addresses_name_what_they_show() {
        let base = "https://contoso.sharepoint.com";
        for (address, expected) in [
            (
                "/:x:/r/sites/a/Docs/b.xlsx?d=w1&csf=1&web=1&e=x",
                "/sites/a/Docs/b.xlsx",
            ),
            ("/sites/a/Docs/Forms/AllItems.aspx", "/sites/a/Docs"),
            (
                "/sites/a/Docs/Forms/AllItems.aspx?id=%2Fsites%2Fa%2FDocs%2FQ1%20%26%20Q2&viewid=1",
                "/sites/a/Docs/Q1 & Q2",
            ),
            (
                "/sites/a/Docs/Forms/All%20Items.aspx?RootFolder=%2Fsites%2Fa%2FDocs%2FC%23",
                "/sites/a/Docs/C#",
            ),
            (
                "/sites/a/SitePages/EditForm.aspx?ID=91",
                "/sites/a/SitePages/EditForm.aspx",
            ),
            ("/sites/a/_layouts/15/user.aspx", "/sites/a"),
            (
                "/sites/a/Lists/Tasks/AllItems.aspx#x",
                "/sites/a/Lists/Tasks",
            ),
            (
                "/sites/a/SitePages/Home.aspx",
                "/sites/a/SitePages/Home.aspx",
            ),
            ("/sites/a/_layouts/15/viewlsts.aspx?view=14", "/sites/a"),
            ("/_layouts/15/sharepoint.aspx", "/"),
        ] {
            assert_eq!(
                typed(&format!("{base}{address}")),
                Named::Path(path(expected)),
                "{address}"
            );
        }
        assert_eq!(
            typed(
                "https://contoso-my.sharepoint.com/personal/alex/_layouts/15/onedrive.aspx\
                 ?id=%2Fpersonal%2Falex%2FDocuments%2Fa"
            ),
            Named::Path(path("/personal/alex/Documents/a"))
        );
        assert_eq!(
            typed(&format!(
                "{base}/sites/a/_layouts/15/Doc.aspx\
                 ?sourcedoc=%7B00000000-0000-4000-8000-000000000051%7D&file=b.docx"
            )),
            Named::Document {
                web: path("/sites/a"),
                id: Uuid::parse_str("00000000-0000-4000-8000-000000000051").unwrap(),
            }
        );
        for link in ["/:w:/s/a/Eabc?e=x", "/:f:/g/personal/x/Eabc", "/:u:/t/a/E"] {
            assert!(
                matches!(typed(&format!("{base}{link}")), Named::Link(_)),
                "{link}"
            );
        }
    }

    /// Taking the list or the site instead would change the access to all of it.
    #[test]
    fn the_address_of_one_row_is_not_taken_for_its_list_or_site() {
        for address in [
            "/sites/a/Lists/Tasks/DispForm.aspx?ID=91",
            "/sites/a/Lists/Tasks/EditForm.aspx?id=91&RootFolder=%2Fsites%2Fa%2FLists%2FTasks",
            "/sites/a/Lists/Tasks/AllItems.aspx?ID=91",
            "/sites/a/Docs/Forms/AllItems.aspx?id=42&RootFolder=%2Fsites%2Fa%2FDocs%2FD",
            "/sites/a/_layouts/15/listform.aspx?ListId=1&ID=91&RootFolder=%2Fsites%2Fa%2FLists%2FTasks",
            "/sites/a/_layouts/15/listform.aspx?ListId=1&RootFolder=%2Fsites%2Fa%2FLists%2FTasks",
            "/sites/a/_layouts/15/DocIdRedir.aspx?ID=DOC-123-91",
            "/sites/a/_layouts/15/people.aspx?MembershipGroupId=5",
            "/sites/a/Docs/Forms/DispForm.aspx?ID=5&e=x",
            "/sites/a/Calendar/DispForm.aspx?ID=5",
            "/sites/a/_layouts/15/listform.aspx?PageType=4&ListId=%7B1%7D&ID=91",
            "/sites/a/_layouts/15/listedit.aspx?List=%7B1%7D",
            "/sites/a/_layouts/15/user.aspx?obj=%7B1%7D,91,LISTITEM",
            "/sites/a/_layouts/15/download.aspx?UniqueId=1",
            "/sites/a/_layouts/15/user.aspx?UniqueId=1",
            "/sites/a/_layouts/15/start.aspx#/Lists/Tasks",
        ] {
            let address = format!("https://contoso.sharepoint.com{address}");
            assert!(Typed::parse("<target>", &address).is_err(), "{address}");
        }
    }

    /// The path alone would lead to the other host.
    #[test]
    fn a_place_keeps_its_host() {
        let hosts = TenantHosts::parse("contoso.sharepoint.com").unwrap();
        for (resource, at) in [
            (Resource::My, "/sites/a"),
            (Resource::Tenant, "/personal/a"),
        ] {
            let place = Place {
                resource,
                path: path(at),
            };
            assert_eq!(
                Typed::at(&place, &hosts).resource(&hosts).unwrap(),
                resource
            );
        }
    }

    #[test]
    fn a_host_outside_the_tenant_is_refused() {
        let hosts = TenantHosts::parse("contoso.sharepoint.com").unwrap();
        let resource = |text: &str| Typed::parse("x", text).unwrap().resource(&hosts);
        assert_eq!(resource("/sites/a").unwrap(), Resource::Tenant);
        assert_eq!(resource("/Personal/a").unwrap(), Resource::My);
        assert_eq!(
            resource("https://CONTOSO-my.sharepoint.com/personal/a").unwrap(),
            Resource::My
        );
        for text in [
            "https://contoso-admin.sharepoint.com/",
            "https://files.contoso.example/sites/a",
            "https://contoso.sharepoint.com.evil.example/sites/a",
        ] {
            assert!(resource(text).is_err(), "{text}");
        }
        for text in [
            "http://contoso.sharepoint.com/sites/a",
            "https://contoso.sharepoint.com:444/sites/a",
            "ftp://x/y",
        ] {
            assert!(Typed::parse("x", text).is_err(), "{text}");
        }
    }

    proptest! {
        #[test]
        fn encoding_round_trips(text in any::<String>()) {
            prop_assert_eq!(decode(&encode(&text)), Some(text));
        }

        #[test]
        fn a_path_survives_becoming_an_address(
            parts in proptest::collection::vec("[^/\\\\\\p{Cc}]{1,12}", 1..5)
        ) {
            let text = format!("/{}", parts.join("/"));
            let Ok(path) = ServerRelativePath::from_decoded(&text) else { return Ok(()) };
            let hosts = TenantHosts::parse("contoso.sharepoint.com").unwrap();
            let place = Place { resource: Resource::Tenant, path };
            prop_assert_eq!(
                Place::from_address(&place.address(&hosts), &hosts),
                Some(place)
            );
        }
    }
}
