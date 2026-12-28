//! The hosts a request may go to: the only source of origins
//! (`docs/SPEC.md` section 5.2).
//!
//! One tenant has four: Microsoft Graph, `contoso.sharepoint.com`, and the
//! `-my` (OneDrive) and `-admin` hosts, whose names are derived from it.
//! Each takes its own token, whose audience is the host.

use url::Url;

use crate::error::{Result, SpoError};
use crate::origin::Origin;

/// Microsoft Graph's host.
pub const GRAPH_HOST: &str = "graph.microsoft.com";
/// The suffix of every SharePoint Online host in the worldwide cloud. The
/// national clouds use other suffixes and other sign-in hosts, which this
/// tool does not support.
pub const SHAREPOINT_SUFFIX: &str = ".sharepoint.com";

/// What a token is for. Every route declares one, and the token is chosen
/// from it, so a request cannot carry another host's token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Resource {
    Graph,
    Tenant,
    My,
    Admin,
}

impl Resource {
    pub const ALL: [Self; 4] = [Self::Graph, Self::Tenant, Self::My, Self::Admin];

    /// The name in output and in the stored credential.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Graph => "graph",
            Self::Tenant => "tenant",
            Self::My => "my",
            Self::Admin => "admin",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|known| known.as_str() == text)
    }
}

/// One tenant's SharePoint hosts, all derived from the tenant's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantHosts {
    name: String,
}

impl TenantHosts {
    /// From `contoso.sharepoint.com`, with or without `https://` and a
    /// trailing slash. The `-admin` and `-my` hosts are refused rather than
    /// corrected, because the same text could name another tenant.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim().to_ascii_lowercase();
        let host = text
            .strip_prefix("https://")
            .unwrap_or(&text)
            .trim_end_matches('/');
        let refuse = |why: &str| {
            Err(SpoError::message(format!(
                "invalid tenant host: {why}. It is the host of the tenant's SharePoint sites, \
                 such as contoso.sharepoint.com"
            )))
        };
        let Some(name) = host.strip_suffix(SHAREPOINT_SUFFIX) else {
            return refuse("it must end in .sharepoint.com and hold no path");
        };
        let plain = (1..=63).contains(&name.len())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            && !name.starts_with('-')
            && !name.ends_with('-');
        if !plain {
            return refuse("the part before .sharepoint.com is not a host name");
        }
        if name.ends_with("-admin") || name.ends_with("-my") {
            return refuse("leave out -admin or -my; those hosts are derived from the main one");
        }
        Ok(Self {
            name: name.to_owned(),
        })
    }

    /// The host of a SharePoint resource. Graph's is the same for every
    /// tenant.
    pub fn host(&self, resource: Resource) -> String {
        match resource {
            Resource::Graph => GRAPH_HOST.to_owned(),
            Resource::Tenant => format!("{}{SHAREPOINT_SUFFIX}", self.name),
            Resource::My => format!("{}-my{SHAREPOINT_SUFFIX}", self.name),
            Resource::Admin => format!("{}-admin{SHAREPOINT_SUFFIX}", self.name),
        }
    }

    /// Which of the tenant's own hosts `host` is.
    pub fn resource_of(&self, host: &str) -> Option<Resource> {
        [Resource::Tenant, Resource::My, Resource::Admin]
            .into_iter()
            .find(|resource| self.host(*resource).eq_ignore_ascii_case(host))
    }

    /// Whether `url` is `https` on the default port of the tenant's main or
    /// personal host: where an address in an answer may lead. The admin host
    /// holds no files and no sites, so no answer may name it.
    pub fn owns(&self, url: &Url) -> bool {
        [Resource::Tenant, Resource::My]
            .into_iter()
            .any(|resource| {
                base(resource, Some(self))
                    .ok()
                    .and_then(|base| Origin::of(&base))
                    .is_some_and(|origin| origin.admits(url))
            })
    }
}

/// The base URL of a resource, `https` always. Every request URL is built
/// from one, and its origin is the only one that request may go to.
pub fn base(resource: Resource, hosts: Option<&TenantHosts>) -> Result<Url> {
    let host = match (resource, hosts) {
        (Resource::Graph, _) => GRAPH_HOST.to_owned(),
        (_, Some(hosts)) => hosts.host(resource),
        (_, None) => return Err(unknown()),
    };
    Url::parse(&format!("https://{host}/"))
        .map_err(|_| SpoError::message("a host name could not be made into an address"))
}

/// The error for a command that needs a SharePoint host when the sign-in
/// could not learn the tenant's name.
pub fn unknown() -> SpoError {
    SpoError::TenantHostUnknown
}

/// The scope that asks for an app's token: everything it was given on that
/// host. An app gets no refresh token, so there is nothing else to ask for.
pub fn app_scope(resource: Resource, hosts: Option<&TenantHosts>) -> Result<String> {
    Ok(format!("{}.default", base(resource, hosts)?.as_str()))
}

/// The scope that asks for a SharePoint resource's token. The audience is
/// the host, never a site's address.
pub fn default_scope(resource: Resource, hosts: Option<&TenantHosts>) -> Result<String> {
    Ok(format!(
        "{}.default offline_access",
        base(resource, hosts)?.as_str()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_derived_hosts_come_from_the_tenant_host() {
        for text in [
            "contoso.sharepoint.com",
            " https://Contoso.SharePoint.com/ ",
        ] {
            let hosts = TenantHosts::parse(text).unwrap();
            assert_eq!(hosts.host(Resource::Tenant), "contoso.sharepoint.com");
            assert_eq!(hosts.host(Resource::My), "contoso-my.sharepoint.com");
            assert_eq!(hosts.host(Resource::Admin), "contoso-admin.sharepoint.com");
            assert_eq!(hosts.host(Resource::Graph), GRAPH_HOST);
        }
    }

    #[test]
    fn a_host_that_is_not_a_tenants_main_host_is_refused() {
        for text in [
            "",
            "contoso",
            ".sharepoint.com",
            "contoso-my.sharepoint.com",
            "contoso-admin.sharepoint.com",
            "contoso.sharepoint.com/sites/a",
            "http://contoso.sharepoint.com",
            "contoso.sharepoint.com.evil.example",
        ] {
            assert!(TenantHosts::parse(text).is_err(), "{text}");
        }
        for before in ["a.", "user@"] {
            let text = format!("{before}contoso{SHAREPOINT_SUFFIX}");
            assert!(TenantHosts::parse(&text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_download_may_lead_only_to_the_tenants_own_https_hosts() {
        let hosts = TenantHosts::parse("contoso.sharepoint.com").unwrap();
        assert_eq!(
            TenantHosts::parse("HTTPS://Contoso.SharePoint.com/").unwrap(),
            hosts
        );
        let owns = |text: &str| hosts.owns(&Url::parse(text).unwrap());
        assert!(owns("https://contoso.sharepoint.com/x?tempauth=1"));
        assert!(owns("https://contoso-my.sharepoint.com/x"));
        for text in [
            "http://contoso.sharepoint.com/x",
            "https://contoso.sharepoint.com:8443/x",
            "https://contoso.sharepoint.com.evil.example/x",
            "https://files.contoso.example/x",
            "https://contoso-admin.sharepoint.com/x",
            "https://graph.microsoft.com/v1.0/x",
        ] {
            assert!(!owns(text), "{text}");
        }
    }

    #[test]
    fn resources_read_back_from_their_names() {
        for resource in Resource::ALL {
            assert_eq!(Resource::parse(resource.as_str()), Some(resource));
        }
        assert_eq!(Resource::parse("site"), None);
    }
}
