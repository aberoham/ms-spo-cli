//! `link revoke-listed`: ends the links that a report names, under one plan.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use clap::Args;
use serde_json::{json, Value};

use super::file::{ids, locate, Target};
use super::link_write::{current, gone, has_its_own, old_address, unseen};
use super::other_ways::{are_one, Known};
use super::Session;
use crate::capability::Need;
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::http::WriteAnswer;
use crate::model::link::{Link, Person};
use crate::model::wire::Item;
use crate::output::OutputOptions;
use crate::path::Typed;
use crate::routes::WriteRoute;
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};
use crate::surface::graph;

pub const NEED: Need = Need {
    command: "link revoke-listed",
    ..super::link_write::REVOKE
};

/// Each link takes several requests before and after its own. More of them
/// would make a plan that nobody reads.
const MOST: usize = 200;

#[derive(Debug, Clone, Args)]
pub struct RevokeListed {
    #[arg(
        value_name = "FILE",
        help = "JSON file with the links: the output of 'spo access outside --json', or a list of \
objects with path and linkId"
    )]
    file: PathBuf,
}

/// Links to end: the id of each, with the paths at which the report names it.
pub struct Listed {
    links: Vec<(String, Vec<String>)>,
    /// Entries of the report that are no links.
    others: usize,
    /// Where links are that this command cannot revoke there: those of a
    /// folder above, and those of a whole library.
    elsewhere: BTreeSet<String>,
    /// The report says itself that it is a part.
    partial: bool,
}

fn refuse<T>(what: &str) -> Result<T> {
    Err(SpoError::message(format!(
        "nothing was sent, because {what}"
    )))
}

impl RevokeListed {
    pub fn check(self) -> Result<Listed> {
        let text = std::fs::read_to_string(&self.file)
            .map_err(|error| SpoError::message(format!("the file could not be read: {error}")))?;
        // Editors on Windows put a mark in front.
        let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|error| SpoError::message(format!("the file is not JSON: {error}")))?;
        Listed::read(&value)
    }
}

impl Listed {
    fn read(value: &Value) -> Result<Self> {
        let results = value.get("results").unwrap_or(value);
        let Some(entries) = results.get("access").unwrap_or(results).as_array() else {
            return Err(SpoError::message(
                "the file has no list of links. Give it the output of 'spo access outside --json', \
                 or a list of objects with path and linkId",
            ));
        };
        let mut links: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
        let mut others = 0;
        let mut elsewhere: Vec<(Option<String>, String)> = Vec::new();
        for (number, entry) in entries.iter().enumerate() {
            let text = |name: &str| entry.get(name).and_then(Value::as_str).map(str::trim);
            if entry.get("fromAbove") == Some(&true.into())
                || (entry.get("type").is_some_and(|kind| kind == "library")
                    && (text("linkId").is_some()
                        || entry.get("via").is_some_and(|via| via == "link")))
            {
                if let Some(path) = text("path").filter(|path| !path.is_empty()) {
                    elsewhere.push((text("linkId").map(str::to_lowercase), path.to_owned()));
                    continue;
                }
            }
            let id = match entry.get("linkId") {
                None | Some(Value::Null) if entry.get("via").is_some_and(|via| via != "link") => {
                    others += 1;
                    continue;
                }
                _ => text("linkId").filter(|id| !id.is_empty() && !id.contains("://")),
            };
            let (Some(id), Some(path)) = (id, text("path").filter(|path| !path.is_empty())) else {
                return Err(SpoError::message(format!(
                    "entry {} of the file has no path or no linkId, so it does not say which link",
                    number + 1
                )));
            };
            let known = links
                .entry(id.to_lowercase())
                .or_insert_with(|| (id.to_owned(), Vec::new()));
            if !known.1.iter().any(|other| other == path) {
                known.1.push(path.to_owned());
            }
        }
        // One that the file also has at its own place is revoked there.
        let elsewhere: BTreeSet<String> = elsewhere
            .into_iter()
            .filter(|(id, _)| !id.as_ref().is_some_and(|id| links.contains_key(id)))
            .map(|(_, path)| path)
            .collect();
        if links.is_empty() {
            return Err(SpoError::message(match elsewhere.is_empty() {
                true => "the file names no link".to_owned(),
                false => format!(
                    "the file names no link that can be revoked. {}",
                    not_here(&elsewhere)
                ),
            }));
        }
        if links.len() > MOST {
            return Err(SpoError::message(format!(
                "the file names {} links, and one plan holds {MOST} at most. Split the file",
                links.len()
            )));
        }
        let mut links: Vec<_> = links.into_values().collect();
        for (_, paths) in &mut links {
            // A link of a folder also shows on what is in it.
            paths.sort_by_key(|path| (path.matches('/').count(), path.clone()));
        }
        links.sort_by(|one, other| one.1.cmp(&other.1));
        Ok(Self {
            links,
            others,
            elsewhere,
            partial: value
                .pointer("/outcome/complete")
                .is_some_and(|complete| *complete == Value::Bool(false)),
        })
    }

    pub async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
        approval: &Approval,
    ) -> Result<Outcome> {
        let mut found: Vec<One> = Vec::new();
        let mut missing: Vec<&str> = Vec::new();
        let mut problems: Vec<String> = Vec::new();
        let named = self.links.len();
        for (id, paths) in &self.links {
            let mut why = None;
            let mut one = None;
            for path in paths {
                match find(env, session, path, id).await {
                    Ok(it) => {
                        one = Some(it);
                        break;
                    }
                    // Nobody can tell a deleted item from a hidden one.
                    Err(error) if error.is_absent() => {}
                    Err(error) if error.api().is_some() || error.may_pass() => {
                        return Err(error.context(format!("nothing was sent. {path}")));
                    }
                    Err(error) => why = Some(format!("{path}: {error}")),
                }
            }
            match (one, why) {
                (Some(one), _) => found.push(one),
                (None, Some(why)) => problems.push(why),
                (None, None) => missing.push(&paths[0]),
            }
        }
        if !problems.is_empty() {
            return refuse(&format!(
                "{} of {named} links cannot be revoked where the file names them. Take them out of \
                 the file. {}",
                problems.len(),
                problems.join("; ")
            ));
        }
        let Some(first) = found.first() else {
            return refuse(
                "none of these links is there any more, or this account may not see them",
            );
        };
        let mut effects: Vec<String> = vec![format!(
            "Revokes {} {}. Whoever has access only through one of them loses it. A revoked link \
             cannot be brought back",
            found.len(),
            if found.len() == 1 { "link" } else { "links" }
        )];
        effects.push(old_address("The address of each of these links", "item"));
        effects.extend(found.iter().map(One::effect));
        if found.len() > 1 {
            effects.extend(by_person(
                found
                    .iter()
                    .map(|one| (one.item.site_url.as_deref(), &*one.link.people)),
            ));
        }
        let mut warnings: Vec<String> = found.iter().flat_map(|one| unseen(&one.item)).collect();
        if !missing.is_empty() {
            warnings.push(format!(
                "{} of {named} links in the file are left out, because they are gone or hidden from \
                 this account: {}",
                missing.len(),
                missing.join(", ")
            ));
        }
        if !self.elsewhere.is_empty() {
            warnings.push(not_here(&self.elsewhere));
        }
        if self.partial {
            warnings.push(
                "the report in the file was not complete, so there can be more links".to_owned(),
            );
        }
        let mut preflight = vec![
            "each link is there, and its item has permissions of its own, so none is only that of \
             a folder above"
                .to_owned(),
        ];
        if self.others > 0 {
            preflight.push(format!(
                "{} entries in the file are access without a link, which this command leaves alone",
                self.others
            ));
        }
        // The address of a link stays out of the plan, and is in its digest.
        let details = found.iter().map(One::details).collect();
        let more = found[1..].iter().map(One::route).collect::<Result<_>>()?;
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: NEED.command,
                route: first.route()?,
                body: Value::Null,
                // A version would be that of the file, not of the link.
                if_match: None,
                version: None,
                content: None,
                effects,
                warnings,
                preflight,
            },
        )?
        .and_to(session, more, &details)?
        .affects_everyone(&format!("revoke {}", found.len()));
        let look = async |env: &mut Env| {
            for one in &found {
                // The path has to lead to the same item still, and the link to
                // be its own.
                let now = find(env, session, &one.path, &one.link_id)
                    .await
                    .map_err(|error| {
                        error.context(format!("nothing was sent. {} was read again", one.path))
                    })?;
                if now.item.web_url != one.item.web_url || now.details() != one.details() {
                    return refuse(&format!(
                        "{} or its link has changed since the plan was made. Run the command again",
                        one.path
                    ));
                }
            }
            Ok(())
        };
        let sent = match safety::begin_after(env, options, session, approval, plan, look).await? {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        let last = sent.last();
        let accepted = WriteAnswer::Accepted(Value::Null);
        let mut checks = Vec::new();
        for (number, one) in found.iter().enumerate() {
            if number > last {
                checks.push(None);
                continue;
            }
            let answer = if number == last {
                &sent.answer
            } else {
                &accepted
            };
            let (drive, item) = ids(&one.item)?;
            let transport = &session.transport;
            let after =
                graph::permission(transport, drive, item, &one.link_id, &mut env.stderr).await;
            checks.push(Some(gone(answer, &after, &one.link_id)));
        }
        let checks: Vec<_> = found.iter().map(One::name).zip(checks).collect();
        let done = checks
            .iter()
            .filter(|(_, check)| *check == Some(Check::Verified))
            .count();
        let check = together(
            &checks,
            "links are revoked",
            ("it is still open", "they are still open"),
        );
        let result = found
            .iter()
            .zip(&checks)
            .enumerate()
            .map(|(number, (one, (_, check)))| {
                // Without a clear answer, nobody knows whether it went out.
                let unclear = number == last && matches!(sent.answer, WriteAnswer::Unclear(_));
                let mut shown = json!({
                    "path": one.path,
                    "linkId": one.link_id,
                    "sent": (!unclear).then_some(check.is_some()),
                    "check": check.as_ref().map(Check::as_str),
                });
                shown["link"] = one.link.to_json();
                shown
            })
            .collect();
        let fields = vec![("Revoked", format!("{done} of {}", found.len()))];
        safety::report(env, options, sent, &check, Some(result), fields)
    }
}

/// One link, where it was found.
struct One {
    path: String,
    link_id: String,
    item: Item,
    link: Link,
}

impl One {
    fn route(&self) -> Result<WriteRoute> {
        let (drive, item) = ids(&self.item)?;
        Ok(WriteRoute::DeletePermission {
            drive: drive.to_owned(),
            item: item.to_owned(),
            permission: self.link_id.clone(),
        })
    }

    /// A file can have several links.
    fn name(&self) -> String {
        format!("{} (link {})", self.path, self.link_id)
    }

    /// Everything that is known of the link and whom it is for, and on what.
    fn details(&self) -> Value {
        json!({
            "drive": self.item.drive,
            "item": self.item.id,
            "link": self.link.to_json(),
            "people": self.link.people.iter().map(|person| &person.whole).collect::<Vec<_>>(),
        })
    }

    fn effect(&self) -> String {
        let made_for = match self.link.named().as_slice() {
            [] => String::new(),
            people => format!(", made for {}", people.join(", ")),
        };
        format!(
            "{} {}: lets {} {} it{made_for} (link {})",
            self.item.kind.as_str(),
            self.path,
            self.link.who(),
            self.link.may(),
            self.link_id
        )
    }
}

/// What is said of links that the file has at a place that is not theirs.
fn not_here(paths: &BTreeSet<String>) -> String {
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    format!(
        "links of a folder above, or of a whole library, are left out, and stay open. Look for them \
         with 'spo link list' on the folders above, or on the site in a browser. They are shown at: {}",
        paths.join(", ")
    )
}

async fn find(env: &mut Env, session: &Session, path: &str, id: &str) -> Result<One> {
    let target = Target::Typed(Typed::parse("path", path)?);
    let item = locate(env, session, &target).await?;
    if !item.in_folder {
        return refuse("that is a whole library, or SharePoint did not name the folder it is in");
    }
    let (drive, item_id) = ids(&item)?;
    let link = current(env, session, drive, item_id, id).await?;
    // The link was there a moment ago, so a 404 here does not say that it is gone.
    has_its_own(env, session, &target, &item)
        .await
        .map_err(|error| match error.is_absent() {
            true => SpoError::message(error.to_string()),
            false => error,
        })?;
    Ok(One {
        path: path.to_owned(),
        link_id: id.to_owned(),
        item,
        link,
    })
}

/// Whom to warn, those with the most links first.
fn by_person<'a>(links: impl Iterator<Item = (Option<&'a str>, &'a [Person])>) -> Option<String> {
    struct Named {
        // Whatever tells them from others. One link can name the email of
        // somebody, and another the login.
        known: Known,
        shown: String,
        links: BTreeSet<usize>,
    }
    let mut named: Vec<Named> = Vec::new();
    for (link, (site, people)) in links.enumerate() {
        for person in people {
            let Some(shown) = person.shown() else {
                continue;
            };
            let known = [
                ("email".to_owned(), &person.email),
                ("login".to_owned(), &person.login),
                ("directory".to_owned(), &person.ids[0]),
                // It counts only on that site.
                (format!("site {}", site.unwrap_or_default()), &person.ids[1]),
            ];
            let mut one = Named {
                known: known
                    .into_iter()
                    .filter_map(|(kind, value)| {
                        Some((kind, BTreeSet::from([value.as_ref()?.to_lowercase()])))
                    })
                    .collect(),
                shown,
                links: BTreeSet::from([link]),
            };
            // They can be the missing piece between two that seemed different.
            // A name alone tells nobody from a namesake.
            while let Some(at) = named
                .iter()
                .position(|other| are_one(&other.known, &one.known))
            {
                let other = named.remove(at);
                for (kind, values) in other.known {
                    one.known.entry(kind).or_default().extend(values);
                }
                one.links.extend(other.links);
                one.shown = other.shown;
            }
            named.push(one);
        }
    }
    let mut named: Vec<(String, usize)> = named
        .into_iter()
        .map(|one| (one.shown, one.links.len()))
        .collect();
    named.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let named: Vec<String> = named
        .into_iter()
        .map(|(who, count)| format!("{who} on {count}"))
        .collect();
    (!named.is_empty()).then(|| {
        format!(
            "By person, on how many of these links they are named: {}. Whether they keep access in \
             another way was not looked up",
            named.join(", ")
        )
    })
}

/// One word for all of them, each with its name, and without a check where
/// nothing was sent. Everything that is not known to be done is named. `left`
/// says how the rest is, for one and for several.
pub(super) fn together(all: &[(String, Option<Check>)], what: &str, left: (&str, &str)) -> Check {
    let mut done = 0;
    let mut different = false;
    let mut told = Vec::new();
    let mut unsent = Vec::new();
    for (name, check) in all {
        match check {
            Some(Check::Different(why)) => {
                different = true;
                told.push(format!("{name}: {why}"));
            }
            Some(Check::Unverified(why)) => told.push(format!("{name}: {why}")),
            Some(Check::Verified | Check::Rewritten) => done += 1,
            None => unsent.push(name.as_str()),
        }
    }
    if done == all.len() {
        return Check::Verified;
    }
    if !unsent.is_empty() {
        told.push(format!(
            "nothing was sent for {}, so {}: {}",
            unsent.len(),
            if unsent.len() == 1 { left.0 } else { left.1 },
            unsent.join(", ")
        ));
    }
    let why = format!("{done} of {} {what}. {}", all.len(), told.join("; "));
    if different {
        Check::Different(why)
    } else {
        Check::Unverified(why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_names_each_link_once_and_at_its_folder_first() {
        let link = |path: &str, id: &str| json!({"path": path, "linkId": id, "via": "link"});
        let entries = json!([
            link("/sites/a/Docs/f/x.txt", "L1"),
            link("/sites/a/Docs/f", "l1"),
            link("/sites/a/Docs/f", "L1"),
            link("/sites/a/Docs/b.txt", "L2"),
            {"path": "/sites/a", "linkId": null, "via": "group"},
        ]);
        let whole = json!({"outcome": {"complete": false}, "results": {"access": entries}});
        for (value, partial) in [(whole, true), (entries, false)] {
            let listed = Listed::read(&value).unwrap();
            assert_eq!((listed.links.len(), listed.others), (2, 1));
            assert_eq!(listed.links[1].1[0], "/sites/a/Docs/f");
            assert_eq!(listed.partial, partial);
        }
        for bad in [
            json!({}),
            json!([]),
            json!([{"path": "/sites/a/Docs/b.txt"}]),
            json!([{"linkId": "L1"}]),
            json!([{"path": "/sites/a/Docs/b.txt", "linkId": null, "via": "link"}]),
            json!([link("/x", "https://contoso.sharepoint.com/:b:/s/a/b")]),
            json!([{"path": "/sites/a", "linkId": null, "via": "group"}]),
        ] {
            assert!(Listed::read(&bad).is_err(), "{bad}");
        }
        let many: Vec<Value> = (0..=MOST).map(|id| link("/x/y", &id.to_string())).collect();
        assert!(Listed::read(&many.into()).is_err());
    }
}
