//! `.env` → 凭据库种入（Step 3）。
//!
//! 设计：把网关配置放在项目根 `.env`（gitignore）里，启动时**幂等**地保证凭据库里有一张可用的
//! LLM 渠道卡片。这样凭据库被清空、换机器、或后端换成本应用自有文件（见
//! `persistence::credentials::secure_store`）之后，应用仍能自己恢复出可用链路。
//!
//! 边界：
//! - **绝不打印或返回密钥**：日志只打来源路径、键数量、渠道 id 与动作。
//! - 幂等：同 id 的渠道已存在就跳过；同 base_url 的 LLM 渠道已存在也跳过（不产生重复卡片）。
//! - 只有 `OPENLESS_SEED_OVERWRITE=1` 时才更新既有渠道的三个值（endpoint/model/key）。
//! - 没有 `.env` 或没有 LLM 值是完全正常的：静默跳过，不影响启动。
//! - `.env` 里的键**不覆盖**已有的真实环境变量（进程环境优先），便于临时用环境变量试错。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use openless_core::credentials::{LLM_API_KEY_ACCOUNT, LLM_ENDPOINT_ACCOUNT, LLM_MODEL_ACCOUNT};
use openless_core::{
    ChannelKind, CredentialKey, CredentialNamespace, OpenLessBackend, SecretValue,
};

/// 工作区里的位置（与 `steps/step-03-kickoff.md` 的约定一致）。注意它在 `~/Documents` 下，
/// 属于 macOS 的受保护目录：应用第一次读它会弹「访问文稿文件夹」的 TCC 授权框，而 `open()`
/// **会一直被阻塞到用户作答**。所以它只是第二候选，前面先试应用自己的目录。
const WORKSPACE_ENV_FILE: &str = "Documents/voice-input/.env";
/// 应用自己目录里的 `.env`（不受 TCC 保护，启动路径上永远不会被拦住）。
const APP_ENV_FILE: &str = ".env";
/// 装载 `.env` 的等待上限：超时只损失"这次种入"，绝不拖住启动。
const ENV_FILE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(250);
const ENV_FILE_OVERRIDE: &str = "OPENLESS_ENV_FILE";
const OVERWRITE_ENV: &str = "OPENLESS_SEED_OVERWRITE";

const BASE_URL_KEY: &str = "OPENLESS_LLM_BASE_URL";
const API_KEY_KEY: &str = "OPENLESS_LLM_API_KEY";
const MODEL_KEY: &str = "OPENLESS_LLM_MODEL";
const CHANNEL_ID_KEY: &str = "OPENLESS_LLM_CHANNEL_ID";
const DEFAULT_CHANNEL_ID: &str = "newapi-luna";

/// 走网关 Responses API 的厂商类型；与设置页里手配的那张卡片一致。
const PROVIDER_TYPE: &str = "custom_responses";
/// 种入时给卡片的默认显示名（用户可随时改名）。
const CHANNEL_NAME: &str = "newapi";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeedAction {
    /// 新建了渠道（值为新渠道 id）。
    Created(String),
    /// 按 `OPENLESS_SEED_OVERWRITE=1` 更新了既有渠道。
    Updated(String),
    /// 不需要动（`&str` 说明原因，仅用于日志）。
    Skipped(&'static str),
}

/// 解析 `.env`：`KEY=VALUE`，忽略空行与 `#` 注释，值两侧的成对引号会被去掉。
///
/// 纯函数，便于单测；不做插值、不展开变量（避免把无关的 shell 语义带进来）。
fn parse_env_file(contents: &str) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let mut value = value.trim();
        if value.len() >= 2 {
            let quoted = (value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\''));
            if quoted {
                value = &value[1..value.len() - 1];
            }
        }
        values.insert(key.to_string(), value.to_string());
    }
    values
}

/// 候选路径，按优先级：显式覆盖 > 应用目录 > 工作区。
fn env_file_paths() -> Vec<PathBuf> {
    if let Ok(configured) = std::env::var(ENV_FILE_OVERRIDE) {
        if !configured.trim().is_empty() {
            return vec![PathBuf::from(configured.trim())];
        }
    }
    let mut paths = Vec::new();
    if let Ok(directory) = crate::persistence::data_dir() {
        paths.push(directory.join(APP_ENV_FILE));
    }
    match std::env::var("HOME") {
        Ok(home) => paths.push(Path::new(&home).join(WORKSPACE_ENV_FILE)),
        Err(_) => paths.push(PathBuf::from(WORKSPACE_ENV_FILE)),
    }
    paths
}

/// 载入一个 `.env` 到进程环境（已有变量优先）。返回 `(路径, 载入的键数量)`；文件不存在返回 `None`。
fn load_one(path: &Path) -> Option<(PathBuf, usize)> {
    let contents = std::fs::read_to_string(path).ok()?;
    let values = parse_env_file(&contents);
    let mut loaded = 0usize;
    for (key, value) in values {
        if std::env::var_os(&key).is_none() {
            std::env::set_var(&key, value);
            loaded += 1;
        }
    }
    Some((path.to_path_buf(), loaded))
}

/// 读 `.env` 并在 `ENV_FILE_TIMEOUT` 内返回；超时就不等了（那个线程继续跑完，只是环境变量会晚到）。
///
/// 这个上限是必需的：`~/Documents` 受 macOS TCC 保护，未授权时 `open()` 会阻塞在授权框上，
/// 启动路径绝不能挂在那里等用户点按钮。
fn load_bounded(path: &Path) -> Option<(PathBuf, usize)> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let owned = path.to_path_buf();
    std::thread::Builder::new()
        .name("openless-env-file".into())
        .spawn(move || {
            let _ = sender.send(load_one(&owned));
        })
        .ok()?;
    match receiver.recv_timeout(ENV_FILE_TIMEOUT) {
        Ok(result) => result,
        Err(_) => {
            log::warn!(
                "[credentials-seed] reading {} exceeded {} ms (a macOS consent sheet can block it); \
                 continuing without it",
                path.display(),
                ENV_FILE_TIMEOUT.as_millis()
            );
            None
        }
    }
}

/// 按优先级尝试候选路径并把结果写进启动日志（只有路径与键数量，绝不含值）。
/// 必须尽早调用：`OPENLESS_SECURE_STORE` 这类开关要在第一次读写凭据前生效。
pub fn log_env_file() {
    for path in env_file_paths() {
        if !path.is_file() {
            continue;
        }
        match load_bounded(&path) {
            Some((path, keys)) => {
                log::info!("[credentials-seed] env file={} keys={keys}", path.display());
                return;
            }
            None => return,
        }
    }
    log::debug!("[credentials-seed] no .env file; seeding input stays empty");
}

/// 种入决策（纯函数）：给定现有渠道的 `(id, endpoint)` 列表，决定要不要动。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Plan {
    Create,
    Update(String),
    Skip(&'static str),
}

fn plan(
    current: &[(String, Option<String>)],
    configured_id: &str,
    base_url: &str,
    overwrite: bool,
) -> Plan {
    if let Some((id, _)) = current.iter().find(|(id, _)| id == configured_id) {
        return if overwrite {
            Plan::Update(id.clone())
        } else {
            Plan::Skip("channel id already exists")
        };
    }
    // 同一个网关照过的卡片：不重复建，避免设置页里出现两张一样的卡。
    if let Some((id, _)) = current
        .iter()
        .find(|(_, endpoint)| endpoint.as_deref().map(str::trim) == Some(base_url.trim()))
    {
        return if overwrite {
            Plan::Update(id.clone())
        } else {
            Plan::Skip("an LLM channel already points at this base url")
        };
    }
    Plan::Create
}

fn credential_key(channel_id: &str, account: &str) -> Result<CredentialKey, String> {
    CredentialKey::new(
        CredentialNamespace::Llm,
        Some(channel_id.to_string()),
        account,
    )
    .map_err(|error| error.to_string())
}

/// 幂等种入 LLM 渠道。任何一步失败都只记日志并返回 `Skipped`，绝不影响启动。
pub async fn seed_llm_channel(backend: &OpenLessBackend) -> SeedAction {
    let base_url = std::env::var(BASE_URL_KEY).unwrap_or_default();
    let api_key = std::env::var(API_KEY_KEY).unwrap_or_default();
    let model = std::env::var(MODEL_KEY).unwrap_or_default();
    if base_url.trim().is_empty() || api_key.trim().is_empty() {
        return SeedAction::Skipped("no LLM values in the environment");
    }
    let configured_id = std::env::var(CHANNEL_ID_KEY)
        .ok()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CHANNEL_ID.to_string());
    let overwrite = matches!(
        std::env::var(OVERWRITE_ENV).as_deref(),
        Ok("1") | Ok("true")
    );

    let channels = match backend.list_channels(ChannelKind::Llm).await {
        Ok(channels) => channels,
        Err(error) => {
            log::warn!("[credentials-seed] list channels failed: {error}");
            return SeedAction::Skipped("listing channels failed");
        }
    };
    let mut current = Vec::with_capacity(channels.len());
    for channel in &channels {
        let endpoint = match credential_key(&channel.id, LLM_ENDPOINT_ACCOUNT) {
            Ok(key) => backend
                .read_credential(key)
                .await
                .ok()
                .flatten()
                .map(|value| value.expose_secret().to_string()),
            Err(_) => None,
        };
        current.push((channel.id.clone(), endpoint));
    }
    let was_empty = current.is_empty();

    let channel_id = match plan(&current, &configured_id, &base_url, overwrite) {
        Plan::Skip(reason) => {
            log::info!("[credentials-seed] action=skip channel={configured_id} reason={reason}");
            return SeedAction::Skipped(reason);
        }
        Plan::Update(id) => {
            log::info!("[credentials-seed] action=update channel={id}");
            id
        }
        Plan::Create => match backend
            .create_channel(
                ChannelKind::Llm,
                PROVIDER_TYPE.to_string(),
                CHANNEL_NAME.to_string(),
            )
            .await
        {
            Ok(id) => {
                log::info!("[credentials-seed] action=create channel={id} provider_type={PROVIDER_TYPE}");
                id
            }
            Err(error) => {
                log::warn!("[credentials-seed] create channel failed: {error}");
                return SeedAction::Skipped("creating the channel failed");
            }
        },
    };

    for (account, value) in [
        (LLM_ENDPOINT_ACCOUNT, base_url.as_str()),
        (LLM_MODEL_ACCOUNT, model.as_str()),
        (LLM_API_KEY_ACCOUNT, api_key.as_str()),
    ] {
        if value.trim().is_empty() {
            continue;
        }
        let Ok(key) = credential_key(&channel_id, account) else {
            return SeedAction::Skipped("building a credential key failed");
        };
        if let Err(error) = backend
            .set_credential(key, SecretValue::new(value.to_string()))
            .await
        {
            // 不打值，只说哪个 account 写失败了。
            log::warn!("[credentials-seed] writing {account} failed: {error}");
            return SeedAction::Skipped("writing a credential failed");
        }
    }

    // 空凭据库说明是首次启动：顺手把它设为活跃渠道（有别的卡片时不动用户的选择）。
    if was_empty {
        if let Err(error) = backend
            .set_active_provider(openless_core::ProviderSlot::Llm, channel_id.clone())
            .await
        {
            log::warn!("[credentials-seed] activating the seeded channel failed: {error}");
        }
    }
    if let Err(error) = backend.refresh_and_publish_credentials().await {
        log::warn!("[credentials-seed] publishing credentials failed: {error}");
    }
    if was_empty {
        SeedAction::Created(channel_id)
    } else {
        SeedAction::Updated(channel_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_file_parser_reads_keys_and_ignores_noise() {
        let parsed = parse_env_file(
            "# comment\n\nOPENLESS_LLM_MODEL=gpt-6-luna\n  OPENLESS_LLM_CHANNEL_ID = \"ark\" \n\
             OPENLESS_LLM_API_KEY='sk-quoted'\nnot a pair\n=missing key\nOPENLESS_EMPTY=\n",
        );
        assert_eq!(
            parsed.get("OPENLESS_LLM_MODEL").map(String::as_str),
            Some("gpt-6-luna")
        );
        assert_eq!(
            parsed.get("OPENLESS_LLM_CHANNEL_ID").map(String::as_str),
            Some("ark"),
            "surrounding spaces and quotes are stripped"
        );
        assert_eq!(
            parsed.get("OPENLESS_LLM_API_KEY").map(String::as_str),
            Some("sk-quoted")
        );
        assert_eq!(parsed.get("OPENLESS_EMPTY").map(String::as_str), Some(""));
        assert!(!parsed.contains_key("not a pair"));
        assert!(!parsed.contains_key(""));
    }

    #[test]
    fn seeding_skips_an_existing_channel_without_the_override() {
        let current = vec![("ark".to_string(), Some("https://api.ppch.qzz.io/v1".to_string()))];
        assert_eq!(
            plan(&current, "ark", "https://api.ppch.qzz.io/v1", false),
            Plan::Skip("channel id already exists")
        );
        assert_eq!(
            plan(&current, "ark", "https://api.ppch.qzz.io/v1", true),
            Plan::Update("ark".to_string())
        );
    }

    #[test]
    fn seeding_skips_a_channel_that_already_points_at_the_same_gateway() {
        let current = vec![(
            "custom-1".to_string(),
            Some("https://api.ppch.qzz.io/v1".to_string()),
        )];
        assert_eq!(
            plan(&current, "newapi-luna", "https://api.ppch.qzz.io/v1", false),
            Plan::Skip("an LLM channel already points at this base url")
        );
        assert_eq!(
            plan(&current, "newapi-luna", "https://api.ppch.qzz.io/v1", true),
            Plan::Update("custom-1".to_string())
        );
    }

    #[test]
    fn seeding_creates_when_nothing_matches() {
        assert_eq!(plan(&[], "newapi-luna", "https://example.test/v1", false), Plan::Create);
        let current = vec![("other".to_string(), Some("https://other.test/v1".to_string()))];
        assert_eq!(
            plan(&current, "newapi-luna", "https://example.test/v1", false),
            Plan::Create
        );
        // 端点读不出来（None）时绝不误判为"同一网关"。
        let current = vec![("unreadable".to_string(), None)];
        assert_eq!(
            plan(&current, "newapi-luna", "https://example.test/v1", false),
            Plan::Create
        );
    }
}
