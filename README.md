# spo

**SharePoint Online and OneDrive from the terminal — for users, site owners, administrators, scripts and AI coding agents.**

[![Release](https://img.shields.io/github/v/release/aberoham/ms-spo-cli?label=release)](https://github.com/aberoham/ms-spo-cli/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/aberoham/ms-spo-cli/ci.yml?branch=main&label=CI)](https://github.com/aberoham/ms-spo-cli/actions/workflows/ci.yml)
[![Licence](https://img.shields.io/github/license/aberoham/ms-spo-cli)](LICENSE)

`spo` diagnoses what an account can really do, searches and reads sites, files, lists and permissions, and changes files, rows, sharing links, permissions and sites through planned, approved writes with read-back checks. It ships as one native Rust binary with no runtime dependencies and no telemetry.

> **Status: before 1.0.** All 76 commands of [the specification](docs/SPEC.md) are built and have worked on live tenants — Phase 7 administration commands and `admin version-report start` on a test tenant for an app, a SharePoint Administrator and a Global Administrator, and newer version-limit, version-trim and site sharing-default commands there for an app. Versions stay below 1.0, and a release can still change a command or its output, while [open questions](docs/SPEC.md#122-questions-only-a-live-tenant-can-answer) and [recording steps](docs/api-notes.md#recording-a-live-session) are checked across more accounts. Unconfirmed service behaviour is marked as an Assumption in [the specification](docs/SPEC.md) and [API notes](docs/api-notes.md), and [section 14](docs/SPEC.md#14-promised-and-not-built) lists what was promised and is not built.

## Why `spo`?

SharePoint Online layers Microsoft Graph, `_api` REST, CSOM (`client.svc/ProcessQuery`) and admin-centre endpoints over each other, each with its own tokens, paging rules and refusal formats. A `404` can mean "hidden from you". A SharePoint Administrator has no automatic access to site files. Graph search omits sites and never tells you it is not a tenant inventory.

Before writing `spo`, we reviewed 583 issues across `cli-microsoft365` and `office365-rest-python-client` and encoded what they had in common into [32 rules, each with a named test](docs/SPEC.md#92-rules-each-with-a-named-test). From that work, `spo` enforces:

- **Capability checks first (`doctor`):** separates `have`, `missing` and `unknown` across hosts, site access and per-command permissions without mutating anything.
- **No silent truncation:** partial or unverified results exit with code `4` and list `outcome.reasons`; lists without a server total report `complete: null` rather than claiming `true`. Filtered `item list` queries past the 5,000-row list-view threshold fall back to windowed reads where supported, exiting `4` if a window is still refused.
- **Evidence-based diagnostics:** errors are classified by code (HTTP status, Graph error code, SharePoint HRESULT and .NET type) rather than localised message text, and print matching causes, host and `correlationId`.
- **Checked file transfers:** downloads stream to a temporary file, verify size and `quickXorHash` when Graph provides them (or the server-announced length when absent), and skip unsafe paths on `--recursive` folder downloads with per-file reasons. Uploads use sequential chunked sessions without writing an empty placeholder first, and `--replace` pins the `ETag` observed before sending (with a brief window after the final pre-completion check).
- **Planned, approved writes with read-back checks:** every write builds a plan with effects, warnings and a SHA-256 digest, waits for confirmation (or stops at `--dry-run`), sends each mutation request once without automatic retries (`recycle-bin empty`, `link revoke-listed` and `admin site set-listed` issue multiple per-target requests under one plan and stop on the first unclear answer; upload fragments retry only within the same session), and reads back `verified`, `different` or `unverified` (verifying removals individually rather than assuming absence from an uncounted list). Normal deletes move to the recycle bin or deleted sites; permanent deletions (`recycle-bin empty`, `admin version-trim start`, `admin version-limit set`) as well as `admin site set`, `admin site delete`, `admin settings set`, `link revoke-listed`, and permission or group changes affecting "everyone" logins (or SharePoint groups that may hold them) require typed confirmation interactively or `--yes --expect-digest <digest>` in automation.
- **Host-isolated tokens & explicit endpoints:** SharePoint and Graph endpoints are declared as `ReadRoute`, `ReadPost`, or `WriteRoute` in `src/routes.rs` and checked by tests (with sign-in, upload/download session URLs, and copy-status URLs handled in dedicated modules); tokens stay in the OS credential store and are sent only to their own host (`graph.microsoft.com`, tenant, `-my`, `-admin`); `--verbose`, `--trace` and error output pass through a secret redactor.

```console
$ spo doctor --site /sites/finance
Identity:               alex@contoso.example, delegated, access level: read
Graph permissions:      Sites.Read.All Files.Read.All
SharePoint permissions: AllSites.Read

SECTION   CHECK                STATUS   EVIDENCE
Hosts     graph                have     token, 60 min
Hosts     tenant               have     token, 60 min
Hosts     admin                unknown  not tried: access level read does not use it; ...
Site      through SharePoint   have     https://contoso.sharepoint.com/sites/finance
Site      site admin           unknown  SharePoint says no to this sign-in, whose token does not hold ...
Site      your permissions     have     read
Site      write locked         have     no
Commands  file list            have     on this site
Commands  admin settings get   missing  needs access level admin-read: ...
```

## What it covers

All 76 commands are documented in [docs/command-reference.md](docs/command-reference.md) and `man/spo.1`.

| Area | Commands | Highlights |
|---|---|---|
| **Identity & diagnostics** | `auth` (`login`, `refresh`, `status`, `list`, `default`, `logout`), `doctor`, `version` | Delegated device-code or `--browser` sign-in, app-only PEM `--certificate` sign-in, multi-account switching, local `--access` safety catch |
| **Sites, files & folders** | `site` (`list`, `get`, `admins`), `file` (`list`, `get`, `versions`, `download`, `upload`, `rename`, `move`, `copy`, `delete`), `folder` (`create`, `delete`) | Path or browser-URL targets (without silently redeeming sharing links), `quickXorHash`-checked downloads, `--recursive` folder downloads, chunked `--replace` uploads, cross-site copy polling |
| **Lists, rows & search** | `list` (`list`, `get`, `fields`), `item` (`list`, `get`, `create`, `set`, `delete`), `search`, `recycle-bin` (`list`, `restore`, `empty`) | `--jsonl` streaming for large lists, `ID` / indexed-column windowed reads past the 5,000-row threshold, typed list writes, KQL search, stage 1 & 2 recycle-bin control |
| **Access, groups & links** | `access` (`show`, `mine`, `broken`, `outside`, `people`, `grant`, `revoke`, `break-inheritance`, `restore-inheritance`), `group` (`list`, `members`, `member add`, `member remove`), `link` (`list`, `made`, `create`, `revoke`, `revoke-listed`) | Directory group expansion up to 5 levels (when `GroupMember.ReadBasic.All` is held), external-exposure & guest auditing (`access outside`), site-recorded link-group timestamps/authors (`link made`; not an audit log), batch link revocation, pre-send re-checked role changes |
| **Tenant admin & versions** | `admin` (`storage`, `settings get/set`, `site list/get/admins/admin add/admin remove/set/create/delete`, `deleted-site list/restore`, `app-grant list/add/remove`, `version-report start/status/show`, `version-trim start/status/cancel`, `version-limit show/set`) | Version-storage breakdown, `--usage`/`--sort`/`--inactive-days` site inventory, site sharing defaults, `Sites.Selected` app grants, offline version-report what-if analysis |

**Out of scope by design:** SharePoint Server on-premises, password or retired Azure ACS sign-in, SharePoint Add-ins, SPFx tooling, page/canvas editing, file sync (use `rclone`), and telemetry.

## For AI coding agents

`spo` is designed to be used directly by coding agents (such as Claude Code, Codex and Antigravity) without loading large MCP tool schemas into context:

- **[SKILL.md](SKILL.md)** provides ready-to-use agent instructions covering safety rules, completeness semantics and approval workflow.
- **Structured output:** `--json` (`{"results": ..., "count": ...}`, with `outcome` and `untrustedNotice` when present), `--results-only`, `--plain` (TSV), `--select <cols>`, and `--jsonl` streaming for `file list`, `item list` and recursive `file download`.
- **Prompt-injection boundary (`--wrap-untrusted`):** wraps recognised tenant-authored JSON string fields (names, titles, descriptions, paths, URLs, field values, reasons and error messages; `auth` results excluded) in fresh per-run `[UNTRUSTED:<id>]...[/UNTRUSTED:<id>]` markers.
- **Human-in-the-loop write gate:** preview with `--dry-run --json`, show `results.plan` (`effects`, `warnings`, `account`) to the user, and execute only with `--yes --expect-digest <results.plan.digest>` — or enforce read-only runs with `--no-write` / `SPO_NO_WRITE=true` (which refuses all tenant-changing commands, including `--dry-run`, while permitting reads, downloads and `auth`).

## How it compares

| Tool | Model & runtime | Safety & verification | Best suited for |
|---|---|---|---|
| **`spo`** | Single Rust binary (`SKILL.md` for agents) | Plan, SHA-256 digest, single-send mutation, read-back check; host-isolated OS keyring tokens | Everyday file/list/permission work, access & version audits, and agent-assisted changes |
| **[CLI for Microsoft 365](https://github.com/pnp/cli-microsoft365)** | Node.js CLI (`m365`) + companion MCP server | Broad M365 surface; retries writes; `--debug` can log tokens | Broad M365 & SPFx scripting across Power Platform, Teams and SharePoint |
| **PnP PowerShell** | PowerShell module | Rich SharePoint cmdlets; imperative execution without a unified plan/digest gate | Deep SharePoint provisioning and PowerShell-native admin scripts |
| **[Office365-REST-Python-Client](https://github.com/vgrem/Office365-REST-Python-Client)** | Python library | Programmatic SDK; uses `If-Match: *` in helpers and placeholder large uploads | Python applications embedding SharePoint/OneDrive SDK calls |
| **[sharepoint-cli](https://github.com/rvben/sharepoint-cli)** | Rust CLI + TUI (`sharepoint`) | Sites, files, JSON output and terminal UI; no tenant administration | Interactive terminal browsing and file workflows |
| **`rclone`** | Single Go binary | Checksummed bulk transfer, mirror sync and OneDrive permission metadata; no site/list/tenant admin | High-volume library sync, backup and migration |
| **MCP SharePoint connectors** | Hosted or local MCP servers | Natural-language tool calls; varies widely in write guards, audit depth and schema size | Chat connectors where raw shell execution is unavailable |

## Install

With Homebrew (macOS or Linux):

```bash
brew install aberoham/tap/spo
```

Pre-built archives for macOS (signed and notarized), Linux and Windows — with `spo.1` on Unix, SHA-256 checksums and build provenance — are attached to [Releases](https://github.com/aberoham/ms-spo-cli/releases).

With Rust 1.100 or later:

```bash
cargo install --git https://github.com/aberoham/ms-spo-cli
```

Or from a source checkout (runs the test suite, records the commit in `spo version` and installs to `~/.local/bin`):

```bash
git clone https://github.com/aberoham/ms-spo-cli
cd ms-spo-cli
./contrib/install.sh
```

> On macOS, the keychain asks again after every rebuild of your own because each local build looks like a new program, and a self-signed certificate does not prevent that. `./contrib/install.sh` signs the binary with a certificate of your own and stops if you have none (see the top of `contrib/resign.sh` for how to make one). `cargo install` needs none, and Homebrew builds are signed and notarized so upgrades should not re-prompt ([why](docs/macos-signing.md)).

## Set up

`spo` ships no shared multi-tenant client ID. Register a public client in your organisation's Microsoft Entra ID (an administrator usually needs to grant consent):

- **Administrators:** run [`contrib/create-spo-app.sh`](contrib/create-spo-app.sh) from a checkout (requires `az`; prints its plan first and changes nothing until you add `--apply`), or follow the portal steps in [docs/auth.md](docs/auth.md).
- **Non-administrators:** send your administrator [docs/admin-request.md](docs/admin-request.md).

Then sign in and verify what your account can reach:

```bash
spo auth login --client-id <application-client-id> --tenant-id <tenant-id>
spo doctor
```

The default sign-in uses `--access read`. See [Access levels](docs/auth.md#access-levels) for `write`, `admin-read` and `admin`, and [As an app, with a certificate](docs/auth.md#as-an-app-with-a-certificate) for unattended automation.

## Use

### Read, search and download

```bash
spo site list finance                                   # search via Graph, not a full inventory
spo site get /sites/finance
spo file list '/sites/finance/Shared Documents' --recursive
spo file versions '/sites/finance/Shared Documents/Q1 report.xlsx'
spo file download '/sites/finance/Shared Documents/Q1 report.xlsx' --out .
spo file download '/sites/finance/Shared Documents/2026' --out ./2026 --recursive
spo list list /sites/finance
spo list fields /sites/finance Invoices                 # column names & index status for 'item list'
spo item list /sites/finance Invoices --field Title,Author/Title --filter "Status eq 'Open'"
spo search "path:https://contoso.sharepoint.com/sites/finance budget"
```

### Audit access, sharing and storage

```bash
spo access mine '/sites/finance/Shared Documents/Q1 report.xlsx'
spo access show /sites/finance
spo access people /sites/finance                          # expands Entra security & M365 groups when permitted
spo access outside /sites/finance --include-organization
spo access broken /sites/finance
spo link made /sites/finance --with-paths
spo admin settings get                                  # needs --access admin-read + role
spo admin storage
spo admin site list --sort versions --usage
spo admin version-report show ./versions.csv            # offline what-if analysis, sends nothing
```

### Plan, approve and read back writes

```bash
# Preview any write safely first
spo folder create '/sites/finance/Shared Documents/2027' --dry-run
spo item set /sites/finance Invoices 7 --field Status=Paid --dry-run

# Two-step digest-pinned execution (required non-interactively for stronger-approval writes)
spo folder create '/sites/finance/Shared Documents/2027' --dry-run --json
spo folder create '/sites/finance/Shared Documents/2027' --yes --expect-digest <digest>

# Other everyday writes (need --access write)
spo file upload report.pdf '/sites/finance/Shared Documents/2027/report.pdf'
spo file rename '/sites/finance/Shared Documents/2027/report.pdf' final.pdf
spo file copy '/sites/finance/Shared Documents/2027/final.pdf' '/sites/audit/Shared Documents/final.pdf'
spo link create '/sites/finance/Shared Documents/2027/final.pdf' --scope organization
spo file delete '/sites/finance/Shared Documents/2027/final.pdf'    # moves to recycle bin
```

Targets accept a server-relative path or almost any SharePoint/OneDrive URL copied from a browser.

## Output and exit codes

`--json` emits `{"results": ..., "count": ...}` (with `outcome` and `untrustedNotice` when present), `--plain` emits headerless TSV, and `--jsonl` streams lines for `file list`, `item list` and recursive `file download`.

| Exit code | Meaning |
|---|---|
| `0` | Success (or `--dry-run`). Includes `complete: null` when a list ends without a server total, and `rewritten-by-service` on Office uploads/copies (SharePoint often alters Office files on arrival, so content could not be verified) |
| `1` | Failure (argument error, refusal, or transport error) |
| `3` | Write not applied (declined, `--no-input` prompt, missing digest, or digest mismatch) |
| `4` | Finished, but incomplete or unverified (`outcome.reasons` explains why; inspect before retrying a write) |
| `130` | Interrupted (`Ctrl-C`) |

## Documentation

| Document | Contents |
|---|---|
| [docs/command-reference.md](docs/command-reference.md) | Generated reference for all 76 commands and global options |
| [docs/administrator-guide.md](docs/administrator-guide.md) | Task-by-task guide for site and tenant administrators |
| [docs/auth.md](docs/auth.md) | App registration, access levels, app-only certificates, per-command needs |
| [docs/admin-request.md](docs/admin-request.md) | Request template to send to your Entra ID administrator |
| [docs/troubleshooting.md](docs/troubleshooting.md) | Error codes, refusals and fixes |
| [docs/safety.md](docs/safety.md) | Write guarantees, permanent deletions, secret handling, `--wrap-untrusted` |
| [docs/api-notes.md](docs/api-notes.md) | Observed SharePoint/Graph behaviour and open live checks |
| [docs/test-tenant.md](docs/test-tenant.md) | Setting up a dedicated test tenant |
| [docs/macos-signing.md](docs/macos-signing.md) | Release builds, code signing and notarisation |
| [docs/SPEC.md](docs/SPEC.md) | Design, 32 bug-derived rules, architecture and status |
| [SKILL.md](SKILL.md), [AGENTS.md](AGENTS.md) | Using `spo` from AI agents, and working on this codebase |

Siblings: [ms-entra-cli](https://github.com/aberoham/ms-entra-cli) and [ms-purview-cli](https://github.com/aberoham/ms-purview-cli).

## Contributing and security

Contributions are welcome — especially bug reports from live tenants with roles or policies unlike the maintainer's (site owners, guests, Global Readers, strict Conditional Access), live observations for [docs/api-notes.md](docs/api-notes.md), and fixes or tests. Most of the test suite runs in-process against `wiremock` and an in-memory credential store with no SharePoint tenant required.

See [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request, and report security issues privately under [SECURITY.md](SECURITY.md).

`spo` is an independent project and is not made or endorsed by Microsoft.

## Licence

[MIT](LICENSE). [NOTICE](NOTICE) lists code adapted from sibling and upstream projects.
