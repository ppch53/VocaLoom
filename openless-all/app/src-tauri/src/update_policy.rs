#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UpdateRoute {
    Disabled,
    Mac,
    Android,
}

fn route(platform: &str, product_name: Option<&str>, has_key: bool) -> UpdateRoute {
    match (platform, product_name, has_key) {
        ("macos", Some("VocaLoom"), true) => UpdateRoute::Mac,
        ("android", Some("VocaLoom"), true) => UpdateRoute::Android,
        _ => UpdateRoute::Disabled,
    }
}

pub(crate) fn current_route(product_name: Option<&str>) -> UpdateRoute {
    route(std::env::consts::OS, product_name, public_key().is_some())
}

pub(crate) fn public_key() -> Option<&'static str> {
    option_env!("VOCALOOM_UPDATER_PUBKEY")
        .map(str::trim)
        .filter(|key| !key.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_signed_vocaloom_mac_and_android_builds_have_an_in_app_update_route() {
        for (platform, expected) in [
            ("macos", UpdateRoute::Mac),
            ("android", UpdateRoute::Android),
            ("windows", UpdateRoute::Disabled),
            ("linux", UpdateRoute::Disabled),
            ("ios", UpdateRoute::Disabled),
            ("ohos", UpdateRoute::Disabled),
        ] {
            assert_eq!(route(platform, Some("VocaLoom"), true), expected);
            assert_eq!(
                route(platform, Some("VocaLoom"), false),
                UpdateRoute::Disabled
            );
            assert_eq!(
                route(platform, Some("OpenLess"), true),
                UpdateRoute::Disabled
            );
            assert_eq!(route(platform, None, true), UpdateRoute::Disabled);
        }
    }
}
