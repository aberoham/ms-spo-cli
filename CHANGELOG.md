# Changelog

## v0.3.0 - 2026-12-30

- **`admin site set-listed <file> --company-wide-links disabled` forbids links for everybody in the organisation on up to 200
  sites under one plan**, or allows them again with `enabled`. The file has an address on each line, or is the output of
  `admin site list --json`. What the command prints with `--json` is the way back: given to it with the other value, it
  changes the sites that the run changed, or may have changed if an answer was not clear, and no others. Ctrl-C
  prints it too, as far as the run got. You type `disable` or `enable` and the number of sites, or give the digest of the
  plan.
- **`access outside --include-organization` finds links that 0.2.0 missed.** It asked Microsoft Graph at an address that leaves out
  the main link of a file or folder. It asks at another one now, and shows every link for the organisation or for anyone that
  Graph names there, also one that SharePoint has no group for. An item without any other link is still not asked about, so
  `complete` is `null` with this option, and the note says why.
- The same command shows a link for the organisation that a file has from a folder above, unless the report has the
  folder's own, and leaves out a link that has expired, unless SharePoint itself still has an entry for
  anyone. The link of a folder has `fromAbove` in `--json`, and `link revoke-listed` leaves
  it out, with a warning that says where it was shown. So it does for a link on a whole library.
- It no longer asks Graph about links on lists and rows, which it always refuses. They are in `linksNotChecked`
  as before, and one line tells of all of them.
- The plan of `admin site set --company-wide-links disabled` says that links for the organisation that exist were seen to
  stop working within a minute, and that it is not known whether they work again afterwards. It said that nothing was known.

## v0.2.0 - 2026-12-30

- **Versions are plain numbers from here on:** 0.2.0 follows 0.1.0-rc.24, and there was no 0.1.0. It is not a promise that
  nothing changes: until 1.0, a release can change a command, an option or the JSON, and this file says so. A release is no
  longer marked as a pre-release on GitHub, and the Homebrew tap takes it by itself.
- **`access outside --include-organization` finds links for the whole organisation whose kind does not say so.** SharePoint calls
  a link `Flexible` when it is for named people, but some links for everybody in the organisation have that name too, and the
  command left those out without a word. It now asks Microsoft Graph about each item with such a link: one request for an item.
  A link that Graph does not tell about is in the new `linksNotChecked` of `--json`, with the reason, and the command ends with
  exit code 4. `linksNotChecked` is `null` without the option, because then nobody asked. This needs `Files.Read.All` or more
  for Graph, which every access level of `spo` asks for; `spo doctor` and `--help` name it as optional.
  With `--wrap-untrusted`, `why` is marked too, because it can hold Microsoft Graph's words.
- **Changed wording, also in `--json`: a `Flexible` link is no longer said to be for named people alone.** `audience` of
  `link made` was "the people it names" and is "the people it names, or more: its kind does not tell". The `type` of such a link
  in `access show` was "link for specific people" and is "link for specific people, or for more".
- **`admin site admin remove --me` ends `verified`, exit code 0, when the site shuts you out afterwards.** It worked before too,
  and ended `unverified`, because a site does not answer an account that may not open it. The site is now asked about you just
  before the request as well. If it called you an administrator then and afterwards refuses you with the code for "no access",
  that shows that you are none any more: `removal.asked` in `--json` is `shutOut`. In every other case the result stays
  `unverified`, and the reason now says when a refusal is to be expected and how to look. It is one more request, and only when
  you take yourself away. `signedInAccount` is `true` also when you name your own address instead of `--me`.
- `item list --filter` on a long list says once, and not before it knows, what to do about the filter. The line printed when the
  windows of ID start no longer advises an index "if it has none"; the advice comes when those windows were answered. If they are
  refused, the columns are read and the message goes by them, as before.
- `spo link made` and `spo doctor --site` say that a member of a site, who is no administrator of it, has read the list of
  users and groups that `link made` uses. That was seen on one site, so `doctor` still says `unknown` for a sign-in
  without full control of the site.

## v0.1.0-rc.24 - 2026-12-30

- **`spo link made <site>` shows when each sharing link of a site was made, and by whom,** as far as the site tells. SharePoint
  keeps a group for each sharing link, and the site's list of users and groups has a row for each group, with a date and an
  author. The command reads those rows: the item's id, the kind of link and who can use it, the link's id, `created` and
  `madeBy`. It is not an audit log. That the date and the author of the row are those of the link has not been compared with
  one; a revoked link has no row; and "System Account" means that SharePoint named no person, which `madeBy.namesAPerson`
  says as `false`. `--with-paths` asks where each item is, with one or two more requests for each. A name that is not in the
  form of a link's group is shown as it came, with exit code 4. Nothing counts the rows, so `complete` is `null`. It
  has worked on a tenant made for tests as an app with full control, and an administrator of a site read the same rows with
  `item list`. Whether a member or a visitor of a site may read that list is not known: a 403 says so, and `spo doctor --site`
  says `unknown` for `link made` unless the sign-in has full control of the site.
- `access outside` and `link list` say in their notes that `spo link made` shows when the links were made and by whom, and
  `spo access --help` lists it.
- With `--wrap-untrusted`, `linkKind` is marked too.
- **`item list --filter` no longer advises an index for a column that has one.** On a long list, a filter on
  `Modified`, which had an index, matched more than 5,000 rows: SharePoint refused it whole and within every window
  of IDs, and `spo` said to give `Modified` an index. When the smallest window of IDs is refused, `spo` now reads the
  columns of the list, once, and says what they say: a column with an index most likely needs a narrower filter,
  one without needs an index, and one that SharePoint says nothing about gets "if it has none". The line printed when the
  windows of ID start says "if it has none" too, because nothing is known then.
- A filter that is one comparison with `ge`, `gt`, `lt` or `le`, or two of them joined by `and`, on one indexed
  column of dates or numbers is then read in windows of that column, if no row was printed yet. The range of the
  filter is cut in two, and each window that SharePoint refuses in two again, down to one second or one whole
  number, with at most 20,000 windows; no request is sent twice. If the smallest window is refused, the read ends
  with exit 4 and what was read. A row that comes in two windows is printed once and is a reason for exit 4. That
  SharePoint answers such a window is an assumption, not yet seen on a tenant; every other filter is left as it is.
- With `--filter`, `outcome.read` of `item list --json` and `--jsonl` says how the rows were read: `whole`,
  `windows of ID` or `windows of the column <name>`. `--verbose` says it on stderr.
- `list fields` shows `always` under INDEXED for `ID`, where it said `no`: SharePoint answers `false` for it, though
  a filter on ID can always use an index. `--json` keeps `indexed` as SharePoint sent it and has a new `key`, which
  is `true` for `ID` alone. The help says what INDEXED means for a filter on a long list.
- The general text of `ListViewThreshold` says that a filter on an indexed column or on ID that matches fewer rows
  is usually answered, where it said only to filter on one.

- **Recorded as a person:** the five removals that waited for a signed build. A tenant administrator gets the same answers as an app
  when the member, the administrator or the permission that was removed is asked for, and a site that the administrator may not
  open refuses the question, which ends `unverified`.
From the first use of 0.1.0-rc.22 at work. Everything worked; this is what read wrong.

- **`group member add` and `access grant --person` say what an address stands for when it is no person.** The address
  of a mail-enabled security group was refused with "is not a user but: FormsRole", which is the word of SharePoint's
  search for people. The refusal now says "a security group" or "a Microsoft 365 group" where the login name or the
  search says so, and otherwise "a group or role, which SharePoint's search calls FormsRole". `--verbose` has the word
  as it came. The login name to give is in the message as before.
- **Changed in `--json`: two refusals have codes of their own.** Both ended with `CommandFailed`. When neither the site
  nor the search knows anybody by the address, the code is `PersonNotFound`, with `status` 0. When the address stands
  for something that is no person, it is the new `NotAPerson`. Exit codes are as before. Several matches, and an answer
  that does not settle on anybody, are still `CommandFailed`.
- `--verbose` and `--trace` show the value of `$orderby` when it is only names of columns with `asc` or `desc`. It was
  `REDACTED`. Anything else under that key still is.
- **Changed wording, also in `--json`: one name for a link for the organisation.** `link create` said "anyone signed in
  to your organisation who has the link" and `link revoke` "anyone in the organization". All plans and tables now have
  the first. Two values that a script may match on changed in their spelling only, and stay short: `audience` in
  `access outside --json` was "the organization, with the link" and is "the organisation, with the link" (the table
  has the sentence), and the `type` of such a link among the principals of `access show` and `access outside` was
  "link for the organization" and is "link for the organisation". `--scope organization`,
  `--include-organization` and `scope` in the JSON of a link are Microsoft's words and stay.
- The plan of `link revoke` shows the item as an address, encoded, as the other plans do. It showed a path.
- **The plan of `link revoke` names each person once.** Microsoft Graph named each guest of a link twice, with a login
  name and without, and the plan had two lines for each. Two entries are one person when they have the same id in the
  directory, or else the same address, and nothing that both have differs; otherwise they stay two. For a person, what
  holds for several people is said once, with their names below it. `--json` keeps one line for each.
- The plans of `link revoke` and `link revoke-listed` say that the address of the link stops working for everybody,
  also for those who keep access in another way, and to send them the address of the file itself (seen in a browser,
  on one tenant, for a link for the organisation).
- `doctor --site` names, in the line `your permissions`, the permissions that the account lacks on the site when they
  are five or fewer, as `access mine` does. On most sites that is `AddAndCustomizePages`, which a site without custom
  scripts takes from everybody, and the line says so. Its status stays `have`: this is no fault.
- `access show --include-limited`: when somebody is shown with only Limited Access and a security group or Microsoft
  365 group is shown too, the note says that they may have access through such a group, and that `access people`
  shows who is inside. It does not say that they have it.
- `admin site get` shows the site's defaults for sharing links, from the answer that it already read: in `--json` as
  `sharingDefaults`, each number as SharePoint sent it, with `names` for the two whose numbers have known names. The
  results of `admin site create` and `admin site set` show a site in the same way, and have it too.
- **`admin site set` sets what a site offers when people share.** `--default-link-type none|people|organization|anyone`
  and `--default-link-permission none|view|edit` choose the link that the sharing window has selected, where `none`
  follows the tenant. `--default-link-existing-access on|off` puts a link for people who have access already first.
  `--company-wide-links enabled|disabled` says whether the site forbids links for everybody in the organisation. They go the way of the other options: one request, approved with the address of the site or the digest. The
  plan shows each setting with the value that the site has and the new one, as SharePoint's number with Microsoft's name for it, and says what
  the change means for people on the site and what is not known, such as whether links for the organisation that
  exist go on working. Afterwards each setting is compared with what SharePoint reports: one that is still as before
  is `different`, exit 4. With `--json`, `sharingDefaults` in `results.result.before` and `.after` has them. The newer settings
  `DefaultShareLinkScope` and `DefaultShareLinkRole` are shown and not set. A setting that
  SharePoint does not report afterwards is `unverified`. A change from 0 (Unknown) for links for the organisation
  cannot be undone, and the plan says so. The digest covers all of the site's settings for sharing links and its
  `sharing`, so a plan is refused when one of them changed after it was made. For an app, on a tenant made for
  tests, SharePoint took the settings together and showed them at once; what the sharing window then offers has
  not been looked at.

## v0.1.0-rc.23 - 2026-12-30

- **A group whose name Microsoft Graph keeps back is no longer called `read`.** To a sign-in that holds
  `GroupMember.ReadBasic.All` and no permission for the group itself, Graph answered 200 with the name and
  `visibility` both `null`, for a Microsoft 365 group that has a name. `spo` took that `null` for "hides nobody", as
  it is for a security group. It now does so only when the same answer names the group. Otherwise the group is
  `maybe incomplete`, `access outside` keeps it among the groups not looked into, and a plan of `link revoke` or
  `access revoke` says "not known". The reason says that Microsoft Graph did not send the group's name or whether it
  hides its members, and that Microsoft documents `GroupMember.Read.All` or `Group.Read.All` for reading the group.
- A group in `--json` has `directoryNameSent`: `false` when Graph sent no name, `true` beside `directoryName`, and
  `null` when the group itself was not asked or did not answer. `directoryName` alone was `null` both for a name that
  was not sent and for a group that could not be asked.
- What a group answered for itself is kept when the list of its members or owners is then refused: `directoryName`
  and `directoryNameSent` are there, and a refusal for a group that said it hides nobody is no longer put down to
  hidden members.
- The owners of a Microsoft 365 group were read by a sign-in without `GroupMember.Read.All`, which Microsoft documents
  as the least for them. So `spo doctor` no longer says that they "may need" it: it says that the token does not name
  it, that owners are asked for all the same and that they have been read without it. `directoryLookup.ownerPermission`
  is `not named by the token, owners are asked for all the same` for such a token, where it said `not held`. Only a
  refusal names the permission. Wherever the members of a group are asked for, the owners of one are asked for too,
  each group for itself: a refusal of the owners of one group no longer keeps `spo` from asking for those of the next.
- A group of the directory that was read and has nobody in it shows as "read, nobody in it" above the table of
  `access people` and `access outside`, where it said "0 people, 0 of them guests". One that holds only devices, apps
  or contacts shows as "read, no people in it", with how many other members it has. `--json` is unchanged: `state` is
  `read`, `people` is 0, and `otherMembers` counts the rest.
- `access broken` and `access outside` no longer say that rows are missing "probably because this account may not see
  them". They say which lists count more rows than SharePoint sent, with both numbers, and that the cause is not
  known. Rows that the account may not see are named as one thing that does this, and not for a sign-in that
  SharePoint treats as an administrator of the site: a list has been seen to count more than it sends to one.
- The note that a list "sent its list to the end and gives no total to compare" is printed beside a table only with
  `--verbose`. It came with nearly every answer of `group members`, `access show`, `link list`, `file versions` and
  the other commands that read such a list, and read like a warning. `--json` is unchanged: `outcome.complete` is
  `null` and `outcome.note` has the sentence. `--json --results-only` still prints it on stderr, and every other note
  and every reason is printed as before.
- The note of `access show` and of `site admins` points to `spo access people <site>` when a security group or
  Microsoft 365 group of the directory is among what they show.
- `list fields` shows which columns have an index: a column INDEXED in the table and `indexed` in JSON, `null` when
  SharePoint does not say. A filter on a long list depends on it, and the help of `list fields` and `item list` says how.
  The request asks for `Indexed` as well.
- `spo access --help` and the manual page have a table of which command answers "who can get in?": `access show`,
  `access people`, `access outside`, `access mine`, `group members`, `site admins` and `admin site admins`.
- The help of `access show`, `access outside` and `access people` says who may run them: the account must be allowed
  to see permissions on the site, the app must have been granted full control, and the access level of the sign-in is
  neither of the two.
- `spo access people --help` has a table of the states of a group of the directory with the exit code of each, and
  the manual page has it under OUTPUT with `complete` true, false and null and `limited`.
- `spo --help` and the manual page show where the digest for `--expect-digest` comes from, with an example, and say
  which commands take the path of a library and which its title.
- The manual page no longer says that there are no bulk writes and no permanent deletion: it names
  `link revoke-listed`, `recycle-bin empty` and `admin version-trim start`. It gives `correlationId` and
  `retryAfterSeconds` of an error in JSON, explains `complete: null`, says which changes `--yes` alone does not
  approve, and no longer says that there is no command to add an administrator to a site.
- **A removal is `verified` only when the one thing that was removed was asked for and found gone.**
  `group member remove`, `access revoke`, `admin site admin remove` and `admin app-grant remove` said `verified` when
  the service accepted the request and the member, role, administrator or permission was not in the list read
  afterwards. Those lists have no total, so that proved nothing. Now each command asks for the one member, for what
  the one person or group was given, for the person at the site, or for the permission by its id. Only a 404 with the
  code that was seen for that question, or an answer that has them without what was taken away, is `verified`; a
  list with a total that is the number of different entries in it is too. If it is
  still there the check is `different`. If the question is refused, fails or gets an answer that is not known, the
  check is `unverified` and **the exit code 4, where it was 0**. `removal` in `results.result` of `--json`, and a line
  of `--verbose`, show which answer came.
- What SharePoint and Microsoft Graph answer about something that is gone was seen for an app, and not yet for a
  person. Expect `unverified` where a tenant answers with another status or code, after `admin app-grant remove` by a
  person if Microsoft Graph refuses them the read that it documents for apps, and after `admin site admin remove`
  whenever the site does not answer the account that is signed in: after `--me`, and for a tenant administrator who
  may not open the site.
- A count that a list carries shows that the list is whole only when it is the number of different entries that
  came. A count below what came no longer makes a list `complete: true`: it is `null`, and `--verbose` says so.
  `admin site admins` follows the same rule, where any count was enough.
- The plan of `admin app-grant add` warns that a role of the app may have been left out of a list that Microsoft Graph
  sent without a total, and that the app would then have two. Whether the list had a total is a part of what an
  approval is for.
- `admin app-grant` says "Microsoft Graph accepted the request" where it said "SharePoint".

## v0.1.0-rc.22 - 2026-12-30

- A list is called complete only when something shows that it is. `group members`, `site admins`, `access show`,
  `access outside`, `list fields`, `link list`, `file versions`, `site list`, `admin site admins`,
  `admin app-grant list`, an `item list` with `--filter` and a `file list` of a folder that Microsoft Graph does not
  count now print `complete: null`, where they said `true` whenever the last page had no link to the next. A note says
  that the list was sent to its end and that no total is there to compare. The exit code stays 0. An answer that
  carries a count of its own is compared as before, and is then `true` or `false`. `group list`, `list list` and
  `recycle-bin list` stay `true`: SharePoint was seen to send them at once.
- `outcome.note` holds both a command's own note and the reason for `complete: null`, one sentence after the other.
  The what-if of a version trim printed only the first of them.
- The plans of `group member add` and `remove`, `admin site admin add` and `remove` and `admin app-grant add` and
  `remove` say how many members, administrators or apps were listed, not how many there are. The plan of
  `access restore-inheritance` warns that who loses and who gains is what SharePoint listed, with no total to compare,
  and that a permission that was not listed is lost as well. It says "nobody who was listed loses a role" where it
  said "nobody loses a role". An approval made from a list with a total does not hold when the list that is read
  again has none.
- `admin storage` prints `complete: null` unless SharePoint counted the regions that it sent, and `search` does when
  Microsoft Graph says that there is no more without ever giving a total.
- `access outside` is `complete: null` when any list that it read had no total, not only those of the site itself.
- An entry of a list that holds a collection of its own, such as the roles of somebody or what was given on a row, can
  say that the collection was cut short. Every list now notices that and exits 4, `access restore-inheritance` and the
  other writes that need a whole list send nothing, and the link to the rest is not followed.
- When the pages of a list give different counts, the highest one is compared, not the first. A count that is reached
  only because an entry came twice no longer makes a list `complete: true`: it is `null`, and `--verbose` says so.
- **`--yes` alone no longer approves a change for a login that stands for everybody.** `access grant` and `access
  revoke` for "Everyone", "Everyone except external users" or an older claim for all users, `access
  restore-inheritance` when such a login gains or loses a role by it, and `group member add` and `remove` for such a
  login now end with exit 3 and `DigestRequired`, and send nothing, unless `--expect-digest` names the plan. At the
  prompt you type the address of the target, or of the site for a group. A script that did this with `--yes` has to
  pass the digest of the `--dry-run` plan.
- **The same holds for a SharePoint group that such a login is in.** `access grant` and `access revoke` with
  `--group`, and `access restore-inheritance` when a SharePoint group gains or loses a role by it, now read the
  members of that group for the plan, with one more request for each group. If "Everyone" or another of these logins
  is a member, or if the members could not be read whole, the plan says so in `warnings` and `--yes` alone ends with
  exit 3 and `DigestRequired`.
- `access show` no longer makes one entry of a SharePoint group and a claim that have the same login name. They are
  told apart by id and kind as well.
- The digest of a plan now covers that it affects everyone, and for the `access` commands what was read about the
  members of a group that gains or loses a role; they are read again before the request. A digest from an earlier
  version for `admin site set`, `admin site delete`, `admin settings set`, `link revoke-listed`, the version
  commands, `recycle-bin empty` or a claim's role no longer matches: take a new one with `--dry-run`.
- `group member add` no longer says "nothing was sent: nothing was sent" when the search for people answers in an
  unknown form.

- `access mine`, `site get` and `doctor --site` say why `everyKnownPermission` is `false`: `permissions.missing` names
  the permissions that `spo` knows and the mask lacks, and `permissions.unnamed` has the numbers of the kinds that the
  mask holds and `spo` has no name for. An administrator of a site that does not allow custom scripts lacks exactly
  `AddAndCustomizePages`; `access mine` prints that as a line "Not held". Nothing was wrong with the comparison.

- "Everyone" is no longer called "everyone, guests included". Whether a guest counts is the tenant's setting
  `ShowEveryoneClaim`, which `access show`, `access outside` and the plans that warn of such a login do not read: they
  now say "everyone in the organisation; whether guests are included depends on a tenant setting that was not read
  (ShowEveryoneClaim)". In `--json` the `type` of such a principal is `everyone`, the `audience` in `access outside` is
  `everyone; guests if the tenant says so`, and both have an object `everyone` with `claim`, `guestsIncluded` (`null`
  when not known), `setting`, `settingRead`, `settingValue` and `says`; it is `null` for anybody else. A script that
  compared either text has to change. `spo admin settings get --all` shows the setting.
- The older claims `c:0!.s|windows` ("All Users (windows)") and `c:0!.s|forms:membership` are known, and no longer
  shown as a plain security group. `spo` says that such a claim "probably stands for everyone in the organisation (not
  confirmed)". Their setting is `ShowAllUsersClaim`. `access outside` lists a role given to
  them. When `link revoke` or `access revoke` says who keeps access, such a role makes it "not known".

- An error in `--json` has the field `correlationId`: the id that Graph or SharePoint gave the answer which the error
  is about. It is still in `message`. The field is absent when no id came, as `retryAfterSeconds` is absent without a
  wait, and for an error that is not about an answer of theirs. A refusal of the older client protocol (HTTP 200 with
  `ErrorInfo`), which had no id before, has the one from `TraceCorrelationId`, in the message as well.
- `spo access people <site>` lists the people who get into a site through a security group or a Microsoft 365 group
  of the directory: name, address, guest or member, account enabled or disabled, through which group, and what the
  group was given. It follows groups inside groups five levels down, and reads the owners where SharePoint gave access
  to them alone. It asks Microsoft Graph, which takes two read-only permissions that an administrator consents to for
  the app: `GroupMember.ReadBasic.All`, and `User.Read.All` for guest and enabled. Neither is asked for at sign-in,
  so nothing changes for a sign-in without them: every group then shows as "not known" with the permission named,
  and the exit code is 0.
- With those permissions, `access outside` shows and counts the guests inside such groups, and the plans of
  `link revoke` and `access revoke` look inside before they say whether somebody keeps access. Without them the
  note and the plan name the permission that would tell.
- A group that Microsoft Graph answers "not found" for reads "group not found in the directory, or hidden from this
  account", not empty and not deleted. A group that hides its members, has more than 5000, or has groups more than
  five levels deep is `incomplete`, exit code 4. One that does not say whether it hides anybody, or whose people came
  as ids without a name, or whose list came without a count from Microsoft Graph or with somebody in it twice, is
  `maybe incomplete`: the result is not called complete, and the exit code stays 0. Where
  nobody was named and somebody may be hidden, the number of people is `null`, not 0.
- A plan says "no other way in" about such a group only of somebody whose id in the directory it knows, which a link
  gives. `access revoke` does not know it: a group with people in it, none of whom signs in by the name that
  SharePoint has, leaves the line "not known" there.
- `access people --json` names a person as `ms-entra-cli` does: `displayName`, `id`, `mail`, `userPrincipalName`,
  `type`, `membership`, `userType`, `accountEnabled`, `externalUserState`. `--wrap-untrusted` wraps the names that
  come from the directory.
- `spo doctor` has a line "look inside directory groups": `have`, `missing` or `unknown`, from the token, with the
  permission that it holds.
- `--verbose` shows `$count=true` in an address and no longer `REDACTED` for it.
- It has worked as an app on a test tenant, for a security group with another inside. As a person, and for a
  Microsoft 365 group, its owners, a hidden and a deleted group, it has not been tried: `docs/api-notes.md` says what
  is documented and what is assumed.

## v0.1.0-rc.21 - 2026-12-30

- `group member add` and `access grant` take a guest whom SharePoint's search for people finds: 0.1.0-rc.20 refused
  them as "not a user", because the search calls a guest `GUEST_USER`. An older guest, whose login name holds
  `urn:spo:guest#` and their address, is found by their own address as well. The plan says that it is a guest when the search says so, too.
- A refusal of `group member add` for an address that nobody was found by no longer says "nothing was sent" twice.
- The recordings of `groups` and `guest` hold the lookup of an address now, recorded as a person: a guest named by their
  own address is found, added to a group and verified.

## v0.1.0-rc.20 - 2026-12-30

- `group member add` and `access grant` look up whose address it is before they plan, with reads only: whoever signs in
  with it on the site, then whoever has it as their email there, then SharePoint's search for people. A guest is found by
  their own address, and somebody by an email that is not what they sign in with. The plan shows the login name that was
  found, says how it was found, and says when it is a guest. A login name is sent as typed.
- Nobody is guessed. Several people, nobody, sources that do not agree, or an answer that `spo` cannot read in full send
  nothing, and the error names whoever was found so that their login name can be given. `access grant` still adds nobody
  to a site: for somebody whom the site does not know it gives the `group member add` to use. One case is left as it
  was: if SharePoint refuses the question to its search for people (HTTP 400, 401 or 403) and the site knows nobody by
  the address, or cannot be asked by email (400) and so does not say, `group member add` takes the address as a name to
  sign in with. Whether the site knows it is then not known, and the plan says so.
- Both commands look the address up again just before the write. A number, a login name or a kind that the group or the
  permissions give to somebody else stops them. After a write that SharePoint accepted it makes the check `different`,
  for `group member add` also when the answer to the write itself gives another number or kind; when that answer
  gives another login name, after a write without a clear answer, and for `group member remove`, the check is
  `unverified`. In a plan of `access grant`, a principal whose kind SharePoint
  did not give is no longer called a group.

- A site's libraries are listed by their paths, with the title besides: `Documents` is the title of the library at
  `Shared Documents`. A path that names a library by its title gets, besides the answer, the path of the library with
  that title.
- When Graph refuses an address and SharePoint shows nothing at that path, the answer is "missing or hidden" (404) and no
  longer "access denied" with causes that do not fit. A refusal in a site that answered no longer suggests
  `admin site admin add --me`, a lock or Conditional Access.
- `doctor` shows each token's permissions for its own API, without the resource; `--json` has the new `permissions`, and
  `scopes` is unchanged. `doctor` and the causes of a refusal no longer take a Graph permission name that the sign-in
  service repeats in a SharePoint token for a permission of SharePoint. `doctor` without `--site` puts the commands that
  depend on a site on one line; `--json` still has each.
- A list can be named by its path, such as `Lists/Tasks`, when no list has that as its title and SharePoint says that the
  list's root folder is at that path. A list that is not found gets a message that says how lists are named, and
  `item list` says where the column names are when SharePoint refuses a filter or a column without saying why.
- The help says what `file`, `folder`, `recycle-bin`, `group`, `link` and `access` do now.
- `item list --jsonl` prints each row as its page arrives, so a list of any size is read without holding it in memory.
  `item list` no longer stops after 500 pages: the ceiling is the largest list that SharePoint allows.
- A `--filter` that SharePoint refuses because the list is over the list view threshold is sent once and then read in
  windows of ID, and the output says so. Such a read is never called complete; a window that fails after rows were read
  gives exit code 4 and the IDs that were not read. If SharePoint refuses even the smallest window before any row, the
  command ends with exit code 1 and names the columns to index. This way of
  reading has not been tried on a tenant yet.
- `spo item get` and the other reads of rows no longer fail when a list has a column called `error` that holds a link, a
  person or a lookup: only an `error` with a code is taken for a failure.
- Every request over the older client protocol refuses text with a control character before anything is sent; before,
  only `admin site admin add` and `remove` did.
- `spo file download <folder> --out DIR --recursive` downloads a folder or a library, file by file, each checked as a
  single download is. Names that cannot be used here, names that begin with a dot, names that this computer cannot tell
  apart, folders behind a symbolic link, OneNote notebooks and files that exist here already (without `--force`) are left
  out, each with a reason, and the exit code is then 4. `--json` lists each file with its size and SHA-256; `--jsonl`
  prints them as they are saved. Do not download into a directory that others can write to.
- `spo file download` of a folder without `--recursive` now names the flag.
- `file list` shows an item once, with a reason and exit code 4, when Graph lists it twice in one folder, and compares a
  folder's count with the distinct items listed.
- The plan of `link revoke` names the file by its path. Where something could not be looked into, such as a group, it says that
  somebody who keeps access may have more than the role that it names. The plan of `access revoke` does too.
- `file download` into a directory refuses a file whose name in SharePoint begins with a dot, such as `.zshenv`: whoever
  named it would choose a hidden file on this computer. Give the file name in `--out`. It also stops as soon as more bytes
  arrive than Graph gave as the size, and no longer writes them all to disk first.
- `--wrap-untrusted` also marks the request of a plan (`body`, `paths`), the administrators of a site, and the file and the
  error of a report on old versions.
- If `spo` stops on a fault of its own, it prints where and no longer the fault's message, which went past the redaction.

## v0.1.0-rc.19 - 2026-12-29

`v0.1.0-rc.18` was tagged and never released: a test of the note for slow commands failed on Windows.

- The plans of `link revoke` and `access revoke` say for each person who loses a way in whether another one is left there: a role
  of their own, a SharePoint group, another link, or being an administrator of the site. Where that cannot be seen, such as in a security group,
  the plan says so and why.
- The plan of `link revoke-listed` counts for each person on how many of the links they are named.
- A command that has been silent for 10 seconds of network time says on stderr that it is still working, and then every 30 seconds:
  how many answers came so far, or how much of a file.
- The plan of `link revoke` for a folder says that the link can also be on items below with permissions of their own.

## v0.1.0-rc.17 - 2026-12-29

- `link revoke-listed` revokes the sharing links that a file names, such as a part of what `access outside --json` prints, under
  one plan that names them all. It needs the digest of the plan, or a person who types their number.
- `access outside` is much faster where many files have links: it reads who can use them for 50 links at a time. It counts the
  places for each guest above the table and in `guests` of `--json`, and says how far it is while it reads.
- What `access outside` called "links to nothing found" is now "links not seen in use", and `linksNotSeenInUse` in `--json`. An
  expired link is among them although its file is still there.

## v0.1.0-rc.16 - 2026-12-29

- When SharePoint does not treat a sign-in as an administrator of the site, the message says that `spo` may have been granted
  less than full control.
- `access outside` shows what of a site is open to people outside the organisation: guests, links that open for anyone, and roles
  given to everyone. `--include-organization` adds what is open to the whole organisation. Groups in which a guest could be, and
  links whose file was not found, are named apart.
- `admin version-limit show --all` tells the limits of every library of a site. `admin site get` says that the limits of the
  site or the tenant are only for new libraries.
- `admin version-trim` shows sizes as MB, GB or TB beside the bytes. Its help says how a large deletion goes on, and that
  `--older-than-days` seems to count from when a newer version replaced one.
- The set-up script no longer asks for the permission to change settings of the whole tenant with `ACCESS=admin`. Add
  `TENANT_SETTINGS=write` if you want to use `admin settings set`. An app that already has the permission keeps it.
- `admin site admin remove --gone` is for disabled accounts too, and the messages say so.

## v0.1.0-rc.15 - 2026-12-29

- The address of one row, such as `…/DispForm.aspx?ID=91`, is refused. Until now it was taken for the whole list, so `access
  revoke` would have changed the access to all of it. So are pages of SharePoint
  under `_layouts`, unless they are about the site itself or name a folder.
- `access revoke` warns that rows, files and folders below with permissions of their own do not change. `access show` calls
  a row a row, and the help says how to name one.
- `admin version-limit show` tells how many old versions a library keeps, and `admin version-limit set` changes it: a number, a
  number and an age, or Microsoft's automatic limits. A lower limit has SharePoint delete versions **for good** when files are
  next saved, so it needs the digest of its plan, or a person who types the address.
- `list fields` shows which columns every list of that kind has, and which list a lookup column takes its values from. `--own`
  leaves the built-in ones out.
- A read waits up to 5 minutes for each answer when the server asks for it, and says so if the wait is 20 seconds or more. Until
  now it gave up at more than 60 seconds, which ended long lists such as `file list --recursive` early. Once a command has
  waited 15 minutes in all, the limit is 60 seconds again. Downloads keep that limit.
- Clearer words: when Microsoft Graph leaves out a library that `list list` shows, when a list counts more rows than SharePoint
  sends, and that the date of a list in `list list` can be new although no row has changed.

## v0.1.0-rc.14 - 2026-12-29

- `recycle-bin empty` deletes what is in the recycle bin of a site, **for good**. The plan shows how many entries there are, how
  much space they take and which are the largest, and only those are deleted. `--older-than-days 30` leaves what was deleted in
  the last 30 days, and `--stage` takes one stage. It needs the digest of its plan, or a person who types the address.
- `recycle-bin list` shows the number of entries and their size for each stage.
- `admin site admin remove --gone` takes away an administrator whose account was deleted. SharePoint refuses the usual way for
  such an account; the message now says so, and names the option.
- `admin version-report show --by type` counts the end of a name such as `Plan 5.3 final copy` as no type, and the warning
  about an unfinished report says that its shares are wrong too.

## v0.1.0-rc.13 - 2026-12-29

- `admin version-report start` has SharePoint list the old versions of all files in a site, in a CSV file there, and
  `admin version-report status` shows whether the list is finished. Nothing is deleted.
- `admin version-report show` reads the downloaded file, without a sign-in, and shows side by side what different rules would
  free: versions older than a number of days, all but the newest of each file, and Microsoft's automatic limits. `--by type`
  and `--by age` show where the space is.
- `admin version-trim start` has SharePoint delete old versions for good, in one site or in one library: all but the newest N of
  each file, those older than N days, or what Microsoft's automatic limits have let expire. **They go to no recycle bin.** It
  needs the digest of its plan, or a person who types the address of the site. `status` follows the work, and `cancel` stops it.
- `admin site list` cuts titles of more than 40 characters in the table that people read. `--plain` and `--json` keep them.

## v0.1.0-rc.12 - 2026-12-29

- `admin site list --usage` adds when each site was last used, how many files and page views it has, and who owns it.
  `--sort activity` and `--sort files` order by that, and `--inactive-days 365` shows the sites without any known activity in a
  year. What the admin center does not know is left empty, and such a site is shown unless it is younger than that.
- An app with full control of all sites can use `--template`, `--sort` and these options too. They were refused.

## v0.1.0-rc.11 - 2026-12-29

- `admin storage` shows how much of its storage the tenant uses, how much of that is old versions of files, and what is kept
  only for a retention policy or a hold.
- `admin site list` shows for each site how much the old versions of its files take, and `--sort versions` puts the sites with
  the most first. `admin site get` shows it too, with the version limits of the site.

## v0.1.0-rc.10 - 2026-12-29

- **`admin site list` could leave out sites without a word.** In a large tenant SharePoint sends the list in pages, and the
  interface that `spo` used does not say so. It now uses the one that does and reads every page, and so does
  `admin deleted-site list`. When it cannot show that the list has ended, it says so and exits 4. `complete` is now `true` or
  `false` for a person, and no longer `null`.
- `admin site list --sort storage` puts the sites that use the most first. The table begins with the number of sites and
  the storage they use together, and the JSON has `createdAt`.
- Too many requests, HTTP 429, now has the code `Throttled` whatever the service calls it, and `retryAfterSeconds` when the
  server says how long to wait.
- `admin deleted-site restore` stops when the list of deleted sites is not whole, because another site could have the address.
- When a list or library has a rule of its own, a formula in its validation settings, and refuses a row or a file by it, the
  message now says so. A row that is refused is an error, exit 1, because nothing was saved. It was "unverified", exit 4. A
  file can be there all the same, so an upload or a copy still exits 4 and says what is there.
- `search --site` is still refused, and the message now says how to search one site: with `path:` in the query.

## v0.1.0-rc.9 - 2026-12-29

A Global Administrator who was signed in has now tried all the `admin` commands on a tenant made for tests, and they worked.

- `search` without `--limit` could find nothing and say that this was everything: on a new tenant Microsoft Graph answers so
  when it is asked for an order by date. `spo` now asks for the first 200 by best match, and by date only for a longer search.
- `admin app-grant`: a person needs full control of the site besides the role in the tenant, and not the permission
  `Sites.FullControl.All`. Help, `doctor` and the message for a refusal now say so. They said that the usual sign-in of a
  person cannot do it.
- `doctor` no longer sounds as if you were a Global Reader when it cannot tell which role you have.
- When `doctor` says that a command needs another access level, it also names the role that the command needs, because a new
  sign-in does not bring that.

## v0.1.0-rc.8 - 2026-12-29

An administrator can now change sites and the tenant. Each of these has worked on a tenant made for tests, signed in as an
app with a certificate. None has been tried yet by a person who is signed in.

- `admin site admin add` and `remove` change one administrator of a site and leave the others alone. `--me` is for an
  administrator of the tenant who cannot open a site, and a refusal now names it.
- `admin site set` changes who outside can be given access, the lock, and the storage limit of a site.
- `admin site create` makes a communication site or a team site without a group, `admin site delete` deletes a site, and
  `admin deleted-site restore` brings it back within 93 days. Sites of a Microsoft 365 group or a team, hubs, locked
  sites, OneDrive sites and the root site are not deleted.
- `admin settings set` changes settings of the tenant.
- `admin app-grant add`, `list` and `remove` say which apps with the permission `Sites.Selected` may use a site.
- What everybody on a site or in the tenant can feel, that is `admin site set`, `admin site delete` and `admin settings
  set`, is approved by typing the address of the site or the names of the settings. `--yes` alone is refused with
  `DigestRequired`: add `--expect-digest`.
- `item create` and `item set` take the login name of a person, which is the only way to name a guest.
- `doctor` says that an app for selected sites cannot list all sites, and no longer says that it can never manage the roles
  of other apps: with full control of a site it can.
- `doctor --site` no longer says that a lock on that site stops a command which does not work in it.

Tried on a tenant made for tests, and it worked: `access show` on a team site, `access grant`, `access revoke`,
`access break-inheritance` and `access restore-inheritance`, `group member add` and `remove`, links for anyone,
for somebody else and for several people, signing in with a certificate, `file copy` to another site, currency
and calculated columns, several people in a column, lookups to another list, `access show` on a private channel, a
guest in a group, in a link and in a column of a list, text, number, choice and date columns of a file, files up to 150 MiB, an app for `Sites.Selected`, and
sites that are read-only or closed.

- The plan of `link create` warns that SharePoint can stop the whole library from following the permissions of
  its site when one item in it is shared. The guide says how to see that and how to undo it.
- A person whom the directory does not know is now called `PersonNotFound`, with a message that says so. It was
  `NotFoundOrHidden`, which reads as if the group were missing.
- `admin site get` and the other commands for one site say `NotFoundOrHidden` when SharePoint does not know the site. It
  answers with HTTP 500, so `spo` called it `ServerError` and asked again.
- `access` works for an app for `Sites.Selected` on a site that it was given. SharePoint answers which site holds a path
  only to those who may open the first site of the tenant, so `spo` now asks at the site itself as well.
- An app for `Sites.Selected` that is refused a command for the whole tenant is told that this is why.
- `access` says `SiteLocked` for a site that is closed. It said `ServerError`, and asked again.
- The message for an unknown person says that a guest is known by another login name.
- When a link is refused because the site or the organisation does not allow it, the message says so first.
- `admin site list` as an app says that a new site can be missing from the list. With `--with-onedrive`
  the OneDrive sites are in it.
- The tests play back recorded conversations with SharePoint, and a script shows where its answers have changed.

## v0.1.0-rc.7 - 2026-12-28

Not yet tried on a live tenant: `access show` on a team site or a channel, `access grant`, `access revoke`,
`access break-inheritance`, `access restore-inheritance`, `group member add` and `group member remove`,
`link create` for anyone, for somebody else than yourself or for several people, signing in with a certificate
and what an app does then, `file copy` to another library or site, and `item set` on other columns of a file
than its title. Currency columns, lists with formulas, rows with more than one person or a guest in a column, a
lookup to another list, and required columns of the new types have not been tried either.

- `recycle-bin restore` sends nothing when it could not look into the library that held the item. Before, a
  "not found" for the address alone could count as a free name.
- `access show` says that it needs `AllSites.FullControl`, in its help, in `doctor` and when it is refused. It
  said `AllSites.Read`, with which SharePoint refuses it. `doctor --site` says "unknown" for it unless the
  site says that this sign-in may see who has access.
- `recycle-bin restore` says that it needs `Sites.Read.All` on Microsoft Graph, which it only reads. It said
  `Files.ReadWrite.All`.
- `--help`, `doctor` and refusals now say that the `file`, `folder` and `link` commands need `Sites.Read.All` when
  the target is named with `--library`. For the address of an open document they name `AllSites.Read`.
- The `admin` commands name Global Reader beside SharePoint Administrator, and `doctor` checks the role for them.
- `link list` marks a link that has expired in its table. Microsoft Graph goes on listing it. `--plain` and
  `--json` show the date as before.
- A refusal with the code `insufficient_claims` is now called `ClaimsChallenge`, with the advice to sign in
  again, also when the answer has no header that asks for it.
- The manual page describes only commands that exist, and names the planned ones in a section of their own.
- The guides say how to use more than one account and how to move to a higher access level, and the
  request to an administrator covers every kind of change.
- Tried on a live tenant since rc.6, and it worked: `access show`, on a OneDrive, its library and files.

## v0.1.0-rc.6 - 2026-12-28

Not yet tried on a live tenant: `access grant`, `access revoke`, `access break-inheritance`,
`access restore-inheritance`, `group member add` and `group member remove`, `link create` for anyone, for
somebody else than yourself or for several people, signing in with a certificate and what an app does then, `file copy` to another library or
site, and `item set` on other columns of a file than its title. Currency columns, lists with formulas, rows
with more than one person or a guest in a column, a lookup to another list, and required columns of the new
types have not been tried either.

- `doctor`, `access`, `site admins` and `recycle-bin list` no longer say that you are not an administrator of a site when
  SharePoint only says so of the sign-in. It can say so to an administrator whose token does not hold
  `AllSites.FullControl`. For such a sign-in `siteAdmin` in `access mine --json` is now `null` and not `false`.
- A site that is locked because it is archived gets a message and a code of its own, `SiteLocked`. It was called
  a file that someone has open.
- `doctor` understands SharePoint's answer on a read-only site that has no record of you.
- `--help` and `doctor` now say that the `access` commands need a Microsoft Graph permission when the target is
  named with `--library` or is a sharing link. With `--library`, so does a refusal.
- `item create` and `item set` also write columns for people, lookups, links and several choices. Repeat
  `--field` with the same name for several values.
- `admin settings get --all`: the tenant settings that the SharePoint admin center's own interface sends, with
  their names and values as they come. Without `--all` the command shows Graph's settings, as before.
- `link list` marks a link that comes from a folder above, in the column FROM ABOVE and as `fromAbove` with `--json`.
- Tried on a live tenant since rc.5, and it worked: `link create` and `link revoke` on a folder and for one named
  person, the maker of the link, and `item set` on the title of a file.

## v0.1.0-rc.5 - 2026-12-28

Not yet tried on a live tenant: `access grant`, `access revoke`, `access break-inheritance`,
`access restore-inheritance`, `group member add` and `group member remove`, `link create` for anyone, for named people or on a folder, signing in with a certificate
and what an app does then, `file copy` to another library or site, and `item set` on the columns of a file.
Currency columns and lists with formulas have not been tried either.

- `auth login --certificate`: sign in as the app itself, without a person. `doctor` and the causes of a refusal then name the app's own permissions.
- `access grant` and `access revoke`: one role for one person or SharePoint group. `access break-inheritance` and
  `access restore-inheritance`.
- `group member add` and `group member remove`: who is in a SharePoint group.
- `link create`, for your organisation, for anyone or for the people named with `--to`, and `link revoke`.
- `item create`, `item set` and `item delete`: write text, choice, number, yes/no and date columns of a
  list's rows. `item set` changes only the version in the plan. The plan warns of a
  choice that the column does not offer, and of a required column that is left out.
- `--wrap-untrusted` also marks the message of an error under `--json`.
- `admin site list`, with `--template` and `--with-onedrive`, and `admin deleted-site list`, for an
  administrator of the tenant. SharePoint does not say whether such a list is complete, and `spo` says so.
  With `--with-onedrive` SharePoint can leave sites out. If an ordinary site is among them, the command says
  that OneDrive sites are probably missing, and exits 4. A template of OneDrive sites needs that option.
  An app that signs in as itself gets the list from Microsoft Graph, with less about each site and without
  `--template`.
- `file rename`, `file move` and `file copy`. A move stays within one library, and a copy can go to any
  library or site. A name that is taken is an error. A copy holds only the latest version, and `spo` waits up
  to five minutes for it, then looks at the copy and at the original.

## v0.1.0-rc.4 - 2026-12-28

- `list get` and `item get`: one list, and one row of a list by its id.
- `file upload`: a new file, or a new version with `--replace`. Nothing changes before the last part
  arrives, and an upload that stops earlier is cancelled, or expires if it cannot be. The size and hash
  are compared afterwards, as far as SharePoint gives them. SharePoint usually rewrites Office files. If one differs
  afterwards, the check says `rewritten-by-service` and the exit code is 0, but its content was not verified.
- `file delete`, `folder delete` and `recycle-bin restore`. A delete goes to the recycle bin, and stops if
  the file or folder has changed since the plan. A restore stops if it sees that the name is taken again.
- `folder create`, the first command that changes anything. It shows its plan and asks, unless
  `--yes` is given, sends the request once, and reads the folder back. It needs a sign-in with
  `--access write`.
- `--dry-run`, `--yes`, `--expect-digest` and `--no-write` (or `SPO_NO_WRITE`) for commands that change
  the tenant. Exit code 3 means that a change was not approved and nothing was sent.
- `recycle-bin list`: what was deleted from a site, by whom and when, with `--stage`. It exits 4
  unless the account is an administrator of the site, because SharePoint may leave things out.
- `group list` and `group members`: the SharePoint groups of a site, and who is in one.
- `admin site get` and `admin site admins`: a site's owner, storage, sharing, lock and label, and its
  administrators, for an administrator of the tenant.
- `search`: files, folders, rows, lists and sites, with a query in KQL. It exits 4 when Microsoft Graph
  sends fewer results than it says it found.
- `access show`: who can reach a site, library, folder, file or list, with which rights, and by which
  ways: directly, through a group or a sharing link, or as an administrator.
- `link list`: the sharing links of a file, folder or library, and who can use them. `--trace` leaves
  sharing links out of its files.
- `access broken`: the lists, folders, files and rows of a site that have permissions of their own.
- `site admins`: who administers a site.
- `man spo`: a manual page, in the macOS and Linux archives.
- The archives hold the program, the manual page, `LICENSE` and `NOTICE`. The documents and scripts
  stay in the repository, and messages that name a document give its web address.

## v0.1.0-rc.3 - 2026-12-28

- `list list` and `list fields`: the lists and libraries of a site, and the columns of one.
- `item list`: the rows of a list, with `--field`, `--filter` and `--limit`. Without a filter
  or limit, it exits 4 when SharePoint sends fewer rows than the list says it holds.
- `auth default` chooses the account that commands use without `--account`.
- Results show web addresses whole and exactly as they are stored. Errors, `--verbose` and `--trace`
  still leave out most query values, and now also the part of a sharing link that opens the file.
- A filter on a column that does not exist fails at once instead of after three attempts.
- The guide for agents covers the list commands, and says that commands that change things are
  planned and not built yet.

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
