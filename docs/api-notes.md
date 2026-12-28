# How SharePoint behaves

What `spo` relies on, and what has been seen. **Only what is marked Observed has been
seen in a live tenant.** The labels are those of [the specification](SPEC.md).

## Requests

| Purpose | Request | Label |
|---|---|---|
| Find the SharePoint host | Graph `GET /sites/root` | Docs |
| Search sites | Graph `GET /sites?search=…` | Docs |
| One site | Graph `GET /sites/{host}:{path}` | Docs |
| Libraries | Graph `GET /sites/{id}/drives` | Docs |
| A file by its address | Graph `GET /shares/{id}/driveItem` | Docs |
| A file by its path | Graph `GET /drives/{id}/root:/{path}` | Docs |
| Children, versions, content | Graph `GET /drives/{id}/items/{id}/…` | Docs |
| Tenant settings | Graph `GET /admin/sharepoint/settings` | Docs |
| The web that holds an address | REST `GET /_api/SP.Web.GetWebUrlFromPageUrl` | Community |
| A web, its site collection, you | REST `GET {web}/_api/web`, `/_api/site`, `/_api/web/currentuser` | Docs |
| Your permissions | REST `GET …/EffectiveBasePermissions` | Community |

`tests/routes.rs` holds the exact addresses.

The two APIs want different `Accept` headers (Observed). Graph answers 400 `BadRequest` to
`application/json;odata=nometadata` and accepts `application/json`. SharePoint REST uses the first form
to leave out the metadata it otherwise adds to every object (Docs).

## Where the code accepts more than one answer

| Matter | What the code does | How to see which it was |
|---|---|---|
| `/shares` is documented to need `Files.ReadWrite` as its least permission, which a read-only sign-in lacks | Tries it. On 400, 403 or 404 it finds the site, then the library, then the path | `--verbose` shows the second route |
| "No access" may be 401, 403 or 404 | Classifies by code, and words 404 as "missing or hidden" | `status` in `--json` |
| A download may be served by any of the tenant's hosts | Accepts those and refuses others by name | `servedFrom`, or a `ForeignOrigin` error |
| Permission masks arrive as text or numbers | Reads both, and shows the raw halves | `high` and `low` in `spo access mine --json` |
| The `-admin` host may need more than `AllSites.FullControl`, or a role | Reports what it said | `spo doctor --json` |

## Recording a live session

Follow [section 11.1 of the specification](SPEC.md#111-first-session-on-the-live-machine), then fill
in this table, and change labels in the specification from Assumption to Observed.

**Record** status codes, error codes, field names and types, and which kind of account it was.
**Never record** names, addresses, ids, counts or anything else from the tenant. Never commit a
trace. `cargo test --test fixture_lint` catches many mistakes and not all.

| Question | How to find out | Answer |
|---|---|---|
| Q1 Global Reader on `-admin`? | `spo auth login --access admin-read`, then `spo doctor` | |
| Q2 Which status for no access, missing, locked, archived? | `spo doctor --site` on one of each, `--json` | |
| Q3 Is a token for `-admin` given silently? | The same sign-in: `Hosts admin` | |
| Q4 Least permission for `-admin`? | Needs a second registration with less; leave it if there is none | |
| Q5 Can a person agree to `Files.ReadWrite` alone? | Ask the administrator for the user consent setting | |
| Q6 Masks of full control? | `spo access mine <a site you own> --json`: `high`, `low` | |
| Q11 Which hosts serve downloads? | `spo file download … --json`: is `servedFrom` the tenant host, `-my`, or another? | |
| Q12 Does an unmanaged device block downloads? | Only if the computer is unmanaged | |
| Q13 Does `/shares` work read-only? | `spo file get <address> --verbose`: one request, or several? | |
| Q14 Do size and hash match for Office files? | Download a `.docx`, an `.xlsx` and a `.pdf` | |
