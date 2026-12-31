//! Update discovery and download are read-only with respect to the running program.
//! Only apply(), after an explicit confirmation, schedules replacement on exit.
use anyhow::{Context, Result, ensure};
use modelscope_client::{Client, FileEntry, Repo};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

const PROGRAM: &str = "modelscope-manager.exe";
const SEVEN: &str = "embedded-tools/7zip-zstd/7z.exe";
const FILES: &[&str] = &[
    PROGRAM,
    SEVEN,
    "embedded-tools/7zip-zstd/7z.dll",
    "embedded-tools/aria2-next/aria2-next.exe",
    "embedded-tools/aria2-next/COPYING",
    "embedded-tools/7zip-zstd/History.txt",
    "embedded-tools/7zip-zstd/License.txt",
    "LICENSE",
    "README.md",
    "Project.md",
    "Changelog.md",
    "THIRD_PARTY_NOTICES.md",
    "embedded-tools/aria2-next/README.md",
    "licenses/LGPL-2.1.txt",
    "licenses/RUST-DEPENDENCIES.txt",
];

fn version(s: &str) -> Option<[u32; 3]> {
    let mut parts = s.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let part = parts.next()?;
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *n = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

fn latest(entries: Vec<FileEntry>) -> Option<(String, FileEntry)> {
    let current = version(env!("CARGO_PKG_VERSION")).unwrap().max([2, 0, 0]);
    entries
        .into_iter()
        .filter_map(|e| {
            if e.is_dir {
                return None;
            }
            let name = e
                .path
                .strip_prefix("ModelScope-Manager/")?
                .strip_suffix(".7z")?;
            let modern = name
                .strip_prefix("ModelScope-Manager-")
                .and_then(|n| n.strip_suffix("-windows-x64"));
            let version_name = modern.unwrap_or(name);
            let key = version(version_name)?;
            (key > current).then_some(((key, modern.is_some()), version_name.to_owned(), e))
        })
        .max_by_key(|x| x.0)
        .map(|(_, name, e)| (name, e))
}

fn repo() -> Repo {
    Repo::new("ARXChem/Software-List", "dataset")
}

fn discover() -> Result<Option<(String, FileEntry)>> {
    Ok(latest(Client::public().list_files(&repo())?))
}

pub fn check() -> Result<Option<String>> {
    Ok(discover()?.map(|(name, _)| name))
}

fn verify(path: &Path, entry: &FileEntry) -> Result<()> {
    let mut file = File::open(path)?;
    ensure!(
        entry.size > 0 && file.metadata()?.len() == entry.size,
        "更新包大小不符"
    );
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    ensure!(
        format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&entry.sha256),
        "更新包 SHA-256 不符"
    );
    Ok(())
}

pub fn download(app_dir: &Path) -> Result<PathBuf> {
    let (name, entry) = discover()?.context("没有可用的新版本")?;
    ensure!(
        entry.sha256.len() == 64 && entry.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
        "发布包缺少 SHA-256"
    );
    let dir = app_dir.join("data/updates");
    fs::create_dir_all(&dir)?;
    let package = dir.join(format!("{name}.7z"));
    if package.is_file() && verify(&package, &entry).is_ok() {
        return Ok(package);
    }
    let url = Client::public().download_url(&repo(), &entry.path)?;
    let response = reqwest::blocking::Client::builder()
        .user_agent(concat!("ModelScope-Manager/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(1800))
        .build()?
        .get(url)
        .send()?
        .error_for_status()?;
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    io::copy(&mut response.take(entry.size.saturating_add(1)), &mut temp)?;
    temp.as_file().sync_all()?;
    verify(temp.path(), &entry)?;
    temp.persist(&package)?;
    Ok(package)
}

fn extract(app: &Path, archive: &Path, staging: &Path) -> Result<Vec<(String, String)>> {
    let run = || {
        let mut cmd = Command::new(app.join(SEVEN));
        cmd.creation_flags(0x08000000).stdin(Stdio::null());
        cmd
    };
    let list = run()
        .args(["l", "-t7z", "-slt", "-ba", "-sccUTF-8"])
        .arg(archive)
        .output()?;
    ensure!(list.status.success(), "无法读取 7z 更新包");
    let names: Vec<String> = std::str::from_utf8(&list.stdout)?
        .lines()
        .filter_map(|line| line.strip_prefix("Path = ").map(|p| p.replace('\\', "/")))
        .collect();
    let roots: Vec<_> = names
        .iter()
        .filter_map(|n| n.strip_suffix(PROGRAM))
        .filter(|prefix| {
            prefix.is_empty()
                || prefix.strip_suffix('/').is_some_and(|p| {
                    !p.is_empty()
                        && p != "."
                        && p != ".."
                        && !p.contains(['/', ':', '*', '?'])
                        && !p.starts_with(['-', '@'])
                })
        })
        .collect();
    ensure!(roots.len() == 1, "更新包缺少唯一的 Rust 主程序");
    let mut manifest = Vec::new();
    for (index, &name) in FILES.iter().enumerate() {
        let member = format!("{}{name}", roots[0]);
        let count = names.iter().filter(|n| **n == member).count();
        if count == 0 && index >= 4 {
            continue;
        }
        ensure!(count == 1, "更新包应包含唯一文件 {name}");
        // Stream only known files. Archive paths, links and extra members are never written.
        let path = staging.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        let result = run()
            .args(["e", "-t7z", "-so", "-spd", "-ssc"])
            .arg(archive)
            .arg(member)
            .stdout(File::create_new(&path)?)
            .stderr(Stdio::null())
            .status()?;
        ensure!(
            result.success() && path.metadata()?.len() > 0,
            "更新包解压失败 {name}"
        );
        let mut hash = Sha256::new();
        io::copy(&mut File::open(path)?, &mut hash)?;
        manifest.push((name.to_owned(), format!("{:x}", hash.finalize())));
    }
    Ok(manifest)
}

pub fn apply(app_dir: &Path, package: &Path) -> Result<()> {
    let (name, entry) = discover()?.context("没有可用的新版本")?;
    let updates = app_dir.join("data/updates");
    ensure!(
        package == updates.join(format!("{name}.7z")),
        "版本已变化，请重新检查更新"
    );
    let app = app_dir.canonicalize()?;
    ensure!(
        app.join(PROGRAM).canonicalize()? == std::env::current_exe()?.canonicalize()?,
        "请从正式便携版运行升级"
    );
    let staging = tempfile::Builder::new()
        .prefix("install-")
        .tempdir_in(&updates)?;
    ensure!(
        staging.path().canonicalize()?.starts_with(&app),
        "暂存目录越界"
    );
    let archive = staging.path().join("package.7z");
    fs::copy(package, &archive)?;
    verify(&archive, &entry)?;
    let manifest = extract(app_dir, &archive, staging.path())?;
    fs::remove_file(archive)?;
    for (name, _) in &manifest {
        let dst = app_dir.join(name);
        ensure!(
            dst.parent().unwrap().canonicalize()?.starts_with(&app)
                && (!dst.exists() || (dst.is_file() && !dst.is_symlink())),
            "更新目标路径不安全"
        );
    }
    // All names come from FILES, never from archive metadata. Keep backups for rollback.
    let script = r#"
$ErrorActionPreference = 'Stop'
$stage = $env:MSM_STAGE
$root = $env:MSM_ROOT
$done = @()
try {
    Wait-Process -Id ([int]$env:MSM_PID) -ErrorAction SilentlyContinue
    foreach ($pair in ($env:MSM_FILES | ConvertFrom-Json)) {
        $src = Join-Path $stage $pair[0]
        $dst = Join-Path $root $pair[0]
        $old = $src + '.bak'
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath $src).Hash -ne $pair[1]) { throw 'Hash mismatch' }
        if ([IO.File]::Exists($dst)) { [IO.File]::Replace($src,$dst,$old) }
        else { [IO.File]::Move($src,$dst) }
        $done += [PSCustomObject]@{dst=$dst;old=$old}
    }
    Start-Process -FilePath (Join-Path $root 'modelscope-manager.exe') -WorkingDirectory $root
} catch {
    $_ | Out-File -FilePath (Join-Path $stage 'error.log')
    foreach ($item in $done) {
        if ([IO.File]::Exists($item.old)) { [IO.File]::Replace($item.old,$item.dst,$null) }
        else { [IO.File]::Delete($item.dst) }
    }
    exit 1
}"#;
    let powershell = PathBuf::from(std::env::var_os("SystemRoot").context("找不到 Windows 目录")?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    Command::new(powershell)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script,
        ])
        .env("MSM_PID", std::process::id().to_string())
        .env("MSM_STAGE", staging.path())
        .env("MSM_ROOT", app_dir)
        .env("MSM_FILES", serde_json::to_string(&manifest)?)
        .creation_flags(0x08000000)
        .spawn()?;
    let _ = staging.keep();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_new_numeric_stable_packages() {
        let entries = [
            "1.0.10.7z",
            "2.0.0.7z",
            "2.0.1.7z",
            "99.0.10.7z",
            "99.0.2.7z",
            "99.1.0-beta.7z",
            "x/99.1.0.7z",
            "99.1.0.exe",
        ]
        .map(|name| FileEntry {
            path: format!("ModelScope-Manager/{name}"),
            ..Default::default()
        });
        assert!(latest(entries[..2].to_vec()).is_none());
        assert_eq!(latest(entries.to_vec()).unwrap().0, "99.0.10");
    }

    #[test]
    fn named_x64_release_takes_priority_over_numeric_alias() {
        let entries = [
            "99.0.2.7z",
            "ModelScope-Manager-99.0.2-windows-x64.7z",
            "ModelScope-Manager-99.2.1-windows-arm64.7z",
            "ModelScope-Manager-99.0.3.7z",
        ]
        .map(|name| FileEntry {
            path: format!("ModelScope-Manager/{name}"),
            ..Default::default()
        });
        let (version, entry) = latest(entries.to_vec()).unwrap();
        assert_eq!(version, "99.0.2");
        assert!(entry.path.ends_with("-windows-x64.7z"));
    }

    #[test]
    fn altered_update_fails_digest() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let archive = temp.path().join("pkg.7z");
        fs::write(&archive, b"abc")?;
        let entry = FileEntry {
            size: 3,
            sha256: format!("{:x}", Sha256::digest(b"abc")),
            ..Default::default()
        };
        verify(&archive, &entry)?;
        fs::write(&archive, b"abd")?;
        assert!(verify(&archive, &entry).is_err());
        Ok(())
    }

    #[test]
    fn staging_ignores_non_release_files() -> Result<()> {
        let app = Path::new(env!("CARGO_MANIFEST_DIR"));
        let temp = tempfile::tempdir()?;
        let payload = temp.path().join("ModelScope-Manager");
        for name in FILES[..4]
            .iter()
            .copied()
            .chain(["data/private.txt", "unknown.dll"])
        {
            let p = payload.join(name);
            fs::create_dir_all(p.parent().unwrap())?;
            fs::write(p, b"test")?;
        }
        let archive = temp.path().join("test.7z");
        let status = Command::new(app.join(SEVEN))
            .current_dir(temp.path())
            .args(["a", "-t7z"])
            .arg(&archive)
            .arg("ModelScope-Manager")
            .stdout(Stdio::null())
            .status()?;
        assert!(status.success());
        let staging = temp.path().join("staging");
        let files = extract(app, &archive, &staging)?;
        assert_eq!(files.len(), 4);
        assert!(staging.join(PROGRAM).is_file());
        assert!(!staging.join("data").exists());
        assert!(!staging.join("unknown.dll").exists());
        Ok(())
    }
}
