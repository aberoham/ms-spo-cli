//! `file list`, `get`, `versions` and `download`, the entry to the `file`
//! commands that write, and finding the item that a target names.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use super::delete;
use super::relocate::{self, FileRelocate, FileRename};
use super::upload::{self, FileUpload};
use super::{cell, deliver, Completeness, Human, Session, NO_TOTAL_GRAPH};
use crate::capability::{Need, GRAPH_FILES};
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::hosts::Resource;
use crate::model::wire::{Drive, Item, ItemKind, Version};
use crate::output::{untrusted_id, untrusted_notice, write_json_line, OutputOptions};
use crate::path::{Named, Place, ServerRelativePath, Typed};
use crate::routes::{ReadRoute, Securable};
use crate::safety::Approval;
use crate::surface::{graph, rest};
use crate::token::Access;
use crate::transfer::download::{self, Expected, Failed};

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
        about = "Download a file, or a folder with --recursive, and check it",
        long_about = "\
Download one file. The content goes to a temporary file beside the \
destination, is checked against the size and hash that Graph gives, and is \
then renamed. A failed or interrupted download leaves nothing behind. On Unix \
the file can be read by you alone.

With --recursive, download a folder or a library: every file in it and in the \
folders below, one after the other, each as above. --out is then a directory, \
which is made if it is not there. What is in the folder goes straight into it, \
in the same folders as in SharePoint.

A folder download goes on when one file fails. It leaves out, and says so for \
each: a file that could not be read or did not pass the check; a file that is \
here already, unless --force is given; a file or folder whose name cannot be \
used here, or begins with a dot, or is the same to this computer as one that \
was just saved; a folder where a symbolic link has its name here; and a \
OneNote notebook. If anything was left out, or a folder could not be listed \
to its end, the exit code is 4. It stops early when it cannot sign in, or when \
the service cannot be reached three times in a row. Ctrl-C keeps the files \
that are finished.

The directories are looked at again before each file is written, but another \
program could still change one in between: do not download into a directory \
that others can write to.",
        after_help = "\
Examples:
  spo file download '/sites/finance/Shared Documents/Q1 report.xlsx' --out .
  spo file download <address> --out report.xlsx --force
  spo file download '/sites/finance/Shared Documents/2026' --out 2026 --recursive
  spo file download <address> --out backup --recursive --jsonl"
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
'spo recycle-bin restore' brings a file back. This command deletes nothing \
for good.",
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
        help = "File to write, or an existing directory to keep the file's own name in; with \
--recursive, the directory to fill, which is made if it is not there"
    )]
    out: PathBuf,
    #[arg(
        long,
        help = "Replace the local file if it exists; with --recursive, each file that exists, \
which is otherwise left as it is and reported"
    )]
    force: bool,
    #[arg(
        short,
        long,
        help = "Download a folder: its files and those of the folders below"
    )]
    recursive: bool,
    #[arg(
        long,
        requires = "recursive",
        help = "Print one JSON object per file as it is saved, then one with the outcome; wins \
over --json and --plain"
    )]
    jsonl: bool,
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
        /// A folder, and whether each file is printed as it is saved.
        recursive: bool,
        jsonl: bool,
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
                if download.recursive {
                    if download.out.exists() && !download.out.is_dir() {
                        return Err(SpoError::message(
                            "with --recursive, --out names a directory, and something else has \
                             that name",
                        ));
                    }
                } else if !download.out.is_dir() {
                    download::check_free(&download.out, download.force)?;
                }
                Ready::Download {
                    target,
                    out: download.out,
                    force: download.force,
                    recursive: download.recursive,
                    jsonl: download.jsonl,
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
            Self::Download {
                target,
                out,
                force,
                recursive,
                jsonl,
            } => {
                let tree = recursive.then_some(Tree { jsonl });
                download(env, options, session, &target, &out, force, tree).await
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
    match survey(env, session, &place).await {
        Ok((Within::Library(drive, parts), _)) => {
            graph::item_by_path(transport, &drive, parts, &mut env.stderr).await
        }
        Ok((Within::Site(web), _)) => Err(name_a_library(env, session, &web).await),
        Ok((Within::Nothing, Some((web, drives)))) => {
            Err(in_no_library(env, session, &place, &web, &drives, first).await)
        }
        Ok((Within::Nothing, None)) => Err(first),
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
    survey(env, session, place).await.map(|(within, _)| within)
}

/// As `in_library`, with the site and its libraries when they were read.
async fn survey(
    env: &mut Env,
    session: &Session,
    place: &Place,
) -> Result<(Within, Option<(Place, Vec<Drive>)>)> {
    let hosts = session.hosts()?;
    let web = rest::web_of(&session.transport, place, &mut env.stderr).await?;
    let Some(below) = place.path.below(&web.path) else {
        return Ok((Within::Nothing, None));
    };
    if below.is_empty() {
        return Ok((Within::Site(web), None));
    }
    let drives = libraries(env, session, &web).await?;
    let found = drives
        .iter()
        .filter_map(|drive| {
            let root = Place::from_address(drive.web_url.as_deref()?, hosts)?;
            (root.resource == place.resource).then_some(())?;
            let rest = place.path.below(&root.path)?;
            Some((
                drive.id.clone()?,
                rest.into_iter().map(str::to_owned).collect::<Vec<_>>(),
            ))
        })
        .min_by_key(|(_, rest)| rest.len());
    Ok(match found {
        Some((drive, rest)) => (Within::Library(drive, rest), None),
        None => (Within::Nothing, Some((web, drives))),
    })
}

/// Where a library is, if that is in `site`: on its host and below its path.
/// Graph's word for the address is not taken for more than that.
fn root_of(drive: &Drive, site: &Place, hosts: &crate::hosts::TenantHosts) -> Option<Place> {
    let root = Place::from_address(drive.web_url.as_deref()?, hosts)?;
    (root.resource == site.resource && root.path.below(&site.path).is_some()).then_some(root)
}

/// The error for a path in a site that could be read, where no library that
/// Graph shows holds the path. Graph's `/shares` answers 403 for an address
/// where nothing is (Observed), so its refusal alone says little.
///
/// SharePoint is asked about the path itself, as each kind of thing that can
/// be there. Only if each of the three answers is a 404 is the answer
/// "missing or hidden". Anything else, a 400 too, leaves the first refusal,
/// with the causes that fit a site that answered. A library is often typed by
/// its title, which is not its path: either answer then says where the
/// library with that title is. It does not replace the answer, because
/// something else can be at the path that was typed.
async fn in_no_library(
    env: &mut Env,
    session: &Session,
    place: &Place,
    web: &Place,
    drives: &[Drive],
    mut first: SpoError,
) -> SpoError {
    let mut absent = None;
    for kind in [Securable::File, Securable::Folder, Securable::List] {
        let asked =
            rest::my_permissions(&session.transport, web, kind, &place.path, &mut env.stderr).await;
        match asked {
            Err(error) if error.is_absent() => {
                absent.get_or_insert(error);
            }
            // Something is there, or SharePoint did not say.
            _ => {
                absent = None;
                break;
            }
        }
    }
    let error = match absent {
        Some(absent) => absent.context(
            "Microsoft Graph refused the address, and SharePoint shows nothing at that path",
        ),
        None => {
            if let Some(refusal) = first.api_mut() {
                if refusal.kind == ErrorKind::AccessDenied {
                    refusal.kind = ErrorKind::RefusedInOpenSite;
                }
            }
            first
        }
    };
    match titled(session, place, web, drives) {
        Some(hint) => error.context(hint),
        None => error,
    }
}

/// What to say besides when the first part of a path below the site is the
/// title of a library and not its address, such as `Documents` for
/// `Shared Documents`.
fn titled(session: &Session, place: &Place, web: &Place, drives: &[Drive]) -> Option<String> {
    let hosts = session.hosts().ok()?;
    let below = place.path.below(&web.path)?;
    let (typed, rest) = below.split_first()?;
    let mut roots = drives.iter().filter_map(|drive| {
        let title = drive.name.as_deref()?;
        (title.to_lowercase() == typed.to_lowercase()).then_some(())?;
        Some(root_of(drive, web, hosts)?.path)
    });
    let root = roots.next()?;
    // Two libraries can have one title.
    if roots.next().is_some() {
        return None;
    }
    let meant = if rest.is_empty() {
        root.clone()
    } else {
        root.join(&rest.join("/")).ok()?
    };
    let typed = crate::output::sanitize(typed);
    // The rest of the path is the person's own, and is not shown again.
    Some(match showable(root.as_str()) {
        Some(root) if showable(meant.as_str()).is_some() => format!(
            "{typed} is also the title of the library at {root}. If you meant that one, its path \
             is {}. For the path as it was typed",
            meant.as_str()
        ),
        _ => format!(
            "{typed} is also the title of a library whose path is another one, and holds \
             characters that cannot be shown. For the path as it was typed"
        ),
    })
}

/// The first refusal, unless the second says more: that the whole site is
/// locked, or that the site itself is missing or hidden.
fn clearer(first: SpoError, second: SpoError) -> SpoError {
    let locked = second
        .api()
        .is_some_and(|refusal| refusal.kind == ErrorKind::SiteLocked);
    if locked || second.is_absent() {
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
/// libraries when they can be read, each by its path.
async fn name_a_library(env: &mut Env, session: &Session, site: &Place) -> SpoError {
    match libraries(env, session, site).await {
        Err(error) => error,
        Ok(drives) => {
            let hosts = session.hosts().ok();
            let shown: Vec<String> = drives
                .iter()
                .filter_map(|drive| shown_library(drive, site, hosts))
                .collect();
            SpoError::message(format!(
                "that is a site, and this command needs a library, folder or file in it. {}",
                if shown.is_empty() {
                    "Microsoft Graph shows no library in it".to_owned()
                } else {
                    format!("Its libraries, by path: {}", shown.join("; "))
                }
            ))
        }
    }
}

/// A library by its path, and by its title when the last part of the path is
/// not the title. A library named `Documents` is at `Shared Documents`
/// (Observed). The path is shown as it is, without quotes: what quotes a
/// shell needs depends on the shell and on the path.
fn shown_library(
    drive: &Drive,
    site: &Place,
    hosts: Option<&crate::hosts::TenantHosts>,
) -> Option<String> {
    let title = drive.name.as_deref().map(crate::output::sanitize);
    let root = hosts.and_then(|hosts| root_of(drive, site, hosts));
    let Some(root) = root else {
        // Graph gave no address in this site: the title is all there is.
        return title.map(|title| format!("a library with the title {title}"));
    };
    let Some(path) = showable(root.path.as_str()) else {
        return Some(match title {
            Some(title) => format!(
                "a library with the title {title}, whose path holds characters that cannot be \
                 shown"
            ),
            None => "a library whose path holds characters that cannot be shown".to_owned(),
        });
    };
    Some(match title {
        Some(title) if root.path.name() != Some(title.as_str()) => {
            format!("{path} (its title is {title})")
        }
        _ => path.to_owned(),
    })
}

/// A path as it can be printed for somebody to use: itself, when making it
/// safe to print changes nothing. A no-break space would become a space, and
/// a hidden character would go, and the text would name another path.
fn showable(path: &str) -> Option<&str> {
    (crate::output::sanitize(path) == path).then_some(path)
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

/// A folder and those below it, read folder by folder, one request at a
/// time, and each folder once. `file list` and a folder download both go
/// this way.
struct Walk {
    visited: HashSet<(String, String)>,
    /// The path below the folder asked for, which ends in `/` unless it is
    /// that folder, and the folder.
    waiting: VecDeque<(String, Item)>,
}

/// What reading the next folder came to.
enum Step {
    /// Its path, as in `Walk::waiting`, what is in it, and whether the list
    /// was read to its end.
    Folder(String, Vec<Item>, bool),
    /// It was not read, `completeness` says why, and this is the error if
    /// there was one.
    Unread(Option<SpoError>),
}

impl Walk {
    fn new(root: &Item) -> Self {
        Self {
            visited: HashSet::new(),
            waiting: VecDeque::from([(String::new(), root.clone())]),
        }
    }

    fn waits(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// A folder to read later. `path` ends in `/`.
    fn later(&mut self, path: String, folder: Item) {
        self.waiting.push_back((path, folder));
    }

    /// Reads the next folder, at most `left` items of it. Whatever shows
    /// that not all of it came goes to `completeness`. Only a failure of
    /// the folder asked for is an error.
    async fn next(
        &mut self,
        session: &Session,
        left: Option<usize>,
        completeness: &mut Completeness,
        log: crate::http::Log<'_>,
    ) -> Result<Step> {
        let Some((prefix, folder)) = self.waiting.pop_front() else {
            return Ok(Step::Unread(None));
        };
        let shown = if prefix.is_empty() {
            "the folder".to_owned()
        } else {
            format!("the folder {}", prefix.trim_end_matches('/'))
        };
        let read = match ids(&folder) {
            Ok((drive, id)) => {
                if !self.visited.insert((drive.to_owned(), id.to_owned())) {
                    completeness.reasons.push(format!(
                        "{shown}: Graph lists this folder in more than one place; it was read once"
                    ));
                    return Ok(Step::Unread(None));
                }
                graph::children(&session.transport, drive, id, left, log).await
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
                return Ok(Step::Unread(Some(error)));
            }
        };
        completeness.limited |= listing.limited;
        let ended = listing.stopped.is_none();
        let no_total = listing.no_total();
        // Graph can give an item twice, and then it may have left another
        // out, whether or not it counts the folder. It is kept once.
        let mut seen = HashSet::new();
        let mut items = items;
        items.retain(|item| {
            let again = item.id.as_ref().is_some_and(|id| !seen.insert(id.clone()));
            if again {
                completeness.reasons.push(format!(
                    "{shown}: Graph listed {} twice, so the list may lack something else; it is \
                     here once",
                    cell(&item.name)
                ));
            }
            !again
        });
        let distinct = items.len() as u64;
        if let Some(reason) = listing.stopped {
            completeness.reasons.push(format!("{shown}: {reason}"));
        } else if let Some(expected) = folder
            .children
            .filter(|expected| !listing.limited && *expected > distinct)
        {
            completeness.reasons.push(format!(
                "{shown}: Graph counts {expected} items and listed {distinct}; the rest may be \
                 hidden from this account"
            ));
        } else if folder.children.is_none() && no_total {
            // Without the count of a folder, and without one in the answer,
            // there is nothing to compare.
            completeness.unknown = Some(NO_TOTAL_GRAPH);
        }
        Ok(Step::Folder(prefix, items, ended))
    }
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
    let mut walk = Walk::new(&root);
    while walk.waits() {
        let left = limit.map(|limit| limit - count);
        if left == Some(0) {
            // What is left was not looked at, so it may be empty; the
            // output says only that the limit ended the list.
            completeness.limited = true;
            break;
        }
        let step = walk
            .next(session, left, &mut completeness, &mut env.stderr)
            .await?;
        let Step::Folder(prefix, items, _) = step else {
            continue;
        };
        for item in items {
            let path = format!("{prefix}{}", cell(&item.name));
            count += 1;
            if recursive && item.kind == ItemKind::Folder {
                walk.later(format!("{path}/"), item.clone());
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
        unknown: listing.no_total().then_some(NO_TOTAL_GRAPH),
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

/// A folder download, and how it prints.
#[derive(Debug, Clone, Copy)]
struct Tree {
    jsonl: bool,
}

async fn download(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    target: &Target,
    out: &std::path::Path,
    force: bool,
    tree: Option<Tree>,
) -> Result<Outcome> {
    let item = locate(env, session, target).await?;
    match (item.kind, tree) {
        (ItemKind::Folder, Some(tree)) => {
            return download_folder(env, options, session, &item, out, force, tree).await
        }
        (ItemKind::Folder, None) => {
            return Err(SpoError::message(
                "that is a folder, not a file; add --recursive to download what is in it, with \
                 a directory in --out",
            ))
        }
        (ItemKind::Package, _) => {
            return Err(SpoError::message(
                "that is a OneNote notebook, which is a folder and not a file",
            ))
        }
        (ItemKind::File | ItemKind::Other, Some(_)) => {
            return Err(SpoError::message(
                "that is a file, not a folder; leave out --recursive",
            ))
        }
        (ItemKind::File | ItemKind::Other, None) => {}
    }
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

/// How many failures to reach the service or to get more from it than "later",
/// one after the other, end a folder download. Each has been tried
/// `MAX_ATTEMPTS` times already.
const UNREACHABLE_IN_A_ROW: u32 = 3;

/// What a request that failed was sent as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// With the account's token: a listing, or Graph asked where a file's
    /// content is.
    AsAccount,
    /// Without it: the address of a file's content, and whatever came after
    /// Graph gave that address. A 401 from there says nothing about the
    /// sign-in.
    ForContent,
    /// Nothing was sent: this computer refused first.
    Nothing,
}

/// Whether a failure would be every later file's too. `unreachable` counts
/// the failures to reach the service, or to get more from it than "later",
/// since it last answered with anything else.
fn ends_the_run(error: &SpoError, asked: Asked, unreachable: &mut u32) -> bool {
    let refused =
        error.is_token_unavailable() || error.api().is_some_and(|refusal| refusal.status == 401);
    if asked == Asked::AsAccount && refused {
        return true;
    }
    // No answer, or one that says to come back later, after every attempt.
    if error.may_pass() {
        *unreachable += 1;
        return *unreachable >= UNREACHABLE_IN_A_ROW;
    }
    // Any other failure of something that was sent shows that the service
    // answers: a refusal, or content that arrived and did not pass its check.
    if asked != Asked::Nothing {
        *unreachable = 0;
    }
    // A full disk takes no other file either.
    matches!(root_cause(error), SpoError::Io(io) if io.kind() == std::io::ErrorKind::StorageFull)
}

fn root_cause(error: &SpoError) -> &SpoError {
    match error {
        SpoError::Context { source, .. } => root_cause(source),
        other => other,
    }
}

/// Downloads what is in `root` and below into `out`, a file at a time, as
/// the folders are read. Every name comes from SharePoint, so each is
/// checked before it is a part of a local path, and no directory is entered
/// through a symbolic link. Whatever is left out is a reason in the outcome.
async fn download_folder(
    env: &mut Env,
    options: &OutputOptions,
    session: &Session,
    root: &Item,
    out: &std::path::Path,
    force: bool,
    tree: Tree,
) -> Result<Outcome> {
    ids(root)?;
    let marker = if tree.jsonl && options.wrap_untrusted {
        let id = untrusted_id()?;
        use std::io::Write;
        writeln!(env.stderr, "{}", untrusted_notice(&id))?;
        Some(id)
    } else {
        None
    };
    let mut completeness = Completeness::default();
    let mut walk = Walk::new(root);
    let mut saved: Vec<Value> = Vec::new();
    let (mut files, mut bytes, mut folders, mut skipped) = (0_usize, 0_u64, 0_usize, 0_usize);
    let mut unreachable = 0;
    let mut stopped = false;
    'walk: while walk.waits() {
        let step = walk
            .next(session, None, &mut completeness, &mut env.stderr)
            .await?;
        let (prefix, items) = match step {
            Step::Folder(prefix, items, ended) => {
                // A list that was read to its end shows that Graph
                // answers. One that broke off neither clears the count nor
                // adds to it: it says why in words alone, which are not read
                // for it, and the reasons are as often a link that is no
                // good or an entry that cannot be read as a service that is
                // away. What came of it is downloaded. If the service is
                // away, or the sign-in gone, the next request meets that
                // itself.
                if ended {
                    unreachable = 0;
                }
                (prefix, items)
            }
            Step::Unread(error) => {
                skipped += 1;
                if error
                    .is_some_and(|error| ends_the_run(&error, Asked::AsAccount, &mut unreachable))
                {
                    stopped = true;
                    break;
                }
                continue;
            }
        };
        // The folder asked for has been read, so there is something to make
        // a directory for.
        if prefix.is_empty() {
            download::root_dir(out)?;
        }
        let parts: Vec<&str> = prefix.split('/').filter(|part| !part.is_empty()).collect();
        let dir = match download::enter(out, &parts) {
            Ok(dir) => dir,
            Err(why) => {
                skipped += 1;
                completeness.reasons.push(format!(
                    "the folder {}: not downloaded: {why}",
                    prefix.trim_end_matches('/')
                ));
                continue;
            }
        };
        // Of this folder alone, so it is never larger than one listing.
        let mut written = download::Written::default();
        for item in items {
            let name = item.name.clone().unwrap_or_default();
            let path = format!("{prefix}{name}");
            let mut skip = |why: &str| {
                skipped += 1;
                completeness
                    .reasons
                    .push(format!("{path}: not downloaded: {why}"));
            };
            if let Some(refused) = download::refused_name(&name) {
                skip(refused.why());
                continue;
            }
            let local = dir.join(&name);
            if written.holds(&local) {
                skip(
                    "this computer takes its name for the same as that of another in the \
                     folder, which was saved",
                );
                continue;
            }
            let (drive, id) = match (item.kind, ids(&item)) {
                (ItemKind::Folder, _) => {
                    // The directory it goes into is looked at again: a file
                    // before it took time, in which a link can have come.
                    let made = download::enter(out, &parts)
                        .and_then(|dir| download::make_dir(&dir, &name));
                    match made {
                        Ok(()) => {
                            written.add(&local);
                            folders += 1;
                            walk.later(format!("{path}/"), item);
                        }
                        Err(why) => skip(&why),
                    }
                    continue;
                }
                (ItemKind::Package, _) => {
                    skip("it is a OneNote notebook, which is not a file");
                    continue;
                }
                (ItemKind::Other, _) => {
                    skip("Graph does not say whether it is a file or a folder");
                    continue;
                }
                (ItemKind::File, Err(_)) => {
                    skip("Graph's answer lacks its id");
                    continue;
                }
                (ItemKind::File, Ok(ids)) => ids,
            };
            let content = ReadRoute::Content {
                drive: drive.to_owned(),
                item: id.to_owned(),
            };
            let expected = Expected {
                size: item.size,
                quick_xor: item.quick_xor.clone(),
            };
            let below = download::Below {
                root: out,
                parts: &parts,
            };
            let done = download::fetch(
                &session.transport,
                &content,
                &expected,
                &local,
                force,
                Some(&below),
                &mut env.stderr,
            )
            .await;
            match done {
                Ok(file) => {
                    written.add(&local);
                    unreachable = 0;
                    files += 1;
                    bytes += file.bytes;
                    let record = json!({
                        "path": path,
                        "size": file.bytes,
                        "sha256": file.sha256,
                    });
                    if tree.jsonl {
                        let whole = write_json_line(
                            &mut env.stdout,
                            &env.redactor,
                            marker.as_deref(),
                            record,
                            &[],
                        )?;
                        if !whole {
                            completeness.reasons.push(
                                "the record of a file held a secret and was left out; the file \
                                 was saved"
                                    .to_owned(),
                            );
                        }
                    } else if options.format == crate::output::OutputFormat::Json {
                        saved.push(record);
                    }
                }
                Err(failed) => {
                    let asked = match failed {
                        Failed::Before(_) => Asked::Nothing,
                        Failed::Asking(_) => Asked::AsAccount,
                        Failed::Saving(_) => Asked::ForContent,
                    };
                    let error = failed.into_error();
                    if matches!(error, SpoError::Interrupted) {
                        return Err(error);
                    }
                    if error.metadata().0 == "TargetExists" {
                        // Seen only when the content had arrived and another
                        // program put a file there meanwhile: the service answers.
                        if asked != Asked::Nothing {
                            unreachable = 0;
                        }
                        skip("a file of that name is here already; --force replaces it");
                        continue;
                    }
                    skip(&error.to_string());
                    if ends_the_run(&error, asked, &mut unreachable) {
                        stopped = true;
                        break 'walk;
                    }
                }
            }
        }
    }
    if stopped {
        completeness.reasons.push(
            "the download stopped there, because the last failure would be that of every other \
             file too; what is left was not read"
                .to_owned(),
        );
    }
    let shown = out.display().to_string();
    if tree.jsonl {
        write_json_line(
            &mut env.stdout,
            &env.redactor,
            marker.as_deref(),
            json!({
                "outcome": completeness.to_json(),
                "count": files,
                "savedTo": shown,
                "bytes": bytes,
                "folders": folders,
                "skipped": skipped,
            }),
            &[],
        )?;
        return Ok(Outcome::finished(completeness.exit_code(), None));
    }
    let results = json!({
        "site": root.site_url,
        "name": root.name,
        "webUrl": root.web_url,
        "savedTo": shown,
        "bytes": bytes,
        "folders": folders,
        "skipped": skipped,
        "files": saved,
    });
    let mut fields = about(root);
    fields.extend([
        ("Saved to", shown),
        ("Files", files.to_string()),
        ("Bytes", bytes.to_string()),
        ("Folders", folders.to_string()),
        ("Left out", skipped.to_string()),
    ]);
    deliver(
        env,
        options,
        results,
        files,
        &completeness,
        Human::Fields(fields),
    )
}
