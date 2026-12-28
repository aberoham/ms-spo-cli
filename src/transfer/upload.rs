//! Sending a file's bytes to an upload session (`docs/SPEC.md` section 4.9).
//!
//! The fragments go in order. Nothing in SharePoint changes before the last
//! one arrives, so whatever stops the upload earlier has changed nothing, and
//! the session is cancelled. After a fragment without a clear answer the
//! session is asked what it still expects: it can be completed only once, so
//! sending the same bytes to it again cannot make a second file.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::env::Env;
use crate::error::{Result, SpoError};
use crate::http::{Expects, Fragment, Transport, UploadSession, WriteAnswer, MAX_ATTEMPTS};
use crate::output::sanitize;
use crate::surface::graph;
use crate::transfer::quickxor::QuickXor;

/// A multiple of 320 KiB, as Microsoft requires, and small enough for a slow
/// connection to send within the default `--timeout`.
pub const FRAGMENT_BYTES: u64 = 16 * 320 * 1024;

/// What the plan says about the bytes that will be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    pub size: u64,
    pub sha256: String,
    pub quick_xor: String,
    /// The SHA-256 of each part, so that a file that has changed is noticed
    /// before the part that differs is sent.
    pub parts: Vec<String>,
}

/// The file in SharePoint that a plan replaces, as it was then.
#[derive(Debug, Clone)]
pub struct Pinned {
    pub drive: String,
    pub folder: String,
    pub name: String,
    pub id: String,
    pub e_tag: String,
}

/// A local file that can be sent: a plain one, and not empty.
pub fn open(path: &Path) -> Result<File> {
    let shown = || sanitize(&path.display().to_string());
    let failed = |error| SpoError::Io(error).context(shown());
    // Looked at first, because opening a pipe would wait for its writer.
    let found = std::fs::metadata(path).map_err(failed)?;
    if !found.is_file() {
        return Err(SpoError::message(format!(
            "{} is not a plain file, so it is not uploaded",
            shown()
        )));
    }
    if found.len() == 0 {
        return Err(SpoError::message(format!(
            "{} is empty, and spo does not upload empty files: Microsoft documents no way to do \
             that without the risk of replacing a file",
            shown()
        )));
    }
    File::open(path).map_err(failed)
}

/// Reads the whole file for the plan. Ctrl-C can stop it after each part.
pub async fn measure(path: &Path) -> Result<Content> {
    let mut file = open(path)?;
    let mut quick_xor = QuickXor::default();
    let mut sha256 = Sha256::new();
    let mut parts = Vec::new();
    loop {
        let mut part = Vec::new();
        (&mut file)
            .take(FRAGMENT_BYTES)
            .read_to_end(&mut part)
            .map_err(|error| SpoError::Io(error).context("reading the local file"))?;
        if part.is_empty() {
            break;
        }
        quick_xor.update(&part);
        sha256.update(&part);
        parts.push(hex(Sha256::new_with_prefix(&part)));
        tokio::task::yield_now().await;
    }
    if parts.is_empty() {
        return Err(changed());
    }
    Ok(Content {
        size: quick_xor.length(),
        sha256: hex(sha256),
        quick_xor: quick_xor.finish(),
        parts,
    })
}

fn hex(hash: Sha256) -> String {
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn changed() -> SpoError {
    SpoError::message(
        "the local file is no longer the one that the plan describes. Run the command again",
    )
}

/// Sends the file. An error means that nothing changed in SharePoint, unless
/// `Env::sent_write` is set.
pub async fn send(
    env: &mut Env,
    transport: &Transport,
    session: &UploadSession,
    path: &Path,
    content: &Content,
    pinned: Option<&Pinned>,
) -> Result<WriteAnswer> {
    let mut file = open(path)?;
    let length = file
        .metadata()
        .map_err(|error| SpoError::Io(error).context("reading the local file"))?
        .len();
    if length != content.size {
        return Err(changed());
    }
    let mut offset = 0;
    for (index, hash) in content.parts.iter().enumerate() {
        let length = FRAGMENT_BYTES.min(content.size - offset);
        let mut bytes = vec![0; usize::try_from(length).unwrap_or_default()];
        file.read_exact(&mut bytes)
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::UnexpectedEof => changed(),
                _ => SpoError::Io(error).context("reading the local file"),
            })?;
        // Only what was approved leaves this computer.
        if hex(Sha256::new_with_prefix(&bytes)) != *hash {
            return Err(changed());
        }
        let part = Part {
            bytes: &bytes,
            offset,
            total: content.size,
        };
        if index + 1 == content.parts.len() {
            // It may have grown since the plan.
            let more = file
                .read(&mut [0])
                .map_err(|error| SpoError::Io(error).context("reading the local file"))?;
            if more != 0 {
                return Err(changed());
            }
            return last(env, transport, session, &part, pinned).await;
        }
        middle(env, transport, session, &part).await?;
        offset += length;
    }
    Err(SpoError::message("the plan has no content to send"))
}

struct Part<'a> {
    bytes: &'a [u8],
    offset: u64,
    total: u64,
}

/// SharePoint checks the version when the session is opened. Whether it does
/// so again at the end is not documented, so this looks once more.
async fn still_the_same(env: &mut Env, transport: &Transport, pinned: &Pinned) -> Result<()> {
    let found = graph::child(
        transport,
        &pinned.drive,
        &pinned.folder,
        &pinned.name,
        &mut env.stderr,
    )
    .await
    .map_err(|error| {
        error.context(
            "the file to replace could not be read again just before the end of the upload",
        )
    })?;
    if found.id.as_ref() == Some(&pinned.id) && found.e_tag.as_ref() == Some(&pinned.e_tag) {
        return Ok(());
    }
    Err(SpoError::message(
        "the file in SharePoint has changed since the plan was made. Look at it, then run the \
         command again",
    ))
}

/// Sends a part that is not the last.
async fn middle(
    env: &mut Env,
    transport: &Transport,
    session: &UploadSession,
    part: &Part<'_>,
) -> Result<()> {
    let end = part.offset + part.bytes.len() as u64;
    let mut attempt = 1;
    loop {
        let sent = transport
            .put_fragment(
                session,
                part.bytes,
                part.offset,
                part.total,
                &mut env.stderr,
            )
            .await;
        let (reason, asked, again) = match sent {
            Fragment::Next(next) if next == end => return Ok(()),
            Fragment::Next(next) => return Err(lost(next)),
            Fragment::Complete(_) => {
                // Whatever it made is there, so exit 1 would be wrong.
                env.sent_write = true;
                return Err(SpoError::message(
                    "SharePoint called the upload complete before the end of the file was sent. \
                     Look at what is there before you repeat the command",
                ));
            }
            Fragment::Refused(error) => return Err(error.context("the upload was refused")),
            Fragment::Unclear {
                reason,
                asked,
                again,
                ..
            } => (reason, asked, again),
        };
        if attempt == MAX_ATTEMPTS || !again {
            return Err(SpoError::message(format!(
                "the upload stopped at byte {} of {} (attempts: {attempt}): {reason}",
                part.offset, part.total
            )));
        }
        transport
            .wait_again(attempt, asked, &mut env.stderr)
            .await?;
        attempt += 1;
        match transport.upload_status(session, &mut env.stderr).await {
            Expects::From(next) if next == end => return Ok(()),
            // Sent again if it is still expected. If that is not known, the
            // answer to sending it again tells.
            Expects::From(next) if next != part.offset => return Err(lost(next)),
            Expects::From(_) | Expects::Unknown(None) => {}
            Expects::Unknown(asked) => {
                transport
                    .wait_again(attempt - 1, asked, &mut env.stderr)
                    .await?;
            }
            Expects::Never(reason, _) => {
                return Err(SpoError::message(format!(
                    "the upload stopped at byte {} of {}: {reason}",
                    part.offset, part.total
                )));
            }
            Expects::Gone => {
                return Err(SpoError::message(
                    "SharePoint no longer has the upload. Run the command again",
                ))
            }
        }
    }
}

fn lost(next: u64) -> SpoError {
    SpoError::message(format!(
        "SharePoint expects the upload to go on at byte {next}, which is not where it stopped"
    ))
}

/// Sends the last part, which makes the file. Once it may have arrived and
/// there was no clear answer, only a success is clear, and whatever stops the
/// command must say that the change may have been made (`Env::sent_write`).
async fn last(
    env: &mut Env,
    transport: &Transport,
    session: &UploadSession,
    part: &Part<'_>,
    pinned: Option<&Pinned>,
) -> Result<WriteAnswer> {
    let mut attempt = 1;
    // The last answer that was not clear.
    let mut doubt: Option<String> = None;
    // The wait that SharePoint asked for and that was not made yet.
    let mut owed = None;
    let error = loop {
        // Before every attempt: the wait before it leaves time for a change.
        if let Some(pinned) = pinned {
            if let Err(error) = still_the_same(env, transport, pinned).await {
                break error;
            }
        }
        env.sent_write = true;
        let sent = transport
            .put_fragment(
                session,
                part.bytes,
                part.offset,
                part.total,
                &mut env.stderr,
            )
            .await;
        let (reason, asked, again) = match sent {
            Fragment::Complete(Ok(value)) => return Ok(WriteAnswer::Accepted(value)),
            Fragment::Complete(Err(reason)) => {
                doubt = Some(reason.clone());
                // It is there, so what follows is the look at it.
                (reason, None, false)
            }
            // It cannot expect what lies behind the end.
            Fragment::Next(next) if next >= part.total => {
                let reason = format!("SharePoint expects byte {next} of {}", part.total);
                doubt = Some(reason.clone());
                (reason, None, false)
            }
            Fragment::Next(next) => break lost(next),
            Fragment::Refused(error) => {
                break error.context("the upload was refused at its end");
            }
            Fragment::Unclear {
                reason,
                asked,
                arrived,
                again,
            } => {
                if arrived {
                    doubt = Some(reason.clone());
                }
                (reason, asked, again)
            }
        };
        env.sent_write = doubt.is_some();
        let error = SpoError::message(format!("the end of the upload could not be sent: {reason}"));
        if attempt == MAX_ATTEMPTS || !again {
            owed = asked;
            break error;
        }
        if let Err(error) = transport.wait_again(attempt, asked, &mut env.stderr).await {
            break error;
        }
        attempt += 1;
        // Only a session that still expects these bytes has not been
        // completed with them.
        if doubt.is_some() {
            match transport.upload_status(session, &mut env.stderr).await {
                Expects::From(next) if next == part.offset => {}
                Expects::Unknown(asked) => {
                    owed = asked;
                    break error;
                }
                Expects::Never(reason, asked) => {
                    doubt = Some(reason);
                    owed = asked;
                    break error;
                }
                _ => break error,
            }
        }
    };
    env.sent_write = doubt.is_some();
    match doubt {
        Some(reason) => {
            transport.wait_to_look(owed, &mut env.stderr).await;
            Ok(WriteAnswer::Unclear(reason))
        }
        None => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn measuring_a_file_can_be_stopped() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(2 * FRAGMENT_BYTES).unwrap();
        tokio::select! {
            biased;
            _ = measure(file.path()) => panic!("it left no moment for Ctrl-C"),
            () = std::future::ready(()) => {}
        }
        let content = measure(file.path()).await.unwrap();
        assert_eq!((content.size, content.parts.len()), (2 * FRAGMENT_BYTES, 2));
    }
}
