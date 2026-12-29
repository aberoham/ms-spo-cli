//! SharePoint's permission masks (`docs/SPEC.md` section 8).

use serde_json::Value;

/// A set of SharePoint permissions as one 64-bit number, from the `High`
/// and `Low` halves SharePoint sends. Nothing else in the tool sees the
/// halves, so they cannot be swapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionMask(u64);

/// SharePoint's `PermissionKind` values and names (Community, from the
/// clients' source). Kind `n` is bit `n - 1`.
pub const KINDS: &[(u32, &str)] = &[
    (1, "ViewListItems"),
    (2, "AddListItems"),
    (3, "EditListItems"),
    (4, "DeleteListItems"),
    (5, "ApproveItems"),
    (6, "OpenItems"),
    (7, "ViewVersions"),
    (8, "DeleteVersions"),
    (9, "CancelCheckout"),
    (10, "ManagePersonalViews"),
    (12, "ManageLists"),
    (13, "ViewFormPages"),
    (14, "AnonymousSearchAccessList"),
    (17, "Open"),
    (18, "ViewPages"),
    (19, "AddAndCustomizePages"),
    (20, "ApplyThemeAndBorder"),
    (21, "ApplyStyleSheets"),
    (22, "ViewUsageData"),
    (23, "CreateSSCSite"),
    (24, "ManageSubwebs"),
    (25, "CreateGroups"),
    (26, "ManagePermissions"),
    (27, "BrowseDirectories"),
    (28, "BrowseUserInfo"),
    (29, "AddDelPrivateWebParts"),
    (30, "UpdatePersonalWebParts"),
    (31, "ManageWeb"),
    (32, "AnonymousSearchAccessWebLists"),
    (37, "UseClientIntegration"),
    (38, "UseRemoteAPIs"),
    (39, "ManageAlerts"),
    (40, "CreateAlerts"),
    (41, "EditMyUserInfo"),
    (63, "EnumeratePermissions"),
];

impl PermissionMask {
    /// From an object holding `High` and `Low`, each a number or, as
    /// SharePoint sends them, a string. `None` when either is missing or
    /// does not fit 32 bits.
    pub fn from_value(value: &Value) -> Option<Self> {
        let half = |name: &str| -> Option<u32> {
            match value.get(name)? {
                Value::String(text) => text.trim().parse().ok(),
                Value::Number(number) => u32::try_from(number.as_u64()?).ok(),
                _ => None,
            }
        };
        Some(Self::from_halves(half("High")?, half("Low")?))
    }

    pub fn from_halves(high: u32, low: u32) -> Self {
        Self(u64::from(high) << 32 | u64::from(low))
    }

    pub fn high(self) -> u32 {
        (self.0 >> 32) as u32
    }

    pub fn low(self) -> u32 {
        (self.0 & u64::from(u32::MAX)) as u32
    }

    /// Whether the mask holds the permission of this name in `KINDS`.
    pub fn has(self, name: &str) -> bool {
        KINDS
            .iter()
            .any(|(kind, known)| *known == name && self.0 >> (kind - 1) & 1 == 1)
    }

    pub fn names(self) -> Vec<&'static str> {
        KINDS
            .iter()
            .filter(|(kind, _)| self.0 >> (kind - 1) & 1 == 1)
            .map(|(_, name)| *name)
            .collect()
    }

    /// Whether every permission in `KINDS` is present. This is what the
    /// tool can say; the number that SharePoint sends for full control has
    /// been seen on one site only (`docs/SPEC.md` Q6), so no value is compared.
    pub fn holds_every_known_permission(self) -> bool {
        self.names().len() == KINDS.len()
    }

    /// One word a person can use, from the permissions that separate the
    /// usual levels. It is a summary of the mask, not the name of a
    /// permission level on the site.
    pub fn summary(self) -> &'static str {
        if self.0 == 0 {
            "none"
        } else if self.has("ManagePermissions") && self.has("ManageWeb") {
            "manage permissions and the site"
        } else if self.has("ManageLists") {
            "change content and lists"
        } else if self.has("EditListItems") || self.has("AddListItems") {
            "change content"
        } else if self.has("ViewListItems") || self.has("OpenItems") {
            "read"
        } else {
            "limited"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_two_kinds_share_a_bit_or_a_name() {
        for (index, (kind, name)) in KINDS.iter().enumerate() {
            assert!((1..=64).contains(kind));
            for (other, other_name) in &KINDS[index + 1..] {
                assert!(kind != other && name != other_name);
            }
        }
    }

    #[test]
    fn halves_that_are_missing_or_too_large_are_not_a_mask() {
        for value in [
            serde_json::json!({"High": "1"}),
            serde_json::json!({"High": "4294967296", "Low": "0"}),
            serde_json::json!({"High": -1, "Low": 0}),
            serde_json::json!(null),
        ] {
            assert_eq!(PermissionMask::from_value(&value), None, "{value}");
        }
    }

    #[test]
    fn a_mask_with_unknown_bits_is_not_called_complete() {
        assert_eq!(PermissionMask::from_halves(0, 0).summary(), "none");
        assert!(!PermissionMask::from_halves(0, u32::MAX).holds_every_known_permission());
        assert!(PermissionMask::from_halves(u32::MAX, u32::MAX).holds_every_known_permission());
    }
}
