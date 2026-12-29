//! Documentation that states facts about the code is compared with it.
//! `SPO_UPDATE_DOCS=1 cargo test --test documents` rewrites the generated
//! parts.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use ms_spo_cli::auth::{graph_permissions, sharepoint_permission};
use ms_spo_cli::capability;
use ms_spo_cli::hosts::Resource;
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

/// The text from the line `start` up to the next line that starts with one of
/// `ends`.
fn part<'a>(page: &'a str, start: &str, ends: &[&str]) -> Option<&'a str> {
    let mut offset = 0;
    let mut from = None;
    for line in page.split_inclusive('\n') {
        let text = line.trim_end();
        if let Some(from) = from {
            if ends.iter().any(|end| text.starts_with(end)) {
                return Some(&page[from..offset]);
            }
        } else if text == start || text.starts_with(&format!("{start} ")) {
            from = Some(offset);
        }
        offset += line.len();
    }
    from.map(|from| &page[from..])
}

/// Whether `text` has `wanted` and not just a longer name that starts with it.
fn names(text: &str, wanted: &str) -> bool {
    text.match_indices(wanted).any(|(at, _)| {
        !text[at + wanted.len()..]
            .starts_with(|next: char| next.is_alphanumeric() || "-_".contains(next))
    })
}

/// What the page does not say about the commands, options and variables that
/// exist.
fn missing_from(page: &str) -> Vec<String> {
    fn leaves(command: &clap::Command, path: &str, found: &mut Vec<(String, clap::Command)>) {
        let children: Vec<&clap::Command> = command
            .get_subcommands()
            .filter(|child| child.get_name() != "help" && !child.is_hide_set())
            .collect();
        if children.is_empty() {
            found.push((path.trim_start().to_owned(), command.clone()));
        }
        for child in children {
            leaves(child, &format!("{path} {}", child.get_name()), found);
        }
    }
    let lacks = |command: &clap::Command, global: bool, text: &str| -> Vec<String> {
        command
            .get_arguments()
            .filter(|argument| !argument.is_hide_set())
            .filter(|argument| {
                let everywhere = argument.is_global_set()
                    || matches!(argument.get_id().as_str(), "help" | "version");
                everywhere == global
            })
            .flat_map(|argument| {
                let long = argument.get_long().map(|name| format!("Fl Fl {name}"));
                let short = argument.get_short().map(|name| format!("Fl {name}"));
                long.into_iter().chain(short)
            })
            .filter(|wanted| !names(text, wanted))
            .collect()
    };
    let mut command = ms_spo_cli::cli::command();
    command.build();
    let section = |name: &str| part(page, &format!(".Sh {name}"), &[".Sh "]).unwrap_or_default();
    let mut missing = lacks(&command, true, section("GLOBAL OPTIONS"));
    let mut found = Vec::new();
    leaves(&command, "", &mut found);
    for (path, command) in found {
        let Some(entry) = part(
            section("COMMANDS"),
            &format!(".It Cm {path}"),
            &[".It Cm ", ".El"],
        ) else {
            missing.push(path);
            continue;
        };
        // The options that name a target are explained once for the commands
        // that take one.
        let takes_target = command
            .get_arguments()
            .any(|argument| argument.get_long() == Some("library"));
        let shared = if takes_target {
            section("NAMING A TARGET")
        } else {
            ""
        };
        let text = format!("{entry}{shared}");
        let options = lacks(&command, false, &text);
        missing.extend(options.iter().map(|option| format!("{path}: {option}")));
    }
    let variables = ms_spo_cli::env::FLAG_VARIABLES.iter();
    missing.extend(
        variables
            .chain(&["SPO_CONFIG_DIR"])
            .map(|name| format!(".It Ev {name}"))
            .filter(|wanted| !names(section("ENVIRONMENT"), wanted)),
    );
    missing
}

/// Every command that has an entry or an example in the manual page exists.
/// The section on what is planned has no entries.
#[test]
fn the_manual_page_describes_no_command_that_does_not_exist() {
    let page = read("man/spo.1").replace("\\-", "-");
    let start = page.find(".Sh COMMANDS").expect("the commands");
    let end = page.find(".Sh GLOBAL OPTIONS").expect("the options");
    let reference = read("docs/command-reference.md");
    let mut seen = 0;
    for entry in page[start..end]
        .lines()
        .filter_map(|line| line.strip_prefix(".It Cm "))
    {
        let command: Vec<&str> = entry
            .split(' ')
            .take_while(|word| !["Ar", "Oo", "Fl"].contains(word))
            .collect();
        let heading = format!("# `spo {}`\n", command.join(" "));
        assert!(reference.contains(&heading), "{}", command.join(" "));
        seen += 1;
    }
    assert!(seen > 40, "{seen}");
    let planned = page.find(".Ss Not built yet").expect("what is planned");
    assert!(!page[planned..end].contains(".It "));

    let commands: Vec<&str> = reference
        .lines()
        .filter_map(|line| line.trim_start_matches('#').strip_prefix(" `spo "))
        .map(|command| command.trim_end_matches('`'))
        .collect();
    let mut examples = 0;
    for example in page.lines().filter_map(|line| line.strip_prefix("spo ")) {
        let known = commands
            .iter()
            .any(|command| format!("{example} ").starts_with(&format!("{command} ")));
        assert!(known, "{example}");
        examples += 1;
    }
    assert!(examples > 5, "{examples}");
}

/// Every command, option and variable that exists is in the manual page.
#[test]
fn the_manual_page_names_every_command_and_option() {
    // Hyphens that a reader types are `\-`, or groff may print another
    // character that looks the same.
    let source = read("man/spo.1");
    let mut literal = false;
    for line in source.lines() {
        literal = (literal || line.starts_with(".Bd")) && !line.starts_with(".Ed");
        let is_typed = [".It ", ".Cm ", ".Fl ", ".Li ", ".Pa ", ".Lk "]
            .iter()
            .any(|name| line.starts_with(name));
        if is_typed || (literal && !line.starts_with(".Bd")) {
            assert!(!line.replace("\\-", "").contains('-'), "{line}");
        }
    }
    let page = source.replace("\\-", "-");
    assert_eq!(missing_from(&page), Vec::<String>::new(), "man/spo.1");

    // The check notices each kind of gap, in the entry it belongs to.
    for (from, to, lack) in [
        (".It Cm file get ", ".It Cm file gets ", "file get"),
        (".It Fl v , ", ".It ", "Fl v"),
        ("Oo Fl r | ", "Oo ", "file list: Fl r"),
        (".It Ev SPO_JSON\n", "", ".It Ev SPO_JSON"),
    ] {
        assert!(page.contains(from), "{from}");
        let changed = page.replace(from, to).replace(".Fl r\nor\n", "");
        assert!(missing_from(&changed).contains(&lack.to_owned()), "{lack}");
    }
    for (path, option) in [("file list", "Fl Fl jsonl"), ("doctor", "Fl Fl site")] {
        let entry = part(&page, &format!(".It Cm {path}"), &[".It Cm ", ".El"]).unwrap();
        let changed = page.replace(entry, &entry.replace(option, ""));
        assert_eq!(missing_from(&changed), [format!("{path}: {option}")]);
    }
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
        let some = need.for_some_targets();
        let cell = |always: &[&str], resource: Resource| {
            let mut all = Vec::new();
            if !always.is_empty() {
                all.push(least(always));
            }
            for one in some.iter().filter(|one| one.resource == resource) {
                let target = one.target.replace("--library", "`--library`");
                all.push(format!("{}, only for {target}", least(one.sufficient)));
            }
            if all.is_empty() {
                "–".to_owned()
            } else {
                all.join("; ")
            }
        };
        writeln!(
            table,
            "| `{}` | `{}` | {} | {} | {} | {} |",
            need.command,
            need.access.as_str(),
            cell(need.graph, Resource::Graph),
            cell(need.sharepoint, Resource::Tenant),
            need.role.unwrap_or("–"),
            if need.per_site { "yes" } else { "–" },
        )
        .unwrap();
        let app = need.for_app();
        if app != *need {
            writeln!(
                table,
                "| `{}`, for an app | `{}` | {} | {} | {} | {} |",
                app.command,
                app.access.as_str(),
                least(app.graph),
                least(app.sharepoint),
                app.role.unwrap_or("–"),
                if app.per_site { "yes" } else { "–" },
            )
            .unwrap();
        }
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

/// Whoever adds `--library` to a command also declares what it needs.
#[test]
fn every_command_with_a_library_declares_what_that_needs() {
    for need in capability::needs() {
        let (command, option) = need.command.split_once(" --").unwrap_or((need.command, ""));
        let mut clap = ms_spo_cli::cli::command();
        let mut at = &mut clap;
        for word in command.split(' ') {
            at = at.find_subcommand_mut(word).unwrap();
        }
        let takes = option.is_empty() && at.get_arguments().any(|one| one.get_id() == "library");
        let declares = need
            .for_some_targets()
            .iter()
            .any(|one| one.target == "--library");
        assert_eq!(declares, takes, "{}", need.command);
    }
}
