# Contributing

Bug reports are welcome, above all reports of how SharePoint behaves for an account unlike the
maintainer's: a site owner, a guest, a Global Reader, a tenant with strict Conditional Access.

- **Remove tenant data first.** No names, addresses, ids or traces. Replace them with
  `contoso.example`, `contoso.sharepoint.com` and `<tenant-id>`.
- For anything larger than a fix, open a change proposal before you write code.
- [AGENTS.md](AGENTS.md) holds the rules of the code and the checks to run, for people and agents
  alike.
- Keep a pull request to one change, with its tests, its documentation and a line in
  [CHANGELOG.md](CHANGELOG.md).

Contributions are made under the [MIT licence](LICENSE).
