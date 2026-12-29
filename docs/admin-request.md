# Request to an administrator

Copy the text below, fill in the gaps, also the one in the command, and send it to whoever manages Microsoft Entra ID in
your organisation. A Cloud Application Administrator, Application Administrator or Global
Administrator can do it.

---

**Subject: App registration for a read-only SharePoint command-line tool**

Hello,

I would like to use `spo`, an open-source command-line tool that reads SharePoint Online
(<https://github.com/aberoham/ms-spo-cli>). It has no app registration of its own, so each
organisation creates one. Could you create it and assign me to it?

My sign-in name is **[your sign-in name]**. I need it for **[one sentence on what you will do]**.

**What it asks for.** Delegated permissions only. The tool acts as me and can reach only what I can
already reach. These permissions do not give me access to any site.

| API | Delegated permission | Why |
|---|---|---|
| Microsoft Graph | `Sites.Read.All` | find sites and read their properties |
| Microsoft Graph | `Files.Read.All` | list and download files I can open |
| Microsoft Graph | `offline_access`, `openid`, `profile` | stay signed in, and know which account it is |
| SharePoint | `AllSites.Read` | read lists, and my own permissions on a site |

**What it does not ask for.** No application permissions, no client secret or certificate, and no
write permission. The tool's commands that change anything refuse to run with this sign-in.

**Safeguards you can set.** Single tenant; assignment required, with only me assigned; and your
Conditional Access policies apply to it as to any other app.

**How.** Either run the script from a copy of the repository, which prints its plan and changes nothing until it
is given `--apply`:

```bash
git clone https://github.com/aberoham/ms-spo-cli
cd ms-spo-cli
az login --tenant <tenant-id>
TENANT_ID=<tenant-id> ASSIGN_USERS="<my sign-in name>" ./contrib/create-spo-app.sh
```

or follow "In the Entra admin center" in
<https://github.com/aberoham/ms-spo-cli/blob/main/docs/auth.md>. Please send me the **application (client)
id** and the **directory (tenant) id** afterwards. Neither is a secret.

Thank you.

---

## If you hold a SharePoint administration role

To read tenant settings and to have `spo doctor` test the `-admin` host, ask for these as well, and
say so in the request. Put `ACCESS=admin-read` before the script's name in its command. Replace "no
write permission" in the request: `AllSites.FullControl` allows writing, and it is `spo` that refuses to
write with this sign-in.

| API | Delegated permission | Why |
|---|---|---|
| Microsoft Graph | `SharePointTenantSettings.Read.All` | read tenant-wide settings |
| SharePoint | `AllSites.FullControl`, in place of `AllSites.Read` | use the `-admin` host (Docs) |

`AllSites.FullControl` is a broad permission to agree to, although it still gives you nothing beyond
your own rights, and the tool refuses to change anything with this sign-in. Ask for it only if you need it.

## If you want to change files, lists or sharing links

Ask for these as well, and change the request to say so: its subject, its first sentence, and the
paragraph on what it does not ask for. Put `ACCESS=write` before the script's name in its command. You
can still change only what you can already change in a browser.

| API | Delegated permission | Why |
|---|---|---|
| Microsoft Graph | `Sites.ReadWrite.All`, `Files.ReadWrite.All` | create, change and delete files and folders, and make sharing links, where you may |
| SharePoint | `AllSites.Write`, in place of `AllSites.Read` | change the rows of lists, and restore from the recycle bin |

Keep the Graph read permissions. Without them an ordinary sign-in, which only reads, can fail.

If you also hold a SharePoint administration role, ask for `ACCESS=admin`, which covers both sections.
It does not ask for the permission to change settings of the whole tenant, and leaves it if the app has it. Only if you want that, add `TENANT_SETTINGS=write`, and
name the permission `SharePointTenantSettings.ReadWrite.All` in the request.
The script replaces the list of permissions in the registration with those of the level that it is given.

## If you want to see or change who has access

`spo access show`, and the commands that change permissions or the members of SharePoint groups, need the
SharePoint delegated permission `AllSites.FullControl`, in place of `AllSites.Read` or `AllSites.Write`
([sources](api-notes.md#which-permission-is-enough)). To see who has access you need no other write
permission.

Replace "no write permission" in the request: `AllSites.FullControl` allows writing where you may write
yourself, and it is `spo` that refuses to write with a sign-in for `read`. `ACCESS=read` and `ACCESS=write` do
not add this permission. An administrator adds it in the Entra admin center and grants consent. If the script
is run again with one of them later, add it again.

## If the app exists already

Give the administrator its application (client) id, and put `CLIENT_ID=<application-client-id>` before
the script's name as well. Without it the script tries to make a new app.
