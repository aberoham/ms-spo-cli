# What `spo` can and cannot do

## It changes a few things, and asks first

`folder create` creates a folder, `file upload` uploads a file, `file rename`, `file move` and `file copy`
do what their names say with one file, `file delete` and `folder delete` move
one to the recycle bin, `recycle-bin restore` puts one back, and `recycle-bin empty` deletes what is in the bin for good. `item create`, `item set` and `item delete`
create, change and delete the rows of a list, `link create` makes sharing links, `link revoke` and `link revoke-listed` end them,
`group member add` and `group member remove` change who is in a SharePoint group, and `access grant`,
`access revoke`, `access break-inheritance` and `access restore-inheritance` change permissions. For an administrator
of the tenant, `admin site create`, `set`, `delete` and `admin deleted-site restore` do that to a whole site,
`admin site admin add` and `remove` change who administers one, `admin app-grant add` and `remove` say which apps may
use it, `admin settings set` changes the settings of the tenant, `admin version-report start` has SharePoint write a file, and
`admin version-trim start` and `cancel` have it delete old versions, or stop, and
`admin version-limit set` changes how many a library keeps. No other command changes anything in a tenant.

- **It has a plan**, which you see when it asks, with `--dry-run`, and in `--json`: the account, the exact request, what it will do and what was checked before.
  For `recycle-bin empty`, which can name thousands of entries, a person sees the beginning of the ids, and `--json` shows all.
  `--dry-run` stops there.
- **It needs your approval**: `y` at the prompt, or `--yes`, which skips the prompt. Without either,
  nothing is changed and the exit code is 3. `--expect-digest` sends the change only if the plan is the one with that digest.
- **What everybody can feel needs more.** For `admin site set`, `admin site delete` and `admin settings set` you type
  the address of the site, or the names of the settings. `--yes` works there only together with `--expect-digest`, so a
  script has to name the plan that somebody has read.
- **So does a login that stands for everybody.** `access grant` and `access revoke` for "Everyone", "Everyone except
  external users" or one of the older claims for all users, `access restore-inheritance` when such a login gains or
  loses a role by it, and `group member add` and `remove` for such a login: you type the address of the target, or of
  the site for a group, and `--yes` alone is refused with `DigestRequired` and sends nothing. A SharePoint group that
  somebody called "Everyone" is a group like any other.
- **And a SharePoint group that such a login is in.** When a SharePoint group gains or loses a role by `access grant`,
  `access revoke` or `access restore-inheritance`, the plan reads who is in it (`…/sitegroups(<id>)/users`, one more
  request for each such group). If one of these logins is a member, the change is treated as if the login had been
  named. If the members could not be read, were cut short, or one came without a login name or a kind, the plan says
  that it is not known, and the stronger approval is asked all the same: what could not be read is not "nobody".
  A group in a Microsoft 365 or security group is not looked into: those are not SharePoint groups. The group of a
  sharing link is read like any other, because only its title tells it apart, and anybody can choose a title.
  What was found in each group is part of what the digest covers, and the members are read again just before the
  request: if "Everyone" has joined since the plan was made, or the members can no longer be read, nothing is sent.
  The list of members comes without a total, like the permissions themselves; the digest covers whether it had one,
  so an approval made from a list with a total does not hold for one without.
  Members count as read only if each has an id and a login name and neither comes twice, as for `group member add`,
  and here also only if each has a kind and no login name has spaces before or after it: a claim is known by its
  kind and its login name as written. The groups are under the digest by their ids, whatever order they came in.
- **The digest says which approval was asked.** A plan that affects everyone has another digest than the same
  request without that, so a digest from a plan that `--yes` alone approves never passes for one that needs more.
- **It makes the change once**, whatever the answer. It never repeats a change by itself. Only `recycle-bin empty`, `link
  revoke-listed` and `admin site set-listed` send more than one request for one plan, each about other entries, another link
  or another site. They stop at the first
  that is not clearly accepted.
- **It reads the result back**, unless SharePoint plainly refused. A new row whose id SharePoint did not
  give cannot be read back: `spo` says so and exits 4. Look with `item list` before you repeat it. Anything but `verified`, or
  `rewritten-by-service` for an Office file, exits 4 and
  says what was found. So does a change whose outcome could not be printed. `rewritten-by-service` exits 0,
  but **the content was not verified**: SharePoint adds to Office files when they arrive, and `spo` cannot
  tell that from damage.
- **It does nothing more than the plan says.** It creates no missing parent folders, apart
  from the one that SharePoint makes for a restore, and replaces a file
  only with `--replace`.
- **A sign-in at level `read` or `admin-read` cannot run it.** `--no-write`, or `SPO_NO_WRITE=true`,
  refuses it for any sign-in. Both are safety catches inside `spo`, not limits on the token.

If you press Ctrl-C after the request was sent, `spo` says that the change may have been made.

**Deleting.** What `spo` deletes goes to the recycle bin of the site, where it stays for 93 days unless
somebody empties the bin. `spo` cannot delete a library, or a file for good without the way through the bin.

- **`recycle-bin empty` deletes for good**, and nobody can bring that back. The request names each entry that the plan
  counted, so what somebody deletes in the meantime stays in the bin. If one of the entries has left the bin, SharePoint
  refuses the whole request (Observed). It wants the address of the site and not of a subsite, because the bin is one for
  all, and an administrator of the site, because for others SharePoint may leave entries out. It reads the bin of the whole site collection first, and sends nothing if it gets
  only a part. More than 1,000 entries take several requests under one approval. Each is sent once, and after the first that
  gets no clear yes the rest is not sent. The bin is then read again, and the report says how many entries are gone.

- A delete names the version in the plan, and SharePoint refuses it if the file or folder has changed.
  **What is added to a folder in the meantime may not count as such a change**, and is then deleted with
  it. The plan says how many files and folders are directly in the folder.
- Only a "not found" answer afterwards counts as gone.
- A restore looks at the old place when it makes the plan and again just before it sends the request, and
  stops if something with the same name is there. **What SharePoint does if the name is taken in the
  moment after that is not documented.** SharePoint makes the folder that held it again, if that was
  deleted too.

**Rows of a list.** These commands have worked on a live tenant, in lists, and `item set` also on the title and on
text, number, choice and date columns of a file in a library.

- `item set` sends only the columns that you name, and shows the old values in the plan. The request
  names the version in the plan, so that SharePoint can refuse it if the row has changed since. The old values can be brought back later only if the list keeps versions.
- `item delete` moves the row to the recycle bin, and `spo` cannot bring a row back: the site's recycle bin
  page can. `spo` looks at the row again just before the request. **A change that somebody makes in the
  moment after that is not noticed.**
- On the list that was tried, SharePoint took a choice that a column does not offer, and a new row without a
  required column. The plan warns of such a choice, and `item create` also of a required column left out.
- A value is never guessed: `007` stays text in a text column and is refused in a number column. Types that
  `spo` cannot write yet are refused before anything is sent.
- Columns for people, lookups, links, currency and several choices have worked too, also with more than one
  person and with a lookup to another list. A guest in such a column has not been tried. The plan
  names the person that `spo` found, and shows the row that a lookup will point to. `spo` refuses somebody
  whom SharePoint does not show on the site, because making it know them is a change of its own. Values given for a column
  that holds several replace the ones that are there.

**Sharing links.** Links of every kind have been made and revoked on a live tenant: for the organisation, for one
and for several people, for a guest, and for anyone. For a site that allows nobody from outside, Microsoft Graph says
of a guest that they "could not be resolved" (`invalidRequest`).

- `link create` always says who may use the link: your organisation, anyone, or the people that you name. It
  never leaves that to the tenant's default. The plan warns if people outside the organisation can use it, or
  may be among those named. It cannot tell for certain who is a guest.
- A link for named people is made with one request. The reference of Graph v1.0 does not have the part that names
  them, though it was heeded for one person and for two on a live tenant. So `spo` reads afterwards who the link is for, and exits 4 unless exactly those
  people are named. If the item has such links already, the plan names their people, and the approval covers them. It does not ask for a mail to them.
- If an equal link exists, Microsoft Graph may give that one instead of a new one. The plan warns of it, as far
  as your account is shown the item's links.
- `spo` looks at the item again just before it asks for the link, and stops if the item has changed.
- Sharing an item for the first time can give it permissions of its own. `spo` asks to keep the ones that it
  inherited. Later changes to the permissions above may then not reach it.
- **Sharing one item can cut its whole library off from the site.** After the first link on a file or a folder,
  SharePoint gave the library permissions of its own, which no request had asked for. Somebody who was given a
  role on the site after that had no such role in the library. Revoking the link left it so (Observed). `spo access
  broken <site>` shows such a library. `spo access restore-inheritance <library>` makes it follow the site
  again. A link for anyone still opened its file after that (Observed). Links of the other kinds were not tried.
- After a revoke the old address of the link stops working for everybody, also for those who keep access in another
  way, and the plans of `link revoke` and `link revoke-listed` say so: send those people the address of the file itself.
  Observed in a browser, on one tenant, for a link for the organisation on a made-up file: the link's address said
  that the link had been removed and offered no way to ask for access, also to somebody who could still open the file
  in another way. The plain address of the file still worked for those who kept access, and offered "request access"
  to others. Other kinds of link were not looked at.
- `link revoke` is final. It refuses an item without permissions of its own, because its links then belong to
  a folder above. On a folder, the same link can be on items below that have permissions of their own. It ends there too (Observed).
- `link revoke`, and `access revoke` for a person, say in the plan who still gets in without what goes: through a role of their own, a SharePoint group,
  another link, or as an administrator of the site. That is about the target itself, and only informs. "No other way in here that
  spo can see" is not a promise. SharePoint does not show who is in a security group or a Microsoft 365 group, and whether guests count as "everyone"
  is up to the tenant (Docs: its setting `ShowEveryoneClaim`, which these commands do not read), so the plan then says "not known" and why. A SharePoint Administrator can always make themselves an
  administrator of the site. `link revoke-listed` counts on how many of its links each person is named, but not who keeps access.
  Graph can name one person of a link twice, with a login name and without (Observed for guests, as a person, on one
  tenant). The plan of `link revoke` names each person once: two entries are one person when they have the same id in the
  directory, or else the same address, and nothing that both have differs. Two with one address and two ids stay two. For a
  person, what holds for several is said once, with their names below it; `--json` keeps a line for each. The digest is of the request, and does not change with who is on the link.
- `link revoke-listed` ends the links that a file names, such as the output of `access outside --json`. The plan names
  each one, and needs its digest, or a person who types `revoke` and their number. A link that is gone already is left out, and
  the plan says so. One that cannot be revoked where the file names it stops the whole list before anything is sent. `spo`
  reads every link again before the first request, and each one after the last, and says which are still open.

**SharePoint groups.** These commands have worked on a live tenant, with people of the organisation and with a guest.

- A member of a group has all the access of the group, in the whole site collection. The plan shows what the
  group may do on the site itself, and says that it did not look at every library and file.
- The digest covers the name of the group and the names of its roles on the site. If a role is changed and keeps its
  name, or the roles cannot be read, `spo` does not notice a change. The plan says when they could not be read.
- `group member add` takes an address or a login name. For an address it reads, and writes nothing: the members of the
  group, the person of the site who signs in with the address, the people of the site who have it as their email, and
  SharePoint's search for people, which is a `POST` that changes nothing (Observed: nobody was added to the site by it).
  The plan shows the login name that will be sent and how it was found. Several, nobody, sources that do not agree, or
  an answer that cannot be read in full send nothing. Only if the search refuses the question (HTTP 400, 401 or 403)
  and the site named nobody does `spo` send the login name of whoever would sign in with the address. That is also so
  when the site could not be asked by email (HTTP 400): the address is then taken as a name to sign in with although
  it is not known whether the site knows it under another login name. The plan says which of the two it was, and
  SharePoint answers whether it knows that login name. A login name is sent as typed.
- If the address is only the email of somebody who is in the group already, under another login name, `spo` stops and
  shows the login name to give instead. `group member remove` looks only in the group.
- The digest covers who was found: the login name, the number that the site has for them, their name, their kind and
  how they were found. The address is looked up again just before the request.
- If the group shows the number of the person under another login name, their login name under another number, or
  both as another kind of principal, nothing is sent. After an addition that SharePoint accepted, that makes the check
  `different`, and so does an answer to the request itself that names another number or kind; after a request without
  a clear answer the check is `unverified`. After a removal it is `unverified` either way.
- `spo` reads the group and its rights again just before the request, and stops if they have changed. **A change in the moment
  after that is not noticed.**
- Somebody who is removed keeps the access that they have in any other way.
- The groups behind sharing links are refused.

**Permissions.** These commands have worked on a live tenant, on folders, files and a library.

- `access grant` and `access revoke` change one role of one person or SharePoint group. They refuse a target that
  follows the permissions of what holds it. **They never break inheritance on the way.**
- `access grant` looks an address up as `group member add` does. It refuses somebody whom the site does not know,
  because adding them would be a second change that no plan showed: it never calls `ensureuser`, and the error gives
  the `group member add` to use. The role goes to the number that the site has for the person. If what is given on the
  target, Limited Access included, shows that number under another login name, that login name under another number,
  or both as another kind, nothing is sent. After a write that SharePoint accepted, that makes the check `different`;
  after one without a clear answer, `unverified`.
- A person whose kind the site did not give is not called a group or a person in the plan of `access grant`: it says
  that this was not said.
- `access break-inheritance` starts with a copy of the permissions, so nobody gains or loses access. If who has access is not
  the same afterwards, it says so and exits 4.
- `access restore-inheritance` cannot be undone by a command. The plan lists the old permissions, who loses access and
  who gains it. Keep it.
- What is below the target and follows its permissions changes with it. What has permissions of its own keeps them
  (Observed, for a file and a folder).
- After each of them, who has which role there must be exactly what the plan says, or `spo` exits 4. That is about roles
  given directly, without Limited Access. It is not a list of everybody who can reach the target.
- The digest covers the permissions that the plan was made from, for a grant what the role allows, and for a SharePoint group that gains or loses a role which logins for everybody are in it. `spo` reads them again just before the
  request, and stops if they have changed. **A change in the moment after that is not noticed.**

**Sites and the tenant.** These commands have worked on a live tenant, for an app that signs in with a certificate.
A signed-in Global Administrator did the same, and so did somebody with only the role SharePoint Administrator (Observed).

- `admin site admin add` and `remove` change one administrator. SharePoint's newer interface can only replace them all, and
  drops everybody for a name that it does not know, so `spo` uses the older one, and looks afterwards whether anybody
  else has changed. The only administrator is never taken away.
- `admin site admin remove --gone` is for an administrator whose account was deleted or disabled. SharePoint's administration does not
  find such an account and refuses. This changes the entry that the site itself keeps, by its number, so whoever runs it has
  to be an administrator of the site. `spo` did it as an app and
  for a signed-in Global Administrator, for a group that was deleted (Observed). It cannot be undone while SharePoint does not find the account.
- `admin site set` sends only what you name. The plan has the command that gives the old values back. SharePoint accepts
  a storage limit and takes no notice of it while the tenant manages storage by itself; `spo` then exits 4.
- Four of its options are about sharing links: `--default-link-type`, `--default-link-permission` and
  `--default-link-existing-access` choose what people on the site are offered first when they share, and
  `--company-wide-links` says whether the site forbids links for everybody in the organisation. They go in the
  same request, with the same approval: the address of the site typed, or the digest. The plan shows each setting by
  the name that `admin site get --json` has for it, with the value that the site has and the new one, each as
  SharePoint's number with Microsoft's name in brackets, such as
  `defaultSharingLinkType: 0 (None: the default of the organisation) -> 2 (Internal: the organisation)`, and leaves out a setting that is so already. It warns in plain
  words: that new links will be for the organisation by default, or that people can no longer make links for
  everybody in the organisation. The warnings are about the site as the request would leave it, with all its
  settings together: a default link for the organisation in a site that forbids such links is named, whichever of
  the two the request sets, and so is a link to existing access that comes before a new default. `enabled` only
  stops the site forbidding such links, and the plan does not promise that people can then make them. What
  SharePoint did not send is called not known. Links for the organisation that exist were seen to stop
  working within a minute once they are disabled, for people without other access, and the plan says so. It says what is
  not known: whether those links work again when they are enabled, and what a site offers first when its default is a
  kind of link that it does not allow. `none` follows the tenant. SharePoint has a newer setting beside the default
  type and beside the default permission, which `spo` does not change; the plan shows what the site has there, and
  which of the two SharePoint follows is not known.
- The digest of such a plan covers what the site has for every setting for sharing links and for `sharing`, changed
  or not, because the warnings rest on them. If one of them is another when the request would go, nothing is sent.
- Afterwards each setting that was sent is compared with what SharePoint then reports. One that was accepted and is
  still reported as before is `different`, exit 4. For an app, SharePoint showed the new values at once (Observed):
  look with `admin site get` before you give the command again, and it sends nothing if the site is as asked by
  then. One that SharePoint then does not report, or reports in a form that cannot be read, is `unverified`, exit 4.
- A site that has 0 (Unknown) for `disableCompanyWideSharingLinks` cannot get that back: Microsoft says that the
  value cannot be set, and whether it means the same as `enabled` is not known. The plan warns that the change
  cannot be undone with `spo`, and offers no command for it.
- `admin site set-listed` sets `--company-wide-links` for up to 200 sites that a file names, under one plan. The plan has
  each site with its value, and each warning once with the sites that it is about. A site that is so already is left out,
  and so is one that has 0 (Unknown) when the value is `enabled`, because 0 does not say that it forbids such links. A
  site that cannot be changed stops the whole list before anything is sent. A person types `disable` or `enable` and the
  number of sites; `--yes` needs the digest, which covers for every site what it covers for one. Every site is read again
  before the first request, and each that a request went to after the last. It stops at the first that is not clearly
  accepted, and the report names those that nothing was sent for. Ctrl-C prints the same list beside the error, with `sent` as far as it is known. The report is also the way back: given to the command
  with the other value, it changes the sites that the run changed, or may have changed, and no others: a site that refused is not among them, and
  a site that has the address of another now stops it, because the report has the id of each. The links that
  people had may not work again.
- `admin site delete` deletes the site with everything in it. SharePoint keeps it for 93 days, and `spo` looks whether it is
  among the deleted sites. The digest covers when something in the site was last changed. If somebody works in it
  after you read the plan, the command stops.
- It refuses a site that belongs to a Microsoft 365 group or a team, because the group has a mailbox, a calendar and
  people besides. It also refuses hubs, locked sites, OneDrive sites and the root site.
- `admin deleted-site restore` does not bring a group back. If the site had one, it shows the group's id, and says that it
  did not look whether the group is there.
- `admin site create` stops if a site or a deleted site has the address. SharePoint gives the site that is there, and
  calls it made, when an address is taken. So `spo` compares the title, the kind, the owner and the language afterwards. **Somebody who makes a site
  with the same ones in the moment before is not noticed.**
- `admin settings set` changes the settings that Microsoft documents for Graph, apart from `idleSessionSignOut`. A list is
  replaced as a whole.
- `admin app-grant add` gives an app that may use only selected sites a role on one. The app then works there without a
  person. The name is what you type, and nothing checks it: the id is what counts.
- `admin version-report start` makes one new CSV file and deletes nothing. SharePoint refuses a file that is there. Deleting
  the file stops the work on it (Docs).
- **`admin version-trim start` deletes for good.** Old versions go to no recycle bin, and nobody can bring them back. It takes a
  rule that you must name, works in one site or one library, and never on the whole tenant. The current version of a file always
  stays. `spo` does not know before how many versions go: `admin version-report` can estimate it, and the count in the plan can be old.
  The approval is for the library with the address in the plan, and ends if the site gets or loses a lock or a hold. SharePoint works in the background, and `cancel` stops only what is not deleted yet.
- **`admin version-limit set` can make SharePoint delete for good later.** With a lower limit, each save of a file deletes about 20
  of its old versions beyond the limit, and they go to no recycle bin (Observed). The limit can be put back, with the command in
  the plan, unless the library had none; the versions cannot. It changes one library. Its limit for drafts stays, except with
  `--automatic`, and so do its limits for some types of files. The approval is for the library with the address in the plan.
- None of these requests can name a version, so `spo` reads what the plan was made from again just before it sends one, and
  stops if it has changed. **A change in the moment after that is not noticed.**

**Renaming, moving and copying.** These work on one file, and the folder it goes to must exist.

- A rename or a move names the version in the plan, and SharePoint refuses it if the file has changed. A copy
  cannot name one, so `spo` reads the file again just before it sends the request, and a plan approved with
  `--expect-digest` is for that version alone.
- `spo` looks whether the new name is free when it makes the plan, and again just before it sends the
  request. **What SharePoint does with a rename or a move if the name is taken in the moment after that is not
  documented.** A copy is told to fail.
- `spo` also finds the folder in the plan again by its path, and stops if the path leads to another folder.
- **A move can change who can open the file.** The plan says so, but does not list the people.
- A copy holds only the latest version. The earlier versions, permissions of the file's own and the values in
  the library's columns may not come with it.
- SharePoint makes a copy in its own time. `spo` waits up to five minutes and only reads meanwhile. It then
  looks at the copy, and whether the original is still in its place. If it stops waiting, **the copy may
  still appear**. The address that tells how far it is counts as a secret, must be on one of the tenant's own
  hosts, and gets no token. Without a usable one, `spo` looks in the new place instead.
  It then takes a file with that name, size and hash for the copy, although somebody else could have put the
  same file there.

An upload goes in parts, to an address that SharePoint opens for it. That address is a secret, must be on
one of the tenant's own hosts, and gets no token.

- Nothing changes before the last part arrives. An upload that stops earlier is cancelled, and never
  leaves an empty or partial file. If it stops while the address is being asked for, or cannot be
  cancelled, SharePoint drops it when it expires.
- A part without a clear answer is sent again only after `spo` has asked what is still expected.
- Each part of the local file must still be what the plan was made from, or it is not sent.
- `--replace` adds a version to the file in the plan. SharePoint checks its version when the upload starts,
  and `spo` looks again just before the last part. **A change in the moment after that may be
  overwritten.** It then stays in the version history, if the library keeps one.

Every request that `spo` can send to Graph or SharePoint is listed in `src/routes.rs`, apart from the
three to an upload address (send a part, ask, cancel) and the one to the status address of a copy, which are in `src/http.rs`. Reads are `GET`s
and have a type of their own, so a command that reads cannot send a change. Five reads have to be
`POST`s: Microsoft Graph's search, and on the `-admin` host the list of sites, the list of deleted sites, and
the properties and the administrators of a site. They have a type of their own as well, which makes their body, so nothing else can be sent that
way. Microsoft does not document the four on the `-admin` host. That they change nothing is what their
names and the service's own description say, and for a site's properties and administrators two other
clients as well. `tests/routes.rs` holds the
same lists and fails if they differ. Only `src/http.rs` sends HTTP, and a test searches the source for
anything else that does.

Two reads have side effects that you may care about. **A download can appear in the audit log** and
in a file's activity, as it would from a browser. **Opening many files or sites counts towards
throttling limits** that your other tools share.

## What `verified` means after a removal

For `link revoke`, `spo` asks for the one link by its id, and only a 404 counts as gone.

Four other commands do the same. The lists that they read afterwards have no total: SharePoint and Microsoft Graph
send them to an end and do not say how many entries there are, so what such a list lacks is not known to be gone. After a
removal that the list no longer shows, `spo` asks for the one thing that was removed:

| Command | What it asks for | It is gone when |
|---|---|---|
| `group member remove` | the member, by their number in the group | the answer is a 404 with the code `-1, Microsoft.SharePoint.Client.ResourceNotFoundException` |
| `access revoke` | what the person or group was given there, alone | the answer is a 404 with the code `-1, System.ArgumentException`, or has their other roles and not this one |
| `admin app-grant remove` | the permission, by its id | Microsoft Graph answers 404 with the code `itemNotFound` |
| `admin site admin remove --gone` | the entry of the site that was changed | it says that they are no administrator, or the answer is a 404 with the code of the first row |
| `admin site admin remove` | whoever has the login name among the people of the site | the site shows them, and says that they are no administrator; or it was yourself, and the site shuts you out (below) |

Those codes are what a tenant made for tests answered an app on 30 December 2026 (`docs/api-notes.md`). They are
compared whole, number and name, never by the words beside them. **A 404 with any other code does not count:** it may
be about something else, such as a file that somebody moved in that moment. `-2130575338, System.ArgumentException`,
which a row that is not there gets, is such a code.

For `access revoke`, an answer that has the role says that it is still there, also when SharePoint sent only a part of
the roles. Only an answer with all of them shows that the role is not among them.

The result is `verified` only then, or when the question was refused or failed and the list did come with a total that
is the number of different entries in it. **Such a total does not outweigh an answer that came and does not fit:** one
about somebody else, one that is a part, one with the same role twice, one that contradicts itself, or a success whose
body could not be read. "Refused or failed" means a status of refusal, or that no token was to be had. A connection that broke does not count: it may have broken in the middle of a success. The two reads then disagree about what is
there, so the result is `unverified`. If the one thing is still there, the result is `different`. If the question is refused, fails or is answered in
any other way, the result is `unverified` and the exit code 4: the request was accepted, and nothing shows that it
worked. The reason says so, and names the status and the code that came. Look with `group members`, `access show`,
`admin site admins` or `admin app-grant list`, and do not repeat the command before you have.

After a request that got no clear answer, such as a timeout or a 503, the same question is asked, because asking
changes nothing. The result is then `unverified` whatever it shows: if the thing is gone, this request may have done
it, or somebody else.

`--json` has `removal` in `results.result`: `asked` is `notFound`, `without`, `shutOut`, `there` or `unknown`; `status` and `code`
are those of a refusal; `listHadTotal` says whether the list had a total that agrees; and `proof` is `asked`, `total` or
`null`. `--verbose` has the same in one line.

Three things to know:

- **`admin site admin remove` asks the site itself**, on the tenant's host, because the administration has no address for
  one administrator. A site does not answer somebody who may not open it. So when a tenant administrator takes
  somebody away from a site that they cannot open, the result is `unverified`,
  although the administration no longer lists the person.
  When you take **yourself** away, `spo` asks the site who you are just before the request too. If it called you an
  administrator then, and afterwards refuses the question with 403 and the code
  `-2147024891, System.UnauthorizedAccessException`, the result is `verified`: a site does not refuse its own administrators
  (Derived), and the administration's list lacks you as well. Any other code, or no such answer before, leaves it `unverified`. Something else
  that shuts out administrators too and begins in those seconds would be taken for it. An app with full control of every site gets an answer.
- **These answers were seen for an app, and for a person who is a tenant administrator** except those of `access revoke`
  and `admin site admin remove --gone`. Microsoft documents the read of one permission of a site for apps only; a person
  was answered all the same. If a tenant answers otherwise than
  above, the result is `unverified`, and `code` shows what came.
- **The code does not say what was not found.** If the site, or the file, folder or row, went away between the list and
  the question, SharePoint might answer with the same code, and `spo` would take the thing for gone. It was seen to
  answer another code for a group that is gone, and was not tried for the others. `spo` asks only after the list of
  the same group, object or site answered, a moment before.

`admin app-grant add` looks for an earlier role of the app in the same list without a total, and Graph documents no way
to ask for the roles of one app. Its plan warns that a role may have been left out, and that the app would then have
two.

`access restore-inheritance` takes away every permission that the target has of its own, whether SharePoint listed it
or not. Its plan lists who loses and who gains. Without a total it says "nobody who was listed", not "nobody", and
warns that a permission that was not listed is lost as well.

## It never gives access without being asked

- A sharing link that has to be accepted first is reported and left alone. Accepting one can grant
  lasting access, so `spo` never sends the header that does it.
- An administrator without access to a site is told so. `spo` gives nobody access on the way to something else:
  only the commands named above do, with a plan and an approval.

## Where secrets go

- Access and refresh tokens are kept in the system's credential store and nowhere else.
- A token goes only to the host it was issued for. Hosts come from your tenant's name, never from
  an answer. Redirects are not followed, except for a download, which must lead to one of the
  tenant's own hosts and is followed without a token.
- For an app, `spo` keeps the path of its certificate file, never the key. The file is yours to protect.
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
that people in the tenant could have written. The message of an error is marked as a whole, because it
can quote them. The results of the `auth` commands, which show your own account, are not marked.
