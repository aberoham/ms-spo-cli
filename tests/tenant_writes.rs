//! The `admin` commands that change a site or the tenant, whole, against mock
//! hosts. `tests/recordings/tenant.json` has what a real tenant answered;
//! here is what it does not do when asked.

mod support;

use std::sync::Arc;

use ms_spo_cli::env::ScriptedInput;
use ms_spo_cli::token::Access;
use serde_json::{json, Value};
use support::*;
use wiremock::ResponseTemplate;

const SITE: &str = "/sites/finance";
const ID: &str = "00000000-0000-4000-8000-000000000021";
const GROUP: &str = "00000000-0000-4000-8000-000000000022";
const NO_ID: &str = "00000000-0000-0000-0000-000000000000";
const SAM: &str = "i:0#.f|membership|sam@contoso.example";
const XML: &str = "/_vti_bin/client.svc/ProcessQuery";
const SETTINGS: &str = "/v1.0/admin/sharepoint/settings";

fn address() -> String {
    format!("https://{TENANT}{SITE}")
}

fn function(name: &str) -> String {
    format!("/_api/SPO.Tenant/{name}")
}

/// The site, with some properties changed.
fn site(changes: &Value) -> ResponseTemplate {
    let mut site = json!({
        "SiteId": ID, "Url": address(), "Lcid": "1033", "Title": "Finance", "Template": "STS#3", "Status": "Active",
        "LockState": "Unlock", "SharingCapability": 1, "StorageMaximumLevel": "1024",
        "StorageWarningLevel": "900", "StorageUsage": "12", "GroupId": NO_ID, "HubSiteId": NO_ID,
        "IsHubSite": false, "IsTeamsConnected": false, "IsTeamsChannelConnected": false,
        "OwnerLoginName": format!("i:0#.f|membership|{ALEX}"),
        "LastContentModifiedDate": "2026-01-01T00:00:00Z",
    });
    for (name, value) in changes.as_object().unwrap() {
        site[name] = value.clone();
    }
    json_response(200, site)
}

fn no_site() -> ResponseTemplate {
    sharepoint_error(
        500,
        "-1, Microsoft.Online.SharePoint.Common.SpoNoSiteException",
    )
}

fn list(items: &[Value]) -> ResponseTemplate {
    json_response(200, json!({ "value": items }))
}

fn admin(login: &str) -> Value {
    json!({"loginName": login, "name": "Somebody", "email": "", "userPrincipalName": ""})
}

fn alex() -> String {
    format!("i:0#.f|membership|{ALEX}")
}

fn deleted(id: &str) -> Value {
    json!({"SiteId": id, "Url": address(), "Status": "Recycled", "DaysRemaining": 92,
           "DeletionTime": "2026-01-02T00:00:00"})
}

/// What a request has to carry: nothing, the text of a request in XML, or
/// JSON.
fn carried(body: &Value) -> Sent {
    match body.as_str() {
        _ if body.is_null() => Sent::Nothing,
        Some(xml) => Sent::Text(xml.to_owned()),
        None => Sent::Json(body.clone()),
    }
}

/// Answers a read of `target`, with this body, in turn. The last answer is
/// given for good.
async fn answers(
    harness: &Harness,
    verb: &str,
    host: &str,
    target: &str,
    body: &Value,
    all: Vec<ResponseTemplate>,
) {
    harness
        .reads_in_turn(verb, host, target, &carried(body), all)
        .await;
}

/// Lets a run send this write once, and answers it.
async fn change(
    harness: &Harness,
    verb: &str,
    host: &str,
    target: &str,
    body: &Value,
    answer: ResponseTemplate,
) {
    harness
        .writes_in_turn(verb, host, target, &carried(body), vec![answer])
        .await;
}

async fn sites(harness: &Harness, all: Vec<ResponseTemplate>) {
    let body = json!({"url": address(), "includeDetail": true});
    let target = function("GetSitePropertiesByUrl");
    answers(harness, "POST", ADMIN, &target, &body, all).await;
}

async fn bin(harness: &Harness, all: Vec<ResponseTemplate>) {
    answers(harness, "POST", ADMIN, XML, &bin_of_sites("0").body(), all).await;
}

/// The last page of the deleted sites.
fn in_bin(items: &[Value]) -> ResponseTemplate {
    sites_page(items.to_vec(), Value::Null)
}

/// How often this was sent.
async fn times(harness: &Harness, host: &str, verb: &str, target: &str) -> usize {
    let all = harness.server(host).received_requests().await.unwrap();
    all.iter()
        .filter(|one| one.method.as_str() == verb && sent(one) == target)
        .count()
}

/// The digest of the plan, as a dry run shows it.
async fn digest(harness: &Harness, args: &[&str]) -> String {
    let run = harness
        .run(&[args, &["--dry-run", "--json"]].concat())
        .await
        .expect(0);
    let plan = run.json()["results"]["plan"].clone();
    assert!(plan["typeToApprove"].is_string(), "{plan:#}");
    plan["digest"].as_str().unwrap().to_owned()
}

fn client_answer(error: &Value) -> ResponseTemplate {
    json_response(
        200,
        json!([{"SchemaVersion": "15.0.0.0", "ErrorInfo": error}, 2, {"IsNull": false}]),
    )
}

#[tokio::test]
async fn an_administrator_is_added_alone_and_the_others_are_looked_at() {
    let fine = || client_answer(&Value::Null);
    let error = |code: i64| {
        client_answer(
            &json!({"ErrorCode": code, "ErrorTypeName": "Microsoft.SharePoint.SPException",
                              "ErrorMessage": "No."}),
        )
    };
    let both = [admin(&alex()), admin(SAM)];
    for (answer, after, exit, check) in [
        (fine(), &both[..], 0, "verified"),
        (fine(), &both[..1], 4, "different"),
        // Sam is there, and Alex is gone.
        (fine(), &both[1..], 4, "different"),
        // An error that nobody has seen: it may have been done.
        (error(-1), &both[..], 4, "unverified"),
        // Known, but nobody knows that it comes before the change.
        (error(-2147024860), &both[..], 4, "unverified"),
        (ResponseTemplate::new(503), &both[..1], 4, "unverified"),
        (json_response(200, json!({})), &both[..], 4, "unverified"),
        (error(-2130575276), &both[..1], 1, "PersonNotFound"),
        (error(-2147024684), &both[..1], 1, "SiteLocked"),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        sites(&harness, vec![site(&json!({}))]).await;
        let before = || list(&both[..1]);
        let target = function("GetSiteAdministrators");
        let body = json!({"siteId": ID});
        let all = vec![before(), before(), list(after)];
        answers(&harness, "POST", ADMIN, &target, &body, all).await;
        // The whole request, so that nothing else is in it.
        let expected: Value = set_site_admin_xml(&address(), SAM, true).into();
        change(&harness, "POST", ADMIN, XML, &expected, answer).await;
        let args = [
            "admin",
            "site",
            "admin",
            "add",
            SITE,
            "sam@contoso.example",
            "--yes",
            "--json",
        ];
        let run = harness.run(&args).await.expect(exit).json();
        if exit == 1 {
            assert_eq!(run["error"]["code"], check);
        } else {
            assert_eq!(run["results"]["check"], check, "{run:#}");
        }
    }
}

/// The directory does not know somebody whose account was deleted, and the
/// site still does.
#[tokio::test]
async fn an_administrator_whose_account_is_gone_is_removed_by_the_entry_of_the_site() {
    let both = [admin(&alex()), admin(SAM)];
    let target = function("GetSiteAdministrators");
    let body = json!({"siteId": ID});
    let remove = |more: &'static str| {
        let person = "sam@contoso.example";
        [
            "admin", "site", "admin", "remove", SITE, person, "--yes", "--json", more,
        ]
    };
    // Without --gone SharePoint refuses, and the message says what to do.
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&json!({}))]).await;
    answers(&harness, "POST", ADMIN, &target, &body, vec![list(&both)]).await;
    let refusal = json!({"ErrorCode": -2130575276, "ErrorMessage": "No.",
                         "ErrorTypeName": "Microsoft.SharePoint.SPException"});
    let no = client_answer(&refusal);
    // Sam is to be removed: the same request with `true` would add them.
    let unmake: Value = set_site_admin_xml(&address(), SAM, false).into();
    change(&harness, "POST", ADMIN, XML, &unmake, no).await;
    let run = harness.run(&remove("--verbose")).await.expect(1).json();
    assert_eq!(run["error"]["code"], "PersonNotFound");
    assert!(run["error"].to_string().contains("--gone"), "{run:#}");

    let users = format!(
        "{SITE}/_api/web/siteusers?$select=Id,Title,Email,LoginName,PrincipalType,IsSiteAdmin\
         &$filter=IsSiteAdmin%20eq%20true"
    );
    let entry = |id: u32, login: &str| json!({"Id": id, "LoginName": login, "IsSiteAdmin": true});
    let good = || list(&[entry(6, &alex()), entry(18, SAM)]);
    let was = json!({"Id": 6, "LoginName": alex(), "IsSiteAdmin": false});
    let unread = json!({"Id": "7", "LoginName": SAM, "IsSiteAdmin": true});
    let elsewhere = json!({"value": [entry(6, &alex()), entry(18, SAM)],
                           "odata.nextLink": "https://contoso.sharepoint.com/sites/hr/_api/web/siteusers"});
    let refused = || sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException");
    for (known, after, exit, check) in [
        (vec![good()], &both[..1], 0, "verified"),
        (vec![good()], &both[..], 4, "different"),
        // The site does not know them, or knows nobody else.
        (vec![list(&[entry(6, &alex())])], &both[..], 1, ""),
        (vec![list(&[entry(18, SAM)])], &both[..], 1, ""),
        // Entries that contradict each other, or cannot be read.
        (
            vec![list(&[entry(6, &alex()), entry(7, SAM), entry(18, SAM)])],
            &both[..],
            1,
            "",
        ),
        (
            vec![list(&[entry(18, &alex()), entry(18, SAM)])],
            &both[..],
            1,
            "",
        ),
        (vec![list(&[was, entry(18, SAM)])], &both[..], 1, ""),
        (
            vec![list(&[entry(6, &alex()), unread, entry(18, SAM)])],
            &both[..],
            1,
            "",
        ),
        (vec![json_response(200, elsewhere)], &both[..], 1, ""),
        (vec![refused()], &both[..], 1, "AccessDenied"),
        // Something else when it looks again, just before the request.
        (
            vec![good(), list(&[entry(6, &alex()), entry(19, SAM)])],
            &both[..],
            1,
            "",
        ),
        (vec![good(), list(&[entry(18, SAM)])], &both[..], 1, ""),
        (vec![good(), refused()], &both[..], 1, "AccessDenied"),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        sites(&harness, vec![site(&json!({}))]).await;
        let all = vec![list(&both), list(&both), list(after)];
        answers(&harness, "POST", ADMIN, &target, &body, all).await;
        answers(&harness, "GET", TENANT, &users, &Value::Null, known).await;
        let change = format!("{SITE}/_api/web/siteusers/getbyid(18)");
        if exit != 1 {
            let body = json!({"IsSiteAdmin": false});
            let done = ResponseTemplate::new(204);
            self::change(&harness, "PATCH", TENANT, &change, &body, done).await;
        }
        // Asked only when the administration no longer lists them.
        if check == "verified" {
            let now = json!({"Id": 18, "LoginName": SAM, "IsSiteAdmin": false});
            harness.json(TENANT, &one_user(18), now).await;
        }
        let run = harness.run(&remove("--gone")).await.expect(exit).json();
        if exit == 1 {
            assert!(check.is_empty() || run["error"]["code"] == check, "{run:#}");
        } else {
            assert_eq!(run["results"]["check"], check, "{run:#}");
        }
        let sent = times(&harness, TENANT, "PATCH", &change).await;
        assert_eq!(sent, usize::from(exit != 1));
    }
}

/// One of the people of the site, by their number there.
fn one_user(id: u32) -> String {
    format!(
        "{SITE}/_api/web/siteusers/getbyid({id})?$select=Id,Title,Email,LoginName,PrincipalType,\
         IsSiteAdmin"
    )
}

/// Sam among the people of the site, by their login name.
fn sam_at_the_site() -> String {
    at_the_site(SAM)
}

fn at_the_site(login: &str) -> String {
    let who = login
        .replace('#', "%23")
        .replace(':', "%3A")
        .replace('|', "%7C")
        .replace('@', "%40");
    format!(
        "{SITE}/_api/web/siteusers?$select=Id,Title,Email,LoginName,PrincipalType,IsSiteAdmin\
         &$filter=LoginName%20eq%20%27{who}%27"
    )
}

/// The administration's list of administrators has no total, so somebody
/// whom it no longer has is not known to be gone (rules 1 and 8). The site
/// itself is asked about them: what it says of the one person decides.
#[tokio::test]
async fn an_administrator_who_was_taken_away_is_asked_for_at_the_site() {
    let both = [admin(&alex()), admin(SAM)];
    let target = function("GetSiteAdministrators");
    let body = json!({"siteId": ID});
    let sam = |id: u32, is: bool| json!({"Id": id, "LoginName": SAM, "IsSiteAdmin": is});
    let refused = || sharepoint_error(403, "-2147024891, System.UnauthorizedAccessException");
    let missing = || {
        sharepoint_error(
            404,
            "-1, Microsoft.SharePoint.Client.ResourceNotFoundException",
        )
    };
    let listed = || list(&both[..1]);
    let counted = || json_response(200, json!({"@odata.count": 1, "value": [admin(&alex())]}));
    let without = json!({"asked": "without", "status": null, "code": null, "listHadTotal": false,
                         "proof": "asked"});
    let there = json!({"asked": "there", "status": null, "code": null, "listHadTotal": false,
                       "proof": null});
    let unknown = |status: Value, code: Value, total: bool| {
        let proof = if total { "total".into() } else { Value::Null };
        json!({"asked": "unknown", "status": status, "code": code, "listHadTotal": total,
               "proof": proof})
    };
    let denied = "-2147024891, System.UnauthorizedAccessException";
    // Through the administration: the site is asked who has the login name.
    for (after, asked, exit, check, removal) in [
        (
            listed(),
            list(&[sam(18, false)]),
            0,
            "verified",
            without.clone(),
        ),
        (
            listed(),
            list(&[sam(18, true)]),
            4,
            "different",
            there.clone(),
        ),
        // The site shows nobody, two, or somebody of whom it does not say.
        (
            listed(),
            list(&[]),
            4,
            "unverified",
            unknown(Value::Null, Value::Null, false),
        ),
        (
            listed(),
            list(&[sam(18, false), sam(19, false)]),
            4,
            "unverified",
            unknown(Value::Null, Value::Null, false),
        ),
        (
            listed(),
            list(&[json!({"Id": 18, "LoginName": SAM})]),
            4,
            "unverified",
            unknown(Value::Null, Value::Null, false),
        ),
        // The site does not answer whoever is no administrator of it.
        (
            listed(),
            refused(),
            4,
            "unverified",
            unknown(403.into(), denied.into(), false),
        ),
        // A 404 for the list of people is about the site, not about them.
        (
            listed(),
            missing(),
            4,
            "unverified",
            unknown(
                404.into(),
                "-1, Microsoft.SharePoint.Client.ResourceNotFoundException".into(),
                false,
            ),
        ),
        // A list with a total that agrees shows it by itself.
        (
            counted(),
            refused(),
            0,
            "verified",
            unknown(403.into(), denied.into(), true),
        ),
        // A success without the list that belongs to it is an answer that
        // came and could not be read: the total does not make up for it.
        (
            counted(),
            json_response(200, json!({"odata.metadata": "x"})),
            4,
            "unverified",
            json!({"asked": "unknown", "status": null, "code": null, "listHadTotal": true,
                   "proof": null}),
        ),
        // A total that is reached with an administrator who came twice
        // shows nothing: that entry may stand where another should be.
        (
            json_response(
                200,
                json!({"@odata.count": 2, "value": [admin(&alex()), admin(&alex())]}),
            ),
            refused(),
            4,
            "unverified",
            unknown(403.into(), denied.into(), false),
        ),
        // Nor does a count below what came.
        (
            json_response(200, json!({"@odata.count": 0, "value": [admin(&alex())]})),
            refused(),
            4,
            "unverified",
            unknown(403.into(), denied.into(), false),
        ),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        sites(&harness, vec![site(&json!({}))]).await;
        let all = vec![list(&both), list(&both), after];
        answers(&harness, "POST", ADMIN, &target, &body, all).await;
        harness.on(TENANT, &sam_at_the_site(), asked).await;
        let unmake: Value = set_site_admin_xml(&address(), SAM, false).into();
        change(
            &harness,
            "POST",
            ADMIN,
            XML,
            &unmake,
            client_answer(&Value::Null),
        )
        .await;
        let person = "sam@contoso.example";
        let args = [
            "admin", "site", "admin", "remove", SITE, person, "--yes", "--json",
        ];
        let run = harness.run(&args).await.expect(exit).json();
        assert_eq!(run["results"]["check"], check, "{run:#}");
        assert_eq!(run["results"]["result"]["removal"], removal, "{run:#}");
        if check == "unverified" {
            let reasons = run["outcome"]["reasons"].to_string();
            let total = if removal["listHadTotal"] == true {
                "came with a total, but the question"
            } else {
                "without a total"
            };
            assert!(reasons.contains(total), "{reasons}");
        }
        assert_eq!(times(&harness, ADMIN, "POST", XML).await, 1);
    }

    // With --gone: the one entry of the site that was changed is asked for.
    let users = format!(
        "{SITE}/_api/web/siteusers?$select=Id,Title,Email,LoginName,PrincipalType,IsSiteAdmin\
         &$filter=IsSiteAdmin%20eq%20true"
    );
    let entry = |id: u32, login: &str| json!({"Id": id, "LoginName": login, "IsSiteAdmin": true});
    for (asked, exit, check, removal) in [
        (json_response(200, sam(18, false)), 0, "verified", without),
        (
            missing(),
            0,
            "verified",
            json!({"asked": "notFound", "status": 404, "listHadTotal": false, "proof": "asked",
                   "code": "-1, Microsoft.SharePoint.Client.ResourceNotFoundException"}),
        ),
        (json_response(200, sam(18, true)), 4, "different", there),
        // A 404 with another code than the one that was seen for this
        // question may be about something else, such as what held the thing.
        (
            sharepoint_error(404, "-2146232832, Microsoft.SharePoint.SPException"),
            4,
            "unverified",
            unknown(
                404.into(),
                "-2146232832, Microsoft.SharePoint.SPException".into(),
                false,
            ),
        ),
        (
            sharepoint_error(404, "-1, System.ArgumentException"),
            4,
            "unverified",
            unknown(404.into(), "-1, System.ArgumentException".into(), false),
        ),
        (
            refused(),
            4,
            "unverified",
            unknown(403.into(), denied.into(), false),
        ),
        // About another entry, or another person.
        (
            json_response(200, sam(19, false)),
            4,
            "unverified",
            unknown(Value::Null, Value::Null, false),
        ),
        (
            json_response(
                200,
                json!({"Id": 18, "LoginName": alex(), "IsSiteAdmin": false}),
            ),
            4,
            "unverified",
            unknown(Value::Null, Value::Null, false),
        ),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        sites(&harness, vec![site(&json!({}))]).await;
        let all = vec![list(&both), list(&both), listed()];
        answers(&harness, "POST", ADMIN, &target, &body, all).await;
        let known = list(&[entry(6, &alex()), entry(18, SAM)]);
        harness.on(TENANT, &users, known).await;
        harness.on(TENANT, &one_user(18), asked).await;
        let address = format!("{SITE}/_api/web/siteusers/getbyid(18)");
        let done = ResponseTemplate::new(204);
        let flag = json!({"IsSiteAdmin": false});
        change(&harness, "PATCH", TENANT, &address, &flag, done).await;
        let person = "sam@contoso.example";
        let args = [
            "admin", "site", "admin", "remove", SITE, person, "--gone", "--yes", "--json",
        ];
        let run = harness.run(&args).await.expect(exit).json();
        assert_eq!(run["results"]["check"], check, "{run:#}");
        assert_eq!(run["results"]["result"]["removal"], removal, "{run:#}");
        assert_eq!(times(&harness, TENANT, "PATCH", &address).await, 1);
    }
}

/// Whoever takes themselves away is often refused by the site afterwards. That
/// shows that it worked only when the site called them an administrator just
/// before, and only with the one code that means it.
#[tokio::test]
async fn whoever_leaves_a_site_is_gone_when_it_shuts_them_out() {
    let denied = "-2147024891, System.UnauthorizedAccessException";
    let refused = || sharepoint_error(403, denied);
    let me = |login: &str, is: bool| {
        json_response(
            200,
            json!({"Id": 7, "Title": "Alex", "LoginName": login, "Email": "", "IsSiteAdmin": is}),
        )
    };
    let still = |is: bool| list(&[json!({"Id": 7, "LoginName": alex(), "IsSiteAdmin": is})]);
    let accepted = || client_answer(&Value::Null);
    let hint = "expected after you took yourself away";
    for (before, after, exit, check, asked, proof, says) in [
        (
            me(&alex(), true),
            refused(),
            0,
            "verified",
            "shutOut",
            json!("asked"),
            "",
        ),
        // It never answered as to an administrator, so the refusal is no news.
        (
            me(&alex(), false),
            refused(),
            4,
            "unverified",
            "unknown",
            Value::Null,
            hint,
        ),
        (
            refused(),
            refused(),
            4,
            "unverified",
            "unknown",
            Value::Null,
            hint,
        ),
        // About somebody else.
        (
            me(SAM, true),
            refused(),
            4,
            "unverified",
            "unknown",
            Value::Null,
            hint,
        ),
        // Another refusal, such as of a site that was locked in that moment.
        (
            me(&alex(), true),
            sharepoint_error(403, "-2130575247, Microsoft.SharePoint.SPException"),
            4,
            "unverified",
            "unknown",
            Value::Null,
            hint,
        ),
        // The number of the code with another name, and with another status.
        (
            me(&alex(), true),
            sharepoint_error(403, "-2147024891, Microsoft.SharePoint.SPException"),
            4,
            "unverified",
            "unknown",
            Value::Null,
            hint,
        ),
        (
            me(&alex(), true),
            sharepoint_error(404, denied),
            4,
            "unverified",
            "unknown",
            Value::Null,
            hint,
        ),
        // The same code with a demand to sign in again, as Conditional Access
        // makes of administrators too.
        (
            me(&alex(), true),
            refused().insert_header(
                "www-authenticate",
                "Bearer realm=\"\", error=\"insufficient_claims\", claims=\"eyJhIjoxfQ==\"",
            ),
            4,
            "unverified",
            "unknown",
            Value::Null,
            "did not tell",
        ),
        // A site that still answers decides by what it says.
        (
            me(&alex(), true),
            still(false),
            0,
            "verified",
            "without",
            json!("asked"),
            "",
        ),
        (
            me(&alex(), true),
            still(true),
            4,
            "different",
            "there",
            Value::Null,
            "still calls them an administrator",
        ),
    ] {
        for person in ["--me", ALEX] {
            let harness = Harness::signed_in(Access::Admin).await;
            sites(&harness, vec![site(&json!({}))]).await;
            let both = [admin(&alex()), admin(SAM)];
            let all = vec![list(&both), list(&both), list(&both[1..])];
            let target = function("GetSiteAdministrators");
            answers(
                &harness,
                "POST",
                ADMIN,
                &target,
                &json!({"siteId": ID}),
                all,
            )
            .await;
            let current =
                format!("{SITE}/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin");
            harness.on(TENANT, &current, before.clone()).await;
            harness
                .on(TENANT, &at_the_site(&alex()), after.clone())
                .await;
            let unmake: Value = set_site_admin_xml(&address(), &alex(), false).into();
            change(&harness, "POST", ADMIN, XML, &unmake, accepted()).await;
            let args = [
                "admin", "site", "admin", "remove", SITE, person, "--yes", "--json",
            ];
            let run = harness.run(&args).await.expect(exit).json();
            assert_eq!(run["results"]["check"], check, "{run:#}");
            let removal = &run["results"]["result"]["removal"];
            assert_eq!(removal["asked"], asked, "{run:#}");
            assert_eq!(removal["proof"], proof, "{run:#}");
            assert_eq!(removal["listHadTotal"], false);
            assert_eq!(run["results"]["result"]["signedInAccount"], true);
            let hinted = run["outcome"]["reasons"].to_string().contains(hint);
            assert_eq!(hinted, says == hint, "{run:#}");
            assert!(
                run["outcome"]["reasons"].to_string().contains(says),
                "{run:#}"
            );
            assert_eq!(times(&harness, TENANT, "GET", &current).await, 1);
            assert_eq!(times(&harness, ADMIN, "POST", XML).await, 1);
        }
    }

    // A request without a clear answer: being shut out does not say who did it.
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&json!({}))]).await;
    let both = [admin(&alex()), admin(SAM)];
    let all = vec![list(&both), list(&both), list(&both[1..])];
    let target = function("GetSiteAdministrators");
    answers(
        &harness,
        "POST",
        ADMIN,
        &target,
        &json!({"siteId": ID}),
        all,
    )
    .await;
    let current =
        format!("{SITE}/_api/web/currentuser?$select=Id,LoginName,Title,Email,IsSiteAdmin");
    harness.on(TENANT, &current, me(&alex(), true)).await;
    harness.on(TENANT, &at_the_site(&alex()), refused()).await;
    let unmake: Value = set_site_admin_xml(&address(), &alex(), false).into();
    change(
        &harness,
        "POST",
        ADMIN,
        XML,
        &unmake,
        ResponseTemplate::new(503),
    )
    .await;
    let args = [
        "admin", "site", "admin", "remove", SITE, "--me", "--yes", "--json",
    ];
    let run = harness.run(&args).await.expect(4).json();
    assert_eq!(run["results"]["check"], "unverified", "{run:#}");
    assert_eq!(run["results"]["result"]["removal"]["asked"], "shutOut");

    // A dry run asks nothing about the account, because nothing follows.
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&json!({}))]).await;
    let both = list(&[admin(&alex()), admin(SAM)]);
    let target = function("GetSiteAdministrators");
    answers(
        &harness,
        "POST",
        ADMIN,
        &target,
        &json!({"siteId": ID}),
        vec![both],
    )
    .await;
    let args = [
        "admin",
        "site",
        "admin",
        "remove",
        SITE,
        "--me",
        "--dry-run",
    ];
    harness.run(&args).await.expect(0);
    assert!(harness.asked(TENANT).await.is_empty());
}

#[tokio::test]
async fn the_last_administrator_stays_and_me_is_whoever_is_signed_in() {
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&json!({}))]).await;
    let target = function("GetSiteAdministrators");
    let all = vec![list(&[admin(&alex())]), list(&[admin(SAM)])];
    answers(
        &harness,
        "POST",
        ADMIN,
        &target,
        &json!({"siteId": ID}),
        all,
    )
    .await;
    let run = harness
        .run(&["admin", "site", "admin", "remove", SITE, "--me", "--yes"])
        .await
        .expect(1);
    assert!(run.stderr().contains("only administrator"));
    let args = [
        "admin",
        "site",
        "admin",
        "add",
        SITE,
        "--me",
        "--dry-run",
        "--json",
    ];
    let plan = harness.run(&args).await.expect(0).json()["results"]["plan"].clone();
    assert!(plan["body"].as_str().unwrap().contains(&alex()));
    let effects = plan["effects"].to_string();
    let undo = format!("spo admin site admin remove {} '{}'", address(), alex());
    assert!(effects.contains(&undo), "{effects}");
}

/// What everybody can feel needs more than `y` or `--yes`.
#[tokio::test]
async fn what_affects_a_whole_site_needs_its_address_or_the_digest() {
    let args = ["admin", "site", "set", SITE, "--lock", "read-only"];
    let target = format!("/_api/SPO.Tenant/sites('{ID}')");
    let locked = || site(&json!({"LockState": "ReadOnly"}));
    let ready = async || {
        let harness = Harness::signed_in(Access::Admin).await;
        let body = json!({"LockState": "ReadOnly"});
        let done = ResponseTemplate::new(204);
        change(&harness, "PATCH", ADMIN, &target, &body, done).await;
        harness
    };

    let harness = ready().await;
    sites(&harness, vec![site(&json!({}))]).await;
    let run = harness
        .run(&[&args[..], &["--yes", "--json"]].concat())
        .await
        .expect(3);
    assert_eq!(run.json()["error"]["code"], "DigestRequired");
    for typed in ["y", "yes", "/sites/finance", ""] {
        let input = Arc::new(ScriptedInput::new(&[typed]));
        let run = harness
            .run_with(&args, |env, _| {
                env.input = input;
                env.stdin_is_terminal = true;
                env.stderr_is_terminal = true;
            })
            .await
            .expect(3);
        assert!(run
            .stderr()
            .contains(&format!("Type {} to apply", address())));
    }
    assert_eq!(times(&harness, ADMIN, "PATCH", &target).await, 0);

    // The address, or the digest with --yes. The site is read for the plan,
    // again before the request, and after it.
    let known = digest(&harness, &args).await;
    for typed in [true, false] {
        let harness = ready().await;
        let now = || site(&json!({}));
        sites(&harness, vec![now(), now(), locked()]).await;
        let input = Arc::new(ScriptedInput::new(&[address().as_str()]));
        let with = ["--yes", "--expect-digest", known.as_str()];
        let all = if typed {
            args.to_vec()
        } else {
            [&args[..], &with].concat()
        };
        harness
            .run_with(&all, |env, _| {
                env.input = input;
                env.stdin_is_terminal = typed;
                env.stderr_is_terminal = typed;
            })
            .await
            .expect(0);
        assert_eq!(times(&harness, ADMIN, "PATCH", &target).await, 1);
    }

    // Somebody changed it between the plan and the request.
    let harness = ready().await;
    let moved = site(&json!({"LockState": "NoAccess"}));
    sites(&harness, vec![site(&json!({})), moved]).await;
    let with = ["--yes", "--expect-digest", known.as_str()];
    let run = harness.run(&[&args[..], &with].concat()).await.expect(1);
    assert!(run.stderr().contains("changed since the plan"));
    assert_eq!(times(&harness, ADMIN, "PATCH", &target).await, 0);
}

#[tokio::test]
async fn a_busy_site_is_waited_for_and_an_ignored_limit_is_reported() {
    let args = ["admin", "site", "set", SITE, "--storage-limit-mb", "2048"];
    let harness = Harness::signed_in(Access::Admin).await;
    let busy = || site(&json!({"Status": "Updating"}));
    let all = vec![busy(), busy(), site(&json!({}))];
    sites(&harness, all).await;
    let known = digest(&harness, &args).await;
    // As text, because SharePoint refuses a number there.
    let body = json!({"StorageMaximumLevel": "2048"});
    let target = format!("/_api/SPO.Tenant/sites('{ID}')");
    let done = ResponseTemplate::new(204);
    change(&harness, "PATCH", ADMIN, &target, &body, done).await;
    let with = ["--yes", "--json", "--expect-digest", known.as_str()];
    let run = harness.run(&[&args[..], &with].concat()).await.expect(4);
    assert_eq!(run.json()["results"]["check"], "different");
    assert!(run.stdout().contains("isSitesStorageLimitAutomatic"));

    let same = ["admin", "site", "set", SITE, "--sharing", "guests", "--yes"];
    let run = harness.run(&same).await.expect(1);
    assert!(run.stderr().contains("already"));
}

/// A site with these settings for sharing links: the default link type and
/// permission, whether a link to existing access comes first, and whether
/// links for the organisation are disabled, as SharePoint numbers them.
fn shares(kind: i64, permission: i64, existing: bool, links: i64) -> Value {
    json!({
        "DefaultSharingLinkType": kind, "DefaultLinkPermission": permission,
        "DefaultLinkToExistingAccess": existing, "DisableCompanyWideSharingLinks": links,
        "DefaultShareLinkScope": -1, "DefaultShareLinkRole": 0, "DefaultMainLinkScope": 1,
    })
}

/// Sets something about sharing links: the plan of a dry run, then the
/// request with the digest, against a site that reads `before`, `before`
/// again and then `after`. Gives the plan and the run.
async fn set_links(
    options: &[&str],
    before: &Value,
    body: &Value,
    answer: ResponseTemplate,
    after: Option<&Value>,
    code: i32,
) -> (Value, Run) {
    let args = [&["admin", "site", "set", SITE][..], options].concat();
    let asked = Harness::signed_in(Access::Admin).await;
    sites(&asked, vec![site(before)]).await;
    let run = asked
        .run(&[&args[..], &["--dry-run", "--json"]].concat())
        .await
        .expect(0);
    let plan = run.json()["results"]["plan"].clone();
    let target = format!("/_api/SPO.Tenant/sites('{ID}')");
    assert_eq!(times(&asked, ADMIN, "PATCH", &target).await, 0);

    let harness = Harness::signed_in(Access::Admin).await;
    let then = match after {
        Some(after) => site(after),
        None => sharepoint_error(500, "-1, System.Exception"),
    };
    // Read once by the run that is refused, then for the plan, before the
    // request and after it.
    let now = || site(before);
    sites(&harness, vec![now(), now(), now(), then]).await;
    change(&harness, "PATCH", ADMIN, &target, body, answer).await;
    // Without the digest nothing is sent.
    let refused = harness
        .run(&[&args[..], &["--yes", "--json"]].concat())
        .await
        .expect(3);
    assert_eq!(refused.json()["error"]["code"], "DigestRequired");
    assert_eq!(times(&harness, ADMIN, "PATCH", &target).await, 0);
    let known = plan["digest"].as_str().unwrap();
    let with = ["--yes", "--json", "--expect-digest", known];
    let run = harness.run(&[&args[..], &with].concat()).await.expect(code);
    assert_eq!(times(&harness, ADMIN, "PATCH", &target).await, 1);
    (plan, run)
}

fn lines(plan: &Value, key: &str) -> String {
    let all = plan[key].as_array().unwrap();
    let all: Vec<&str> = all.iter().map(|one| one.as_str().unwrap()).collect();
    all.join("\n")
}

const TENANTS: &str = "0 (None: the default of the organisation)";

/// What the run says the site has afterwards for a setting for sharing links.
fn after<'a>(run: &'a Value, name: &str) -> &'a Value {
    &run["results"]["result"]["after"]["sharingDefaults"][name]
}

#[tokio::test]
async fn the_default_link_type_of_a_site_is_set_and_read_back() {
    let done = || ResponseTemplate::new(204);
    let name = "defaultSharingLinkType";
    for (word, number, named, warning) in [
        (
            "people",
            1,
            "1 (Direct: specific people)",
            "for the people that they name by default",
        ),
        (
            "organization",
            2,
            "2 (Internal: the organisation)",
            "for anyone signed in to your organisation who has the link by default",
        ),
        (
            "anyone",
            3,
            "3 (AnonymousAccess: anyone with the link)",
            "for anyone who has the link, without signing in",
        ),
    ] {
        let options = ["--default-link-type", word];
        let body = json!({"DefaultSharingLinkType": number});
        let then = shares(number, 0, false, 2);
        let before = shares(0, 0, false, 2);
        let (plan, run) = set_links(&options, &before, &body, done(), Some(&then), 0).await;
        let effects = lines(&plan, "effects");
        let change = format!("{name}: {TENANTS} -> {named}");
        assert!(effects.contains(&change), "{effects}");
        assert!(effects.contains("for everybody who uses it"), "{effects}");
        assert!(effects.contains("offered first when they share"));
        // The newer setting, which is not changed, with what the site has.
        assert!(effects.contains("DefaultShareLinkScope, which spo does not set. The site has -1"));
        let undo = format!(
            "To undo it: spo admin site set {} --default-link-type none",
            address()
        );
        assert!(effects.contains(&undo), "{effects}");
        let warnings = lines(&plan, "warnings");
        assert!(warnings.contains(warning), "{warnings}");
        // The site allows no links for anyone, and the plan says so.
        assert_eq!(
            warnings.contains("will not allow links for anyone"),
            word == "anyone"
        );
        assert_eq!(plan["typeToApprove"], address());
        let run = run.json();
        assert_eq!(run["results"]["check"], "verified");
        let had = &run["results"]["result"]["before"]["sharingDefaults"];
        assert_eq!(had[name], 0);
        assert_eq!(*after(&run, name), number);
        assert_eq!(*after(&run, "defaultShareLinkScope"), -1);
    }

    // Back to what the tenant has set, from a number that has no name here.
    let before = shares(7, 0, true, 2);
    let body = json!({"DefaultSharingLinkType": 0});
    let options = ["--default-link-type", "none"];
    let then = shares(0, 0, true, 2);
    let (plan, _) = set_links(&options, &before, &body, done(), Some(&then), 0).await;
    let effects = lines(&plan, "effects");
    let change = format!("7 (number as SharePoint sent it) -> {TENANTS}");
    assert!(effects.contains(&change), "{effects}");
    assert!(effects.contains("To undo it: in the SharePoint admin center"));
    let warnings = lines(&plan, "warnings");
    // One thing is said about what comes first: not the new default.
    assert!(!warnings.contains("of the kind that the tenant has set"));
    assert!(
        warnings.contains("so the new default link type is not what they are offered first"),
        "{warnings}"
    );

    // SharePoint accepted it and still shows the old value.
    let before = shares(0, 0, false, 2);
    let body = json!({"DefaultSharingLinkType": 2});
    let options = ["--default-link-type", "organization"];
    let (_, run) = set_links(&options, &before, &body, done(), Some(&before), 4).await;
    assert_eq!(run.json()["results"]["check"], "different");
    let still = format!("{name} is {TENANTS}");
    assert!(run.stdout().contains(&still), "{}", run.stdout());
    assert!(run.stdout().contains("before you run the command again"));
    assert_eq!(*after(&run.json(), name), 0);

    // It could not be read afterwards.
    let (_, run) = set_links(&options, &before, &body, done(), None, 4).await;
    let run = run.json();
    assert_eq!(run["results"]["check"], "unverified");
    assert_eq!(run["results"]["result"]["after"], Value::Null);
}

#[tokio::test]
async fn the_default_link_permission_of_a_site_is_set_and_read_back() {
    let done = || ResponseTemplate::new(204);
    let name = "defaultLinkPermission";
    let before = shares(0, 0, false, 2);
    for (word, number, named, warning) in [
        (
            "view",
            1,
            "1 (View)",
            "new links will let people read by default",
        ),
        (
            "edit",
            2,
            "2 (Edit)",
            "new links will let people change things by default",
        ),
    ] {
        let options = ["--default-link-permission", word];
        let body = json!({"DefaultLinkPermission": number});
        let then = shares(0, number, false, 2);
        let (plan, run) = set_links(&options, &before, &body, done(), Some(&then), 0).await;
        let effects = lines(&plan, "effects");
        let change = format!("{name}: {TENANTS} -> {named}");
        assert!(effects.contains(&change), "{effects}");
        assert!(effects.contains("DefaultShareLinkRole, which spo does not set. The site has 0"));
        assert!(effects.contains("--default-link-permission none"));
        assert!(lines(&plan, "warnings").contains(warning));
        let run = run.json();
        assert_eq!(run["results"]["check"], "verified");
        assert_eq!(*after(&run, name), number);
    }

    let body = json!({"DefaultLinkPermission": 0});
    let options = ["--default-link-permission", "none"];
    let had = shares(0, 2, false, 2);
    let (plan, _) = set_links(&options, &had, &body, done(), Some(&before), 0).await;
    let change = format!("{name}: 2 (Edit) -> {TENANTS}");
    assert!(lines(&plan, "effects").contains(&change));
    assert!(lines(&plan, "effects").contains("--default-link-permission edit"));
    assert!(lines(&plan, "warnings").contains("what the tenant has set"));

    let body = json!({"DefaultLinkPermission": 1});
    let options = ["--default-link-permission", "view"];
    let (_, run) = set_links(&options, &before, &body, done(), Some(&before), 4).await;
    assert_eq!(run.json()["results"]["check"], "different");
    assert!(run.stdout().contains(&format!("{name} is {TENANTS}")));
    let (_, run) = set_links(&options, &before, &body, done(), None, 4).await;
    assert_eq!(run.json()["results"]["check"], "unverified");
}

#[tokio::test]
async fn a_link_to_existing_access_is_put_first_or_not() {
    let done = || ResponseTemplate::new(204);
    let name = "defaultLinkToExistingAccess";
    let off = shares(2, 0, false, 2);
    let on = shares(2, 0, true, 2);
    let options = ["--default-link-existing-access", "on"];
    let body = json!({"DefaultLinkToExistingAccess": true});
    let (plan, run) = set_links(&options, &off, &body, done(), Some(&on), 0).await;
    let effects = lines(&plan, "effects");
    let change = format!("{name}: false (off) -> true (on)");
    assert!(effects.contains(&change), "{effects}");
    assert!(effects.contains("--default-link-existing-access off"));
    let warnings = lines(&plan, "warnings");
    assert!(warnings.contains("which gives nobody access"), "{warnings}");
    assert!(warnings.contains("before the default link type"));
    let run = run.json();
    assert_eq!(run["results"]["check"], "verified");
    assert_eq!(*after(&run, name), true);

    let options = ["--default-link-existing-access", "off"];
    let body = json!({"DefaultLinkToExistingAccess": false});
    let (plan, _) = set_links(&options, &on, &body, done(), Some(&off), 0).await;
    assert!(lines(&plan, "effects").contains("true (on) -> false (off)"));
    assert!(lines(&plan, "effects").contains("--default-link-existing-access on"));
    let warnings = lines(&plan, "warnings");
    assert!(warnings.contains("will no longer be offered first a link for those who have access"));
    // And what they get in its place: the type that the site has.
    assert!(
        warnings.contains("anyone signed in to your organisation"),
        "{warnings}"
    );

    let (_, run) = set_links(&options, &on, &body, done(), Some(&on), 4).await;
    assert_eq!(run.json()["results"]["check"], "different");
    assert!(run.stdout().contains(&format!("{name} is true (on)")));
    let (_, run) = set_links(&options, &on, &body, done(), None, 4).await;
    assert_eq!(run.json()["results"]["check"], "unverified");
}

#[tokio::test]
async fn links_for_the_organisation_are_disabled_or_enabled_in_a_site() {
    let done = || ResponseTemplate::new(204);
    let name = "disableCompanyWideSharingLinks";
    let enabled = shares(0, 0, false, 2);
    let disabled = shares(0, 0, false, 1);
    let options = ["--company-wide-links", "disabled"];
    let body = json!({"DisableCompanyWideSharingLinks": 1});
    let (plan, run) = set_links(&options, &enabled, &body, done(), Some(&disabled), 0).await;
    let effects = lines(&plan, "effects");
    let change = format!("{name}: 2 (NotDisabled) -> 1 (Disabled)");
    assert!(effects.contains(&change), "{effects}");
    assert!(effects.contains("--company-wide-links enabled"));
    // Not a default, so nothing is said about what is offered first.
    assert!(!effects.contains("offered first"));
    let warnings = lines(&plan, "warnings");
    assert!(warnings.contains("can no longer make links for everybody in the organisation"));
    assert!(warnings.contains("at most 50"));
    assert!(warnings.contains("were seen to stop working within a minute"));
    assert!(warnings.contains("Whether they work again once this is undone is not known"));
    let run = run.json();
    assert_eq!(run["results"]["check"], "verified");
    assert_eq!(*after(&run, name), 1);

    let options = ["--company-wide-links", "enabled"];
    let body = json!({"DisableCompanyWideSharingLinks": 2});
    let (plan, _) = set_links(&options, &disabled, &body, done(), Some(&enabled), 0).await;
    assert!(lines(&plan, "effects").contains("1 (Disabled) -> 2 (NotDisabled)"));
    assert!(lines(&plan, "effects").contains("--company-wide-links disabled"));
    let warnings = lines(&plan, "warnings");
    assert!(
        warnings.contains("will no longer forbid links"),
        "{warnings}"
    );
    assert!(warnings.contains("does not promise that people can make them"));

    // A site that has 0 cannot be given 0 again.
    let unset = shares(0, 0, false, 0);
    let options = ["--company-wide-links", "disabled"];
    let body = json!({"DisableCompanyWideSharingLinks": 1});
    let (plan, run) = set_links(&options, &unset, &body, done(), Some(&unset), 4).await;
    let effects = lines(&plan, "effects");
    let change = format!("{name}: 0 (Unknown) -> 1 (Disabled)");
    assert!(effects.contains(&change), "{effects}");
    // 0 is not known to be the same as 2, so no command is offered for it.
    assert!(effects.contains("To undo it: not possible."), "{effects}");
    assert!(!effects.contains("--company-wide-links"), "{effects}");
    assert!(lines(&plan, "warnings").contains("this cannot be undone with spo"));
    assert_eq!(run.json()["results"]["check"], "different");
    assert!(run.stdout().contains(&format!("{name} is 0 (Unknown)")));
    let (_, run) = set_links(&options, &unset, &body, done(), None, 4).await;
    assert_eq!(run.json()["results"]["check"], "unverified");

    // From 0 to enabled, the way back is not the same command; and beside
    // another change, the rest of the way back is still given.
    let options = ["--company-wide-links", "enabled"];
    let body = json!({"DisableCompanyWideSharingLinks": 2});
    let (plan, _) = set_links(&options, &unset, &body, done(), Some(&enabled), 0).await;
    let effects = lines(&plan, "effects");
    assert!(
        effects.contains("0 (Unknown) -> 2 (NotDisabled)"),
        "{effects}"
    );
    assert!(effects.contains("To undo it: not possible."), "{effects}");
    assert!(!effects.contains("--company-wide-links"), "{effects}");
    let options = [
        "--company-wide-links",
        "enabled",
        "--default-link-permission",
        "view",
    ];
    let body = json!({"DisableCompanyWideSharingLinks": 2, "DefaultLinkPermission": 1});
    let then = shares(0, 1, false, 2);
    let (plan, _) = set_links(&options, &unset, &body, done(), Some(&then), 0).await;
    let effects = lines(&plan, "effects");
    let undo = format!(
        "To undo it: spo admin site set {} --default-link-permission none. \
         disableCompanyWideSharingLinks cannot be put back to 0 (Unknown)",
        address()
    );
    assert!(effects.contains(&undo), "{effects}");
    assert!(!effects.contains("--company-wide-links"), "{effects}");
}

/// A request that SharePoint accepted, and a site that then does not say
/// what it has, or says it in a form that cannot be read: that is not known,
/// and it is not called different.
#[tokio::test]
async fn a_setting_that_is_not_read_back_is_unverified() {
    let before = shares(0, 0, false, 2);
    let options = [
        "--default-link-type",
        "organization",
        "--default-link-existing-access",
        "on",
    ];
    let body = json!({"DefaultSharingLinkType": 2, "DefaultLinkToExistingAccess": true});
    let mut left_out = shares(2, 0, true, 2);
    left_out
        .as_object_mut()
        .unwrap()
        .remove("DefaultSharingLinkType");
    let mut null = shares(2, 0, true, 2);
    null["DefaultLinkToExistingAccess"] = Value::Null;
    let mut odd = shares(2, 0, true, 2);
    odd["DefaultSharingLinkType"] = "Internal".into();
    for (then, name) in [
        (left_out, "defaultSharingLinkType"),
        (null, "defaultLinkToExistingAccess"),
        (odd, "defaultSharingLinkType"),
    ] {
        let done = ResponseTemplate::new(204);
        let (_, run) = set_links(&options, &before, &body, done, Some(&then), 4).await;
        let results = &run.json()["results"];
        assert_eq!(results["check"], "unverified", "{name}");
        let said = run.stdout();
        let reason = format!("did not say afterwards what the site has for {name}");
        assert!(said.contains(&reason), "{said}");
        assert!(!said.contains("is nothing"), "{said}");
        assert!(!said.contains("run the command again"), "{said}");
    }
    // One came back as before and the other not at all: both are said.
    let mut half = shares(0, 0, true, 2);
    half.as_object_mut()
        .unwrap()
        .remove("DefaultLinkToExistingAccess");
    let done = ResponseTemplate::new(204);
    let (_, run) = set_links(&options, &before, &body, done, Some(&half), 4).await;
    assert_eq!(run.json()["results"]["check"], "unverified");
    let said = run.stdout();
    assert!(
        said.contains("the site has for defaultLinkToExistingAccess"),
        "{said}"
    );
    assert!(
        said.contains(&format!("defaultSharingLinkType is {TENANTS}")),
        "{said}"
    );
}

/// A contradiction between the settings is named whichever option the
/// request has: here it only takes away the link to existing access.
#[tokio::test]
async fn a_default_that_the_site_does_not_allow_is_named_whatever_is_changed() {
    let off = [
        "--default-link-existing-access",
        "off",
        "--dry-run",
        "--json",
    ];
    let args = [&["admin", "site", "set", SITE][..], &off].concat();
    // Anyone is the default, and the site shares with guests only.
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&shares(3, 0, true, 2))]).await;
    let run = harness.run(&args).await.expect(0);
    let warnings = lines(&run.json()["results"]["plan"], "warnings");
    assert!(
        warnings.contains("will not allow links for anyone"),
        "{warnings}"
    );
    assert!(warnings.contains("What SharePoint offers first then is not known"));
    // The organisation is the default, and the site forbids such links.
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&shares(2, 0, true, 1))]).await;
    let run = harness.run(&args).await.expect(0);
    let warnings = lines(&run.json()["results"]["plan"], "warnings");
    assert!(warnings.contains("will forbid such links"), "{warnings}");
    // Without a contradiction there is no such warning.
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&shares(2, 0, true, 2))]).await;
    let run = harness.run(&args).await.expect(0);
    let warnings = lines(&run.json()["results"]["plan"], "warnings");
    assert!(!warnings.contains("is not known"), "{warnings}");
}

/// A setting that was named and is so already is not sent, and so it is not
/// judged afterwards either.
#[tokio::test]
async fn only_what_was_sent_is_judged_afterwards() {
    let options = [
        "--default-link-type",
        "organization",
        "--default-link-permission",
        "view",
    ];
    let before = shares(0, 1, false, 2);
    let body = json!({"DefaultSharingLinkType": 2});
    // Somebody else changed the permission meanwhile.
    let then = shares(2, 2, false, 2);
    let done = ResponseTemplate::new(204);
    let (_, run) = set_links(&options, &before, &body, done, Some(&then), 0).await;
    assert_eq!(run.json()["results"]["check"], "verified");
}

/// The plan stands on more than what it changes: on every setting for
/// sharing links and on what the site may share. If one of them is another
/// when the request would go, nothing is sent.
#[tokio::test]
async fn a_plan_made_before_another_setting_changed_is_refused() {
    let args = [
        "admin",
        "site",
        "set",
        SITE,
        "--default-link-type",
        "anyone",
    ];
    let before = shares(0, 0, false, 2);
    let target = format!("/_api/SPO.Tenant/sites('{ID}')");
    let mut shut = before.clone();
    shut["SharingCapability"] = 0.into();
    let mut newer = before.clone();
    newer["DefaultShareLinkScope"] = 1.into();
    // What the site may share, as a number in text: read in one way for the
    // warning and for the approval.
    let mut text = before.clone();
    text["SharingCapability"] = "2".into();
    let mut text_shut = before.clone();
    text_shut["SharingCapability"] = "0".into();
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&text), site(&text), site(&text_shut)]).await;
    let run = harness
        .run(&[&args[..], &["--dry-run", "--json"]].concat())
        .await
        .expect(0);
    let plan = run.json()["results"]["plan"].clone();
    let warnings = lines(&plan, "warnings");
    assert!(
        warnings.contains("the tenant has to allow links for anyone"),
        "{warnings}"
    );
    let with = ["--yes", "--expect-digest", plan["digest"].as_str().unwrap()];
    let run = harness.run(&[&args[..], &with].concat()).await.expect(1);
    assert!(run.stderr().contains("changed since the plan"));
    assert_eq!(times(&harness, ADMIN, "PATCH", &target).await, 0);
    // And the plan of the site as it is then says the other thing.
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&text_shut)]).await;
    let run = harness
        .run(&[&args[..], &["--dry-run", "--json"]].concat())
        .await
        .expect(0);
    let warnings = lines(&run.json()["results"]["plan"], "warnings");
    assert!(
        warnings.contains("will not allow links for anyone"),
        "{warnings}"
    );

    for moved in [
        shares(0, 0, true, 2),
        shares(0, 0, false, 1),
        shares(0, 2, false, 2),
        shut,
        newer,
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        sites(&harness, vec![site(&before), site(&before), site(&moved)]).await;
        let known = digest(&harness, &args).await;
        let with = ["--yes", "--expect-digest", known.as_str()];
        let run = harness.run(&[&args[..], &with].concat()).await.expect(1);
        assert!(run.stderr().contains("changed since the plan"));
        assert_eq!(times(&harness, ADMIN, "PATCH", &target).await, 0);
    }
}

/// Several at once go in one request, and only what would change is sent.
#[tokio::test]
async fn settings_for_sharing_links_go_together_and_one_that_is_so_is_left_out() {
    let options = [
        "--default-link-type",
        "organization",
        "--default-link-permission",
        "view",
        "--company-wide-links",
        "enabled",
        "--sharing",
        "nobody",
    ];
    let before = shares(0, 1, false, 1);
    // SharePoint took the type and not yet the rest.
    let mut then = shares(2, 1, false, 1);
    then["SharingCapability"] = 0.into();
    let body = json!({
        "SharingCapability": 0, "DefaultSharingLinkType": 2, "DisableCompanyWideSharingLinks": 2,
    });
    let done = ResponseTemplate::new(204);
    let (plan, run) = set_links(&options, &before, &body, done, Some(&then), 4).await;
    let effects = lines(&plan, "effects");
    assert!(!effects.contains("defaultLinkPermission"), "{effects}");
    let undo = format!(
        "To undo it: spo admin site set {} --sharing guests --default-link-type none \
         --company-wide-links disabled",
        address()
    );
    assert!(effects.contains(&undo), "{effects}");
    // Links for the organisation are no longer forbidden, by the same request.
    assert!(!lines(&plan, "warnings").contains("will forbid such links"));
    let results = &run.json()["results"];
    assert_eq!(results["check"], "different");
    let said = run.stdout();
    assert!(
        said.contains("disableCompanyWideSharingLinks is 1 (Disabled)"),
        "{said}"
    );
    assert!(!said.contains("defaultSharingLinkType is"), "{said}");
    assert_eq!(results["result"]["after"]["sharing"], "nobody outside");

    // The table has what was asked about, with the numbers.
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&before), site(&before), site(&then)]).await;
    let target = format!("/_api/SPO.Tenant/sites('{ID}')");
    let done = ResponseTemplate::new(204);
    change(&harness, "PATCH", ADMIN, &target, &body, done).await;
    let args = [&["admin", "site", "set", SITE][..], &options].concat();
    let known = plan["digest"].as_str().unwrap();
    let with = ["--yes", "--expect-digest", known];
    let run = harness.run(&[&args[..], &with].concat()).await.expect(4);
    let said = run.stdout();
    assert!(said.contains("2 (Internal: the organisation)"), "{said}");
    assert!(said.contains("Organisation links disabled"), "{said}");

    // A site that allows links for anyone, by the same request or already.
    let mut open = shares(0, 0, false, 2);
    for sharing in [1, 2] {
        open["SharingCapability"] = sharing.into();
        let harness = Harness::signed_in(Access::Admin).await;
        sites(&harness, vec![site(&open)]).await;
        let both = ["--default-link-type", "anyone", "--sharing", "anyone"];
        let dry = ["--dry-run", "--json"];
        let args = [&["admin", "site", "set", SITE][..], &both, &dry].concat();
        let run = harness.run(&args).await.expect(0);
        let warnings = lines(&run.json()["results"]["plan"], "warnings");
        assert!(
            warnings.contains("the tenant has to allow links for anyone"),
            "{warnings}"
        );
        assert!(!warnings.contains("will not allow links for anyone"));
    }
    // What the site may share did not come: that is not known, and it is not
    // taken for "no links for anyone".
    open["SharingCapability"] = Value::Null;
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&open)]).await;
    let dry = ["--default-link-type", "anyone", "--dry-run", "--json"];
    let args = [&["admin", "site", "set", SITE][..], &dry].concat();
    let run = harness.run(&args).await.expect(0);
    let warnings = lines(&run.json()["results"]["plan"], "warnings");
    assert!(
        warnings.contains("whether the site allows links for anyone is not known"),
        "{warnings}"
    );
    assert!(!warnings.contains("will not allow links for anyone"));

    // The default is the organisation, where such links cannot be made.
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&before)]).await;
    let kind = ["--default-link-type", "organization", "--dry-run", "--json"];
    let args = [&["admin", "site", "set", SITE][..], &kind].concat();
    let run = harness.run(&args).await.expect(0);
    let warnings = lines(&run.json()["results"]["plan"], "warnings");
    assert!(warnings.contains("will forbid such links"), "{warnings}");
    // The same when one request sets both, and when it only forbids them
    // where they are the default already.
    for (options, site_now) in [
        (
            &[
                "--default-link-type",
                "organization",
                "--company-wide-links",
                "disabled",
            ][..],
            shares(0, 0, false, 2),
        ),
        (
            &["--company-wide-links", "disabled"][..],
            shares(2, 0, false, 2),
        ),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        sites(&harness, vec![site(&site_now)]).await;
        let dry = ["--dry-run", "--json"];
        let args = [&["admin", "site", "set", SITE][..], options, &dry].concat();
        let run = harness.run(&args).await.expect(0);
        let warnings = lines(&run.json()["results"]["plan"], "warnings");
        assert!(warnings.contains("will forbid such links"), "{warnings}");
    }
    // A new type beside a link to existing access, in one request: one thing
    // is said about what comes first.
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&shares(0, 0, false, 2))]).await;
    let both = [
        "--default-link-type",
        "people",
        "--default-link-existing-access",
        "on",
        "--dry-run",
        "--json",
    ];
    let args = [&["admin", "site", "set", SITE][..], &both].concat();
    let run = harness.run(&args).await.expect(0);
    let warnings = lines(&run.json()["results"]["plan"], "warnings");
    assert!(
        warnings.contains("not what they are offered first"),
        "{warnings}"
    );
    assert!(
        !warnings.contains("for the people that they name by default"),
        "{warnings}"
    );

    // Nothing to do, and a site that does not say what it has.
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&before)]).await;
    let same = [
        "admin",
        "site",
        "set",
        SITE,
        "--default-link-permission",
        "view",
    ];
    let run = harness
        .run(&[&same[..], &["--yes"]].concat())
        .await
        .expect(1);
    assert!(run.stderr().contains("already"));
    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&json!({}))]).await;
    let run = harness
        .run(&[&same[..], &["--dry-run"]].concat())
        .await
        .expect(1);
    assert!(run
        .stderr()
        .contains("did not say what the site has now for defaultLinkPermission"));
}

#[tokio::test]
async fn a_new_site_is_the_one_that_was_made() {
    let made = |id: &str, status: u32| {
        json_response(
            200,
            json!({"SiteId": id, "SiteStatus": status, "SiteUrl": address()}),
        )
    };
    let there = || site(&json!({}));
    let empty = || vec![in_bin(&[])];
    for (answer, before, after, bin_has, exit, check) in [
        (
            made(ID, 2),
            no_site(),
            vec![no_site(), there()],
            empty(),
            0,
            "verified",
        ),
        // SharePoint gives the site that is there if the address is taken.
        (
            made(GROUP, 2),
            no_site(),
            vec![there()],
            empty(),
            4,
            "different",
        ),
        // Somebody else's, in another language, or never ready.
        (
            made(ID, 2),
            no_site(),
            vec![site(&json!({"OwnerLoginName": SAM}))],
            empty(),
            4,
            "different",
        ),
        (
            made(ID, 2),
            no_site(),
            vec![site(&json!({"Lcid": "1031"}))],
            empty(),
            4,
            "different",
        ),
        (
            made(ID, 2),
            no_site(),
            vec![site(&json!({"Status": "Creating"}))],
            empty(),
            4,
            "different",
        ),
        (
            made("", 3),
            no_site(),
            vec![no_site()],
            empty(),
            4,
            "different",
        ),
        (
            ResponseTemplate::new(500),
            no_site(),
            vec![there()],
            empty(),
            4,
            "unverified",
        ),
        (
            made(ID, 2),
            there(),
            vec![there()],
            empty(),
            1,
            "AlreadyExists",
        ),
        (
            made(ID, 2),
            no_site(),
            vec![no_site()],
            vec![in_bin(&[deleted(ID)])],
            1,
            "",
        ),
        // Whether it is taken could not be told.
        (
            made(ID, 2),
            sharepoint_error(403, "-1, X"),
            vec![there()],
            empty(),
            1,
            "AccessDenied",
        ),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        let sent = usize::from(exit != 1);
        if exit == 1 {
            sites(&harness, vec![before]).await;
        } else {
            sites(&harness, [vec![before, no_site()], after].concat()).await;
        }
        bin(&harness, bin_has).await;
        let body = json!({"request": {
            "Title": "Finance", "Url": address(), "Lcid": 1033, "ShareByEmailEnabled": false,
            "WebTemplate": "STS#3", "Owner": ALEX}});
        let target = "/_api/SPSiteManager/create";
        change(&harness, "POST", TENANT, target, &body, answer).await;
        let args = [
            "admin",
            "site",
            "create",
            SITE,
            "--title",
            "Finance",
            "--template",
            "team",
            "--yes",
            "--json",
        ];
        let run = harness.run(&args).await.expect(exit).json();
        if exit != 1 {
            assert_eq!(run["results"]["check"], check, "{run:#}");
        } else if !check.is_empty() {
            assert_eq!(run["error"]["code"], check);
        }
        assert_eq!(times(&harness, TENANT, "POST", target).await, sent);
    }
    for path in ["/", "/finance", "/sites/a/b"] {
        let harness = Harness::signed_in(Access::Admin).await;
        let args = ["admin", "site", "create", path, "--title", "x", "--yes"];
        harness.run(&args).await.expect(1);
    }
}

#[tokio::test]
async fn only_a_plain_site_is_deleted_and_it_has_to_be_among_the_deleted_ones() {
    let args = ["admin", "site", "delete", SITE];
    for (property, value) in [
        ("GroupId", json!(GROUP)),
        ("IsTeamsConnected", json!(true)),
        ("IsTeamsChannelConnected", json!(true)),
        ("IsHubSite", json!(true)),
        ("LockState", json!("ReadOnly")),
        // Not said clearly.
        ("GroupId", json!(7)),
        ("GroupId", Value::Null),
        ("IsHubSite", Value::Null),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        sites(&harness, vec![site(&json!({ property: value }))]).await;
        let run = harness.run(&[&args[..], &["--dry-run"]].concat()).await;
        assert!(run.expect(1).stderr().contains("nothing was sent"));
    }

    let harness = Harness::signed_in(Access::Admin).await;
    sites(&harness, vec![site(&json!({}))]).await;
    let known = digest(&harness, &args).await;
    for (after, bin_has, exit, check) in [
        (no_site(), deleted(ID), 0, "verified"),
        (no_site(), deleted(GROUP), 4, "different"),
        (site(&json!({})), deleted(ID), 4, "different"),
        (sharepoint_error(403, "-1, X"), deleted(ID), 4, "unverified"),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        let now = || site(&json!({}));
        sites(&harness, vec![now(), now(), after]).await;
        bin(&harness, vec![in_bin(&[bin_has])]).await;
        let done = json_response(200, json!({"IsComplete": true, "HasTimedout": false}));
        let target = function("RemoveSite");
        let body = json!({"siteUrl": address()});
        change(&harness, "POST", ADMIN, &target, &body, done).await;
        let with = ["--yes", "--json", "--expect-digest", known.as_str()];
        let run = harness.run(&[&args[..], &with].concat()).await;
        let run = run.expect(exit).json();
        assert_eq!(run["results"]["check"], check, "{run:#}");
        assert_eq!(run["results"]["result"]["group"]["state"], "none");
        assert_eq!(times(&harness, ADMIN, "POST", &target).await, 1);
    }
}

#[tokio::test]
async fn a_restore_brings_back_the_site_that_was_deleted() {
    for (back, exit, check) in [
        (site(&json!({})), 0, "verified"),
        (site(&json!({"SiteId": GROUP})), 4, "different"),
        (site(&json!({"Status": "Updating"})), 4, "different"),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        sites(&harness, vec![no_site(), no_site(), no_site(), back]).await;
        bin(&harness, vec![in_bin(&[deleted(ID)])]).await;
        let target = function("RestoreDeletedSite");
        let body = json!({"siteUrl": address()});
        let begun = json_response(200, json!({"IsComplete": false, "HasTimedout": false}));
        change(&harness, "POST", ADMIN, &target, &body, begun).await;
        let args = ["admin", "deleted-site", "restore", SITE, "--yes", "--json"];
        let run = harness.run(&args).await.expect(exit).json();
        assert_eq!(run["results"]["check"], check, "{run:#}");
        assert_eq!(times(&harness, ADMIN, "POST", &target).await, 1);
    }
    // One, but the list did not end: another could have the address too.
    for cut in [
        sites_page(json!([deleted(ID)]), json!(7)),
        in_bin(&[deleted(ID), json!({"SiteId": GROUP})]),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        sites(&harness, vec![no_site()]).await;
        bin(&harness, vec![cut]).await;
        let args = ["admin", "deleted-site", "restore", SITE, "--yes"];
        let run = harness.run(&args).await.expect(1);
        assert!(run.stderr().contains("another deleted site may have"));
    }
    // None, two, or a site that took the address: nothing is sent.
    for (bin_has, now) in [
        (vec![], no_site()),
        (vec![deleted(ID), deleted(GROUP)], no_site()),
        (vec![deleted(ID)], site(&json!({}))),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        sites(&harness, vec![now]).await;
        bin(&harness, vec![in_bin(&bin_has)]).await;
        let args = ["admin", "deleted-site", "restore", SITE, "--yes"];
        harness.run(&args).await.expect(1);
    }
}

#[tokio::test]
async fn settings_of_the_tenant_are_changed_one_by_one() {
    let args = [
        "admin",
        "settings",
        "set",
        "--setting",
        "isLoopEnabled=false",
        "--setting",
        "sharingAllowedDomainList=contoso.example,fabrikam.example",
        "--setting",
        "sharingCapability=disabled",
    ];
    // The last one is so already, and is left out.
    let settings = |on: bool, domains: &[&str]| {
        json_response(
            200,
            json!({"isLoopEnabled": on, "sharingAllowedDomainList": domains,
                   "sharingCapability": "disabled", "isMacSyncAppEnabled": true}),
        )
    };
    let harness = Harness::signed_in(Access::Admin).await;
    harness.on(GRAPH, SETTINGS, settings(true, &[])).await;
    let run = harness
        .run(&[&args[..], &["--dry-run", "--json"]].concat())
        .await;
    let plan = run.expect(0).json()["results"]["plan"].clone();
    assert_eq!(
        plan["typeToApprove"],
        "isLoopEnabled sharingAllowedDomainList"
    );
    let undo = "--setting 'isLoopEnabled=true' --setting 'sharingAllowedDomainList='";
    assert!(plan["effects"].to_string().contains(undo), "{plan:#}");
    let known = plan["digest"].as_str().unwrap();
    let domains = ["fabrikam.example", "contoso.example"];
    for (after, exit, check) in [
        // SharePoint may sort them.
        (settings(false, &domains), 0, "verified"),
        (settings(true, &domains), 4, "different"),
        (graph_error(503, "serviceNotAvailable"), 4, "unverified"),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        harness.first(GRAPH, SETTINGS, 2, settings(true, &[])).await;
        harness.on(GRAPH, SETTINGS, after).await;
        let body = json!({"isLoopEnabled": false,
                          "sharingAllowedDomainList": ["contoso.example", "fabrikam.example"]});
        let done = settings(false, &domains);
        change(&harness, "PATCH", GRAPH, SETTINGS, &body, done).await;
        let with = ["--yes", "--json", "--expect-digest", known];
        let run = harness.run(&[&args[..], &with].concat()).await;
        let run = run.expect(exit).json();
        assert_eq!(run["results"]["check"], check, "{run:#}");
        assert_eq!(times(&harness, GRAPH, "PATCH", SETTINGS).await, 1);
    }
}

/// The digest covers which setting had which value, and not the values alone.
#[tokio::test]
async fn two_settings_that_swap_their_values_need_another_approval() {
    let mut digests = Vec::new();
    let (days, limit) = (
        "deletedUserPersonalSiteRetentionPeriodInDays",
        "siteCreationDefaultStorageLimitInMB",
    );
    for (first, second, old) in [(days, limit, [30, 60]), (limit, days, [60, 30])] {
        let harness = Harness::signed_in(Access::Admin).await;
        let now = json!({(days): old[0], (limit): old[1]});
        harness.json(GRAPH, SETTINGS, now).await;
        let (first, second) = (format!("{first}=90"), format!("{second}=90"));
        let args = [
            "admin",
            "settings",
            "set",
            "--setting",
            &first,
            "--setting",
            &second,
        ];
        digests.push(digest(&harness, &args).await);
    }
    assert_ne!(digests[0], digests[1]);
}

#[tokio::test]
async fn an_app_gets_the_role_that_was_asked_for() {
    let place = format!("/v1.0/sites/{TENANT}:{SITE}");
    let grants = "/v1.0/sites/S1/permissions";
    let grant = |role: &str| {
        json!({"id": "P1", "roles": [role], "grantedToIdentitiesV2":
               [{"application": {"id": GROUP, "displayName": "Reader"}}]})
    };
    let odd = json!({"id": "P2", "roles": ["read"], "grantedToIdentitiesV2": [{"user": {}}]});
    let args = [
        "admin",
        "app-grant",
        "add",
        SITE,
        "--app",
        GROUP,
        "--name",
        "Reader",
        "--role",
        "read",
        "--yes",
        "--json",
    ];
    for (before, after, exit, check) in [
        (vec![], vec![grant("read")], 0, "verified"),
        (vec![], vec![grant("write")], 4, "different"),
        (vec![], vec![], 4, "different"),
        (vec![], vec![grant("read"), odd.clone()], 4, "unverified"),
        (vec![grant("write")], vec![], 1, ""),
        (vec![odd.clone()], vec![], 1, ""),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        harness
            .json(GRAPH, &place, json!({"id": "S1", "webUrl": address()}))
            .await;
        harness.first(GRAPH, grants, 2, list(&before)).await;
        harness.on(GRAPH, grants, list(&after)).await;
        let body = json!({"roles": ["read"], "grantedToIdentities":
                          [{"application": {"id": GROUP, "displayName": "Reader"}}]});
        let done = json_response(201, grant("read"));
        change(&harness, "POST", GRAPH, grants, &body, done).await;
        let run = harness.run(&args).await.expect(exit).json();
        if exit != 1 {
            assert_eq!(run["results"]["check"], check, "{run:#}");
            // The list had no total, so it did not show that the app had no
            // role yet, and the plan says so.
            let warnings = run["results"]["plan"]["warnings"].to_string();
            assert!(warnings.contains("may have been left out"), "{warnings}");
            let earlier = run["results"]["plan"]["preflight"].to_string();
            assert!(earlier.contains("without a total"), "{earlier}");
        }
        let sent = usize::from(exit != 1);
        assert_eq!(times(&harness, GRAPH, "POST", grants).await, sent);
    }
}

/// With a total that agrees, the list shows that the app has no role yet,
/// and the plan does not warn of one that was left out. Such a plan is
/// another one than a plan from a list without a total.
#[tokio::test]
async fn a_counted_list_shows_that_an_app_has_no_role_yet() {
    let place = format!("/v1.0/sites/{TENANT}:{SITE}");
    let grants = "/v1.0/sites/S1/permissions";
    let args = [
        "admin",
        "app-grant",
        "add",
        SITE,
        "--app",
        GROUP,
        "--name",
        "Reader",
        "--role",
        "read",
        "--dry-run",
        "--json",
    ];
    let mut digests = Vec::new();
    for counted in [true, false] {
        let harness = Harness::signed_in(Access::Admin).await;
        harness
            .json(GRAPH, &place, json!({"id": "S1", "webUrl": address()}))
            .await;
        let mut none = json!({"value": []});
        if counted {
            none["@odata.count"] = 0.into();
        }
        harness.json(GRAPH, grants, none).await;
        let plan = harness.run(&args).await.expect(0).json()["results"]["plan"].clone();
        let warnings = plan["warnings"].to_string();
        assert_eq!(warnings.contains("may have been left out"), !counted);
        digests.push(plan["digest"].clone());
    }
    assert_ne!(digests[0], digests[1]);
}

/// The apps of a site are listed without a total, so a role that is no
/// longer listed is not known to be gone (rules 1 and 8). The permission that
/// was deleted is asked for by its id, and only a 404 says that it is gone.
#[tokio::test]
async fn a_role_that_was_taken_from_an_app_is_asked_for_by_its_id() {
    let place = format!("/v1.0/sites/{TENANT}:{SITE}");
    let grants = "/v1.0/sites/S1/permissions";
    let one = "/v1.0/sites/S1/permissions/P1";
    let grant = |id: &str| {
        json!({"id": id, "roles": ["read"], "grantedToIdentitiesV2":
               [{"application": {"id": GROUP, "displayName": "Reader"}}]})
    };
    let args = [
        "admin",
        "app-grant",
        "remove",
        SITE,
        "--app",
        GROUP,
        "--yes",
        "--json",
    ];
    let none = || list(&[]);
    let counted = json_response(200, json!({"@odata.count": 0, "value": []}));
    let unknown = |status: Value, code: Value, total: bool| {
        let proof = if total { "total".into() } else { Value::Null };
        json!({"asked": "unknown", "status": status, "code": code, "listHadTotal": total,
               "proof": proof})
    };
    // The apps afterwards, the answer about the one permission if it is
    // asked for, and what the command says.
    for (after, asked, exit, check, removal) in [
        (
            none(),
            Some(graph_error(404, "itemNotFound")),
            0,
            "verified",
            json!({"asked": "notFound", "status": 404, "code": "itemNotFound",
                   "listHadTotal": false, "proof": "asked"}),
        ),
        // Whatever is still listed is not asked for.
        (list(&[grant("P1")]), None, 4, "different", Value::Null),
        // Not listed, and there when asked for.
        (
            none(),
            Some(json_response(200, grant("P1"))),
            4,
            "different",
            json!({"asked": "there", "status": null, "code": null, "listHadTotal": false,
                   "proof": null}),
        ),
        // A 404 with another code than the one that was seen for this
        // question may be about something else, such as what held the thing.
        (
            none(),
            Some(graph_error(404, "notFound")),
            4,
            "unverified",
            unknown(404.into(), "notFound".into(), false),
        ),
        // Refused, as Microsoft's documentation has it for a person.
        (
            none(),
            Some(graph_error(403, "accessDenied")),
            4,
            "unverified",
            unknown(403.into(), "accessDenied".into(), false),
        ),
        (
            none(),
            Some(graph_error(400, "invalidRequest")),
            4,
            "unverified",
            unknown(400.into(), "invalidRequest".into(), false),
        ),
        (
            none(),
            Some(json_response(200, grant("P2"))),
            4,
            "unverified",
            unknown(Value::Null, Value::Null, false),
        ),
        // A list with a total that agrees shows it by itself.
        (
            counted,
            Some(graph_error(403, "accessDenied")),
            0,
            "verified",
            unknown(403.into(), "accessDenied".into(), true),
        ),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        harness
            .json(GRAPH, &place, json!({"id": "S1", "webUrl": address()}))
            .await;
        harness.first(GRAPH, grants, 2, list(&[grant("P1")])).await;
        harness.on(GRAPH, grants, after).await;
        if let Some(asked) = asked {
            harness.on(GRAPH, one, asked).await;
        }
        let done = ResponseTemplate::new(204);
        change(&harness, "DELETE", GRAPH, one, &Value::Null, done).await;
        let run = harness.run(&args).await.expect(exit).json();
        assert_eq!(run["results"]["check"], check, "{run:#}");
        assert_eq!(run["results"]["result"]["removal"], removal, "{run:#}");
        if check == "unverified" {
            let reasons = run["outcome"]["reasons"].to_string();
            assert!(reasons.contains("without a total"), "{reasons}");
        }
        assert_eq!(times(&harness, GRAPH, "DELETE", one).await, 1);
    }
}

/// Microsoft Graph gives no total for the apps of a site.
#[tokio::test]
async fn the_apps_of_a_site_are_not_called_complete() {
    let place = format!("/v1.0/sites/{TENANT}:{SITE}");
    let grant = json!({"id": "P1", "roles": ["read"], "grantedToIdentitiesV2":
                       [{"application": {"id": GROUP, "displayName": "Reader"}}]});
    let harness = Harness::signed_in(Access::Admin).await;
    harness
        .json(GRAPH, &place, json!({"id": "S1", "webUrl": address()}))
        .await;
    harness
        .on(GRAPH, "/v1.0/sites/S1/permissions", list(&[grant]))
        .await;
    let args = ["admin", "app-grant", "list", SITE, "--json"];
    let answer = harness.run(&args).await.expect(0).json();
    assert_eq!(answer["count"], 1);
    assert_no_total(&answer, "Microsoft Graph");
    let note = answer["outcome"]["note"].to_string();
    assert!(
        note.contains("apps with a permission for every site"),
        "{note}"
    );
}

/// R-30: a site and its group are two things, and both are told of.
#[tokio::test]
async fn r30_a_group_is_never_taken_for_a_part_of_its_site() {
    let harness = Harness::signed_in(Access::Admin).await;
    let back = site(&json!({"GroupId": GROUP}));
    sites(&harness, vec![no_site(), no_site(), back]).await;
    bin(&harness, vec![in_bin(&[deleted(ID)])]).await;
    let target = function("RestoreDeletedSite");
    let body = json!({"siteUrl": address()});
    let done = json_response(200, json!({"IsComplete": true}));
    change(&harness, "POST", ADMIN, &target, &body, done).await;
    let args = ["admin", "deleted-site", "restore", SITE, "--yes", "--json"];
    let result = harness.run(&args).await.expect(0).json()["results"]["result"].clone();
    assert_eq!(result["site"]["id"], ID);
    assert_eq!(
        result["group"],
        json!({"id": GROUP, "state": "not checked"})
    );
}

/// What a change does to the people of a site is said before it is approved.
/// A warning is not part of the digest, so nothing else holds these.
#[tokio::test]
async fn a_plan_warns_of_a_lock_and_of_what_sharing_opens_or_ends() {
    let locked = "nobody will be able to open the site, its administrators included";
    let read_only = "nobody will be able to change anything in the site";
    let ends = "people outside the organisation may lose the access that they have";
    let opens = "links that open for anyone, without signing in, will be possible";
    let all = [locked, read_only, ends, opens];
    for (option, value, wanted) in [
        ("--lock", "no-access", Some(locked)),
        ("--lock", "read-only", Some(read_only)),
        ("--sharing", "nobody", Some(ends)),
        ("--sharing", "anyone", Some(opens)),
        ("--sharing", "existing-guests", None),
    ] {
        let harness = Harness::signed_in(Access::Admin).await;
        sites(&harness, vec![site(&json!({}))]).await;
        let args = [
            "admin",
            "site",
            "set",
            SITE,
            option,
            value,
            "--dry-run",
            "--json",
        ];
        let run = harness.run(&args).await.expect(0);
        let warnings = lines(&run.json()["results"]["plan"], "warnings");
        for warning in all {
            let said = warnings.contains(warning);
            assert_eq!(
                said,
                wanted == Some(warning),
                "{option} {value}: {warnings}"
            );
        }
    }
}
