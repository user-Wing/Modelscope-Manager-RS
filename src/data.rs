use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use modelscope_client::{Client, FileEntry, Repo};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
#[cfg(windows)]
use std::ptr::{null, null_mut};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};
#[cfg(windows)]
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};

pub fn data_dir(app: &Path) -> PathBuf {
    #[cfg(all(target_os = "linux", not(test)))]
    {
        let _ = app;
        manager_transfers::linux_data_dir()
    }
    #[cfg(any(windows, test))]
    app.join("data")
}

pub fn aria_path(app: &Path) -> PathBuf {
    app.join("embedded-tools/aria2-next")
        .join(if cfg!(windows) {
            "aria2-next.exe"
        } else {
            "aria2-next"
        })
}

#[cfg(windows)]
fn crypt(b: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let src = CRYPT_INTEGER_BLOB {
        cbData: b.len().try_into()?,
        pbData: b.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &src,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &src,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(bytes)
    }
}
pub fn seal(s: &str) -> Result<String> {
    #[cfg(windows)]
    let result = format!("u:{}", STANDARD.encode(crypt(s.as_bytes(), true)?));
    #[cfg(target_os = "linux")]
    let result = format!(
        "linux1:{}",
        STANDARD.encode(manager_transfers::linux_secret(
            s.as_bytes(),
            false,
            b"account"
        )?)
    );
    Ok(result)
}
pub fn open_secret(s: &str) -> Result<String> {
    if s.is_empty() {
        return Ok(String::new());
    }
    #[cfg(target_os = "linux")]
    {
        let b = STANDARD.decode(
            s.strip_prefix("linux1:")
                .context("请在 Linux 上重新保存凭据")?,
        )?;
        String::from_utf8(manager_transfers::linux_secret(&b, true, b"account")?)
            .context("无法读取当前设备凭据")
    }
    #[cfg(windows)]
    {
        let b = STANDARD.decode(
            s.strip_prefix("u:")
                .or_else(|| s.strip_prefix("m:"))
                .unwrap_or(s),
        )?;
        String::from_utf8(crypt(&b, false)?).context("无法读取当前设备凭据")
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub label: String,
    pub cipher: String,
}
impl Account {
    pub fn client(&self) -> Result<Client> {
        let key = open_secret(&self.cipher)?;
        Ok(Client::token(&key))
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Mount {
    pub account: String,
    pub repo: Repo,
    pub root: String,
}
impl Mount {
    pub fn key(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.account, self.repo.kind, self.repo.id, self.root
        )
    }
    pub fn public(&self) -> bool {
        self.account.is_empty()
    }
    pub fn parse(raw: &str) -> Result<Self> {
        let raw = raw.trim();
        let u = url::Url::parse(&if raw.contains("://") {
            raw.to_string()
        } else {
            format!("https://{raw}")
        })?;
        ensure!(
            matches!(u.scheme(), "https" | "http")
                && u.username().is_empty()
                && u.password().is_none()
                && u.port().is_none()
                && matches!(
                    u.host_str(),
                    Some(
                        "modelscope.cn"
                            | "www.modelscope.cn"
                            | "modelscope.ai"
                            | "www.modelscope.ai"
                    )
                ),
            "请输入 ModelScope 仓库链接"
        );
        let path = percent_encoding::percent_decode_str(u.path()).decode_utf8()?;
        let parts: Vec<_> = path.trim_matches('/').split('/').collect();
        ensure!(
            parts.len() >= 3 && matches!(parts[0], "datasets" | "models"),
            "链接应包含 /models/作者/名称 或 /datasets/作者/名称"
        );
        let id = parts[1..3].join("/");
        validate_path(&id)?;
        let mut rest = &parts[3..];
        if matches!(rest.first(), Some(&"files" | &"tree" | &"blob")) {
            rest = &rest[1..];
        }
        if matches!(rest.first(), Some(&"main" | &"master")) {
            rest = &rest[1..];
        }
        let root = u
            .query_pairs()
            .find(|(k, _)| matches!(&**k, "path" | "Path" | "FilePath" | "folder" | "Folder"))
            .map(|(_, v)| v.trim_matches('/').to_string())
            .unwrap_or_else(|| rest.join("/"));
        if !root.is_empty() {
            validate_path(&root)?;
        }
        Ok(Self {
            repo: Repo {
                id,
                kind: parts[0].trim_end_matches('s').into(),
                visibility: "public".into(),
                ..Default::default()
            },
            root,
            ..Default::default()
        })
    }
    pub fn url(&self, path: &str, folder: bool) -> String {
        let mut u = url::Url::parse("https://www.modelscope.cn").unwrap();
        {
            let mut p = u.path_segments_mut().unwrap();
            p.push(&format!("{}s", self.repo.kind))
                .extend(self.repo.id.split('/'));
            if !path.is_empty() {
                p.push(if folder { "tree" } else { "resolve" })
                    .push("master")
                    .extend(path.split('/'));
            }
        }
        u.to_string()
    }
}
pub fn validate_path(path: &str) -> Result<()> {
    for s in path.split('/') {
        ensure!(
            !matches!(s, "" | "." | "..")
                && !s.contains(['\\', '\0', ':'])
                && !s.ends_with(['.', ' ']),
            "不安全的路径 {path}"
        );
    }
    Ok(())
}
pub fn join(a: &str, b: &str) -> String {
    [a.trim_matches('/'), b.trim_matches('/')]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}
pub fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}
pub fn parent(p: &str) -> &str {
    p.rsplit_once('/').map(|x| x.0).unwrap_or("")
}
pub fn inside(p: &str, dir: &str) -> bool {
    dir.is_empty() || p.strip_prefix(dir).is_some_and(|x| x.starts_with('/'))
}
pub fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}
pub fn bytes(n: u64) -> String {
    let mut f = n as f64;
    let mut i = 0;
    while f >= 1024. && i < 4 {
        f /= 1024.;
        i += 1
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{f:.1} {}", ["B", "KiB", "MiB", "GiB", "TiB"][i])
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Backup {
    pub target: Mount,
    pub folder: String,
    pub local: PathBuf,
    pub minutes: i64,
    pub last: i64,
    pub incremental: bool,
}

#[derive(Default, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExternalPlayer {
    pub name: String,
    pub path: PathBuf,
}

impl ExternalPlayer {
    pub fn new(path: PathBuf) -> Self {
        let name = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Self { name, path }
    }

    fn matches(&self, path: &Path) -> bool {
        self.path == path
            || cfg!(windows)
                && self
                    .path
                    .to_string_lossy()
                    .replace('/', "\\")
                    .eq_ignore_ascii_case(&path.to_string_lossy().replace('/', "\\"))
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default = "default_settings")]
pub struct Settings {
    pub download: PathBuf,
    // 旧便携版只保存这个默认路径。新列表另存，选择默认项不改变列表顺序。
    pub player: PathBuf,
    pub external_players: Vec<ExternalPlayer>,
    pub down: u64,
    pub up: u64,
    pub font: String,
    pub size: u32,
    pub compact: bool,
    pub close_behavior: crate::tray::CloseBehavior,
    pub rail_collapsed: bool,
    pub tree_collapsed: bool,
    pub english: bool,
    pub avif_speed: Option<u8>,
    pub avif_depth: u8,
    pub avif_chroma: String,
    pub avif_metadata: bool,
    pub columns: Option<Vec<usize>>,
    pub avif: bool,
    pub quality: u8,
    pub image_dir: String,
    pub dav_lan: bool,
    pub dav_user: String,
    pub dav_port: u16,
    pub dav_auto: bool,
    pub auto_update: bool,
    pub index_mins: i64,
    pub schedule: String,
    pub auto_trim: bool,
    pub threshold: u64,
    pub segments: [u32; 3],
    pub limits: [u32; 2],
    pub conflict: usize,
    pub trash_enabled: bool,
    pub trash_root: String,
    pub webui_enabled: bool,
    pub webui_port: u16,
}

fn default_settings() -> Settings {
    Settings {
        trash_enabled: true,
        webui_enabled: true,
        trash_root: default_trash_root(),
        webui_port: default_webui_port(),
        ..Default::default()
    }
}

fn default_trash_root() -> String {
    crate::insight::DEFAULT_TRASH_ROOT.into()
}

fn default_webui_port() -> u16 {
    9871
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmartFolder {
    pub name: String,
    pub query: String,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub accounts: Vec<Account>,
    pub mounts: Vec<Mount>,
    pub active: String,
    pub skin: String,
    #[serde(default = "default_settings")]
    pub settings: Settings,
    pub tags: HashMap<String, String>,
    pub backups: Vec<Backup>,
    pub dav_password: String,
    pub mappings: Vec<manager_integrations::DavMapping>,
    pub image_target: Option<Mount>,
    /// Saved searches shown on the search page as smart folders.
    pub smart: Vec<SmartFolder>,
}
impl Config {
    pub fn client(&self, id: &str) -> Result<Client> {
        if id.is_empty() {
            return Ok(Client::public());
        }
        self.accounts
            .iter()
            .find(|a| a.id == id)
            .context("请重新登录此账户")?
            .client()
    }
    pub fn add_mount(&mut self, m: Mount) {
        if !self.mounts.iter().any(|x| x.key() == m.key()) {
            self.mounts.push(m)
        }
    }
    pub fn load(data: &Path) -> Result<Self> {
        fs::create_dir_all(data)?;
        let p = data.join("manager-rs.json");
        let mut c: Self = if p.exists() {
            serde_json::from_slice(&fs::read(p)?)?
        } else {
            Self {
                settings: default_settings(),
                ..Default::default()
            }
        };
        let s = &mut c.settings;
        s.normalize_players();
        if s.download.as_os_str().is_empty() {
            s.download = PathBuf::from(
                std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                    .unwrap_or_default(),
            )
            .join("Downloads")
        }
        if s.font.is_empty() {
            s.font = if cfg!(windows) {
                "Microsoft YaHei UI"
            } else {
                "Noto Sans CJK SC"
            }
            .into()
        }
        if s.size == 0 {
            s.size = 14
        }
        if s.segments[0] == 0 {
            s.segments = [1, 32, 64]
        }
        if s.limits[0] == 0 {
            s.limits = [1, 100]
        }
        if s.quality == 0 {
            s.quality = 70
        }
        if s.image_dir.is_empty() && c.image_target.is_none() {
            s.image_dir = "images".into()
        }
        if s.dav_user.is_empty() {
            s.dav_user = "admin".into()
        }
        if s.dav_port == 0 {
            s.dav_port = 9867
        }
        if s.trash_root.trim().is_empty() {
            s.trash_root = default_trash_root();
        }
        if s.webui_port == 0 {
            s.webui_port = default_webui_port();
        }
        if c.skin.is_empty() || c.skin == "current" {
            c.skin = if data.join("skin/current/skin.ini").is_file() {
                "current"
            } else {
                crate::skin::DEFAULT
            }
            .into();
        }
        Ok(c)
    }
    pub fn save(&self, data: &Path) -> Result<()> {
        let mut t = tempfile::NamedTempFile::new_in(data)?;
        serde_json::to_writer_pretty(t.as_file_mut(), self)?;
        t.persist(data.join("manager-rs.json"))?;
        Ok(())
    }
    pub fn import(&mut self, old: &Path, data: &Path) -> Result<String> {
        let old = if old.join("data").is_dir() {
            old.join("data")
        } else {
            old.into()
        };
        ensure!(
            old.canonicalize()? != data.canonicalize()?,
            "请选择旧版本的 data 目录"
        );
        let db = Connection::open_with_flags(
            old.join("manager.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let device = fs::read(old.join("device.id"))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|j| open_secret(j["protected_id"].as_str()?).ok())
            .unwrap_or_default();
        let mut skipped = 0;
        {
            let sql = "SELECT account_id,label,token_cipher,token_device_id FROM accounts WHERE enabled=1";
            let mut stmt = db.prepare(sql)?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let id = r.get::<_, String>(0)?;
                let raw: String = r.get(2)?;
                if id.is_empty()
                    || id == "__public__"
                    || raw.is_empty()
                    || device.is_empty()
                    || device != r.get::<_, String>(3)?
                {
                    skipped += 1;
                    continue;
                }
                let Ok(secret) = raw
                    .strip_prefix("p:")
                    .map(|s| Ok(s.to_owned()))
                    .unwrap_or_else(|| open_secret(&raw))
                else {
                    skipped += 1;
                    continue;
                };
                let a = Account {
                    id,
                    label: r.get(1)?,
                    cipher: seal(&secret)?,
                };
                self.accounts.retain(|x| x.id != a.id);
                self.accounts.push(a);
            }
        }
        let mut stmt = db.prepare(
            "SELECT account_id,repo_type,repo_id,visibility,updated_at FROM repositories",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let account: String = r.get(0)?;
            {
                let id = account;
                if self.accounts.iter().any(|a| a.id == id) {
                    self.add_mount(Mount {
                        account: id,
                        repo: Repo {
                            kind: r.get(1)?,
                            id: r.get(2)?,
                            visibility: r.get(3)?,
                            updated: r.get(4)?,
                        },
                        root: String::new(),
                    });
                }
            }
        }
        if let Ok(bytes) = fs::read(old.join("public_pools.json")) {
            let j: serde_json::Value = serde_json::from_slice(&bytes)?;
            for p in j["pools"].as_array().into_iter().flatten() {
                if let Ok(m) = Mount::parse(p["url"].as_str().unwrap_or_default()) {
                    self.add_mount(m)
                }
            }
        }
        if let Ok(text) = fs::read_to_string(old.join("settings.ini")) {
            self.settings.import_ini(&text);
            crate::dav::import_legacy_dav(self, &text)?;
            let legacy = ini(&text);
            if let (Some(acct), Some(repo), Some(kind)) = (
                legacy.get("image/account_id"),
                legacy.get("image/repo_id"),
                legacy.get("image/repo_type"),
            ) && !acct.is_empty()
                && let Some(m) = self
                    .mounts
                    .iter()
                    .find(|m| m.account == *acct && m.repo.id == *repo && m.repo.kind == *kind)
            {
                self.image_target = Some(m.clone());
            }
            if let Some(name) = legacy.get("skin/active_folder") {
                self.skin = name.clone()
            }
        }
        if let Ok(dirs) = fs::read_dir(old.join("skin")) {
            for dir in dirs.flatten() {
                let p = dir.path();
                if p.join("skin.ini").is_file() && !data.join("skin").join(dir.file_name()).exists()
                {
                    crate::skin::import_folder(data, &p)?;
                }
            }
        }
        let mut indexes = 0;
        for m in &self.mounts {
            let mut stmt=db.prepare("SELECT path,size,sha256,is_dir FROM entries WHERE account_id=?1 AND repo_type=?2 AND repo_id=?3")?;
            let id = if m.public() { "__public__" } else { &m.account };
            let entries = stmt
                .query_map(params![id, m.repo.kind, m.repo.id], |r| {
                    Ok(FileEntry {
                        path: r.get(0)?,
                        size: r.get(1)?,
                        sha256: r.get(2)?,
                        is_dir: r.get(3)?,
                        ..Default::default()
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let entries: Vec<_> = entries
                .into_iter()
                .filter(|e| inside(&e.path, &m.root) && validate_path(&e.path).is_ok())
                .collect();
            if !entries.is_empty() {
                indexes += entries.len();
                cache(data, m, Some(&entries))?;
            }
        }
        for item in db
            .prepare("SELECT account_id,repo_type,repo_id,path,tag_name FROM entry_tags")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?
        {
            let (a, k, id, p, t) = item?;
            let account = if a == "__public__" { "" } else { a.as_str() };
            for m in self.mounts.iter().filter(|m| {
                m.account == account && m.repo.kind == k && m.repo.id == id && inside(&p, &m.root)
            }) {
                let tags = self.tags.entry(format!("{}:{p}", m.key())).or_default();
                if !tags.split_whitespace().any(|x| x == t) {
                    if !tags.is_empty() {
                        tags.push(' ')
                    }
                    tags.push_str(&t);
                }
            }
        }
        let mut stmt = db.prepare(
            "SELECT account_id,repo_type,repo_id,local_path,dest_dir,mode FROM backup_jobs",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let (a, k, id): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            if let Some(m) = self
                .mounts
                .iter()
                .find(|x| x.account == a && x.repo.id == id && x.repo.kind == k)
            {
                let b = Backup {
                    target: m.clone(),
                    local: PathBuf::from(r.get::<_, String>(3)?),
                    folder: r.get(4)?,
                    incremental: r.get::<_, String>(5)? == "incremental",
                    ..Default::default()
                };
                if !self.backups.iter().any(|x| {
                    x.local == b.local && x.target.key() == m.key() && x.folder == b.folder
                }) {
                    self.backups.push(b)
                }
            }
        }
        self.settings.dav_auto = false;
        Ok(format!(
            "已导入 {} 个账户、{} 个仓库、{indexes} 条索引，跳过 {skipped} 个不可用凭据。备份默认为手动。",
            self.accounts.len(),
            self.mounts.len()
        ))
    }
}
pub fn ini(text: &str) -> HashMap<String, String> {
    let mut group = String::new();
    let mut out = HashMap::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        if let Some(g) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            group = if g == "General" {
                String::new()
            } else {
                format!("{g}/")
            };
        } else if let Some((k, v)) = line.split_once('=') {
            out.insert(
                format!("{}{}", group, k.trim()),
                if k.trim() == "external_players" {
                    // QSettings 用引号包裹 JSON 字符串，手写 INI 也可能直接存 JSON 数组。
                    serde_json::from_str::<String>(v.trim())
                        .unwrap_or_else(|_| v.trim().trim_matches('"').to_owned())
                } else {
                    v.trim().trim_matches('"').replace("\\\\", "\\")
                },
            );
        }
    }
    out
}
pub fn parse_schedule(line: &str) -> Option<(u16, u16, u64, u64)> {
    fn minute(text: &str) -> Option<u16> {
        let (h, m) = text.trim().split_once(':').unwrap_or((text.trim(), "0"));
        let h = h.parse::<u16>().ok()?;
        let m = m.parse::<u16>().ok()?;
        if m >= 60 || h > 24 || (h == 24 && m > 0) {
            return None;
        }
        Some(h * 60 + m)
    }
    let mut parts = line.split(',');
    let (start, end) = parts.next()?.split_once('-')?;
    let (start, end) = (minute(start)?, minute(end)?);
    let down = parts.next()?.trim().parse().ok()?;
    let up = parts.next()?.trim().parse().ok()?;
    (start < 1440 && start != end && parts.next().is_none()).then_some((start, end, down, up))
}
impl Settings {
    fn normalize_players(&mut self) {
        for mut item in std::mem::take(&mut self.external_players) {
            if item.path.as_os_str().is_empty()
                || self.external_players.iter().any(|p| p.matches(&item.path))
            {
                continue;
            }
            if item.name.trim().is_empty() {
                item = ExternalPlayer::new(item.path);
            }
            self.external_players.push(item);
        }
        if self.external_players.is_empty() && !self.player.as_os_str().is_empty() {
            self.external_players
                .push(ExternalPlayer::new(self.player.clone()));
        }
        self.player = self
            .external_players
            .iter()
            .find(|p| p.matches(&self.player))
            .or_else(|| self.external_players.first())
            .map(|p| p.path.clone())
            .unwrap_or_default();
    }

    pub fn default_player(&self) -> Option<&ExternalPlayer> {
        self.external_players.iter().find(|p| p.path == self.player)
    }

    pub fn select_player(&mut self, path: PathBuf) {
        if self.external_players.is_empty() && !self.player.as_os_str().is_empty() {
            self.normalize_players();
        }
        if let Some(item) = self.external_players.iter().find(|p| p.matches(&path)) {
            self.player = item.path.clone();
        } else {
            self.external_players
                .push(ExternalPlayer::new(path.clone()));
            self.player = path;
        }
    }

    pub fn replace_player(&mut self, old: &Path, item: ExternalPlayer) -> Result<()> {
        ensure!(!item.name.trim().is_empty(), "请输入播放器名称");
        ensure!(!item.path.as_os_str().is_empty(), "请选择有效的播放器程序");
        ensure!(
            !self
                .external_players
                .iter()
                .any(|p| p.path != old && p.matches(&item.path)),
            "播放器路径已存在"
        );
        let existing = self
            .external_players
            .iter_mut()
            .find(|p| p.path == old)
            .context("请选择播放器")?;
        if self.player == old {
            self.player = item.path.clone();
        }
        *existing = item;
        Ok(())
    }

    pub fn remove_player(&mut self) {
        self.external_players.retain(|p| p.path != self.player);
        self.player = self
            .external_players
            .first()
            .map(|p| p.path.clone())
            .unwrap_or_default();
    }

    pub fn limits_at(&self, minute: u16) -> (u64, u64) {
        for (start, end, down, up) in self.schedule.split(';').rev().filter_map(parse_schedule) {
            let matches = if start < end {
                minute >= start && minute < end
            } else {
                minute >= start || minute < end
            };
            if matches {
                return (down, up);
            }
        }
        (self.down, self.up)
    }
    fn import_policy(&mut self, policy: &serde_json::Value) {
        let kib = |v: &serde_json::Value| (v.as_f64().unwrap_or_default() * 1024.).round() as u64;
        if policy["enabled"] != true {
            self.down = 0;
            self.up = 0;
            self.schedule.clear();
            return;
        }
        self.down = kib(&policy["download_mib"]);
        self.up = kib(&policy["upload_mib"]);
        self.schedule = policy["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|rule| {
                let line = format!(
                    "{}-{},{},{}",
                    rule["start"].as_str()?,
                    rule["end"].as_str()?,
                    kib(&rule["download_mib"]),
                    kib(&rule["upload_mib"])
                );
                parse_schedule(&line).map(|_| line)
            })
            .collect::<Vec<_>>()
            .join(";");
    }
    pub fn import_ini(&mut self, text: &str) {
        let map = ini(text);
        let json = |key: &str| -> Option<serde_json::Value> {
            let raw = map.get(key)?;
            serde_json::from_str(raw)
                .or_else(|_| serde_json::from_str(&raw.replace("\\\"", "\"")))
                .ok()
        };
        if let Some(policy) = json("transfer/speed_policy") {
            self.import_policy(&policy);
        }
        let players = json("external_players");
        if let Some(items) = players.as_ref().and_then(|v| v.as_array()) {
            self.external_players = items
                .iter()
                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                .collect();
            self.player = map
                .get("external_player")
                .map(PathBuf::from)
                .unwrap_or_default();
            self.normalize_players();
        } else if let Some(path) = map.get("external_player") {
            self.external_players.clear();
            self.player = path.into();
            self.normalize_players();
        }
        for (i, key) in [
            "aria2/small_segments",
            "aria2/medium_segments",
            "aria2/large_segments",
        ]
        .iter()
        .enumerate()
        {
            if let Some(n) = map
                .get(*key)
                .and_then(|v| v.parse().ok())
                .filter(|n| (1..=128).contains(n))
            {
                self.segments[i] = n;
            }
        }
        let mut limits = self.limits;
        for (i, key) in ["aria2/small_limit_mb", "aria2/large_limit_mb"]
            .iter()
            .enumerate()
        {
            if let Some(n) = map
                .get(*key)
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|n| n.is_finite() && *n > 0.)
            {
                limits[i] = n.ceil() as u32;
            }
        }
        if limits[0] > 0 && limits[1] > limits[0] {
            self.limits = limits
        }
        for (key, val) in map {
            match key.as_str() {
                "download_path" => self.download = val.into(),
                "font/chinese" => self.font = val,
                "font_size" => self.size = val.parse::<u32>().unwrap_or(14).clamp(11, 22),
                "image/avif_speed" => self.avif_speed = val.parse().ok(),
                "image/avif_bit_depth" => self.avif_depth = val.parse().unwrap_or(0),
                "image/avif_chroma" => self.avif_chroma = val,
                "image/avif_keep_metadata" => self.avif_metadata = val == "true",
                "image/avif_quality" => {
                    self.quality = val.parse::<u8>().unwrap_or(70).clamp(1, 100)
                }
                "image/destination" => self.image_dir = val,
                "image/auto_avif" => self.avif = val == "true",
                "compact_view" => self.compact = val == "true",
                "close_behavior" => {
                    self.close_behavior = match val.as_str() {
                        "tray" => crate::tray::CloseBehavior::Tray,
                        "close" => crate::tray::CloseBehavior::Close,
                        _ => crate::tray::CloseBehavior::Ask,
                    }
                }
                "rail_collapsed" => self.rail_collapsed = val == "true",
                "tree_collapsed" => self.tree_collapsed = val == "true",
                "language" => self.english = val.starts_with("en"),
                "alist/port" => self.dav_port = val.parse().ok().filter(|n| *n > 0).unwrap_or(9867),
                "alist/username" => self.dav_user = val,
                "transfer/download_kib" => self.down = val.parse().unwrap_or(0),
                "transfer/upload_kib" => self.up = val.parse().unwrap_or(0),
                "index/background_minutes" => self.index_mins = val.parse().unwrap_or(0),
                "transfer/schedule" => self.schedule = val,
                "resources/auto_release" => self.auto_trim = val == "true",
                "resources/release_threshold_mb" => self.threshold = val.parse().unwrap_or(0),
                "update/automatic" => self.auto_update = val == "true",
                _ => {}
            }
        }
    }
    pub fn export_ini(&self) -> String {
        let players = serde_json::to_string(&self.external_players).unwrap_or_default();
        let players = serde_json::to_string(&players).unwrap_or_default();
        format!(
            "[General]\ndownload_path={}\nexternal_player={}\nexternal_players={players}\nfont_size={}\ncompact_view={}\nclose_behavior={}\nrail_collapsed={}\ntree_collapsed={}\nlanguage={}\n[font]\nchinese={}\n[image]\nauto_avif={}\navif_quality={}\navif_speed={}\navif_bit_depth={}\navif_chroma={}\navif_keep_metadata={}\ndestination={}\n[alist]\nport={}\nusername={}\n[transfer]\ndownload_kib={}\nupload_kib={}\nschedule={}\n[aria2]\nsmall_segments={}\nmedium_segments={}\nlarge_segments={}\nsmall_limit_mb={}\nlarge_limit_mb={}\n[index]\nbackground_minutes={}\n[resources]\nauto_release={}\nrelease_threshold_mb={}\n[update]\nautomatic={}\n",
            self.download.display(),
            self.player.display(),
            self.size,
            self.compact,
            self.close_behavior.as_str(),
            self.rail_collapsed,
            self.tree_collapsed,
            if self.english { "en_US" } else { "zh_CN" },
            self.font,
            self.avif,
            self.quality,
            self.avif_speed.unwrap_or(5),
            self.avif_depth,
            self.avif_chroma,
            self.avif_metadata,
            self.image_dir,
            self.dav_port,
            self.dav_user,
            self.down,
            self.up,
            self.schedule,
            self.segments[0],
            self.segments[1],
            self.segments[2],
            self.limits[0],
            self.limits[1],
            self.index_mins,
            self.auto_trim,
            self.threshold,
            self.auto_update
        )
    }
}

fn index_db(data: &Path) -> Result<Connection> {
    let db = Connection::open(data.join("index.sqlite3"))?;
    db.busy_timeout(std::time::Duration::from_secs(12))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS files(mount TEXT PRIMARY KEY, items BLOB NOT NULL);
         CREATE TABLE IF NOT EXISTS file_heads(mount TEXT PRIMARY KEY, revision TEXT NOT NULL, count INTEGER NOT NULL, missing INTEGER NOT NULL)",
    )?;
    Ok(db)
}

pub fn cached_revision(data: &Path, m: &Mount, revision: &str) -> Result<Option<(usize, usize)>> {
    Ok(index_db(data)?.query_row(
        "SELECT h.count,h.missing FROM file_heads h JOIN files f ON f.mount=h.mount WHERE h.mount=?1 AND h.revision=?2",
        params![m.key(),revision], |row| Ok((row.get(0)?,row.get(1)?))
    ).optional()?)
}

/// A gateway cache miss must not create a database or delay a live listing.
pub fn gateway_snapshot(data: &Path, m: &Mount, revision: &str) -> Option<Vec<FileEntry>> {
    let db = Connection::open_with_flags(
        data.join("index.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    db.busy_timeout(std::time::Duration::from_millis(250))
        .ok()?;
    // Read the head and blob together so a concurrent refresh cannot mix commits.
    db.query_row(
        "SELECT h.count,f.items FROM file_heads h JOIN files f ON f.mount=h.mount WHERE h.mount=?1 AND h.revision=?2",
        params![m.key(), revision],
        |row| {
            let count: usize = row.get(0)?;
            let entries = serde_json::from_slice::<Vec<FileEntry>>(row.get_ref(1)?.as_blob()?).ok();
            Ok(entries.filter(|files| files.len() == count))
        },
    ).ok().flatten()
}

pub fn store_index(
    data: &Path,
    mounts: &[Mount],
    files: &[FileEntry],
    revision: Option<&str>,
) -> Result<usize> {
    // Serialize before taking the SQLite write lock. Keep the previous snapshot
    // and its corresponding revision together if any write fails.
    let items = serde_json::to_vec(files)?;
    let missing = files
        .iter()
        .filter(|e| !e.is_dir && e.last_modified.is_empty())
        .count();
    let mut db = index_db(data)?;
    let tx = db.transaction()?;
    for m in mounts {
        let key = m.key();
        tx.execute(
            "INSERT OR REPLACE INTO files (mount,items) VALUES (?1,?2)",
            params![key, items],
        )?;
        if let Some(revision) = revision {
            tx.execute("INSERT OR REPLACE INTO file_heads (mount,revision,count,missing) VALUES (?1,?2,?3,?4)",params![key,revision,files.len(),missing])?;
        } else {
            tx.execute("DELETE FROM file_heads WHERE mount=?1", [key])?;
        }
    }
    tx.commit()?;
    Ok(missing)
}

pub fn cache(data: &Path, m: &Mount, files: Option<&[FileEntry]>) -> Result<Vec<FileEntry>> {
    if let Some(files) = files {
        store_index(data, std::slice::from_ref(m), files, None)?;
        return Ok(Vec::new());
    }
    let b: Option<Vec<u8>> = index_db(data)?
        .query_row("SELECT items FROM files WHERE mount=?1", [m.key()], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(match b {
        None => vec![],
        Some(b) => serde_json::from_slice(&b)?,
    })
}
pub fn tree(files: &mut Vec<FileEntry>, root: &str) {
    files.retain(|f| inside(&f.path, root) && validate_path(&f.path).is_ok());
    let mut dirs: HashMap<String, (u64, String)> = HashMap::new();
    for f in files.iter().filter(|f| !f.is_dir) {
        let mut p = parent(&f.path);
        while !p.is_empty() && p != root {
            let (size, date) = dirs.entry(p.to_string()).or_default();
            *size += f.size;
            if f.last_modified > *date {
                date.clone_from(&f.last_modified);
            }
            p = parent(p)
        }
    }
    for f in files.iter_mut().filter(|f| f.is_dir) {
        let (size, modified) = dirs.remove(&f.path).unwrap_or_default();
        f.size = size;
        f.last_modified = std::mem::take(&mut f.last_modified).max(modified);
    }
    files.extend(
        dirs.into_iter()
            .map(|(path, (size, last_modified))| FileEntry {
                path,
                size,
                last_modified,
                is_dir: true,
                ..Default::default()
            }),
    )
}
pub fn commit_time(date: &str) -> Option<time::OffsetDateTime> {
    time::OffsetDateTime::parse(date, &time::format_description::well_known::Rfc3339)
        .ok()
        .filter(|dt| dt.year() > 1970)
}
pub fn local_time(date: &str) -> String {
    use time::{UtcOffset, macros::format_description};
    let Some(dt) = commit_time(date) else {
        return "—".into();
    };
    dt.to_offset(UtcOffset::local_offset_at(dt).unwrap_or(UtcOffset::UTC))
        .format(format_description!(
            "[year]-[month]-[day] [hour]:[minute]:[second]"
        ))
        .unwrap_or_default()
}
pub fn search(query: &str) -> Vec<(String, regex::Regex)> {
    regex::Regex::new(r#"([^\s"]|"[^"]*")+"#)
        .unwrap()
        .find_iter(query)
        .filter_map(|m| {
            let s = m.as_str().replace('"', "");
            let (k, t) = s
                .split_once(':')
                .filter(|(k, _)| {
                    matches!(
                        *k,
                        "path" | "name" | "ext" | "type" | "repo" | "tag" | "status" | "direction"
                    )
                })
                .unwrap_or(("", &s));
            let pattern = regex::escape(t).replace(r"\*", ".*").replace(r"\?", ".");
            Some((
                k.to_owned(),
                regex::RegexBuilder::new(&pattern)
                    .case_insensitive(true)
                    .build()
                    .ok()?,
            ))
        })
        .collect()
}
pub fn file_type(f: &FileEntry) -> &'static str {
    if f.is_dir {
        return "folder";
    }
    match basename(&f.path)
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "3gp" | "aac" | "ac3" | "aiff" | "alac" | "ape" | "avi" | "flac" | "flv" | "m2ts"
        | "m4a" | "m4v" | "mka" | "mkv" | "mov" | "mp3" | "mp4" | "mpeg" | "mpg" | "mts"
        | "ogg" | "ogv" | "opus" | "rm" | "rmvb" | "ts" | "wav" | "webm" | "wma" | "wmv" => "video",
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "avif" | "bmp" => "image",
        "zip" | "7z" | "tar" | "gz" | "xz" | "iso" | "rar" => "archive",
        "safetensors" | "gguf" | "pt" | "pth" | "onnx" | "bin" => "model",
        "md" | "txt" | "json" | "toml" | "csv" | "pdf" | "yml" | "yaml" | "docx" => "document",
        _ => "other",
    }
}
