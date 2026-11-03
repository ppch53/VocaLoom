//! Account-keyed secret storage with a keychain backend and a file backend.
//!
//! Upstream keeps the credential envelope in the login keychain. A self-signed dev build
//! cannot use that without a prompt after every rebuild: macOS gates an item on its ACL
//! *and* on a partition list derived from the accessing binary's code signature, and a
//! self-signed certificate has no Team ID, so the only value macOS can record is
//! `cdhash:<this build>` — which changes with every rebuild (measurement in
//! `signing/README.md`). Apple's `-A` "allow all applications" flag does not help either,
//! because it only covers Apple-signed tools.
//!
//! The file backend keeps the same call shape and stores the same envelope in
//! `<data dir>/secure-store.json` (0600, atomic replace), so a rebuild never prompts.
//! Selection is per machine, not per build:
//!
//! - the file backend is active as soon as `secure-store.json` exists, and
//! - `OPENLESS_SECURE_STORE=file` asks for it explicitly; in that case a missing file is
//!   filled once from the keychain (which may prompt exactly once), and
//! - otherwise everything behaves exactly like upstream (keychain).
//!
//! The trade-off is deliberate and user-approved for this local fork: the secrets are
//! protected by file permissions instead of a keychain ACL, i.e. any process running as
//! the same user can read them (the same exposure as the project's `.env`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};

/// File name inside the app data directory.
pub(super) const SECURE_STORE_FILE: &str = "secure-store.json";
/// Environment override, read once per process.
const BACKEND_ENV: &str = "OPENLESS_SECURE_STORE";

fn file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SECURE_STORE_FILE)
}

/// The path of the file backend, or `None` when this machine still uses the keychain.
///
/// Existing file wins: a store that has already been migrated must never fall back to the
/// keychain, or a stale keychain item would shadow it after an upgrade.
pub(super) fn active_file_backend(data_dir: &Path) -> Option<PathBuf> {
    let path = file_path(data_dir);
    if path.is_file() {
        return Some(path);
    }
    match std::env::var(BACKEND_ENV) {
        Ok(value) if value.trim().eq_ignore_ascii_case("file") => Some(path),
        _ => None,
    }
}

fn read_map(path: &Path) -> Result<BTreeMap<String, String>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("parse {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(anyhow!(error)).with_context(|| format!("read {}", path.display())),
    }
}

fn write_map(path: &Path, map: &BTreeMap<String, String>) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create {}", parent.display()))?;
    }
    let temporary = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec(map).context("encode secure store")?;
    {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        // 0600 from the first byte: the temporary file is never world-readable, not even
        // between create and chmod.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temporary)
            .with_context(|| format!("open {}", temporary.display()))?;
        file.write_all(&bytes)
            .with_context(|| format!("write {}", temporary.display()))?;
        file.sync_all().ok();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("chmod {}", temporary.display()))?;
    }
    std::fs::rename(&temporary, path)
        .with_context(|| format!("replace {}", path.display()))?;
    Ok(())
}

pub(super) fn read(path: &Path, account: &str) -> Result<Option<String>> {
    let map = read_map(path)?;
    Ok(map.get(account).cloned())
}

pub(super) fn write(path: &Path, account: &str, value: &str) -> Result<()> {
    let mut map = read_map(path)?;
    map.insert(account.to_string(), value.to_string());
    write_map(path, &map)
}

pub(super) fn delete(path: &Path, account: &str) -> Result<()> {
    let mut map = read_map(path)?;
    if map.remove(account).is_none() {
        return Ok(());
    }
    write_map(path, &map)
}

/// Copies accounts out of the keychain into the file backend. Called once, when
/// `OPENLESS_SECURE_STORE=file` asks for the file backend on a machine that has not
/// migrated yet. `read` is injected so tests do not need a real keychain.
///
/// Accounts the keychain does not have are skipped, and a failing read (denied prompt,
/// missing item) is reported but never aborts the migration: the caller can still start
/// and seed from `.env`.
pub(super) fn migrate_from_keychain(
    path: &Path,
    accounts: &[&str],
    mut read: impl FnMut(&str) -> Result<Option<String>>,
) -> Vec<String> {
    let mut migrated = Vec::new();
    let mut map = match read_map(path) {
        Ok(map) => map,
        // A corrupt store must not be silently overwritten with a partial migration.
        Err(error) => {
            log::warn!("[secure-store] migration skipped: {error}");
            return migrated;
        }
    };
    for account in accounts {
        if map.contains_key(*account) {
            continue;
        }
        match read(account) {
            Ok(Some(value)) => {
                map.insert((*account).to_string(), value);
                migrated.push((*account).to_string());
            }
            Ok(None) => {}
            Err(error) => log::warn!("[secure-store] {account} was not migrated: {error}"),
        }
    }
    if !migrated.is_empty() {
        if let Err(error) = write_map(path, &map) {
            log::warn!("[secure-store] migration could not be saved: {error}");
            return Vec::new();
        }
    }
    migrated
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "openless-secure-store-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("temp dir");
        base
    }

    #[test]
    fn file_backend_round_trips_and_keeps_values_apart() {
        let dir = temp_dir("round-trip");
        let path = file_path(&dir);

        assert_eq!(read(&path, "credentials.v2").expect("empty store reads"), None);
        write(&path, "credentials.v2", r#"{"version":1}"#).expect("first write");
        write(&path, "other", "value").expect("second write");
        write(&path, "credentials.v2", r#"{"version":2}"#).expect("overwrite");

        assert_eq!(
            read(&path, "credentials.v2").expect("read back").as_deref(),
            Some(r#"{"version":2}"#)
        );
        assert_eq!(read(&path, "other").expect("read back").as_deref(), Some("value"));

        delete(&path, "credentials.v2").expect("delete");
        assert_eq!(read(&path, "credentials.v2").expect("read after delete"), None);
        assert_eq!(
            read(&path, "other").expect("other account survives").as_deref(),
            Some("value")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn file_backend_is_owner_only_and_replaces_atomically() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("permissions");
        let path = file_path(&dir);
        write(&path, "credentials.v2", "secret").expect("write");

        let mode = std::fs::metadata(&path).expect("metadata").permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the store must stay owner-only");
        assert!(
            !path.with_extension("json.tmp").exists(),
            "the temporary file must not survive the rename"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_existing_store_wins_over_the_environment_default() {
        let dir = temp_dir("selection");
        let path = file_path(&dir);
        assert!(active_file_backend(&dir).is_none(), "no file, no override");

        write(&path, "credentials.v2", "{}").expect("write");
        assert_eq!(
            active_file_backend(&dir).as_deref(),
            Some(path.as_path()),
            "an existing store selects the file backend without any environment"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migration_copies_what_the_keychain_has_and_skips_the_rest() {
        let dir = temp_dir("migration");
        let path = file_path(&dir);
        write(&path, "credentials.v2", "already here").expect("write");

        let migrated = migrate_from_keychain(
            &path,
            &["credentials.v2", "credentials.v1", "missing"],
            |account| match account {
                "credentials.v1" => Ok(Some("from keychain".to_string())),
                "missing" => Ok(None),
                other => panic!("unexpected account {other}"),
            },
        );

        assert_eq!(migrated, vec!["credentials.v1".to_string()]);
        assert_eq!(
            read(&path, "credentials.v2").expect("read").as_deref(),
            Some("already here"),
            "an account the file already has is not overwritten"
        );
        assert_eq!(
            read(&path, "credentials.v1").expect("read").as_deref(),
            Some("from keychain")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
