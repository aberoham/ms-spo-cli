//! `admin version-report`: SharePoint's own list of the old versions in a
//! site, which it writes into a CSV file there.

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::admin_write::{judge, not_read};
use super::group_write::{refuse, stand_in};
use super::version_what_if::{self, ShowArgs};
use super::{deliver, Completeness, Human, Session};
use crate::capability::{Need, SHAREPOINT_ADMIN};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::output::OutputOptions;
use crate::path::{Place, ServerRelativePath, Typed};
use crate::routes::{version_report_job, WriteRoute};
use crate::safety::{self, Approval, PlanInput, Progress, WritePlan};
use crate::surface::admin::{self, ReportState};
use crate::token::Access;

const fn need(command: &'static str, access: Access) -> Need {
    Need {
        command,
        access,
        resources: &[Resource::Admin],
        graph: &[],
        sharepoint: SHAREPOINT_ADMIN,
        role: Some("SharePoint Administrator"),
        per_site: false,
    }
}

pub const START: Need = need("admin version-report start", Access::Admin);
pub const STATUS: Need = need("admin version-report status", Access::AdminRead);

#[derive(Debug, Clone, Subcommand)]
pub enum VersionReportCommand {
    #[command(
        about = "Have SharePoint list the old versions of a site in a CSV file",
        long_about = "\
Have SharePoint write a list of the old versions in a site into a new CSV file \
in that site: for each one its size, who made it and when, and when it would \
expire. Nothing is deleted.

FILE says where: the address or path of a file that does not exist yet, in a \
library of the site. The report is about the whole site collection. The \
report holds the names of all files and of the people who changed them. In our \
tests SharePoint let only the administrators of the site open it, but Microsoft \
advises to choose a folder that few people can open.

SharePoint makes the report in the background. That takes from minutes to days, and \
deleting the file stops it. \
'spo admin version-report status' shows how far it is.",
        after_help = "\
Examples:
  spo admin version-report start '/sites/finance/Private/versions.csv' --dry-run
  spo admin version-report start '/sites/finance/Private/versions.csv' --yes"
    )]
    Start(ReportFile),
    #[command(
        about = "Show whether a list of old versions is finished",
        long_about = "\
Show how far SharePoint is with a report that 'spo admin version-report start' \
asked for. Until it is finished the file holds only a part of the versions, and \
the command exits 4.",
        after_help = "\
Examples:
  spo admin version-report status '/sites/finance/Private/versions.csv'
  spo admin version-report status '/sites/finance/Private/versions.csv' --json"
    )]
    Status(ReportFile),
    #[command(
        about = "Show what a downloaded report says, and what trimming would free",
        long_about = "\
Read a version report that was downloaded to this computer, and show what \
different rules would delete, side by side: by age, by number, and by \
Microsoft's automatic limits. --by type and --by age show where the space is. \
Nothing is sent, and nothing is deleted.

Age counts from the day on which a version became an old one. A rule by age \
also counts everything from before 2023, because SharePoint then deletes \
that whatever the number of days. The size is that of the whole versions; how \
much of it SharePoint gives back can differ.",
        after_help = "\
Examples:
  spo file download '/sites/finance/Private/versions.csv' --out versions.csv
  spo admin version-report show versions.csv
  spo admin version-report show versions.csv --keep 5 --keep 20 --older-than-days 400
  spo admin version-report show versions.csv --by type"
    )]
    Show(ShowArgs),
}

#[derive(Debug, Clone, Args)]
pub struct ReportFile {
    #[arg(value_name = "FILE", help = "Address or path of the CSV file")]
    file: String,
}

pub enum Ready {
    Start(Typed),
    Status(Typed),
}

impl VersionReportCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Start(_) => START.command,
            Self::Status(_) => STATUS.command,
            Self::Show(_) => version_what_if::NAME,
        }
    }

    pub fn check(self) -> Result<Ready> {
        let file = |on: &ReportFile| Typed::parse("FILE", &on.file)?.site("FILE");
        Ok(match self {
            Self::Start(on) => Ready::Start(file(&on)?),
            Self::Status(on) => Ready::Status(file(&on)?),
            // `cli::run` takes it before anybody is signed in.
            Self::Show(_) => return Err(SpoError::message("this command needs no sign-in")),
        })
    }
}

/// The addresses of the site collection and of the file.
fn addresses(session: &Session, typed: &Typed) -> Result<(String, String)> {
    let file = super::site::place(session, typed)?;
    let site = match file.path.site_collection() {
        Some(site) => site,
        None => ServerRelativePath::root(),
    };
    let inside = file.path.below(&site).unwrap_or_default();
    let csv = inside
        .last()
        .is_some_and(|name| name.to_lowercase().ends_with(".csv"));
    if inside.len() < 2 || !csv {
        return refuse(
            "FILE must be a file in a library, with a name that ends in .csv, such as \
             /sites/finance/Private/versions.csv",
        );
    }
    let hosts = session.hosts()?;
    let site = Place {
        resource: file.resource,
        path: site,
    };
    Ok((site.address(hosts), file.address(hosts)))
}

impl Ready {
    pub async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
        approval: &Approval,
    ) -> Result<Outcome> {
        match self {
            Self::Start(typed) => start(env, options, session, approval, &typed).await,
            Self::Status(typed) => status(env, options, session, &typed).await,
        }
    }
}

fn result(site: &str, file: &str, state: Option<&ReportState>) -> Value {
    json!({
        "site": site,
        "file": file,
        "state": state.map(ReportState::word),
        "error": match state {
            Some(ReportState::Failed(why)) => why.as_deref(),
            _ => None,
        },
    })
}

fn failed(why: Option<&str>) -> String {
    format!(
        "SharePoint could not finish the report: {}",
        why.unwrap_or("it did not say why")
    )
}

async fn status(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    typed: &Typed,
) -> Result<Outcome> {
    let (site, file) = addresses(session, typed)?;
    let state = admin::version_report(&session.transport, &site, &file, &mut env.stderr).await?;
    let mut completeness = Completeness::default();
    match &state {
        ReportState::Completed => {}
        ReportState::None => {
            return Err(SpoError::message(
                "SharePoint knows no version report for that file. 'spo admin version-report \
                 start' asks for one",
            ))
        }
        ReportState::InProgress => completeness
            .reasons
            .push("SharePoint is still writing the report".to_owned()),
        ReportState::Failed(why) => completeness.reasons.push(failed(why.as_deref())),
    }
    let fields = vec![
        ("Site", site.clone()),
        ("File", file.clone()),
        ("State", state.word().to_owned()),
    ];
    deliver(
        env,
        options,
        result(&site, &file, Some(&state)),
        1,
        &completeness,
        Human::Fields(fields),
    )
}

async fn start(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    approval: &Approval,
    typed: &Typed,
) -> Result<Outcome> {
    let (site, file) = addresses(session, typed)?;
    let free = async |env: &mut Env| -> Result<()> {
        let state = admin::version_report(&session.transport, &site, &file, &mut env.stderr)
            .await
            .map_err(|error| error.context("nothing was sent"))?;
        if state == ReportState::None {
            return Ok(());
        }
        Err(SpoError::AlreadyExists(
            "nothing was sent, because there is a version report in that file already. Choose \
             another name"
                .to_owned(),
        ))
    };
    free(env).await?;
    let plan = WritePlan::new(
        session,
        PlanInput {
            command: START.command,
            route: WriteRoute::StartVersionReport,
            body: version_report_job(&site, &file)?,
            if_match: None,
            version: Some(stand_in(&json!([site, file]))),
            content: None,
            effects: vec![
                format!("Has SharePoint list the old versions of all files in {site}"),
                format!("Into a new file: {file}"),
                "Deletes no version, and changes no file that is there".to_owned(),
                "SharePoint works on it in the background, for minutes or for days. To stop it, \
                 delete the file"
                    .to_owned(),
            ],
            warnings: vec![
                "the report has the names of all files and of the people who changed them. Choose a \
                 folder that few people can open"
                    .to_owned(),
            ],
            preflight: vec!["SharePoint knows no version report in that file".to_owned()],
        },
    )?;
    let sent = match safety::begin_after(env, options, session, approval, plan, free).await? {
        Progress::Done(outcome) => return Ok(outcome),
        Progress::Sent(sent) => sent,
    };
    let state = admin::version_report(&session.transport, &site, &file, &mut env.stderr).await;
    let check = match &state {
        Err(error) => not_read(&sent.answer, error),
        Ok(ReportState::InProgress | ReportState::Completed) => judge(&sent.answer, &[]),
        Ok(ReportState::None) => judge(
            &sent.answer,
            &["SharePoint knows no report in that file".to_owned()],
        ),
        Ok(ReportState::Failed(why)) => judge(&sent.answer, &[failed(why.as_deref())]),
    };
    let state = state.ok();
    let fields = vec![
        ("Site", site.clone()),
        ("File", file.clone()),
        (
            "State",
            state
                .as_ref()
                .map_or("unknown", ReportState::word)
                .to_owned(),
        ),
        (
            "Follow it",
            format!("spo admin version-report status {file}"),
        ),
    ];
    let shown = result(&site, &file, state.as_ref());
    safety::report(env, options, sent, &check, Some(shown), fields)
}
