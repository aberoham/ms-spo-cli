//! `admin site set-listed`, whole, against mock hosts.

mod support;

use std::sync::Arc;
use std::time::Duration;

use ms_spo_cli::env::{ManualInterrupt, ScriptedInput};
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const NAME: &str = "disableCompanyWideSharingLinks";
const DISABLE: [&str; 2] = ["--company-wide-links", "disabled"];
const ENABLE: [&str; 2] = ["--company-wide-links", "enabled"];

fn address(name: &str) -> String {
    format!("https://{TENANT}/sites/{name}")
}

/// The place of a site in its id, from the letter that it is named with.
fn target(name: &str) -> String {
    let number = name.as_bytes()[0] - b'a' + 21;
    format!("/_api/SPO.Tenant/sites('00000000-0000-4000-8000-0000000000{number}')")
}

fn id(name: &str) -> String {
    target(name).split('\'').nth(1).unwrap().to_owned()
}

/// A site with this value, or without one, and what else it has.
fn with(name: &str, links: impl Into<Value>, more: &Value) -> ResponseTemplate {
    let mut site = json!({
        "SiteId": id(name), "Url": address(name), "Title": name, "Template": "STS#3", "Status": "Active",
        "LockState": "Unlock", "SharingCapability": 1, "DefaultSharingLinkType": 0,
        "DisableCompanyWideSharingLinks": links.into(),
    });
    for (name, value) in more.as_object().into_iter().flatten() {
        site[name] = value.clone();
    }
    json_response(200, site)
}

fn site(name: &str, links: i64) -> ResponseTemplate {
    with(name, links, &Value::Null)
}

fn no_site() -> ResponseTemplate {
    let code = "-1, Microsoft.Online.SharePoint.Common.SpoNoSiteException";
    sharepoint_error(500, code)
}

/// What the administration says of a site, in turn; the last one for good.
async fn has(harness: &Harness, name: &str, all: Vec<ResponseTemplate>) {
    let body = Sent::Json(json!({"url": address(name), "includeDetail": true}));
    let target = "/_api/SPO.Tenant/GetSitePropertiesByUrl";
    harness
        .reads_in_turn("POST", ADMIN, target, &body, all)
        .await;
}

/// Lets a run send this value to the site once.
async fn takes(harness: &Harness, name: &str, links: i64, answer: ResponseTemplate) {
    let body = Sent::Json(json!({ "DisableCompanyWideSharingLinks": links }));
    harness
        .writes_in_turn("PATCH", ADMIN, &target(name), &body, vec![answer])
        .await;
}

fn done() -> ResponseTemplate {
    ResponseTemplate::new(204)
}

fn file(harness: &Harness, text: &str) -> String {
    let path = harness.file("sites.txt");
    std::fs::write(&path, text).unwrap();
    path.to_str().unwrap().to_owned()
}

async fn plan(harness: &Harness, file: &str, options: &[&str]) -> Value {
    let args = ["admin", "site", "set-listed", file, "--dry-run", "--json"];
    let run = harness.run(&[&args[..], options].concat()).await.expect(0);
    run.json()["results"]["plan"].clone()
}

async fn apply(harness: &Harness, file: &str, options: &[&str], digest: &str) -> Run {
    let args = ["admin", "site", "set-listed", file, "--yes", "--json"];
    let more = ["--expect-digest", digest];
    harness.run(&[&args[..], options, &more[..]].concat()).await
}

/// An address on each line, one of them twice and one that is so already;
/// then the way back, from what the run printed.
#[tokio::test]
async fn sites_are_changed_under_one_plan_and_changed_back_from_its_report() {
    let harness = Harness::signed_in(Access::Admin).await;
    let list = format!(
        "# Finance\n/sites/a\n{}\n\n/sites/A/\n/sites/c\n",
        address("b")
    );
    let list = file(&harness, &list);
    let offered = |links: i64| with("b", links, &json!({"DefaultSharingLinkType": 2}));
    // Two plans, the look before the request, and the look after it.
    let mut a = vec![site("a", 2), site("a", 2), site("a", 2), site("a", 1)];
    let mut b = vec![offered(0), offered(0), offered(0), offered(1)];
    // The same for the way back.
    a.extend([site("a", 1), site("a", 1), site("a", 1), site("a", 2)]);
    b.extend([offered(1), offered(1), offered(1), offered(2)]);
    has(&harness, "a", a).await;
    has(&harness, "b", b).await;
    has(&harness, "c", vec![site("c", 1)]).await;

    let there = plan(&harness, &list, &DISABLE).await;
    assert_eq!(there["typeToApprove"], "disable 2");
    assert_eq!(there["paths"], json!([target("a"), target("b")]));
    assert_eq!(there["body"], json!({"DisableCompanyWideSharingLinks": 1}));
    let effects = there["effects"].to_string();
    for (name, had) in [("a", "2 (NotDisabled)"), ("b", "0 (Unknown)")] {
        let line = format!("{}: {NAME} {had} -> 1 (Disabled)", address(name));
        assert!(effects.contains(&line), "{line}\n{effects}");
    }
    assert!(effects.contains("--company-wide-links enabled"));
    let warnings = there["warnings"].as_array().unwrap();
    let about = |words: &str| {
        let mut all = warnings.iter().filter_map(Value::as_str);
        let line = all.find(|line| line.contains(words));
        line.unwrap_or_else(|| panic!("{words}\n{warnings:#?}"))
    };
    assert!(about("stop working within a minute").starts_with("for each site: "));
    let only_b = format!("for {}: ", address("b"));
    assert!(about("this cannot be undone").starts_with(&only_b));
    assert!(about("the default link type will be").starts_with(&only_b));
    let left = format!("{} is left out: it is so already", address("c"));
    assert!(there["preflight"].to_string().contains(&left));

    takes(&harness, "a", 1, done()).await;
    takes(&harness, "b", 1, done()).await;
    let digest = there["digest"].as_str().unwrap();
    let run = apply(&harness, &list, &DISABLE, digest).await.expect(0);
    let report = run.json();
    assert_eq!(report["results"]["check"], "verified");
    let result = &report["results"]["result"];
    let one = |name: &str, before: i64| {
        json!({"webUrl": address(name), "id": id(name), "before": before, "after": 1, "sent": true,
               "check": "verified"})
    };
    assert_eq!(result["sites"], json!([one("a", 2), one("b", 0)]));
    assert_eq!(result["leftOut"][0]["webUrl"], address("c"));

    // Not c, which had it before.
    let report = file(&harness, &run.stdout());
    let back = plan(&harness, &report, &ENABLE).await;
    assert_eq!(back["paths"], json!([target("a"), target("b")]));
    assert_eq!(back["typeToApprove"], "enable 2");
    takes(&harness, "a", 2, done()).await;
    takes(&harness, "b", 2, done()).await;
    let digest = back["digest"].as_str().unwrap();
    let run = apply(&harness, &report, &ENABLE, digest).await.expect(0);
    assert_eq!(run.json()["results"]["check"], "verified");
}

/// The first that is not clearly accepted ends it. Its report names each
/// site, and undoing it leaves the ones alone that nothing was sent for.
#[tokio::test]
async fn it_stops_at_the_first_site_that_is_not_accepted() {
    let harness = Harness::signed_in(Access::Admin).await;
    let list = file(&harness, "/sites/a\n/sites/b\n/sites/c\n/sites/d\n");
    let had = |name| vec![site(name, 2), site(name, 2), site(name, 2)];
    has(&harness, "a", [had("a"), vec![site("a", 1)]].concat()).await;
    for name in ["b", "c", "d"] {
        has(&harness, name, had(name)).await;
    }
    let there = plan(&harness, &list, &DISABLE).await;
    takes(&harness, "a", 1, done()).await;
    let no = sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException");
    takes(&harness, "b", 1, no).await;
    let digest = there["digest"].as_str().unwrap();
    let run = apply(&harness, &list, &DISABLE, digest).await.expect(4);
    let report = run.json();
    assert_eq!(report["results"]["check"], "unverified");
    let sites = &report["results"]["result"]["sites"];
    let is = |at: usize| json!([sites[at]["sent"], sites[at]["check"], sites[at]["after"]]);
    assert_eq!(is(0), json!([true, "verified", 1]));
    // Refused, so it was not this run, whatever the site has later.
    assert_eq!(is(1), json!([false, "unverified", 2]));
    assert_eq!(is(2), json!([false, null, null]));
    assert_eq!(is(3), json!([false, null, null]));
    let reasons = report["outcome"]["reasons"].to_string();
    assert!(reasons.contains("1 of 4 sites are as asked"), "{reasons}");
    assert!(reasons.contains("it stopped at request 2 of 4"));
    let rest = format!(
        "nothing was sent for 2, so they are as before: {}, {}",
        address("c"),
        address("d")
    );
    assert!(reasons.contains(&rest), "{reasons}");

    let back = plan(&harness, &file(&harness, &run.stdout()), &ENABLE).await;
    assert_eq!(back["typeToApprove"], "enable 1");
    let checked = back["preflight"].to_string();
    assert!(checked.contains("3 sites in the file are left out"));
}

/// When the second request got no answer, nobody knows, so the way back has
/// the site; and it has no site that took the address of another.
#[tokio::test]
async fn the_way_back_knows_the_sites_and_not_only_their_addresses() {
    let harness = Harness::signed_in(Access::Admin).await;
    let list = file(&harness, "/sites/a\n/sites/b\n");
    let had = |name| vec![site(name, 2), site(name, 2), site(name, 2)];
    let now = |name| vec![site(name, 1), site(name, 1)];
    let other = json!({"SiteId": "00000000-0000-4000-8000-000000000099"});
    let a = [had("a"), now("a"), vec![with("a", 1, &other)]].concat();
    has(&harness, "a", a).await;
    has(&harness, "b", [had("b"), now("b")].concat()).await;
    let there = plan(&harness, &list, &DISABLE).await;
    takes(&harness, "a", 1, done()).await;
    takes(&harness, "b", 1, ResponseTemplate::new(503)).await;
    let digest = there["digest"].as_str().unwrap();
    let run = apply(&harness, &list, &DISABLE, digest).await.expect(4);
    let sites = run.json()["results"]["result"]["sites"].clone();
    assert_eq!(
        (&sites[0]["sent"], &sites[1]["sent"]),
        (&true.into(), &Value::Null)
    );
    let report = file(&harness, &run.stdout());
    let back = plan(&harness, &report, &ENABLE).await;
    assert_eq!(back["paths"], json!([target("a"), target("b")]));
    // Now another site has the address of the first.
    let args = [
        "admin",
        "site",
        "set-listed",
        &report,
        "--dry-run",
        "--json",
    ];
    let run = harness.run(&[&args[..], &ENABLE].concat()).await.expect(1);
    let said = run.json()["error"]["message"].to_string();
    assert!(said.contains("1 of the 2 sites"), "{said}");
    assert!(said.contains("another site has the address now"), "{said}");
}

#[tokio::test]
async fn a_site_that_is_not_as_asked_afterwards_is_named() {
    for (then, exit, check, says) in [
        (site("b", 1), 0, "verified", ""),
        (site("b", 2), 4, "different", "it has 2 (NotDisabled)"),
        (
            with("b", Value::Null, &Value::Null),
            4,
            "unverified",
            "did not say afterwards",
        ),
        (
            with(
                "b",
                1,
                &json!({"SiteId": "00000000-0000-4000-8000-000000000099"}),
            ),
            4,
            "unverified",
            "another site has the address now",
        ),
        (
            sharepoint_error(500, "-1, System.Exception"),
            4,
            "unverified",
            "could not be read afterwards",
        ),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        let list = file(&harness, "/sites/a\n/sites/b\n");
        let had = |name| vec![site(name, 2), site(name, 2), site(name, 2)];
        has(&harness, "a", [had("a"), vec![site("a", 1)]].concat()).await;
        has(&harness, "b", [had("b"), vec![then]].concat()).await;
        let there = plan(&harness, &list, &DISABLE).await;
        takes(&harness, "a", 1, done()).await;
        takes(&harness, "b", 1, done()).await;
        let digest = there["digest"].as_str().unwrap();
        let run = apply(&harness, &list, &DISABLE, digest).await.expect(exit);
        let report = run.json();
        assert_eq!(report["results"]["check"], check);
        let sites = &report["results"]["result"]["sites"];
        assert_eq!(sites[0]["check"], "verified");
        assert_eq!(sites[1]["check"], check);
        let reasons = report["outcome"]["reasons"].to_string();
        assert!(reasons.contains(says), "{reasons}");
        assert_eq!(reasons.contains(&address("b")), exit == 4, "{reasons}");
        assert!(!reasons.contains(&address("a")), "{reasons}");
    }
}

/// No write is mounted: sending one would fail the test.
#[tokio::test]
async fn nothing_is_sent_when_a_site_cannot_be_changed_or_none_needs_it() {
    let busy = || with("d", 2, &json!({"Status": "Creating"}));
    let harness = Harness::signed_in(Access::Admin).await;
    has(&harness, "a", vec![site("a", 2)]).await;
    has(&harness, "b", vec![no_site()]).await;
    has(&harness, "c", vec![with("c", Value::Null, &Value::Null)]).await;
    has(&harness, "d", vec![busy()]).await;
    has(&harness, "e", vec![site("e", 0)]).await;
    has(&harness, "f", vec![site("f", 1)]).await;
    let gone = with("g", 1, &json!({"Status": "Recycled"}));
    has(&harness, "g", vec![gone]).await;
    let elsewhere = TENANT.replace("contoso", "fabrikam");
    let b = address("b");
    let all = format!("/sites/a\n{b}?p=made-up-secret\n/sites/c\n/sites/d\nhttps://{elsewhere}/sites/x?p=made-up-secret\n");
    let args = |file: &str, options: [&str; 2]| {
        [
            "admin",
            "site",
            "set-listed",
            file,
            options[0],
            options[1],
            "--json",
        ]
        .map(str::to_owned)
    };
    let message = async |text: &str, options: [&str; 2]| {
        let args = args(&file(&harness, text), options);
        let args = args.each_ref().map(String::as_str);
        let run = harness.run(&args).await.expect(1);
        run.json()["error"].clone()
    };
    // Every one that cannot be changed is named, and the one that can is not.
    let error = message(&all, DISABLE).await;
    let said = error["message"].as_str().unwrap();
    assert!(said.contains("nothing was sent"), "{said}");
    assert!(said.contains("4 of the 5 sites"), "{said}");
    for part in [
        "/sites/b: SharePoint knows no site with this address",
        "site 5 in the file: ",
        "did not say what the site has",
        "not active",
    ] {
        assert!(said.contains(part), "{part}\n{said}");
    }
    assert!(!said.contains(&address("a")), "{said}");
    // What was typed can hold more than the place, and is not repeated.
    assert!(!said.contains("made-up-secret"), "{said}");
    // Also one that has the value already.
    let error = message("/sites/a\n/sites/g\n", DISABLE).await;
    assert!(error["message"].to_string().contains("not active"));
    // A site that has 0 is not known to forbid them.
    let error = message("/sites/e\n/sites/a\n", ENABLE).await;
    assert_eq!(error["code"], "AlreadyExists");
    let said = error["message"].as_str().unwrap();
    assert!(
        said.contains("0 (Unknown)") && said.contains("so already"),
        "{said}"
    );
    let error = message("/sites/f\n", DISABLE).await;
    assert_eq!(error["code"], "AlreadyExists");

    // A failure of the service is no fault of the file.
    let harness = Harness::signed_in(Access::Admin).await;
    has(
        &harness,
        "a",
        vec![sharepoint_error(
            403,
            "-2147024891, System.UnauthorizedAccessException",
        )],
    )
    .await;
    let args = args(&file(&harness, "/sites/a\n"), DISABLE);
    let args = args.each_ref().map(String::as_str);
    let run = harness.run(&args).await.expect(1);
    assert_eq!(run.json()["error"]["status"], 403);
}

/// Without the digest, or when a site moved since the plan, nothing is sent.
#[tokio::test]
async fn the_plan_has_to_hold_for_every_site() {
    for moved in [
        with("b", 2, &json!({"DefaultSharingLinkType": 2})),
        with("b", 2, &json!({"Status": "Recycled"})),
        site("b", 0),
        no_site(),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        let list = file(&harness, "/sites/a\n/sites/b\n");
        has(&harness, "a", vec![site("a", 2)]).await;
        let had = || site("b", 2);
        has(&harness, "b", vec![had(), had(), had(), moved]).await;
        let there = plan(&harness, &list, &DISABLE).await;
        let args = ["admin", "site", "set-listed", &list, "--yes", "--json"];
        let run = harness.run(&[&args[..], &DISABLE].concat()).await.expect(3);
        assert_eq!(run.json()["error"]["code"], "DigestRequired");
        let digest = there["digest"].as_str().unwrap();
        let run = apply(&harness, &list, &DISABLE, digest).await.expect(1);
        let said = run.json()["error"]["message"].to_string();
        assert!(said.contains("nothing was sent"), "{said}");
        assert!(said.contains(&address("b")), "{said}");
    }
}

#[tokio::test]
async fn a_person_types_what_happens_and_to_how_many_sites() {
    for (typed, sent) in [("disable 2", true), ("disable 3", false), ("y", false)] {
        let harness = Harness::signed_in(Access::Admin).await;
        let input = Arc::new(ScriptedInput::new(&[typed]));
        let list = file(&harness, "/sites/a\n/sites/b\n");
        for name in ["a", "b"] {
            let all = vec![site(name, 2), site(name, 2), site(name, 1)];
            has(&harness, name, all).await;
            if sent {
                takes(&harness, name, 1, done()).await;
            }
        }
        let args = ["admin", "site", "set-listed", &list];
        let run = harness
            .run_with(&[&args[..], &DISABLE].concat(), |env, _| {
                env.input = input;
                env.stdin_is_terminal = true;
                env.stderr_is_terminal = true;
            })
            .await;
        let run = run.expect(if sent { 0 } else { 3 });
        let shown = format!("{}{}", run.stdout(), run.stderr());
        assert!(shown.contains("and 1 more like it"), "{shown}");
        assert_eq!(shown.contains("2 of 2"), sent, "{shown}");
    }
}

/// Ctrl-C while the second of three requests waits, or while the sites are
/// read afterwards: what is printed says which were changed, and is the way
/// back. Where nobody reads it any more, stderr says it.
#[tokio::test]
async fn an_interrupted_run_leaves_the_way_back() {
    struct Closed;
    impl std::io::Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
    }
    let late = |answer: ResponseTemplate| answer.set_delay(Duration::from_secs(30));
    let halfway = json!([true, null, false]);
    for (reading, options, sent) in [
        (false, &["--json"][..], halfway.clone()),
        (false, &["--json", "--wrap-untrusted"], halfway),
        (false, &["--plain"], Value::Null),
        // The reader of the pipe is gone.
        (false, &["--json"], Value::Null),
        (true, &["--json"], json!([true, true, true])),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        let list = file(&harness, "/sites/a\n/sites/b\n/sites/c\n");
        for name in ["a", "b", "c"] {
            // Two plans and the look before the request; then the way back.
            let mut all = vec![site(name, 2), site(name, 2), site(name, 2)];
            all.push(match reading {
                true => late(site(name, 1)),
                false => site(name, 1),
            });
            has(&harness, name, all).await;
        }
        let there = plan(&harness, &list, &DISABLE).await;
        let digest = there["digest"].as_str().unwrap();
        takes(&harness, "a", 1, done()).await;
        let second = if reading { done() } else { late(done()) };
        takes(&harness, "b", 1, second).await;
        if reading {
            takes(&harness, "c", 1, done()).await;
        }
        let interrupt = Arc::new(ManualInterrupt::default());
        let trigger = interrupt.clone();
        let requests = if reading { 3 } else { 2 };
        let press = async {
            while harness.written(ADMIN).await < requests {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            // The answer to the last one has to arrive.
            tokio::time::sleep(Duration::from_millis(300)).await;
            trigger.fire();
        };
        let args = ["admin", "site", "set-listed", &list, "--yes"];
        let more = ["--expect-digest", digest];
        let args = [&args[..], &DISABLE, &more, options].concat();
        let closed = sent.is_null() && options == ["--json"];
        let run = harness.run_with(&args, move |env, _| {
            env.interrupt = interrupt;
            if closed {
                let redactor = env.redactor.clone();
                env.stdout = ms_spo_cli::redact::RedactingWriter::new(Box::new(Closed), redactor);
            }
        });
        let (run, ()) = tokio::join!(run, press);
        let run = run.expect(if closed { 4 } else { 130 });
        if sent.is_null() {
            let said = run.stderr();
            let a = format!("note: changed: {}", address("a"));
            let b = format!("note: perhaps changed: {}", address("b"));
            assert!(said.contains(&a) && said.contains(&b), "{said}");
            assert!(!said.contains(&format!("changed: {}", address("c"))));
            continue;
        }
        let report = run.json();
        assert_eq!(report["error"]["code"], "InterruptedWrite");
        let sites = report["results"]["result"]["sites"].as_array().unwrap();
        let told: Vec<&Value> = sites.iter().map(|one| &one["sent"]).collect();
        assert_eq!(json!(told), sent, "{report:#}");
        assert_eq!(sites[0]["before"], 2);
        if !reading {
            let back = file(&harness, &report.to_string());
            let back = plan(&harness, &back, &ENABLE).await;
            assert_eq!(back["paths"], json!([target("a"), target("b")]));
        }
    }
}
