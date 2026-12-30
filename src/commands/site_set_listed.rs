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
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};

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

/// The sites that a file names, each once.
pub struct Listed {
    sites: Vec<(String, Typed)>,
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
            (lines.map(str::to_owned).collect(), 0, false)
        };
        let mut seen = HashSet::new();
        let mut sites = Vec::new();
        for name in named {
            if seen.insert(name.trim_end_matches('/').to_lowercase()) {
                let site = Typed::parse("SITE", &name)
                    .and_then(|typed| typed.site("SITE"))
                    .map_err(|error| SpoError::message(format!("{name}: {error}")))?;
                sites.push((name, site));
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
        for (name, typed) in &self.sites {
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
            if !ids.insert(one.id) {
                continue;
            }
            match one.has() {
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
                Some(_) if !one.active => problems.push(format!(
                    "{}: the site is not active: SharePoint may still be busy with an earlier \
                     change",
                    one.address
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
             --company-wide-links {}. It changes only the sites that this run changed",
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
        let sent = match safety::begin_after(env, options, session, approval, plan, again).await? {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let last = sent.last();
        let accepted = WriteAnswer::Accepted(Value::Null);
        let mut checks = Vec::new();
        let mut sites = Vec::new();
        for (number, one) in found.iter().enumerate() {
            let mut shown = json!({
                "webUrl": one.address,
                "before": one.has(),
                "after": null,
                "sent": false,
                "check": null,
            });
            let mut check = None;
            if number <= last {
                let answer = if number == last {
                    &sent.answer
                } else {
                    &accepted
                };
                let after = look(env, session, &one.typed).await;
                let (judged, after) = one.judge(answer, after, wanted);
                shown["after"] = after;
                // Without a clear answer, nobody knows whether it was changed.
                let clear = matches!(answer, WriteAnswer::Accepted(_));
                shown["sent"] = clear.then_some(true).into();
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

/// The sites that JSON names, how many of them an earlier run did not
/// change, and whether the list is only a part.
fn from_json(text: &str) -> Result<(Vec<String>, usize, bool)> {
    let value: Value = serde_json::from_str(text)
        .map_err(|error| SpoError::message(format!("the file is not JSON: {error}")))?;
    // This command's own report has what it did in `result`.
    let own = value.pointer("/results/result/sites");
    let entries = own.or_else(|| value.get("results")).unwrap_or(&value);
    let Some(entries) = entries.as_array() else {
        return Err(SpoError::message(
            "the file has no list of sites. Give it an address on each line, the output of 'spo \
             admin site list --json', or what this command printed with --json when it changed \
             something",
        ));
    };
    let mut named = Vec::new();
    let mut unsent = 0;
    for (number, entry) in entries.iter().enumerate() {
        if entry["sent"] == false {
            unsent += 1;
            continue;
        }
        let name = entry.as_str().or_else(|| entry["webUrl"].as_str());
        match name.map(str::trim).filter(|name| !name.is_empty()) {
            Some(name) => named.push(name.to_owned()),
            None => {
                return Err(SpoError::message(format!(
                    "entry {} of the file has no webUrl, so it does not say which site",
                    number + 1
                )))
            }
        }
    }
    // A run that stopped early has named all of its sites.
    let partial = own.is_none() && value.pointer("/outcome/complete") == Some(&false.into());
    Ok((named, unsent, partial))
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
        let site = |name: &str| json!({ "webUrl": format!("https://contoso.sharepoint.com/sites/{name}") });
        let list = json!({"results": [site("a"), site("A"), site("b")],
                          "outcome": {"complete": false}});
        let mut unsent = site("c");
        unsent["sent"] = false.into();
        let mut unclear = site("b");
        unclear["sent"] = Value::Null;
        let own = json!({"results": {"result": {"sites": [site("a"), unclear, unsent]}},
                         "outcome": {"complete": false}});
        for (text, left, partial) in [
            (lines.to_owned(), 0, false),
            (list.to_string(), 0, true),
            (own.to_string(), 1, false),
            (json!(["/sites/a", "/sites/b"]).to_string(), 0, false),
        ] {
            let listed = read(&text).unwrap();
            let is = (listed.sites.len(), listed.unsent, listed.partial);
            assert_eq!(is, (2, left, partial), "{text}");
        }
        let many: Vec<String> = (0..=MOST).map(|n| format!("/sites/{n}")).collect();
        for bad in [
            "",
            "# nothing",
            "{}",
            "[]",
            "[1]",
            "[{\"title\": \"a\"}]",
            "[{\"webUrl\": \"/sites/a\", \"sent\": false}]",
            "{\"results\": {\"plan\": {}, \"result\": null}}",
            "[\"/sites/a\"",
            &many.join("\n"),
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
        assert!(read(&many[1..].join("\n")).is_ok());
    }
}
