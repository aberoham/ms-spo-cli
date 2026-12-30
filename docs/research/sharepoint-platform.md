# SharePoint Online research for the `sharepoint` Rust CLI

Compiled 2026-12-27. No tenant was touched. Labels: **Docs** = Microsoft page read directly; **Community** = PnP/rclone/Q&A/forum/third-party or source code of the cloned clients; **Inferred** = my reasoning, untested; **Search** = seen only in a search summary, page not opened. Dates in brackets are the page's own `updated_at` (not necessarily the date the statement was written).

Local source refs: cli-microsoft365 at commit e824287b (2026-12-23), office365-rest-python-client clone; both under the project's `research/`.

URL prefixes: `L` = https://learn.microsoft.com/en-us

---
## 1. API surfaces

| Surface | Audience | Unique value | Label |
|---|---|---|---|
| Graph v1.0 sites/drives/lists/permissions | graph.microsoft.com | First choice; known resource-unit cost; delta; upload sessions; app grants | Docs: L/graph/api/resources/site [2025-12-09]; throttling page |
| Graph v1.0 `/admin/sharepoint/settings` GET/PATCH | graph | About 30 tenant settings (sharingCapability, domain lists, idle sign-out, OneDrive retention, site creation). A subset of Set-SPOTenant | Docs: L/graph/api/resources/sharepointsettings [2025-12-03] |
| Graph beta site create/archive/unarchive, `lockState`, site `recycleBin`, `siteCollection.archivalDetails` | graph | New admin operations; beta is "not supported in production" | Docs: L/graph/api/resources/site?view=graph-rest-beta [2026-02-06] |
| SharePoint REST `_api` | {tenant}.sharepoint.com | SharePoint groups, role assignments, inheritance, recycle bin, features, hub join, version policy, webhooks | Docs: L/sharepoint/dev/sp-add-ins/get-to-know-the-sharepoint-rest-service |
| `_api/v2.0` | {tenant}.sharepoint.com | Same back end as Graph sites/drives/lists, using a SharePoint token. Adding `$whatif` to a Graph call shows the underlying URL | Docs: L/sharepoint/dev/apis/sharepoint-rest-graph [2022-06-29, old] |
| CSOM `/_vti_bin/client.svc/ProcessQuery` | site or -admin host | XML batches; still the route PnP CLI uses for site list, site set, tenant settings, deleted sites, archive | Community: code |
| Tenant admin REST `_api/SPO.Tenant/...` and `_api/Microsoft.Online.SharePoint.TenantAdministration.Tenant/...` | {tenant}-admin.sharepoint.com | JSON alternative to CSOM for many admin methods; not documented on Learn as a REST API (none found) | Community: code |
| Search REST `_api/search/query` / Graph `/search/query` | SP / graph | Security-trimmed discovery; for a delegated user the practical way to find sites | Docs: L/graph/api/search-query [2025-07-23] |
| `_api/SPSiteManager/create|delete|status` | {tenant}.sharepoint.com | Supported creation of communication and group-less team sites. Status 0 not found, 1 provisioning, 2 ready, 3 error, 4 URL exists. App-only requires `Owner` | Docs: L/sharepoint/dev/apis/site-creation-rest [2025-01-16] |
| `_api/GroupSiteManager/CreateGroupEx` | {tenant}.sharepoint.com | Group-connected sites. PnP docs: fails app-only with "Insufficient privileges"; create the M365 group first | Community: cli-microsoft365 docs `spo/site/site-add.mdx` |
| Graph Data Connect | Azure pipeline | Bulk tenant datasets; not an interactive API. Out of scope for a CLI | Docs: L/graph/data-connect-concept-overview [2025-08-06] |
| SharePoint Embedded | graph `/storage/fileStorage` | Separate container platform, not SPO sites; needs FileStorageContainer.Selected and container-type registration. Out of scope for v1 | Docs: L/sharepoint/dev/embedded/overview [2026-11-19] |

CSOM, JSOM and SharePoint REST are explicitly **not** retired. Microsoft's order for server-side code: Graph first, then SharePoint REST or CSOM where Graph lacks the function. Docs: L/sharepoint/dev/sp-add-ins/add-ins-and-azure-acs-retirements-faq [2026-10-28].

### Site-admin operations: Graph or `-admin`?

| Operation | Graph today | Otherwise |
|---|---|---|
| List all sites | **App-only only**: `GET /sites`, `/sites/getAllSites`, `/sites/delta`. Delegated "Not supported" on all three. Docs: L/graph/api/site-list [2026-06-06], site-getallsites [2025-11-13], site-delta [2026-01-20] | Delegated admin: `-admin` GetSitePropertiesFromSharePointByFilters (CSOM or REST). Community |
| Per-site storage used | `drive.quota` per library, or usage report (L/graph/api/reportroot-getsharepointsiteusagedetail) | StorageUsage/StorageMaximumLevel on -admin SiteProperties |
| Set storage quota | No Graph route found | -admin |
| Per-site sharing capability | No Graph route found (tenant-wide only) | -admin SiteProperties.SharingCapability |
| Lock state | Beta property `lockState` on site; no documented site PATCH method found | -admin LockState (NoAccess/ReadOnly/Unlock) |
| Site admins | No Graph route found | On the site: `_api/web/siteusers` IsSiteAdmin; tenant: `_api/SPO.Tenant/GetSiteAdministrators`, `_api/SPOInternalUseOnly.Tenant/SetSiteSecondaryAdministrators` (note the namespace) |
| Deleted sites list/restore/purge | No Graph route found. `/sites/delta` reports deletions; beta `recycleBin` holds items inside a site | -admin GetDeletedSiteProperties, RestoreDeletedSite, RemoveDeletedSite |
| Tenant settings | v1.0 GET/PATCH, subset | -admin for the rest |
| Create site | Beta `POST /sites` (202 + Location to poll) | SPSiteManager |
| Archive/unarchive | Beta; SharePoint Administrator is least role | -admin CSOM |
| Delete site | No Graph route found (learn.microsoft.com site-delete is 404) | SPSiteManager/delete, -admin RemoveSite; group site: delete the group |

"No Graph route found" means absent from the v1.0 and beta `site` method lists on the dates shown, not proof that none exists.

`_api/SPOInternalUseOnly.Tenant` is named as internal. Treat all -admin REST as unversioned: capture fixtures, tolerate unknown fields, provide a CSOM fallback. (Inferred)

---
## 2. Authentication

- **Audiences.** Each host is its own resource; ask for `{resource}/.default`. PnP CLI caches one access token per resource origin. Community: `src/Auth.ts`.
- **One refresh token, many resources: yes.** "Refresh tokens are bound to a combination of user and client, but aren't tied to a resource or tenant." Docs: L/entra/identity-platform/refresh-tokens [2026-12-10]. Consent for both the Graph and the SharePoint resource is needed. A Conditional Access policy on SharePoint can still force interaction for one audience. (second sentence Inferred)
- **Refresh lifetime.** 90 days for member users on public clients; direct-SAML federated guests on public clients 12 hours. Same page.
- **App-only to SharePoint REST/CSOM needs a certificate.** "you must use a certificate". Docs: L/sharepoint/dev/solution-guidance/security-apponly-azuread [2026-11-18]. With a secret, SharePoint answers "Unsupported app only token", reported as 401. Search/Community: L/answers/questions/2120929. Graph accepts a secret, so the same app can work on Graph and fail on REST.
- **Two permission catalogues.** Graph `Sites.*` and SharePoint-resource `AllSites.*` (delegated) / `Sites.*` (app) are separate consents, including `Sites.Selected`, which exists in both. Docs: L/sharepoint/dev/sp-add-ins-modernize/understanding-rsc-for-msgraph-and-sharepoint-online [2026-10-28].

### Graph scopes (Docs: L/graph/permissions-reference [2026-12-24])
| Scope | Admin consent, delegated |
|---|---|
| Files.ReadWrite, Files.Read.All, Files.ReadWrite.All, Sites.Read.All, Sites.ReadWrite.All, Sites.Manage.All, Sites.Selected | No per this table, but see consent policy below |
| Sites.FullControl.All, Sites.Create.All, Lists./ListItems./Files.SelectedOperations.Selected, SharePointTenantSettings.*, TermStore.*, Reports.Read.All | Yes |

All application permissions need admin consent.

### Managed consent policy
"Let Microsoft manage your consent settings", the default for new tenants, blocks user consent to Files.Read.All, Files.ReadWrite.All, Sites.Read.All, Sites.ReadWrite.All and many mail/calendar/chat scopes. Docs: L/entra/identity/enterprise-apps/manage-app-consent-policies [2026-12-07]. Announced as MC1097272, rollout mid-July to August 2025 (Search: https://mc.merill.net/message/MC1097272).
- The list does **not** include `Files.ReadWrite`, `Files.Read`, `Sites.Selected` or `Sites.Manage.All`. A Files.ReadWrite-only OneDrive mode could therefore remain user-consentable. (Inferred; test it)
- Contradiction: permissions-reference says "AdminConsentRequired: No" for Files.Read.All and Sites.Read.All. That is the scope's own flag; tenant policy overrides it.

### Selected permissions (Docs: L/graph/permissions-selected-overview [2026-02-26])
- Three steps: consent the scope, grant on the resource (`POST .../permissions`), obtain a token carrying the scope. Any one missing means no access.
- Roles: read, write, owner, fullcontrol. Work in delegated and application modes.
- List/item/file grants break inheritance and use up unique scopes. Site grants do not.
- Deleting a list grant removes access to all its items, even individually granted ones.
- **Who can grant a site**: Sites.FullControl.All; in delegated mode the user must hold an admin role (SharePoint Administrator or higher) **and** be a member of the target site. Docs: L/graph/api/site-post-permissions [2026-10-10].
- `POST /sites/{id}/permissions` creates application grants only, never user permissions. Same for lists.
- `Sites.Create.All`: the app automatically gets Sites.Selected + FullControl on sites it creates. Docs: permissions-reference; https://devblogs.microsoft.com/microsoft365dev/sharepoint-site-creation-in-microsoft-graph/ (2025-11-24).
- **Contradiction**: the overview says granting on a list needs Sites.FullControl.All (or Sites.Selected+FullControl/Owner); `list-post-permissions` [2026-08-05] says Sites.ReadWrite.All is enough.
- **Contradiction**: site-archive page lists delegated Sites.Archive.All; permissions-reference shows no delegated identifier for it.

### Retired authentication
- **Azure ACS app-only: retired 2026-04-02**, no extension, all clouds (new tenants since 2024-11-01). Docs: L/sharepoint/dev/sp-add-ins/retirement-announcement-for-azure-acs [2026-10-28]. Do not build AppRegNew/AppInv flows.
- **IDCRL: blocked by default 2026-02-16, permanently from 2026-05-01.** Docs: https://devblogs.microsoft.com/microsoft365dev/migrating-from-idcrl-authentication-to-modern-authentication-in-sharepoint/ . The archived notice was edited 2026-05-13: rollout had begun, "100% production coverage in the next few weeks" (https://mc.merill.net/message/MC1184649). Set-SPOTenant docs still describe LegacyAuthProtocolsEnabled as default True (stale).
- **App catalog**: from **2027-01-31** app-only package add/update needs SharePointTenantSettings.ReadWrite.All on the SharePoint resource; Sites.ReadWrite.All alone stops working. Docs: security-apponly-azuread; L/sharepoint/dev/spfx/tenant-app-catalog-app-only-permissions [2026-11-18].

### Access controls that look like client bugs
| Control | Effect | Source |
|---|---|---|
| Unmanaged device "limited, web-only" | Files can be previewed but not downloaded; up to 24 h to take effect; can be per site or via label | Docs: L/sharepoint/control-access-from-unmanaged-devices [2026-07-01] |
| Conditional Access claims challenge | Graph 403 `insufficient_claims`; CAE 401 with claims challenge | Docs: L/graph/errors; L/entra/identity/conditional-access/concept-continuous-access-evaluation-workload |
| Restricted Access Control | Users outside the control group are denied even with direct permission or link; up to 1 h; private/shared channel sites need their own policy | Docs: L/sharepoint/restricted-access-control [2026-08-18] |
| Restricted Content Discovery | Hides from org-wide search/Copilot; permissions unchanged. So "not in search" is not "no access" | Docs: L/sharepoint/restricted-content-discovery [2026-10-31] |
| Restricted SharePoint Search | **Retiring; new enablement blocked since 2026-07-31**; not a security boundary | Docs: L/sharepoint/restricted-sharepoint-search [2026-08-18] |

RAC/RCD need SharePoint Advanced Management licensing (a Copilot licence in the tenant or the add-on). Docs: L/sharepoint/sharepoint-advanced-management-prerequisites [2026-08-18].

---
## 3. Permission model

- **SharePoint Admin and Global Admin have no automatic access to site or OneDrive content**, but can grant it to themselves. Role changes take about an hour. Docs: L/sharepoint/sharepoint-admin-role [2026-07-01].
- **Global Reader**: "read access to SharePoint Online PowerShell cmdlets and Read APIs"; OneDrive admin center unsupported. Docs: L/entra/identity/role-based-access-control/permissions-reference [2026-12-23]. Graph tenant settings GET lists Global Reader. Docs: L/graph/api/sharepointsettings-get [2026-01-20]. **Contradiction (Community)**: PnP CLI docs require SharePoint/Global Administrator for tenant settings list and deleted-site list.
- **New roles**: SharePoint Advanced Management Administrator (all SharePoint Admin actions, sees names/paths/URLs without content, can remove permissions), SharePoint Backup Administrator, SharePoint Embedded Administrator. Same Entra page.
- **Site admin** (was site collection admin): Full Control plus recycle bin, search, features; reaches items even where inheritance is broken. **Site owner**: Full Control but can be locked out by broken inheritance (second half Inferred). **Members** edit; **visitors** read. Docs: L/sharepoint/site-permissions [2026-08-26].
- **M365 group owners are automatically site admins; group members are site members.** People added only to the SharePoint group get no group services. Same page. So `site admins list` must expand the group owners claim. (Inferred)
- **Private/shared channel sites**: separate site collections; permissions managed only in Teams, read-only in SharePoint. Docs: L/sharepoint/modern-experience-sharing-permissions, L/sharepoint/teams-connected-sites [2026-07-06].
- **Inheritance**: breaking copies the parent's permissions. Sharing or unsharing a parent pushes a one-time change to children, even broken ones. Docs: L/sharepoint/what-is-permissions-inheritance.
- **Limits**: 50,000 unique scopes per list supported, 5,000 recommended. Above 100,000 items you cannot break or restore inheritance on the list, library or folder itself; items still can. Docs: SharePoint limits [2026-10-07].
- **Limited Access**: assigned automatically on ancestors when one item is shared; cannot be assigned directly. Docs: L/sharepoint/understanding-permission-levels. Filter it by default in listings but offer a flag. (Inferred)
- **Sharing links**: scopes `anonymous`, `organization`, `users`; if scope is omitted the tenant default applies, so always send it. Graph-created links do not expire unless policy enforces it. Docs: L/graph/api/driveitem-createlink [2026-08-04].
- An organization link does not grant everyone access up front; access starts on redemption. Changing scope/permission in the current UI keeps the same URL ("hero link"). Lowering access means changing every source. Docs: L/sharepoint/shareable-links-anyone-specific-people-organization [2026-12-09]. The Graph createLink/invite/permission pages do not mention hero links.
- **Hidden `SharingLinks.*` groups**: links are backed by site groups. Community only (Search: L/answers/questions/5147564); no official description of the naming found.
- **Graph permission objects**: SharePoint does not return `inheritedFrom`; use `grantedToV2`/`grantedToIdentitiesV2`. Docs: L/graph/api/resources/permission [2026-10-08]. To report inheritance you need REST `HasUniqueRoleAssignments`. (second sentence Inferred)
- **Everyone except external users**: includes all org members, excludes guests; people-picker visibility on by default. Docs: Set-SPOTenant -ShowEveryoneExceptExternalUsersClaim [2026-11-11].
- **Guests**: Entra B2B integration is mandatory for commercial tenants since May-July 2026. **SharePoint OTP retires from October 2026**: old specific-people links fail for recipients without a B2B guest account. Docs: L/sharepoint/sharepoint-azureb2b-integration and /faqs-odspintegrationwithentrab2b [2026-10-07].
- **Container sensitivity labels** can set privacy, external sharing, unmanaged-device access and default link, so a site setting may be label-controlled. Files do not inherit them. Docs: L/purview/sensitivity-labels-teams-groups-sites [2026-12-08].
- **Lock states**: Unlock, ReadOnly, NoAccess (403 unless a redirect is set); root site cannot be locked. Docs: L/sharepoint/manage-lock-status [2026-07-01]. Graph beta enum adds lockedNoAdditions.
- **Retention**: deleting a library, list or site under retention errors; edits/deletes copy to the hidden Preservation Hold library; items in NoAccess/ReadOnly sites cannot be deleted. Docs: L/purview/retention-policies-sharepoint [2026-12-18].
- **Deleted sites** kept 93 days; other group resources only 30. Docs: L/sharepoint/delete-site-collection.
- **Intersection rule**: delegated access = app permission ∩ user permission; app-only = app permission alone. Docs: permissions-selected-overview.

### Which permission each SharePoint call needs
Read on 2026-12-28.

- Permission levels: of those on a team site, only Full Control has Enumerate Permissions and Manage Permissions; Manage Hierarchy, on publishing sites, has them too. Docs, for SharePoint Server 2013 to Subscription Edition: https://learn.microsoft.com/en-us/sharepoint/sites/user-permissions-and-permission-levels
- App rights Read, Write, Manage, FullControl "correspond to the default user permission levels of SharePoint: Reader, Contributor, Designer, and Full Control". Docs, for add-ins, which ended in SharePoint Online on 2026-04-02: https://learn.microsoft.com/en-us/sharepoint/dev/sp-add-ins/add-in-permissions-in-sharepoint
- User and app must both have the permission. Docs, for add-ins: https://learn.microsoft.com/en-us/sharepoint/dev/sp-add-ins/add-in-authorization-policy-types-in-sharepoint
- Admin APIs on behalf of a user: `AllSites.FullControl`; without one: `Sites.FullControl.All`. Docs: https://learn.microsoft.com/en-us/sharepoint/dev/sp-add-ins/sharepoint-admin-apis-authentication-and-authorization
- Role assignments: `AllSites.Read` and `AllSites.Manage` got 403, `AllSites.FullControl` with an owner worked, and with a member got 403. Community: https://robwindsor.hashnode.dev/sharepoint-rest-api-working-with-permissions
- `HasUniqueRoleAssignments` of a site, list or item, and `EffectiveBasePermissions`: `AllSites.Read`. Community: the same page.
- Role assignments: 403 with anything but FullControl. Community: https://docs.glean.com/connectors/native/sharepoint/security/faq
- cli-microsoft365 at e824287b names `AllSites.FullControl` for `file roleassignment list`, `listitem get --withPermissions`, `group member add` and `remove`, and every command that changes roles or inheritance. `file get`, `folder get` and `list get` name `AllSites.Read` and do not mention their `--withPermissions`. Community.
- office365-rest-python-client at 371c3d6f declares read for `get_role_assignments` and manage for changing them, without a test that shows it. Community.

### Persona x operation
D = documented; I = inferred from the rules above, not tested. 403 v 404 for unauthorised objects is not documented for SharePoint; Graph's error page only gives generic meanings.

| Operation | Ordinary user | Site owner / site admin | SharePoint Admin (delegated) | Global Reader | App: Sites.*.All | App: Sites.Selected |
|---|---|---|---|---|---|---|
| Read/write files in own sites | Yes (D) | Yes (D) | Only where they have site access (D) | Only where they have site access (I) | Yes (D) | Granted sites only (D) |
| Enumerate all sites, Graph | No (D) | No (D) | **No** (D) | No (D) | Yes (D) | Not listed as allowed (D) |
| Enumerate all sites, -admin | No (I) | No (I) | Yes (D, via cmdlets) | Should work (D), disputed (Community) | Cert + SharePoint Sites.FullControl.All (Community) | No (I) |
| Discover sites by search | Trimmed results (D) | Trimmed (D) | Trimmed, not tenant-wide (I) | Trimmed (I) | Read.All sees all content (D) | Unknown |
| Read tenant settings, Graph | No (D) | No (D) | Yes (D) | Yes (D) | SharePointTenantSettings.Read.All (D) | No (D) |
| Write tenant settings | No (D) | No (D) | Yes (D) | No (D) | ReadWrite.All (D) | No (D) |
| SharePoint groups (REST) | Limited read (I) | Yes (D) | After adding self as site admin (D) | No (I) | Cert + FullControl (I) | Cert + fullcontrol grant (I) |
| Role assignments (REST); the app needs `AllSites.FullControl` | No (I) | Yes (D) | After adding self as site admin (D) | No (I) | Cert + FullControl (I) | Cert + fullcontrol grant (I) |
| Quota, lock, site sharing, deleted sites (-admin) | No (D) | No (D) | Yes (D) | Read only (I) | Cert + FullControl (Community) | No (I) |
| Grant app to site | No (D) | No unless also admin (D) | Yes, and must be a site member (D) | No (I) | FullControl.All (D) | No at site level (D); yes for lists/items if owner/fullcontrol (D) |
| SharePoint REST using a client secret | n/a | n/a | n/a | n/a | Rejected (D) | Rejected (D) |

---
## 4. Limits

**Throttling** (Docs: L/sharepoint/dev/general-development/how-to-avoid-getting-throttled-or-blocked-in-sharepoint-online [2026-08-10])
- Graph cost: 1 unit single get, delta with token, download; 2 for lists, create, update, delete, upload; 5 for anything on permissions, including `$expand=permissions`. REST/CSOM cost more and are not published.
- App per tenant: 1,250 units/min and 1.2M/day (0-1,000 licences) up to 6,250/min and 6M/day (50,000+). User: 3,000 requests/5 min; 50 GB in, 100 GB out per hour. Tenant: 18,750-93,750 units/5 min. Certain sharing APIs: 300/5 min per app.
- 429 = you exceeded a limit; 503 = service busy, or a sustained block. Both carry Retry-After. Throttled calls still count.
- Search: 25 requests/s app-only with Sites.Read.All; 10/s per delegated user.
- Repeatedly probing OneDrive sites that do not exist can throttle the client IP.
- User-Agent: `NONISV|Company|App/Version` or `ISV|Company|App/Version`.
- **Contradiction inside the page**: the summary recommends using `RateLimit` headers, while the RateLimit section says SharePoint "does not return or support" them. Rely on Retry-After; parse RateLimit only if present.

**Sizes** (Docs: L/office365/servicedescriptions/sharepoint-online-service-description/sharepoint-online-limits [2026-10-07]): 30M items per list/library; 250 GB per file; 250 MB list attachment; 400-character decoded path; 25 TB per site; 2M sites; 2,000 lists+libraries per site; 2,000 hubs; 10,000 groups per site, 5,000 users per group; 50,000 major/511 minor versions; copy/move 100 GB and 30,000 files.
**List view threshold** about 5,000, not changeable online; filter on indexed columns. Docs: support.microsoft.com "Manage large lists and libraries" [2026-12-01]. Graph listItem: only one indexed field per filter. Docs: L/graph/api/listitem-list.
**Names**: `_vti_` anywhere, desktop.ini, `~$` prefix, CON/PRN/etc. blocked. Docs: support.microsoft.com restrictions page [2026-12-21].

**Uploads** (Docs: L/graph/api/driveitem-createuploadsession [2026-12-03]): simple PUT up to 250 MB; session recommended above 10 MiB; chunks multiple of 320 KiB, each request under 60 MiB, 5-10 MiB recommended, sequential; do not send Authorization on chunk PUTs (may 401); 416 = already received, query status; 404 = start over; conflicts surface on the last chunk; app-only cannot replace a file protected by a sensitivity label.

**Batch**: Graph 20 per batch, responses unordered, each charged and throttled separately (L/graph/json-batching [2025-02-26]). SharePoint `$batch` is multipart, single-site, case-sensitive URLs, **not transactional** even within a ChangeSet (L/sharepoint/dev/sp-add-ins/make-batch-requests-with-the-rest-apis [2026-10-28]); that page gives no maximum. PnP splits at 100 (Community).

**Integrity**: quickXorHash is the practical hash; sha256Hash "isn't supported" (Docs: L/graph/api/resources/hashes [2025-04-09]). SharePoint rewrites uploaded Office files (property promotion), changing size and hash. Community: https://rclone.org/onedrive/ , https://forum.rclone.org/t/problems-copying-docx-files-to-sharepoint/53922 (June 2026), L/answers/questions/513739. No official Learn statement found. So a post-upload mismatch on Office files must not be reported as corruption or trigger a retry loop.

**Webhooks** (SharePoint): at most 180 days, 5 retries 5 minutes apart (L/sharepoint/dev/apis/webhooks/overview-sharepoint-webhooks [2022-09-26]).
**Eventual consistency**: RCD, RAC, role changes, unmanaged-device policy and storage totals all lag (hours to 48 h) per the pages above.

---
## 5. Retirements and changes 2025-2027

| Date | Change | Source |
|---|---|---|
| 2025-07/08 | Managed consent policy blocks user consent to *.All files/sites scopes | MC1097272 (Search); Entra page (Docs) |
| 2025-10-31 | SP.Utilities.Utility.SendEmail retired | https://devblogs.microsoft.com/microsoft365dev/retirement-of-the-sharepoint-sendemail-api (date from Search) |
| 2025-11-24 | Site creation and Sites.Create.All arrive in Graph beta | devblogs (Docs) |
| 2026-04-02 | ACS and SharePoint Add-ins end; ACS remote event receivers stop | Docs |
| 2026-05-01 | IDCRL permanently blocked | Docs |
| 2026-05 to 07 | Entra B2B integration forced on (commercial) | Docs |
| 2026-07 | SharePoint Alerts stop working | Docs: https://support.microsoft.com/en-us/sharepoint/admin/sharepoint-alerts-retirement [2026-12-03] |
| 2026-07-01 | 365-day nonpayment clock for unlicensed OneDrives; read-only day 60, archived day 93; deletion no earlier than 2027-07-01; not EDU/GCC/DoD | Docs: L/sharepoint/unlicensed-onedrive-accounts [2026-09-02] |
| 2026-07-31 | Restricted SharePoint Search: no new enablement | Docs |
| 2026-10 | SharePoint OTP retirement | Docs |
| 2026-12 to 2027-02 | Classic pages in the tenant admin site go read-only or retire. Says pages, not APIs | https://mc.merill.net/message/MC1605702 (published 2026-12-24) |
| **2027-01-31** | App catalog app-only scope change | Docs |
| 2027-03-01 | Classic publishing site creation blocked; custom script locked off in new tenants | Docs: L/sharepoint/classic-user-created-page-deprecation [2026-09-03] |
| 2027-07-01 | All remote event receivers stop | Docs: https://devblogs.microsoft.com/microsoft365dev/remote-event-receivers-are-retiring-move-to-sharepoint-webhooks-before-july-1-2027/ |
| 2028-10-01 | Classic user pages read-only and custom script off everywhere | Docs, as 2027-03-01 |

Version limits: organisation, site and library levels; automatic or manual (count and/or age); limits apply to **new** libraries; trimming existing versions is a separate queued job. Docs: L/sharepoint/document-library-version-history-limits [2026-06-25].
v1.0 promotions: tenant settings are in v1.0. Site create, archive and lockState were still beta on their page dates. Graph gained list/listItem `permissions` (app grants) in v1.0 (L/graph/whats-new-earlier).

---
## 6. History

**Platform**
- 2001: SharePoint Portal Server 2001 ("Tahoe", Exchange storage engine, search from Site Server) and SharePoint Team Services (from FrontPage/Office Server Extensions). Two lineages, which is a plausible root of the site/web/list v. portal split. Community: https://practical365.com/sharepoint-hits-20-memories-and-reflections/ , https://en.wikipedia.org/wiki/SharePoint ; "plausible root" is Inferred.
- 2003: Windows SharePoint Services and Portal Server 2003. 2007: MOSS. Search/Community.
- 2010: CSOM and list REST; 2013: add-ins, broader `_api`, SharePoint Online maturing. Background knowledge; I did not verify these dates against a source, except the 2013 add-in model (Wikipedia).
- 2017-02-23: SharePoint Framework GA. Docs: https://devblogs.microsoft.com/microsoft365dev/sharepoint-framework-reaches-general-availability-build-and-deploy-engaging-web-parts-today/
- Then modern sites, Graph, SharePoint Embedded, Copilot-era governance (RCD, RAC, Advanced Management). 25th anniversary event 2026-03-02 (Search).

**Tooling**
- `stsadm`, superseded by PowerShell from SharePoint 2010; Microsoft keeps a mapping. Docs: L/sharepoint/technical-reference/stsadm-to-microsoft-powershell-mapping [2025-09-01].
- SharePoint Online Management Shell (Microsoft; still what most admin docs reference). First-release date not verified.
- Office 365 CLI became CLI for Microsoft 365 v3 on 2020-09-05. PnP.PowerShell 1.0, cross-platform, January 2021, replaced SharePointPnPPowerShellOnline. Search: https://devblogs.microsoft.com/microsoft365dev/cli-microsoft-365-3/ , https://devblogs.microsoft.com/microsoft365dev/new-version-of-the-pnp-powershell-open-source-cross-platform-powershell-module-to-manage-microsoft-365/
- **2024-09-09**: PnP deleted its multi-tenant app; every tenant must register its own. CLI for Microsoft 365 v9 made the same change. Community, primary: https://pnp.github.io/blog/post/changes-pnp-management-shell-registration/ . Lesson: require the user's own client ID, offer a registration helper, ship no shared app.

**Existing Rust work** (crates.io and GitHub search, 2026-12-27)
| Project | State |
|---|---|
| `sharepoint-cli` 0.1.10 (rvben, 2026-12-07) | Closest match. **Installs a binary called `sharepoint`.** Files, sites, lists of drives, TUI; Graph or browser-cookie REST backend. Its README shows delegated use; I saw no tenant administration in the parts read. https://github.com/rvben/sharepoint-cli |
| `oxipoint` 0.0.1-beta9 (2026-12-04) | SDK for REST + Graph, "not production ready". https://github.com/14096/oxipoint |
| `async-sharepoint` 0.1.9 (2026-09-18) | Async REST client |
| `sharepoint` 0.3.0 (2017-09-15) | **Crate name taken**, dormant (repo hsharpsoftware/sharepoint-rs) |
| BiteFoundry/sharepoint (GitHub, 2026-11-30) | CLI, TUI, HTTP, MCP for drives and list rows |
None found offers SharePoint tenant administration in Rust. No archived official Microsoft client in Rust or Go turned up; the search was brief.

---
## Not confirmed
- 403 v 404 behaviour by surface for unauthorised sites and items.
- Whether Global Reader works on `-admin` REST/CSOM.
- An official SharePoint `$batch` maximum, `SharingLinks.*` naming, or property-promotion statement.
- Exact permissions for each `-admin` REST method (none documented).
- Pages that refused automated reading (techcommunity.microsoft.com returned 403): facts from them are marked Search.

---
## Corrections after building (2026-12-29)

The text above is as it was written, before any code. Building and the live checks of `docs/api-notes.md`
contradict or settle these points. The line numbers are those of this file.

- **Line 105, "`site admins list` must expand the group owners claim".** It does not, and cannot: `spo`
  asks for no permission in the directory. `site admins` and `admin site admins` show the owners of a
  Microsoft 365 group as one entry and say that the people in it are not shown (`docs/SPEC.md` section 14).
- **Line 112, hidden `SharingLinks.*` groups, "Community only … no official description of the naming".**
  Now Observed: a link's group is named `SharingLinks.<id of the item>.<kind>.<id of the link>`, with the
  kinds `AnonymousView`, `AnonymousEdit`, `OrganizationView`, `OrganizationEdit` and `Flexible`. A link for
  anyone also has an entry `SLinkClaim.…` among the roles of the file (`docs/api-notes.md`, "Site users and
  SharePoint groups"). Still no description by Microsoft, so the naming can change.
- **Line 114, "Everyone except external users … excludes guests".** True of that claim. For the other
  one, "Everyone", guests count only if the tenant says so, since March 2018 (Docs, support article
  4089534, in `docs/api-notes.md`). `spo` calls `c:0(.s|true` "everyone, guests included" without reading
  that setting, which can say too much (`docs/SPEC.md` section 14).
- **Line 162, "parse RateLimit only if present".** `spo` does not read `RateLimit` headers at all. It
  waits as `Retry-After` says (`docs/SPEC.md` section 4.5).
- **"Not confirmed", at the end.** Since answered in `docs/api-notes.md`: 403 against 404 by surface (Q2),
  Global Reader on the `-admin` host (Q1), and the naming of `SharingLinks.*` (above). Still not confirmed:
  a `$batch` maximum, and the least permission for each `-admin` method.

### Not looked at

This report did not cover the following, and `spo` has no code for them. `docs/SPEC.md` section 14.1
says what happens today: libraries that require check-out; content approval and minor versions; required
columns on upload; managed metadata; regional settings, time zones and date-only columns; attachments of a
row; a renamed tenant, whose old host redirects; a mail address that is not the sign-in name; and
`ensureUser` with the forms of a guest's login.
