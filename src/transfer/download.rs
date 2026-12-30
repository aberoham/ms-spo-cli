//! Downloading one file (`docs/SPEC.md` section 4.9): streamed to a
//! temporary file beside the destination, checked, then renamed. The
//! content is never parsed. The temporary file is removed when anything
//! fails, and on Ctrl-C.
//!
//! A folder is downloaded file by file, each as above. What is here for
//! that decides where on this computer a name from SharePoint may lead.

use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::error::{Result, SpoError};
use crate::http::{Log, Opened, Transport, MAX_ATTEMPTS};
use crate::routes::ReadRoute;
use crate::transfer::quickxor::QuickXor;

/// What Graph says the file is.
#[derive(Debug, Clone, Default)]
pub struct Expected {
    pub size: Option<u64>,
    pub quick_xor: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Saved {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
    pub quick_xor: String,
    /// What the content was compared with, at least one thing.
    pub checked: String,
    /// The host that served the content.
    pub served_from: String,
}

/// Where a download goes: `out` itself, or `out/<name>` when it is an
/// existing directory or ends in a separator.
pub fn destination(out: &Path, name: &str) -> Result<PathBuf> {
    let text = out.to_string_lossy();
    let is_dir = out.is_dir() || text.ends_with(std::path::is_separator);
    if !is_dir {
        return Ok(out.to_path_buf());
    }
    match refused_name(name) {
        Some(Refused::NotPlain) => {
            return Err(SpoError::message(
                "the file's name in SharePoint cannot be used as a local file name; give a file \
                 name in --out",
            ))
        }
        Some(Refused::Hidden) => {
            return Err(SpoError::message(
                "the file's name in SharePoint begins with a dot, and a file with such a name is \
                 hidden here and may be one that other programs read by themselves; give a file \
                 name in --out",
            ))
        }
        None => {}
    }
    Ok(out.join(name))
}

/// Why a name from SharePoint is not used as a local name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// It is not one ordinary path part on every platform.
    NotPlain,
    /// It begins with a dot. Whoever named the file would choose a file that
    /// programs here read by themselves, such as `.zshenv` in a home folder.
    Hidden,
}

impl Refused {
    /// For a file or folder that a folder download leaves out.
    pub fn why(self) -> &'static str {
        match self {
            Self::NotPlain => "its name in SharePoint cannot be used as a local name",
            Self::Hidden => {
                "its name begins with a dot, and such a name is hidden here and may be one that \
                 other programs read by themselves; download it alone with a file name in --out"
            }
        }
    }
}

/// Whether a name from SharePoint may be one part of a local path, and why
/// not.
pub fn refused_name(name: &str) -> Option<Refused> {
    if !is_plain_name(name) {
        Some(Refused::NotPlain)
    } else if name.starts_with('.') {
        Some(Refused::Hidden)
    } else {
        None
    }
}

/// Whether a name from the server is one ordinary path part on every
/// platform.
fn is_plain_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let numbered = |prefix: &str| {
        stem.len() == 4
            && stem.is_char_boundary(3)
            && stem[..3].eq_ignore_ascii_case(prefix)
            && stem.as_bytes()[3].is_ascii_digit()
    };
    let reserved = ["con", "prn", "aux", "nul"]
        .iter()
        .any(|word| stem.eq_ignore_ascii_case(word))
        || numbered("com")
        || numbered("lpt")
        // Windows also reads these as devices.
        || ["conin$", "conout$"]
            .iter()
            .any(|word| stem.eq_ignore_ascii_case(word))
        || ["com", "lpt"].iter().any(|prefix| {
            stem.get(..3).is_some_and(|start| start.eq_ignore_ascii_case(prefix))
                && matches!(stem.get(3..), Some("\u{b9}" | "\u{b2}" | "\u{b3}"))
        });
    !name.is_empty()
        && name != "."
        && name != ".."
        && !reserved
        && !name.ends_with(['.', ' '])
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
}

fn shown(path: &Path) -> String {
    crate::output::sanitize(&path.display().to_string())
}

/// The directory that a folder download fills: `out`, which is made when
/// nothing is there. Whoever runs the command chose it, so it may be a
/// symbolic link to a directory. Its parent is not made.
pub fn root_dir(out: &Path) -> Result<()> {
    match std::fs::metadata(out) {
        Ok(found) if found.is_dir() => Ok(()),
        Ok(_) => Err(SpoError::message(format!(
            "{} exists and is not a directory; with --recursive, --out names a directory",
            shown(out)
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // A link that leads nowhere is not replaced.
            if std::fs::symlink_metadata(out).is_ok() {
                return Err(SpoError::message(format!(
                    "{} is a symbolic link that leads nowhere",
                    shown(out)
                )));
            }
            std::fs::create_dir(out)
                .map_err(|error| SpoError::Io(error).context(format!("creating {}", shown(out))))
        }
        Err(error) => Err(SpoError::Io(error).context(shown(out))),
    }
}

/// Whether `path` is a directory itself, and why not. A symbolic link to one
/// is not: the tree in SharePoint must not decide where files go.
fn real_dir(path: &Path) -> std::result::Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("the local folder could not be looked at: {error}")),
        Ok(found) if found.file_type().is_symlink() => Err(
            "a symbolic link has its name here, and a folder download does not go through one"
                .to_owned(),
        ),
        Ok(found) if found.is_dir() => Ok(true),
        Ok(_) => Err("something that is not a folder has its name here".to_owned()),
    }
}

/// Makes the directory `name` in `dir`, unless it is there. `name` has
/// passed `refused_name`. The error is the reason, for a person.
pub fn make_dir(dir: &Path, name: &str) -> std::result::Result<(), String> {
    let path = dir.join(name);
    if real_dir(&path)? {
        return Ok(());
    }
    match std::fs::create_dir(&path) {
        Ok(()) => {}
        // Made meanwhile: looked at again below.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(format!("the local folder could not be made: {error}")),
    }
    match real_dir(&path)? {
        true => Ok(()),
        false => Err("the local folder was removed meanwhile".to_owned()),
    }
}

/// The directory `root/parts…`, when every part is a directory itself and no
/// symbolic link. Looked at afresh each time, one part at a time.
pub fn enter(root: &Path, parts: &[&str]) -> std::result::Result<PathBuf, String> {
    let mut path = root.to_path_buf();
    for part in parts {
        if refused_name(part).is_some() {
            return Err("its name in SharePoint cannot be used as a local name".to_owned());
        }
        path.push(part);
        if !real_dir(&path)? {
            return Err("the local folder was removed meanwhile".to_owned());
        }
    }
    Ok(path)
}

/// What one run has put into one local directory. Two names from SharePoint
/// can be one name here: macOS and Windows do not tell `Plan.docx` from
/// `plan.docx`, macOS not one way of writing an accent from another, and
/// Windows not a long name from its short one, `PROGRA~1`. So the file
/// system is asked, and names are not compared.
#[derive(Debug, Default)]
pub struct Written {
    /// On Unix two names are one file when the device and the number of the
    /// file are the same.
    #[cfg(unix)]
    files: std::collections::HashSet<(u64, u64)>,
    #[cfg(not(unix))]
    files: ByPath,
}

impl Written {
    /// `path` was saved or made just now.
    pub fn add(&mut self, path: &Path) {
        #[cfg(unix)]
        if let Ok(found) = std::fs::symlink_metadata(path) {
            use std::os::unix::fs::MetadataExt;
            self.files.insert((found.dev(), found.ino()));
        }
        #[cfg(not(unix))]
        self.files.add(path);
    }

    /// Whether what is at `path` came from this run, under whatever name.
    pub fn holds(&self, path: &Path) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            std::fs::symlink_metadata(path)
                .is_ok_and(|found| self.files.contains(&(found.dev(), found.ino())))
        }
        #[cfg(not(unix))]
        {
            self.files.holds(path)
        }
    }
}

/// `Written` where a file has no number to know it by: the path that the
/// file system itself gives for it, which on Windows is the long one,
/// whatever the case. Built and tested on every platform, used off Unix.
#[cfg_attr(unix, allow(dead_code))]
#[derive(Debug, Default)]
struct ByPath(std::collections::HashSet<String>);

#[cfg_attr(unix, allow(dead_code))]
impl ByPath {
    /// `None` when nothing is there.
    fn key(path: &Path) -> Option<String> {
        let whole = std::fs::canonicalize(path).ok()?;
        Some(whole.to_string_lossy().to_lowercase())
    }

    fn add(&mut self, path: &Path) {
        self.0.extend(Self::key(path));
    }

    fn holds(&self, path: &Path) -> bool {
        Self::key(path).is_some_and(|key| self.0.contains(&key))
    }
}

/// Refuses a destination that exists, unless `force`, and one that is not
/// a plain file.
pub fn check_free(path: &Path, force: bool) -> Result<()> {
    let shown = || crate::output::sanitize(&path.display().to_string());
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(SpoError::Io(error).context(shown())),
        Ok(found) if !found.is_file() => Err(SpoError::message(format!(
            "{} exists and is not a plain file, so it is not replaced",
            shown()
        ))),
        Ok(_) if force => Ok(()),
        Ok(_) => Err(SpoError::TargetExists(shown())),
    }
}

/// What one attempt came to.
enum Part {
    /// The last value is whether the server gave a length, which matched.
    Whole(NamedTempFile, QuickXor, Sha256, bool),
    Again(SpoError, Option<std::time::Duration>),
}

/// The directory of a folder download that a file goes into: `root`, which
/// whoever runs the command chose, and the parts below it, which SharePoint
/// named.
#[derive(Debug, Clone, Copy)]
pub struct Below<'a> {
    pub root: &'a Path,
    pub parts: &'a [&'a str],
}

impl Below<'_> {
    /// Looks at every part again. Something else on this computer can put a
    /// symbolic link where a directory was a moment ago. This makes the
    /// moment short; it does not end it.
    fn check(&self) -> Result<()> {
        enter(self.root, self.parts).map(drop).map_err(|why| {
            SpoError::message(format!(
                "the local folder changed while the file was downloaded: {why}"
            ))
        })
    }
}

/// Why a file was not saved, by how far it came.
#[derive(Debug)]
pub enum Failed {
    /// This computer refused before anything was asked, so nothing is known
    /// about the service.
    Before(SpoError),
    /// Graph, asked as the account where the content is. A refusal of the
    /// sign-in here is one of the sign-in.
    Asking(SpoError),
    /// Anything after Graph answered: the server of the content, which is
    /// asked without a token, the check, or this computer.
    Saving(SpoError),
}

impl Failed {
    pub fn into_error(self) -> SpoError {
        match self {
            Self::Before(error) | Self::Asking(error) | Self::Saving(error) => error,
        }
    }
}

/// How far `save` has come.
#[derive(Debug, Clone, Copy)]
enum Stage {
    Before,
    Asking,
    Saving,
}

pub async fn download(
    transport: &Transport,
    content: &ReadRoute,
    expected: &Expected,
    path: &Path,
    force: bool,
    log: Log<'_>,
) -> Result<Saved> {
    fetch(transport, content, expected, path, force, None, log)
        .await
        .map_err(Failed::into_error)
}

/// `download`, which says which request failed. With `below`, the
/// directories are looked at again before the temporary file is made and
/// before it gets its name.
pub async fn fetch(
    transport: &Transport,
    content: &ReadRoute,
    expected: &Expected,
    path: &Path,
    force: bool,
    below: Option<&Below<'_>>,
    log: Log<'_>,
) -> std::result::Result<Saved, Failed> {
    let mut stage = Stage::Before;
    let saved = save(
        transport, content, expected, path, force, below, &mut stage, log,
    )
    .await;
    saved.map_err(|error| match stage {
        Stage::Before => Failed::Before(error),
        Stage::Asking => Failed::Asking(error),
        Stage::Saving => Failed::Saving(error),
    })
}

/// `stage` is where it was when it failed.
#[allow(clippy::too_many_arguments)]
async fn save(
    transport: &Transport,
    content: &ReadRoute,
    expected: &Expected,
    path: &Path,
    force: bool,
    below: Option<&Below<'_>>,
    stage: &mut Stage,
    log: Log<'_>,
) -> Result<Saved> {
    if let Some(below) = below {
        below.check()?;
    }
    check_free(path, force)?;
    let dir = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let mut attempt = 1;
    let (file, quick_xor, sha256, length, served_from) = loop {
        // Asked for each time: the address lives for minutes only.
        *stage = Stage::Asking;
        let address = transport.content_address(content, &mut *log).await?;
        *stage = Stage::Saving;
        let part = match transport.open_content(&address, &mut *log).await {
            Opened::Refused(error) => return Err(error),
            Opened::Again(error, asked) => Part::Again(error, asked),
            Opened::Content(body) => {
                if let Some(below) = below {
                    below.check()?;
                }
                let part = receive(
                    transport,
                    body,
                    dir,
                    &address.host(),
                    expected.size,
                    &mut *log,
                )
                .await;
                transport.quiet.arrived();
                part?
            }
        };
        match part {
            Part::Whole(file, quick_xor, sha256, length) => {
                break (file, quick_xor, sha256, length, address.host())
            }
            Part::Again(error, _) if attempt == MAX_ATTEMPTS => {
                return Err(error.context(format!(
                    "the download failed {attempt} times and nothing was kept"
                )))
            }
            Part::Again(_, asked) => {
                transport.wait_again(attempt, asked, &mut *log).await?;
                attempt += 1;
            }
        }
    };
    let bytes = quick_xor.length();
    let quick_xor = quick_xor.finish();
    if let Some(size) = expected.size.filter(|size| *size != bytes) {
        return Err(SpoError::DownloadMismatch(format!(
            "{bytes} bytes arrived and Graph gives the size as {size}. The file may have changed \
             meanwhile; run the command again"
        )));
    }
    if expected
        .quick_xor
        .as_ref()
        .is_some_and(|wanted| *wanted != quick_xor)
    {
        return Err(SpoError::DownloadMismatch(
            "its hash is not the quickXorHash that Graph gives. The file may have changed \
             meanwhile; run the command again"
                .to_owned(),
        ));
    }
    let checked: Vec<&str> = [
        (expected.size.is_some(), "size"),
        (expected.quick_xor.is_some(), "quickXorHash"),
        (length, "length sent by the server"),
    ]
    .into_iter()
    .filter_map(|(done, name)| done.then_some(name))
    .collect();
    if checked.is_empty() {
        return Err(SpoError::DownloadMismatch(
            "neither Graph nor the server gave a size or a hash, so nothing shows that the file \
             is whole"
                .to_owned(),
        ));
    }
    let shown = crate::output::sanitize(&path.display().to_string());
    file.as_file().sync_all()?;
    if let Some(below) = below {
        below.check()?;
    }
    if force {
        file.persist(path).map_err(|error| error.error)
    } else {
        // Checked again by the rename itself, so a file that appeared
        // meanwhile is not replaced.
        file.persist_noclobber(path).map_err(|error| error.error)
    }
    .map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            SpoError::TargetExists(shown.clone())
        } else {
            SpoError::Io(error).context(format!("saving {shown}"))
        }
    })?;
    Ok(Saved {
        path: path.to_path_buf(),
        bytes,
        sha256: sha256
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        quick_xor,
        checked: checked.join(", "),
        served_from,
    })
}

async fn receive(
    transport: &Transport,
    mut body: crate::http::Content,
    dir: &Path,
    host: &str,
    most: Option<u64>,
    log: Log<'_>,
) -> Result<Part> {
    let mut file = tempfile::Builder::new()
        .prefix(".spo-download-")
        .tempfile_in(dir)
        .map_err(|error| {
            SpoError::Io(error).context(format!(
                "creating a file in {}",
                crate::output::sanitize(&dir.display().to_string())
            ))
        })?;
    let mut quick_xor = QuickXor::default();
    let mut sha256 = Sha256::new();
    let again = |reason: String| {
        Ok(Part::Again(
            SpoError::Unreachable {
                host: host.to_owned(),
                reason,
                attempts: 1,
            },
            None,
        ))
    };
    loop {
        transport
            .quiet
            .moved("received", quick_xor.length(), body.length);
        let next = transport.quiet.watch(body.chunk(), &mut *log).await;
        match next {
            Ok(Some(chunk)) => {
                let chunk = chunk.as_ref();
                // Before it is written: an answer without an end could fill
                // the disk.
                let so_far = quick_xor.length() + chunk.len() as u64;
                if let Some(size) = most.filter(|size| so_far > *size) {
                    return Err(SpoError::DownloadMismatch(format!(
                        "more than the {size} bytes that Graph gives as the size arrived, so the \
                         download was stopped. The file may have changed meanwhile; run the \
                         command again"
                    )));
                }
                file.write_all(chunk)
                    .map_err(|error| SpoError::Io(error).context("writing the download"))?;
                quick_xor.update(chunk);
                sha256.update(chunk);
            }
            Ok(None) => break,
            Err(reason) => return again(reason),
        }
    }
    if body
        .length
        .is_some_and(|length| length != quick_xor.length())
    {
        return again("the download was cut off".to_owned());
    }
    Ok(Part::Whole(file, quick_xor, sha256, body.length.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_from_the_server_stays_inside_the_chosen_directory() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            destination(dir.path(), "Q1 report.xlsx").unwrap(),
            dir.path().join("Q1 report.xlsx")
        );
        for name in [
            "",
            ".",
            "..",
            "../x",
            "a/b",
            "a\\b",
            "C:x",
            "nul",
            "COM1.txt",
            "a\nb",
            "a.",
            ".zshenv",
            ".ssh",
            "conout$",
            "CONIN$.txt",
            "com\u{b9}",
            "LPT\u{b2}.txt",
        ] {
            assert!(destination(dir.path(), name).is_err(), "{name:?}");
        }
        // Three bytes into the first of these is inside a character.
        for name in [
            "\u{e9}\u{e9}.txt",
            "\u{65e5}\u{672c}\u{8a9e}.txt",
            "com\u{b9}0.txt",
            "a.zshenv",
        ] {
            assert!(destination(dir.path(), name).is_ok(), "{name:?}");
        }
        let file = dir.path().join("mine.bin");
        assert_eq!(destination(&file, "../x").unwrap(), file);
    }

    #[test]
    fn an_existing_file_is_replaced_only_with_force_and_a_directory_never() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a");
        assert!(check_free(&file, false).is_ok());
        std::fs::write(&file, "x").unwrap();
        assert_eq!(
            check_free(&file, false).unwrap_err().metadata().0,
            "TargetExists"
        );
        assert!(check_free(&file, true).is_ok());
        assert!(check_free(dir.path(), true).is_err());
    }

    #[test]
    fn a_folder_is_made_one_part_at_a_time_and_never_through_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("out");
        root_dir(&root).unwrap();
        root_dir(&root).unwrap();
        assert!(root_dir(&root.join("a").join("b")).is_err(), "no parents");
        std::fs::write(root.join("file"), "x").unwrap();
        assert!(root_dir(&root.join("file")).is_err());

        make_dir(&root, "a").unwrap();
        make_dir(&root, "a").unwrap();
        make_dir(&root.join("a"), "b").unwrap();
        assert_eq!(enter(&root, &["a", "b"]).unwrap(), root.join("a").join("b"));
        assert!(make_dir(&root, "file").is_err());
        assert!(enter(&root, &["a", ".."]).is_err());
        assert!(enter(&root, &["a", "missing"]).is_err());
        #[cfg(unix)]
        {
            let elsewhere = dir.path().join("elsewhere");
            std::fs::create_dir(&elsewhere).unwrap();
            std::os::unix::fs::symlink(&elsewhere, root.join("link")).unwrap();
            assert!(make_dir(&root, "link").unwrap_err().contains("symbolic"));
            assert!(enter(&root, &["link"]).is_err());
            // One that leads nowhere is not replaced either.
            std::os::unix::fs::symlink(dir.path().join("none"), root.join("dangling")).unwrap();
            assert!(make_dir(&root, "dangling").is_err());
            assert!(root_dir(&root.join("dangling")).is_err());
            assert!(!dir.path().join("none").exists());
        }
    }

    /// What `fetch` asks before the temporary file and before the rename.
    #[cfg(unix)]
    #[test]
    fn a_directory_that_became_a_link_is_seen_when_looked_at_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("out");
        root_dir(&root).unwrap();
        make_dir(&root, "a").unwrap();
        make_dir(&root.join("a"), "b").unwrap();
        let below = Below {
            root: &root,
            parts: &["a", "b"],
        };
        below.check().unwrap();
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::remove_dir_all(root.join("a")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("a")).unwrap();
        std::fs::create_dir(elsewhere.join("b")).unwrap();
        let error = below.check().unwrap_err().to_string();
        assert!(error.contains("symbolic link"), "{error}");
    }

    /// The way of the platforms that are not Unix, which is built here too.
    #[test]
    fn what_a_run_wrote_is_known_by_the_path_that_the_file_system_gives() {
        let dir = tempfile::tempdir().unwrap();
        let mut written = ByPath::default();
        let old = dir.path().join("old.txt");
        std::fs::write(&old, "x").unwrap();
        assert!(!written.holds(&old));
        assert!(!written.holds(&dir.path().join("absent")));
        written.add(&dir.path().join("absent"));
        let new = dir.path().join("New.txt");
        std::fs::write(&new, "x").unwrap();
        written.add(&new);
        assert!(written.holds(&new));
        assert!(!written.holds(&old));
        // By another way to the same file, not by its name.
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        assert!(written.holds(&dir.path().join("sub").join("..").join("New.txt")));
        let other = dir.path().join("new.txt");
        assert_eq!(written.holds(&other), other.exists());
    }

    #[test]
    fn what_a_run_wrote_is_known_under_any_name() {
        let dir = tempfile::tempdir().unwrap();
        let mut written = Written::default();
        let old = dir.path().join("old.txt");
        std::fs::write(&old, "x").unwrap();
        assert!(!written.holds(&old));
        assert!(!written.holds(&dir.path().join("absent")));
        let new = dir.path().join("New.txt");
        std::fs::write(&new, "x").unwrap();
        written.add(&new);
        assert!(written.holds(&new));
        assert!(!written.holds(&old));
        // Only a file system that takes the two names for one says yes.
        let other = dir.path().join("new.txt");
        assert_eq!(written.holds(&other), other.exists());
    }
}
