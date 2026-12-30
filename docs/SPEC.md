# `ms-spo-cli` (`spo`): specification and implementation plan

Status: v1.3, 2026-12-28. Phases 0 and 1 are built, the first commands of phase 2, and step 5.1, which
the maintainer brought forward. The live checks
of PR 1.9 have begun: `docs/api-notes.md` has the answers. Section 13 lists what changed while building.

Target repository: `github.com/aberoham/ms-spo-cli`, MIT licence. Binary: `spo`.
Sibling of `ms-entra-cli` (`entra`), `ms-purview-cli` (`purview`) and `ms-teams-cli` (`teams`).

**Evidence labels.** Every claim about the service carries one of these, as in `purview`:

| Label | Meaning |
|---|---|
| **Observed** | Seen in a live call and recorded in `docs/api-notes.md` |
| **Docs** | Microsoft documentation |
| **Community** | Another project's source, issue tracker or documentation |
| **Derived** | Inferred from the above |
| **Assumption** | Not checked. Section 12 says which check settles it |

**Issue references.** `m365#N` is pnp/cli-microsoft365 (read at `e824287b9`). `py#N` is
vgrem/office365-rest-python-client (read at `371c3d6f2`). `R-NN` is a rule in section 9.

**Supporting research**, with sources for the facts used here:
[platform, permissions, limits and history](research/sharepoint-platform.md),
[cli-microsoft365 bugs](research/cli-microsoft365-bugs.md) (247 issues) and
[Python client bugs](research/office365-python-client-bugs.md) (336 issues).

---

## 1. Purpose, audience, non-goals

### 1.1 Purpose

`spo` inspects and manages SharePoint Online from a terminal, for people and for
agents. It must be useful to whoever is signed in, whether that is a user, a site owner, a
tenant administrator or an app, and it must say plainly what that identity can and cannot do.

It answers four kinds of question, in this order of priority:

1. **What can I do here?** Identity, permissions, and what is missing (`doctor`).
2. **What is there?** Sites, libraries, files, lists, items, storage, versions, recycle bin.
3. **Who can reach it?** Site admins, groups, role assignments, broken inheritance, sharing links.
4. **Change it**, one planned and approved write at a time.

### 1.2 Personas

| Persona | Typical situation |
|---|---|
| **User** | Has access to some sites. Cannot consent to broad scopes in a tenant with managed consent |
| **Site owner / site admin** | Full Control of one or more sites, none of the tenant |
| **SharePoint Administrator** | Manages every site's *settings*, but has no automatic access to *content* (Docs) |
| **Global Reader** | Can read tenant settings through Graph (Docs). Can read through the `-admin` host as well (Observed; section 12, Q1) |
| **App, tenant-wide** | Certificate, with `Sites.*.All` |
| **App, selected sites** | `Sites.Selected` with a grant on each site |

A real account is often a mixture. The tool never infers a persona from a role name. It
reports capabilities one by one (section 6).

### 1.3 Non-goals

- **SharePoint Framework (SPFx) tooling**, app catalog deployment, and page or canvas editing.
  44 of the 247 cli-microsoft365 issues are SPFx tooling, and page editing is its richest
  source of data loss (m365#2068, #2216, #6708).
- **SharePoint Server (on-premises)**, NTLM, ADFS sign-in and password sign-in.
- **Azure ACS app-only and SharePoint Add-ins.** Both ended on 2 April 2026 (Docs). A user
  who brings an ACS client id and secret gets an explanation (R-02).
- **SharePoint Embedded**, Graph Data Connect, Syntex, Viva and term store management.
- **A generated command for every API.** The Python client's own design notes measured 7,969
  generated commands, with 169 of 1,520 nouns addressable in its eight largest products.
- **Bulk writes** in v1. One command changes one thing.
- **National clouds and multi-geo tenants** in v1. The host table (section 5.2) leaves room.
- **Sync.** `rclone` already does that well.
- **Telemetry.** None, ever (m365#130 sent users' filter text).

---

## 2. Background

### 2.1 A short history, and why it explains the API

| When | What happened | What it left behind |
|---|---|---|
| 2001 | Two products: SharePoint Portal Server ("Tahoe") and SharePoint Team Services, from the FrontPage extensions | `_vti_bin` in URLs to this day: *Vermeer Technologies Inc.* made FrontPage |
| 2003, 2007 | Windows SharePoint Services and MOSS | Site collections, webs, lists, item-level permissions, `stsadm` |
| 2010 | Client object model (CSOM), first REST | `client.svc/ProcessQuery`: XML in, JSON out, errors inside HTTP 200 |
| 2013 | `_api` REST, Add-ins, Azure ACS | OData v3 habits, form digests, `AppRegNew` |
| 2017 on | SPFx, modern sites, Microsoft 365 groups | A site and its group are separate objects that must agree |
| Later | Microsoft Graph, then sharing links as the main way to share | A second permission catalogue, and hidden groups behind links |
| 2023 on | Copilot-era governance | Content can be hidden from search without changing permissions, or blocked despite them |
| 2026 | ACS, Add-ins and legacy IDCRL sign-in ended | Most sample code on the internet no longer works |

Nothing was replaced; each layer was added to the last. So the same site is reached through
Graph, REST, CSOM and an undocumented admin API, each with its own token, permission names,
paging and error format. **Most bugs in existing clients sit at the joins between these layers**,
and this design concentrates there. (Dates before 2017 rest on secondary sources or general
knowledge. See the platform report.)

### 2.2 Prior art

| Tool | Strength | Why not just use it |
|---|---|---|
| SharePoint Online Management Shell, PnP PowerShell | Widest admin coverage | PowerShell; no plan, approve and verify step |
| CLI for Microsoft 365 (first commit 2017-11-14) | 468 SharePoint source files, active | Retries writes without limit; debug output prints whole tokens; connection file holds secrets with no file mode set (all verified in source) |
| office365-rest-python-client (2016) | Broad model, good `doctor` idea | Library first; a failed large upload can leave a 0-byte file (section 9.3) |
| [`sharepoint-cli`](https://github.com/rvben/sharepoint-cli) (Rust, 0.1.10, 2026-12-07) | Files, sites and a TUI | No tenant administration found in a brief look. It installs a binary named `sharepoint`, one reason ours is `spo` |
| `rclone` | File transfer and sync | No administration or permissions |

Two events in this history shape the design:

- **PnP deleted its shared multi-tenant app on 9 September 2024** (Community), and tools that
  relied on it stopped working (m365#6353). We ship no client id.
- **CLI for Microsoft 365 v12 (3 November 2026) reversed its defaults after nine years**:
  `file add` no longer overwrites, and six SharePoint remove commands that used to delete
  permanently now use the recycle bin. We start where they arrived.

---

## 3. Command reference

### 3.1 Global flags

As in `purview`, with the prefix `SPO_`: `--json`, `--results-only`, `--plain`,
`--select`, `--account`, `--verbose`, `--timeout`, `--no-input`, `--no-write`, `--yes`,
`--dry-run`, `--expect-digest`, `--trace DIR`, `--wrap-untrusted`, `--version`, `--help`.
`--no-write` (`SPO_NO_WRITE`) refuses a write before anything is sent, a dry run included. `--dry-run`
and `--expect-digest` are refused on a command that is not a write. No variable stands for `--yes`,
unlike in `purview`: an approval left in a shell's settings would approve every later write.
`--ca-bundle FILE` adds certificates (section 4.5).
A site is always a positional argument or `--site`. There is no remembered "current site".

`SPO_CONFIG_DIR` moves the configuration. No variable or flag changes an endpoint.

### 3.2 Command classes

| Class | Network | Changes |
|---|---|---|
| **local** | none | local files only |
| **auth** | identity platform | local credentials |
| **read** | `GET`, plus the listed read-only `POST`s of section 4.4 | nothing in the tenant |
| **write** | preflight reads, then exactly the approved request | the tenant |

### 3.3 Exit codes

The same as `purview`:

| Code | Meaning |
|---|---|
| 0 | Success, or `--dry-run` |
| 1 | Failure, including argument errors and refusals |
| 3 | Write not applied: not confirmed, declined, or digest mismatch |
| 4 | Finished but incomplete or unverified. The output is printed whole with `outcome.reasons`, unless a write was sent and its result could not be printed |
| 5 | Wait deadline reached; `resume` says how to continue |
| 130 | Interrupted |

Exit 4 matters more here than in `purview`. A list that stopped early, a permission report with
unreadable parts and a write that could not be read back all exit 4, never 0 (R-14, R-20).

A write's `results` are `{"applied", "check", "plan", "result"}`. `applied` is `true` when the write was
verified, `false` when nothing was sent, and `null` when it is not known. With exit 3 the envelope
also has `error`, and `--results-only` does not remove it.

JSON is `{"results": …, "count": …}`, and errors are `{"error": {"code", "status", "message"}}`, with `retryAfterSeconds` when the server asked for a wait.
Lists too large to hold in memory can stream JSON Lines with `--jsonl`: `file list` does, and
`item list` will.

### 3.4 Naming a target

- `<site>`: a full URL, or a server-relative path such as `/sites/finance`.
- `<target>`: any URL copied from a browser, including file, folder, list, view and sharing
  links; or `--site` with `--library` and `--path`.
- **A pasted sharing link is never redeemed silently.** Graph can grant the caller durable
  access when it resolves a link (`Prefer: redeemSharingLink`, Docs). The tool never sends that
  header. A link that needs redeeming is reported as such.
- Names are matched exactly. Several matches are an error listing ids. An empty value is
  refused before sign-in (m365#6055: an empty list id returned the parent web).
- Human output opens by naming the site and web that a path resolved to (R-09).

### 3.5 Commands

"Surface" is where the request goes. **G** is Graph, **R** is SharePoint REST on the site's host,
**A** is the `-admin` host. "From" is the phase in section 11.

#### Identity

| Command | Class | Surface | From |
|---|---|---|---|
| `version` | local | | 0 |
| `auth login [--browser] [--access read\|write\|admin-read\|admin]` | auth | | 1 |
| `auth login --certificate PATH` (app-only) | auth | | 4 |
| `auth refresh`, `auth status`, `auth list`, `auth default <email>`, `auth logout` | auth/local | | 1 |
| `doctor` | read | G, R, A | 1 |
| `doctor --site <site>`, `doctor --for "<command>"` | read | G, R | 1 |

#### Looking

| Command | Class | Surface | From |
|---|---|---|---|
| `site list` (sites found by search) | read | G | 1 |
| `site get <site>` | read | G, R | 1 |
| `file list <target> [--recursive]` | read | G, R | 1 |
| `file get <target>`, `file versions <target>` | read | G, R | 1 |
| `file download <target> --out PATH` | read | G, R | 1 |
| `list list <site>`, `list get <site> <list>`, `list fields <site> <list>` | read | R | 2 |
| `item list <site> <list> [--filter EXPR] [--field NAME]`, `item get <site> <list> <id> [--field NAME]` | read | R | 2 |
| `search <KQL>` | read | G | 2 |
| `recycle-bin list <site> [--stage 1\|2]` | read | R | 2 |

The `file` commands look a target up by its address through Graph's `/shares`. Microsoft lists
`Files.ReadWrite` as the least delegated permission for that (Docs), which a read-only sign-in does
not have, so it may be refused (Q13). On 400, 403 or 404 the tool asks SharePoint which web holds
the address, finds the library whose address contains the path, and reads the item by its path. If
that fails too, it reports the first refusal.

`site list` **must say that it is a search result**. Search is trimmed to what the caller can
see, and Restricted Content Discovery hides sites without changing permissions (Docs). Absence
from the list is not proof of no access.

#### Access

| Command | Class | Surface | From |
|---|---|---|---|
| `access show <target>` (who can reach this, and how) | read | R | 2 |
| `access mine <target>` (my effective permissions) | read | R | 1 |
| `access broken <site>` (where inheritance is broken) | read | R | 2 |
| `access outside <site>` (what is open to guests, or to anyone with a link) | read | R | 2 |
| `site admins <site>` | read | R | 2 |
| `group list <site>`, `group members <site> <group>` | read | R | 2 |
| `link list <target>` | read | G, R | 2 |

#### Tenant administration

Everything that needs a tenant role lives under `admin`, so the host and the required role are
visible in the command itself. No other command ever falls back to an `admin` route.

| Command | Class | Surface | From |
|---|---|---|---|
| `admin settings get` | read | G | 1 |
| `admin settings get --all` | read | A | 3 |
| `admin storage` | read | A | 3 |
| `admin site list [--template] [--with-onedrive] [--sort storage\|versions\|activity\|files] [--usage] [--inactive-days]` | read | A; G for an app without an option but `--with-onedrive` | 3 |
| `admin site get <site>` (quota, sharing, lock, label, owner) | read | A | 3 |
| `admin site admins <site>` | read | A | 3 |
| `admin deleted-site list` | read | A | 3 |

#### Writes

| Command | Surface | Recovery | From |
|---|---|---|---|
| `folder create <path>` | G | recycle bin | 5 |
| `file upload <file> <path> [--replace]` | G | version history | 5 |
| `file rename <path> <name>`, `file move <path> <new path>`, `file copy <path> <new path>` | G | reverse move, or delete the copy | 5 |
| `file delete`, `folder delete` | G | recycle bin | 5 |
| `recycle-bin restore` | R | delete again | 5 |
| `recycle-bin empty <site> [--stage 1\|2] [--older-than-days N]` | R | never. Digest or typed site needed | 5 |
| `item create`, `item set --field N=V`, `item delete` | R | version history (if on), recycle bin | 6 |
| `link create`, `link revoke` | G, and R for the checks of `link revoke` | a revoked link cannot be brought back. The plan says who keeps access | 6 |
| `link revoke-listed <file>`: the links that a report names, 200 at most | G, and R for the checks | never. Digest or typed number needed | 6 |
| `access grant`, `access revoke`, `access break-inheritance`, `access restore-inheritance` | R | plan records the earlier state, and for `revoke` of a person whether they keep access | 6 |
| `group member add`, `group member remove` | R | reverse command | 6 |
| `admin site admin add`, `admin site admin remove` | A | reverse command | 7 |
| `admin site admin remove --gone` (the account was deleted or disabled) | A to look, R to change | never, while SharePoint does not find the account | 7 |
| `admin site set` (sharing, quota, lock) | A | plan records the earlier values | 7 |
| `admin site create`, `admin site delete`, `admin deleted-site restore` | R, A | 93 days in deleted sites (Docs) | 7 |
| `admin settings set` | G | plan records the earlier values | 7 |
| `admin version-report start`, `status`, `show` (old versions of a site) | A; `show` reads a local file | start only makes a file | 7 |
| `admin version-trim start`, `status`, `cancel` (deletes old versions for good) | A | never: no recycle bin. Digest or typed site needed; `cancel` keeps what is left | 7 |
| `admin version-limit show`, `set` (how many old versions a library keeps) | A | the limit can be put back; versions that a later save deleted cannot. Digest or typed site needed | 7 |
| `admin app-grant add`, `list`, `remove` (`Sites.Selected`) | G | reverse command | 7 |

`folder create` takes the whole path of the new folder. Settled by the maintainer on 28 December 2026:
a parent that does not exist stops it, and a name that is taken is an error and changes nothing.

`file upload` takes the local file, then the whole path in SharePoint, its name included. A name that is
taken is an error; `--replace` adds a version to a file, and never touches a folder.

`file rename`, `file move` and `file copy` take one file. Settled by the maintainer on 28 December 2026: the
new path is whole, its name included; a move stays within one library; a parent that does not exist stops
them; and a name that is taken is an error, with no `--replace`. A copy is waited for, for up to five minutes.

`file delete` and `folder delete` each refuse the other's kind, and a whole library. `recycle-bin restore`
takes the site and an id from `recycle-bin list`. It restores files and folders only, because only for
those can it look in the old place before and after.

`recycle-bin empty` was not planned for v1; the maintainer asked for it. It names each entry with `DeleteByIds`, never
`DeleteAll`, which would take what arrives after the plan.

**Not offered in v1:** permanent delete of something that is not in the bin, purging a deleted site, and checking in or
discarding someone else's check-out.

---

## 4. Architecture

### 4.1 Which sibling to follow

**`purview` is the template.** It is the newest and strictest: every route is listed in code, a
write exists only as an approved plan, and whole commands run in-process against mock servers.
`entra` contributes the credential store through `purview`. From `teams` we take only the
experience of file transfer through Graph.

| | `teams` | `entra` | `purview` | `spo` |
|---|---|---|---|---|
| Layout | `api/`, `cli/`, `models/` | flat | flat core, `commands/` | as `purview`, with `surface/` |
| Token holders | one | one | two resources | four hosts |
| Writes | direct | none | plan, approve, send | plan, approve, send, **read back** |
| POST retry | on 429 or no connection | n/a | never | never for writes |
| Exit codes | 0 to 10 | 0, 1 | 0, 1, 3, 4, 5, 130 | as `purview` |

### 4.2 Crate layout

The layout once every phase is built. There is no `csom.rs` yet: it arrives with
its first use. A copy is waited for in `commands/relocate.rs`, so there is no `poll.rs`.

```text
src/
  main.rs, lib.rs, cli.rs     as purview: execute() and execute_with(Env) -> Outcome
  env.rs                      endpoints, store, clock, streams, browser, interrupt
  auth.rs                     device code, PKCE; certificate assertion (phase 4)
  token.rs                    TokenProvider keyed by Resource
  hosts.rs                    TenantHosts: tenant, -admin, -my; the only source of origins
  secrets.rs config.rs origin.rs redact.rs trace.rs output.rs
  error.rs                    SpoError and the error classifier (section 4.6)
  path.rs                     ServerRelativePath, Place (a host and a path), Typed, the encoder
  odata.rs                    ODataLiteral, ODataExpr
  capability.rs               Need, Capability, have/missing/unknown (section 6)
  routes.rs                   ReadRoute, ReadPost, WriteRoute: every request the tool can send
  http.rs                     the one transport: origin check, retry, bounds, tracing
  surface/
    graph.rs                  sites, drives, links, settings
    rest.rs                   _api on a site host
    admin.rs                  _api/SPO.Tenant on the -admin host
    csom.rs                   ProcessQuery: XML writer and typed response reader
  transfer/
    download.rs upload.rs quickxor.rs
  model/  wire.rs valid.rs requests.rs permission.rs
  commands/                   one file per noun
  safety.rs                   WritePlan, approval, ApprovedWrite, Verified
contrib/                      create-spo-app.sh, install.sh, resign.sh
tests/                        cli.rs, flows/, regressions.rs, fixtures/, support/, fixture_lint.rs
```

**Reuse.** Copy `origin`, `redact`, `trace`, `env`, `secrets`, `config`, `output` and `poll` from
`purview` nearly unchanged. Copy `auth`, `token` and `safety` and generalise them. Record this in
`NOTICE`, as the siblings do. Do not extract a shared crate yet: four repositories would then
have to release together. Reconsider once this tool has shipped its first writes.

### 4.3 Requests can only come from a list

`routes.rs` holds every method and path as enum variants, as in `purview`. A test asserts the
exact set of write routes, and another scans the source for HTTP calls made outside `http.rs`.
Adding a write means changing that test, `docs/safety.md` and this document.

**Each route declares its host** (`Graph`, `Tenant`, `My` or `Admin`), and the token is chosen
from that. A mismatch cannot be written (m365#113, #118, #1180; py#480, #735).

### 4.4 Three request kinds

`purview` could say "reads are `GET`s". SharePoint cannot: several reads are `POST`s.

| Kind | Examples | Retry |
|---|---|---|
| `ReadRoute` | any `GET` | yes |
| `ReadPost`, which makes its own body | search, `GetSiteAdministrators`, CSOM site listing, rendering a list | yes; each variant carries a note showing why it changes nothing |
| `WriteRoute` | everything else | **never**, only through `ApprovedWrite` |

A CSOM request body can contain any operation, so `csom.rs` has separate read and write request
types. The read type cannot express a method outside its own allow-list.

**Form digests.** We send none on REST. Microsoft documents that OAuth-authorised requests do
not need one (Docs), and most REST write commands in cli-microsoft365 send none (Community).
This removes the bug where every request fetched a digest and caused 429s (py#283, #687). CSOM on
the `-admin` host does send one in existing clients. PR 3.0 checks whether it is needed.

### 4.5 Transport rules

- **Origins.** Send a request only to an exact origin from `hosts.rs`. Redirects are disabled.
  Any other `https` URL is refused. cli-microsoft365 accepts any `https://` URL as a SharePoint
  URL and would request a token for it.
- **Three exceptions, none carrying a bearer token.** Graph answers a download with a 302 to a
  pre-authenticated URL (Docs), an upload session returns one, and so does the start of a copy, for its
  status. All must be `https` on one
  of the tenant's own hosts (Assumption, Q11). Any other host is refused and named in the error, except that a copy is then looked for in its new place. All three URLs are **secrets**: registered with the
  redactor and never printed or traced.
- **Retries, reads only.** Three attempts on connection errors, 429, 502, 503 and 504, honouring
  `Retry-After` in both forms up to 5 minutes, with a line on stderr from 20 s on, and a note
  after 10 s of silence and then every 30 s (`quiet.rs`),
  and after 15 minutes of waiting in one run only up to 60 s, as for the content of a file; otherwise exponential back-off with jitter. A 500 is
  retried only when its error code is not a known permanent one: the list-view threshold arrives
  as a 500 (R-15).
- **Writes** are sent once. Work that is too much for one request can be several under one plan, no two alike, and stops
  at the first without a clear yes. A timeout, 408, 429, 5xx or unreadable success leaves the outcome unknown,
  and a read follows to find out what happened. The result is `unverified` whatever that read shows,
  because someone else may have made the same change. The one exception is a copy whose own status address
  says that it finished. A row that the list refuses by its own rule comes as a 500 and is
  an error, because nothing was saved (Observed). Any other 4xx, or a connection that could not be
  opened, is a plain failure: nothing was changed, and only then is the exit code 1. Each write names
  the one status that means it was done, and any other 2xx is unclear too. After a 408, 429 or
  5xx the read waits for `Retry-After`, but no longer than 60 s.
- **Throttling.** Honour `Retry-After` on 429 and 503. Do not depend on `RateLimit` headers:
  Microsoft's page recommends them in one place and says SharePoint does not return them in
  another. User-Agent: `NONISV|ms-spo-cli|spo/<version>`. The final summary
  reports time spent waiting.
- **Limits.** 8 MiB per JSON body, and 64 MiB from the `-admin` host, which was seen to send a tenant's sites in one answer. Every request has a timeout.
- **TLS and proxies.** One HTTP client for sign-in and API calls. System trust store plus
  `--ca-bundle`. No flag disables verification (m365#6290; py#61, #682).
- **Check status, then content type, then parse.** A sign-in or proxy page returned with HTTP 200
  is an error that quotes its first bytes (py#425, #466).

### 4.6 Errors

The classifier uses HTTP status, Graph error code, SharePoint HRESULT and .NET type name. It
**never uses message text**, because tenants are localised (m365#2300, #2861, #5889).

| Error | Recognised by | Message must say |
|---|---|---|
| `NotFoundOrHidden` | 404, or 500 with `SpoNoSiteException`, which the `-admin` host sends. Only the 404 lets a write take something for absent | missing, **or** hidden from this identity |
| `PersonNotFound` | 404 with `-2130575276` | that it is the person who was not found |
| `AccessDenied` | 403 | the identity, the host, and the likely causes in section 6.4 |
| `ListViewThreshold` | `-2147024860` | which column to index, or to filter on ID |
| `FileLocked` / `CheckedOut` | 423, told apart by `-2130575306` | who holds it, if known; no bypass |
| `SiteLocked` | 423 with Graph's code `notAllowed`, to a question about a site, or `-2130575247` from SharePoint | the site itself is locked, and may be archived; not a file in it. Derived from two archived sites |
| `Changed` | 412 | the item changed since the plan; run it again |
| `UnsupportedAppOnlyToken` | 401 on REST with a secret-based token | use a certificate |
| `ClaimsChallenge` | 401 or 403 with a claims challenge | Conditional Access wants a new sign-in |
| `ConsentRequired` | `AADSTS65001` | which resource, and who can consent |

The HRESULTs come from the Python client's source (Community) and are confirmed in PR 1.6.
Every error prints SharePoint's correlation id, since support cannot help without it.

### 4.7 Paths and encoding

Paths were the largest avoidable class of bug: 28 issues in the Python client, plus 19 on
escaping and paths in cli-microsoft365. One chain is instructive. A fix for unencoded paths
(py#918) quoted the whole URL, which broke other callers (py#923, #978), and the repair of that
doubled quotes twice (py#1052). Meanwhile cli-microsoft365 stored `my'file.pdf` as `my''file.pdf`
for almost four years (m365#7552).

- `ServerRelativePath` holds **only the decoded form**. A pasted URL is decoded once, on entry.
  A path typed as text is not decoded, so a file really called `a%20b.txt` works.
- One function encodes, at the moment a request is built. Nothing else may quote or escape.
- REST uses the `…ByServerRelativePath(decodedUrl=…)` forms, which allow `#` and `%`.
- In a query, the quotes around a literal are encoded as `%27` as well. A URL library may do that
  itself, so an address that changes while it is built is refused, not sent.
- `ODataLiteral` (a value) and `ODataExpr` (a filter the user wrote) are different types.
- CSOM XML is produced in two places, `routes.rs` and `commands/admin_write.rs`, and every value in it goes through
  `routes::xml` (m365#6430, and still unescaped at `src/utils/spo.ts:1798` today).
- "Is this path inside that site?" is answered by comparing **whole segments**, ignoring case.
  The Python client removes the site prefix as plain text, so on `/sites/a` the path
  `/sites/archive/x` becomes `rchive/x`.
- The containing web is **asked for, not guessed**. Subsite paths sent to the root web have
  returned plausible wrong data (py#115, #515).

### 4.8 Paging and completeness

- Follow next links on the same origin and collection only. Stop on a repeated link or the page
  ceiling, and then report exit 4 and `complete: false`.
- A full page with no next link is not proof of the end on every endpoint (py#915). Where the
  total is known, compare it.
- Where nothing tells whether a list is whole, `complete` is `null`, a note says why, and the exit code is 0.
- `--limit N` is the only way to ask for fewer, and the output says that it was limited.
- Large search results are paged by `IndexDocId`, not `StartRow`, which repeats and loses rows
  (m365#5710). This applies to REST search. Graph search has only a position (Docs), and loses
  rows when it sorts by best match (Observed). `search` asks for the first page by best match, and
  starts again by date when there is more. It keeps what both gave, drops what comes twice and compares the number with
  Graph's highest total.
- Items are read by indexed column or ID above the 5,000-item threshold.

### 4.9 Transfer

**Download.** Stream to a temporary file beside the destination, check the length, check
quickXorHash when Graph gives one, then rename. A mismatch keeps nothing. Whether Graph's size and
hash always match what it serves, Office files included, is Q14. Never parse the content (m365#7591; py#598).
Never overwrite a local file without `--force`.

**Upload.** All uploads go through a Graph upload session. Empty files are refused: Microsoft documents
neither a session for one, nor any protection against replacing a file with the other request.

- Chunks are multiples of 320 KiB, under 60 MiB, sequential, with no `Authorization` header (Docs).
- The conflict behaviour is `fail`. `--replace` pins the version seen in the plan with `If-Match`. That is
  checked when the session opens; whether it is again at the end is Q17, so the ETag is read once more
  before each attempt at the last fragment. The moment after that is not covered.
- The local file is hashed for the plan, whole and by fragment. A fragment that has changed is not sent.
- **Never create a placeholder first.** The Python client writes an empty file over the target
  and then uploads. If the upload fails, 0 bytes remain (verified in source).
- After a dropped connection, ask the session which ranges it has, then continue. Cancel the
  session on failure or Ctrl-C, but not once the last fragment may have arrived. A session that cannot be
  cancelled expires.
- Afterwards, compare size and hash, as far as Graph gives them. Without both, the result is `verified`
  only if the version is known to be the new one, and never if neither is given. **Office files are the exception**: SharePoint rewrites them
  on arrival, changing both (Community, widely reported by `rclone` users). A mismatch there is
  reported as `rewritten-by-service` if the version is the one that was made and the file is not
  empty. Another version is `unverified`, and an empty file is `different`. It is not treated as corruption and never causes a retry.

---

## 5. Authentication and configuration

### 5.1 App registration

The tool ships **no client id**. Each tenant registers its own public client, as with `entra` and
`purview`. `contrib/create-spo-app.sh` does this with a dry run by default.

**A plain user usually cannot do this alone.** Microsoft's managed consent policy, the default
for new tenants, blocks user consent to `Files.Read.All`, `Files.ReadWrite.All`,
`Sites.Read.All` and `Sites.ReadWrite.All` (Docs). So `contrib/` also contains a one-page request
that a user can send to their administrator, stating the exact permissions and why.

Delegated permissions, by `--access` level:

| Level | Graph | SharePoint resource |
|---|---|---|
| `read` (default) | `Sites.Read.All`, `Files.Read.All` | `AllSites.Read`; `access show` and `access outside` need `AllSites.FullControl` (Derived) |
| `write` | `Sites.ReadWrite.All`, `Files.ReadWrite.All` | `AllSites.Write`; managing permissions needs `AllSites.FullControl` (Derived; group members: Community) |
| `admin-read` | adds `SharePointTenantSettings.Read.All` | `AllSites.FullControl` for the `-admin` host (Docs). Whether less would do for a read is Q4 |
| `admin` | as `write`, and `SharePointTenantSettings.Read.All`. `admin settings set` also needs `SharePointTenantSettings.ReadWrite.All`, which the script adds only with `TENANT_SETTINGS=write` | as above |

All levels add `openid`, `profile` and `offline_access`.

**The token may allow more than the user asked for.** `purview` observed that the identity
platform grants every permission already consented, even to a read-only sign-in. The access level
is therefore recorded with the credential and **enforced by the tool**, before any network call.
A lower level is a safety catch, not a security boundary, and `auth status` says so.

### 5.2 Hosts and tokens

```rust
pub enum Resource { Graph, Tenant, My, Admin }

pub trait TokenProvider: Send + Sync {
    async fn token(&self, resource: Resource, min_validity: Duration) -> Result<AccessToken>;
    async fn invalidate(&self, resource: Resource);
}
```

- One refresh token can redeem all four (Docs), each after its own consent. Tokens are cached by
  resource. A test asserts that no token is ever sent to another resource's host.
- The audience is the **host**, never the site URL (py#541).
- `TenantHosts` comes from `--tenant-host contoso.sharepoint.com` at sign-in, or else from Graph
  `/sites/root`. The flag is needed because app-only discovery requires an extra permission
  (m365#1734). `-admin` and `-my` are derived from it, and `doctor` confirms them.
- Conditional Access may allow Graph and refuse `-admin`. Failure on one resource does not end the
  session; `doctor` shows it.
- A sign-in ends with a verified call, or fails with the `AADSTS` code (py#120). A claim such as
  `oid` is optional, and a damaged saved session can always be logged out (m365#7589).

### 5.3 App-only (phase 4)

- **Certificate only.** SharePoint REST and CSOM refuse app-only tokens obtained with a secret
  (Docs), although Graph accepts them. Half-working is worse than refusing, so `--client-secret`
  does not exist.
- PEM (PKCS#8) only, with the certificate and the key in one file. For a PFX, print the conversion
  command. Store the file's path, not its contents, and refuse a file that others can read. Windows has
  no such check yet.
- The assertion is signed with PS256 and names the certificate by its SHA-256 (Docs). The app is an
  account named `app-<client id>`. The permissions that `doctor` shows are read from the token's
  `roles`, whose form Microsoft does not promise.
- `Sites.Selected` exists separately on Graph and on SharePoint. `doctor` reports both.
- From 31 January 2027, app-only app-catalog writes need another permission (Docs). This is out
  of scope, but is noted in `docs/troubleshooting.md` because people will meet it.

### 5.4 Storage

As in `purview`: credentials only in the operating system's store, one item per account and
registration, `config.json` without secrets, modes 0600 and 0700, atomic writes, and an account
key bound to one `tid` and `oid`. The keyring service name is `spo`.

---

## 6. Capabilities: "what can I actually do?"

This is the feature that sets the tool apart, and it is built first. We do not know which kind
of account the first live machine will have.

### 6.1 Rules of the permission model

1. **Delegated access is the intersection** of what the app was granted and what the user can do.
   App-only access is the app's grant alone (Docs).
2. **A SharePoint or Global Administrator has no automatic access to content**, but can add
   themselves as a site admin (Docs).
3. **Microsoft 365 group owners are site admins** of the connected site automatically (Docs).
4. **A site owner is not a site admin.** Owners can be shut out where inheritance is broken.
5. **Channel sites** take their permissions from Teams and are read-only in SharePoint (Docs).
6. **Policy can override permission.** Restricted Access Control, lock state, Conditional Access,
   sensitivity labels and retention can each refuse someone who has the right.
7. **Limited Access** is a by-product of sharing one item. It is hidden by default and shown with
   `--include-limited`.

### 6.2 What each persona can do

D is documented, O is observed, I is inferred, C is community. Phase 1 to 4 live checks replace I and C.

| Operation | User | Site admin | SharePoint Admin | Global Reader | App `*.All` | App `Selected` |
|---|---|---|---|---|---|---|
| Files in sites they can reach | yes D | yes D | only with site access D | only with site access O | yes D | granted sites D |
| List all sites, Graph | no D | no D | **no** D | no D | yes D | not documented |
| List all sites, `-admin` | no I | no I | yes D | yes O (Q1) | certificate C | no I |
| Read tenant settings, Graph | no D | no D | yes D | yes D | with permission D | no D |
| Site permissions, REST | limited I | yes D | after adding self D | no O | certificate I | with fullcontrol I |
| Quota, lock, deleted sites | no D | no D | yes D | read O, write no I | certificate C | no I |

**Graph does not support listing all sites with a signed-in user, even an administrator** (Docs).
This is why the tool cannot be Graph-only.

### 6.3 `doctor`

`doctor` never writes. It borrows its best idea from the Python client: **"unknown" is not
"missing"**. Each line is `have`, `missing` or `unknown`, with its evidence.

```text
Identity:               alex@contoso.example, delegated, access level: admin-read

SECTION   CHECK               STATUS   EVIDENCE
Hosts     graph               have     token, 58 min
Hosts     tenant              have     token, 58 min
Hosts     admin               missing  AADSTS65001: no consent for this resource
Tenant    read settings       missing  403, needs SharePoint Administrator or Global Reader
Commands  site list           have
Commands  file list           unknown  depends on the site: doctor --site <site>
```

At level `read` or `write` the `-admin` host and the tenant settings are **not tried**, and are
`unknown`: a token for them was never asked for, so "missing" would say more than is known.

- `doctor --site` adds effective permissions, site admin status, lock state, group connection,
  channel type and label, as far as they can be read.
- `doctor --for "file upload"` checks one command's declared needs.
- Every command declares its needs as data (`Need`) beside its definition. `doctor`, `--help`, the
  403 message and `docs/auth.md` are all generated from that one declaration.
- Graph and SharePoint permissions are listed apart (py#973).

### 6.4 Explaining a refusal

A 403 lists only the causes that fit the evidence, in this order: the access level is too low; no
consent on that host; no permission on the site; a `Sites.Selected` app with no grant for the
site; a locked or archived site; Restricted Access Control; Conditional Access or an unmanaged
device; custom scripts disabled. It never claims certainty the response does not support.

### 6.5 Elevation is always explicit

When an administrator lacks access to a site's content, the tool **says so and stops**. It never
adds them. The message names `admin site admin add <site> --me`, a planned and approved write
whose output includes the exact command to undo it.

---

## 7. Safety design

### 7.1 Plan, approve, send, read back

The first three steps are `purview`'s, unchanged. A write runs read-only preflight and builds a
`WritePlan` (account, host, method, path, body, effects, warnings, SHA-256 digest). The digest covers
the account and its object id, the tenant, host, method, path and body, the version that the write
pins or, for a copy, was made from, and for an upload the SHA-256 of the content. For the members of a
group, which has no version, a hash of its name and its rights on the site stands in for one. Permissions
have none either, so there it is a hash of who was given what, and for a grant of the role. `--dry-run`,
`--yes` or a prompt decides, and `--expect-digest` stops a plan that is another one. Only `safety.rs` can create an `ApprovedWrite`,
and only that can be sent.

The fourth step is new. **After every write the tool reads the result back** and reports
`verified`, `different` or `unverified`; the last two exit 4. An Office file that differs after an
upload or a copy is `rewritten-by-service` and exits 0. A request that was plainly refused is an error. SharePoint makes this necessary:

- a rename succeeded and did nothing (py#183);
- a batch succeeded and created 0 of 5 items (py#868);
- changing Author or Editor was silently ignored (py#843);
- field errors arrive inside a successful `ValidateUpdateListItem` response.

### 7.2 Rules for every write

1. **Pin the version.** Every change to an existing object sends the ETag read during preflight.
   Never `If-Match: *`, which both existing clients send and which overwrites other people's
   edits without notice. Where an API offers no ETag, read again just before sending.
2. **Never overwrite by default.** `--replace` is explicit, and the plan names what is replaced.
3. **A failed check is not a "no".** cli-microsoft365 treats *any* error from "does this file
   exist?" as "it does not", then uploads with overwrite on (`file-add.ts`). Only a 404 means
   absent, for an entry of a recycle bin also the 400 that SharePoint gives instead, and for a site in the administration the 500 with `SpoNoSiteException` (Observed). Anything else stops the command.
4. **Deletes go to the recycle bin.** The plan says how long it can be undone. Only `recycle-bin empty` and
   `admin version-trim start` delete for good, and both need the digest or the typed address. So does
   `admin version-limit set`, because a lower limit has SharePoint delete versions for good when files are next saved.
5. **No hidden side effects.** Never break inheritance, create folders, redeem links, check out
   files or change a group on the way to something else (m365#6555).
6. **Values are strings until the field's type is known.** `007`, `1.0` and `true` arrive as typed
   (m365#702 to #7693: fixed command by command from 2018 to 2026).
7. **Fields are named explicitly**, as `--field Name=Value`. An unknown flag is an error. In
   cli-microsoft365, stray options were written into list items (m365#1903, #1984, #5750).
8. **Send only what changes.** Never read an object, edit it and save it whole.

### 7.3 Approval by risk

| Risk | Examples | Approval |
|---|---|---|
| Reversible | upload new, create folder, rename | `y` or `--yes` |
| Replaces or removes | `--replace`, delete, revoke link | `y` or `--yes`, with the loss stated |
| Changes who has access | grant, link create, inheritance, add admin | the plan lists **who gains or loses access**; `y` or `--yes` |
| Affects everyone on a site or tenant, or many things at once | site delete; site sharing, lock and storage; tenant settings; `link revoke-listed` | type the site URL or setting name; `--yes` works only with `--expect-digest` |

A link's scope is always sent explicitly. If it is left out, the tenant's default applies (Docs),
which may be "anyone".

### 7.4 Sites connected to a group

A Microsoft 365 group and its site are separate objects with separate recycle bins. Deleted sites
are kept 93 days, but the group's other resources only 30 (Docs). Existing tools have deleted one
and left the other (m365#3186, #5218, #5224, #3101, #6021).

`spo` has no permission to read or change a group. **`admin site delete` therefore refuses
group-connected sites.** The list of deleted sites does not say whether a site had a group, so `admin deleted-site
restore` says beforehand that a group is not brought back, and afterwards which group the site belongs
to, and that it was not checked. Sites under retention cannot be deleted (Docs), and the
plan says so when it can tell.

### 7.5 Untrusted content and secrets

As in `purview`: terminal sanitising, `--wrap-untrusted` for names, field values and file content,
and a redactor on every output including `--trace`. The redactor also knows pre-authenticated
URLs and CSOM digests. Addresses in a command's results are printed whole, sharing links included:
the caller asked for them and may open them. In errors, `--verbose` and `--trace` an address loses
the values in its query, because those get pasted into tickets. `redact.rs` lists the few it keeps, such
as `$filter`.

---

## 8. Data model

- `wire.rs` types tolerate unknown and missing fields and keep the raw JSON. A null site property
  must not fail a list.
- **Permission masks are one `u64`**, built from the `High` and `Low` values SharePoint sends. The
  Python client once swapped the halves, so a copied permission level granted different rights
  (py#959). Both clients also compare "full control" against `0xFFFF`-sized values, which looks
  wrong; PR 1.6 records the true value.
- Principals keep SharePoint's login name (`i:0#.f|membership|…`, `c:0t.c|tenant|…`) beside a
  friendly form. Claims such as "Everyone except external users" get their own type, because they
  matter most in an access report.
- `access show` gives, per principal: the rights, **each path by which they arrive** (direct,
  group, link, site admin, Microsoft 365 group) and where the assignment is defined. Graph does
  not return `inheritedFrom` for SharePoint (Docs), so this uses REST. It has sent an empty one, which
  names no folder (Observed).
- CSOM enums and dates have typed readers. CSOM months count from zero (m365#7674).
- Never trust a count over the rows (m365#7674: `TotalUserCount` was 0 while users were returned).

---

## 9. What past bugs demand

### 9.1 What was read

| | cli-microsoft365 | Python client |
|---|---|---|
| Issues reviewed | 247 SharePoint, sign-in and transport bugs, of 602 labelled bugs | 336 bug-labelled or error-titled issues |
| Not relevant here | 44 SPFx | 40 packaging |
| Highly relevant | 97 | 120 |
| Cause confirmed in a diff or source | 115 | 50 |

The rest are weaker: 54 plus 74 rest on commit or thread evidence, and 35 plus 212 are inferred
from the report alone. Long bodies were read in shortened form. The classes are judgement calls.

**Three patterns stand out.**

1. **Regressions came from replacing shared layers** (option parser, HTTP library, auth library,
   URL helper), not from commands. Tests at the wire level belong there.
2. **Fixes to encoding and addressing caused the next bug** at least three times.
3. **Unsafe defaults lasted for years** and could only be reversed in a breaking release.

### 9.2 Rules, each with a named test

`tests/regressions.rs` has one test per rule, named `r05_token_audience_is_the_host` and so on. A
rule may not be dropped without editing this table.

| Rule | Requirement | From | PR |
|---|---|---|---|
| R-01 | A failed sign-in never looks like success; it carries the `AADSTS` code | py#120, #118 | 1.1 |
| R-02 | ACS credentials get an explanation, not a 401 | py#902, #1012 | 1.1 |
| R-03 | `authorization_pending` and `slow_down` are states, not errors | m365#6692 | 1.1 |
| R-04 | Damaged saved state gives a clear error and can be logged out | m365#7589 | 1.1 |
| R-05 | Token audience is the host; a token never reaches another host | py#541; m365#113, #1180 | 1.2 |
| R-06 | Expiry is handled during paging, upload and waits (fake clock) | py#947, #974 | 1.2 |
| R-07 | Encoding round trip for `' # % + & ? * ~`, space, literal `%20`, Hebrew and emoji, on every endpoint | m365#7552; py#918, #978, #1052 | 1.4 |
| R-08 | URL table: root, `/sites/`, `/teams/`, `/personal/`, subsite, trailing slash, case, `/sites/a` against `/sites/archive` | m365#3823, #6618, #7610; py#722 | 1.4 |
| R-09 | A subsite path reaches the subsite, and the output names it | py#115, #515 | 1.4 |
| R-10 | Empty identifiers are refused before sign-in | m365#6055 | 1.4 |
| R-11 | 404 is worded "missing or hidden". A file can be read without reading its web | py#824, #897 | 1.5 |
| R-12 | Errors are classified by code; tests use a German error body | m365#2861, #5889 | 1.3 |
| R-13 | HTML or text with status 200 is an error | py#425, #466 | 1.3 |
| R-14 | Every list reaches the end or exits 4 | m365#2692; py#187, #599, #915 | 1.3 |
| R-15 | The threshold error is recognised and not retried | py#636, #726, #949 | 1.3 |
| R-16 | Permission masks match server samples | py#959 | 1.6 |
| R-17 | Transfers at 0, 1, chunk−1, chunk, chunk+1, 2×chunk+1 bytes keep size and hash | m365#2199; py#265, #206 | 1.7, 5.2 |
| R-18 | Downloaded JSON is bytes, byte for byte | m365#7591; py#598 | 1.7 |
| R-19 | More than 1 MB of JSON survives a slow pipe | m365#1266 | 1.3 |
| R-20 | Every write is read back; a silent no-op exits 4 | py#183, #868; m365#4055 | 5.1 |
| R-21 | A write is sent once, whatever the answer | m365 `request.ts:202` | 5.1 |
| R-22 | A failed upload leaves the original intact (fault at every step) | py `collection.py:199`; m365#6011 | 5.2 |
| R-23 | Copy leaves the source in place. Its status is polled with reads and a deadline | py#162; m365#5504 | 5.3 |
| R-24 | `007`, `1.0`, `1e5`, `true`, `null` and `""` are stored as typed | m365#702, #1297, #5789, #7693 | 6.1 |
| R-25 | CSOM XML survives `& < > " '` and newlines; one `Method` per field | m365#6430, #4167 | 3.1 |
| R-26 | Errors inside HTTP 200 are found: CSOM `ErrorInfo`, field `HasException`. No request of 6.1 answers that way | m365#511, #5685 | 3.1 |
| R-27 | A CAML or filter mistake cannot widen a result | py#290, #608, #706 | 2.2 |
| R-28 | Granting access never breaks inheritance as a side effect | m365#6555 | 6.3 |
| R-29 | No match means empty, never "everything" | m365#7126 | 3.2 |
| R-30 | Group and site state are both reported after delete or restore | m365#3186, #6021 | 7.4 |
| R-31 | `--verbose` and `--trace` contain no token, pre-authenticated URL or key | m365 `Auth.ts:208` | 1.3 |
| R-32 | Query options are asserted as exact strings | py#1063 | 1.3 |

### 9.3 Defects that look present in those projects today

Found by reading, not by running. The items marked ✓ I checked in source myself. Reporting them
upstream is not planned (section 12.1, D5).

| Project | Defect |
|---|---|
| m365 ✓ | 429 and 503 are retried forever, writes included (`src/request.ts:202-214`) |
| m365 ✓ | `--debug` prints full access tokens (`src/Auth.ts:208, 218`), and users post debug output in issues |
| m365 ✓ | `listitem set --systemUpdate` puts field values into XML unescaped (`src/utils/spo.ts:1798`) |
| m365 ✓ | Search text goes into the URL unencoded (`spo-search.ts:159`) |
| m365 ✓ | A failed existence check leads to an overwriting upload (`file-add.ts`) |
| Python ✓ | Large uploads first write an empty file over the target (`files/collection.py:199`) |
| Python ✓ | `upload_with_checksum` sends only the first chunk (`files/collection.py:163-175`) |
| Python ✓ | Site prefix removed as plain text, so folders can be created in the wrong place (`folders/collection.py:50`) |
| Python ✓ | Every update and delete sends `If-Match: *` (`sharepoint/request.py:115, 118`) |

---

## 10. Testing, documentation and release

**Testing** follows `purview` section 8.

- `execute_with(Env)` runs whole commands in-process. Graph, tenant, `-my`, `-admin`, identity and
  "foreign" hosts are **separate mock servers**, so a request to the wrong host fails the test.
- **Persona suites.** Each read command runs against the same fixture site as six identities. The
  expected 403s and 404s come from `docs/api-notes.md` once observed.
- Property tests cover paths, OData literals, CSOM XML and `sanitize`.
- Only synthetic data: `contoso.example` people, `contoso.sharepoint.com` hosts and
  `00000000-0000-4000-8000-…` ids. The public-data lint is copied from `purview` and extended to
  refuse any other `*.sharepoint.com` host.

**Documentation:** `man/spo.1`, `README.md`, `AGENTS.md`, `SKILL.md`, `docs/auth.md`, `docs/safety.md`,
`docs/command-reference.md`, `docs/troubleshooting.md`, `docs/api-notes.md`.

**CI and release** are copied from `purview`: Linux, macOS and Windows; `clippy -D warnings`;
`cargo deny`; the lint workflow; signed and notarised macOS builds; the Homebrew tap. Signing
identifier: `com.aberoham.spo`. Toolchain pinned to the siblings' 1.100.0.

**New dependencies** beyond `purview`'s: `quick-xml` (CSOM), `proptest` (dev), and in phase 4 one
RSA signing crate, chosen in PR 4.1. quickXorHash is small enough to write ourselves.

---

## 11. Implementation plan

Each PR carries its tests and documentation and ends with the standard checks. A PR marked
**live** needs the machine with SharePoint access. **Read-only phases come first**, so the tool
can be used safely on a real tenant while its behaviour is still being learnt.

### Phase 0: scaffold

- **0.1 Skeleton.** Manifest, `version`, `Env`, errors, output, config, redactor, lint, CI,
  `AGENTS.md`, `NOTICE`, `.gitignore` (including `research/`).

### Phase 1: identity and first reads. *The build to take to the live machine*

- **1.1 Sign-in.** Device code and browser, credential store, access levels. R-01 to R-04.
- **1.2 Hosts and tokens.** `hosts.rs`, four resources, one refresh token. R-05, R-06.
- **1.3 Transport.** Routes, retries, paging, error classifier, trace. R-12 to R-15, R-19, R-31, R-32.
- **1.4 Paths.** `path.rs`, `odata.rs`, target resolution. R-07 to R-10.
- **1.5 Reads.** `site list`, `site get`, `file list`, `file get`, `file versions`,
  `admin settings get`. R-11.
- **1.6 `doctor` and `access mine`.** Needs declared for every command so far. R-16.
- **1.7 Download.** R-17, R-18.
- **1.8 App registration.** `create-spo-app.sh`, the administrator request, `docs/auth.md`.
- **1.9 Live checks.** Section 11.1. Results go into `docs/api-notes.md`, and labels here are
  updated.

**Release v0.1.0** (read-only, apart from the writes of phases 5 and 6 that are built).

### Phase 2: lists and access reports (read-only)

- **2.1** `list` commands. **2.2** `item` reads, filters, threshold guidance (R-27). Built.
  **2.3** `site admins`, `group`. Built. **2.4** `access show`, `access broken`, `link list`. Built.
  **2.5** `search`. Built. **2.6** `recycle-bin list`. Built. **2.7 live:** compare `access show` with the
  portal on sites with broken inheritance, links and a channel. Done for files of a OneDrive, with people
  and links: the same people and roles. The commands also worked on a team site and on the site of a private channel
  (recorded as `teams` and `channel`), without a comparison with the portal.

### Phase 3: tenant administration (read-only)

- **3.0 live:** try the `-admin` REST routes that existing clients use, and decide REST or CSOM for
  each command. Prefer documented Graph, then REST, then CSOM.
- **3.1** `csom.rs`, only if 3.0 needs it (R-25, R-26). **3.2** `admin site list` and `get` (R-29).
  Built. **3.3** `admin site admins`, `admin deleted-site list`. Built. REST named no next page for either
  list, and left out sites of a large tenant without a sign, so both lists are read over CSOM. **3.4** `admin settings get --all`.
  Built, over REST.

The `-admin` API is undocumented; one route that cli-microsoft365 uses is
under `SPOInternalUseOnly.Tenant`. It stays inside `surface/admin.rs`, tolerates unknown fields, and
fails with "Microsoft may have changed this" plus the correlation id.

### Phase 4: app-only

- **4.1** Certificate sign-in. Built. **4.2** `doctor` for apps, both `Sites.Selected` catalogues. Built.
  **4.3** `admin site list` through Graph. Built, from the documentation alone. **4.4 live.**

### Phase 5: file writes

- **5.1** `safety.rs` with read-back, first used by `folder create` (R-20, R-21). Built, and worked
  on a live tenant.
  **5.2** `file upload` (R-17, R-22). Built, and worked on a live tenant.
  **5.3** Rename, move, copy (R-23). Built, and worked on a live tenant, a copy also to another site.
  **5.4** Delete and `recycle-bin restore`. Built, and worked on a live tenant.
  **5.5 live**, on a disposable site.

### Phase 6: item, link and permission writes

- **6.1** `item` writes (R-24). Built, and worked on a live tenant. They send JSON to `items`, not `ValidateUpdateListItem`: that request
  can name the version (7.2, rule 1; Observed), and SharePoint does not read numbers and dates by the site's language. Columns for
  people, lookups, links and several choices have worked in one list on a live tenant. **6.2** `link create`, for the
  organisation, anyone or named people, `link revoke`, and `link revoke-listed`, whose plan holds one request for each link. Built.
  **6.3** `group member add` and
  `remove`. Built. `access` writes (R-28). Built. **6.4 live.** All of them have worked on a tenant made for tests.

### Phase 7: tenant writes

- **7.1** `admin site admin add` and `remove`. Built. **7.2** `admin site set`, `admin settings set`. Built.
  **7.3** `admin app-grant`. Built. **7.4** Site create, delete, restore (R-30). Built, without sites that belong to a
  group. **7.5 live**, on a **test tenant only**. All of them have worked there for an app, a Global Administrator and a SharePoint Administrator (Q28).

### 11.1 First session on the live machine

Everything here is read-only. Without an app registration and consent nothing works, so step 1 is
worth starting **before** the code is ready.

1. **Get a registration.** An administrator runs `contrib/create-spo-app.sh`. Anyone else
   sends the request document to one. Reusing an existing `entra` or `purview` registration would
   work technically, but would widen a permission set that those tools keep narrow on purpose.
2. Clone, then `cargo test` and `cargo build --release`. The program is `target/release/spo`. On
   macOS, the keychain asks again after each new build. A self-signed certificate does not stop
   that (Observed); the first lines of `contrib/resign.sh` say why.
3. `spo auth login --client-id … --tenant-id … --tenant-host …`
4. `spo doctor`. **This tells us which persona we have**, and so which phase comes next.
5. `spo doctor --site` for one site you own, one you only read, and one you cannot open.
6. `site list`, `file list` and one small download, each with `--trace DIR`. Keep `DIR` outside the
   repository. Then `file get` with an address from the browser and `--verbose` (Q13), and downloads
   of a Word file and a PDF (Q14).
7. If you are an administrator: `spo auth login --access admin-read`, then `doctor` again.
8. Record answers to section 12's questions in the table of `docs/api-notes.md`, which gives the
   command for each: status codes, field names and
   types. **Never** copy names, URLs, ids or counts from the tenant, and never commit a trace. The one
   exception is what `tests/live/clean.py` writes from a tenant made for tests.

| If `doctor` shows | Do next |
|---|---|
| Ordinary user or site owner | Phases 2 and 5. Phase 3 can be built but not checked |
| SharePoint Administrator | Phases 2 and 3 |
| Global Reader | Phase 2, and Q1 |
| No delegated consent, but an app with a certificate | Bring phase 4 forward |

---

## 12. Decisions, open questions and risks

### 12.1 Decisions

Settled by the maintainer on 27 December 2026.

| | Question | Decision |
|---|---|---|
| D1 | Name | Crate and repository `ms-spo-cli`, binary `spo` |
| D2 | Is app-only access needed early? | No objection to the default: phase 4 |
| D3 | How far should tenant writes go? | No objection to the default: settings and site lifecycle, last, never permanent deletion |
| D4 | Is there a test tenant? | Yes, since 28 December 2026. Phase 7 was tried there and nowhere else |
| D5 | Report the defects of section 9.3 upstream? | No. If anything, pull requests later; the focus is this project |

### 12.2 Questions only a live tenant can answer

`docs/api-notes.md` has the details, and more questions, up to Q28.

| | Question | PR |
|---|---|---|
| Q1 | Does Global Reader work on the `-admin` host? Microsoft's role page suggests yes; cli-microsoft365's docs say no. Answered: yes, for reading sites, storage and settings, and not for version limits and version trimming. Graph refuses it app grants too (Observed; `docs/api-notes.md`) | 1.9 |
| Q2 | Which status does each surface give for: no access, missing, locked, archived, Restricted Access Control, Conditional Access? Answered in part: no access 403 and missing 404 from both; archived or locked 423 from Graph and 403 without a body from SharePoint, so those two look alike; a read-only site refuses only changes (Observed). Open: Restricted Access Control and Conditional Access | 1.9 |
| Q3 | Does one refresh token silently give an `-admin` token under this tenant's Conditional Access? Answered: yes, with one device code sign-in (Observed) | 1.9 |
| Q4 | What is the least SharePoint permission for site permissions and for `-admin` reads? Microsoft names `AllSites.FullControl` (Docs). Answered in part: `AllSites.Read` got 403 for site permissions (Observed). Less was not tried on the `-admin` host | 1.9, 3.0 |
| Q5 | Is `Files.ReadWrite` alone open to user consent? It is not on the blocked list, so an "own files only" mode might need no administrator. Answered in part: the policy of a new tenant does not exclude it (Observed), so it should be (Derived). Nobody without a role was seen to agree | 1.9 |
| Q6 | What are the exact `High` and `Low` values of full control? Answered: 2147483647 and 4294705151 for the administrator of a OneDrive (Observed) | 1.6 |
| Q7 | Can `-admin` REST replace CSOM for site listing, properties and deleted sites? The service describes all of them for REST (Community); how a list goes on after its first page is not known. Answered: REST cannot for the two lists, because it does not name the next page, and CSOM needs no digest (Observed) | 3.0 |
| Q8 | What does search return for a `Sites.Selected` app? Answered: 403, also with a grant on a site (Observed). `search` refuses to run for an app | 4.4 |
| Q9 | Does a Graph upload avoid the 5,000-item threshold that REST uploads can hit? Answered in part: in one library of 5,150 files neither was refused (Observed) | 5.5 |
| Q10 | Which permission does granting an app access to a *list* need? Two Microsoft pages disagree. Answered in part: `Sites.FullControl.All` is enough (Observed). So is `Sites.Selected` with full control or ownership of the site (Docs) | 7.3 |
| Q11 | Which hosts serve pre-authenticated download and upload URLs? Answered: for a download, the host that the file is on, the tenant's or `-my`; for an upload, one of the tenant's hosts (Observed) | 1.7, 1.9 |
| Q12 | Does an unmanaged-device policy block API downloads? Answered in part: the setting of a site alone blocked nothing within two minutes (Observed). Open: after a day, which it can take (Docs), and with a Conditional Access policy that enforces it | 1.9 |
| Q13 | Does Graph's `/shares/{id}/driveItem` answer a sign-in that holds only `Files.Read.All` and `Sites.Read.All`? Answered: yes for a file and a library. The address of a site gets 400 (Observed) | 1.9 |
| Q14 | Do the size and quickXorHash that Graph gives match the bytes it serves, for Office files too? Answered: yes, for a `.docx`, an `.xlsx` and a `.pdf` (Observed) | 1.9 |
| Q15 | What does the recycle bin show to someone who is not a site administrator, and is a long one sent whole? Answered in part: 403 for the whole bin, and the first stage of the web's own. An administrator got thousands of entries at once (Observed). Whether the others are shown all of theirs is not known | 2.7 |
| Q16 | What does Graph answer to `conflictBehavior: fail` when a folder's name is taken, and does a new folder show in the next read? Answered: 409 `nameAlreadyExists`, and the next read shows a new folder (Observed) | 5.5 |
| Q17 | Does SharePoint check `If-Match` again when an upload session ends, and does opening one change the file's ETag? Answered in part: opening one leaves the ETag alone (Observed). Whether SharePoint checks again is not known, because `spo` looks itself before the end and cancels | 5.5 |
| Q18 | Does the REST restore work as clients send it, for a member who is not an administrator too? Does adding a file to a folder change the folder's ETag? Answered: it works, also for a member. The folder's ETag stays (Observed) | 5.5 |
| Q19 | Do rename, move and copy work as documented? Which host has the status address of a copy, and are Office files rewritten? Answered: yes. The status address was on the site's own host, and copied Office files kept size and hash (Observed) | 5.5 |

### 12.3 Risks

| Risk | Response |
|---|---|
| The `-admin` API changes without notice (18 cli-microsoft365 issues are service changes or undocumented APIs) | One module, tolerant models, Graph as soon as it offers the same |
| No administrator will consent | Q5's "own files" mode; the request document |
| An access report is trusted but incomplete | Exit 4, and list what could not be read. Never a bare "no one else has access" |
| An agent is misled by text in a file or list | `--wrap-untrusted`; writes need approval |
| Retention, labels and policies interfere with writes | Read back; never claim success from a 200 |
| Large tenants are throttled | Reads are sequential by default. Permission calls cost 5 units against 1 or 2 for others (Docs) |

### 12.4 Dates to watch

| Date | Change |
|---|---|
| 2027-01-31 | App-only app-catalog writes need a new permission |
| Until 2027-02 | Classic tenant admin *pages* retire. No effect on APIs is stated, but watch `-admin` |
| 2027-07-01 | Remote event receivers stop; unpaid unlicensed OneDrives may be deleted from this date |

Graph's site create, archive and lock-state features were still beta when read. When they reach
v1.0 they should replace `-admin` routes.

---

## 13. What building changed

| Section | Before | Now |
|---|---|---|
| 3.5 | `file` commands use Graph alone | They fall back to SharePoint when `/shares` refuses (Q13) |
| 3.1 | Every global flag from the start | Flags for writes arrive with the writes |
| 3.1 | `SPO_YES`, as in `purview` | None |
| 4.5 | A code `WriteOutcomeUnknown` | The result is printed with the check `unverified`, and exits 4 |
| 4.2, 4.4 | `ReadPost` in phase 1 | No phase 1 command needs a `POST`, so it arrives in phase 2 |
| 4.7 | Literals encoded the same way everywhere | Quotes are encoded too in a query |
| 6.3 | `doctor` tests `-admin` at every level | Only at the admin levels; otherwise `unknown` |
| 12.2 | 12 questions | 17 |
| 4.9 | Empty files are uploaded without a session | Refused: that request documents no protection against replacing a file |
| 3.5 | A mismatch of an Office file after an upload | A success with the check `rewritten-by-service` and a note |
| 7.5 | Query values removed from every address printed | Removed from errors, `--verbose` and `--trace`; results show addresses whole |
| 3.5 | `list` and `item` use Graph and REST | REST alone, which has every column type and counts hidden rows |
| 4.5 | One `Accept` header for both APIs | One for each: Graph refuses SharePoint's |
| 4.8 | A short list is found by the server's count of the answer | Rows are also compared with the list's own `ItemCount` |
