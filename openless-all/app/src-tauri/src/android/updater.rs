//! Android in-app updater: manifest fetch, minisign verify, system APK install.

#[cfg(target_os = "android")]
mod android_impl {
    use std::path::PathBuf;

    use serde::Deserialize;
    use tauri::{AppHandle, Emitter};
    use tokio::io::AsyncWriteExt;

    use crate::android::updater_logic::{
        format_manifest_error, map_abi_to_arch, parse_updater_public_key, parse_updater_signature,
        version_is_newer, INSTALLER_NOT_OPENED_MSG,
    };
    use crate::commands::AppUpdateMetadata;
    use crate::vocaloom_update;
    use url::Url;

    static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[derive(Debug, Deserialize)]
    struct UpdaterManifest {
        version: String,
        #[serde(rename = "versionCode")]
        version_code: u64,
        #[serde(default)]
        pub_date: Option<String>,
        url: String,
        signature: String,
        #[serde(default)]
        notes: Option<String>,
    }

    #[derive(Clone, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct AndroidUpdateProgress {
        pub downloaded: u64,
        pub content_length: Option<u64>,
        pub phase: String,
    }

    fn device_arch() -> Result<&'static str, String> {
        crate::android::jni::android::with_android_env(|env, _context| {
            // SUPPORTED_ABIS is a static field, not a method — call_static_method crashes.
            let abis_obj = env
                .get_static_field("android/os/Build", "SUPPORTED_ABIS", "[Ljava/lang/String;")
                .and_then(|value| value.l())
                .map_err(|e| format!("read SUPPORTED_ABIS: {e}"))?;
            let abis_array = jni::objects::JObjectArray::from(abis_obj);
            let len = env
                .get_array_length(&abis_array)
                .map_err(|e| format!("SUPPORTED_ABIS length: {e}"))?;
            if len == 0 {
                return Err("SUPPORTED_ABIS is empty".to_string());
            }
            let first = env
                .get_object_array_element(&abis_array, 0)
                .map_err(|e| format!("SUPPORTED_ABIS[0]: {e}"))?;
            let abi = env
                .get_string(&jni::objects::JString::from(first))
                .map_err(|e| format!("read abi string: {e}"))?
                .to_string_lossy()
                .into_owned();
            Ok(map_abi_to_arch(&abi))
        })
    }

    fn installed_release() -> Result<(String, u64), String> {
        use crate::android::jni::android::{
            call_static_string_with_context_class, with_android_env,
        };
        let release = with_android_env(|env, context| {
            call_static_string_with_context_class(
                env,
                context,
                "com.openless.app.OpenLessUpdateInstaller",
                "installedRelease",
                "(Landroid/content/Context;)Ljava/lang/String;",
                &[jni::objects::JValue::Object(context)],
            )
        })?;
        let (version, code) = release
            .split_once('\n')
            .ok_or("Missing APK release version")?;
        let code = code
            .parse::<u64>()
            .map_err(|_| "Invalid installed APK versionCode")?;
        Ok((version.to_owned(), code))
    }

    fn client(manifest: Url) -> Result<reqwest::Client, String> {
        reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if vocaloom_update::allows_redirect(&manifest, attempt.url(), attempt.previous()) {
                    attempt.follow()
                } else {
                    attempt.error("VocaLoom update redirect left the release source")
                }
            }))
            .build()
            .map_err(|_| "Could not prepare the VocaLoom update request".to_owned())
    }

    async fn fetch_manifest(url: &Url) -> Result<UpdaterManifest, String> {
        let mut response = client(url.clone())?
            .get(url.clone())
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            .map_err(|_| "Could not fetch the VocaLoom update manifest".to_owned())?;
        if !response.status().is_success() {
            return Err(format_manifest_error(
                response.status().as_u16(),
                url.as_str(),
            ));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "Failed to read the VocaLoom update manifest")?
        {
            if bytes.len() + chunk.len() > 128 * 1024 {
                return Err("VocaLoom update manifest is too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| "Invalid VocaLoom update manifest".into())
    }

    pub async fn check_update() -> Result<Option<AppUpdateMetadata>, String> {
        let (current, current_code) = installed_release()?;
        let url = vocaloom_update::manifest_url("android", device_arch()?)?;
        match fetch_manifest(&url).await {
            Ok(manifest) => {
                if manifest.version_code <= current_code
                    || !version_is_newer(&manifest.version, &current)
                {
                    return Ok(None);
                }
                let artifact =
                    Url::parse(&manifest.url).map_err(|_| "Invalid VocaLoom package URL")?;
                vocaloom_update::validate_artifact(&artifact, &url, ".apk")?;
                parse_updater_signature(&manifest.signature)?;
                let raw_json = serde_json::json!({
                    "version": manifest.version,
                    "versionCode": manifest.version_code,
                    "url": manifest.url,
                    "signature": manifest.signature,
                    "pubDate": manifest.pub_date,
                    "notes": manifest.notes,
                });
                Ok(Some(AppUpdateMetadata {
                    rid: 0,
                    current_version: current,
                    version: manifest.version,
                    date: manifest.pub_date,
                    body: manifest.notes,
                    raw_json,
                }))
            }
            Err(err) => Err(err),
        }
    }

    fn updates_cache_dir() -> Result<PathBuf, String> {
        crate::android::jni::android::app_cache_dir()
            .map(|path| PathBuf::from(path).join("updates"))
    }

    pub async fn download_and_install(
        app: AppHandle,
        url: String,
        signature: String,
        version: String,
    ) -> Result<(), String> {
        let _install = INSTALL
            .try_lock()
            .map_err(|_| "A VocaLoom update is already in progress")?;
        let public_key =
            crate::update_policy::public_key().ok_or("VocaLoom updater key is not configured")?;
        let (current, _) = installed_release()?;
        if !version_is_newer(&version, &current) {
            return Err("VocaLoom update version must be newer than the installed version".into());
        }
        let manifest = vocaloom_update::manifest_url("android", device_arch()?)?;
        let url = Url::parse(&url).map_err(|_| "Invalid VocaLoom package URL")?;
        vocaloom_update::validate_artifact(&url, &manifest, ".apk")?;
        let release_key = parse_updater_public_key(public_key)?;
        let signature = parse_updater_signature(&signature)?;
        let mut verifier = release_key
            .verify_stream(&signature)
            .map_err(|_| "Expected a VocaLoom release signature for streamed verification")?;
        let cache_dir = updates_cache_dir()?;
        std::fs::create_dir_all(&cache_dir).map_err(|e| format!("create cache dir: {e}"))?;
        let dest = cache_dir.join(format!("VocaLoom_{version}.apk"));

        let resp = client(manifest)?
            .get(url)
            .timeout(std::time::Duration::from_secs(300))
            .send()
            .await
            .map_err(|_| "Could not download the VocaLoom APK")?;
        if !resp.status().is_success() {
            return Err(format!("download status {}", resp.status()));
        }
        let total = resp.content_length();
        // Security: cap the stream so an unbounded one can't exhaust memory. 200 MB far
        // exceeds any real APK size (~50 MB currently).
        const MAX_APK_BYTES: u64 = 200 * 1024 * 1024;
        if let Some(len) = total {
            if len > MAX_APK_BYTES {
                return Err(format!(
                    "APK 声明大小 {len} 字节超过上限 {MAX_APK_BYTES}，拒绝下载"
                ));
            }
        }
        let temporary = tempfile::NamedTempFile::new_in(&cache_dir)
            .map_err(|_| "Could not create a temporary APK file")?;
        let (file, temporary_path) = temporary.into_parts();
        let mut file = tokio::fs::File::from_std(file);
        let mut downloaded: u64 = 0;
        let mut stream = resp.bytes_stream();
        use futures_util::StreamExt;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| "Could not read the VocaLoom APK download")?;
            downloaded += chunk.len() as u64;
            if downloaded > MAX_APK_BYTES {
                return Err(format!(
                    "下载字节数 {downloaded} 超过上限 {MAX_APK_BYTES}，已终止"
                ));
            }
            file.write_all(&chunk)
                .await
                .map_err(|_| "Could not write the temporary APK file")?;
            verifier.update(&chunk);
            let _ = app.emit(
                "android-update:progress",
                AndroidUpdateProgress {
                    downloaded,
                    content_length: total,
                    phase: "downloading".to_string(),
                },
            );
        }

        verifier
            .finalize()
            .map_err(|_| "VocaLoom APK signature verification failed")?;
        file.flush()
            .await
            .map_err(|_| "Could not flush the verified APK")?;
        drop(file);
        temporary_path
            .persist(&dest)
            .map_err(|_| "Could not save the verified APK")?;

        let _ = app.emit(
            "android-update:progress",
            AndroidUpdateProgress {
                downloaded,
                content_length: total,
                phase: "installing".to_string(),
            },
        );

        let path = dest
            .to_str()
            .ok_or_else(|| "apk path is not UTF-8".to_string())?
            .to_string();
        let opened = crate::android::jni::android::with_android_env(|env, context| {
            let path_obj = crate::android::jni::android::jobject_str(env, &path)?;
            let version_obj = crate::android::jni::android::jobject_str(env, &version)?;
            if !crate::android::jni::android::matches_installed_app(
                env,
                context,
                &path_obj,
                &version_obj,
            )? {
                return Err("APK package, version, or signing certificate does not match the installed VocaLoom".into());
            }
            crate::android::jni::android::install_apk_from_path(
                env,
                context,
                &path_obj,
                &version_obj,
            )
        })?;
        if !opened {
            return Err(INSTALLER_NOT_OPENED_MSG.to_string());
        }
        Ok(())
    }
}

#[cfg(target_os = "android")]
pub use android_impl::*;
