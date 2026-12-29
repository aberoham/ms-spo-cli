//! `file list`, `get`, `versions` and `download`, and finding the item
//! that a target names.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::delete;
use super::relocate::{self, FileRelocate, FileRename};
use super::upload::{self, FileUpload};
use super::{cell, deliver, Completeness, Human, Session};
use crate::capability::{Need, GRAPH_FILES};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::hosts::Resource;
use crate::model::wire::{Drive, Item, ItemKind, Version};
use crate::output::{untrusted_id, untrusted_notice, write_json_line, OutputOptions};
use crate::path::{Named, Place, ServerRelativePath, Typed};
use crate::routes::ReadRoute;
use crate::safety::Approval;
use crate::surface::{graph, rest};
use crate::token::Access;
use crate::transfer::download::{self, Expected};

const fn need(command: &'static str) -> Need {
    Need {
        command,
        access: Access::Read,
        resources: &[Resource::Graph],
        graph: GRAPH_FILES,
        sharepoint: &[],
        role: None,
        per_site: true,
    }
}

pub const NEEDS: &[Need] = &[
    need("file list"),
    need("file get"),
    need("file versions"),
    need("file download"),
    upload::NEED,
    relocate::RENAME,
    relocate::MOVE,
    relocate::COPY,
    delete::FILE,
];

/// The commands that find files through Graph and take `--library`.
pub const TAKES_A_LIBRARY: &[&str] = &[
    "file list",
    "file get",
    "file versions",
    "file download",
    "file delete",
    "folder delete",
    "link list",
    "link create",
    "link revoke",
];

/// The commands that find a file through Graph, and ask SharePoint first which
/// one it is when its address names it only by an id.
pub const TAKES_AN_OPEN_DOCUMENT: &[&str] = &[
    "file get",
    "file versions",
    "file download",
    "file rename",
    "file move",
    "file copy",
    "file delete",
    "link list",
    "link create",
    "link revoke",
];

#[derive(Debug, Clone, Subcommand)]
pub enum FileCommand {
    #[command(
        about = "List a library or folder",
        long_about = "\
List the files and folders in a library or folder. The command reads to the \
end of the list. If it cannot, it prints what it has, says why, and exits 4.",
        after_help = "\
Examples:
  spo file list '/sites/finance/Shared Documents'
  spo file list --site /sites/finance --library Documents --path 2026
  spo file list <address> --recursive --jsonl"
    )]
    List(FileList),
    #[command(
        about = "Show one file or folder",
        after_help = "\
Examples:
  spo file get '/sites/finance/Shared Documents/Q1 report.xlsx'
  spo file get 'https://contoso.sharepoint.com/:x:/r/sites/finance/...' --json"
    )]
    Get(FileOne),
    #[command(
        about = "List the versions of a file",
        after_help = "\
Examples:
  spo file versions '/sites/finance/Shared Documents/Q1 report.xlsx'"
    )]
    Versions(FileOne),
    #[command(
        about = "Download a file and check it",
        long_about = "\
Download one file. The content goes to a temporary file beside the \
destination, is checked against the size and hash that Graph gives, and is \
then renamed. A failed or interrupted download leaves nothing behind. On Unix \
the file can be read by you alone.",
        after_help = "\
Examples:
  spo file download '/sites/finance/Shared Documents/Q1 report.xlsx' --out .
  spo file download <address> --out report.xlsx --force"
    )]
    Download(FileDownload),
    #[command(
        about = "Upload a file",
        long_about = "\
Upload one local file. Without --yes, the command shows its plan and asks \
first. It then sends the file in parts. Nothing changes in SharePoint before \
the last part. An upload that stops earlier is cancelled, or expires if it \
cannot be. Afterwards the size and hash are compared with the local file, as \
far as SharePoint gives them.

The folder must exist: file upload makes no folder. If the name is taken, the \
command changes nothing and fails, unless --replace is given. An empty file is \
refused.

SharePoint rewrites Office files when they arrive. If their size or hash then \
differs, the check says rewritten-by-service, with exit code 0. That means \
that a file of that name was made. It does not mean that the content was \
verified: spo cannot tell a rewrite from damage. Download the file if you \
have to be sure.",
        after_help = "\
Examples:
  spo file upload report.pdf '/sites/finance/Shared Documents/2027/report.pdf' --dry-run
  spo file upload report.pdf '/sites/finance/Shared Documents/2027/report.pdf'
  spo file upload report.pdf '/sites/finance/Shared Documents/2027/report.pdf' --replace"
    )]
    Upload(FileUpload),
    #[command(
        about = "Rename a file",
        long_about = "\
Give one file another name. It stays in its folder. Without --yes, the command \
shows its plan and asks first. It sends the request once, then looks what the \
file is called.

If the file has changed since the plan was made, or the new name is seen to be \
taken, nothing is renamed. What SharePoint does if the name is taken in the \
moment before the request arrives is not documented.",
        after_help = "\
Examples:
  spo file rename '/sites/finance/Shared Documents/2027/draft.docx' final.docx --dry-run
  spo file rename '/sites/finance/Shared Documents/2027/draft.docx' final.docx"
    )]
    Rename(FileRename),
    #[command(
        about = "Move a file to another folder of its library",
        long_about = "\
Move one file to another folder of the same library. NEW_PATH is the whole new \
path, with the file's name at the end, which may be a new name. Without --yes, \
the command shows its plan and asks first. It sends the request once, then \
looks where the file is.

The folder must exist: file move makes no folder. If the file has changed since \
the plan was made, or the new name is seen to be taken, nothing is moved. What \
SharePoint does if the name is taken in the moment before the request arrives is \
not documented. Who can open the file can change with its folder.",
        after_help = "\
Examples:
  spo file move '/sites/finance/Shared Documents/draft.docx' \\
      '/sites/finance/Shared Documents/2027/draft.docx' --dry-run"
    )]
    Move(FileRelocate),
    #[command(
        about = "Copy a file",
        long_about = "\
Copy one file, to any library or site that you may write to. NEW_PATH is the \
whole path of the copy, with its name at the end. Without --yes, the command \
shows its plan and asks first. SharePoint makes the copy in its own time: the \
command waits for it for up to five minutes, then looks at the copy and at the \
original.

The folder must exist, and the name must be free. The copy holds only the latest \
version. The earlier versions, permissions that the file has of its own and the \
values in the library's columns may not come with it.

If the check says rewritten-by-service, with exit code 0, the size or hash of an \
Office file is not that of the original. spo cannot tell a rewrite from damage. \
Exit code 4 means that the copy could not be confirmed. Look at the new place \
before you repeat the command.",
        after_help = "\
Examples:
  spo file copy '/sites/finance/Shared Documents/plan.docx' \\
      '/sites/audit/Shared Documents/2027/plan.docx' --dry-run"
    )]
    Copy(FileRelocate),
    #[command(
        about = "Delete a file",
        long_about = "\
Delete one file, which moves it to the recycle bin of its site. Without --yes, \
the command shows its plan and asks first. It sends the request once, then \
looks whether the file is gone.

If the file has changed since the plan was made, nothing is deleted. \
'spo recycle-bin restore' brings a file back. spo cannot delete anything for \
good.",
        after_help = "\
Examples:
  spo file delete '/sites/finance/Shared Documents/2027/draft.docx' --dry-run
  spo file delete '/sites/finance/Shared Documents/2027/draft.docx'"
    )]
    Delete(FileOne),
}

/// What a command acts on: one address, or a site, a library and a path.
#[derive(Debug, Clone, Args)]
pub struct TargetArgs {
    #[arg(
        value_name = "TARGET",
        help = "Address copied from a browser, or a path such as '/sites/finance/Shared \
Documents/2026'",
        conflicts_with_all = ["site", "library", "path"],
        required_unless_present = "site"
    )]
    target: Option<String>,
    #[arg(long, value_name = "SITE", help = "Address or path of the site")]
    site: Option<String>,
    #[arg(
        long,
        value_name = "NAME",
        requires = "site",
        help = "Name of the library, exactly as the site shows it"
    )]
    library: Option<String>,
    #[arg(
        long,
        value_name = "PATH",
        requires = "library",
        help = "Path below the library, such as 2026/Q1.xlsx"
    )]
    path: Option<String>,
}

#[derive(Debug, Clone, Args)]
pub struct FileList {
    #[command(flatten)]
    target: TargetArgs,
    #[arg(short, long, help = "List the folders below as well")]
    recursive: bool,
    #[arg(long, value_name = "N", value_parser = limit, help = "Stop after N items")]
    limit: Option<usize>,
    #[arg(
        long,
        help = "Print one JSON object per line as the list is read, then one with the outcome; \
wins over --json and --plain"
    )]
    jsonl: bool,
}

#[derive(Debug, Clone, Args)]
pub struct FileOne {
    #[command(flatten)]
    target: TargetArgs,
}

#[derive(Debug, Clone, Args)]
pub struct FileDownload {
    #[command(flatten)]
    target: TargetArgs,
    #[arg(
        long,
        value_name = "PATH",
        help = "File to write, or an existing directory to keep the file's own name in"
    )]
    out: PathBuf,
    #[arg(long, help = "Replace the local file if it exists")]
    force: bool,
}

pub fn limit(text: &str) -> std::result::Result<usize, String> {
    match text.parse::<usize>() {
        Ok(0) | Err(_) => Err("a whole number from 1".to_owned()),
        Ok(value) => Ok(value),
    }
}

/// A target that has been read, before any sign-in.
#[derive(Debug, Clone)]
pub enum Target {
    Typed(Typed),
    InLibrary {
        site: Typed,
        library: String,
        /// Decoded parts below the library.
        parts: Vec<String>,
    },
    Site(Typed),
}

impl TargetArgs {
    pub fn check(self) -> Result<Target> {
        let filled = |name: &str, value: Option<String>| match value {
            Some(value) if value.trim().is_empty() => Err(SpoError::message(format!(
                "{name} was given an empty value"
            ))),
            value => Ok(value),
        };
        let Some(site) = self.site else {
            let text = self.target.unwrap_or_default();
            return Typed::parse("TARGET", &text).map(Target::Typed);
        };
        let site = Typed::parse("--site", &site)?.site("--site")?;
        let library = filled("--library", self.library)?;
        let path = filled("--path", self.path)?;
        let Some(library) = library else {
            return Ok(Target::Site(site));
        };
        let parts = match path {
            None => Vec::new(),
            Some(path) => ServerRelativePath::root()
                .join(&path)
                .map_err(|error| error.context("--path"))?
                .segments()
                .map(str::to_owned)
                .collect(),
        };
        Ok(Target::InLibrary {
            site,
            library,
            parts,
        })
    }
}

impl FileCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::List(_) => "file list",
            Self::Get(_) => "file get",
            Self::Versions(_) => "file versions",
            Self::Download(_) => "file download",
            Self::Upload(_) => upload::NEED.command,
            Self::Rename(_) => relocate::RENAME.command,
            Self::Move(_) => relocate::MOVE.command,
            Self::Copy(_) => relocate::COPY.command,
            Self::Delete(_) => delete::FILE.command,
        }
    }
}

pub enum Ready {
    List {
        target: Target,
        recursive: bool,
        limit: Option<usize>,
        jsonl: bool,
    },
    Get(Target),
    Versions(Target),
    Download {
        target: Target,
        out: PathBuf,
        force: bool,
    },
    Upload(upload::Ready),
    Relocate(relocate::Ready),
    Delete(Target),
}

impl FileCommand {
    pub fn check(self) -> Result<Ready> {
        Ok(match self {
            Self::List(list) => Ready::List {
                target: list.target.check()?,
                recursive: list.recursive,
                limit: list.limit,
                jsonl: list.jsonl,
            },
            Self::Upload(upload) => Ready::Upload(upload.check()?),
            Self::Rename(rename) => Ready::Relocate(rename.check()?),
            Self::Move(places) => Ready::Relocate(places.check_move()?),
            Self::Copy(places) => Ready::Relocate(places.check_copy()?),
            Self::Delete(one) => Ready::Delete(one.target.check()?),
            Self::Get(one) => Ready::Get(one.target.check()?),
            Self::Versions(one) => Ready::Versions(one.target.check()?),
            Self::Download(download) => {
                let target = download.target.check()?;
                if download.out.as_os_str().is_empty() {
                    return Err(SpoError::message("--out was given an empty value"));
                }
                // A destination that will be refused is refused now. The
                // name inside a directory is not known yet.
                if !download.out.is_dir() {
                    download::check_free(&download.out, download.force)?;
                }
                Ready::Download {
                    target,
                    out: download.out,
                    force: download.force,
                }
            }
        })
    }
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
            Self::Upload(upload) => upload.run(env, options, session, approval).await,
            Self::Relocate(ready) => ready.run(env, options, session, approval).await,
            Self::Delete(target) => {
                delete::run(env, options, session, approval, &target, ItemKind::File).await
            }
            Self::List {
                target,
                recursive,
                limit,
                jsonl,
            } => list(env, options, session, &target, recursive, limit, jsonl).await,
            Self::Get(target) => get(env, options, session, &target).await,
            Self::Versions(target) => versions(env, options, session, &target).await,
            Self::Download { target, out, force } => {
                download(env, options, session, &target, &out, force).await
            }
        }
    }
}

/// The place a target names, for a command that asks SharePoint itself.
pub async fn place(env: &mut Env, session: &Session, target: &Target) -> Result<Place> {
    let hosts = session.hosts()?;
    let typed = match target {
        Target::Typed(typed) | Target::Site(typed) => typed,
        Target::InLibrary { .. } => {
            let item = locate(env, session, target).await?;
            return address_of(&item)
                .and_then(|address| Place::from_address(address, hosts))
                .ok_or_else(|| SpoError::message("Graph gave no usable address for the target"));
        }
    };
    let resource = typed.resource(hosts)?;
    match &typed.what {
        Named::Path(path) => Ok(Place {
            resource,
            path: path.clone(),
        }),
        Named::Document { web, id } => {
            let web = Place {
                resource,
                path: web.clone(),
            };
            rest::document(&session.transport, &web, *id, &mut env.stderr)
                .await
                .map_err(|error| error.context("finding the document that the address names"))
        }
        Named::Link(_) => {
            let item = locate(env, session, target).await?;
            address_of(&item)
                .and_then(|address| Place::from_address(address, hosts))
                .ok_or_else(|| {
                    SpoError::message(
                        "Graph gave no direct address for what the link leads to; open the link \
                         in a browser and use the address of its folder",
                    )
                })
        }
    }
}

/// An item's address, when it is a path to it. Office files have an
/// address in `_layouts` that names them only by id.
fn address_of(item: &Item) -> Option<&str> {
    item.web_url
        .as_deref()
        .filter(|address| !address.to_ascii_lowercase().contains("/_layouts/"))
}

/// Finds the item a target names.
///
/// An address is looked up as it is first: one request, which does not read
/// the site, so it works for someone who may open the file alone (R-11).
/// Graph documents a write permission for that lookup, so a read-only
/// sign-in may be refused (`docs/SPEC.md` Q13). Then SharePoint is asked
/// which site holds the path, and the item is found through its library.
pub async fn locate(env: &mut Env, session: &Session, target: &Target) -> Result<Item> {
    let transport = &session.transport;
    let hosts = session.hosts()?;
    let typed = match target {
        Target::Typed(typed) => typed,
        Target::Site(typed) => {
            let site = super::site::place(session, typed)?;
            return Err(name_a_library(env, session, &site).await);
        }
        Target::InLibrary {
            site,
            library,
            parts,
        } => {
            let site = super::site::place(session, site)?;
            let drives = libraries(env, session, &site).await?;
            let drive = choose_library(&drives, library)?;
            return graph::item_by_path(transport, drive, parts.clone(), &mut env.stderr).await;
        }
    };
    if let Named::Link(link) = &typed.what {
        typed.resource(hosts)?;
        // The link can itself be the permission.
        crate::http::register_address(link.as_str(), &env.redactor);
        env.redactor.register(&crate::path::share_id(link.as_str()));
        if let Some(token) = link.path_segments().and_then(|mut parts| parts.next_back()) {
            if token.len() >= 16 {
                env.redactor.register(token);
            }
        }
        let found = graph::item_by_address(transport, link.as_str(), &mut env.stderr).await;
        return found.map_err(|error| match error.api() {
            Some(refusal)
                if matches!(
                    refusal.kind,
                    ErrorKind::AccessDenied | ErrorKind::NotFoundOrHidden
                ) =>
            {
                SpoError::LinkNeedsRedeeming {
                    status: refusal.status,
                    correlation_id: refusal.correlation_id.clone(),
                }
            }
            _ => error,
        });
    }
    let place = place_of(env, session, typed).await?;
    let first =
        match graph::item_by_address(transport, &place.address(hosts), &mut env.stderr).await {
            Ok(item) => return Ok(item),
            Err(error) => error,
        };
    if !first
        .api()
        .is_some_and(|refusal| matches!(refusal.status, 400 | 403 | 404))
    {
        return Err(first);
    }
    // Whatever stops the second way, the first refusal is the answer about
    // the target itself, unless the second way learnt something better.
    match in_library(env, session, &place).await {
        Ok(Within::Library(drive, parts)) => {
            graph::item_by_path(transport, &drive, parts, &mut env.stderr).await
        }
        Ok(Within::Site(web)) => Err(name_a_library(env, session, &web).await),
        Ok(Within::Nothing) => Err(first),
        Err(error) => Err(clearer(first, error)),
    }
}

/// Where a path leads, once its site and the libraries there are known.
pub enum Within {
    /// The id of a library, and the parts below it.
    Library(String, Vec<String>),
    /// It is a site itself.
    Site(Place),
    /// None of the libraries that Graph shows holds it.
    Nothing,
}

/// Finds the library that holds `place`, whether or not anything is there.
pub async fn in_library(env: &mut Env, session: &Session, place: &Place) -> Result<Within> {
    let hosts = session.hosts()?;
    let web = rest::web_of(&session.transport, place, &mut env.stderr).await?;
    let Some(below) = place.path.below(&web.path) else {
        return Ok(Within::Nothing);
    };
    if below.is_empty() {
        return Ok(Within::Site(web));
    }
    let drives = libraries(env, session, &web).await?;
    let found = drives
        .iter()
        .filter_map(|drive| {
            let root = Place::from_address(drive.web_url.as_deref()?, hosts)?;
            (root.resource == place.resource).then_some(())?;
            Some((drive.id.as_deref()?, place.path.below(&root.path)?))
        })
        .min_by_key(|(_, rest)| rest.len());
    Ok(match found {
        Some((drive, rest)) => Within::Library(
            drive.to_owned(),
            rest.into_iter().map(str::to_owned).collect(),
        ),
        None => Within::Nothing,
    })
}

/// The first refusal, unless the second says that the whole site is locked.
fn clearer(first: SpoError, second: SpoError) -> SpoError {
    let locked = second
        .api()
        .is_some_and(|refusal| refusal.kind == ErrorKind::SiteLocked);
    if locked {
        second
    } else {
        first
    }
}

/// `place` for a target that is not a link, without going round through
/// `locate`.
async fn place_of(env: &mut Env, session: &Session, typed: &Typed) -> Result<Place> {
    let resource = typed.resource(session.hosts()?)?;
    match &typed.what {
        Named::Document { web, id } => {
            let web = Place {
                resource,
                path: web.clone(),
            };
            rest::document(&session.transport, &web, *id, &mut env.stderr)
                .await
                .map_err(|error| error.context("finding the document that the address names"))
        }
        Named::Path(path) => Ok(Place {
            resource,
            path: path.clone(),
        }),
        Named::Link(_) => Err(SpoError::message("a sharing link has no path")),
    }
}

async fn libraries(env: &mut Env, session: &Session, site: &Place) -> Result<Vec<Drive>> {
    let found = graph::site(&session.transport, site, &mut env.stderr).await?;
    let id = found
        .id
        .ok_or_else(|| SpoError::message("Graph gave no id for the site"))?;
    graph::drives(&session.transport, &id, &mut env.stderr).await
}

/// The error for a site where a library or a file is needed. It lists the
/// libraries when they can be read.
async fn name_a_library(env: &mut Env, session: &Session, site: &Place) -> SpoError {
    match libraries(env, session, site).await {
        Err(error) => error,
        Ok(drives) => SpoError::message(format!(
            "that is a site, and this command needs a library, folder or file in it. Its \
             libraries: {}",
            drives
                .iter()
                .filter_map(|drive| drive.name.as_deref())
                .map(crate::output::sanitize)
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The id of the library with exactly this name.
fn choose_library<'a>(drives: &'a [Drive], name: &str) -> Result<&'a str> {
    let ids: Vec<&str> = drives
        .iter()
        .filter(|drive| drive.name.as_deref() == Some(name))
        .filter_map(|drive| drive.id.as_deref())
        .collect();
    match ids.as_slice() {
        [id] => Ok(id),
        [] => Err(SpoError::NotFound(format!(
            "Microsoft Graph shows no library of the site with exactly that name. It leaves out some \
             that 'spo list list' shows, such as Site Assets: give the address of such a library \
             instead. The libraries that it shows: {}",
            drives
                .iter()
                .filter_map(|drive| drive.name.as_deref())
                .map(crate::output::sanitize)
                .collect::<Vec<_>>()
                .join(", ")
        ))),
        several => Err(SpoError::Ambiguous(format!(
            "several libraries have that name (ids {}); give the library's address instead",
            several.join(", ")
        ))),
    }
}

/// The drive and item ids, which every later request needs.
pub(super) fn ids(item: &Item) -> Result<(&str, &str)> {
    match (&item.drive, &item.id) {
        (Some(drive), Some(id)) => Ok((drive, id)),
        _ => Err(SpoError::message(
            "Graph's answer about the target lacks its id",
        )),
    }
}

/// The lines that open the output: where the target turned out to be.
fn about(item: &Item) -> Vec<(&'static str, String)> {
    vec![
        (
            "Site",
            item.site_url
                .clone()
                .unwrap_or_else(|| "unknown".to_owned()),
        ),
        ("Item", cell(&item.web_url)),
    ]
}

const LIST_COLUMNS: &[&str] = &["TYPE", "SIZE", "MODIFIED", "MODIFIED BY", "PATH"];

fn row(item: &Item, path: &str) -> Vec<String> {
    vec![
        item.kind.as_str().to_owned(),
        cell(&item.size),
        cell(&item.modified),
        cell(&item.modified_by),
        path.to_owned(),
    ]
}

async fn list(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &Target,
    recursive: bool,
    limit: Option<usize>,
    jsonl: bool,
) -> Result<Outcome> {
    let root = locate(env, session, target).await?;
    if root.kind == ItemKind::File {
        return Err(SpoError::message(
            "that is a file, not a folder; 'spo file get' shows it",
        ));
    }
    ids(&root)?;
    let marker = if jsonl && options.wrap_untrusted {
        let id = untrusted_id()?;
        use std::io::Write;
        writeln!(env.stderr, "{}", untrusted_notice(&id))?;
        Some(id)
    } else {
        None
    };
    let mut completeness = Completeness::default();
    let mut found: Vec<(String, Item)> = Vec::new();
    let mut count = 0;
    // Folder by folder, one request at a time, and each folder once.
    let mut visited = HashSet::new();
    let mut waiting = VecDeque::from([(String::new(), root.clone())]);
    while let Some((prefix, folder)) = waiting.pop_front() {
        let left = limit.map(|limit| limit - count);
        if left == Some(0) {
            // What is left was not looked at, so it may be empty; the
            // output says only that the limit ended the list.
            completeness.limited = true;
            break;
        }
        let shown = if prefix.is_empty() {
            "the folder".to_owned()
        } else {
            format!("the folder {}", prefix.trim_end_matches('/'))
        };
        let read = match ids(&folder) {
            Ok((drive, id)) => {
                if !visited.insert((drive.to_owned(), id.to_owned())) {
                    completeness.reasons.push(format!(
                        "{shown}: Graph lists this folder in more than one place; it was read once"
                    ));
                    continue;
                }
                graph::children(&session.transport, drive, id, left, &mut env.stderr).await
            }
            Err(error) => Err(error),
        };
        let (items, listing) = match read {
            Ok(read) => read,
            // The folder asked for: the whole command failed.
            Err(error) if prefix.is_empty() => return Err(error),
            Err(error) => {
                completeness
                    .reasons
                    .push(format!("{shown} could not be listed: {error}"));
                continue;
            }
        };
        completeness.limited |= listing.limited;
        if let Some(reason) = listing.stopped {
            completeness.reasons.push(format!("{shown}: {reason}"));
        } else if let Some(expected) = folder
            .children
            .filter(|expected| !listing.limited && *expected > items.len() as u64)
        {
            completeness.reasons.push(format!(
                "{shown}: Graph counts {expected} items and listed {}; the rest may be hidden from \
                 this account",
                items.len()
            ));
        }
        for item in items {
            let path = format!("{prefix}{}", cell(&item.name));
            count += 1;
            if recursive && item.kind == ItemKind::Folder {
                waiting.push_back((format!("{path}/"), item.clone()));
            }
            if jsonl {
                let whole = write_json_line(
                    &mut env.stdout,
                    &env.redactor,
                    marker.as_deref(),
                    item.to_json(Some(&path)),
                    &["id"],
                )?;
                if !whole {
                    completeness
                        .reasons
                        .push("an item held a secret and was left out".to_owned());
                }
            } else {
                found.push((path, item));
            }
        }
    }
    if jsonl {
        write_json_line(
            &mut env.stdout,
            &env.redactor,
            marker.as_deref(),
            json!({ "outcome": completeness.to_json(), "count": count }),
            &[],
        )?;
        return Ok(Outcome::finished(completeness.exit_code(), None));
    }
    let results: Value = found
        .iter()
        .map(|(path, item)| item.to_json(Some(path)))
        .collect();
    let rows = found.iter().map(|(path, item)| row(item, path)).collect();
    deliver(
        env,
        options,
        results,
        count,
        &completeness,
        Human::Table {
            about: about(&root),
            headers: LIST_COLUMNS,
            rows,
        },
    )
}

async fn get(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &Target,
) -> Result<Outcome> {
    let item = locate(env, session, target).await?;
    ids(&item)?;
    let mut results = item.to_json(None);
    if let Some(object) = results.as_object_mut() {
        object.insert("site".into(), json!(item.site_url));
        object.insert("listItemId".into(), json!(item.list_item_id));
    }
    let mut fields = about(&item);
    fields.extend([
        ("Name", cell(&item.name)),
        ("Type", item.kind.as_str().to_owned()),
        ("Size", cell(&item.size)),
        ("Items", cell(&item.children)),
        ("Media type", cell(&item.mime_type)),
        ("Created", cell(&item.created)),
        ("Modified", cell(&item.modified)),
        ("Modified by", cell(&item.modified_by)),
        ("quickXorHash", cell(&item.quick_xor)),
        ("Id", cell(&item.id)),
        ("Drive id", cell(&item.drive)),
    ]);
    deliver(
        env,
        options,
        results,
        1,
        &Completeness::default(),
        Human::Fields(fields),
    )
}

/// The target when it is a file.
async fn locate_file(env: &mut Env, session: &Session, target: &Target) -> Result<Item> {
    let item = locate(env, session, target).await?;
    match item.kind {
        ItemKind::Folder => Err(SpoError::message("that is a folder, not a file")),
        ItemKind::Package => Err(SpoError::message(
            "that is a OneNote notebook, which is a folder and not a file",
        )),
        ItemKind::File | ItemKind::Other => Ok(item),
    }
}

async fn versions(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &Target,
) -> Result<Outcome> {
    let item = locate_file(env, session, target).await?;
    let (drive, id) = ids(&item)?;
    let (versions, listing) =
        graph::versions(&session.transport, drive, id, &mut env.stderr).await?;
    let completeness = Completeness {
        reasons: listing.stopped.into_iter().collect(),
        ..Completeness::default()
    };
    let rows = versions
        .iter()
        .map(|version| {
            vec![
                cell(&version.id),
                cell(&version.size),
                cell(&version.modified),
                cell(&version.modified_by),
            ]
        })
        .collect();
    deliver(
        env,
        options,
        versions.iter().map(Version::to_json).collect(),
        versions.len(),
        &completeness,
        Human::Table {
            about: about(&item),
            headers: &["VERSION", "SIZE", "MODIFIED", "MODIFIED BY"],
            rows,
        },
    )
}

async fn download(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &Target,
    out: &std::path::Path,
    force: bool,
) -> Result<Outcome> {
    let item = locate_file(env, session, target).await?;
    let (drive, id) = ids(&item)?;
    let path = download::destination(out, item.name.as_deref().unwrap_or_default())?;
    let content = ReadRoute::Content {
        drive: drive.to_owned(),
        item: id.to_owned(),
    };
    let expected = Expected {
        size: item.size,
        quick_xor: item.quick_xor.clone(),
    };
    let saved = download::download(
        &session.transport,
        &content,
        &expected,
        &path,
        force,
        &mut env.stderr,
    )
    .await?;
    let shown = saved.path.display().to_string();
    let results = json!({
        "site": item.site_url,
        "name": item.name,
        "webUrl": item.web_url,
        "savedTo": shown,
        "size": saved.bytes,
        "sha256": saved.sha256,
        "quickXorHash": saved.quick_xor,
        "checked": saved.checked,
        "servedFrom": saved.served_from,
    });
    let mut fields = about(&item);
    fields.extend([
        ("Saved to", shown),
        ("Size", saved.bytes.to_string()),
        ("SHA-256", saved.sha256),
        ("Checked", saved.checked),
        ("Served from", saved.served_from),
    ]);
    deliver(
        env,
        options,
        results,
        1,
        &Completeness::default(),
        Human::Fields(fields),
    )
}
