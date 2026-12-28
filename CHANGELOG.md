# Changelog

## Unreleased

## v0.1.0-rc.2 - 2026-12-28

Replaces v0.1.0-rc.1, which cannot sign in.

- Fix HTTP 400 errors on Microsoft Graph requests, which stopped every sign-in: Graph refuses the
  `Accept` header that SharePoint takes.
- Build with dependency versions that are at least two weeks old, so that computers with a minimum
  package age can build the tool.

## v0.1.0-rc.1 - 2026-12-28

The first version, read-only. Not yet checked against a live tenant.

- `auth login` with a device code or a browser, `auth status`, `refresh`, `list` and `logout`; access
  levels `read`, `write`, `admin-read` and `admin`.
- `doctor`: which hosts answer, what the account can do, and what stops it, for the tenant, for one
  site (`--site`) or for one command (`--for`).
- `site list` (a search) and `site get`.
- `file list` (`--recursive`, `--jsonl`), `file get`, `file versions` and `file download`, which checks
  size and hash.
- `access mine`: the caller's own permissions on a site, library, folder, file or list.
- `admin settings get`: the tenant settings that Microsoft Graph offers.
- `contrib/create-spo-app.sh`, which registers the app, and a request to send to an administrator.
