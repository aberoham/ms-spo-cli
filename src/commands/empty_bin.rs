//! `recycle-bin empty`: deletes for good what the recycle bin of a site holds.
//!
//! The request names each entry (`DeleteByIds`), so nothing goes that the plan
//! did not count. SharePoint has `DeleteAll` too, which would take what somebody
//! deletes between the plan and the request.

use std::collections::{BTreeMap, HashMap, HashSet};

use clap::Args;
use jiff::{SignedDuration, Timestamp};
use serde_json::{json, Value};
use uuid::Uuid;

use super::Session;
use crate::capability::{Need, SHAREPOINT_WRITE};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::http::WriteAnswer;
use crate::model::recycle_bin::Deleted;
use crate::output::OutputOptions;
use crate::path::{Place, Typed};
use crate::routes::WriteRoute;
use crate::safety::{self, Approval, Check, PlanInput, Progress, WritePlan};
use crate::surface::rest;
use crate::token::Access;

pub const NEED: Need = Need {
    command: "recycle-bin empty",
    access: Access::Write,
    resources: &[Resource::Tenant],
    graph: &[],
    sharepoint: SHAREPOINT_WRITE,
    role: None,
    per_site: true,
};

/// How many entries one request names. A thousand took seven seconds
/// (Observed); what the most is that SharePoint takes is not known.
const AT_ONCE: usize = 1000;

#[derive(Debug, Clone, Args)]
pub struct EmptyArgs {
    #[arg(value_name = "SITE", help = "Address or path of a site or subsite")]
    site: String,
    #[arg(
        long,
        value_name = "1|2",
        value_parser = clap::value_parser!(u8).range(1..=2),
        help = "Empty only this stage of the recycle bin (default: both)"
    )]
    stage: Option<u8>,
    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u16).range(1..=93),
        help = "Leave what was deleted in the last N days"
    )]
    older_than_days: Option<u16>,
}

pub struct Ready {
    site: Typed,
    stage: Option<u8>,
    days: Option<u16>,
}

impl EmptyArgs {
    pub fn check(self) -> Result<Ready> {
        Ok(Ready {
            site: Typed::parse("SITE", &self.site)?.site("SITE")?,
            stage: self.stage,
            days: self.older_than_days,
        })
    }
}

/// `1.5 GB`, for people.
pub fn amount(bytes: u64) -> String {
    let units = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    let mut number = bytes as f64 / 1024.0;
    let mut unit = 0;
    while number >= 1024.0 && unit + 1 < units.len() {
        number /= 1024.0;
        unit += 1;
    }
    format!("{number:.1} {}", units[unit])
}

fn refuse<T>(what: &str) -> Result<T> {
    Err(SpoError::message(format!(
        "nothing was sent, because {what}"
    )))
}

/// Everything in the bin of the site collection, each entry with an id of its
/// own, or an error: a part would make the numbers in the plan wrong, and an
/// entry without an id would look as if it were gone.
async fn read(env: &mut Env, session: &Session, web: &Place) -> Result<Vec<(Uuid, Deleted)>> {
    let listing = rest::recycle_bin(&session.transport, web, true, None, &mut env.stderr).await?;
    if let Some(short) = listing.stopped {
        return Err(SpoError::message(short));
    }
    let mut ids = HashSet::new();
    listing
        .items
        .iter()
        .map(|entry| {
            let entry = Deleted::read(entry);
            entry
                .id
                .as_deref()
                .and_then(|id| Uuid::parse_str(id).ok())
                .filter(|id| ids.insert(*id))
                .map(|id| (id, entry))
                .ok_or_else(|| {
                    SpoError::message("SharePoint did not give each entry an id of its own")
                })
        })
        .collect()
}

/// Stops unless SharePoint treats the sign-in as an administrator of the site:
/// for anybody else it may leave out entries, and does not say so.
async fn administrator(env: &mut Env, session: &Session, web: &Place) -> Result<()> {
    let user = rest::current_user(&session.transport, web, &mut env.stderr).await?;
    if user.get("IsSiteAdmin").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    Err(SpoError::message(
        "SharePoint does not say that this sign-in is an administrator of the site, and may leave \
         out what other people deleted",
    ))
}

impl Ready {
    /// The entries to delete, the oldest first, and how many stay because they
    /// are too new or have no date.
    fn choose(
        &self,
        all: Vec<(Uuid, Deleted)>,
        now: Timestamp,
    ) -> (Vec<(Uuid, Deleted)>, usize, usize) {
        let (mut new, mut undated) = (0, 0);
        let mut chosen: Vec<(Option<Timestamp>, Uuid, Deleted)> = Vec::new();
        for (id, entry) in all {
            if self
                .stage
                .is_some_and(|stage| entry.stage() != Some(i64::from(stage)))
            {
                continue;
            }
            let date: Option<Timestamp> = entry.deleted.as_deref().and_then(|at| at.parse().ok());
            if let Some(days) = self.days {
                let age = SignedDuration::from_hours(24 * i64::from(days));
                match date {
                    Some(date) if now.duration_since(date) > age => {}
                    Some(_) => {
                        new += 1;
                        continue;
                    }
                    None => {
                        undated += 1;
                        continue;
                    }
                }
            }
            chosen.push((date, id, entry));
        }
        chosen.sort_by_key(|(date, id, _)| (*date, *id));
        (
            chosen
                .into_iter()
                .map(|(_, id, entry)| (id, entry))
                .collect(),
            new,
            undated,
        )
    }

    pub async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
        approval: &Approval,
    ) -> Result<Outcome> {
        let web = super::site::place(session, &self.site)?;
        let address = web.address(session.hosts()?);
        if !web.path.is_root() && web.path.site_collection().as_ref() != Some(&web.path) {
            return refuse(
                "the recycle bin belongs to the whole site with all its subsites. Give the \
                 address of the site itself",
            );
        }
        administrator(env, session, &web)
            .await
            .map_err(|error| error.context("nothing was sent"))?;
        let all = read(env, session, &web).await.map_err(|error| {
            error.context(
                "nothing was sent, because the recycle bin of the whole site could not be read",
            )
        })?;
        let whole = all.len();
        let (chosen, new, undated) = self.choose(all, env.clock.now());
        if chosen.is_empty() {
            return refuse(&match whole {
                0 => "the recycle bin is empty".to_owned(),
                _ => format!("none of the {whole} entries in the recycle bin is one to delete"),
            });
        }
        let (ids, chosen): (Vec<Uuid>, Vec<Deleted>) = chosen.into_iter().unzip();
        let wanted: HashSet<Uuid> = ids.iter().copied().collect();
        let bytes = |entries: &[&Deleted]| {
            entries.iter().fold(0u64, |sum, entry| {
                sum.saturating_add(entry.size.unwrap_or(0))
            })
        };
        let every: Vec<&Deleted> = chosen.iter().collect();
        let total = bytes(&every);
        let mut effects = vec![format!(
            "Deletes {} entries, {} together, from the recycle bin of {address} and all its \
             subsites, for good. Nobody can bring them back",
            chosen.len(),
            amount(total)
        )];
        for (stage, name, counts) in [
            (
                Some(1),
                "first",
                ", which count toward the storage of the site",
            ),
            // A deleted subsite does count (Docs).
            (
                Some(2),
                "second",
                ", which do not, unless they are subsites",
            ),
            (None, "unknown", ""),
        ] {
            let held: Vec<&Deleted> = chosen
                .iter()
                .filter(|entry| entry.stage() == stage)
                .collect();
            if !held.is_empty() {
                effects.push(format!(
                    "In the {name} stage: {}, {}{counts}",
                    held.len(),
                    amount(bytes(&held))
                ));
            }
        }
        let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for entry in &chosen {
            *kinds.entry(entry.kind()).or_default() += 1;
        }
        let kinds: Vec<String> = kinds
            .iter()
            .map(|(kind, count)| format!("{kind}: {count}"))
            .collect();
        effects.push(format!("By kind: {}", kinds.join(", ")));
        let dates: Vec<&str> = chosen
            .iter()
            .filter_map(|entry| entry.deleted.as_deref())
            .collect();
        if let (Some(first), Some(last)) = (dates.first(), dates.last()) {
            effects.push(format!("Deleted between {first} and {last}"));
        }
        let mut largest = every.clone();
        largest.sort_by_key(|entry| std::cmp::Reverse(entry.size));
        for entry in largest.iter().take(5) {
            effects.push(format!(
                "Among the largest: {} \"{}/{}\", {}",
                entry.kind(),
                entry.folder.as_deref().unwrap_or_default(),
                entry
                    .name
                    .as_deref()
                    .or(entry.title.as_deref())
                    .unwrap_or("[no name]"),
                entry.size.map_or("size not known".to_owned(), amount)
            ));
        }
        let stays = whole - chosen.len();
        if stays > 0 {
            effects.push(format!("{stays} other entries stay in the bin"));
        }
        effects.push("What is deleted from now on stays in the bin".to_owned());
        let mut warnings = Vec::new();
        let unsized_entries = chosen.iter().filter(|entry| entry.size.is_none()).count();
        if unsized_entries > 0 {
            warnings.push(format!(
                "SharePoint gave no size for {unsized_entries} entries, so the space is a part"
            ));
        }
        if undated > 0 {
            warnings.push(format!(
                "SharePoint gave no date for {undated} entries, so they stay"
            ));
        }
        let mut bodies: Vec<Value> = ids
            .chunks(AT_ONCE)
            .map(|ids| json!({"ids": ids.iter().map(Uuid::to_string).collect::<Vec<_>>()}))
            .collect();
        let rest_of_them = bodies.split_off(1);
        let first = bodies.remove(0);
        let mut preflight = vec![format!("the recycle bin has {whole} entries")];
        if let Some(days) = self.days {
            preflight.push(format!("{new} were deleted in the last {days} days"));
        }
        let plan = WritePlan::new(
            session,
            PlanInput {
                command: NEED.command,
                route: WriteRoute::EmptyBin { web: web.clone() },
                body: first,
                // The ids name what goes, and SharePoint refuses a request with
                // one that it does not have (Observed).
                if_match: None,
                version: None,
                content: None,
                effects,
                warnings,
                preflight,
            },
        )?
        .and_then(&rest_of_them)?
        .affects_everyone(&address);
        let progress = safety::begin(env, options, session, approval, plan)
            .await
            .map_err(|error| {
                if super::restore::names_no_entry(&error) {
                    error.context(
                        "nothing was deleted, because at least one of the entries has left the \
                         recycle bin since the plan was made. Run the command again for a new plan",
                    )
                } else {
                    error
                }
            })?;
        let sent = match progress {
            Progress::Done(outcome) => return Ok(outcome),
            Progress::Sent(sent) => sent,
        };
        // Somebody who is no administrator any more could be shown less.
        let after = match administrator(env, session, &web).await {
            Ok(()) => read(env, session, &web).await,
            Err(error) => Err(error),
        };
        let left = after.as_ref().ok().map(|all| {
            let still: HashMap<Uuid, Option<i64>> = all
                .iter()
                .filter(|(id, _)| wanted.contains(id))
                .map(|(id, entry)| (*id, entry.stage()))
                .collect();
            let second = still.values().filter(|stage| **stage == Some(2)).count();
            (still.len(), second)
        });
        let check = compare(
            &sent.answer,
            &after.map(|_| left.unwrap_or_default()),
            ids.len(),
        );
        let gone = left.map(|(still, _)| ids.len() - still);
        let fields = vec![
            ("Site", address.clone()),
            ("Asked for", format!("{} entries", ids.len())),
            (
                "Gone",
                gone.map_or("not known".to_owned(), |gone| format!("{gone} entries")),
            ),
        ];
        let result = json!({
            "webUrl": address,
            "entries": ids.len(),
            "bytes": total,
            "gone": gone,
            "left": left.map(|(still, _)| still),
        });
        safety::report(env, options, sent, &check, Some(result), fields)
    }
}

/// What the bin shows afterwards: how many of the entries are still there, and
/// how many of those are in the second stage.
fn compare(answer: &WriteAnswer, after: &Result<(usize, usize)>, all: usize) -> Check {
    let said = match answer {
        WriteAnswer::Accepted(_) => "SharePoint accepted the request".to_owned(),
        WriteAnswer::Unclear(reason) => format!("not everything got a clear answer ({reason})"),
    };
    match (answer, after) {
        (_, Err(error)) => Check::Unverified(format!(
            "{said}, but the recycle bin could not be read afterwards: {error}"
        )),
        (WriteAnswer::Accepted(_), Ok((0, _))) => Check::Verified,
        (WriteAnswer::Unclear(_), Ok((0, _))) => Check::Unverified(format!(
            "{said}. All {all} entries have left the recycle bin. This command may have deleted \
             them, or someone else, and somebody may have restored one"
        )),
        (_, Ok((still, second))) => {
            let mut text =
                format!("{said}, but {still} of the {all} entries are still in the recycle bin");
            if *second > 0 {
                text.push_str(&format!(
                    ", {second} of them in the second stage. 'spo recycle-bin empty SITE --stage \
                     2' deletes those"
                ));
            }
            match answer {
                WriteAnswer::Accepted(_) => Check::Different(text),
                WriteAnswer::Unclear(_) => Check::Unverified(text),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_amount_is_easy_to_read() {
        for (bytes, text) in [
            (0, "0 bytes"),
            (1023, "1023 bytes"),
            (1536, "1.5 KB"),
            (26_214_960, "25.0 MB"),
            (3 << 30, "3.0 GB"),
            (5 << 50, "5120.0 TB"),
        ] {
            assert_eq!(amount(bytes), text);
        }
    }
}
