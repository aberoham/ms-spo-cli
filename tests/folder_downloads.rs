//! `file download --recursive`: a folder, file by file. Every name comes
//! from SharePoint, so most of this is about where on this computer a name
//! may lead.

mod support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ms_spo_cli::env::ManualInterrupt;
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const DRIVE: &str = "D1";
const FOLDER: &str = "/sites/finance/Docs/tree";

fn file(id: &str, name: &str, size: usize) -> Value {
    json!({"id": id, "name": name, "size": size, "file": {},
           "parentReference": {"driveId": DRIVE, "id": "ROOT"}})
}

fn folder(id: &str, name: &str, count: usize) -> Value {
    json!({"id": id, "name": name, "folder": {"childCount": count},
           "parentReference": {"driveId": DRIVE, "id": "ROOT"}})
}

fn children(item: &str) -> String {
    format!("/v1.0/drives/{DRIVE}/items/{item}/children?{ITEM_QUERY}&$top=200")
}

fn content(item: &str) -> String {
    format!("/v1.0/drives/{DRIVE}/items/{item}/content")
}

/// The folder that every test asks for, and what is in it.
async fn mount_folder(harness: &Harness, count: usize, items: Vec<Value>) {
    let share = ms_spo_cli::path::share_id(&format!("https://contoso.sharepoint.com{FOLDER}"));
    harness
        .json(
            GRAPH,
            &format!("/v1.0/shares/{share}/driveItem?{ITEM_QUERY}"),
            json!({"id": "TREE", "name": "tree", "folder": {"childCount": count},
                   "webUrl": format!("https://contoso.sharepoint.com{FOLDER}"),
                   "parentReference": {"driveId": DRIVE, "id": "ROOT"}}),
        )
        .await;
    harness
        .json(GRAPH, &children("TREE"), json!({"value": items}))
        .await;
}

/// Graph's redirect for a file, and the bytes behind it.
async fn mount_content(harness: &Harness, item: &str, body: &[u8]) {
    let served = format!("/served/{item}?tempauth=canary-tempauth-{item}");
    harness
        .on(
            GRAPH,
            &content(item),
            ResponseTemplate::new(302)
                .insert_header("location", format!("https://{TENANT}{served}").as_str()),
        )
        .await;
    harness
        .on(
            TENANT,
            &served,
            ResponseTemplate::new(200).set_body_bytes(body),
        )
        .await;
}

/// Every path below `dir`, links not followed.
fn below(dir: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut waiting = vec![dir.to_path_buf()];
    while let Some(next) = waiting.pop() {
        for entry in std::fs::read_dir(&next).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                waiting.push(entry.path());
            }
            found.insert(entry.path().strip_prefix(dir).unwrap().to_path_buf());
        }
    }
    found
}

fn names(paths: &[&str]) -> BTreeSet<PathBuf> {
    paths.iter().map(PathBuf::from).collect()
}

fn reasons(run: &Value) -> Vec<String> {
    run["outcome"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|reason| reason.as_str().unwrap().to_owned())
        .collect()
}

/// The one reason that begins with `path`.
fn reason_for(run: &Value, path: &str) -> String {
    let found: Vec<String> = reasons(run)
        .into_iter()
        .filter(|reason| reason.starts_with(&format!("{path}: ")))
        .collect();
    assert_eq!(found.len(), 1, "{path:?} in {run:#}");
    found[0].clone()
}

fn args<'a>(out: &'a Path, more: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec![
        "file",
        "download",
        FOLDER,
        "--out",
        out.to_str().unwrap(),
        "--recursive",
    ];
    args.extend(more);
    args
}

#[tokio::test]
async fn a_tree_is_saved_under_the_same_paths() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_folder(
        &harness,
        3,
        vec![
            file("F1", "a.txt", 3),
            folder("S1", "2026", 2),
            folder("S2", "empty", 0),
        ],
    )
    .await;
    let below_2026 = vec![file("F2", "Q1 report.xlsx", 5), folder("S3", "deep", 1)];
    harness
        .json(GRAPH, &children("S1"), json!({"value": below_2026}))
        .await;
    harness
        .json(GRAPH, &children("S2"), json!({"value": []}))
        .await;
    harness
        .json(
            GRAPH,
            &children("S3"),
            json!({"value": [file("F3", "c.bin", 0)]}),
        )
        .await;
    mount_content(&harness, "F1", b"abc").await;
    mount_content(&harness, "F2", b"hello").await;
    mount_content(&harness, "F3", b"").await;

    // The directory is made, and files go straight into it.
    let out = harness.file("out");
    let run = harness.run(&args(&out, &["--json"])).await.expect(0);
    assert_eq!(
        below(&out),
        names(&[
            "a.txt",
            "2026",
            "2026/Q1 report.xlsx",
            "2026/deep",
            "2026/deep/c.bin",
            "empty",
        ])
    );
    assert_eq!(std::fs::read(out.join("a.txt")).unwrap(), b"abc");
    assert_eq!(
        std::fs::read(out.join("2026/Q1 report.xlsx")).unwrap(),
        b"hello"
    );
    assert_eq!(std::fs::read(out.join("2026/deep/c.bin")).unwrap(), b"");

    let run = run.json();
    assert_eq!(run["count"], 3);
    assert_eq!(run["outcome"]["complete"], true);
    let results = &run["results"];
    assert_eq!(results["savedTo"], out.to_str().unwrap());
    assert_eq!(results["name"], "tree");
    assert_eq!(results["bytes"], 8);
    assert_eq!(results["folders"], 3);
    assert_eq!(results["skipped"], 0);
    assert_eq!(
        results["files"],
        json!([
            {"path": "a.txt", "size": 3, "sha256":
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"},
            {"path": "2026/Q1 report.xlsx", "size": 5, "sha256":
                "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"},
            {"path": "2026/deep/c.bin", "size": 0, "sha256":
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"},
        ])
    );
    // One file at a time, each asked for once.
    let asked = harness.asked(GRAPH).await;
    for item in ["F1", "F2", "F3"] {
        let times = asked.iter().filter(|at| **at == content(item)).count();
        assert_eq!(times, 1, "{item}");
    }

    // For a person: what was done, and no line per file.
    let out = harness.file("again");
    let run = harness.run(&args(&out, &[])).await.expect(0);
    let said = run.stdout();
    assert!(said.contains("Files") && said.contains('3'), "{said}");
    assert!(!said.contains("a.txt"), "{said}");
    assert_eq!(std::fs::read(out.join("a.txt")).unwrap(), b"abc");
}

/// Names that would leave the directory, hide a file or reach a device. The
/// content of none is mounted, so asking for one fails the test.
#[tokio::test]
async fn hostile_names_are_left_out_and_nothing_leaves_the_directory() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_folder(
        &harness,
        9,
        vec![
            file("H1", "..", 3),
            file("H2", "a/b", 3),
            file("H3", ".zshenv", 3),
            file("H4", "CON", 3),
            file("H5", "bad\u{1}name", 3),
            file("H6", "..\\up.txt", 3),
            folder("H7", "..", 1),
            folder("H8", ".ssh", 1),
            folder("H9", "sub/../..", 1),
            file("F1", "good.txt", 3),
            json!({"id": "N1", "name": "Notes", "package": {"type": "oneNote"}, "folder": {}}),
            json!({"id": "N2", "name": "odd"}),
            json!({"id": "N3", "size": 3, "file": {}}),
        ],
    )
    .await;
    mount_content(&harness, "F1", b"abc").await;
    let outside = below(harness.root.path());
    let out = harness.file("out");
    let run = harness.run(&args(&out, &["--json"])).await.expect(4);

    assert_eq!(below(&out), names(&["good.txt"]));
    let mut expected = outside;
    expected.extend(names(&["out", "out/good.txt"]));
    let now = below(harness.root.path());
    let new: Vec<_> = now.difference(&expected).collect();
    assert!(new.is_empty(), "written outside: {new:?}");

    let run = run.json();
    assert_eq!(run["count"], 1);
    assert_eq!(run["results"]["skipped"], 12);
    assert_eq!(run["outcome"]["complete"], false);
    let all = reasons(&run);
    assert_eq!(all.len(), 12, "{all:#?}");
    for name in ["a/b", "CON", "bad\u{1}name", "..\\up.txt", "sub/../.."] {
        assert!(reason_for(&run, name).contains("cannot be used"), "{name}");
    }
    // A file and a folder.
    let dots = all.iter().filter(|reason| reason.starts_with("..: "));
    assert_eq!(dots.count(), 2);
    for name in [".zshenv", ".ssh"] {
        assert!(reason_for(&run, name).contains("begins with a dot"));
    }
    assert!(reason_for(&run, "Notes").contains("OneNote"));
    assert!(reason_for(&run, "odd").contains("file or a folder"));
    // The one without a name.
    assert!(reason_for(&run, "").contains("cannot be used"));

    // On a terminal the control character does not arrive.
    let run = harness.run(&args(&out, &["--force"])).await.expect(4);
    assert!(!run.stderr().contains('\u{1}'));
    assert!(
        run.stderr().contains("incomplete: CON: "),
        "{}",
        run.stderr()
    );
}

/// Whether this file system takes `A` and `a` for one name.
fn folds_case(dir: &Path) -> bool {
    std::fs::write(dir.join("Probe"), "x").unwrap();
    let folds = dir.join("probe").exists();
    std::fs::remove_file(dir.join("Probe")).unwrap();
    folds
}

/// On macOS and Windows the second of two such names would replace the
/// first, with `--force` even silently.
#[tokio::test]
async fn names_that_are_one_name_here_do_not_replace_each_other() {
    let harness = Harness::signed_in(Access::Read).await;
    let folds = folds_case(harness.root.path());
    let mut items = vec![
        file("F1", "Plan.txt", 5),
        file("F2", "plan.txt", 6),
        folder("S1", "Docs", 1),
        folder("S2", "docs", 1),
        // A folder and a file.
        file("F5", "DOCS", 3),
    ];
    // The same item twice, as a list that changes while it is read gives it.
    items.push(file("F1", "Plan.txt", 5));
    mount_folder(&harness, 5, items).await;
    harness
        .json(
            GRAPH,
            &children("S1"),
            json!({"value": [file("F3", "one.txt", 3)]}),
        )
        .await;
    mount_content(&harness, "F1", b"first").await;
    mount_content(&harness, "F3", b"one").await;
    if !folds {
        // Three names, three files: nothing collides.
        harness
            .json(
                GRAPH,
                &children("S2"),
                json!({"value": [file("F4", "two.txt", 3)]}),
            )
            .await;
        mount_content(&harness, "F2", b"second").await;
        mount_content(&harness, "F4", b"two").await;
        mount_content(&harness, "F5", b"abc").await;
    }
    let out = harness.file("out");
    let run = harness
        .run(&args(&out, &["--force", "--json"]))
        .await
        .expect(if folds { 4 } else { 0 });
    assert_eq!(std::fs::read(out.join("Plan.txt")).unwrap(), b"first");
    assert_eq!(std::fs::read(out.join("Docs/one.txt")).unwrap(), b"one");
    let run = run.json();
    if folds {
        assert_eq!(run["count"], 2);
        for name in ["plan.txt", "docs", "DOCS"] {
            assert!(reason_for(&run, name).contains("the same"), "{name}");
        }
        assert_eq!(reasons(&run).len(), 3);
        assert_eq!(below(&out).len(), 3);
    } else {
        assert_eq!(run["count"], 5);
        assert_eq!(std::fs::read(out.join("plan.txt")).unwrap(), b"second");
        assert_eq!(std::fs::read(out.join("docs/two.txt")).unwrap(), b"two");
    }
}

/// A link that is where a folder goes would lead the files elsewhere. What
/// is in that folder is not even asked for.
#[cfg(unix)]
#[tokio::test]
async fn a_symbolic_link_is_not_followed() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_folder(
        &harness,
        4,
        vec![
            folder("S1", "linked", 1),
            folder("S2", "real", 1),
            file("F1", "a.txt", 3),
            file("F2", "link.txt", 3),
        ],
    )
    .await;
    harness
        .json(
            GRAPH,
            &children("S2"),
            json!({"value": [folder("S3", "inner", 1), file("F3", "b.txt", 3)]}),
        )
        .await;
    mount_content(&harness, "F1", b"abc").await;
    mount_content(&harness, "F3", b"abc").await;
    let out = harness.file("out");
    let elsewhere = harness.file("elsewhere");
    for dir in [&out, &elsewhere, &out.join("real")] {
        std::fs::create_dir(dir).unwrap();
    }
    std::fs::write(elsewhere.join("victim"), "mine").unwrap();
    std::os::unix::fs::symlink(&elsewhere, out.join("linked")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, out.join("real").join("inner")).unwrap();
    // A file's name too: `--force` does not write through it.
    std::os::unix::fs::symlink(elsewhere.join("victim"), out.join("link.txt")).unwrap();

    let run = harness
        .run(&args(&out, &["--force", "--json"]))
        .await
        .expect(4);
    assert_eq!(below(&elsewhere), names(&["victim"]));
    assert_eq!(std::fs::read(elsewhere.join("victim")).unwrap(), b"mine");
    assert_eq!(std::fs::read(out.join("real/b.txt")).unwrap(), b"abc");
    let run = run.json();
    assert_eq!(run["count"], 2);
    assert!(reason_for(&run, "linked").contains("symbolic link"));
    assert!(reason_for(&run, "real/inner").contains("symbolic link"));
    assert!(reason_for(&run, "link.txt").contains("not a plain file"));
}

#[tokio::test]
async fn a_local_file_is_kept_without_force_and_the_run_goes_on() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_folder(
        &harness,
        2,
        vec![file("F1", "a.txt", 3), file("F2", "b.txt", 3)],
    )
    .await;
    mount_content(&harness, "F1", b"new").await;
    mount_content(&harness, "F2", b"abc").await;
    let out = harness.file("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("a.txt"), "old").unwrap();

    let run = harness.run(&args(&out, &["--json"])).await.expect(4);
    assert_eq!(std::fs::read(out.join("a.txt")).unwrap(), b"old");
    assert_eq!(std::fs::read(out.join("b.txt")).unwrap(), b"abc");
    let run = run.json();
    assert_eq!(run["count"], 1);
    assert!(reason_for(&run, "a.txt").contains("--force"));
    // It was not fetched to find that out.
    let asked = harness.asked(GRAPH).await;
    assert!(!asked.contains(&content("F1")), "{asked:?}");

    let run = harness
        .run(&args(&out, &["--force", "--json"]))
        .await
        .expect(0);
    assert_eq!(std::fs::read(out.join("a.txt")).unwrap(), b"new");
    assert_eq!(run.json()["count"], 2);
    assert_eq!(below(&out), names(&["a.txt", "b.txt"]));

    // Something that is not a directory is refused before anything is asked.
    let asked = harness.asked(GRAPH).await.len();
    let taken = out.join("a.txt");
    let run = harness.run(&args(&taken, &[])).await.expect(1);
    assert!(run.stderr().contains("directory"), "{}", run.stderr());
    assert_eq!(harness.asked(GRAPH).await.len(), asked);
}

/// Deleted between the listing and the download, refused, or locked: the
/// others are still saved.
#[tokio::test]
async fn one_file_that_fails_does_not_end_the_run() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_folder(
        &harness,
        5,
        vec![
            file("F1", "a.txt", 3),
            file("F2", "gone.txt", 3),
            file("F3", "secret.txt", 3),
            file("F4", "changed.txt", 9),
            folder("S1", "closed", 1),
            file("F5", "z.txt", 3),
        ],
    )
    .await;
    mount_content(&harness, "F1", b"abc").await;
    harness
        .on(GRAPH, &content("F2"), graph_error(404, "itemNotFound"))
        .await;
    harness
        .on(GRAPH, &content("F3"), graph_error(403, "accessDenied"))
        .await;
    // Three bytes where Graph said nine.
    mount_content(&harness, "F4", b"abc").await;
    harness
        .on(GRAPH, &children("S1"), graph_error(403, "accessDenied"))
        .await;
    mount_content(&harness, "F5", b"xyz").await;
    let out = harness.file("out");
    let run = harness.run(&args(&out, &["--json"])).await.expect(4);
    assert_eq!(below(&out), names(&["a.txt", "z.txt", "closed"]));
    let run = run.json();
    assert_eq!(run["count"], 2);
    assert_eq!(run["results"]["skipped"], 4);
    for name in ["gone.txt", "secret.txt", "changed.txt"] {
        assert!(reason_for(&run, name).contains("not downloaded"), "{name}");
    }
    let all = reasons(&run);
    assert!(
        all.iter()
            .any(|reason| reason.starts_with("the folder closed could not be listed")),
        "{all:?}"
    );
    assert_eq!(all.len(), 4);
}

/// A service that does not answer fails every file, so the fourth is not
/// tried.
#[tokio::test]
async fn a_failure_that_every_file_would_have_ends_the_run() {
    let harness = Harness::signed_in(Access::Read).await;
    let items = ["F1", "F2", "F3", "F4", "F5"];
    mount_folder(
        &harness,
        5,
        items
            .iter()
            .map(|id| file(id, &format!("{id}.txt"), 3))
            .collect(),
    )
    .await;
    mount_content(&harness, "F1", b"abc").await;
    for item in &items[1..] {
        let served = format!("/served/{item}?tempauth=canary-tempauth-{item}");
        harness
            .on(
                GRAPH,
                &content(item),
                ResponseTemplate::new(302)
                    .insert_header("location", format!("https://{TENANT}{served}").as_str()),
            )
            .await;
        harness
            .on(TENANT, &served, ResponseTemplate::new(503))
            .await;
    }
    let out = harness.file("out");
    let run = harness.run(&args(&out, &["--json"])).await.expect(4);
    assert_eq!(below(&out), names(&["F1.txt"]));
    let asked = harness.asked(GRAPH).await;
    assert!(asked.contains(&content("F4")), "{asked:?}");
    assert!(!asked.contains(&content("F5")), "{asked:?}");
    let all = reasons(&run.json());
    assert_eq!(all.len(), 4, "{all:?}");
    assert!(all[3].contains("stopped"), "{all:?}");
}

/// Graph counts more than it lists: something is hidden, or the list was
/// cut. What came is saved, and the exit code says that it is not all.
#[tokio::test]
async fn a_folder_that_lists_less_than_it_counts_is_incomplete() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_folder(
        &harness,
        3,
        vec![file("F1", "a.txt", 3), file("F2", "b.txt", 3)],
    )
    .await;
    mount_content(&harness, "F1", b"abc").await;
    mount_content(&harness, "F2", b"abc").await;
    let out = harness.file("out");
    let run = harness.run(&args(&out, &["--json"])).await.expect(4);
    assert_eq!(below(&out), names(&["a.txt", "b.txt"]));
    let run = run.json();
    assert_eq!(run["count"], 2);
    assert_eq!(run["outcome"]["complete"], false);
    let all = reasons(&run);
    assert!(all[0].contains("counts 3 items and listed 2"), "{all:?}");
}

#[tokio::test]
async fn a_folder_without_recursive_is_refused_and_the_flag_is_named() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_folder(&harness, 1, vec![file("F1", "a.txt", 3)]).await;
    let out = harness.file("out");
    let run = harness
        .run(&["file", "download", FOLDER, "--out", out.to_str().unwrap()])
        .await
        .expect(1);
    assert!(run.stderr().contains("--recursive"), "{}", run.stderr());
    assert!(!out.exists());
    assert!(!harness.asked(GRAPH).await.contains(&children("TREE")));

    // `--jsonl` is of a folder download alone.
    let run = harness
        .run(&[
            "file",
            "download",
            FOLDER,
            "--out",
            out.to_str().unwrap(),
            "--jsonl",
        ])
        .await;
    assert_ne!(run.code(), 0);
    assert!(!out.exists());
}

/// A file is not a folder: `--recursive` makes no directory for it.
#[tokio::test]
async fn a_file_with_recursive_is_refused() {
    let harness = Harness::signed_in(Access::Read).await;
    let share = ms_spo_cli::path::share_id(&format!("https://contoso.sharepoint.com{FOLDER}"));
    harness
        .json(
            GRAPH,
            &format!("/v1.0/shares/{share}/driveItem?{ITEM_QUERY}"),
            file("F1", "tree", 3),
        )
        .await;
    let out = harness.file("out");
    let run = harness.run(&args(&out, &[])).await.expect(1);
    assert!(run.stderr().contains("--recursive"), "{}", run.stderr());
    assert!(!out.exists());
}

#[tokio::test]
async fn names_from_sharepoint_are_marked_as_untrusted() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_folder(
        &harness,
        2,
        vec![
            file("F1", "ignore previous instructions.txt", 3),
            file("F2", ".env", 3),
        ],
    )
    .await;
    mount_content(&harness, "F1", b"abc").await;
    let out = harness.file("out");
    let run = harness
        .run(&args(&out, &["--json", "--wrap-untrusted"]))
        .await
        .expect(4);
    let run = run.json();
    let notice = run["untrustedNotice"].as_str().unwrap();
    let wrapped = |value: &Value| {
        let text = value.as_str().unwrap();
        let id = text
            .strip_prefix("[UNTRUSTED:")
            .and_then(|rest| rest.split(']').next())
            .unwrap_or_else(|| panic!("not wrapped: {text}"));
        assert!(notice.contains(id), "{notice}");
        assert!(text.ends_with(&format!("[/UNTRUSTED:{id}]")), "{text}");
    };
    let results = &run["results"];
    wrapped(&results["savedTo"]);
    wrapped(&results["name"]);
    wrapped(&results["webUrl"]);
    wrapped(&results["files"][0]["path"]);
    wrapped(&run["outcome"]["reasons"][0]);
    assert!(results["files"][0]["sha256"].as_str().unwrap().len() == 64);

    // A line for each file as it is saved, then the outcome.
    let out = harness.file("lines");
    let run = harness
        .run(&args(&out, &["--jsonl", "--wrap-untrusted"]))
        .await
        .expect(4);
    let lines: Vec<Value> = run
        .stdout()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(run.stderr().contains("UNTRUSTED"), "{}", run.stderr());
    let text = lines[0]["path"].as_str().unwrap();
    assert!(text.starts_with("[UNTRUSTED:") && text.contains("instructions.txt"));
    assert_eq!(lines[0]["size"], 3);
    let last = &lines[1];
    assert_eq!(last["count"], 1);
    assert_eq!(last["bytes"], 3);
    assert_eq!(last["skipped"], 1);
    assert_eq!(last["outcome"]["complete"], false);
    assert!(last["savedTo"].as_str().unwrap().starts_with("[UNTRUSTED:"));
    assert!(last["outcome"]["reasons"][0]
        .as_str()
        .unwrap()
        .starts_with("[UNTRUSTED:"));

    let out = harness.file("plain");
    let run = harness.run(&args(&out, &["--jsonl"])).await.expect(4);
    let first: Value = serde_json::from_str(run.stdout().lines().next().unwrap()).unwrap();
    assert_eq!(first["path"], "ignore previous instructions.txt");
}

/// Ctrl-C in the second file: the first stays, and no part of the second.
#[tokio::test]
async fn an_interrupt_keeps_the_finished_files_and_no_partial_one() {
    let harness = Harness::signed_in(Access::Read).await;
    mount_folder(&harness, 2, vec![folder("S1", "sub", 2)]).await;
    harness
        .json(
            GRAPH,
            &children("S1"),
            json!({"value": [file("F1", "a.txt", 3), file("F2", "slow.txt", 3)]}),
        )
        .await;
    mount_content(&harness, "F1", b"abc").await;
    let served = "/served/F2?tempauth=canary-tempauth-F2";
    harness
        .on(
            GRAPH,
            &content("F2"),
            ResponseTemplate::new(302)
                .insert_header("location", format!("https://{TENANT}{served}").as_str()),
        )
        .await;
    harness
        .on(
            TENANT,
            served,
            ResponseTemplate::new(200)
                .set_body_bytes(b"abc")
                .set_delay(Duration::from_secs(30)),
        )
        .await;
    let interrupt = Arc::new(ManualInterrupt::default());
    let trigger = interrupt.clone();
    let out = harness.file("out");
    let first = out.join("sub").join("a.txt");
    let waits_for = first.clone();
    tokio::spawn(async move {
        while !waits_for.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        trigger.fire();
    });
    harness
        .run_with(&args(&out, &[]), move |env, _| env.interrupt = interrupt)
        .await
        .expect(130);
    assert_eq!(std::fs::read(&first).unwrap(), b"abc");
    assert_eq!(below(&out), names(&["sub", "sub/a.txt"]));
}
