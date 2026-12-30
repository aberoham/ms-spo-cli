# Recording real conversations with SharePoint

`cargo test --test recordings` plays back the files in `tests/recordings`. Each one holds a scenario: the `spo`
commands, what Microsoft answered to every request, and what `spo` printed. You need no tenant for that.

You need one to record a scenario again, or to see whether Microsoft's answers have changed since.

## What you need

- **A tenant made for tests, with nothing in it that matters.** The scenarios write to it and delete from it. Never
  use one that people work in.
- `spo`, signed in there at the level `admin` by an administrator.
- `mitmdump`, which comes with mitmproxy, and `openssl`.
- An app registration with a certificate and the application permission `Sites.FullControl.All` for Microsoft Graph
  and for SharePoint. The scripts use it for what `spo` cannot do, such as making a site or a list.
  Sign `spo` in as this app too, with `spo auth login --access admin --certificate <file>`.
- Two made-up users, who need no licence, and a guest. Invite an address that nobody has, such as one at
  `contoso.example`, without a mail.
- A team with a private channel, whose site `spo` can open.
- The folder `~/.config/spo-test-tenant`, or another that `SPO_LIVE_DIR` names, readable only by you. `tenant.py`
  says what is in it.

## Record

```bash
python3 tests/live/run.py              # all scenarios, or name some: files links
python3 tests/live/clean.py            # writes tests/recordings
cargo test --test recordings --test fixture_lint
```

`run.py` writes to `target/live`, which git ignores. **Those files hold the names and ids of the tenant. Do not
share them.** Tokens are left out before anything is written, but a link for anyone is in them, and works until the
scenario revokes it. If a run was stopped half way, delete the folder `spo-live-links` in the tenant's first site. `clean.py` replaces every name, id and address, and
writes nothing for a scenario in which a word that you listed as private, or a long encoded text that it does not
know, is left. Read the difference yourself before you commit it.

### A build that has no release

After each build the system's credential store asks for a password, so a build of your own is tried as the app, whose
tokens then stay in memory:

```bash
python3 tests/live/run.py --build tenant settings limited
```

`limited` uses the site and the list of the scenario `rows`, so run all scenarios once before it.

`--build` only works for scenarios that run as an app from their first step. For the settings of the tenant, the app also needs
Graph's application permission `SharePointTenantSettings.ReadWrite.All`. The scenario `settings` changes two of them for some seconds
and gives them back their values. The scenario `tenant` makes the site `/sites/spo-live-made` and removes it for
good at its end. It stops if a deleted site has that address, because nothing shows whose that is.

`sign_in` signs in as the app, so it needs `--build` as well. The recorder writes down what was asked for a token and which
permissions came with it, and puts a made-up token in place of the real one. A person's sign-in is not recorded, because
somebody has to approve it in a browser; `tests/flows.rs` has it with made-up answers. `auth list`, `auth default`, `auth logout`
and `version` send nothing, so there is nothing to record.

### Steps that wait for a new recording

`AWAITED` in `tests/recordings.rs` lists steps in which `spo` now asks one more question than was recorded: after a
removal, for the one thing that was removed. Nobody made up an answer. In playback that question gets an answer that
no service gives, so the step ends `unverified` with exit code 4, and the test checks that it was asked once, after
everything that was recorded. When a scenario has been recorded again, take its steps out of `AWAITED`: the test fails
until you do.

## Look for changes at Microsoft

```bash
python3 tests/live/run.py --raw target/live-now
python3 tests/live/drift.py --raw target/live-now
```

This prints each scenario with `as recorded`, or with what is different: how a command ended, which requests were
sent, and which statuses, error codes and fields the answers had. It compares no values. Some differences come from
the state of the tenant and not from Microsoft, so look at both recordings before you change `spo`.

## Add a scenario

Write a function in `scenarios.py`, add it to `ALL`, and add a test with its name to `tests/recordings.rs`. Let it
clear what an earlier run left before it starts. A recording can hold about 150 different ids.
