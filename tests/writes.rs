//! Commands that change the tenant, whole, against mock hosts: what is asked,
//! what is shown, and when nothing is sent.

mod support;

use std::sync::Arc;
use std::time::Duration;

use ms_spo_cli::env::{ManualInterrupt, ScriptedInput};
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;

const RUN: &[&str] = &["folder", "create", NEW_FOLDER];

/// A name that is free, and a server that creates the folder.
async fn ready() -> Harness {
    let harness = Harness::signed_in(Access::Write).await;
    mount_free_name(&harness, "2027").await;
    let made = new_folder("NEW", "2027");
    harness
        .on_write(
            GRAPH,
            CREATE,
            &create_body("2027"),
            json_response(201, made.clone()),
        )
        .await;
    harness.json(GRAPH, &child_target("2027"), made).await;
    harness
}

#[tokio::test]
async fn a_person_sees_the_plan_and_is_asked() {
    for (answers, code, sent) in [(&["y"][..], 0, 1), (&["n"], 3, 0), (&[], 3, 0)] {
        let harness = ready().await;
        let input = Arc::new(ScriptedInput::new(answers));
        let asked = input.clone();
        let run = harness
            .run_with(RUN, move |env, _| {
                env.stdin_is_terminal = true;
                env.stderr_is_terminal = true;
                env.input = input;
            })
            .await
            .expect(code);
        assert_eq!(asked.reads(), 1);
        assert_eq!(harness.written(GRAPH).await, sent);
        let shown = run.stderr();
        for text in [
            "Plan: spo folder create",
            "Creates the folder \"2027\" in https://contoso.sharepoint.com/sites/finance/Docs",
            "recycle bin",
            "in the site https://contoso.sharepoint.com/sites/finance",
            ALEX,
            "Apply? [y/N]",
        ] {
            assert!(shown.contains(text), "{text}: {shown}");
        }
        if sent == 1 {
            assert!(run.stdout().contains("verified"), "{}", run.stdout());
            assert!(run.stdout().contains("/sites/finance/Docs/2027"));
        } else {
            assert_eq!(run.stdout(), "");
            assert!(shown.contains("Not applied:"), "{shown}");
        }
    }
    // Both streams must be a terminal: a "y" from a pipe is no answer.
    for (stdin, stderr) in [(true, false), (false, true)] {
        let harness = ready().await;
        harness
            .run_with(RUN, move |env, _| {
                env.stdin_is_terminal = stdin;
                env.stderr_is_terminal = stderr;
                env.input = Arc::new(ScriptedInput::new(&["y"]));
            })
            .await
            .expect(3);
        assert_eq!(harness.written(GRAPH).await, 0);
    }
}

#[tokio::test]
async fn a_dry_run_sends_nothing_and_its_digest_approves_only_that_plan() {
    let harness = ready().await;
    let run = harness
        .run(&[RUN, &["--dry-run", "--yes", "--json"]].concat())
        .await
        .expect(0);
    let shown = run.json()["results"].clone();
    assert_eq!(shown["applied"], false);
    assert_eq!(
        (&shown["check"], &shown["result"]),
        (&Value::Null, &Value::Null)
    );
    let plan = &shown["plan"];
    assert_eq!(plan["method"], "POST");
    assert_eq!(plan["host"], GRAPH);
    assert_eq!(plan["path"], CREATE);
    assert_eq!(plan["body"], create_body("2027"));
    // Only an upload has these.
    assert!(plan.get("ifMatch").is_none() && plan.get("content").is_none());
    let digest = plan["digest"].as_str().unwrap().to_owned();

    let text = ready().await;
    let run = text.run(&[RUN, &["--dry-run"]].concat()).await.expect(0);
    assert!(run.stdout().contains(&digest), "{}", run.stdout());
    assert!(run.stdout().contains("nothing was changed"));
    assert_eq!(text.written(GRAPH).await, 0);

    for (digest, code, sent) in [(digest, 0, 1), ("0".repeat(64), 3, 0)] {
        let harness = ready().await;
        let run = harness
            .run(&[RUN, &["--yes", "--json", "--expect-digest", &digest]].concat())
            .await
            .expect(code);
        assert_eq!(harness.written(GRAPH).await, sent);
        if code == 3 {
            assert_eq!(run.json()["error"]["code"], "DigestMismatch");
        }
    }
}

#[tokio::test]
async fn without_approval_nothing_is_sent() {
    // --results-only does not hide it.
    let harness = ready().await;
    let run = harness
        .run(&[RUN, &["--json", "--results-only"]].concat())
        .await
        .expect(3);
    let shown = run.json();
    assert_eq!(shown["error"]["code"], "ConfirmationRequired");
    assert_eq!(shown["results"]["applied"], false);
    assert_eq!(harness.written(GRAPH).await, 0);

    // Refused before anything is asked for, a dry run too.
    let harness = Harness::signed_in(Access::Write).await;
    for (args, variable) in [
        (&["--no-write", "--yes", "--json"][..], false),
        (&["--dry-run", "--json"], true),
    ] {
        let run = harness
            .run_with(&[RUN, args].concat(), move |env, _| {
                if variable {
                    env.vars.insert("SPO_NO_WRITE".into(), "true".into());
                }
            })
            .await
            .expect(1);
        assert_eq!(run.json()["error"]["code"], "WriteRefused");
    }
    // A command that only reads may run with it, and has no plan to show.
    for option in [&["--dry-run"][..], &["--expect-digest", &"0".repeat(64)]] {
        let run = harness
            .run(&[&["site", "list"], option].concat())
            .await
            .expect(1);
        assert!(
            run.stderr().contains("nothing was done"),
            "{}",
            run.stderr()
        );
    }
    for path in [
        "/",
        "2027",
        "https://contoso.sharepoint.com/:f:/s/finance/canary-link-0001",
    ] {
        harness
            .run(&["folder", "create", path, "--yes"])
            .await
            .expect(1);
    }
    assert!(harness.asked(GRAPH).await.is_empty());
    harness
        .json(GRAPH, "/v1.0/sites?search=*", json!({"value": []}))
        .await;
    harness.run(&["site", "list", "--no-write"]).await.expect(0);
}

#[tokio::test]
async fn a_sign_in_for_reading_cannot_write() {
    for access in [Access::Read, Access::AdminRead] {
        let harness = Harness::signed_in(access).await;
        let run = harness
            .run(&[RUN, &["--yes", "--json"]].concat())
            .await
            .expect(1);
        let error = &run.json()["error"];
        assert_eq!(error["code"], "AccessLevelTooLow");
        let message = error["message"].as_str().unwrap();
        assert!(message.contains("auth login --access write"), "{message}");
        assert!(harness.asked(GRAPH).await.is_empty());
    }
}

#[tokio::test]
async fn a_taken_name_a_missing_parent_and_a_failed_check_send_nothing() {
    let yes = [RUN, &["--yes", "--json"]].concat();
    let library = || new_folder("ROOT", "Docs");

    let harness = Harness::signed_in(Access::Write).await;
    harness.json(GRAPH, &holder_target(), library()).await;
    harness
        .json(GRAPH, &child_target("2027"), new_folder("OLD", "2027"))
        .await;
    let run = harness.run(&yes).await.expect(1);
    assert_eq!(run.json()["error"]["code"], "AlreadyExists");

    // Anything but a 404 is no sign that the name is free, even when its
    // code speaks of a missing file.
    let missing = "-2147024894, System.IO.FileNotFoundException";
    for (answer, code) in [
        (graph_error(403, "accessDenied"), "AccessDenied"),
        (sharepoint_error(500, missing), "NotFoundOrHidden"),
    ] {
        let harness = Harness::signed_in(Access::Write).await;
        harness.json(GRAPH, &holder_target(), library()).await;
        harness.on(GRAPH, &child_target("2027"), answer).await;
        let run = harness.run(&yes).await.expect(1);
        assert_eq!(run.json()["error"]["code"], code);
        assert_eq!(harness.written(GRAPH).await, 0);
    }

    // The parent is a file.
    let harness = Harness::signed_in(Access::Write).await;
    let mut file = library();
    file["folder"] = Value::Null;
    file["file"] = json!({});
    harness.json(GRAPH, &holder_target(), file).await;
    harness.run(&yes).await.expect(1);

    // The parent is not there, whichever way it is looked for.
    let harness = Harness::signed_in(Access::Write).await;
    harness
        .on(GRAPH, &holder_target(), graph_error(404, "itemNotFound"))
        .await;
    harness
        .on(
            TENANT,
            "/_api/SP.Web.GetWebUrlFromPageUrl(@v)?@v=%27https%3A%2F%2Fcontoso.sharepoint.com\
             %2Fsites%2Ffinance%2FDocs%27",
            sharepoint_error(404, "-2147024894, System.IO.FileNotFoundException"),
        )
        .await;
    let run = harness.run(&yes).await.expect(1);
    let error = &run.json()["error"];
    assert_eq!(error["code"], "NotFoundOrHidden");
    assert!(error["message"]
        .as_str()
        .unwrap()
        .contains("does not create it"));
}

#[tokio::test]
async fn an_awkward_name_is_sent_as_typed() {
    for name in ["Q1 #2 & 100% + 'x'", "a%20b", "דוחות 📁", "Q\u{200B}1"] {
        let harness = Harness::signed_in(Access::Write).await;
        mount_free_name(&harness, name).await;
        let made = new_folder("NEW", name);
        harness
            .on_write(
                GRAPH,
                CREATE,
                &create_body(name),
                json_response(201, made.clone()),
            )
            .await;
        harness.json(GRAPH, &child_target(name), made).await;
        let path = format!("/sites/finance/Docs/{name}");
        let run = harness
            .run(&["folder", "create", &path, "--yes", "--json"])
            .await
            .expect(0);
        let results = &run.json()["results"];
        assert_eq!(results["result"]["name"], *name);
        let warnings = results["plan"]["warnings"].to_string();
        assert_eq!(warnings.contains("not decoded"), name == "a%20b");
        assert_eq!(warnings.contains("U+200B"), name.contains('\u{200B}'));
        assert_eq!(warnings == "[]", !warnings.contains("the name holds"));
    }
}

#[tokio::test]
async fn an_interrupt_after_sending_says_that_the_change_may_have_been_made() {
    let harness = Harness::signed_in(Access::Write).await;
    mount_free_name(&harness, "2027").await;
    let late = json_response(201, new_folder("NEW", "2027")).set_delay(Duration::from_secs(30));
    harness
        .on_write(GRAPH, CREATE, &create_body("2027"), late)
        .await;
    let interrupt = Arc::new(ManualInterrupt::default());
    let trigger = interrupt.clone();
    let press = async {
        while harness.written(GRAPH).await == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        trigger.fire();
    };
    let args = [RUN, &["--yes", "--json"]].concat();
    let run = harness.run_with(&args, move |env, _| env.interrupt = interrupt);
    let (run, ()) = tokio::join!(run, press);
    let run = run.expect(130);
    assert_eq!(run.json()["error"]["code"], "InterruptedWrite");
    assert_eq!(harness.written(GRAPH).await, 1);
}

#[tokio::test]
async fn a_trace_holds_the_write_and_no_token() {
    let harness = ready().await;
    let trace = harness.file("trace");
    let args = ["--yes", "--verbose", "--trace", trace.to_str().unwrap()];
    let run = harness.run(&[RUN, &args].concat()).await.expect(0);
    assert!(
        run.stderr().contains("POST https://graph.microsoft.com"),
        "{}",
        run.stderr()
    );
    let written = std::fs::read_dir(&trace)
        .unwrap()
        .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
        .filter(|text| text.contains("\"POST\""))
        .collect::<Vec<_>>();
    assert_eq!(written.len(), 1);
    assert!(written[0].contains("conflictBehavior"), "{}", written[0]);
}

/// Exit 1 would say that nothing changed.
#[tokio::test]
async fn a_change_whose_outcome_cannot_be_printed_exits_4() {
    /// Fails at once, or only when it is flushed.
    struct Closed(bool);
    impl std::io::Write for Closed {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.0 {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
    }
    for (option, code, sent) in [("--yes", 4, 1), ("--dry-run", 1, 0)] {
        for (json, at_once) in [(&["--json"][..], true), (&[], true), (&[], false)] {
            let harness = ready().await;
            let run = harness
                .run_with(&[RUN, &[option], json].concat(), move |env, _| {
                    env.stdout = ms_spo_cli::redact::RedactingWriter::new(
                        Box::new(Closed(at_once)),
                        env.redactor.clone(),
                    );
                })
                .await
                .expect(code);
            assert_eq!(harness.written(GRAPH).await, sent);
            let warned = run.stderr().contains("may have been made");
            assert_eq!(warned, sent == 1, "{}", run.stderr());
        }
    }
}

/// The digest is of the request and of who makes it.
#[tokio::test]
async fn another_person_or_another_name_is_another_plan() {
    async fn digest(oid: &str, name: &str) -> String {
        let harness = Harness::new().await;
        harness.store_sign_in_of(oid, Access::Write, &graph_scope(Access::Write));
        mount_free_name(&harness, name).await;
        let path = format!("/sites/finance/Docs/{name}");
        let args = ["folder", "create", &path, "--dry-run", "--json"];
        let run = harness.run(&args).await.expect(0);
        let digest = &run.json()["results"]["plan"]["digest"];
        digest.as_str().unwrap().to_owned()
    }
    let base = digest(ALEX_OID, "2027").await;
    assert_eq!(base, digest(ALEX_OID, "2027").await);
    assert_ne!(base, digest(ALEX_OID, "2028").await);
    let other = "00000000-0000-4000-8000-000000000012";
    assert_ne!(base, digest(other, "2027").await);
}

#[tokio::test]
async fn a_plan_is_cleaned_and_its_tenant_text_is_marked() {
    let harness = Harness::signed_in(Access::Write).await;
    let mut library = new_folder("ROOT", "Docs");
    // A registered secret, written in an encoded form.
    library["webUrl"] = "https://contoso.sharepoint.com/canary%2Drefresh%2D0001".into();
    harness.json(GRAPH, &holder_target(), library).await;
    harness
        .on(
            GRAPH,
            &child_target("2027"),
            graph_error(404, "itemNotFound"),
        )
        .await;
    let run = harness.run(&[RUN, &["--dry-run"]].concat()).await.expect(0);
    assert!(!run.stdout().contains("canary"), "{}", run.stdout());
    let args = [RUN, &["--dry-run", "--json", "--wrap-untrusted"]].concat();
    let run = harness.run(&args).await.expect(0);
    let effect = run.json()["results"]["plan"]["effects"][0].clone();
    assert!(
        effect.as_str().unwrap().starts_with("[UNTRUSTED:"),
        "{effect}"
    );
}

#[tokio::test]
async fn a_path_or_a_name_that_ends_in_a_space_is_refused() {
    let harness = Harness::signed_in(Access::Write).await;
    for path in [
        "/sites/finance/Docs/Absent/ ",
        "/sites/finance/Docs/2027\u{A0}",
        "/sites/finance/Docs/2027 /",
        "/sites/finance/Docs/ 2027",
        "https://contoso.sharepoint.com/sites/finance/Docs/2027%20",
    ] {
        let run = harness
            .run(&["folder", "create", path, "--yes"])
            .await
            .expect(1);
        assert!(run.stderr().contains("a space"), "{}", run.stderr());
    }
    assert!(harness.graph.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_reason_that_quotes_the_tenant_holds_no_secret() {
    for json in [&["--json"][..], &[]] {
        let harness = Harness::signed_in(Access::Write).await;
        mount_free_name(&harness, "2027").await;
        harness
            .on_write(
                GRAPH,
                CREATE,
                &create_body("2027"),
                json_response(201, new_folder("NEW", "2027")),
            )
            .await;
        let odd = new_folder("NEW", "canary%2Drefresh%2D0001");
        harness.json(GRAPH, &child_target("2027"), odd).await;
        let run = harness
            .run(&[RUN, &["--yes"], json].concat())
            .await
            .expect(4);
        let shown = run.stdout() + &run.stderr();
        assert!(shown.contains("what is there is a folder"), "{shown}");
        assert!(!shown.contains("canary%2D"), "{shown}");
    }
}

/// A digest that a wrapper gives cannot be replaced by a later one.
#[tokio::test]
async fn a_second_digest_is_refused_wherever_it_is() {
    let harness = Harness::signed_in(Access::Write).await;
    let (one, other) = (
        "0".repeat(64),
        format!("--expect-digest={}", "1".repeat(64)),
    );
    let first = ["--expect-digest", &one];
    for args in [
        [&first[..], RUN, &["--yes", &other]].concat(),
        [&[other.as_str()][..], RUN, &["--yes"], &first].concat(),
        [&first[..], RUN, &["--yes"], &first].concat(),
        [RUN, &["--yes", &other], &first].concat(),
    ] {
        let run = harness.run(&args).await.expect(1);
        assert!(run.stderr().contains("--expect-digest"), "{}", run.stderr());
    }
    assert!(harness.graph.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_hidden_character_in_the_parents_address_is_named() {
    let harness = Harness::signed_in(Access::Write).await;
    let mut library = new_folder("ROOT", "Docs");
    library["webUrl"] = "https://contoso.sharepoint.com/sites/finance/Do\u{200B}cs".into();
    harness.json(GRAPH, &holder_target(), library).await;
    harness
        .on(
            GRAPH,
            &child_target("2027"),
            graph_error(404, "itemNotFound"),
        )
        .await;
    let run = harness.run(&[RUN, &["--dry-run"]].concat()).await.expect(0);
    let shown = run.stdout();
    assert!(
        shown.contains("the folder that will hold it holds"),
        "{shown}"
    );
    assert!(shown.contains("U+200B"), "{shown}");
}
