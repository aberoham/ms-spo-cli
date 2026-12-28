//! `admin`: everything that needs a tenant role, kept under one word so
//! that the role is visible in the command.

use clap::Subcommand;
use serde_json::Value;

use super::{deliver, Completeness, Human, Session};
use crate::capability::{Need, GRAPH_SETTINGS};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::hosts::Resource;
use crate::output::OutputOptions;
use crate::surface::graph;
use crate::token::Access;

pub const NEEDS: &[Need] = &[Need {
    command: "admin settings get",
    access: Access::AdminRead,
    resources: &[Resource::Graph],
    graph: GRAPH_SETTINGS,
    sharepoint: &[],
    role: Some("SharePoint Administrator or Global Reader"),
    per_site: false,
}];

#[derive(Debug, Clone, Subcommand)]
pub enum AdminCommand {
    #[command(about = "Read the tenant's SharePoint and OneDrive settings")]
    Settings {
        #[command(subcommand)]
        command: SettingsCommand,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum SettingsCommand {
    #[command(
        about = "Show the tenant settings that Microsoft Graph offers",
        long_about = "\
Show the tenant-wide SharePoint and OneDrive settings that Microsoft Graph \
offers: sharing, site creation, storage limits, sync and retention. The \
SharePoint admin center has more.",
        after_help = "\
Examples:
  spo admin settings get
  spo admin settings get --json --results-only"
    )]
    Get,
}

impl AdminCommand {
    pub fn name(&self) -> &'static str {
        "admin settings get"
    }
}

pub async fn settings_get(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
) -> Result<Outcome> {
    let mut settings = graph::tenant_settings(&session.transport, &mut env.stderr).await?;
    let mut rows = Vec::new();
    if let Some(object) = settings.as_object_mut() {
        object.retain(|key, _| !key.starts_with("@odata"));
        if object.is_empty() {
            return Err(SpoError::message("Graph's answer held no settings"));
        }
        for (name, value) in object.iter() {
            let value = match value {
                Value::Null => String::new(),
                Value::String(text) => text.clone(),
                Value::Array(items) => items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .map_or_else(|| item.to_string(), str::to_owned)
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                other => other.to_string(),
            };
            rows.push(vec![name.clone(), value]);
        }
    }
    deliver(
        env,
        options,
        settings,
        1,
        &Completeness::default(),
        Human::Table {
            about: Vec::new(),
            headers: &["SETTING", "VALUE"],
            rows,
        },
    )
}
