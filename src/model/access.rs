//! Who can reach something, from SharePoint's role assignments.

use serde_json::{json, Value};

use super::group::Member;
use super::wire::text;

/// One role on something: Full Control, Edit, Read and the like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    pub id: Option<i64>,
    pub name: String,
    /// Limited Access: what sharing one item leaves on everything above it.
    pub limited: bool,
}

impl Role {
    pub const SELECT: &'static str = "Id,Name,RoleTypeKind,BasePermissions";

    pub fn read(role: &Value) -> Option<Self> {
        let name = text(role, &["Name"]);
        let kind = role.get("RoleTypeKind").and_then(Value::as_i64);
        // With neither, it does not say what was given.
        (name.is_some() || kind.is_some()).then(|| Self {
            id: role.get("Id").and_then(Value::as_i64),
            name: name.unwrap_or_else(|| "[no name given]".to_owned()),
            // `Guest` and `RestrictedGuest` of `RoleType` (Docs).
            limited: matches!(kind, Some(1 | 9)),
        })
    }
}

/// What one principal was given.
#[derive(Debug, Clone)]
pub struct Assignment {
    pub member: Member,
    pub roles: Vec<Role>,
}

impl Assignment {
    /// The properties that every kind of principal has.
    pub const SELECT: &'static str = "PrincipalId,Member/Id,Member/Title,Member/LoginName,\
Member/PrincipalType,RoleDefinitionBindings/Id,RoleDefinitionBindings/Name,\
RoleDefinitionBindings/RoleTypeKind";

    /// `None` when the principal or the roles are not there to be read.
    pub fn read(value: &Value) -> Option<Self> {
        let member = Member::read(value.get("Member").filter(|member| member.is_object())?);
        // Without its type, a group would pass for a person.
        if member.id.is_none() || member.principal_type.is_none() {
            return None;
        }
        let roles: Vec<Role> = value
            .get("RoleDefinitionBindings")?
            .as_array()?
            .iter()
            .map(Role::read)
            .collect::<Option<_>>()?;
        // Nobody is given nothing.
        (!roles.is_empty()).then_some(Self { member, roles })
    }
}

/// How somebody comes to have access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Direct,
    Group,
    Link,
    SiteAdmin,
}

impl Via {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Group => "group",
            Self::Link => "link",
            Self::SiteAdmin => "site admin",
        }
    }
}

/// One way in.
#[derive(Debug, Clone)]
pub struct Way {
    pub via: Via,
    /// The SharePoint group, when it is one.
    pub group: Option<String>,
    pub roles: Vec<String>,
}

/// Somebody with access, and every way that they have it.
#[derive(Debug, Clone)]
pub struct Reacher {
    pub who: Member,
    pub ways: Vec<Way>,
}

impl Reacher {
    pub fn roles(&self) -> Vec<&str> {
        let mut roles: Vec<&str> = Vec::new();
        for role in self.ways.iter().flat_map(|way| &way.roles) {
            if !roles.contains(&role.as_str()) {
                roles.push(role);
            }
        }
        roles
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.who.id,
            "title": self.who.title,
            "email": self.who.email,
            "loginName": self.who.login,
            "type": kind(&self.who),
            "everyone": EveryoneClaim::of_member(&self.who)
                .map(|claim| claim.to_json(&ClaimSettings::NOT_READ)),
            "roles": self.roles(),
            "ways": self.ways.iter().map(|way| json!({
                "via": way.via.as_str(),
                "group": way.group,
                "roles": way.roles,
            })).collect::<Vec<_>>(),
        })
    }
}

/// A login that stands for everybody who signs in, and not for a group that
/// somebody keeps. Which login is which claim is Community, from the clients'
/// source and from what administrators write, except where a variant says
/// more. Microsoft documents the groups by their display names only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EveryoneClaim {
    /// `c:0(.s|true`, which SharePoint shows as "Everyone" (Observed: the
    /// login and its title, on one tenant).
    Everyone,
    /// `c:0!.s|windows`, "All Users (windows)": everybody who signed in with
    /// a Windows identity, which Microsoft calls All Authenticated Users
    /// (Community; never seen by this tool).
    AllUsersWindows,
    /// `c:0!.s|forms:membership`, "All Users (membership)": Microsoft's All
    /// Forms Users (Community; never seen by this tool).
    AllUsersForms,
    /// `c:0-.f|rolemanager|spo-grid-all-users/<tenant id>`, "Everyone except
    /// external users" (Observed: the login and its title, on one tenant).
    ExceptExternal,
}

/// What is known of one setting of the tenant. Not read, and read without
/// an answer, are not "off".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Setting {
    /// The command did not ask: an ordinary account may not.
    #[default]
    NotRead,
    /// The tenant's settings came, and did not say.
    NotSaid,
    Is(bool),
}

/// The two settings of the tenant that decide whether a guest is given the
/// claims above (Docs: "Grant Everyone claim to external users in Microsoft
/// 365", and `Set-SPOTenant`). They are fields of `_api/SPO.Tenant` on the
/// `-admin` host (Observed), which only an administrator can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClaimSettings {
    /// `ShowEveryoneClaim`.
    pub show_everyone: Setting,
    /// `ShowAllUsersClaim`.
    pub show_all_users: Setting,
}

impl ClaimSettings {
    /// For a command that does not read the tenant's settings.
    pub const NOT_READ: Self = Self {
        show_everyone: Setting::NotRead,
        show_all_users: Setting::NotRead,
    };

    /// From the tenant's settings as `admin settings get --all` reads them.
    /// A field that is missing, `null` or no flag did not say.
    pub fn read(settings: &Value) -> Self {
        let flag = |name: &str| match settings.get(name).and_then(Value::as_bool) {
            Some(value) => Setting::Is(value),
            None => Setting::NotSaid,
        };
        Self {
            show_everyone: flag("ShowEveryoneClaim"),
            show_all_users: flag("ShowAllUsersClaim"),
        }
    }
}

/// Whether guests are among those a claim stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guests {
    /// The claim is for the organisation's own people (Docs).
    Never,
    Included,
    NotIncluded,
    /// The setting that decides it was not read, or did not say.
    NotKnown,
}

impl EveryoneClaim {
    /// Letter case does not matter in a login name.
    pub fn of(login: &str) -> Option<Self> {
        let login = login.to_lowercase();
        if login == "c:0(.s|true" {
            Some(Self::Everyone)
        } else if login == "c:0!.s|windows" {
            Some(Self::AllUsersWindows)
        } else if matches!(
            login.as_str(),
            "c:0!.s|forms:membership" | "c:0!.s|forms%3amembership"
        ) {
            Some(Self::AllUsersForms)
        } else if login.contains("|spo-grid-all-users/") {
            Some(Self::ExceptExternal)
        } else {
            None
        }
    }

    /// A SharePoint group is never one, whatever its title or login name
    /// says: anybody who may make a group names it. Its login name is its
    /// title.
    pub fn of_member(member: &Member) -> Option<Self> {
        if member.principal_type == Some(8) {
            return None;
        }
        Self::of(member.login.as_deref()?)
    }

    /// The word for a column, which claims nothing about guests.
    pub fn name(self) -> &'static str {
        match self {
            Self::Everyone => "everyone",
            Self::AllUsersWindows => "all users (windows)",
            Self::AllUsersForms => "all users (forms)",
            Self::ExceptExternal => "everyone except guests",
        }
    }

    /// The setting of the tenant that decides whether guests count (Docs).
    pub fn setting(self) -> Option<&'static str> {
        match self {
            Self::Everyone => Some("ShowEveryoneClaim"),
            Self::AllUsersWindows | Self::AllUsersForms => Some("ShowAllUsersClaim"),
            Self::ExceptExternal => None,
        }
    }

    fn value(self, settings: &ClaimSettings) -> Option<Setting> {
        match self {
            Self::Everyone => Some(settings.show_everyone),
            Self::AllUsersWindows | Self::AllUsersForms => Some(settings.show_all_users),
            Self::ExceptExternal => None,
        }
    }

    pub fn guests(self, settings: &ClaimSettings) -> Guests {
        match self.value(settings) {
            None => Guests::Never,
            Some(Setting::Is(true)) => Guests::Included,
            Some(Setting::Is(false)) => Guests::NotIncluded,
            Some(Setting::NotRead | Setting::NotSaid) => Guests::NotKnown,
        }
    }

    /// Whom the claim stands for, and how much of that is known.
    pub fn describe(self, settings: &ClaimSettings) -> String {
        // That the organisation's own people hold the two older claims in
        // SharePoint Online was never seen (Assumption), so it is not said
        // as a fact.
        let whom = match self {
            Self::Everyone | Self::ExceptExternal => "everyone in the organisation",
            Self::AllUsersWindows => {
                "the older claim \"All Users (windows)\", which probably stands for everyone in \
                 the organisation (not confirmed)"
            }
            Self::AllUsersForms => {
                "the older claim \"All Users (membership)\", which probably stands for everyone \
                 in the organisation (not confirmed)"
            }
        };
        let (Some(setting), Some(value)) = (self.setting(), self.value(settings)) else {
            return format!("{whom} except guests");
        };
        match value {
            Setting::NotRead => format!(
                "{whom}; whether guests are included depends on a tenant setting that was not \
                 read ({setting})"
            ),
            Setting::NotSaid => format!(
                "{whom}; whether guests are included is not known, because the tenant's \
                 settings did not say what {setting} is"
            ),
            Setting::Is(true) => {
                format!("{whom}, guests included: the tenant setting {setting} is true")
            }
            Setting::Is(false) => {
                format!("{whom}, without guests: the tenant setting {setting} is false")
            }
        }
    }

    /// The same for `--json`. `guestsIncluded` is `null` when it is not known.
    pub fn to_json(self, settings: &ClaimSettings) -> Value {
        let value = self.value(settings);
        json!({
            "claim": self.name(),
            "guestsIncluded": match self.guests(settings) {
                Guests::Never | Guests::NotIncluded => Some(false),
                Guests::Included => Some(true),
                Guests::NotKnown => None,
            },
            "setting": self.setting(),
            "settingRead": value.map(|value| value != Setting::NotRead),
            "settingValue": match value {
                Some(Setting::Is(value)) => Some(value),
                _ => None,
            },
            "says": self.describe(settings),
        })
    }
}

/// What kind of principal it is. The logins that mean "everyone" matter most
/// in a report like this one.
pub fn kind(member: &Member) -> &'static str {
    // Letter case does not matter in a login name.
    let login = member.login.as_deref().unwrap_or_default().to_lowercase();
    if is_link(member) {
        return link_audience(member.title.as_deref().unwrap_or_default());
    }
    if let Some(claim) = EveryoneClaim::of_member(member) {
        claim.name()
    } else if login.contains("|federateddirectoryclaimprovider|") {
        if login.ends_with("_o") {
            "Microsoft 365 group owners"
        } else {
            "Microsoft 365 group"
        }
    } else {
        member.kind()
    }
}

/// Whether a SharePoint group is the one behind a sharing link: SharePoint
/// names them so (Observed).
pub fn is_link(member: &Member) -> bool {
    // Anybody can have such a display name, so it must be a SharePoint group.
    member.principal_type == Some(8)
        && member
            .title
            .as_deref()
            .is_some_and(|title| title.starts_with("SharingLinks."))
}

/// The kind of link that does not tell who can use it. Most are for named
/// people, and some for the whole organisation or for anyone (Observed).
/// Microsoft Graph says which.
const FLEXIBLE: &str = "Flexible";

/// Who can use the link that a group stands for, from the part of its name
/// that says so (Community). The members of the group are only those who have
/// used it, or whom it was made for.
fn link_audience(title: &str) -> &'static str {
    let kind = title.split('.').nth(2).unwrap_or_default();
    if kind.starts_with("Anonymous") {
        "link for anyone"
    } else if matches!(kind, "OrganizationView" | "OrganizationEdit") {
        "link for the organisation"
    } else if kind == FLEXIBLE {
        "link for specific people, or for more"
    } else if matches!(kind, "Direct" | "DirectView" | "DirectEdit") {
        "link for specific people"
    } else {
        "link, audience unknown"
    }
}

/// What the name of a link's group says:
/// `SharingLinks.<id of the item>.<kind>.<id of the link>` (Observed).
#[derive(Debug)]
pub struct LinkName {
    pub item: String,
    /// As the name has it, such as `AnonymousView`.
    pub kind: String,
    pub link: String,
}

impl LinkName {
    pub fn read(title: &str) -> Option<Self> {
        let mut parts = title.strip_prefix("SharingLinks.")?.split('.');
        let (item, kind, link) = (parts.next()?, parts.next()?, parts.next()?);
        Some(Self {
            item: item.to_owned(),
            kind: kind.to_owned(),
            link: link.to_owned(),
        })
    }

    /// The same, for a name that has these three parts and nothing else:
    /// the ids as GUIDs, and a kind of letters and digits.
    pub fn exact(title: &str) -> Option<Self> {
        let name = Self::read(title)?;
        let id = |text: &str| text.len() == 36 && uuid::Uuid::parse_str(text).is_ok();
        let sound = title.matches('.').count() == 3
            && id(&name.item)
            && id(&name.link)
            && !name.kind.is_empty()
            && name.kind.chars().all(|c| c.is_ascii_alphanumeric());
        sound.then_some(name)
    }

    /// Whether the kind leaves open who can use the link.
    pub fn is_flexible(&self) -> bool {
        self.kind == FLEXIBLE
    }

    /// The same for the title of a link's group, also when the rest of it is
    /// not in the form of one.
    pub fn title_is_flexible(title: &str) -> bool {
        title.starts_with("SharingLinks.") && title.split('.').nth(2) == Some(FLEXIBLE)
    }

    /// Who can use a link of this kind, in the words of `Audience`. `None`
    /// for one that is for the people it names, and for one whose kind does
    /// not tell (`is_flexible`).
    pub fn audience(&self) -> Option<Audience> {
        // The group is named like its link, and only that is asked here.
        let group = Member {
            principal_type: Some(8),
            title: Some(format!(
                "SharingLinks.{}.{}.{}",
                self.item, self.kind, self.link
            )),
            ..Member::default()
        };
        audience(&group)
    }
}

/// Who can come in through an entry that is not simply one of the people of
/// the organisation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Guest,
    Anyone,
    /// One of the claims that a guest is given if the tenant says so.
    Everyone(EveryoneClaim),
    EveryoneExceptGuests,
    Organization,
    /// A link of a kind that this tool does not know.
    UnknownLink,
}

impl Audience {
    /// For a person: the short value, but for a link for the organisation
    /// the sentence that the plans have for it.
    pub fn shown(self) -> &'static str {
        match self {
            Self::Organization => crate::model::link::ORGANISATION,
            other => other.as_str(),
        }
    }

    /// The short value that `--json` has, for a script to match on.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Guest => "guest",
            Self::Anyone => "anyone with the link",
            Self::Everyone(EveryoneClaim::AllUsersWindows) => {
                "all users (windows); guests if the tenant says so"
            }
            Self::Everyone(EveryoneClaim::AllUsersForms) => {
                "all users (forms); guests if the tenant says so"
            }
            Self::Everyone(_) => "everyone; guests if the tenant says so",
            Self::EveryoneExceptGuests => "everyone except guests",
            Self::Organization => "the organisation, with the link",
            Self::UnknownLink => "a link, for whom is not known",
        }
    }

    /// Whether it can let somebody from outside the organisation in. An
    /// unknown link could be for anybody. "Everyone" counts, because no
    /// command that asks this has read the setting that could rule guests
    /// out: not known is not "no".
    pub fn is_outside(self) -> bool {
        matches!(
            self,
            Self::Guest | Self::Anyone | Self::Everyone(_) | Self::UnknownLink
        )
    }

    /// The claim, if it is one that stands for everybody.
    pub fn claim(self) -> Option<EveryoneClaim> {
        match self {
            Self::Everyone(claim) => Some(claim),
            Self::EveryoneExceptGuests => Some(EveryoneClaim::ExceptExternal),
            _ => None,
        }
    }
}

/// Whether an entry only stands for a link for anyone, whose own group is
/// there as well (Observed).
pub fn stands_for_a_link(member: &Member) -> bool {
    let login = member.login.as_deref().unwrap_or_default();
    login.to_lowercase().starts_with("c:0u.c|tenant|a.")
}

/// `None` for one of the organisation's own people, for a link for named
/// people or of a kind that does not tell for whom, and for a group whose members would have to be asked for.
pub fn audience(member: &Member) -> Option<Audience> {
    match kind(member) {
        "link for anyone" => return Some(Audience::Anyone),
        "link for the organisation" => return Some(Audience::Organization),
        "link, audience unknown" => return Some(Audience::UnknownLink),
        _ => {}
    }
    match EveryoneClaim::of_member(member) {
        Some(EveryoneClaim::ExceptExternal) => return Some(Audience::EveryoneExceptGuests),
        Some(claim) => return Some(Audience::Everyone(claim)),
        None => {}
    }
    let login = member.login.as_deref().unwrap_or_default().to_lowercase();
    // A guest account (Observed). Somebody who proves an address with a code,
    // or came with a Microsoft account before there were guest accounts
    // (Community).
    [
        "#ext#",
        "urn%3aspo%3aguest#",
        "urn:spo:guest#",
        "|live.com#",
    ]
    .iter()
    .any(|sign| login.contains(sign))
    .then_some(Audience::Guest)
}

#[derive(Debug, Default)]
pub struct Report {
    pub reachers: Vec<Reacher>,
}

impl Report {
    /// Adds one way in for `who`. The login tells one from another, and so
    /// do the id and the kind where both entries have them: a SharePoint
    /// group can be called what a claim's login is, and is not that claim.
    /// Without a login on both sides the id alone decides.
    pub fn add(&mut self, who: &Member, way: Way) {
        fn agree<T: PartialEq>(one: Option<T>, other: Option<T>) -> bool {
            match (one, other) {
                (Some(one), Some(other)) => one == other,
                _ => true,
            }
        }
        let same = |known: &Member| match (&known.login, &who.login) {
            (Some(a), Some(b)) => {
                a.eq_ignore_ascii_case(b)
                    && agree(known.id, who.id)
                    && agree(known.principal_type, who.principal_type)
            }
            _ => known.id.is_some() && known.id == who.id,
        };
        match self.reachers.iter_mut().find(|known| same(&known.who)) {
            Some(known) => {
                if known.who.email.is_none() {
                    known.who.email.clone_from(&who.email);
                }
                known.ways.push(way);
            }
            None => self.reachers.push(Reacher {
                who: who.clone(),
                ways: vec![way],
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyone_is_told_from_a_group() {
        for (login, wanted) in [
            ("c:0(.s|true", "everyone"),
            ("C:0(.S|True", "everyone"),
            ("c:0!.s|windows", "all users (windows)"),
            ("C:0!.S|Windows", "all users (windows)"),
            ("c:0!.s|forms:membership", "all users (forms)"),
            ("c:0!.s|forms%3amembership", "all users (forms)"),
            // Another provider is not known, and is not called everyone.
            ("c:0!.s|trusted:adfs", "security group"),
            (
                "c:0-.f|rolemanager|spo-grid-all-users/00000000-0000-4000-8000-000000000002",
                "everyone except guests",
            ),
            (
                "c:0o.c|federateddirectoryclaimprovider|00000000-0000-4000-8000-000000000003_o",
                "Microsoft 365 group owners",
            ),
            (
                "c:0o.c|federateddirectoryclaimprovider|00000000-0000-4000-8000-000000000003",
                "Microsoft 365 group",
            ),
            (
                "c:0t.c|tenant|00000000-0000-4000-8000-000000000004",
                "security group",
            ),
        ] {
            let member = Member {
                login: Some(login.into()),
                principal_type: Some(4),
                ..Member::default()
            };
            assert_eq!(kind(&member), wanted, "{login}");
        }
    }

    fn claim(login: &str) -> EveryoneClaim {
        EveryoneClaim::of(login).unwrap()
    }

    const EVERYONE: &str = "c:0(.s|true";
    const WINDOWS: &str = "c:0!.s|windows";
    const FORMS: &str = "c:0!.s|forms:membership";
    const STAFF: &str =
        "c:0-.f|rolemanager|spo-grid-all-users/00000000-0000-4000-8000-000000000002";

    /// Each claim, with its setting not read, read without an answer, on and
    /// off. Only a setting that was read and said so rules guests in or out.
    #[test]
    fn what_a_claim_says_of_guests_goes_by_what_is_known_of_its_setting() {
        let with = |everyone, all_users| ClaimSettings {
            show_everyone: everyone,
            show_all_users: all_users,
        };
        use Setting::{Is, NotRead, NotSaid};
        for (login, setting) in [
            (EVERYONE, "ShowEveryoneClaim"),
            (WINDOWS, "ShowAllUsersClaim"),
            (FORMS, "ShowAllUsersClaim"),
        ] {
            let claim = claim(login);
            assert_eq!(claim.setting(), Some(setting));
            // The other setting says nothing about this claim.
            let known = |value| match claim {
                EveryoneClaim::Everyone => with(value, Is(true)),
                _ => with(Is(true), value),
            };
            for (value, guests, included, read, said, words) in [
                (
                    NotRead,
                    Guests::NotKnown,
                    Value::Null,
                    false,
                    Value::Null,
                    "depends on a tenant setting that was not read",
                ),
                (
                    NotSaid,
                    Guests::NotKnown,
                    Value::Null,
                    true,
                    Value::Null,
                    "is not known, because the tenant's settings did not say",
                ),
                (
                    Is(true),
                    Guests::Included,
                    true.into(),
                    true,
                    true.into(),
                    "guests included: the tenant setting",
                ),
                (
                    Is(false),
                    Guests::NotIncluded,
                    false.into(),
                    true,
                    false.into(),
                    "without guests: the tenant setting",
                ),
            ] {
                let settings = known(value);
                assert_eq!(claim.guests(&settings), guests, "{login} {value:?}");
                let says = claim.describe(&settings);
                match claim {
                    EveryoneClaim::Everyone => {
                        assert!(says.starts_with("everyone in the organisation"), "{says}");
                    }
                    // Not said as a fact of the older claims.
                    _ => assert!(
                        says.starts_with("the older claim \"All Users (")
                            && says.contains("probably stands for everyone in the organisation")
                            && says.contains("(not confirmed)"),
                        "{says}"
                    ),
                }
                assert!(says.contains(words) && says.contains(setting), "{says}");
                assert_eq!(
                    claim.to_json(&settings),
                    json!({
                        "claim": claim.name(),
                        "guestsIncluded": included,
                        "setting": setting,
                        "settingRead": read,
                        "settingValue": said,
                        "says": says,
                    })
                );
            }
        }
        assert_eq!(
            claim(EVERYONE).describe(&ClaimSettings::NOT_READ),
            "everyone in the organisation; whether guests are included depends on a tenant \
             setting that was not read (ShowEveryoneClaim)"
        );
        // The older claims are named as what they are.
        let says = claim(WINDOWS).describe(&ClaimSettings::NOT_READ);
        assert_eq!(
            says,
            "the older claim \"All Users (windows)\", which probably stands for everyone in the \
             organisation (not confirmed); whether guests are included depends on a tenant \
             setting that was not read (ShowAllUsersClaim)"
        );
        let says = claim(FORMS).describe(&ClaimSettings::NOT_READ);
        assert!(says.contains("\"All Users (membership)\""), "{says}");
    }

    /// "Everyone except external users" has no guests, whatever the tenant
    /// says of the other claims, and needs no setting to say so.
    #[test]
    fn everyone_except_guests_needs_no_setting() {
        let claim = claim(STAFF);
        for settings in [
            ClaimSettings::NOT_READ,
            ClaimSettings::read(&json!({"ShowEveryoneClaim": true, "ShowAllUsersClaim": true})),
        ] {
            assert_eq!(claim.guests(&settings), Guests::Never);
            assert_eq!(
                claim.to_json(&settings),
                json!({
                    "claim": "everyone except guests",
                    "guestsIncluded": false,
                    "setting": null,
                    "settingRead": null,
                    "settingValue": null,
                    "says": "everyone in the organisation except guests",
                })
            );
        }
    }

    /// The settings as the administration sends them (Observed, in
    /// `tests/recordings/settings.json`). A field that is missing, `null` or
    /// of another type did not say: that is not "off".
    #[test]
    fn the_settings_of_the_claims_are_read_and_unknown_is_not_off() {
        let sent = json!({"ShowAllUsersClaim": false, "ShowEveryoneClaim": false,
                          "ShowEveryoneExceptExternalUsersClaim": true});
        let settings = ClaimSettings::read(&sent);
        assert_eq!(settings.show_everyone, Setting::Is(false));
        assert_eq!(settings.show_all_users, Setting::Is(false));
        assert_eq!(claim(EVERYONE).guests(&settings), Guests::NotIncluded);
        for odd in [
            json!({}),
            json!({"ShowEveryoneClaim": null, "ShowAllUsersClaim": null}),
            json!({"ShowEveryoneClaim": "false", "ShowAllUsersClaim": 0}),
            json!([]),
        ] {
            let settings = ClaimSettings::read(&odd);
            assert_eq!(settings.show_everyone, Setting::NotSaid, "{odd}");
            assert_eq!(settings.show_all_users, Setting::NotSaid, "{odd}");
            assert_eq!(claim(EVERYONE).guests(&settings), Guests::NotKnown);
            assert_eq!(claim(WINDOWS).guests(&settings), Guests::NotKnown);
        }
        assert_eq!(ClaimSettings::default(), ClaimSettings::NOT_READ);
    }

    /// Guests can be among everyone, so such a role is shown as open to the
    /// outside while nothing rules them out.
    #[test]
    fn the_audience_of_a_claim_is_outside_unless_it_is_for_the_organisation_alone() {
        for (login, wanted, outside) in [
            (EVERYONE, Audience::Everyone(EveryoneClaim::Everyone), true),
            (
                WINDOWS,
                Audience::Everyone(EveryoneClaim::AllUsersWindows),
                true,
            ),
            (
                FORMS,
                Audience::Everyone(EveryoneClaim::AllUsersForms),
                true,
            ),
            (STAFF, Audience::EveryoneExceptGuests, false),
        ] {
            let member = Member {
                login: Some(login.into()),
                principal_type: Some(4),
                ..Member::default()
            };
            let found = audience(&member).unwrap();
            assert_eq!(found, wanted);
            assert_eq!(found.is_outside(), outside, "{login}");
            assert_eq!(found.claim(), EveryoneClaim::of(login));
            assert!(!found.as_str().contains("guests included"));
        }
        // A SharePoint group is a group, whatever somebody called it: a
        // link's, and an ordinary one whose title is the login of a claim.
        for (login, title) in [
            (EVERYONE, "SharingLinks.a.Flexible.b"),
            (EVERYONE, EVERYONE),
            (WINDOWS, WINDOWS),
            (STAFF, "Everyone except external users"),
        ] {
            let group = Member {
                login: Some(login.into()),
                title: Some(title.into()),
                principal_type: Some(8),
                ..Member::default()
            };
            assert_eq!(EveryoneClaim::of_member(&group), None, "{title}");
            assert!(!kind(&group).contains("everyone") && !kind(&group).contains("all users"));
            if !is_link(&group) {
                assert_eq!(kind(&group), "SharePoint group");
                // So its members are asked for, like those of any group.
                assert_eq!(audience(&group), None);
            }
        }
    }

    #[test]
    fn a_links_group_says_who_can_use_it() {
        for (kind, wanted) in [
            ("AnonymousView", "link for anyone"),
            ("OrganizationEdit", "link for the organisation"),
            ("Flexible", "link for specific people, or for more"),
            ("DirectView", "link for specific people"),
            ("New", "link, audience unknown"),
        ] {
            let member = Member {
                title: Some(format!("SharingLinks.a.{kind}.b")),
                principal_type: Some(8),
                ..Member::default()
            };
            assert_eq!(super::kind(&member), wanted);
            let person = Member {
                principal_type: Some(1),
                ..member
            };
            assert!(!is_link(&person));
        }
    }

    /// A SharePoint group whose title is the login of "Everyone" and the
    /// claim itself are two entries, whichever comes first. One person who
    /// comes in two ways is still one.
    #[test]
    fn a_group_named_like_a_claim_and_the_claim_are_two_entries() {
        let way = || Way {
            via: Via::Direct,
            group: None,
            roles: vec!["Read".to_owned()],
        };
        let group = Member {
            id: Some(7),
            login: Some(EVERYONE.into()),
            title: Some(EVERYONE.into()),
            principal_type: Some(8),
            ..Member::default()
        };
        let claim = Member {
            id: Some(12),
            login: Some("C:0(.S|True".into()),
            title: Some("Everyone".into()),
            principal_type: Some(4),
            ..Member::default()
        };
        for order in [[&group, &claim], [&claim, &group]] {
            let mut report = Report::default();
            for member in order {
                report.add(member, way());
            }
            // Again, by the same id and kind: one more way, not one more entry.
            report.add(&claim, way());
            let mut kinds: Vec<(&str, usize)> = report
                .reachers
                .iter()
                .map(|one| (kind(&one.who), one.ways.len()))
                .collect();
            kinds.sort_unstable();
            assert_eq!(kinds, [("SharePoint group", 1), ("everyone", 2)]);
            let claims = report
                .reachers
                .iter()
                .map(|one| one.to_json()["everyone"].is_object());
            assert_eq!(claims.filter(|is| *is).count(), 1);
        }
        // The same login with the same kind, and an id on one side only.
        let mut report = Report::default();
        report.add(&claim, way());
        report.add(
            &Member {
                id: None,
                ..claim.clone()
            },
            way(),
        );
        assert_eq!(report.reachers.len(), 1);
        // The same kind and login under two ids are two.
        report.add(
            &Member {
                id: Some(13),
                ..claim.clone()
            },
            way(),
        );
        assert_eq!(report.reachers.len(), 2);
    }

    #[test]
    fn an_assignment_that_cannot_be_read_is_not_nobody() {
        for value in [
            json!({}),
            json!({"Member": {"Title": "x"}, "RoleDefinitionBindings": []}),
            json!({"Member": {"Id": 1, "PrincipalType": 1}, "RoleDefinitionBindings": null}),
            json!({"Member": {"Id": 1, "PrincipalType": 1}, "RoleDefinitionBindings": []}),
            json!({"Member": {"Id": 1}, "RoleDefinitionBindings": [{"Name": "Read"}]}),
            json!({"Member": {"Id": 1, "PrincipalType": 1},
                   "RoleDefinitionBindings": [{"Name": "Read"}, {}]}),
        ] {
            assert!(Assignment::read(&value).is_none(), "{value}");
        }
    }
}
