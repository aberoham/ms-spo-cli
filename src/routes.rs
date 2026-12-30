//! Every request the tool can send (`docs/SPEC.md` sections 4.3 and 4.4).
//!
//! A `ReadRoute` is a `GET`. A `WriteRoute` changes the tenant, and only an
//! approved plan (`safety.rs`) can send one, so a command that reads cannot.
//! Each route declares its resource, and the host and token follow from
//! that. `tests/routes.rs` asserts the exact set of both.

use serde_json::{json, Value};
use url::Url;
use uuid::Uuid;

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

impl Securable {
    /// It, below `_api`.
    fn object(self, path: &ServerRelativePath) -> String {
        let at = ODataLiteral::new(path.as_str()).encoded();
        match self {
            Self::Web => "web".to_owned(),
            Self::File => {
                format!("web/GetFileByServerRelativePath(decodedUrl={at})/ListItemAllFields")
            }
            Self::Folder => {
                format!("web/GetFolderByServerRelativePath(decodedUrl={at})/ListItemAllFields")
            }
            Self::List => format!("web/GetList({at})"),
        }
    }
}

/// What to read about the permissions of a `Securable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// Whether it has permissions of its own.
    Inheritance,
    /// Who was given which rights, its own or inherited.
    Assignments,
    /// The nearest thing above it, or itself, that has its own permissions.
    DefinedAt,
    /// What the principal with this id was given, asked for alone (Docs, for
    /// a web: `roleassignments/getbyprincipalid`). It shows whether a role
    /// that was taken away is gone, which a list without a total cannot.
    AssignmentOf(u32),
}

/// What to change about the permissions of a `Securable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecurityChange {
    Grant {
        principal: u32,
        role: i64,
    },
    Revoke {
        principal: u32,
        role: i64,
    },
    /// Permissions of its own, which start as a copy. What is below and has
    /// its own keeps them.
    Break,
    /// Those of what holds it.
    Restore,
}

impl SecurityChange {
    fn segment(self) -> String {
        match self {
            Self::Grant { principal, role } => {
                format!(
                    "roleassignments/addroleassignment(principalid={principal},roledefid={role})"
                )
            }
            Self::Revoke { principal, role } => format!(
                "roleassignments/removeroleassignment(principalid={principal},roledefid={role})"
            ),
            Self::Break => {
                "breakroleinheritance(copyroleassignments=true,clearsubscopes=false)".to_owned()
            }
            Self::Restore => "resetroleinheritance()".to_owned(),
        }
    }
}

/// A list by its title or its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListRef {
    Title(String),
    Id(Uuid),
}

impl ListRef {
    /// A GUID, in braces or not, is an id; anything else is a title.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if text.is_empty() {
            return Err(SpoError::message(
                "LIST is empty; give the title or id of a list",
            ));
        }
        let bare = text.trim_matches(['{', '}']);
        Ok(match Uuid::parse_str(bare) {
            Ok(id) if bare.len() == 36 => Self::Id(id),
            _ => Self::Title(text.to_owned()),
        })
    }

    fn segment(&self) -> String {
        match self {
            Self::Title(title) => {
                format!("lists/getbytitle({})", ODataLiteral::new(title).encoded())
            }
            Self::Id(id) => format!("lists(guid'{id}')"),
        }
    }
}

/// A SharePoint group by its name or its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupRef {
    Name(String),
    Id(u32),
}

impl GroupRef {
    /// A whole number is an id; anything else is a name, `007` included.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if text.is_empty() {
            return Err(SpoError::message(
                "GROUP is empty; give the name or id of a group",
            ));
        }
        let digits = !text.starts_with('0') && text.bytes().all(|byte| byte.is_ascii_digit());
        Ok(match text.parse() {
            Ok(id) if digits => Self::Id(id),
            _ => Self::Name(text.to_owned()),
        })
    }

    fn segment(&self) -> String {
        match self {
            Self::Name(name) => {
                format!(
                    "sitegroups/getbyname({})",
                    ODataLiteral::new(name).encoded()
                )
            }
            Self::Id(id) => format!("sitegroups({id})"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadRoute {
    // Microsoft Graph.
    /// The tenant's root site: proves a sign-in, and names the tenant.
    RootSite,
    /// Sites found by search. Graph cannot list them all for a person.
    SiteSearch,
    /// Every site, for an app alone (Docs).
    AllSites,
    SiteByPath(Place),
    SiteDrives {
        site: String,
    },
    /// An item by its address, without reading its site first. Graph is
    /// never asked to redeem a sharing link.
    ItemByAddress {
        address: String,
    },
    /// What is given on a library, its links among it, by its address. It has
    /// no row, and by the list Graph refuses it (Observed).
    PermissionsByAddress {
        address: String,
    },
    /// What is given on a file or folder, its links among it, by its row in
    /// the library: one request, and nothing of the item or its site first.
    /// By the address of the item, Graph leaves out its main link (Observed).
    PermissionsOfRow {
        web: Place,
        list: Uuid,
        row: u64,
    },
    ItemByPath {
        drive: String,
        parts: Vec<String>,
    },
    Item {
        drive: String,
        item: String,
    },
    /// What a folder holds under this name.
    ChildByName {
        drive: String,
        folder: String,
        name: String,
    },
    Children {
        drive: String,
        item: String,
    },
    Versions {
        drive: String,
        item: String,
    },
    /// The apps that have a role on a site.
    AppGrants {
        site: String,
    },
    /// One of those roles, by the id of the permission (Docs). It shows
    /// whether a role that was taken away is gone.
    AppGrant {
        site: String,
        id: String,
    },
    /// Who was given access to an item, sharing links included.
    ItemPermissions {
        drive: String,
        item: String,
    },
    /// One of them.
    ItemPermission {
        drive: String,
        item: String,
        id: String,
    },
    /// Answers 302 with a pre-authenticated address.
    Content {
        drive: String,
        item: String,
    },
    TenantSettings,
    /// A group of the directory, by its id. The id comes from a SharePoint
    /// login name, so it is a GUID before it is part of an address.
    DirectoryGroup {
        id: Uuid,
    },
    /// Who is in it directly: people, and other groups.
    DirectoryMembers {
        group: Uuid,
    },
    /// Its owners. SharePoint can give access to them alone.
    DirectoryOwners {
        group: Uuid,
    },

    // The administration, on the `-admin` host.
    /// The settings of the tenant.
    AllSettings,
    /// What the whole tenant uses of its storage. It is answered only with
    /// an `api-version` (Observed).
    StorageQuotas,

    // SharePoint REST, on the host of the place.
    /// The address of the web that contains a page, file or folder.
    WebOf(Place),
    /// The same question, asked at the site collection of the place. An
    /// account that may not open the tenant's first site gets an answer
    /// only there (Observed for an app with `Sites.Selected`).
    WebOfInSite(Place),
    Web(Place),
    SiteCollection(Place),
    CurrentUser(Place),
    /// Where a document id leads.
    DocumentPath {
        web: Place,
        id: Uuid,
    },
    /// Where the folder with this id is (Community: two clients ask so).
    FolderPath {
        web: Place,
        id: Uuid,
    },
    /// The caller's own permissions on something in a web.
    MyPermissions {
        web: Place,
        on: Securable,
        path: ServerRelativePath,
    },
    SecurityOf {
        web: Place,
        on: Securable,
        path: ServerRelativePath,
        what: Security,
    },
    /// The lists and libraries of a web. SharePoint sends them all at once.
    Lists(Place),
    List {
        web: Place,
        list: ListRef,
    },
    Columns {
        web: Place,
        list: ListRef,
    },
    Rows {
        web: Place,
        list: ListRef,
    },
    Row {
        web: Place,
        list: ListRef,
        id: u32,
    },
    /// The rows of the hidden list in which a site collection keeps its
    /// users and groups, the group of each sharing link among them. The
    /// list is named by the web and not by its title, which is in the
    /// language of the site (Docs: `SiteUserInfoList` of a web is "the
    /// UserInfo list of the site collection that contains the Web site").
    SiteUserInfoRows(Place),
    /// The recycle bin of a whole site collection, with both stages.
    SiteRecycleBin(Place),
    /// The recycle bin of one web.
    WebRecycleBin(Place),
    /// One entry of either.
    RecycleBinEntry {
        web: Place,
        whole: bool,
        id: Uuid,
    },
    /// Everybody whom a site collection knows, groups included.
    SiteUsers(Place),
    /// One of them, by the number that the site gave them (Observed: it
    /// says whether they are an administrator of the site).
    SiteUser {
        web: Place,
        id: u32,
    },
    /// The roles that can be given in a web.
    Roles(Place),
    /// The SharePoint groups of a site collection.
    Groups(Place),
    Group {
        web: Place,
        group: GroupRef,
    },
    Members {
        web: Place,
        group: u32,
    },
    /// One member of a group, by the number that the site gave them (Docs).
    /// It shows whether somebody who was removed is gone.
    Member {
        web: Place,
        group: u32,
        member: u32,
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
            | Self::AllSites
            | Self::SiteByPath(_)
            | Self::SiteDrives { .. }
            | Self::ItemByAddress { .. }
            | Self::PermissionsByAddress { .. }
            | Self::PermissionsOfRow { .. }
            | Self::ItemByPath { .. }
            | Self::Item { .. }
            | Self::ChildByName { .. }
            | Self::Children { .. }
            | Self::Versions { .. }
            | Self::AppGrants { .. }
            | Self::AppGrant { .. }
            | Self::ItemPermissions { .. }
            | Self::ItemPermission { .. }
            | Self::Content { .. }
            | Self::TenantSettings
            | Self::DirectoryGroup { .. }
            | Self::DirectoryMembers { .. }
            | Self::DirectoryOwners { .. } => Resource::Graph,
            Self::AllSettings | Self::StorageQuotas => Resource::Admin,
            Self::WebOf(place)
            | Self::WebOfInSite(place)
            | Self::Web(place)
            | Self::SiteCollection(place)
            | Self::CurrentUser(place)
            | Self::Lists(place)
            | Self::SiteUserInfoRows(place)
            | Self::SiteRecycleBin(place)
            | Self::WebRecycleBin(place)
            | Self::SiteUsers(place)
            | Self::Roles(place)
            | Self::Groups(place) => place.resource,
            Self::DocumentPath { web, .. }
            | Self::FolderPath { web, .. }
            | Self::MyPermissions { web, .. }
            | Self::SecurityOf { web, .. }
            | Self::List { web, .. }
            | Self::Columns { web, .. }
            | Self::Rows { web, .. }
            | Self::Row { web, .. }
            | Self::Group { web, .. }
            | Self::Members { web, .. }
            | Self::Member { web, .. }
            | Self::SiteUser { web, .. }
            | Self::RecycleBinEntry { web, .. } => web.resource,
        }
    }

    /// The path below the host, percent-encoded, without its first slash.
    fn path(&self, hosts: Option<&TenantHosts>) -> Result<String> {
        let item = |drive: &str, item: &str, leaf: &str| -> Result<String> {
            Ok(format!(
                "v1.0/drives/{}/items/{}/{leaf}",
                id(drive)?,
                id(item)?
            ))
        };
        Ok(match self {
            Self::RootSite => "v1.0/sites/root".to_owned(),
            Self::SiteSearch => "v1.0/sites".to_owned(),
            Self::AllSites => "v1.0/sites/getAllSites".to_owned(),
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
            Self::PermissionsByAddress { address } => {
                format!("v1.0/shares/{}/driveItem/permissions", share_id(address))
            }
            Self::PermissionsOfRow { web, list, row } => {
                let host = hosts.ok_or_else(hosts::unknown)?.host(web.resource);
                let site = if web.path.is_root() {
                    host.to_string()
                } else {
                    format!("{host}:{}:", web.path.encoded())
                };
                format!("v1.0/sites/{site}/lists/{list}/items/{row}/driveItem/permissions")
            }
            Self::ItemByPath { drive, parts } => {
                let parts: Vec<String> = parts.iter().map(|part| encode(part)).collect();
                if parts.is_empty() {
                    format!("v1.0/drives/{}/root", id(drive)?)
                } else {
                    format!("v1.0/drives/{}/root:/{}", id(drive)?, parts.join("/"))
                }
            }
            Self::Item { drive, item } => {
                format!("v1.0/drives/{}/items/{}", id(drive)?, id(item)?)
            }
            Self::ChildByName {
                drive,
                folder,
                name,
            } => format!(
                "v1.0/drives/{}/items/{}:/{}",
                id(drive)?,
                id(folder)?,
                id(name)?
            ),
            Self::Children { drive, item: i } => item(drive, i, "children")?,
            Self::Versions { drive, item: i } => item(drive, i, "versions")?,
            Self::AppGrants { site } => format!("v1.0/sites/{}/permissions", id(site)?),
            Self::AppGrant {
                site,
                id: permission,
            } => format!("v1.0/sites/{}/permissions/{}", id(site)?, id(permission)?),
            Self::ItemPermissions { drive, item: i } => item(drive, i, "permissions")?,
            Self::ItemPermission {
                drive,
                item: i,
                id: permission,
            } => item(drive, i, &format!("permissions/{}", id(permission)?))?,
            Self::Content { drive, item: i } => item(drive, i, "content")?,
            Self::TenantSettings => "v1.0/admin/sharepoint/settings".to_owned(),
            Self::DirectoryGroup { id } => format!("v1.0/groups/{id}"),
            Self::DirectoryMembers { group } => format!("v1.0/groups/{group}/members"),
            Self::DirectoryOwners { group } => format!("v1.0/groups/{group}/owners"),
            Self::AllSettings => "_api/SPO.Tenant".to_owned(),
            Self::StorageQuotas => "_api/StorageQuotas()".to_owned(),
            Self::WebOfInSite(place) => api(
                &Place {
                    resource: place.resource,
                    path: place
                        .path
                        .site_collection()
                        .unwrap_or_else(ServerRelativePath::root),
                },
                "SP.Web.GetWebUrlFromPageUrl(@v)",
            ),
            Self::WebOf(_) => "_api/SP.Web.GetWebUrlFromPageUrl(@v)".to_owned(),
            Self::Web(place) => api(place, "web"),
            Self::SiteCollection(place) => api(place, "site"),
            Self::CurrentUser(place) => api(place, "web/currentuser"),
            Self::Lists(place) => api(place, "web/lists"),
            Self::List { web, list } => api(web, &format!("web/{}", list.segment())),
            Self::Columns { web, list } => api(web, &format!("web/{}/fields", list.segment())),
            Self::Rows { web, list } => api(web, &format!("web/{}/items", list.segment())),
            Self::Row { web, list, id } => api(web, &format!("web/{}/items({id})", list.segment())),
            Self::SiteUserInfoRows(place) => api(place, "web/siteuserinfolist/items"),
            Self::SiteRecycleBin(place) => api(place, "site/RecycleBin"),
            Self::WebRecycleBin(place) => api(place, "web/RecycleBin"),
            Self::RecycleBinEntry { web, whole, id } => api(web, &bin_entry(*whole, *id)),
            Self::SiteUsers(place) => api(place, "web/siteusers"),
            Self::SiteUser { web, id } => api(web, &format!("web/siteusers/getbyid({id})")),
            Self::Roles(place) => api(place, "web/roledefinitions"),
            Self::Groups(place) => api(place, "web/sitegroups"),
            Self::Group { web, group } => api(web, &format!("web/{}", group.segment())),
            Self::Members { web, group } => api(web, &format!("web/sitegroups({group})/users")),
            Self::Member { web, group, member } => api(
                web,
                &format!("web/sitegroups({group})/users/getbyid({member})"),
            ),
            Self::DocumentPath { web, id } => api(web, &format!("web/GetFileById('{id}')")),
            Self::FolderPath { web, id } => api(web, &format!("web/GetFolderById('{id}')")),
            Self::MyPermissions { web, on, path } => api(
                web,
                &format!("{}/EffectiveBasePermissions", on.object(path)),
            ),
            Self::SecurityOf {
                web,
                on,
                path,
                what,
            } => {
                let object = on.object(path);
                match what {
                    Security::Inheritance => api(web, &object),
                    Security::Assignments => api(web, &format!("{object}/RoleAssignments")),
                    Security::DefinedAt => {
                        api(web, &format!("{object}/FirstUniqueAncestorSecurableObject"))
                    }
                    Security::AssignmentOf(principal) => api(
                        web,
                        &format!("{object}/RoleAssignments/getbyprincipalid({principal})"),
                    ),
                }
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
        if let Self::WebOf(place) | Self::WebOfInSite(place) = self {
            let address = place.address(hosts.ok_or_else(hosts::unknown)?);
            // In a query, unlike in a path, the quotes are encoded as well.
            let literal = ODataLiteral::new(address).encoded().replace('\'', "%27");
            options.push(format!("@v={literal}"));
        }
        if !options.is_empty() {
            text.push('?');
            text.push_str(&options.join("&"));
        }
        exact(&text)
    }

    /// Whether an address asks the directory about a group. Microsoft
    /// documents `$select`, `$top` and `$count` on the members and owners of
    /// one only together with the header `ConsistencyLevel: eventual` (Docs),
    /// so the transport sends it with these, on every page: a link to the
    /// next one may name the group in the key form, `groups('id')`, which
    /// `same_collection` follows.
    pub fn asks_the_directory(url: &Url) -> bool {
        let path = url.path().to_ascii_lowercase();
        url.host_str() == Some(hosts::GRAPH_HOST)
            && (path.starts_with("/v1.0/groups/") || path.starts_with("/v1.0/groups("))
    }

    /// Whether `next`, a paging link, is a page of the collection at `own`:
    /// the same path, in Graph's plain or key form (`drives('x')`).
    /// Letter case is ignored, as Graph's own links may differ in it, except
    /// in an id that is not a GUID, where it can matter. SharePoint has no such
    /// ids, and spells the site in a link its own way, however it was typed.
    pub fn same_collection(own: &Url, next: &Url) -> bool {
        let sharepoint = own.path().contains("/_api/");
        let parts = |url: &Url| -> Option<Vec<String>> {
            let mut decoded = crate::path::decode(url.path())?;
            if !sharepoint {
                decoded = decoded.replace("('", "/").replace("')", "");
            }
            Some(
                decoded
                    .split('/')
                    .filter(|part| !part.is_empty())
                    .map(|part| {
                        let opaque = !sharepoint
                            && (part.contains('!')
                                || (part.len() > 20
                                    && !part.contains(',')
                                    && Uuid::parse_str(part).is_err()));
                        if opaque {
                            part.to_owned()
                        } else {
                            part.to_lowercase()
                        }
                    })
                    .collect(),
            )
        };
        // Graph's own links name this one list in another way (Docs).
        let every_site = |parts: &[String]| {
            !sharepoint
                && matches!(parts, [version, sites, list] if version == "v1.0" && sites == "sites"
                    && ["getallsites", "onedrive.getallsites"].contains(&list.as_str()))
        };
        matches!((parts(own), parts(next)), (Some(own), Some(next))
            if own == next || every_site(&own) && every_site(&next))
    }
}

/// An id or a name from an answer or a person, as one part of a path.
fn id(value: &str) -> Result<String> {
    if value.is_empty() || value == "." || value == ".." {
        return Err(SpoError::message(
            "an id in the server's answer is empty or unusable",
        ));
    }
    Ok(encode(value))
}

/// The parsed address. The parser must have kept every character: a path it
/// rewrote would name something else.
fn exact(text: &str) -> Result<Url> {
    let url = Url::parse(text)
        .map_err(|_| SpoError::message("the request address could not be built"))?;
    if url.as_str() != text {
        return Err(SpoError::message(
            "refusing to send a request whose address changed when it was built",
        ));
    }
    Ok(url)
}

/// A `POST` that only reads, so it may be sent again. It makes its own body,
/// so that nothing else can be sent this way, and each variant says why it
/// changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadPost {
    /// Graph's search. It is a `POST` because the query is in the body, and
    /// a permission to read is enough for it (Docs).
    Search {
        /// In Keyword Query Language, as typed.
        query: String,
        from: usize,
        size: usize,
        /// The last changed first, and not the best match. By best match,
        /// results were lost from page to page, and in this order none were
        /// (Observed).
        newest_first: bool,
    },
    /// What the tenant administration keeps about one site. SharePoint makes
    /// it a `POST` because the address is in the body; it returns the
    /// properties and has nothing to set (Community, from two clients).
    SiteProperties {
        /// The whole address of the site.
        address: String,
    },
    /// The administrators of one site. SharePoint's own description of the
    /// service says that it has no side effect (Community).
    SiteAdministrators { site: Uuid },
    /// One page of the sites of the tenant, over the older client protocol:
    /// only that says where the next page starts. Over REST the list ended
    /// after one page without a sign (Observed).
    Sites {
        /// Ask for OneDrive sites too.
        with_onedrive: bool,
        /// Where the page starts: `0`, or what the page before it gave.
        start: String,
    },
    /// The same for the deleted sites that can still be restored.
    DeletedSites { start: String },
    /// One page of the admin center's own list of sites, which knows when a
    /// site was last used.
    SiteUse {
        /// What the page before it gave, without its `?`. With it, the first
        /// page comes again (Observed).
        after: Option<String>,
    },
    /// How many entries that list has.
    SiteUseCount,
    /// How far SharePoint is with a list of old versions. Both are whole
    /// addresses.
    VersionReport { site: String, file: String },
    /// How far the deletion of old versions is, in a site or in the library
    /// with this title.
    TrimState {
        site: String,
        library: Option<String>,
    },
    /// How many old versions the library with this title keeps.
    VersionLimits { site: String, library: String },
    /// Whom SharePoint's own search for people takes a text for, as seen from
    /// one site: the call behind the box in which a person types a name to
    /// share something. It answers with the login name, and with every match
    /// when there are several. It is a `POST` because the question is in the
    /// body. It adds nobody to the site and gives nothing to anybody
    /// (Community: one client calls it with the right to read the site, and
    /// uses `ensureuser`, another call, to add somebody). The body never asks
    /// to take an unknown address as a new guest.
    FindPerson {
        web: Place,
        /// An address, as typed.
        text: String,
    },
}

/// How many matches the search for people may list (Assumption: it is the
/// limit of what `MultipleMatches` holds).
const MOST_PEOPLE: u8 = 30;

impl ReadPost {
    pub fn resource(&self) -> Resource {
        match self {
            Self::Search { .. } => Resource::Graph,
            Self::SiteProperties { .. }
            | Self::SiteAdministrators { .. }
            | Self::Sites { .. }
            | Self::DeletedSites { .. }
            | Self::SiteUse { .. }
            | Self::SiteUseCount
            | Self::TrimState { .. }
            | Self::VersionLimits { .. }
            | Self::VersionReport { .. } => Resource::Admin,
            Self::FindPerson { web, .. } => web.resource,
        }
    }

    pub fn url(&self, hosts: Option<&TenantHosts>) -> Result<Url> {
        // A request whose body cannot be written has no address either, so
        // it is refused before a token is asked for.
        self.client_body()?;
        let of_site;
        let path = match self {
            Self::FindPerson { web, .. } => {
                of_site = api(
                    web,
                    "SP.UI.ApplicationPages.ClientPeoplePickerWebServiceInterface\
                     .clientPeoplePickerResolveUser",
                );
                of_site.as_str()
            }
            Self::Search { .. } => "v1.0/search/query",
            Self::SiteProperties { .. } => "_api/SPO.Tenant/GetSitePropertiesByUrl",
            Self::SiteAdministrators { .. } => "_api/SPO.Tenant/GetSiteAdministrators",
            Self::Sites { .. } | Self::DeletedSites { .. } | Self::VersionReport { .. } => {
                PROCESS_QUERY
            }
            Self::SiteUse { .. } => "_api/SPO.Tenant/RenderAdminListData",
            Self::SiteUseCount => "_api/SPO.Tenant/GetSPListItemCount",
            Self::VersionLimits { .. } => "_api/SPO.Tenant/GetFileVersionPolicyForLibrary",
            Self::TrimState { library: None, .. } => {
                "_api/SPO.Tenant/GetFileVersionBatchDeleteJobProgress"
            }
            Self::TrimState { .. } => {
                "_api/SPO.Tenant/GetFileVersionBatchDeleteJobProgressForLibrary"
            }
        };
        exact(&format!("{}{path}", hosts::base(self.resource(), hosts)?))
    }

    /// JSON, or XML as one string.
    pub fn body(&self) -> Value {
        match self {
            // `drive` is left out: it finds nothing without a word of the
            // library's name, and `list` finds libraries (Docs).
            Self::Search {
                query,
                from,
                size,
                newest_first,
            } => {
                let mut search = json!({
                    "entityTypes": ["driveItem", "listItem", "list", "site"],
                    "query": {"queryString": query},
                    "from": from,
                    "size": size,
                });
                if *newest_first {
                    search["sortProperties"] =
                        json!([{"name": "lastModifiedDateTime", "isDescending": true}]);
                }
                json!({"requests": [search]})
            }
            Self::SiteProperties { address } => json!({"url": address, "includeDetail": true}),
            Self::SiteAdministrators { site } => json!({"siteId": site.to_string()}),
            // Null stands for a text that XML cannot carry, which `url`
            // has refused before.
            Self::Sites { .. } | Self::DeletedSites { .. } | Self::VersionReport { .. } => {
                self.client_body().unwrap_or_default()
            }
            Self::SiteUse { after } => {
                let mut asked = json!({"ViewXml": SITE_USE, "DatesInUtc": true});
                if let Some(after) = after {
                    asked["Paging"] = after.as_str().into();
                }
                json!({"parameters": asked})
            }
            Self::SiteUseCount => json!({}),
            Self::VersionLimits { site, library } => {
                crate::surface::admin::trim_scope(site, Some(library))
            }
            Self::TrimState { site, library } => {
                crate::surface::admin::trim_scope(site, library.as_deref())
            }
            // 15 is every kind of principal from every source (Community).
            // Without `AllowEmailAddresses`, an address that nobody has is
            // not taken as somebody to invite.
            Self::FindPerson { text, .. } => json!({"queryParams": {
                "AllowEmailAddresses": false,
                "AllowMultipleEntities": false,
                "AllUrlZones": false,
                "MaximumEntitySuggestions": MOST_PEOPLE,
                "PrincipalSource": 15,
                "PrincipalType": 15,
                "QueryString": text,
            }}),
        }
    }

    /// The XML of a request over the older client protocol, as one string.
    /// It is an error if a text in it holds what XML cannot carry.
    fn client_body(&self) -> Result<Value> {
        match self {
            // 0 leaves OneDrive to the service, and 1 includes it (Community).
            Self::Sites {
                with_onedrive,
                start,
            } => Ok(pages_of(
                "GetSitePropertiesFromSharePointByFilters",
                &format!(
                    "<Parameter TypeId=\"{{b92aeee2-c92c-4b67-abcc-024e471bc140}}\">\
                     <Property Name=\"Filter\" Type=\"String\"></Property>\
                     <Property Name=\"IncludeDetail\" Type=\"Boolean\">false</Property>\
                     <Property Name=\"IncludePersonalSite\" Type=\"Enum\">{}</Property>\
                     <Property Name=\"StartIndex\" Type=\"String\">{}</Property>\
                     <Property Name=\"Template\" Type=\"String\"></Property></Parameter>",
                    u8::from(*with_onedrive),
                    xml(start)?
                ),
            )),
            Self::DeletedSites { start } => Ok(pages_of(
                "GetDeletedSitePropertiesFromSharePoint",
                &format!("<Parameter Type=\"String\">{}</Parameter>", xml(start)?),
            )),
            Self::VersionReport { site, file } => {
                tenant_method("GetFileVersionExpirationReportJobProgress", &[site, file])
            }
            _ => Ok(Value::Null),
        }
    }
}

/// The columns of the admin center's list that are read, a thousand sites at
/// a time (Observed).
const SITE_USE: &str = "<View><ViewFields><FieldRef Name=\"SiteId\"/>\
     <FieldRef Name=\"LastActivityOn\"/><FieldRef Name=\"NumOfFiles\"/>\
     <FieldRef Name=\"PageViews\"/><FieldRef Name=\"SiteOwnerEmail\"/>\
     <FieldRef Name=\"DesignatedSiteOwnerEmail\"/></ViewFields><Query><OrderBy>\
     <FieldRef Name=\"ID\" Ascending=\"TRUE\"/></OrderBy></Query>\
     <RowLimit Paged=\"TRUE\">1000</RowLimit></View>";

/// The older client protocol, which takes XML and answers in JSON.
const PROCESS_QUERY: &str = "_vti_bin/client.svc/ProcessQuery";

/// Text as XML has it, between two tags or in an attribute. This is the one
/// place that writes text into XML.
///
/// A control character is refused, a line break and a tab too. XML cannot
/// carry most of them at all. It can carry a line break, but a reader turns a
/// carriage return into one, so the text would arrive changed. Nothing that
/// goes this way holds one: an address, a login name, and the place where a
/// page starts.
pub fn xml(text: &str) -> Result<String> {
    let lost = |c: char| c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}');
    if text.chars().any(lost) {
        return Err(SpoError::message(
            "an address, a login name or the start of a page holds a control character, which \
             the request cannot carry. Nothing was sent",
        ));
    }
    Ok(text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;"))
}

/// A call of one function of the administration, with texts, as Microsoft's
/// client libraries send it (Community; Observed).
fn tenant_method(function: &str, texts: &[&str]) -> Result<Value> {
    let mut parameters = String::new();
    for text in texts {
        parameters.push_str(&format!(
            "<Parameter Type=\"String\">{}</Parameter>",
            xml(text)?
        ));
    }
    Ok(format!(
        "<Request AddExpandoFieldTypeSuffix=\"true\" SchemaVersion=\"15.0.0.0\" \
         LibraryVersion=\"16.0.0.0\" ApplicationName=\"spo\" \
         xmlns=\"http://schemas.microsoft.com/sharepoint/clientquery/2009\"><Actions>\
         <Method Name=\"{function}\" Id=\"3\" ObjectPathId=\"1\"><Parameters>{parameters}\
         </Parameters></Method></Actions><ObjectPaths>\
         <Constructor Id=\"1\" TypeId=\"{{268004ae-ef6b-4e9b-8425-127220d84719}}\" />\
         </ObjectPaths></Request>"
    )
    .into())
}

/// The request for a list of the old versions of a site, in a new file.
pub fn version_report_job(site: &str, file: &str) -> Result<Value> {
    tenant_method("NewFileVersionExpirationReportJob", &[site, file])
}

/// The request that Microsoft's client libraries send for a list of sites
/// (Community; Observed). It reads, and changes nothing. `parameters` is XML
/// already.
fn pages_of(function: &str, parameters: &str) -> Value {
    format!(
        "<Request AddExpandoFieldTypeSuffix=\"true\" SchemaVersion=\"15.0.0.0\" \
         LibraryVersion=\"16.0.0.0\" ApplicationName=\"spo\" \
         xmlns=\"http://schemas.microsoft.com/sharepoint/clientquery/2009\"><Actions>\
         <ObjectPath Id=\"2\" ObjectPathId=\"1\" /><ObjectPath Id=\"4\" ObjectPathId=\"3\" />\
         <Query Id=\"5\" ObjectPathId=\"3\"><Query SelectAllProperties=\"true\"><Properties />\
         </Query><ChildItemQuery SelectAllProperties=\"true\"><Properties /></ChildItemQuery>\
         </Query></Actions><ObjectPaths>\
         <Constructor Id=\"1\" TypeId=\"{{268004ae-ef6b-4e9b-8425-127220d84719}}\" />\
         <Method Id=\"3\" ParentId=\"1\" Name=\"{function}\"><Parameters>{parameters}\
         </Parameters></Method></ObjectPaths></Request>"
    )
    .into()
}

/// `/sites/a/_api/web`, or `/_api/web` for the root web, without the first
/// slash.
fn api(web: &Place, rest: &str) -> String {
    format!("{}/_api/{rest}", web.path.encoded())
        .trim_start_matches('/')
        .to_owned()
}

/// An entry in the recycle bin of the site collection, or of the web alone.
fn bin_entry(whole: bool, id: Uuid) -> String {
    let of = if whole { "site" } else { "web" };
    format!("{of}/RecycleBin('{id}')")
}

/// A request that changes the tenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteRoute {
    /// Makes one thing in a folder: its body says what, and what to do when
    /// the name is taken.
    CreateChild { drive: String, folder: String },
    /// Opens an upload session for a new file. Nothing changes until the
    /// last byte is sent to it.
    UploadNew {
        drive: String,
        folder: String,
        name: String,
    },
    /// Opens an upload session for a new version of a file.
    UploadVersion { drive: String, item: String },
    /// Gives a file another name, another folder in its library, or both. Its
    /// body says which.
    UpdateItem { drive: String, item: String },
    /// Starts a copy, which SharePoint makes afterwards. A name that is taken
    /// makes it fail.
    CopyItem { drive: String, item: String },
    /// Moves a file, or a folder with all it holds, to the recycle bin.
    DeleteItem { drive: String, item: String },
    /// Puts an entry of a recycle bin back where it was.
    Restore { web: Place, whole: bool, id: Uuid },
    /// Deletes entries of the recycle bin of a site collection for good. The
    /// body names them.
    EmptyBin { web: Place },
    /// Makes a sharing link, or gives an equal one that exists.
    CreateLink { drive: String, item: String },
    /// Takes one permission away from an item. Only used for links.
    DeletePermission {
        drive: String,
        item: String,
        permission: String,
    },
    /// Puts somebody into a SharePoint group: its body has their login name.
    AddMember { web: Place, group: u32 },
    /// Takes a member out of a SharePoint group.
    RemoveMember { web: Place, group: u32, member: u32 },
    /// Changes who has access to something.
    ChangeSecurity {
        web: Place,
        on: Securable,
        path: ServerRelativePath,
        change: SecurityChange,
    },
    /// Makes a row in a list.
    CreateRow { web: Place, list: ListRef },
    /// Changes the columns of a row that its body names, and no others.
    ChangeRow { web: Place, list: ListRef, id: u32 },
    /// Moves a row to the recycle bin.
    RecycleRow { web: Place, list: ListRef, id: u32 },
    /// Makes one person an administrator of a site, or no longer one. The
    /// administration has no REST request for one person (Observed): the one
    /// it has replaces all of them, and drops them for a name that it does
    /// not know. So this is the older client protocol, in XML.
    SetSiteAdmin,
    /// Changes the entry that a site itself keeps about somebody.
    ChangeUser { web: Place, user: u32 },
    /// Has SharePoint write a list of old versions into a new file. The same
    /// protocol: REST does not have it.
    StartVersionReport,
    /// Has SharePoint delete old versions for good, in a library or in a
    /// whole site.
    StartTrim { library: bool },
    /// Changes how many old versions a library keeps. The body names it.
    SetVersionLimits,
    /// Stops that.
    CancelTrim { library: bool },
    /// Changes the properties of a site that its body names.
    ChangeSite { site: Uuid },
    /// Makes a site. An address that is taken gives the site that is there
    /// (Observed).
    CreateSite,
    /// Moves a site to the deleted sites.
    DeleteSite,
    /// Brings a deleted site back.
    RestoreSite,
    /// Changes the tenant's settings that its body names.
    ChangeSettings,
    /// Gives an app a role on one site.
    GrantApp { site: String },
    /// Takes the role of an app on one site away.
    RevokeApp { site: String, grant: String },
}

impl WriteRoute {
    pub fn method(&self) -> &'static str {
        match self {
            Self::CreateChild { .. }
            | Self::UploadNew { .. }
            | Self::UploadVersion { .. }
            | Self::CopyItem { .. }
            | Self::Restore { .. }
            | Self::EmptyBin { .. }
            | Self::CreateRow { .. }
            | Self::RecycleRow { .. }
            | Self::AddMember { .. }
            | Self::RemoveMember { .. }
            | Self::ChangeSecurity { .. }
            | Self::SetSiteAdmin
            | Self::StartVersionReport
            | Self::StartTrim { .. }
            | Self::SetVersionLimits
            | Self::CancelTrim { .. }
            | Self::CreateSite
            | Self::DeleteSite
            | Self::RestoreSite
            | Self::GrantApp { .. }
            | Self::CreateLink { .. } => "POST",
            Self::UpdateItem { .. }
            | Self::ChangeRow { .. }
            | Self::ChangeSite { .. }
            | Self::ChangeUser { .. }
            | Self::ChangeSettings => "PATCH",
            Self::DeleteItem { .. } | Self::DeletePermission { .. } | Self::RevokeApp { .. } => {
                "DELETE"
            }
        }
    }

    /// The one status that says it was done (Docs; for a restore it is an
    /// Assumption).
    pub fn success(&self) -> u16 {
        match self {
            Self::CreateChild { .. }
            | Self::CreateRow { .. }
            | Self::CreateLink { .. }
            | Self::GrantApp { .. }
            | Self::AddMember { .. } => 201,
            Self::UploadNew { .. }
            | Self::UploadVersion { .. }
            | Self::UpdateItem { .. }
            | Self::Restore { .. }
            | Self::EmptyBin { .. }
            | Self::RemoveMember { .. }
            | Self::ChangeSecurity { .. }
            | Self::SetSiteAdmin
            | Self::StartVersionReport
            | Self::StartTrim { .. }
            | Self::SetVersionLimits
            | Self::CancelTrim { .. }
            | Self::CreateSite
            | Self::DeleteSite
            | Self::RestoreSite
            | Self::ChangeSettings
            | Self::RecycleRow { .. } => 200,
            Self::CopyItem { .. } => 202,
            Self::DeleteItem { .. }
            | Self::ChangeRow { .. }
            | Self::ChangeSite { .. }
            | Self::ChangeUser { .. }
            | Self::RevokeApp { .. }
            | Self::DeletePermission { .. } => 204,
        }
    }

    /// Whether this status says that it was done.
    pub fn is_done(&self, status: u16) -> bool {
        // 200 gives a link that existed (Docs).
        status == self.success() || (status == 200 && matches!(self, Self::CreateLink { .. }))
    }

    /// Whether its success may come without a body.
    pub fn may_say_nothing(&self) -> bool {
        matches!(
            self,
            Self::CopyItem { .. }
                | Self::DeleteItem { .. }
                | Self::Restore { .. }
                | Self::ChangeRow { .. }
                | Self::RemoveMember { .. }
                | Self::ChangeSecurity { .. }
                | Self::ChangeSite { .. }
                | Self::ChangeUser { .. }
                | Self::RevokeApp { .. }
                | Self::DeletePermission { .. }
        )
    }

    /// Whether its success means only that the work has begun.
    pub fn is_a_start(&self) -> bool {
        matches!(self, Self::CopyItem { .. })
    }

    /// Whether the request itself changes something, or only opens a session
    /// for what does.
    pub fn is_the_change(&self) -> bool {
        !matches!(self, Self::UploadNew { .. } | Self::UploadVersion { .. })
    }

    /// Whether it makes or changes a row, which a list checks against its own
    /// rule before it keeps anything (Observed).
    pub fn is_a_row(&self) -> bool {
        matches!(self, Self::CreateRow { .. } | Self::ChangeRow { .. })
    }

    /// Whether its body is XML, and its answer says with HTTP 200 that it
    /// failed.
    pub fn sends_xml(&self) -> bool {
        matches!(self, Self::SetSiteAdmin | Self::StartVersionReport)
    }

    pub fn resource(&self) -> Resource {
        match self {
            Self::StartVersionReport
            | Self::StartTrim { .. }
            | Self::SetVersionLimits
            | Self::CancelTrim { .. }
            | Self::SetSiteAdmin
            | Self::ChangeSite { .. }
            | Self::DeleteSite
            | Self::RestoreSite => Resource::Admin,
            Self::CreateSite => Resource::Tenant,
            Self::ChangeSettings
            | Self::GrantApp { .. }
            | Self::RevokeApp { .. }
            | Self::CreateChild { .. }
            | Self::UploadNew { .. }
            | Self::UploadVersion { .. }
            | Self::UpdateItem { .. }
            | Self::CopyItem { .. }
            | Self::DeleteItem { .. }
            | Self::CreateLink { .. }
            | Self::DeletePermission { .. } => Resource::Graph,
            Self::Restore { web, .. }
            | Self::EmptyBin { web }
            | Self::CreateRow { web, .. }
            | Self::ChangeRow { web, .. }
            | Self::AddMember { web, .. }
            | Self::RemoveMember { web, .. }
            | Self::ChangeSecurity { web, .. }
            | Self::ChangeUser { web, .. }
            | Self::RecycleRow { web, .. } => web.resource,
        }
    }

    pub fn url(&self, hosts: Option<&TenantHosts>) -> Result<Url> {
        let path = match self {
            Self::CreateChild { drive, folder } => {
                format!("v1.0/drives/{}/items/{}/children", id(drive)?, id(folder)?)
            }
            Self::UploadNew {
                drive,
                folder,
                name,
            } => format!(
                "v1.0/drives/{}/items/{}:/{}:/createUploadSession",
                id(drive)?,
                id(folder)?,
                id(name)?
            ),
            Self::UploadVersion { drive, item } => format!(
                "v1.0/drives/{}/items/{}/createUploadSession",
                id(drive)?,
                id(item)?
            ),
            Self::CopyItem { drive, item } => format!(
                "v1.0/drives/{}/items/{}/copy?@microsoft.graph.conflictBehavior=fail",
                id(drive)?,
                id(item)?
            ),
            Self::UpdateItem { drive, item } | Self::DeleteItem { drive, item } => {
                format!("v1.0/drives/{}/items/{}", id(drive)?, id(item)?)
            }
            Self::EmptyBin { web } => api(web, "site/RecycleBin/DeleteByIds"),
            Self::Restore { web, whole, id } => {
                api(web, &format!("{}/restore()", bin_entry(*whole, *id)))
            }
            Self::CreateLink { drive, item } => {
                format!("v1.0/drives/{}/items/{}/createLink", id(drive)?, id(item)?)
            }
            Self::DeletePermission {
                drive,
                item,
                permission,
            } => format!(
                "v1.0/drives/{}/items/{}/permissions/{}",
                id(drive)?,
                id(item)?,
                id(permission)?
            ),
            Self::AddMember { web, group } => api(web, &format!("web/sitegroups({group})/users")),
            Self::RemoveMember { web, group, member } => api(
                web,
                &format!("web/sitegroups({group})/users/removebyid({member})"),
            ),
            Self::ChangeSecurity {
                web,
                on,
                path,
                change,
            } => api(web, &format!("{}/{}", on.object(path), change.segment())),
            Self::CreateRow { web, list } => api(web, &format!("web/{}/items", list.segment())),
            Self::ChangeRow { web, list, id } => {
                api(web, &format!("web/{}/items({id})", list.segment()))
            }
            Self::RecycleRow { web, list, id } => api(
                web,
                &format!("web/{}/items({id})/recycle()", list.segment()),
            ),
            Self::SetSiteAdmin | Self::StartVersionReport => PROCESS_QUERY.to_owned(),
            Self::ChangeSite { site } => format!("_api/SPO.Tenant/sites('{site}')"),
            Self::ChangeUser { web, user } => api(web, &format!("web/siteusers/getbyid({user})")),
            Self::CreateSite => "_api/SPSiteManager/create".to_owned(),
            Self::SetVersionLimits => "_api/SPO.Tenant/SetFileVersionPolicyForLibrary".to_owned(),
            Self::StartTrim { library } => {
                let what = if *library { "ForLibrary" } else { "" };
                format!("_api/SPO.Tenant/NewFileVersionBatchDeleteJob{what}")
            }
            Self::CancelTrim { library } => {
                let what = if *library { "ForLibrary" } else { "" };
                format!("_api/SPO.Tenant/RemoveFileVersionBatchDeleteJob{what}")
            }
            Self::DeleteSite => "_api/SPO.Tenant/RemoveSite".to_owned(),
            Self::RestoreSite => "_api/SPO.Tenant/RestoreDeletedSite".to_owned(),
            Self::ChangeSettings => "v1.0/admin/sharepoint/settings".to_owned(),
            Self::GrantApp { site } => format!("v1.0/sites/{}/permissions", id(site)?),
            Self::RevokeApp { site, grant } => {
                format!("v1.0/sites/{}/permissions/{}", id(site)?, id(grant)?)
            }
        };
        exact(&format!("{}{path}", hosts::base(self.resource(), hosts)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_is_named_by_id_only_with_a_plain_number() {
        assert_eq!(GroupRef::parse(" 5 ").unwrap(), GroupRef::Id(5));
        for name in ["0", "007", "+5", "5a", "99999999999", "Finance Owners"] {
            assert_eq!(GroupRef::parse(name).unwrap(), GroupRef::Name(name.into()));
        }
        assert!(GroupRef::parse(" ").is_err());
    }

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
        assert!(same(
            "sites/getAllSites",
            "sites/oneDrive.getAllSites?$skiptoken=x"
        ));
        assert!(!same("sites/getAllSites", "sites/oneDrive.other"));
        for list in ["drives/ID/items/X/children", "sites/ID/drives"] {
            let [own, next] =
                ["getAllSites", "oneDrive.getAllSites"].map(|name| list.replace("ID", name));
            assert!(!same(&own, &next), "{next}");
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
    fn sharepoint_may_spell_a_site_its_own_way_in_a_paging_link() {
        let id = "00000000-0000-4000-8000-0000000000ab";
        let url = |site: &str, id: &str| {
            let host = "https://contoso.sharepoint.com";
            Url::parse(&format!(
                "{host}/sites/{site}/_api/web/lists(guid'{id}')/items"
            ))
            .unwrap()
        };
        let own = url("a-site-with-a-long-name", id);
        let next = url("A-Site-With-A-Long-Name", &id.to_uppercase());
        assert!(ReadRoute::same_collection(&own, &next));
        let accented = (url("%C3%A9quipe", id), url("%C3%89quipe", id));
        assert!(ReadRoute::same_collection(&accented.0, &accented.1));
        // Graph's key form means nothing here.
        let keyed = (url("finance/team", id), url("finance('team')", id));
        assert!(!ReadRoute::same_collection(&keyed.0, &keyed.1));
        for other in [
            url("a-site-with-a-long-nam", id),
            url("a-site-with-a-long-name", &id.replace("ab", "ac")),
        ] {
            assert!(!ReadRoute::same_collection(&own, &other), "{other}");
        }
    }

    #[test]
    fn an_empty_id_is_never_put_into_a_request() {
        for id in ["", ".", ".."] {
            let route = ReadRoute::SiteDrives { site: id.into() };
            assert!(route.url(None, &[]).is_err(), "{id:?}");
        }
    }

    /// Every element of a request, as its depth, name and attributes, and
    /// the text of each element that holds no other. A real XML reader says
    /// so, not this crate.
    fn shape(body: &str) -> std::result::Result<(Vec<String>, Vec<String>), roxmltree::Error> {
        let document = roxmltree::Document::parse(body)?;
        let mut elements = Vec::new();
        let mut texts = Vec::new();
        for node in document.descendants().filter(roxmltree::Node::is_element) {
            let attributes: Vec<String> = node
                .attributes()
                .map(|one| format!("{}={:?}", one.name(), one.value()))
                .collect();
            elements.push(format!(
                "{} {} {}",
                node.ancestors().count(),
                node.tag_name().name(),
                attributes.join(" ")
            ));
            if !node.children().any(|child| child.is_element()) {
                texts.push(node.children().filter_map(|child| child.text()).collect());
            }
        }
        Ok((elements, texts))
    }

    /// What `xml` refuses, written out again so that the test does not ask
    /// the code: Unicode's control characters (Cc), and the two code points
    /// of the first plane that are no characters.
    fn cannot_be_carried(text: &str) -> bool {
        text.chars()
            .any(|c| matches!(u32::from(c), 0..=0x1F | 0x7F..=0x9F | 0xFFFE | 0xFFFF))
    }

    /// A request that puts text into XML, from two texts. `None` is a
    /// refusal.
    type Builder = fn(&str, &str) -> Option<String>;

    /// The text of an element that holds no other.
    #[derive(Clone, Copy)]
    enum Text {
        /// The first text that the request was made from, and the second.
        First,
        Second,
        Fixed(&'static str),
    }
    use Text::{First, Fixed, Second};

    /// What a request has to look like, written by hand and not taken from
    /// the code that builds it: the names of its elements in the order of
    /// the document, and the text of each element that holds no other. A
    /// request takes the second text only if `Second` is here.
    struct Layout {
        name: &'static str,
        build: Builder,
        elements: &'static [&'static str],
        texts: &'static [Text],
    }

    fn text_of(body: Value) -> Option<String> {
        body.as_str().map(str::to_owned)
    }

    /// A page of sites through the route, as `http.rs` uses it: the address
    /// first, then the body.
    fn through(route: &ReadPost) -> Option<String> {
        let hosts = TenantHosts::parse("contoso.sharepoint.com").unwrap();
        let refused = route.url(Some(&hosts)).is_err();
        let body = text_of(route.body());
        // The address is refused exactly when no body can be written.
        assert_eq!(refused, body.is_none(), "{route:?}");
        body
    }

    /// A call of one function: two parameters, the first text and then the
    /// second, and the object that the function is called on.
    const METHOD: &[&str] = &[
        "Request",
        "Actions",
        "Method",
        "Parameters",
        "Parameter",
        "Parameter",
        "ObjectPaths",
        "Constructor",
    ];
    const METHOD_TEXTS: &[Text] = &[First, Second, Fixed("")];

    /// A page of a list: what to read of it, and the function with one
    /// parameter, which is the last element.
    const PAGE: &[&str] = &[
        "Request",
        "Actions",
        "ObjectPath",
        "ObjectPath",
        "Query",
        "Query",
        "Properties",
        "ChildItemQuery",
        "Properties",
        "ObjectPaths",
        "Constructor",
        "Method",
        "Parameters",
        "Parameter",
    ];
    const PAGE_TEXTS: &[Text] = &[Fixed(""), Fixed(""), Fixed(""), Fixed(""), Fixed(""), First];

    /// The page of all sites: its one parameter is a filter of five
    /// properties, and the start of the page is the fourth.
    const FILTERED: &[&str] = &[
        "Request",
        "Actions",
        "ObjectPath",
        "ObjectPath",
        "Query",
        "Query",
        "Properties",
        "ChildItemQuery",
        "Properties",
        "ObjectPaths",
        "Constructor",
        "Method",
        "Parameters",
        "Parameter",
        "Property",
        "Property",
        "Property",
        "Property",
        "Property",
    ];
    const FILTERED_TEXTS: &[Text] = &[
        Fixed(""),
        Fixed(""),
        Fixed(""),
        Fixed(""),
        Fixed(""),
        Fixed(""),
        Fixed("false"),
        Fixed("1"),
        First,
        Fixed(""),
    ];

    const LAYOUTS: &[Layout] = &[
        Layout {
            name: "tenant_method",
            build: |a, b| tenant_method("AnyFunction", &[a, b]).ok().and_then(text_of),
            elements: METHOD,
            texts: METHOD_TEXTS,
        },
        Layout {
            name: "version_report_job",
            build: |a, b| version_report_job(a, b).ok().and_then(text_of),
            elements: METHOD,
            texts: METHOD_TEXTS,
        },
        Layout {
            name: "VersionReport",
            build: |a, b| {
                through(&ReadPost::VersionReport {
                    site: a.to_owned(),
                    file: b.to_owned(),
                })
            },
            elements: METHOD,
            texts: METHOD_TEXTS,
        },
        Layout {
            name: "Sites",
            build: |a, _| {
                through(&ReadPost::Sites {
                    with_onedrive: true,
                    start: a.to_owned(),
                })
            },
            elements: FILTERED,
            texts: FILTERED_TEXTS,
        },
        Layout {
            name: "DeletedSites",
            build: |a, _| {
                through(&ReadPost::DeletedSites {
                    start: a.to_owned(),
                })
            },
            elements: PAGE,
            texts: PAGE_TEXTS,
        },
        Layout {
            name: "pages_of",
            build: |a, _| {
                let parameter = format!("<Parameter Type=\"String\">{}</Parameter>", xml(a).ok()?);
                text_of(pages_of("AnyFunction", &parameter))
            },
            elements: PAGE,
            texts: PAGE_TEXTS,
        },
    ];

    /// Either the request is refused, because XML cannot carry a text that it
    /// takes, or a reader of XML finds the elements that are written above,
    /// with the attributes that they have for plain words, and in each place
    /// exactly the text that belongs there.
    fn refused_or_whole(first: &str, second: &str) -> std::result::Result<(), String> {
        for layout in LAYOUTS {
            let name = layout.name;
            // A text that the request does not take cannot have it refused.
            let takes_both = layout.texts.iter().any(|text| matches!(text, Second));
            let lost = cannot_be_carried(first) || takes_both && cannot_be_carried(second);
            let Some(body) = (layout.build)(first, second) else {
                if !lost {
                    return Err(format!("{name} refused {first:?} and {second:?}"));
                }
                continue;
            };
            if lost {
                return Err(format!("{name} did not refuse {first:?} and {second:?}"));
            }
            let (elements, texts) =
                shape(&body).map_err(|error| format!("{name} is not XML: {error}: {body}"))?;
            // `shape` gives "depth name attributes".
            let names: Vec<&str> = elements
                .iter()
                .filter_map(|element| element.split(' ').nth(1))
                .collect();
            if names != layout.elements {
                return Err(format!("{name} has the elements {names:?}: {body}"));
            }
            let wanted: Vec<&str> = layout
                .texts
                .iter()
                .map(|text| match text {
                    First => first,
                    Second => second,
                    Fixed(text) => text,
                })
                .collect();
            if texts != wanted {
                return Err(format!("{name} carried {texts:?}, not {wanted:?}"));
            }
            // Depths and attributes are those of plain words.
            let plain = (layout.build)("a", "b").ok_or("plain words were refused")?;
            let (plain, _) = shape(&plain).map_err(|error| format!("{name}: {error}"))?;
            if elements != plain {
                return Err(format!("{name} has other attributes or depths: {body}"));
            }
        }
        Ok(())
    }

    /// The signs of XML and of a login name, with what any text can hold.
    fn awkward() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        prop_oneof![
            any::<String>(),
            "[&<>\"'\\]\\[!?/=;#|a-z0-9 \u{5d0}\u{1f4ca}]{0,24}",
            "[&<>\"'a-z\\t\\n\\r\u{0}-\u{1f}\u{7f}\u{85}\u{9f}\u{2028}\u{fffd}\u{fffe}\u{ffff}]{0,12}",
        ]
    }

    #[test]
    fn the_signs_of_xml_arrive_as_text_in_every_request() {
        for text in [
            "",
            " ",
            "  two  spaces  ",
            "&",
            "&amp;",
            "&#10;",
            "<",
            ">",
            "\"",
            "'",
            "a & b < c > d \" e ' f",
            "x</Parameter><Parameter Type=\"String\">y",
            "]]>",
            "<![CDATA[x]]>",
            "<!-- x -->",
            "<?x y?>",
            "i:0#.f|membership|o'brien@contoso.example",
            "https://contoso.sharepoint.com/sites/R&D",
            "דוח שנתי",
            "📊 report",
            "\u{2028}",
        ] {
            assert_eq!(refused_or_whole(text, text), Ok(()), "{text:?}");
            assert!(xml(text).is_ok(), "{text:?}");
        }
    }

    /// A line break and a tab are refused like the others: a reader of XML
    /// changes a carriage return, and nothing that goes this way has one.
    #[test]
    fn a_control_character_is_refused_in_every_request() {
        for text in [
            "a\nb",
            "a\rb",
            "a\r\nb",
            "a\tb",
            "\0",
            "a\u{1}",
            "\u{1b}[2J",
            "\u{7f}",
            "\u{85}",
            "\u{9f}",
            "\u{fffe}",
            "\u{ffff}",
        ] {
            assert!(xml(text).is_err(), "{text:?}");
            assert_eq!(refused_or_whole(text, "plain"), Ok(()), "{text:?}");
            assert_eq!(refused_or_whole("plain", text), Ok(()), "{text:?}");
            for layout in LAYOUTS {
                assert_eq!(
                    (layout.build)(text, "plain"),
                    None,
                    "{} {text:?}",
                    layout.name
                );
                // The second text is refused only where it is taken.
                let takes_both = layout.texts.iter().any(|text| matches!(text, Second));
                let built = (layout.build)("plain", text);
                assert_eq!(built.is_none(), takes_both, "{} {text:?}", layout.name);
            }
        }
        // Why: a reader does not take most of them, and changes this one.
        let between = |text: &str| format!("<a>{text}</a>");
        assert!(roxmltree::Document::parse(&between("\u{1}")).is_err());
        let read = roxmltree::Document::parse(&between("a\rb"))
            .map(|document| document.root_element().text().map(str::to_owned));
        assert_eq!(read.unwrap().as_deref(), Some("a\nb"));
    }

    proptest::proptest! {
        #[test]
        fn any_text_is_refused_or_arrives_whole_in_every_request(
            first in awkward(),
            second in awkward(),
        ) {
            proptest::prop_assert_eq!(refused_or_whole(&first, &second), Ok(()));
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
