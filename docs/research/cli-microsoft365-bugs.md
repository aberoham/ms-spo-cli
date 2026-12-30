# Bug and regression lessons from pnp/cli-microsoft365

Source: the 247 SharePoint, auth and transport issues in `issues/m365-bugs-sp.jsonl`, the local clone at commit e824287b9 (2026-12-23, v12.2.0 in progress) and a small number of issue comment threads.

## 0. Method and limits

- All 247 issue bodies were read in condensed form: template sections (versions, OS, shell, doctor output) and stack frames were dropped, lines were cut at 420 characters, and five long, mostly log-filled bodies (4225, 4701, 5891, 6038, 6751) were cut in the middle.
- 243 of the 247 are closed. Four are open: 6399, 6642, 6727, 7126.
- Fix commits were found by searching commit messages for `#N`. 56 of the 247 issues have no commit that mentions them.
- Diffs were read truncated, usually to the first 30 to 50 changed lines per commit, without the test files.
- Nothing was run against a live tenant, and no repository code was executed. Two regular-expression behaviours (section 5, items 1 and 6) were reproduced by running the same expression on its own in Node.
- Evidence codes in the tables:
  - **V**: root cause seen in the fix diff or in current source.
  - **C**: a commit references the issue, but this report relies on the issue text and commit title, not on a root cause checked in the diff.
  - **R**: inferred from the report or its comments only.

## 1. Counts per class

Each issue has exactly one primary class, chosen by the cause of the defect and not by the command it appeared in. Where two classes fit, the one that gives the more useful rule for a new CLI was chosen, so the counts are a judgement and not a measurement.

| Class | Meaning | Issues | High relevance |
|---|---|---|---|
| SPFX | SPFx project tooling, not in scope | 44 | 0 |
| DOCS | Docs, option naming, defaults, validation text | 34 | 1 |
| AUTH | Sign-in, tokens, credentials | 21 | 9 |
| SERVICE | Service-side change or undocumented API | 18 | 9 |
| EXIT | Error handling, partial or silent failure | 15 | 9 |
| ESC | Encoding and escaping | 13 | 6 |
| OPT | Option parser collisions and leaks | 12 | 6 |
| TYPE | Value conversion, empty against absent | 12 | 10 |
| SHAPE | Response shape assumptions | 11 | 4 |
| OUTPUT | stdout, stderr and formatting | 9 | 5 |
| APPONLY | App-only limits and permissions | 7 | 5 |
| RMW | Read-modify-write data loss | 7 | 6 |
| XFER | Upload and download | 7 | 4 |
| GROUP | Group-connected sites and recycle bins | 6 | 5 |
| PATH | Site, folder and URL paths | 6 | 3 |
| PROXY | Proxy and TLS | 5 | 3 |
| CSOM | CSOM request construction | 4 | 2 |
| HOST | Wrong host or token audience | 4 | 3 |
| TELEMETRY | Telemetry | 4 | 1 |
| PAGING | Incomplete listing | 3 | 2 |
| ASYNC | Long-running jobs | 2 | 2 |
| CLOUD | National clouds | 2 | 1 |
| INHERIT | Implicit permission inheritance change | 1 | 1 |
| **Total** | | **247** | **97** |

Relevance: high 97, med 60, low 45, none 45. Evidence, for the 203 non-SPFX issues plus 1723: V 115, C 54, R 35.

No issue in the set was about throttling. The throttling findings in section 5 come from reading the source.

## 2. Instructive issues per class

### AUTH: sign-in, token cache, credentials
| Issue | Symptom | Root cause | Fix | Ev. | Rule or test for `sharepoint` |
|---|---|---|---|---|---|
| 2466, 3431, 3452 | Password with special characters fails; two years later every password login returns 400 | `encodeURIComponent(password)` was added by hand. It was removed when login broke in 5.4.0; that the auth library had started encoding too is inferred | d61674b75, e0e15063d | V, cause of the second part R | One form encoder. Wire test with `@ & + % '` in a secret |
| 5891 | "New token" request returns the old token | Command cleared the CLI cache but MSAL served its own | 2c8da9338 (`skipCache`) | V | `--refresh` bypasses every cache layer; test with two layers |
| 6038 | Certificate login returns invalid_client | Fix moved `@azure/msal-node` from ^2.8.0 to ^2.7.0, with no source change | cd0840853 | V for the version change, R for what changed inside MSAL | Pin auth crates; golden test of the client assertion header and claims |
| 6290, 6692 | Refresh ignored the proxy; the fix then broke device code login | New network client threw on HTTP 400 `authorization_pending` | 68e0c9a5f, fa057b8ef | V | Treat OAuth 400 bodies as protocol states. Test pending, slow_down, expired and declined |
| 7589 | App-only login crashes, then every later command crashes | Token had no `oid`; the bad connection was already saved | cbb53968f | V | Optional claims are `Option`. Validate before saving; a bad state file must give a clear error and allow logout |
| 1162 | Nobody can sign in when Yammer is not licensed | One consent list covered all services | d80b962a6 (`consent`) | V | Ask for scopes per resource, only when needed |
| 6353 | AADSTS700016 since 2024-09-09 | Shared multi-tenant app 31359c7f-... was removed | none | R | No shared app. Require the user's app id |
| 6399 (open) | Redirect URI mismatch | Listener uses `http://localhost:port`; docs describe another redirect type | none | V in source | Print the exact redirect URI and platform type to register |
| 6642 (open) | Certificate path from setup fails | The path is used as if it were the certificate content | none | V in source | Typed certificate source |
| 6727 (open) | Azure DevOps federated login fails later in the job | Each new resource token needs the pipeline variables again | none | V in source | Re-request the assertion per token and explain which variable is missing |

### HOST, CLOUD: which host, which audience
| Issue | Symptom | Root cause | Fix | Ev. | Rule or test |
|---|---|---|---|---|---|
| 113, 118 | Auth error on a site while connected to the admin site | Admin-host token reused for another host | f561437c1, c64adedcf | V (118: title only) | Cache tokens by scheme and host of the request |
| 1180 | Hub site associations fail | The aggregated list is on the admin host | 242c79334 | V | Every operation declares `Tenant`, `Admin`, `My` or `Graph` host |
| 6093 | USGov forced GCC High sign-in | GCC uses the public login and Graph endpoints | 721133982 | V | Cloud enum with a tested endpoint table; GCC is not GCC High |
| 1833 | GCC High login fails on entitlements | Shared app had no entitlement there | none | R | Own app per cloud |

### APPONLY: permissions and app-only limits
| Issue | Symptom | Root cause | Fix | Ev. | Rule or test |
|---|---|---|---|---|---|
| 1734, 1738 | Certificate login cannot create group sites, or fails on any command | `CreateGroupEx` is not available app-only; host discovery calls Graph `/sites/root` and needs Sites.Read.All | bf068b774 (docs) | V | Capability table per auth mode, checked before the call. Accept a configured tenant host |
| 2564 | Page copy denied | `DenyAddAndCustomizePages` was on | none | R (comments) | On 403, list likely causes including this setting |
| 3373 | `list list` denied for limited users | `$expand=RootFolder` asked for more than the user may read | f95fadb23 | V | Ask only for the properties shown; test with a low-privilege fixture |
| 5204 | App permission add fails for third-party apps | Looked in applications, not in servicePrincipals | e87cddb8a | V | Use servicePrincipals for lookup |

### ESC: encoding and escaping
| Issue | Symptom | Root cause | Fix | Ev. | Rule or test |
|---|---|---|---|---|---|
| 1179, 7552 | Apostrophe breaks upload; later `my'file.pdf` is stored as `my''file.pdf` | Name was doubled in the command. In 2022 the URL helper also began doubling. Wrong names were written from fa07e1a3b (2022-11-06) to 2f0efd226 (2026-08-30) | 634e1a0ca, fa07e1a3b, 2f0efd226 | V | Raw names everywhere; encode only in the URL builder. Property test: stored name equals given name |
| 2704 | Names with special characters give errors | Percent encoding without quote doubling. The list-view threshold error in the same report was not addressed | b103652c7 | V | `ODataLiteral` type |
| 4090 | Filters fail | Literal encoder used on a whole filter expression | 856adbda0 | V | `ODataLiteral` and `ODataExpr` are different types |
| 6430 | `&` breaks batch update | No XML escaping of values. The single-item path still lacks it (section 5) | 9a89b3fc5 | V | XML writer only; fuzz `& < > " '` and newlines |
| 2114 to 2202 | Page commands fail on valid pages | JSON was cut out of HTML-escaped canvas by regular expressions | aed7a8f6c and others | V for 2114 and 2198 | Use the SitePages API |

### TYPE, OPT: argument handling
| Issue | Symptom | Root cause | Fix | Ev. | Rule or test |
|---|---|---|---|---|---|
| 702, 1297, 3405, 5059, 5789, 7693 | `007` becomes 7, `1.0` becomes 1, digit-only titles fail | Parser converts anything that looks like a number. Fixed command by command from 2018 to 2026 | b0f577ee0, 05aa2ca2b, 30bb957e3, fe73371af, c30cc0e5e, c3fc74a41 | V | Values are `String` until the field type is known. Shared table test: `007 1.0 1e5 true null ""` |
| 707 | Empty variable stored as `true` | Missing value read as a flag | none | R | A value option without a value is an error |
| 6055 | `list get` with an empty id returns the web | Empty id produced a shorter valid URL | none | R | Identifiers are non-empty newtypes |
| 4562, 5228, 6337 | 0, empty text and empty password are rejected | Truthiness tests | 78ead72c4, e6e2011cb, 771745045 | V | `Option`, with absent and empty distinct |
| 1903, 1936, 1947, 1984, 5750 | Settings and items receive `_` or global options as fields | Unknown options are passed through as field values | 0f2e65444, afd0fc19c, bd4179cb7, 20b174c7c, 66be09fbb | V | No pass-through. `--field Name=Value` only |
| 2134 | Password starting with `@` read as a file | `@` expansion applied to every option | ccab70aa8 | V | Only named options may read files |

### CSOM
| Issue | Symptom | Root cause | Fix | Ev. | Rule or test |
|---|---|---|---|---|---|
| 4167 | Several fields in a system update fail | All parameters sat in one `Method` | 1d9bbd2a2 | V | One `Method` per field; golden XML for 0, 1 and 3 fields |
| 5156 | `disableFlows` fails | Property is an enum: Unknown 0, Disabled 1, Enabled 2 | bacf72e90 | V | Typed CSOM enums |
| 6805 | Version policy cannot be set by REST | CSOM only, per the comments | none | R | Record which API each operation needs |

### EXIT, SHAPE, OUTPUT: reporting the truth
| Issue | Symptom | Root cause | Fix | Ev. | Rule or test |
|---|---|---|---|---|---|
| 511 | Site creation fails with exit 0 | Error was logged, not returned | d36263903 | V | Errors only through `Result`; exit code test per error class |
| 2300, 2861, 4703, 5889 | Expected errors not recognised | Branching on message text, broken by a library change or a localized tenant | cc0cb62ff, 80d3cf7b2, 37270b738, none | V; 5889 from the report | Branch on status and error code only |
| 4055, 4829 | Success reported, work not done | Promotion skipped; `return` after checkout | b6ee21402, 5758852f4 | V | Read back after write |
| 5685 | Batch failure unreadable | Batch part held an `error` object | d579d9b54 | V | Check every part inside HTTP 200, also `ErrorInfo` and `HasException` |
| 6011 | Failed upload leaves file checked out | Cleanup path broken | 0d77a130a | V | Fault-injection test at each step |
| 7674 | External users not listed | Trusted `TotalUserCount` of 0. CSOM dates also have a 0-based month | 9bbc66925 | V | Trust the rows; date fixture for January and December |
| 6263, 3391 | List get fails on lists; lookups fail | Property valid for libraries only; missing `$expand` | f54981343, 3f666ea42 | V | Conditional select; derive expand |
| 1266 | Piped JSON cut at 64 KB | Process exit before stdout drained | bbe3e6afd | V | Flush and test through a slow pipe with more than 1 MB |
| 2807 | Newline fix introduced corruption | Regular expression on serialised JSON | 1a51103e6 | V | Never edit serialised JSON; round-trip test |
| 5461, 6133 | Debug data on stdout; result on stderr | Stray log call; wrong logger | b429cd94c, f1d6671b8 | V; 6133 C | One renderer owns stdout |

### XFER, PATH, PAGING, ASYNC
| Issue | Symptom | Root cause | Fix | Ev. | Rule or test |
|---|---|---|---|---|---|
| 1796 | Large download fails | Buffered in memory | 2f8d4bd6e | V | Stream to a temp file, then rename |
| 2120, 2863 | Upload over limit fails | HTTP library default body limit | cbb935b26, 2acff8e11 | V | One chunked upload path |
| 2199 | Uploaded file larger than source | Last chunk not trimmed | 9017fbc0d | V | Test sizes 0, 1, chunk-1, chunk, chunk+1; compare size after upload |
| 7591 | Text download printed as an object | JSON content auto-parsed | 2dc4b4aae | V | Bodies are bytes |
| 3823, 5018, 6618, 7610 | Root folder, root site and `/teams/` fail | Special cases missed in string handling | be40d965f, 56616b902, 357d72dcf, 332f85723 | V | One URL type; table test over root, sites, teams, personal, subsite |
| 2692 | 1300 of 23000 sites | First page only | 0967ce325 | V | Follow pages; if stopped, mark the result incomplete and exit non-zero |
| 5710 | Search results repeat or go missing | `StartRow` paging | d623bceca | V | Page by `IndexDocId`, sorted by `[DocId]` |
| 5504, 6422 | Wait repeats the restore; copy result missing | Wait loop re-posted; result lags job state | 98dfa88b5, 21f578792 | V | Poll with reads, deadline, bounded extra polls |

### RMW, GROUP, INHERIT, SERVICE: changes with side effects
| Issue | Symptom | Root cause | Fix | Ev. | Rule or test |
|---|---|---|---|---|---|
| 2068, 2211, 2216 | Page content or settings lost | Partial or needless save | 018d5c55f, da6adc42b, 3649ca183 | V | Minimal writes; compare before and after |
| 6462, 6708 | Newer page parts dropped | Unknown JSON not kept on round trip | 971a1d9a8, ab63fd234 | V | Keep unknown JSON |
| 3186, 5218, 5224 | Group deleted, site kept; purge flag could hit a live site (as reported) | Site and group are separate objects with separate recycle bins | b7851a41b, e0ad7a4a8, 3a0207fdb | V | Check state first; report the final state of both |
| 3101, 6021 | Restore leaves group behind | Wrong API, then missing group step | 5c547be32, 7530ed6bf | V | Verify group after restore |
| 6555 | Role add broke inheritance | Hidden `breakroleinheritance(true)` | ea5d644f5 | V | Never implicit; fail and name the explicit command |
| 6757, 6788, 7126 | Permission grant commands failed | Undocumented CSOM stopped working; a principal was renamed; empty match returned everything | a2f244918, 0169993f4, open | V | Documented Graph API, match by id, empty means empty |
| 3630 | `owner` role rejected | Only `write` may be granted at creation for higher roles; then update | 0e5a1007b | V | Two-step plan shown before running |
| 6066, 6490, 6491 | Home site commands failed | Tenant may now have several home sites | c33e5975f, ee3808100 | V | No singletons |
| 6104 | Member add blocked on channel sites | `SP.Web.ShareObject` | 68b0a247a | V | Use the plain users endpoint |
| 7454 | App upload failed on some tenants | Microsoft-side change, corrected about 2026-07-21 | none | R (comments) | Live canary; print request ids |

### PROXY, TELEMETRY
| Issue | Symptom | Root cause | Fix | Ev. | Rule or test |
|---|---|---|---|---|---|
| 509, 2155, 3339 | Corporate TLS or proxy fails | Custom CA handling; 2155 blames the move to axios | none | R | OS trust store, `--ca-file`, proxy tests for auth and API |
| 130 | Filter text sent to telemetry | Raw option value logged | a8ee5639c | V | No telemetry |

## 3. Appendix: all 247 issues

Relevance is for a read-mostly SharePoint CLI. SPFX issues are counted only.

| Issue | Title | Class | Relevance | Ev. | Lesson |
|---|---|---|---|---|---|
| 113 | Auth exception when running spo customaction get when connected to tenant adm... | HOST | high | V | Admin-host token reused for a site; key tokens by request host. |
| 118 | Auth exception when running spo app install when connected to tenant admin site | HOST | high | C | Same defect in app install. |
| 130 | The 'spo site list' command logs the complete filter in the telemetry | TELEMETRY | high | V | Filter text sent in telemetry; have no telemetry. |
| 131 | The 'spo customaction get' command misses telemetry for the scope option | TELEMETRY | none | C | Missing telemetry; not applicable. |
| 132 | The 'spo customaction list' command misses telemetry for the scope option | TELEMETRY | none | C | Missing telemetry; not applicable. |
| 133 | The 'spo storageentity set' command misses telemetry for the description and ... | TELEMETRY | low | C | Missing telemetry; not applicable. |
| 184 | Rename 'spo cdn origin set' to 'spo cdn origin add' | DOCS | low | C | Name verbs by effect: `add` appends, `set` replaces. |
| 473 | Error when executing spo listitem add with listId parameter specified | PATH | low | V | Wrong list-by-id syntax; build paths with typed helpers. |
| 509 | Error: Self signed certificate in certificate chain with spo connect | PROXY | high | R | Corporate TLS interception rejected; honour the OS trust store and a CA file option. |
| 511 | 'spo site add' exits with 0 exit code when an error occurred while creating a... | EXIT | high | V | Error logged but exit code 0; errors only leave through `Result`, one exit mapping. |
| 580 | Upgrade spfx 1.6.0 FN012012 always returns a finding | SPFX | none | - | SPFx project tooling; counted only. |
| 582 | Only one occurrence of each finding reported in spfx project upgrade | SPFX | none | - | SPFx project tooling; counted only. |
| 625 | spo customaction set with --clientSideComponentProperties param results in in... | ESC | med | R | Shell stripped JSON quotes; accept JSON from file or stdin. |
| 688 | SPFx upgrade script doesn't work if there are spaces in path | SPFX | none | - | SPFx project tooling; counted only. |
| 700 | AADSTS165000: Invalid Request: The request did not include the required token... | AUTH | low | R | AADSTS165000 during device code sign-in; show the AADSTS code and correlation id. Cause not established. |
| 702 | 'spo file add' removing leading zeros | TYPE | high | V | Leading zeros lost from metadata; values stay strings until the field type is known. |
| 707 | 'spo file add' submitting $null or blank values as 'true' | TYPE | high | R | Empty shell variable became the string `true`; an option missing its value must error. |
| 742 | 'spo customaction list' should be scope 'All' as default | DOCS | low | V | Undefined optional scope leaked into messages; resolve defaults once, before use. |
| 908 | The 'spo page section add' command is not adding new sections | SERVICE | med | V | Page DOM format changed server-side, section add wrote nothing; do not parse canvas HTML. |
| 911 | The 'spo page header set' command is not setting header | SERVICE | med | V | Same April 2019 change broke header set; use the SitePages API. |
| 913 | The 'spo page clientsidewebpart add' command is not adding web part | SERVICE | med | V | Same change broke web part add; verify by reading back. |
| 931 | spo file get --asFile on macOS | XFER | low | V | File write arguments swapped; round-trip test. |
| 942 | 'SyntaxError: Invalid or unexpected token' error when running the latest beta... | SPFX | none | - | SPFx project tooling; counted only. |
| 968 | SPFx project upgrade 1.7.1 to 1.8.2 doesn't suggest react type resolution update | SPFX | none | - | SPFx project tooling; counted only. |
| 1078 | Missing '1.9.1' version from the 'spfx project upgrade' docs | SPFX | none | - | SPFx project tooling; counted only. |
| 1088 | [v2.0.0] o365 spo app add results in Error: [object Object] when logged in wi... | EXIT | high | R | Error printed as `[object Object]`; every error body shape must yield readable text. |
| 1096 | Handle forbidden response when performing authentication | EXIT | med | C | 403 at sign-in surfaced later as another error; fail at the first 403 and name the call. |
| 1153 | spo storageentity set - not working with -u and trailing slash | PATH | med | C | Trailing slash changed meaning of catalog URL; normalise at parse time. |
| 1162 | Can't login without Yammer service enabled | AUTH | med | V | One tenant-disabled service in the consent list blocked every login; request scopes per resource, lazily. |
| 1179 | spo file add file name with single quotes | ESC | high | V | Apostrophe in file name broke the URL; one encoder for OData string literals. |
| 1180 | spo hubsite list fails when using includeAssociatedSites switch | HOST | high | V | Hub site associations live on the admin host; each operation declares its host. |
| 1182 | spo file add with metadata named "Folder" | OPT | med | C | Metadata field `Folder` collided with `--folder`; put fields under `--field Name=Value`. |
| 1222 | spfx project ugprade suggesting wrong version of rush stack | SPFX | none | - | SPFx project tooling; counted only. |
| 1266 | Error thrown when parsing JSON output of spo sites classic list command | OUTPUT | high | V | Piped JSON cut at 64 KB by process exit; flush stdout before exit, test with a slow pipe. |
| 1297 | Error using command spo listitem add when textfield value only contains numbers | TYPE | high | V | All-digit text field parsed as number; strings by default. |
| 1323 | spfx project upgrade receives 'Error: Maximum call stack size exceeded' | SPFX | none | - | SPFx project tooling; counted only. |
| 1471 | Incomplete update of teams piece in spfx project upgrade | SPFX | none | - | SPFx project tooling; counted only. |
| 1509 | Resolution of the FN011008 SPFx project upgrade rule misses closing } | SPFX | none | - | SPFx project tooling; counted only. |
| 1630 | The spo app get command's documentation example refers to incorrect siteUrl a... | DOCS | low | C | Example used an option that does not exist; parse every documented example in tests. |
| 1647 | incorrect project version detected in spfx project upgrade | SPFX | none | - | SPFx project tooling; counted only. |
| 1667 | spo list list --query on BaseTemplate fails | SHAPE | med | V | JSON output kept the OData `value` envelope, so filters matched nothing; emit bare arrays. |
| 1696 | UnhandledPromiseRejectionWarning: ParserError: Unexpected token type: Colon, ... | OPT | med | C | Command `--query` clashed with global JMESPath `--query`; reserve global names. |
| 1723 | spfx project upgrade causes JSON.parse exception | SPFX | low | C | UTF-8 BOM in a JSON file broke parsing; strip a BOM on every file read. |
| 1734 | Unable to create modern sites using app-only authN (using cert)  | APPONLY | high | V | Group site creation is not available app-only; preflight capability per auth mode. |
| 1738 | scp or role claim need to be present error when using app-only authN (using c... | APPONLY | high | V | App-only also needs Graph Sites.Read.All for host discovery; let the user configure the host. |
| 1768 | Help description example wrong for sharingCapability in the command spo site set | DOCS | low | C | Wrong option name in help example; same example test. |
| 1796 | Large file downloading from SharePoint raise RangeError | XFER | high | V | Large download buffered in memory; stream to a temp file, then rename. |
| 1833 | Unable to login to GCC High Tenant | CLOUD | med | R | Shared app lacked entitlements in GCC High; own app and cloud profile. |
| 1849 | spfx project upgrade path issue | SPFX | none | - | SPFx project tooling; counted only. |
| 1892 | Failed test spfx project rename | SPFX | none | - | SPFx project tooling; counted only. |
| 1902 | spo list add docs broken | DOCS | low | C | Broken docs rendering; generate reference docs from clap. |
| 1903 | error in the command 'spo tenant settings set' | OPT | high | V | Parser swap leaked `_` into tenant settings; no free-form unknown options. |
| 1936 | Adding File to SharePoint fails with status code 400, file uploads | OPT | high | V | Parser leak made upload succeed yet report 400; report partial success, no unknown options. |
| 1947 | m365 spo web set fails with "Error: _ is not a valid web property" | OPT | high | V | Parser leak in web set; allow-list settable properties. |
| 1948 | Error when using CAML Query with spo listitem list command | OPT | med | C | CAML `--query` clashed with JMESPath; use `--caml`. |
| 1984 | spo listitem set not updating items | OPT | high | V | Parser leak in listitem set, nothing updated; explicit `--field`. |
| 2000 | spo apppage add errors out | SERVICE | med | C | `CreateFullPageApp` missing on tenants; feature-detect and name the missing endpoint. |
| 2068 | m365 spo page clientsidewebpart add removes all previously set settings on th... | RMW | high | V | Adding a web part reset page settings; preserve everything not being changed. |
| 2070 | spo page header set the authors argument isn't working | SERVICE | med | C | Header authors argument had no effect; verify that a set changed the value. |
| 2080 | spo app add does not return App Id only anymore | OUTPUT | high | V | Text output changed from id to object; snapshot-test output contracts. |
| 2093 | Bug report (Docs): Wrong command name in the Documentation for spo listitem get | DOCS | low | C | Wrong command heading in docs; generate docs from clap. |
| 2114 | JSON parsing issue with multiple spo page commands | ESC | med | V | JSON scraped from HTML-escaped canvas broke on backslash; use the pages API. |
| 2120 | Adding a file to Sharepoint - Error: Request body larger than maxBodyLength l... | XFER | high | V | Default body limit blocked uploads; chunk, no hidden limits. |
| 2134 | Login fails if password starts with (at) | OPT | high | V | `@` prefix read a file for any option; only opt-in options may read files, and offer an escape. |
| 2147 | 3 failing tests for spo file add in Node(at)14 on Windows | XFER | low | R | Tests allocated 250 MB; make chunk size injectable. |
| 2155 | Axios doesn't seem to use custom CA certificates | PROXY | high | R | HTTP library swap lost custom CA support; TLS and proxy regression tests. |
| 2179 | Unexpected token * in JSON at position when using spo age get | ESC | med | C | Same family (page get). |
| 2193 | add the CanvasContent1 response to the output in order to temporarily resolve... | ESC | med | C | Same family; raw canvas exposed as a workaround. |
| 2195 | Unexpected token * in JSON at position when using spo page control set | ESC | med | C | Same family (control set). |
| 2198 | Unexpected token * in JSON at position when using spo page control list | ESC | med | V | Same family (control list). |
| 2199 | Uploaded files have incorrect size (m365 spo file add) | XFER | high | V | Last chunk not trimmed, file zero-padded; compare size (and hash) after upload. |
| 2202 | Unexpected token * in JSON at position when using spo page control get | ESC | med | C | Same family (control get). |
| 2204 | Found an issue in the spo page control list when CanvasContent is not defined | SHAPE | med | C | CanvasContent1 may be absent; model as Option. |
| 2211 | Unnecessary save can lead to losing of page content with spo page set | RMW | high | V | Needless save could lose content; do not write when only publishing. |
| 2216 | the save action on spo page control set discards other changes | RMW | high | V | Partial save dropped other pending changes; send the whole object or a proven patch. |
| 2234 | includeOneDriveSites option missing in the list of spo site classic list opti... | DOCS | low | C | Existing option undocumented; generate docs from clap. |
| 2241 | spo page list only returns pages from the rootfolder | PAGING | med | V | Only pages in the root folder listed; recurse or say so. |
| 2299 | SPFx Doctor always produces "Error: npm not found" | SPFX | none | - | SPFx project tooling; counted only. |
| 2300 | executing spo tenant appcatalog add fails with an error | EXIT | med | V | Expected 404 not recognised, command failed; branch on status, not on message. |
| 2332 | spo list set spec small error in example description  | DOCS | low | C | Example used a wrong property name; parse examples in tests. |
| 2337 | m365 spo contenttype field set strange issue when adding field to content type  | CSOM | low | R | Schema XML mangled, probably by shell quoting; accept XML by file. |
| 2358 | incorrect order of scripts to execute when upgrading SPFx projects | SPFX | none | - | SPFx project tooling; counted only. |
| 2466 | Unable to login when password starts with "(at)" | AUTH | high | V | Password starting with `@` rejected; send credentials as form fields built by one encoder, test special characters. |
| 2564 | spo page copy returns Access Denied to copy page between different sites | APPONLY | high | R | Access denied came from DenyAddAndCustomizePages; hint at site settings on 403. |
| 2573 | The received access token has been obtained from wrong audience or resource f... | HOST | low | R | Wrong audience in Flow export; not SharePoint, same rule. |
| 2610 | Incorrectly resolved SPFx project upgrade rules | SPFX | none | - | SPFx project tooling; counted only. |
| 2611 | SPFx v1.13.0-beta.13 doesn't upgrade devDevependencies | SPFX | none | - | SPFx project tooling; counted only. |
| 2617 | m365 teams message reply list authorization issue | APPONLY | low | R | Teams scope missing; not SharePoint. Report the required scope. |
| 2667 | "m365 spo page control list" lists wrong control id's | SHAPE | high | C | Object spread overwrote control id with web part id; typed structs, both ids named. |
| 2692 | m365 spo site classic list not returning all sites ? | PAGING | high | V | 1300 of 23000 sites returned; page to the end, mark incomplete output. |
| 2700 | spo theme list writes blank lines | OUTPUT | med | V | Default column case mismatch printed blanks; typed columns. |
| 2704 | m365 spo file list -u $siteUrl -f Documents generating errors | ESC | high | V | Folder name needed both percent encoding and doubled quotes; one encoder does both. |
| 2760 | m365 spo report ... results in UnhandledPromiseRejectionWarning: RangeError: ... | OUTPUT | low | C | Property enumeration on a huge string crashed; stream large reports. |
| 2773 | spo report returns TypeError: Cannot read property 'trim' of undefined | SHAPE | low | R | Empty report body crashed; treat empty body as a typed case. Cause not verified. |
| 2807 | spo site list contains \n in property value | OUTPUT | high | V | Regex "fix" on JSON text corrupts strings (now 7397); never post-process serialised JSON. |
| 2861 | spo site ensure fails with non-existent site | EXIT | high | V | Compared error text that a library upgrade changed; match typed status codes. |
| 2863 | Adding a app to Sharepoint - Error: Request body larger than maxBodyLength limit | XFER | med | V | Same body limit in another command; one shared upload path. |
| 2906 | Cannot create a new SharePoint list using example command with schemaXml option | SERVICE | med | C | `SchemaXml` ignored or invalid at list creation, option later removed; do not expose fields the API ignores. |
| 2923 | 403 Forbidden on Flow Export as ZIP, the client certificate C5F9D3ED02E06B014... | SERVICE | low | R | Flow export 403 from the service; not SharePoint. |
| 2935 | Unhandled exception when trying to add user to a non-existent SharePoint grou... | EXIT | med | V | Missing group gave an unhandled exception; not-found is a typed error. |
| 3060 | the spfx project upgrade command returns badly formatted text | SPFX | none | - | SPFx project tooling; counted only. |
| 3099 | incorrect spo listitem list documentation | DOCS | low | C | Docs said id required when id-or-title; express as a clap ArgGroup. |
| 3101 | "spo tenant recyclebinitem restore" is not restoring the associated Group | GROUP | high | V | Restoring a site did not restore its group; use the group-aware call and report both objects. |
| 3109 | in 'spfx project upgrade' invalid allowed value for --shell | SPFX | none | - | SPFx project tooling; counted only. |
| 3126 | In spfx project upgrade don't suggest removing .editorconfig | SPFX | none | - | SPFx project tooling; counted only. |
| 3182 | "spo site list" vs. "spo site classic list" | DOCS | med | R | "Classic" list also returned modern sites; name and document the exact template filter applied. |
| 3186 | "spo site remove" command does not delete Site Collection | GROUP | high | V | Group deleted but site kept; report each object's final state. |
| 3201 | invalid description for the validation message in 'spo file checkout' | DOCS | low | C | Validation message named the wrong option; derive messages from the arg definition. |
| 3202 | unescaped md chars in 'spo site classic add' help in terminal | DOCS | low | C | Markdown escapes shown in terminal help; do not share markdown source with --help. |
| 3247 | m365 spfx doctor gives invalid suggestion | SPFX | none | - | SPFx project tooling; counted only. |
| 3339 | Error adding spo site  | PROXY | med | R | Site add failed behind a proxy (axios); same. |
| 3373 | spo list list command throws Access Denied | APPONLY | high | V | `$expand=RootFolder` failed for limited users; request the least data. |
| 3391 | The commands "spo listitem list" and "spo listitem get" does not work with lo... | SHAPE | high | V | Lookup fields need `$expand`; derive expand from `Field/Sub` selections. |
| 3400 | m365 spo hubsite list --includeAssociatedSites doesn't include associated sit... | OUTPUT | med | V | Data fetched only if `--output json` was explicit; output mode must not change behaviour. |
| 3405 | "m365 spo listitem set" issues with Number and Single Line of Text | TYPE | high | V | Same defect in listitem set, four years later; fix in shared code, not per command. |
| 3431 | login fails with error 400 on 5.4.0 | AUTH | high | C | Earlier manual password encoding became double encoding, login 400; encode exactly once, pin with a wire test. |
| 3452 | --tenant login returns http status 400 on m365 5.4.0 | AUTH | med | R | Duplicate of 3431. |
| 3475 | building non-React SPFx projects after upgrading to v1.15.0 using CLI fails | SPFX | none | - | SPFx project tooling; counted only. |
| 3497 | Code for creating files, suggested by spfx project upgrade fails in PowerShell | SPFX | none | - | SPFx project tooling; counted only. |
| 3541 | spfx doctor reports missing gulp | SPFX | none | - | SPFx project tooling; counted only. |
| 3588 | Docs / Example for aad app set does not have AppId Option while setting certi... | DOCS | low | C | Example missed a required option; parse examples in tests. |
| 3597 | (Not a bug) rectification in examples "m365 spo listitem roleinheritance break" | DOCS | low | C | Examples used `--id` for `--listItemId`; parse examples in tests. |
| 3630 | adding/setting owner permissions for an app on a SharePoint site throws an error | SERVICE | high | V | App site permission `owner` rejected; `manage`/`fullcontrol` need create-as-write, then update. |
| 3660 | missing quotes in spfx project upgrade to 1.16.0-beta.1 | SPFX | none | - | SPFx project tooling; counted only. |
| 3665 | SPFx web parts no longer in tool box after upgrading from SPFx 1.11 to 1.14 | SPFX | none | - | SPFx project tooling; counted only. |
| 3724 | login --authType misses 'secret' value in the autocompleter | DOCS | low | V | Autocomplete lacked an allowed value; derive from one enum (ValueEnum). |
| 3725 | Some examples for the 'login' command do not mention the other necessary opti... | DOCS | low | C | Login examples not runnable as written; include app id and tenant. |
| 3823 | command spo folder roleinheritance break and reset does not work with rootfol... | PATH | high | V | Library root folder has no list item; root and nested folders differ. |
| 3852 | Formatting issue on spo eventreceiver get & spo eventreceiver remove | DOCS | low | C | Docs formatting; no design impact. |
| 3860 | Make id option required for command spo list webhook get and set | DOCS | low | V | Required option declared optional; required-ness belongs in the type. |
| 3942 | Refresh Token expired exception after one day of being signed in | AUTH | med | R | Sign-in expired after a day because of conditional access policy; report AADSTS code and say policy, not CLI, ended the session. |
| 3946 | Fix global options for spo list webhook get and set | DOCS | low | C | Missing global options in docs; generate docs. |
| 3979 | m365 spfx project upgrade --output options missing? | SPFX | none | - | SPFx project tooling; counted only. |
| 4033 | Does Not Support HTTP DELETE Error on spo eventreceiver remove | SHAPE | med | C | DELETE sent to the collection URL; test method and full URL. |
| 4036 | Invalid Parameter when executing m365 spo file sharinginfo get | DOCS | low | R | Documented option name rejected by the command; docs and parser must share one source. |
| 4055 | Unable to promote page to news page using spo page set and spo page add | EXIT | high | V | Promotion to news silently not applied; read back after write. |
| 4090 | Issue when executing spo listitem list with a filter value | ESC | high | V | Literal encoder applied to a whole `$filter`; separate types for literal and expression. |
| 4167 | Issue when updating multiple fields executing spo listitem set specifying --s... | CSOM | high | V | Several field updates packed in one Method; one Method per field, golden XML. |
| 4225 | SPFx upgrade from 1.12.1 to 1.16.0: TSLint is not supported for rush-stack-co... | SPFX | none | - | SPFx project tooling; counted only. |
| 4356 | 'spo listitem get' command has incorrect explanation for options | DOCS | low | C | Copy-pasted description from `add` to `get`; review help text per verb. |
| 4507 | Error in command: "m365 spo group member add" with option --aadGroupName | SHAPE | med | V | Security group has null mail; identify groups by id/claim, not mail. |
| 4546 | In the 'spo list add' command, the default value for option 'baseTemplate' is... | DOCS | med | C | Documented default value was rejected by validation; test each default through validation. |
| 4562 | 'spo list add' and 'spo list set' commands does not work when listExperienceO... | TYPE | med | V | Enum name sent instead of integer, and 0 treated as absent; typed enums, `Option`. |
| 4630 | spo folder roleinheritance reset isn't covered | DOCS | low | C | Spec file overwritten by command file, coverage hole; check every command has a test. |
| 4698 | spfx project upgrade sets wrong sass.schema.json file content | SPFX | none | - | SPFx project tooling; counted only. |
| 4701 | outdated '.eslintrc.js' when running spfx project upgrade | SPFX | none | - | SPFx project tooling; counted only. |
| 4703 | spo file move throws unclear error when specifying --deleteIfAlreadyExist | EXIT | med | V | Pre-delete of absent destination failed on unmatched text; treat 404 as success for delete-if-exists. |
| 4706 | 'spo commandset remove' does not work as expected | DOCS | med | C | Internal pseudo-scope `All` leaked into request URL; separate CLI enums from API enums. |
| 4708 | 'spo commandset add' does not work as expected | EXIT | high | V | Missing RegistrationType gave a command set that never shows; assert the full payload. |
| 4710 | 'spo commandset set' does not work as expected | DOCS | med | C | Same defect in `set`; share one resolver across get/set/remove. |
| 4731 | --welcomePage option in m365 spo web set is not working | DOCS | med | V | Option documented but not wired after refactor; test that each flag changes the request. |
| 4829 | SharePoint checkout seems to be broken via JS API | EXIT | high | V | Early return after checkout reported success with work undone; success requires the last step's result. |
| 4858 | m365 login doesn't accept short option for secret | OPT | low | V | Documented short option missing; generate docs. |
| 4873 | Bugfix: The command 'spo tenant applicationcustomizer get' should only get an... | SHAPE | med | C | Returned a command set as an application customizer; filter by type on the server. |
| 4927 | spo lisitem list / page size option docs mismatch | OPT | low | C | Short option mismatch; generate docs. |
| 4950 | spo tenant commandset set - Conflicting usage of -i | OPT | low | V | `-i` used twice; keep short flags few, run clap debug_assert. |
| 4971 | spfx project upgrade: Error: Cannot read property 'length' of undefined | SPFX | none | - | SPFx project tooling; counted only. |
| 5018 | m365 spo apppage set is not working when executed on root site of the tenant | PATH | high | V | Root site produced `//`; join paths by segments. |
| 5059 | m365 spo list add fails when giving list a title containing numeric values only | TYPE | high | V | List title of digits failed; same family. |
| 5155 | 'm365 spo site ensure' not working as expected | DOCS | med | V | All `site ensure` examples failed; run examples against a mock server. |
| 5156 | 'm365 spo site set' not working as expected | CSOM | high | V | `disableFlows` is a tri-state enum; model CSOM enums, set shape by type. |
| 5175 | Unexpected error: m365 spo web get | AUTH | med | R | AudienceUriValidationFailed cleared by reconsent; include requested audience in auth errors. Cause not established. |
| 5204 | spo site apppermission add does not work for service principals anymore | APPONLY | high | V | Looked up application, not service principal; use servicePrincipals for third-party apps. |
| 5218 | 'spo site remove' - Removing sites and groupified sites does not work correctly | GROUP | high | V | Recycle-bin purge flag could delete a live site; check state before destructive calls. |
| 5224 | 'aad o365group remove' - the connected SharePoint site is not removed | GROUP | high | V | Group removal left the site; same. |
| 5228 | can't update url to a linkless label with "spo navigation node set" | TYPE | med | V | Empty string rejected although valid; distinguish absent from empty. |
| 5371 | spo group member add docs issue | DOCS | low | C | Docs for group member options wrong; generate docs. |
| 5461 | 'spo site list' output | OUTPUT | high | V | Leftover debug log polluted stdout; only the renderer writes stdout. |
| 5491 | Fix error messages on spo feature enable / spo feature disable | EXIT | med | C | Raw JSON error shown to user; extract odata.error message in one place. |
| 5500 | Unable to upgrade SPFx solution to v1.18.0 | SPFX | none | - | SPFx project tooling; counted only. |
| 5504 | spo tenant recyclebinitem restore --wait flag not functioning as expected | ASYNC | high | V | `--wait` re-sent the restore; poll with reads and a deadline. |
| 5578 | Cannot use 'm365 login --authType browser' on Windows | AUTH | low | C | Browser login broke on Windows after ESM move; smoke-test browser launch on each OS. |
| 5672 | Issue with script sample to upload files and folders to SharePoint | DOCS | low | C | Sample script passed local path into remote path; recursive upload needs explicit relative-path mapping. |
| 5674 | &lt;m365 spo page add - create page with error> | SERVICE | med | V | Page built from a file template opened with an error; create through the SitePages API instead. |
| 5679 | The project name for SPFx project doctor and upgrade seems wrong when validat... | SPFX | none | - | SPFx project tooling; counted only. |
| 5685 | spo listitem batch add gives wrong error on malformatted CSV | EXIT | high | V | Batch reply carried `error` inside HTTP 200; parse every batch part, fail with line numbers. |
| 5710 | our implementation of searching SharePoint in large resultsets is buggy | PAGING | high | V | StartRow paging broke on large search results; page by IndexDocId. |
| 5750 | spo listitem add does not work | OPT | high | V | Global option added to field values, add failed; explicit `--field`. |
| 5789 | m365 spo folder add doesn't support folders with numerical names ending with ... | TYPE | high | V | Folder `1.0` became `1`; never auto-convert. |
| 5805 |  wrongly set 'name' in 'spfx project github workflow add' command | SPFX | none | - | SPFx project tooling; counted only. |
| 5814 | Misleading CLI GH action guide and missing TENANT property in the yaml action... | SPFX | none | - | SPFx project tooling; counted only. |
| 5820 | spo listitem list help mismatch | DOCS | low | C | Same short flag documented twice; clap debug_assert catches real clashes. |
| 5825 | spo listitem batch add gives errors when columns contain json objects with mu... | ESC | high | C | JSON cell with several quotes corrupted in batch add; serialise with a real JSON writer. |
| 5866 | spo search doesn't show results in text output | OUTPUT | low | R | Text mode showed no rows; error or note when columns match nothing. |
| 5880 | 7.5.0 login freeze and CPU go to 100%, but 6.9.0 works fine | AUTH | med | R | Login froze at 100% CPU from 7.3.0 (spinner suspected, unproven); no busy-wait UI and time out polling. |
| 5889 | m365 spfx project permissions grant does not show a decent error message | EXIT | high | R | Matched English "already exists" on a localized tenant; use error codes, never text. |
| 5891 | unable to fetch new token using util accesstoken get | AUTH | high | V | "Fetch new token" returned MSAL's cached token; a forced refresh must bypass every cache layer. |
| 5905 | 'spfx project azuredevops pipeline add' does not implement the optional 'Cert... | SPFX | none | - | SPFx project tooling; counted only. |
| 5935 | unable to remove SharePoint group site | GROUP | med | R | Duplicate of the group-site removal family. |
| 5936 | Error when running sample script Retrieves the retirement report of SharePoin... | DOCS | low | R | Sample script broken; test shipped scripts or do not ship them. |
| 5938 | m365 spo page set doesn't prompt for options when specifying nothing to update | DOCS | med | C | `set` with nothing to change still checked out the page; reject empty updates before any request. |
| 6011 | spo file add: A file or folder with the name already exists | EXIT | high | V | Failed metadata step broke check-in and undo checkout; define cleanup for each step and test it. |
| 6021 | spo tenant recyclebinitem restore doesn't restore group | GROUP | high | V | Restore still missed the group; verify the group after restore. |
| 6038 | ServerError: invalid_client (authentication error) | AUTH | high | V | Certificate login broke through a dependency update; lock auth dependencies and test the client assertion. |
| 6055 | Validation fails to detect empty string for "id" Parameter in "m365 spo list ... | TYPE | high | R | Empty id made `list get` return the web object; reject empty identifiers before building a path. |
| 6066 | ➜ m365 spo homesite set throwing Error: Operation is not valid due to the cur... | SERVICE | high | V | Home site set failed after the tenant moved to multiple home sites; detect the tenant mode. |
| 6093 | login --cloud USGov is forcing UsGovHigh logins. | CLOUD | high | V | GCC uses public endpoints, was sent to GCC High; cloud is an explicit enum with tested hosts. |
| 6104 | "Sharing web is blocked for Teams channel site" with m365 spo group member add | SERVICE | high | V | `SP.Web.ShareObject` blocked on channel sites; add members through sitegroups/users. |
| 6133 | No stdout command output for spo cdn get | OUTPUT | high | C | Result printed to stderr only; test stdout and stderr separately. |
| 6179 | spo list roleassignment add not working as expected | DOCS | high | R | Entra group id passed where a SharePoint principal id is needed; use distinct types and option names. |
| 6227 | SPFx upgrade: conflicting Node engine finding | SPFX | none | - | SPFx project tooling; counted only. |
| 6236 | PnP CLI in GitHub Action m365 login not working | PROXY | med | R | Self-hosted runner login failed, network suspected; distinguish network from auth errors. |
| 6245 | Missing '--force' in example for 'spo app uninstall' command | DOCS | low | C | Example said no prompt but lacked `--force`; parse and review examples. |
| 6263 | m365 spo list get does not work when retrieving information from a non-docume... | SHAPE | high | V | VersionPolicies exists only for libraries; request type-specific properties conditionally. |
| 6265 | m365 spo page clientsidewebpart add does not work on vertical section | SHAPE | med | V | Vertical section has its own index scheme; model it explicitly. |
| 6290 | Refreshing access token fails with proxy running | PROXY | high | V | Token refresh ignored the proxy; one HTTP client for auth and API. |
| 6334 | weird error when providing wrong values for login | EXIT | med | V | Sign-in failure printed as undefined; unwrap nested auth errors. |
| 6337 | m365 login with p12 certificate and empty password | TYPE | high | V | Empty certificate password treated as missing; `Option<String>`, no truthiness. |
| 6353 | Issue connect to SharePoint Online using PnP Core | AUTH | med | R | Shared PnP app was deleted, AADSTS700016; require the user's own app registration. |
| 6399 | Browser login error: The redirect URI specified in the request does not match... | AUTH | high | V | Browser login redirect did not match documented app setup (open); print the exact redirect URI and platform type expected. |
| 6422 | spo file copy sometimes failing | ASYNC | high | V | Copy job done before its result appeared; tolerate lag, bounded. |
| 6430 | The 'spo listitem batch set' command breaks on XML forbidden character, like & | ESC | high | V | `&` in value broke CSOM XML; build XML with a writer, never by formatting strings. |
| 6462 | Allow adding text to an existing collapsible section using spo page text add | RMW | high | V | Collapsible section properties lost; round-trip unknown JSON. |
| 6469 | login using env var fails | AUTH | med | V | Validation ignored values from env/config; validate after merging flag, env and config. |
| 6490 | m365 spo homesite get requires additional siteUrl parameter for multiple home... | SERVICE | high | V | Home site get needs a URL when several exist; never assume singletons. |
| 6491 | m365 spo homesite remove fails | SERVICE | high | V | Home site remove needs a URL when several exist; same. |
| 6542 | spo page header set. The command adds a new header instead of updating the ex... | RMW | high | V | Header set added a second header; update in place, test repeat runs. |
| 6555 | spo folder roleassignment add command will also break role inheritance | INHERIT | high | V | Role add silently broke inheritance; never change inheritance implicitly. |
| 6582 | federated auth with working username/password without MFA works for pac cli b... | AUTH | low | R | Username/password failed under tenant auth policy; do not offer ROPC. |
| 6602 | spfx project upgrade order incorrect | SPFX | none | - | SPFx project tooling; counted only. |
| 6618 | //_api/web when calling spo web get on root URL | PATH | med | V | Same, `//_api/web`; root-site case in every URL test. |
| 6620 | for spo list commands, the option listTitle is not enforced as string | TYPE | high | R | `listTitle` still numeric in many list commands; no fix commit found. |
| 6642 | login doesn't work when using a certificate path in m365 setup | AUTH | high | V | Certificate path from config used as certificate content (open); type `CertSource::{Path,Base64}`. |
| 6662 | Remove option outputFile from spfx project upgrade docs | SPFX | none | - | SPFx project tooling; counted only. |
| 6692 | Login fails with error: Network request failed | AUTH | high | V | Custom proxy client treated 400 authorization_pending as fatal; OAuth 400 bodies are protocol, not failures. |
| 6701 | Problem with spo page section add command | RMW | med | V | Sections sorted as text (10 before 2); numeric ordering. |
| 6708 | Issues with spo page text add command | RMW | high | V | Unknown control types dropped on save; keep unknown JSON (`serde(flatten)`). |
| 6712 | Version history/metadata not preserved when copying files using SPO file copy... | SERVICE | med | R | Copy lost version history (closed unfixed); state what copy preserves in help and in the plan. |
| 6727 | Federated Identity for ADO fails refreshing a token | AUTH | high | V | Federated login lost its assertion source for later resources (open); reacquire the OIDC assertion for each token. |
| 6751 | Issues while upgrading SPFx solution to v1.21.1 from 1.14.0 | SPFX | none | - | SPFx project tooling; counted only. |
| 6757 | 'm365 spo serviceprincipal grant list' doesn't work anymore | SERVICE | high | V | CSOM grant list stopped working, moved to Graph oauth2PermissionGrants; prefer documented Graph. |
| 6788 | 'm365 spo serviceprincipal permissionrequest list' returns unexpected results | SERVICE | high | V | Principal renamed and an "if empty, return all" fallback gave wrong rows; match by appId, never widen an empty filter. |
| 6805 | Not able to update SharePoint's library's version setting using the rest apis | CSOM | med | R | Library version policy not settable by REST; record which operations are CSOM-only. |
| 6916 | Login via Entra App doesnt work | AUTH | med | R | Duplicate of 6399. |
| 7045 | m365 team channel add doesn't work with certificate authentication | APPONLY | med | C | `/me` used with an app-only token; forbid `/me` paths in app-only mode. |
| 7076 | spfx project upgrade to v1.22.0 fails with "Invalid Version: ~5.8.0" | SPFX | none | - | SPFx project tooling; counted only. |
| 7126 | 'm365 spo serviceprincipal grant add' no longer works | SERVICE | high | V | CSOM grant add no longer works (open); use Graph. |
| 7141 | Running SPFx upgrade does 1.22.1 despite the documenation stating 1.22.2 as d... | SPFX | none | - | SPFx project tooling; counted only. |
| 7167 | Device code login crashes when autoOpenLinksInBrowser is enabled | AUTH | low | V | Device code response lacked verificationUri; treat response fields as optional and always print the message. |
| 7233 | spfx project github workflow add uses incorrect sppkg file path when package ... | SPFX | none | - | SPFx project tooling; counted only. |
| 7454 | Could not upload SPFx package to some MS365 tenants | SERVICE | high | R | Microsoft change broke app-only sppkg upload for days; keep request ids and a live canary suite. |
| 7552 | m365 spo file add --fileName "my'file.pdf" => "my''file.pdf" | ESC | high | V | Quote doubled twice, about 4 years of misnamed uploads; encode at one layer only, test the stored name. |
| 7589 | app-only certificate login crashes with internal assertion when the token has... | AUTH | high | V | App-only token without `oid` crashed and poisoned the saved connection; do not require optional claims, survive bad state files. |
| 7591 | spo file get --asString returns [object Object] for JSON content | XFER | high | V | `--asString` printed `[object Object]` for JSON files; downloads are bytes, never auto-parsed. |
| 7610 | spo listitem set with --systemUpdate fails on sites with a /teams/ prefix | PATH | high | V | Regex handled `/sites/` only; support teams, personal, root and vanity paths. |
| 7674 | spo externaluser list prints nothing when SharePoint returns users with Total... | SHAPE | high | V | Trusted TotalUserCount 0 and hid users; trust the rows, not the counter. CSOM months are 0-based. |
| 7693 | spo listitem batch commands cast CSV text values to numbers and keep UTF-8 BO... | TYPE | high | V | CSV values cast to numbers and BOM kept in first header; CSV reader keeps text, strips BOM. |

## 4. Regressions and breaking changes

### Regressions
| Introduced by | Effect | Corrected |
|---|---|---|
| April 2019 page format change by Microsoft (maintainers' statement) | 908, 911, 913 broke together | April 2019 |
| v3.2 option parser swap | 1903, 1936, 1947, 1984 | the following releases |
| Move from `request` to axios, about v3.2 (as reported) | 2120, 2155, 2863, 3339 | body limits fixed; CA handling has no fix commit |
| 1a51103e6 (v4.2.0), fix for 2807 | Corrupted newlines in JSON output, 7397 | still open |
| Error object change (2861) | "Not found" no longer recognised | 80d3cf7b2 |
| v5.4.0 login | 3431, 3452 | e0e15063d (v5.5.0) |
| fa07e1a3b (v6.0.0) shared URL helper | 7552, wrong file names for almost four years | 2f0efd226 (v11.11.0) |
| v7.3.0 (as reported) | 5880, login freeze | cause unproven; spinner removed in v10 |
| MSAL 2.8.0 | 6038 | cd0840853 |
| b564b614b (v9.0.0) | 6337, empty certificate password | 771745045 |
| 68e0c9a5f (v10.6.0) proxy client | 6692, login fails | fa057b8ef, before v10.6.0 was tagged according to `git describe` |

Pattern: most of these came from replacing a shared layer (parser, HTTP library, auth library, URL helper), not from command code. That is where the wire-level tests belong.

### Breaking changes by major version
| Version | Date | Changes relevant to SharePoint |
|---|---|---|
| v3 | 2020-09-04 | Package renamed; `OFFICE365CLI_*` variables became `CLIMICROSOFT365_*`; immersive mode and `--pretty` removed; search `--query` renamed because of a clash |
| v4 | 2021-10-07 | JSON became the default output; `value` wrapper and duplicate `ID` dropped |
| v5 | 2022-02-25 | Entra commands moved to Microsoft Graph |
| v6 | 2022-11-26 | `site classic` commands merged; `list list` returns fewer properties so that limited users can run it; file copy endpoint and options changed |
| v7 | 2023-09-29 | Copy and move endpoints changed; `ID` removed because PowerShell keys ignore case; `schemaXml` removed; `--confirm` became `--force` |
| v8 | 2024-07-25 | Group member add uses another endpoint and output |
| v9 | 2024-09-01 | Own app registration required |
| v10 | 2024-10-30 | Copy jobs with `--skipWait`; `--wait` and `reconsent` removed; app catalog remove asks first |
| v11 | 2025-09-28 | Several home sites; grant list output changed |
| v12 | 2026-11-03 | `file add` no longer overwrites by default; nine remove commands now use the recycle bin by default; `page header set` keeps unspecified values; MSAL cache moved to the OS store; `properties` option became `fields` |

v12 is the clearest guidance for a new tool: after nine years the project chose no overwrite, recycle bin first and no implicit reset. Start with these defaults. For output, emit bare arrays, `[]` when empty, one spelling of `Id`, and version the schema.

## 5. Unfixed or suspicious in current source

Read in the clone at e824287b9. No live test was done. "No issue found" means none turned up in the downloaded data.

1. `src/Command.ts:656-661`: a regular expression rewrites serialised JSON. A value with a newline gains a backslash. Reproduced with the expression alone. Open as 7397.
2. `src/utils/spo.ts:1798,1799,1807`: field name, value and content type go into CSOM XML unescaped. `listitem-set.ts:136` passes user values, so `&` or `<` breaks the request or adds XML. Same defect as 6430 in another path. No issue found.
3. Other unescaped CSOM values: `tenant-settings-set.ts:183`, `field-set.ts:85`, `orgassetslibrary-add.ts:51,63`, `orgassetslibrary-remove.ts:59`, `site-archive.ts:93`, `site-unarchive.ts:104`, `propertybag-base.ts:41`, `listitem-batch-set.ts:175` (lookup value). Some of these are URLs or validated values, so exposure differs.
4. `src/request.ts:202-214`: 429 and 503 are retried without limit or jitter, for every method including POST. An HTTP-date `Retry-After` becomes 10 seconds.
5. `src/request.ts:210`: the throttling message is written with `log`, that is to stdout, in debug mode.
6. `src/request.ts:228-231`: only the first `//` after the scheme is collapsed. `spo-search.ts:159` puts `queryText` into the URL without encoding, so `path:https://host/...` becomes `path:https:/host/...`. String effect reproduced; how SharePoint answers was not tested.
7. `spo-search.ts:159` and the refiner, template and constraint parameters are unencoded, so `'`, `&` and `#` can change the request.
8. `src/Auth.ts:208,218`: debug prints complete access tokens, and `src/request.ts:32-37` logs requests without redaction. Users are asked to post debug output in issues.
9. `src/Auth.ts:206`: a token is used until the exact expiry time, with no margin.
10. `src/auth/FileTokenStorage.ts`: connection files hold tokens, passwords, secrets and certificates in plain text and set no file mode. The project documents this. Only the MSAL cache moved to the OS store.
11. `src/auth/MsalNetworkClient.ts:42-55`: a network failure without a response becomes HTTP 400 with an empty body, hiding DNS, TLS and proxy errors.
12. `src/utils/spo.ts`, `getCopyJobResult` (about 2328-2375): no deadline; a `JobError` in the last extra poll is ignored; missing `Logs` there would crash.
13. `src/utils/validation.ts:406`: any `https://` URL passes as a SharePoint URL. A token could be requested for, and sent to, an unintended host. Whether Entra would issue one for an arbitrary host was not tested.
14. `src/utils/urlUtil.ts:197`: pattern accepts `.sharepoint.com` only, so `.us` and `.cn` tenants fail there.
15. `src/m365/commands/login.ts:216`: certificate path returned as content (open 6642).
16. `src/AuthServer.ts:42`: `http://localhost:port` redirect (open 6399). The same line shows a v1 authorize URL, no PKCE challenge, and a state from `Math.random()`.
17. `src/Auth.ts:710-761`: federated login reads pipeline variables for each new resource (open 6727).
18. `serviceprincipal-grant-add.ts:52`: still CSOM (open 7126).
19. `listitem-list.ts`, CAML path: pages by last item id until an empty page. By reading, a `RowLimit` acts as a page size and a sort on another column may skip or repeat items. Not tested.

Open bug-labelled issues outside the 247: 4600 (owner cannot be added without site access), 6965, 7132, 7243. Open issue 7715 says app-only writes to the tenant app catalog will need SharePointTenantSettings.ReadWrite.All from 2027-01-31; only its title was read.

Titles and some bodies of the other bug-labelled issues repeat the same classes: 468 and 1092 (exit 0 on failure), 142 (hang on a prompt without a terminal), 4375 (field errors inside a success response), 2433 (zero-byte upload), 1358, 4968 and 5328 (`#` and `%` in names), 2011 (upper-case host), 4658 (trailing slash), 851 (library title `Site Pages` differs by language), 2706 (group already gone), 6326 (CSV drops `false`), 4048 (endless loop on an empty result).

## 6. Short history

- 2017-11-14: first commit. v0.2.0 followed on 2017-11-27 as `@pnp/office365-cli`, calling itself "SharePoint Framework CLI".
- 2018-02-28: v1.0.0. 2019-08-31: v2.0.0.
- 2020-07-08: renamed to CLI for Microsoft 365 (de2b537d8), shipped in v3.0.0 on 2020-09-04. Later majors are dated in section 4.
- Latest tag seen: v12.1.0, 2026-11-25. The clone has 4731 commits and 128 tags.

Sign-in changes:
| Date | Change | Commit |
|---|---|---|
| 2017 | `spo connect <url>` with device code, one site at a time | initial releases |
| 2018-01-28 | Microsoft Graph connection added | 3fb12bdef |
| 2018-03-27 | Username and password | a626447ad |
| 2018-12-26 | Certificate; PFX file on 2019-07-09 | 0e77c0fa9, e611ef420 |
| 2019-10-19 | `consent` command, after 1162 | d80b962a6 |
| 2020-04-24 | Managed identity | a956ef95c |
| 2020-12-02 | Own app through `--appId` and `--tenant` | 08421c4ff |
| 2021-01-23 | Browser login | e26a6847a |
| 2021-02-11 | adal-node replaced by msal-node | 212631f12 |
| 2021-07-17 | Client secret | f50e37390 |
| 2024-01-16 | Several identities | 8e1b421a8 |
| 2024-08-20 | `setup` creates an own app; required from v9 | b564b614b |
| 2024-09-09 | The shared PnP Management Shell app no longer found (date from report 6353) | |
| 2024-09-18 | `reconsent` removed | 89da08207 |
| 2025-02-24 | Federated identity: GitHub, then Azure DevOps and GitLab | 41077fec7, 1a343058d, 1429004a4 |
| 2026-09-22 | MSAL cache in the OS store, shipped in v12 | ccba7c98e |


---
## Corrections after building (2026-12-29)

The text above is as it was written, before any code. The line numbers are those of this file.

- **Line 133, issue 5710, "Page by `IndexDocId`, sorted by `[DocId]`".** Not applicable: `spo` searches
  through Microsoft Graph alone, which has no `IndexDocId`, only a position. Graph loses results between
  pages when it sorts by best match (Observed), so `search` reads again by date and compares the number
  with Graph's total (`docs/SPEC.md` section 4.8).
- **Line 129, issue 2199, "Test sizes 0, 1, chunk-1, …".** An upload of 0 bytes is refused by design
  (`docs/SPEC.md` section 4.9), so the upload test starts at 1 byte. Downloads are tested from 0.
- **Line 134, issues 5504 and 6422, "Poll with reads, deadline, bounded extra polls".** Built as a wait
  of five minutes at most for a copy. There is no exit code of its own for the deadline and no `resume`:
  the copy is then `unverified`, exit 4 (`docs/SPEC.md` section 3.3).
- **Lines 90 and 373, issue 6430, "build XML with a writer, never by formatting strings".** `spo` does
  format strings: it has five fixed CSOM bodies, one function that escapes every value put into them,
  and no XML library. Only the writes refuse control characters (`docs/SPEC.md` sections 4.4 and 14).
