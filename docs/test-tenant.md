# Set up a tenant for tests

Create an isolated Microsoft 365 tenant, register the test apps, add test accounts, and store your local configuration before running the live `spo` scenarios or trying risky commands. Use a tenant that holds nothing of value. Never use a tenant that people work in: the live scenarios write, delete, lock sites, and change tenant settings (then try to put the settings back).

## Get a throwaway tenant

Microsoft 365 Business Basic includes SharePoint and OneDrive. According to Microsoft's documentation, Microsoft offers a one-month trial that requires a payment card and renews unless cancelled. According to Microsoft's documentation, the free developer sandbox requires a Visual Studio Professional or Enterprise subscription, a partner programme, or a Premier or Unified contract.

Observed: these steps were tested on a Microsoft 365 Business Basic tenant.

## Install the Azure CLI and sign in

Install the Azure command-line tool. On macOS:

```sh
brew install azure-cli
```

Sign in to your test tenant:

```sh
az login --use-device-code \
  --tenant 00000000-0000-4000-8000-000000000002 \
  --allow-no-subscriptions
```

Pass `--allow-no-subscriptions` because a standalone Microsoft 365 test tenant has no Azure subscription.

## Register the app for signed-in people

From a copy of the repository, preview the app registration plan with [create-spo-app.sh](../contrib/create-spo-app.sh):

```sh
TENANT_ID=00000000-0000-4000-8000-000000000002 \
  ASSIGN_USERS=admin@contoso.example \
  ACCESS=admin TENANT_SETTINGS=write \
  ./contrib/create-spo-app.sh
```

Run the same command with `--apply` to create the registration.

Sign `spo` in with `--access admin` (see [auth.md](auth.md)):

```sh
spo auth login --access admin \
  --client-id 00000000-0000-4000-8000-000000000001 \
  --tenant-id 00000000-0000-4000-8000-000000000002 \
  --tenant-host contoso.sharepoint.com
```

Trap: if `spo` is already signed in to another tenant, that earlier account stays the default. Pass `--account`, set `SPO_ACCOUNT`, or sign out of the other tenant before running any write. Unset `SPO_ACCOUNT` again before you sign in with another account. `tests/live/run.py` checks the tenant and stops if it does not match.

## Register certificate apps for automated scenarios

The live scripts use an app with a certificate to create sites and lists. Make the folder for it first, because `spo` remembers where the file is and reads it again for each token:

```sh
mkdir -p -m 700 ~/.config/spo-test-tenant
cd ~/.config/spo-test-tenant
(umask 077
 openssl req -x509 -newkey rsa:3072 -nodes -days 365 \
   -subj "/CN=spo tests" -keyout key.pem -out cert.pem
 cat key.pem cert.pem > app.pem
 rm key.pem)
```

Register the app in Microsoft Entra and upload `cert.pem`. Never upload `app.pem`, which holds the private key. Grant these application permissions with administrator consent:

- `Sites.FullControl.All` for Microsoft Graph and for SharePoint.
- `SharePointTenantSettings.ReadWrite.All` for Microsoft Graph, if you plan to run the `settings` scenario.

Trap: after `SharePointTenantSettings.ReadWrite.All` was granted on a test tenant, responses alternated between accepted and refused for about ten minutes. Wait and run again.

Register a second app for the `app-grant` commands. Give it only `Sites.Selected` for Microsoft Graph and for SharePoint. You can upload the same `cert.pem`.

Sign `spo` in as the first app too, because some scenarios run as the app:

```sh
spo auth login --access admin --certificate "$HOME/.config/spo-test-tenant/app.pem" \
  --client-id 00000000-0000-4000-8000-000000000003 \
  --tenant-id 00000000-0000-4000-8000-000000000002 \
  --tenant-host contoso.sharepoint.com
```

## Add test users, a guest, and a team

Create the test fixtures in your tenant:

- Two made-up users without licences (for example, `sam@contoso.example` and `alex@contoso.example`). They only receive roles, sharing links, and group memberships.
- One guest: invite an email address that nobody owns, without sending an invitation mail.
- One team with a private channel, whose site the signed-in administrator can open and change.

The scenario `links` makes links for anyone on the first site of the tenant, so sharing with anyone must be allowed there.

## Write the local configuration

Write `settings.json` in the same folder, `~/.config/spo-test-tenant`. The top of `tests/live/tenant.py` lists its fields; `selected` is the second app, the one with `Sites.Selected`. See [tests/live/README.md](../tests/live/README.md) for how the live runner uses them.

## Wait for a new tenant to settle

Observed delays on a brand-new tenant:

- Search and the list of sites failed with HTTP 500 for more than a day.
- Microsoft Graph's list of all sites for an app omitted newly created sites for more than an hour.
- Right after a site is created, its groups can have other names for some seconds.

## Run the scenarios and check recordings

The runner needs `mitmdump`, which comes with mitmproxy. Go back to your copy of the repository, run the live scenarios, clean the recordings, and run the
recording and lint tests:

```sh
python3 tests/live/run.py
python3 tests/live/clean.py
cargo test --test recordings --test fixture_lint
```

The scenario `settings` puts the settings of the tenant back at its end. Note them beforehand with `spo admin settings get --all --json`, and compare them after a run that failed or was interrupted, before you run it again.

To test an unreleased build without using the credential store, pass `--build`. It always signs in as an app, so name scenarios that run as one from their first step. `limited` needs a list that a full run has made:

```sh
python3 tests/live/run.py --build tenant settings limited
```

Check [api-notes.md](api-notes.md) and [troubleshooting.md](troubleshooting.md) when a scenario fails.

## Review recordings before you push

The raw files in `target/live` contain the tenant's real names and ids. Never share or commit them.

Trap: ids returned by Microsoft Graph can contain a person's email address encoded in base64, so searching for the plain address misses them. `tests/live/clean.py` and `fixture_lint` decode those ids.

Read the full diff yourself and have someone else review it before the first push. A commit pushed to GitHub can remain readable even after its branch is deleted.

## Cancel the trial when finished

Cancel the trial's renewal when you finish if you do not want to pay.
