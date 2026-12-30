//! Downloading one file (`docs/SPEC.md` section 4.9): streamed to a
//! temporary file beside the destination, checked, then renamed. The
//! content is never parsed. The temporary file is removed when anything
//! fails, and on Ctrl-C.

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
    if !is_plain_name(name) {
        return Err(SpoError::message(
            "the file's name in SharePoint cannot be used as a local file name; give a file name \
             in --out",
        ));
    }
    // Whoever named the file would choose a file that programs here read by
    // themselves, such as `.zshenv` in a home folder.
    if name.starts_with('.') {
        return Err(SpoError::message(
            "the file's name in SharePoint begins with a dot, and a file with such a name is \
             hidden here and may be one that other programs read by themselves; give a file \
             name in --out",
        ));
    }
    Ok(out.join(name))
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

pub async fn download(
    transport: &Transport,
    content: &ReadRoute,
    expected: &Expected,
    path: &Path,
    force: bool,
    log: Log<'_>,
) -> Result<Saved> {
    check_free(path, force)?;
    let dir = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let mut attempt = 1;
    let (file, quick_xor, sha256, length, served_from) = loop {
        // Asked for each time: the address lives for minutes only.
        let address = transport.content_address(content, &mut *log).await?;
        let part = match transport.open_content(&address, &mut *log).await {
            Opened::Refused(error) => return Err(error),
            Opened::Again(error, asked) => Part::Again(error, asked),
            Opened::Content(body) => {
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
}
