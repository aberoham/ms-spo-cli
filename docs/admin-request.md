# Request to an administrator

Copy the text below, fill in the two gaps, and send it to whoever manages Microsoft Entra ID in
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
| SharePoint | `AllSites.Read` | read my own permissions on a site, which Graph does not show |

**What it does not ask for.** No application permissions, no client secret or certificate, and no
write permission. The tool's commands that change anything, creating a folder and uploading a file,
refuse to run with this sign-in.

**Safeguards you can set.** Single tenant; assignment required, with only me assigned; and your
Conditional Access policies apply to it as to any other app.

**How.** Either run the script in the repository, which prints its plan and changes nothing until it
is given `--apply`:

```bash
az login --tenant <tenant-id>
TENANT_ID=<tenant-id> ASSIGN_USERS="<my sign-in name>" ./contrib/create-spo-app.sh
```

or follow "In the Entra admin center" in `docs/auth.md`. Please send me the **application (client)
id** and the **directory (tenant) id** afterwards. Neither is a secret.

Thank you.

---

## If you hold a SharePoint administration role

To read tenant settings and to have `spo doctor` test the `-admin` host, ask for these as well, and
say so in the request. The script grants them with `ACCESS=admin-read`.

| API | Delegated permission | Why |
|---|---|---|
| Microsoft Graph | `SharePointTenantSettings.Read.All` | read tenant-wide settings |
| SharePoint | `AllSites.FullControl`, in place of `AllSites.Read` | sign in to the `-admin` host (an Assumption: `docs/SPEC.md` Q4) |

`AllSites.FullControl` is a broad permission to agree to, although it still gives you nothing beyond
your own rights, and the tool refuses to change anything with this sign-in. Ask for it only if you need it.

## If you want to create folders and upload files

Ask for these in place of the read permissions, and change the request to say so: its subject, and
the paragraph on what it does not ask for. The script grants them with `ACCESS=write`. You can still
change only what you can already change in a browser.

| API | Delegated permission | Why |
|---|---|---|
| Microsoft Graph | `Sites.ReadWrite.All`, `Files.ReadWrite.All` | create folders and upload files where you may |
| SharePoint | `AllSites.Write` | the level that goes with them |
