"""The scenarios. Each works in places of its own on two sites made for them, and starts by clearing those.

A step is a whole `spo` command with the exit code that it should have. What `spo` cannot do yet is done
with `call`, which is not recorded.
"""

import csv
import io
import json
import subprocess
import time
from urllib.parse import quote

from tenant import HOST, NAME, SETTINGS, call, graph_roles

SITE, OTHER = "/sites/spo-live", "/sites/spo-live-2"
DOCS, OTHER_DOCS = f"{SITE}/Shared Documents", f"{OTHER}/Shared Documents"
KIM, SAM = SETTINGS["people"]
TENANT = f"https://{NAME}-admin.sharepoint.com/_api/SPO.Tenant"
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


def link_groups(web):
    """The groups of sharing links. They stay when the file is gone, and each run would add more."""
    groups = ok(call("GET", f"{web}/_api/web/sitegroups?$select=Id,Title"))["value"]
    return {group["Id"] for group in groups if group["Title"].startswith("SharingLinks.")}


def forget_links(web, before):
    """Removes the groups of the links that were made since `before`."""
    for group in link_groups(web) - before:
        ok(call("POST", f"{web}/_api/web/sitegroups/removebyid({group})"))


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
    # The member is asked for alone afterwards. That was a 404 for an app and for a person, and the check `verified`.
    spo("group", "member", "remove", SITE, group, KIM, "--yes")
    spo("group", "member", "remove", SITE, group, KIM, "--yes", expect=1)
    spo("group", "members", SITE, group)


def access(spo):
    """Permissions of their own on a folder and a file."""
    spo.account = SETTINGS["app"]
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


def row_access(spo):
    """Permissions of one row of a list, and how they stay when the access to the list is taken away."""
    spo.account = SETTINGS["app"]
    web, title = f"{SITE}/_api/web", "LiveRowAccess"
    mark = "Made by tests/live, and removed by it"
    status, found = call("GET", f"{web}/lists/getbytitle('{title}')?$select=Description")
    if status == 200:
        if found["Description"] != mark:
            raise SystemExit(f"the list {title} is not from an earlier run, so it was left alone")
        ok(call("POST", f"{web}/lists/getbytitle('{title}')", X_HTTP_Method="DELETE", If_Match="*"))
    ok(call("POST", f"{web}/lists", {"Title": title, "BaseTemplate": 100, "Description": mark}))
    ok(call("POST", f"{web}/lists/getbytitle('{title}')/items", {"Title": "made up"}))
    here = f"{SITE}/Lists/{title}"
    row = f"{here}/1_.000"
    kim = ["--person", KIM, "--role", "Read"]
    spo("access", "show", f"https://{HOST}{here}/DispForm.aspx?ID=1", expect=1)
    spo("access", "break-inheritance", here, "--yes")
    spo("access", "grant", here, *kim, "--yes")
    spo("access", "break-inheritance", row, "--yes")
    spo("access", "broken", SITE, "--list", title)
    spo("access", "revoke", here, *kim, "--yes")
    spo("access", "show", row)
    spo("access", "mine", row)
    spo("access", "revoke", row, *kim, "--yes")
    spo("access", "restore-inheritance", row, "--yes")
    ok(call("POST", f"{web}/lists/getbytitle('{title}')", X_HTTP_Method="DELETE", If_Match="*"))


def links(spo):
    """Sharing links: for the organisation, for people, for anyone; one from a folder above."""
    spo.account = SETTINGS["app"]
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
    for_sam = spo("link", "create", f"{here}/a.txt", "--scope", "people", "--to", SAM, "--yes")["results"]["result"]["id"]
    for_two = spo("link", "create", f"{here}/a.txt", "--scope", "people", "--to", KIM, "--to", SAM,
                  "--type", "edit", "--yes")["results"]["result"]["id"]
    spo("link", "create", f"{here}/a.txt", "--scope", "people", "--to", NOBODY, "--yes", expect=None)
    spo("link", "create", f"{here}/a.txt", "--scope", "anyone", "--yes", expect=1)
    above = spo("link", "create", here, "--scope", "organization", "--yes")["results"]["result"]["id"]
    spo("link", "list", f"{here}/a.txt")
    spo("link", "revoke", f"{here}/a.txt", "--id", above, "--yes", expect=1)
    spo("link", "revoke", here, "--id", above, "--yes")
    spo("link", "revoke", f"{here}/a.txt", "--id", one, "--yes")
    spo("link", "revoke", f"{here}/a.txt", "--id", one, "--yes", expect=1)
    # The plan says that the other link still lets one of them in, and then only that a link for the organisation is left.
    spo("link", "revoke", f"{here}/a.txt", "--id", for_sam, "--yes")
    spo("link", "revoke", f"{here}/a.txt", "--id", for_two, "--dry-run")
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
    spo("list", "fields", SITE, "Live", "--own")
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
    """What Microsoft's search finds. A tenant made that day answers HTTP 500."""
    # The index can count more than it sends, and `spo` then exits 4.
    spo("search", "Live", expect=(0, 4))
    spo("search", "Live", "--limit", "3")
    spo("search", "Live", "--limit", "200", expect=(0, 4))
    spo("search", "nothing-has-this-name", "--limit", "200")


def rules(spo):
    """A list and a library with a rule of their own that refuses what comes. Both say so with HTTP 500."""
    sites()
    spo.account = SETTINGS["app"]
    web, source = f"{SITE}/_api/web", f"{DOCS}/rules"
    titles = {"Rule": 100, "RuleFiles": 101}

    def clear():
        for title in titles:
            call("POST", f"{web}/lists/getbytitle('{title}')", X_HTTP_Method="DELETE", If_Match="*")
        gone(source)

    clear()
    for title, kind in titles.items():
        ok(call("POST", f"{web}/lists", {"Title": title, "BaseTemplate": kind}))
    ok(call("POST", f"{web}/lists/getbytitle('Rule')/items", {"Title": "before the rule"}))
    for title in titles:
        formula = '=[Title]="good"' if title == "Rule" else "=1=2"
        ok(call("POST", f"{web}/lists/getbytitle('{title}')",
                {"ValidationFormula": formula, "ValidationMessage": "Not here"}, X_HTTP_Method="MERGE", If_Match="*"))
    spo("folder", "create", source, "--yes")
    spo("file", "upload", "{tmp}/a.txt", f"{source}/a.txt", "--yes", files={"a.txt": "a text\n"})
    spo("item", "create", SITE, "Rule", "--field", "Title=good", "--yes")
    spo("item", "create", SITE, "Rule", "--field", "Title=bad", "--yes", expect=1)
    spo("item", "set", SITE, "Rule", "1", "--field", "Title=bad", "--yes", expect=1)
    spo("item", "list", SITE, "Rule")
    spo("file", "upload", "{tmp}/b.txt", f"{SITE}/RuleFiles/b.txt", "--yes", expect=4, files={"b.txt": "b text\n"})
    spo("file", "copy", f"{source}/a.txt", f"{SITE}/RuleFiles/a.txt", "--yes", expect=4)
    clear()


def teams(spo):
    """A site under /teams/, from its making to its end."""
    sites()
    spo.account = SETTINGS["app"]
    here, address = "/teams/spo-live-made", f"https://{HOST}/teams/spo-live-made"
    status, found = call("POST", f"{TENANT}/GetSitePropertiesByUrl", {"url": address, "includeDetail": False})
    if status == 200:
        raise SystemExit(f"{here} is there already. If it is from an earlier run, delete it first")
    docs, copy = f"{here}/Shared Documents", f"{DOCS}/from-teams.txt"
    call("POST", f"{SITE}/_api/web/GetFileByServerRelativePath(decodedUrl='{copy.replace(' ', '%20')}')",
         X_HTTP_Method="DELETE", If_Match="*")
    spo("admin", "site", "create", here, "--title", "Under teams", "--template", "team", "--owner", SETTINGS["owner"],
        "--yes")
    spo("site", "get", here)
    spo("folder", "create", f"{docs}/one", "--yes")
    spo("file", "upload", "{tmp}/a.txt", f"{docs}/one/a.txt", "--yes", files={"a.txt": "a text\n"})
    spo("file", "get", f"https://{HOST}{here}/Shared%20Documents/one/a.txt")
    spo("list", "list", here)
    spo("file", "copy", f"{docs}/one/a.txt", copy, "--yes")
    spo("file", "delete", copy, "--yes")
    # The administration learns late when the content last changed, and that makes another plan of it.
    time.sleep(120)
    spo("admin", "site", "delete", here, "--dry-run")
    spo("admin", "site", "delete", here, "--yes", "--expect-digest", "{digest}")
    ok(call("POST", f"{TENANT}/RemoveDeletedSite", {"siteUrl": address}))


def site_list(spo):
    """The search for sites. On a new tenant it found none for a while after `search` did."""
    spo("site", "list")
    spo("site", "list", "live")


def administration(spo):
    """What an administrator of the tenant can read."""
    sites()
    spo("admin", "settings", "get")
    spo("admin", "settings", "get", "--all")
    spo("admin", "site", "list")
    spo("admin", "site", "list", "--with-onedrive")
    spo("admin", "site", "list", "--template", "SITEPAGEPUBLISHING#0")
    spo("admin", "site", "list", "--sort", "versions")
    spo("admin", "storage")
    spo("admin", "site", "get", SITE)
    spo("admin", "site", "get", "/sites/no-such-site", expect=1)
    spo("admin", "site", "admins", SITE)
    spo("admin", "deleted-site", "list")


def channel(spo):
    """A team, and a private channel of it, which has a site of its own with its own members."""
    quiet = SETTINGS["channel"]
    spo("site", "get", quiet)
    spo("site", "admins", quiet)
    spo("access", "mine", quiet)
    spo("access", "show", quiet)
    spo("access", "show", f"{quiet}/Shared Documents")
    spo("group", "list", quiet)
    spo("file", "list", f"{quiet}/Shared Documents")
    spo("folder", "create", f"{quiet}/Shared Documents/live", "--yes")
    spo("folder", "delete", f"{quiet}/Shared Documents/live", "--yes")
    spo("admin", "site", "get", quiet)
    spo("doctor", "--site", quiet)


def lock(web, state):
    """Locks or unlocks a site, and waits until it counts."""
    admin = f"https://{SETTINGS['name']}-admin.sharepoint.com/_api/SPO.Tenant"
    url = {"url": f"https://{HOST}{web}", "includeDetail": False}
    known = ok(call("POST", f"{admin}/GetSitePropertiesByUrl", url))
    ok(call("PATCH", f"{admin}/sites('{known['SiteId']}')", {"LockState": state}))
    for _ in range(60):
        now = ok(call("POST", f"{admin}/GetSitePropertiesByUrl", url))
        if now["LockState"] == state and now["Status"] == "Active":
            return time.sleep(5)
        time.sleep(2)
    raise SystemExit("the lock did not change")


def locked(spo):
    """What a site that is read-only, and one that is closed, answer."""
    sites()
    here = f"{OTHER_DOCS}/locked"
    lock(OTHER, "Unlock")
    gone(here, OTHER)
    try:
        spo("folder", "create", here, "--yes")
        spo("file", "upload", "{tmp}/a.txt", f"{here}/a.txt", "--yes", files={"a.txt": "text\n"})
        lock(OTHER, "ReadOnly")
        spo("admin", "site", "get", OTHER)
        spo("site", "get", OTHER)
        spo("access", "mine", OTHER)
        spo("file", "get", f"{here}/a.txt")
        spo("file", "upload", "{tmp}/a.txt", f"{here}/b.txt", "--yes", files={"a.txt": "text\n"}, expect=1)
        spo("folder", "create", f"{here}/sub", "--yes", expect=1)
        spo("file", "delete", f"{here}/a.txt", "--yes", expect=1)
        spo("link", "create", f"{here}/a.txt", "--scope", "organization", "--yes", expect=1)
        spo("access", "break-inheritance", here, "--yes", expect=1)
        spo("doctor", "--site", OTHER, expect=None)
        lock(OTHER, "NoAccess")
        spo("admin", "site", "get", OTHER)
        spo("site", "get", OTHER, expect=1)
        spo("access", "mine", OTHER, expect=1)
        spo("file", "get", f"{here}/a.txt", expect=1)
        spo("list", "list", OTHER, expect=1)
        spo("folder", "create", f"{here}/sub", "--yes", expect=1)
        spo("doctor", "--site", OTHER, expect=None)
    finally:
        lock(OTHER, "Unlock")


def guest(spo):
    """Somebody from outside, who was invited to the organisation and has not answered yet."""
    sites()
    here, pat = f"{DOCS}/guest", SETTINGS["guest"]
    login = f"i:0#.f|membership|{pat.replace('@', '_')}#ext#@{SETTINGS['domain']}"
    gone(here)
    follow()
    group = ok(call("GET", f"{SITE}/_api/web/AssociatedVisitorGroup?$select=Id"))["Id"]
    call("POST", f"{SITE}/_api/web/sitegroups({group})/users/removeByLoginName(@u)?@u='{quote(login)}'")
    spo("folder", "create", here, "--yes")
    spo("file", "upload", "{tmp}/a.txt", f"{here}/a.txt", "--yes", files={"a.txt": "text\n"})
    spo("group", "member", "add", SITE, "Live Visitors", pat, "--yes", expect=None)
    spo("group", "member", "add", SITE, "Live Visitors", login, "--yes", expect=None)
    spo("group", "members", SITE, "Live Visitors")
    spo("group", "member", "remove", SITE, "Live Visitors", pat, "--yes", expect=None)
    spo("group", "member", "remove", SITE, "Live Visitors", login, "--yes", expect=None)
    spo("link", "create", f"{here}/a.txt", "--scope", "people", "--to", pat, "--yes", expect=None)
    # That site allows nobody from outside. The first site of the tenant does.
    open_ = "/Shared Documents/spo-live-guest"
    gone(open_, "")
    spo("folder", "create", open_, "--yes")
    spo("file", "upload", "{tmp}/a.txt", f"{open_}/a.txt", "--yes", files={"a.txt": "text\n"})
    spo("link", "create", f"{open_}/a.txt", "--scope", "people", "--to", pat, "--yes")
    spo("link", "list", f"{open_}/a.txt")
    spo("folder", "delete", open_, "--yes")


def outside(spo):
    """What people outside can open, on the first site of the tenant, which lets anyone in."""
    spo.account = SETTINGS["app"]
    # Whether `spo` looks inside groups of the directory depends on it.
    spo.graph_scope = graph_roles()
    here, pat = "/Shared Documents/spo-live-outside", SETTINGS["guest"]
    gone(here, "")
    follow("")
    before = link_groups("")
    spo("access", "outside", "/")
    spo("folder", "create", here, "--yes")
    for name in ("anyone", "guest", "company", "deleted"):
        spo("file", "upload", "{tmp}/a.txt", f"{here}/{name}.txt", "--yes", files={"a.txt": "text\n"})
    spo("link", "create", f"{here}/anyone.txt", "--scope", "anyone", "--yes")
    spo("link", "create", f"{here}/guest.txt", "--scope", "people", "--to", pat, "--yes")
    spo("link", "create", f"{here}/company.txt", "--scope", "organization", "--yes")
    spo("link", "create", f"{here}/deleted.txt", "--scope", "anyone", "--yes")
    spo("file", "delete", f"{here}/deleted.txt", "--yes")
    # A link for the organisation whose kind does not say so. `spo` cannot make one.
    spo("file", "upload", "{tmp}/a.txt", f"{here}/wide.docx", "--yes", files={"a.txt": "text\n"})
    wide = ok(call("GET", f"https://graph.microsoft.com/v1.0/sites/{HOST}/drive/root:{quote(here.removeprefix('/Shared Documents'))}/wide.docx"))
    ok(call("POST", f"https://graph.microsoft.com/v1.0/drives/{wide['parentReference']['driveId']}/items/{wide['id']}/createLink",
            {"type": "blocksDownload", "scope": "organization"}))
    spo("access", "outside", "/")
    spo("access", "outside", "/", "--include-organization")
    gone(here, "")
    follow("")
    forget_links("", before)


def outside_people(spo):
    """Two links for a guest, which are read in one request."""
    spo.account = SETTINGS["app"]
    here, pat = "/Shared Documents/spo-live-guests", SETTINGS["guest"]
    gone(here, "")
    follow("")
    before = link_groups("")
    spo("folder", "create", here, "--yes")
    for name in ("one", "two"):
        spo("file", "upload", "{tmp}/a.txt", f"{here}/{name}.txt", "--yes", files={"a.txt": "text\n"})
        spo("link", "create", f"{here}/{name}.txt", "--scope", "people", "--to", pat, "--yes")
    spo("access", "outside", "/")
    gone(here, "")
    follow("")
    forget_links("", before)


def listed_links(spo):
    """Several links that end under one plan, from what `access outside` says. One is that of a folder."""
    spo.account = SETTINGS["app"]
    here = "/Shared Documents/spo-live-listed"
    gone(here, "")
    follow("")
    before = link_groups("")
    spo("folder", "create", here, "--yes")
    spo("link", "create", here, "--scope", "anyone", "--yes")
    for name in ("one", "two"):
        spo("file", "upload", "{tmp}/a.txt", f"{here}/{name}.txt", "--yes", files={"a.txt": "text\n"})
        spo("link", "create", f"{here}/{name}.txt", "--scope", "anyone", "--yes")
    found = spo("access", "outside", "/")["results"]["access"]
    links = [{"path": each["path"], "linkId": each["linkId"]} for each in found
             if each["linkId"] and f"{each['path']}/".startswith(f"{here}/")]
    listed = {"links.json": json.dumps(links)}
    spo("link", "revoke-listed", "{tmp}/links.json", "--dry-run", files=listed)
    spo("link", "revoke-listed", "{tmp}/links.json", "--yes", "--expect-digest", "{digest}", files=listed)
    spo("link", "revoke-listed", "{tmp}/links.json", "--yes", files=listed, expect=1)
    spo("access", "outside", "/")
    gone(here, "")
    follow("")
    forget_links("", before)


def columns(spo):
    """Columns that a library has beside the ones that every file has."""
    sites()
    here = f"{DOCS}/columns"
    gone(here)
    follow()
    for name, xml in {
            "LiveNote": '<Field Type="Text" DisplayName="LiveNote" Name="LiveNote"/>',
            "LiveCount": '<Field Type="Number" DisplayName="LiveCount" Name="LiveCount"/>',
            "LiveState": '<Field Type="Choice" DisplayName="LiveState" Name="LiveState"><CHOICES><CHOICE>New</CHOICE>'
                         '<CHOICE>Old</CHOICE></CHOICES></Field>',
            "LiveDue": '<Field Type="DateTime" DisplayName="LiveDue" Name="LiveDue" Format="DateTime"/>'}.items():
        fields = f"{SITE}/_api/web/lists/getbytitle('Documents')/fields"
        if call("GET", f"{fields}/getbyinternalnameortitle('{name}')?$select=Id")[0] != 200:
            ok(call("POST", f"{fields}/createfieldasxml", {"parameters": {"SchemaXml": xml, "Options": 8}}))
    spo("folder", "create", here, "--yes")
    spo("file", "upload", "{tmp}/a.txt", f"{here}/a.txt", "--yes", files={"a.txt": "text\n"})
    path = quote(f"{here}/a.txt")
    row = str(ok(call("GET", f"{SITE}/_api/web/GetFileByServerRelativePath(decodedUrl='{path}')/ListItemAllFields"
                             "?$select=Id"))["Id"])
    spo("item", "get", SITE, "Documents", row)
    spo("item", "set", SITE, "Documents", row, "--field", "LiveNote=A note", "--field", "LiveCount=2.5",
        "--field", "LiveState=Old", "--field", "LiveDue=2026-01-31T09:00:00Z", "--field", "Title=A title", "--yes")
    spo("item", "set", SITE, "Documents", row, "--field", "LiveNote=", "--field", "LiveCount=", "--field",
        "LiveState=", "--field", "LiveDue=", "--yes")
    spo("item", "get", SITE, "Documents", row)
    spo("file", "get", f"{here}/a.txt")


def empty_bin(spo):
    """Deletes for good all that is in the recycle bin of the second site, for which there is no way back."""
    spo.account = SETTINGS["app"]
    sites()
    empty = ["recycle-bin", "empty", OTHER]
    folder = f"{OTHER_DOCS}/bin"
    gone(folder, OTHER)
    spo("folder", "create", folder, "--yes")
    for name in ("one", "two", "three"):
        spo("file", "upload", "{tmp}/a.txt", f"{folder}/{name}.txt", "--yes", files={"a.txt": f"{name}\n" * 500})
    spo("file", "delete", f"{folder}/one.txt", "--yes")
    spo("file", "delete", f"{folder}/two.txt", "--yes")
    spo("folder", "delete", folder, "--yes")
    spo("recycle-bin", "list", OTHER)
    spo(*empty, "--older-than-days", "93", "--yes", expect=1)
    spo(*empty, "--stage", "2", "--yes", expect=1)
    spo(*empty, "--yes", expect=3)
    first = spo("recycle-bin", "list", OTHER)["results"][0]["id"]
    ok(call("POST", f"{OTHER}/_api/site/RecycleBin/MoveToSecondStageByIds", {"ids": [first]}))
    spo(*empty, "--stage", "2", "--dry-run")
    spo(*empty, "--dry-run")
    spo(*empty, "--yes", "--expect-digest", "{digest}")
    spo("recycle-bin", "list", OTHER)
    spo(*empty, "--yes", expect=1)


def gone_admin(spo):
    """A group that administers a site and is then deleted. `az` has to be signed in to the test tenant."""
    spo.account = SETTINGS["app"]

    def az(*args):
        return subprocess.run(["az", *args, "-o", "tsv"], check=True, capture_output=True, text=True).stdout.strip()

    if az("account", "show", "--query", "tenantId") != SETTINGS["tenantId"]:
        raise SystemExit("az is signed in to another tenant")
    name = "spo-test-gone"
    group = az("ad", "group", "create", "--display-name", name, "--mail-nickname", name, "--query", "id")
    login = f"c:0t.c|tenant|{group}"
    admin = ["admin", "site", "admin"]
    time.sleep(45)
    try:
        spo(*admin, "add", SITE, login, "--yes")
    finally:
        az("ad", "group", "delete", "--group", group)
    time.sleep(60)
    spo(*admin, "remove", SITE, login, "--yes", expect=1)
    spo(*admin, "remove", SITE, login, "--gone", "--dry-run")
    spo(*admin, "remove", SITE, login, "--gone", "--yes")
    spo("admin", "site", "admins", SITE)
    spo(*admin, "remove", SITE, login, "--gone", "--yes", expect=1)


def version_trim(spo):
    """Old versions of made-up files, deleted for good, in a library that is made for it and removed again."""
    spo.account = SETTINGS["app"]
    web, title = f"{SITE}/_api/web", "LiveTrim"
    where = ["admin", "version-trim"]
    here = [SITE, "--library", title]

    mark = "Made by tests/live, and removed by it"

    def clear():
        status, found = call("GET", f"{web}/lists/getbytitle('{title}')?$select=Description")
        if status != 200:
            return
        if found["Description"] != mark:
            raise SystemExit(f"the library {title} is not from an earlier run, so it was left alone")
        ok(call("POST", f"{web}/lists/getbytitle('{title}')", X_HTTP_Method="DELETE", If_Match="*"))

    def wait():
        for _ in range(60):
            time.sleep(10)
            asked = ok(call("POST", f"{TENANT}/GetFileVersionBatchDeleteJobProgressForLibrary",
                            {"siteUrl": f"https://{HOST}{SITE}", "listParams": {"Title": title}}))
            if asked["Status"].startswith("Complete"):
                return
        raise SystemExit("the deletion did not become finished")

    clear()
    ok(call("POST", f"{web}/lists", {"Title": title, "BaseTemplate": 101, "Description": mark}))
    for number in range(6):
        ok(call("POST", f"{web}/GetFolderByServerRelativePath(decodedUrl='{SITE}/{title}')/Files/"
                        "AddUsingPath(decodedUrl='a.txt',overwrite=true)", {"text": f"version {number}"}))
    spo(*where, "status", *here, expect=1)
    spo(*where, "cancel", *here, "--yes", expect=1)
    spo(*where, "status", SITE, "--library", "No such library", expect=1)
    spo(*where, "start", *here, "--older-than-days", "400", "--dry-run")
    spo(*where, "start", *here, "--keep", "2", "--yes", expect=3)
    spo(*where, "start", *here, "--keep", "2", "--dry-run")
    spo(*where, "start", *here, "--keep", "2", "--yes", "--expect-digest", "{digest}")
    spo(*where, "start", *here, "--automatic", "--dry-run", expect=1)
    spo(*where, "cancel", *here, "--yes")
    spo(*where, "status", *here, expect=1)
    spo("file", "versions", f"{SITE}/{title}/a.txt")
    spo(*where, "start", *here, "--keep", "2", "--dry-run")
    spo(*where, "start", *here, "--keep", "2", "--yes", "--expect-digest", "{digest}")
    wait()
    spo(*where, "status", *here)
    spo("file", "versions", f"{SITE}/{title}/a.txt")
    clear()


def version_limit(spo):
    """How many old versions a made-up library keeps, and what a lower limit does to a file at its next save."""
    spo.account = SETTINGS["app"]
    web, title = f"{SITE}/_api/web", "LiveLimit"
    show = ["admin", "version-limit", "show", SITE, "--library", title]
    change = ["admin", "version-limit", "set", SITE, "--library", title]
    file = f"{SITE}/{title}/a.txt"
    mark = "Made by tests/live, and removed by it"

    def clear():
        status, found = call("GET", f"{web}/lists/getbytitle('{title}')?$select=Description")
        if status != 200:
            return
        if found["Description"] != mark:
            raise SystemExit(f"the library {title} is not from an earlier run, so it was left alone")
        ok(call("POST", f"{web}/lists/getbytitle('{title}')", X_HTTP_Method="DELETE", If_Match="*"))

    def save(text):
        ok(call("POST", f"{web}/GetFolderByServerRelativePath(decodedUrl='{SITE}/{title}')/Files/"
                        "AddUsingPath(decodedUrl='a.txt',overwrite=true)", {"text": text}))

    def approved(*options):
        spo(*change, *options, "--dry-run")
        spo(*change, *options, "--yes", "--expect-digest", "{digest}")

    clear()
    ok(call("POST", f"{web}/lists", {"Title": title, "BaseTemplate": 101, "Description": mark}))
    for number in range(6):
        save(f"version {number}")
    spo(*show)
    spo("admin", "version-limit", "show", SITE, "--all")
    spo("admin", "version-limit", "show", SITE, "--library", "No such library", expect=1)
    spo(*change, "--keep", "2", "--yes", expect=3)
    approved("--keep", "2")
    spo(*change, "--keep", "2", "--dry-run", expect=1)
    spo("file", "versions", file)
    save("one more")
    spo("file", "versions", file)
    approved("--keep", "100", "--expire-after-days", "60")
    approved("--automatic")
    spo(*show)
    approved("--keep", "500")
    ok(call("POST", f"{web}/lists/getbytitle('{title}')", {"EnableMinorVersions": True}, X_HTTP_Method="MERGE", If_Match="*"))
    approved("--keep", "100", "--drafts-of", "3")
    approved("--keep", "90")
    approved("--automatic")
    clear()


def sign_in(spo):
    """An app signs in with its certificate, and gets new tokens. Needs `--build`."""
    spo.account = SETTINGS["app"]
    spo("auth", "login", "--certificate", "{tmp}/app.pem", "--access", "admin")
    spo("auth", "login", "--certificate", "{tmp}/app.pem")
    spo("auth", "status")
    spo("auth", "refresh")


def version_report(spo):
    """A list of the old versions of a site, asked for, refused a second time, and followed to its end."""
    spo.account = SETTINGS["app"]
    here = f"{DOCS}/version-report"
    path = f"{SITE}/_api/web/GetFolderByServerRelativePath(decodedUrl='{here.replace(' ', '%20')}')"
    call("POST", path, X_HTTP_Method="DELETE", If_Match="*")
    ok(call("POST", f"{SITE}/_api/web/folders/AddUsingPath(decodedUrl='{here.replace(' ', '%20')}')"))
    file = f"{here}/versions.csv"
    spo("admin", "version-report", "status", file, expect=1)
    spo("admin", "version-report", "start", file, "--dry-run")
    spo("admin", "version-report", "start", file, "--yes")
    spo("admin", "version-report", "status", file, expect=None)
    spo("admin", "version-report", "start", file, "--yes", expect=1)
    spo("admin", "version-report", "start", f"{DOCS}/no such folder/versions.csv", "--yes", expect=1)
    for _ in range(60):
        time.sleep(15)
        asked = ok(call("POST", f"{TENANT}/GetFileVersionExpirationReportJobProgress",
                        {"siteUrl": f"https://{HOST}{SITE}", "reportUrl": f"https://{HOST}{file}"}))
        if "completed" in asked["value"]:
            break
    else:
        raise SystemExit("the report did not become finished")
    spo("admin", "version-report", "status", file)
    # Not with `file download`: names of another length are put in, and it checks the size.
    report = ok(call("GET", f"{SITE}/_api/web/GetFileByServerRelativePath(decodedUrl='{file.replace(' ', '%20')}')/$value"))
    # Without who changed what, which `spo` does not read.
    table = list(csv.reader(io.StringIO(report)))
    who = [table[0].index(name) for name in ("ModifiedBy_UserId.Compact", "ModifiedBy_DisplayName.Compact")]
    for row in table[1:]:
        for column in who:
            row[column] = ""
    report = io.StringIO()
    csv.writer(report).writerows(table)
    spo("admin", "version-report", "show", "{tmp}/versions.csv", files={"versions.csv": report.getvalue()})
    ok(call("POST", path, X_HTTP_Method="DELETE", If_Match="*"))


def app(spo):
    """The same program signed in as an app with a certificate, that may do everything."""
    sites()
    spo.account = SETTINGS["app"]
    here = f"{DOCS}/app"
    gone(here)
    follow()
    spo("site", "get", SITE)
    spo("access", "mine", SITE)
    spo("access", "show", SITE)
    spo("group", "list", SITE)
    spo("folder", "create", here, "--yes")
    spo("file", "upload", "{tmp}/a.txt", f"{here}/a.txt", "--yes", files={"a.txt": "text\n"})
    spo("file", "list", here)
    spo("link", "create", f"{here}/a.txt", "--scope", "organization", "--yes")
    spo("link", "list", f"{here}/a.txt")
    spo("access", "break-inheritance", here, "--yes")
    spo("access", "restore-inheritance", here, "--yes")
    spo("group", "member", "add", SITE, "Live Members", SAM, "--yes")
    spo("group", "member", "remove", SITE, "Live Members", SAM, "--yes")
    spo("folder", "delete", here, "--yes")
    spo("recycle-bin", "list", OTHER)
    spo("admin", "site", "list", expect=None)
    spo("admin", "site", "list", "--with-onedrive", expect=None)
    spo("admin", "site", "get", SITE)
    spo("admin", "site", "admins", SITE)
    spo("admin", "deleted-site", "list")
    spo("admin", "storage")
    spo("admin", "site", "list", "--usage")
    spo("admin", "site", "list", "--inactive-days", "1", "--sort", "versions")
    spo("admin", "settings", "get", expect=None)
    spo("admin", "settings", "get", "--all")
    spo("site", "list", expect=None)
    spo("doctor", "--site", SITE)


def tenant(spo, person=False, owner=SETTINGS["owner"], other=KIM):
    """What an administrator changes: a site of its own, its administrators, apps, and settings of the tenant."""
    if not person:
        spo.account = SETTINGS["app"]
    here, address = "/sites/spo-live-made", f"https://{HOST}/sites/spo-live-made"
    apps = SETTINGS["selected"].removeprefix("app-")
    def deleted():
        found = ok(call("POST", f"{TENANT}/GetDeletedSitePropertiesFromSharePoint", {"startIndex": "0"}))["value"]
        return any(one["Url"] == address for one in found)

    def remove():
        ok(call("POST", f"{TENANT}/RemoveSite", {"siteUrl": address}))
        ok(call("POST", f"{TENANT}/RemoveDeletedSite", {"siteUrl": address}))
        for _ in range(60):
            if not deleted():
                return
            time.sleep(3)
        raise SystemExit(f"{here} is still among the deleted sites")

    # A deleted site has no title, so nothing would show whose it is.
    if deleted():
        raise SystemExit(f"a deleted site has the address {here}. If it is from an earlier run, remove it for good first")
    status, found = call("POST", f"{TENANT}/GetSitePropertiesByUrl", {"url": address, "includeDetail": False})
    if status == 200:
        if found["Title"] != "Made & kept":
            raise SystemExit(f"{here} is not from an earlier run, so it was left alone")
        remove()

    def approved(*args, expect=0):
        """As a script does it: a plan, somebody who reads it, and then its digest."""
        spo(*args, "--dry-run")
        spo(*args, "--yes", "--expect-digest", "{digest}", expect=expect)

    made = ("admin", "site", "create", here, "--title", "Made & kept", "--owner", owner)
    spo(*made, "--dry-run")
    spo(*made, "--yes")
    spo(*made, "--yes", expect=1)
    spo("admin", "site", "get", here)
    spo("admin", "site", "admin", "add", here, other, "--yes")
    spo("admin", "site", "admin", "add", here, other, "--yes", expect=1)
    spo("admin", "site", "admin", "add", here, NOBODY, "--yes", expect=1)
    # A removal is checked by asking for the one thing. An app and a person were answered each time, and the check
    # was `verified`.
    removed = 0
    spo("admin", "site", "admin", "remove", here, other, "--yes", expect=removed)
    spo("admin", "site", "admin", "remove", here, other, "--yes", expect=1)
    if person:
        # Whoever runs this owns the site, so `--me` finds nothing to do there.
        spo("admin", "site", "admin", "add", here, "--me", "--yes", expect=1)
    spo("admin", "app-grant", "list", here)
    grant = ("admin", "app-grant", "add", here, "--app", apps, "--name", "Made for a test", "--role")
    spo(*grant, "read", "--yes")
    spo(*grant, "write", "--yes", expect=1)
    spo("admin", "app-grant", "list", here)
    # Microsoft documents the read of one permission of a site for an app only.
    spo("admin", "app-grant", "remove", here, "--app", apps, "--yes", expect=removed)
    spo("admin", "app-grant", "remove", here, "--app", apps, "--yes", expect=1)
    spo("admin", "site", "set", here, "--sharing", "guests", "--yes", expect=3)
    approved("admin", "site", "set", here, "--sharing", "guests")
    # The tenant manages storage by itself, so SharePoint takes no notice.
    approved("admin", "site", "set", here, "--storage-limit-mb", "2048", expect=4)
    approved("admin", "site", "set", here, "--lock", "read-only")
    spo("admin", "site", "admin", "add", here, other, "--yes", expect=1)
    spo("admin", "site", "delete", here, "--dry-run", expect=1)
    approved("admin", "site", "set", here, "--lock", "none")
    time.sleep(5)
    approved("admin", "site", "delete", here)
    spo(*made, "--yes", expect=1)
    spo("admin", "deleted-site", "list")
    spo("admin", "deleted-site", "restore", here, "--yes")
    spo("admin", "deleted-site", "restore", here, "--yes", expect=1)
    spo("admin", "site", "delete", SETTINGS["channel"], "--dry-run", expect=1)
    remove()


def site_links(spo):
    """Links for the organisation, forbidden on two sites made for this and allowed again from the report of the run."""
    spo.account = SETTINGS["app"]
    here = ["/sites/spo-live-links-1", "/sites/spo-live-links-2"]
    title = "Made for links"

    def remove():
        for path in here:
            address = f"https://{HOST}{path}"
            status, found = call("POST", f"{TENANT}/GetSitePropertiesByUrl", {"url": address, "includeDetail": False})
            if status != 200:
                continue
            if found["Title"] != title:
                raise SystemExit(f"{path} is not from an earlier run, so it was left alone")
            ok(call("POST", f"{TENANT}/RemoveSite", {"siteUrl": address}))
            ok(call("POST", f"{TENANT}/RemoveDeletedSite", {"siteUrl": address}))

    remove()
    for path in here:
        spo("admin", "site", "create", path, "--title", title, "--owner", SETTINGS["owner"], "--yes")
    change = ("admin", "site", "set-listed")
    off, on = ("--company-wide-links", "disabled"), ("--company-wide-links", "enabled")
    listed = {"sites.txt": "\n".join(here) + "\n"}
    wrong = {"sites.txt": "\n".join([here[0], "/sites/no-such-site"]) + "\n"}
    spo(*change, "{tmp}/sites.txt", *off, "--dry-run", files=wrong, expect=1)
    spo(*change, "{tmp}/sites.txt", *off, "--yes", files=listed, expect=3)
    spo(*change, "{tmp}/sites.txt", *off, "--dry-run", files=listed)
    done = spo(*change, "{tmp}/sites.txt", *off, "--yes", "--expect-digest", "{digest}", files=listed)
    spo(*change, "{tmp}/sites.txt", *off, "--yes", files=listed, expect=1)
    report = {"done.json": json.dumps({"plan": {"command": " ".join(change)}, "result": done["results"]["result"]})}
    spo(*change, "{tmp}/done.json", *on, "--dry-run", files=report)
    spo(*change, "{tmp}/done.json", *on, "--yes", "--expect-digest", "{digest}", files=report)
    spo("admin", "site", "get", here[0])
    remove()


def settings(spo, person=False):
    """Settings of the whole tenant. It gives them back their values."""
    if not person:
        spo.account = SETTINGS["app"]
    before = spo("admin", "settings", "get")["results"]
    word = {True: "true", False: "false"}
    comments, kinds = before["isCommentingOnSitePagesEnabled"], before["excludedFileExtensionsForSyncApp"]

    def change(comments, kinds):
        args = ("admin", "settings", "set", "--setting", f"isCommentingOnSitePagesEnabled={word[comments]}",
                "--setting", f"excludedFileExtensionsForSyncApp={','.join(kinds)}")
        spo(*args, "--dry-run")
        spo(*args, "--yes", "--expect-digest", "{digest}")

    try:
        spo("admin", "settings", "set", "--setting", f"isCommentingOnSitePagesEnabled={word[not comments]}", "--yes",
            expect=3)
        change(not comments, ["bak", "tmp"])
    finally:
        # Only what this scenario set. Nobody else's change is undone.
        now = ok(call("GET", "https://graph.microsoft.com/v1.0/admin/sharepoint/settings"))
        if (now["isCommentingOnSitePagesEnabled"], sorted(now["excludedFileExtensionsForSyncApp"])) == (
                not comments, ["bak", "tmp"]):
            change(comments, kinds)
    spo("admin", "settings", "set", "--setting", f"isCommentingOnSitePagesEnabled={word[comments]}", "--yes", expect=1)
    if spo("admin", "settings", "get")["results"] != before:
        raise SystemExit("the settings of the tenant are not as they were")


def person(spo):
    """The same as `tenant` and `settings`, by an administrator who is signed in."""
    tenant(spo, person=True)
    settings(spo, person=True)
    somebody_elses(spo)


def role(spo):
    """The same by somebody who is a SharePoint Administrator and nothing more, and has signed in to `spo`.

    It answered as `person` did, so there is no recording of it."""
    spo.account = KIM
    tenant(spo, person=True, owner=KIM, other=SAM)
    settings(spo, person=True)
    somebody_elses(spo)


def reader(spo):
    """Somebody who is a Global Reader and nothing more, signed in with `--access admin-read`, and a member of no site."""
    spo.account = KIM
    spo("doctor", "--site", SITE)
    administration(spo)
    # What the role is not enough for.
    spo("admin", "app-grant", "list", SITE, expect=1)
    spo("admin", "version-limit", "show", SITE, "--all", expect=1)
    spo("admin", "version-trim", "status", SITE, expect=1)
    # The site opens, and what is in it stays hidden or refused.
    spo("access", "mine", SITE)
    spo("file", "list", DOCS, expect=4)
    spo("access", "show", SITE, expect=1)
    spo("access", "outside", SITE, expect=1)
    spo("site", "admins", SITE, expect=4)


def somebody_elses(spo):
    # A site of somebody else, which being an administrator of the tenant does not open.
    closed = "/sites/spo-closed"
    if call("GET", f"{closed}/_api/web?$select=Id")[0] != 200:
        ok(call("POST", "/_api/SPSiteManager/create", {"request": {
            "Title": "Sam only", "Url": f"https://{HOST}{closed}", "Lcid": 1033, "ShareByEmailEnabled": False,
            "WebTemplate": "SITEPAGEPUBLISHING#0", "Owner": SAM}}))
        time.sleep(20)
    spo("doctor", "--site", closed, expect=None)
    spo("site", "get", closed, expect=1)
    spo("admin", "app-grant", "list", closed, expect=1)
    spo("admin", "site", "admin", "add", closed, "--me", "--yes")
    time.sleep(5)
    spo("site", "get", closed)
    spo("admin", "app-grant", "list", closed)
    spo("doctor", "--site", closed)
    # The site is asked whether they are still an administrator, and it does not answer whoever may not open it:
    # `unverified`, exit code 4. It took some seconds to open after the addition, so it may still answer here: 0.
    spo("admin", "site", "admin", "remove", closed, "--me", "--yes", expect=(0, 4))
    time.sleep(5)
    spo("site", "get", closed, expect=1)


def limited(spo):
    """An app that may use only selected sites, with each role in turn on one of them. Needs the list that `rows` makes."""
    library = f"{SITE}/Shared Documents"
    here = f"{library}/limited"
    site_id = ok(call("GET", f"https://graph.microsoft.com/v1.0/sites/{HOST}:{SITE}?$select=id"))["id"]
    grants = f"https://graph.microsoft.com/v1.0/sites/{site_id}/permissions"
    app = {"id": SETTINGS["selected"].removeprefix("app-"), "displayName": "Limited"}

    def grant(role):
        """Gives the app this role alone, or none, and waits until SharePoint agrees."""
        for one in ok(call("GET", grants))["value"]:
            if any(given["application"]["id"] == app["id"] for given in one["grantedToIdentitiesV2"]):
                ok(call("DELETE", f"{grants}/{one['id']}"))
        if role:
            ok(call("POST", grants, {"roles": [role], "grantedToIdentities": [{"application": app}]}))
        time.sleep(5)

    gone(here)
    follow()
    grant(None)
    spo.account = SETTINGS["selected"]
    try:
        spo("site", "get", SITE, expect=1)
        for role in ("read", "write", "manage", "fullcontrol"):
            grant(role)
            full, changes = role == "fullcontrol", role != "read"
            spo("doctor", "--site", SITE)
            spo("site", "get", SITE)
            spo("access", "mine", SITE)
            spo("item", "list", SITE, "Live")
            spo("group", "list", SITE)
            spo("access", "show", SITE, expect=0 if full else 1)
            spo("folder", "create", here, "--yes", expect=0 if changes else 1)
            spo("access", "break-inheritance", here, "--yes", expect=0 if full else 1)
            if changes:
                spo("folder", "delete", here, "--yes")
            spo("group", "member", "add", SITE, "Live Members", SAM, "--yes", expect=0 if full else 1)
            if full:
                spo("group", "member", "remove", SITE, "Live Members", SAM, "--yes")
            spo("admin", "app-grant", "list", SITE, expect=0 if full else 1)
        # With full control of the site it can let another app in.
        other = SETTINGS["app"].removeprefix("app-")
        spo("admin", "app-grant", "add", SITE, "--app", other, "--name", "Another", "--role", "read", "--yes")
        spo("admin", "app-grant", "remove", SITE, "--app", other, "--yes")
        spo("site", "get", OTHER, expect=1)
        spo("site", "list", expect=1)
        spo("admin", "site", "list", expect=1)
    finally:
        grant(None)


ALL = {"files": files, "groups": groups, "access": access, "links": links, "rows": rows, "reading": reading,
       "administration": administration, "channel": channel, "locked": locked, "guest": guest, "columns": columns,
       "outside": outside, "outside_people": outside_people, "listed_links": listed_links, "site_links": site_links,
       "app": app, "row_access": row_access, "version_report": version_report, "version_trim": version_trim, "version_limit": version_limit, "empty_bin": empty_bin, "tenant": tenant, "settings": settings, "limited": limited, "person": person,
       "search": search, "site_list": site_list, "rules": rules, "teams": teams}
# Has to be named to be run, because somebody else has to have signed in.
NAMED = {"sign_in": sign_in, "role": role, "reader": reader, "gone_admin": gone_admin}
