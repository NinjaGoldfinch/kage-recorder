//! A VOD's address on the site: docs/cloud.md ("What the window shows").

use super::account::usable_vod_id;
use reqwest::Url;

/// The site's host for an API host `api.<host>`, when `<host>` is a name with a
/// dot in it. The link page's rule takes the same step, so the two cannot drift
/// apart. `api_host` is lower case.
pub(crate) fn site_host(api_host: &str) -> Option<&str> {
    let rest = api_host.strip_prefix("api.")?;
    (rest.contains('.') && !rest.starts_with('.') && !rest.ends_with('.')).then_some(rest)
}

/// `https://<host>/vod/<vod_id>` for a server at `https://api.<host>`, and
/// `None` for any other address.
///
/// Only a plain `https` address qualifies: no port, credentials, query or
/// fragment, and no path beyond `/`. The host must be a name and not an IP
/// address, and what follows `api.` must itself contain a dot, so a loopback
/// name, the dev portal's fake server or a bare host gives no address.
pub fn vod_address(api_base: &str, vod_id: &str) -> Option<String> {
    if !usable_vod_id(vod_id) {
        return None;
    }
    let url = Url::parse(api_base).ok()?;
    let plain = url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && matches!(url.path(), "" | "/");
    if !plain {
        return None;
    }
    let host = url.domain()?.to_ascii_lowercase();
    let rest = site_host(&host)?;
    Some(format!("https://{rest}/vod/{vod_id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "01JE4W3M7Y8QK2V9T1B6N0R5XH";

    fn at(base: &str) -> Option<String> {
        vod_address(base, ID)
    }

    #[test]
    fn the_production_address_gives_the_site_address() {
        assert_eq!(
            at("https://api.kagerec.gg"),
            Some(format!("https://kagerec.gg/vod/{ID}"))
        );
        assert_eq!(at("https://api.kagerec.gg/"), at("https://api.kagerec.gg"));
        assert_eq!(at("https://API.KageRec.gg"), at("https://api.kagerec.gg"));
    }

    #[test]
    fn a_self_hosted_api_name_follows_the_same_rule() {
        assert_eq!(
            at("https://api.example.com"),
            Some(format!("https://example.com/vod/{ID}"))
        );
    }

    #[test]
    fn any_other_address_gives_none() {
        for base in [
            "http://127.0.0.1:41234",
            "http://localhost",
            "http://api.kagerec.gg",
            "https://kagerec.gg",
            "https://api.kagerec.gg:8443",
            "https://api.localhost",
            "https://api.",
            "https://[::1]",
            "https://10.0.0.1",
            "https://user@api.kagerec.gg",
            "https://api.kagerec.gg/v1",
            "https://api.kagerec.gg/?a=b",
            "https://api.kagerec.gg/#x",
            "not an address",
            "",
        ] {
            assert_eq!(at(base), None, "{base}");
        }
    }

    #[test]
    fn an_unusable_vod_id_gives_none() {
        for id in ["", "a/b", "a?b", "a#b", "a b", "../x"] {
            assert_eq!(vod_address("https://api.kagerec.gg", id), None, "{id}");
        }
    }
}
