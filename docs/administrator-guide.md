# Look after sites with spo

Use `spo` to sign in as a SharePoint administrator, inspect sites and tenant settings, and apply writes with read-back checks from the command line. Every changing `admin` command of phase 7 (`admin site admin add`/`remove`, `admin site set`, `admin site create`/`delete`, `admin deleted-site restore`, `admin settings set`, `admin app-grant add`/`remove`) and `admin version-report start` worked on a tenant made for tests, for an app with a certificate and for people who were signed in (a Global Administrator, and somebody with only the role SharePoint Administrator); `admin version-trim`, `admin version-limit` and the site sharing-default options of `admin site set` were observed there for an app. Global Reader is enough to look at sites, site administrators, deleted sites, storage and tenant settings, with `--access admin-read`. It is not enough for app grants, version limits and version trimming.

## Sign in and check what you can do

Sign in with the `admin` access level:

```sh
spo auth login --access admin \
  --client-id 00000000-0000-4000-8000-000000000001 \
  --tenant-id 00000000-0000-4000-8000-000000000002 \
  --tenant-host contoso.sharepoint.com
```

Run `spo doctor` to see what the signed-in account can do. See [auth.md](auth.md) for sign-in details and [troubleshooting.md](troubleshooting.md) if a check fails.

## Approve changes and read exit codes

Every command that changes something makes a plan first. `--dry-run` shows the plan and stops. Without it, `spo` shows the plan and you answer `y`. `--yes` skips the question, and the change is sent without showing you the plan first.

Six `admin` commands ask for stronger confirmation: `admin site set`, `admin site set-listed`, `admin site delete`, `admin settings set`, `admin version-trim start`, and `admin version-limit set` (outside `admin`, `recycle-bin empty`, `link revoke-listed`, and permission or group changes affecting "everyone" claims or groups that may hold them also require it). A person must type the site address (or the setting names for `admin settings set`, `disable <N>` or `enable <N>` for `admin site set-listed`, or `revoke <N>` for `link revoke-listed`). Passing `--yes` alone fails with `DigestRequired` and exit code `3`. A script must pass `--yes --expect-digest <digest>`, using the digest shown in the plan.

Check the exit code after each write:

- `0`: done, and verified by reading back. A dry run also gives `0`.
- `1`: failed; nothing was changed.
- `3`: not approved; nothing was changed.
- `4`: sent, but what was read back does not match what you asked for, or could not be read. Look before you repeat the command.
- `130`: interrupted. If the change was already sent, look before you repeat the command.

See [safety.md](safety.md) for the approval rules and [command-reference.md](command-reference.md) for all flags.

## Open a site you cannot reach

Being a tenant administrator does not grant access to a site by itself. Add yourself as a site administrator, previewing the plan first:

```sh
spo admin site admin add /sites/finance --me --dry-run
spo admin site admin add /sites/finance --me
```

The plan prints the undo command (`spo admin site admin remove …`).

Watch out for these rules:

- `spo` never removes the only administrator of a site.
- For an administrator whose account was deleted or disabled, `remove` fails with `PersonNotFound`. Add `--gone`. You must be an administrator of the site yourself, so run `add --me` first if you are not. A deleted account cannot be added again. SharePoint does not find a disabled one either, so expect the same until somebody enables it.
- `--me` works for a signed-in person, not an app.
- After `remove`, `spo` asks the site itself whether the person is still an administrator, because the administration's list has no total. A site does not answer an account that may not open it. When you remove yourself, `spo` asks the site just before as well: if it called you an administrator then and shuts you out afterwards, the result is `verified`. On a site that you cannot open, expect `unverified` and exit code 4, with the reason. `spo admin site admins /sites/finance` then shows what the administration lists.
- A guest or a security group requires its login name, which `spo admin site admins /sites/finance` shows. SharePoint identifies a guest by a login name containing `#ext#`, not by their own email address.

## Lock or unlock a site

Change a site's lock state with `--lock`:

```sh
spo admin site set /sites/finance --lock read-only
spo admin site set /sites/finance --lock no-access
spo admin site set /sites/finance --lock none
```

- `read-only`: who could read still can; nobody can change content.
- `no-access`: nobody can open the site, including its administrators.
- `none`: removes the lock.

SharePoint stays busy with the site for some seconds after a lock change. The next `admin site set` waits for it, up to about half a minute. Other commands do not wait and can fail in that time. SharePoint refuses to change administrators on a locked site and refuses to delete a locked site.

## Change external sharing and storage limits

Set external sharing with `--sharing`:

```sh
spo admin site set /sites/finance --sharing existing-guests
```

Valid values are `nobody`, `existing-guests`, `guests`, and `anyone`. A site cannot allow broader sharing than the tenant allows.

Set storage limits in megabytes:

```sh
spo admin site set /sites/finance --storage-limit-mb 2048 --storage-warning-mb 1900
```

When the tenant manages storage automatically (`isSitesStorageLimitAutomatic` is `true` in `spo admin settings get`), SharePoint accepts the request and ignores it. `spo` reads back the unchanged limit and exits `4`.

## Change what a site offers when people share

Four options of `admin site set` change a site's settings for sharing links:

```sh
spo admin site set /sites/finance --default-link-type people --default-link-permission view
spo admin site set /sites/finance --default-link-existing-access on
spo admin site set /sites/finance --company-wide-links disabled
```

- `--default-link-type`: the kind of link that the sharing window has selected. `people` is for the people that the link names, `organization` for everybody in the organisation who has the link, `anyone` for anyone who has it, without signing in. `none` follows the tenant.
- `--default-link-permission`: `view` or `edit`; `none` follows the tenant.
- `--default-link-existing-access on`: the link offered first is for people who have access already, and gives nobody access. SharePoint puts it before the default link type.
- `--company-wide-links disabled`: nobody can make a link for everybody in the organisation in this site. People may then have to name those they share with, at most 50 for a link. Links of this kind that exist were seen to stop working within a minute for people who have no other access, although SharePoint still lists them. Whether they work again after `enabled` is not known. `enabled` stops the site forbidding them; it does not promise that people can then make them.

The first three are defaults: people can still choose another kind of link that the site allows. The plan shows each setting with the value that the site has now and the new one, as SharePoint's number with Microsoft's name for it in brackets, and it warns about what the change means for people on the site.

SharePoint has a newer setting beside the default type (`DefaultShareLinkScope`) and beside the default permission (`DefaultShareLinkRole`). `spo` does not change them, because the numbers that SharePoint has for their values are not known. The plan shows what the site has there. Which of the two SharePoint follows is not known.

Afterwards `spo` compares each setting with what SharePoint then reports. If SharePoint accepted the request and still reports the old value, the result is `different` and the exit code `4`. Look with `spo admin site get` before you run the command again: it sends nothing if the site is as asked by then. If SharePoint then does not report a setting at all, the result is `unverified`, also with exit code `4`. With `--json`, `results.result.before.sharingDefaults` and `results.result.after.sharingDefaults` have each setting as SharePoint sent it.

A site can show `0 (Unknown)` for `disableCompanyWideSharingLinks`. Microsoft says that this value cannot be set, and whether it means the same as `enabled` is not known. So a change from `0` cannot be undone with `spo`: the plan warns of that and offers no command for it.

The plan judges the settings together, as the request would leave them. It warns when the default would be a link for the organisation in a site that forbids such links, and when a link to existing access comes before a new default. If somebody changes one of these settings, or the site's `sharing`, after you read the plan, `spo` sends nothing and asks you to look again.

As an app, on a tenant made for tests, SharePoint took these settings two and four at a time and showed the new values at once. What the sharing window then offers has not been looked at.

### On a list of sites

`admin site set-listed` disables links for everybody in the organisation on up to 200 sites under one plan, or enables them. Write the address or path of a site on each line of a file. The output of `spo admin site list --json`, or a part of it, works too:

```sh
spo admin site set-listed sites.txt --company-wide-links disabled --dry-run
spo admin site set-listed sites.txt --company-wide-links disabled --yes --expect-digest <digest> --json > done.json
```

The plan names every site with the value that it has. Sites that are so already are left out. If the file names a site that does not exist or is not active, nothing is sent, and the message names every such site. It takes four requests for each site, so 200 sites take some minutes.

It stops at the first site that SharePoint does not clearly accept, with exit code `4`, or `1` if SharePoint refused the very first one and nothing was changed. The report says which sites were changed. Run the same command again for the rest: it leaves out the sites that are done.

**Keep `done.json`.** It is the way back, and changes only the sites that the run changed, or may have changed if an answer was not clear:

```sh
spo admin site set-listed done.json --company-wide-links enabled --dry-run
```

If you press Ctrl-C, `done.json` has the sites as far as the run got, and works the same way. A run that ends in another way, such as when the computer loses power, leaves no such file.

After a run that stopped, keep the file of each run. A site that had `0 (Unknown)` gets `2 (NotDisabled)` on the way back. Links that people had may not work again.

## Create a site

Create a communication site or a team site without a Microsoft 365 group:

```sh
spo admin site create /sites/finance --title Finance --template team --owner sam@contoso.example
```

The default template is `communication`. To create a site backed by a Microsoft 365 group, create the group in Microsoft Teams or Microsoft Entra.

Creation took about two seconds on a test tenant. `spo` stops if an active or deleted site already uses the address. A new site's groups can have other names for some seconds after creation, so reference them by id in scripts.

## Delete and restore a site

Delete a site:

```sh
spo admin site delete /sites/finance
```

`spo` refuses to delete the root site, OneDrive sites, hubs, locked sites, and sites that belong to a Microsoft 365 group or team. Deleted sites are kept for 93 days. The approval covers when content last changed: if somebody edits the site after you view the plan, `spo` stops and you must make a new plan. It looks for the last time just before it sends the request, so an edit in the moment after that goes unnoticed.

List and restore deleted sites:

```sh
spo admin deleted-site list
spo admin deleted-site restore /sites/finance
```

A Microsoft 365 group does not return with its site. Restore the group in Microsoft Entra within 30 days.

## Find out what old versions take

`spo admin site list --sort versions` shows which sites hold the most old versions. To see what is in one of them, have SharePoint write a report into a library of that site:

```sh
spo admin version-report start '/sites/finance/Shared Documents/versions.csv'
spo admin version-report status '/sites/finance/Shared Documents/versions.csv'
```

SharePoint works in the background, for minutes on a small site and for hours or days on a large one. `status` exits 4 until the report is finished. The report has the names of all files and of the people who changed them. In our tests only the administrators of the site could open it, but Microsoft advises to choose a folder that few people can open. Then download it and compare what different rules would delete. That is an estimate: SharePoint can delete slightly more or less.

```sh
spo file download '/sites/finance/Shared Documents/versions.csv' --out versions.csv
spo admin version-report show versions.csv
spo admin version-report show versions.csv --keep 5 --keep 20 --older-than-days 400
spo admin version-report show versions.csv --by type
```

`show` reads the file on your computer and sends nothing. These commands delete no versions.

## Empty a recycle bin

What is in the first stage of a recycle bin counts toward the storage of the site. What is in the second stage does not, except deleted subsites. See how much is there, then delete it:

```sh
spo recycle-bin list /sites/finance
spo recycle-bin empty /sites/finance --older-than-days 30 --dry-run
spo recycle-bin empty /sites/finance --older-than-days 30
```

**This cannot be undone.** The plan shows the number of entries, their size and the largest ones. Only those are deleted: what somebody deletes later stays in the bin. The bin belongs to the site with all its subsites, so give the address of the site, not of a subsite. You approve the plan by typing the address of the site, or in a script with `--yes` and `--expect-digest`.

`--older-than-days 30` leaves what was deleted in the last 30 days, and `--stage 2` takes only the second stage. You must be an administrator of the site.

## Delete old versions for good

**This cannot be undone.** Old versions that SharePoint trims go to no recycle bin. The current version of each file stays.

Choose one rule, and one library or the whole site:

```sh
spo admin version-trim start /sites/finance --library Documents --keep 50 --dry-run
spo admin version-trim start /sites/finance --library Documents --keep 50
```

- `--keep 50` keeps the newest 50 old versions of each file. In a library with drafts it counts published versions, and keeps the drafts made since the last deleted one.
- `--older-than-days 365` deletes older versions, it seems counted from when a newer one replaced them, and always every old version from before 2023. The least is 30 days.
- `--automatic` deletes what Microsoft's automatic limits have let expire.

You approve it by typing the address of the site. A script passes `--yes` with `--expect-digest` and the digest that `--dry-run` showed. Follow the work, or stop it:

```sh
spo admin version-trim status /sites/finance --library Documents
spo admin version-trim cancel /sites/finance --library Documents
```

`status` exits 4 until everything is done, and also when it ended with a failure: the state tells. A large site can take hours. The state is `New` at first, then `InProgress`, and the numbers rise in steps, with pauses of minutes. `spo admin site get` can show sooner how much storage the site uses. The number for the whole tenant in `spo admin storage` can be behind. A deletion for the whole site and one for a library are separate: ask with the same `--library` that you started with. Stopping keeps what is left, and brings nothing back.

## Change how many old versions a library keeps

```sh
spo admin version-limit show /sites/finance --all
spo admin version-limit show /sites/finance --library Documents
spo admin version-limit set /sites/finance --library Documents --keep 100 --dry-run
```

Limits of the tenant or the site, which `spo admin settings get --all` and `spo admin site get` show, are for libraries that are made later. An existing library keeps its own.

- `--keep 100` keeps the newest 100 old versions of each file.
- `--keep 100 --expire-after-days 365` also gives each new version an end after 365 days. The least is 30 days.
- `--drafts-of 10` keeps drafts of the newest 10 published versions only, in a library that has drafts. Without it, that limit stays as it is.
- `--automatic` leaves it to Microsoft, which thins out versions as they get older.

**A lower limit deletes for good, when files are next saved.** Each time somebody saves a file, SharePoint deletes about 20 of its old versions beyond the limit, and they go to no recycle bin. Files that nobody saves keep theirs. To delete those too, use `admin version-trim`.

## Grant an app access to one site

An app registered with `Sites.Selected` in Microsoft Entra has access to no sites until granted. Add a grant for one site:

```sh
spo admin app-grant add /sites/finance \
  --app 00000000-0000-4000-8000-000000000007 \
  --name "Invoice reader" \
  --role read
```

Valid roles are `read`, `write`, `manage`, and `full-control`. See the grants with `spo admin app-grant list /sites/finance`, and take one away with `spo admin app-grant remove /sites/finance --app …`.

For all three `app-grant` commands you need the role and full control of the site, such as its administrators have. The role alone is not enough: use `--me` first. An app needs the permission `Sites.FullControl.All`, or the role `full-control` on that site. SharePoint does not check `--name`; the app id counts. To change a role, remove the grant and add it again.

An app with `full-control` of a site can also give other apps a role on that site. Choose `write` or `manage` if it does not need that.

What an app could do with each role, on a site made for tests:

| Role | Files, lists and rows | Who has access, and groups | Roles of apps |
|---|---|---|---|
| `read` | read them | saw the groups and their members, not who has access | refused |
| `write` | also made and deleted a folder, uploaded a file and made a sharing link | the same | refused |
| `manage` | made and deleted a folder | the same | refused |
| `full-control` | made and deleted a folder | saw and changed all of it | saw and changed them |

## Read and change tenant settings

Inspect settings, then change one or more by repeating `--setting`:

```sh
spo admin settings get
spo admin settings set --setting isLoopEnabled=false
```

A list value replaces the existing list; separate items with commas. The plan prints old values, new values, and the undo command. If Microsoft did not send an old value, the plan warns you and has no undo command. You cannot set `idleSessionSignOut` with `spo`.

## See what is open to people outside

```sh
spo access outside /sites/finance
spo access outside /sites/finance --include-organization --json
```

The table shows each guest, each link that opens for anyone, and each role given to everyone, with the file, folder, library or site that it opens. A guest in a group of the site shows once, at what the group may open. With `--include-organization` you also see links for the whole organisation, and roles given to everyone except guests. The name that SharePoint gives a link does not always tell its audience, so `spo` then asks Microsoft Graph about each item with a link of the kind `Flexible`. That is one request for each item, and can take minutes on a large site. Items that Graph does not answer for are listed in `linksNotChecked` in `--json`, and the command ends with exit code 4.

Two things need a second look. **Groups not looked into** are security groups and Microsoft 365 groups that could not be expanded — either because the sign-in lacks `GroupMember.ReadBasic.All` for Microsoft Graph, or because Graph withheld the group's name/visibility or the group hides its members; when that permission is held, `access outside` expands directory groups up to five levels and lists guests inside them. **Links not seen in use** are links that the site still has on record, but that gave no access to anything the command read. The link may have expired. Its file may have been deleted, and a link for anyone works again if the file is restored. It can also be in a hidden list, in a subsite, or in a part that could not be read.

Above the table is one line for each guest, with the number of places listed for them. A folder counts once, whatever is in it. A large site takes many minutes. While the command reads who has access to files, folders and rows, it says every half minute or so how far it is. Run it on one site at a time: SharePoint makes two at once wait.

To close one link, take its `linkId` from `--json` and use `spo link revoke <file> --id <linkId>`. To close several, keep the ones you want gone in a file, look at the plan, and approve that plan by its digest:

```sh
spo access outside /sites/finance --json > outside.json
jq '[.results.access[] | select(.linkId and .audience == "anyone with the link")]' outside.json > links.json
spo link revoke-listed links.json --dry-run
spo link revoke-listed links.json --yes --expect-digest <digest>
```

Some people may need to keep access after a link ends. Give them a role of their own first. The plan for the link then says that they keep access:

```sh
spo access grant "/sites/finance/Docs/Budget.xlsx" --person sam@contoso.example --role Read
spo link revoke "/sites/finance/Docs/Budget.xlsx" --id <linkId>
```

To choose by folder, use `select(.linkId and (.path | startswith("/sites/finance/Docs/2024/")))`; for one guest, `select(.linkId and .email == "pat@fabrikam.example")`. A link made for several people ends for all of them, and the plan names them. Access given to somebody directly, or through a group, is not a link: use `spo access revoke` or `spo group member remove`.

## Repair a library cut off by a sharing link

Observed behaviour: after the first sharing link on a file or folder, the whole library gained permissions of its own that nobody asked for. Roles granted on the site later did not reach that library, and revoking the link did not undo the break.

Find libraries with broken inheritance and restore them:

```sh
spo access broken /sites/finance
spo access restore-inheritance "/sites/finance/Shared Documents"
```

Restoring inheritance makes the library follow the site again and removes other permissions unique to that library. The plan lists the people and groups that lose or gain a role given directly. It does not list the members of those groups. An `anyone` link still worked after restoring inheritance; other link kinds have not been tried. See [api-notes.md](api-notes.md) for what has been observed on live tenants.
