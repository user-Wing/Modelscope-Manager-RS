use crate::data::{ini, validate_path};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
pub const DEFAULT: &str = "default";
const DEFAULT_INI: &str = include_str!("../assets/default-skin.ini");

// Read only names when the menu opens. Loading an entire skin can decode its wallpaper.
pub fn choices(data: &Path) -> Vec<(String, String)> {
    let mut names = std::collections::BTreeMap::new();
    names.insert(DEFAULT.to_owned(), ini(DEFAULT_INI)["skin_name"].clone());
    if let Ok(entries) = fs::read_dir(data.join("skin")) {
        for entry in entries.flatten() {
            let Ok(folder) = entry.file_name().into_string() else {
                continue;
            };
            if !safe(&folder) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(entry.path().join("skin.ini")) {
                let name = ini(&raw)
                    .remove("skin_name")
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| folder.clone());
                let key = if folder.eq_ignore_ascii_case(DEFAULT) {
                    DEFAULT.into()
                } else {
                    folder
                };
                names.insert(key, name);
            }
        }
    }
    let mut items: Vec<_> = names.into_iter().collect();
    items.sort_by_key(|(folder, _)| folder != DEFAULT);
    items
}
#[derive(Clone, Default)]
pub struct Skin {
    pub name: String,
    pub mode: String,
    pub color: String,
    pub random: bool,
    pub top: String,
    pub bottom: String,
    pub pictures: Vec<(String, String)>,
    pub dir: PathBuf,
    pub auto: String,
    pub accent: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Backdrop {
    pub path: PathBuf,
    /// 20–180: values below 100 darken the wallpaper, above 100 lighten it.
    pub brightness: i32,
    /// 0–1: how clearly the wallpaper shows through the page tint.
    pub visibility: f32,
}
fn picture(p: &Path) -> bool {
    matches!(
        p.extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase()
            .as_str(),
        "jpg" | "jpeg" | "png" | "bmp" | "gif" | "webp"
    ) && p
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 10 * 1024 * 1024)
}
fn safe(name: &str) -> bool {
    !name.contains('/') && validate_path(name).is_ok()
}
impl Skin {
    pub fn load(data: &Path, folder: &str) -> Self {
        let dir = data
            .join("skin")
            .join(if safe(folder) { folder } else { "current" });
        let raw = fs::read_to_string(dir.join("skin.ini")).unwrap_or_else(|_| {
            if folder == DEFAULT {
                DEFAULT_INI.to_owned()
            } else {
                String::new()
            }
        });
        let map = ini(&raw);
        let get = |k: &str, d: &str| map.get(k).cloned().unwrap_or_else(|| d.into());
        let mut s = Self {
            name: map
                .get("skin_name")
                .filter(|n| !n.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| folder.into()),
            mode: get("color_mode", "system"),
            color: get("color", "#5063DE"),
            random: get("random_bg", "0") == "1",
            top: get("top_note", ""),
            bottom: get("bottom_note", ""),
            auto: get("auto_color_image", ""),
            dir,
            ..Default::default()
        };
        for line in raw.lines() {
            if let Some((k, v)) = line.split_once('=')
                && safe(k)
                && picture(&s.dir.join(k))
            {
                s.pictures.push((k.to_string(), v.to_string()));
            }
        }
        s.refresh();
        s
    }
    pub fn refresh(&mut self) {
        self.accent =
            u32::from_str_radix(self.color.trim_start_matches('#'), 16).unwrap_or(0x5063de);
        if self.color == "auto"
            && let Some((file, _)) = self
                .pictures
                .iter()
                .find(|(x, _)| *x == self.auto)
                .or(self.pictures.first())
            && let Ok(img) = image::open(self.dir.join(file))
        {
            let mut rgb = [0u8; 3];
            let mut max = -1.;
            for p in img.thumbnail(48, 48).to_rgb8().pixels() {
                let hi = *p.0.iter().max().unwrap() as f32;
                let lo = *p.0.iter().min().unwrap() as f32;
                let score = hi - lo - ((hi + lo) * 0.5 - 135.).abs();
                if score > max {
                    max = score;
                    rgb = p.0
                }
            }
            if max > 0. {
                self.accent = u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]])
            }
        }
    }
    pub fn save(&mut self) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let mut text = format!(
            "skin_name={}\ncolor_mode={}\ncolor={}\nauto_color_image={}\nrandom_bg={}\ntop_note={}\nbottom_note={}\n",
            self.name,
            self.mode,
            self.color,
            self.auto,
            u8::from(self.random),
            self.top,
            self.bottom
        );
        for (p, v) in &self.pictures {
            text.push_str(&format!("{p}={v}\n"))
        }
        fs::write(self.dir.join("skin.ini"), text)?;
        self.refresh();
        Ok(())
    }
    pub fn background(&self, page: i32, seed: usize) -> Option<Backdrop> {
        if self.random && !self.pictures.is_empty() {
            return Some(Backdrop {
                path: self.dir.join(&self.pictures[seed % self.pictures.len()].0),
                brightness: 100,
                visibility: 0.0,
            });
        }
        for (name, mapping) in &self.pictures {
            for part in mapping.split(',') {
                let mut it = part.trim().split('#');
                if it.next().and_then(|x| x.parse::<i32>().ok()) == Some(page) {
                    let brightness = it
                        .next()
                        .and_then(|s| s.parse::<i32>().ok())
                        .unwrap_or(100)
                        .clamp(20, 180);
                    let visibility = it
                        .next()
                        .and_then(|s| s.parse::<f32>().ok())
                        .unwrap_or(0.0)
                        .clamp(0.0, 100.0)
                        / 100.0;
                    return Some(Backdrop {
                        path: self.dir.join(name),
                        brightness,
                        visibility,
                    });
                }
            }
        }
        None
    }
    pub fn add(&mut self, p: &Path, map: String) -> Result<()> {
        ensure!(picture(p), "请选择不超过 10 MiB 的背景图片");
        fs::create_dir_all(&self.dir)?;
        let name = p
            .file_name()
            .context("图片名称无效")?
            .to_string_lossy()
            .into_owned();
        ensure!(safe(&name) && !name.contains('='), "请更换图片名");
        let out = self.dir.join(&name);
        if !out.exists() {
            fs::copy(p, out)?;
        } else {
            ensure!(out.canonicalize()? == p.canonicalize()?, "已有同名图片")
        }
        self.pictures.retain(|(x, _)| *x != name);
        self.pictures.push((name, map));
        self.save()
    }
}
pub fn import_folder(data: &Path, dir: &Path) -> Result<String> {
    ensure!(dir.join("skin.ini").is_file(), "未找到 skin.ini");
    let name = dir
        .file_name()
        .context("请选择皮肤文件夹")?
        .to_string_lossy()
        .to_string();
    ensure!(safe(&name), "皮肤名称无效");
    let mut folder = name.clone();
    let root = data.join("skin");
    let mut i = 1;
    while root.join(&folder).exists() {
        folder = format!("{name}-{i}");
        i += 1
    }
    let out = root.join(&folder);
    fs::create_dir_all(&out)?;
    for e in fs::read_dir(dir)? {
        let e = e?;
        if e.file_type()?.is_file() && (e.file_name() == "skin.ini" || picture(&e.path())) {
            fs::copy(e.path(), out.join(e.file_name()))?;
        }
    }
    Ok(folder)
}
pub fn seven(app: &Path) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new(app.join("embedded-tools/7zip-zstd/7z.exe"));
        c.creation_flags(0x08000000);
        c
    }
    #[cfg(target_os = "linux")]
    Command::new(app.join("embedded-tools/7zip/7zz"))
}
pub fn extract(app: &Path, p: &Path) -> Result<String> {
    let t = tempfile::tempdir()?;
    let listing = seven(app)
        .args(["l", "-slt", "-ba", "-sccUTF-8", "-p-", "--"])
        .arg(p)
        .output()?;
    ensure!(listing.status.success(), "无法查看皮肤包");
    let mut total = 0u64;
    for l in String::from_utf8(listing.stdout)?.lines() {
        if let Some(x) = l.strip_prefix("Path = ") {
            validate_path(&x.replace('\\', "/"))?;
        }
        ensure!(
            !l.contains(" Link = ") && !l.contains("Reparse"),
            "不支持链接"
        );
        if let Some(s) = l.strip_prefix("Size = ") {
            total = total.saturating_add(s.parse()?);
        }
    }
    ensure!(total < 300 * 1024 * 1024, "皮肤包过大");
    ensure!(
        seven(app)
            .args(["e", "-aos", "-p-", "-r", "-y"])
            .arg(format!("-o{}", t.path().display()))
            .arg("--")
            .arg(p)
            .args([
                "skin.ini", "*.png", "*.jpg", "*.jpeg", "*.bmp", "*.gif", "*.webp"
            ])
            .output()?
            .status
            .success(),
        "解压失败"
    );
    import_folder(&crate::data::data_dir(app), t.path())
}
