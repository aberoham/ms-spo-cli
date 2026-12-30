# Security policy

Please do not report a vulnerability in a public issue. Use **Security > Report a vulnerability** on
this repository, or <https://github.com/aberoham/ms-spo-cli/security/advisories/new>. Say what is
affected, how to reproduce it and what it allows. Fixes go into the latest version only.

Never include tokens, device codes, tenant or client ids, real addresses, file names or trace files.
Use placeholders such as `<tenant-id>` and people at `contoso.example`.

[docs/safety.md](docs/safety.md) describes what the tool can do and how it protects secrets. These
would be vulnerabilities:

- a token sent to any host but its own, or a request to a host outside Microsoft Graph, the
  tenant's SharePoint hosts and Microsoft's sign-in service;
- a token, secret device code (`device_code`) or pre-authenticated download/upload address in output,
  a trace or a file;
- a request that changes something in a tenant without going through the plan-and-approval gate (or
  when `--no-write`, `--dry-run`, or a read-only access level is set), or that silently accepts a
  sharing link (`Prefer: redeemSharingLink`);
- text from a tenant that controls the terminal or escapes its `--wrap-untrusted` marks;
- a download written outside the place given with `--out`.
