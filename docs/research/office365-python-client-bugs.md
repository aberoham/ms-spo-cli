# Bug and regression lessons from vgrem/office365-rest-python-client

Input for the SPEC of the Rust `sharepoint` CLI. Repository at 371c3d6f2 (18 Dec 2026, version 3.3.1 plus unreleased work). Nothing was run against a SharePoint tenant.

**Evidence marks used throughout**

- **V** = I read the diff of the fix commit and it shows the cause.
- **M** = the cause comes from a commit subject, the changelog or a maintainer/participant comment. I did not confirm it in a diff.
- **R** = inferred from the issue report only.

Maintainer closing comments were often written years later, in bulk, during 2026. Several say "fixed in v3.x" without naming a commit, so M is weaker than V.

Issue numbers outside the 336 are marked *(question)*.

## 1. Counts

All 336 issue bodies were read; very long ones were trimmed in the middle. Each issue has one primary class, chosen by hand by root cause, not by label. The table was counted by script: 336 rows, no duplicates, none missing. An issue that fits two classes is counted once, so the borders between API, PATH and CM, and between LA and SHAPE, are judgement calls.

| Class | Meaning | Issues | High relevance |
|---|---|---|---|
| LA | Legacy sign-in (SAML, IDCRL, ADFS, password) | 41 | 12 |
| ACS | ACS app-only | 14 | 9 |
| CERT | Certificate app-only | 9 | 6 |
| AUD | Wrong audience, token or app id | 3 | 2 |
| PERM | Permission confusion (401/403/404) | 9 | 7 |
| DIG | Form digest | 2 | 2 |
| EXP | Expiry in long runs | 4 | 2 |
| PATH | Path encoding and resolution | 28 | 17 |
| LVT | List view threshold, paging, CAML | 13 | 10 |
| THR | Throttling and retry | 6 | 3 |
| UPL | Upload | 15 | 8 |
| DL | Download | 6 | 4 |
| BAT | Batch | 9 | 4 |
| FV | Field value types | 8 | 3 |
| META | System metadata | 3 | 2 |
| LOCK | File locks | 2 | 2 |
| CM | Copy and move | 13 | 5 |
| SHAPE | Response shape assumed | 7 | 5 |
| NET | TLS, proxy, resets, timeouts | 20 | 5 |
| API | Wrong request built | 39 | 10 |
| STATE | Shared client state | 3 | 1 |
| GRAPH | Graph, OneDrive, Outlook | 21 | 1 |
| USE | Usage or documentation | 17 | 0 |
| TEST | Test suite | 4 | 0 |
| PKG | Python packaging | 40 | 0 |
| | **Total** | **336** | **120** |

Evidence behind the 336 rows: V 50, M 74, R 212 (including 40 packaging rows). In plain terms, about two thirds of the causes are inferred from reports.

Issues created per year: 2016 2, 2017 10, 2018 8, 2019 16, 2020 53, 2021 50, 2022 47, 2023 63, 2024 45, 2025 34, 2026 8.

I also read all titles of the other issues and 50 bodies of question-titled ones. They repeat the same auth and permission confusion; the useful ones are cited below.

## 2. Lessons per class

### Legacy sign-in (41) and ACS app-only (14)

- **The service removed both.** The maintainer and the Microsoft post linked in #1012 give 1 May 2026 for legacy IDCRL/SAML sign-in. Microsoft's ACS page says ACS app-only "will stop working from April 2nd 2026" and is off by default for new tenants (#314, #395, #648, #902).
  *Rule:* build Entra OAuth only: certificate app-only, browser, device code. If a user supplies an ACS client id and secret, explain the retirement.
- **Failure was reported as success, or as a crash.** #28, #118, #120, #121, #514, #709, #888 (R): login failed, the program continued, and `NoneType` errors appeared later. #456, #718, #816: "Acquire token failed: None".
  *Rule:* a login ends with a verified call or a typed error carrying the AADSTS code and correlation id. *Test:* token endpoint returns 400 JSON, 200 HTML, an empty body, and a dropped connection.
- **Hand-built protocol bodies.** #278 (V, e17515d70, 2.2.2) and #320 (M): `&` and `<` in passwords were not escaped. #272 (V, 476bbce4f): re-serialising a signed assertion broke its signature.
- **Retirement guards need a scope.** #1045 (V, 67fc3ad03 and ccfcf3d08, v3.2.0): the 3.0 guard raised even with `allow_ntlm=True`, so on-premises sign-in was impossible.
  *Rule:* the SPEC should state whether on-premises is supported. I recommend "no" for v1, with a clear refusal.

### Certificate app-only (9), wrong audience (3), permissions (9)

- **Audience is the host, not the site.** #541 (V, 45fa3701c, 2.3.14); #315 looks the same (R). The scope was `<site url>/.default` and failed for every non-root site. *Test:* root site, `/sites/x`, `/teams/x`, `-admin` and `-my` hosts.
- **An Entra client secret is not accepted by SharePoint REST app-only.** #108 (R), #928 (M), #779 *(question)*. The token is issued, then the API returns 401. *Rule:* refuse this combination before the first call; Graph does accept secrets.
- **Graph permissions are not SharePoint permissions.** #973 (M: the reporter fixed it by granting SharePoint API permissions), #877 (R), #814 (M). *Rule:* one token per resource, check `aud`, and never merge the two permission lists in `doctor`.
- **"Not found" can mean "no access".** #897 (M). #824 (R): the user may read one file but not the web, so probing the web first gives 403. *Rule:* word 404 as "missing, or hidden from this identity", and address shared files directly.
- **Key material.** #540: PFX given where PEM was expected. #857: PEM with no private key. #836 (V, 0885ff8d2, 2.5.7): encrypted key. *Rule:* detect the format and name the missing part.
- **Site-scoped grants.** The maintainer lists `Sites.Selected` without a per-site grant as one cause of #984 (M). *Rule:* a 403 with `Sites.Selected` in `roles` should suggest the per-site grant.
- **System fields.** #843 (M): changing Author/Editor was silently ignored; the reporter later needed `Sites.FullControl`, having only `Sites.Manage`. #516 *(question)* is the same.

### Form digest (2) and expiry in long runs (4)

- V, a29a297c3 (2026-09-15): the validity timestamp was never set, so **every** request first posted to `contextinfo`, which caused 429s in long batches. *Rule:* cache per site with the server's timeout less a margin, refresh once on error `-2130575251`, and fetch only for writes.
- #687 (M): sharing calls that look like reads are POSTs and need a digest.
- #947, #950 (M, d14de37a6, 2.6.0): no renewal. The follow-up change compared a UTC time with `datetime.max`, which has no time zone, giving #967 and #974 (V, code in 2.6.2). *Test:* fake clock that crosses expiry during paging, upload and batch.

### Paths (28)

- Quotes: #43, #266, #808, #1052. `#` and `%`: #486, #505. Double encoding: #472. Raw download path that bypassed the encoder: #874.
- **One fix chain shows the danger.** #918: path not encoded. Fix d136856e1 (V, 2.5.14) quoted the *whole URL*. That double-encoded callers who had worked around it (#923), and encoded `(`, `)` and `$` (#978, V, 4aacce95d). Then #1052 (V, 676136607, v3.3.0): the quote was doubled twice.
  *Rule:* a `ServerRelativePath` type holds only the decoded form; one function turns it into a literal. Input that arrives as a URL is decoded once, at the boundary. *Test:* round trip for `' # % + & ? * ~`, space, `%20` as literal text, Hebrew, emoji, on every endpoint.
- **The web must be found from the URL.** #515, #671 (R): a subsite path was sent to the root web. #89 (R): a page URL used as a site URL gave an empty list, no error.
- #722 (V, 0dd6039e0, 2.4.4): the site prefix check was case-sensitive. Compare case-insensitively **and** on whole segments (see section 5).
- #437 (M) and #988 (V, 287e59ff1, v3.1.0): long paths break in the URL. Use UniqueId, or calls that take paths in the body.

### List view threshold, paging, CAML (13)

- #599 (V, compare tags 2.3.13 and 2.3.14): `_paged_mode` went from `True` to `False`. Loops that read everything now stopped at 100 rows without warning. *Rule:* read all pages, or print and return "truncated".
- #636, #936 (V, bf831abd7, v3.2.0): `folder.files` stopped at 5,000 or raised `SPQueryThrottledException`.
- #915 (V, b855f8696, v3.1.0): some endpoints never send a next link. A full page without a link is not proof of the end.
- #290, #608, #706 (R): `CamlQuery.parse` expects the inner query. A full `<View>` is nested and the filter is ignored, so **all rows** return. *Rule:* parse CAML, accept both forms, reject others. A delete by query must show its match count first.
- #726, #949 (M): writing can also hit the threshold, because `Files/add` queries the folder internally. The maintainer says no REST upload endpoint avoids it and suggests Graph.
- #758 (M): too many lookup columns also trigger it.

### Throttling and retry (6)

- #933 (V, ed0556afb): permanent 400s were retried and the last error was dropped, so failure looked like success. #569 (V, ecc02a2f6): off by one. #424 (R): `Retry-After` ignored.
  *Rule:* one retry layer; wait at least `Retry-After`; stop with an error; do not retry a 500 whose body names a permanent SharePoint error.
- Microsoft's throttling page (updated 10 Aug 2026) contradicts itself on `RateLimit` headers: the best-practice list says to use them, a later section says SharePoint Online does not return them. *Rule:* use them if present, depend only on `Retry-After`. It also asks for a User-Agent like `NONISV|Company|App/Version`.

### Upload (15)

- #265 (V, 5dbbf60c7, 2.3.1): file size at or below one chunk gave a 0-byte file. #206 (M): session not finished. #856 (R): checksum upload left 0 bytes.
  *Tests:* sizes 0, 1, chunk-1, chunk, chunk+1, 2×chunk, 2×chunk+1; compare size and hash after upload.
- #728 (M), #488 (R): no resume after a dropped connection. *Rule:* store upload id and offset, ask the server for status, continue or cancel.
- #342, #376 (R): whole file in memory. #161, #642 (R): about 250 MB limit on the single-request upload.
- #817 (R): text was altered. Always send bytes.

### Download (6)

- #598, #944 (R): a `.json` file was treated as an API reply because of its content type. *Rule:* a download is its own response type and is never parsed.
- #408 (M), #748 (V, 6505e2344, 2.5.0): shared request hooks turned GET into POST. *Rule:* immutable request values, no global hooks.
- #834 *(question, M)*: `Length` can be -1. #782 *(question, M)*: hashes come from Graph `file.hashes`. *Rule:* write to a temporary file, compare with Content-Length, then rename.

### Batch (9)

- #868 (V, eada60c54, v3.3.0): the call succeeded and created 0 of 5 document sets. #717 (V, fbf3c2ed2): type name lost in batch. #871 (V, 2f3bbc426): GET inside a change set, binary body decoded as text.
- #349: 100 operations per batch for SharePoint; #835 (M): 20 for Graph.
- **Sources disagree on rollback.** The library's changelog says a change set is atomic and siblings answer 200 while rolled back. Microsoft's batch page (updated 28 Oct 2026) says the opposite: other operations complete and are not rolled back. In the #367 thread (R), users saw all 200 items, or half of the batch, created although an error came back; that fits Microsoft's version. From 2.4.4 on users still reported it, and the 3.1.0 fix splits a rejected batch and resends it, which would duplicate items if the rejected batch had been partly applied.
  *Rule:* assume neither. Read back after any batch write with a failed part, and test this on the live tenant. Do not batch in v1 unless measurement shows a need.

### Field values (8), system metadata (3), locks (2)

- #365 (V, b1e850bcd, 2.3.5): writes need the list's item type name. #380, #705 (R): single and multi taxonomy differ, and one of several fields was silently not written. #861 (V, 59774a3e3, 2.5.11): choice fields need their own type.
  *Rule:* read the field schema, build the payload by type, read back and compare.
- #697, #924 (M): HTTP 423 has two meanings: co-authoring lock and check-out. Separate errors; name the owner; no automatic bypass.

### Copy and move (13)

- **#162 (V, 0fa47c3fc, 2.1.6): `copyto()` called the server's `moveto` operation** with copy parameters. #431 *(question, R)* also describes a copy that moved. *Test:* the source still exists after copy.
- #787 (V, 671e177be, 2.5.3): the new-name argument disappeared. #703 (M): 2.4.2 called `Folders/Add('sites')`. #313 (R): move handled files only.
  *Rule:* the plan prints the full source and destination; default is fail-if-exists; never create destination folders implicitly; verify counts.

### Response shape (7), network (20)

- #425 (V, 7b771022a), #466, #539, #854: the text "403 FORBIDDEN" or "429 ..." was parsed as JSON. *Rule:* status, then content type, then parse; keep the first bytes of the body in the error.
- #61, #220, #312, #372, #591, #1004 (R): corporate TLS interception. *Rule:* use the OS trust store plus a `--ca-bundle`; I would offer no "disable verification" flag.
- #609 (R), #682 (V, 8f4984563, 2.4.3): proxy and TLS settings did not reach token or digest requests. *Rule:* one HTTP client for everything.
- #1014 (M): no default timeout. #940 (M): a long delete timed out. *Rule:* a timeout on a write means "unknown", so check state before repeating.

### Wrong request (39) and shared state (3)

- **#959 (V, ed7ff41e3, v3.0.0): High and Low halves of a permission mask were swapped**, so a copied permission level granted other rights. *Rule:* one 64-bit value; test against masks captured from a server.
- #115 (R): a subsite query returned root-site data. #183 (V, 91c07d427): rename did nothing and reported success. #735 (V, 3932c7f36, 2.5.3), #480: tenant changes went to the site host, not `-admin`.
- #1063 *(GRAPH class)* (V, 47b11ef7b, v3.3.1): `$order_by` was answered 200 and ignored. *Test:* assert exact query strings.
- #942 (M): some operations do not exist in REST. Say "not supported".
- #666 (V, e175412bf, 2.4.1): a shared default object mixed results of two searches.

Graph, usage, test and packaging classes are in the appendix; they hold little for this CLI.

## 3. Release regressions

"Introduced" is from the report unless marked V. "Fixed in" is the first tag that contains the commit.

| Introduced | Issues | Cause | Fixed in |
|---|---|---|---|
| 2.1.5, 2.1.6 | #171, #177 | item and property URL building (M) | not pinned |
| 2.1.7 | #187 | stops at 100 items (R) | not pinned |
| 2.1.10 | #216 | XML template missing from the package | packaging |
| 2.2.1 | #271, #286 | a method object was formatted into the URL (M) | not pinned |
| 2.3.0.1 | #302, #303 | renamed internal attribute (M) | 2.3.1 |
| 2.3.6 | #390, #399 | property loads ran before the context lookup (V, d8647327f) | 2.3.7 |
| 2.3.12 | #524 | `$expand` of scalar fields (R) | not pinned |
| 2.3.14 | #594 *(question)*, #599 | automatic paging off by default (V) | intended; `get_all()` added |
| 2.3.14 | #674 | nested folder path split (M) | not pinned |
| 2.3.15 | #653 | `FileCollection.add` (R) | not pinned |
| 2.4.2 | #722 | new case-sensitive site prefix check (V) | 2.4.4 |
| 2.4.2 | #703 | folder path treated as names to create (M) | not pinned |
| 2.4.3 or 2.4.4 | #748 | all request hooks copied to the digest call (V) | 2.5.0 |
| 2.5.0 | #755, #756, #762, #781 | typing imports, Python support | packaging |
| before 2.5.3 | #787 | lost file name argument (V) | 2.5.3 |
| 2.5.8 | #895 | user addressed by site-user id (M) | 3.1.0 |
| 2.5.10 | #872, #993 | fix for #866 changed item addressing (M) | 2.5.11; v3.0.0 |
| 2.5.14 | #923, #978 | whole URL quoted (V) | v3.2.0 (changelog: 3.1.1, never tagged) |
| 2.6.2 | #967, #974 | time zone comparison in token renewal (V) | v3.0.0 (V) |
| 3.0.0 | #1036, #1045 | `Self` import; NTLM guard (V) | v3.1.0; v3.2.0 |
| 3.2.0 | #1052 | quote doubled twice (V) | v3.3.0 |
| before 3.3.1 | #1063 | `$order_by` (V) | v3.3.1 |

Patterns: fixes to encoding and addressing caused the next bug three times (#918 to #978, #866 to #872 and #993, #740 to the prefix problem in section 5). Defaults changed in patch releases without notice (#599).

## 4. Problems still visible in current source

Found by reading, not by running. Paths are under `research/office365-rest-python-client/office365/`.

1. **A failed large upload can destroy the existing file.** `sharepoint/files/collection.py:199` (async: `:343`) first posts an empty file with overwrite=True, then starts the session. If the session fails, the old content has been replaced by 0 bytes (version history may still hold it).
2. **No resume and no clean-up.** `cancel_upload` (`sharepoint/files/file.py:754`) and `GetUploadStatus` (`:735`) exist but nothing calls them.
3. **`upload_with_checksum` sends only the first chunk** (default 1,024 bytes): `sharepoint/files/collection.py:163-175`. There is no loop. This matches #856 and is worse for larger files.
4. **Site prefix removed by plain text replacement.** `sharepoint/folders/collection.py:50`. On site `/sites/a`, the path `/sites/archive/x` becomes `rchive/x`, and that folder is created in the wrong site. `/Sites/A/...` is not stripped at all. String copy and move destinations go through this code (`sharepoint/files/file.py:479, 515, 549, 580`) and create missing folders.
5. **Move by path overwrites by default.** `sharepoint/files/file.py:590`.
6. **The raw read/write helpers decode their input.** `sharepoint/files/file.py:846, 870`: a file literally named `a%20b.txt` is looked up as `a b.txt`.
7. **FullMask is wrong.** `sharepoint/permissions/base_permissions.py:16, 38, 56` uses 0xFFFF for each half. From memory, SharePoint's value is High 0x7FFFFFFF, Low 0xFFFFFFFF; confirm it live. If so, setting FullMask grants less than full, and checking it never matches.
8. **Threshold errors are retried.** `runtime/retry.py:26, 54-56` treats every HTTP 500 as temporary, and `SPQueryThrottledException` arrives as 500. Non-repeatable writes are resent on 500, 502, 504 and timeouts too. Lines 208-212 also sleep after the last attempt.
9. **Every update and delete sends `IF-MATCH: *`.** `sharepoint/request.py:115, 118`. Another person's edit is overwritten without notice.
10. **A 200 answer that is not JSON is ignored for entity reads.** `runtime/odata/request.py:90-93`. An HTML sign-in or proxy page would give an empty object and no error.
11. **`validate_update_list_item` does not check per-field errors.** `sharepoint/listitems/listitem.py:529-554`; only `system_update` looks at `HasException` (`:589`).
12. **Download completion is not checked.** `sharepoint/files/file.py:980-987` reads Content-Length for progress only. The HTTP library may catch a short body itself; I did not test that. `download_operation.py:198-207` writes straight to the final name, `:375-381` counts an existing partial file as "skipped" unless resume is on, and resume does not check that the remote file is unchanged.
13. **A digest is fetched for reads as well as writes.** `sharepoint/request.py:71, 172-175` runs for every request. An identity that may read but gets 403 on `contextinfo` would fail (compare #984).
14. **Batch replies are matched by position.** `runtime/odata/v3/batch_request.py:303-308`. Fewer parts than requests is not reported.
15. **Date arguments drop the time zone.** `runtime/paths/builder.py:123` labels a local time as UTC.
16. **ACS sign-in still exists with no warning.** `sharepoint/client_context.py:340-351` calls it "still very relevant". The realm lookup at `runtime/auth/providers/acs_token_provider.py:92-98` can return `None` and has no timeout.
17. **`CamlQuery.parse` still wraps anything given to it**, including a full `<View>`: `sharepoint/listitems/caml/query.py:52-61`.

Fixed when checked: #938 (queue is cleaned, last error raised), #959 bit order, default timeouts (10 s connect, 300 s read).

## 5. Project history

- First commit 29 April 2016 by the maintainer, who wrote nearly all of it. First tag 2.1.1 on 17 February 2018.
- Commits per year: 2016 47, 2017 63, 2018 12, 2019 84, 2020 174, 2021 160, 2022 203, 2023 244, 2024 126, 2025 231, 2026 2,169.

| Tag | Date | Tag | Date | Tag | Date |
|---|---|---|---|---|---|
| 2.1.1 | 2018-02-17 | 2.3.6 | 2021-08-09 | 2.5.0 | 2023-10-15 |
| 2.1.10 | 2020-06-21 | 2.3.7 | 2021-08-28 | 2.5.14 | 2024-12-08 |
| 2.2.0 | 2020-08-12 | 2.3.14 | 2022-09-07 | 2.6.0 | 2025-03-30 |
| 2.3.0 | 2020-12-06 | 2.4.0 | 2023-02-17 | 2.6.2 | 2025-05-11 |
| 2.3.1 | 2020-12-13 | 2.4.2 | 2023-07-01 | v3.0.0 | 2026-08-02 |
| 2.3.3 | 2021-04-25 | 2.4.4 | 2023-09-03 | v3.3.1 | 2026-11-07 |

There was no release for almost 15 months between 2.6.2 and 3.0.0, the period in which Microsoft turned off the old sign-in methods.

**Auth over time:** password with SAML/IDCRL cookies and ADFS; ACS client id and secret; certificate through MSAL; interactive and device code; cookie and token renewal (2.6.x); in 3.0 password cookies refused, MSAL username/password added; NTLM repaired in 3.2.

**What 3.x changed:** 628 properties renamed without aliases, Python 2 dropped, regenerated models, typed errors, transports with timeouts, throttle pacing, a migration engine, and a generated command line `o365` (design 0003, 0007). Python 3.10 becomes the minimum in unreleased work.

### Worth borrowing

- **`doctor <command>`** (design 0007): reads the token's `scp`/`roles`, sends nothing for the permission check, and answers `have`, `missing` or `unknown`. "Unknown is not missing" is the best idea in the project. Add for SharePoint: site-level rights and `Sites.Selected` grants, which the token cannot show.
- **Permission needs declared beside each command**, per API. They dropped their stored permission list because it was outdated within three weeks.
- **Errors keyed on HRESULT and .NET type** (`sharepoint/exceptions.py`), not on translated text, each with a next step.
- **Checkpoint keyed by source identity**, saved atomically. Keying by destination path repeated work after a rename.
- **Throttle monitor**: counts and waits in the final summary.
- **Read-back as the proof of a write.**

### Avoid

- A command tree generated from the API model. Design 0003 measured 7,969 commands, with only 169 of 1,520 nouns addressable in the eight largest products.
- Deferred request queues and callbacks: root of #408, #643, #748, #868, #938, #994.
- Licence reporting: large effort, little value here.
- "Fixed" statements with no test or commit.

## 6. Not verified

- No request was sent to SharePoint. Batch rollback, FullMask and the threshold on upload need a live test.
- The 212 rows marked R are inferences.
- Issues marked M rest on what someone wrote.
- "Introduced" versions are mostly the reporter's.
- Long issue bodies and comments were trimmed, and comments were read for about 90 issues, not all.
- Design documents 0004-0006 and 0008-0010 were not read in full; the licence remark rests on the changelog and design 0007.

## Appendix: all 336 issues

Relevance is my judgement for this CLI. "Same as #n" means the same symptom family; it is not proof of an identical cause.

| # | Class | Relevance | Evidence | Lesson |
|---|---|---|---|---|
| 2 | LA | high | R | Login failure must be a typed error naming the AADSTS code; never continue |
| 5 | API | med | R | Folder listing URL wrong |
| 17 | TEST | none | R | Test suite needs a live tenant |
| 19 | TEST | none | R | Same as #17 |
| 20 | TEST | low | R | Content came back quoted |
| 28 | LA | high | R | Failed login surfaced later as string+None; stop at login |
| 31 | PKG | none | R | Python packaging/import/version support; counted only |
| 38 | PKG | none | R | Python packaging/import/version support; counted only |
| 39 | PKG | none | R | Python packaging/import/version support; counted only |
| 41 | USE | low | R | Delete was queued, never sent |
| 43 | PATH | high | R | Double the single quote in OData literals |
| 54 | PKG | none | R | Python packaging/import/version support; counted only |
| 61 | NET | med | R | TLS interception; allow a CA bundle |
| 62 | PKG | none | R | Python packaging/import/version support; counted only |
| 73 | PERM | high | R | Access denied on a folder: report path and identity |
| 74 | API | low | R | Internal type confusion |
| 78 | USE | low | R | Example out of date |
| 80 | LA | med | R | Cookie sign-in failure: legacy path, do not build |
| 84 | LA | med | R | Federated (on-prem STS) users fail password flows; offer browser/device login |
| 85 | LA | med | R | ADFS: rely on Entra browser flow, not own SAML |
| 88 | USE | low | R | Example out of date |
| 89 | PATH | high | R | Page URL given as site URL returned an empty list; validate that the URL is a web |
| 102 | PKG | none | R | Python packaging/import/version support; counted only |
| 108 | ACS | high | R | Entra client secret is not accepted by SharePoint REST app-only |
| 109 | PATH | med | R | Path not server-relative; normalise and echo the resolved path |
| 115 | API | high | R | Subweb query went to the root web, answers plausible but wrong |
| 117 | LA | med | R | Hand-built STS XML was rejected; use OAuth only |
| 118 | LA | high | R | Error handler dereferenced a missing response; handle no-response errors separately |
| 120 | LA | high | R | Auth failure reported as success; login must verify with a real call |
| 121 | LA | high | R | Same as #118 |
| 122 | PKG | none | R | Python packaging/import/version support; counted only |
| 124 | META | high | R | Editor write gave 500; use ValidateUpdateListItem |
| 128 | META | med | R | Same as #124 |
| 138 | PERM | high | R | 403 on /_api/web; print identity, scopes and site |
| 154 | API | med | R | Remove-from-group call form |
| 156 | LA | med | R | Password flow failure; report cause, suggest interactive login |
| 161 | UPL | high | R | About 250 MB limit on Files/add; use sessions |
| 162 | API | high | V | copyto() called the server's moveto operation (0fa47c3fc); test that the source survives a copy |
| 170 | LA | med | R | AADSTS50126 (bad credentials) must be shown verbatim |
| 171 | API | med | M | 2.1.5 item-by-id regression |
| 174 | LA | med | R | Auth broke on upgrade; legacy path only |
| 177 | API | med | M | 2.1.6 regression in property URL |
| 181 | PKG | none | R | Python packaging/import/version support; counted only |
| 183 | API | high | V | Rename was a silent no-op (91c07d427); read back |
| 186 | PATH | med | R | 400 on download from path form |
| 187 | LVT | high | R | Stopped at 100 items; follow the next link |
| 188 | CM | med | R | Bad request from destination form |
| 195 | DL | med | R | Binary corrupted across platforms; no text mode |
| 206 | UPL | high | M | Session was not finished, leaving an empty file (464ad0c7c) |
| 207 | LA | med | R | Token endpoint answered something other than expected XML; check status/type first |
| 210 | LA | med | V | Cookie request used the wrong verb for federated users (352c94ef8) |
| 213 | ACS | low | V | Dictionary changed while iterated (352c94ef8) |
| 216 | PKG | none | R | Python packaging/import/version support; counted only |
| 220 | NET | med | R | Same as #61 |
| 221 | API | low | R | Query object not serialised |
| 224 | API | med | R | Create item needs type name |
| 237 | API | med | R | Same as #224 |
| 243 | PKG | none | R | Python packaging/import/version support; counted only |
| 244 | ACS | high | R | ACS secret expired after 12 months, shown as KeyError; show expiry in auth status |
| 246 | ACS | med | R | Auth depended on URL form; normalise to scheme+host |
| 247 | LA | med | R | Cookie sign-in failure; legacy |
| 250 | PKG | none | R | Python packaging/import/version support; counted only |
| 251 | NET | med | R | Connection reset; retry only safe requests |
| 257 | PKG | none | R | Python packaging/import/version support; counted only |
| 259 | API | low | R | getChanges needs a ChangeQuery body |
| 260 | USE | low | R | Printed object, not data |
| 265 | UPL | high | V | File not larger than a chunk gave 0 bytes (5dbbf60c7); test size boundaries |
| 266 | PATH | high | R | Quote in file name on raw download path |
| 267 | LA | med | R | Assumed one cookie name; do not index into responses blindly |
| 269 | PKG | none | R | Python packaging/import/version support; counted only |
| 270 | LA | med | R | Assumed the other cookie name; same rule |
| 271 | API | med | M | Method object formatted into URL (2.2.1) |
| 272 | LA | med | V | Re-serialised signed SAML assertion broke its signature (476bbce4f); never re-serialise signed data |
| 275 | PKG | none | R | Python packaging/import/version support; counted only |
| 276 | GRAPH | med | R | Nested folder paging/recursion in Graph |
| 278 | LA | high | V | Password not XML-escaped (e17515d70); never build protocol bodies by string templating |
| 282 | PKG | none | R | Python packaging/import/version support; counted only |
| 283 | DIG | high | V | Access-denied on write after digest trouble; digest cache rewritten in a29a297c3 |
| 286 | API | med | M | Same as #271 |
| 290 | LVT | high | R | CAML wrapped twice; unknown XML silently returned everything |
| 296 | PKG | none | R | Python packaging/import/version support; counted only |
| 298 | PKG | none | R | Python packaging/import/version support; counted only |
| 302 | STATE | low | M | 2.3.0.1 attribute regression |
| 303 | STATE | low | M | Same as #302 |
| 304 | LA | med | R | ADFS answer had no Assertion; [0] crashed |
| 306 | LA | med | V | Validity check knew only FedAuth, not SPOIDCRL (3244d191f) |
| 308 | LA | med | R | Same family as #306 |
| 309 | BAT | med | R | Item add in batch failed; check each part |
| 311 | USE | low | R | Token string where callback expected |
| 312 | NET | med | R | Same as #61 |
| 313 | CM | high | R | Move took files only; compare counts afterwards |
| 314 | ACS | high | M | Tenant disables ACS app-only by default; name the tenant setting |
| 315 | CERT | high | V | Scope built from the site URL, not the host; same cause as #541 (inferred for this issue) |
| 320 | LA | high | M | Special characters in password again, repeated bad logins can lock the account; no auth retry loop |
| 325 | PKG | none | R | Python packaging/import/version support; counted only |
| 326 | PKG | none | R | Python packaging/import/version support; counted only |
| 329 | API | med | M | Version delete had no URL (08d94f920) |
| 331 | PATH | med | R | Returned content/path misuse when reading a File |
| 336 | SHAPE | high | R | Error text parsed as JSON |
| 337 | ACS | med | R | Realm parsed from a header that on-prem did not send |
| 338 | LA | med | M | Service-side change in April 2021 broke cookie sign-in (dc5915520); legacy auth breaks without notice |
| 342 | UPL | high | R | Whole file held in memory; stream |
| 349 | BAT | high | M | Batch size limit; chunk at 100 |
| 356 | CM | med | V | Destination URL concatenated wrongly (b3102a660) |
| 360 | CM | med | V | Same fix as #356 |
| 365 | FV | high | V | Item type name missing on update (b1e850bcd) |
| 367 | BAT | high | R | Items were created although an error was reported; read back |
| 368 | LA | med | R | Cookie sign-in failure; legacy |
| 369 | NET | med | R | Timeout; bounded and explained |
| 372 | NET | med | R | Self-signed proxy CA; use OS trust store |
| 376 | UPL | high | R | Same as #342 |
| 379 | API | low | R | Document set creation: separate endpoint |
| 380 | FV | high | R | Single and multi taxonomy fields need different payloads |
| 383 | PATH | med | R | Folder missing or path wrong gives 404 on upload; check folder first |
| 387 | PKG | none | R | Python packaging/import/version support; counted only |
| 390 | API | med | R | 2.3.6 query order regression |
| 395 | ACS | high | M | Same as #314 |
| 398 | NET | low | R | DNS failure: name the host |
| 399 | API | high | V | Context web lookup ran in the wrong order (d8647327f) |
| 401 | API | med | V | Folder call returned a File (52cb933c5) |
| 402 | PKG | none | R | Python packaging/import/version support; counted only |
| 405 | USE | low | R | API misuse |
| 406 | PATH | med | R | Same as #383 |
| 408 | DL | high | M | Retry changed GET to POST; requests must be immutable |
| 411 | PKG | none | R | Python packaging/import/version support; counted only |
| 413 | LA | med | R | Guest users could not use password flow; support guest tenant in browser login |
| 415 | API | med | M | Update without loaded Id used a wrong URL |
| 417 | USE | low | R | API misuse |
| 424 | THR | high | R | Retry-After ignored |
| 425 | SHAPE | high | V | "429 ..." text parsed as JSON (7b771022a wraps it); check status first |
| 426 | API | med | R | Wrong verb for regional settings |
| 427 | LVT | high | M | Opaque 500 on 56k rows; index column, order by ID, page |
| 434 | PKG | none | R | Python packaging/import/version support; counted only |
| 436 | PERM | high | R | Token with neither scp nor roles: no permission was granted/consented |
| 437 | PATH | high | M | Long names exceed the URL limit; address by UniqueId |
| 438 | GRAPH | none | R | Mail, out of scope |
| 442 | GRAPH | none | R | Mail, out of scope |
| 452 | UPL | med | R | SPBITSSessionNotFound; restart from known offset |
| 453 | LA | med | R | Empty/HTML STS answer parsed as XML |
| 456 | ACS | high | R | "Acquire token failed: None" carries no cause; keep the server body |
| 466 | SHAPE | high | R | "403 FORBIDDEN" parsed as JSON |
| 472 | PATH | high | R | %2520: input URL encoded twice |
| 473 | PKG | none | R | Python packaging/import/version support; counted only |
| 479 | PATH | med | R | 404 from path form; echo resolved path |
| 480 | API | high | M | Tenant property update went to the site host |
| 481 | PKG | none | R | Python packaging/import/version support; counted only |
| 486 | PATH | high | M | # in folder needs DecodedUrl (44d7c9ece) |
| 488 | NET | high | R | Reset in mid-upload; resume by offset |
| 489 | NET | med | R | Same as #488 |
| 490 | UPL | low | R | Overwrite/bytes format confusion |
| 492 | LA | med | R | Same as #304 |
| 505 | PATH | high | M | # in file name; default to ...ByServerRelativePath from 2.3.13 |
| 509 | API | med | M | datesInUTC missing on SP2016; capability check |
| 513 | GRAPH | none | R | Mail, out of scope |
| 514 | LA | high | R | Same as #118 |
| 515 | PATH | high | R | Subsite path sent to the root web; resolve the web first |
| 517 | PKG | none | R | Python packaging/import/version support; counted only |
| 524 | API | med | R | 2.3.12 expanded scalar fields |
| 527 | CM | med | V | Path type mismatch (038074ad5) |
| 529 | PKG | none | R | Python packaging/import/version support; counted only |
| 531 | PATH | med | R | Root of the -my host used; personal sites need their own web URL |
| 532 | CM | med | R | Destination is parent or new path? Define it |
| 535 | PKG | none | R | Python packaging/import/version support; counted only |
| 539 | SHAPE | high | R | Same as #425 |
| 540 | CERT | med | R | PFX passed where PEM expected; detect the format |
| 541 | CERT | high | V | Audience must be https://host/.default (45fa3701c, 2.3.14) |
| 556 | GRAPH | low | R | Token callback shape |
| 568 | CERT | low | M | Accept key material from memory/env, not only a path |
| 569 | THR | med | V | Off-by-one attempts (ecc02a2f6) |
| 571 | USE | low | R | API misuse |
| 572 | PATH | med | R | Path form error on streaming |
| 575 | PKG | none | R | Python packaging/import/version support; counted only |
| 591 | NET | med | R | Same as #61 |
| 593 | LA | med | R | Search reported an auth failure; keep auth and API errors separate |
| 598 | DL | high | R | A .json file was parsed as an API answer |
| 599 | LVT | high | V | 2.3.14 turned paging off by default; print "truncated" or page all |
| 600 | LVT | med | M | $skiptoken link was rebuilt wrongly; replay verbatim |
| 604 | ACS | high | R | Missing realm header became a None crash |
| 608 | LVT | high | R | Same as #290 |
| 609 | NET | high | R | Proxy not applied to auth requests |
| 610 | UPL | low | R | Path vs handle argument |
| 611 | USE | med | R | Search needs trimming/row limits understood |
| 612 | API | low | R | Library misuse/typing |
| 620 | UPL | med | R | One recursion per chunk; loop |
| 622 | GRAPH | none | R | Calendar, out of scope |
| 624 | PKG | none | R | Python packaging/import/version support; counted only |
| 626 | LVT | med | R | Method availability by version; no transferable rule beyond paging |
| 628 | USE | med | M | Provisioning lag; eventual consistency |
| 631 | PATH | med | R | Same as #479 |
| 634 | API | low | R | Property not loaded |
| 636 | LVT | high | V | folder.files stopped at 5,000 (bf831abd7) |
| 642 | UPL | high | R | Same as #161 |
| 643 | API | high | M | Download handler leaked GET into the next upload |
| 645 | API | med | V | Path built from folder expansion (a78de8f5c) |
| 646 | USE | med | R | Version history is per item and paged |
| 648 | ACS | high | M | Same as #314 |
| 653 | API | med | R | 2.3.15 add() regression |
| 657 | NET | med | R | Hook API changed; one client for all requests |
| 658 | FV | med | R | Taxonomy update failed; look up field type first |
| 661 | NET | med | R | TLS error hidden by None crash |
| 666 | STATE | high | V | Shared default object accumulated search results (e175412bf) |
| 670 | LA | med | R | HTML parsed as XML; check content type |
| 671 | PATH | high | R | Same as #515 |
| 674 | PATH | high | M | 2.3.14 nested folder regression; 403 on Folders/Add at root |
| 679 | THR | med | M | Search has its own low rate limit; pace it |
| 680 | GRAPH | low | R | Internal state |
| 682 | NET | high | V | Settings not applied to contextinfo (8f4984563) |
| 687 | DIG | high | M | Sharing calls that look like reads are POSTs and need a digest |
| 697 | LOCK | high | M | 423 while co-authored; typed error naming the owner, no silent retry |
| 701 | CM | med | R | Copy needs a parent object; stateless calls avoid it |
| 702 | SHAPE | med | R | Empty body parsed as JSON; user lacked app permission |
| 703 | CM | high | M | 2.4.2 split a server-relative path into folders and called Add('sites') |
| 705 | FV | high | R | Multi taxonomy partly written without an error; read back |
| 706 | LVT | high | R | Same as #290 |
| 707 | PERM | med | R | 403 on listing; same rule as #138 |
| 709 | LA | high | R | Same as #118 |
| 712 | PKG | none | R | Python packaging/import/version support; counted only |
| 717 | BAT | high | V | Batch lost the list item type name (fbf3c2ed2) |
| 718 | ACS | med | R | Token failure without cause; see #456 |
| 722 | PATH | high | V | 2.4.2 prefix check was case-sensitive (0dd6039e0); site paths compare case-insensitively |
| 723 | API | med | M | Parameter names (2c70c9e81) |
| 726 | LVT | high | M | Files/add can hit the threshold though only writing |
| 728 | UPL | high | M | No resume after a proxy outage; persist upload id and offset |
| 729 | API | med | R | Attachment upload form |
| 730 | SHAPE | low | R | Object model gap |
| 734 | API | med | R | Update via file path fails; address the list item |
| 735 | API | high | V | Admin endpoint needs admin host and site id key (3932c7f36) |
| 740 | CM | med | V | Site path not stripped (077404364); that fix is itself unsafe |
| 741 | USE | low | R | Same as #311 |
| 748 | DL | high | V | Handler leak changed the download verb (6505e2344, 2.5.0) |
| 755 | PKG | none | R | Python packaging/import/version support; counted only |
| 756 | PKG | none | R | Python packaging/import/version support; counted only |
| 758 | LVT | med | M | Too many lookup columns also trips the threshold |
| 760 | PERM | high | M | termStore v2.1 refuses non-OAuth sessions |
| 762 | PKG | none | R | Python packaging/import/version support; counted only |
| 764 | CM | med | M | Parent missing after lookup by path |
| 766 | API | med | M | Password link needs ShareLink settings (d1650c8d5) |
| 773 | PKG | none | R | Python packaging/import/version support; counted only |
| 781 | PKG | none | R | Python packaging/import/version support; counted only |
| 783 | USE | low | R | Same as #311 |
| 786 | PKG | none | R | Python packaging/import/version support; counted only |
| 787 | CM | high | V | Lost the new-name argument (671e177be); show final destination in the plan |
| 788 | BAT | med | M | URI too long in batch |
| 793 | UPL | low | V | In-memory stream unsupported (048f90032) |
| 797 | CERT | high | M | Tenant argument was wrong; accept GUID or domain and check early |
| 798 | GRAPH | med | R | driveItem reached via site lost its drive id; keep drive id + item id |
| 799 | GRAPH | med | R | Same as #798 |
| 800 | GRAPH | med | R | Same as #798 |
| 801 | GRAPH | none | R | Workbook, out of scope |
| 808 | PATH | high | R | Quote bug again on another code path; one encoder only |
| 814 | AUD | high | M | Token had the wrong audience; decode aud before the first call |
| 816 | ACS | med | R | Same as #718 |
| 817 | UPL | med | R | Text upload altered; always send bytes |
| 818 | NET | low | R | Connection failure; environment |
| 824 | PERM | high | R | User may read a file but not the web; do not probe the web first |
| 829 | PKG | none | R | Python packaging/import/version support; counted only |
| 832 | API | high | R | ensureUser needs the claims login form |
| 835 | BAT | med | M | Graph batch differs: 20 requests, JSON headers |
| 836 | CERT | med | V | Encrypted key needs a passphrase (0885ff8d2, 2.5.7) |
| 843 | META | high | M | Author/Editor change ignored; user later needed FullControl, not Manage |
| 848 | PKG | none | R | Python packaging/import/version support; counted only |
| 854 | SHAPE | high | M | Same as #425 |
| 856 | UPL | high | R | Checksum upload left a 0-byte file; code is still wrong |
| 857 | CERT | high | R | PEM held a certificate but no private key; say exactly that |
| 861 | FV | med | V | Choice field needs its own type (59774a3e3) |
| 866 | GRAPH | med | M | Item id replaced after upload (6334eb3e1) |
| 868 | BAT | high | V | Batch succeeded and did nothing (eada60c54) |
| 870 | PERM | med | R | 400 on download, cause unproven; keep body and correlation id |
| 871 | BAT | med | V | GET was put in a change set, binary body decoded as text (2f3bbc426) |
| 872 | GRAPH | med | V | That fix broke shares (cleanup diff 5d3ca94b9) |
| 873 | FV | med | M | Same as #861 |
| 874 | PATH | high | R | Raw download path skipped the encoder |
| 875 | PATH | med | M | Sharing URL token: UTF-8, base64url, no padding |
| 877 | AUD | high | R | Graph token used on SharePoint; one token per resource |
| 880 | NET | low | R | Expired certificate in the chain |
| 885 | LA | med | R | Password token via /common; use the tenant authority (cause not proven) |
| 887 | GRAPH | med | M | $select ignored for drive items |
| 888 | LA | high | R | Same as #118, user proposed the null check |
| 895 | API | high | M | User addressed by site-user id gives 404 |
| 897 | PERM | high | M | Lack of access appears as 404 "does not exist"; word 404 as missing-or-hidden |
| 898 | GRAPH | none | R | Defender, out of scope |
| 902 | ACS | high | M | ACS switched off by the service; recommend certificate |
| 904 | LA | med | M | Worked last week, fails now: service retirement; say so in the error |
| 905 | USE | low | R | Callback signature |
| 907 | GRAPH | med | R | Search page size cap |
| 909 | LA | med | M | Same as #904 |
| 912 | LA | med | M | Intermittent failures during retirement rollout looked like flakiness |
| 913 | GRAPH | none | R | OneNote, out of scope |
| 915 | LVT | high | V | Some endpoints never send a next link; full page means keep asking (b855f8696) |
| 918 | PATH | high | V | Fix quoted the entire URL (d136856e1, 2.5.14) |
| 922 | USE | low | R | Credential type misuse |
| 923 | PATH | high | V | That fix broke callers who had pre-encoded; never change encoding contract silently |
| 924 | LOCK | high | M | Same as #697 |
| 928 | ACS | high | M | Token issued yet API says 401: secret-based app-only is refused by SharePoint |
| 929 | FV | med | R | Taxonomy update; see #380 |
| 933 | THR | high | V | Permanent 400 was retried and the final error swallowed (ed0556afb) |
| 936 | LVT | high | V | Same as #636 |
| 938 | THR | high | R | Exhausted retries left the query queued; state is clean in current source |
| 940 | NET | high | M | Deleting 2 GB versions timed out; unknown outcome, then poll |
| 941 | USE | med | R | Remove Version attribute from field XML before replay |
| 942 | API | med | M | Documented REST limit for site content types; say "not supported" |
| 943 | BAT | med | M | Same as #717 |
| 944 | DL | high | R | Same as #598 |
| 946 | FV | med | R | Multi-lookup value shape regressed |
| 947 | EXP | high | M | No renewal in long runs (d14de37a6, 2.6.0) |
| 949 | CM | high | M | Move into a big library hit the threshold |
| 950 | EXP | high | M | Fails after a wait; renew before expiry |
| 951 | USE | low | R | Signature change in 2.6.0 |
| 954 | NET | low | R | Packaged CA bundle missing |
| 956 | API | med | V | GetComments sent as POST (fc2705d4c) |
| 959 | API | high | V | High and Low permission halves swapped (ed7ff41e3); test with known masks |
| 962 | TEST | none | R | Tests only |
| 967 | EXP | med | V | Naive/aware datetime comparison after the renewal change; use one UTC time type |
| 973 | CERT | high | M | Graph permissions granted, SharePoint permissions needed; doctor must keep them apart |
| 974 | EXP | med | V | Same as #967 |
| 978 | PATH | high | V | Encoded ( ) $ in the call syntax gave 400 (4aacce95d) |
| 979 | PATH | med | M | String subclasses/GUIDs lost their quotes; use typed literals |
| 981 | LA | high | M | SharePoint Online legacy SAML sign-in shut off; do not implement |
| 982 | LA | med | M | Same as #981 |
| 983 | CERT | high | M | 401 on contextinfo with certificate: check key, consent and SharePoint resource permissions |
| 984 | PERM | high | M | 403 on contextinfo means no site access; do not call it for reads |
| 985 | AUD | med | R | AADSTS700016 text names the client id as application id; explain it |
| 987 | GRAPH | none | M | Workbook, out of scope |
| 988 | CM | high | V | Long path in URL; MoveCopyUtil takes paths in the body (287e59ff1) |
| 989 | THR | med | R | 429 after two requests; cause unproven |
| 990 | GRAPH | med | R | Default id computed once; generate per call |
| 993 | GRAPH | med | M | Upload URL form regressed 2.5.10 (11c72cb21) |
| 994 | DL | low | M | Deferred write ran after the file closed |
| 1004 | NET | med | R | Same as #61 |
| 1012 | LA | high | M | IDCRL retired 1 May 2026 (maintainer and linked Microsoft post) |
| 1014 | NET | high | M | No default timeout, endless hang; set one |
| 1036 | PKG | none | R | Python packaging/import/version support; counted only |
| 1045 | LA | med | V | Retirement guard also blocked on-prem NTLM (67fc3ad03, ccfcf3d08); scope guards by environment |
| 1052 | PATH | high | V | Quote doubled twice (676136607); property-test the encoder |
| 1063 | GRAPH | high | V | $order_by accepted with 200 and ignored (47b11ef7b); test the wire names |
| 1076 | UPL | med | M | Temp file reopened on Windows (unreleased fix); test Windows |

---
## Corrections after building (2026-12-29)

The text above is as it was written, before any code. The line numbers are those of this file.

- **Line 197, item 7, "From memory, SharePoint's value is High 0x7FFFFFFF, Low 0xFFFFFFFF; confirm it
  live".** Confirmed for `High` (2147483647). `Low` was 4294705151 for the administrator of a OneDrive,
  in a browser, on one site (Observed; `docs/api-notes.md`, Q6). That is `0xFFFFFFFF` without the bit
  262144, `AddAndCustomizePages`. So a client that compares with `0xFFFFFFFF` would not find full control
  there either. `spo` compares no number. Its test `r16_permission_masks_match_server_samples` still uses
  `Low` 4294967295, from the clients' source, and does not hold the observed value (`docs/SPEC.md`
  section 14).
- **The HRESULTs taken from this client's source.** Eight have been seen live since. `-2130575306`
  (checked out) and `-2147024893` (path not found) have not (`docs/SPEC.md` section 4.6).
- **`ValidateUpdateListItem` and its `HasException`.** `spo` does not send that request: rows are written
  as JSON to `items`, which can name the version (`docs/SPEC.md` section 11, 6.1). What this report says
  about errors inside that answer has nothing to apply to.
