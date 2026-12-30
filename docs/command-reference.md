# Command reference

Generated from the commands' own help by `tests/documents.rs`. Do not edit it.

## `spo auth login`

Sign in with a device code, or with --browser in the system browser. The tokens go to the operating system's credential store.

A sign-in gives a token for Microsoft Graph. spo then asks for a token for each SharePoint host the access level uses: the tenant's main host, its -my (OneDrive) host and, for the admin levels, its -admin host. A host that refuses does not end the sign-in; it is reported, and 'spo doctor' shows it.

spo has no app registration of its own. The first sign-in needs --client-id and --tenant-id (or SPO_CLIENT_ID and SPO_TENANT_ID). Both are saved with the account, and a later sign-in reuses them. This page says how to get one:
https://github.com/aberoham/ms-spo-cli/blob/main/docs/auth.md

--browser receives the answer on a loopback address (`http://localhost:<port>/callback`), so the browser must run on this computer.

--certificate signs in as the app itself, with no person. The PEM file holds the app's certificate and its private key (PKCS#8, no password). spo stores the path and reads the file each time it needs a token, so leave it there. The app has its own permissions, on every site or on selected ones. There is no option for a client secret, because SharePoint refuses such tokens.

| Option | |
|---|---|
| `--client-id <GUID>` | Application (client) id of the app registration [env: SPO_CLIENT_ID] |
| `--tenant-id <GUID>` | Directory (tenant) id [env: SPO_TENANT_ID] |
| `--tenant-host <HOST>` | The tenant's SharePoint host, such as contoso.sharepoint.com (default: ask Microsoft Graph) [env: SPO_TENANT_HOST] |
| `--access <LEVEL>` | What the sign-in may be used for |
| `--browser` | Sign in in the system browser on this computer instead of with a device code |
| `--certificate <PATH>` | Sign in as the app itself, with this PEM file: its certificate and private key |

```text
Examples:
  spo auth login --client-id <application-client-id> --tenant-id <tenant-id>
  spo auth login --browser --tenant-host contoso.sharepoint.com
  spo auth login --access admin-read
  spo auth login --certificate app.pem --client-id <id> --tenant-id <id> --tenant-host contoso.sharepoint.com
```

## `spo auth refresh`

Get a new token, with the stored refresh token or the app's certificate, for Microsoft Graph and for each SharePoint host the access level uses. If a SharePoint host refuses, the others are kept and the command exits 4. The access level does not change; 'spo auth login --access' changes it.

## `spo auth status`

Check the account's Graph token with one read, and show its access level, hosts, permissions and token expiry. A sign-in that no longer works is an error. 'spo doctor' checks more.

## `spo auth list`

List the signed-in accounts; * marks the default

## `spo auth default`

Choose the account that commands use without --account

| Option | |
|---|---|
| `<EMAIL>` | A signed-in account, by its address or the upn recorded at sign-in |

```text
Examples:
  spo auth default alex@contoso.example
```

## `spo auth logout`

Remove an account's stored tokens and account file

```text
Examples:
  spo auth logout
  spo auth logout --account alex@contoso.example
```

## `spo doctor`

Show what the signed-in account can do, and what stops it. doctor only reads.

It gets a token for each host, asks each host one question, and compares the answers with what every command declares it needs. Each line says have, missing or unknown. Unknown means that doctor could not tell, and never that the answer is no.

With --site it also asks about one site. With --for it checks one command. Without either, the commands whose answer depends on the site share one line of the table, and --json has a check for each.

The permissions are those that each token names for its own API. The sign-in service repeats the names of the other API in a token, and --json has them too, under permissions.

The exit code is 0 when every check was made, whatever the answers were, and 4 when a check could not be made.

| Option | |
|---|---|
| `--site <SITE>` | Also ask about this site |
| `--for <COMMAND>` | Check one command, such as "file list" |

```text
Examples:
  spo doctor
  spo doctor --site /sites/finance
  spo doctor --for "file download" --site /sites/finance --json
```

## `spo version`

Print the version, commit and build target

## `spo site list`

Find sites through Microsoft Graph's search, by words in their name, address or description, or as many as search will show when no word is given.

This is a search result and not an inventory. Search leaves out sites that the account cannot open, sites created minutes ago, and sites hidden by Restricted Content Discovery. A site that is missing here may still exist, and may still be open to you. Graph cannot list every site for a signed-in person, not even for an administrator.

| Option | |
|---|---|
| `<WORDS>` | Words to search for (default: any site) |
| `--limit <N>` | Stop after N sites |

```text
Examples:
  spo site list
  spo site list finance --json
  spo site list --limit 20 --plain --select URL

Needs:
  access level   read
  Graph          Sites.Read.All
'spo doctor --for "site list"' checks these for your sign-in.
```

## `spo site get`

Show one site: its ids, lock, group, label and your permissions on it

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |

```text
Examples:
  spo site get /sites/finance
  spo site get https://contoso.sharepoint.com/sites/finance/reports --json

Needs:
  access level   read
  Graph          Sites.Read.All
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "site get"' checks these for your sign-in.
```

## `spo site admins`

Show the administrators of a site. They belong to the whole site collection, so a subsite shows the same ones, and they can open everything in it, also where the owners of the site cannot.

An administrator can be a group. The owners of a connected Microsoft 365 group usually are one. The people in it are not shown. SharePoint administrators of the tenant do not show here unless they were added.

SharePoint may leave them out when it does not treat the sign-in as one. That can happen to an administrator too, when spo was granted less than full control. The command then prints what it got, says so, and exits 4.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |

```text
Examples:
  spo site admins /sites/finance
  spo site admins /sites/finance --json

Needs:
  access level   read
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "site admins"' checks these for your sign-in.
```

## `spo file list`

List the files and folders in a library or folder. The command reads to the end of the list. If it cannot, it prints what it has, says why, and exits 4.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |
| `-r, --recursive` | List the folders below as well |
| `--limit <N>` | Stop after N items |
| `--jsonl` | Print one JSON object per line as the list is read, then one with the outcome; wins over --json and --plain |

```text
Examples:
  spo file list '/sites/finance/Shared Documents'
  spo file list --site /sites/finance --library Documents --path 2026
  spo file list <address> --recursive --jsonl

Needs:
  access level   read
  Graph          Files.Read.All
  Graph          Sites.Read.All, for --library
  and permission on the site or file itself
'spo doctor --for "file list"' checks these for your sign-in.
```

## `spo file get`

Show one file or folder

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |

```text
Examples:
  spo file get '/sites/finance/Shared Documents/Q1 report.xlsx'
  spo file get 'https://contoso.sharepoint.com/:x:/r/sites/finance/...' --json

Needs:
  access level   read
  Graph          Files.Read.All
  Graph          Sites.Read.All, for --library
  SharePoint     AllSites.Read, for the address of an open document
  and permission on the site or file itself
'spo doctor --for "file get"' checks these for your sign-in.
```

## `spo file versions`

List the versions of a file

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |

```text
Examples:
  spo file versions '/sites/finance/Shared Documents/Q1 report.xlsx'

Needs:
  access level   read
  Graph          Files.Read.All
  Graph          Sites.Read.All, for --library
  SharePoint     AllSites.Read, for the address of an open document
  and permission on the site or file itself
'spo doctor --for "file versions"' checks these for your sign-in.
```

## `spo file download`

Download one file. The content goes to a temporary file beside the destination, is checked against the size and hash that Graph gives, and is then renamed. A failed or interrupted download leaves nothing behind. On Unix the file can be read by you alone.

With --recursive, download a folder or a library: every file in it and in the folders below, one after the other, each as above. --out is then a directory, which is made if it is not there. What is in the folder goes straight into it, in the same folders as in SharePoint.

A folder download goes on when one file fails. It leaves out, and says so for each: a file that could not be read or did not pass the check; a file that is here already, unless --force is given; a file or folder whose name cannot be used here, or begins with a dot, or is the same to this computer as one that was just saved; a folder where a symbolic link has its name here; and a OneNote notebook. If anything was left out, or a folder could not be listed to its end, the exit code is 4. It stops early when it cannot sign in, or when the service cannot be reached three times in a row. Ctrl-C keeps the files that are finished.

The directories are looked at again before each file is written, but another program could still change one in between: do not download into a directory that others can write to.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |
| `--out <PATH>` | File to write, or an existing directory to keep the file's own name in; with --recursive, the directory to fill, which is made if it is not there |
| `--force` | Replace the local file if it exists; with --recursive, each file that exists, which is otherwise left as it is and reported |
| `-r, --recursive` | Download a folder: its files and those of the folders below |
| `--jsonl` | Print one JSON object per file as it is saved, then one with the outcome; wins over --json and --plain |

```text
Examples:
  spo file download '/sites/finance/Shared Documents/Q1 report.xlsx' --out .
  spo file download <address> --out report.xlsx --force
  spo file download '/sites/finance/Shared Documents/2026' --out 2026 --recursive
  spo file download <address> --out backup --recursive --jsonl

Needs:
  access level   read
  Graph          Files.Read.All
  Graph          Sites.Read.All, for --library
  SharePoint     AllSites.Read, for the address of an open document
  and permission on the site or file itself
'spo doctor --for "file download"' checks these for your sign-in.
```

## `spo file upload`

Upload one local file. Without --yes, the command shows its plan and asks first. It then sends the file in parts. Nothing changes in SharePoint before the last part. An upload that stops earlier is cancelled, or expires if it cannot be. Afterwards the size and hash are compared with the local file, as far as SharePoint gives them.

The folder must exist: file upload makes no folder. If the name is taken, the command changes nothing and fails, unless --replace is given. An empty file is refused.

SharePoint rewrites Office files when they arrive. If their size or hash then differs, the check says rewritten-by-service, with exit code 0. That means that a file of that name was made. It does not mean that the content was verified: spo cannot tell a rewrite from damage. Download the file if you have to be sure.

| Option | |
|---|---|
| `<FILE>` | Local file to send |
| `<PATH>` | Whole path of the file in SharePoint, its name included, or its address |
| `--replace` | If the file exists, add a new version to it. A file that has changed since the plan was made is left alone, as far as can be seen just before the last part is sent |

```text
Examples:
  spo file upload report.pdf '/sites/finance/Shared Documents/2027/report.pdf' --dry-run
  spo file upload report.pdf '/sites/finance/Shared Documents/2027/report.pdf'
  spo file upload report.pdf '/sites/finance/Shared Documents/2027/report.pdf' --replace

Needs:
  access level   write
  Graph          Files.ReadWrite.All
  and permission on the site or file itself
'spo doctor --for "file upload"' checks these for your sign-in.
```

## `spo file rename`

Give one file another name. It stays in its folder. Without --yes, the command shows its plan and asks first. It sends the request once, then looks what the file is called.

If the file has changed since the plan was made, or the new name is seen to be taken, nothing is renamed. What SharePoint does if the name is taken in the moment before the request arrives is not documented.

| Option | |
|---|---|
| `<PATH>` | Path or address of the file |
| `<NAME>` | New name, its extension included |

```text
Examples:
  spo file rename '/sites/finance/Shared Documents/2027/draft.docx' final.docx --dry-run
  spo file rename '/sites/finance/Shared Documents/2027/draft.docx' final.docx

Needs:
  access level   write
  Graph          Files.ReadWrite.All
  SharePoint     AllSites.Read, for the address of an open document
  and permission on the site or file itself
'spo doctor --for "file rename"' checks these for your sign-in.
```

## `spo file move`

Move one file to another folder of the same library. NEW_PATH is the whole new path, with the file's name at the end, which may be a new name. Without --yes, the command shows its plan and asks first. It sends the request once, then looks where the file is.

The folder must exist: file move makes no folder. If the file has changed since the plan was made, or the new name is seen to be taken, nothing is moved. What SharePoint does if the name is taken in the moment before the request arrives is not documented. Who can open the file can change with its folder.

| Option | |
|---|---|
| `<PATH>` | Path or address of the file |
| `<NEW_PATH>` | Whole new path of the file, its name included, or its address |

```text
Examples:
  spo file move '/sites/finance/Shared Documents/draft.docx' \
      '/sites/finance/Shared Documents/2027/draft.docx' --dry-run

Needs:
  access level   write
  Graph          Files.ReadWrite.All
  SharePoint     AllSites.Read, for the address of an open document
  and permission on the site or file itself
'spo doctor --for "file move"' checks these for your sign-in.
```

## `spo file copy`

Copy one file, to any library or site that you may write to. NEW_PATH is the whole path of the copy, with its name at the end. Without --yes, the command shows its plan and asks first. SharePoint makes the copy in its own time: the command waits for it for up to five minutes, then looks at the copy and at the original.

The folder must exist, and the name must be free. The copy holds only the latest version. The earlier versions, permissions that the file has of its own and the values in the library's columns may not come with it.

If the check says rewritten-by-service, with exit code 0, the size or hash of an Office file is not that of the original. spo cannot tell a rewrite from damage. Exit code 4 means that the copy could not be confirmed. Look at the new place before you repeat the command.

| Option | |
|---|---|
| `<PATH>` | Path or address of the file |
| `<NEW_PATH>` | Whole new path of the file, its name included, or its address |

```text
Examples:
  spo file copy '/sites/finance/Shared Documents/plan.docx' \
      '/sites/audit/Shared Documents/2027/plan.docx' --dry-run

Needs:
  access level   write
  Graph          Files.ReadWrite.All
  SharePoint     AllSites.Read, for the address of an open document
  and permission on the site or file itself
'spo doctor --for "file copy"' checks these for your sign-in.
```

## `spo file delete`

Delete one file, which moves it to the recycle bin of its site. Without --yes, the command shows its plan and asks first. It sends the request once, then looks whether the file is gone.

If the file has changed since the plan was made, nothing is deleted. 'spo recycle-bin restore' brings a file back. This command deletes nothing for good.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |

```text
Examples:
  spo file delete '/sites/finance/Shared Documents/2027/draft.docx' --dry-run
  spo file delete '/sites/finance/Shared Documents/2027/draft.docx'

Needs:
  access level   write
  Graph          Files.ReadWrite.All
  Graph          Sites.Read.All, for --library
  SharePoint     AllSites.Read, for the address of an open document
  and permission on the site or file itself
'spo doctor --for "file delete"' checks these for your sign-in.
```

## `spo folder create`

Create one folder. Without --yes, the command shows its plan and asks first. It sends the request once, then reads the folder back.

The folder that holds the new one must exist: folder create makes no other folder. If the name is taken, it changes nothing and fails.

| Option | |
|---|---|
| `<PATH>` | Whole path of the new folder, such as '/sites/finance/Shared Documents/2027', or its address |

```text
Examples:
  spo folder create '/sites/finance/Shared Documents/2027' --dry-run
  spo folder create '/sites/finance/Shared Documents/2027'
  spo folder create '/sites/finance/Shared Documents/2027' --yes --json

Needs:
  access level   write
  Graph          Files.ReadWrite.All
  and permission on the site or file itself
'spo doctor --for "folder create"' checks these for your sign-in.
```

## `spo folder delete`

Delete one folder with everything in it, which moves it to the recycle bin of its site. Without --yes, the command shows its plan, which says how much is directly in the folder, and asks first. It sends the request once, then looks whether the folder is gone.

What somebody adds to the folder after the plan was made may be deleted with it. 'spo recycle-bin restore' brings a folder back. This command deletes nothing for good, and does not delete libraries.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |

```text
Examples:
  spo folder delete '/sites/finance/Shared Documents/2027' --dry-run
  spo folder delete '/sites/finance/Shared Documents/2027'

Needs:
  access level   write
  Graph          Files.ReadWrite.All
  Graph          Sites.Read.All, for --library
  and permission on the site or file itself
'spo doctor --for "folder delete"' checks these for your sign-in.
```

## `spo list list`

Show the lists and libraries of a site.

MODIFIED is SharePoint's own date for the list. It can be new although no row has changed for years. To see when the rows of a list were last changed, use 'spo item list SITE LIST --field Modified,Created'.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `--include-hidden` | Show hidden lists as well |

```text
Examples:
  spo list list /sites/finance
  spo list list /sites/finance --include-hidden --json

Needs:
  access level   read
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "list list"' checks these for your sign-in.
```

## `spo list get`

Show one list or library

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `<LIST>` | Title of the list or library, exactly as the site shows it, or its id; a path such as Lists/Tasks is taken if no list has that title |

```text
Examples:
  spo list get /sites/finance Invoices
  spo list get /sites/finance 00000000-0000-4000-8000-000000000071 --json

Needs:
  access level   read
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "list get"' checks these for your sign-in.
```

## `spo list fields`

Show the columns of a list, with the names that 'spo item list' takes.

BUILT-IN says whether every list of that kind has the column. With --own the command leaves those out. SharePoint adds a few others by itself, which are shown, and so are columns of unknown origin. LOOKS IN is the list that a lookup column takes its values from, or its id if the title cannot be read.

INDEXED says whether the column has an index, and 'unknown' when SharePoint does not say. For ID it says 'always': ID is the key of the list, and a filter on it can always use an index, although SharePoint itself answers 'false' for it. --json has what SharePoint said as 'indexed', and 'key', which is true for ID alone.

INDEXED matters for 'spo item list --filter' on a list of more than 5,000 rows. SharePoint refuses a filter there that would make it look through more than 5,000 rows. A filter on a column without an index does that, and spo then reads the list in windows of ID instead, each with the filter: one request or more for every 4,000 IDs. With an index on the column, SharePoint answers the filter itself, which is quick, as long as the filter matches no more than 5,000 rows. If it matches more, SharePoint refuses it, and a range of IDs does not help. spo then reads a filter that is one range on a column of dates or numbers in windows of that column. For any other filter on such a column, narrow the filter.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `<LIST>` | Title of the list or library, exactly as the site shows it, or its id; a path such as Lists/Tasks is taken if no list has that title |
| `--include-hidden` | Show hidden columns as well |
| `--own` | Leave out the columns that every list of that kind has |

```text
Examples:
  spo list fields /sites/finance Invoices
  spo list fields /sites/finance Invoices --own
  spo list fields /sites/finance Invoices --plain --select NAME,TYPE

Needs:
  access level   read
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "list fields"' checks these for your sign-in.
```

## `spo item list`

Read the rows of a list or library, to the end. If the command cannot reach the end, it prints what it has, says why, and exits 4. It does the same when SharePoint shows fewer rows than the list says it holds, which can be told only without --filter, and when --limit did not end the read.

A list of any size is read, page by page. With --jsonl each row is printed as its page arrives, and the rows are never all in memory.

SharePoint refuses a filter that would make it look through more than 5,000 rows: one on a column without an index, in a list that has more. spo does not send that filter again. It reads the list in windows of ID, each with your filter, from the first row to the newest, and says so. That takes one request or more for every 4,000 IDs; an index on the column takes one. If SharePoint refuses a window too, spo says which IDs it did not read, and reads the columns of the list to say which of those in the filter have an index. 'spo list fields' shows the same under INDEXED.

A filter on a column that has an index is refused as well when it matches more than 5,000 rows, and a range of IDs does not change that. If no row has been printed, spo then reads in windows of that column, when the filter is one comparison with ge, gt, lt or le, or two of them joined by 'and', on one column of dates or numbers: Modified ge datetime'2026-01-31T00:00:00Z'. It cuts the range of the filter in two, and each window that SharePoint refuses in two again, down to one second or one whole number, and asks for at most 20,000 windows. No request is sent twice. If the smallest window is refused too, it prints what it has and exits 4. Any other filter on such a column has to be narrowed by hand.

With a filter, --json and --jsonl say in outcome.read how the rows were read: 'whole', 'windows of ID' or 'windows of the column NAME'. --verbose says it on stderr.

Columns go by the names that 'spo list fields' shows. A person or lookup column needs the part of it that you want: Author/Title. Without --field, SharePoint chooses the columns, and leaves out some that it computes; for a library, spo adds the file's name (FileLeafRef) and path (FileRef).

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `<LIST>` | Title of the list or library, exactly as the site shows it, or its id; a path such as Lists/Tasks is taken if no list has that title |
| `--field <NAME>` | Column to read, by the name 'spo list fields' shows; repeat it or separate names with commas (default: those SharePoint sends) |
| `--filter <EXPR>` | OData filter that SharePoint applies, such as "Status eq 'Open'" |
| `--limit <N>` | Stop after N rows |
| `--jsonl` | Print one JSON object per line as the rows are read, then one with the outcome; wins over --json and --plain |

```text
Examples:
  spo item list /sites/finance Invoices --json
  spo item list /sites/finance Invoices --field Title,Status,Author/Title
  spo item list /sites/finance Invoices --filter "Modified ge datetime'2026-01-31T00:00:00Z'"
  spo item list /sites/finance Invoices --field Title,Status --jsonl

Needs:
  access level   read
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "item list"' checks these for your sign-in.
```

## `spo item get`

Show one row of a list or library, by the id that 'spo item list' shows.

Columns go by the names that 'spo list fields' shows. A person or lookup column needs the part of it that you want: Author/Title. Without --field, SharePoint chooses the columns, and leaves out some that it computes; for a library, spo adds the file's name (FileLeafRef) and path (FileRef).

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `<LIST>` | Title of the list or library, exactly as the site shows it, or its id; a path such as Lists/Tasks is taken if no list has that title |
| `<ID>` | Id of the row, a whole number |
| `--field <NAME>` | Column to read, by the name 'spo list fields' shows; repeat it or separate names with commas (default: those SharePoint sends) |

```text
Examples:
  spo item get /sites/finance Invoices 7
  spo item get /sites/finance Invoices 7 --field Title,Status,Author/Title --json

Needs:
  access level   read
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "item get"' checks these for your sign-in.
```

## `spo item create`

Create a row in a list. A library's rows are its files: use 'spo file upload'.

Columns go by the names that 'spo list fields' shows. A value is sent as you type it, for the type of its column: text and choices as they are, a number such as 12.5, true or false for a yes/no column, and a date and time in UTC such as 2026-01-31T09:00:00Z. A link is its address, then a space and the text to show, which may be left out. A person is the address that they sign in with (a guest: the login name that 'spo group members' shows), and has to be known to the site already. A lookup is the id of the row in the other list. For a column that holds several values, repeat --field with the same name; they replace the values that are there. Nothing after the = empties any but a yes/no column. spo cannot write other types yet.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `<LIST>` | Title of the list or library, exactly as the site shows it, or its id; a path such as Lists/Tasks is taken if no list has that title |
| `--field <NAME=VALUE>` | Column to write and its new value; repeat it for more columns, or for more values of one that holds several |

```text
Examples:
  spo item create /sites/finance Invoices --field Title=INV-007 --field Amount=12.5 --dry-run
  spo item create /sites/finance Invoices --field Title=INV-007 --yes --json

Needs:
  access level   write
  SharePoint     AllSites.Write
  and permission on the site or file itself
'spo doctor --for "item create"' checks these for your sign-in.
```

## `spo item set`

Change the columns that you name in one row, and no others. The request names the version in the plan, so that SharePoint can refuse it if the row has changed since. It works in a library too, for the columns of a file.

Columns go by the names that 'spo list fields' shows. A value is sent as you type it, for the type of its column: text and choices as they are, a number such as 12.5, true or false for a yes/no column, and a date and time in UTC such as 2026-01-31T09:00:00Z. A link is its address, then a space and the text to show, which may be left out. A person is the address that they sign in with (a guest: the login name that 'spo group members' shows), and has to be known to the site already. A lookup is the id of the row in the other list. For a column that holds several values, repeat --field with the same name; they replace the values that are there. Nothing after the = empties any but a yes/no column. spo cannot write other types yet.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `<LIST>` | Title of the list or library, exactly as the site shows it, or its id; a path such as Lists/Tasks is taken if no list has that title |
| `<ID>` | Id of the row, a whole number |
| `--field <NAME=VALUE>` | Column to write and its new value; repeat it for more columns, or for more values of one that holds several |

```text
Examples:
  spo item set /sites/finance Invoices 7 --field Status=Paid --dry-run
  spo item set /sites/finance Invoices 7 --field Status=Paid --field Note= --yes

Needs:
  access level   write
  SharePoint     AllSites.Write
  and permission on the site or file itself
'spo doctor --for "item set"' checks these for your sign-in.
```

## `spo item delete`

Move one row of a list to the recycle bin of the site, with its attachments. A library's rows are its files: use 'spo file delete'. spo cannot restore a row yet; the site's recycle bin page can.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `<LIST>` | Title of the list or library, exactly as the site shows it, or its id; a path such as Lists/Tasks is taken if no list has that title |
| `<ID>` | Id of the row, a whole number |

```text
Examples:
  spo item delete /sites/finance Invoices 7 --dry-run
  spo item delete /sites/finance Invoices 7 --yes

Needs:
  access level   write
  SharePoint     AllSites.Write
  and permission on the site or file itself
'spo doctor --for "item delete"' checks these for your sign-in.
```

## `spo search`

Search files, folders, rows, lists and sites through Microsoft Graph, with a query in Keyword Query Language (KQL): words, and conditions such as filetype:docx or author:"Sam Rivera". To search one site, add path: with its address, as in the example below.

This is a search result and not an inventory. Search shows only what the account can open, takes a while to notice a change, and leaves out what was hidden from it. Something that is missing here may still exist.

The best matches come first. When they do not fit on one page of up to 200, the rest have the last changed first, because Microsoft Graph loses results between the pages of a long search by best match.

Without a --limit that cuts it short, the command exits 4 when Microsoft Graph sends fewer results than it says it found. It also exits 4 when the search does not end within 50 pages, which hold up to 10,000 results.

| Option | |
|---|---|
| `<KQL>` | What to search for |
| `--limit <N>` | Stop after N results |

```text
Examples:
  spo search 'budget filetype:xlsx'
  spo search 'path:"https://contoso.sharepoint.com/sites/finance" budget' --json
  spo search 'author:"Sam Rivera"' --limit 20

Needs:
  access level   read
  Graph          Sites.Read.All
  a person's sign-in, not an app's
'spo doctor --for "search"' checks these for your sign-in.
```

## `spo recycle-bin list`

List what is in the recycle bin of a site: files, folders, rows and lists, with who deleted each and when. The bin belongs to the whole site collection, so a subsite shows the same one. If SharePoint refuses that, the command shows the first stage of the bin of the site you named, says so, and exits 4. That bin has no second stage, so with --stage 2 a refusal is an error.

What is deleted goes to the first stage. What somebody deletes from there in the browser goes to the second. After 93 days SharePoint deletes it for good.

SharePoint may leave out what other people deleted unless it treats the sign-in as an administrator of the site, and does not say so. The command then prints what it got, says so, and exits 4.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `--stage <1|2>` | Show only this stage of the recycle bin (default: both) |

```text
Examples:
  spo recycle-bin list /sites/finance
  spo recycle-bin list /sites/finance --stage 2 --json

Needs:
  access level   read
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "recycle-bin list"' checks these for your sign-in.
```

## `spo recycle-bin restore`

Put one deleted file or folder back where it was. 'spo recycle-bin list' shows the ids. Without --yes, the command shows its plan and asks first. It sends the request once, then reads what is in the old place.

If something with the same name is there again, the command changes nothing and fails. It looks just before it sends the request. What SharePoint does if the name is taken in the moment after that is not documented. It restores only files and folders, not rows, lists or old versions.

| Option | |
|---|---|
| `<SITE>` | Address or path of the site or subsite |
| `<ID>` | Id of what to restore, as 'spo recycle-bin list' shows it |

```text
Examples:
  spo recycle-bin restore /sites/finance 00000000-0000-4000-8000-000000000031 --dry-run
  spo recycle-bin restore /sites/finance 00000000-0000-4000-8000-000000000031

Needs:
  access level   write
  Graph          Sites.Read.All
  SharePoint     AllSites.Write
  and permission on the site or file itself
'spo doctor --for "recycle-bin restore"' checks these for your sign-in.
```

## `spo recycle-bin empty`

Delete what is in the recycle bin of a site, for good. Nobody can bring it back. The bin belongs to the site with all its subsites, so the command takes the address of the site and not of a subsite. You have to be an administrator of the site. What is in the first stage counts toward the storage of the site. What is in the second does not, except deleted subsites.

The plan shows how many entries there are, how much space they take and what the largest are. Only the entries that the plan counts are deleted: what somebody deletes after that stays in the bin. If one of them has left the bin by then, SharePoint refuses the request that names it.

Afterwards the command reads the bin again and says whether the entries are gone. More than 1,000 are deleted in several requests. If SharePoint refuses the first, nothing was deleted. If a later one fails, the rest is not sent, and the command says how many are left and exits 4.

It needs the digest of the plan, or a person who types the address of the site.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `--stage <1|2>` | Empty only this stage of the recycle bin (default: both) |
| `--older-than-days <N>` | Leave what was deleted in the last N days |

```text
Examples:
  spo recycle-bin empty /sites/finance --dry-run
  spo recycle-bin empty /sites/finance --older-than-days 30
  spo recycle-bin empty /sites/finance --stage 2 --yes --expect-digest DIGEST

Needs:
  access level   write
  SharePoint     AllSites.Write
  and permission on the site or file itself
'spo doctor --for "recycle-bin empty"' checks these for your sign-in.
```

## `spo group list`

Show the SharePoint groups of a site. They belong to the whole site collection, so a subsite shows the same ones. Microsoft 365 groups and security groups are not SharePoint groups, but they can be members of one. Access given to a person or group directly does not show here.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |

```text
Examples:
  spo group list /sites/finance
  spo group list /sites/finance --json

Needs:
  access level   read
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "group list"' checks these for your sign-in.
```

## `spo group members`

Show who is in a SharePoint group. A security group or Microsoft 365 group in it is one member; the people in that group are not shown.

A group can be set so that only its members see who is in it. SharePoint may then refuse you.

A GROUP that is a whole number is always taken as an id.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `<GROUP>` | Name of the group, exactly as 'spo group list' shows it, or its id |

```text
Examples:
  spo group members /sites/finance "Finance Owners"
  spo group members /sites/finance 5 --json

Needs:
  access level   read
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "group members"' checks these for your sign-in.
```

## `spo group member add`

Add one person or group to a SharePoint group of a site. They then have all the access that the group has, in the whole site collection. The plan shows what the group may do on the site; it does not look at every library and file.

PERSON is an address or a login name. An address is looked up, and nothing is guessed: first among the people of the site, by the name that they sign in with and then by their email address, and then with SharePoint's own search for people. So a guest can be named by their own address. The plan shows the login name that was found and whose it is. If several people fit, or nobody, or what was found does not agree, nothing is sent. If the search cannot be asked, the address is taken as the name that somebody signs in with, as before, and the plan says so. A login name, as 'spo group members' shows it, is sent as typed; a security group needs one.

A login that stands for everybody, such as "Everyone" or "Everyone except external users", is felt by everybody. Then you type the address of the site to approve it, and --yes works only together with --expect-digest and the digest of the plan.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `<GROUP>` | Name of the group, exactly as 'spo group list' shows it, or its id |
| `<PERSON>` | Their address, or a login name as 'spo group members' shows it |

```text
Examples:
  spo group member add /sites/finance "Finance Visitors" sam@contoso.example --dry-run
  spo group member add /sites/finance 5 sam@contoso.example --yes --json

Needs:
  access level   write
  SharePoint     AllSites.FullControl
  and permission on the site or file itself
'spo doctor --for "group member add"' checks these for your sign-in.
```

## `spo group member remove`

Remove one person or group from a SharePoint group of a site. They keep the access that they have in any other way. 'spo access show' tells some of it, for one place at a time.

PERSON is the address that somebody signs in with, or the login name that 'spo group members' shows. An email address that is not also the sign-in address is not enough.

A login that stands for everybody, such as "Everyone" or "Everyone except external users", is felt by everybody. Then you type the address of the site to approve it, and --yes works only together with --expect-digest and the digest of the plan.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `<GROUP>` | Name of the group, exactly as 'spo group list' shows it, or its id |
| `<PERSON>` | Their address, or a login name as 'spo group members' shows it |

```text
Examples:
  spo group member remove /sites/finance "Finance Visitors" sam@contoso.example --dry-run
  spo group member remove /sites/finance 5 sam@contoso.example --yes --json

Needs:
  access level   write
  SharePoint     AllSites.FullControl
  and permission on the site or file itself
'spo doctor --for "group member remove"' checks these for your sign-in.
```

## `spo link list`

Show the sharing links of a file, folder or library: what each allows, who can use it, and when it ends. A link on a folder above it can open it as well. The command marks those that Microsoft Graph says come from above, and does not look for others.

Somebody who does not own the item is shown only the links that apply to them. Unless you may manage the permissions of the item, the command says so and exits 4. Microsoft Graph does not say when a link was made or by whom: 'spo link made' shows what the site records of that.

A link can be all that somebody needs to open the item. Take care where you put the output.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |

```text
Examples:
  spo link list '/sites/finance/Shared Documents/Q1 report.xlsx'
  spo link list --site /sites/finance --library Documents --path 2026 --json

Needs:
  access level   read
  Graph          Files.Read.All
  Graph          Sites.Read.All, for --library
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "link list"' checks these for your sign-in.
```

## `spo link made`

Show when each sharing link of a site was made and by whom, as far as the site itself tells. It is not an audit log, and does not replace one.

SharePoint keeps a group for each sharing link, named SharingLinks.<item id>.<kind>.<link id>, and the site's list of users and groups has a row for each group. This command reads those rows. CREATED and MADE BY are what that list records for the link's group: when the row was made, and its author. spo takes that to be when the link was made and by whom; nobody has compared it with the audit log of Microsoft Purview, which is the record to trust. 'System Account' means that SharePoint named no person, and on some sites it says so for most links.

A link that was revoked has no row, so links that were made and revoked are not here. The row of a link that expired, or whose file was deleted, can still be there. A SharePoint group that somebody named like the group of a link shows here too.

The list belongs to the site collection: for a subsite, the links of the whole site collection are shown. KIND is the kind as the name has it, and FOR says who can use such a link. The kind Flexible does not tell: most of those links are for the people they name, and some for the whole organisation or for anyone. 'spo link list' asks Microsoft Graph about one item, and 'spo access outside --include-organization' about each that has such a link. A name that is not in the form above is shown as it came, and the command exits 4.

The rows are read in one request for each 500, and nothing counts them, so the command cannot say that none is missing. If the list is over SharePoint's list view threshold, spo does not ask again in the same way: it reads the list in windows of ID and says so.

--with-paths asks where each item is: one request for each item that has a link, and a second if it is not a file, because the list does not hold paths. An item that is not found as a file or folder of the site that you named is deleted, in a subsite, in the recycle bin or hidden from you.

Who may run it: an administrator of the site has read this list, an app with full control and, on one site, a member. Whether SharePoint shows it to every member or to a visitor is not known, and 'spo doctor --site' says 'unknown' for such a sign-in.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `--limit <N>` | Stop after N links |
| `--with-paths` | Ask where each item is: one or two more requests for each item that has a link |

```text
Examples:
  spo link made /sites/finance
  spo link made /sites/finance --with-paths --json
  spo link made /sites/finance --json | jq '.results.links[] | select(.madeBy.namesAPerson == false)'

Needs:
  access level   read
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "link made"' checks these for your sign-in.
```

## `spo link create`

Create a link that opens a file or folder, for the people that you name, for anyone in your organisation, or for anyone at all. You always say which: spo never uses the organisation's default. If an equal link exists already, Microsoft Graph may give that one instead of a new one. spo does not ask for a mail to the people named.

A link can be all that somebody needs to open the item. Take care where you put the output.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |
| `--scope <SCOPE>` | Who can use the link |
| `--type <KIND>` | What the link allows |
| `--to <ADDRESS>` | Address that somebody signs in with, for '--scope people'; repeat it for more people |
| `--expires <TIME>` | When the link ends, in UTC, such as 2026-01-31T09:00:00Z |

```text
Examples:
  spo link create '/sites/finance/Shared Documents/Q1 report.xlsx' --scope organization --dry-run
  spo link create /sites/finance/Docs/a.pdf --scope organization --type edit --expires 2027-01-31T09:00:00Z
  spo link create /sites/finance/Docs/a.pdf --scope people --to sam@contoso.example --to kim@contoso.example

Needs:
  access level   write
  Graph          Files.ReadWrite.All
  Graph          Sites.Read.All, for --library
  SharePoint     AllSites.Read, for the address of an open document
  and permission on the site or file itself
'spo doctor --for "link create"' checks these for your sign-in.
```

## `spo link revoke`

Revoke one sharing link of a file or folder. Whoever has access only through that link loses it. A revoked link cannot be brought back, and its address stops working for everybody, also for those who keep access in another way: send them the address of the file itself. A link on a folder is revoked on that folder.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |
| `--id <ID>` | Id of the link, as 'spo link list --json' shows it |

```text
Examples:
  spo link list /sites/finance/Docs/a.pdf --json
  spo link revoke /sites/finance/Docs/a.pdf --id 00000000-0000-4000-8000-000000000061

Needs:
  access level   write
  Graph          Files.ReadWrite.All
  Graph          Sites.Read.All, for --library
  Graph          GroupMember.ReadBasic.All, optional, for the people inside a group of the directory
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "link revoke"' checks these for your sign-in.
```

## `spo link revoke-listed`

Revoke several sharing links under one plan. FILE is the output of 'spo access outside --json', cut down to the links that shall go, or a list of objects with path and linkId. Access that is not a link stays. A revoked link cannot be brought back.

The plan names every link. In a terminal you type 'revoke' and their number to approve it; --yes also needs --expect-digest, with the digest that --dry-run shows. Links are revoked one after the other. It stops at the first that is not clearly accepted, exits 4 and says which are still open. Run it again to go on: links that are gone already are left out. One plan holds 200 links at most.

| Option | |
|---|---|
| `<FILE>` | JSON file with the links: the output of 'spo access outside --json', or a list of objects with path and linkId |

```text
Examples:
  spo access outside /sites/finance --json > outside.json
  jq '[.results.access[] | select(.linkId and .audience == "anyone with the link")]' outside.json > links.json
  spo link revoke-listed links.json --dry-run
  spo link revoke-listed links.json --yes --expect-digest <DIGEST>

Needs:
  access level   write
  Graph          Files.ReadWrite.All
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "link revoke-listed"' checks these for your sign-in.
```

## `spo access show`

Show who can reach a site, library, folder, file or list: their rights, every way by which those reach them (given directly, through a SharePoint group, through a sharing link, or as an administrator of the site), and where the permissions are defined.

A security group or Microsoft 365 group is shown as one entry; the people in it are not. A sharing link is an entry of its own, which says who can use it, beside the people whom SharePoint lists for it; 'spo link list' shows more. Limited Access, which sharing one item leaves on what holds it, is left out unless --include-limited is given.

SharePoint may leave out administrators when it does not treat the sign-in as one. When a part could not be read, the command says which and exits 4. A policy can still refuse somebody who is shown here.

Who may run it: three separate things are needed. The account itself must be allowed to see permissions on the site, as an owner of the site is; SharePoint refuses an account that is not, an ordinary member included, with 403. The app that spo signs in through must have been granted AllSites.FullControl for SharePoint (an app that signs in as itself: Sites.FullControl.All, or full control of the selected site). The access level of the sign-in ('spo auth login --access'; read, the default, is enough) decides which permissions for Microsoft Graph a person's sign-in asks for, and which commands spo agrees to run. It is not the account's rights on the site, and a higher level gives no more of them.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |
| `--include-limited` | Show Limited Access as well |

```text
Examples:
  spo access show /sites/finance
  spo access show '/sites/finance/Shared Documents/Q1 report.xlsx' --json
  spo access show /sites/finance/Lists/Tasks/91_.000

Needs:
  access level   read
  Graph          Sites.Read.All, for --library
  Graph          Files.Read.All, for a sharing link
  SharePoint     AllSites.FullControl
  and permission on the site or file itself
'spo doctor --for "access show"' checks these for your sign-in.
```

## `spo access mine`

Show what SharePoint says the signed-in account may do on a site, library, folder, file or list, whichever way that permission reaches it. SharePoint answers for the sign-in: the account itself can be allowed more than spo was granted.

A policy can still refuse what a permission allows: a locked site, Conditional Access, a sensitivity label or Restricted Access Control.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |

```text
Examples:
  spo access mine /sites/finance
  spo access mine '/sites/finance/Shared Documents/Q1 report.xlsx'
  spo access mine --site /sites/finance --library Documents --path 2026 --json

Needs:
  access level   read
  Graph          Sites.Read.All, for --library
  Graph          Files.Read.All, for a sharing link
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "access mine"' checks these for your sign-in.
```

## `spo access broken`

Find the lists, folders, files and rows of a site that have stopped following the permissions of what holds them. Sharing one file or folder can do that as well. The site itself is shown too when it has permissions of its own, as a top-level site does.

The command reads every row of every list that is not hidden, 500 at a time, so a large site takes minutes. Name one list with --list to read only that. It does not look into subsites.

SharePoint leaves out, without a word, what the account may not see. The command exits 4 when a list holds more rows than SharePoint sent. It also does so for a whole site unless SharePoint treats the sign-in as an administrator of it, because whole lists could be missing.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `--list <LIST>` | Read only this list or library, by its exact title or its id |
| `--include-hidden` | Read hidden lists as well |

```text
Examples:
  spo access broken /sites/finance
  spo access broken /sites/finance --list Documents --json

Needs:
  access level   read
  SharePoint     AllSites.Read
  and permission on the site or file itself
'spo doctor --for "access broken"' checks these for your sign-in.
```

## `spo access outside`

Show what of a site is open to people outside the organisation, and how: the site itself, its lists and libraries, folders, files and rows. It shows guests, links that open for anyone, and roles given to everyone. Whether guests count as everyone is a setting of the tenant (ShowEveryoneClaim), which this command does not read; it shows such a role and says so. What a guest may open through a group or through a library shows there, and not again for each file in it.

With --include-organization it also shows what is open to the whole organisation: such links, and roles given to everyone except guests. The name that SharePoint gives a link tells its audience only for some kinds. For a link of the kind Flexible, which can be for named people, for everybody in the organisation or for anyone, the command asks Microsoft Graph: one request for each file, folder or library that has one. An item that Graph does not answer for is named, and the command exits 4. So it does for such a link on a list or a row, which Graph tells nothing about. Every file and folder also has a main link, which is in none of SharePoint's lists. If it is open to the organisation, it is shown only for items that Graph was asked about, and there can be more; 'spo link list' shows it for one item. A link that has expired can be missing here and still be in 'spo link list' and 'spo link made'.

SharePoint does not show who is in a security group or a Microsoft 365 group, such as that of a team, and a guest can be in one. When the sign-in holds GroupMember.ReadBasic.All for Microsoft Graph, the command asks Graph who is in each such group that has access, the groups inside it included, and shows the guests among them; 'spo access people' lists everybody. Without that permission, and for a group that Graph does not show whole, the command names the group under 'Groups not looked into' and says why. Above the table, it counts for each guest the places listed, not what is below them. It shows what was given: a link may have expired, and the settings of the site or the tenant may forbid sharing by now. 'spo link made' shows when the links of the site were made and by whom, as far as the site tells.

Like 'spo access broken', it reads every row of every list that is not hidden, so a large site takes minutes. It exits 4 when a part could not be read, or when SharePoint does not treat the sign-in as an administrator of the site.

Who may run it: three separate things are needed. The account itself must be allowed to see permissions on the site, as an owner of the site is; SharePoint refuses an account that is not, an ordinary member included, with 403. The app that spo signs in through must have been granted AllSites.FullControl for SharePoint (an app that signs in as itself: Sites.FullControl.All, or full control of the selected site). The access level of the sign-in ('spo auth login --access'; read, the default, is enough) decides which permissions for Microsoft Graph a person's sign-in asks for, and which commands spo agrees to run. It is not the account's rights on the site, and a higher level gives no more of them.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |
| `--include-organization` | Show what is open to the whole organisation as well |

```text
Examples:
  spo access outside /sites/finance
  spo access outside /sites/finance --include-organization --json

Needs:
  access level   read
  Graph          Files.Read.All, optional, for links whose kind does not tell who can use them, with --include-organization
  Graph          GroupMember.ReadBasic.All, optional, for the people inside a group of the directory
  SharePoint     AllSites.FullControl
  and permission on the site or file itself
'spo doctor --for "access outside"' checks these for your sign-in.
```

## `spo access people`

Show the people who get into a site through a security group or a Microsoft 365 group of the directory: their name and address, whether they are a guest or a member of the organisation, whether their account is enabled, through which group, and what that group was given. The groups are those that have a role on the site itself, those that are in a SharePoint group with such a role, and those that administer the site. Groups inside a group are followed, and the owners of a Microsoft 365 group are read where SharePoint gave access to them alone. Wherever the members of a group are asked for, the owners of one are asked for too, each group for itself: Microsoft documents GroupMember.Read.All for owners, and they have been read without it.

SharePoint does not say who is in such a group; Microsoft Graph does, and only to a sign-in that holds GroupMember.ReadBasic.All. That it says who is a guest and whose account is enabled takes User.Read.All as well. An administrator consents to both for the app, and 'spo doctor' shows whether the token holds them. Without them the command still lists the groups, says 'not known' for each with the reason, and exits 0. A group that Microsoft Graph answers 'not found' for shows as not found or hidden: it was deleted in the directory, is a role of the directory, or is hidden from the account. One that hides its members, or has more than 5000, or has groups more than 5 levels deep, is incomplete, and the command exits 4. One that does not say whether it hides anybody, or whose people came as ids without a name, is 'maybe incomplete': the result is then not called complete, and the exit code stays 0.

An enabled account says only that somebody can sign in with it, and not that the person still works for the organisation. What has permissions of its own below the site is not looked at: 'spo access outside' reads that, and looks inside the groups it meets for guests.

With --json, each group has a 'state':
  read                 everybody in it was read, by name                exit 0
  maybe incomplete     nothing shows that those read are everybody,
                       or some came as ids without a name               exit 0
  incomplete           some are known to be missing or were not read    exit 4
  not known            no permission, or Microsoft Graph refused        exit 0
                       not a group of the directory that spo knows,
                       such as a distribution list: not asked           exit 0
                       the read failed, or spo had stopped asking       exit 4
  not found or hidden  Microsoft Graph answered 'not found'             exit 0
'reasons' says why. Any state but 'read' keeps outcome.complete from being true: it is null with exit code 0, and false with exit code 4.

Who may run it: three separate things are needed. The account itself must be allowed to see permissions on the site, as an owner of the site is; SharePoint refuses an account that is not, an ordinary member included, with 403. The app that spo signs in through must have been granted AllSites.FullControl for SharePoint (an app that signs in as itself: Sites.FullControl.All, or full control of the selected site). The access level of the sign-in ('spo auth login --access'; read, the default, is enough) decides which permissions for Microsoft Graph a person's sign-in asks for, and which commands spo agrees to run. It is not the account's rights on the site, and a higher level gives no more of them.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site or subsite |

```text
Examples:
  spo access people /sites/finance
  spo access people /sites/finance --json

Needs:
  access level   read
  Graph          GroupMember.ReadBasic.All, optional, for the people inside a group of the directory
  SharePoint     AllSites.FullControl
  and permission on the site or file itself
'spo doctor --for "access people"' checks these for your sign-in.
```

## `spo access grant`

Give one person or SharePoint group a role on a site, library, folder, file or list, such as Read or Edit.

The target must have permissions of its own. If it follows those of what holds it, nothing is sent: give the access there, or use 'spo access break-inheritance' first. This command never does that for you.

A row of a list is a target too, by its path, such as /sites/finance/Lists/Tasks/91_.000; 'spo access broken' shows such paths.

An address after --person is looked up, and nothing is guessed: first among the people of the site, by the name that they sign in with and then by their email address, and then with SharePoint's own search for people. So a guest can be named by their own address. The person must be known to the site already, because this command adds nobody to a site. If they are not, nothing is sent, and the error gives their login name: add them to a SharePoint group with 'spo group member add'.

A login that stands for everybody, such as "Everyone" or "Everyone except external users", is felt by everybody. Then you type the address of the target to approve it, and --yes works only together with --expect-digest and the digest of the plan.

A SharePoint group that such a login is in counts the same. The members of a group that gains or loses a role are read for the plan. If they cannot be read, it is not known whether such a login is among them, and the stronger approval is asked all the same.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |
| `--person <PERSON>` | Their address, or a login name as 'spo access show' shows it |
| `--group <GROUP>` | Name of a SharePoint group of the site, or its id |
| `--role <ROLE>` | Name of the role in the language of the site, such as Read, or its id |

```text
Examples:
  spo access grant '/sites/finance/Shared Documents/2026' --person sam@contoso.example --role Read --dry-run
  spo access grant /sites/finance --group "Finance Visitors" --role Read --yes --json

Needs:
  access level   write
  Graph          Sites.Read.All, for --library
  Graph          Files.Read.All, for a sharing link
  SharePoint     AllSites.FullControl
  and permission on the site or file itself
'spo doctor --for "access grant"' checks these for your sign-in.
```

## `spo access revoke`

Take one role on a site, library, folder, file or list away from one person or SharePoint group. Only what was given to them directly there can be taken away. They keep the access that they have in any other way, such as through a group. Rows, files and folders below with permissions of their own are not changed: find them with 'spo access broken'.

The target must have permissions of its own. Use 'spo link revoke' for a sharing link.

An address after --person has to be the one that they sign in with. For a guest, give the login name that 'spo access show' shows.

A login that stands for everybody, such as "Everyone" or "Everyone except external users", is felt by everybody. Then you type the address of the target to approve it, and --yes works only together with --expect-digest and the digest of the plan.

A SharePoint group that such a login is in counts the same. The members of a group that gains or loses a role are read for the plan. If they cannot be read, it is not known whether such a login is among them, and the stronger approval is asked all the same.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |
| `--person <PERSON>` | Their address, or a login name as 'spo access show' shows it |
| `--group <GROUP>` | Name of a SharePoint group of the site, or its id |
| `--role <ROLE>` | Name or id of the role to take away; needed when they have several |

```text
Examples:
  spo access revoke '/sites/finance/Shared Documents/2026' --person sam@contoso.example --dry-run
  spo access revoke /sites/finance --group "Finance Visitors" --role Read --yes --json

Needs:
  access level   write
  Graph          Sites.Read.All, for --library
  Graph          Files.Read.All, for a sharing link
  Graph          GroupMember.ReadBasic.All, optional, for the people inside a group of the directory
  SharePoint     AllSites.FullControl
  and permission on the site or file itself
'spo doctor --for "access revoke"' checks these for your sign-in.
```

## `spo access break-inheritance`

Give a library, list, folder or file permissions of its own. They start as a copy of those that it follows now, so nobody gains or loses access. Later changes to the permissions above no longer reach it.

What is inside it and has permissions of its own already keeps them.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |

```text
Examples:
  spo access break-inheritance '/sites/finance/Shared Documents/2026' --dry-run

Needs:
  access level   write
  Graph          Sites.Read.All, for --library
  Graph          Files.Read.All, for a sharing link
  SharePoint     AllSites.FullControl
  and permission on the site or file itself
'spo doctor --for "access break-inheritance"' checks these for your sign-in.
```

## `spo access restore-inheritance`

Make a library, list, folder or file follow the permissions of what holds it again. The permissions of its own are lost, and sharing links that depend on them can stop working. The plan lists who gains and who loses access. No command puts the old permissions back, so keep the plan.

What is inside it and has permissions of its own keeps them.

If a login that stands for everybody, such as "Everyone" or "Everyone except external users", gains or loses a role by it, you type the address of the target to approve it, and --yes works only together with --expect-digest and the digest of the plan.

A SharePoint group that such a login is in counts the same. The members of a group that gains or loses a role are read for the plan. If they cannot be read, it is not known whether such a login is among them, and the stronger approval is asked all the same.

| Option | |
|---|---|
| `<TARGET>` | Address copied from a browser, or a path such as '/sites/finance/Shared Documents/2026' |
| `--site <SITE>` | Address or path of the site |
| `--library <NAME>` | Name of the library, exactly as the site shows it |
| `--path <PATH>` | Path below the library, such as 2026/Q1.xlsx |

```text
Examples:
  spo access restore-inheritance '/sites/finance/Shared Documents/2026' --dry-run

Needs:
  access level   write
  Graph          Sites.Read.All, for --library
  Graph          Files.Read.All, for a sharing link
  SharePoint     AllSites.FullControl
  and permission on the site or file itself
'spo doctor --for "access restore-inheritance"' checks these for your sign-in.
```

## `spo admin storage`

Show how much of its storage the tenant uses, how much of that is old versions of files, and what is kept only for a retention policy or a hold. 'spo admin site list --sort versions' shows which sites have the old versions.

It uses the SharePoint admin center's own interface, which Microsoft does not document.

```text
Examples:
  spo admin storage
  spo admin storage --json

Needs:
  access level   admin-read
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator or Global Reader
'spo doctor --for "admin storage"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin site get`

Show what the tenant administration keeps about a site: its owner, storage, sharing with people outside, lock, sensitivity label, group and hub. It asks the administration and not the site, so it should need no permission on the site itself.

It uses the SharePoint admin center's own interface, which Microsoft does not document. A field that is empty was not sent or has no value; one that came in a form this tool does not know is named, and the command exits 4.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site; not of a subsite |

```text
Examples:
  spo admin site get /sites/finance
  spo admin site get https://contoso.sharepoint.com/sites/finance --json

Needs:
  access level   admin-read
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator or Global Reader
'spo doctor --for "admin site get"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin site admins`

Show the administrators of a site. It asks the administration and not the site, so it should need no permission on the site itself. 'spo site admins' asks the site, which can hide them.

An administrator can be a group; the people in it are not shown. It uses the SharePoint admin center's own interface, which Microsoft does not document.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site; not of a subsite |

```text
Examples:
  spo admin site admins /sites/finance
  spo admin site admins /sites/finance --json

Needs:
  access level   admin-read
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator or Global Reader
'spo doctor --for "admin site admins"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin site list`

List the sites of the tenant with their owner, storage, the size of old versions of files, sharing and lock. The two sizes are counted apart, and the versions can be more than what is used. It asks the administration, so it also shows sites that the signed-in account cannot open. 'spo admin site get' has more about one site.

An app that signs in as itself gets the sites from Microsoft Graph instead: their titles, addresses and ids, and whether each is a OneDrive. With --template, --sort, --usage or --inactive-days it asks the administration as well, and needs full control of all sites for that.

From the administration it reads every page of the list, which takes some seconds for each. If a page after the first fails, or SharePoint does not say that the list has ended, the sites that came are shown and the command exits 4. Graph does not tell an app whether its list is whole, so 'complete' is null in the JSON then.

With --usage it also asks the admin center's own list when each site was last used, how many files it has and who owns it. That list can lack a new site for an hour or more, and some system sites. What is not known is left empty. So --inactive-days also shows sites of which no activity is known, unless they were made since.

The list has no owner for the site of a Microsoft 365 group: those are the owners of the group. The administration's list comes from the SharePoint admin center's own interface, which Microsoft does not document.

| Option | |
|---|---|
| `--template <TEMPLATE>` | Only sites with this template, such as GROUP#0 or SITEPAGEPUBLISHING#0 |
| `--with-onedrive` | Ask for OneDrive sites too; a template of OneDrive sites needs this. For a person, if the answer lacks an ordinary site, OneDrive sites are probably missing too, and the command exits 4 |
| `--sort <BY>` | Put the sites that use the most storage first, those with the most in old versions, those with the most files, or those that were last used the longest ago |
| `--usage` | Add when each site was last used, how many files it has, and who owns it, from the admin center's own list |
| `--inactive-days <DAYS>` | Only sites without any known activity in that many days, with --usage |

```text
Examples:
  spo admin site list
  spo admin site list --sort storage
  spo admin site list --sort versions
  spo admin site list --inactive-days 365 --sort storage
  spo admin site list --template GROUP#0 --json
  spo admin site list --with-onedrive

Needs:
  access level   admin-read
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator or Global Reader
An app that signs in as itself needs:
  access level   read
  Graph          Sites.Read.All
'spo doctor --for "admin site list"' checks these for your sign-in. Whether less would do is not known.

With --usage it needs:
  access level   admin-read
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator or Global Reader
'spo doctor --for "admin site list --usage"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin site admin add`

Make one person or group an administrator of a site. They then have full control of everything in it. The others stay as they are.

PERSON is the address that somebody signs in with, or a login name as 'spo admin site admins' shows it. --me names the account that you are signed in with: it is how an administrator of the tenant gets into a site that they cannot open. The plan has the command that undoes it.

It uses the interface of Microsoft's older client libraries, because SharePoint's newer one can only replace all the administrators at once.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site; not of a subsite |
| `<PERSON>` | The address that somebody signs in with, or a login name |
| `--me` | The account that you are signed in with |

```text
Examples:
  spo admin site admin add /sites/finance sam@contoso.example --dry-run
  spo admin site admin add /sites/finance --me --yes

Needs:
  access level   admin
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin site admin add"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin site admin remove`

Take one person or group away from the administrators of a site. The others stay as they are. They keep the access that they have in any other way. The last administrator of a site is never taken away.

SharePoint does not do it for an account that was deleted or disabled, and says that it does not know the person. For that there is --gone, which changes the entry that the site itself keeps. For that you have to be an administrator of the site: add yourself first with 'spo admin site admin add SITE --me'. Somebody whose account was deleted cannot be added again. SharePoint does not find a disabled one either, so expect the same until somebody enables it.

Afterwards the site itself is asked whether they are still an administrator: the administration's list of them has no total, so it does not show that somebody is gone. A site does not answer an account that may not open it. When you take yourself away, the site is asked just before as well: if it called you an administrator then and refuses you afterwards, that shows that it worked. On a site that you cannot open, the result for somebody else is unverified and the exit code 4, with the reason.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site; not of a subsite |
| `<PERSON>` | The address that somebody signs in with, or a login name |
| `--me` | The account that you are signed in with |
| `--gone` | Their account was deleted or disabled. Changes the site's own entry, and needs you to be an administrator of the site |

```text
Examples:
  spo admin site admin remove /sites/finance sam@contoso.example --dry-run
  spo admin site admin remove /sites/finance --me --yes
  spo admin site admin remove /sites/finance sam@contoso.example --gone --dry-run

Needs:
  access level   admin
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin site admin remove"' checks these for your sign-in. Whether less would do is not known.

With --gone it needs:
  access level   admin
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
  and permission on the site or file itself
'spo doctor --for "admin site admin remove --gone"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin site set`

Change who outside the organisation can be given access to a site, close it to changes or to everybody, or limit its storage. Only what you name is changed, and the plan has the command that gives the old values back.

Four options are about sharing links. --default-link-type, --default-link-permission and --default-link-existing-access choose what people are offered first when they share; 'none' follows the tenant. They can still choose another kind of link. --company-wide-links says whether the site forbids links for everybody in the organisation. The plan shows each as the number that SharePoint has, with Microsoft's name for it. SharePoint has newer settings beside the first two, which this command does not change, and the plan shows them. If SharePoint still shows the old value afterwards, or none, the command exits 4 and says so.

It is felt by everybody who uses the site. So you type the address of the site to approve it, and --yes works only together with --expect-digest and the digest of the plan.

A site cannot share more than the tenant allows. SharePoint takes no notice of a storage limit while the tenant manages storage by itself; the command then exits 4.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site; not of a subsite |
| `--sharing <SHARING>` | Who outside the organisation can be given access |
| `--lock <LOCK>` | Close the site to changes or to everybody, or open it |
| `--storage-limit-mb <MB>` | The most that the site may hold, in megabytes |
| `--storage-warning-mb <MB>` | When its administrators are warned, in megabytes |
| `--default-link-type <KIND>` | The kind of link that is offered first when somebody shares |
| `--default-link-permission <PERMISSION>` | What a link that is offered first allows |
| `--default-link-existing-access <ON|OFF>` | Offer first a link for people who have access already, which gives nobody access |
| `--company-wide-links <ENABLED|DISABLED>` | Whether the site forbids links for everybody in the organisation |

```text
Examples:
  spo admin site set /sites/finance --sharing nobody --dry-run
  spo admin site set /sites/finance --lock read-only
  spo admin site set /sites/finance --lock none
  spo admin site set /sites/finance --default-link-type people --default-link-permission view
  spo admin site set /sites/finance --company-wide-links disabled --dry-run

Needs:
  access level   admin
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin site set"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin site set-listed`

Change one setting of up to 200 sites under one plan: whether they forbid sharing links for everybody in the organisation. It does for a list what 'spo admin site set --company-wide-links' does for one site.

The file has the address or path of a site on each line; a line that begins with # is left out. It can also be the output of 'spo admin site list --json'.

The plan names every site with the value that it has, and what this means for links that exist. Sites that are so already are left out. If the file names a site that cannot be changed, nothing is sent. Every site is read again before the first request and after the last. There is one request for each site, and it stops at the first that SharePoint does not clearly accept: the report says which sites were changed.

To undo it, run it with --json and keep what it prints. Give it that file with the other value, and it changes back the sites that the first run changed, or may have changed if an answer was not clear, and no others. Links that people had may not work again. A site that had 0 (Unknown) gets 2 (NotDisabled), because 0 cannot be set.

You type 'disable' or 'enable' and the number of sites to approve it, such as 'disable 12', and --yes works only together with --expect-digest and the digest of the plan.

| Option | |
|---|---|
| `<FILE>` | File with the sites: an address or path on each line, the output of 'spo admin site list --json', or what this command printed with --json |
| `--company-wide-links <ENABLED|DISABLED>` | Whether the sites forbid links for everybody in the organisation |

```text
Examples:
  spo admin site set-listed sites.txt --company-wide-links disabled --dry-run
  spo admin site set-listed sites.txt --company-wide-links disabled --yes --expect-digest <DIGEST> --json > done.json
  spo admin site set-listed done.json --company-wide-links enabled --dry-run

Needs:
  access level   admin
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin site set-listed"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin site create`

Make a communication site, or a team site without a Microsoft 365 group. The command waits for about two minutes until the site is there, or longer if SharePoint asks for a wait.

It stops if a site or a deleted site has the address already. Sites with a group are made by making the group, in Microsoft Teams or Microsoft Entra.

| Option | |
|---|---|
| `<SITE>` | Address or path of the new site, such as /sites/finance |
| `--title <TITLE>` | The name that people see |
| `--template <TEMPLATE>` | What kind of site |
| `--owner <PERSON>` | Who owns it: an address that somebody signs in with. Without it, you do; an app has to name somebody |
| `--language <LCID>` | Its language, by Microsoft's number: 1033 is English. It cannot be changed later |

```text
Examples:
  spo admin site create /sites/finance --title Finance --dry-run
  spo admin site create /sites/finance --title Finance --template team --owner sam@contoso.example --yes

Needs:
  access level   admin
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin site create"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin site delete`

Delete a site, with its files, lists and subsites. SharePoint keeps it for 93 days, and 'spo admin deleted-site restore' brings it back.

You type the address of the site to approve it, and --yes works only together with --expect-digest and the digest of the plan. The root site, OneDrive sites, hubs, and sites that belong to a Microsoft 365 group or a team are refused.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site; not of a subsite |

```text
Examples:
  spo admin site delete /sites/finance --dry-run
  spo admin site delete /sites/finance

Needs:
  access level   admin
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin site delete"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin deleted-site list`

List the deleted sites of the tenant that can still be restored, and for how many days. SharePoint sends no title and no owner for them.

It reads every page of the list. If a page after the first fails, or SharePoint does not say that the list has ended, the command exits 4. It uses the SharePoint admin center's own interface, which Microsoft does not document.

```text
Examples:
  spo admin deleted-site list
  spo admin deleted-site list --json

Needs:
  access level   admin-read
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator or Global Reader
'spo doctor --for "admin deleted-site list"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin deleted-site restore`

Bring a deleted site back to its old address, with everything in it. SharePoint keeps deleted sites for 93 days. No other site may have the address.

A Microsoft 365 group is a separate thing and is not brought back with its site. If the site had one, the command shows the id of the group, which is restored in Microsoft Entra, within 30 days.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site; not of a subsite |

```text
Examples:
  spo admin deleted-site restore /sites/finance --dry-run
  spo admin deleted-site restore /sites/finance --yes

Needs:
  access level   admin
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin deleted-site restore"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin settings get`

Show the tenant-wide SharePoint and OneDrive settings that Microsoft Graph offers: sharing, site creation, storage limits, sync and retention.

With --all, show the settings that the SharePoint admin center's own interface sends instead, which are many more. SharePoint does not say whether they are all. Microsoft does not document that interface. Names and values are shown as SharePoint sends them, and they differ from Graph's: many choices are numbers there.

| Option | |
|---|---|
| `--all` | Show the settings that the SharePoint admin center's own interface sends, and not Graph's few |

```text
Examples:
  spo admin settings get
  spo admin settings get --json --results-only
  spo admin settings get --all

Needs:
  access level   admin-read
  Graph          SharePointTenantSettings.Read.All
  role           SharePoint Administrator or Global Reader
'spo doctor --for "admin settings get"' checks these for your sign-in.

With --all it needs:
  access level   admin-read
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator or Global Reader
'spo doctor --for "admin settings get --all"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin settings set`

Change one or more of the settings that 'spo admin settings get' shows without --all. Only what you name is changed, and the plan has the command that gives the old values back. A list takes its values with commas between them, and replaces the old list.

It is felt by the whole tenant. So you type the names of the settings to approve it, and --yes works only together with --expect-digest and the digest of the plan.

The app needs Graph's SharePointTenantSettings.ReadWrite.All. The set-up script adds it only with ACCESS=admin TENANT_SETTINGS=write.

| Option | |
|---|---|
| `--setting <NAME=VALUE>` | A setting as 'spo admin settings get' names it, and its new value; can be repeated |

```text
Examples:
  spo admin settings set --setting isLoopEnabled=false --dry-run
  spo admin settings set --setting sharingDomainRestrictionMode=allowList \
      --setting sharingAllowedDomainList=contoso.example,fabrikam.example

Needs:
  access level   admin
  Graph          SharePointTenantSettings.ReadWrite.All
  role           SharePoint Administrator
'spo doctor --for "admin settings set"' checks these for your sign-in.
```

## `spo admin app-grant list`

List the apps that were given a role on one site. An app whose permission is Sites.Selected can use only the sites that it has a role on.

Apps with a permission for every site are not in this list. A person needs the role SharePoint Administrator and full control of the site. An app needs the permission Sites.FullControl.All, or Sites.Selected and the role full-control on the site.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site |

```text
Examples:
  spo admin app-grant list /sites/finance
  spo admin app-grant list /sites/finance --json

Needs:
  access level   admin-read
  Graph          Sites.FullControl.All, for an app
                 or Sites.Selected and the role full-control
  role           SharePoint Administrator
  and, for a person, full control of the site
'spo doctor --for "admin app-grant list"' checks these for your sign-in.
```

## `spo admin app-grant add`

Give an app with the permission Sites.Selected a role on one site. The permission itself is given in Microsoft Entra, and without this role it opens nothing. An app that has a role on the site already is refused: remove that one first.

A person needs the role SharePoint Administrator and full control of the site. An app needs the permission Sites.FullControl.All, or Sites.Selected and the role full-control on the site. Such an app can let other apps in.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site |
| `--app <ID>` | The app's application (client) id |
| `--name <NAME>` | The app's name, which the list will show. Nothing checks it |
| `--role <ROLE>` | What the app may do on the site |

```text
Examples:
  spo admin app-grant add /sites/finance --app 00000000-0000-4000-8000-000000000007 \
      --name "Invoice reader" --role read --dry-run

Needs:
  access level   admin
  Graph          Sites.FullControl.All, for an app
                 or Sites.Selected and the role full-control
  role           SharePoint Administrator
  and, for a person, full control of the site
'spo doctor --for "admin app-grant add"' checks these for your sign-in.
```

## `spo admin app-grant remove`

Take away the role that an app has on one site. It then keeps only what other permissions give it.

A person needs the role SharePoint Administrator and full control of the site. An app needs the permission Sites.FullControl.All, or Sites.Selected and the role full-control on the site.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site |
| `--app <ID>` | The app's application (client) id |

```text
Examples:
  spo admin app-grant remove /sites/finance --app 00000000-0000-4000-8000-000000000007 --yes

Needs:
  access level   admin
  Graph          Sites.FullControl.All, for an app
                 or Sites.Selected and the role full-control
  role           SharePoint Administrator
  and, for a person, full control of the site
'spo doctor --for "admin app-grant remove"' checks these for your sign-in.
```

## `spo admin version-report show`

Read a version report that was downloaded to this computer, and show what different rules would delete, side by side: by age, by number, and by Microsoft's automatic limits. --by type and --by age show where the space is. Nothing is sent, and nothing is deleted.

Age counts from the day on which a version became an old one. A rule by age also counts everything from before 2023, because SharePoint then deletes that whatever the number of days. The size is that of the whole versions; how much of it SharePoint gives back can differ.

| Option | |
|---|---|
| `<PATH>` | The report, downloaded to this computer |
| `--by <BY>` | Which table to show |
| `--older-than-days <N>` | A rule: versions that have been old for more than N days [default: 90, 180, 365] |
| `--keep <N>` | A rule: all but the newest N old versions of each file [default: 10, 50, 100] |

```text
Examples:
  spo file download '/sites/finance/Private/versions.csv' --out versions.csv
  spo admin version-report show versions.csv
  spo admin version-report show versions.csv --keep 5 --keep 20 --older-than-days 400
  spo admin version-report show versions.csv --by type
```

## `spo admin version-report start`

Have SharePoint write a list of the old versions in a site into a new CSV file in that site: for each one its size, who made it and when, and when it would expire. Nothing is deleted.

FILE says where: the address or path of a file that does not exist yet, in a library of the site. The report is about the whole site collection. The report holds the names of all files and of the people who changed them. In our tests SharePoint let only the administrators of the site open it, but Microsoft advises to choose a folder that few people can open.

SharePoint makes the report in the background. That takes from minutes to days, and deleting the file stops it. 'spo admin version-report status' shows how far it is.

| Option | |
|---|---|
| `<FILE>` | Address or path of the CSV file |

```text
Examples:
  spo admin version-report start '/sites/finance/Private/versions.csv' --dry-run
  spo admin version-report start '/sites/finance/Private/versions.csv' --yes

Needs:
  access level   admin
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin version-report start"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin version-report status`

Show how far SharePoint is with a report that 'spo admin version-report start' asked for. Until it is finished the file holds only a part of the versions, and the command exits 4.

| Option | |
|---|---|
| `<FILE>` | Address or path of the CSV file |

```text
Examples:
  spo admin version-report status '/sites/finance/Private/versions.csv'
  spo admin version-report status '/sites/finance/Private/versions.csv' --json

Needs:
  access level   admin-read
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin version-report status"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin version-trim start`

Have SharePoint delete old versions of the files in one site, or with --library in one library of it. THIS CANNOT BE UNDONE: the versions go to no recycle bin. The current version of a file always stays.

Choose one rule. --keep N keeps the newest N old versions of each file; in a library with drafts it counts published versions, and keeps the drafts that were made since the last deleted one. --older-than-days N deletes versions older than that, and always every version from before 2023 as well. SharePoint seems to count from when a newer version replaced one; SharePoint takes no less than 30 days. --automatic applies Microsoft's automatic limits: it deletes what they have let expire, and sets a date for the rest.

Look first: 'spo admin version-report' shows what each rule would delete. SharePoint does the work in the background, which can take days on a large site. 'spo admin version-trim status' follows it, and 'cancel' stops it.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site; not of a subsite |
| `--library <TITLE>` | One library of the site, by its title, instead of all of them |
| `--keep <N>` | Delete all but the newest N old versions of each file |
| `--older-than-days <N>` | Delete versions older than N days, and all from before 2023 |
| `--automatic` | Delete what Microsoft's automatic limits have let expire |

```text
Examples:
  spo admin version-trim start /sites/finance --library Documents --keep 50 --dry-run
  spo admin version-trim start /sites/finance --older-than-days 365

Needs:
  access level   admin
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin version-trim start"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin version-trim status`

Show the last deletion of old versions that was asked for in a site, or with --library in one library: its rule, how many versions it has deleted, and how much storage that gave back. It exits 4 until everything is done, and also when it ended with a failure: the state tells.

A large site can take hours. SharePoint calls it New at first, then InProgress. The numbers rise in steps, and can stand still for minutes. 'spo admin site get' can show sooner how much storage the site uses now. The number for the whole tenant in 'spo admin storage' can be behind.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site; not of a subsite |
| `--library <TITLE>` | One library of the site, by its title, instead of all of them |

```text
Examples:
  spo admin version-trim status /sites/finance --library Documents

Needs:
  access level   admin-read
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin version-trim status"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin version-trim cancel`

Stop a deletion of old versions that is not finished. What was deleted before does not come back.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site; not of a subsite |
| `--library <TITLE>` | One library of the site, by its title, instead of all of them |

```text
Examples:
  spo admin version-trim cancel /sites/finance --library Documents --yes

Needs:
  access level   admin
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin version-trim cancel"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin version-limit show`

Show how many old versions of its files a library keeps, or with --all each library of the site. Limits of the tenant or the site are for libraries that are made later, so a library can have others than 'spo admin site get' shows.

--all needs a sign-in that can open the site, and exits 4 unless SharePoint treats it as an administrator of the site, because libraries could be missing. It leaves out hidden libraries and those of subsites.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site; not of a subsite |
| `--library <TITLE>` | One library, by its title |
| `--all` | Every library of the site that is not hidden |

```text
Examples:
  spo admin version-limit show /sites/finance --library Documents
  spo admin version-limit show /sites/finance --all

Needs:
  access level   admin-read
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin version-limit show"' checks these for your sign-in. Whether less would do is not known.

With --all it needs:
  access level   admin-read
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
  and permission on the site or file itself
'spo doctor --for "admin version-limit show --all"' checks these for your sign-in. Whether less would do is not known.
```

## `spo admin version-limit set`

Change how many old versions of its files a library keeps. --keep N keeps the newest N of each file, and with --expire-after-days D each new version is also deleted when it is D days old. --automatic leaves it to Microsoft, which thins out versions as they get older.

A LOWER LIMIT DELETES FOR GOOD, but not at once: each time somebody saves a file, SharePoint deletes about 20 of its old versions beyond the limit. They go to no recycle bin. Files that nobody saves keep theirs; for those there is 'spo admin version-trim'.

A library can have other limits for some types of files, such as pst. 'show' tells them, and this command does not change them. It works on one library that has versioning turned on. The limits of a whole site and of the tenant are not changed.

| Option | |
|---|---|
| `<SITE>` | Address or path of a site; not of a subsite |
| `--library <TITLE>` | The library, by its title |
| `--keep <N>` | Keep the newest N old versions of each file |
| `--expire-after-days <D>` | Keep each new version for D days only (default: without an end) |
| `--drafts-of <N>` | Keep drafts of the newest N published versions only, or 0 for all (default: as now) |
| `--automatic` | Let Microsoft decide by the age of a version |

```text
Examples:
  spo admin version-limit set /sites/finance --library Documents --keep 100 --dry-run
  spo admin version-limit set /sites/finance --library Documents --automatic

Needs:
  access level   admin
  SharePoint     AllSites.FullControl
  role           SharePoint Administrator
'spo doctor --for "admin version-limit set"' checks these for your sign-in. Whether less would do is not known.
```

## Options for every command

| Option | |
|---|---|
| `--json` | Print JSON, as {"results": ..., "count": ...} [env: SPO_JSON=true] |
| `--results-only` | With --json, print the results without the {results, count} envelope [env: SPO_RESULTS_ONLY=true] |
| `--plain` | Print lists as tab-separated values with no header row [env: SPO_PLAIN=true] |
| `--select <COLS>` | Table or --plain columns to print, by header name, comma-separated [env: SPO_SELECT] |
| `--account <EMAIL>` | Stored account to use, by its address or the upn recorded at sign-in, ignoring case (default: the default account) [env: SPO_ACCOUNT] |
| `--no-input` | Never prompt; a command that needs input fails instead [env: SPO_NO_INPUT=true] |
| `-v, --verbose` | Log each request and token refresh on stderr, without secrets, and say when a list has no total to compare [env: SPO_VERBOSE=true] |
| `--timeout <SECS>` | Timeout for each request, and for each wait for data in a download; 0 means 60, at most 600 [env: SPO_TIMEOUT] |
| `--trace <DIR>` | Record each request and answer as a JSON file in DIR, without tokens or request headers; the files hold tenant data [env: SPO_TRACE_DIR] |
| `--wrap-untrusted` | In JSON, wrap text that tenant users wrote (names, titles, descriptions, paths, addresses) in [UNTRUSTED:<id>] markers [env: SPO_WRAP_UNTRUSTED=true] |
| `--ca-bundle <FILE>` | Trust the certificates in this PEM file besides the system's, for a proxy that inspects TLS [env: SPO_CA_BUNDLE] |
| `--no-write` | Refuse every command that changes the tenant [env: SPO_NO_WRITE=true] |
| `--dry-run` | For a command that changes the tenant: show the plan and change nothing, even with --yes |
| `--yes` | Approve the change without being asked |
| `--expect-digest <DIGEST>` | Send the change only if its plan has this digest, which --dry-run shows; it still needs approval |

Give `--json` or `--plain`, not both. No option or variable changes which service is called.
