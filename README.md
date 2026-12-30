# spo

**SharePoint Online from the terminal. Find out what an account can really do, then search, and change files, rows, sharing links, permissions and sites.**

[![CI](https://img.shields.io/github/actions/workflow/status/aberoham/ms-spo-cli/ci.yml?branch=main&label=CI)](https://github.com/aberoham/ms-spo-cli/actions/workflows/ci.yml)
[![Licence](https://img.shields.io/github/license/aberoham/ms-spo-cli)](LICENSE)

> **Early days.** The commands have worked on a live tenant, those for administrators on one made for tests, and
> [some questions are still open](docs/api-notes.md#recording-a-live-session). Releases are
> pre-releases. Where `spo` relies on something nobody has confirmed, [the specification](docs/SPEC.md)
> labels it an Assumption, and [its section 14](docs/SPEC.md#14-promised-and-not-built) lists what it
> once promised and does not do.

`spo` is one Rust binary for people who work with SharePoint and OneDrive through Microsoft 365,
and for the coding agents that work for them. It signs in as you, with your own organisation's app
registration, and can then do no more than you can. For scripts, it can also sign in
[as an app](docs/auth.md#as-an-app-with-a-certificate), which has permissions of its own.

## Why another SharePoint client?

SharePoint answers "no" in many ways and rarely says why. A 404 may mean "hidden from you". A
SharePoint administrator has no automatic access to a site's files. Graph cannot list every site, even for an
administrator. Before writing `spo` we read 583 bug reports against the two best-known open-source
clients, and turned what they had in common into [32 rules. All but three have a test named after
them](docs/SPEC.md#92-rules-each-with-a-named-test), and that table says which.

So `spo`:

- **starts with `doctor`**, which shows what your account can do and what stops it, and keeps
  "missing" apart from "could not tell";
- **never passes off part of a list as all of it.** A list that could not be read to its end says
  so and exits with code 4;
- **explains a refusal** with the causes that fit the evidence, the host and the correlation id;
- **checks what it downloads** against the size and hash that SharePoint gives;
- **changes nothing without your yes.** The commands that change anything show their plan and
  ask, unless you approve it with `--yes`. They make the change once and read the result back, or say that they could not. What
  they delete goes to the recycle bin, or to the deleted sites, except for two commands that delete for good and say so. What a whole site or the tenant can feel needs
  more than `--yes`. A test holds the full list of requests that `spo` can send.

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

(Shortened.)

## Install

With Homebrew, on macOS or Linux:

```bash
brew install aberoham/tap/spo
```

[Releases](https://github.com/aberoham/ms-spo-cli/releases) also hold archives for macOS, Linux and
Windows with the program and, except on Windows, its manual page, with checksums and build provenance. The macOS programs are signed and notarized. Until
the first live checks are done, releases are pre-releases.

With Rust 1.100 or later you can build it yourself:

```bash
cargo install --git https://github.com/aberoham/ms-spo-cli
```

or from a checkout, which also runs the tests and records the commit in `spo version`:

```bash
git clone https://github.com/aberoham/ms-spo-cli
cd ms-spo-cli
./contrib/install.sh        # installs to ~/.local/bin
```

On macOS the keychain asks again after every build of your own, because each build looks like a new program.
A self-signed certificate does not prevent that. `install.sh` still signs the program with a certificate
of your own, and stops if you have none; the first lines of `contrib/resign.sh` say how to make one.
`cargo install` needs none. The Homebrew program should not ask again after an upgrade
([why](docs/macos-signing.md)).

## Set up

Your organisation needs an app registration for `spo`, and in most tenants an administrator has to
agree to it. This is the slow part, so start here.

- **You are an administrator:** run [`contrib/create-spo-app.sh`](contrib/create-spo-app.sh) from a
  checkout of this repository. It needs the Azure CLI, shows its plan, and changes nothing until you
  add `--apply`. [docs/auth.md](docs/auth.md) has the same steps for the portal.
- **You are not:** send your administrator [this request](docs/admin-request.md).

Then:

```bash
spo auth login --client-id <application-client-id> --tenant-id <tenant-id>
spo doctor
```

This sign-in can only read. [Access levels](docs/auth.md#access-levels) says how to get one that can
change something, and what the app registration needs for it.

## Use

```bash
spo site list finance                                   # a search, not an inventory
spo site get /sites/finance
spo file list '/sites/finance/Shared Documents' --recursive
spo file versions '/sites/finance/Shared Documents/Q1 report.xlsx'
spo file download '/sites/finance/Shared Documents/Q1 report.xlsx' --out .
spo list list /sites/finance                            # lists and libraries
spo list fields /sites/finance Invoices                 # the column names 'item list' takes
spo item list /sites/finance Invoices --field Title,Author/Title --filter "Status eq 'Open'"
spo access mine '/sites/finance/Shared Documents/Q1 report.xlsx'
spo item set /sites/finance Invoices 7 --field Status=Paid   # needs --access write; asks first
spo link create '/sites/finance/Shared Documents/Q1 report.xlsx' --scope organization
spo admin settings get                                  # needs --access admin-read and a role
spo folder create '/sites/finance/Shared Documents/2027'   # needs --access write; asks first
spo file upload report.pdf '/sites/finance/Shared Documents/2027/report.pdf'
spo file rename '/sites/finance/Shared Documents/2027/report.pdf' final.pdf
spo file copy '/sites/finance/Shared Documents/2027/final.pdf' '/sites/audit/Shared Documents/final.pdf'
spo file delete '/sites/finance/Shared Documents/2027/final.pdf'    # to the recycle bin
```

A target can be a path or almost any address copied from a browser. `--json` gives
`{"results": …, "count": …}`, `--plain` gives tab-separated text, and `file list --jsonl` streams.

| Exit code | Meaning |
|---|---|
| 0 | Success. After uploading or copying an Office file, `rewritten-by-service` means that its content could not be verified |
| 1 | Failure |
| 3 | A change was not approved, so nothing was changed |
| 4 | Finished, but the answer is incomplete, or a change could not be verified; `outcome.reasons` says why, if the result could be printed |
| 130 | Interrupted |

## What is next

All commands of [the specification](docs/SPEC.md#11-implementation-plan) are built. Some of what it promised about
them is not: [its section 14](docs/SPEC.md#14-promised-and-not-built) has the list. What is left before 1.0 is to settle
that list and to see more of the commands work on real tenants. The `admin` commands that change something have been tried by a SharePoint Administrator, a Global Administrator and an app, on a tenant made for tests.

## Documentation

| | |
|---|---|
| [docs/command-reference.md](docs/command-reference.md) | Every command and option |
| [docs/administrator-guide.md](docs/administrator-guide.md) | Looking after sites and the tenant, task by task |
| [docs/auth.md](docs/auth.md) | App registration, access levels, tokens |
| [docs/admin-request.md](docs/admin-request.md) | A request to send to your administrator |
| [docs/troubleshooting.md](docs/troubleshooting.md) | Errors and what to do about them |
| [docs/safety.md](docs/safety.md) | What the tool can and cannot do, and where secrets go |
| [docs/api-notes.md](docs/api-notes.md) | How SharePoint behaves, and what is still to be observed |
| [docs/test-tenant.md](docs/test-tenant.md) | Setting up a tenant for tests |
| [docs/macos-signing.md](docs/macos-signing.md) | How releases are built and signed |
| [docs/SPEC.md](docs/SPEC.md) | Design, evidence and plan |
| [SKILL.md](SKILL.md), [AGENTS.md](AGENTS.md) | For coding agents: using `spo`, and working on it |

Siblings: [ms-entra-cli](https://github.com/aberoham/ms-entra-cli) and
[ms-purview-cli](https://github.com/aberoham/ms-purview-cli).

## Contributing and security

See [CONTRIBUTING.md](CONTRIBUTING.md). Report a vulnerability privately, as
[SECURITY.md](SECURITY.md) describes.

`spo` is an independent project. It is not made or endorsed by Microsoft.

## Licence

[MIT](LICENSE). [NOTICE](NOTICE) lists code taken from other projects.
