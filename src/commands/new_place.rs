//! Where a command that makes something new puts it: the folder that will
//! hold it, and its name.

use url::Url;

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
    /// `what` is the argument's name, and `kind` what will be made: a folder
    /// or a file.
    pub fn parse(what: &str, text: &str, kind: &str) -> Result<Self> {
        // Trimming could drop the last part, and so name another place.
        if text.trim() != text {
            return Err(SpoError::message(format!(
                "{what}: it begins or ends with a space; leave the space out"
            )));
        }
        let (parent, name) = Typed::parse(what, text)?.split(what, kind)?;
        // The plan would not show it, and SharePoint may drop it (Assumption).
        if name.trim() != name {
            return Err(SpoError::message(format!(
                "{what}: the new {kind}'s name begins or ends with a space; leave the space out"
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

/// Whether a path or an address ends as that of a folder does. An address can
/// have more after its path, such as `?web=1`, and that of a view names the
/// folder it shows in its query.
pub fn names_a_folder(text: &str) -> bool {
    text.ends_with('/')
        || Url::parse(text).is_ok_and(|address| {
            let shown = |value: &str| value.starts_with('/') && value.ends_with('/');
            address.path().ends_with('/') || address.query_pairs().any(|(_, value)| shown(&value))
        })
}

pub fn hidden_warning(what: &str, text: Option<&str>) -> Option<String> {
    let hidden = text.map(hidden_characters).unwrap_or_default();
    (!hidden.is_empty()).then(|| {
        format!(
            "{what} holds characters that cannot be seen here: {}",
            hidden.join(", ")
        )
    })
}

/// What a plan has to say about a new name and an address, because looking at
/// them does not show it. `which` says what `item` is.
pub fn name_warnings(name: &str, which: &str, item: &Item) -> Vec<String> {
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
        (which, item.web_url.as_deref()),
        ("the address of the site", item.site_url.as_deref()),
    ] {
        warnings.extend(hidden_warning(what, text));
    }
    warnings
}
