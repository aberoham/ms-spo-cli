//! `admin version-report show`: what a finished report says, from the file on
//! this computer. Nothing is sent.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use jiff::{SignedDuration, Timestamp};
use serde_json::{json, Value};

use super::{deliver, Completeness, Human};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::output::{sanitize, OutputOptions};

pub const NAME: &str = "admin version-report show";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum By {
    /// What different rules would delete, side by side
    Rule,
    /// The kinds of files, the largest first
    Type,
    /// How long ago a version became an old one
    Age,
}

#[derive(Debug, Clone, Args)]
pub struct ShowArgs {
    #[arg(value_name = "PATH", help = "The report, downloaded to this computer")]
    path: PathBuf,
    #[arg(long, value_enum, default_value = "rule", help = "Which table to show")]
    by: By,
    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u16).range(30..=36500),
        help = "A rule: versions that have been old for more than N days [default: 90, 180, 365]"
    )]
    older_than_days: Vec<u16>,
    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u16).range(1..=50000),
        help = "A rule: all but the newest N old versions of each file [default: 10, 50, 100]"
    )]
    keep: Vec<u16>,
}

/// SharePoint deletes everything from before this day when it deletes by age
/// (Docs).
const ALWAYS_OLD: &str = "2023-01-01T00:00:00Z";

const AGES: &[(i64, &str)] = &[
    (30, "up to 30 days"),
    (90, "31 to 90 days"),
    (180, "91 to 180 days"),
    (365, "181 to 365 days"),
    (730, "1 to 2 years"),
    (i64::MAX, "more than 2 years"),
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Sum {
    versions: u64,
    bytes: u64,
}

impl Sum {
    fn add(&mut self, bytes: u64) {
        self.versions += 1;
        self.bytes = self.bytes.saturating_add(bytes);
    }
}

/// Where the columns are that this command reads.
struct Columns {
    document: usize,
    major: usize,
    minor: usize,
    file: usize,
    size: usize,
    old_since: usize,
    automatic: usize,
}

impl Columns {
    /// `.Compact` in a heading says that an empty cell repeats the one above
    /// (Observed).
    fn find(headings: &csv::StringRecord) -> Option<Self> {
        let at = |name: &str| {
            headings
                .iter()
                .position(|heading| heading.trim_start_matches('\u{feff}') == name)
        };
        Some(Self {
            document: at("DocId.Compact")?,
            major: at("MajorVersion")?,
            minor: at("MinorVersion")?,
            file: at("FileUrl.Compact")?,
            size: at("Size")?,
            old_since: at("SnapshotDate")?,
            automatic: at("AutomaticPolicyExpirationDate")?,
        })
    }
}

#[derive(Default)]
struct Read {
    all: Sum,
    unreadable: u64,
    minor: u64,
    /// The versions of each file: major, minor and size.
    files: HashMap<String, Vec<(u64, u64, u64)>>,
    types: BTreeMap<String, Sum>,
    ages: [Sum; AGES.len()],
    older: Vec<Sum>,
    automatic: Sum,
}

fn read(path: &Path, days: &[u16], now: Timestamp) -> Result<Read> {
    let wrong = |what: &str| SpoError::message(format!("{}: {what}", path.display()));
    let mut rows = csv::Reader::from_path(path)
        .map_err(|error| wrong(&format!("it could not be opened: {error}")))?;
    let headings = rows
        .headers()
        .map_err(|_| wrong("it is not a CSV file in UTF-8"))?;
    let columns = Columns::find(headings)
        .ok_or_else(|| wrong("it does not have the columns of a version report from SharePoint"))?;
    let always_old: Timestamp = ALWAYS_OLD.parse().expect("a date");
    let mut read = Read {
        older: vec![Sum::default(); days.len()],
        ..Read::default()
    };
    let (mut document, mut kind) = (String::new(), String::new());
    for row in rows.records() {
        // A report that is still being written can end in half a row.
        let Ok(row) = row else {
            read.unreadable += 1;
            // It may have named another file, so nothing is carried past it.
            document.clear();
            kind.clear();
            continue;
        };
        let cell = |at: usize| row.get(at).unwrap_or_default();
        if !cell(columns.document).is_empty() {
            document = cell(columns.document).to_owned();
        }
        if !cell(columns.file).is_empty() {
            kind = kind_of(cell(columns.file));
        }
        let date = |at: usize| cell(at).parse::<Timestamp>().ok();
        let numbers = (
            cell(columns.major).parse::<u64>(),
            cell(columns.minor).parse::<u64>(),
            cell(columns.size).parse::<u64>(),
        );
        let automatic = cell(columns.automatic);
        let expires = date(columns.automatic);
        let (Some(since), (Ok(major), Ok(minor), Ok(bytes))) = (date(columns.old_since), numbers)
        else {
            read.unreadable += 1;
            continue;
        };
        if document.is_empty() || kind.is_empty() || (!automatic.is_empty() && expires.is_none()) {
            read.unreadable += 1;
            continue;
        }
        read.all.add(bytes);
        read.types.entry(kind.clone()).or_default().add(bytes);
        let age = now.duration_since(since);
        let slot = AGES
            .iter()
            .position(|(days, _)| age <= whole_days(*days))
            .unwrap_or(AGES.len() - 1);
        read.ages[slot].add(bytes);
        for (sum, days) in read.older.iter_mut().zip(days) {
            if age > whole_days(i64::from(*days)) || since < always_old {
                sum.add(bytes);
            }
        }
        if expires.is_some_and(|expires| expires <= now) {
            read.automatic.add(bytes);
        }
        match read.files.get_mut(&document) {
            Some(versions) => versions.push((major, minor, bytes)),
            None => {
                read.files
                    .insert(document.clone(), vec![(major, minor, bytes)]);
            }
        }
        if minor != 0 {
            read.minor += 1;
        }
    }
    for versions in read.files.values_mut() {
        versions.sort_unstable_by(|one, other| other.cmp(one));
    }
    Ok(read)
}

/// What goes if the newest `keep` published versions stay: the next one, and
/// everything older. The drafts made since then stay (Observed). The report
/// does not have the current version. If that is a draft, one published
/// version more stays than is counted here.
fn beyond(versions: &[(u64, u64, u64)], keep: u16) -> &[(u64, u64, u64)] {
    let mut published = versions.iter().enumerate().filter(|(_, one)| one.1 == 0);
    match published.nth(usize::from(keep)) {
        Some((first, _)) => &versions[first..],
        None => &[],
    }
}

fn whole_days(days: i64) -> SignedDuration {
    SignedDuration::from_secs(days.saturating_mul(24 * 60 * 60))
}

/// The ending of a file's name, in small letters. What comes after a dot in the
/// middle of a name is none.
fn kind_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    match name.rsplit_once('.') {
        Some((_, ending))
            if (1..=10).contains(&ending.chars().count())
                && !ending.contains(char::is_whitespace) =>
        {
            ending.to_lowercase()
        }
        _ => "(none)".to_owned(),
    }
}

fn chosen(typed: Vec<u16>, otherwise: &[u16]) -> Vec<u16> {
    let mut all = if typed.is_empty() {
        otherwise.to_vec()
    } else {
        typed
    };
    all.sort_unstable();
    all.dedup();
    all
}

/// Megabytes, and the same in gigabytes where that is easier to read.
fn together(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1_048_576.0;
    if megabytes < 1024.0 {
        format!("{megabytes:.1}")
    } else {
        format!("{megabytes:.1} ({:.1} GB)", megabytes / 1024.0)
    }
}

pub fn run(env: &mut Env, options: &OutputOptions, args: ShowArgs) -> Result<Outcome> {
    let headers: &[&str] = match args.by {
        By::Rule => &["RULE", "VERSIONS", "MB", "SHARE"],
        By::Type => &["TYPE", "VERSIONS", "MB", "SHARE"],
        By::Age => &["OLD FOR", "VERSIONS", "MB", "SHARE"],
    };
    crate::output::selected_indices(&options.select, headers)?;
    let days = chosen(args.older_than_days, &[90, 180, 365]);
    let keep = chosen(args.keep, &[10, 50, 100]);
    let read = read(&args.path, &days, env.clock.now())?;

    let mut rules: Vec<(Value, String, Sum)> = Vec::new();
    for (days, sum) in days.iter().zip(&read.older) {
        rules.push((
            json!({"olderThanDays": days}),
            format!("older than {days} days"),
            *sum,
        ));
    }
    for keep in keep {
        let mut sum = Sum::default();
        for (_, _, bytes) in read
            .files
            .values()
            .flat_map(|versions| beyond(versions, keep))
        {
            sum.add(*bytes);
        }
        rules.push((
            json!({"keep": keep}),
            format!("all but the newest {keep}"),
            sum,
        ));
    }
    rules.push((
        json!({"automatic": true}),
        "expired by the automatic limits".to_owned(),
        read.automatic,
    ));
    let mut types: Vec<(&String, &Sum)> = read.types.iter().collect();
    types.sort_by_key(|(_, sum)| std::cmp::Reverse(sum.bytes));

    let of = |mut entry: Value, sum: &Sum| {
        entry["versions"] = sum.versions.into();
        entry["bytes"] = sum.bytes.into();
        entry
    };
    let result = json!({
        "versions": read.all.versions,
        "bytes": read.all.bytes,
        "files": read.files.len(),
        "rules": rules.iter().map(|(rule, _, sum)| of(rule.clone(), sum)).collect::<Vec<_>>(),
        "types": types.iter().map(|(kind, sum)| of(json!({"type": kind}), sum)).collect::<Vec<_>>(),
        "ages": AGES.iter().zip(&read.ages)
            .map(|((_, name), sum)| of(json!({"oldFor": name}), sum)).collect::<Vec<_>>(),
    });
    let megabytes = |bytes: u64| format!("{:.1}", bytes as f64 / 1_048_576.0);
    let line = |name: &str, sum: &Sum| {
        let share = match read.all.bytes {
            0 => String::new(),
            all => format!("{:.0}%", sum.bytes as f64 * 100.0 / all as f64),
        };
        vec![
            sanitize(name),
            sum.versions.to_string(),
            megabytes(sum.bytes),
            share,
        ]
    };
    let rows = match args.by {
        By::Rule => rules.iter().map(|(_, name, sum)| line(name, sum)).collect(),
        By::Type => types.iter().map(|(name, sum)| line(name, sum)).collect(),
        By::Age => AGES
            .iter()
            .zip(&read.ages)
            .map(|((_, name), sum)| line(name, sum))
            .collect(),
    };
    let mut reasons = Vec::new();
    if read.unreadable > 0 {
        reasons.push(format!(
            "{} rows of the report could not be read, and are not counted",
            read.unreadable
        ));
    }
    if read.minor > 0 {
        reasons.push(format!(
            "{} versions are drafts. The report does not say whether the current version of a file is \
             one, and if so, rules that keep the newest delete less than shown",
            read.minor
        ));
    }
    deliver(
        env,
        options,
        result,
        1,
        &Completeness {
            reasons,
            note: Some("versions that a retention policy or a hold keeps are counted too"),
            unknown: Some(
                "the file does not say whether SharePoint had finished it. 'spo admin \
                 version-report status' does. In an unfinished one the shares are wrong too, \
                 because SharePoint does not take the files in a random order",
            ),
            ..Completeness::default()
        },
        Human::Table {
            about: vec![
                ("Old versions", read.all.versions.to_string()),
                ("MB together", together(read.all.bytes)),
            ],
            headers,
            rows,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ending_is_one_only_if_it_looks_like_one() {
        for (path, kind) in [
            ("Shared Documents/a.DOCX", "docx"),
            ("Shared Documents/5x3_insert.final comp", "(none)"),
            ("Shared Documents/a.averylongending", "(none)"),
            ("Shared Documents/a.", "(none)"),
            ("Shared.Documents/a", "(none)"),
        ] {
            assert_eq!(kind_of(path), kind, "{path}");
        }
        assert_eq!(together(150 << 20), "150.0");
        assert_eq!(together(3 << 30), "3072.0 (3.0 GB)");
    }
}
