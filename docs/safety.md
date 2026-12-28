# What `spo` can and cannot do

## It only reads

This version has no command that changes anything in a tenant.

- Every request it can send to Graph or SharePoint is listed in `src/routes.rs`, and all of them are
  `GET`. `tests/routes.rs` holds the same list and fails if they differ.
- The only `POST`s go to Microsoft's sign-in service.
- Only `src/http.rs` sends HTTP. A test searches the source for anything else that does.

Two reads have side effects that you may care about. **A download can appear in the audit log** and
in a file's activity, as it would from a browser. **Opening many files or sites counts towards
throttling limits** that your other tools share.

Writes are planned. Each will show its plan, need approval, be sent once and be read back
(`docs/SPEC.md` section 7).

## It never gives you access

- A sharing link that has to be accepted first is reported and left alone. Accepting one can grant
  lasting access, so `spo` never sends the header that does it.
- An administrator without access to a site is told so. `spo` never adds anyone to a site.

## Where secrets go

- Access and refresh tokens are kept in the system's credential store and nowhere else.
- A token goes only to the host it was issued for. Hosts come from your tenant's name, never from
  an answer. Redirects are not followed, except for a download, which must lead to one of the
  tenant's own hosts and is followed without a token.
- A download address works for anyone who has it for a short time, so it is treated as a secret.
- Everything printed or recorded passes through a filter that removes known secrets.
- Results show the addresses in your lists and files whole. **A sharing link among them can work for
  anyone who has it**, so take care where you save or send output.
- No option turns certificate checking off. `--ca-bundle` adds a certificate for a proxy that
  inspects traffic.

## `--trace` holds your data

`--trace DIR` records each request and answer, without tokens. **The files hold names, addresses,
people and file listings from your tenant.** Keep them out of version control, bug reports and
chat, and delete them when you are done.

## Text from the tenant is not to be trusted

Anyone who can name a file or a site can put words in `spo`'s output. Control characters and
invisible direction marks are removed for the terminal. For a program or an agent that reads the
JSON, `--wrap-untrusted` marks the names, paths, addresses and messages
that people in the tenant could have written. It does not cover the `auth` commands, which show your
own account.
