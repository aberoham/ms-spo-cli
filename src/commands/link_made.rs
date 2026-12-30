//! `link made`: when the sharing links of a site were made and by whom, as
//! far as the site's own list of users and groups tells.
//!
//! SharePoint keeps a group for each sharing link, and the hidden list of a
//! site collection's users and groups has a row for each group, with the
//! date that the row was made and its author (Observed on two sites, by a
//! site administrator). That these are the date and the maker of the link is
//! Derived: nobody has compared them with an audit log.

use std::collections::BTreeMap;

use clap::Args;
use serde_json::{json, Value};
use uuid::Uuid;

use super::access::about_one_list;
use super::item::WINDOWS_WHOLE;
use super::{cell, deliver, Completeness, Human, Session, NO_TOTAL};
use crate::capability::Need;
use crate::cli::Outcome;
use crate::env::Env;
use crate::error::{ErrorKind, Result, SpoError};
use crate::model::access::LinkName;
use crate::model::wire::text;
use crate::odata::{ODataExpr, ODataField};
use crate::output::OutputOptions;
use crate::path::{Place, Typed};
use crate::surface::rest;

/// What `item list` needs, because that is how the rows were first read: by
/// an administrator of the site, and since then by an app with full control
/// and, on one site, by a member (all Observed). One member does not show
/// that every member may, and a visitor was not tried: `refused` says so on a
/// 403, and `doctor` says `unknown` for a sign-in that does not have full
/// control of the site.
pub const NEED: Need = super::list::need("link made");

/// Of a link of the kind `Flexible`: most are for the people they name, and
/// some for the whole organisation or for anyone (Observed).
const UNTOLD: &str = "the people it names, or more: its kind does not tell";

/// What `doctor` says of a sign-in that can read the site and does not have
/// full control of it.
pub const WHO_HAS_READ_IT: &str = "an administrator of a site, an app with full control and, on one \
site, a member have read the site's list of users and groups; whether every member or a visitor may is not known";

pub const ABOUT: &str = "\
Show when each sharing link of a site was made and by whom, as far as the \
site itself tells. It is not an audit log, and does not replace one.

SharePoint keeps a group for each sharing link, named \
SharingLinks.<item id>.<kind>.<link id>, and the site's list of users and \
groups has a row for each group. This command reads those rows. CREATED and \
MADE BY are what that list records for the link's group: when the row was \
made, and its author. spo takes that to be when the link was made and by \
whom; nobody has compared it with the audit log of Microsoft Purview, which \
is the record to trust. 'System Account' means that SharePoint named no \
person, and on some sites it says so for most links.

A link that was revoked has no row, so links that were made and revoked are \
not here. The row of a link that expired, or whose file was deleted, can \
still be there. A SharePoint group that somebody named like the group of a \
link shows here too.

The list belongs to the site collection: for a subsite, the links of the \
whole site collection are shown. KIND is the kind as the name has it, and FOR \
says who can use such a link. The kind Flexible does not tell: most of those \
links are for the people they name, and some for the whole organisation or for \
anyone. 'spo link list' asks Microsoft Graph about one item, and 'spo access \
outside --include-organization' about each that has such a link. A name that is not in the form above is shown \
as it came, and the command exits 4.

The rows are read in one request for each 500, and nothing counts them, so \
the command cannot say that none is missing. If the list is over \
SharePoint's list view threshold, spo does not ask again in the same way: it \
reads the list in windows of ID and says so.

--with-paths asks where each item is: one request for each item that has a \
link, and a second if it is not a file, because the list does not hold \
paths. An item that is not found as a file or folder of the site that you \
named is deleted, in a subsite, in the recycle bin or hidden from you.

Who may run it: an administrator of the site has read this list, an app with \
full control and, on one site, a member. Whether SharePoint shows it to every \
member or to a visitor is not known, and 'spo doctor --site' says 'unknown' for such a sign-in.";

#[derive(Debug, Clone, Args)]
pub struct MadeArgs {
    #[arg(value_name = "SITE", help = "Address or path of a site or subsite")]
    site: String,
    #[arg(long, value_name = "N", value_parser = super::file::limit, help = "Stop after N links")]
    limit: Option<usize>,
    #[arg(
        long,
        help = "Ask where each item is: one or two more requests for each item that has a link"
    )]
    with_paths: bool,
}

pub struct Ready {
    site: Typed,
    limit: Option<usize>,
    with_paths: bool,
}

impl MadeArgs {
    pub fn check(self) -> Result<Ready> {
        Ok(Ready {
            site: Typed::parse("SITE", &self.site)?.site("SITE")?,
            limit: self.limit,
            with_paths: self.with_paths,
        })
    }
}

/// What every row of the list has that names a link's group.
const FILTER: &str = "startswith(Title,'SharingLinks.')";
/// The author's name was read so, and an app got the login name and the
/// address too (Observed). A person's request for them was accepted; what came
/// in that answer was not noted.
const WHOLE_AUTHOR: &[&str] = &[
    "Title",
    "Created",
    "Author/Title",
    "Author/Name",
    "Author/EMail",
];
const NAME_ONLY: &[&str] = &["Title", "Created", "Author/Title"];

const HEADERS: &[&str] = &["CREATED", "MADE BY", "KIND", "FOR", "ITEM", "LINK"];
const HEADERS_WITH_PATHS: &[&str] = &["CREATED", "MADE BY", "KIND", "FOR", "ITEM", "LINK", "PATH"];

const NOTE: &str = "this is no audit log. The date and the maker are what the site's list of \
users and groups records for the group that SharePoint keeps for each link: when its row was made, \
and by whom. spo takes that to be when the link was made and by whom, and nobody has compared it \
with an audit log. A revoked link has no row, so links that were made and revoked are not here. \
'System Account' means that SharePoint named no person";

/// How many items may fail to tell their path before the rest are not asked.
const MOST_FAILURES: usize = 10;

/// Who the list names as the author of a row.
struct Maker {
    name: Option<String>,
    login: Option<String>,
    email: Option<String>,
}

impl Maker {
    fn read(row: &Value) -> Option<Self> {
        let author = row.get("Author").filter(|author| author.is_object())?;
        let maker = Self {
            name: text(author, &["Title"]),
            login: text(author, &["Name"]),
            email: text(author, &["EMail"]),
        };
        (maker.name.is_some() || maker.login.is_some() || maker.email.is_some()).then_some(maker)
    }

    /// Whether it names a person. `Some(false)` for the account that
    /// SharePoint itself acts as, and for an app; `None` when nothing tells.
    /// The login name decides where it came (Community: `SHAREPOINT\system`,
    /// and `i:0i.t|…` for an app). Without one, only the name that was seen
    /// for that account does (Observed, on sites in English).
    fn names_a_person(&self) -> Option<bool> {
        match self.login.as_deref().map(str::to_lowercase) {
            Some(login) if login == "sharepoint\\system" || login.starts_with("i:0i.t|") => {
                Some(false)
            }
            Some(login) if login.contains("|membership|") => Some(true),
            Some(_) => None,
            None if self.name.as_deref() == Some("System Account") => Some(false),
            None => None,
        }
    }

    fn shown(&self) -> String {
        let who = self.name.as_ref().or(self.email.as_ref());
        let who = cell(&who.or(self.login.as_ref()));
        match self.names_a_person() {
            Some(false) => format!("{who} (no person named)"),
            _ => who,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "loginName": self.login,
            "email": self.email,
            "namesAPerson": self.names_a_person(),
        })
    }
}

/// One row of the list.
struct Made {
    row: Option<u64>,
    title: String,
    /// `None` for a title in a form that this tool does not know.
    name: Option<LinkName>,
    created: Option<String>,
    maker: Option<Maker>,
}

impl Made {
    fn read(row: &Value) -> Self {
        let title = text(row, &["Title"]).unwrap_or_default();
        Self {
            row: row.get("Id").and_then(Value::as_u64),
            name: LinkName::exact(&title),
            title,
            created: text(row, &["Created"]),
            maker: Maker::read(row),
        }
    }

    fn item(&self) -> Option<Uuid> {
        Uuid::parse_str(&self.name.as_ref()?.item).ok()
    }

    /// Who can use the link: the short value that `--json` has, and the
    /// words for a person.
    fn audience(&self) -> Option<(&'static str, &'static str)> {
        const NAMED: &str = "the people it names";
        let name = self.name.as_ref()?;
        if name.is_flexible() {
            return Some((UNTOLD, UNTOLD));
        }
        Some(name.audience().map_or((NAMED, NAMED), |audience| {
            (audience.as_str(), audience.shown())
        }))
    }
}

/// Where an item is, as far as it was asked.
enum Found {
    At(String, &'static str),
    /// Neither a file nor a folder of the web answered to the id.
    Absent,
    NotRead,
}

impl Found {
    fn state(&self) -> &'static str {
        match self {
            Self::At(..) => "found",
            Self::Absent => "not found or hidden",
            Self::NotRead => "not read",
        }
    }
}

/// The path of each item that has a link, one after the other.
async fn paths(
    env: &mut Env,
    session: &Session,
    web: &Place,
    made: &[Made],
    reasons: &mut Vec<String>,
) -> BTreeMap<Uuid, Found> {
    let mut found: BTreeMap<Uuid, Found> = BTreeMap::new();
    let mut failures: Vec<SpoError> = Vec::new();
    let mut halted = false;
    let transport = &session.transport;
    for id in made.iter().filter_map(Made::item) {
        if found.contains_key(&id) {
            continue;
        }
        if halted {
            found.insert(id, Found::NotRead);
            continue;
        }
        let file = rest::document(transport, web, id, &mut env.stderr).await;
        let read = match file {
            Ok(place) => Ok(Found::At(place.path.as_str().to_owned(), "file")),
            Err(error) if error.is_absent() => {
                match rest::folder_by_id(transport, web, id, &mut env.stderr).await {
                    Ok(place) => Ok(Found::At(place.path.as_str().to_owned(), "folder")),
                    Err(error) if error.is_absent() => Ok(Found::Absent),
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        };
        match read {
            Ok(place) => {
                found.insert(id, place);
            }
            Err(error) => {
                // A busy server or a refused sign-in would only say so again.
                halted = !about_one_list(&error) || failures.len() + 1 >= MOST_FAILURES;
                failures.push(error);
                found.insert(id, Found::NotRead);
            }
        }
    }
    let not_read = found
        .values()
        .filter(|place| matches!(place, Found::NotRead))
        .count();
    if let Some(first) = failures.first() {
        let rest = if halted { "; stopped asking there" } else { "" };
        reasons.push(format!(
            "where {not_read} of {} items are could not be read{rest}. The first answer was: \
             {first}",
            found.len()
        ));
    }
    found
}

/// Says what is known about who may read the list, on a refusal.
fn refused(error: SpoError) -> SpoError {
    if error.kind() != Some(ErrorKind::AccessDenied) {
        return error;
    }
    error.context(
        "SharePoint did not show the site's list of users and groups, which holds the links' \
         groups. An administrator of a site has read it, an app with full control and, on one \
         site, a member; whether every member or a visitor may is not known. Ask an owner or administrator of the site to run this command, \
         or to add you as an administrator of the site",
    )
}

impl Ready {
    pub async fn run(
        self,
        env: &mut Env,
        options: &OutputOptions,
        session: &Session,
    ) -> Result<Outcome> {
        let headers = if self.with_paths {
            HEADERS_WITH_PATHS
        } else {
            HEADERS
        };
        // Before the reading, not after.
        crate::output::selected_indices(&options.select, headers)?;
        let web = super::site::place(session, &self.site)?;
        let filter = ODataExpr::parse(FILTER)?;
        let fields = |names: &[&str]| -> Result<Vec<ODataField>> {
            names.iter().map(|name| ODataField::parse(name)).collect()
        };
        let whole_author = fields(WHOLE_AUTHOR)?;
        let wanted = rest::RowQuery {
            fields: &whole_author,
            library: false,
            filter: Some(&filter),
            limit: self.limit,
        };
        let transport = &session.transport;
        let first = rest::user_info_rows(transport, &web, &wanted, &mut env.stderr).await;
        // SharePoint answers 400 without a cause to a part of a column that
        // it does not give (Observed for `item list`). Then the one part that
        // was seen to come is asked for, which is another request.
        let unexplained = |error: &SpoError| {
            error
                .api()
                .is_some_and(|refusal| refusal.kind == ErrorKind::Other && refusal.status == 400)
        };
        let (read, name_only) = match first {
            Ok(read) => (read, false),
            Err(error) if unexplained(&error) => {
                use std::io::Write;
                if options.verbose {
                    // The report matters more than this.
                    let _ = writeln!(
                        env.stderr,
                        "SharePoint refused the login name and address of the makers ({error}). \
                         Asking for their names alone."
                    );
                }
                let name_only = fields(NAME_ONLY)?;
                let wanted = rest::RowQuery {
                    fields: &name_only,
                    ..wanted
                };
                let read = rest::user_info_rows(transport, &web, &wanted, &mut env.stderr)
                    .await
                    .map_err(|second| {
                        refused(second).context(format!(
                            "SharePoint refused the read with the makers' login names and \
                             addresses ({error}), and then with their names alone"
                        ))
                    })?;
                (read, true)
            }
            Err(error) => return Err(refused(error)),
        };
        let listing = read.listing;
        let no_total = listing.no_total();
        let mut reasons: Vec<String> = listing.stopped.clone().into_iter().collect();
        // In windows of ID the reader keeps a row that came twice in a row
        // once, and counts it.
        if read.repeated > 0 {
            reasons.push(format!(
                "SharePoint sent {} rows twice, one after the other; each is here once, and the \
                 list probably changed while it was read, so run the command again",
                read.repeated
            ));
        }
        if listing.distinct_rows() < listing.items.len() && reasons.is_empty() {
            reasons.push(
                "SharePoint sent some rows more than once, so the list probably changed while it \
                 was read; run the command again"
                    .to_owned(),
            );
        }
        let made: Vec<Made> = listing.items.iter().map(Made::read).collect();
        let unknown = made.iter().filter(|one| one.name.is_none()).count();
        if unknown > 0 {
            reasons.push(format!(
                "{unknown} of {} rows have a name that begins like that of a link's group and is \
                 not in the form SharingLinks.<item id>.<kind>.<link id>; each is shown with its \
                 name as it came, and what it stands for is not known",
                made.len()
            ));
        }
        let found = if self.with_paths {
            paths(env, session, &web, &made, &mut reasons).await
        } else {
            BTreeMap::new()
        };
        let place = |one: &Made| one.item().and_then(|id| found.get(&id));
        let (mut people, mut nobody, mut untold) = (0, 0, 0);
        for one in &made {
            match one.maker.as_ref().and_then(Maker::names_a_person) {
                Some(true) => people += 1,
                Some(false) => nobody += 1,
                None => untold += 1,
            }
        }
        let address = web.address(session.hosts()?);
        let mut about = vec![("Site", address.clone())];
        if !made.is_empty() {
            let makers = if name_only {
                format!(
                    "{nobody} 'System Account', which names no person; {untold} a name that came \
                     without a login name"
                )
            } else {
                format!(
                    "{people} a person; {nobody} the system or an app, which names no person; \
                     {untold} not known which"
                )
            };
            about.push(("Links", made.len().to_string()));
            about.push(("Made by", makers));
        }
        let rows = made
            .iter()
            .map(|one| {
                let name = one.name.as_ref();
                let mut row = vec![
                    cell(&one.created),
                    one.maker
                        .as_ref()
                        .map_or_else(|| "(not said)".to_owned(), Maker::shown),
                    // A name that is not understood stands here whole.
                    name.map_or_else(|| one.title.clone(), |name| name.kind.clone()),
                    one.audience().map_or("", |(_, shown)| shown).to_owned(),
                    name.map(|name| name.item.clone()).unwrap_or_default(),
                    name.map(|name| name.link.clone()).unwrap_or_default(),
                ];
                if self.with_paths {
                    row.push(match place(one) {
                        Some(Found::At(path, _)) => path.clone(),
                        Some(other) => format!("({})", other.state()),
                        None => String::new(),
                    });
                }
                row
            })
            .collect();
        let links: Vec<Value> = made
            .iter()
            .map(|one| {
                let name = one.name.as_ref();
                let place = place(one);
                json!({
                    "title": one.title,
                    "knownForm": name.is_some(),
                    "itemId": name.map(|name| &name.item),
                    "linkKind": name.map(|name| &name.kind),
                    "audience": one.audience().map(|(short, _)| short),
                    "linkId": name.map(|name| &name.link),
                    "created": one.created,
                    "madeBy": one.maker.as_ref().map(Maker::to_json),
                    "path": match place {
                        Some(Found::At(path, _)) => Some(path),
                        _ => None,
                    },
                    "type": match place {
                        Some(Found::At(_, kind)) => Some(*kind),
                        _ => None,
                    },
                    "pathState": match place {
                        Some(place) => place.state(),
                        None if self.with_paths => "not asked: the name tells no item",
                        None => "not asked",
                    },
                    "rowId": one.row,
                })
            })
            .collect();
        let results = json!({
            "site": address,
            "links": links,
            "makers": {
                "person": people,
                "noPerson": nobody,
                "notKnown": untold,
            },
            // Which of the two requests was answered.
            "makerFields": if name_only { "name only" } else { "name, login name and address" },
            "withPaths": self.with_paths,
            "readInWindows": read.windows.as_ref().map(|windows| json!({
                "highestId": windows.highest,
                "whole": windows.whole,
            })),
        });
        // What is claimed of a read in windows: that each window ended, and
        // no more. A window that did not end is a reason already.
        let windows = read
            .windows
            .as_ref()
            .filter(|windows| windows.whole)
            .map(|_| WINDOWS_WHOLE);
        deliver(
            env,
            options,
            results,
            made.len(),
            &Completeness {
                limited: listing.limited,
                reasons,
                note: Some(NOTE),
                unknown: windows.or(no_total.then_some(NO_TOTAL)),
                also: None,
            },
            Human::Table {
                about,
                headers,
                rows,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn maker(name: Option<&str>, login: Option<&str>) -> Maker {
        Maker {
            name: name.map(str::to_owned),
            login: login.map(str::to_owned),
            email: None,
        }
    }

    #[test]
    fn the_login_name_says_whether_a_person_is_named_and_a_name_alone_only_for_the_system() {
        let person = maker(
            Some("System Account"),
            Some("i:0#.f|membership|alex@contoso.example"),
        );
        // Anybody can be called so.
        assert_eq!(person.names_a_person(), Some(true));
        for login in [
            "SHAREPOINT\\system",
            "sharepoint\\System",
            "i:0i.t|00000003-0000-0ff1-ce00-000000000000|app@sharepoint",
        ] {
            let system = maker(Some("Somebody"), Some(login));
            assert_eq!(system.names_a_person(), Some(false), "{login}");
        }
        assert_eq!(maker(Some("x"), Some("c:0(.s|true")).names_a_person(), None);
        assert_eq!(
            maker(Some("System Account"), None).names_a_person(),
            Some(false)
        );
        assert_eq!(maker(Some("Alex Wilber"), None).names_a_person(), None);
    }

    #[test]
    fn a_row_is_a_link_only_in_the_exact_form() {
        let item = "00000000-0000-4000-8000-000000000062";
        let link = "00000000-0000-4000-8000-000000000061";
        let read = |title: String| Made::read(&json!({"Id": 5, "Title": title}));
        let known = read(format!("SharingLinks.{item}.Brandnew.{link}"));
        assert_eq!(known.name.as_ref().unwrap().kind, "Brandnew");
        assert_eq!(
            known.audience().map(|(short, _)| short),
            Some("a link, for whom is not known")
        );
        let named = read(format!("SharingLinks.{item}.Flexible.{link}"));
        assert_eq!(named.audience().map(|(short, _)| short), Some(UNTOLD));
        for title in [
            "SharingLinks.our own group".to_owned(),
            format!("SharingLinks.{item}.Flexible.{link}.more"),
            format!("SharingLinks.{item}.Flex ible.{link}"),
            format!("SharingLinks.{item}..{link}"),
            format!("SharingLinks.item.Flexible.{link}"),
        ] {
            let other = read(title.clone());
            assert!(other.name.is_none(), "{title}");
            assert_eq!(other.title, title);
        }
    }
}
