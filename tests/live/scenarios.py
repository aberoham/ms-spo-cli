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


ALL = {"files": files, "groups": groups, "access": access}
