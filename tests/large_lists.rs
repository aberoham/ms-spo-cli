//! `item list` on lists that are long, or over the list view threshold:
//! whole commands against mock hosts.

mod support;

use ms_spo_cli::model::list::List;
use ms_spo_cli::surface::rest::{most_pages, HIGHEST_ID, SMALLEST_WINDOW, WINDOW};
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const ID: &str = "00000000-0000-4000-8000-000000000071";
const ROWS: &[&str] = &["item", "list", "/sites/finance", "Invoices"];
const THRESHOLD: &str = "-2147024860, Microsoft.SharePoint.SPQueryThrottledException";
/// The filter of these tests, as typed and as `spo` sends it.
const FILTER: &str = "Status eq 'Open'";
const SENT: &str = "Status%20eq%20%27Open%27";
const NEWEST: &str = "$select=Id&$orderby=ID%20desc&$top=1";

fn about() -> String {
    format!(
        "$select={}&$expand=RootFolder",
        List::SELECT.replace('/', "%2F")
    )
}

/// The list `Invoices`, which says that it holds `count` rows.
async fn ready(count: u64) -> Harness {
    let harness = Harness::signed_in(Access::Read).await;
    let list = json!({"Id": ID, "Title": "Invoices", "BaseType": 0, "ItemCount": count});
    let by_title = format!(
        "/sites/finance/_api/web/lists/getbytitle('Invoices')?{}",
        about()
    );
    harness.json(TENANT, &by_title, list.clone()).await;
    let by_id = format!("/sites/finance/_api/web/lists(guid'{ID}')?{}", about());
    harness.json(TENANT, &by_id, list).await;
    harness
}

fn target(query: &str) -> String {
    format!("/sites/finance/_api/web/lists(guid'{ID}')/items?{query}")
}

/// The link to the page after the row `id`, as SharePoint writes it.
fn after(id: u64, rest: &str) -> String {
    format!(
        "/sites/finance/_api/web/lists(guid%27{ID}%27)/items?%24skiptoken=Paged%3dTRUE%26p_ID%3d{id}&%24top=500{rest}"
    )
}

fn page(ids: &[u64], next: Option<&str>) -> Value {
    let rows: Vec<Value> = ids
        .iter()
        .map(|id| json!({"Id": id, "ID": id, "Title": format!("row {id}")}))
        .collect();
    match next {
        Some(next) => json!({"value": rows, "odata.nextLink": format!("https://{TENANT}{next}")}),
        None => json!({ "value": rows }),
    }
}

fn threshold() -> ResponseTemplate {
    sharepoint_error(500, THRESHOLD)
}

/// The query of one window: the ids from `from` and below `to`.
fn window(top: &str, from: u64, to: u64) -> String {
    format!("$top={top}&$filter=%28ID%20ge%20{from}%20and%20ID%20lt%20{to}%29%20and%20%28{SENT}%29")
}

/// The same filter in a link to a later page of a window.
fn kept(from: u64, to: u64) -> String {
    format!("&%24filter=(ID+ge+{from}+and+ID+lt+{to})+and+(Status+eq+%27Open%27)")
}

/// A filter that the threshold refuses, in a list whose newest row is
/// `highest`.
async fn refused(highest: u64) -> Harness {
    refused_at("500", highest).await
}

async fn refused_at(top: &str, highest: u64) -> Harness {
    let harness = ready(highest).await;
    let whole = target(&format!("$top={top}&$filter={SENT}"));
    harness.on(TENANT, &whole, threshold()).await;
    harness
        .json(TENANT, &target(NEWEST), page(&[highest], None))
        .await;
    // Asked only when a window of ids is refused down to the smallest.
    columns(&harness, &[("Status", "Text", Some(false))]).await;
    harness
}

const COLUMN: &str = "00000000-0000-4000-8000-000000000080";
/// The columns of the list, as `list fields` asks for them.
const FIELDS: &str = "$select=Id,InternalName,EntityPropertyName,Title,TypeAsString,Required,\
ReadOnlyField,Hidden,Choices,FromBaseType,LookupList,Indexed&$filter=Hidden%20eq%20false";

fn fields() -> String {
    format!("/sites/finance/_api/web/lists(guid'{ID}')/fields?{FIELDS}")
}

/// Mounts the columns of the list: the name, the type and what SharePoint
/// says of an index for each. `ID` is always among them, as SharePoint
/// sends it.
async fn columns(harness: &Harness, columns: &[(&str, &str, Option<bool>)]) {
    let mut all = vec![
        json!({"Id": COLUMN, "InternalName": "ID", "TypeAsString": "Counter", "Indexed": false}),
    ];
    for (name, kind, indexed) in columns {
        let mut column = json!({"Id": COLUMN, "InternalName": name, "TypeAsString": kind});
        if let Some(indexed) = indexed {
            column["Indexed"] = json!(indexed);
        }
        all.push(column);
    }
    harness
        .json(TENANT, &fields(), json!({ "value": all }))
        .await;
}

/// Whether the columns of the list were asked for, and how often.
async fn asked_columns(harness: &Harness) -> usize {
    let all = harness.asked(TENANT).await;
    all.iter()
        .filter(|target| target.contains("/fields?"))
        .count()
}

/// A filter on `Modified`, which has an index, in a list where SharePoint
/// refuses it whole and in every window of ids: what was seen on a long
/// list. `sent` is the filter as `spo` sends it.
async fn refused_with_an_index(sent: &str, kinds: &[(&str, &str, Option<bool>)]) -> Harness {
    let harness = refused_in_ids(sent).await;
    columns(&harness, kinds).await;
    harness
}

/// The same, with nothing mounted for the columns of the list.
async fn refused_in_ids(sent: &str) -> Harness {
    let harness = ready(9000).await;
    let whole = target(&format!("$top=500&$filter={sent}"));
    harness.on(TENANT, &whole, threshold()).await;
    harness
        .json(TENANT, &target(NEWEST), page(&[9000], None))
        .await;
    for to in [4001, 2001, 1001, 501] {
        let window = format!(
            "$top=500&$filter=%28ID%20ge%201%20and%20ID%20lt%20{to}%29%20and%20%28{sent}%29"
        );
        harness.on(TENANT, &target(&window), threshold()).await;
    }
    harness
}

/// The requests that every such read starts with, the columns last.
fn observed(sent: &str) -> Vec<String> {
    let mut asked = vec![format!("$top=500&$filter={sent}"), NEWEST.to_owned()];
    asked.extend([4001, 2001, 1001, 501].map(|to| {
        format!("$top=500&$filter=%28ID%20ge%201%20and%20ID%20lt%20{to}%29%20and%20%28{sent}%29")
    }));
    asked.push(COLUMNS.to_owned());
    asked
}

/// `Modified ge datetime'2015-01-01T00:00:00Z'`, as typed and as sent.
const SINCE: &str = "Modified ge datetime'2015-01-01T00:00:00Z'";
const SINCE_SENT: &str = "Modified%20ge%20datetime%272015-01-01T00%3A00%3A00Z%27";
/// The borders of its windows as they are sent: the start, the middle
/// between it and the present of the tests, and that present.
const START: &str = "datetime%272015-01-01T00%3A00%3A00Z%27";
const MIDDLE: &str = "datetime%272020-07-04T04%3A30%3A00Z%27";
const PRESENT: &str = "datetime%272026-01-05T09%3A00%3A00Z%27";

/// A window of `Modified`: `ge` its first border and `lt` its second, or
/// open above.
fn span(from: &str, to: Option<&str>) -> String {
    let above = to.map_or_else(String::new, |to| format!("%20and%20Modified%20lt%20{to}"));
    format!("$top=500&$filter=Modified%20ge%20{from}{above}")
}

fn lines(run: &Run) -> Vec<Value> {
    run.stdout()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn ids(rows: &[Value]) -> Vec<u64> {
    rows.iter().map(|row| row["id"].as_u64().unwrap()).collect()
}

/// The requests for rows, in the order in which they were sent, without
/// the two for the list itself. A read of the columns of the list is among
/// them, as `COLUMNS`: it may come only after the windows of ids failed.
async fn asked_rows(harness: &Harness) -> Vec<String> {
    let all = harness.asked(TENANT).await;
    let query = |target: String| match target.split_once("/items?") {
        Some((_, query)) => Some(query.to_owned()),
        None if target.contains("/fields?") => {
            assert!(target.ends_with(FIELDS), "{target}");
            Some(COLUMNS.to_owned())
        }
        None => None,
    };
    all.into_iter().filter_map(query).collect()
}

/// What `asked_rows` has for the read of the columns.
const COLUMNS: &str = "the columns of the list";

#[tokio::test]
async fn three_pages_without_a_filter_are_read_to_the_end() {
    for jsonl in [false, true] {
        let harness = ready(5).await;
        let (second, third) = (after(2, ""), after(4, ""));
        let first = page(&[1, 2], Some(&second));
        harness.json(TENANT, &target("$top=500"), first).await;
        harness
            .json(TENANT, &second, page(&[3, 4], Some(&third)))
            .await;
        harness.json(TENANT, &third, page(&[5], None)).await;
        let format = if jsonl { "--jsonl" } else { "--json" };
        let run = harness.run(&[ROWS, &[format]].concat()).await.expect(0);
        let (rows, last) = if jsonl {
            let mut lines = lines(&run);
            let last = lines.pop().unwrap();
            (lines, last)
        } else {
            let whole = run.json();
            (whole["results"].as_array().unwrap().clone(), whole)
        };
        assert_eq!(ids(&rows), [1, 2, 3, 4, 5]);
        assert_eq!(rows[4]["fields"]["Title"], "row 5");
        assert_eq!(last["count"], 5);
        assert_eq!(
            last["outcome"],
            json!({"complete": true, "limited": false, "reasons": []})
        );
        assert_eq!(asked_rows(&harness).await.len(), 3);
    }
}

/// 500 pages were the end of every list, whatever their size.
#[tokio::test]
async fn a_list_of_more_pages_than_the_old_ceiling_is_read_to_the_end() {
    const PAGES: u64 = 520;
    assert!(PAGES as usize > ms_spo_cli::http::MAX_PAGES);
    for jsonl in [false, true] {
        let harness = ready(PAGES).await;
        for id in 1..=PAGES {
            let from = if id == 1 {
                target("$top=500")
            } else {
                after(id - 1, "")
            };
            let next = (id < PAGES).then(|| after(id, ""));
            harness
                .json(TENANT, &from, page(&[id], next.as_deref()))
                .await;
        }
        let format = if jsonl { "--jsonl" } else { "--json" };
        let run = harness.run(&[ROWS, &[format]].concat()).await.expect(0);
        let last = if jsonl {
            lines(&run).pop().unwrap()
        } else {
            run.json()
        };
        assert_eq!(last["count"], PAGES);
        assert_eq!(last["outcome"]["complete"], true);
    }
    // The ceiling that is left is the largest list that SharePoint allows.
    assert_eq!(most_pages(500), 60_500);
    assert_eq!(most_pages(10), 3_000_500);
}

/// The list says that it holds more than SharePoint sent: the read ended,
/// and is still not whole.
#[tokio::test]
async fn rows_printed_one_by_one_are_compared_with_the_count_of_the_list() {
    let harness = ready(3).await;
    let rows = page(&[1, 2], None);
    harness.json(TENANT, &target("$top=500"), rows).await;
    let run = harness.run(&[ROWS, &["--jsonl"]].concat()).await.expect(4);
    let last = lines(&run).pop().unwrap();
    assert_eq!(last["count"], 2);
    assert_eq!(last["outcome"]["complete"], false);
    let reasons = last["outcome"]["reasons"].to_string();
    assert!(reasons.contains("holds 3 rows"), "{reasons}");
}

#[tokio::test]
async fn a_filter_that_the_threshold_refuses_is_read_in_windows_of_id() {
    for jsonl in [false, true] {
        let harness = refused(9000).await;
        // The first window has two pages; the second has no row that matches.
        let more = after(7, &kept(1, 4001));
        let first = page(&[3, 7], Some(&more));
        harness
            .json(TENANT, &target(&window("500", 1, 4001)), first)
            .await;
        harness.json(TENANT, &more, page(&[4000], None)).await;
        let none = page(&[], None);
        harness
            .json(TENANT, &target(&window("500", 4001, 8001)), none)
            .await;
        let last = page(&[8001, 9000], None);
        harness
            .json(TENANT, &target(&window("500", 8001, 9001)), last)
            .await;
        let format = if jsonl { "--jsonl" } else { "--json" };
        let args = [ROWS, &["--filter", FILTER, format]].concat();
        let run = harness.run(&args).await.expect(0);
        let (rows, last) = if jsonl {
            let mut lines = lines(&run);
            let last = lines.pop().unwrap();
            (lines, last)
        } else {
            let whole = run.json();
            (whole["results"].as_array().unwrap().clone(), whole)
        };
        assert_eq!(ids(&rows), [3, 7, 4000, 8001, 9000]);
        assert_eq!(last["count"], 5);
        // Every window ended, and that is all that is claimed.
        let outcome = &last["outcome"];
        assert_eq!(outcome["complete"], Value::Null);
        assert_eq!(
            (&outcome["limited"], &outcome["reasons"]),
            (&json!(false), &json!([]))
        );
        let note = outcome["note"].as_str().unwrap();
        assert!(note.contains("read in windows of ID"), "{note}");
        assert!(note.contains("Every window"), "{note}");
        // The way is said at once, and the column to index once it worked.
        let said = run.stderr();
        assert!(said.contains("windows of ID, up to ID 9000"), "{said}");
        // Whether Status has an index is not known here, and nothing asks.
        let advice = "give the column Status an index in the settings of the list if it has none";
        let (started, ended) = said.split_once("The windows of ID were answered").unwrap();
        assert!(!started.contains("give the column"), "{said}");
        assert!(ended.contains(advice), "{said}");
        assert_eq!(asked_columns(&harness).await, 0);
        assert_eq!(outcome["read"], "windows of ID");
        // The refused filter went once, and nothing waited for it.
        let asked = asked_rows(&harness).await;
        let expected = [
            format!("$top=500&$filter={SENT}"),
            NEWEST.to_owned(),
            window("500", 1, 4001),
            more.split_once("/items?").unwrap().1.to_owned(),
            window("500", 4001, 8001),
            window("500", 8001, 9001),
        ];
        assert_eq!(asked, expected);
        assert!(harness.clock.sleeps().is_empty());
    }
}

/// `--verbose` shows the order that the newest row is asked for in: it holds
/// the name of a column and a direction, and nothing of anybody's.
#[tokio::test]
async fn verbose_shows_the_order_of_a_request() {
    let harness = refused(3).await;
    harness
        .json(TENANT, &target(&window("500", 1, 4)), page(&[3], None))
        .await;
    let args = [ROWS, &["--filter", FILTER, "--json", "--verbose"]].concat();
    let run = harness.run(&args).await.expect(0);
    let said = run.stderr();
    assert!(
        said.contains("/items?%24select=Id&%24orderby=ID+desc&%24top=1"),
        "{said}"
    );
    assert!(!said.contains("orderby=REDACTED"), "{said}");
}

/// Without a filter there is nothing to put a window around, and the error
/// is the answer.
#[tokio::test]
async fn the_threshold_without_a_filter_is_an_error_and_is_asked_once() {
    let harness = ready(9000).await;
    harness.on(TENANT, &target("$top=500"), threshold()).await;
    let run = harness.run(&[ROWS, &["--jsonl"]].concat()).await.expect(1);
    assert_eq!(run.stdout(), "");
    assert!(run.stderr().contains("indexed column"), "{}", run.stderr());
    assert_eq!(asked_rows(&harness).await, ["$top=500"]);
}

#[tokio::test]
async fn a_window_that_fails_names_the_ids_that_were_not_read() {
    // A refusal, and a second page that does not come.
    let more = after(4001, &kept(4001, 8001));
    let part = json_response(200, page(&[4001], Some(&more)));
    for (second, count) in [(json_response(400, json!({})), 2), (part, 3)] {
        for jsonl in [false, true] {
            let harness = refused(9000).await;
            let first = page(&[3, 7], None);
            harness
                .json(TENANT, &target(&window("500", 1, 4001)), first)
                .await;
            let failing = target(&window("500", 4001, 8001));
            harness.on(TENANT, &failing, second.clone()).await;
            harness
                .on(TENANT, &more, json_response(400, json!({})))
                .await;
            let format = if jsonl { "--jsonl" } else { "--json" };
            let args = [ROWS, &["--filter", FILTER, format]].concat();
            let run = harness.run(&args).await.expect(4);
            let last = if jsonl {
                lines(&run).pop().unwrap()
            } else {
                run.json()
            };
            assert_eq!(last["count"], count);
            let outcome = &last["outcome"];
            assert_eq!(outcome["complete"], false);
            let reason = outcome["reasons"][0].as_str().unwrap();
            assert!(
                reason.contains("an ID from 4001 to 9000 were not all read"),
                "{reason}"
            );
            let note = outcome["note"].as_str().unwrap();
            assert!(note.contains("read in windows of ID"), "{note}");
            assert!(!note.contains("Every window"), "{note}");
            // The window after the failed one is not asked for.
            let asked = asked_rows(&harness).await;
            assert!(!asked.contains(&window("500", 8001, 9001)), "{asked:?}");
        }
    }
}

#[tokio::test]
async fn a_window_that_the_threshold_refuses_is_halved_and_then_given_up() {
    assert_eq!((WINDOW, SMALLEST_WINDOW), (4000, 500));
    let sizes = [4001, 2001, 1001, 501];

    // Refused at every size: an error, which names the column.
    let harness = refused(9000).await;
    for to in sizes {
        let target = target(&window("500", 1, to));
        harness.on(TENANT, &target, threshold()).await;
    }
    let args = [ROWS, &["--filter", FILTER, "--json"]].concat();
    let run = harness.run(&args).await.expect(1);
    let error = &run.json()["error"];
    assert_eq!(error["code"], "ListViewThreshold");
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("even within 500 IDs"), "{message}");
    // The columns were read, and Status has no index: that is the advice.
    assert!(
        message.contains("give the column Status an index in the settings of the list, or"),
        "{message}"
    );
    assert_eq!(asked_columns(&harness).await, 1);
    let mut expected = vec![format!("$top=500&$filter={SENT}"), NEWEST.to_owned()];
    expected.extend(sizes.map(|to| window("500", 1, to)));
    expected.push(COLUMNS.to_owned());
    assert_eq!(asked_rows(&harness).await, expected);
    assert!(harness.clock.sleeps().is_empty());

    // A smaller window that answers is the size of those after it.
    let harness = refused(4500).await;
    let refused = target(&window("500", 1, 4001));
    harness.on(TENANT, &refused, threshold()).await;
    for (from, to, id) in [(1, 2001, 5), (2001, 4001, 2001), (4001, 4501, 4500)] {
        let target = target(&window("500", from, to));
        harness.json(TENANT, &target, page(&[id], None)).await;
    }
    let run = harness.run(&args).await.expect(0);
    assert_eq!(
        ids(run.json()["results"].as_array().unwrap()),
        [5, 2001, 4500]
    );
    assert_eq!(run.json()["outcome"]["complete"], Value::Null);

    // Refused after rows were read: they are kept, and the rest is named.
    for jsonl in [false, true] {
        let harness = self::refused(9000).await;
        let first = page(&[3], None);
        harness
            .json(TENANT, &target(&window("500", 1, 4001)), first)
            .await;
        for size in [4000, 2000, 1000, 500] {
            let target = target(&window("500", 4001, 4001 + size));
            harness.on(TENANT, &target, threshold()).await;
        }
        let format = if jsonl { "--jsonl" } else { "--json" };
        let args = [ROWS, &["--filter", FILTER, format]].concat();
        let run = harness.run(&args).await.expect(4);
        let last = if jsonl {
            lines(&run).pop().unwrap()
        } else {
            run.json()
        };
        assert_eq!(last["count"], 1);
        let reason = last["outcome"]["reasons"][0].as_str().unwrap();
        assert!(reason.contains("an ID from 4001 to 9000"), "{reason}");
        assert!(reason.contains("even within 500 IDs"), "{reason}");
        assert!(
            reason.contains("give the column Status an index in the settings of the list, or"),
            "{reason}"
        );
        assert_eq!(asked_rows(&harness).await.len(), 8);
        assert_eq!(asked_columns(&harness).await, 1);
    }
}

/// A row from outside its window would mean that SharePoint did not apply
/// the range of ids, and then nothing about the windows holds.
#[tokio::test]
async fn a_row_outside_its_window_stops_the_read() {
    for jsonl in [false, true] {
        let harness = refused(9000).await;
        // The page says that more follows. Nothing answers that request, so
        // the test fails if it is sent.
        let more = after(4002, &kept(1, 4001));
        let first = page(&[3, 4001, 4002], Some(&more));
        harness
            .json(TENANT, &target(&window("500", 1, 4001)), first)
            .await;
        let format = if jsonl { "--jsonl" } else { "--json" };
        let args = [ROWS, &["--filter", FILTER, format]].concat();
        let run = harness.run(&args).await.expect(4);
        let (rows, last) = if jsonl {
            let mut lines = lines(&run);
            let last = lines.pop().unwrap();
            (lines, last)
        } else {
            let whole = run.json();
            (whole["results"].as_array().unwrap().clone(), whole)
        };
        // The row is neither printed nor counted.
        assert_eq!(ids(&rows), [3]);
        assert_eq!(last["count"], 1);
        let reason = last["outcome"]["reasons"][0].to_string();
        assert!(
            reason.contains("a row (4001) whose ID is outside the window"),
            "{reason}"
        );
        assert!(reason.contains("an ID from 1 to 9000"), "{reason}");
        assert_eq!(asked_rows(&harness).await.len(), 3);
    }
}

/// The last window of a list is shorter than the others. Half the size of
/// a window can then be the same ids again, and the same request: after the
/// threshold error, each request must ask for fewer ids than the one before.
#[tokio::test]
async fn a_refused_window_is_never_asked_for_again() {
    let args = [ROWS, &["--filter", FILTER, "--json"]].concat();
    for (highest, refused_windows) in [
        // 300 ids are under the smallest window: one request, and no other.
        (4300, &[(4001, 4301)][..]),
        // 1,200 ids, then 600, then 500.
        (5200, &[(4001, 5201), (4001, 4601), (4001, 4501)]),
        // 3,000 ids: half of them, not half of 4,000, which would be all.
        (
            7000,
            &[(4001, 7001), (4001, 5501), (4001, 4751), (4001, 4501)],
        ),
    ] {
        let harness = refused(highest).await;
        let first = page(&[3], None);
        harness
            .json(TENANT, &target(&window("500", 1, 4001)), first)
            .await;
        for (from, to) in refused_windows {
            let target = target(&window("500", *from, *to));
            harness.on(TENANT, &target, threshold()).await;
        }
        let run = harness.run(&args).await.expect(4);
        assert_eq!(run.json()["count"], 1);
        let reason = run.json()["outcome"]["reasons"][0].to_string();
        let (from, to) = refused_windows.last().unwrap();
        let within = format!("even within {} IDs", to - from);
        assert!(reason.contains(&within), "{reason}");
        assert!(
            reason.contains(&format!("an ID from 4001 to {highest}")),
            "{reason}"
        );
        let asked = asked_rows(&harness).await;
        let mut expected = vec![
            format!("$top=500&$filter={SENT}"),
            NEWEST.to_owned(),
            window("500", 1, 4001),
        ];
        expected.extend(
            refused_windows
                .iter()
                .map(|(from, to)| window("500", *from, *to)),
        );
        // The columns are asked for last, and once.
        expected.push(COLUMNS.to_owned());
        assert_eq!(asked, expected);
        assert!(harness.clock.sleeps().is_empty());
    }

    // A list shorter than the smallest window, refused in its only window.
    let harness = refused(300).await;
    let only = target(&window("500", 1, 301));
    harness.on(TENANT, &only, threshold()).await;
    let run = harness.run(&args).await.expect(1);
    let message = run.json()["error"]["message"].to_string();
    assert!(message.contains("even within 300 IDs"), "{message}");
    assert_eq!(asked_rows(&harness).await.len(), 4);
}

/// When the newest row cannot be read, the threshold error is the answer.
#[tokio::test]
async fn windows_need_the_newest_row() {
    let harness = ready(9000).await;
    let whole = target(&format!("$top=500&$filter={SENT}"));
    harness.on(TENANT, &whole, threshold()).await;
    harness.on(TENANT, &target(NEWEST), threshold()).await;
    let args = [ROWS, &["--filter", FILTER, "--json"]].concat();
    let run = harness.run(&args).await.expect(1);
    let error = &run.json()["error"];
    assert_eq!(error["code"], "ListViewThreshold");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("give the column Status an index"),
        "{message}"
    );
    assert_eq!(message.matches("HTTP 500").count(), 1, "{message}");
    assert_eq!(asked_rows(&harness).await.len(), 2);

    // An answer that is not one row, or none and nothing after: not an
    // empty list. No window is read, and the command does not end well.
    let link = format!("https://{TENANT}{}", after(0, ""));
    for newest in [
        json!({"value": [], "odata.nextLink": link}),
        json!({"value": [{"Title": "no id"}]}),
        json!({"value": [{"Id": "7"}]}),
        json!({"value": ["7"]}),
        json!({"value": [{"Id": -1}]}),
        // Ids start at 1: a newest row 0 would mean no window, and a read
        // that ends well without a row.
        json!({"value": [{"Id": 0}]}),
        // More than the 31 bits of an id, up to windows without end.
        json!({"value": [{"Id": 2_147_483_648_u64}]}),
        json!({"value": [{"Id": u64::MAX}]}),
    ] {
        let harness = ready(9000).await;
        harness.on(TENANT, &whole, threshold()).await;
        harness.json(TENANT, &target(NEWEST), newest.clone()).await;
        let run = harness.run(&args).await.expect(1);
        let error = &run.json()["error"];
        assert_eq!(error["code"], "ListViewThreshold", "{newest}");
        let message = error["message"].as_str().unwrap();
        assert!(message.contains("in windows of ID either"), "{message}");
        assert_eq!(asked_rows(&harness).await.len(), 2, "{newest}");
    }

    // The highest id that a row can have is taken, and the last window ends
    // one above it.
    let harness = ready(9000).await;
    harness.on(TENANT, &whole, threshold()).await;
    let newest = page(&[HIGHEST_ID], None);
    harness.json(TENANT, &target(NEWEST), newest).await;
    let first = target(&window("1", 1, 4001));
    harness.json(TENANT, &first, page(&[5], None)).await;
    let limited = [&args[..], &["--limit", "1"]].concat();
    let whole_limited = target(&format!("$top=1&$filter={SENT}"));
    harness.on(TENANT, &whole_limited, threshold()).await;
    let run = harness.run(&limited).await.expect(0);
    assert_eq!(run.json()["count"], 1);
    assert_eq!(HIGHEST_ID, 2_147_483_647);

    // A list with no row that this account sees has no window to read.
    let harness = ready(9000).await;
    harness.on(TENANT, &whole, threshold()).await;
    harness.json(TENANT, &target(NEWEST), page(&[], None)).await;
    let verbose = [&args[..], &["--verbose"]].concat();
    let run = harness.run(&verbose).await.expect(0);
    assert_eq!(run.json()["count"], 0);
    assert_eq!(run.json()["outcome"]["complete"], Value::Null);
    // No window was asked for, so none was answered.
    assert!(
        !run.stderr().contains("give the column"),
        "{}",
        run.stderr()
    );
}

#[tokio::test]
async fn rows_are_printed_page_by_page_and_marked_as_untrusted() {
    let harness = ready(3).await;
    let second = after(2, "");
    let first = page(&[1, 2], Some(&second));
    harness.json(TENANT, &target("$top=500"), first).await;
    harness.json(TENANT, &second, page(&[3], None)).await;
    let args = [ROWS, &["--jsonl", "--wrap-untrusted"]].concat();
    let run = harness.run(&args).await.expect(0);
    let lines = lines(&run);
    assert_eq!(lines.len(), 4);
    assert_eq!(ids(&lines[..3]), [1, 2, 3]);
    let title = lines[2]["fields"]["Title"].as_str().unwrap();
    let marker = title
        .strip_prefix("[UNTRUSTED:")
        .and_then(|rest| rest.split_once(']'))
        .unwrap()
        .0;
    assert_eq!(
        title,
        format!("[UNTRUSTED:{marker}]row 3[/UNTRUSTED:{marker}]")
    );
    assert_eq!(lines[3]["count"], 3);
    assert_eq!(lines[3]["outcome"]["complete"], true);
    // The notice with the marker goes to stderr, once.
    let notice = run.stderr();
    assert_eq!(notice.matches("SECURITY NOTICE").count(), 1, "{notice}");
    assert!(notice.contains(marker), "{notice}");

    // --limit ends the read, and the last line says so.
    let harness = ready(3).await;
    let first = page(&[1, 2], Some(&second));
    harness.json(TENANT, &target("$top=2"), first).await;
    let args = [ROWS, &["--jsonl", "--limit", "2"]].concat();
    let run = harness.run(&args).await.expect(0);
    let lines = self::lines(&run);
    assert_eq!(ids(&lines[..2]), [1, 2]);
    assert_eq!(
        lines[2],
        json!({"count": 2, "outcome": {"complete": false, "limited": true, "reasons": []}})
    );
}

#[tokio::test]
async fn a_limit_holds_across_windows() {
    for jsonl in [false, true] {
        // Two rows of the first window, and the third of the second, which
        // has more.
        let harness = refused_at("3", 9000).await;
        let first = page(&[3, 7], None);
        harness
            .json(TENANT, &target(&window("3", 1, 4001)), first)
            .await;
        let more = after(4001, &kept(4001, 8001));
        let second = page(&[4001], Some(&more));
        harness
            .json(TENANT, &target(&window("1", 4001, 8001)), second)
            .await;
        let format = if jsonl { "--jsonl" } else { "--json" };
        let args = [ROWS, &["--filter", FILTER, "--limit", "3", format]].concat();
        let run = harness.run(&args).await.expect(0);
        let (rows, last) = if jsonl {
            let mut lines = lines(&run);
            let last = lines.pop().unwrap();
            (lines, last)
        } else {
            let whole = run.json();
            (whole["results"].as_array().unwrap().clone(), whole)
        };
        assert_eq!(ids(&rows), [3, 7, 4001]);
        assert_eq!(last["outcome"]["complete"], false);
        assert_eq!(last["outcome"]["limited"], true);
        assert_eq!(last["outcome"]["reasons"], json!([]));
        // Not all of them were asked for.
        assert!(
            !run.stderr().contains("give the column"),
            "{}",
            run.stderr()
        );
        assert_eq!(asked_rows(&harness).await.len(), 4);
    }

    // The limit is met where a window ends: the windows after it are not
    // read, so the output says only that the limit ended the list.
    let harness = refused_at("2", 9000).await;
    let first = page(&[3, 7], None);
    harness
        .json(TENANT, &target(&window("2", 1, 4001)), first)
        .await;
    let args = [ROWS, &["--filter", FILTER, "--limit", "2", "--json"]].concat();
    let run = harness.run(&args).await.expect(0);
    assert_eq!(run.json()["count"], 2);
    assert_eq!(run.json()["outcome"]["limited"], true);
}

/// Rows that were printed cannot be taken back, and a second reading from
/// the start need not hold the same rows. So a page that is too large ends
/// the read once rows were printed.
#[tokio::test]
async fn a_page_too_large_after_rows_were_printed_ends_the_read() {
    let large = json!({"value": [{"Id": 4, "Body": "x".repeat(8 * 1024 * 1024)}]});
    let harness = ready(4).await;
    let second = after(3, "");
    let first = page(&[1, 3], Some(&second));
    harness.json(TENANT, &target("$top=500"), first).await;
    harness.json(TENANT, &second, large.clone()).await;
    // No smaller page is mounted: asking for one would fail the test.
    let run = harness.run(&[ROWS, &["--jsonl"]].concat()).await.expect(4);
    let lines = lines(&run);
    assert_eq!(ids(&lines[..2]), [1, 3]);
    assert_eq!(lines[2]["count"], 2);
    assert_eq!(lines[2]["outcome"]["complete"], false);
    let reason = lines[2]["outcome"]["reasons"][0].as_str().unwrap();
    assert!(reason.contains("page 2 failed"), "{reason}");
    assert!(reason.contains("the highest ID was 3"), "{reason}");
    assert!(reason.contains("fewer columns with --field"), "{reason}");
    assert_eq!(asked_rows(&harness).await.len(), 2);

    // Before any row was printed, smaller pages are tried, from the start.
    let harness = ready(2).await;
    harness
        .json(TENANT, &target("$top=500"), large.clone())
        .await;
    let smaller = page(&[1, 2], None);
    harness.json(TENANT, &target("$top=100"), smaller).await;
    let run = harness.run(&[ROWS, &["--jsonl"]].concat()).await.expect(0);
    let lines = self::lines(&run);
    assert_eq!(ids(&lines[..2]), [1, 2]);
    assert_eq!(lines[2]["outcome"]["complete"], true);

    // No size of page is small enough: the way out is named.
    let harness = ready(1).await;
    for top in ["$top=500", "$top=100", "$top=10"] {
        harness.json(TENANT, &target(top), large.clone()).await;
    }
    let run = harness.run(&[ROWS, &["--jsonl"]].concat()).await.expect(4);
    let lines = self::lines(&run);
    assert_eq!(lines[0]["count"], 0);
    let reason = lines[0]["outcome"]["reasons"][0].as_str().unwrap();
    assert!(reason.contains("--field"), "{reason}");

    // In a window, the rows of the windows before it do not count as
    // printed: the window is read again from its start, in smaller pages.
    let harness = refused(5000).await;
    let first = page(&[3], None);
    harness
        .json(TENANT, &target(&window("500", 1, 4001)), first)
        .await;
    harness
        .json(TENANT, &target(&window("500", 4001, 5001)), large.clone())
        .await;
    let smaller = page(&[4001, 5000], None);
    harness
        .json(TENANT, &target(&window("100", 4001, 5001)), smaller)
        .await;
    let args = [ROWS, &["--filter", FILTER, "--jsonl"]].concat();
    let run = harness.run(&args).await.expect(0);
    assert_eq!(ids(&self::lines(&run)[..3]), [3, 4001, 5000]);
}

/// The second page is answered only after the rows of the first are on
/// stdout: the rows are printed as they arrive, not when the read ends.
#[tokio::test]
async fn the_rows_of_a_page_are_printed_before_the_next_page_is_asked_for() {
    use std::sync::{Arc, Mutex};
    use wiremock::matchers::method;
    use wiremock::{Mock, Request};

    let harness = ready(3).await;
    let second = after(2, "");
    let first = page(&[1, 2], Some(&second));
    harness.json(TENANT, &target("$top=500"), first).await;
    // What was on stdout when the second page was asked for.
    let stdout: Arc<Mutex<Option<ms_spo_cli::env::SharedBuffer>>> = Arc::default();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (shared, noted) = (stdout.clone(), seen.clone());
    let last = page(&[3], None);
    Mock::given(method("GET"))
        .and(Exactly(second.clone()))
        .respond_with(move |_: &Request| {
            let printed = shared.lock().unwrap().as_ref().unwrap().text();
            noted.lock().unwrap().push(printed);
            json_response(200, last.clone())
        })
        .mount(harness.server(TENANT))
        .await;
    let run = harness
        .run_with(&[ROWS, &["--jsonl"]].concat(), |_, captured| {
            *stdout.lock().unwrap() = Some(captured.stdout.clone());
        })
        .await
        .expect(0);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    let early: Vec<Value> = seen[0]
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(ids(&early), [1, 2]);
    assert_eq!(lines(&run).len(), 4);
}

/// Printed one by one, rows are told apart by ids that rise. If they do
/// not, nobody can say that no row came twice.
#[tokio::test]
async fn rows_that_do_not_come_in_the_order_of_their_ids_are_not_called_complete() {
    let harness = ready(2).await;
    let rows = page(&[2, 1], None);
    harness.json(TENANT, &target("$top=500"), rows).await;
    let run = harness.run(&[ROWS, &["--jsonl"]].concat()).await.expect(0);
    let lines = lines(&run);
    assert_eq!(ids(&lines[..2]), [2, 1]);
    let outcome = &lines[2]["outcome"];
    assert_eq!(outcome["complete"], Value::Null);
    let note = outcome["note"].as_str().unwrap();
    assert!(note.contains("order of their IDs"), "{note}");
}

/// A row sent twice can hide one that is missing only when the count is
/// reached. Fewer rows than the list holds is a shortfall in any order.
#[tokio::test]
async fn rows_out_of_order_are_still_compared_with_the_count_of_the_list() {
    let harness = ready(100).await;
    let rows = page(&[2, 1], None);
    harness.json(TENANT, &target("$top=500"), rows).await;
    let run = harness.run(&[ROWS, &["--jsonl"]].concat()).await.expect(4);
    let outcome = &lines(&run)[2]["outcome"];
    assert_eq!(outcome["complete"], false);
    let reasons = outcome["reasons"].to_string();
    assert!(reasons.contains("holds 100 rows"), "{reasons}");
}

/// A row with the id of the row before it is that row again. It is not
/// printed or counted a second time, and the read is not whole.
#[tokio::test]
async fn a_row_sent_twice_is_printed_once_and_is_a_reason() {
    for (count, ids_sent, across) in [(3, &[1, 2, 2][..], false), (3, &[1, 2], true)] {
        let harness = ready(count).await;
        // The repeat can be the first row of the next page.
        let second = after(2, "");
        let next = across.then_some(second.as_str());
        let rows = page(ids_sent, next);
        harness.json(TENANT, &target("$top=500"), rows).await;
        harness.json(TENANT, &second, page(&[2], None)).await;
        let run = harness.run(&[ROWS, &["--jsonl"]].concat()).await.expect(4);
        let lines = lines(&run);
        assert_eq!(ids(&lines[..2]), [1, 2]);
        assert_eq!(lines[2]["count"], 2);
        let outcome = &lines[2]["outcome"];
        assert_eq!(outcome["complete"], false);
        let reasons = outcome["reasons"].to_string();
        assert!(reasons.contains("sent 1 rows twice"), "{reasons}");
    }

    // In a window too, without --jsonl.
    let harness = refused(3000).await;
    let first = page(&[5, 5, 6], None);
    harness
        .json(TENANT, &target(&window("500", 1, 3001)), first)
        .await;
    let args = [ROWS, &["--filter", FILTER, "--json"]].concat();
    let run = harness.run(&args).await.expect(4);
    assert_eq!(ids(run.json()["results"].as_array().unwrap()), [5, 6]);
    let reasons = run.json()["outcome"]["reasons"].to_string();
    assert!(reasons.contains("sent 1 rows twice"), "{reasons}");
}

/// What was seen on a long list (`docs/api-notes.md`): `Modified` has an
/// index, the filter matches more rows than the threshold allows, and
/// SharePoint refuses it whole and within 4,000, 2,000, 1,000 and 500 ids.
/// Up to there the requests are those of every read in windows of ID. Then
/// the columns are read once, and the range of the filter in windows of
/// `Modified`: up to the present, which is refused and halved, and from the
/// present on.
#[tokio::test]
async fn a_filter_on_an_indexed_column_is_read_in_windows_of_that_column() {
    for jsonl in [false, true] {
        let kinds = [("Modified", "DateTime", Some(true))];
        let harness = refused_with_an_index(SINCE_SENT, &kinds).await;
        let past = target(&span(START, Some(PRESENT)));
        harness.on(TENANT, &past, threshold()).await;
        // The first half has two pages. Ids do not rise from window to
        // window: the windows are of another column.
        let first = span(START, Some(MIDDLE));
        let rest = format!("&%24filter=Modified+ge+{START}+and+Modified+lt+{MIDDLE}");
        let more = after(7000, &rest);
        harness
            .json(TENANT, &target(&first), page(&[40, 7000], Some(&more)))
            .await;
        harness.json(TENANT, &more, page(&[8100], None)).await;
        let second = span(MIDDLE, Some(PRESENT));
        harness
            .json(TENANT, &target(&second), page(&[3, 9000], None))
            .await;
        let open = span(PRESENT, None);
        harness.json(TENANT, &target(&open), page(&[], None)).await;
        let format = if jsonl { "--jsonl" } else { "--json" };
        let args = [ROWS, &["--filter", SINCE, "--verbose", format]].concat();
        let run = harness.run(&args).await.expect(0);
        let (rows, last) = if jsonl {
            let mut lines = lines(&run);
            let last = lines.pop().unwrap();
            (lines, last)
        } else {
            let whole = run.json();
            (whole["results"].as_array().unwrap().clone(), whole)
        };
        let expected: &[u64] = if jsonl {
            &[40, 7000, 8100, 3, 9000]
        } else {
            &[3, 40, 7000, 8100, 9000]
        };
        assert_eq!(ids(&rows), expected);
        assert_eq!(last["count"], 5);
        // Every window ended, and that is all that is claimed.
        let outcome = &last["outcome"];
        assert_eq!(outcome["complete"], Value::Null);
        assert_eq!(
            (&outcome["limited"], &outcome["reasons"]),
            (&json!(false), &json!([]))
        );
        assert_eq!(outcome["read"], "windows of the column Modified");
        let note = outcome["note"].as_str().unwrap();
        assert!(
            note.starts_with("read in windows of the filter's column"),
            "{note}"
        );
        assert!(note.contains("Every window"), "{note}");
        let said = run.stderr();
        assert!(said.contains("within 500 IDs too"), "{said}");
        assert!(said.contains("The column Modified has an index"), "{said}");
        assert!(
            said.contains("The filter was read: windows of the column Modified (4 windows"),
            "{said}"
        );
        // Nobody is told to give Modified an index: it has one.
        assert!(!said.contains("give the column"), "{said}");
        assert!(!said.contains("if it has none"), "{said}");
        let mut asked = observed(SINCE_SENT);
        asked.extend([
            span(START, Some(PRESENT)),
            first,
            more.split_once("/items?").unwrap().1.to_owned(),
            second,
            open,
        ]);
        let sent = asked_rows(&harness).await;
        assert_eq!(sent, asked);
        // No request twice, the columns once, and nothing waited.
        let mut once = sent.clone();
        once.sort();
        once.dedup();
        assert_eq!(once.len(), sent.len());
        assert_eq!(asked_columns(&harness).await, 1);
        assert!(harness.clock.sleeps().is_empty());
    }
}

/// A range of numbers with both borders, down to the smallest windows: the
/// outermost keep the borders as typed, and each cut is `lt` in one window
/// and `ge` in the next. A window that cannot be halved and is refused ends
/// the read with what was read, and exit 4.
#[tokio::test]
async fn a_window_of_a_column_that_is_refused_at_its_smallest_ends_the_read() {
    const TYPED: &str = "Amount gt 2.5 and Amount le 6";
    const SENT: &str = "Amount%20gt%202.5%20and%20Amount%20le%206";
    let part = |lower: &str, upper: &str| {
        format!("$top=500&$filter=Amount%20{lower}%20and%20Amount%20{upper}")
    };
    for jsonl in [false, true] {
        let kinds = [("Amount", "Currency", Some(true))];
        let harness = refused_with_an_index(SENT, &kinds).await;
        // Cuts can be made at 3, 4, 5 and 6. The first is at 4.
        let answers = [
            (part("gt%202.5", "lt%204"), Some(vec![11, 12])),
            (part("ge%204", "le%206"), None),
            (part("ge%204", "lt%205"), Some(vec![5])),
            (part("ge%205", "le%206"), None),
            (part("ge%205", "lt%206"), None),
        ];
        for (query, rows) in &answers {
            match rows {
                Some(rows) => harness.json(TENANT, &target(query), page(rows, None)).await,
                None => harness.on(TENANT, &target(query), threshold()).await,
            }
        }
        let format = if jsonl { "--jsonl" } else { "--json" };
        let args = [ROWS, &["--filter", TYPED, format]].concat();
        let run = harness.run(&args).await.expect(4);
        let (rows, last) = if jsonl {
            let mut lines = lines(&run);
            let last = lines.pop().unwrap();
            (lines, last)
        } else {
            let whole = run.json();
            (whole["results"].as_array().unwrap().clone(), whole)
        };
        let expected: &[u64] = if jsonl { &[11, 12, 5] } else { &[5, 11, 12] };
        assert_eq!(ids(&rows), expected);
        let outcome = &last["outcome"];
        assert_eq!(outcome["complete"], false);
        assert_eq!(outcome["read"], "windows of the column Amount");
        let note = outcome["note"].as_str().unwrap();
        assert!(!note.contains("Every window"), "{note}");
        let reason = outcome["reasons"][0].as_str().unwrap();
        assert!(
            reason.contains("the rows with a Amount from 5 on were not all read"),
            "{reason}"
        );
        assert!(
            reason.contains("even within the numbers from one whole number to the next"),
            "{reason}"
        );
        assert!(reason.contains("Amount ge 5 and Amount lt 6"), "{reason}");
        assert!(reason.contains("narrow the filter on Amount"), "{reason}");
        assert!(!reason.contains("give"), "{reason}");
        // The window above the one that failed is not asked for.
        let mut asked = observed(SENT);
        asked.extend(answers.iter().map(|(query, _)| query.clone()));
        assert_eq!(asked_rows(&harness).await, asked);
        assert!(harness.clock.sleeps().is_empty());
    }

    // Refused at the smallest before any row was read: an error.
    let kinds = [("Amount", "Integer", Some(true))];
    let harness = refused_with_an_index("Amount%20ge%207%20and%20Amount%20lt%209", &kinds).await;
    let lowest = part("ge%207", "lt%208");
    harness.on(TENANT, &target(&lowest), threshold()).await;
    let args = [ROWS, &["--filter", "Amount ge 7 and Amount lt 9", "--json"]].concat();
    let run = harness.run(&args).await.expect(1);
    let error = &run.json()["error"];
    assert_eq!(error["code"], "ListViewThreshold");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("the column Amount has an index"),
        "{message}"
    );
    assert!(message.contains("in windows of Amount either"), "{message}");
    assert!(
        message.contains("read the list without --filter"),
        "{message}"
    );
    assert!(!message.contains("give"), "{message}");
    assert_eq!(asked_rows(&harness).await.len(), 8);

    // A range with no cut in it, an empty one and one that is the wrong way
    // round are not read in windows: nothing is known but that SharePoint
    // refused, and that is what is said.
    for (typed, sent) in [
        (
            "Amount ge 7 and Amount lt 8",
            "Amount%20ge%207%20and%20Amount%20lt%208",
        ),
        (
            "Amount gt 5 and Amount lt 4",
            "Amount%20gt%205%20and%20Amount%20lt%204",
        ),
        (
            "Amount ge 5 and Amount lt 5",
            "Amount%20ge%205%20and%20Amount%20lt%205",
        ),
    ] {
        let harness = refused_with_an_index(sent, &kinds).await;
        let args = [ROWS, &["--filter", typed, "--json"]].concat();
        let run = harness.run(&args).await.expect(1);
        let message = run.json()["error"]["message"].to_string();
        assert!(
            message.contains("has an index, and SharePoint refused the filter all the same"),
            "{message}"
        );
        assert!(
            message.contains("most likely the filter matches"),
            "{message}"
        );
        assert_eq!(asked_rows(&harness).await, observed(sent), "{typed}");
    }
}

/// A number with more digits than a double holds is not cut at: as a
/// double, 0.99999999999999999 is 1, and a window `Amount ge 1` would give a
/// row with exactly 1, which `gt` that number may leave out.
#[tokio::test]
async fn a_number_that_a_double_does_not_hold_is_not_read_in_windows() {
    const TYPED: &str = "Amount gt 0.99999999999999999 and Amount lt 3";
    const SENT: &str = "Amount%20gt%200.99999999999999999%20and%20Amount%20lt%203";
    let harness = refused_with_an_index(SENT, &[("Amount", "Number", Some(true))]).await;
    let args = [ROWS, &["--filter", TYPED, "--json"]].concat();
    let run = harness.run(&args).await.expect(1);
    let message = run.json()["error"]["message"].to_string();
    assert!(
        message.contains("the column Amount has an index"),
        "{message}"
    );
    assert!(message.contains("of dates or numbers"), "{message}");
    // No window of Amount was asked for: nothing is mounted for one.
    assert_eq!(asked_rows(&harness).await, observed(SENT));
}

/// In windows of a column a row is told from the rows of other windows by
/// its id. A row whose id is not a number that a row can have is not
/// printed, and ends the read with a reason: the same row from two windows
/// must not be printed twice and called a read that ended well.
#[tokio::test]
async fn a_row_without_a_usable_id_ends_a_read_in_windows_of_a_column() {
    let kinds = [("Modified", "DateTime", Some(true))];
    for odd in [json!("42"), json!(2_147_483_648_u64), json!(0), Value::Null] {
        for jsonl in [false, true] {
            let harness = refused_with_an_index(SINCE_SENT, &kinds).await;
            let past = target(&span(START, Some(PRESENT)));
            harness.on(TENANT, &past, threshold()).await;
            // Both halves send the same row with that id.
            let rows = json!({"value": [{"Id": 7, "Title": "row 7"}, {"Id": odd, "Title": "odd"}]});
            let first = target(&span(START, Some(MIDDLE)));
            harness.json(TENANT, &first, rows.clone()).await;
            let second = target(&span(MIDDLE, Some(PRESENT)));
            harness.json(TENANT, &second, rows.clone()).await;
            let format = if jsonl { "--jsonl" } else { "--json" };
            let args = [ROWS, &["--filter", SINCE, format]].concat();
            let run = harness.run(&args).await.expect(4);
            let (rows, last) = if jsonl {
                let mut lines = lines(&run);
                let last = lines.pop().unwrap();
                (lines, last)
            } else {
                let whole = run.json();
                (whole["results"].as_array().unwrap().clone(), whole)
            };
            assert_eq!(ids(&rows), [7], "{odd}");
            assert_eq!(last["count"], 1);
            let outcome = &last["outcome"];
            assert_eq!(outcome["complete"], false, "{odd}");
            let reason = outcome["reasons"][0].as_str().unwrap();
            assert!(
                reason.contains("whose ID is not a number that a row can have"),
                "{reason}"
            );
            assert!(reason.contains("were not all read"), "{reason}");
            let note = outcome["note"].as_str().unwrap();
            assert!(!note.contains("Every window"), "{note}");
            // The window after it is not asked for.
            let mut asked = observed(SINCE_SENT);
            asked.extend([span(START, Some(PRESENT)), span(START, Some(MIDDLE))]);
            assert_eq!(asked_rows(&harness).await, asked);
        }
    }
}

/// The most windows that one read asks for. With rows read, the rest is a
/// reason and exit 4; with none, the refusal is the answer, as at the
/// smallest window.
#[tokio::test]
async fn a_read_in_windows_of_a_column_ends_at_the_most_windows() {
    use ms_spo_cli::surface::spans::{most_windows, set_most_windows, MOST_WINDOWS};
    assert_eq!((most_windows(), MOST_WINDOWS), (20_000, 20_000));
    let kinds = [("Modified", "DateTime", Some(true))];
    let args = [ROWS, &["--filter", SINCE, "--json"]].concat();

    // Two windows are allowed. The first is refused and the second answers.
    set_most_windows(2);
    let harness = refused_with_an_index(SINCE_SENT, &kinds).await;
    let past = target(&span(START, Some(PRESENT)));
    harness.on(TENANT, &past, threshold()).await;
    let first = target(&span(START, Some(MIDDLE)));
    harness.json(TENANT, &first, page(&[40], None)).await;
    let run = harness.run(&args).await.expect(4);
    assert_eq!(run.json()["count"], 1);
    let reason = run.json()["outcome"]["reasons"][0].to_string();
    assert!(
        reason.contains("2 windows were asked for, which is the most"),
        "{reason}"
    );
    assert!(
        reason.contains("a Modified from 2020-07-04T04:30:00Z on were not all read"),
        "{reason}"
    );
    let mut asked = observed(SINCE_SENT);
    asked.extend([span(START, Some(PRESENT)), span(START, Some(MIDDLE))]);
    assert_eq!(asked_rows(&harness).await, asked);

    // One window is allowed, and it is refused: no row, and an error.
    set_most_windows(1);
    let harness = refused_with_an_index(SINCE_SENT, &kinds).await;
    harness.on(TENANT, &past, threshold()).await;
    let run = harness.run(&args).await.expect(1);
    let error = &run.json()["error"];
    assert_eq!(error["code"], "ListViewThreshold");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("1 windows were asked for, which is the most"),
        "{message}"
    );
    assert!(message.contains("no row was read"), "{message}");
    let mut asked = observed(SINCE_SENT);
    asked.push(span(START, Some(PRESENT)));
    assert_eq!(asked_rows(&harness).await, asked);
    set_most_windows(MOST_WINDOWS);
}

/// A filter that is not one range on one column is not read in windows of a
/// column. What the columns say decides the advice: no index is advised for
/// a column that has one.
#[tokio::test]
async fn a_filter_of_another_shape_is_declined_and_the_advice_is_true() {
    let modified = ("Modified", "DateTime", Some(true));
    let equal = "Modified eq datetime'2015-01-01T00:00:00Z'";
    let equal_sent = "Modified%20eq%20datetime%272015-01-01T00%3A00%3A00Z%27";
    let both = format!("{SINCE} and Status eq 'Open'");
    let both_sent = format!("{SINCE_SENT}%20and%20Status%20eq%20%27Open%27");
    let title = "Title ge 'M'";
    let title_sent = "Title%20ge%20%27M%27";
    let bracketed = format!("({SINCE})");
    let bracketed_sent = format!("%28{SINCE_SENT}%29");
    for (typed, sent, kinds, said, unsaid) in [
        // An index, and a shape that is not a range.
        (
            equal,
            equal_sent,
            vec![modified],
            vec![
                "the column Modified has an index",
                "Narrow the filter on Modified to a range that matches fewer rows",
                "or read the list without --filter",
                "only when the filter is one comparison",
            ],
            vec!["give"],
        ),
        (
            &bracketed[..],
            &bracketed_sent[..],
            vec![modified],
            vec!["the column Modified has an index", "only when the filter"],
            vec!["give"],
        ),
        // Two columns, of which one has no index.
        (
            &both[..],
            &both_sent[..],
            vec![modified, ("Status", "Text", Some(false))],
            vec![
                "give the column Status an index",
                "Modified has an index already",
            ],
            vec!["give the column Modified", "if it has none"],
        ),
        // A range, on a column that is neither dates nor numbers.
        (
            title,
            title_sent,
            vec![("Title", "Text", Some(true))],
            vec![
                "the column Title has an index",
                "Narrow the filter on Title",
            ],
            vec!["give"],
        ),
        // A range on dates, and SharePoint says that there is no index.
        (
            SINCE,
            SINCE_SENT,
            vec![("Modified", "DateTime", Some(false))],
            vec!["give the column Modified an index in the settings of the list, or"],
            vec!["has an index", "if it has none"],
        ),
        // SharePoint does not say, or does not show the column: not known.
        (
            SINCE,
            SINCE_SENT,
            vec![("Modified", "DateTime", None)],
            vec!["give the column Modified an index in the settings of the list if it has none"],
            vec!["has an index"],
        ),
        (
            SINCE,
            SINCE_SENT,
            vec![],
            vec!["if it has none"],
            vec!["has an index"],
        ),
    ] {
        let harness = refused_with_an_index(sent, &kinds).await;
        let args = [ROWS, &["--filter", typed, "--json"]].concat();
        let run = harness.run(&args).await.expect(1);
        let error = &run.json()["error"];
        assert_eq!(error["code"], "ListViewThreshold", "{typed}");
        let message = error["message"].as_str().unwrap();
        assert!(message.contains("even within 500 IDs"), "{message}");
        for said in said {
            assert!(message.contains(said), "{typed}: {said}: {message}");
        }
        for unsaid in unsaid {
            assert!(!message.contains(unsaid), "{typed}: {unsaid}: {message}");
        }
        // No window of the column: the requests are those of before.
        assert_eq!(asked_rows(&harness).await, observed(sent), "{typed}");
        assert_eq!(asked_columns(&harness).await, 1);
        assert!(harness.clock.sleeps().is_empty());
    }

    // The columns cannot be read: not known, said so, and asked once.
    let harness = refused_in_ids(SINCE_SENT).await;
    harness
        .on(
            TENANT,
            &fields(),
            sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException"),
        )
        .await;
    let args = [ROWS, &["--filter", SINCE, "--json"]].concat();
    let run = harness.run(&args).await.expect(1);
    let message = run.json()["error"]["message"].to_string();
    assert!(message.contains("if it has none"), "{message}");
    assert!(
        run.stderr()
            .contains("which of them has an index is not known"),
        "{}",
        run.stderr()
    );
    assert_eq!(asked_rows(&harness).await, observed(SINCE_SENT));
}

/// A row that comes in two windows of the column is given out once, and
/// the read is not called whole: the row changed while the list was read.
/// `--limit` holds across the windows.
#[tokio::test]
async fn a_row_in_two_windows_of_a_column_is_printed_once_and_a_limit_holds() {
    let kinds = [("Modified", "DateTime", Some(true))];
    for jsonl in [false, true] {
        let harness = refused_with_an_index(SINCE_SENT, &kinds).await;
        let past = target(&span(START, Some(PRESENT)));
        harness.on(TENANT, &past, threshold()).await;
        let first = target(&span(START, Some(MIDDLE)));
        harness.json(TENANT, &first, page(&[40, 7000], None)).await;
        let second = target(&span(MIDDLE, Some(PRESENT)));
        harness.json(TENANT, &second, page(&[3], None)).await;
        let open = target(&span(PRESENT, None));
        harness.json(TENANT, &open, page(&[40, 9000], None)).await;
        let format = if jsonl { "--jsonl" } else { "--json" };
        let args = [ROWS, &["--filter", SINCE, format]].concat();
        let run = harness.run(&args).await.expect(4);
        let (rows, last) = if jsonl {
            let mut lines = lines(&run);
            let last = lines.pop().unwrap();
            (lines, last)
        } else {
            let whole = run.json();
            (whole["results"].as_array().unwrap().clone(), whole)
        };
        let mut found = ids(&rows);
        found.sort_unstable();
        assert_eq!(found, [3, 40, 7000, 9000]);
        assert_eq!(last["count"], 4);
        let reason = last["outcome"]["reasons"][0].as_str().unwrap();
        assert!(
            reason.contains("sent 1 rows in more than one window of the column"),
            "{reason}"
        );
    }

    // Three rows are wanted: two of the first window, one of the second,
    // and the window after it is not asked for.
    let harness = ready(9000).await;
    let limited = |filter: &str, top: &str| target(&format!("$top={top}&$filter={filter}"));
    harness
        .on(TENANT, &limited(SINCE_SENT, "3"), threshold())
        .await;
    harness
        .json(TENANT, &target(NEWEST), page(&[9000], None))
        .await;
    for to in [4001, 2001, 1001, 501] {
        let ids = format!("%28ID%20ge%201%20and%20ID%20lt%20{to}%29%20and%20%28{SINCE_SENT}%29");
        harness.on(TENANT, &limited(&ids, "3"), threshold()).await;
    }
    columns(&harness, &kinds).await;
    let window =
        |from: &str, to: &str| format!("Modified%20ge%20{from}%20and%20Modified%20lt%20{to}");
    harness
        .on(TENANT, &limited(&window(START, PRESENT), "3"), threshold())
        .await;
    harness
        .json(
            TENANT,
            &limited(&window(START, MIDDLE), "3"),
            page(&[40, 7000], None),
        )
        .await;
    let rest = format!("&%24filter=Modified+ge+{MIDDLE}+and+Modified+lt+{PRESENT}");
    let more = after(3, &rest);
    harness
        .json(
            TENANT,
            &limited(&window(MIDDLE, PRESENT), "1"),
            page(&[3], Some(&more)),
        )
        .await;
    let args = [ROWS, &["--filter", SINCE, "--limit", "3", "--json"]].concat();
    let run = harness.run(&args).await.expect(0);
    assert_eq!(run.json()["count"], 3);
    assert_eq!(run.json()["outcome"]["limited"], true);
    assert_eq!(run.json()["outcome"]["complete"], false);
}

/// A filter that SharePoint answers at once says so, and asks for nothing
/// else.
#[tokio::test]
async fn a_filter_that_is_answered_whole_says_so() {
    let harness = ready(9000).await;
    let whole = target(&format!("$top=500&$filter={SINCE_SENT}"));
    harness.json(TENANT, &whole, page(&[7], None)).await;
    for format in ["--json", "--jsonl"] {
        let args = [ROWS, &["--filter", SINCE, "--verbose", format]].concat();
        let run = harness.run(&args).await.expect(0);
        let last = if format == "--jsonl" {
            lines(&run).pop().unwrap()
        } else {
            run.json()
        };
        assert_eq!(last["outcome"]["read"], "whole");
        assert!(
            run.stderr().contains("The filter was read: whole."),
            "{}",
            run.stderr()
        );
    }
    // Without a filter there is no way to name.
    let harness = ready(1).await;
    harness
        .json(TENANT, &target("$top=500"), page(&[1], None))
        .await;
    let run = harness.run(&[ROWS, &["--json"]].concat()).await.expect(0);
    assert_eq!(run.json()["outcome"].get("read"), None);
}

/// `ID` is the key of the list: a filter on it can always use an index,
/// whatever SharePoint says of `Indexed`. The table says so, and `--json`
/// keeps what SharePoint said.
#[tokio::test]
async fn list_fields_shows_that_id_can_always_be_filtered_on() {
    let harness = ready(9000).await;
    let kinds = [
        ("Modified", "DateTime", Some(true)),
        ("Status", "Text", Some(false)),
        ("Silent", "Text", None),
    ];
    columns(&harness, &kinds).await;
    let fields = ["list", "fields", "/sites/finance", "Invoices"];
    let plain = [&fields[..], &["--plain", "--select", "NAME,INDEXED"]].concat();
    let run = harness.run(&plain).await.expect(0);
    assert_eq!(
        run.stdout(),
        "ID\talways\nModified\tyes\nStatus\tno\nSilent\tunknown\n"
    );
    let run = harness.run(&[&fields[..], &["--json"]].concat()).await;
    let results = run.expect(0).json()["results"].clone();
    let said = |row: usize| (results[row]["indexed"].clone(), results[row]["key"].clone());
    assert_eq!(said(0), (json!(false), json!(true)));
    assert_eq!(said(1), (json!(true), json!(false)));
    assert_eq!(said(3), (Value::Null, json!(false)));
}
