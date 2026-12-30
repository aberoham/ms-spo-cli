# Troubleshooting

Start with `spo doctor`, or `spo doctor --site <site>` for trouble with one site. `--verbose` shows
each request without secrets. With `--json`, an error is
`{"error": {"code": …, "status": …, "message": …}}`. With `--wrap-untrusted` the message is marked, and
`untrustedNotice` says how.

`error.correlationId` is the id that Graph or SharePoint gave the answer which the error is about. It is the
one to give Microsoft support, and it is in the message too. The field is absent when the answer had no id, and
for an error that is not about an answer of theirs: a wrong argument, a host that was not reached, a page in
place of JSON, a failed sign-in.

## Signing in

The numbers are in the message. The JSON `code` is `ConsentRequired` for `AADSTS65001`, and otherwise
Microsoft's own word for the error, such as `invalid_grant`, or `CommandFailed` for any refusal that the browser brought back.
A failed sign-in has no `correlationId`: the trace id and the correlation id of the identity platform are in the message.

| In the message | Meaning | What to do |
|---|---|---|
| `AADSTS65001`, `AADSTS90094` | Nobody has agreed to the app's permissions | Send [the request](admin-request.md) |
| `AADSTS50105` | The app is limited to assigned people | Ask to be assigned to it |
| `AADSTS700016` | No such app in this tenant | Check `--client-id` and `--tenant-id` |
| `AADSTS7000218` | The app does not allow public client flows | Turn on *Allow public client flows* |
| `AADSTS50011` | The redirect is missing | Add `http://localhost/callback` under *Mobile and desktop applications* |
| `AADSTS500011` | No such SharePoint host | Check `--tenant-host` |
| `AADSTS53000` to `53004` | Conditional Access refused | Try `--browser` from a managed computer |
| `AcsNotSupported` | A client secret, or an id of the form `guid@guid` | These belong to Azure ACS, which stopped working for SharePoint on 2 April 2026. Register an app in Entra |

**A sign-in works but one host is missing.** Each host has its own consent and its own Conditional
Access. `spo doctor` gives the reason for each.

**macOS asks for the keychain password after every build of your own.** It takes each build for a new
program, and a self-signed certificate does not change that. The released programs, also from Homebrew,
are signed by one Apple team under one identifier, and the answer "Always Allow" lasts. The first lines of
`contrib/resign.sh` say more.

**On Linux the sign-in is gone after a restart.** The kernel keyring does not outlast one.

## Errors from commands

| `code` | Meaning | What to do |
|---|---|---|
| `NotFoundOrHidden` | It does not exist, or SharePoint hides it from you. The answer is the same | Check the path. Ask the owner whether you have access |
| `PersonNotFound` | Nobody has the sign-in address or login name that you gave, or more than one has it, or the account was deleted or disabled. With `status` 0 it is from `group member add` or `access grant --person`, before anything was sent: neither the site nor SharePoint's search for people knew anybody by the address | Check the address. An administrator of a site whose account is gone or disabled: `spo admin site admin remove --gone`. A guest has a login name of another form: `spo group members` shows it |
| `NotAPerson` | The address that you gave for a person stands for something else: a security group, a Microsoft 365 group, or a role. Nothing was sent | If you mean the group, give its login name, which the message shows. `--verbose` shows what SharePoint's search called it |
| `AccessDenied` | Refused. The message lists the causes that fit | `spo doctor --site <site>` |
| `Throttled` | HTTP 429: too many requests in a short time. `retryAfterSeconds` has the wait that the server asked for, if it named one. A read waits and tries again by itself, twice: up to 5 minutes each time, or 60 seconds once the command has waited 15 minutes in all, and for a download. A change is never sent again by itself | Wait that long. Run fewer commands at once: they do not know of each other's waits, and the administration allows few. `admin site list` gives in a few requests what `admin site get` for every site gives in thousands |
| `AccessLevelTooLow` | The sign-in is for a lower level. Nothing was sent | `spo auth login --access <level>` |
| `TenantHostUnknown` | Graph did not name the SharePoint host | Sign in again with `--tenant-host` |
| `LinkNeedsRedeeming` | The sharing link has to be accepted first, or it is gone | Use the file's own address. Opening the link in a browser accepts it, which can give you lasting access |
| `ListViewThreshold` | The list is over 5,000 items and the request cannot use an index | Not a passing fault, and `spo` does not send the same request again. `item list --filter` then reads the list in windows of ID by itself. If SharePoint refuses those too, `spo` reads the columns of the list and says which of those in the filter have an index. For one without: give it an index in the settings of the list, or filter on `ID`. For one that has an index, the filter matches more than 5,000 rows, and an index does not help: `spo` reads one range on a column of dates or numbers (`Modified ge datetime'2026-01-31T00:00:00Z'`) in windows of that column by itself; narrow any other filter to a range that matches fewer rows, or read the list without `--filter`. `outcome.read` and `--verbose` say which way a read went |
| `FileLocked`, `CheckedOut` | Someone has the file open or checked out; `spo` does not say who. `FileLocked` can also mean that the whole site is locked | Wait, or ask them. Look at the site with `spo doctor --site <site>` |
| `SiteLocked` | The site itself is locked, and may be archived | A SharePoint administrator can look with `spo admin site get <site>` |
| `ClaimsChallenge` | Conditional Access wants a new sign-in | `spo auth login` |
| `TokenRefused` | The token was refused, and so was a new one if `spo` could get one. A change is not tried again | `spo auth login`, then `spo doctor` |
| `ForeignOrigin` | An answer pointed to a host outside the tenant. It was not followed | Please report it, without the address |
| `UnexpectedBody` | A web page came back in place of data | Usually a proxy or sign-in page. See below |
| `DownloadMismatch` | The bytes do not match the size, hash or length that SharePoint gave, or it gave none of them. Nothing was kept | Try again. If the same file keeps failing, please report its type and size: it is one of [our open questions](SPEC.md#122-questions-only-a-live-tenant-can-answer) |
| `Ambiguous` | Several things have that name. The message lists them | Use the address instead |
| `TargetExists` | The local file exists | `--force` replaces it |
| `AlreadyExists` | Something in SharePoint has that name, or the person already has that membership or role. Nothing was changed | For a name, choose another. `file upload --replace` adds a version to a file |
| `RefusedByRule` | The list or library has a rule, a formula in its validation settings, that refuses the values or the file. A row is then not saved. A file can be there all the same: whole after a copy, and empty after an upload. The command then exits 4 | Look at the rule in the settings of the list or library. Look for the file before you try again |
| `ConfirmationRequired`, `Declined` | Nobody approved the change. Nothing was changed | Answer `y`, or add `--yes` |
| `DigestMismatch` | The plan is not the one that `--expect-digest` names. Nothing was changed | Compare it with the plan that was approved |
| `DigestRequired` | The change can affect everybody on a site or in the tenant, and `--yes` alone is not enough. Nothing was changed | Look at the plan with `--dry-run`, then repeat the command with `--yes --expect-digest <digest>`, or run it in a terminal and type what it asks for |
| `WriteRefused` | `--no-write` or `SPO_NO_WRITE` is set | Leave it out if you want the change |
| `InterruptedWrite` | Ctrl-C after a change was sent | Look whether it was made before you repeat it |

**Exit code 4** means the command finished but its answer is not whole. The output is still
printed, and `outcome.reasons` says what is missing. After a change it means that reading it back did
not show what was asked for, or could not be done. It also means that the change was sent and its
result could not be printed; then only a warning on stderr says so. Look before you repeat the command.

**`"complete": null` with exit code 0** is not an error. SharePoint sent the list to its end and gives no total to
compare, so `spo` does not call it whole: the members of a group, who was given what, links, versions and columns are
such lists. `outcome.note` says so in `--json`, always. Beside a table it is a line on stderr that begins `note:`,
and only with `--verbose`: it holds for nearly every answer of these commands and is no warning. Every other note,
and every line that begins `incomplete:`, is printed without `--verbose` as before. A script that needs proof of a
whole list should test for `true`, not for "not `false`".

**Exit code 3** means that a change was not approved, so nothing was changed.

**A site is missing from `spo site list`.** That is a search. Search leaves out new sites, hidden
sites and sites you cannot open. Try `spo site get` with the address.

**`spo item list` says the list holds more rows than it was sent.** SharePoint leaves out rows that
you may not see, and does not say so. Ask an owner of the list about its item permissions.

**I am an administrator and get "access denied".** An administration role does not give access to a
site's content (Docs). If you should be in the site and policy allows it, `spo admin site admin add
<site> --me` makes you its administrator, with a plan first. `spo` never does that on the way to
something else.

**Behind a proxy that inspects traffic.** `spo` uses the system's certificates. If the proxy's
certificate is not among them, give it with `--ca-bundle <file>` or `SPO_CA_BUNDLE`.

**App-only tools stop writing to the app catalog after 31 January 2027.** Microsoft will need another
permission for it (Docs). `spo` does not write there, but other tools you use might.

## Reporting a problem

Give the output of `spo version`, the command with names replaced, the error `code` and the HTTP
status. The correlation id helps Microsoft support: `error.correlationId` with `--json`. Do not attach a trace.
