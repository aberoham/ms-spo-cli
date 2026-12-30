# AGENTS.md

`spo` is a Rust command-line client for SharePoint Online. `docs/SPEC.md` is the design, and its
section 14 lists what it promised and the code does not do. Phases 0
and 1 are built: sign-in, `doctor`, and reading sites, files, the caller's permissions and tenant
settings. So are phases 2, 3 and 4: reading lists, rows, groups, links and who has access; the `admin`
commands that read; and sign-in as an app with a certificate. So are the writes: `folder create`
(step 5.1), `file upload` (step 5.2), `file rename`, `file move` and `file copy` (step 5.3), `file delete`,
`folder delete` and `recycle-bin restore` (step 5.4), and `item create`, `item set` and `item delete`
(step 6.1), `link create` and `link revoke` (step 6.2), and `group member add` and `remove` and the `access`
commands that write (step 6.3). Phase 7 is built too: the `admin` commands that change sites, their administrators and apps, and
the tenant's settings. All of them have worked on a live tenant, those of phase 7 for an app, a SharePoint Administrator and a Global Administrator. Live checks have begun:
`docs/api-notes.md` says what has been seen and what has not.

## Rules that hold everywhere

1. **A write goes through `src/safety.rs`:** plan, approve, send once, read back. It is never sent
   twice. Only the parts of an upload are, to a session that can be completed once. Only a 404 means
   that something is absent (two exceptions: a recycle-bin entry, in `commands/restore.rs`, and a site in the administration, in `commands/admin_write.rs`). A change that everybody on a site or in the tenant can feel calls `WritePlan::affects_everyone`. **Never try a write on a live tenant** unless the maintainer has named the
   site for it.
2. **Every request is a `ReadRoute` or a `WriteRoute`** in `src/routes.rs`, and only `src/http.rs`
   sends. A new route also changes `tests/routes.rs` and `docs/api-notes.md`, and a new write
   `docs/safety.md` and `docs/SPEC.md` too.
3. **A route decides its host, and the host decides the token.** Never build an address from text in
   an answer. Four exceptions are checked in `http.rs`: a paging link must stay in the same
   collection, and a download address, an upload address or the status address of a copy must be on one of
   the tenant's hosts and gets no token.
4. **Paths:** `ServerRelativePath` holds decoded text. `path::encode` runs once, when a request is
   built. Nothing else escapes or decodes.
5. **Classify errors by code,** never by message text. Tenants answer in their own language.
6. **Never pass off part as whole.** Anything that stops early goes through `Completeness` and exits
   4.
7. **404 is "missing or hidden".** Do not probe the site before a file in it.
8. **`Unknown` is not `Missing`.** A check that could not run is `Unknown`.
9. **Never send `Prefer: redeemSharingLink`,** and never retry the list-view threshold error, which
   arrives as HTTP 500.
10. **Every command that reads the tenant declares a `Need`** beside its definition. `doctor`, `--help`, the causes in a
    403 and the table in `docs/auth.md` come from it.
11. **Secrets** are `SecretString` and are registered with the redactor when they arrive.

## Evidence

Before a live test, read: Microsoft's documentation, `docs/research/`, "Which permission is enough" in
`docs/api-notes.md`, and the clones in `research/`, which git ignores. If they are missing, clone cli-microsoft365
and office365-rest-python-client there. Test live what the sources leave open, contradict, or cannot prove.

Label each claim about the service Observed, Docs, Community, Derived or Assumption. New behaviour is
an Assumption until someone has seen it. When code depends on one, accept either answer and make
`--verbose`, `--json` or `doctor` show which it was. If building shows that the specification is
wrong, correct it in the same change.

## Public data

This repository is public. Use `contoso.example` people, `contoso.sharepoint.com` hosts and
`00000000-0000-4000-8000-…` ids. Never commit a real tenant name, id, address or count, a trace, or
a path from someone's computer. `tests/fixture_lint.rs` checks this. The one exception is what `tests/live/clean.py`
writes to `tests/recordings`, from a tenant made for tests and never from one that people work in. Scan the text of an issue or
pull request with `SPO_LINT_FILES=<file> cargo test --test fixture_lint -- --ignored`.

## Where things are

| | |
|---|---|
| `cli.rs` | parsing, global options, interrupt, exit codes |
| `commands/` | one file per noun; `doctor.rs` |
| `capability.rs` | `Need`, and the causes given for a refusal |
| `auth.rs`, `certificate.rs`, `token.rs`, `secrets.rs`, `config.rs` | sign-in, the certificate of an app, tokens per host, storage |
| `hosts.rs`, `path.rs`, `routes.rs`, `odata.rs` | where a request goes |
| `http.rs`, `error.rs`, `trace.rs`, `redact.rs` | sending it, and what came back |
| `quiet.rs` | the note that a slow command is still working |
| `safety.rs` | plans, approval, and the report on what a write did |
| `surface/`, `model/` | Graph and REST calls, and the shapes they return |
| `transfer/` | download, and Microsoft's quickXorHash |
| `man/spo.1` | the manual page, written by hand |

## Tests

- Each rule of `docs/SPEC.md` section 9.2 has a test named after it. Most are in `tests/regressions.rs`; that
  table says where each one is. Do not drop one without editing that table.
- `tests/encodings.rs` has R-07, R-25 and R-26: the addresses and XML for awkward text, written out by hand and
  never made with the encoder under test, and errors inside an HTTP 200.
- `tests/large_lists.rs` has `item list` on long lists, with `--jsonl`, and a filter past the list-view threshold.
  `tests/folder_downloads.rs` has `file download --recursive`. `tests/messages.rs` has what is said when
  something is not as the person thought.
- `tests/rows.rs` has the commands that write rows, `tests/links.rs` those that write links, and
  `tests/groups.rs` those that change groups, and `tests/tenant_writes.rs` the `admin` commands that write, with R-30; `tests/version_trims.rs` and
  `tests/version_limits.rs` have those for old versions. `tests/access.rs` has the `access` commands that write, with R-28.
- `tests/uploads.rs` has `file upload`, with R-22: a failure at every step.
- `tests/relocations.rs` has `file rename`, `file move` and `file copy`, with R-23.
- `tests/writes.rs` has the commands that change the tenant. `on_write` mounts the one `POST` a test
  expects, body included.
- `tests/write_answers.rs` has R-21 for every command that writes but `folder create`, which
  `tests/regressions.rs` has, and `file upload`: each answer of the table, sent once, and the read
  that follows comes after it. A new write gets a line in its table.
- `tests/support` runs whole commands against six separate mock hosts. A request that nothing is
  mounted for answers 418 and fails the run, whatever the command printed, and so does a write that
  the test did not allow (`on_write`, `writes_in_turn`, `expect_write`) or that is sent once more
  than allowed, also after the last run: the end of the harness looks again. A request to
  `ProcessQuery` is expected with its whole body. Every run is checked for tokens on the wrong host and secrets in the output.
  **Mount exact addresses, query included.**
- `tests/recordings.rs` plays back what SharePoint really answered. When a change alters what `spo` prints, run
  `SPO_UPDATE_RECORDINGS=output cargo test --test recordings` and read the difference. When `spo` asks for less than
  before, and should, use `=requests`: it also drops what is no longer asked for. When `spo` sends something else,
  record again: [tests/live/README.md](tests/live/README.md). `AWAITED` in `tests/recordings.rs` lists the steps that ask a
  question which was not recorded yet. Never write an answer for one by hand.
- `tests/recordings.rs` also cuts every recorded list short, one at a time (R-14). A command that then goes on has to give the
  reason and exit 4, send nothing, or say in the plan what it does not know. A command that reads a list and is in no recording
  needs a test of its own for that, as `access people` has in `tests/directory.rs`.
- `tests/broken_pipe.rs` holds one test, alone, because a process that another test starts can keep its pipe open.
- Tests never use the real credential store.
- `docs/command-reference.md` and the table in `docs/auth.md` are generated. After changing a command,
  run `SPO_UPDATE_DOCS=1 cargo test --test documents`.

## Before you finish

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
shellcheck contrib/*.sh tests/scripts/*.sh       # after changing a script
tests/scripts/create-spo-app-test.sh             # the same
actionlint && zizmor --offline .github/workflows # after changing a workflow
```

The toolchain is pinned in `rust-toolchain.toml`. Add user-visible changes to `CHANGELOG.md`.

## Releases

The maintainer decides when to release. Set the version in `Cargo.toml` and `CHANGELOG.md`, merge,
and push the tag `v<version>`. [docs/macos-signing.md](docs/macos-signing.md) has the rest. Versions
are plain numbers, `0.N.P`, since 0.2.0, without `-rc`: raise `N` for something new or changed, `P` for fixes alone.
1.0.0 waits for PR 1.9, the live checks, and for the maintainer's word.
