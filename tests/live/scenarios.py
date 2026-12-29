"""The scenarios. Each works in places of its own on two sites made for them, and starts by clearing those.

A step is a whole `spo` command with the exit code that it should have. What `spo` cannot do yet is done
with `call`, which is not recorded.
"""

import time

from tenant import HOST, SETTINGS, call

SITE, OTHER = "/sites/spo-live", "/sites/spo-live-2"
DOCS, OTHER_DOCS = f"{SITE}/Shared Documents", f"{OTHER}/Shared Documents"
KIM, SAM = SETTINGS["people"]
NOBODY = f"nobody.here@{SETTINGS['domain']}"


def ok(answer):
    status, body = answer
    if status >= 300:
        raise SystemExit(f"setup failed: {status} {body}")
    return body


def site(path, title):
    """Makes the site unless it is there, and waits until its groups have their names."""
    if call("GET", f"{path}/_api/web?$select=Id")[0] != 200:
        ok(call("POST", "/_api/SPSiteManager/create", {"request": {
            "Title": title, "Url": f"https://{HOST}{path}", "Lcid": 1033, "ShareByEmailEnabled": False,
            "WebTemplate": "SITEPAGEPUBLISHING#0", "Owner": SETTINGS["owner"]}}))
    for _ in range(60):
        status, group = call("GET", f"{path}/_api/web/AssociatedVisitorGroup?$select=Title")
        if status == 200 and group.get("Title") == f"{title} Visitors":
            return
        time.sleep(2)
    raise SystemExit("the site's groups did not get their names")


def sites():
    site(SITE, "Live")
    site(OTHER, "Live two")


def gone(path, web=SITE):
    """Removes a folder for good, if it is there."""
    call("POST", f"{web}/_api/web/GetFolderByServerRelativePath(decodedUrl='{path.replace(' ', '%20')}')",
         X_HTTP_Method="DELETE", If_Match="*")


def follow(web=SITE):
    """Lets the library follow the site again: a sharing link ends that."""
    ok(call("POST", f"{web}/_api/web/lists/getbytitle('Documents')/resetroleinheritance()"))


def files(spo):
    """Folders and files: create, upload, replace, read, rename, move, copy, delete, restore."""
    sites()
    here, there = f"{DOCS}/files", f"{OTHER_DOCS}/files"
    gone(here)
    gone(there, OTHER)
    spo("folder", "create", here, "--dry-run")
    spo("folder", "create", here, "--yes")
    spo("folder", "create", here, "--yes", expect=1)
    spo("folder", "create", f"{here}/sub", "--yes")
    spo("folder", "create", there, "--yes")
    spo("file", "upload", "{tmp}/a.txt", f"{here}/a.txt", "--yes", files={"a.txt": "first text\n"})
    spo("file", "upload", "{tmp}/a.txt", f"{here}/a.txt", "--yes", expect=1, files={"a.txt": "second text\n"})
    spo("file", "upload", "{tmp}/a.txt", f"{here}/a.txt", "--replace", "--yes", files={"a.txt": "second text\n"})
    spo("file", "upload", "{tmp}/b.txt", f"{here}/R&D #1 ü.txt", "--yes", files={"b.txt": "odd name\n"})
    spo("file", "list", here)
    spo("file", "get", f"{here}/a.txt")
    spo("file", "get", f"{here}/R&D #1 ü.txt")
    spo("file", "get", f"{here}/missing.txt", expect=1)
    spo("file", "versions", f"{here}/a.txt")
    spo("file", "download", f"{here}/a.txt", "--out", "{tmp}/down.txt")
    spo("file", "rename", f"{here}/a.txt", "c.txt", "--yes")
    spo("file", "move", f"{here}/c.txt", f"{here}/sub/c.txt", "--yes")
    spo("file", "copy", f"{here}/sub/c.txt", f"{here}/d.txt", "--yes")
    spo("file", "copy", f"{here}/sub/c.txt", f"{there}/c.txt", "--yes")
    spo("file", "copy", f"{here}/sub/c.txt", f"{there}/c.txt", "--yes", expect=1)
    spo("file", "delete", f"{here}/d.txt", "--yes")
    bin_ = spo("recycle-bin", "list", SITE)
    entry = next(row for row in bin_["results"] if row.get("name") == "d.txt")
    spo("recycle-bin", "restore", SITE, entry["id"], "--yes")
    spo("recycle-bin", "restore", SITE, entry["id"], "--yes", expect=1)
    spo("folder", "delete", f"{here}/sub", "--yes")
    spo("file", "list", here)


def groups(spo):
    """Who is in a SharePoint group."""
    sites()
    group = "Live Visitors"
    for person in (KIM, SAM):
        call("POST", f"{SITE}/_api/web/sitegroups/getbyname('Live%20Visitors')/users/removeByLoginName(@v)"
             f"?@v='i%3A0%23.f%7Cmembership%7C{person}'")
    spo("group", "list", SITE)
    spo("group", "member", "add", SITE, group, KIM, "--dry-run")
    spo("group", "member", "add", SITE, group, KIM, "--yes")
    spo("group", "member", "add", SITE, group, KIM, "--yes", expect=1)
    spo("group", "member", "add", SITE, group, NOBODY, "--yes", expect=1)
    spo("group", "member", "add", SITE, "No such group", KIM, "--yes", expect=1)
    spo("group", "members", SITE, group)
    spo("group", "member", "remove", SITE, group, KIM, "--yes")
    spo("group", "member", "remove", SITE, group, KIM, "--yes", expect=1)
    spo("group", "members", SITE, group)


def access(spo):
    """Permissions of their own on a folder and a file."""
    sites()
    here = f"{DOCS}/access"
    gone(here)
    follow()
    ok(call("POST", f"{SITE}/_api/web/ensureuser", {"logonName": f"i:0#.f|membership|{KIM}"}))
    spo("folder", "create", here, "--yes")
    spo("file", "upload", "{tmp}/a.txt", f"{here}/a.txt", "--yes", files={"a.txt": "text\n"})
    spo("access", "mine", here)
    spo("access", "show", here)
    spo("access", "grant", here, "--person", KIM, "--role", "Read", "--yes", expect=1)
    spo("access", "break-inheritance", here, "--dry-run")
    spo("access", "break-inheritance", here, "--yes")
    spo("access", "break-inheritance", here, "--yes", expect=1)
    spo("access", "grant", here, "--person", KIM, "--role", "Read", "--yes")
    spo("access", "grant", here, "--person", KIM, "--role", "Read", "--yes", expect=1)
    spo("access", "grant", here, "--person", KIM, "--role", "Edit", "--yes")
    spo("access", "grant", here, "--person", KIM, "--role", "No such role", "--yes", expect=1)
    spo("access", "grant", here, "--person", NOBODY, "--role", "Read", "--yes", expect=1)
    spo("access", "break-inheritance", f"{here}/a.txt", "--yes")
    spo("access", "revoke", here, "--person", KIM, "--yes", expect=1)
    spo("access", "revoke", here, "--person", KIM, "--role", "Read", "--yes")
    spo("access", "show", here)
    spo("access", "show", f"{here}/a.txt")
    spo("access", "broken", SITE, "--list", "Documents")
    spo("access", "restore-inheritance", here, "--yes")
    spo("access", "show", f"{here}/a.txt")
    spo("access", "restore-inheritance", f"{here}/a.txt", "--yes")
    spo("access", "restore-inheritance", f"{here}/a.txt", "--yes", expect=1)
    spo("access", "break-inheritance", DOCS, "--yes")
    spo("access", "grant", DOCS, "--person", KIM, "--role", "Read", "--yes")
    spo("access", "revoke", DOCS, "--person", KIM, "--role", "Read", "--yes")
    spo("access", "restore-inheritance", DOCS, "--yes")


def links(spo):
    """Sharing links: for the organisation, for people, for anyone; one from a folder above."""
    sites()
    here, open_ = f"{DOCS}/links", "/Shared Documents/spo-live-links"
    gone(here)
    gone(open_, "")
    follow()
    spo("folder", "create", here, "--yes")
    spo("file", "upload", "{tmp}/a.txt", f"{here}/a.txt", "--yes", files={"a.txt": "text\n"})
    spo("link", "list", f"{here}/a.txt")
    spo("link", "create", f"{here}/a.txt", "--scope", "organization", "--dry-run")
    one = spo("link", "create", f"{here}/a.txt", "--scope", "organization", "--yes")["results"]["result"]["id"]
    spo("link", "create", f"{here}/a.txt", "--scope", "organization", "--yes")
    spo("link", "create", f"{here}/a.txt", "--scope", "organization", "--type", "edit",
        "--expires", "2036-01-31T09:00:00Z", "--yes")
    spo("link", "create", f"{here}/a.txt", "--scope", "people", "--to", SAM, "--yes")
    spo("link", "create", f"{here}/a.txt", "--scope", "people", "--to", KIM, "--to", SAM, "--yes")
    spo("link", "create", f"{here}/a.txt", "--scope", "people", "--to", NOBODY, "--yes", expect=None)
    spo("link", "create", f"{here}/a.txt", "--scope", "anyone", "--yes", expect=1)
    above = spo("link", "create", here, "--scope", "organization", "--yes")["results"]["result"]["id"]
    spo("link", "list", f"{here}/a.txt")
    spo("link", "revoke", f"{here}/a.txt", "--id", above, "--yes", expect=1)
    spo("link", "revoke", here, "--id", above, "--yes")
    spo("link", "revoke", f"{here}/a.txt", "--id", one, "--yes")
    spo("link", "revoke", f"{here}/a.txt", "--id", one, "--yes", expect=1)
    spo("access", "show", f"{here}/a.txt")
    # One link was enough to give the whole library permissions of its own.
    spo("access", "broken", SITE, "--list", "Documents")
    spo("access", "restore-inheritance", DOCS, "--yes")
    # The first site of the tenant lets anyone in.
    spo("folder", "create", open_, "--yes")
    spo("file", "upload", "{tmp}/a.txt", f"{open_}/a.txt", "--yes", files={"a.txt": "text\n"})
    public = spo("link", "create", f"{open_}/a.txt", "--scope", "anyone", "--expires", "2036-01-31T09:00:00Z",
                 "--yes")["results"]["result"]["id"]
    spo("link", "list", f"{open_}/a.txt")
    spo("link", "revoke", f"{open_}/a.txt", "--id", public, "--yes")
    spo("folder", "delete", open_, "--yes")


def new_list(title, fields):
    call("POST", f"{SITE}/_api/web/lists/getbytitle('{title}')", X_HTTP_Method="DELETE", If_Match="*")
    made = ok(call("POST", f"{SITE}/_api/web/lists", {"Title": title, "BaseTemplate": 100}))
    for xml in fields:
        ok(call("POST", f"{SITE}/_api/web/lists/getbytitle('{title}')/fields/createfieldasxml",
                {"parameters": {"SchemaXml": xml, "Options": 8}}))
    return made["Id"]


def rows(spo):
    """Rows of a list, with a column of every type that spo writes and some that it does not."""
    sites()
    ok(call("POST", f"{SITE}/_api/web/ensureuser", {"logonName": f"i:0#.f|membership|{KIM}"}))
    ok(call("POST", f"{SITE}/_api/web/ensureuser", {"logonName": f"i:0#.f|membership|{SAM}"}))
    other = new_list("LiveOther", [])
    for title in ("North", "South"):
        ok(call("POST", f"{SITE}/_api/web/lists/getbytitle('LiveOther')/items", {"Title": title}))
    new_list("Live", [
        '<Field Type="Text" DisplayName="Code" Name="Code"/>',
        '<Field Type="Note" DisplayName="Notes" Name="Notes" NumLines="6" RichText="FALSE"/>',
        '<Field Type="Number" DisplayName="Amount" Name="Amount"/>',
        '<Field Type="Currency" DisplayName="Price" Name="Price" LCID="1033"/>',
        '<Field Type="Boolean" DisplayName="Done" Name="Done"><Default>0</Default></Field>',
        '<Field Type="DateTime" DisplayName="Due" Name="Due" Format="DateTime"/>',
        '<Field Type="Choice" DisplayName="State" Name="State"><CHOICES><CHOICE>New</CHOICE><CHOICE>Old</CHOICE></CHOICES></Field>',
        '<Field Type="MultiChoice" DisplayName="Tags" Name="Tags"><CHOICES><CHOICE>Red</CHOICE><CHOICE>Blue</CHOICE></CHOICES></Field>',
        '<Field Type="URL" DisplayName="Page" Name="Page" Format="Hyperlink"/>',
        '<Field Type="User" DisplayName="Keeper" Name="Keeper" List="UserInfo"/>',
        '<Field Type="UserMulti" DisplayName="Team" Name="Team" List="UserInfo" Mult="TRUE"/>',
        f'<Field Type="Lookup" DisplayName="Region" Name="Region" List="{{{other}}}" ShowField="Title"/>',
        f'<Field Type="LookupMulti" DisplayName="Regions" Name="Regions" List="{{{other}}}" ShowField="Title" Mult="TRUE"/>',
        '<Field Type="Calculated" DisplayName="Twice" Name="Twice" ResultType="Number"><Formula>=Amount*2</Formula>'
        '<FieldRefs><FieldRef Name="Amount"/></FieldRefs></Field>',
        '<Field Type="Text" DisplayName="Must" Name="Must" Required="TRUE"/>'])
    spo("list", "list", SITE)
    spo("list", "get", SITE, "Live")
    spo("list", "fields", SITE, "Live")
    full = ["Title=One", "Code=A-1", "Notes=Two\nlines", "Amount=12.5", "Price=9.99", "Done=true",
            "Due=2026-01-31T09:00:00Z", "State=New", "Tags=Red", "Tags=Blue", "Page=https://contoso.example/ A page",
            f"Keeper={KIM}", f"Team={KIM}", f"Team={SAM}", "Region=1", "Regions=1", "Regions=2", "Must=yes"]
    fields = [part for field in full for part in ("--field", field)]
    spo("item", "create", SITE, "Live", *fields, "--dry-run")
    row = spo("item", "create", SITE, "Live", *fields, "--yes")
    number = str(row["results"]["result"]["id"])
    spo("item", "get", SITE, "Live", number)
    spo("item", "create", SITE, "Live", "--field", "Title=Two", "--yes", expect=None)
    spo("item", "create", SITE, "Live", "--field", "Title=Three", "--field", "State=Unheard", "--field", "Must=x",
        "--yes", expect=None)
    spo("item", "create", SITE, "Live", "--field", "Title=Four", "--field", "Twice=4", "--yes", expect=1)
    spo("item", "create", SITE, "Live", "--field", "Title=Five", "--field", "Region=99", "--field", "Must=x", "--yes",
        expect=None)
    spo("item", "create", SITE, "Live", "--field", "Title=Six", "--field", f"Keeper={NOBODY}", "--yes", expect=1)
    spo("item", "set", SITE, "Live", number, "--field", "Amount=20", "--field", "Price=1", "--field", "Done=false",
        "--yes")
    empty = [part for name in ("Code", "Notes", "Price", "Due", "State", "Tags", "Page", "Keeper", "Team", "Region",
                               "Regions") for part in ("--field", f"{name}=")]
    spo("item", "set", SITE, "Live", number, *empty, "--yes")
    spo("item", "get", SITE, "Live", number)
    spo("item", "list", SITE, "Live")
    spo("item", "delete", SITE, "Live", number, "--yes")
    spo("item", "get", SITE, "Live", number, expect=1)


def reading(spo):
    """Sites, a site of a Microsoft 365 group among them, and what the caller may do there."""
    sites()
    team = "/sites/allcompany"
    spo("site", "get", SITE)
    spo("site", "get", team)
    spo("site", "get", "/sites/no-such-site", expect=1)
    spo("site", "admins", SITE)
    spo("site", "admins", team)
    spo("access", "mine", SITE)
    spo("access", "show", SITE)
    spo("access", "show", team)
    spo("access", "show", f"{team}/Shared Documents")
    spo("group", "list", team)
    spo("list", "list", team)
    spo("file", "list", f"{team}/Shared Documents")
    spo("recycle-bin", "list", OTHER)


def search(spo):
    """What Microsoft's search finds. On a tenant made that day it answers HTTP 500."""
    spo("site", "list")
    spo("search", "text")


def administration(spo):
    """What an administrator of the tenant can read."""
    sites()
    spo("admin", "settings", "get")
    spo("admin", "settings", "get", "--all")
    spo("admin", "site", "list")
    spo("admin", "site", "list", "--with-onedrive")
    spo("admin", "site", "list", "--template", "SITEPAGEPUBLISHING#0")
    spo("admin", "site", "get", SITE)
    spo("admin", "site", "get", "/sites/no-such-site", expect=1)
    spo("admin", "site", "admins", SITE)
    spo("admin", "deleted-site", "list")


ALL = {"files": files, "groups": groups, "access": access, "links": links, "rows": rows, "reading": reading,
       "administration": administration}
# Has to be named to be run, until the test tenant's search works.
NAMED = {"search": search}
