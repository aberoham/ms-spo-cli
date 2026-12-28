//! Documentation that states facts about the code is compared with it.
//! `SPO_UPDATE_DOCS=1 cargo test --test documents` rewrites the generated
//! parts.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use ms_spo_cli::auth::{graph_permissions, sharepoint_permission};
use ms_spo_cli::capability;
use ms_spo_cli::token::Access;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path))
        .unwrap()
        .replace("\r\n", "\n")
}

/// Compares, or writes when asked to.
fn agree(path: &str, wanted: &str) {
    if std::env::var_os("SPO_UPDATE_DOCS").is_some() {
        std::fs::write(root().join(path), wanted).unwrap();
        return;
    }
    assert!(
        std::fs::read_to_string(root().join(path)).is_ok() && read(path) == wanted,
        "{path} is out of date; run SPO_UPDATE_DOCS=1 cargo test --test documents"
    );
}

/// The option as typed, with its value's name.
fn shown(argument: &clap::Arg) -> String {
    let names: Vec<String> = argument
        .get_value_names()
        .unwrap_or_default()
        .iter()
        .map(|name| format!("<{name}>"))
        .collect();
    let value = if argument.get_action().takes_values() {
        names.join(" ")
    } else {
        String::new()
    };
    let flag = match (argument.get_short(), argument.get_long()) {
        (Some(short), Some(long)) => format!("-{short}, --{long}"),
        (None, Some(long)) => format!("--{long}"),
        _ => return value,
    };
    format!("{flag} {value}").trim_end().to_owned()
}

fn options<'a>(out: &mut String, arguments: impl Iterator<Item = &'a clap::Arg>) {
    let rows: Vec<String> = arguments
        .filter(|argument| !argument.is_hide_set())
        .filter(|argument| !matches!(argument.get_id().as_str(), "help" | "version"))
        .map(|argument| {
            let help = argument
                .get_help()
                .map(ToString::to_string)
                .unwrap_or_default();
            let variable = argument
                .get_env()
                .map(|name| format!(" (`{}`)", name.to_string_lossy()))
                .unwrap_or_default();
            format!(
                "| `{}` | {}{variable} |",
                shown(argument),
                help.replace('|', "\\|")
            )
        })
        .collect();
    if !rows.is_empty() {
        write!(out, "| Option | |\n|---|---|\n{}\n\n", rows.join("\n")).unwrap();
    }
}

fn section(out: &mut String, command: &clap::Command, path: &str) {
    let children: Vec<&clap::Command> = command
        .get_subcommands()
        .filter(|child| child.get_name() != "help" && !child.is_hide_set())
        .collect();
    for child in &children {
        section(out, child, &format!("{path} {}", child.get_name()));
    }
    if !children.is_empty() {
        return;
    }
    let about = command
        .get_long_about()
        .or(command.get_about())
        .map(ToString::to_string)
        .unwrap_or_default();
    write!(
        out,
        "## `{path}`\n\n{}\n\n",
        about.trim().replace(
            "http://localhost:<port>/callback",
            "`http://localhost:<port>/callback`"
        )
    )
    .unwrap();
    options(
        out,
        command
            .get_arguments()
            .filter(|argument| !argument.is_global_set()),
    );
    if let Some(help) = command.get_after_help() {
        write!(out, "```text\n{}\n```\n\n", help.to_string().trim()).unwrap();
    }
}

#[test]
fn the_command_reference_matches_the_commands() {
    let command = ms_spo_cli::cli::command();
    let mut out = String::from(
        "# Command reference\n\nGenerated from the commands' own help by `tests/documents.rs`. \
         Do not edit it.\n\n",
    );
    section(&mut out, &command, "spo");
    out.push_str("## Options for every command\n\n");
    options(
        &mut out,
        command
            .get_arguments()
            .filter(|argument| argument.is_global_set()),
    );
    out.push_str(
        "Give `--json` or `--plain`, not both. No option or variable changes which \
                  service is called.\n",
    );
    agree("docs/command-reference.md", &out);
}

/// Every command, option and variable that exists is in the manual page, which
/// also describes commands that are still to come.
#[test]
fn the_manual_page_names_every_command_and_option() {
    fn check(command: &clap::Command, path: &str, page: &str, missing: &mut Vec<String>) {
        let children: Vec<&clap::Command> = command
            .get_subcommands()
            .filter(|child| child.get_name() != "help" && !child.is_hide_set())
            .collect();
        let tag = format!(".It Cm {path}");
        let is_named = page
            .lines()
            .any(|line| line == tag || line.starts_with(&format!("{tag} ")));
        if children.is_empty() && !is_named {
            missing.push(tag);
        }
        for argument in command.get_arguments().filter(|arg| !arg.is_hide_set()) {
            let option = argument.get_long().map(|name| format!("Fl Fl {name}"));
            let variable = argument
                .get_env()
                .map(|name| format!("Ev {}", name.to_string_lossy()));
            for wanted in option.into_iter().chain(variable) {
                let is_there = page.match_indices(&wanted).any(|(at, _)| {
                    !page[at + wanted.len()..]
                        .starts_with(|next: char| next.is_alphanumeric() || "-_".contains(next))
                });
                if !is_there {
                    missing.push(format!("{path}: {wanted}"));
                }
            }
        }
        for child in children {
            let path = format!("{path} {}", child.get_name());
            check(child, path.trim_start(), page, missing);
        }
    }
    let mut command = ms_spo_cli::cli::command();
    command.build();
    let mut missing = Vec::new();
    check(&command, "", &read("man/spo.1"), &mut missing);
    assert!(missing.is_empty(), "man/spo.1 lacks {missing:#?}");
}

#[test]
fn the_table_of_needs_matches_the_declarations() {
    let least = |permissions: &[&str]| {
        permissions
            .first()
            .map_or_else(|| "–".to_owned(), |name| format!("`{name}`"))
    };
    let mut table = String::from(
        "| Command | Level | Graph | SharePoint | Role | Your own access to the site |\n\
         |---|---|---|---|---|---|\n",
    );
    for need in capability::needs() {
        writeln!(
            table,
            "| `{}` | `{}` | {} | {} | {} | {} |",
            need.command,
            need.access.as_str(),
            least(need.graph),
            least(need.sharepoint),
            need.role.unwrap_or("–"),
            if need.per_site { "yes" } else { "–" },
        )
        .unwrap();
    }
    let text = read("docs/auth.md");
    let (before, rest) = text.split_once("<!-- needs:start -->\n").unwrap();
    let (_, after) = rest.split_once("<!-- needs:end -->").unwrap();
    agree(
        "docs/auth.md",
        &format!("{before}<!-- needs:start -->\n{table}<!-- needs:end -->{after}"),
    );
}

/// The registration script grants what a sign-in at that level, or a lower
/// one, asks for.
#[test]
fn the_registration_script_grants_what_each_level_asks_for() {
    let script = read("contrib/create-spo-app.sh");
    let levels = [
        (Access::Read, &[Access::Read][..]),
        (Access::Write, &[Access::Read, Access::Write]),
        (Access::AdminRead, &[Access::Read, Access::AdminRead]),
        (
            Access::Admin,
            &[
                Access::Read,
                Access::Write,
                Access::AdminRead,
                Access::Admin,
            ],
        ),
    ];
    for (level, included) in levels {
        let block = script
            .split_once(&format!("\n  {})\n", level.as_str()))
            .unwrap()
            .1
            .split_once(";;")
            .unwrap()
            .0;
        let value = |name: &str| {
            block
                .split_once(&format!("{name}="))
                .unwrap()
                .1
                .lines()
                .next()
                .unwrap()
                .trim_matches('"')
                .to_owned()
        };
        let mut wanted: Vec<&str> = included
            .iter()
            .flat_map(|level| graph_permissions(*level))
            .copied()
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        let graph = value("graph_scope_names");
        let mut granted: Vec<&str> = graph.split(' ').collect();
        granted.sort_unstable();
        assert_eq!(granted, wanted, "{}", level.as_str());
        assert_eq!(value("sharepoint_scope"), sharepoint_permission(level));
    }
}

#[test]
fn links_between_documents_lead_somewhere() {
    let mut files: Vec<String> = [
        "README.md",
        "AGENTS.md",
        "CHANGELOG.md",
        "CONTRIBUTING.md",
        "SECURITY.md",
        "SKILL.md",
    ]
    .map(str::to_owned)
    .to_vec();
    for entry in std::fs::read_dir(root().join("docs")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if name.ends_with(".md") {
            files.push(format!("docs/{name}"));
        }
    }
    let link = regex::Regex::new(r"\]\(([^)\s]+)\)").unwrap();
    for file in files {
        let text = read(&file);
        for found in link.captures_iter(&text) {
            let target = &found[1];
            if target.starts_with("http") {
                continue;
            }
            let (path, anchor) = target.split_once('#').unwrap_or((target, ""));
            let here = Path::new(&file).parent().unwrap();
            let path = if path.is_empty() {
                file.clone()
            } else {
                here.join(path).display().to_string()
            };
            assert!(root().join(&path).exists(), "{file}: {target}");
            if !anchor.is_empty() {
                let anchors: Vec<String> = read(&path)
                    .lines()
                    .filter(|line| line.starts_with('#'))
                    .map(|line| {
                        line.trim_start_matches('#')
                            .trim()
                            .to_lowercase()
                            .chars()
                            .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
                            .map(|c| if c == ' ' { '-' } else { c })
                            .collect()
                    })
                    .collect();
                assert!(anchors.iter().any(|a| a == anchor), "{file}: {target}");
            }
        }
    }
}
