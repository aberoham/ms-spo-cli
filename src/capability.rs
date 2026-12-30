//! What each command needs, as data, and what can be said about whether an
//! account has it (`docs/SPEC.md` section 6).
//!
//! A command declares its `Need` beside its definition, in `commands`.
//! `spo doctor`, every command's `--help`, the causes given for a 403 and
//! the table in `docs/auth.md` all come from that one declaration.

use crate::commands;
use crate::error::{ErrorKind, SpoError};
use crate::hosts::Resource;
use crate::token::{Access, Credential};

/// What one command needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Need {
    /// The command as typed after `spo`.
    pub command: &'static str,
    /// The least access level.
    pub access: Access,
    /// The hosts it cannot work without.
    pub resources: &'static [Resource],
    /// The Graph permissions of which one is enough, least first; empty
    /// when it does not use Graph.
    pub graph: &'static [&'static str],
    /// The same for the SharePoint hosts.
    pub sharepoint: &'static [&'static str],
    /// A directory role it needs besides.
    pub role: Option<&'static str>,
    /// Whether the answer depends on the site or file it is used on.
    pub per_site: bool,
}

/// What a command needs only for one kind of target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetNeed {
    /// The target, as a person would name it.
    pub target: &'static str,
    /// Graph, or SharePoint: the tenant host stands for the one that has the
    /// site.
    pub resource: Resource,
    /// The permissions of which one is enough, least first.
    pub sufficient: &'static [&'static str],
    /// The command works without it, and then says what it could not tell.
    pub optional: bool,
}

/// Graph permissions that let a signed-in person read sites and files.
pub const GRAPH_SITES: &[&str] = &[
    "Sites.Read.All",
    "Sites.ReadWrite.All",
    "Sites.Manage.All",
    "Sites.FullControl.All",
];
pub const GRAPH_FILES: &[&str] = &[
    "Files.Read.All",
    "Files.ReadWrite.All",
    "Sites.Read.All",
    "Sites.ReadWrite.All",
    "Sites.Manage.All",
    "Sites.FullControl.All",
];
/// `Files.ReadWrite` alone reaches only the person's own files (Docs).
pub const GRAPH_FILES_WRITE: &[&str] = &[
    "Files.ReadWrite.All",
    "Sites.ReadWrite.All",
    "Sites.Manage.All",
    "Sites.FullControl.All",
];
pub const GRAPH_SETTINGS: &[&str] = &[
    "SharePointTenantSettings.Read.All",
    "SharePointTenantSettings.ReadWrite.All",
];
pub const GRAPH_SETTINGS_WRITE: &[&str] = &["SharePointTenantSettings.ReadWrite.All"];
/// Who is in a group of the directory (Docs, for its members). Nothing asks
/// for one of these at sign-in: an administrator consents to it for the app,
/// and a command uses it when the token for Graph holds it.
pub const GRAPH_DIRECTORY: &[&str] = &[
    "GroupMember.ReadBasic.All",
    "GroupMember.Read.All",
    "Group.ReadBasic.All",
    "Group.Read.All",
    "Directory.Read.All",
    "GroupMember.ReadWrite.All",
    "Group.ReadWrite.All",
    // Not in Microsoft's list for this address. It holds all that
    // `Directory.Read.All` does (Derived), so a token with it is asked.
    "Directory.ReadWrite.All",
];
/// Whether somebody in such a group is a guest, and whether the account is
/// enabled (Docs: without a permission for users, only an id comes back).
pub const GRAPH_USERS: &[&str] = &[
    "User.Read.All",
    "Directory.Read.All",
    "User.ReadWrite.All",
    "Directory.ReadWrite.All",
];
/// The owners of a group: Microsoft does not list `GroupMember.ReadBasic.All`
/// for them (Docs).
pub const GRAPH_DIRECTORY_OWNERS: &[&str] = &[
    "GroupMember.Read.All",
    "Group.Read.All",
    "Directory.Read.All",
    "GroupMember.ReadWrite.All",
    "Group.ReadWrite.All",
    "Directory.ReadWrite.All",
];
/// What a command says it looks up, when it looks inside such groups.
pub const IN_A_DIRECTORY_GROUP: &str = "the people inside a group of the directory";

/// Which apps may use a site. An app can have this permission for every site,
/// or full control of one (Docs, Observed). A person needs a role in the tenant
/// and has to belong to the site (Docs): a Global Administrator did it on a
/// site of their own without this permission, and got 403 elsewhere (Observed).
pub const GRAPH_FULL_CONTROL: &[&str] = &["Sites.FullControl.All"];
pub const SHAREPOINT_READ: &[&str] = &[
    "AllSites.Read",
    "AllSites.Write",
    "AllSites.Manage",
    "AllSites.FullControl",
    // An app's own are named otherwise (Docs).
    "Sites.Read.All",
    "Sites.ReadWrite.All",
    "Sites.Manage.All",
    "Sites.FullControl.All",
];
pub const SHAREPOINT_WRITE: &[&str] = &[
    "AllSites.Write",
    "AllSites.Manage",
    "AllSites.FullControl",
    "Sites.ReadWrite.All",
    "Sites.Manage.All",
    "Sites.FullControl.All",
];

/// What `admin-read` asks for on the `-admin` host. Whether less would do is
/// not known (`docs/SPEC.md` Q4).
pub const SHAREPOINT_ADMIN: &[&str] = &["AllSites.FullControl", "Sites.FullControl.All"];

/// A permission by the name it has for an app that signs in as itself.
/// Graph's have one name for both.
pub fn named_for(permission: &'static str, app: bool) -> &'static str {
    match permission {
        "AllSites.Read" if app => "Sites.Read.All",
        "AllSites.Write" if app => "Sites.ReadWrite.All",
        "AllSites.FullControl" if app => "Sites.FullControl.All",
        other => other,
    }
}

/// Every declared need, in the order `doctor` shows them.
pub fn needs() -> impl Iterator<Item = &'static Need> {
    [
        commands::site::NEEDS,
        commands::file::NEEDS,
        commands::folder::NEEDS,
        commands::list::NEEDS,
        commands::item::NEEDS,
        commands::search::NEEDS,
        commands::recycle_bin::NEEDS,
        commands::group::NEEDS,
        commands::link::NEEDS,
        commands::access::NEEDS,
        commands::admin::NEEDS,
    ]
    .into_iter()
    .flatten()
}

pub fn need(command: &str) -> Option<&'static Need> {
    needs().find(|need| need.command == command)
}

impl Need {
    /// Whether the command changes the tenant: only one that does asks for a
    /// level that may.
    pub fn changes_tenant(&self) -> bool {
        matches!(self.access, Access::Write | Access::Admin)
    }

    /// As `scope_holds`, for this command. An app may have full control of
    /// selected sites, which is enough for what a command does on a site,
    /// and for giving other apps a role there. It is refused where a command
    /// needs all sites (Observed).
    pub fn is_held(&self, scope: &str, sufficient: &[&str], app: bool) -> Option<bool> {
        // Selected sites never include the tenant's administration.
        let on_a_site =
            (self.per_site && !self.resources.contains(&Resource::Admin)) || self.controls_a_site();
        held_by(scope, sufficient, on_a_site, app)
    }

    /// Whether it needs full control of the site that it names. A lock of the
    /// site does not stop it (Observed).
    pub fn controls_a_site(&self) -> bool {
        self.graph == GRAPH_FULL_CONTROL
    }

    /// Whether it works only for a person. Graph's search wants the region of
    /// the tenant when an app asks (Docs).
    pub fn person_only(&self) -> bool {
        self.command == "search"
    }

    /// Whether it asks Microsoft Graph who is in a group of the directory
    /// that has access, when the token holds a permission for that.
    pub fn looks_into_directory_groups(&self) -> bool {
        commands::directory::LOOK_INSIDE.contains(&self.command)
    }

    /// What some targets need besides. `--library` looks up the site first,
    /// for which no permission for files is enough (Docs). For a sharing link
    /// Microsoft documents write permissions; these are the ones that the
    /// `file` commands declare for it (`docs/SPEC.md` Q13).
    pub fn for_some_targets(&self) -> Vec<TargetNeed> {
        let any = commands::access::TAKES_ANY_TARGET.contains(&self.command);
        let mut needs = Vec::new();
        if any || commands::file::TAKES_A_LIBRARY.contains(&self.command) {
            needs.push(TargetNeed {
                target: "--library",
                resource: Resource::Graph,
                sufficient: GRAPH_SITES,
                optional: false,
            });
        }
        if any {
            needs.push(TargetNeed {
                target: "a sharing link",
                resource: Resource::Graph,
                sufficient: GRAPH_FILES,
                optional: false,
            });
        }
        if commands::file::TAKES_AN_OPEN_DOCUMENT.contains(&self.command)
            && self.sharepoint.is_empty()
        {
            needs.push(TargetNeed {
                target: "the address of an open document",
                resource: Resource::Tenant,
                sufficient: SHAREPOINT_READ,
                optional: false,
            });
        }
        if self.command == commands::outside::OUTSIDE.command {
            needs.push(TargetNeed {
                target: commands::outside::FLEXIBLE_LINKS,
                resource: Resource::Graph,
                sufficient: GRAPH_FILES,
                optional: true,
            });
        }
        if self.looks_into_directory_groups() {
            needs.push(TargetNeed {
                target: IN_A_DIRECTORY_GROUP,
                resource: Resource::Graph,
                sufficient: GRAPH_DIRECTORY,
                optional: true,
            });
        }
        needs
    }

    /// The need for whoever signed in: an app takes another way for one
    /// command.
    pub fn for_sign_in(&self, credential: &Credential) -> Self {
        if credential.is_app() {
            self.for_app()
        } else {
            *self
        }
    }

    pub fn for_app(&self) -> Self {
        let own = commands::admin::LIST_FOR_APP;
        if self.command == own.command {
            own
        } else {
            *self
        }
    }

    /// The paragraph `--help` ends with.
    pub fn help(&self) -> String {
        let title = match self.command.split_once(" --") {
            Some((_, option)) => format!("With --{option} it needs"),
            None => "Needs".to_owned(),
        };
        let mut lines = vec![format!(
            "{title}:\n  access level   {}",
            self.access.as_str()
        )];
        if self.controls_a_site() {
            lines.push(format!("  Graph          {}, for an app", self.graph[0]));
            lines.push("                 or Sites.Selected and the role full-control".to_owned());
        } else if let Some(least) = self.graph.first() {
            lines.push(format!("  Graph          {least}"));
        }
        let some = self.for_some_targets();
        let mut only = |resource: Resource, title: &str| {
            for need in some.iter().filter(|need| need.resource == resource) {
                lines.push(format!(
                    "  {title:<15}{}, {}for {}",
                    need.sufficient[0],
                    if need.optional { "optional, " } else { "" },
                    need.target
                ));
            }
        };
        only(Resource::Graph, "Graph");
        only(Resource::Tenant, "SharePoint");
        if let Some(least) = self.sharepoint.first() {
            lines.push(format!("  SharePoint     {least}"));
        }
        if let Some(role) = self.role {
            lines.push(format!("  role           {role}"));
        }
        if self.per_site {
            lines.push("  and permission on the site or file itself".to_owned());
        }
        if self.controls_a_site() {
            lines.push("  and, for a person, full control of the site".to_owned());
        }
        if self.person_only() {
            lines.push("  a person's sign-in, not an app's".to_owned());
        }
        let own = self.for_app();
        if own != *self {
            lines.push(format!(
                "An app that signs in as itself needs:\n  access level   {}\n  Graph          {}",
                own.access.as_str(),
                own.graph.first().unwrap_or(&"-")
            ));
        }
        // That the permission is the least is not known.
        let checks = if self.resources.contains(&Resource::Admin) {
            "checks these for your sign-in. Whether less would do is not known."
        } else {
            "checks these for your sign-in."
        };
        lines.push(format!("'spo doctor --for \"{}\"' {checks}", self.command));
        lines.join("\n")
    }
}

/// An answer that keeps "no" apart from "could not tell".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Have,
    Missing,
    Unknown,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Have => "have",
            Self::Missing => "missing",
            Self::Unknown => "unknown",
        }
    }
}

/// Whether a token's scope holds one of `sufficient`. `None` when it cannot
/// be told: no scope was returned, or it names only selected sites, or it is the request's own `.default`,
/// kept because the answer named none. `app` is whether an app signed in as
/// itself.
pub fn scope_holds(scope: &str, sufficient: &[&str], app: bool) -> Option<bool> {
    // Selected sites never include the tenant's administration.
    let by_site = ![
        GRAPH_SETTINGS,
        GRAPH_SETTINGS_WRITE,
        GRAPH_FULL_CONTROL,
        SHAREPOINT_ADMIN,
        GRAPH_DIRECTORY,
        GRAPH_DIRECTORY_OWNERS,
        GRAPH_USERS,
    ]
    .contains(&sufficient);
    held_by(scope, sufficient, by_site, app)
}

/// The first of `sufficient` that the scope of a token names, as written
/// there.
pub fn held_name(scope: &str, sufficient: &[&'static str]) -> Option<&'static str> {
    let held: Vec<&str> = scope
        .split_whitespace()
        .map(|part| part.rsplit('/').next().unwrap_or_default())
        .collect();
    sufficient
        .iter()
        .copied()
        .find(|wanted| held.iter().any(|name| name.eq_ignore_ascii_case(wanted)))
}

/// For a person, a permission of SharePoint is one with SharePoint's own
/// name. The sign-in service repeats Graph's names in a token for SharePoint
/// (Observed), and an app's permissions for SharePoint have those names, so
/// `Sites.Read.All` there is a permission only for an app. `named_in` sorts
/// the names in the same way.
fn held_by(scope: &str, sufficient: &[&str], by_site: bool, app: bool) -> Option<bool> {
    let of_a_person = |name: &&str| SHAREPOINT_PERSON.contains(name);
    let sufficient: Vec<&str> = if !app && sufficient.iter().any(of_a_person) {
        sufficient
            .iter()
            .copied()
            .filter(|name| of_a_person(name))
            .collect()
    } else {
        sufficient.to_vec()
    };
    let held: Vec<String> = scope
        .split_whitespace()
        .map(|part| {
            part.rsplit('/')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
        })
        .collect();
    if sufficient
        .iter()
        .any(|wanted| held.contains(&wanted.to_ascii_lowercase()))
    {
        return Some(true);
    }
    let unclear = held
        .iter()
        .any(|part| by_site && part.ends_with(".selected") || part == ".default");
    (!held.is_empty() && !unclear).then_some(false)
}

/// The permission names in the `scope` of a token, sorted by the API that
/// they belong to. The identity platform lists every permission that was
/// consented to under the resource that was asked for, so a token for
/// SharePoint names Graph's permissions too, and one for Graph SharePoint's
/// (Observed).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Named {
    /// Those of the API that the token is for, without the resource.
    pub own: Vec<String>,
    /// Those that only the other API has.
    pub other: Vec<String>,
    /// Those that are in none of the lists here, such as `openid`.
    pub unknown: Vec<String>,
    /// The sign-in service named none, so what was asked for was kept. An
    /// app's permissions are in the token itself, which `spo` does not read.
    pub unnamed: bool,
}

impl Named {
    /// One line for a person: the API's own names, then the unknown ones.
    pub fn line(&self) -> String {
        let mut line = if self.own.is_empty() && self.unnamed {
            "the sign-in service named none".to_owned()
        } else if self.own.is_empty() {
            "none that spo knows".to_owned()
        } else {
            self.own.join(" ")
        };
        if !self.unknown.is_empty() {
            line.push_str("; also named: ");
            line.push_str(&self.unknown.join(" "));
        }
        line
    }
}

/// What a person's token names for SharePoint. An app's are named as Graph's.
const SHAREPOINT_PERSON: &[&str] = &[
    "AllSites.Read",
    "AllSites.Write",
    "AllSites.Manage",
    "AllSites.FullControl",
];
/// Both APIs have it.
const EITHER: &[&str] = &["Sites.Selected"];

/// Sorts the names in `scope`, the token's for `resource`. `app` is whether
/// an app signed in as itself: its SharePoint permissions have the names of
/// Graph's, so there none can be told apart.
pub fn named_in(scope: &str, resource: Resource, app: bool) -> Named {
    let among = |lists: &[&[&str]], name: &str| {
        lists
            .iter()
            .flat_map(|list| list.iter())
            .any(|known| known.eq_ignore_ascii_case(name))
    };
    let graph: &[&[&str]] = &[
        GRAPH_SITES,
        GRAPH_FILES,
        GRAPH_SETTINGS,
        GRAPH_DIRECTORY,
        GRAPH_USERS,
    ];
    let sharepoint: &[&[&str]] = if app {
        &[SHAREPOINT_READ]
    } else {
        &[SHAREPOINT_PERSON]
    };
    let (own, other) = match resource {
        Resource::Graph => (graph, sharepoint),
        _ => (sharepoint, graph),
    };
    let mut named = Named::default();
    for part in scope.split_whitespace() {
        let name = part.rsplit('/').next().unwrap_or_default();
        // The request's own scope, kept because the answer named none: it
        // is no permission, and neither is the word that goes with it.
        if name.is_empty() || name == ".default" || name == "offline_access" {
            named.unnamed |= name == ".default";
            continue;
        }
        let list = if among(own, name) || among(&[EITHER], name) {
            &mut named.own
        } else if among(other, name) {
            &mut named.other
        } else {
            &mut named.unknown
        };
        if !list.iter().any(|seen| seen.eq_ignore_ascii_case(name)) {
            list.push(name.to_owned());
        }
    }
    // An empty scope names none either.
    named.unnamed |= named.own.is_empty() && named.other.is_empty() && named.unknown.is_empty();
    named
}

/// Adds to a 403 the causes that fit what is known, most likely first
/// (`docs/SPEC.md` section 6.4). It offers them as possibilities: the
/// response itself says only "no".
pub fn explain(error: &mut SpoError, need: &Need, credential: &Credential) {
    let Some(refusal) = error.api_mut() else {
        return;
    };
    let open_site = refusal.kind == ErrorKind::RefusedInOpenSite;
    if !(open_site || refusal.kind == ErrorKind::AccessDenied) || !refusal.causes.is_empty() {
        return;
    }
    let resource = if refusal.host == crate::hosts::GRAPH_HOST {
        Resource::Graph
    } else {
        credential
            .hosts
            .as_ref()
            .and_then(|hosts| hosts.resource_of(&refusal.host))
            .unwrap_or(Resource::Tenant)
    };
    let sufficient = match resource {
        Resource::Graph => need.graph,
        _ => need.sharepoint,
    };
    let scope = credential.scope(resource).unwrap_or_default();
    let mut causes = Vec::new();
    // Observed for a link for anyone on a site that does not allow it.
    if resource == Resource::Graph && refusal.code == "notAllowed" {
        causes.push(
            "the site or the organisation does not allow this, such as sharing with anyone or \
             with people outside"
                .to_owned(),
        );
    }
    let some = need.for_some_targets();
    // A refused sharing link has a message of its own and never gets here.
    // A lookup that is optional is never the request that failed a command.
    let for_a_target = some.iter().find(|some| {
        !some.optional && (some.resource == Resource::Graph) == (resource == Resource::Graph)
    });
    // Which target it was, and which request was refused, is not known here.
    let sufficient = match for_a_target {
        Some(some) if sufficient.is_empty() => some.sufficient,
        _ => sufficient,
    };
    let lacks =
        |sufficient: &[&str]| need.is_held(scope, sufficient, credential.is_app()) == Some(false);
    let always = match resource {
        Resource::Graph => need.graph,
        _ => need.sharepoint,
    };
    // What a person needs instead is named below.
    let own_way = need.controls_a_site() && !credential.is_app();
    if let Some(least) = always.first().filter(|_| lacks(always) && !own_way) {
        causes.push(format!(
            "the token for this host does not hold {}, so an administrator has to consent \
             to it",
            named_for(least, credential.is_app())
        ));
    }
    if let Some(some) = for_a_target.filter(|some| lacks(some.sufficient)) {
        causes.push(format!(
            "the token for this host does not hold {}, which matters if the target was given by \
             {}; an administrator can then consent to it",
            named_for(some.sufficient[0], credential.is_app()),
            some.target
        ));
    }
    if let Some(role) = need.role.filter(|_| !credential.is_app()) {
        causes.push(format!("the account does not have the role {role}"));
    }
    // The tenant's settings have a permission of their own, which no site does.
    if !need.per_site
        && sufficient.iter().any(|one| one.starts_with("Sites."))
        && scope.to_ascii_lowercase().contains(".selected")
        && need.is_held(scope, sufficient, credential.is_app()) != Some(true)
    {
        causes.push(
            if need.controls_a_site() {
                "the app may use only selected sites, and does not have full control of this one"
            } else {
                "the app may use only selected sites, and this needs all of them"
            }
            .to_owned(),
        );
    }
    if own_way {
        causes.push("the account does not have full control of this site".to_owned());
        causes.extend(own_way_in(credential));
    }
    if open_site {
        // The site answered this account a moment later, so nothing that
        // closes a whole site fits: no word about its administrators, a
        // lock, Restricted Access Control or Conditional Access.
        causes
            .push("the account can read the site, and may not open this file or folder".to_owned());
        causes.push(
            "it is in a list or library that Microsoft Graph does not show, where this command \
             does not reach; 'spo list list <site> --include-hidden' shows more of them"
                .to_owned(),
        );
        refusal.causes = causes;
        return;
    }
    if need.per_site {
        causes.push(
            if sufficient == SHAREPOINT_ADMIN {
                "the account has no permission on this site or file, or may not see or change who \
                 has access there"
            } else {
                "the account has no permission on this site or file"
            }
            .to_owned(),
        );
        causes.extend(own_way_in(credential));
        if scope.to_ascii_lowercase().contains(".selected")
            && (need.is_held(scope, sufficient, credential.is_app()) != Some(true)
                || for_a_target.is_some_and(|some| {
                    need.is_held(scope, some.sufficient, credential.is_app()) != Some(true)
                }))
        {
            causes.push(
                if need.resources.contains(&Resource::Admin) {
                    "the app may use only selected sites, and this needs all of them"
                } else {
                    "the app may use only selected sites, and this is not one"
                }
                .to_owned(),
            );
        }
        causes.push("the site is locked or archived".to_owned());
        causes.push("Restricted Access Control limits the site to certain groups".to_owned());
    }
    causes.push(
        if credential.is_app() {
            "Conditional Access for workload identities refuses the app here"
        } else {
            "Conditional Access refuses this device or location"
        }
        .to_owned(),
    );
    refusal.causes = causes;
}

/// What an administrator of the tenant can do about a site that is closed to
/// them (`docs/SPEC.md` section 6.5).
fn own_way_in(credential: &Credential) -> Option<String> {
    (credential.access == Access::Admin && !credential.is_app()).then(|| {
        "being an administrator of the tenant does not open a site. If you should be in this one, \
         'spo admin site admin add <site> --me' makes you its administrator, with a plan first"
            .to_owned()
    })
}

/// What to add to `spo auth login` to sign in as this account is.
pub fn login_with(credential: &Credential) -> &'static str {
    if credential.is_app() {
        " --certificate <file>"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scope_is_read_with_or_without_its_resource_and_in_any_case() {
        let holds = |scope: &str| scope_holds(scope, GRAPH_SITES, false);
        assert_eq!(holds("openid Sites.Read.All"), Some(true));
        assert_eq!(
            holds("https://graph.microsoft.com/sites.fullcontrol.all"),
            Some(true)
        );
        assert_eq!(holds("User.Read Files.Read.All"), Some(false));
        assert_eq!(holds("Sites.Selected"), None);
        assert_eq!(
            scope_holds("Sites.Selected", SHAREPOINT_ADMIN, true),
            Some(false)
        );
        let gone = crate::commands::admin_write::ADMIN_REMOVE_GONE;
        assert_eq!(
            gone.is_held("Sites.Selected", gone.sharepoint, true),
            Some(false)
        );
        assert_eq!(
            scope_holds("Sites.Selected", GRAPH_SETTINGS, true),
            Some(false)
        );
        let on_a_site = need("group member add").unwrap();
        let of_the_tenant = need("admin site get").unwrap();
        let grants = need("admin app-grant list").unwrap();
        assert_eq!(grants.is_held("Sites.Selected", grants.graph, true), None);
        let sites = need("site list").unwrap();
        assert_eq!(
            sites.is_held("Sites.Selected", sites.graph, true),
            Some(false)
        );
        for (need, held) in [(on_a_site, None), (of_the_tenant, Some(false))] {
            assert_eq!(need.is_held("Sites.Selected", need.sharepoint, true), held);
            assert_eq!(
                need.is_held("AllSites.Write", need.sharepoint, true),
                Some(false)
            );
        }
        // For a person, Graph's name in a token for SharePoint is a repeat,
        // and no permission of SharePoint. For an app it is one.
        let repeated = "https://contoso.sharepoint.com/Sites.Read.All";
        assert_eq!(scope_holds(repeated, SHAREPOINT_READ, false), Some(false));
        assert_eq!(scope_holds(repeated, SHAREPOINT_READ, true), Some(true));
        let own = "https://contoso.sharepoint.com/AllSites.Read";
        assert_eq!(scope_holds(own, SHAREPOINT_READ, false), Some(true));
        assert_eq!(
            on_a_site.is_held("Sites.ReadWrite.All", on_a_site.sharepoint, false),
            Some(false)
        );
        assert_eq!(holds(""), None);
        assert_eq!(
            holds("https://contoso.sharepoint.com/.default offline_access"),
            None,
            "the request's own scope says nothing"
        );
    }

    #[test]
    fn the_names_in_a_scope_are_sorted_by_the_api_that_has_them() {
        let graph = "https://graph.microsoft.com/AllSites.FullControl \
                     https://graph.microsoft.com/Files.Read.All \
                     https://graph.microsoft.com/Sites.Read.All openid Made.Up";
        let named = named_in(graph, Resource::Graph, false);
        assert_eq!(named.own, ["Files.Read.All", "Sites.Read.All"]);
        assert_eq!(named.other, ["AllSites.FullControl"]);
        assert_eq!(named.unknown, ["openid", "Made.Up"]);
        assert_eq!(
            named.line(),
            "Files.Read.All Sites.Read.All; also named: openid Made.Up"
        );
        let sharepoint = "https://contoso.sharepoint.com/AllSites.FullControl \
                          https://contoso.sharepoint.com/Files.Read.All \
                          https://contoso.sharepoint.com/SharePointTenantSettings.Read.All";
        let named = named_in(sharepoint, Resource::Tenant, false);
        assert_eq!(named.own, ["AllSites.FullControl"]);
        assert_eq!(
            named.other,
            ["Files.Read.All", "SharePointTenantSettings.Read.All"]
        );
        assert_eq!(named.line(), "AllSites.FullControl");
        // An app's permissions for SharePoint have Graph's names.
        let app = named_in("Sites.Read.All Sites.Selected", Resource::Tenant, true);
        assert_eq!(app.own, ["Sites.Read.All", "Sites.Selected"]);
        let own = named_in(
            "https://graph.microsoft.com/.default offline_access",
            Resource::Graph,
            true,
        );
        assert!(own.own.is_empty() && own.unknown.is_empty() && own.unnamed);
        assert_eq!(own.line(), "the sign-in service named none");
        assert_eq!(
            named_in("Files.Read.All", Resource::Tenant, false).line(),
            "none that spo knows"
        );
    }

    #[test]
    fn a_command_is_declared_once() {
        let mut names: Vec<&str> = needs().map(|need| need.command).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count);
        assert!(need("file list").is_some() && need("nothing").is_none());
    }
}
