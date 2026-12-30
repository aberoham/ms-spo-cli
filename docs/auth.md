# Signing in

`spo` signs in as a person, through an app registration that belongs to your organisation. It ships
no client id. For work that runs without a person, it can also sign in
[as the app itself](#as-an-app-with-a-certificate).

## 1. Get an app registration

In most tenants only an administrator can do this. Microsoft's default consent policy for new
tenants does not let people agree to `Sites.Read.All` or `Files.Read.All` themselves (Docs). If you
are not an administrator, send [this request](admin-request.md).

Do not reuse the registration of another tool. It would work, and it would widen what that tool may
do.

### With the script

You need the Azure CLI, and Cloud Application Administrator, Application Administrator or a higher
role. The script is in the repository, not in the Homebrew package or the release archives.

```bash
git clone https://github.com/aberoham/ms-spo-cli
cd ms-spo-cli
az login --tenant <tenant-id>
export TENANT_ID=<tenant-id> ASSIGN_USERS="alex@contoso.example"
./contrib/create-spo-app.sh            # prints the plan, changes nothing
./contrib/create-spo-app.sh --apply
```

| Variable | Meaning |
|---|---|
| `ACCESS` | `read` (default), `write`, `admin-read` or `admin`: the highest level the app will be used with |
| `ASSIGN_USERS` | The people who may sign in, separated by spaces |
| `CLIENT_ID` | Update this registration instead of creating one |
| `CONSENT=tenant` | One consent for everyone, in place of one for each assigned person. Assignment still decides who may sign in |

The comments at the top of the script describe the rest. The script has made a
registration for `read`, and extended it for `admin-read`, in one real tenant (Observed).
`write`, `admin` and `CONSENT=tenant` are tested only against a stand-in for `az`. Read the plan
before you add `--apply`.

### In the Entra admin center

1. **App registrations > New registration.** Choose a name and *this organizational directory only*.
2. **Authentication > Add a platform > Mobile and desktop applications.** Add the custom redirect
   `http://localhost/callback`. Under *Advanced settings*, set **Allow public client flows** to
   **Yes**. Without it the device code sign-in fails.
3. **API permissions > Add a permission > Microsoft Graph > Delegated:** `Sites.Read.All`,
   `Files.Read.All`, `offline_access`, `openid`, `profile`.
4. **Add a permission > SharePoint > Delegated:** `AllSites.Read`. This is a separate API from
   Graph, and both are needed.
5. **Enterprise applications >** the app **> Properties:** set *Assignment required* to **Yes**,
   and add the people under *Users and groups*. Do this before the next step.
6. Back under **API permissions: Grant admin consent.**
7. Note the application (client) id and the directory (tenant) id.

## 2. Sign in

```bash
spo auth login --client-id <application-client-id> --tenant-id <tenant-id>
```

This prints a code to enter in any browser. With `--browser` it opens the browser on this computer
instead. Use that where Conditional Access refuses device codes. Both ids are saved with the
account, so later sign-ins do not need them.

Give `--tenant-host contoso.sharepoint.com` if `spo` cannot find your SharePoint host through
Graph. It will say so.

## 3. Check

```bash
spo doctor
spo doctor --site /sites/finance
spo doctor --for "file download"
```

`auth status` checks one token. `doctor` tries each host that the sign-in uses, and says what it could not check.

## As an app, with a certificate

This is for scripts and servers. Nobody signs in, and what `spo` may do depends only on the permissions
of the app: a mistake can reach every site it was given. It has been tried on a tenant
made for tests, with an app that may do everything (`Sites.FullControl.All`) and with one for
`Sites.Selected`, which could open only the site that it was given.

1. Use a registration of its own, not the one that people sign in through.
2. Make a key and a certificate, and join them in one file that only you can read:

   ```bash
   (umask 077
    openssl req -x509 -newkey rsa:2048 -nodes -days 365 -subj "/CN=spo" -keyout key.pem -out cert.pem
    cat key.pem cert.pem > app.pem && rm key.pem)
   ```

3. In the Entra admin center, under **Certificates & secrets > Certificates**, upload `cert.pem`, which
   holds no key.
4. Under **API permissions**, add **Application permissions**, for Microsoft Graph and for SharePoint
   each. `Sites.Selected` gives access only to the sites that an administrator chooses, and is granted
   for each API by itself. `Sites.Read.All` reads every site. Then grant admin consent. With
   `Sites.Selected`, an administrator must also give the app each site, with `spo admin app-grant add`: until
   then it can open none.
5. Sign in:

   ```bash
   spo auth login --certificate app.pem --client-id <application-client-id> --tenant-id <tenant-id> \
     --tenant-host contoso.sharepoint.com
   ```

- The account is called `app-<client id>`. Use that name with `--account`.
- `spo` stores the path of the file, never the key, and reads the file for each new token. On macOS and
  Linux it refuses a file that other users of the computer can read. On Windows it does not check this.
- The key must be RSA, in PKCS#8 form and without a password. For other files, the error names the
  `openssl` command that converts them.
- There is no option for a client secret: SharePoint refuses tokens that were got with one (Docs).
- For an app, `admin site list` asks Microsoft Graph, and has a line of its own in the table below. With `--template`, `--sort`,
  `--usage` or `--inactive-days` it asks the administration: that is the line `admin site list --usage`.
- `search` does not work for an app. The table below names the permissions for a person. For an app, the
  SharePoint ones are `Sites.Read.All`, `Sites.ReadWrite.All` and `Sites.FullControl.All`.

## More than one account

Sign in once for each, for example an everyday account and an administrator's. The registration must
have both assigned.

```bash
spo auth list                                  # * marks the default
spo auth default alex@contoso.example
spo --account admin@contoso.example doctor     # for one command
```

## Access levels

`--access` says what a sign-in may be used for. The default is `read`.

| Level | Graph | SharePoint |
|---|---|---|
| `read` | `Sites.Read.All`, `Files.Read.All` | `AllSites.Read` |
| `write` | `Sites.ReadWrite.All`, `Files.ReadWrite.All` | `AllSites.Write` |
| `admin-read` | as `read`, and `SharePointTenantSettings.Read.All` | `AllSites.FullControl` |
| `admin` | as `write`, and `SharePointTenantSettings.Read.All` | `AllSites.FullControl` |

`access show`, `access outside`, `group member add` and `remove`, and the `access` commands that write also need
`AllSites.FullControl` ([sources](api-notes.md#which-permission-is-enough)). If you want to use them, an
administrator adds it in the Entra admin center, in place of `AllSites.Read` or `AllSites.Write`, and grants
consent. The script adds it only for `admin-read` and `admin`. Your level stays `read` or `write`, and you
still need the right on the site itself, which its owners have.

`admin settings set` changes settings for the whole tenant, and also needs `SharePointTenantSettings.ReadWrite.All`. The
script leaves that out unless it is asked for with `ACCESS=admin TENANT_SETTINGS=write`. Once it is granted, run
`spo auth refresh`. Every sign-in of the people it was granted for then holds it.

### Optional: looking inside groups of the directory

SharePoint names a security group or a Microsoft 365 group that has access, and does not say who is in it.
`access people` lists them, `access outside` counts the guests among them, and a plan of `link revoke` or
`access revoke` says whether somebody keeps access through one, if the token for Graph holds two more delegated
permissions, both read-only:

- `GroupMember.ReadBasic.All`, or `GroupMember.Read.All` if the app has that already: who is in a group.
- `User.Read.All`: who of them is a guest, and whose account is enabled.

No access level asks for them, and the script does not add them: most people cannot consent to them, and
`spo` works without. An administrator adds them in the Entra admin center under **API permissions > Microsoft
Graph > Delegated** and grants consent; then run `spo auth refresh`. `spo doctor` has a line "look inside
directory groups" that says `have` or `missing`, with the permission named. Without them each command says "not
known" for such a group and names the permission; nothing fails. `spo` never asks for `Member.Read.Hidden`, so
a group that hides its members stays incomplete. With `GroupMember.ReadBasic.All` alone, Microsoft does not
document that the group itself can be read. On one tenant Microsoft Graph then answered without the group's name
or whether it hides its members: `spo` lists whom it was sent, calls the group `maybe incomplete` and says that
Microsoft documents `GroupMember.Read.All` or `Group.Read.All` for reading the group itself. The owners of a
Microsoft 365 group are asked for whatever the token names: Microsoft documents `GroupMember.Read.All` for them,
and on that tenant they were read with `GroupMember.ReadBasic.All`. This has worked for an app with the
application permissions `GroupMember.Read.All` and `User.Read.All`, and for a person with the delegated
`GroupMember.ReadBasic.All` and `User.Read.All` on one tenant
([sources](api-notes.md#who-is-in-a-group-of-the-directory)).

To move to a higher level:

1. The app registration needs the permissions of that level, with consent. An administrator can add
   them with the script. This prints the plan; the same command with `--apply` at the end carries it out:

   ```bash
   TENANT_ID=<tenant-id> CLIENT_ID=<application-client-id> ASSIGN_USERS="alex@contoso.example" \
     ACCESS=write ./contrib/create-spo-app.sh
   ```

   Name everybody who needs the new level. If the app was set up with `CONSENT`, `GROUP_OBJECT_ID` or
   `ALLOW_ALL_TENANT_USERS`, give the same ones again, or the script plans for the named people only. For
   an app that is also used with `admin-read`, use `ACCESS=admin`: the script replaces the list of permissions.

2. Sign in again: `spo auth login --access write`.

Only the commands that change something need `write`. The `admin` commands that change a site or the tenant
need `admin`. Microsoft names `AllSites.FullControl` for `-admin` (Docs).

**The level is a safety catch, not a security boundary.** Microsoft's sign-in service gives a token
every permission the app already has consent for, whatever was asked for (Observed by the sibling
`ms-purview-cli`). `spo` records the level and refuses a command above it before sending anything.
The token itself may be able to do more. To limit the token, limit the consent.

## What each command needs

This table comes from the same declarations as `doctor` and `--help`. A test keeps it up to date.

<!-- needs:start -->
| Command | Level | Graph | SharePoint | Role | Your own access to the site |
|---|---|---|---|---|---|
| `site list` | `read` | `Sites.Read.All` | – | – | – |
| `site get` | `read` | `Sites.Read.All` | `AllSites.Read` | – | yes |
| `site admins` | `read` | – | `AllSites.Read` | – | yes |
| `file list` | `read` | `Files.Read.All`; `Sites.Read.All`, for `--library` | – | – | yes |
| `file get` | `read` | `Files.Read.All`; `Sites.Read.All`, for `--library` | `AllSites.Read`, for the address of an open document | – | yes |
| `file versions` | `read` | `Files.Read.All`; `Sites.Read.All`, for `--library` | `AllSites.Read`, for the address of an open document | – | yes |
| `file download` | `read` | `Files.Read.All`; `Sites.Read.All`, for `--library` | `AllSites.Read`, for the address of an open document | – | yes |
| `file upload` | `write` | `Files.ReadWrite.All` | – | – | yes |
| `file rename` | `write` | `Files.ReadWrite.All` | `AllSites.Read`, for the address of an open document | – | yes |
| `file move` | `write` | `Files.ReadWrite.All` | `AllSites.Read`, for the address of an open document | – | yes |
| `file copy` | `write` | `Files.ReadWrite.All` | `AllSites.Read`, for the address of an open document | – | yes |
| `file delete` | `write` | `Files.ReadWrite.All`; `Sites.Read.All`, for `--library` | `AllSites.Read`, for the address of an open document | – | yes |
| `folder create` | `write` | `Files.ReadWrite.All` | – | – | yes |
| `folder delete` | `write` | `Files.ReadWrite.All`; `Sites.Read.All`, for `--library` | – | – | yes |
| `list list` | `read` | – | `AllSites.Read` | – | yes |
| `list get` | `read` | – | `AllSites.Read` | – | yes |
| `list fields` | `read` | – | `AllSites.Read` | – | yes |
| `item list` | `read` | – | `AllSites.Read` | – | yes |
| `item get` | `read` | – | `AllSites.Read` | – | yes |
| `item create` | `write` | – | `AllSites.Write` | – | yes |
| `item set` | `write` | – | `AllSites.Write` | – | yes |
| `item delete` | `write` | – | `AllSites.Write` | – | yes |
| `search` | `read` | `Sites.Read.All` | – | – | – |
| `recycle-bin list` | `read` | – | `AllSites.Read` | – | yes |
| `recycle-bin restore` | `write` | `Sites.Read.All` | `AllSites.Write` | – | yes |
| `recycle-bin empty` | `write` | – | `AllSites.Write` | – | yes |
| `group list` | `read` | – | `AllSites.Read` | – | yes |
| `group members` | `read` | – | `AllSites.Read` | – | yes |
| `group member add` | `write` | – | `AllSites.FullControl` | – | yes |
| `group member remove` | `write` | – | `AllSites.FullControl` | – | yes |
| `link list` | `read` | `Files.Read.All`; `Sites.Read.All`, for `--library` | `AllSites.Read` | – | yes |
| `link made` | `read` | – | `AllSites.Read` | – | yes |
| `link create` | `write` | `Files.ReadWrite.All`; `Sites.Read.All`, for `--library` | `AllSites.Read`, for the address of an open document | – | yes |
| `link revoke` | `write` | `Files.ReadWrite.All`; `Sites.Read.All`, for `--library`; `GroupMember.ReadBasic.All`, optional, for the people inside a group of the directory | `AllSites.Read` | – | yes |
| `link revoke-listed` | `write` | `Files.ReadWrite.All` | `AllSites.Read` | – | yes |
| `access show` | `read` | `Sites.Read.All`, for `--library`; `Files.Read.All`, for a sharing link | `AllSites.FullControl` | – | yes |
| `access mine` | `read` | `Sites.Read.All`, for `--library`; `Files.Read.All`, for a sharing link | `AllSites.Read` | – | yes |
| `access broken` | `read` | – | `AllSites.Read` | – | yes |
| `access outside` | `read` | `Files.Read.All`, optional, for links whose kind does not tell who can use them, with --include-organization; `GroupMember.ReadBasic.All`, optional, for the people inside a group of the directory | `AllSites.FullControl` | – | yes |
| `access people` | `read` | `GroupMember.ReadBasic.All`, optional, for the people inside a group of the directory | `AllSites.FullControl` | – | yes |
| `access grant` | `write` | `Sites.Read.All`, for `--library`; `Files.Read.All`, for a sharing link | `AllSites.FullControl` | – | yes |
| `access revoke` | `write` | `Sites.Read.All`, for `--library`; `Files.Read.All`, for a sharing link; `GroupMember.ReadBasic.All`, optional, for the people inside a group of the directory | `AllSites.FullControl` | – | yes |
| `access break-inheritance` | `write` | `Sites.Read.All`, for `--library`; `Files.Read.All`, for a sharing link | `AllSites.FullControl` | – | yes |
| `access restore-inheritance` | `write` | `Sites.Read.All`, for `--library`; `Files.Read.All`, for a sharing link | `AllSites.FullControl` | – | yes |
| `admin settings get` | `admin-read` | `SharePointTenantSettings.Read.All` | – | SharePoint Administrator or Global Reader | – |
| `admin settings get --all` | `admin-read` | – | `AllSites.FullControl` | SharePoint Administrator or Global Reader | – |
| `admin storage` | `admin-read` | – | `AllSites.FullControl` | SharePoint Administrator or Global Reader | – |
| `admin site get` | `admin-read` | – | `AllSites.FullControl` | SharePoint Administrator or Global Reader | – |
| `admin site admins` | `admin-read` | – | `AllSites.FullControl` | SharePoint Administrator or Global Reader | – |
| `admin site list` | `admin-read` | – | `AllSites.FullControl` | SharePoint Administrator or Global Reader | – |
| `admin site list`, for an app | `read` | `Sites.Read.All` | – | – | – |
| `admin site list --usage` | `admin-read` | – | `AllSites.FullControl` | SharePoint Administrator or Global Reader | – |
| `admin deleted-site list` | `admin-read` | – | `AllSites.FullControl` | SharePoint Administrator or Global Reader | – |
| `admin site admin add` | `admin` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin site admin remove` | `admin` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin site admin remove --gone` | `admin` | – | `AllSites.FullControl` | SharePoint Administrator | yes |
| `admin site set` | `admin` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin site set-listed` | `admin` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin site create` | `admin` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin site delete` | `admin` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin deleted-site restore` | `admin` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin settings set` | `admin` | `SharePointTenantSettings.ReadWrite.All` | – | SharePoint Administrator | – |
| `admin app-grant list` | `admin-read` | `Sites.FullControl.All` | – | SharePoint Administrator | – |
| `admin app-grant add` | `admin` | `Sites.FullControl.All` | – | SharePoint Administrator | – |
| `admin app-grant remove` | `admin` | `Sites.FullControl.All` | – | SharePoint Administrator | – |
| `admin version-report start` | `admin` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin version-report status` | `admin-read` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin version-trim start` | `admin` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin version-trim status` | `admin-read` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin version-trim cancel` | `admin` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin version-limit show` | `admin-read` | – | `AllSites.FullControl` | SharePoint Administrator | – |
| `admin version-limit show --all` | `admin-read` | – | `AllSites.FullControl` | SharePoint Administrator | yes |
| `admin version-limit set` | `admin` | – | `AllSites.FullControl` | SharePoint Administrator | – |
<!-- needs:end -->

The permission named is the least that is enough. `admin app-grant` is an exception: an
app that has full control of the one site can do it as well, and a person needs that control and not the permission. A permission "for" a kind of target is needed besides, when
the target is given that way. A path that Graph does not take directly is looked up through both APIs, for
every command that uses Graph, so sign in with all the read permissions above. That `Files.Read.All` alone is
enough for a sharing link is an assumption: this lookup has been seen to work with both read permissions, for
the address of a file and of a library. Your own access counts as well: a permission lets the app act for you,
and never gives you a site you could not open.

## Four hosts, four tokens

| Host | Used for | Levels |
|---|---|---|
| `graph.microsoft.com` | sites, files, tenant settings | all |
| `contoso.sharepoint.com` | permissions, locks, site details | all |
| `contoso-my.sharepoint.com` | the same, for OneDrive | all |
| `contoso-admin.sharepoint.com` | tenant administration | `admin-read`, `admin` |

A person's sign-in gives a refresh token, which `spo` redeems for a separate token for each host. A token
is sent only to its own host. One host can refuse while the others work, and `doctor` shows which.

## Where things are kept

Tokens are kept only in the system's credential store: Keychain on macOS, Credential Manager on
Windows, and the kernel keyring on Linux, which is emptied when the computer restarts. Account files
and `config.json`, in the folder that `SPO_CONFIG_DIR` can move, hold no secrets.

`spo auth logout` removes the account from this computer. It does not end the session at Microsoft.
An administrator can do that by revoking the person's sign-in sessions.
