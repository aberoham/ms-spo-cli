//! Where a command that makes something new puts it: the folder that will
//! hold it, and its name.

use super::file::{locate, Target};
use super::Session;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::model::wire::{Item, ItemKind};
use crate::output::hidden_characters;
use crate::path::{decode, Typed};

/// Read before any sign-in.
pub struct NewPlace {
    pub parent: Typed,
    pub name: String,
}

impl NewPlace {
    /// `kind` is what will be made: a folder or a file.
    pub fn parse(text: &str, kind: &str) -> Result<Self> {
        // Trimming could drop the last part, and so name another place.
        if text.trim() != text {
            return Err(SpoError::message(
                "PATH: it begins or ends with a space; leave the space out",
            ));
        }
        let (parent, name) = Typed::parse("PATH", text)?.split("PATH", kind)?;
        // The plan would not show it, and SharePoint may drop it (Assumption).
        if name.trim() != name {
            return Err(SpoError::message(format!(
                "PATH: the new {kind}'s name begins or ends with a space; leave the space out"
            )));
        }
        Ok(Self { parent, name })
    }
}

/// The folder or library that will hold the new thing. It is never created.
pub async fn holder(env: &mut Env, session: &Session, parent: Typed, kind: &str) -> Result<Item> {
    let parent = locate(env, session, &Target::Typed(parent))
        .await
        .map_err(|error| match error.kind() {
            Some(ErrorKind::NotFoundOrHidden) => error.context(format!(
                "the folder that should hold the new {kind} was not found, and spo does not \
                 create it"
            )),
            _ => error,
        })?;
    if parent.kind != ItemKind::Folder {
        return Err(SpoError::message(format!(
            "a {kind} can be created only in a library or a folder, and what should hold this \
             one is a {}",
            parent.kind.as_str()
        )));
    }
    Ok(parent)
}

/// What a plan has to say about a name and an address, because looking at
/// them does not show it.
pub fn name_warnings(name: &str, parent: &Item) -> Vec<String> {
    let mut warnings = Vec::new();
    if decode(name).is_some_and(|decoded| decoded != name) {
        warnings.push(
            "the name holds a % code, such as %20, and will have it as written: a path is not \
             decoded"
                .to_owned(),
        );
    }
    for (what, text) in [
        ("the name", Some(name)),
        (
            "the address of the folder that will hold it",
            parent.web_url.as_deref(),
        ),
        ("the address of the site", parent.site_url.as_deref()),
    ] {
        let hidden = text.map(hidden_characters).unwrap_or_default();
        if !hidden.is_empty() {
            warnings.push(format!(
                "{what} holds characters that cannot be seen here: {}",
                hidden.join(", ")
            ));
        }
    }
    warnings
}
