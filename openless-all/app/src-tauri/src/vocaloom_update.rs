//! Update sources for VocaLoom builds. Desktop distributions with other owners use update_source.

use url::Url;

const GITHUB_RELEASE_PATH: &str = "/ppch53/vocaloom/releases/";

pub(crate) fn public_key() -> Option<&'static str> {
    option_env!("VOCALOOM_UPDATER_PUBKEY")
        .map(str::trim)
        .filter(|key| !key.is_empty())
}

pub(crate) fn manifest_url(target: &str, arch: &str) -> Result<Url, String> {
    let configured = match target {
        "darwin" => option_env!("VOCALOOM_MAC_UPDATE_MANIFEST_URL"),
        "android" => option_env!("VOCALOOM_ANDROID_UPDATE_MANIFEST_URL"),
        _ => return Err("Unsupported VocaLoom update target".into()),
    };
    resolve_manifest_url(target, arch, configured)
}

fn resolve_manifest_url(target: &str, arch: &str, configured: Option<&str>) -> Result<Url, String> {
    let value = configured
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(|url| url.replace("{arch}", arch))
        .unwrap_or_else(|| {
            format!("https://github.com/ppch53/VocaLoom/releases/latest/download/latest-{target}-{arch}.json")
        });
    let parsed = Url::parse(&value).map_err(|_| "Invalid VocaLoom update manifest URL")?;
    if !safe_https(&parsed) || parsed.query().is_some() {
        return Err("VocaLoom update manifests require an HTTPS URL without credentials or query parameters".into());
    }
    if matches!(parsed.host_str(), Some("dl.aeoform.com" | "fastgit.cc"))
        || (parsed.host_str() == Some("github.com") && !vocaloom_github(&parsed))
    {
        return Err("VocaLoom update manifest points to an unrelated release source".into());
    }
    Ok(parsed)
}

pub(crate) fn validate_artifact(
    url: &Url,
    manifest_url: &Url,
    extension: &str,
) -> Result<(), String> {
    let filename = url.path_segments().and_then(Iterator::last).unwrap_or("");
    if !safe_https(url)
        || !filename.starts_with("VocaLoom")
        || !filename.ends_with(extension)
        || !(vocaloom_github(url)
            || (manifest_url.host_str() != Some("github.com")
                && url.origin() == manifest_url.origin()))
    {
        return Err(
            "Update package URL is outside the VocaLoom release source or configured mirror".into(),
        );
    }
    Ok(())
}

pub(crate) fn allows_redirect(manifest: &Url, next: &Url, previous: &[Url]) -> bool {
    let github_release_asset = next.host_str() == Some("release-assets.githubusercontent.com")
        && next.port_or_known_default() == Some(443)
        && previous.first().is_some_and(vocaloom_github);
    let same_source = if next.host_str() == Some("github.com") {
        vocaloom_github(next)
    } else {
        next.origin() == manifest.origin()
    };
    previous.len() < 5 && safe_https(next) && (same_source || github_release_asset)
}

fn vocaloom_github(url: &Url) -> bool {
    url.host_str() == Some("github.com")
        && url.port_or_known_default() == Some(443)
        && url
            .path()
            .to_ascii_lowercase()
            .starts_with(GITHUB_RELEASE_PATH)
}

fn safe_https(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_uses_vocaloom_releases_or_the_configured_mirror() {
        assert_eq!(resolve_manifest_url("darwin", "aarch64", None).unwrap().as_str(),
                   "https://github.com/ppch53/VocaLoom/releases/latest/download/latest-darwin-aarch64.json");
        assert_eq!(
            resolve_manifest_url(
                "android",
                "x86_64",
                Some("https://updates.example.test/latest-android-{arch}.json")
            )
            .unwrap()
            .as_str(),
            "https://updates.example.test/latest-android-x86_64.json"
        );
        for url in [
            "http://updates.example.test/latest.json",
            "https://github.com/Open-Less/openless/releases/latest/download/latest.json",
            "https://dl.aeoform.com/updates/latest.json",
        ] {
            assert!(resolve_manifest_url("android", "aarch64", Some(url)).is_err());
        }
    }

    #[test]
    fn artifacts_are_scoped_to_our_release_assets_or_the_exact_mirror_origin() {
        let manifest = resolve_manifest_url(
            "android",
            "aarch64",
            Some("https://updates.example.test:8443/latest.json"),
        )
        .unwrap();
        for url in ["https://github.com/ppch53/VocaLoom/releases/download/v2.0.3-android/VocaLoom-arm64-release.apk", "https://updates.example.test:8443/VocaLoom-arm64-release.apk"] {
            assert!(validate_artifact(&Url::parse(url).unwrap(), &manifest, ".apk").is_ok());
        }
        for url in [
            "https://github.com/Open-Less/openless/releases/download/v2/VocaLoom.apk",
            "https://updates.example.test/VocaLoom.apk",
            "https://updates.example.test:8443/OpenLess.apk",
            "https://another.example.test/VocaLoom.apk",
        ] {
            assert!(validate_artifact(&Url::parse(url).unwrap(), &manifest, ".apk").is_err());
        }
    }
}
