//! Every request the tool can send (`docs/SPEC.md` sections 4.3 and 4.4).
//!
//! All of them are `GET`s: phase 1 has no write, and no read that needs a
//! `POST`. Each route declares its resource, and the host and token follow
//! from that. `tests/routes.rs` asserts the exact set.

use url::Url;

use crate::error::{Result, SpoError};
use crate::hosts::{self, Resource, TenantHosts};
use crate::odata::ODataLiteral;
use crate::path::{encode, share_id, Place, ServerRelativePath};

/// A place's kind, for the REST route that reads its permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Securable {
    Web,
    File,
    Folder,
    /// A library or a list, by the path of its root folder.
    List,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadRoute {
    // Microsoft Graph.
    /// The tenant's root site: proves a sign-in, and names the tenant.
    RootSite,
    /// Sites found by search. Graph cannot list them all for a person.
    SiteSearch,
    SiteByPath(Place),
    SiteDrives {
        site: String,
    },
    /// An item by its address, without reading its site first. Graph is
    /// never asked to redeem a sharing link.
    ItemByAddress {
        address: String,
    },
    ItemByPath {
        drive: String,
        parts: Vec<String>,
    },
    Children {
        drive: String,
        item: String,
    },
    Versions {
        drive: String,
        item: String,
    },
    /// Answers 302 with a pre-authenticated address.
    Content {
        drive: String,
        item: String,
    },
    TenantSettings,

    // SharePoint REST, on the host of the place.
    /// The address of the web that contains a page, file or folder.
    WebOf(Place),
    Web(Place),
    SiteCollection(Place),
    CurrentUser(Place),
    /// Where a document id leads.
    DocumentPath {
        web: Place,
        id: uuid::Uuid,
    },
    /// The caller's own permissions on something in a web.
    MyPermissions {
        web: Place,
        on: Securable,
        path: ServerRelativePath,
    },
}

/// One query option. Names and values are written once, here and in
/// `surface`, and the tests compare the whole request text.
pub type Query<'a> = &'a [(&'a str, &'a str)];

impl ReadRoute {
    pub fn resource(&self) -> Resource {
        match self {
            Self::RootSite
            | Self::SiteSearch
            | Self::SiteByPath(_)
            | Self::SiteDrives { .. }
            | Self::ItemByAddress { .. }
            | Self::ItemByPath { .. }
            | Self::Children { .. }
            | Self::Versions { .. }
            | Self::Content { .. }
            | Self::TenantSettings => Resource::Graph,
            Self::WebOf(place)
            | Self::Web(place)
            | Self::SiteCollection(place)
            | Self::CurrentUser(place) => place.resource,
            Self::DocumentPath { web, .. } | Self::MyPermissions { web, .. } => web.resource,
        }
    }

    /// The path below the host, percent-encoded, without its first slash.
    fn path(&self, hosts: Option<&TenantHosts>) -> Result<String> {
        let id = |value: &str| -> Result<String> {
            if value.is_empty() || value == "." || value == ".." {
                return Err(SpoError::message(
                    "an id in the server's answer is empty or unusable",
                ));
            }
            Ok(encode(value))
        };
        let item = |drive: &str, item: &str, leaf: &str| -> Result<String> {
            Ok(format!(
                "v1.0/drives/{}/items/{}/{leaf}",
                id(drive)?,
                id(item)?
            ))
        };
        // `/sites/a/_api/web`, or `/_api/web` for the root web.
        let api = |web: &Place, rest: &str| {
            format!("{}/_api/{rest}", web.path.encoded())
                .trim_start_matches('/')
                .to_owned()
        };
        Ok(match self {
            Self::RootSite => "v1.0/sites/root".to_owned(),
            Self::SiteSearch => "v1.0/sites".to_owned(),
            Self::SiteByPath(place) => {
                let host = hosts.ok_or_else(hosts::unknown)?.host(place.resource);
                if place.path.is_root() {
                    format!("v1.0/sites/{host}")
                } else {
                    format!("v1.0/sites/{host}:{}", place.path.encoded())
                }
            }
            Self::SiteDrives { site } => format!("v1.0/sites/{}/drives", id(site)?),
            Self::ItemByAddress { address } => {
                // `u!` and base64url: nothing in it needs encoding.
                format!("v1.0/shares/{}/driveItem", share_id(address))
            }
            Self::ItemByPath { drive, parts } => {
                let parts: Vec<String> = parts.iter().map(|part| encode(part)).collect();
                if parts.is_empty() {
                    format!("v1.0/drives/{}/root", id(drive)?)
                } else {
                    format!("v1.0/drives/{}/root:/{}", id(drive)?, parts.join("/"))
                }
            }
            Self::Children { drive, item: i } => item(drive, i, "children")?,
            Self::Versions { drive, item: i } => item(drive, i, "versions")?,
            Self::Content { drive, item: i } => item(drive, i, "content")?,
            Self::TenantSettings => "v1.0/admin/sharepoint/settings".to_owned(),
            Self::WebOf(_) => "_api/SP.Web.GetWebUrlFromPageUrl(@v)".to_owned(),
            Self::Web(place) => api(place, "web"),
            Self::SiteCollection(place) => api(place, "site"),
            Self::CurrentUser(place) => api(place, "web/currentuser"),
            Self::DocumentPath { web, id } => api(web, &format!("web/GetFileById('{id}')")),
            Self::MyPermissions { web, on, path } => {
                let at = ODataLiteral::new(path.as_str()).encoded();
                let object = match on {
                    Securable::Web => "web".to_owned(),
                    Securable::File => format!(
                        "web/GetFileByServerRelativePath(decodedUrl={at})/ListItemAllFields"
                    ),
                    Securable::Folder => format!(
                        "web/GetFolderByServerRelativePath(decodedUrl={at})/ListItemAllFields"
                    ),
                    Securable::List => format!("web/GetList({at})"),
                };
                api(web, &format!("{object}/EffectiveBasePermissions"))
            }
        })
    }

    /// The whole request address. An option's name keeps its `$`; its value
    /// is encoded, apart from `,` and `*`.
    pub fn url(&self, hosts: Option<&TenantHosts>, query: Query<'_>) -> Result<Url> {
        let mut text = format!(
            "{}{}",
            hosts::base(self.resource(), hosts)?,
            self.path(hosts)?
        );
        let mut options: Vec<String> = query
            .iter()
            .map(|(name, value)| {
                let value = encode(value).replace("%2C", ",").replace("%2A", "*");
                format!("{name}={value}")
            })
            .collect();
        if let Self::WebOf(place) = self {
            let address = place.address(hosts.ok_or_else(hosts::unknown)?);
            // In a query, unlike in a path, the quotes are encoded as well.
            let literal = ODataLiteral::new(address).encoded().replace('\'', "%27");
            options.push(format!("@v={literal}"));
        }
        if !options.is_empty() {
            text.push('?');
            text.push_str(&options.join("&"));
        }
        let url = Url::parse(&text)
            .map_err(|_| SpoError::message("the request address could not be built"))?;
        // The parser must have kept every character: a path it rewrote
        // would name something else.
        if url.as_str() != text {
            return Err(SpoError::message(
                "refusing to send a request whose address changed when it was built",
            ));
        }
        Ok(url)
    }

    /// Whether `next`, a paging link, is a page of the collection at `own`:
    /// the same path, in Graph's plain or key form (`drives('x')`).
    /// Letter case is ignored, as Graph's own links may differ in it, except
    /// in an id that is not a GUID, where it can matter.
    pub fn same_collection(own: &Url, next: &Url) -> bool {
        let parts = |url: &Url| -> Option<Vec<String>> {
            let decoded = crate::path::decode(url.path())?
                .replace("('", "/")
                .replace("')", "");
            Some(
                decoded
                    .split('/')
                    .filter(|part| !part.is_empty())
                    .map(|part| {
                        let opaque = part.contains('!')
                            || (part.len() > 20
                                && !part.contains(',')
                                && uuid::Uuid::parse_str(part).is_err());
                        if opaque {
                            part.to_owned()
                        } else {
                            part.to_ascii_lowercase()
                        }
                    })
                    .collect(),
            )
        };
        matches!((parts(own), parts(next)), (Some(own), Some(next)) if own == next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(own: &str, next: &str) -> bool {
        let base = "https://graph.microsoft.com/v1.0/";
        ReadRoute::same_collection(
            &Url::parse(&format!("{base}{own}")).unwrap(),
            &Url::parse(&format!("{base}{next}")).unwrap(),
        )
    }

    #[test]
    fn a_paging_link_must_stay_in_its_collection() {
        let own = "drives/b%21AbC/items/01ABC/children?$top=200";
        for next in [
            "drives/b!AbC/items/01ABC/children?$skiptoken=x",
            "Drives('b!AbC')/Items('01ABC')/children?$skiptoken=x",
        ] {
            assert!(same(own, next), "{next}");
        }
        for next in [
            "drives/b!abc/items/01ABC/children",
            "drives/b!AbC/items/01ABD/children",
            "drives/b!AbC/items/01ABC/versions",
            "drives/b!AbC/root/children",
            "sites",
        ] {
            assert!(!same(own, next), "{next}");
        }
    }

    #[test]
    fn an_empty_id_is_never_put_into_a_request() {
        for id in ["", ".", ".."] {
            let route = ReadRoute::SiteDrives { site: id.into() };
            assert!(route.url(None, &[]).is_err(), "{id:?}");
        }
    }

    #[test]
    fn a_sharepoint_route_needs_the_tenants_host() {
        let place = Place {
            resource: Resource::Tenant,
            path: ServerRelativePath::root(),
        };
        assert!(ReadRoute::Web(place).url(None, &[]).is_err());
    }
}
