# How SharePoint behaves

What `spo` relies on, and what has been seen. The first live session was on 28 December 2026. The
labels are those of [the specification](SPEC.md).

## Requests

| Purpose | Request | Label |
|---|---|---|
| Find the SharePoint host | Graph `GET /sites/root` | Observed |
| Search sites | Graph `GET /sites?search=…` | Observed |
| Every site, for an app | Graph `GET /sites/getAllSites` | Docs: for an app alone, with `Sites.Read.All`. Seen with `Sites.FullControl.All` |
| Search content | Graph `POST /search/query` | Observed |
| One site | Graph `GET /sites/{host}:{path}` | Observed |
| Libraries | Graph `GET /sites/{id}/drives` | Docs |
| A file, folder or library by its address | Graph `GET /shares/{id}/driveItem` | Observed for a file and a library |
| What is given on a library, its links among it, by its address | Graph `GET /shares/{id}/driveItem/permissions` | Observed, as an app: 200. For a list 400 `invalidRequest`. `/sites/{host}:{path}:/lists/{id}/drive/root/permissions` answers 400 "Url specified is invalid" |
| What is given on a file or folder, its links among it, by its row in the library | Graph `GET /sites/{host}:{path}:/lists/{id}/items/{row}/driveItem/permissions` | Observed for files and a folder, as an app: 200, with the links that `/drives/{id}/items/{id}/permissions` gives, the main link among them |
| A file by its path | Graph `GET /drives/{id}/root:/{path}` | Docs |
| What a folder holds under a name | Graph `GET /drives/{id}/items/{id}:/{name}` | Observed: 200, and 404 for a free name |
| Create a folder | Graph `POST /drives/{id}/items/{id}/children` | Observed: 201, with `fail` in the body, and the folder can be read at once |
| Start an upload | Graph `POST …/items/{id}:/{name}:/createUploadSession`, or `…/items/{id}/createUploadSession` with `If-Match` for a new version | Observed: 200 for both |
| Send a part, ask what is expected, cancel | `PUT`, `GET` and `DELETE` on the session's own address, without a token | Observed for `PUT`, with one part and with three. The others: Docs |
| One item, to see whether it is gone | Graph `GET /drives/{id}/items/{id}` | Observed: 404 right after its delete |
| Rename or move a file | Graph `PATCH /drives/{id}/items/{id}` with `name`, `parentReference.id` or both, and `If-Match` | 200 (Observed). Docs: 412 if it has changed, and not to another drive |
| Copy a file | Graph `POST /drives/{id}/items/{id}/copy?@microsoft.graph.conflictBehavior=fail` | 202, with a status address in `Location` (Observed) |
| How far a copy is | `GET` on that address, without a token | 200 and `status` `completed`, or `failed` with an `error` (Observed). Docs: `resourceId` |
| Delete a file or folder | Graph `DELETE /drives/{id}/items/{id}` with `If-Match` | Observed: 204, and it is in the recycle bin at once. 412 if it has changed: Docs |
| One entry of a recycle bin, and its restore | REST `GET` on `…/site/RecycleBin('{id}')` or `…/web/RecycleBin('{id}')`, and `POST` on the same with `/restore()` | Observed for the web's: 200. The `POST` needs `Content-Length: 0`, or it gets 411. The site collection's: only its refusal |
| Sharing links and direct permissions of an item | Graph `GET /drives/{id}/items/{id}/permissions` | Observed, but only by somebody who may not manage permissions |
| A group of the directory: its name, and whether it hides its members | Graph `GET /groups/{id}?$select=id,displayName,visibility` | Observed as an app, for a security group: 200. Observed as a person with `GroupMember.ReadBasic.All`, for a Microsoft 365 group: 200 with the name and `visibility` both `null` (one tenant, one sign-in). [Below](#who-is-in-a-group-of-the-directory) |
| Who is in such a group directly, and who owns it | Graph `GET /groups/{id}/members` and `/owners`, with `$select`, `$top=999`, `$count=true` and the header `ConsistencyLevel: eventual` | `/members`: Observed as an app, for a security group: 200 with these options. `/members` and `/owners` of a Microsoft 365 group: Observed as a person, 200 (one tenant, one sign-in) |
| One permission | Graph `GET /drives/{id}/items/{id}/permissions/{id}` | Docs. 404 once it is revoked (Observed) |
| Make a link | Graph `POST /drives/{id}/items/{id}/createLink` with `type`, `scope`, `retainInheritedPermissions` and `expirationDateTime` | Docs, and Observed for `organization`: 201, or 200 with an equal link that exists, which has the same id |
| Make a link for named people | The same request, with `scope` `users` and `recipients`, a list of `email` | Docs name `recipients` for the beta only. `cli-microsoft365` sends it to v1.0 (Community). Heeded there, for one person on one file (Observed, Q25). The documented way takes a second write, `POST /shares/{id}/permission/grant` |
| Revoke a link | Graph `DELETE /drives/{id}/items/{id}/permissions/{id}` | Docs, and Observed: 204. The link then gets 404 `itemNotFound`. In a browser (Observed, one tenant, a link for the organisation on a made-up file): the link's address then says that the link has been removed and offers no way to ask for access, also to somebody who can still open the file in another way; the plain address of the file still works for those who keep access, and offers "request access" to others |
| Children, versions, content | Graph `GET /drives/{id}/items/{id}/…` | Observed |
| Tenant settings | Graph `GET /admin/sharepoint/settings` | Docs |
| The tenant settings that the administration has, for a tenant administrator | REST `GET {admin}/_api/SPO.Tenant` | Observed: 200 |
| One site, for a tenant administrator | REST `POST {admin}/_api/SPO.Tenant/GetSitePropertiesByUrl` | Observed: 200. The answer also carries the site's defaults for sharing: `DefaultSharingLinkType`, `DefaultLinkPermission`, `DefaultLinkToExistingAccess`, `DefaultShareLinkScope`, `DefaultShareLinkRole`, `DefaultMainLinkScope` and `DisableCompanyWideSharingLinks` (Observed, in every recorded answer of `admin site get` and at work). `admin site get` shows those that came, without another request. The names of the values of the first two are Docs (Microsoft's page on `Set-SPOSite`: `None`, `Direct`, `Internal`, `AnonymousAccess`, and `None`, `View`, `Edit`); that they are numbered 0 to 3 and 0 to 2 in that order is Community (cli-microsoft365 reads them so), and Microsoft's page of the enumeration itself was not found. For the other four the same page names values (`Anyone`, `Organization`, `SpecificPeople`, `Uninitialized`; `None`, `View`, `Edit`, `Review`, `RestrictedView`; `OnlyPeopleAdded`, `Organization`, `Anyone`; `Disabled`, `NotDisabled`, `Unknown`) and no numbers, so `spo` prints the number as SharePoint sent it. Observed with meaning unknown: `DefaultMainLinkScope` 1 and `DisableCompanyWideSharingLinks` 2 on more than one site at work, and the same two beside `DefaultShareLinkScope` -1 on sites of the test tenant, where other sites had 0 for all three |
| Its administrators, for a tenant administrator | REST `POST {admin}/_api/SPO.Tenant/GetSiteAdministrators` | Observed: 200 |
| The sites, and the deleted sites, for a tenant administrator | CSOM `POST {admin}/_vti_bin/client.svc/ProcessQuery`, for `GetSitePropertiesFromSharePointByFilters` and `GetDeletedSitePropertiesFromSharePoint` | Observed: 200 |
| When the sites were last used | REST `POST {admin}/_api/SPO.Tenant/RenderAdminListData`, and `…/GetSPListItemCount` for how many it has | Observed: 200 |
| The storage of the tenant | REST `GET {admin}/_api/StorageQuotas()?api-version=1.3.2` | Observed: 200 |
| The web that holds an address | REST `GET /_api/SP.Web.GetWebUrlFromPageUrl`, and after a 403 the same below the site collection | Community; the second Observed for an app with `Sites.Selected`, which gets 403 at the tenant's first site |
| A web, its site collection, you | REST `GET {web}/_api/web`, `/_api/site`, `/_api/web/currentuser` | Observed |
| Your permissions | REST `GET …/EffectiveBasePermissions` | Observed on a site |
| Who was given what on a site, file, folder or list | REST `GET …/RoleAssignments?$expand=Member,RoleDefinitionBindings` | Observed: 200 with full control, on a OneDrive, its library and files, where `access show` named the same people with the same roles as the page for permissions in a browser, and for links the same people as Graph; 403 to an ordinary member, on a site, a library and a file |
| Where permissions are defined | REST `GET …/FirstUniqueAncestorSecurableObject` | Community |
| Lists of a web | REST `GET {web}/_api/web/lists` | Observed |
| One list | REST `GET …/lists/getbytitle('…')`, `…/lists(guid'…')` | Observed |
| Columns, rows | REST `GET …/lists(guid'…')/fields`, `…/items` | Observed |
| One row | REST `GET …/lists(guid'…')/items(<id>)` | Observed, with the list by its title |
| Its version | The `ETag` header of that answer, or `odata.etag` in it | One of them is there (Observed). Without either, `item set` and `item delete` send nothing |
| Create a row | REST `POST …/lists(guid'…')/items` with the columns as JSON | Observed, without the type of the row in the body: 201 |
| Change a row | REST `PATCH …/items(<id>)` with `If-Match` | Observed: 204, and 412 `-1` if the row has changed |
| Recycle a row | REST `POST …/items(<id>)/recycle()`, which answers the entry's id | Observed: 200. Nothing says that it obeys `If-Match`, so none is sent |
| Delete entries of a recycle bin for good | REST `POST {web}/_api/site/RecycleBin/DeleteByIds` with `{"ids":[…]}` | Observed: 200, `{"odata.null":true}`, for an app with full control. See "Recycle bin" |
| Recycle bin of a site collection, of a web | REST `GET {web}/_api/site/RecycleBin`, `{web}/_api/web/RecycleBin` | Observed for both. The site collection's: refused to a sign-in that is not an administrator, and sent whole to an app with full control and to an administrator (Observed). The properties are in Microsoft's CSOM reference (Docs) |
| Administrators of a site | REST `GET …/web/siteusers?$filter=IsSiteAdmin eq true` | Observed, for an app too |
| SharePoint groups, one group, its members | REST `GET …/web/sitegroups`, `…/sitegroups(<id>)`, `…/sitegroups/getbyname('…')`, `…/sitegroups(<id>)/users` | Observed |
| The rows that a site's list of users and groups has for the groups of sharing links | REST `GET …/web/siteuserinfolist/items` with `$select=Id,Title,Created,Author/Title,Author/Name,Author/EMail`, `$expand=Author` and `$filter=startswith(Title,'SharingLinks.')` | Docs: `SiteUserInfoList` of a web is "the UserInfo list of the site collection that contains the Web site", an `SP.List`, at `…/_api/Web/SiteUserInfoList` (Webs REST API reference). Community: the Python client has it as a list of the web. Observed, as an app with full control on a tenant made for tests, 30 December 2026: 200 at the first request, with all of these fields. Observed before that, by a site administrator on two sites, with `item list` and the list's title: the rows, the filter and `Author/Title` |
| Where the file or the folder with an id is | REST `GET …/web/GetFileById('<id>')` and `…/web/GetFolderById('<id>')`, each with `$select=ServerRelativeUrl` | The first: as for a document id, above. The second: Community (cli-microsoft365 asks so). That the id in the name of a link's group is this id is an Assumption |
| Add somebody to a group | REST `POST …/sitegroups(<id>)/users` with `LoginName` | Community. Observed: 201 |
| Remove somebody from a group | REST `POST …/sitegroups(<id>)/users/removebyid(<id>)` | Community. Observed: 200 |
| One member of a group, to see whether they are gone | REST `GET …/sitegroups(<id>)/users/getbyid(<user id>)` | Observed, as an app, 30 December 2026, and for a member that the group no longer has also as a tenant administrator who is a person, the same day: a member that the group does not have, and a number that the site has for nobody, get 404 with `-1, Microsoft.SharePoint.Client.ResourceNotFoundException`. A group that is not there gets another code, `-2146232832` (Observed, below), so the two are told apart. Docs: the address, in the reference for users, groups and roles of SharePoint 2013, which names SharePoint Online. Not seen as a person (Assumption: the same) |
| The roles of a site | REST `GET …/web/roledefinitions` | Community |
| Whether the site knows somebody | REST `GET …/web/siteusers?$filter=LoginName eq '…'` | Observed: 200, with an empty list for somebody it does not know |
| Give a role, or take it away | REST `POST …/roleassignments/addroleassignment(principalid=…,roledefid=…)` and `removeroleassignment(…)` on a site, list, folder, file or row | Docs for a list, Community for the rest. Observed: 200, on two lists and on rows, for a Microsoft 365 group and a SharePoint group. A row is a file with a path such as `/sites/a/Lists/b/91_.000` |
| What one person or group was given, to see whether a role is gone | REST `GET …/RoleAssignments/getbyprincipalid(<id>)?$expand=Member,RoleDefinitionBindings`, on a site, list, folder, file or row | Observed, as an app, 30 December 2026, on the web, a library, a list and a row: a principal to whom nothing is given, and a number that stands for nobody, get 404 with `-1, System.ArgumentException`. With other roles left it answers 200 with them (Observed, on a folder). Docs: the address on a web. Not seen: on a file, and as a person (Assumption: the same). What it answers when the folder, file or row itself is gone was not tried (Assumption: a 404 with another code) |
| Break inheritance, or restore it | REST `POST …/breakroleinheritance(copyroleassignments=true,clearsubscopes=false)` and `resetroleinheritance()` | Docs for a list, Community for the rest. Observed: 200, for a list, library, folder, file and row |
| Take away an administrator whose account is gone | `PATCH {site}/_api/web/siteusers/getbyid({id})` with `{"IsSiteAdmin":false}`, no `If-Match` | Observed: 204 without a body, for an app and a deleted security group. A read of the same address then gave `IsSiteAdmin: false`. For a person who was deleted, from a browser: the same (Observed). An account that is only disabled gets the same `PersonNotFound` from the administration, and can be taken away in the same way (Observed) |
| One of the people of a site, to see whether they are still an administrator | REST `GET {site}/_api/web/siteusers/getbyid({id})` | Observed, as an app: 200 with `IsSiteAdmin: false` for a former administrator, and 404 with `-1, Microsoft.SharePoint.Client.ResourceNotFoundException` for a number that the site has for nobody. Docs: the address. What a site that is gone answers there was not tried, so that code is not known to tell the two apart (Assumption: it does). Not seen as a person |
| Whoever has a login name at a site, to see whether they are still an administrator | REST `GET …/web/siteusers?$filter=LoginName eq '…'`, as above | Observed: 200, with `IsSiteAdmin` in each entry. An empty list proves nothing, because it has no total |
| Make somebody a site's administrator, or no longer one | CSOM `Tenant.SetSiteAdmin`, as XML to `-admin/_vti_bin/client.svc/ProcessQuery` | Observed: always 200. `ErrorInfo` in the answer is null, or has a code |
| Change a site | REST `PATCH -admin/_api/SPO.Tenant/sites('<id>')` | Observed: 204 |
| Make a site | REST `POST /_api/SPSiteManager/create` | Docs, Observed: 200, with `SiteStatus` 2 for made and 3 for not made |
| Delete a site, or restore it | REST `POST -admin/_api/SPO.Tenant/RemoveSite` and `RestoreDeletedSite`, with `siteUrl` | Community, Observed: 200, with `IsComplete` |
| Change settings of the tenant | Graph `PATCH /admin/sharepoint/settings` | Docs, Observed: 200 |
| List the old versions of a site | CSOM `Tenant.NewFileVersionExpirationReportJob(site, file)` and `GetFileVersionExpirationReportJobProgress(site, file)`, as XML to `-admin/_vti_bin/client.svc/ProcessQuery` | Observed: always 200, with `ErrorInfo` |
| How many old versions a library keeps | REST `POST -admin/_api/SPO.Tenant/GetFileVersionPolicyForLibrary` and `SetFileVersionPolicyForLibrary` with `siteUrl`, `listParams` and `versionPolicyParams` | Observed: 200 |
| Delete old versions for good | REST `POST -admin/_api/SPO.Tenant/NewFileVersionBatchDeleteJob`, `GetFileVersionBatchDeleteJobProgress` and `RemoveFileVersionBatchDeleteJob`, and the same with `ForLibrary` and `listParams` | Observed: 200 |
| Apps with a role on a site | Graph `GET`, `POST /sites/<id>/permissions` and `DELETE …/<permission>` | Docs, Observed: 200, 201, 204 |
| One of those roles, to see whether it is gone | Graph `GET /sites/<id>/permissions/<permission>` | Observed, as an app with `Sites.FullControl.All`, 30 December 2026: 404 with the code `itemNotFound` for a permission that is gone. Docs: for an app, and "not supported" for a person. Observed all the same, as a tenant administrator who is a person, the same day: the same 404 with `itemNotFound` |

`tests/routes.rs` holds the exact addresses.

The two APIs want different `Accept` headers (Observed). Graph answers 400 `BadRequest` to
`application/json;odata=nometadata` and accepts `application/json`. SharePoint REST uses the first form
to leave out the metadata it otherwise adds to every object (Docs).

## The administration's own interface

- Microsoft does not document `SPO.Tenant` on the `-admin` host. Both existing clients read a site's
  properties and administrators through it with a `POST` that changes nothing (Community).
- It needs no form digest from a signed-in person (Observed).
- A plain `GET` of `SPO.Tenant` answers with settings of the tenant in one object, more than 300 of them
  (Observed, in one tenant). cli-microsoft365 reads them through CSOM (Community), and whether that sends any
  that REST does not is not known, so `complete` is `null`. The names are not Graph's, and many choices are numbers. `spo` shows them as
  they come. An answer without `SharingCapability` and `StorageQuota` is an error, because a tenant is
  expected to have both (Assumption).
- Assumption: `includeDetail` true fills in more of the properties.
- `GET {admin}/_api/StorageQuotas()?api-version=1.3.2` has the storage of the tenant in megabytes, with one entry in `value` for
  the one region that was seen. Without `api-version` it is a 404 (Observed). The admin center asks for that version. That a
  tenant with several regions has an entry for each, with the same `TenantStorageMB`, is an Assumption, and so is that the parts
  for holds lie inside `GeoUsedStorageMB`. No count came with the answer (Observed), so `admin storage` says
  `complete: null` with a note.
- A site has `VersionSize` and `VersionCount`, in the list too, even when `IncludeDetail` is false. `VersionSize` is in bytes: for
  a file with one old version of 150 MiB it was 157,286,411, and the tenant's `GeoUsedVersionSizeStorageMB` was 150 (Observed).
  A Global Reader is sent the same (Observed).
- `VersionSize` and `StorageUsage` are counted apart: at least one site of a large tenant had several times more in versions than
  in use (Observed). So `spo` works out no share of one in the other.
- The admin center has a list of its own, `RenderAdminListData`, with `LastActivityOn`, `NumOfFiles.` and `PageViews.` (the name with a
  dot has the plain number) and two properties for owners. It takes a token without a digest (Observed). For the next page,
  `Paging` is what `NextHref` gave **without its `?`**: with it, the first page comes again and nothing says so (Observed).
  A page without `NextHref` is the last. `GetSPListItemCount` gives the number of entries.
- That list holds deleted sites too, lacks a new site for an hour or more, and lacks sites of some system templates. In a new
  tenant every activity was empty (Observed). In one of years, the dates went back years, while `LastContentModifiedDate` of
  nearly every site was in the last weeks (Observed). A filled `LastActivityOn` has
  the form `2026-12-29T05:41:06Z`, and was missing for a good part of the active sites (Observed, in a large tenant). Another
  form is said, and the command exits 4.
- In a large tenant the list had every site of the admin center's own list, and a few dozen of system templates besides,
  such as `RedirectSite#0` and `POINTPUBLISHINGHUB#0`. It came whole in more than one page (Observed, for a SharePoint
  Administrator).
- **The lists of sites are read over the older client protocol, CSOM.** REST has the same two functions, and answered with
  `value` alone and nothing about another page. In a large tenant that list ended at the same site every time, and hundreds of
  sites were missing without a sign (Observed). `spo` used REST up to `0.1.0-rc.9`.
- The CSOM answer has `NextStartIndexFromSharePoint`. It is `null` when there is no more, and
  otherwise the text to send as `StartIndex` for the next page (Observed, in a large tenant). The first page starts at `0`. Any other text that
  the service did not give is refused: over REST with HTTP 500, over CSOM with HTTP 200 and `ErrorCode` `-2147024809` (Observed).
- The service walks a stretch of the sites and then leaves out what the filter does not want, so a page can be short or empty
  with more behind it (Derived: over REST a filter gave exactly the matching sites of the page without one). So only `null`
  ends the list for `spo`. If the field is missing, a page fails, or a page comes a second time, the command exits 4.
- CSOM writes a GUID as `/Guid(…)/` and a time as `/Date(…)/` with milliseconds since 1970. When a site was deleted comes as
  `/Date(2026,11,29,7,29,55,927)/`: a time without a zone, its month counted from 0. `/Date(1,0,1,0,0,0,0)/` stands for
  none (Observed). It is a refusal with HTTP 200 when `ErrorInfo` of the first element is not `null` (Observed). Such an
  `ErrorInfo` has `TraceCorrelationId`, the id of the request (Observed, in `tests/recordings/person.json`; Docs: MS-CSOM). `spo` shows
  it as the correlation id when no header names one. Whether the header `SPRequestGuid` comes with such a refusal is not known:
  the recordings keep neither that header nor Graph's `request-id` (`tests/live/addon.py`), so a recorded error has
  `correlationId` only where the body names the id.
- With `IncludePersonalSite` 1 the answer has OneDrive sites too. One page of it held fewer of the ordinary sites (Observed, in
  one tenant, over REST). `--with-onedrive` still asks for both lists, unless `--template` names ordinary sites, and joins them
  by the id or the address of the site. If the longer one lacks an ordinary site, the command says so and exits 4. A site
  that is deleted between the two requests has the same effect.
- The list has no owner for the site of a Microsoft 365 group. The administration allows few requests: asking for one site
  after another was answered with 429 after some minutes, with a `Retry-After` between 5 seconds and more than two minutes
  (Observed).
- **Writes, Observed in one tenant, by an app with full control:**
  - **The list of old versions** (Observed, for an app and for a person). SharePoint makes the CSV file at once, with headings
    alone, and fills it in the background: in minutes on a small site, and on a large one it was unfinished after half an hour,
    with rows that can already be read. The state is JSON inside a text: `no_report_found`, `in_progress`, `completed`, or
    `failed` with `error_message`. The site's own `StartFileVersionExpirationReport` refuses an app, so `spo` uses the one of
    the administration. A second report into the same file is refused with `-2146232832`, a folder that is missing with
    `PathNotFoundException`, and a file in another site with `SiteId mismatch`; none of them changed anything. The file gets
    permissions of its own: only the administrators of the site were on it. Microsoft still advises a folder that few people can
    open, and says that deleting the file ends the work (Docs).
  - **The columns of that file** (Observed). `.Compact` in a heading means that an empty cell repeats the one above. The
    current version of a file is not in it. `SnapshotDate` is when a version became an old one.
    `AutomaticPolicyExpirationDate` is when Microsoft's automatic limits would delete it, and empty if never (Assumption).
  - **Version limits of a library** (Observed, for an app, on made-up files). A lower limit deletes nothing by itself: 90 seconds
    later all 11 old versions of a file were there. The next save of the file left the newest 5, for a limit of 5. With 59 old
    versions the saves left 39, 19 and 5: each deletes about 20 (Docs say the same). The deleted ones were in no recycle bin, and
    a higher limit did not bring them back. `VersionPolicyFileTypeOverride` has other limits for types of files, such as 30 for
    `pst`; a change of the library's limit leaves them. They win over it: with 40 for the library, 45 saves
    left 40 old versions of a `.txt` and 30 of a `.pst`. A limit for drafts
    was accepted for a library without drafts, and not kept. The answer names no id of the library, so one that is deleted and
    made again with the same title and address is not noticed. A request without `MajorWithMinorVersionsLimit` sets it to 0,
    and so does a change to the automatic limits. The number goes from 1 to 50000, else HTTP 500; less than 30 days gives 400.
    So do a library without versioning, a title that no library has, and a list that is not a library. Both 0 for the number means
    no limit (Assumption; seen in Site Pages). That a limit of the tenant or the site is only for libraries
    made later is Docs too, and Observed: with other limits in the tenant, no existing library followed them. That an end in days is only for new versions is from Microsoft's documentation (Docs).
    `PATCH SPO.Tenant/sites('{id}')` with `MajorVersionLimit` and the like gave 204 and changed nothing, so `spo` has no command for
    the limits of a site.
  - **Deleting old versions** (Observed, for an app, on made-up files). `BatchDeleteMode` is 0 for age, 1 for a number and 2 for
    the automatic limits. For a number `MajorWithMinorVersionsLimit` has to be 0 or more, and `MajorVersionLimit` 1 or more; the
    current version is not counted and stays. With 0 for `MajorWithMinorVersionsLimit` drafts have no limit of their own: of 0.1,
    1.0, 1.1, 2.0, 2.1, 3.0, 3.1, 4.0, 4.1 and the current 4.2, a limit of 2 deleted 0.1 and 1.0. With 1 it deleted 1.1, 2.1 and
    3.1 as well. Less than 30 days is refused with HTTP 400. A library that does not exist gives
    400, and a second deletion in the same place 500; none of them changed anything. A deletion for a site and one for a library
    are apart: neither shows in the state of the other, and both can wait at once. The state is `NoRequestFound`, `New`, then
    `CompleteSuccess`; a small library took from half a minute to two and a half. A deletion that was cancelled before it began
    deleted nothing, and the state is `NoRequestFound` again. For a site the state is JSON inside a text, with all numbers as
    texts and dates as `12/29/2026 17:34:39`. Not seen: a state for failure, and what a hold does, for
    which the tenant made for tests has no licence.
  - **A large deletion by age** (Observed, once, in another tenant). It took more than an hour: `New` for some minutes,
    then `InProgress`, then `CompleteSuccess`. The numbers rose in steps of thousands, with pauses of up to ten minutes, and the
    number of versions was final some minutes before the state was. The site's own storage fell sooner than the numbers rose. The
    storage of the whole tenant had not changed five minutes after the end. The age counts from when a version was replaced, not
    from when it was saved (Derived): a count of the report by `SnapshotDate` was very close to what was deleted, and one
    by `LastModifiedDate` was further off. So a forecast from the report is close, but not exact.
  - Deleting by age also deletes every version from before 2023, whatever the number of days (Docs).
  - `SetSiteAdmin` changes one person. Doing it twice is a success both times. Codes in `ErrorInfo`: `-2130575276` for a
    person who does not exist, `-2147024684` on a read-only site, `-2147024894` if there is no such site. REST has no such function
    (404). It has `SetSiteSecondaryAdministrators`, which replaces everybody but the owner, and for a name that it does
    not know answered 200 and dropped the others.
  - `PATCH …/sites('<id>')` can be read back at once. `Status` is `Updating` for some seconds after a lock, and another change is
    answered with 503 until it is `Active`. Storage limits are text: a number is a 400. They are accepted and change
    nothing while `isSitesStorageLimitAutomatic` is true. More sharing than the tenant allows: 500 `-2147213156`.
    A lock that does not exist: 500. A property that does not exist: 400.
  - `SPSiteManager/create` answers 200 with the id of the site that is there if the address is taken, and with
    `SiteStatus` 3 and no id if a deleted site has it.
  - `RemoveSite` on a closed site: 500 `-2130575247`; on a read-only one: 403 `-2147024891`; if there is none: 404 `-2147024894`. A deleted site is
    in the list of deleted sites at once, with 92 days left. `GetDeletedSitePropertiesByUrl` answers 500 `-1` if there is
    none, which can mean anything, so `spo` asks for the list.
  - `RestoreDeletedSite` brings back the same id. A second time: 400 `-2147024809`.
  - Graph's settings answered 200 and 403 by turns for some minutes after the app was given
    `SharePointTenantSettings.ReadWrite.All`.
  - Graph takes `read`, `write`, `manage` and `fullcontrol` as roles of an app, and gives the same words back.
- For an app, `admin site list` without `--template`, `--sort`, `--usage` or `--inactive-days` asks Graph's `getAllSites`. It is refused to a
  person (Docs). The next page may be named `oneDrive.getAllSites`, which `spo` takes for the same list. A site comes
  without template, owner, storage or lock. `isPersonalSite` marks a OneDrive, and
  OneDrive sites are in the list (Observed). New sites come late: some minutes after they were made,
  most were not in the list, and a few minutes later they were (Observed). Microsoft does not say whether subsites are in
  it. So `complete` stays null. With one of those options an app asks the administration, like a person, which needs full
  control of all sites. What `Sites.Selected` gets is not documented either (Q26).
- An app with `Sites.FullControl.All` can let another app use a single list: `POST /sites/{id}/lists/{id}/permissions` answers 201,
  and deleting the permission 204. The list then has permissions of its own, and keeps them when the grant is gone. The other app
  got 403 for that list with `Sites.Selected` alone (Observed): it needs
  `Lists.SelectedOperations.Selected` ([Docs](https://learn.microsoft.com/en-us/graph/permissions-selected-overview)).

### A site's settings for sharing links

`admin site set` changes four of them with the same `PATCH SPO.Tenant/sites('{id}')` as the rest, and reads them
back from `GetSitePropertiesByUrl`, which has them without being asked (Observed). A plan and a result name each as
`admin site get --json` does in `sharingDefaults`, and show the number with Microsoft's name for it in brackets. All four were
changed by `spo` on a tenant made for tests, as an app, on 30 December 2026 (Observed, Q30).

| Option | Property | Values, and where each is from |
|---|---|---|
| `--default-link-type` | `DefaultSharingLinkType` | `none` 0, `people` 1, `organization` 2, `anyone` 3. The names are Microsoft's `None`, `Direct`, `Internal` and `AnonymousAccess` for [`Set-SPOSite -DefaultSharingLinkType`](https://learn.microsoft.com/en-us/powershell/module/microsoft.online.sharepoint.powershell/set-sposite) (Docs), where `None` is "respect the organization default". The numbers are the places in the list that cli-microsoft365 sends for the tenant's setting of the same type (Community, `tenant-settings-set.ts`), so for a site they are Derived. 0 and 3 were seen on sites (Observed), without proof of what 3 stands for |
| `--default-link-permission` | `DefaultLinkPermission` | `none` 0, `view` 1, `edit` 2. Names: `-DefaultLinkPermission None`, `View`, `Edit` (Docs). Numbers: cli-microsoft365, as above (Community; Derived for a site). 0 was seen (Observed) |
| `--default-link-existing-access` | `DefaultLinkToExistingAccess` | `on` true, `off` false. Docs: when true, "the DefaultSharingLinkType will be overriden and the default sharing link will be a People with Existing Access link (which does not modify permissions)". `false` was seen (Observed) |
| `--company-wide-links` | `DisableCompanyWideSharingLinks` | `disabled` 1, `enabled` 2; a site can also have 0, which `spo` shows as `0 (Unknown)`. Names: `-DisableCompanyWideSharingLinks Disabled`, `NotDisabled`, and `Unknown`, "not settable" (Docs). Numbers: PnP Core's documentation of `CompanyWideSharingLinksPolicy` has Unknown 0 ("internally used"), Disabled 1, NotDisabled 2 (Community). 0 and 2 were seen on sites (Observed). What 0 means for the people of a site is not known |

- Observed, as an app with full control: the `PATCH` took the numbers and the flag in JSON, two properties in one
  request and all four in one request, and answered 204. The type went from 0 to 2 with the permission from 0 to 1;
  the link to existing access from false to true with `DisableCompanyWideSharingLinks` from 2 to 1; and all four
  back to 0, 0, false and 2. Not tried: one of them beside `SharingCapability`, the lock or a storage limit, and a
  person's sign-in. A refusal is shown with SharePoint's code, and nothing is then said to have changed.
- Observed, the same runs: the answer of `GetSitePropertiesByUrl` had every new value at once, and each run was
  `verified`. That it always does is an Assumption: a storage limit can come late or never. So a value that is
  still the old one is `different`, exit 4, and the run says to look with `admin site get` before the command is
  given again: it sends nothing once the site is as asked. A setting that was sent and that the answer afterwards
  leaves out, has as `null` or has in a form that cannot be read is `unverified`, exit 4: that is not known, and is
  not called different.
- Observed, the same runs: `DefaultShareLinkScope` (-1), `DefaultShareLinkRole` (0) and `DefaultMainLinkScope` (1)
  did not move when the four were changed.
- Not seen: what the numbers mean in the sharing window. That 2 for the type offers a link for the organisation
  there, and so on, is still Docs for the names and Community for the numbers.
- A site that has 0 for `DisableCompanyWideSharingLinks` cannot be given 0 again (Docs: Unknown is "not settable").
  Whether 0 means the same for the people of a site as 2 is not known, so the plan offers no command to undo a
  change from 0, and says so. PnP Core says of NotDisabled that links "may be enabled in some of the webs", so
  `enabled` is said to stop the site forbidding them, and not to promise that people can make them (Community).
- The digest of a plan that changes one of the four covers what the site has for all seven properties above and
  for `SharingCapability`, changed or not, because the warnings of the plan rest on them. The last read before the
  request compares the same: if somebody changed one of them meanwhile, nothing is sent.
- Not set by `spo`, because Microsoft gives their names and no source gives their numbers: `DefaultShareLinkScope`
  (`Anyone`, `Organization`, `SpecificPeople`, `Uninitialized`), which Microsoft says replaces
  `DefaultSharingLinkType`; `DefaultShareLinkRole` (`None`, `View`, `Edit`, `Review`, `RestrictedView`), which
  replaces `DefaultLinkPermission`; and `DefaultMainLinkScope` (`OnlyPeopleAdded`, `Organization`, `Anyone`), all
  Docs. Seen on sites: -1 and 0 for the scope, 0 for the role, 0 and 1 for the main link (Observed), without their
  meaning. Which of an old and a new setting SharePoint follows when both are set is not known. The plan shows
  what the site has for the new one, and `before.sharingDefaults` and `after.sharingDefaults` in `--json` have all
  of them as they came, as `admin site get` does.
- Docs: a default is what the sharing window has selected, and people can choose another kind that the site allows.
  What SharePoint offers first when the default is a kind that the site or the tenant does not allow is not
  documented for these properties; for `DefaultMainLinkScope` Microsoft says that it falls back to the next most
  restrictive one. The plan warns when the site's own `sharing` does not allow links for anyone, or when links for
  the organisation are disabled in it.
- Docs ([Limit sharing in Microsoft 365](https://learn.microsoft.com/en-us/microsoft-365/solutions/microsoft-365-limit-sharing)): with links for the organisation disabled, "people sharing files
  in the site may need to use Specific people links, which can be shared with a maximum of 50 people". Microsoft
  does not say what happens to such links that exist.
- Observed at work: with the setting at 1, links for the organisation that exist stop working within a minute for people
  who have no other access. Observed as an app on the tenant made for tests: `createLink` with the scope `organization`
  then answers 403 with `sharingDisabled`, for a link that exists as well; Graph goes on listing the links that exist,
  with their addresses, so a report can show links that do not work; and after the way back to 2 they have the same ids and
  `createLink` answers again. **Not known:** whether an old link then opens again for somebody who has no other access,
  and whether somebody who used one before keeps access. The plan says the first.

## Search

- Files, folders, rows, lists and sites can be asked for together, one search in a request, and 200
  results are a reasonable page (Docs). Microsoft gives the most as 500 on one page and 1,000 on
  another.
- The next page is asked for by position, and the order changes in between (Observed). A later page
  repeated results of an earlier one, so others were never sent. `total` changed on the way too. The
  same query gave another number of different results a minute later.
- With `sortProperties` by `lastModifiedDateTime`, the same search gave no result twice, and as many as
  Graph's `total`; a larger one gave none twice over 50 pages (Observed). Assumption: that order always
  holds.
- **On a tenant one day old, the same search found 20 results without `sortProperties` and none with them,** with
  `total` 0 and `moreResultsAvailable` false, every time (Observed). Nothing in the answer says so. So `search` asks
  for the first page without them. Only if there is more does it start again in that order, unless `--limit` keeps it to
  one page. It exits 4 when Graph's highest `total` is above the number of different results, unless `--limit` cut the
  search short.
- In a tenant that people work in, two searches of one site with thousands of results both held every result of the first
  page by best match. Graph's `total` was about 5 percent above the number of different results, so `search` exited 4
  (Observed). Assumption: Graph counts duplicates that it does not send.
- A row has an address and no name in the answer (Observed).
- `GET /sites?search=` can be empty while the content search finds the same sites: so it was on that new tenant, for `*`
  and for a word in their titles (Observed).
- For an app with `Sites.Selected`, the search answers 403 for files, rows and sites, and names the permissions that it wants:
  `Sites.Read.All` or `Sites.ReadWrite.All`, and for files the `Files` ones too. A grant on a site changes nothing (Observed). An
  app with `Sites.FullControl.All` alone got 401 without a body, with a region and without one (Observed).
- Graph can correct the spelling of a query that finds nothing (Docs). `search` does not ask for it,
  and exits 4 if an answer says that it was done.

## Lists and libraries with a rule of their own

A list or library can have a validation formula. What SharePoint does when that says no (Observed, all on a tenant made
for tests):

- **A row** is refused with HTTP 500 and the code `-2130575162`, and nothing is saved. So it is an error, exit 1.
- **An upload** through a session is refused at its last part with HTTP 500 and `generalException`. The cause,
  `tP_E_VALIDATION_ITEM_FAILED`, is two layers down in `innerError`. An empty file stays behind. So it is `unverified`, exit 4.
- **A copy** ended in one of two ways. For a person: HTTP 500 with that same code, and the copy was there, whole. For an
  app: 202, and then the status `failed` with the inner code `v_listdatavalidatioN_MOVECOPY_NOTSUPPORTED`, and nothing
  was there. Whether the kind of sign-in is what makes the difference is not known.

Other things that a copy meets are refused at once, before it begins: a name that is taken (409), a path that is too long
(400), and characters that are not allowed (400). A copy of 25 MiB between two sites was completed before the deletion of its
new folder could stop it, and its status was `completed` although the folder was gone. So `spo` always looks at the new place.

## Lists and rows

All Observed:

- `/lists` sends every list at once. With `$top` it sends that many and **no link to the rest**, so
  `spo` does not send `$top` there.
- `/items` pages with `odata.nextLink`. The link has SharePoint's own spelling of the
  site, whatever letter case was asked for, and the quotes as `%27`. It keeps `$filter`, with a space
  as `+`. `spo` does not follow a link without it.
- `ItemCount` counts folders, and `/items` sends them too.
- **Rows that the caller may not see are left out without a word.** A library with thousands of rows
  answered 200 with none. Only `ItemCount`, which counts them all, shows it.
- A column that can hold several values, once expanded, is an array.
- In one list, a person and a lookup were written as an id, under the column's name with `Id` after it, and
  several as an array of ids. A link was `Url` and `Description`, and several choices an array of texts. All
  were read back in the same form.
- `null` emptied a person, a lookup and a link, and an empty array the columns of several values. Read back,
  several people and several choices were then `null`, and several lookups an empty array.
- A guest was written into a person column, alone and beside somebody else, by the login name that the site has for
  them (`…#ext#@…`). Their own address finds nobody.
- A new row without a required person and a required lookup was stored all the same; with both it was `verified`.
- `LookupList` and `LookupField` of a lookup column come with `$select`, the list as an id in braces. A person
  column has them too.
- A column whose internal name starts with `_` has `OData_` before it in a row, in `$select` and in
  `$filter`: `_UIVersionString` is `OData__UIVersionString`. The other form gets 400.
  `EntityPropertyName` of the column is the name to use.
- Without `$select`, a row lacks some computed columns, a file's name (`FileLeafRef`) and path
  (`FileRef`) among them. `$select=*,FileLeafRef,FileRef` adds them.
- `/_api` under a path that is not a site, such as a library's, answers 404. It does not answer for
  the site above.
- `HasUniqueRoleAssignments` comes for a row when it is asked for, also to somebody who is not an
  administrator of the site. For a list and a web too (Community).
- A row's `Id` is a number, and the same number comes again as `ID`.

| Mistake | Answer |
|---|---|
| `$filter` on a column that does not exist | 500, `-2146232832, Microsoft.SharePoint.SPException` |
| `$select` of a column that does not exist | 400, `-1, Microsoft.SharePoint.SPException` |
| A filter that cannot be read | 400, `-1, Microsoft.SharePoint.Client.InvalidClientQueryException` |
| No list with that title | 404, `-1, System.ArgumentException` |
| No row with that id | 404, `-2130575338, System.ArgumentException` |
| No group with that id | 404, `-2146232832, Microsoft.SharePoint.SPException` |
| A filter on a column without an index, past the threshold; and one on a column with an index that matches more rows than the threshold | 500, `-2147024860, Microsoft.SharePoint.SPQueryThrottledException` |

In a library with 5,150 files directly in it (Observed): `file upload`, also with `--replace`, `folder create`, `file rename`,
`file delete`, `link create`, `access break-inheritance` and `access restore-inheritance` on the whole library all worked and were
verified. `file list` gave every entry. A small upload through REST, `…/Files/AddUsingPath`, answered 200 too. REST refuses `…/Files` of the folder there with the threshold error; `spo` does not ask for it.

### Long lists, and a filter past the threshold

How `item list` reads a list of any size. What has been seen on a tenant is marked Observed; nothing else here has been tried on one.

| Claim | Label |
|---|---|
| `/items` pages with `odata.nextLink`, and the link is `…/items?%24skiptoken=Paged%3dTRUE%26p_ID%3d<id of the last row>&%24top=<n>` | Observed |
| A filter on a column without an index, in a list past the threshold, answers 500 with `-2147024860, Microsoft.SharePoint.SPQueryThrottledException` | Observed |
| `/items` without `$filter` and `$orderby` sends the rows in the order of their ids | Community (the form of the link says the same) |
| That read is not refused past 5,000 rows, as far as the list goes | Community: PnP's `getAll` and office365-rest-python-client's `get_all` read large lists this way. Observed through `item list`, on one list far past the threshold, as a person |
| A list or library holds at most 30 million items | Docs (SharePoint limits) |
| `$select=Id&$orderby=ID desc&$top=1` gives the newest row and is not refused past the threshold | Observed on one list: a read in windows of ID asks this first, and such a read worked there. That the index on ID is the reason is Derived |
| `$filter=(ID ge a and ID lt b) and (<filter>)`, with at most 4,000 ids from `a` to `b`, is not refused, whatever columns `<filter>` looks at | Observed on one list for a filter on a column without an index. Not so for a column with an index: there it was refused down to 500 ids ("A filter on a column with an index", below) |
| The threshold refuses a query that looks through more than 5,000 rows, so that one over exactly 5,000 passes | Docs for the number; on which side 5,000 itself falls is an Assumption, and the reason that a window is 4,000 |
| A link to the next page of a window keeps its `$filter` | Derived from what is Observed of a filter without windows |
| The id of a row is a signed number of 32 bits, so none is above 2,147,483,647 | Docs (`SPListItem.ID` is an `Int32`) |
| A row keeps its id for life, and no id is given twice in one list | Community |

What `spo` does with them:

- **Without a filter** it follows the links to the end. The read stops after 30,000,000 ÷ `$top` + 500 pages
  (60,500 pages of 500), which is more than the largest list has; it used to stop after 500 pages, which was
  5,000 rows once pages of 10 were needed. `--jsonl` prints each page as it arrives. A page that is too large is
  read again in smaller pages only while no row has been printed. After that it ends the read with exit 4: a
  second reading from the start need not hold the same rows as the first.
- **With a filter** the request is sent once. On the threshold error it is not sent again. `spo` asks for the
  newest row, and then for each window of 4,000 ids from 1 to that row, the range of ids first and the filter
  after it in brackets. A window that gets the threshold error is followed by one of half as many ids, down to
  500, so that no request is sent twice. If a window of 500 ids or fewer is refused, no further window of ID is asked for.
  A newest row that is not one row with an id of at most 2,147,483,647 is a failure, and no window is read.
- **Either answer is accepted.** If the windows work, the outcome has `complete: null`, `read: "windows of ID"` and a
  note that begins `read in windows of ID`; with `--verbose` each window is a request in the log. If they do not, and
  the filter is not one that is read in windows of an indexed column instead ("A filter on a column with an index",
  below, which also has what is said when those are refused), the error or the reason for exit 4 says `SharePoint refused the filter even within 500 IDs`, or fewer if the last window was
  shorter, and the reason for exit 4 names the ids that were not read. The columns of the list are then read, once, and the advice goes by them: an index is advised only for a
  column that is not known to have one ("A filter on a column with an index", below). A row from outside its window
  ends the read with a reason too; it is not printed, and no later page is asked for.
- A read in windows is never called complete. Every window ended, and no row can be in two windows or between
  two; but nothing counts the rows that match a filter. In one read with a filter on `Created`, which had no index,
  the number of rows agreed with a read of the whole list (Observed, 0.1.0-rc.24 as a person, one list, 30 December
  2026).

To see the Assumptions that are left, in a list of more than 5,000 rows with a column `Status` that has no
index, on a tenant made for tests:

```
spo item list <site> <list> --field Title --jsonl --verbose
spo item list <site> <list> --field Title,Status --filter "Status eq 'Open'" --json --verbose
spo item list <site> <list> --field Title,Status --filter "Status eq 'Open'" --limit 10 --jsonl --verbose
```

The first shows whether a read without a filter passes 5,000 rows and comes in the order of ids (`complete`
is then `true`, not `null`). The second shows the threshold error, the read of the newest row and whether the
windows are answered. A list with exactly 5,000 rows in ids 1 to 5,000 and a `--filter` on ID over all of them
would show on which side the line is.

### A filter on a column with an index

Observed on one long list, with one sign-in, as a person, on 30 December 2026, first without windows of a column and then with
them, by 0.1.0-rc.24:

| Claim | Label |
|---|---|
| `Modified` had `Indexed: true`, and `Created` `false` | Observed |
| `$filter=Modified ge datetime'…'` that matched far more than 5,000 rows answered 500 with the threshold error | Observed |
| So did `(ID ge 1 and ID lt b) and (Modified ge datetime'…')` for `b` of 4001, 2001, 1001 and 501 | Observed |
| A filter of the same kind on `Created` was answered in windows of ID | Observed |
| A filter on `Modified` that matched few rows or none was answered at once | Observed |
| With an index on the column of the filter, SharePoint goes by that index and not by the one on ID, so that a range of IDs does not make it look through fewer rows; what counts is how many rows the comparison on that column matches | Derived from the four lines above, and in keeping with the windows of the column in the next line. One list, one column |
| `COLUMN ge a and COLUMN lt b` on such a column is answered when fewer rows than the threshold lie between `a` and `b`, although more lie above `a` | Observed for `Modified`: the broad filter was refused, so were windows that were still too wide, and the narrower ones answered 200. That it is the number of rows that decides is Derived. Docs ("Use filtering to modify a SharePoint view", read 30 December 2026): "The first column of the filter should return fewer items than the List View Threshold", and further indexes are not used. They do not say whether two comparisons on that first column count together |
| `COLUMN lt m` holds for exactly the rows with a value for which `COLUMN ge m` does not, for the same `m` | Observed in effect, for dates, in one read: the windows together gave the rows of a read without a filter, and the read ended with exit 0, which it does not when a row comes in two windows. An Assumption for numbers. It is what makes two windows that meet at `m` hold each row once, also if SharePoint compares a date by its day alone |
| A comparison does not match a row with no value in the column; if it does, the outermost windows match it as the filter does | Assumption, and either answer gives the rows of the filter |
| A link to the next page of such a window keeps its `$filter` | Derived, as for windows of ID |
| A filter on `Modified` can disagree with the `Modified` that the row shows: one row shown with a date before `d` matched `Modified ge d` | Observed for one row, three times. The cause is not known. `spo` gives out what SharePoint matched and does not compare it with the date shown |

What `spo` does with them:

- The requests up to there are those of every filter that the threshold refuses: the filter, the newest row, and
  windows of 4,000, 2,000, 1,000 and 500 IDs. Only when the smallest is refused are the columns of the list read,
  with the request of `list fields`, once. If rows were printed before a window of IDs was refused, the read ends
  with exit 4 as before, and the reason says what the columns say.
- If nothing was printed and the filter is **one comparison with `ge`, `gt`, `lt` or `le`, or two of them joined by
  `and`, on one column** that has an index and is `DateTime` (compared with `datetime'2026-01-31T00:00:00Z'`, or the
  same in quotes alone) or `Number`, `Currency` or `Integer` (compared with digits), the rows are read in windows of
  that column. `src/odata.rs` reads exactly these forms (`Range::parse`) and declines every other: brackets, `eq`,
  a function, a second column, a date without a time or with an offset, and a number of more than 15 digits.
  SharePoint may compare a number as a double, and a longer one need not be the number that was typed:
  `0.99999999999999999` is 1 as a double, and a cut at 1 would give a row that `gt` leaves out. With 15 digits
  or fewer, a number that is not whole stays apart from the whole numbers beside it. A range that is empty, the
  wrong way round, or one second or one whole number already is not read in windows either.
- The whole range was refused, so it is not asked for again: it is cut in two. A cut is at a whole second or a whole
  number `m`; the window below ends `COLUMN lt m` and the one above starts `COLUMN ge m`. The lowest window keeps the
  filter's lower border as it was typed, or none, and the highest its upper border, or none. So the windows together
  ask for what the filter asks for. A window that gets the threshold error is cut in two again, and each half is
  another request: nothing is sent twice.
- **An open range needs no upper border to be sound**, because the highest window stays open. Where the first cut
  is made only changes how many requests it takes. For a date with a lower border alone it is the present, by the
  clock of the computer: rows are seldom dated later, so `ge <now>` is one small request, and what lies below is
  halved. A wrong clock costs requests and loses no row. For a date with an upper border alone, the cuts are one
  year below it, then two more, then four; for a number, at the size of the border or 1,024 from it, then doubling.
  No cut is outside 1900 to 8900 or beyond 2^53, which is all that SharePoint keeps (Docs).
- **The floor** is a window of one second, or of the numbers from one whole number to the next. If SharePoint
  refuses that, more rows than the threshold have a value there, and no smaller window exists. **The ceiling** is
  20,000 windows asked for in one read, refused ones included; 30 million rows are 6,000 windows of 5,000. At
  either, the read ends: with exit 4 and what was read, or with the error if no row was read.
- The IDs of the rows do not rise from one window to the next. Every ID that was given out is kept, one bit each,
  and a row that comes in a second window is not given out again; it is a reason for exit 4, because it means that
  the row changed during the read. A row whose `Id` is not a number from 1 to 2,147,483,647 cannot be told from
  the rows of other windows: it is not given out, and it ends the read with a reason and exit 4. A row whose value moved into a window that was read already is missing, as in
  any read in pages; the note says so.
- **Either answer is accepted.** `outcome.read` is `whole`, `windows of ID` or `windows of the column <name>`, with
  `--json` and `--jsonl`, and `--verbose` says the same on stderr, with the number of windows. If the windows of the
  column are refused down to the floor, the message says that the column has an index, that SharePoint refused all the
  same and that the filter most likely matches more rows than the threshold allows, and never advises an index
  for it. How many rows match is not known: nothing counts them.

To see it again, or on a column of numbers, which has not been tried, on a tenant made for tests, in a list of more than 5,000 rows
with an index on `Modified`:

```
spo list fields <site> <list> --plain --select NAME,TYPE,INDEXED
spo item list <site> <list> --field Title,Modified --filter "Modified ge datetime'2015-01-01T00:00:00Z'" --jsonl --verbose
spo item list <site> <list> --field Title,Modified --filter "Modified ge datetime'2015-01-01T00:00:00Z'" --limit 10 --json --verbose
spo item list <site> <list> --field Title,Modified --filter "Modified eq datetime'2015-01-01T00:00:00Z'" --json --verbose
```

The second shows whether a window of `Modified` is answered where the whole filter is not: the last line has
`read`, and the log each window with its answer. Count its rows against a read without `--filter`. The fourth is a
shape that is declined; it is refused only if that many rows match.

## Columns and dates of a list

- `FromBaseType` is true for the columns that every list of a kind has, and false for those that somebody added, and for a few
  that SharePoint adds later, such as `_ExtendedDescription` (Observed). `Group` and `CanBeDeleted` say less.
- `LookupList` is the id of the other list in braces, empty for SharePoint's own lookups, `AppPrincipals` for `AppAuthor`, and
  the list of users for a column that holds people (Observed).
- `Indexed` says whether a column has an index (Docs: `SP.Field.Indexed`). Observed on 30 December 2026, as an app: the
  field comes with `$select`, as `true` or `false`, and was `false` for every column that `list fields` showed of a new list. `list fields` asks for it in `$select` and shows
  it as INDEXED, `indexed` in JSON, and `null` when the answer leaves it out. It was `false` for `ID` too,
  which `list fields` shows and only `--own` leaves out (Observed). ID is the key of the list, and a filter on it
  can always use an index (Community; Observed for windows of ID on one list), so `list fields` shows `always` for it under INDEXED; `--json` keeps `indexed` as
  SharePoint sent it and has `key`, which is `true` for the column with the internal name `ID` and the type `Counter`
  and `false` for every other. `Modified` had `true` on one long list (Observed, as a person).
- `LastItemModifiedDate` of a list can be days old while the newest change of a row is years old (Observed, on one large site).
  What changes it is not known. `LastItemUserModifiedDate` was the same to a second or two on a new site (Observed).
- `ItemCount` can be more than the rows that SharePoint sends to an administrator of the site (Observed, for one library of site
  pages; and Observed again on 30 December 2026 as a person who administers the site, for some lists in
  `access outside`: one tenant, one sign-in). Why is not known. It is not something that `spo` leaves out: the read asks
  `/items` for every row with no filter, folders come with the rows and are counted by `ItemCount` (both Observed, above), and
  the rows that came are compared with a count that is read again (Derived, from the code). So `access broken` and
  `access outside` say what the list counted and what came, and that the cause is not known. They name rows that the account
  may not see as one thing that is known to do this, and leave that out for a sign-in that SharePoint calls an administrator
  of the site (`IsSiteAdmin` of the current user, which the command reads anyway). The exit code stays 4.
- Graph's list of a site's drives leaves out some libraries that REST shows, such as Site Assets (Observed).
- Graph asked for waits of 68 and 73 seconds while three large libraries were read at the same time (Observed).

## Recycle bin

- To a sign-in that SharePoint does not treat as an administrator of the site, `site/RecycleBin` answers 403,
  `-2147024891, System.UnauthorizedAccessException`, and `web/RecycleBin` answers 200 with entries of
  the first stage (Observed). Whether it leaves any out is not known.
- An administrator in a browser got thousands of entries of one site collection at once, without a link to more
  (Observed, on one site).
- `ItemState` is 1 for the first stage and 2 for the second. The numbers of `ItemType` are in the CSOM
  reference too (Docs). `$filter=ItemState eq 1` works (Community).
- `Size` comes as text in one published sample and as a number in one client's types. Both are read.
- Graph's `/shares` answers 403, not 404, for the address of a file that is not there (Observed). So
  whether a name is free is asked by path. The code is `accessDenied` and the inner code `sharesAccessDenied`
  (Observed). That the inner code is the same for a file that is there and closed is an Assumption, so `spo`
  does not read it.
- `recycle-bin restore` takes the same `Id`: `POST …/RecycleBin('{id}')/restore()`, on the site
  collection's bin or the web's. A client library sends this (Community), and Microsoft documents the
  method for CSOM without a word about names that are taken (Docs). Graph has no restore for SharePoint
  sites in v1.0 (Docs).
- `DeleteByIds` deletes entries of both stages in one request, and one from the first stage is then in neither (Observed, for
  an app and for a signed-in Global Administrator). In the browser what somebody deletes from the first stage goes to the
  second (Docs). The command looks afterwards, and says if entries are in the second.
  With an id that the bin does not have, it answers 400, `-2147024809, System.ArgumentException`, and deletes none of the
  others. An empty list is a 200. A thousand ids took 7 seconds; the most that it takes is not known. `web/RecycleBin` has
  the same function (Observed). `DeleteAllSecondStageItems` is there too, and `DeleteAll` (Community), which name nothing.
- The first stage counts toward the storage of the site, and the second does not, except deleted subsites (Docs).
- 2,300 entries came in one answer (Observed). A deleted folder is one entry whose size includes what was in it, and a file
  that was deleted before it has an entry of its own (Observed).
- Entries stay 93 days. If the folder that held a file is gone, a restore makes it again (Docs).
- Without `$top`, SharePoint sent everything at once, as above. Assumption: if it ever does not, it sends a link
  to the rest.

## Site users and SharePoint groups

Microsoft documents the addresses, the properties and the numbers of `PrincipalType` (Docs).

- With `OnlyAllowMembersViewMembership`, `/users` answers 403 to somebody who is not a member,
  `-2147024891, System.UnauthorizedAccessException` (Observed).
- To a sign-in that SharePoint does not treat as an administrator of the site, `/siteusers` says
  `IsSiteAdmin: false` of everybody, and the filter gives an empty list with 200. Neither says that
  anything is hidden (Observed). Assumption: an administrator sees them all.
- **A "no" is about the sign-in and not about the person.** The administration named an account as the
  administrator of its own OneDrive. With a token for `AllSites.Read`, the same account got `IsSiteAdmin: false`
  there, `EffectiveBasePermissions` without `ManagePermissions`, and a 403 for the recycle bin of the site
  collection. In a browser it got `IsSiteAdmin: true`, full control and the whole bin (all Observed, on one
  site). Derived: SharePoint takes away what the app was not granted.
- On a read-only site where the account has no record, `/web/currentuser` answers 200 with
  `{"odata.null": true}` (Observed, on one site).
- `/sitegroups` sends every group at once, far past the usual page of 100 (Observed). Assumption:
  `/users` does too, or sends a link to the rest.
- No total comes with `/users`, `/siteusers`, `/RoleAssignments`, `/fields`, or Graph's `/permissions` and `/versions`,
  and `spo` asks for none (Observed: none came). That each sends everything, or a link to the rest, is an Assumption.
  So what is read from them has `complete: null` and a note, and exit code 0. `/sitegroups`, `/lists` and the recycle
  bin were seen to come at once and stay `complete: true`.
- `RoleTypeKind` 1 and 9 are Limited Access (Docs).
- **The claims that stand for everybody.** What each login is, and what is known of guests:

  | Login name | SharePoint shows it as | Label |
  |---|---|---|
  | `c:0(.s\|true` | Everyone | Observed: the login with that title, among the users of a site. Docs: everybody who signs in, and guests only if the tenant's `ShowEveryoneClaim` is true |
  | `c:0-.f\|rolemanager\|spo-grid-all-users/<tenant id>` | Everyone except external users | Observed: the login with that title. Docs: the organisation's own people and no guests. Assumption: the part after the slash is the tenant's id; `spo` does not compare it |
  | `c:0!.s\|windows` | All Users (windows) | Community: the login, and that it is what Microsoft calls All Authenticated Users. Never seen by `spo`. Docs, for that group: guests only if `ShowAllUsersClaim` is true |
  | `c:0!.s\|forms:membership`, also written `forms%3amembership` | All Users (membership) | Community: the login, and that it is Microsoft's All Forms Users. Never seen by `spo`. Docs, for that group: guests only if `ShowAllUsersClaim` is true |

  - Since 23 March 2018 a guest is no longer given Everyone, All Authenticated Users or All Forms Users, unless the
    tenant says so: `Set-SPOTenant -ShowEveryoneClaim $true` for the first, `-ShowAllUsersClaim $true` for the
    other two (Docs: "Grant Everyone claim to external users in Microsoft 365", once support article 4089534).
    The same two settings decide whether the people picker offers the claim (Docs: `Set-SPOTenant`). The
    third, `ShowEveryoneExceptExternalUsersClaim`, only hides or shows that claim in the picker (Docs).
  - `ShowEveryoneClaim`, `ShowAllUsersClaim` and `ShowEveryoneExceptExternalUsersClaim` are fields of
    `_api/SPO.Tenant` on the `-admin` host, as flags (Observed: false, false and true on the test tenant, in
    `tests/recordings/settings.json`). `admin settings get --all` prints them.
  - Not observed: whether a guest is really shut out of a role of Everyone while `ShowEveryoneClaim` is false.
    Microsoft's article says that the value can be unset, and that only support can tell what then holds
    (Docs), so the flag as read may not be the last word. Assumption, in `ClaimSettings`: a flag that was read
    decides it.
  - Assumption: one of the organisation's own people holds the two older claims in SharePoint Online. `spo`
    does not count them as a way in when it says who keeps access; it says "not known". Where it names such a
    claim it says "probably stands for everyone in the organisation (not confirmed)".
  - A SharePoint group (principal type 8) is never taken for one of these claims, whatever its title or login name:
    whoever makes a group names it, and its login name is its title (Observed).
  - A role given to or taken from one of the four, and one of them put into or taken out of a SharePoint group, is
    a change that everybody can feel: `--yes` needs `--expect-digest`. So is a role given to or taken from a
    SharePoint group that one of the four is a member of. `access grant`, `access revoke` and `access
    restore-inheritance` read `…/sitegroups(<id>)/users` for each SharePoint group that gains or loses a role. A 403
    there (see `OnlyAllowMembersViewMembership` above), a list that was cut, or a member without login name or kind
    is "not known", and is approved like a claim (Derived from rule 8; that a claim can be a member of a SharePoint
    group is Observed, in the answers of `access outside`). So is a member whose login name is only spaces, and an
    id or login name that comes twice. The group of a sharing link is read too: that such groups are titled
    `SharingLinks.…` is Observed, but a title is a person's to choose, so it exempts nothing. The read is repeated
    just before the request.
  - No `access` command reads these settings: an ordinary account cannot, and an administrator's sign-in would
    send a request that the recordings do not hold. So the output says that the setting was not read, and
    `everyone.guestsIncluded` is `null`. The answer for a tenant is `spo admin settings get --all`.
- A link's group is named `SharingLinks.<id of the item>.<kind>.<id of the link>`. The kinds seen are `AnonymousView`,
  `AnonymousEdit`, `OrganizationView`, `OrganizationEdit` and `Flexible`. Most of the last kind are for named people, or for those
  who have access already, but **the kind does not tell** (next entry). Its members are those it was made for, a guest included (Observed). Assumption: also those who have used it.
  The group stays when the file is deleted. A link for anyone then opens nothing, and works again once the file is restored
  (Observed).
- **`Flexible` does not say who can use the link.** Graph's `createLink` with the type `blocksDownload` made a link of this kind
  for each of the scopes `organization` and `anonymous`, and Graph lists them with that scope (Observed on a tenant made for
  tests, 30 December 2026). On a site at work there were links of this kind that Graph lists with the scope `organization` and
  the types `view`, `edit` and `review` (Observed). How those came about is not known. That somebody widened a link that was for
  named people is one explanation (Derived); one try to widen a link with SharePoint's `ShareLink` was answered with 200 and
  changed nothing. If links can be widened, `link made` tells who made the link and when, and not who widened it (Derived).
- The id of the link in the group's name is the `id` that Graph gives the permission (Observed). `access outside
  --include-organization` uses that: it asks Graph for the permissions of each item with a `Flexible` link and matches them by
  id. A file in a shared folder that got permissions of its own as a copy keeps the group of the folder's link, and Graph lists
  the link for the file too, with the same id (Observed). `linksNotSeenInUse` leaves out links of this kind, because without an
  item there is nothing to ask about.
- `access outside / --include-organization` found such a link that way, beside one for a guest, which it did not count as one
  for the organisation (Observed, as an app with full control on the tenant made for tests, 30 December 2026; recorded in
  `tests/recordings/outside.json`).
- **Every file and folder has a main link, and it has no group** (Observed). Graph lists it with the id that the item has at
  SharePoint (`UniqueId`), and with the scope `existingAccess` until somebody opens it to more. At work there were main
  links that Graph lists with the scope `organization` (Observed). An app could not widen one: SharePoint answered
  "Updating a main link is not supported through this api". `DELETE` on one that nobody had opened to more answers 204, and it
  is there as before (Observed). Whether that closes one that was opened to more is not known; `link revoke-listed` says that
  it is still there.
- **Which address Graph is asked at decides whether it names the main link** (Observed on the tenant made for tests for files
  and a folder, and at work). `/drives/{id}/items/{id}/permissions`, `/drives/{id}/root:/{path}:/permissions` and
  `/sites/{site}/lists/{id}/items/{row}/driveItem/permissions` name it. `/shares/{id}/driveItem/permissions` does not, and neither
  does `$expand=permissions`. Whether the site forbids links for the organisation makes no difference. So `access outside` asks
  by the row, with one request for an item, and shows every link for the organisation or for anyone that Graph names there.
  An item with no other link is not asked about, so a main link that is open to the organisation can stay unseen: the command
  says so, and `complete` is `null`.
- Graph refuses the question for a row of a list ("Only a File or a Folder in a DocumentLibrary can be accessed as a DriveItem"),
  for a list and for a site page, each with 400 `invalidRequest` (Observed at work). Rows and lists are not asked about. A library is, by its address.
- Not tried yet: what Graph answers here for a person who may read the item and not manage it, and for a library that is not
  a drive. An item that it does not answer for is named, with exit code 4. Graph is not asked about the rest after
  a failure that is not about one item, or when it refuses the first five.
- Beside the group, a link for anyone has an entry of its own among the roles of the file: a security group `SLinkClaim.…` with
  the login `c:0u.c|tenant|a.<id of the link>` (Observed). `access outside` leaves it out, unless the
  kind in the group's name does not say that the link is for anyone.
- The login of a guest account holds `#ext#` (Observed). `urn:spo:guest#` and `live.com#` are older forms (Community).
- `…/items?$expand=RoleAssignments/Member,RoleAssignments/RoleDefinitionBindings` gives who has which role on many rows in
  one request, and `Id eq 1 or Id eq 2 …` picks them (Observed). `access outside` asks for 50 at a time.
- `web/sitegroups?$expand=Users` with `Id eq 1 or Id eq 2 …` gives several groups with their members in one request: the same
  members as `sitegroups(id)/users` for every group of three sites (Observed). On a site with 59 links for a
  guest, `access outside` found the same with 19 requests as before with 76 (Observed). An id that is not there is left out. Whether a
  large group comes whole is not known, so `access outside` reads one of 100 members or more by itself.
- The group of an expired link is still there, while its file has no role for it any more (Observed).
- The library of site pages is not a drive. Graph answers 400 `invalidRequest` to its address
  (Observed), so `link list` and `file list` cannot read it.
- SharePoint keeps a group for each sharing link, named `SharingLinks.…`. On a site where people share
  files, these are nearly all of the groups (Observed).

### When a sharing link was made, and by whom

`link made` reads what the list of users and groups of a site collection records for the group of each sharing link.

- The hidden list "User Information List" of a site has a row for each link's group, titled like the group,
  `SharingLinks.<id of the item>.<kind>.<id of the link>`, with `Created` and `Author`. A filter
  `startswith(Title,'SharingLinks.')` and the field `Author/Title` read them (Observed on two sites, by an
  administrator of the site, with `spo item list` and the title of the list).
- That `Created` is when the link was made and `Author` who made it is Derived: nobody has compared them with
  an audit log. `spo` says so in the note of every answer and in the help, and never calls the result a record
  of who did what.
- On one site `Author` named people in nearly all rows, on the other mostly "System Account" (Observed).
  Why is not known. `spo` shows the name as it came and says that it names no person.
- After a link was revoked, no row for it was found (Observed, for the links looked at). So the list says
  nothing of links that were made and revoked.
- The title of that list is in the language of the site, so `spo` asks `web/siteuserinfolist` instead
  (Docs), which a subsite answers with the list of its site collection (Docs).
- `spo link made` itself has read the list at `web/siteuserinfolist/items`, with the whole `$select`,
  `$expand=Author` and the filter: 200 at the first request, `outcome.complete` `null` and exit code 0 (Observed,
  as an app with full control on a tenant made for tests, 30 December 2026). `Author/Name` and `Author/EMail`
  came, so `makerFields` was `name, login name and address`. For links that a person had made, the maker was
  that person, and `namesAPerson` was `true`. The kinds seen there were `OrganizationEdit` and `Flexible`.
- `Author/Name` is the login name of the maker and `Author/EMail` their address (Observed for an app, as
  above). A request for them by a person was accepted too (Observed, 0.1.0-rc.24, 30 December 2026:
  `makerFields` was the same); that both came in that answer was not noted. If SharePoint refuses them with 400 and no code that
  tells, `spo` asks once more with `Author/Title` alone, which is another request and was seen to work with
  `item list`. `makerFields` in `--json` says which was answered.
- Not tried yet: a visitor of a site, a subsite, a list over the threshold, and a link to a
  later page.
- Community: the system's account has the login name `SHAREPOINT\system`, and an app's begins with
  `i:0i.t|`. With a login name, `madeBy.namesAPerson` is `false` for these two, `true` for a login name with
  `|membership|` in it, and `null` otherwise. Without one it is `false` only for the name "System Account"
  (Observed in English; the name in other languages was not looked at), and `null` otherwise.
- Assumption: a link to a later page names the list as the request did, `…/web/siteuserinfolist/items?…`, as
  it does for a list asked by its id (Observed there). If it names the list in another way, `http.rs` does
  not follow it, and the result has a reason and exit code 4.
- Whether the filter on `Title` gets the list-view threshold error on a site with more than 5,000 users and
  groups is not known. If it does, the list is read in windows of ID like any other, and the request that
  was refused is not sent again. Nobody can give this list an index, so none is advised. If a window of IDs is refused
  too, its columns are not read and it is not read in windows of a column: that is for the lists that `item list` reads.
- Assumption, for `--with-paths`: the id of the item in the name is the id that `GetFileById` and
  `GetFolderById` take, and both answer 404 for an id that the web does not have. Whether they find an item
  in a subsite, when asked at the site above it, is not known. `pathState` says what came: `found`, `not
  found or hidden`, or `not read` with a reason.
- Who may read the list: an administrator of the site did, an app with full control, and on one site an ordinary
  member who is no administrator of it (all Observed).
  `doctor --site` says `have` for `link made` only when the sign-in has full control of the site, and
  `unknown` for one that can merely read it: one member on one site does not show that every member may.
  Whether a visitor may is not known; SharePoint has a right named "Browse User Information" (Docs), which the usual
  levels hold; that it is what decides here was not checked. A 403 says what is known.
- A row whose title begins with `SharingLinks.` and is not in the form above is shown with its title, and
  counted in a reason. A SharePoint group that somebody named in the exact form cannot be told from the
  group of a link here.

### Finding a person by an address

`group member add` and `access grant` take an address and look up whose it is, with reads only. What is Observed below
was seen on a tenant made for tests **as an app with full control**, with requests sent by hand; what `spo` itself and a person have seen since
is further down. Where something is not Observed, the code takes either answer.

| Step | Request | Label |
|---|---|---|
| 1. Whoever signs in with the address, among the people of the site | `GET {site}/_api/web/siteusers?$select=…&$filter=LoginName eq 'i:0#.f\|membership\|{address}'` | Observed: this request and its answer, for a person of the organisation (`access grant`, Q24) |
| 2. Whoever has the address as their email, among the people of the site | `GET {site}/_api/web/siteusers?$select=…&$filter=Email eq '{address}'`, as typed and, if that differs, in small letters | Observed as an app: it answers a guest by their own address, with `PrincipalType` 1 and the login name with `#ext#`. The same address in capital letters gave an empty list: `eq` compares the letters of `Email` exactly. A member without a licence has no `Email` and is not found |
| 3. SharePoint's own search for people | `POST {site}/_api/SP.UI.ApplicationPages.ClientPeoplePickerWebServiceInterface.clientPeoplePickerResolveUser` with `{"queryParams":{"AllowEmailAddresses":false,"AllowMultipleEntities":false,"AllUrlZones":false,"MaximumEntitySuggestions":30,"PrincipalSource":15,"PrincipalType":15,"QueryString":"{address}"}}` | Observed as an app: 200 with this body, which names no type for `queryParams`. Community: the Python client sends this call; cli-microsoft365 does not use it |

What the search answered (Observed as an app):

- It adds nobody: the site had the same number of people before and after.
- `{"value":"<JSON as text>"}`, and the JSON is one entry.
- A member, by the address that they sign in with, in any letter case: `Key` is the login name
  (`i:0#.f|membership|…`), `DisplayText` their name, `IsResolved` true, `EntityType` `User`, `MultipleMatches` empty,
  `ProviderName` `Tenant`. `EntityData` has **no** `PrincipalType`, and `Email` is null for somebody without a licence.
- An address that nobody has, in the tenant's domain or outside: `IsResolved` false, `Key` the text as typed,
  `EntityType` empty, `EntityData.PrincipalType` `UNVALIDATED_EMAIL_ADDRESS`, and `MultipleMatches` with **one** entry,
  which is the same unresolved entry once more. That is "nobody", and not "several". A plain word gave the same with
  an empty `EntityData`.
- **A guest's own address got that same answer**: the search did not find the guest, who was invited without a
  mailbox. Whether it finds another guest is not known. Step 2 is what finds a guest whom the site knows.
- Not known: what an app with `Sites.Selected` gets from the search (a person's token gets the same answers, see
  below), how a group looks
  in the search, whether a resolved entry ever has other matches beside it, and which permission on the site the
  call needs.

By `spo` itself, as an app (Observed, 29 December 2026, in `tests/recordings`):

- With full control, `group member add` and `access grant` by address worked: 201 and `verified` for the group
  (`app.json` step 12, `limited.json` step 43), and the role was given (`access.json` steps 9, 11 and 25; steps are
  counted from one, as `tests/recordings.rs` names them). In these
  runs the site knew the person by the name that they sign in with, so step 1 found them and neither the email nor
  the search was asked.
- A selected-sites app with read, write or manage on the site is refused as before (`limited.json` steps 10, 21 and
  32). Step 1 answered it 200 with the person; the role assignments of the site answered 403 to the read, which the
  plan reports as rights that could not be read; and the write, `POST {site}/_api/web/sitegroups({id})/users`, got
  403 with `-2147024891, System.UnauthorizedAccessException`. Nothing before the write refused it.
- For an address that nobody has, `access grant` asked all three steps (`access.json` step 13): both `siteusers`
  filters answered an empty list, and the search answered `spo`'s own request with the "nobody" form above. Nothing
  was sent.
- Outside the recordings, the same day and as the same app with full control (Observed): a member whom the site did
  not know, because they had been removed from the people of the site first, was named by the address that they sign
  in with, typed in capital letters. Steps 1 and 2 found nobody, the search found them (`preflight`: "knew one by
  that address; the site did not know the address"), they were added, and the check was `verified` against the new
  row that the site then had for them: kind user, `Email` empty. So a hit of the search has been seen by `spo`.
- By `spo` as a person (Observed, 30 December 2026, `groups.json` and `guest.json`; the run was made with
  0.1.0-rc.20 by an administrator of the site, which the recordings themselves do not show): the search answers a
  person's token too, 200 and the same unresolved form for an address that the run took nobody to have
  (`groups.json` step 5) and for a guest's own address (`guest.json` step 3). That guest was found among the
  people of the site by their email, with the login name in a guest's form, added to a group and verified.
- On another tenant, by `spo` 0.1.0-rc.20 as a person, in dry runs (Observed, 30 December 2026): the search does
  find ordinary guests whom the site knows, by their own address, gives their login name with `#ext#`, and calls
  them `GUEST_USER`; 0.1.0-rc.20 refused that as "not a user". `GUEST_USER` is taken as a user now. It stands in
  `EntityData.PrincipalType`, and `EntityType` is `User` (Observed there for one guest, from a trace: the answer is
  resolved, `MultipleMatches` is empty, the provider is `Tenant`, and `EntityData` also has `OtherMails`, `IsExternal`
  and `UserIdentityType`, whose values were not noted). In `EntityType` it is taken too (Assumption). With
  0.1.0-rc.21 the two ordinary guests and the older one were planned by their own address, by `group member add`
  and by `access grant`, in dry runs, and each plan said that it is a guest (Observed). An
  older guest there has the login name `…|urn%3aspo%3aguest#` and then their own address; that form counts as a
  login name that holds the address, and as a guest's, too.
- At work, by `spo` 0.1.0-rc.22 as a person (Observed, one tenant, one sign-in):
  - Members whom the site did not know, each named by the address that they sign in with, typed in capital
    letters, were each found by the search. So a hit of the search for a member with a person's token has been
    seen.
  - The address of a mail-enabled security group: the search resolved it and gave `EntityType` `FormsRole`, with
    no `PrincipalType` in `EntityData`. 0.1.0-rc.22 refused it as "not a user but: FormsRole", which is right
    and read badly. What the login name (`Key`) was in that answer was not noted.
    0.1.0-rc.24 refuses the same kind of group as "not a user but a security group", with the code `NotAPerson`; an
    address that nobody has gets `PersonNotFound` (Observed at work, in dry runs, 30 December 2026).
- Not yet seen: a person without rights on the site, an app for selected sites that asks the search, and how a
  security group without mail, a Microsoft 365 group and a SharePoint group look in the search. The words
  `SecGroup`, `SPGroup`, `SecurityGroup`, `SharePointGroup` and `DistributionList` for them are Community.

What `spo` makes of it:

- What the search calls something else than a user is said in plain words: "a security group" or "a Microsoft 365
  group" when the login name has the form of one (Community, as for `access people`) or the search uses its word for
  one (Community); for `FormsRole` alone "a group or role, which SharePoint's search calls FormsRole"; any other
  word as it came. `--verbose` has the place and the word as they came, such as `EntityType FormsRole`. The error
  code is `NotAPerson`. When nobody was found it is `PersonNotFound`, with status 0, because no answer said so.

- Step 1 wins: PERSON has always meant the address that somebody signs in with. Somebody else on the site with that
  address as their email is then not looked for.
- One rule holds for every answer that is used to choose a person: all of it has to be readable, and any sign of a
  principal other than the one chosen sends nothing.
- One function, `says_otherwise` in `commands/group_write.rs`, decides whether a list of principals contradicts whom
  a plan names: the planned number under another login name, the planned login name under another number, or the
  same number and login name as another kind (`PrincipalType`). It runs on the members of the group
  (`group member add` and `remove`), on everything that is given on the target, Limited Access included
  (`access grant`), and on the rows of the site's two answers by email; when the plan is made, when all is read again
  before the write, and after the write. After a write that SharePoint accepted it makes the check `different`, and
  for `group member add` it runs on the member in the answer to the write as well, when the group could be read afterwards, and the number in that answer has to be the one the group then shows; after a
  write without a clear answer, and after `group member remove`, the check is `unverified` (Derived: a site gives each principal
  one number and knows each login name once; no such mismatch has been seen).
- `MultipleMatches` is followed down: the matches of a match count like the matches of the answer, to four levels
  and a hundred entries in all. Every entry down there is read as strictly as the answer itself, a login name
  anywhere in there is somebody, and an answer that goes deeper or has more is an unknown form (Assumption that
  matches can hold matches: the one nesting that was seen is the "nobody" entry once more, one level down).
- What the search calls a user is kept as the kind of the planned person where the site gives none, so that a group
  or a role assignment that shows the same login name as something else is seen to disagree. Login names from the
  search are compared without regard to letter case.
- If the site answers one spelling of the email and refuses the other with a 400, the answer is not whole: with
  somebody found nothing is sent, and with nobody found the site counts as not asked by email.
- The same login name once more among the matches of a resolved entry is not another match, and what it is said to
  be there counts all the same: if any of them is not a user, nothing is sent.
- The search is always asked after step 2. Its answer is read as one of four things, and as nothing else:
  - **one**: `IsResolved` true, `Key` a login name (it holds `|`), and no other entry in `MultipleMatches` (Observed
    for a member);
  - **nobody**: only the form that was seen. `IsResolved` false, `Key` the typed text in any letter case, and every
    entry of `MultipleMatches` likewise unresolved with that `Key` (Observed);
  - **somebody named, and not settled on**: an unresolved answer with a login name other than the typed text as its
    own `Key` or among `MultipleMatches`, or a resolved one with another login name beside it. They are listed and
    nothing is sent, also when it is one (Assumption that this can happen);
  - **an unknown form**: everything else, such as a resolved entry whose `Key` is no login name, or an unresolved one
    whose `Key` is neither the typed text nor a login name. Nothing is sent, and the error has the correlation id.
- A hit of step 2 is not taken alone: the email that a site keeps can be old, or somebody else's (Assumption that this
  happens). It is taken if the search gives the same login name, or if the search knows nobody **and** the login name
  holds the address as a guest's does: `{local part}_{domain}#ext#@…`, or for an older guest `urn%3aspo%3aguest#`
  and then the address itself (both Observed). Any other hit of step 2 sends nothing, and the error names the person so that their login name can be
  given: another login name from the search, several, a search that could not be asked, or a search that knows nobody
  for a login name that does not hold the address.
- What says that somebody is a user: `PrincipalType` 1 among the people of a site (Observed), and `EntityType` `User`
  in the search (Observed for a member), or `GUEST_USER` for a guest. Another value there, or any value but `User`
  and `GUEST_USER` in `EntityData.PrincipalType` of a resolved entry, stops the command, however the login name begins (Assumption about what a group has there).
  Where neither is there, the person is taken and the plan says "what kind of principal this is was not said".
- A resolved entry also has to have the address: as its email, as the name it signs in with, or as a guest's address
  in the login name. One that was found in another way, such as by a second address, sends nothing and is named
  (Assumption that the search does this).
- A part in another form than expected is not a part that is missing. In the search: `IsResolved` has to be true or
  false and `Key` a text, in the entry and in every entry of `MultipleMatches`; `EntityData` an object or absent;
  `MultipleMatches` a list or absent. Among the people of a site, every row of an answer needs a number as `Id`, a
  text as `LoginName`, a number or nothing as `PrincipalType`, and a text, null or nothing as `Email`, and has to be
  what the filter asked for. One row that is not makes the whole answer an unknown form: it is never left out beside
  a good one, never "nobody", and never a reason to fall back. `spo` also reads an entry that is not inside a text, or
  is under `d.ClientPeoplePickerResolveUser` (Assumption).
- If SharePoint refuses the question to the search with HTTP 400, 401 or 403, and steps 1 and 2 found nobody, `spo`
  does what it did before it looked anybody up: it sends `i:0#.f|membership|{address}`, the plan shows that login
  name and says why, and SharePoint answers (201, or 404 with `-2130575276`, Observed). Nothing else falls back: not
  "nobody", not an answer in an unknown form, not any other failure. A 400 to step 2 is "the site could not be asked
  by email", and step 3 follows; any other refusal of step 2 stops the command. If both happen, a 400 to step 2 and a
  refusal of the search, the address is taken as a name to sign in with all the same, although it is then not known
  whether the site knows the address under another login name; the plan says that neither could be asked.
- `group member add` first looks at the members of the group, as it always did: a member who signs in with the
  address is there already, and a member who has it only as their email, under another login name, stops the command
  before anybody is looked up.
- `access grant` needs the number that a site gives each of its people, so somebody whom the site does not know gets no
  role: the error gives their login name and the `group member add` to use, with placeholders in the command line.
  `web/ensureuser` would make them known, and is a write that no plan shows; one plan cannot hold "add, then give a
  role to the number that came back", because every request of a plan is fixed before it is approved.
- That number is what `access grant` sends, and the login name is what its plan shows. What is given on the target is
  read with each member's login name (`Member/LoginName`, which was asked for already). If the number is under
  another login name there, nothing is sent; after the write, `verified` needs the member with that number to have
  the planned login name too, in any letter case, and otherwise the check is `different`, or `unverified` if the
  write got no clear answer (Derived: one number is one
  principal on a site; a mismatch has not been seen).
- A person of the site whose `PrincipalType` SharePoint did not give is not called a group in a plan of
  `access grant`: the plan says that it was not said, and what follows if it is a group. `access revoke` takes whom
  it names from what is given on the target, which is not read at all without a kind.
- `plan.preflight`, and `--verbose` in a line of its own, say which step found the person, what was not said, and what
  could not be asked. A login name that was typed is sent as it is, and nobody is looked up for it.
- The digest of a plan covers the login name, the number that the site has for the person, their name, their type and
  that line. No id of an answer is in it: SharePoint gives each answer a new one. Both commands look the address up
  again just before the write and stop if any of it differs. `group member add` reports `different` if the member with
  that login name then has another number than the plan named, and `unverified` if the write got no clear answer.

## Who is in a group of the directory

SharePoint names a security group or a Microsoft 365 group that has access and never says who is in it.
`access people`, `access outside` and the lines about who keeps access in a plan of `link revoke` or
`access revoke` ask Microsoft Graph. The mock hosts of `tests/directory.rs` answer as the documentation says, and
as the two sign-ins below saw; no recording holds one of these requests.

**Observed on 30 December 2026, by `spo` as an app.** The app held the application
permissions `GroupMember.Read.All` and `User.Read.All`, on the test tenant:

- `spo doctor` said "look inside directory groups: have; the Graph token holds GroupMember.Read.All, and
  User.Read.All": the roles of an app's token name them.
- `GET /groups/{id}?$select=id,displayName,visibility` answered 200, and
  `GET /groups/{id}/members?$select=id,displayName,mail,userPrincipalName,userType,accountEnabled,externalUserState&$top=999&$count=true`
  with `ConsistencyLevel: eventual` answered 200. So these options are accepted on that list, for a security
  group.
- A security group held one user and one security group, which held a user and a guest. `access people` listed
  three people, with `membership` `direct` and `nested` and `nestedIn` naming the inner group. `userType` came
  as `Member` and `Guest`, and `accountEnabled` came (`userFields: sent`). The guest had `externalUserState`
  `PendingAcceptance` and a sign-in name with `#EXT#` in capitals.
- `access outside` listed that guest through the SharePoint group that the outer group was in, with
  `directoryGroup` "outer > inner". The login name was `c:0t.c|tenant|<id>`, inside a SharePoint group: the
  id in it is the group's id in the directory.
- SharePoint did not know a security group that had been made a minute earlier: `ensureuser` answered 400,
  "The specified user … could not be found", for a few minutes.

- On the build that compares counts, the same day and again as an app: `$count=true` with the header brought a
  count for the members of a security group. The group read as `read`, with 3 people and 1 guest, and
  `access people` and `access outside` were `complete: null` only for SharePoint's own lists.

**Observed on 30 December 2026, by `spo` 0.1.0-rc.22 as a person: one tenant, one sign-in.** The token for Graph
held the delegated permissions `GroupMember.ReadBasic.All` and `User.Read.All`, and not `GroupMember.Read.All`:

- The token carried both permissions after an administrator had consented to them, although `spo` does not ask
  for them by name. `spo doctor` said "look inside directory groups: have" without a new sign-in (Observed, one
  tenant, one sign-in).
- `GET /v1.0/groups/{id}?$select=id,displayName,visibility` was **not refused** with `GroupMember.ReadBasic.All`
  alone. It answered 200 with `displayName` `null` and `visibility` `null`, for a Microsoft 365 group that has a
  name (Observed, one tenant, one sign-in). So Graph keeps the properties back and does not refuse the request,
  and a `null` there is not the `null` of a security group. Version 0.1.0-rc.22 took it for "hides nobody" and
  called the group `read`; see the row for `GET /groups/{id}` below for what the code does now.
- The members and the owners behind `_o` of a Microsoft 365 group were both read with 200: the members and the
  owners were read and agreed with the directory, as another tool showed it. `userType` and `accountEnabled` came. So
  for this group `GroupMember.ReadBasic.All` was enough for the owners, though Microsoft lists
  `GroupMember.Read.All` as the least for them (Observed, one tenant, one sign-in). Whether that holds for every
  group or tenant is not known.

- A group that had been deleted in the directory and that SharePoint still listed came as `not found or hidden`
  (Observed, one tenant, one sign-in). That is the 404 that the Assumption below expects of a role's id too.
- The owners and the members of one Microsoft 365 group, both with access to a site, are two entries with the
  same `id`, told apart by `part` (`owners`, `members`) (Observed, one tenant, one sign-in).
- In `access outside`, no guest came twice (Observed, one tenant, one sign-in).

Not seen: a group that hides its members, a sign-in without the permission, a refusal of the owners, and a
security group as a person.

Which group a login name stands for:

- `c:0t.c|tenant|<id>` is a security group, and `c:0o.c|federateddirectoryclaimprovider|<id>` a Microsoft 365
  group; with `_o` after the id it stands for the owners of that group alone (Community, from the clients'
  source; the three forms are in recorded answers of the test tenant, Observed). That the id is the group's
  id in the directory is Observed for a security group, and Community for the others.
- Roles of the directory have a login of the first form too: the test tenant lists "Global Administrator" and
  "SharePoint Administrator" so among the people of a site (Observed). Their id is not that of a group.
  Assumption: Graph answers 404 for it under `/groups`. A 404 is also what a group gets that is hidden from
  the account. So a 404 reads "group not found in the directory, or hidden from this account (a deleted
  group, or a directory role, answers like this)", with the state `not found or hidden`, and never "empty"
  or "deleted". Who holds a
  role is not read: that takes another address and permission.
- SharePoint calls the two halves of a Microsoft 365 group "… Members" and "… Owners" (Community). `spo`
  takes that for the same name as the group's, and shows the directory's name beside SharePoint's for any
  other difference: SharePoint keeps the name that a group had when it was given access (Assumption).
- Only an id that is a GUID written in full becomes part of an address (`model::directory::Claim`). A
  SharePoint group or a person is never taken for one, whatever its login name says.

What Microsoft documents, and what `spo` makes of it:

| Matter | Label | What the code does |
|---|---|---|
| `GET /groups/{id}/members` lists the direct members; the least delegated permission is `GroupMember.ReadBasic.All`, and `Group.ReadBasic.All`, `GroupMember.Read.All`, `Group.Read.All`, `Directory.Read.All`, `GroupMember.ReadWrite.All` and `Group.ReadWrite.All` are enough too. `Directory.ReadWrite.All` is not in that list; `spo` takes it for enough as well (Derived: it holds what `Directory.Read.All` does). The same names hold for an app | Docs | Asks when the token for Graph names one of them, or names none that tells (`.default`, or no scope). Does not ask when the token names its permissions and none is one of these |
| `GET /groups/{id}/owners`: the least is `GroupMember.Read.All`. `GroupMember.ReadBasic.All` and `Group.ReadBasic.All` are **not** listed | Docs. Observed as a person with `GroupMember.ReadBasic.All` and without `GroupMember.Read.All`: 200, and the owners of a Microsoft 365 group agreed with the directory (one tenant, one sign-in). So the documented least is not needed everywhere | One rule: where the members of a group are asked for, the owners of one are asked for too, for a login that ends in `_o`, each group for itself. No permission for owners decides whether they are asked for. A token that names the permission for members and none for owners is not said to lack anything: `directoryLookup.ownerPermission` is then `not named by the token, owners are asked for all the same`, and `spo doctor` says that owners are asked for and have been read without it. Only a 403 names the permission: "Microsoft documents GroupMember.Read.All for the owners of a group, and the token does not name it". A refusal of owners is about that group, whatever the token names, and the owners of the next are asked. Nothing is asked, about members or owners, when the token names its permissions and none is enough for members; and after a token that names no permission at all was refused the members of a group, no further group is asked about, its owners included (Assumption: that sign-in holds nothing for the directory and would be refused each time). The reason then given is that refusal, and names no permission for owners |
| `GET /groups/{id}`: `GroupMember.ReadBasic.All` is not listed; `GroupMember.Read.All`, `Group.Read.All`, `Group.ReadBasic.All`, `Group.ReadWrite.All`, `Directory.Read.All` and `Directory.ReadWrite.All` are, among others | Docs (the permission table of "Get group"). Observed as an app with `GroupMember.Read.All`: 200, with the name. Observed as a person with `GroupMember.ReadBasic.All` alone: 200, not 403, with `displayName` and `visibility` both `null` for a Microsoft 365 group that has a name (one tenant, one sign-in). That one of the listed permissions brings the name to a person is Docs | Asks each group for itself: what one answers says nothing of the next. A `visibility` of `null` counts as "hides nobody" only when the same answer carries a `displayName` that is text, as a security group's does (Observed as an app). When the name is `null`, empty or absent, the `null` says nothing: Graph kept the properties back. Then, and after a 403, and with a `visibility` that is none of `null`, `Public`, `Private` and `HiddenMembership`, whether the group hides its members is unknown. The people that came are listed, the group's state is `maybe incomplete`, never `read`, and the result is not called complete; `access outside` keeps the group among those not looked into, and a plan says "not known". For a name that was kept back the reason says that Microsoft Graph did not send this sign-in the group's name or whether it hides its members, and that Microsoft documents `GroupMember.Read.All` or `Group.Read.All` for reading the group itself. `directoryName` is `null` and `directoryNameSent` is `false` (it is `true` beside a name, and `null` when the group itself was not asked or did not answer), so "the same name as in SharePoint" and "no name sent" can be told apart. What the group answered for itself stays when the list of its members or owners is then refused: the name, `directoryNameSent`, and what it said of hiding. So a 403 for the members of a group that said it hides nobody, to a token that holds the permission, reads "although the token holds a permission for it, and the group does not say that it hides who is in it", and only where the group did not say reads "may hide who is in it". A `visibility` that is `Public`, `Private` or `HiddenMembership` is believed without a name. That is no failure: the exit code stays 0. `--verbose` names the group |
| Without a permission to read a kind of member, only `@odata.type` and `id` come back, and the rest is `null`. For a user that permission is `User.Read.All` (`User.ReadBasic.All` has neither `userType` nor `accountEnabled`) | Docs. Observed as an app with `User.Read.All`: `userType`, `accountEnabled` and `externalUserState` come on the members of a group. Observed as a person with the delegated `User.Read.All`: `userType` and `accountEnabled` came on the members and the owners of a Microsoft 365 group (one tenant, one sign-in) | Each person is read by itself: `kind` is `guest` or `member` from `userType`; without it `guest` only if the sign-in name holds `#EXT#` in either case, and else `unknown`. `accountEnabled` missing is `unknown`. `userFields` of the group in `--json` is `sent` or `not sent`, and `--verbose` has a line for each group. Somebody of whom only the id came makes the group `maybe incomplete`, with the reason that names `User.Read.All`: a list of ids is not a whole answer |
| A member can be a group. `transitiveMembers` gives them flat | Docs. Observed as an app: a security group inside a security group comes as a member with `@odata.type` `#microsoft.graph.group` | Reads `/members` of each group inside, breadth first, five levels down (`MOST_DEPTH`), each group once in a command, so a circle ends and a group inside two others is asked about once. It does not use `transitiveMembers`: that loses which group leads to somebody, and a group inside that is hidden or cannot be read would not show. Deeper groups make the group incomplete |
| The members of a group with hidden membership take `Member.Read.Hidden` as well. `visibility` is `HiddenMembership` then | Docs. Not seen | Never asks for that permission. What Graph answers without it is not documented (Assumption: nothing, or 403). A group that says `HiddenMembership` is `incomplete` whatever came, exit code 4, and its counts are `null`, not 0, when nobody was named. A 403 with a token that holds the permission for members reads "may hide who is in it", and other groups are still asked |
| `$select`, `$top` and `$count` on these lists are supported "only with advanced query parameters": `$count=true` and the header `ConsistencyLevel: eventual` | Docs. Observed as an app: 200 with all of them on `/members` of a security group, and the answer carries a count | Sends both on every page (`ReadRoute::asks_the_directory`). The answer comes from an index that "might not be up-to-date with recent changes" (Docs), so somebody added a moment ago can be missing. `@odata.count` is compared with what came, like every count. A list of members that came without a count, or in which the same id came twice within one group, is not known to be whole: the group is `maybe incomplete`, never `read`, with the reason, the result is `complete: null` (`NO_TOTAL_GRAPH`), `access outside` keeps the group among those not looked into, and a plan says "not known". The same person in two groups, one inside the other, is one person and no doubt. `--verbose` shows `$count=true` in the address: the redactor keeps `true` and `false` under that key and nothing else |
| A page holds 100 by default and 999 at most; `@odata.nextLink` leads on | Docs | Asks for 999, follows links of the same list on the same host only, and stops at 5000 people in one group (`MOST_PEOPLE`), which makes it incomplete. One command asks about 200 groups at most (`MOST_GROUPS`) |
| Service principals are not listed among members in v1.0; devices and contacts are | Docs | Counts what is neither a person nor a group as `otherMembers`, and lists nobody for it. An entry without its kind makes the group incomplete |
| An account that is enabled can sign in. It does not say that the person still works for the organisation | Derived | The column is `ACCOUNT`, `enabled`, `disabled` or `unknown`, and the note says so |
| Somebody in a group and somebody whom SharePoint lists are the same account when the login name of SharePoint ends in the sign-in name: `i:0#.f\|membership\|<name>` | Derived (Observed for the login names of one tenant). It does not hold for an account that was renamed and whose login name in SharePoint is the old one (Assumption that this happens) | The lines about who keeps access take an equal id in the directory first, which Graph gives for the people of a link (`link revoke`); when the id is known it decides either way, and a name that is equal with another id is another person; the name counts only when no id was given. "Not in this group" is said only of somebody whose id in the directory is known, of a group that was read whole. `access revoke` has no such id, because SharePoint's list of who was given what is read without it: there a group with people in it, none of whom has the name, makes the line "not known", and only an empty group that hides nobody leaves "no other way in". `access outside` counts a guest once by the name, so an account whose two names differ is counted twice |

In `--json`, `access people` names a person as the sibling `ms-entra-cli` does: `displayName`, `id`, `mail`,
`userPrincipalName`, `type`, `membership` (`direct` or `nested`; an owner has none), and Graph's own `userType`,
`accountEnabled` and `externalUserState`. Beside them are what only `spo` knows: `kind`, the SharePoint `group`
and its `part`, `nestedIn`, `roles` and `ways`. `externalUserState` is asked for with the rest and only passed
on (Docs: a guest's, `PendingAcceptance` or `Accepted`).

A refused token (`TokenRefused`) or a challenge for more proof (`ClaimsChallenge`), told by the kind of the
error and not by its status, is about the sign-in and not about one group: no further group is asked about,
as after 429 or a 5xx, and the command exits 4 with what it had read. That holds on a later page of a group's
members too, and for 429, a 5xx or no answer there: `Listing::stopped_by` keeps the kind and the status of the
refusal that stopped a list.

The token: Microsoft's sign-in service puts every delegated permission that was consented to for an API into
a token for it, whatever the request named (Observed for the permissions that `spo` asks for, here and in
`ms-purview-cli`). So `spo` does not ask for these two at sign-in, and somebody who cannot consent to them
signs in as before. Observed, one tenant, one sign-in (30 December 2026, as a person): after an administrator had
consented to `GroupMember.ReadBasic.All` and `User.Read.All` for the app, the token for Graph named them, and
`spo doctor` said "have" without a new sign-in. `spo doctor` shows it: the line "look inside
directory groups" names which of the permissions the token holds (`GroupMember.ReadBasic.All` and
`GroupMember.Read.All` are both enough), and `permissions.graph.names` in `--json`.

## Which permission is enough

Microsoft publishes no list of permissions for each address of SharePoint's REST interface. Most of the answer
follows from three things that it does publish, with the links in
[the research notes](research/sharepoint-platform.md#which-permission-each-sharepoint-call-needs):

- Of the usual levels, only Full Control has *Enumerate Permissions* and *Manage Permissions* (Docs, for
  SharePoint Server). On publishing sites, Manage Hierarchy has them too.
- The rights of an app, Read, Write, Manage and Full Control, match the levels Read, Contribute, Design and
  Full Control (Docs, for SharePoint add-ins).
- A request works only if the person and the app both have the right (Docs, for add-ins).

That the same holds for the `AllSites.*` permissions of Entra is Derived. Other projects and the one 403 below
fit it. For an app, `Sites.FullControl.All` goes with `AllSites.FullControl`, and so on. Look here and in the
sources before you plan a live test.

| What is asked | Permission of the app | Evidence |
|---|---|---|
| Who was given what (`RoleAssignments`) | `AllSites.FullControl` | Observed, on a OneDrive: enough for the administrator of it, who gets 403 with `AllSites.Read`. cli-microsoft365 for a file and a row (Community) |
| `HasUniqueRoleAssignments`, one's own `EffectiveBasePermissions` | `AllSites.Read` | One's own permissions, and the flag of a row: Observed. The flag of a list or site: Community (Windsor, in the research notes) |
| Groups and their members, read | `AllSites.Read` | cli-microsoft365 (Community). The groups: Observed |
| Members of a group, changed | `AllSites.FullControl` | cli-microsoft365 (Community). The Python client says manage |
| Permissions, changed: roles, and breaking or restoring inheritance | `AllSites.FullControl` | Derived; cli-microsoft365 (Community). The Python client says manage |
| Who is in a group of the directory, through Graph | `GroupMember.ReadBasic.All`, and `User.Read.All` for who is a guest and whose account is enabled. The owners: `GroupMember.Read.All` | Docs. Observed for an app with the application permissions `GroupMember.Read.All` and `User.Read.All`, members only. Observed for a person with the delegated `GroupMember.ReadBasic.All` and `User.Read.All`: the members and the owners of a Microsoft 365 group were read, the owners without `GroupMember.Read.All`; the group's own name and `visibility` came as `null` (one tenant, one sign-in). [Above](#who-is-in-a-group-of-the-directory) |
| The `-admin` host | `AllSites.FullControl` | Docs, for its interfaces in general. For the role, cli-microsoft365 names SharePoint Administrator (Community). Microsoft gives Global Reader the "Read APIs" (Docs), without naming this host. For reading, see Q1 |
| The rows of the site's list of users and groups, for `link made` | `AllSites.Read` is an Assumption | Read by a site administrator with `item list`, which asks for no more, by an app with full control, and on one site by a member who is no administrator of it (all Observed). The scopes of the people's sign-ins were not noted, and whether a visitor of the site may read the list is not known |
| Recycle bin | `AllSites.Read` to list, `AllSites.Write` to restore. To empty it: `AllSites.Write` is an Assumption | The Python client (Community). `spo` also looks through Graph at the place that the item had |
| A site by its path, through Graph, as for `--library` | `Sites.Read.All` | Docs: no permission for files is listed. The Python client says the same (Community) |
| The libraries of a site whose id is known, and what is in them, through Graph | `Files.Read.All` | Docs |
| `/shares`, read | `Files.ReadWrite` | Docs. Seen to work with `Files.Read.All` and `Sites.Read.All` together (Observed, Q13). That `Files.Read.All` alone is enough is an Assumption |

## Where the code accepts more than one answer

| Matter | What the code does | How to see which it was |
|---|---|---|
| `/shares` is documented to need `Files.ReadWrite` as its least permission, which a read-only sign-in lacks | Tries it. On 400, 403 or 404 it finds the site, then the library, then the path | `--verbose` shows the second route |
| `/shares` refuses an address, and no library that Graph shows for the site holds the path | Asks SharePoint for its own permissions at the path as a file, a folder and a list, as `access mine` does. Only three times 404 is "missing or hidden"; that a path where nothing is gets 404 from all three is an Assumption. Anything else, a 400 too, leaves Graph's refusal, without the causes that would close the whole site. If the first part of the path is the title of a library of that site and not its address, as `Documents` is for `Shared Documents` (Observed), either answer says besides where that library is | `--verbose` shows the requests; `status` in `--json` is 404 or 403 |
| A list is named by its path, such as `Lists/Tasks` | Asks by title first. On 404, for a name with `/` in it that is a path below the site, it asks `web/GetList('<path>')` for the id, as the `access` commands do, and reads the list by id. An answer about a list with another id is refused, and so is one whose `RootFolder/ServerRelativeUrl` is not that path, letter case apart, or is not sent. That SharePoint takes the path of a list's root folder there is Observed for `access`; a 404 for any other path is an Assumption. Only a 404 there leaves the first 404; any other failure is reported as itself | `--verbose` |
| The sign-in service repeats Graph's permission names in a person's token for SharePoint, and SharePoint's in one for Graph (Observed) | For a person, only `AllSites.*` counts as a permission of SharePoint. An app's have Graph's names (Docs), so there they count | `permissions` in `doctor --json` has `names`, `ofTheOtherApi`, `alsoNamed` and `namedByTheToken` |
| A filter on a column that the list does not have gets SharePoint's general code, which other mistakes get too | Does not name the cause. For a refusal with 400 or 500 and no code that it knows, `item list` with `--filter` or `--field` says where the column names are | The code is in the message |
| Whether a sign-in may ask who is in a group of the directory, and what comes back: the owners with the least permission and the group itself (each Observed on one tenant with one sign-in, which does not settle it for others), `userType` and `accountEnabled`, a hidden membership, a role's id (Docs or Assumption) | Asks unless the token names its permissions and none is enough. A refusal, a 404, a missing field and an empty answer each have their own words, and none fails the command | `directoryLookup` and `directoryGroups` (or `groups`) in `--json`: `memberPermission`, `ownerPermission`, `state`, `reasons`, `directoryNameSent`, `userFields`. `--verbose` says when nothing was asked and what was sent. `spo doctor`, "look inside directory groups" |
| "No access" may be 401, 403 or 404 | Classifies by code, and words 404 as "missing or hidden" | `status` in `--json` |
| A download may be served by any of the tenant's hosts | Accepts those and refuses others by name | `servedFrom`, or a `ForeignOrigin` error |
| Permission masks arrive as text or numbers | Reads both, and shows the raw halves | `high` and `low` in `spo access mine --json` |
| Graph's answer to a name that is taken is not documented (nor seen, because the look before it finds the name), and its pages disagree on whether `conflictBehavior` belongs in the body | Looks first, sends `fail` in the body as the example does, and reads back by name and id | `check` in `--json`, or an `AlreadyExists` error with status 409 |
| A new folder may not show at once (Assumption: it does) | Reads once, and reports `different` if it is not there | `outcome.reasons` in `--json` |
| Whether SharePoint checks `If-Match` again when an upload ends is not documented | Reads the file's ETag again just before each attempt at the last part | An error and a cancelled upload, or `unverified` if an earlier attempt may have arrived |
| Opening a session does not change the ETag of the file (Observed) | Stops if it has changed, and changes nothing | `--replace` would always say that the file has changed |
| SharePoint rewrites Office files before it answers the last part: that answer already has the new size and hash (Observed for a .docx and an .xlsx). The text and the cells came back the same byte for byte; the package's own lists changed and properties were added | Reports `rewritten-by-service`, exit code 0, and says that the content was not verified | `check` in `--json` |
| SharePoint may give an Office file a later version by itself after an upload (not seen in the read right after two uploads) | Cannot tell that from someone's edit, so it says `unverified` | `check` in `--json`, exit code 4 |
| Adding a file to a folder does not change the folder's ETag (Observed) | Warns in the plan that what is added may be deleted too | `warnings` in the plan |
| The ETag of a file holds its document id (Assumption) | `file delete` refuses the address of an open document if the id is not in the ETag | The error. A path works |
| A member that a group does not have and a number that a site has for nobody get 404 with `-1, Microsoft.SharePoint.Client.ResourceNotFoundException`; a principal to whom nothing is given gets 404 with `-1, System.ArgumentException`; a permission of a site that is gone gets 404 with `itemNotFound` from Graph (Observed, as an app; as a person who is a tenant administrator, Observed for the member and for the permission, and an Assumption for the principal of `access revoke` and for `admin site admin remove --gone`) | After a removal that the list no longer shows, asks for the one thing. Only a 404 with the code that was seen for that question counts as gone, compared whole, number and type name, and never by its words: `-2130575338, System.ArgumentException`, which a row that is not there gets, is not it; an answer that has the thing without what was taken away counts too. A 404 with any other code may be about something else, such as a file that was moved in that moment, and leaves the result `unverified`, exit 4. So does every other refusal, a 400 with `-2147024809` included | `removal` in `--json`: `asked`, `status` and `code`; one line in `--verbose` |
| Limit: a 404 with the same code might also be what SharePoint answers when the group's site, the site or the file, folder or row itself is gone. Seen: a group that is gone answers another code. Not tried for the others (Assumption: another code, or the list read fails first) | Asks only when the list of the same group, object or site was read a moment before and answered, so whatever holds the thing was there then. A site or file that goes in between could still be taken for "gone" | Nothing shows it. The list is in the trace of `--verbose` |
| The question about the one thing can be answered with something that does not fit: somebody else, a part of the roles, the same role twice, a principal and a member that disagree, or a success whose body cannot be read (not seen) | An answer that has the role says "still there", a part or not. Any other such answer is `unknown`, and then a list with a total does not make the result `verified`, because the two reads disagree. A total counts only beside a question that was refused or failed | `removal.asked`, `removal.proof` and the reason |
| The question about the one thing is also asked after a request without a clear answer, such as a timeout or a 503 | Asking is a read. Whatever it shows, the result is `unverified`, exit 4: the thing may be gone by this request or by somebody else's | `removal` in `--json`, and the reason |
| Graph documents the read of one permission of a site for an app only (Docs) | Asks all the same, and reports `unverified` on a refusal | `removal.status` in `--json` |
| A site does not answer a tenant administrator who may not open it (Observed, Q28), and `admin site admin remove` asks the site whether somebody is still an administrator | Reports `unverified` then, with the 403 | `removal.status` in `--json` |
| An administrator who took themselves away is refused by the site, unless they have access in another way (Observed for one site, as a person: `currentuser` said `IsSiteAdmin: true` before, and `siteusers` answered 403 with `-2147024891, System.UnauthorizedAccessException` after). That a site never refuses its own administrators in this way is Derived | `admin site admin remove` asks `currentuser` just before the request when it is oneself, and takes that 403 afterwards as proof only if the answer was yes | `removal.asked` in `--json`: `shutOut` |
| The lists of members, of who was given what, of a site's administrators and of the apps of a site come without a total (Observed: none of the recordings has one) | Never takes what such a list lacks for gone. With a total that agrees, it does, and does not need the question | `removal.listHadTotal` and `removal.proof` in `--json` |
| Graph documents no way to ask for the roles of one app on a site | `admin app-grant add` looks in the list, and its plan warns that a role may have been left out when the list had no total | `warnings` and `preflight` in the plan |
| A recycle bin answers 400, `-2147024809, System.ArgumentException`, about an entry that has left it (Observed) | Assumption: it always means that. Counts that code or a 404 as gone, only for an entry that could be read just before the restore, and only besides the item in its old place | `outcome.reasons` in `--json` |
| A restore answers 200 (Observed). A file and a folder were then in their old place, and `spo` reported `verified` for both (Observed) | Takes any other success as `unverified`, and looks in the old place | `check` in `--json`, exit code 4 |
| What a restore does when the name is taken is not documented | Looks for the plan and again just before it sends, and stops if it is | `AlreadyExists` |
| The upload address is on one of the tenant's own hosts (Observed for one tenant) | Refuses any other | `ForeignOrigin` |
| What a rename or a move does when the name is taken is not documented | Looks for the plan and again just before it sends, and stops if it is. Reads the file back by its id | `AlreadyExists`, or `check` in `--json` |
| A file that is moved takes the permissions of its new folder unless it has its own (Observed, with REST) | Says so in the plan | `spo access show` before and after |
| The status address of a copy is on one of the tenant's own hosts (Docs show an example of one; Observed within one library) | Asks no other, and looks in the new place instead | `--verbose` names the host |
| `resourceId` of a finished copy is the id that Graph gives the copy (Docs) | With another id there, the copy is not verified. Without one, size and hash both have to match | `check` in `--json` is `unverified` |
| A status address may answer with a redirect when the copy is done (Community) | Does not follow it, because it could also lead to a page to sign in, and looks in the new place | `--verbose` |
| A finished copy can take a moment to show (Community) | Looks up to five times more, two seconds apart, while the answer is 404 | `--verbose` |
| A copied Office file had the size and hash of the original, for two `.docx` and one `.xlsx` in one library (Observed). Whether SharePoint ever rewrites one is not known | Reports a difference as `rewritten-by-service` if it is the file that was made | `check` and `compared` in `--json` |
| SharePoint stores a choice that the column does not offer, although it allows no others, and a new row without a required column (both Observed) | Warns of both in the plan, and sends what was typed | `warnings` in the plan |
| Whether SharePoint refuses the id of a row that is not in the other list is not known | Reads that row first, and stops if it is not there. A lookup to a list in another site is refused for that reason (Assumption: not tried) | The message |
| Which column is written when a list has a person or lookup column `Owner` and another column `OwnerId` is not known | Refuses to write either | The message |
| No way to upload an empty file is documented | Refuses one | |
| Graph goes on listing a link after it has expired, and SharePoint no longer names it among who was given what (Observed, for one link for the organisation) | `link list` marks it as expired | `expiresAt` in `--json` |
| Graph shows somebody who does not own an item only the permissions that apply to them (Docs), and does not say so. That `ManagePermissions` is what it means by owning is an Assumption | Reads the caller's own mask, and without that permission exits 4 | `outcome.reasons` in `spo link list --json` |
| The `-admin` host needs a role besides `AllSites.FullControl` (Derived: without one, 403 for a site and its administrators) | Reports what it said | `spo doctor --json` |
| A sign-in that SharePoint does not treat as an administrator of the site is refused the whole recycle bin (Observed), and may be sent a part of the web's | On a refusal it reads the bin of the web, except for `--stage 2`, which the web does not have. Without `IsSiteAdmin` it exits 4 | `outcome.reasons` in `--json` |
| The login name and address of who made a sharing link's group (`Author/Name`, `Author/EMail`) may not be given by the site's list of users and groups | `link made` asks for them with the name. On 400 without a code that tells, it asks once more for the name alone | `makerFields` in `--json`: `name, login name and address` or `name only`. `--verbose` says that the second request was sent |
| Whether the list of users and groups is over the list-view threshold for a filter on `Title` | `link made` reads it like `item list` reads any list: the refused request is not sent again, and the rows are read in windows of ID | `readInWindows` in `--json`, the note, and a line on stderr |
| Where the item of a link is: a file, a folder, or neither in this web | `link made --with-paths` asks for a file with the id, and on 404 for a folder. 404 from both is `not found or hidden`; anything else is `not read`, with a reason and exit code 4 | `pathState` and `type` of each link in `--json` |
| Whether SharePoint takes a setting for sharing links in the same request as others, and whether it shows the new value at once (both Assumptions, Q30) | Sends what was asked for in one request, once. A refusal is an error with SharePoint's code. A value that is read back as before is `different`, exit 4, with the advice to give the command again later | `results.check` and `results.result.after.sharingDefaults` in `--json`, which has each setting as SharePoint sent it, beside `before`; the table of a run without `--json` has those that were asked about, the number with Microsoft's name in brackets; `--verbose` shows the request and the status |
| Whether SharePoint takes a setting for sharing links in the same request as others, and whether it shows the new value at once (both Observed for an app, for the four together and in pairs; an Assumption for a person and beside the other options, Q30) | Sends what was asked for in one request, once. A refusal is an error with SharePoint's code. A value that is read back as before is `different`, exit 4, with the advice to look before the command is given again; one that is not read back at all is `unverified` | `results.check` and `results.result.after.sharingDefaults` in `--json`, which has each setting as SharePoint sent it, beside `before`; the table of a run without `--json` has those that were asked about, the number with Microsoft's name in brackets; `--verbose` shows the request and the status |

## Recording a live session

Follow [section 11.1 of the specification](SPEC.md#111-first-session-on-the-live-machine), then fill
in this table, and change labels in the specification from Assumption to Observed.

**Record** status codes, error codes, field names and types, and which kind of account it was.
**Never record** names, addresses, ids, counts or anything else from the tenant. Never commit a
trace. `cargo test --test fixture_lint` catches many mistakes and not all.

| Question | How to find out | Answer |
|---|---|---|
| Q1 Global Reader on `-admin`? | `spo auth login --access admin-read`, then `spo admin site list`, `site get`, `site admins`, `deleted-site list` and `settings get --all` | Yes, for reading. Somebody with Global Reader as the only role read the settings, the storage, the sites with their use and old versions, one site, its administrators and the deleted sites (Observed). `admin app-grant list`, `admin version-limit show` and `admin version-trim status` got 403 (Observed). Such a reader opens a site without being a member and sees its lists and groups, but not its files: a library with 5 entries showed none, and who has access was refused (Observed; the list of groups is not in the recording `reader`). An account without any role got 403 for one site and its administrators, with the same permission in the token (Observed) |
| Q2 Which status for no access, missing, locked, archived? | `spo doctor --site` on one of each, `--json` | No access: 403 from both (`accessDenied`; `-2147024891`). Missing: 404 from both (`itemNotFound`; `-2147024894`). Archived, on two sites: 423 from Graph, `notAllowed` with the inner code `resourceLocked`, and 403 without a body from SharePoint. Read-only: 200 from both for reads, and 403 for every change. Locked against everybody (`NoAccess`): 423 from Graph as for an archived one, 403 without a body from SharePoint, and 500 with `-2130575247` for the question which site holds a path |
| Q3 Is a token for `-admin` given silently? | The same sign-in: `Hosts admin` | Yes, with one device code sign-in |
| Q4 Least permission for `-admin`? | Needs a second registration with less; leave it if there is none | Microsoft names `AllSites.FullControl` (Docs) |
| Q5 Can a person agree to `Files.ReadWrite` alone? | Ask the administrator for the user consent setting | Its policy seems to allow it (Derived). In a new tenant, `microsoft-user-default-recommended` is the policy for what people agree to for themselves. It includes every delegated permission and then excludes some, among them `Files.Read.All`, `Files.ReadWrite.All`, `Sites.Read.All` and `Sites.ReadWrite.All` of Microsoft Graph. `Files.Read`, `Files.ReadWrite`, and SharePoint's `MyFiles.Read` and `MyFiles.Write` are not excluded (Observed, in the policy). Not seen: somebody without a role who agrees |
| Q6 Masks of full control? | `spo access mine <a site you own> --json`: `high`, `low` | `High` 2147483647 and `Low` 4294705151 for the administrator of a OneDrive, in a browser, and on a site of the test tenant for a person and for an app (Observed, `tests/recordings/reading.json` and `app.json`). `Low` lacks the bit 262144, `AddAndCustomizePages`: no fault of the comparison, the mask really lacks it, and `access mine` names it in `missing`. Docs: a site that does not allow custom scripts takes that permission from everybody. Derived: that is why, since `DenyAddAndCustomizePages` was 2 on those sites (Observed). On a folder and on a row of the same site the app got `Low` 4294967295 (Observed, `access.json`, `row_access.json`). Both masks hold 28 kinds that have no name in the clients' source (11, 15, 16, 33 to 36, 42 to 62), and the masks of lesser roles held 16, 42 and 49 (Observed): `spo` lists them as `unnamed` and does not know what they allow |
| Q11 Which hosts serve downloads? | `spo file download … --json`: is `servedFrom` the tenant host, `-my`, or another? | The tenant host, for files on it, and `-my` for a file on a OneDrive (Observed) |
| Q12 Does an unmanaged device block downloads? | Only if the computer is unmanaged | In part. The setting of a site alone blocked none of what was tried. A site was set to no access (`ConditionalAccessPolicy` 2) in a tenant without a Conditional Access policy. After two minutes, and again after 24 hours, a person's sign-in still opened the site, listed its files and lists, and downloaded a file, as on a site without the setting (Observed, 30 December 2026). An app read the site and uploaded a file after the 24 hours (Observed). Limited access (1) stopped none of the same reads of the person, seen for two minutes only (Observed). Microsoft says that blocking relies on Conditional Access policies in Entra. Of the setting for the whole organisation it says that it can take 24 hours and does not reach people who are signed in already (Docs). This person was, so that may be a reason too (Assumption). Not seen: what `spo` gets where such a policy enforces it |
| Q13 Does `/shares` work read-only? | `spo file get <address> --verbose`: one request, or several? | Yes for a file and for a library, with `Files.Read.All` and `Sites.Read.All`. The address of a site gets 400 |
| Q14 Do size and hash match for Office files? | Download a `.docx`, an `.xlsx` and a `.pdf` | Yes, for one of each |
| Q15 What does the recycle bin show to someone who is not an administrator of the site, and is a long one sent whole? | `spo recycle-bin list <site> --json --verbose`, as each | In part. A sign-in that SharePoint does not treat as one: 403 for the whole bin, and the first stage of the web's own. A long one, to an administrator in a browser: thousands of entries at once and no link to more (Observed, on one site) |
| Q16 What does Graph answer when a new folder's name is taken? | On a site named for tests: two `folder create` runs at once, `--verbose` | HTTP 409 `nameAlreadyExists`, three times out of three; the other run made the folder (Observed) |
| Q17 What happens to a file that changes during an upload to it, and does opening a session change its ETag? | On a site named for tests: `file upload --replace --verbose`, and once with an edit in between | Opening a session leaves the ETag alone, and `--replace` works. A change of the title while 40 MiB were on their way gave the file a new ETag. `spo` looked before it completed the upload, cancelled it and exited 1; the content was the old one (Observed) |
| Q18 Does a restore work with this request, for an ordinary member too, and does adding a file to a folder change the folder's ETag? | On a site named for tests: `file delete`, `recycle-bin restore --verbose`; `file get` on a folder before and after an upload to it | It works for a member who does not administer the site, for a file and for a folder with what is in it. Adding a file leaves the folder's ETag alone |
| Q19 Do a rename, a move and a copy work as documented, where is the status address of a copy, and is an Office file rewritten? | On a site named for tests: `file rename`, `file move` and `file copy` with `--verbose --json`, for a `.txt` and a `.docx`, and once to another library |  Within one library: a rename, a change of letter case alone, a move and copies of five files (`.txt`, `.docx`, `.xlsx` and 12 MiB) were each `verified`. The status address was on the site's own host and said `completed` when first asked. The copied Office files had the size and hash of the originals (Observed). A copy to another site was `verified` too, and its status was asked three times (Observed). A copy of a file with permissions of its own did not have them, and followed its folder (Observed). Not seen: a copy that fails |
| Q20 Does an app sign in with its certificate, and what do `/_api/web/currentuser` and the `-admin` host answer it? | `spo auth login --certificate`, then `spo doctor`, with an app for `Sites.Selected` | An app with `Sites.FullControl.All` for both APIs signed in, got a token for each of the four hosts, and could read the `-admin` host. `currentuser` is `app@sharepoint`, and a site administrator (Observed). An app for `Sites.Selected` alone signed in too. Without a grant every read was 403. With `read` it read files, lists and groups; with `write` and `manage` it also made and deleted a folder. Who has access was 403 for all three. With `fullcontrol` it could change that, the groups, and which other apps may use the site. `GetWebUrlFromPageUrl` at the tenant's first site stayed 403, and below its own site it answered (Observed) |
| Q21 Do the row writes work as written above? Is the version in the `ETag` header? Is a missing row a 404? Does a date come back in the form in which it was sent? | In a list made for tests: `spo item create`, `item set`, `item delete`, each with `--verbose --json` |  Yes, for text, choice, number, yes/no and date columns of one list (Observed): 201 for a new row, 204 for a change, 200 for a delete, and then 404 `-2130575338`. A date comes back as it was sent, and an emptied column as null. Of four changes at the same time one was stored and three got 412. In a library, the title of a file was written and emptied, and each time the file got a new version in its ETag (Observed). Text, number, choice and date columns of a file were written and emptied too (Observed). In another list, a currency column and a calculated one behaved, and `spo` sends nothing for a calculated one. SharePoint takes a row without a column that is required, and a choice that the column does not offer (Observed) |
| Q22 Do links work as written above? Is the end that was asked for the one that is shown? Does the item always get permissions of its own, which `link revoke` relies on? | On a made-up file: `spo access mine`, `spo link create`, `spo link list --json`, `spo link revoke`, `spo access broken` |  On a file, by an account that may not manage permissions: links for the organisation were made, one with an end, which was then shown, and revoked. The file had permissions of its own by then (Observed). On a folder, a link for the organisation was made, given again when asked for a second time, and revoked. Graph shows it on a file in the folder too, with an empty `inheritedFrom`, although its documentation says that SharePoint does not send that; `link revoke` on that file sent nothing and said to name the folder (Observed). A link for anyone opened a file without a sign-in, kept its end to the second, and stopped working when it was revoked. On a new communication site it was refused with 403 `notAllowed`, because the site does not allow it (Observed). A new link on a file or a folder also makes SharePoint break the inheritance of the whole library, which stays so after a revoke; `docs/safety.md` says what follows. A break or a grant on a file did not do that (Observed) |
| Q23 Do the group writes work as written above, and which permission do they need? What does SharePoint answer for a person who does not exist, and with which login name for a guest? | In a group made for tests: `spo group member add` and `remove` with `--verbose --json` | Yes, with `AllSites.FullControl` (Observed). Somebody new to the site is made known to it. A person who does not exist: 404 with `-2130575276`. Just after a site is made its groups have other names for some seconds, so a name can get a 404. Until 0.1.0-rc.19 a guest was not found by their own address, only by their login name with `#ext#`. Since the lookup of an address, a guest whom the site knows is added by their own address (Observed, 30 December 2026); to remove them the login name with `#ext#` is still needed. Both work before they have accepted the invitation (Observed) |
| Q24 Do the permission writes work as written above, on a library, a folder and a file, and which permission do they need? Does a break with a copy leave exactly the same roles? Does what is below and has permissions of its own keep them? Does a row give its `GUID` when asked by path? | On made-up files: `spo access break-inheritance`, `grant`, `revoke` and `restore-inheritance` with `--verbose --json` |  Reading a file's `GUID` by its path works (Observed). An account without `ManagePermissions` got a 403 when it read who was given what, and nothing was sent (Observed). With `AllSites.FullControl`, on a folder and a file: a break left the same roles, a grant and a revoke changed one role each, and what was below with permissions of its own kept them when those above changed (Observed). Afterwards an entry with Limited Access stays on the site. On a library each of the four worked as well (Observed) |
| Q25 Does a link for named people work with one request? Under which address does Graph name them, is whoever made it among them, and does an equal link take on new people? | On a made-up file: `spo link create --scope people --to` your own address, with `--verbose --json` |  Yes, for one person, the maker of the link, on one file (Observed): 201, and the link names exactly them. Graph gives the address that was asked for as the login name, and `email` can be another one. An equal link gives the first one again, with a 200. Revoking it: 204, then 404. A link for two people works too. An equal link for more people is the same link, and takes them on. The maker is not named when it is for somebody else. An address that nobody has: 400 `invalidRequest`. A guest gets the same answer on a site that allows nobody from outside, and a link by their own address on one that does (Observed) |
| Q26 Does `getAllSites` send OneDrive sites and subsites, how does it name the next page, and what does an app for `Sites.Selected` get? | Signed in as an app: `spo admin site list --with-onedrive --json --verbose` | It sends OneDrive sites. New sites come late: one was still missing after 75 minutes (Observed). A new tenant refuses to make a subsite (Observed). An app for `Sites.Selected` gets 403 (Observed). Not seen: subsites, a next page |
| Q27 Are people, lookups, links and several choices written, read back and emptied as described above? | In a list made for tests, with such columns: `spo item create` and `item set`, with `--verbose --json` | Yes, in one list (Observed). Two people in one column, and one and two rows of another list, were written, read back and emptied as well (Observed) |
| Q28 Do the commands that change sites and the tenant work for a person with the role SharePoint Administrator, as they do for an app? Does a site that is locked take a new role for an app? | On a site made for tests: `spo admin site create`, `admin site admin add --me`, `admin site set`, `admin site delete` and `admin deleted-site restore`, with `--verbose --json` | Yes, for a Global Administrator, with the same answers as for an app (Observed). Being one did not open somebody else's site: 403, until `--me`, and again after `admin site admin remove --me`. `admin app-grant` worked on a site that they administer, without `Sites.FullControl.All` in the token, and was 403 on the other. A site that is read-only took a new role for an app and gave it up. Somebody with the role SharePoint Administrator and no other got the same exit code at every one of the 51 steps (Observed). For `app-grant` Microsoft asks for a role in the tenant and membership of the site (Docs) |
| Q29 What do SharePoint and Graph answer when the one thing that was removed is asked for: a member that the group no longer has, a principal with no role left, an entry of a site that is no administrator any more, and a permission of a site that was deleted? Does Graph answer a person? | On the site made for tests, with `--verbose --json`: `spo group member remove`, `access revoke` of an only role and of one role of two, `admin site admin remove` with and without `--gone` and with `--me`, and `admin app-grant remove`, as an app and as a person | As an app (Observed, 30 December 2026): 404 with `ResourceNotFoundException` for the member and for a number that the site has for nobody, 404 with `System.ArgumentException` for the principal, 200 with `IsSiteAdmin: false` for the former administrator, and 404 `itemNotFound` from Graph. Every removal was `verified`, exit 0, and ten steps of six scenarios are recorded with the question. As a person who is a tenant administrator (Observed, 30 December 2026, five recorded steps): the same 404 with `ResourceNotFoundException` for the member, a guest included; the former administrator still at the site with `IsSiteAdmin: false`; and 404 `itemNotFound` from Graph for the permission, so Graph does answer a person there. All `verified`. For a site that the administrator may not open, the site refuses the question with 403 `-2147024891, System.UnauthorizedAccessException`, and the result is `unverified`, exit 4. Open: `access revoke` and `admin site admin remove --gone` as a person |
| Q30 Does `PATCH SPO.Tenant/sites('{id}')` take `DefaultSharingLinkType`, `DefaultLinkPermission`, `DefaultLinkToExistingAccess` and `DisableCompanyWideSharingLinks`, alone and together, with the numbers above? Does the site show the new value at once? Does the sharing window then offer what was set, and what does it offer when `DefaultShareLinkScope` says something else? Can a site that had 0 for `DisableCompanyWideSharingLinks` get it back? | On a site made for tests: each option of `spo admin site set` alone with `--json --verbose`, then all four together, then back; `spo admin site get --json` in between; and the sharing window of a file in the site | In part (Observed, as an app with full control, 30 December 2026). Yes for the request: type 0 to 2 with permission 0 to 1 in one `PATCH`, existing access false to true with `DisableCompanyWideSharingLinks` 2 to 1 in one, and all four back to 0, 0, false and 2 in one. Each was accepted, read back at once and `verified`. `DefaultShareLinkScope` -1, `DefaultShareLinkRole` 0 and `DefaultMainLinkScope` 1 stayed as they were throughout. Open: what the sharing window then offers, so what the numbers mean; a site that had 0 for `DisableCompanyWideSharingLinks`; a person's sign-in; and one of the four beside another option |
