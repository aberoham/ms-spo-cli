# Contributing

Contributions are welcome — especially bug reports and observations of how SharePoint Online behaves for accounts unlike the maintainer's: a site owner, a member, a visitor, a guest, a Global Reader, or a tenant with strict Conditional Access.

## Ways to help

- **Live observations:** test read commands on non-production sites or test tenants and report discrepancies or answers to open questions in [docs/api-notes.md](docs/api-notes.md) and [docs/SPEC.md](docs/SPEC.md#14-promised-and-not-built). Never try a write on a live tenant unless the maintainer has named the site for it.
- **Bug fixes & tests:** add regression or recording tests alongside fixes.
- **Proposals:** for anything larger than a fix, open a change proposal issue before writing code.

## Developing locally

No live SharePoint tenant is required to build or test `spo`. Most of the integration suite runs in-process against six separate `wiremock` hosts and an in-memory credential store (with `tests/cli.rs` exercising the compiled binary), never touching your real OS keychain.

Run the full checks before opening a pull request:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

If you change commands, flags, or capability declarations, regenerate `docs/command-reference.md` and the table in `docs/auth.md` and verify `man/spo.1` (which is edited by hand):

```bash
SPO_UPDATE_DOCS=1 cargo test --test documents
```

[AGENTS.md](AGENTS.md) lists the architecture invariants (including `ReadRoute`/`ReadPost`/`WriteRoute`, `src/safety.rs`, path encoding, error classification, and script/workflow linters).

## Public data check

This repository is public and must hold only synthetic data (`contoso.example`, `contoso.sharepoint.com`, `00000000-0000-4000-8000-…`, `<tenant-id>`). Never commit real tenant names, IDs, email addresses, traces (`--trace`), or local home-directory paths (the only exception is sanitised recordings written to `tests/recordings` from a dedicated test tenant via `tests/live/clean.py`).

`tests/fixture_lint.rs` scans tracked docs and code on every pull request and push to `main` (it catches many mistakes, though not all). Before pasting output into a public issue or pull request, scan your draft file with:

```bash
SPO_LINT_FILES=<file> cargo test --test fixture_lint -- --ignored
```

## Pull requests

- Keep each pull request focused on one change, with its tests, updated documentation, and an entry in [CHANGELOG.md](CHANGELOG.md) for user-visible behaviour.
- Contributions are made under the [MIT licence](LICENSE).
