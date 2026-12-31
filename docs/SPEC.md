# `ms-spo-cli` (`spo`): specification and implementation plan

Status: v1.4, 2026-12-29. Every phase of section 11 is built: phases 0 to 7, and the
commands added since (`recycle-bin empty`, `link revoke-listed`, `admin site set-listed`, `access outside`, and the `admin
version-report`, `version-trim` and `version-limit` commands). All of them have worked on a live tenant,
those of phase 7 on a tenant made for tests, for an app, a SharePoint Administrator and a Global
Administrator. `link made`, added after them, has worked there as an app with full control, and elsewhere for an administrator and a member of a site; a visitor, a subsite and a long list are not tried. Versions stay below 1.0 (`0.N.P`, since 0.2.0 without `-rc`) until the live checks of PR 1.9 are done:
`docs/api-notes.md` has the answers so far, and section 12.2 says which questions are open.

This document was compared with the code on 29 December 2026, and again after pull requests 87 to 92
were merged. What it promised and the code does not do is in section 14, and is no longer stated as fact elsewhere. Section 13 lists what changed while
building.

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
- **Bulk writes** in v1. One command changes one thing that the person named. Five commands change
  many things under one plan, each asked for by the maintainer, and each needs the digest of the plan or
  a typed answer: `link revoke-listed` (200 links at most), `recycle-bin empty`, `admin version-trim start`,
  `admin version-limit set` and `admin site set-listed` (200 sites at most, and one setting). No command takes a list of files, folders or rows.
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

As in `purview`, without its code 5:

| Code | Meaning |
|---|---|
| 0 | Success, or `--dry-run` |
| 1 | Failure, including argument errors and refusals |
| 3 | Write not applied: not confirmed, declined, or digest mismatch |
| 4 | Finished but incomplete or unverified. The output is printed whole with `outcome.reasons`, unless a write was sent and its result could not be printed |
| 130 | Interrupted |

No command exits 5, and there is no `resume` (section 14). The one wait with a deadline is that for a
copy: after five minutes the result is `unverified` and the exit code 4.

Exit 4 matters more here than in `purview`. A list that stopped early, a permission report with
unreadable parts and a write that could not be read back all exit 4, never 0 (R-14, R-20).

A write's `results` are `{"applied", "check", "plan", "result"}`. `applied` is `true` when the write was
verified, `false` when nothing was sent, and `null` when it is not known. With exit 3 the envelope
also has `error`, and `--results-only` does not remove it.

JSON is `{"results": …, "count": …}`, and errors are `{"error": {"code", "status", "message"}}`, with `retryAfterSeconds` when the server asked for a wait
and `correlationId` when the failure is about an answer of Graph or SharePoint that had an id (section 4.6).
Lists too large to hold in memory can stream JSON Lines with `--jsonl`: `file list`, `item list` and
`file download --recursive` do. Each prints its rows or files as they arrive, then one line with the outcome.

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
| `file download <target> --out PATH`, and `--recursive` for a folder or a library, file by file | read | G, R | 1 |
| `list list <site>`, `list get <site> <list>`, `list fields <site> <list>` | read | R | 2 |
| `item list <site> <list> [--filter EXPR] [--field NAME] [--jsonl]`, `item get <site> <list> <id> [--field NAME]` | read | R | 2 |
| `search <KQL>` | read | G | 2 |
| `recycle-bin list <site> [--stage 1\|2]` | read | R | 2 |

The `file` commands look a target up by its address through Graph's `/shares`. Microsoft lists
`Files.ReadWrite` as the least delegated permission for that (Docs), which a read-only sign-in does
not have, so it may be refused (Q13). On 400, 403 or 404 the tool asks SharePoint which web holds
the address, finds the library whose address contains the path, and reads the item by its path. If
that fails too, it reports the first refusal, with one exception. Graph answers 403 for an address where
nothing is (Observed). So when the site could be read and no library that Graph shows holds the path,
SharePoint is asked about the path as a file, as a folder and as a list. Only if all three answer 404 is
the answer "missing or hidden". Otherwise the first refusal stays, with the causes that fit a site that
answered (section 6.4). A library typed by its title gets, besides the answer, the path of the library
with that title.

A list is named by its title or its id. A path such as `Lists/Tasks` is taken when no list has that as
its title and SharePoint says that the list's root folder is at that path.

`file download --recursive` goes on when one file fails. It does not go on after what every file would
meet: a refusal of the account, a full disk, or a service that fails three times in a row. It then stops
with one general reason and exit code 4. It leaves out, with a reason for each and exit
code 4: names that cannot be used on this computer, names that begin with a dot, names that this computer
cannot tell apart, folders behind a symbolic link, OneNote notebooks, and files that are here already
unless `--force` is given.

`site list` **must say that it is a search result**. Search is trimmed to what the caller can
see, and Restricted Content Discovery hides sites without changing permissions (Docs). Absence
from the list is not proof of no access.

#### Access

| Command | Class | Surface | From |
|---|---|---|---|
| `access show <target>` (who can reach this, and how) | read | R | 2 |
| `access mine <target>` (my effective permissions) | read | R | 1 |
| `access broken <site>` (where inheritance is broken) | read | R | 2 |
| `access outside <site>` (what is open to guests, or to anyone with a link; `--include-organization` for everybody inside as well) | read | R, G | 2 |
| `access people <site>` (who gets in through a group of the directory) | read | R, G | 2 |
| `site admins <site>` | read | R | 2 |
| `group list <site>`, `group members <site> <group>` | read | R | 2 |
| `link list <target>` | read | G, R | 2 |
| `link made <site>` (when the site says each sharing link was made, and by whom; no audit log) | read | R | after 7 |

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
| `link revoke-listed <file>`: the links that a report names, 200 at most | G, and R for the checks | never. Digest needed, or `revoke` and the number of links typed at the prompt, such as `revoke 12` | 6 |
| `access grant`, `access revoke`, `access break-inheritance`, `access restore-inheritance` | R | plan records the earlier state, and for `revoke` of a person whether they keep access | 6 |
| `group member add`, `group member remove` | R | reverse command | 6 |
| `admin site admin add`, `admin site admin remove` | A | reverse command | 7 |
| `admin site admin remove --gone` (the account was deleted or disabled) | A to look, R to change | never, while SharePoint does not find the account | 7 |
| `admin site set` (sharing, quota, lock, and four settings for sharing links: the default type and permission of a link, a link to existing access first, and whether links for the organisation can be made) | A | plan records the earlier values; a site that had 0 for links for the organisation cannot get 0 back | 7 |
| `admin site set-listed <file>`: whether the sites that a file names forbid links for everybody in the organisation, 200 at most | A | never for the links that people had. The report of a run, given back with the other value, changes back the sites that it changed, or may have changed. Digest needed, or `disable` or `enable` and the number of sites typed at the prompt, such as `disable 12` | 7 |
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

`group member add` and `access grant` take a person as the address that they sign in with, as another
address of theirs, or as a login name. A login name is sent as typed. For an address they look up whose it
is, with reads only, in this order: whoever signs in with it among the people of the site; whoever has it as
their email there, asked as typed and in small letters; and SharePoint's search for people
(`clientPeoplePickerResolveUser`, a `ReadPost`). The first wins. The second is taken only if the search
gives the same login name, or knows nobody while the login name is a guest's that holds the address. One
rule holds throughout: every answer that is used has to be readable in full, and any sign of another
principal sends nothing. Several, nobody, and sources that do not agree are errors that name whoever was
found. The plan shows the login name, the name and whether it is a guest, and `preflight` says how the
person was found; the digest covers all of it, and the address is looked up again before the write. If the
search refuses the question (HTTP 400, 401 or 403) and the site named nobody, the login name is made from
the address, as before. That holds too when the site could not be asked by email (HTTP 400): the address is
then taken as a name to sign in with although it is not known whether the site knows it, and the plan says
so in either case. `access grant` gives a role to the number that the site has for somebody, so it
refuses whoever the site does not know and names the `group member add` to use; it never calls
`ensureuser`. The requests, and what was seen of them, are in `docs/api-notes.md`, "Finding a person by an
address".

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
| Exit codes | 0 to 10 | 0, 1 | 0, 1, 3, 4, 5, 130 | 0, 1, 3, 4, 130 |

### 4.2 Crate layout

The layout as it is. There is no `csom.rs`, no `poll.rs` and no `model/valid.rs` or `model/requests.rs`,
which earlier versions of this section listed. The XML of the older client protocol (CSOM) is written in
`routes.rs` and `commands/admin_write.rs` (section 4.4). A copy is waited for in `commands/relocate.rs`.

```text
src/
  main.rs, lib.rs, cli.rs     as purview: execute() and execute_with(Env) -> Outcome
  env.rs                      endpoints, store, clock, streams, browser, interrupt
  auth.rs                     device code, PKCE; the assertion of an app
  certificate.rs              the PEM file of an app: certificate and key
  token.rs                    TokenProvider keyed by Resource
  hosts.rs                    TenantHosts: tenant, -admin, -my; the only source of origins
  secrets.rs config.rs origin.rs redact.rs trace.rs output.rs
  quiet.rs                    the note that a slow command is still working
  error.rs                    SpoError and the error classifier (section 4.6)
  path.rs                     ServerRelativePath, Place (a host and a path), Typed, the encoder
  odata.rs                    ODataLiteral, ODataExpr
  capability.rs               Need, Capability, have/missing/unknown (section 6)
  routes.rs                   ReadRoute, ReadPost, WriteRoute: every request the tool can send
  http.rs                     the one transport: origin check, retry, bounds, tracing
  surface/
    graph.rs                  sites, drives, links, settings, search
    rest.rs                   _api on a site host
    admin.rs                  the -admin host: _api/SPO.Tenant and ProcessQuery
  transfer/
    download.rs upload.rs quickxor.rs
  model/                      wire.rs permission.rs access.rs admin.rs group.rs hit.rs link.rs
                              list.rs recycle_bin.rs
  commands/                   mod.rs and doctor.rs; one file per noun for the reads (site, file, folder,
                              list, item, search, recycle_bin, group, link, access, admin, auth); the
                              writes beside them (upload, relocate, delete, restore, empty_bin, row_write,
                              link_write, link_revoke_listed, group_write, access_write, admin_write,
                              app_grant, version_report, version_trim, version_limit, version_what_if);
                              and what several share (new_place, other_ways, outside)
  safety.rs                   WritePlan, approval, ApprovedWrite, the check
contrib/                      create-spo-app.sh, install.sh, resign.sh
man/spo.1                     the manual page, written by hand
tests/
  cli.rs flows.rs             whole commands: sign-in, options, reads
  regressions.rs              the rules of section 9.2
  encodings.rs                R-07, R-25 and R-26: what goes onto the wire for awkward text
  write_answers.rs            R-21 for 34 commands that write
  large_lists.rs folder_downloads.rs messages.rs
                              `item list` on long lists; `file download --recursive`; what is said
                              when something is not as the person thought
  routes.rs                   the exact lists of requests; no HTTP call outside http.rs
  writes.rs uploads.rs relocations.rs deletes.rs empty_bin.rs rows.rs links.rs groups.rs access.rs
  outside.rs apps.rs tenant_writes.rs version_reports.rs version_trims.rs version_limits.rs
  recordings.rs recordings/   what a tenant made for tests really answered, played back
  documents.rs fixture_lint.rs  the generated documents; the public-data lint
  support/mod.rs              the harness: six mock hosts
  fixtures/auth/              answers of the identity platform
  live/ scripts/              the scripts that record, and the test of the registration script
```

**Reuse.** `origin`, `redact`, `trace`, `env`, `secrets`, `config` and `output` were copied from
`purview` nearly unchanged, and `auth`, `token` and `safety` copied and generalised. `NOTICE` records
this, as the siblings do. `purview`'s `poll` was not copied: nothing uses it. There is no shared crate:
four repositories would then have to release together. Reconsider once this tool has shipped 1.0.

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
| `ReadPost`, which makes its own body | search, `GetSiteAdministrators`, the two lists of sites over CSOM, the admin center's list of sites, the state of a version report or trim | yes; each variant carries a note showing why it changes nothing |
| `WriteRoute` | everything else | **never**, only through `ApprovedWrite` |

A CSOM request body can contain any operation, and there are no separate types for a CSOM read and a
CSOM write (section 14). The XML is text, put together with `format!`. Every value in it goes through
`routes::xml`, which escapes it, and refuses a control character before anything is sent. What keeps a
read from being a write today:

- A `ReadPost` makes its own body, and a caller gives it values only (an address, an id, where a page
  starts), never a method name. The three CSOM reads name their method in `ReadPost::body` itself:
  `GetSitePropertiesFromSharePointByFilters`, `GetDeletedSitePropertiesFromSharePoint` and
  `GetFileVersionExpirationReportJobProgress`.
- `the_reads_that_are_posts_are_exactly_these` in `tests/routes.rs` holds every `ReadPost` with its
  whole address and body, and has no wildcard arm, so a new one does not compile until it is listed.
- The two CSOM writes, `SetSiteAdmin` and `NewFileVersionExpirationReportJob`, are `WriteRoute`s and
  go only through an approved plan.

Nothing in the types stops somebody from adding a `ReadPost` whose body calls a method that writes. The
test makes such a change visible; it does not judge it.

**Form digests.** We send none on REST. Microsoft documents that OAuth-authorised requests do
not need one (Docs), and most REST write commands in cli-microsoft365 send none (Community).
This removes the bug where every request fetched a digest and caused 429s (py#283, #687). CSOM on
the `-admin` host does send one in existing clients. It needs none either (Observed), so `spo` never
asks for a digest.

### 4.5 Transport rules

- **Origins.** Send a request only to an exact origin from `hosts.rs`. Redirects are disabled.
  Any other `https` URL is refused. cli-microsoft365 accepts any `https://` URL as a SharePoint
  URL and would request a token for it.
- **Three exceptions, none carrying a bearer token.** Graph answers a download with a 302 to a
  pre-authenticated URL (Docs), an upload session returns one, and so does the start of a copy, for its
  status. All must be `https` on one
  of the tenant's own hosts (Assumption, Q11). Any other host is refused and named in the error, except that a copy is then looked for in its new place. All three URLs are **secrets**: registered with the
  redactor and never printed or traced.
- **Retries, reads only.** Three attempts (`MAX_ATTEMPTS`), the first included, on a connection error, a
  timeout, a body that was cut off, 429, 502, 503 and 504. The wait is `Retry-After`, in seconds or as a
  date, up to 5 minutes (`MAX_READ_WAIT`); a longer one ends the read with the server's error. One run
  waits 15 minutes in all (`MAX_WAITED`) in this way. That is looked at before a wait begins: a wait of
  more than 60 s (`MAX_RETRY_AFTER`) that would take the run past 15 minutes is not begun, and the read
  ends with the server's error. 60 s is also the most for the content of a file, an upload and the look
  after a write. The questions about how far a copy is are an exception: they wait
  as long as the server asks, if that still fits into the five minutes for the copy. Without `Retry-After` the wait is exponential back-off with jitter. A wait of 20 s or
  more is announced on stderr, and a command that has been silent for 10 s says so, and then every 30 s
  (`quiet.rs`). A 500 is retried only when its error code is not a known permanent one: the list-view
  threshold arrives as a 500 (R-15). A first 401 gets one new token and one more request, even after the
  third attempt, so a read is sent four times at most. A 401 with a claims challenge gets neither: only
  a new sign-in can answer it, and the read ends at once with `ClaimsChallenge`.
- **Writes** are sent once. Work that is too much for one request can be several under one plan, no two alike, and stops
  at the first without a clear yes. A timeout, 408, 429, 5xx or unreadable success leaves the outcome unknown,
  and a read follows to find out what happened. The result is `unverified` whatever that read shows,
  because someone else may have made the same change. The one exception is a copy whose own status address
  says that it finished. A row that the list refuses by its own rule comes as a 500 and is
  an error, because nothing was saved (Observed). Any other 4xx, or a connection that could not be
  opened, is a plain failure: nothing was changed, and only then is the exit code 1. Each write names
  the one status that means it was done, and any other 2xx is unclear too. After a 408, 429 or
  5xx the read waits for `Retry-After`, but no longer than 60 s.
- **Throttling.** Honour `Retry-After` on 429, 502, 503 and 504. `RateLimit` headers are not read at
  all: Microsoft's page recommends them in one place and says SharePoint does not return them in
  another. User-Agent: `NONISV|ms-spo-cli|spo/<version>`. A command that reads the tenant and waited a
  second or more for busy servers ends with a note on stderr that says how long. The note is left out
  when the command failed and `--json` was given, and it is not in the JSON. `doctor` and the `auth`
  commands print no such note, and the wait for a copy that is still working is not counted.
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
| `NotFoundOrHidden` | 404, or 500 with `SpoNoSiteException`, which the `-admin` host sends. Only the 404 lets a write take something for absent. Also given in place of Graph's 403 when SharePoint answers 404 for the path as a file, a folder and a list (section 3.5) | missing, **or** hidden from this identity |
| `PersonNotFound` | 404 with `-2130575276`. With status 0, set by `group member add` and `access grant --person` themselves when the site and SharePoint's search for people know nobody by the address: no answer said it, and nothing was sent | that it is the person who was not found |
| `NotAPerson` | status 0, set by the same two commands when what the address stands for is no person: the site or the search calls it something else than a user, or its login name is not one person's. By the fields of the answers, never by their words | what it is in plain words, such as a security group, and the login name to give if that is meant. `--verbose` has the word that SharePoint used |
| `AccessDenied` | 403 | the identity, the host, and the likely causes in section 6.4. A refusal in a site that answered has the same code and fewer causes |
| `ListViewThreshold` | `-2147024860` | to filter on an indexed column or on ID. `item list` with a filter does not stop there: it reads in windows of ID (section 4.8). If those are refused too, it reads the columns of the list: a range on one indexed column of dates or numbers is read in windows of that column, and otherwise the error says which columns of the filter have an index, and advises one only for a column that is not known to have one |
| `FileLocked` / `CheckedOut` | 423, told apart by `-2130575306` (Community: never seen live) | that it is locked or checked out; no bypass. It does not say by whom (section 14) |
| `SiteLocked` | 423 with Graph's code `notAllowed`, to a question about a site, or `-2130575247` from SharePoint | the site itself is locked, and may be archived; not a file in it. Derived from two archived sites |
| `Changed` | 412 | the item changed since the plan; run it again |
| `TokenRefused` | 401, and again after one new token | the host refused the token. There is no `UnsupportedAppOnlyToken`: `spo` has no way to sign in with a secret, so it cannot hold such a token (section 14) |
| `AlreadyExists` | 409 with Graph's `nameAlreadyExists` | something with that name is there |
| `RefusedByRule` | `-2130575162`, or Graph's innermost code `tP_E_VALIDATION_ITEM_FAILED` | the list or library has a rule of its own that refuses this |
| `ClaimsChallenge` | 401 or 403 with a claims challenge, or Graph's code `insufficient_claims` | Conditional Access wants a new sign-in |
| `ConsentRequired` | `AADSTS65001` | that nobody has agreed to the app's permissions on this resource, and that most tenants let only an administrator agree |

The HRESULTs come from the Python client's source (Community). Seen live since (Observed,
`docs/api-notes.md`): `-2147024860` (threshold), `-2147024891` (access denied), `-2147024894` (not found),
`-2147024809` (invalid argument), `-2130575276` (no such person), `-2130575247` (site closed),
`-2147024684` (site read-only) and `-2130575162` (the rule of a list). Not seen: `-2130575306` (checked
out) and `-2147024893` (path not found), which stay Community.

A refusal from Graph or SharePoint prints the correlation id that came with it, since support cannot
help without it, and so does a refused sharing link. A failed sign-in prints the trace id and correlation
id of the identity platform. The other errors have none to print: a page in place of JSON
(`UnexpectedBody`), an answer that is too large, and a host that could not be reached.

In JSON the id is in `message` too, and it is the field `correlationId` of the error: for a refusal from
Graph or SharePoint, a refused sharing link, and an answer that was no refusal but had a form that `spo`
does not know. The field is absent, like `retryAfterSeconds`, when no id came. It is taken from the first of
these that has one: the header `SPRequestGuid`, the header `request-id`, the header `client-request-id`,
then `innerError.request-id` and `innerError.client-request-id` of Graph's error body (Docs), and for a
refusal of the older client protocol `ErrorInfo.TraceCorrelationId` (Observed, in the recordings). The
field holds it only if it is letters, digits and hyphens, 64 at most; other text stays in the message,
which `--wrap-untrusted` marks. A failed sign-in has the two ids of the identity platform in its message
and no `correlationId`: they are not SharePoint's.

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
  ceiling, and then report exit 4 and `complete: false`. The ceiling is 500 pages (`MAX_PAGES`), and
  5,000 for the lists of the `-admin` host. For the rows of a list it is 30,000,000 divided by the size
  of a page, and 500 more: enough for the largest list that SharePoint allows (Docs).
- A full page with no next link is not proof of the end on every endpoint (py#915). A total is compared
  in these places, and a shortfall exits 4:
  - any list whose answer carries `@odata.count` or `odata.count` (`http.rs`). No request asks for
    one, so this works only where the service sends it unasked. When pages give different counts, the highest counts.
    A count shows that a list is whole only if no entry came twice (the same `id`, or without one the same entry) and the first page brought it: otherwise
    `complete` is `null`, as without a count, and `--verbose` says how many entries came twice. They stay in the output;
  - a collection that came expanded inside an entry, such as the roles of an assignment, what was given on a row, or
    the members of a group: a link to more of it, or a count above what arrived, under the name of the collection
    (`http::cut_inside`). The link is not followed. The list is then incomplete, and a write that needs all of it
    sends nothing. That SharePoint marks a cut collection so is Docs (OData), not Observed;
  - `file list` and `file download --recursive`: each folder's `childCount` from Graph against the
    distinct items listed;
  - `item list` without `--filter`: the list's `ItemCount`, read again if rows are short;
  - `search`: Graph's highest total against the results kept. If Graph says that there is no more and never gave a
    total, `complete` is `null`;
  - the lists of sites of the `-admin` host: a word of more, which only `null` ends, and a count if SharePoint sends one;
  - `admin storage`: a count or a word of more, if SharePoint sends one. Without a count `complete` is `null`: that a
    tenant with several regions has an entry for each is an Assumption.
- **Sent at once, with no link to more** (Observed, `docs/api-notes.md`): `group list` (`/sitegroups`, far past the usual
  page of 100), `list list` and the libraries of `admin version-limit show` (`/lists`), and `recycle-bin list`
  (thousands of entries at once, on one site, and whole to an administrator of the site and to an app with full
  control). No total is compared there, and they report `complete: true`. `recycle-bin list` exits 4 when SharePoint does
  not treat the sign-in as an administrator of the site, because it may then send a part without saying so, and so does
  `site admins`. `access broken` reads the lists so, and compares the rows of each with its `ItemCount`.
- **Nothing tells** whether these are whole: `group members`, `site admins`, the role assignments behind `access show`
  and `access outside`, `list fields`, an `item list` with `--filter` (nothing counts the rows that match a filter),
  `admin site admins` (one answer, with no count and no word of more), and from Graph `site list`, `link list`,
  `file versions`, `admin app-grant list`, `link made` and a `file list` of a folder that Graph does not count. The page without a
  next link shows that the service stopped sending, not that nothing is missing. So `complete` is `null`, and the note
  says that the list was sent to its end and that no total is there to compare (`Listing::no_total`, and `NO_TOTAL` in
  `commands/mod.rs`). `--json` always has that note in `outcome.note`. Beside a table it is printed on stderr only with
  `--verbose` (`Completeness::lines`): it holds for nearly every answer of these commands, and read like a warning.
  Bare results of `--json --results-only` have no `outcome`, so there it is printed always. No other note, no reason
  and nothing about a list that is known to be short is left out. They are read by the same function as every list, so a count in the answer itself is compared,
  and `complete` is then `true` or `false`; `spo` asks for none, and none was seen there. That each of them comes whole
  is an Assumption.
- `complete: null` with nothing else wrong is exit code 0. It is not a failure, and not a claim: exit 4 is for what is
  known to be short or could not be checked (`outcome.reasons`). The same holds where `null` has another cause:
  `admin site list` through Graph, `admin settings get --all`, the what-if of a version trim, an `item list` that was
  read in windows of ID, and one whose rows did not come in the order of their ids. A note of the command's own and the
  reason for `null` are both in `outcome.note`, one sentence after the other.
- `access outside` reads many such lists: who was given what on the site, on each list and on each row, the people of
  the site, and who is in each group. One of them without a total is enough for `null`. What was given on a row, and the
  members of groups that are read together, come inside another answer, whose count is not theirs: they never have a total.
- A write that reads such a list first treats it as what SharePoint listed, never as a count. The plans of
  `group member add` and `remove`, `admin site admin add` and `remove` and `admin app-grant add` and `remove` say "listed N".
  `access restore-inheritance` takes away every permission of the target's own, listed or not, and its plan is the only
  record of them. Without a total the plan says "nobody who was listed" where it would say "nobody", and warns that a
  permission that was not listed is lost as well. Whether a total stood behind the list is a part of what an approval
  is for: a plan made from a counted list is not good when the list that is read again has none.
- A removal is never `verified` because what was removed is not in such a list (rule 8). `group member remove`,
  `access revoke`, `admin site admin remove` and `admin app-grant remove` ask for the one member, principal, person or
  permission, and only a 404 there with the code that was seen for that question, or an answer that has it without what was taken
  away, says that it is gone. One refusal says it too: whoever takes themselves away from the administrators of a site,
  which called them an administrator just before the request, and is refused by it afterwards with the code for want of access. A list with a total that is the number of different entries in it says it too. Otherwise
  the result is `unverified`, exit 4, with `removal` in the JSON (`docs/safety.md`). The codes are Observed for an app, and for a person except for `access revoke` and
`admin site admin remove --gone`, where they are an Assumption (`docs/api-notes.md`), so the status and code that came are shown. After a request
  without a clear answer the question is asked as well, and the result is `unverified` whatever it shows.
- `admin app-grant add` cannot ask Graph for the roles of one app (Docs: no filter is documented). With a list without a
  total its plan warns that a role may have been left out, and that the app would then have two.
- `--limit N` is the only way to ask for fewer, and the output says that it was limited.
- `spo` searches through Graph alone, so the `IndexDocId` paging of REST search (m365#5710) does not
  apply to it. Graph search has only a position (Docs), and loses
  rows when it sorts by best match (Observed). `search` asks for the first page by best match, and
  starts again by date when there is more. It keeps what both gave, drops what comes twice and compares the number with
  Graph's highest total.
- `item list` reads rows in pages of 500 and follows SharePoint's link to the next page; a page that is
  too large is read again in pages of 100, then 10. With `--jsonl` each page is printed as it arrives, and
  a page that is too large after rows were printed ends the read with exit 4. Without a filter the links
  are followed to the end. That such a read is not refused past 5,000 rows is Community, and Observed
  through `item list` on one list. If it is refused, that is an error, and the request is not sent again.
- A `--filter` that SharePoint refuses with the threshold error (Observed) is sent once and not again
  (R-15). `spo` then asks for the newest row and reads the list in windows of 4,000 IDs, the range of IDs
  first and the filter after it. A window that is refused is halved, down to 500 IDs. If that is refused too, the rows
  are read in windows of an indexed column where the next points allow it; otherwise the read ends, with what
  to do about the filter and, if rows were given out before, the IDs that were not read. Such a read is never called
  complete: `complete` is `null` when every window answered, and a window that fails gives exit 4.
  SharePoint answers such a window for a filter on a column without an index (Observed, one list);
  `docs/api-notes.md` ("Long lists, and a filter past the threshold") has what is still assumed.
- A filter on a column **with** an index that matches more rows than the threshold is refused whole and within
  every window of IDs (Observed, one list, one sign-in). When the smallest window of IDs is refused, `spo` reads
  the columns of the list once, with the request of `list fields`. The message then goes by them: it advises an
  index only for a column that is not known to have one, and for one that has an index it says that SharePoint
  refused all the same, that the filter most likely matches too many rows, and to narrow it. A column that the answer does not show, or a read of the columns
  that failed, is "not known" (rule 8), and the advice then says "if it has none".
- If no row was given out, and the filter is one comparison with `ge`, `gt`, `lt` or `le`, or two of them joined
  by `and`, on one indexed column of dates or numbers, the rows are read **in windows of that column**. The
  range is cut at a whole second or whole number, `lt` below the cut and `ge` above it; the outermost windows
  keep the borders of the filter, or stay open. A window that the threshold refuses is cut in two again, each
  half another request, down to one second or one whole number, and at most 20,000 windows are asked for. At the
  floor or the ceiling the read ends with exit 4 and what was read, or with the error if nothing was. A row that
  comes in two windows is given out once and is a reason; a row without an id that a row can have ends the
  read with a reason. A number of more than 15 digits, and a range that is empty or has no cut in it, are
  declined. Such a read is never called complete. Every other
  filter is declined and not rewritten. SharePoint answers such windows of a column of
  dates, and together they gave the rows of a read without a filter, none of them in two windows (Observed, one list); a column of numbers has not been tried. `outcome.read` (`whole`, `windows of ID`, `windows of the column <name>`) and `--verbose` show which
  way a read went. `docs/api-notes.md` ("A filter on a column with an index") has the reasoning for the borders
  and the commands to see it.
- `list fields` shows `always` under INDEXED for `ID`, for which SharePoint says `Indexed: false` although a
  filter on it can always use an index. `--json` keeps `indexed` as it was sent and adds `key`.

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
`Sites.Read.All` and `Sites.ReadWrite.All` (Docs). So `docs/admin-request.md` is a one-page request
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
    async fn token(&self, resource: Resource, min_validity: Duration) -> Result<HostToken>;
    /// Whether a new token can be had.
    async fn invalidate(&self, resource: Resource) -> bool;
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
  no such check (section 14): the check is compiled for Unix alone.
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
- A line "look inside directory groups" says whether the token for Graph holds a permission to read who
  is in a group of the directory. It is read from the token and asks nothing. The permission is optional:
  no access level asks for it, and a command that would use it says "not known" without it.

### 6.4 Explaining a refusal

An access level that is too low is refused before any request, with `AccessLevelTooLow`, and never
reaches a 403. A 403 then lists causes in this order (`capability::explain`). Each but the last is
listed only when what is known of the token and the command fits it:

1. the site or the organisation does not allow this (only when Graph's code is `notAllowed`);
2. the token for that host lacks a permission that the command needs, so an administrator has to consent;
3. the same for a permission that only some targets need;
4. the account does not have the role that the command needs (a person, on an `admin` command);
5. an app for `Sites.Selected`, where the command needs every site or full control of this one;
6. for a command that manages a site as a person: no full control of the site, and that being an
   administrator of the tenant does not open one;
7. for a command on one site: no permission on the site or file; for an administrator of the tenant, how
   to become one of the site (section 6.5); an app for `Sites.Selected` without this site; a locked or
   archived site; Restricted Access Control;
8. Conditional Access, for the device or location of a person, or for the app. **This one is always
   listed** but in the case below, because nothing in a plain 403 rules it out.

One case ends after step 6. When Graph refused an address and SharePoint then read the site for the
same account (section 3.5), nothing that closes a whole site fits. The causes are then two: the account
can read the site and may not open this file or folder; or it is in a list or library that Graph does not
show. A lock, Restricted Access Control, Conditional Access and `admin site admin add --me` are not named.

The causes are offered as possibilities: the message says "Likely causes". Two that this section once
named are not among them: an unmanaged device as a cause of its own (Q12 is open), and custom scripts
being disabled, which no command of `spo` depends on (section 14).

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
have none either, so there it is a hash of who was given what, for a grant of the role, and for each SharePoint
group that gains or loses a role of the claims for everybody among its members, or of the fact that they are not known. A plan that affects everyone
(section 9) hashes that fact and the word to type into its digest, so it never shares a digest with a plan that `--yes` alone approves. `--dry-run`,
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
| Affects everyone on a site or tenant, or many things at once | site delete; site sharing, lock and storage; tenant settings; `link revoke-listed`; `admin site set-listed`; a role given to or taken from a login that stands for everybody, or a SharePoint group that holds such a login or whose members could not be read (`access grant`, `access revoke`, `access restore-inheritance`), and such a login put into or taken out of a SharePoint group (`group member add`, `remove`) | type the site URL or setting name, for `link revoke-listed` the phrase `revoke N`, with the number of links, for `admin site set-listed` `disable N` or `enable N`, with the number of sites, and for a login that stands for everybody the address of the target, or of the site for a group; `--yes` works only with `--expect-digest` |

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
URLs. It knows no CSOM digest, because none is asked for or sent (section 4.4). Addresses in a command's results are printed whole, sharing links included:
the caller asked for them and may open them. In errors, `--verbose` and `--trace` an address loses
the values in its query, because those get pasted into tickets. `redact.rs` lists the few it keeps, such
as `$filter`. Two are kept only in a form that holds nobody's text: `$count` as `true` or `false`, and
`$orderby` as columns that every list has (`ID`, `Modified`, `Created`, `Title`, `FileLeafRef`) with `asc` or `desc` or neither.

---

## 8. Data model

- `wire.rs` types tolerate unknown and missing fields and keep the raw JSON. A null site property
  must not fail a list.
- **Permission masks are one `u64`**, built from the `High` and `Low` values SharePoint sends. The
  Python client once swapped the halves, so a copied permission level granted different rights
  (py#959). Both clients also compare "full control" against `0xFFFF`-sized values, which looks
  wrong. The value seen for full control on a site is `High` 2147483647 and `Low` 4294705151 (Observed,
  Q6, for a person and for an app): `Low` lacks `AddAndCustomizePages`, which a site that does not allow
  custom scripts takes from everybody (Docs; Derived for these sites, whose `DenyAddAndCustomizePages` was
  on). On a folder and a row of the same site an app got `Low` 4294967295 (Observed). So `spo` compares no
  number. The summary of a mask goes by `ManagePermissions` and `ManageWeb`. `everyKnownPermission` is
  `false` for the first mask, and rightly; beside it `missing` names the permissions that `spo` knows and
  the mask lacks, and `unnamed` has the numbers of the kinds that the mask holds and `spo` has no name
  for. Both full masks hold 28 of those, and smaller masks held the kinds 16, 42 and 49 (Observed): what
  they allow is not known. `access mine` prints a line "Not held" for somebody who lacks five
  permissions or fewer.
- Principals keep SharePoint's login name (`i:0#.f|membership|…`, `c:0t.c|tenant|…`) beside a
  friendly form. Some kinds are told by the login name, because they matter most in an access
  report: a Microsoft 365 group, the owners of one (Community), and the claims that stand for everybody.
- **The claims for everybody have a type of their own**, `EveryoneClaim` in `src/model/access.rs`:
  `c:0(.s|true` is "Everyone", `c:0!.s|windows` and `c:0!.s|forms:membership` are the older "All Users
  (windows)" and "All Users (membership)", and a login with `spo-grid-all-users` is "Everyone except
  external users". Whether a guest is given the first is the tenant's setting `ShowEveryoneClaim`, and the
  two older ones `ShowAllUsersClaim` (Docs). Both are fields of `_api/SPO.Tenant`, which only an
  administrator can read, so no `access` command asks for them. `access show` and `access outside`
  therefore say "everyone in the organisation; whether guests are included depends on a tenant setting
  that was not read (ShowEveryoneClaim)", and in `--json` each principal or entry has an object `everyone`
  with `guestsIncluded: null`. The plans of `access grant`, `access revoke`, `access restore-inheritance`,
  `group member add` and `group member remove` say the same sentence as a warning, and have no such
  object. Those writes call `WritePlan::affects_everyone` for such a login (section 7.3). Of the two older
  claims the sentence says "probably stands for everyone in the organisation (not confirmed)": that the
  organisation's people hold them was never seen. A SharePoint group is never a claim, whatever its title or
  login name says. The type also knows the
  setting as read, on and off, and as read without an answer; no command gives it one yet. Nothing ever
  says "guests included" without the setting. `access outside` counts such a role as open to the outside,
  because not known is not "no". The labels of each claim are in `docs/api-notes.md`, "Site users and
  SharePoint groups".
- `access show` gives, per principal: the rights, **each way by which they arrive** and where the
  assignment is defined. The ways are `direct`, `group` (a SharePoint group, whose members are read),
  `link` and `site admin`. A security group or a Microsoft 365 group of the directory is one entry with
  the way `direct`; `access show` does not read the people in it, and a note says so, which points to
  `spo access people <site>` when such a group is among what is shown. Graph does
  not return `inheritedFrom` for SharePoint (Docs), so this uses REST. It has sent an empty one, which
  names no folder (Observed).
- `access outside --include-organization` cannot tell from the name of a link's group whether a link of the kind `Flexible` is
  for the whole organisation (Observed). It asks Graph for the permissions of each file or folder that has one, by its
  row in the library: one request for an item, and none for an item whose links are all known from another one. It shows every
  link for the organisation or anyone that Graph names there, because the main link of an item has no group. What Graph does not tell about is
  in `linksNotChecked` and is a reason for exit 4. Without the option nothing is asked, `linksNotChecked` is `null`, and
  Graph stays optional for the command.
- `site admins` shows the owners of a connected Microsoft 365 group as one entry, and does not list
  the people in it; its note points to `spo access people <site>` for a group of the directory.
- **Who is in a group of the directory** is read through Graph by `access people`, by `access outside` (for
  the guests) and for the lines about who keeps access in a plan of `link revoke` and `access revoke`. It
  takes `GroupMember.ReadBasic.All` in the token for Graph, and `User.Read.All` to say who is a guest and
  whose account is enabled. No access level asks for either, because somebody without a role cannot consent
  to them: a sign-in that lacks them works as before, and each of these commands then says "not known",
  names the permission and fails nothing. The id of the group comes from SharePoint's login name and must
  be a GUID. Groups inside a group are followed five levels down, and the owners are read where the login
  ends in `_o`. A group inside two others is asked about once. Never shown as a smaller whole: a group
  that hides its members and one with more than 5000 (`incomplete`, exit code 4); one that does not say
  whether it hides anybody, one that Graph answers for without its name (below), one whose people came as
  ids without a name, and one whose list of members
  came without a count or with somebody in it twice (`maybe incomplete`: not
  called complete, exit code 0); and one that Graph answers 404 for (`not found or hidden`: rule 7 of
  `AGENTS.md`, so it is not called deleted; a role of the directory gets that too). A number of people
  is `null`, never 0, where nobody was named and somebody may be hidden. An enabled account is called
  `enabled`, never active.
  In a plan, "no other way in" is said about a group only of somebody whose id in the directory is known,
  which a link gives and SharePoint's list of permissions does not; without it, a group with people in it
  that does not show their name leaves the line "not known".
  A `visibility` of `null` says "hides nobody" only in an answer that carries the group's name, as a
  security group's does. Graph answers 200 with the name and `visibility` both `null` to a sign-in that
  may list the members and not read the group (Observed, one tenant, one sign-in): that group is `maybe
  incomplete`, `directoryName` is `null` with `directoryNameSent` `false`, and the reason names
  `GroupMember.Read.All` and `Group.Read.All`, which Microsoft documents for reading a group (Docs).
  One rule for owners: where the members of a group are asked for, the owners of one are asked for too,
  each group for itself, and a refusal of owners stops nothing. Microsoft documents `GroupMember.Read.All` for them
  (Docs), and they were read without it (Observed, one tenant, one sign-in): so neither `doctor` nor
  `directoryLookup.ownerPermission` calls a token without it lacking, and only a refusal names it.
  What a group answered for itself, its name and what it said of hiding, stays when the list of its
  people is then refused. A group read whole with nobody in it is `read` with 0 people, and a table says
  "read, nobody in it"; with only members that are not people it says "read, no people in it" and how
  many others there are.
  It has worked as an app on the test tenant for a security group with one inside, and as a person on one
  tenant for a Microsoft 365 group and its owners; for a hidden and a deleted group it is Docs or
  Assumption ([api-notes](api-notes.md#who-is-in-a-group-of-the-directory)).
- There are no typed readers for CSOM (section 14). Answers are read as JSON, field by field. One
  function reads the dates of the `-admin` host, whose months count from zero (m365#7674).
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

Each rule has at least one test named after it, `r05_token_audience_is_the_host` and so on. Most are in
`tests/regressions.rs`; the others are beside the commands that they are about. A rule may not be dropped
without editing this table. "Test" names the file and the tests; `…` stands for the rest of a name, and a
number for how many tests begin so.

| Rule | Requirement | From | PR | Test |
|---|---|---|---|---|
| R-01 | A failed sign-in never looks like success; it carries the `AADSTS` code | py#120, #118 | 1.1 | `regressions.rs`: `r01_…` |
| R-02 | ACS credentials get an explanation, not a 401 | py#902, #1012 | 1.1 | `regressions.rs`: `r02_…` |
| R-03 | `authorization_pending` and `slow_down` are states, not errors | m365#6692 | 1.1 | `regressions.rs`: `r03_…` |
| R-04 | Damaged saved state gives a clear error and can be logged out | m365#7589 | 1.1 | `regressions.rs`: `r04_…` (3) |
| R-05 | Token audience is the host; a token never reaches another host | py#541; m365#113, #1180 | 1.2 | `regressions.rs`: `r05_…` (3) |
| R-06 | Expiry is handled during paging, upload and waits (fake clock) | py#947, #974 | 1.2 | `regressions.rs`: `r06_…` (3), for paging, a refused token and two refreshes at once; `uploads.rs`: `r06_…` (2), between two parts and before the read back; `relocations.rs`: `r06_…`, while a copy is waited for |
| R-07 | Encoding round trip for `' # % + & ? * ~`, space, literal `%20`, Hebrew and emoji, on every endpoint | m365#7552; py#918, #978, #1052 | 1.4 | `regressions.rs`: `r07_…`, for `file get` by address and by path, `access mine` and a search; `encodings.rs`: `r07_…` (2), where each address is written out by hand, for the reads, `folder create`, `file rename` and a login name in a filter. Not every write is tried |
| R-08 | URL table: root, `/sites/`, `/teams/`, `/personal/`, subsite, trailing slash, case, `/sites/a` against `/sites/archive` | m365#3823, #6618, #7610; py#722 | 1.4 | `regressions.rs`: `r08_…` |
| R-09 | A subsite path reaches the subsite, and the output names it | py#115, #515 | 1.4 | `regressions.rs`: `r09_…` |
| R-10 | Empty identifiers are refused before sign-in | m365#6055 | 1.4 | `regressions.rs`: `r10_…` |
| R-11 | 404 is worded "missing or hidden". A file can be read without reading its web | py#824, #897 | 1.5 | `regressions.rs`: `r11_…` (2) |
| R-12 | Errors are classified by code; tests use a German error body | m365#2861, #5889 | 1.3 | `regressions.rs`: `r12_…` |
| R-13 | HTML or text with status 200 is an error | py#425, #466 | 1.3 | `regressions.rs`: `r13_…` (3) |
| R-14 | Every list reaches the end or exits 4 | m365#2692; py#187, #599, #915 | 1.3 | `regressions.rs`: `r14_…` (7). `recordings.rs`: `r14_…` cuts each list that a command got and then succeeded, one at a time, and no command may take it for whole. `access people` is in no recording, so `directory.rs` does the same for it. Section 4.8 says which lists have no total to compare, and that they are not called complete |
| R-15 | The threshold error is recognised and not retried | py#636, #726, #949 | 1.3 | `regressions.rs`: `r15_…` (2) |
| R-16 | Permission masks match server samples | py#959 | 1.6 | `regressions.rs`: `r16_…` (2). Full control is the mask that SharePoint sent (Observed, Q6), with what `access mine` says of it: the summary, `everyKnownPermission` false, `missing` with the one permission, `unnamed`, and the line "Not held". The mask with every bit, the editor and the reader are the clients' (Community); the first has been seen too, on a folder and a row |
| R-17 | Transfers at 0, 1, chunk−1, chunk, chunk+1, 2×chunk+1 bytes keep size and hash. An upload starts at 1 byte: an empty one is refused by design (section 4.9) | m365#2199; py#265, #206 | 1.7, 5.2 | `regressions.rs`: `r17_…` (2), downloads from 0 bytes; `uploads.rs`: `r17_…` (2), uploads from 1 byte, and an empty file that is refused before anything is asked |
| R-18 | Downloaded JSON is bytes, byte for byte | m365#7591; py#598 | 1.7 | `regressions.rs`: `r18_…` |
| R-19 | More than 1 MB of JSON survives a slow pipe | m365#1266 | 1.3 | `regressions.rs`: `r19_…`. The command runs in the test's own process and writes into a pipe of the operating system that is read slowly. The built program's own stdout is not tried |
| R-20 | Every write is read back; a silent no-op exits 4 | py#183, #868; m365#4055 | 5.1 | `regressions.rs`: `r20_…`, for `folder create`. Each write has tests of its read-back in its own file |
| R-21 | A write is sent once, whatever the answer | m365 `request.ts:202` | 5.1 | `regressions.rs`: `r21_…`, for `folder create`, with the waits; `write_answers.rs`: `every_write_is_sent_once_and_says_what_its_answer_was`, for 34 other commands that write. `file upload` has `uploads.rs` |
| R-22 | A failed upload leaves the original intact (fault at every step) | py `collection.py:199`; m365#6011 | 5.2 | `uploads.rs`: `r22_…` (3): a failure of each fragment of an upload to a free name; a fault at each step of a replacement; a local file that changes while it is sent. The mock cannot show the file, so "intact" is read from which requests were sent |
| R-23 | Copy leaves the source in place. Its status is polled with reads and a deadline | py#162; m365#5504 | 5.3 | `relocations.rs`: `r23_…` (4) |
| R-24 | `007`, `1.0`, `1e5`, `true`, `null` and `""` are stored as typed | m365#702, #1297, #5789, #7693 | 6.1 | `regressions.rs`: `r24_…` |
| R-25 | CSOM XML keeps `& < > " '` in their place. A control character, a newline included, is refused before anything is sent | m365#6430, #4167 | 3.1 | `encodings.rs`: `r25_…` (2); property tests in `src/routes.rs` and `src/commands/admin_write.rs` |
| R-26 | Errors inside HTTP 200 are found: CSOM `ErrorInfo`. No request of 6.1 answers that way. A column that is called `error` is not taken for one | m365#511, #5685 | 3.1 | `encodings.rs`: `r26_…` (2), for every read and both writes of the older protocol |
| R-27 | A CAML or filter mistake cannot widen a result | py#290, #608, #706 | 2.2 | `regressions.rs`: `r27_…` (2). `spo` sends no CAML that a person wrote |
| R-28 | Granting access never breaks inheritance as a side effect | m365#6555 | 6.3 | `access.rs`: `r28_…` |
| R-29 | No match means empty, never "everything" | m365#7126 | 3.2 | `regressions.rs`: `r29_…` |
| R-30 | Group and site state are both reported after delete or restore | m365#3186, #6021 | 7.4 | `tenant_writes.rs`: `r30_…` |
| R-31 | `--verbose` and `--trace` contain no token, pre-authenticated URL or key | m365 `Auth.ts:208` | 1.3 | `regressions.rs`: `r31_…` (2) |
| R-32 | Query options are asserted as exact strings | py#1063 | 1.3 | `regressions.rs`: `r32_…` |

Two parts of earlier wordings were dropped because the code has nothing that they could be about. R-25
said "one `Method` per field": no request of `spo` writes fields over CSOM (section 11, 6.1). R-26 named
the field `HasException` of `ValidateUpdateListItem`: `spo` does not send that request.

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
- There are no persona suites (section 14). A test signs in as one person at an access level, or as
  an app, and mounts the answers it expects. What differs between kinds of account comes from the
  recordings: `tests/recordings.rs` plays back what a tenant made for tests answered to people with and
  without roles, a guest and apps.
- Property tests cover paths (`src/path.rs`), OData literals (`src/odata.rs`), the XML of CSOM
  (`src/routes.rs`, `src/commands/admin_write.rs`) and `sanitize` (`src/output.rs`).
- The harness fails a run for any request that nothing was mounted for, and for a write that the test
  did not allow or that is sent once more than allowed, whatever the command printed.
- Only synthetic data: `contoso.example` people, `contoso.sharepoint.com` hosts and
  `00000000-0000-4000-8000-…` ids. The public-data lint is copied from `purview` and extended to
  refuse any other `*.sharepoint.com` host.

**Documentation:** `man/spo.1`, `README.md`, `AGENTS.md`, `SKILL.md`, `docs/auth.md`, `docs/safety.md`,
`docs/command-reference.md`, `docs/troubleshooting.md`, `docs/api-notes.md`, `docs/admin-request.md`,
`docs/administrator-guide.md`, `docs/macos-signing.md`, `docs/test-tenant.md`. `tests/documents.rs` writes
the command reference and the table of `docs/auth.md` from the commands, and checks the manual page
against them.

**CI and release** are copied from `purview`: Linux, macOS and Windows; `clippy -D warnings`;
`cargo deny`; the lint workflow; signed and notarised macOS builds; the Homebrew tap. Signing
identifier: `com.aberoham.spo`. Toolchain pinned to the siblings' 1.100.0.

**New dependencies** beyond `purview`'s: `proptest` (dev), and for the assertion of an app `ring`,
which the TLS library brings already. `quick-xml` was planned for CSOM and is not used (section 14).
quickXorHash is small enough to write ourselves.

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

**Release v0.1.0** (read-only, apart from the writes of phases 5 and 6 that are built). It came out only as release
candidates, up to `0.1.0-rc.24`, which in the end had phase 7 as well; 0.2.0 followed them.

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
- **3.1** `csom.rs`, only if 3.0 needs it (R-25, R-26). Not built as a file: three reads and two writes
  need CSOM, and their XML is in `routes.rs` and `commands/admin_write.rs` (sections 4.4 and 14). **3.2** `admin site list` and `get` (R-29).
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

`docs/api-notes.md` has the details, and Q20 to Q28, which are all answered there. "Answered" here means
seen, as often and as widely as the answer says, and no more.

| | Question | PR |
|---|---|---|
| Q1 | Does Global Reader work on the `-admin` host? Microsoft's role page suggests yes; cli-microsoft365's docs say no. Answered: yes, for reading sites, storage and settings, and not for version limits and version trimming. Graph refuses it app grants too (Observed; `docs/api-notes.md`) | 1.9 |
| Q2 | Which status does each surface give for: no access, missing, locked, archived, Restricted Access Control, Conditional Access? Answered in part: no access 403 and missing 404 from both; archived or locked 423 from Graph and 403 without a body from SharePoint, so those two look alike; a read-only site refuses only changes (Observed). Open: Restricted Access Control and Conditional Access | 1.9 |
| Q3 | Does one refresh token silently give an `-admin` token under this tenant's Conditional Access? Answered: yes, with one device code sign-in (Observed) | 1.9 |
| Q4 | What is the least SharePoint permission for site permissions and for `-admin` reads? Microsoft names `AllSites.FullControl` (Docs). Answered in part: `AllSites.Read` got 403 for site permissions (Observed). Less was not tried on the `-admin` host | 1.9, 3.0 |
| Q5 | Is `Files.ReadWrite` alone open to user consent? It is not on the blocked list, so an "own files only" mode might need no administrator. Answered in part: the policy of a new tenant does not exclude it (Observed), so it should be (Derived). Nobody without a role was seen to agree | 1.9 |
| Q6 | What are the exact `High` and `Low` values of full control? Answered: 2147483647 and 4294705151 for the administrator of a OneDrive, in a browser, and for a person and an app on a site of the test tenant (Observed). `Low` lacks `AddAndCustomizePages`, so this is not every bit; `access mine` says so in `missing`. On a folder and a row of that site an app got every bit of `Low` (Observed) | 1.6 |
| Q7 | Can `-admin` REST replace CSOM for site listing, properties and deleted sites? The service describes all of them for REST (Community); how a list goes on after its first page is not known. Answered: REST cannot for the two lists, because it does not name the next page, and CSOM needs no digest (Observed) | 3.0 |
| Q8 | What does search return for a `Sites.Selected` app? Answered: 403, also with a grant on a site (Observed). `search` refuses to run for an app | 4.4 |
| Q9 | Does a Graph upload avoid the 5,000-item threshold that REST uploads can hit? Answered in part: in one library of 5,150 files neither was refused (Observed) | 5.5 |
| Q10 | Which permission does granting an app access to a *list* need? Two Microsoft pages disagree. Answered in part: `Sites.FullControl.All` is enough (Observed). So is `Sites.Selected` with full control or ownership of the site (Docs) | 7.3 |
| Q11 | Which hosts serve pre-authenticated download and upload URLs? Answered: for a download, the host that the file is on, the tenant's or `-my`; for an upload, one of the tenant's hosts (Observed, in one tenant) | 1.7, 1.9 |
| Q12 | Does an unmanaged-device policy block API downloads? **Open in part.** The setting of a site alone did not stop reads and a download, not after 24 hours either, for a person who was signed in already, in a tenant without a Conditional Access policy (Observed). It relies on such a policy (Docs). Not tried: a tenant that has one, with a new sign-in | 1.9 |
| Q13 | Does Graph's `/shares/{id}/driveItem` answer a sign-in that holds only `Files.Read.All` and `Sites.Read.All`? Answered: yes for a file and a library. The address of a site gets 400 (Observed) | 1.9 |
| Q14 | Do the size and quickXorHash that Graph gives match the bytes it serves, for Office files too? Answered for one file of each of three kinds: yes, for a `.docx`, an `.xlsx` and a `.pdf` (Observed) | 1.9 |
| Q15 | What does the recycle bin show to someone who is not a site administrator, and is a long one sent whole? Answered in part: 403 for the whole bin, and the first stage of the web's own. An administrator in a browser got thousands of entries at once and no link to more, on one site (Observed). Whether the others are shown all of theirs is not known | 2.7 |
| Q16 | What does Graph answer to `conflictBehavior: fail` when a folder's name is taken, and does a new folder show in the next read? Answered: 409 `nameAlreadyExists`, three times out of three, and the next read shows a new folder (Observed) | 5.5 |
| Q17 | Does SharePoint check `If-Match` again when an upload session ends, and does opening one change the file's ETag? Answered in part: opening one leaves the ETag alone (Observed). Whether SharePoint checks again is not known, because `spo` looks itself before the end and cancels | 5.5 |
| Q18 | Does the REST restore work as clients send it, for a member who is not an administrator too? Does adding a file to a folder change the folder's ETag? Answered: it works, also for a member. The folder's ETag stays (Observed) | 5.5 |
| Q19 | Do rename, move and copy work as documented? Which host has the status address of a copy, and are Office files rewritten? Answered: yes. The status address was on the site's own host, and copied Office files kept size and hash (Observed). A copy that fails was seen too: the status `failed` with a code, for a library with a rule of its own (Observed). Not seen: a copy that is still in progress when its status is asked | 5.5 |

### 12.3 Risks

| Risk | Response |
|---|---|
| The `-admin` API changes without notice (18 cli-microsoft365 issues are service changes or undocumented APIs) | One module, tolerant models, Graph as soon as it offers the same |
| No administrator will consent | The request document, `docs/admin-request.md`. The "own files" mode that Q5 asked about is not built (section 14) |
| An access report is trusted but incomplete | Exit 4, and list what could not be read. Never a bare "no one else has access" |
| An agent is misled by text in a file or list | `--wrap-untrusted`; writes need approval |
| Retention, labels and policies interfere with writes | Read back; never claim success from a 200 |
| Large tenants are throttled | Reads are sequential, and no option changes that. Permission calls cost 5 units against 1 or 2 for others (Docs) |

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
| 12.2 | 12 questions | 19 here, and Q20 to Q28 in `docs/api-notes.md` |
| 4.9 | Empty files are uploaded without a session | Refused: that request documents no protection against replacing a file |
| 3.5 | A mismatch of an Office file after an upload | A success with the check `rewritten-by-service` and a note |
| 7.5 | Query values removed from every address printed | Removed from errors, `--verbose` and `--trace`; results show addresses whole |
| 3.5 | `list` and `item` use Graph and REST | REST alone, which has every column type and counts hidden rows |
| 4.5 | One `Accept` header for both APIs | One for each: Graph refuses SharePoint's |
| 4.8 | A short list is found by the server's count of the answer | Rows are also compared with the list's own `ItemCount` |
| 4.8 | A list that ended on a page without a next link is `complete: true` | Only where a total was compared, or SharePoint was seen to send the list at once. Elsewhere `complete: null` with a note, exit 0 |
| 3.3, 4.1 | Exit code 5 and `resume`, as in `purview` | Neither. A copy that is not seen to finish is `unverified`, exit 4 |
| 4.2, 4.4, 10 | `surface/csom.rs` with typed requests and readers, `quick-xml` | XML as text in two files, escaped by one function, and a test that lists every read that is a `POST` |
| 4.2 | `poll.rs`, `model/valid.rs`, `model/requests.rs`, `tests/flows/` | None of them. `tests/flows.rs` is one file |
| 4.6 | `UnsupportedAppOnlyToken` | No way to sign in with a secret, so no such token and no such error |
| 4.8 | REST search paged by `IndexDocId` | Graph search alone |
| 6.4 | Eight causes, the access level first | The access level is refused before any request. Conditional Access is always listed last |
| 8 | "Microsoft 365 group" as a way in | A group of the directory is one entry; `spo` cannot read who is in it |
| 9.2 | Every rule's test in `tests/regressions.rs` | Some are beside their commands. The table says where |
| 10 | Persona suites: six identities against one site | One sign-in a test, and recordings of several kinds of account |
| 4.8 | A list stops after 500 pages | The rows of a list are read up to the largest list that SharePoint allows |
| 4.8 | Items are read by indexed column or ID above the threshold | A filter that the threshold refuses is read in windows of ID, and one range on an indexed column of dates or numbers in windows of that column when those are refused. Neither is called complete. Windows of ID were answered on one list; windows of a column of dates on one list too; a column of numbers has not been tried |
| 3.5 | A refused address is reported with its first refusal | Three 404s from SharePoint for the path make it "missing or hidden" |
| 3.5 | One file a download | `file download --recursive` |

---

## 14. Promised and not built

Earlier versions of this document stated each of these as fact. None is built on `main` after pull
request 92. "Instead" names what the code does, with the file and line that was read.
A row marked ⚙ is being built on the branch it names: when that branch is merged, the row goes, and the
sentence that points here is put right.

Built since this section was first written, and so no longer here: `item list --jsonl`; a filter past
the list-view threshold, read in windows of ID, with the columns to index named when that fails too (Observed
on one list, section 4.8); named tests for R-23, R-25 and R-26, and wider ones for
R-06, R-07, R-21 and R-22; property tests for OData literals, XML and `sanitize`; the refusal of control
characters in every CSOM request; `file download --recursive`, which was never promised; the field
`correlationId` of an error in JSON (section 4.6); a type for the claims that stand for everybody, which
no longer says "guests included" of a tenant whose setting it has not read (section 8); R-16 with the
mask that was seen for full control (section 9.2); and a removal that is verified by asking for the one thing that was
removed, and not by its absence from a list without a total (section 4.8). Ten recorded steps have that question, asked as
an app, and five asked as a person. `AWAITED` in `tests/recordings.rs` is for a step that asks a question which no
recording has yet; it has one, whether the site calls an account an administrator just before it takes itself away. Built as well, and never promised here: `link made`, a report of when the sharing links
of a site were made and by whom, read from what the site's list of users and groups records for the group of each link.
That this is the date and the maker of the link is Derived. The route and its fields are Observed for an app with full
control. An administrator and, on one site, a member were answered too; whether all the fields came for them was not
noted, and whether a visitor may read the list is not known (`docs/api-notes.md`, "When a sharing link was made, and by whom").
Also built, and never promised: `admin site set` sets four of a site's settings for sharing links, with
`--default-link-type`, `--default-link-permission`, `--default-link-existing-access` and `--company-wide-links`
(Observed for an app, Q30 in `docs/api-notes.md`). `admin site set-listed` sets the last of them for a list of sites, asked
for by the maintainer (`src/commands/site_set_listed.rs`).

| Promised | Where | Instead | Recommendation |
|---|---|---|---|
| Exit code 5 when a wait reaches its deadline, and `resume` to continue | 3.3, 4.1 | No code 5: the help of `spo` lists 0, 1, 3, 4 and 130 (`src/cli.rs:48`). The one deadline is the five minutes for a copy (`src/commands/relocate.rs:29`); after it the copy is `unverified`, exit 4, and a look at the new place with `file get` is what continues | Drop. Exit 4 with a reason says the same, and nothing else waits |
| `surface/csom.rs` with separate read and write request types; the read type cannot express a method outside its allow-list | 4.2, 4.4 | No such file or types. XML is built with `format!` in `src/routes.rs:770` (`tenant_method`) and `:798` (`pages_of`), and in `src/commands/admin_write.rs:586`. The guard is a test that lists every `ReadPost` with its body (`tests/routes.rs:352`) | Build later, if a fourth CSOM read or a third CSOM write arrives. Five fixed bodies do not pay for a type system |
| CSOM enums and dates have typed readers | 8 | JSON read field by field. One function reads the dates (`src/surface/admin.rs:779`) | Drop |
| `quick-xml` for CSOM | 10 | Not a dependency (`Cargo.toml`). One function escapes `& < > "` and refuses control characters, for every CSOM request (`src/routes.rs:753`) | Drop |
| `poll.rs`, `model/valid.rs`, `model/requests.rs`, `tests/flows/` | 4.2 | None exists. The wait for a copy is in `src/commands/relocate.rs:703`; `tests/flows.rs` is one file | Drop |
| `UnsupportedAppOnlyToken`: a 401 on REST with a token from a secret says "use a certificate" | 4.6 | No such kind in `ErrorKind` (`src/error.rs:276`). `auth login` has no secret to sign in with and explains ACS instead (R-02), so `spo` cannot hold such a token. Any 401 that a new token does not cure is `TokenRefused` | Drop |
| `FileLocked` and `CheckedOut` say who holds the file, if known | 4.6 | "it is locked: someone may have the file open, or its whole site may be locked" and "the file is checked out" (`src/error.rs:380`). Nobody is named, and no request asks who | Build later. It needs one more read (`CheckedOutByUser`), and the code for "checked out" has never been seen live |
| The HRESULTs are confirmed in PR 1.6 | 4.6 | Eight are Observed in `docs/api-notes.md`. `-2130575306` (checked out) and `-2147024893` (path not found) are Community still (`src/error.rs:245`, `:251`) | Build later: check out a made-up file in the test tenant and record the answer |
| REST search paged by `IndexDocId` | 4.8 | `spo` searches through Graph alone (`src/surface/graph.rs:279`) | Drop |
| The final summary reports time spent waiting | 4.5 | A note on stderr for commands that open a session, from one second on, and not when a `--json` run failed (`src/cli.rs:999`). Not in the JSON, not for `doctor` | Build later: a `waitedSeconds` in `outcome` |
| A 403 names "an unmanaged device" and "custom scripts disabled" among its causes | 6.4 | Neither is in `capability::explain` (`src/capability.rs:443`). Conditional Access is listed for every 403 but one in a site that answered: "refuses this device or location" for a person, and "for workload identities refuses the app here" for an app (`:574`) | Unmanaged device: build later, once somebody has seen the refusal where a Conditional Access policy enforces it (Q12). Custom scripts: drop |
| `access show` names "Microsoft 365 group" as a way in, and `site admins` expands the owners of the Microsoft 365 group | 8, research, platform report | `Via` is direct, group, link or site admin (`src/model/access.rs`). In `access show` a group of the directory is one entry, way `direct`; in `site admins` the owners' claim is one entry. Neither command reads the people. `access people <site>` does, for the groups with a role on the site, in a SharePoint group there, or among its administrators (`src/commands/people.rs`), when the token for Graph holds `GroupMember.ReadBasic.All` | Build later, once `access people` has been tried on a tenant: the same lookup in `access show` for any target, and in `site admins`. Drop the way: the group is how they come in, and `access people` names it |
| R-19 through a real pipe | 9.2 | A pipe of the operating system, read slowly, but written by the test's own process (`tests/regressions.rs:1448`) | Build later: one test in `tests/cli.rs` that pipes the built program |
| Persona suites: each read command as six identities against one fixture site | 10 | None. `Harness::signed_in(access)` signs in one person (`tests/support/mod.rs:265`); recordings cover kinds of account | Drop. The recordings are the better evidence, because Microsoft wrote the answers |
| The certificate file of an app is refused if others can read it, on every system | 5.3 | The check is under `#[cfg(unix)]` (`src/certificate.rs:51`). On Windows any file is taken | Build later, and say so in `docs/auth.md` until then |
| The newer settings of a site for sharing links are set too. Never promised: asked for together with the four that are built | the table of writes in 7 | `admin site set` sets `DefaultSharingLinkType`, `DefaultLinkPermission`, `DefaultLinkToExistingAccess` and `DisableCompanyWideSharingLinks` (`src/commands/admin_write.rs`, `site_set`). It does not set `DefaultShareLinkScope` and `DefaultShareLinkRole`, which Microsoft says replace the first two, nor `DefaultMainLinkScope`: Microsoft's `Set-SPOSite` names their values, and no source gives the numbers that the administration has for them. The plan shows what the site has for the first two, and `sharingDefaults` in `--json` has all three | Build later, once the numbers have been seen on a tenant whose settings are known, or SharePoint has been seen to take the names (Q30) |
| An "own files only" mode that needs no administrator (`Files.ReadWrite` alone) | 12.3, Q5 | The four access levels all ask for `Sites.*.All` and `Files.*.All` (`src/auth.rs:48`) | Build later, once somebody without a role has been seen to consent (Q5) |
| `access outside` says when each link ends, and which have ended | Asked for at work; never promised | It says only that "a link may have expired". What it reads is SharePoint's list of who was given what and the groups of the site, and neither carries a date. The date is `expirationDateTime` of Graph's `GET /drives/{id}/items/{id}/permissions`, which `link list` reads: one more request for every item with a link, after one that finds the item's drive and id | Later: ask the maintainer |

Recorded evidence: `app.json`, `limited.json` and `access.json` were recorded again as an app on 29 December
2026, and `groups.json` and `guest.json` as a person on 30 December 2026 with 0.1.0-rc.20, so all five hold
the lookup of an address.

### 14.1 What the research did not look at, and the code does not handle

The three reports of `docs/research/` did not cover these, and `spo` has no code for them. Each was
checked by a search of `src/`. They are not promises; they are where a person can be surprised.

| Area | What happens today |
|---|---|
| Libraries that require check-out | `file upload` does not check out or in. Whether the new file is then left checked out to the uploader, unseen by others, was never tried. `CheckedOut` exists only as a word for a refusal |
| Content approval and minor versions | Not read and not shown. An upload that makes a draft is reported like any other. Two commands know of drafts: `admin version-limit`, as a number to keep, and `admin version-report show`, which counts them in a report (`src/commands/version_what_if.rs`) |
| Required columns on upload | Not looked at. SharePoint stored a row without its required columns (Observed, Q21), so a file probably arrives too, with the columns empty (Assumption) |
| Managed metadata | `item create` and `item set` refuse such a column (`src/commands/row_write.rs`, where `TaxonomyFieldType` is among the kinds not written). It is read as SharePoint sends it |
| Regional settings, time zones and date-only columns | A date is written only as a moment in UTC, `2026-01-31T09:00:00Z`; a plain date or another offset is refused. A date-only column therefore gets a moment, and which day it shows depends on the site's time zone, which `spo` does not read |
| Attachments of a row | Not listed, downloaded or added. `item delete` says that the row goes "with its attachments" |
| A renamed tenant | The old host is said to answer with a redirect; this was not looked up or tried for this section. `spo` follows no redirect: such a read fails with `UnexpectedBody`, "a redirect", and does not say that the tenant may have been renamed. The saved sign-in keeps the old host until a new `auth login --tenant-host` |
| A mail address that is not the sign-in name | `group member add` and `access grant` look up whose it is: among the people of the site by `Email`, and in SharePoint's search for people (`src/commands/group_write.rs`, `resolve`). An address that only the site's `Email` knows is taken only for a guest whose login name holds it; otherwise the person is named and nothing is sent. The site compares the letters of `Email` exactly (Observed), so it is asked as typed and in small letters; an email kept in other letters than those is not found. Somebody who has the address only as a second address (an alias) is named by the search and not taken (Assumption that the search answers so). `group member remove` and `access revoke` look only at what is there |
| `ensureUser`, and the forms of a guest's login | `spo` never calls `ensureUser`: `access grant` refuses somebody whom the site does not know and names the `group member add` to use, which makes them known (Observed, Q23). A guest is found by their own address if the site knows them, through `Email` and the form `{local part}_{domain}#ext#@…` of the login name (Observed for one guest); SharePoint's search did not find that guest by their address (Observed). `spo` still does not build a guest's login name: a guest whom the site does not know, and whom the search does not find, needs the login name typed. Other forms of a guest's login, such as one invited with a one-time passcode, were not tried |
