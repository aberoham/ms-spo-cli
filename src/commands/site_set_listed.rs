//! `admin site set-listed`: gives the sites that a file names one setting,
//! under one plan.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use clap::Args;
use serde_json::{json, Value};
use uuid::Uuid;

use super::admin::look;
use super::admin_write::{
    at, capability, judge, link_words, not_read, nothing_sent, said, settled, taken, CompanyLinks,
    CHANGED, COMPANY_LINKS, SITE_SET,
};
use super::group_write::refuse;
use super::link_revoke_listed::together;
use super::Session;
use crate::capability::Need;
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::http::WriteAnswer;
use crate::model::admin::site_json;
use crate::model::wire::text;
use crate::output::OutputOptions;
use crate::path::Typed;
use crate::routes::WriteRoute;
use crate::safety::{self, Approval, Check, PlanInput, Progress, Unfinished, WritePlan};

pub const NEED: Need = Need {
    command: "admin site set-listed",
    ..SITE_SET
};

/// Each site takes three requests beside its own. More of them would make a
/// plan that nobody reads.
const MOST: usize = 200;

#[derive(Debug, Clone, Args)]
pub struct SetListedArgs {
    #[arg(
        value_name = "FILE",
        help = "File with the sites: an address or path on each line, the output of 'spo admin site \
list --json', or what this command printed with --json"
    )]
    file: PathBuf,
    #[arg(
        long,
        value_enum,
        value_name = "ENABLED|DISABLED",
        help = "Whether the sites forbid links for everybody in the organisation"
    )]
    company_wide_links: CompanyLinks,
}

/// A site as the file names it. The id is there if the file has it: an
/// address can pass to another site.
struct Named {
    /// Which it is in the file. What was typed is never repeated: an address
    /// can carry more than a place.
    number: usize,
    typed: Typed,
    id: Option<Uuid>,
}

/// The sites that a file names, each once.
pub struct Listed {
    sites: Vec<Named>,
    /// Sites that an earlier run did not change, by its own report.
    unsent: usize,
    /// The list says itself that it is a part.
    partial: bool,
    links: CompanyLinks,
}

impl SetListedArgs {
    pub fn check(self) -> Result<Listed> {
        let text = std::fs::read_to_string(&self.file)
            .map_err(|error| SpoError::message(format!("the file could not be read: {error}")))?;
        Listed::read(&text, self.company_wide_links)
    }
}

impl Listed {
    fn read(text: &str, links: CompanyLinks) -> Result<Self> {
        // Editors on Windows put a mark in front.
        let text = text.trim_start_matches('\u{feff}').trim();
        let (named, unsent, partial) = if text.starts_with(['{', '[']) {
            from_json(text)?
        } else {
            let lines = text.lines().map(str::trim);
            let lines = lines.filter(|line| !line.is_empty() && !line.starts_with('#'));
            (
                lines.map(|line| (line.to_owned(), None)).collect(),
                0,
                false,
            )
        };
        let mut seen = HashSet::new();
        let mut sites = Vec::new();
        for (number, (name, id)) in named.into_iter().enumerate() {
            let typed = Typed::parse("SITE", &name)
                .and_then(|typed| typed.site("SITE"))
                .map_err(|error| {
                    SpoError::message(format!("site {} in the file: {error}", number + 1))
                })?;
            // The path of a sharing link, once decoded. No site has a colon in
            // its own.
            let is_site = matches!(&typed.what, crate::path::Named::Path(path)
                if !path.as_str().contains(':'));
            if !is_site {
                return Err(SpoError::message(format!(
                    "site {} in the file is no address or path of a site; a sharing link is none",
                    number + 1
                )));
            }
            if seen.insert((name.trim_end_matches('/').to_lowercase(), id)) {
                sites.push(Named {
                    number: number + 1,
                    typed,
                    id,
                });
            }
        }
        if sites.is_empty() {
            return Err(SpoError::message("the file names no site to change"));
        }
        if sites.len() > MOST {
            return Err(SpoError::message(format!(
                "the file names {} sites, and one plan holds {MOST} at most. Split the file",
                sites.len()
            )));
        }
        Ok(Self {
            sites,
            unsent,
            partial,
            links,
        })
    }

    pub async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
        approval: &Approval,
    ) -> Result<Outcome> {
        let forbid = self.links == CompanyLinks::Disabled;
        let wanted = self.links.number();
        let mut found: Vec<One> = Vec::new();
        let mut left_out: Vec<(String, &'static str)> = Vec::new();
        let mut problems: Vec<String> = Vec::new();
        let mut ids = HashSet::new();
        for Named { number, typed, id } in &self.sites {
            let name = match (super::site::place(session, typed), session.hosts()) {
                (Ok(place), Ok(hosts)) => place.address(hosts),
                _ => format!("site {number} in the file"),
            };
            let one = match One::find(env, session, typed).await {
                Ok(one) => one,
                Err(error) if error.is_no_site() => {
                    problems.push(format!(
                        "{name}: SharePoint knows no site with this address"
                    ));
                    continue;
                }
                // About this entry of the file, and others can have the same.
                // Anything else is about the sign-in or the service.
                Err(error) if error.metadata() == ("CommandFailed", 0) => {
                    problems.push(format!("{name}: {error}"));
                    continue;
                }
                Err(error) => return Err(error.context(format!("nothing was sent. {name}"))),
            };
            if id.is_some_and(|id| id != one.id) {
                problems.push(format!(
                    "{name}: another site has the address now than when the file was written"
                ));
                continue;
            }
            if !ids.insert(one.id) {
                continue;
            }
            match one.has() {
                _ if !one.active => problems.push(format!(
                    "{}: the site is not active: SharePoint may still be busy with an earlier \
                     change",
                    one.address
                )),
                None => problems.push(format!(
                    "{}: SharePoint did not say what the site has now for {COMPANY_LINKS}",
                    one.address
                )),
                Some(has) if has == wanted => left_out.push((one.address, "it is so already")),
                // It is not known to forbid them, and could not be given 0
                // back.
                Some(0) if !forbid => left_out.push((
                    one.address,
                    "it has 0 (Unknown), which does not say that it forbids them",
                )),
                Some(_) => found.push(one),
            }
        }
        if !problems.is_empty() {
            return refuse(&format!(
                "{} of the {} sites in the file cannot be changed. Take them out of the file, or \
                 correct them. {}",
                problems.len(),
                self.sites.len(),
                problems.join("; ")
            ));
        }
        let Some(first) = found.first() else {
            let all: Vec<String> = left_out
                .iter()
                .map(|(site, why)| format!("{site}: {why}"))
                .collect();
            return Err(SpoError::AlreadyExists(format!(
                "nothing was sent, because no site in the file needs the change. {}",
                all.join("; ")
            )));
        };
        let count = found.len();
        let body = json!({ "DisableCompanyWideSharingLinks": wanted });
        let mut effects =
            vec![
            format!(
                "Changes {count} {} for everybody who uses {}: links for everybody in the \
                 organisation are {}",
                if count == 1 { "site" } else { "sites" },
                if count == 1 { "it" } else { "them" },
                if forbid { "disabled" } else { "no longer forbidden" },
            ),
            "It sends one request for each site, and stops at the first that SharePoint does not \
             clearly accept. The same command then does the rest"
                .to_owned(),
        ];
        effects.extend(found.iter().map(|one| {
            format!(
                "{}: {COMPANY_LINKS} {} -> {}",
                one.address,
                said(COMPANY_LINKS, at(&one.shown, COMPANY_LINKS)),
                said(COMPANY_LINKS, &wanted.into())
            )
        }));
        effects.push(format!(
            "To undo it: keep what this command prints with --json, and run spo {} <that file> \
             --company-wide-links {}. It changes the sites that this run changed, or may have \
             changed, and no others",
            NEED.command,
            if forbid { "enabled" } else { "disabled" }
        ));
        let mut warnings = warnings(&found, wanted);
        if self.partial {
            warnings.push(
                "the list in the file was not complete, so there can be more sites".to_owned(),
            );
        }
        let mut preflight = vec!["each site is there and active".to_owned()];
        preflight.extend(
            left_out
                .iter()
                .map(|(site, why)| format!("{site} is left out: {why}")),
        );
        if self.unsent > 0 {
            preflight.push(format!(
                "{} sites in the file are left out, because the run that wrote it did not change \
                 them",
                self.unsent
            ));
        }
        let details = found.iter().map(One::details).collect();
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: NEED.command,
                route: WriteRoute::ChangeSite { site: first.id },
                body,
                if_match: None,
                version: None,
                content: None,
                effects,
                warnings,
                preflight,
            },
        )?
        .and_to(
            session,
            found[1..]
                .iter()
                .map(|one| WriteRoute::ChangeSite { site: one.id })
                .collect(),
            &details,
        )?
        .affects_everyone(&format!(
            "{} {count}",
            if forbid { "disable" } else { "enable" }
        ));
        let again = async |env: &mut Env| {
            for one in &found {
                let now = One::find(env, session, &one.typed)
                    .await
                    .map_err(|error| nothing_sent(error).context(one.address.clone()))?;
                if !now.active || now.details() != one.details() {
                    return refuse(&format!("{}: {CHANGED}", one.address));
                }
            }
            Ok(())
        };
        // For Ctrl-C: what is printed then is the way back as well.
        env.unfinished = Some(Unfinished::new(
            "sites",
            found.iter().map(One::unsent).collect(),
        ));
        let sent = match safety::begin_after(env, options, session, approval, plan, again).await? {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let last = sent.last();
        let accepted = WriteAnswer::Accepted(Value::Null);
        let mut checks = Vec::new();
        let mut sites = Vec::new();
        for (number, one) in found.iter().enumerate() {
            let mut shown = one.unsent();
            let mut check = None;
            if number <= last {
                let answer = if number == last {
                    &sent.answer
                } else {
                    &accepted
                };
                let after = look(env, session, &one.typed).await;
                let (mut judged, after) = one.judge(answer, after, wanted);
                shown["after"] = after;
                shown["sent"] = match answer {
                    WriteAnswer::Accepted(_) => true.into(),
                    // Whatever the site has now, this run did not do it.
                    WriteAnswer::Unclear(why) if sent.refused => {
                        judged = Check::Unverified(format!("it was not changed: {why}"));
                        false.into()
                    }
                    // Nobody knows whether it was changed.
                    WriteAnswer::Unclear(_) => Value::Null,
                };
                shown["check"] = judged.as_str().into();
                check = Some(judged);
            }
            checks.push((one.address.clone(), check));
            sites.push(shown);
        }
        let done = checks
            .iter()
            .filter(|(_, check)| *check == Some(Check::Verified))
            .count();
        let check = together(
            &checks,
            "sites are as asked",
            ("it is as before", "they are as before"),
        );
        let result = json!({
            "sites": sites,
            "leftOut": left_out
                .iter()
                .map(|(site, why)| json!({"webUrl": site, "why": why}))
                .collect::<Vec<_>>(),
        });
        let fields = vec![("Changed", format!("{done} of {count}"))];
        safety::report(env, options, sent, &check, Some(result), fields)
    }
}

/// The names and ids of sites in JSON, how many sites an earlier run did not
/// change, and whether the list is only a part.
type FromJson = (Vec<(String, Option<Uuid>)>, usize, bool);

fn from_json(text: &str) -> Result<FromJson> {
    let whole: Value = serde_json::from_str(text)
        .map_err(|error| SpoError::message(format!("the file is not JSON: {error}")))?;
    let unknown = || {
        SpoError::message(
            "the file has no list of sites that this command knows. Give it an address on each \
             line, the output of 'spo admin site list --json', or what this command printed with \
             --json when it changed something",
        )
    };
    // With `--results-only` there is nothing around it.
    let value = whole.get("results").unwrap_or(&whole);
    let own = value.is_object();
    let entries = if own {
        // A report of this command, and of no other.
        if value["plan"]["command"] != NEED.command {
            return Err(unknown());
        }
        &value["result"]["sites"]
    } else {
        value
    };
    let entries = entries.as_array().ok_or_else(unknown)?;
    let mut named = Vec::new();
    let mut unsent = 0;
    for (number, entry) in entries.iter().enumerate() {
        let bad = |what: &str| {
            Err(SpoError::message(format!(
                "entry {} of the file {what}",
                number + 1
            )))
        };
        if entry.get("deletedAt").is_some() {
            return bad("is a deleted site");
        }
        let name = entry.as_str().or_else(|| entry["webUrl"].as_str());
        let Some(name) = name
            .map(|name| bare(name).trim())
            .filter(|name| !name.is_empty())
        else {
            return bad("has no webUrl, so it does not say which site");
        };
        let id = entry["id"].as_str().and_then(|id| id.parse().ok());
        if own {
            match entry.get("sent") {
                Some(Value::Bool(false)) => {
                    unsent += 1;
                    continue;
                }
                Some(Value::Bool(true) | Value::Null) if id.is_some() => {}
                _ => return bad("does not say whether the run changed the site, or has no id"),
            }
        }
        named.push((name.to_owned(), id));
    }
    // A run that stopped early has named all of its sites.
    let partial = !own && whole.pointer("/outcome/complete") == Some(&false.into());
    Ok((named, unsent, partial))
}

/// A text without the marks of `--wrap-untrusted`, which the settings of a
/// computer can ask for. What is in them has to be the address of a site.
fn bare(text: &str) -> &str {
    let inner = || {
        let (id, rest) = text.strip_prefix("[UNTRUSTED:")?.split_once(']')?;
        rest.strip_suffix(&format!("[/UNTRUSTED:{id}]"))
    };
    inner().unwrap_or(text)
}

/// What the plan warns of, each thing once with the sites that it is about.
fn warnings(found: &[One], wanted: i64) -> Vec<String> {
    let mut all: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for one in found {
        let mut will = one.raw.clone();
        will["DisableCompanyWideSharingLinks"] = wanted.into();
        let (will_be, _) = site_json(&will);
        let (_, warned) = link_words(&[COMPANY_LINKS], &one.shown, &will_be, capability(&will));
        for line in warned {
            all.entry(line).or_default().push(&one.address);
        }
    }
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort_by_key(|(_, sites)| std::cmp::Reverse(sites.len()));
    all.into_iter()
        .map(|(line, sites)| match sites.len() {
            many if many == found.len() => format!("for each site: {line}"),
            _ => format!("for {}: {line}", sites.join(", ")),
        })
        .collect()
}

/// One site, as the administration has it.
struct One {
    typed: Typed,
    address: String,
    id: Uuid,
    active: bool,
    raw: Value,
    shown: Value,
}

impl One {
    async fn find(env: &mut Env, session: &Session, typed: &Typed) -> Result<Self> {
        let address = super::site::place(session, typed)?.address(session.hosts()?);
        let (id, raw) = settled(env, session, typed).await?;
        Ok(Self {
            typed: typed.clone(),
            address,
            id,
            active: text(&raw, &["Status"]).as_deref() == Some("Active"),
            shown: site_json(&raw).0,
            raw,
        })
    }

    fn has(&self) -> Option<i64> {
        at(&self.shown, COMPANY_LINKS).as_i64()
    }

    /// The site in the report, before anything was sent for it.
    fn unsent(&self) -> Value {
        json!({
            "webUrl": self.address,
            "id": self.id.to_string(),
            "before": self.has(),
            "after": null,
            "sent": false,
            "check": null,
        })
    }

    /// What the plan stands on, as for `admin site set`.
    fn details(&self) -> Value {
        json!([
            self.address,
            self.id.to_string(),
            capability(&self.raw),
            self.shown["sharingDefaults"]
        ])
    }

    /// What a look at the site afterwards says, and the value it has.
    fn judge(
        &self,
        answer: &WriteAnswer,
        after: Result<(Uuid, Value)>,
        wanted: i64,
    ) -> (Check, Value) {
        let site = match after {
            Err(error) => return (not_read(answer, &error), Value::Null),
            Ok((id, _)) if id != self.id => {
                let why = format!("{}, but another site has the address now", taken(answer));
                return (Check::Unverified(why), Value::Null);
            }
            Ok((_, site)) => site_json(&site).0,
        };
        let now = at(&site, COMPANY_LINKS);
        let check = match now.as_i64() {
            None => Check::Unverified(format!(
                "{}, but SharePoint did not say afterwards what the site has",
                taken(answer)
            )),
            Some(number) if number == wanted => judge(answer, &[]),
            Some(_) => judge(answer, &[format!("it has {}", said(COMPANY_LINKS, now))]),
        };
        (check, now.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Listed> {
        Listed::read(text, CompanyLinks::Disabled)
    }

    #[test]
    fn a_file_names_each_site_once() {
        let lines =
            "\u{feff}# Finance\r\n/sites/finance\r\n\r\n  /sites/Finance/ \r\n/sites/team\r\n";
        let id = |last: u8| format!("00000000-0000-4000-8000-0000000000{last}");
        let site = |name: &str, last: u8| json!({"webUrl": format!("https://contoso.sharepoint.com/sites/{name}"), "id": id(last)});
        let sent = |name: &str, last: u8, sent: Value| {
            let mut site = site(name, last);
            site["sent"] = sent;
            site
        };
        let list = json!({"results": [site("a", 21), site("A", 21), site("b", 22)],
                          "outcome": {"complete": false}});
        let all = [
            sent("a", 21, true.into()),
            sent("b", 22, Value::Null),
            sent("c", 23, false.into()),
        ];
        let report = |command: &str, all: &[Value]| json!({"plan": {"command": command}, "result": {"sites": all}});
        let own = report(NEED.command, &all);
        let mut wrapped = own.clone();
        crate::output::wrap_untrusted(&mut wrapped, "00ff");
        assert_ne!(own, wrapped);
        for (text, left, partial, ids) in [
            (lines.to_owned(), 0, false, false),
            (list.to_string(), 0, true, true),
            (
                json!({"results": own, "outcome": {"complete": false}}).to_string(),
                1,
                false,
                true,
            ),
            // With `--results-only`, and with `--wrap-untrusted`.
            (own.to_string(), 1, false, true),
            (json!({ "results": wrapped }).to_string(), 1, false, true),
            (json!(["/sites/a", "/sites/b"]).to_string(), 0, false, false),
        ] {
            let listed = read(&text).unwrap();
            let is = (listed.sites.len(), listed.unsent, listed.partial);
            assert_eq!(is, (2, left, partial), "{text}");
            assert!(listed.sites.iter().all(|one| one.id.is_some() == ids));
        }
        // Another command's report, and entries that do not say enough.
        for bad in [
            report("admin site set", &all),
            json!({"result": {"sites": all}}),
            report(NEED.command, &[site("a", 21)]),
            report(NEED.command, &[sent("a", 21, "yes".into())]),
            report(NEED.command, &[json!({"webUrl": "/sites/a", "sent": true})]),
            report(NEED.command, &[sent("a", 21, false.into())]),
            json!([{"webUrl": "/sites/a", "deletedAt": "2026-01-02T00:00:00"}]),
        ] {
            assert!(read(&bad.to_string()).is_err(), "{bad}");
        }
        // What cannot be a site is not repeated.
        for secret in [
            "https://contoso.sharepoint.com/:x:/s/a/made-up-share-token",
            "/:x:/s/a/made-up-share-token",
            "/sites/a:made-up-token",
            "https://contoso.sharepoint.com/sites/a%3Amade-up-token",
        ] {
            let error = read(&format!("/sites/a\n{secret}")).err().unwrap();
            let error = error.to_string();
            assert!(error.contains("site 2 in the file"), "{error}");
            assert!(!error.contains("token"), "{error}");
        }
        let many: Vec<String> = (0..=MOST).map(|n| format!("/sites/{n}")).collect();
        for bad in [
            "",
            "# nothing",
            "{}",
            "[]",
            "[1]",
            "[{\"title\": \"a\"}]",
            "[\"/sites/a\"",
            &many.join("\n"),
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
        assert!(read(&many[1..].join("\n")).is_ok());
    }
}
