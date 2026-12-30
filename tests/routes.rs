//! Which requests the tool can send, checked in the source itself
//! (`docs/SPEC.md` section 4.3).

use std::path::{Path, PathBuf};

use ms_spo_cli::hosts::{Resource, TenantHosts};
use ms_spo_cli::path::{Place, ServerRelativePath};
use ms_spo_cli::routes::{
    GroupRef, ListRef, ReadPost, ReadRoute, Securable, Security, SecurityChange, WriteRoute,
};

fn sources(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .flat_map(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}

/// Production code without comments: what precedes the unit tests.
fn code(path: &Path) -> String {
    // Git writes other line ends on Windows.
    let text = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    let production = text.split("#[cfg(test)]\nmod tests").next().unwrap();
    production
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn files_with(needle: &str) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found: Vec<String> = sources(&root)
        .iter()
        .filter(|path| code(path).contains(needle))
        .map(|path| {
            path.strip_prefix(&root)
                .unwrap()
                .display()
                .to_string()
                .replace('\\', "/")
        })
        .collect();
    found.sort();
    found
}

#[test]
fn only_the_transport_sends_http() {
    assert_eq!(files_with(".send()"), ["http.rs"]);
    assert_eq!(files_with("reqwest::Client"), ["http.rs"]);
    // One POST goes to the identity platform, one is a read that `ReadPost`
    // describes, and one is the approved write.
    let http = code(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/http.rs"));
    assert_eq!(http.matches(".post(").count(), 3);
    assert_eq!(http.matches("write: ApprovedWrite").count(), 1);
    // Once for JSON, and once for the older client protocol.
    assert_eq!(http.matches("route: &ReadPost").count(), 2);
    assert_eq!(
        files_with("ReadPost::"),
        ["surface/admin.rs", "surface/graph.rs", "surface/rest.rs"]
    );
    assert_eq!(files_with(".post_form("), ["auth.rs"]);
    // One is the approved write, and one is on the credential store.
    assert_eq!(files_with(".delete("), ["http.rs", "secrets.rs"]);
    assert_eq!(http.matches(".delete(").count(), 1);
    assert_eq!(files_with(".patch("), ["http.rs"]);
    assert_eq!(http.matches(".patch(").count(), 1);
    // Three requests to an upload session and one to the status address of a
    // copy, which take no token.
    assert_eq!(files_with("Method::"), ["http.rs"]);
    assert_eq!(http.matches(".request(").count(), 2);
    for (method, count) in [
        ("Method::PUT", 1),
        ("Method::GET", 2),
        ("Method::DELETE", 1),
    ] {
        assert_eq!(http.matches(method).count(), count, "{method}");
    }
    assert_eq!(http.matches("Method::").count(), 4);
    for word in [".put(", "X-HTTP-Method"] {
        assert_eq!(files_with(word), [""; 0], "{word}");
    }
}

#[test]
fn nothing_turns_a_check_off_or_redeems_a_link() {
    for word in [
        "danger_accept",
        "tls_built_in_root_certs(false)",
        "redeemSharingLink",
        "\"Prefer\"",
        "\"prefer\"",
        "PREFER",
    ] {
        assert_eq!(files_with(word), [""; 0], "{word}");
    }
}

/// Every route, with the host it goes to. A new route changes this list,
/// `docs/api-notes.md` and `docs/SPEC.md`.
#[test]
fn the_routes_are_exactly_these() {
    let hosts = TenantHosts::parse("contoso.sharepoint.com").unwrap();
    let place = |path: &str| Place {
        resource: Resource::Tenant,
        path: ServerRelativePath::from_decoded(path).unwrap(),
    };
    let web = || place("/sites/a");
    let id = || "I".to_owned();
    let drive = || "D".to_owned();
    let guid = || uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000081").unwrap();
    let list = || ListRef::parse("{00000000-0000-4000-8000-000000000071}").unwrap();
    let mine = |on| ReadRoute::MyPermissions {
        web: web(),
        on,
        path: ServerRelativePath::from_decoded("/sites/a/b").unwrap(),
    };
    let security = |on, what| ReadRoute::SecurityOf {
        web: web(),
        on,
        path: ServerRelativePath::from_decoded("/sites/a/b").unwrap(),
        what,
    };
    let routes = [
        ReadRoute::RootSite,
        ReadRoute::SiteSearch,
        ReadRoute::AllSites,
        ReadRoute::SiteByPath(web()),
        ReadRoute::SiteDrives { site: "S".into() },
        ReadRoute::ItemByAddress {
            address: "a".into(),
        },
        ReadRoute::PermissionsByAddress {
            address: "a".into(),
        },
        ReadRoute::PermissionsOfRow {
            web: web(),
            list: uuid::Uuid::nil(),
            row: 7,
        },
        ReadRoute::ItemByPath {
            drive: drive(),
            parts: vec!["x y".into()],
        },
        ReadRoute::ItemByPath {
            drive: drive(),
            parts: vec![],
        },
        ReadRoute::ChildByName {
            drive: drive(),
            folder: id(),
            name: "x#y".into(),
        },
        ReadRoute::Children {
            drive: drive(),
            item: id(),
        },
        ReadRoute::Versions {
            drive: drive(),
            item: id(),
        },
        ReadRoute::AppGrants { site: "S/1".into() },
        ReadRoute::AppGrant {
            site: "S/1".into(),
            id: "P/1".into(),
        },
        ReadRoute::ItemPermissions {
            drive: drive(),
            item: id(),
        },
        ReadRoute::ItemPermission {
            drive: drive(),
            item: id(),
            id: "P/1".into(),
        },
        ReadRoute::Content {
            drive: drive(),
            item: id(),
        },
        ReadRoute::TenantSettings,
        ReadRoute::DirectoryGroup { id: guid() },
        ReadRoute::DirectoryMembers { group: guid() },
        ReadRoute::DirectoryOwners { group: guid() },
        ReadRoute::AllSettings,
        ReadRoute::StorageQuotas,
        ReadRoute::WebOf(web()),
        ReadRoute::WebOfInSite(web()),
        ReadRoute::Web(web()),
        ReadRoute::SiteCollection(web()),
        ReadRoute::CurrentUser(place("/")),
        ReadRoute::DocumentPath {
            web: web(),
            id: "00000000-0000-4000-8000-000000000051".parse().unwrap(),
        },
        ReadRoute::FolderPath {
            web: web(),
            id: "00000000-0000-4000-8000-000000000052".parse().unwrap(),
        },
        ReadRoute::SiteUserInfoRows(web()),
        mine(Securable::Web),
        mine(Securable::File),
        mine(Securable::Folder),
        mine(Securable::List),
        security(Securable::Web, Security::Assignments),
        security(Securable::File, Security::Inheritance),
        security(Securable::List, Security::DefinedAt),
        security(Securable::Web, Security::AssignmentOf(7)),
        security(Securable::File, Security::AssignmentOf(7)),
        security(Securable::Folder, Security::AssignmentOf(7)),
        security(Securable::List, Security::AssignmentOf(7)),
        ReadRoute::Lists(web()),
        ReadRoute::List {
            web: web(),
            list: ListRef::Title("it's a/b".into()),
        },
        ReadRoute::Columns {
            web: web(),
            list: list(),
        },
        ReadRoute::Rows {
            web: web(),
            list: list(),
        },
        ReadRoute::Row {
            web: web(),
            list: list(),
            id: 7,
        },
        ReadRoute::SiteRecycleBin(web()),
        ReadRoute::WebRecycleBin(web()),
        ReadRoute::RecycleBinEntry {
            web: web(),
            whole: true,
            id: uuid::Uuid::nil(),
        },
        ReadRoute::Item {
            drive: drive(),
            item: id(),
        },
        ReadRoute::SiteUsers(web()),
        ReadRoute::Roles(web()),
        ReadRoute::Groups(web()),
        ReadRoute::Group {
            web: web(),
            group: GroupRef::parse("it's a/b").unwrap(),
        },
        ReadRoute::Group {
            web: web(),
            group: GroupRef::parse("5").unwrap(),
        },
        ReadRoute::Members {
            web: web(),
            group: 5,
        },
        ReadRoute::Member {
            web: web(),
            group: 5,
            member: 7,
        },
        ReadRoute::SiteUser { web: web(), id: 7 },
    ];
    // No wildcard arm: a new route does not compile until it is listed.
    for route in &routes {
        match route {
            ReadRoute::RootSite
            | ReadRoute::SiteSearch
            | ReadRoute::AllSites
            | ReadRoute::SiteByPath(_)
            | ReadRoute::SiteDrives { .. }
            | ReadRoute::ItemByAddress { .. }
            | ReadRoute::PermissionsByAddress { .. }
            | ReadRoute::PermissionsOfRow { .. }
            | ReadRoute::ItemByPath { .. }
            | ReadRoute::ChildByName { .. }
            | ReadRoute::Item { .. }
            | ReadRoute::RecycleBinEntry { .. }
            | ReadRoute::Children { .. }
            | ReadRoute::Versions { .. }
            | ReadRoute::AppGrants { .. }
            | ReadRoute::AppGrant { .. }
            | ReadRoute::ItemPermissions { .. }
            | ReadRoute::ItemPermission { .. }
            | ReadRoute::Content { .. }
            | ReadRoute::TenantSettings
            | ReadRoute::DirectoryGroup { .. }
            | ReadRoute::DirectoryMembers { .. }
            | ReadRoute::DirectoryOwners { .. }
            | ReadRoute::AllSettings
            | ReadRoute::StorageQuotas
            | ReadRoute::WebOf(_)
            | ReadRoute::WebOfInSite(_)
            | ReadRoute::Web(_)
            | ReadRoute::SiteCollection(_)
            | ReadRoute::CurrentUser(_)
            | ReadRoute::DocumentPath { .. }
            | ReadRoute::FolderPath { .. }
            | ReadRoute::SiteUserInfoRows(_)
            | ReadRoute::MyPermissions { .. }
            | ReadRoute::SecurityOf { .. }
            | ReadRoute::Lists(_)
            | ReadRoute::List { .. }
            | ReadRoute::Columns { .. }
            | ReadRoute::Rows { .. }
            | ReadRoute::Row { .. }
            | ReadRoute::SiteRecycleBin(_)
            | ReadRoute::WebRecycleBin(_)
            | ReadRoute::SiteUsers(_)
            | ReadRoute::Roles(_)
            | ReadRoute::Groups(_)
            | ReadRoute::Group { .. }
            | ReadRoute::Members { .. }
            | ReadRoute::Member { .. }
            | ReadRoute::SiteUser { .. } => {}
        }
    }
    let shown: Vec<String> = routes
        .iter()
        .map(|route| {
            let url = route.url(Some(&hosts), &[]).unwrap();
            let host = url.host_str().unwrap().split('.').next().unwrap();
            let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();
            format!("{host} {}{query}", url.path())
        })
        .collect();
    assert_eq!(
        shown,
        [
            "graph /v1.0/sites/root",
            "graph /v1.0/sites",
"graph /v1.0/sites/getAllSites",
            "graph /v1.0/sites/contoso.sharepoint.com:/sites/a",
            "graph /v1.0/sites/S/drives",
            "graph /v1.0/shares/u!YQ/driveItem",
            "graph /v1.0/shares/u!YQ/driveItem/permissions",
            "graph /v1.0/sites/contoso.sharepoint.com:/sites/a:/lists/00000000-0000-0000-0000-000000000000/items/7/driveItem/permissions",
            "graph /v1.0/drives/D/root:/x%20y",
            "graph /v1.0/drives/D/root",
            "graph /v1.0/drives/D/items/I:/x%23y",
            "graph /v1.0/drives/D/items/I/children",
            "graph /v1.0/drives/D/items/I/versions",
            "graph /v1.0/sites/S%2F1/permissions",
            "graph /v1.0/sites/S%2F1/permissions/P%2F1",
            "graph /v1.0/drives/D/items/I/permissions",
            "graph /v1.0/drives/D/items/I/permissions/P%2F1",
            "graph /v1.0/drives/D/items/I/content",
            "graph /v1.0/admin/sharepoint/settings",
            "graph /v1.0/groups/00000000-0000-4000-8000-000000000081",
            "graph /v1.0/groups/00000000-0000-4000-8000-000000000081/members",
            "graph /v1.0/groups/00000000-0000-4000-8000-000000000081/owners",
            "contoso-admin /_api/SPO.Tenant",
            "contoso-admin /_api/StorageQuotas()",
            "contoso /_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com%2Fsites%2Fa%27",
            "contoso /sites/a/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com%2Fsites%2Fa%27",
            "contoso /sites/a/_api/web",
            "contoso /sites/a/_api/site",
            "contoso /_api/web/currentuser",
            "contoso /sites/a/_api/web/GetFileById('00000000-0000-4000-8000-000000000051')",
            "contoso /sites/a/_api/web/GetFolderById('00000000-0000-4000-8000-000000000052')",
            "contoso /sites/a/_api/web/siteuserinfolist/items",
            "contoso /sites/a/_api/web/EffectiveBasePermissions",
            "contoso /sites/a/_api/web/GetFileByServerRelativePath(decodedUrl='%2Fsites%2Fa%2Fb')\
             /ListItemAllFields/EffectiveBasePermissions",
            "contoso /sites/a/_api/web/GetFolderByServerRelativePath(decodedUrl='%2Fsites%2Fa%2Fb')\
             /ListItemAllFields/EffectiveBasePermissions",
            "contoso /sites/a/_api/web/GetList('%2Fsites%2Fa%2Fb')/EffectiveBasePermissions",
            "contoso /sites/a/_api/web/RoleAssignments",
            "contoso /sites/a/_api/web/GetFileByServerRelativePath(decodedUrl='%2Fsites%2Fa%2Fb')\
             /ListItemAllFields",
            "contoso /sites/a/_api/web/GetList('%2Fsites%2Fa%2Fb')\
             /FirstUniqueAncestorSecurableObject",
            "contoso /sites/a/_api/web/RoleAssignments/getbyprincipalid(7)",
            "contoso /sites/a/_api/web/GetFileByServerRelativePath(decodedUrl='%2Fsites%2Fa%2Fb')\
             /ListItemAllFields/RoleAssignments/getbyprincipalid(7)",
            "contoso /sites/a/_api/web/GetFolderByServerRelativePath(decodedUrl='%2Fsites%2Fa%2Fb')\
             /ListItemAllFields/RoleAssignments/getbyprincipalid(7)",
            "contoso /sites/a/_api/web/GetList('%2Fsites%2Fa%2Fb')/RoleAssignments\
             /getbyprincipalid(7)",
            "contoso /sites/a/_api/web/lists",
            "contoso /sites/a/_api/web/lists/getbytitle('it%27%27s%20a%2Fb')",
            "contoso /sites/a/_api/web/lists(guid'00000000-0000-4000-8000-000000000071')/fields",
            "contoso /sites/a/_api/web/lists(guid'00000000-0000-4000-8000-000000000071')/items",
            "contoso /sites/a/_api/web/lists(guid'00000000-0000-4000-8000-000000000071')/items(7)",
            "contoso /sites/a/_api/site/RecycleBin",
            "contoso /sites/a/_api/web/RecycleBin",
            "contoso /sites/a/_api/site/RecycleBin('00000000-0000-0000-0000-000000000000')",
            "graph /v1.0/drives/D/items/I",
            "contoso /sites/a/_api/web/siteusers",
            "contoso /sites/a/_api/web/roledefinitions",
            "contoso /sites/a/_api/web/sitegroups",
            "contoso /sites/a/_api/web/sitegroups/getbyname('it%27%27s%20a%2Fb')",
            "contoso /sites/a/_api/web/sitegroups(5)",
            "contoso /sites/a/_api/web/sitegroups(5)/users",
            "contoso /sites/a/_api/web/sitegroups(5)/users/getbyid(7)",
            "contoso /sites/a/_api/web/siteusers/getbyid(7)",
        ]
    );
}

/// Every request that changes the tenant. A new one changes this list,
/// `docs/api-notes.md`, `docs/safety.md` and `docs/SPEC.md`.
/// The header for the directory goes with every page of a group's members,
/// in either form that Graph writes a group's address in, and with nothing
/// else.
#[test]
fn every_page_about_a_group_of_the_directory_asks_the_directory() {
    let id = "00000000-0000-4000-8000-000000000081";
    for (address, wanted) in [
        (
            format!("https://graph.microsoft.com/v1.0/groups/{id}/members?$skiptoken=x"),
            true,
        ),
        (
            format!("https://graph.microsoft.com/v1.0/groups('{id}')/members?$skiptoken=x"),
            true,
        ),
        (
            // In capitals, which the lint of public data takes for another path.
            format!(
                "https://{}/V1.0/Groups('{id}')/owners",
                "graph.microsoft.com"
            ),
            true,
        ),
        (
            format!("https://graph.microsoft.com/v1.0/groups/{id}"),
            true,
        ),
        (
            "https://graph.microsoft.com/v1.0/groupSettings/x".to_owned(),
            false,
        ),
        (
            "https://graph.microsoft.com/v1.0/sites/root".to_owned(),
            false,
        ),
        // The same path on another host.
        (
            format!(
                "https://{}/v1.0/groups/{id}/members",
                "contoso.sharepoint.com"
            ),
            false,
        ),
    ] {
        let url = url::Url::parse(&address).unwrap();
        assert_eq!(ReadRoute::asks_the_directory(&url), wanted, "{address}");
    }
}

#[test]
fn the_reads_that_are_posts_are_exactly_these() {
    let site = "00000000-0000-4000-8000-000000000071";
    let routes = [
        ReadPost::Search {
            query: "a \"b\"".into(),
            from: 200,
            size: 100,
            newest_first: false,
        },
        ReadPost::Search {
            query: "a".into(),
            from: 0,
            size: 200,
            newest_first: true,
        },
        ReadPost::SiteProperties {
            address: "https://contoso.sharepoint.com/sites/a".into(),
        },
        ReadPost::SiteAdministrators {
            site: site.parse().unwrap(),
        },
        ReadPost::Sites {
            with_onedrive: false,
            start: "0".into(),
        },
        ReadPost::Sites {
            with_onedrive: true,
            start: "a|b&<\">".into(),
        },
        ReadPost::DeletedSites { start: "0".into() },
        ReadPost::SiteUse { after: None },
        ReadPost::SiteUse {
            after: Some("Paged=TRUE&p_ID=5".into()),
        },
        ReadPost::SiteUseCount,
        ReadPost::VersionReport {
            site: "https://contoso.sharepoint.com/sites/a".into(),
            file: "https://contoso.sharepoint.com/sites/a/Docs/r.csv".into(),
        },
        ReadPost::TrimState {
            site: "https://contoso.sharepoint.com/sites/a".into(),
            library: None,
        },
        ReadPost::TrimState {
            site: "https://contoso.sharepoint.com/sites/a".into(),
            library: Some("D".into()),
        },
        ReadPost::VersionLimits {
            site: "https://contoso.sharepoint.com/sites/a".into(),
            library: "D".into(),
        },
        ReadPost::FindPerson {
            web: Place {
                resource: Resource::Tenant,
                path: ServerRelativePath::from_decoded("/sites/a b").unwrap(),
            },
            text: "pat's.guest+x@fabrikam.example".into(),
        },
    ];
    // No wildcard arm: a new route does not compile until it is listed.
    for route in &routes {
        match route {
            ReadPost::Search { .. }
            | ReadPost::SiteProperties { .. }
            | ReadPost::SiteAdministrators { .. }
            | ReadPost::Sites { .. }
            | ReadPost::DeletedSites { .. }
            | ReadPost::SiteUse { .. }
            | ReadPost::VersionReport { .. }
            | ReadPost::TrimState { .. }
            | ReadPost::VersionLimits { .. }
            | ReadPost::FindPerson { .. }
            | ReadPost::SiteUseCount => {}
        }
    }
    let hosts = TenantHosts::parse("contoso.sharepoint.com").unwrap();
    let shown = routes.map(|route| {
        let url = route.url(Some(&hosts)).unwrap();
        format!("{url} {}", route.body())
    });
    let admin = "https://contoso-admin.sharepoint.com/_api/SPO.Tenant";
    let page = |function: &str, parameters: &str| {
        let xml = format!(
            "<Request AddExpandoFieldTypeSuffix=\"true\" SchemaVersion=\"15.0.0.0\" \
             LibraryVersion=\"16.0.0.0\" ApplicationName=\"spo\" \
             xmlns=\"http://schemas.microsoft.com/sharepoint/clientquery/2009\"><Actions>\
             <ObjectPath Id=\"2\" ObjectPathId=\"1\" /><ObjectPath Id=\"4\" ObjectPathId=\"3\" />\
             <Query Id=\"5\" ObjectPathId=\"3\"><Query SelectAllProperties=\"true\"><Properties />\
             </Query><ChildItemQuery SelectAllProperties=\"true\"><Properties /></ChildItemQuery>\
             </Query></Actions><ObjectPaths><Constructor Id=\"1\" \
             TypeId=\"{{268004ae-ef6b-4e9b-8425-127220d84719}}\" /><Method Id=\"3\" ParentId=\"1\" \
             Name=\"{function}\"><Parameters>{parameters}</Parameters></Method></ObjectPaths>\
             </Request>"
        );
        format!(
            "https://contoso-admin.sharepoint.com/_vti_bin/client.svc/ProcessQuery {}",
            serde_json::Value::String(xml)
        )
    };
    let usage = |after: &str| {
        let fields: String = [
            "SiteId",
            "LastActivityOn",
            "NumOfFiles",
            "PageViews",
            "SiteOwnerEmail",
            "DesignatedSiteOwnerEmail",
        ]
        .map(|name| format!("<FieldRef Name=\\\"{name}\\\"/>"))
        .concat();
        format!(
            "{admin}/RenderAdminListData {{\"parameters\":{{\"DatesInUtc\":true,{after}\"ViewXml\":\
             \"<View><ViewFields>{fields}</ViewFields><Query><OrderBy>\
             <FieldRef Name=\\\"ID\\\" Ascending=\\\"TRUE\\\"/></OrderBy></Query>\
             <RowLimit Paged=\\\"TRUE\\\">1000</RowLimit></View>\"}}}}"
        )
    };
    let filter = |personal: u8, start: &str| {
        format!(
            "<Parameter TypeId=\"{{b92aeee2-c92c-4b67-abcc-024e471bc140}}\">\
             <Property Name=\"Filter\" Type=\"String\"></Property>\
             <Property Name=\"IncludeDetail\" Type=\"Boolean\">false</Property>\
             <Property Name=\"IncludePersonalSite\" Type=\"Enum\">{personal}</Property>\
             <Property Name=\"StartIndex\" Type=\"String\">{start}</Property>\
             <Property Name=\"Template\" Type=\"String\"></Property></Parameter>"
        )
    };
    assert_eq!(
        shown,
        [
            "https://graph.microsoft.com/v1.0/search/query {\"requests\":[{\"entityTypes\":\
             [\"driveItem\",\"listItem\",\"list\",\"site\"],\"from\":200,\"query\":\
             {\"queryString\":\"a \\\"b\\\"\"},\"size\":100}]}"
                .to_owned(),
            "https://graph.microsoft.com/v1.0/search/query {\"requests\":[{\"entityTypes\":\
             [\"driveItem\",\"listItem\",\"list\",\"site\"],\"from\":0,\"query\":\
             {\"queryString\":\"a\"},\"size\":200,\"sortProperties\":[{\"isDescending\":true,\
             \"name\":\"lastModifiedDateTime\"}]}]}"
                .to_owned(),
            format!(
                "{admin}/GetSitePropertiesByUrl {{\"includeDetail\":true,\"url\":\
                 \"https://contoso.sharepoint.com/sites/a\"}}"
            ),
            format!("{admin}/GetSiteAdministrators {{\"siteId\":\"{site}\"}}"),
            page("GetSitePropertiesFromSharePointByFilters", &filter(0, "0")),
            page(
                "GetSitePropertiesFromSharePointByFilters",
                &filter(1, "a|b&amp;&lt;&quot;&gt;")
            ),
            page(
                "GetDeletedSitePropertiesFromSharePoint",
                "<Parameter Type=\"String\">0</Parameter>"
            ),
            usage(""),
            usage("\"Paging\":\"Paged=TRUE&p_ID=5\","),
            format!("{admin}/GetSPListItemCount {{}}"),
            format!(
                "https://contoso-admin.sharepoint.com/_vti_bin/client.svc/ProcessQuery {}",
                serde_json::Value::String(
                    "<Request AddExpandoFieldTypeSuffix=\"true\" SchemaVersion=\"15.0.0.0\" \
                     LibraryVersion=\"16.0.0.0\" ApplicationName=\"spo\" \
                     xmlns=\"http://schemas.microsoft.com/sharepoint/clientquery/2009\"><Actions>\
                     <Method Name=\"GetFileVersionExpirationReportJobProgress\" Id=\"3\" \
                     ObjectPathId=\"1\"><Parameters><Parameter Type=\"String\">\
                     https://contoso.sharepoint.com/sites/a</Parameter><Parameter Type=\"String\">\
                     https://contoso.sharepoint.com/sites/a/Docs/r.csv</Parameter></Parameters>\
                     </Method></Actions><ObjectPaths><Constructor Id=\"1\" \
                     TypeId=\"{268004ae-ef6b-4e9b-8425-127220d84719}\" /></ObjectPaths></Request>"
                        .to_owned()
                )
            ),
            format!(
                "{admin}/GetFileVersionBatchDeleteJobProgress \
                 {{\"siteUrl\":\"https://contoso.sharepoint.com/sites/a\"}}"
            ),
            format!(
                "{admin}/GetFileVersionBatchDeleteJobProgressForLibrary {{\"listParams\":\
                 {{\"Title\":\"D\"}},\"siteUrl\":\"https://contoso.sharepoint.com/sites/a\"}}"
            ),
            format!(
                "{admin}/GetFileVersionPolicyForLibrary {{\"listParams\":\
                 {{\"Title\":\"D\"}},\"siteUrl\":\"https://contoso.sharepoint.com/sites/a\"}}"
            ),
            // It never asks to take an address that nobody has as a new guest.
            "https://contoso.sharepoint.com/sites/a%20b/_api/\
             SP.UI.ApplicationPages.ClientPeoplePickerWebServiceInterface\
             .clientPeoplePickerResolveUser {\"queryParams\":{\"AllUrlZones\":false,\
             \"AllowEmailAddresses\":false,\"AllowMultipleEntities\":false,\
             \"MaximumEntitySuggestions\":30,\"PrincipalSource\":15,\"PrincipalType\":15,\
             \"QueryString\":\"pat's.guest+x@fabrikam.example\"}}"
                .to_owned(),
        ]
    );
}

#[test]
fn the_writes_are_exactly_these() {
    let hosts = TenantHosts::parse("contoso.sharepoint.com").unwrap();
    let web = || Place {
        resource: Resource::Tenant,
        path: ServerRelativePath::from_decoded("/sites/a b").unwrap(),
    };
    let list = || ListRef::parse("00000000-0000-4000-8000-000000000071").unwrap();
    let restore = |whole| WriteRoute::Restore {
        web: web(),
        whole,
        id: uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000031").unwrap(),
    };
    let routes = [
        WriteRoute::CreateChild {
            drive: "D".into(),
            folder: "I".into(),
        },
        WriteRoute::UploadNew {
            drive: "D".into(),
            folder: "I".into(),
            name: "a b.pdf".into(),
        },
        WriteRoute::UploadVersion {
            drive: "D".into(),
            item: "I".into(),
        },
        WriteRoute::UpdateItem {
            drive: "D".into(),
            item: "I".into(),
        },
        WriteRoute::CopyItem {
            drive: "D".into(),
            item: "I".into(),
        },
        WriteRoute::DeleteItem {
            drive: "D".into(),
            item: "I".into(),
        },
        restore(true),
        restore(false),
        WriteRoute::CreateLink {
            drive: "D".into(),
            item: "I".into(),
        },
        WriteRoute::DeletePermission {
            drive: "D".into(),
            item: "I".into(),
            permission: "P/1".into(),
        },
        WriteRoute::AddMember {
            web: web(),
            group: 5,
        },
        WriteRoute::RemoveMember {
            web: web(),
            group: 5,
            member: 11,
        },
        WriteRoute::ChangeSecurity {
            web: web(),
            on: Securable::Web,
            path: ServerRelativePath::from_decoded("/sites/a b/D/x").unwrap(),
            change: SecurityChange::Grant {
                principal: 11,
                role: 2,
            },
        },
        WriteRoute::ChangeSecurity {
            web: web(),
            on: Securable::File,
            path: ServerRelativePath::from_decoded("/sites/a b/D/x").unwrap(),
            change: SecurityChange::Revoke {
                principal: 11,
                role: 2,
            },
        },
        WriteRoute::ChangeSecurity {
            web: web(),
            on: Securable::Folder,
            path: ServerRelativePath::from_decoded("/sites/a b/D/x").unwrap(),
            change: SecurityChange::Break,
        },
        WriteRoute::ChangeSecurity {
            web: web(),
            on: Securable::List,
            path: ServerRelativePath::from_decoded("/sites/a b/D/x").unwrap(),
            change: SecurityChange::Restore,
        },
        WriteRoute::CreateRow {
            web: web(),
            list: list(),
        },
        WriteRoute::ChangeRow {
            web: web(),
            list: list(),
            id: 7,
        },
        WriteRoute::RecycleRow {
            web: web(),
            list: list(),
            id: 7,
        },
        WriteRoute::EmptyBin { web: web() },
        WriteRoute::SetSiteAdmin,
        WriteRoute::ChangeUser {
            web: web(),
            user: 11,
        },
        WriteRoute::StartVersionReport,
        WriteRoute::StartTrim { library: false },
        WriteRoute::StartTrim { library: true },
        WriteRoute::SetVersionLimits,
        WriteRoute::CancelTrim { library: false },
        WriteRoute::CancelTrim { library: true },
        WriteRoute::ChangeSite {
            site: uuid::Uuid::nil(),
        },
        WriteRoute::CreateSite,
        WriteRoute::DeleteSite,
        WriteRoute::RestoreSite,
        WriteRoute::ChangeSettings,
        WriteRoute::GrantApp { site: "S/1".into() },
        WriteRoute::RevokeApp {
            site: "S/1".into(),
            grant: "G/1".into(),
        },
    ];
    // No wildcard arm: a new route does not compile until it is listed.
    for route in &routes {
        match route {
            WriteRoute::CreateChild { .. }
            | WriteRoute::UploadNew { .. }
            | WriteRoute::UploadVersion { .. }
            | WriteRoute::UpdateItem { .. }
            | WriteRoute::CopyItem { .. }
            | WriteRoute::DeleteItem { .. }
            | WriteRoute::Restore { .. }
            | WriteRoute::EmptyBin { .. }
            | WriteRoute::CreateLink { .. }
            | WriteRoute::DeletePermission { .. }
            | WriteRoute::AddMember { .. }
            | WriteRoute::RemoveMember { .. }
            | WriteRoute::ChangeSecurity { .. }
            | WriteRoute::CreateRow { .. }
            | WriteRoute::ChangeRow { .. }
            | WriteRoute::SetSiteAdmin
            | WriteRoute::ChangeUser { .. }
            | WriteRoute::StartVersionReport
            | WriteRoute::StartTrim { .. }
            | WriteRoute::SetVersionLimits
            | WriteRoute::CancelTrim { .. }
            | WriteRoute::ChangeSite { .. }
            | WriteRoute::CreateSite
            | WriteRoute::DeleteSite
            | WriteRoute::RestoreSite
            | WriteRoute::ChangeSettings
            | WriteRoute::GrantApp { .. }
            | WriteRoute::RevokeApp { .. }
            | WriteRoute::RecycleRow { .. } => {}
        }
    }
    let shown =
        routes.map(|route| format!("{} {}", route.method(), route.url(Some(&hosts)).unwrap()));
    assert_eq!(
        shown,
        [
            "POST https://graph.microsoft.com/v1.0/drives/D/items/I/children",
            "POST https://graph.microsoft.com/v1.0/drives/D/items/I:/a%20b.pdf:/createUploadSession",
            "POST https://graph.microsoft.com/v1.0/drives/D/items/I/createUploadSession",
            "PATCH https://graph.microsoft.com/v1.0/drives/D/items/I",
            "POST https://graph.microsoft.com/v1.0/drives/D/items/I/copy?@microsoft.graph.conflictBehavior=fail",
            "DELETE https://graph.microsoft.com/v1.0/drives/D/items/I",
            "POST https://contoso.sharepoint.com/sites/a%20b/_api/site/RecycleBin('00000000-0000-4000-8000-000000000031')/restore()",
            "POST https://contoso.sharepoint.com/sites/a%20b/_api/web/RecycleBin('00000000-0000-4000-8000-000000000031')/restore()",
            "POST https://graph.microsoft.com/v1.0/drives/D/items/I/createLink",
            "DELETE https://graph.microsoft.com/v1.0/drives/D/items/I/permissions/P%2F1",
            "POST https://contoso.sharepoint.com/sites/a%20b/_api/web/sitegroups(5)/users",
            "POST https://contoso.sharepoint.com/sites/a%20b/_api/web/sitegroups(5)/users/removebyid(11)",
            "POST https://contoso.sharepoint.com/sites/a%20b/_api/web/roleassignments/addroleassignment(principalid=11,roledefid=2)",
            "POST https://contoso.sharepoint.com/sites/a%20b/_api/web/GetFileByServerRelativePath(decodedUrl='%2Fsites%2Fa%20b%2FD%2Fx')/ListItemAllFields/roleassignments/removeroleassignment(principalid=11,roledefid=2)",
            "POST https://contoso.sharepoint.com/sites/a%20b/_api/web/GetFolderByServerRelativePath(decodedUrl='%2Fsites%2Fa%20b%2FD%2Fx')/ListItemAllFields/breakroleinheritance(copyroleassignments=true,clearsubscopes=false)",
            "POST https://contoso.sharepoint.com/sites/a%20b/_api/web/GetList('%2Fsites%2Fa%20b%2FD%2Fx')/resetroleinheritance()",
            "POST https://contoso.sharepoint.com/sites/a%20b/_api/web/lists(guid'00000000-0000-4000-8000-000000000071')/items",
            "PATCH https://contoso.sharepoint.com/sites/a%20b/_api/web/lists(guid'00000000-0000-4000-8000-000000000071')/items(7)",
            "POST https://contoso.sharepoint.com/sites/a%20b/_api/web/lists(guid'00000000-0000-4000-8000-000000000071')/items(7)/recycle()",
            "POST https://contoso.sharepoint.com/sites/a%20b/_api/site/RecycleBin/DeleteByIds",
            "POST https://contoso-admin.sharepoint.com/_vti_bin/client.svc/ProcessQuery",
            "PATCH https://contoso.sharepoint.com/sites/a%20b/_api/web/siteusers/getbyid(11)",
            "POST https://contoso-admin.sharepoint.com/_vti_bin/client.svc/ProcessQuery",
            "POST https://contoso-admin.sharepoint.com/_api/SPO.Tenant/NewFileVersionBatchDeleteJob",
            "POST https://contoso-admin.sharepoint.com/_api/SPO.Tenant/NewFileVersionBatchDeleteJobForLibrary",
            "POST https://contoso-admin.sharepoint.com/_api/SPO.Tenant/SetFileVersionPolicyForLibrary",
            "POST https://contoso-admin.sharepoint.com/_api/SPO.Tenant/RemoveFileVersionBatchDeleteJob",
            "POST https://contoso-admin.sharepoint.com/_api/SPO.Tenant/RemoveFileVersionBatchDeleteJobForLibrary",
            "PATCH https://contoso-admin.sharepoint.com/_api/SPO.Tenant/sites('00000000-0000-0000-0000-000000000000')",
            "POST https://contoso.sharepoint.com/_api/SPSiteManager/create",
            "POST https://contoso-admin.sharepoint.com/_api/SPO.Tenant/RemoveSite",
            "POST https://contoso-admin.sharepoint.com/_api/SPO.Tenant/RestoreDeletedSite",
            "PATCH https://graph.microsoft.com/v1.0/admin/sharepoint/settings",
            "POST https://graph.microsoft.com/v1.0/sites/S%2F1/permissions",
            "DELETE https://graph.microsoft.com/v1.0/sites/S%2F1/permissions/G%2F1",
        ]
    );
}

/// Only `safety.rs` approves, and only a command that plans a write can name
/// one.
#[test]
fn only_an_approved_plan_can_be_sent() {
    assert_eq!(files_with("ApprovedWrite("), ["safety.rs"]);
    let naming = files_with("WriteRoute::");
    assert_eq!(
        naming,
        [
            "commands/access_write.rs",
            "commands/admin_write.rs",
            "commands/app_grant.rs",
            "commands/delete.rs",
            "commands/empty_bin.rs",
            "commands/folder.rs",
            "commands/group_write.rs",
            "commands/link_revoke_listed.rs",
            "commands/link_write.rs",
            "commands/relocate.rs",
            "commands/restore.rs",
            "commands/row_write.rs",
            "commands/site_set_listed.rs",
            "commands/upload.rs",
            "commands/version_limit.rs",
            "commands/version_report.rs",
            "commands/version_trim.rs",
        ]
    );
    assert_eq!(files_with(".send(*write"), ["safety.rs"]);
    // Bytes go only to a session that an approved write opened.
    assert_eq!(files_with("upload_session("), ["http.rs", "safety.rs"]);
    assert_eq!(files_with("upload::send("), ["safety.rs"]);
    assert_eq!(files_with("UploadSession("), ["http.rs"]);
    assert_eq!(files_with("Monitor("), ["http.rs"]);
}
