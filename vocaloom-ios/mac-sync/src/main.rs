mod merge;
mod r2;

use anyhow::{Context, Result, bail, ensure};
use merge::{Envelope, Rows};
use r2::{Config, digest};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    env, fs,
    io::{ErrorKind, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const FILES: [&str; 3] = [
    "dictionary.json",
    "correction-rules.json",
    "style-packs.json",
];
fn read<T: DeserializeOwned>(file: &Path) -> Result<Option<T>> {
    match fs::read(file) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice(&bytes).with_context(|| format!("解析 {}", file.display()))?,
        )),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn write(path: &Path, shared: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("缺少父目录")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut tmp, shared)?;
    tmp.write_all(b"\n")?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

struct Native {
    bytes: Option<Vec<u8>>,
    rows: Rows,
    builtin: Rows,
}
impl Native {
    fn load(path: &Path, styles: bool, base: &Envelope) -> Result<Self> {
        let bytes = match fs::read(path) {
            Ok(data) => Some(data),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        ensure!(
            bytes.is_some() || base.items.is_empty(),
            "曾同步的本地文件消失，已保留基线：{}",
            path.display()
        );
        let all: Rows = bytes
            .as_ref()
            .map(|b| serde_json::from_slice(b))
            .transpose()?
            .unwrap_or_default();
        let (builtin, rows) = all
            .into_iter()
            .partition(|r| styles && r["kind"] == "builtin");
        Ok(Self {
            bytes,
            rows,
            builtin,
        })
    }
    fn unchanged(&self, path: &Path) -> Result<bool> {
        match fs::read(path) {
            Ok(b) => Ok(self
                .bytes
                .as_ref()
                .is_some_and(|old| digest(&b) == digest(old))),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(self.bytes.is_none()),
            Err(e) => Err(e.into()),
        }
    }
}
trait ObjectStore {
    fn get(&self, name: &str) -> Result<(Envelope, Option<String>)>;
    fn legacy_seed(&self, name: &str) -> Result<Envelope>;
    fn put(&self, name: &str, value: &Envelope, etag: Option<&str>) -> Result<bool>;
}
impl ObjectStore for Config {
    fn get(&self, name: &str) -> Result<(Envelope, Option<String>)> {
        Config::get(self, name)
    }
    fn legacy_seed(&self, name: &str) -> Result<Envelope> {
        Config::legacy_seed(self, name)
    }
    fn put(&self, name: &str, value: &Envelope, etag: Option<&str>) -> Result<bool> {
        Config::put(self, name, value, etag)
    }
}
struct Job<S> {
    storage: S,
    writer_idle: fn() -> Result<bool>,
    native: PathBuf,
    state: PathBuf,
    device: String,
}
impl<S: ObjectStore> Job<S> {
    fn undo_wait(&self, file: &Path, local: &Rows, base: &Envelope) -> Duration {
        if !local.iter().any(|r| {
            (r["note"] == "从手改中自动收集"
                || r["notes"] == "从手改中自动收集"
                || r["source"] == "learned")
                && !base.items.iter().any(|b| b["id"] == r["id"])
        }) {
            return Duration::ZERO;
        }
        let prefs = read::<Value>(&self.native.join("preferences.json"))
            .ok()
            .flatten();
        let seconds = prefs
            .and_then(|p| {
                p.get("vocabularyLearning")
                    .or(p.get("vocabularyLearningSettings"))
                    .and_then(|v| v.get("suggestionSeconds"))
                    .and_then(Value::as_u64)
            })
            .unwrap_or(60)
            .clamp(5, 60);
        let elapsed = file
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| SystemTime::now().duration_since(m).ok())
            .unwrap_or_default();
        Duration::from_secs(seconds + 1).saturating_sub(elapsed)
    }
    fn one(&self, name: &str, command: &str) -> Result<()> {
        let path = self.native.join(name);
        let baseline = self.state.join(format!("base-{name}"));
        let pending = self.state.join(format!("pending-{name}"));
        let mut base: Envelope = read(&baseline)?.unwrap_or_default();
        base.validate()?;
        for attempt in 1..=5 {
            let local = Native::load(&path, name == "style-packs.json", &base)?;
            let wait = self.undo_wait(&path, &local.rows, &base);
            if !wait.is_zero() {
                std::thread::sleep(wait);
                continue;
            }
            let (mut remote, etag) = self.storage.get(name)?;
            if etag.is_none() {
                ensure!(
                    !baseline.try_exists()?,
                    "已同步的远端对象消失，请检查或恢复 {name}"
                );
                if command == "pull" {
                    println!("{name}：远端尚未初始化，保留本机内容");
                    return Ok(());
                }
                remote = self.storage.legacy_seed(name)?;
            }
            if name == "style-packs.json" {
                ensure!(
                    !remote.items.iter().any(|r| r["kind"] == "builtin"
                        || r["id"]
                            .as_str()
                            .is_some_and(|id| id.starts_with("builtin."))),
                    "远端包含保留的内置风格"
                );
            }
            let next = merge::merge(
                &base,
                &local.rows,
                &remote,
                &self.device,
                name == "dictionary.json",
            )?;
            if command != "pull"
                && (next != remote || etag.is_none())
                && !self.storage.put(name, &next, etag.as_deref())?
            {
                std::thread::sleep(Duration::from_millis(100 * attempt));
                continue;
            }
            if command != "pull" {
                base = next.clone();
                base.items.clone_from(&local.rows);
                write(&baseline, &base)?;
            }
            if !local.unchanged(&path)? {
                continue;
            }
            if next.items == local.rows && (command != "pull" || next == remote) {
                write(&baseline, &next)?;
                if pending.exists() {
                    fs::remove_file(&pending)?;
                }
                println!("{name}：当前版本已同步");
                return Ok(());
            }
            write(&pending, &next)?;
            if command != "apply-pending" {
                println!("{name}：远端差异已存入待合入队列");
                return Ok(());
            }
            ensure!((self.writer_idle)()?, "OpenLess 正在运行，变更已排队");
            let backup = self.state.join(format!("backup-{name}"));
            if let Some(bytes) = &local.bytes {
                write(&backup, &serde_json::from_slice::<Value>(bytes)?)?;
            }
            let mut native = local.builtin;
            native.extend(next.items.clone());
            // Exclusive maintenance window is supplied by the operator. Hash and process checks
            // only detect accidental changes, they do not implement a cross-process lock.
            let current = fs::read(&path);
            match (&local.bytes, current) {
                (Some(expected), Ok(found)) if expected == &found => {}
                (None, Err(ref e)) if e.kind() == ErrorKind::NotFound => {}
                _ => continue,
            }
            ensure!(
                (self.writer_idle)()?,
                "OpenLess 在维护窗口中启动，保留待合入队列"
            );
            write(&path, &native)?;
            write(&baseline, &next)?;
            fs::remove_file(&pending)?;
            println!("{name}：已写入 Mac");
            return Ok(());
        }
        bail!("{name} 并发修改或撤销等待尚未结束，保留待处理状态")
    }
}
fn mac_closed() -> Result<bool> {
    for name in ["OpenLess", "openless", "VocaLoom"] {
        let status = std::process::Command::new("/usr/bin/pgrep")
            .args(["-ix", name])
            .stdout(std::process::Stdio::null())
            .status()?;
        match status.code() {
            Some(0) => return Ok(false),
            Some(1) => {}
            _ => bail!("无法检测 Mac 应用运行状态"),
        }
    }
    Ok(true)
}
fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    if matches!(cmd, "help" | "-h" | "--help") {
        println!(
            "vocaloom-sync sync | push | pull | watch | test-connection | apply-pending --exclusive"
        );
        return Ok(());
    }
    ensure!(
        matches!(
            cmd,
            "sync" | "push" | "pull" | "watch" | "test-connection" | "apply-pending"
        ),
        "未知命令"
    );
    if cmd == "apply-pending" {
        ensure!(
            args.iter().any(|s| s == "--exclusive"),
            "请在 OpenLess 已退出的独占维护窗口使用 --exclusive"
        );
    }
    let home = PathBuf::from(env::var_os("HOME").context("HOME 缺失")?);
    let config = env::var_os("VOCALOOM_SYNC_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config/vocaloom-sync/config.toml"));
    ensure!(
        config.metadata()?.permissions().mode() & 0o077 == 0,
        "配置文件权限须为 0600"
    );
    let mut storage: Config = toml::from_str(&fs::read_to_string(&config)?)?;
    if let Ok(secret) = env::var("VOCALOOM_SYNC_SECRET") {
        storage.secret = secret;
    }
    if cmd == "test-connection" {
        storage.get(FILES[0])?;
        println!("连接成功");
        return Ok(());
    }
    let native = env::var_os("VOCALOOM_OPENLESS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("Library/Application Support/OpenLess"));
    let key = digest(storage.url(FILES[0])?.as_str().as_bytes());
    let state = config
        .parent()
        .context("配置文件缺少父目录")?
        .join("state")
        .join(key);
    fs::create_dir_all(&state)?;
    let _lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(state.join("sync.lock"))?;
    _lock.try_lock().context("已有同步任务")?;
    let path = state.join("device.json");
    let device = if let Some(id) = read::<String>(&path)? {
        id
    } else {
        let id = uuid::Uuid::new_v4().to_string();
        write(&path, &id)?;
        id
    };
    let job = Job {
        writer_idle: mac_closed,
        storage,
        native,
        state,
        device,
    };
    loop {
        for name in FILES {
            job.one(name, cmd)?;
        }
        if cmd != "watch" {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(15));
    }
}

#[cfg(test)]
mod contract_tests;
#[cfg(test)]
mod tests;
