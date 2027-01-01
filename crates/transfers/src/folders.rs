use super::{Conflict, Job, Queue, Status};
use anyhow::{Context, Result, ensure};
use modelscope_client::{FileEntry, Repo};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use time::OffsetDateTime;
use uuid::Uuid;
use walkdir::WalkDir;

pub fn is_image_path(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "avif"
            | "bmp"
            | "gif"
            | "heic"
            | "heif"
            | "ico"
            | "jxl"
            | "jpeg"
            | "jpg"
            | "png"
            | "svg"
            | "tif"
            | "tiff"
            | "webp"
    )
}

fn local_time() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}

pub(super) fn join_remote(parent: &str, path: &str) -> String {
    let parent = parent.trim_matches('/');
    if parent.is_empty() {
        path.into()
    } else {
        format!("{parent}/{path}")
    }
}

pub(super) fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn local_target(root: &Path, relative: &str) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    for component in relative.split('/') {
        #[cfg(windows)]
        let stem = component
            .split('.')
            .next()
            .unwrap()
            .trim_end()
            .to_ascii_uppercase();
        #[cfg(windows)]
        let reserved = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|n| {
                n.chars().count() == 1
                    && n.starts_with([
                        '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '¹', '²', '³',
                    ])
            });
        #[cfg(windows)]
        ensure!(
            !reserved
                && !component.is_empty()
                && !component.ends_with(['.', ' '])
                && !component.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
                && !component.chars().any(char::is_control),
            "无效的 Windows 文件名 {component}"
        );
        #[cfg(not(windows))]
        ensure!(
            !matches!(component, "" | "." | "..")
                && !component.contains('\\')
                && !component.chars().any(char::is_control),
            "无效的文件名 {component}"
        );
        path.push(component);
        match path.symlink_metadata() {
            Ok(meta) => ensure!(!linked(&meta), "目标路径包含链接或联接点"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(path)
}

impl Queue {
    pub fn download_tree(
        &self,
        account: &str,
        repo: &Repo,
        entries: &[FileEntry],
        selected: &str,
        destination: &Path,
        conflict: Conflict,
    ) -> Result<Vec<u64>> {
        let selected = selected.trim_matches('/');
        let prefix = format!("{selected}/");
        let parent = selected.rsplit_once('/').map_or("", |(parent, _)| parent);
        let group = uuid::Uuid::new_v4().to_string();
        let mut targets = HashSet::new();
        let mut jobs = Vec::new();
        for entry in entries.iter().filter(|f| !f.is_dir) {
            let relative = if selected.is_empty() {
                format!("{}/{}", repo.id.rsplit('/').next().unwrap(), entry.path)
            } else if entry.path == selected || entry.path.starts_with(&prefix) {
                entry.path[if parent.is_empty() {
                    0
                } else {
                    parent.len() + 1
                }..]
                    .to_owned()
            } else {
                continue;
            };
            let target = local_target(destination, &relative)?;
            #[cfg(windows)]
            let key = target.to_string_lossy().to_lowercase();
            #[cfg(not(windows))]
            let key = target.clone();
            ensure!(targets.insert(key), "多个远端文件对应同一本地路径");
            let mut job = Job::download(
                account,
                &repo.kind,
                &repo.id,
                &entry.path,
                target,
                entry.size,
                &entry.sha256,
            );
            if let Some((dir, _)) = relative.rsplit_once('/') {
                job.folder = Some((group.clone(), dir.into()));
            }
            job.conflict = conflict;
            jobs.push(job);
        }
        self.enqueue_many(jobs)
    }

    pub fn upload_dir(
        &self,
        account: &str,
        repo_type: &str,
        repo_id: &str,
        remote_dir: &str,
        local_dir: &Path,
    ) -> Result<Vec<u64>> {
        self.folder(account, repo_type, repo_id, remote_dir, local_dir, None)
    }

    pub fn backup(
        &self,
        account: &str,
        repo_type: &str,
        repo_id: &str,
        remote_dir: &str,
        local_dir: &Path,
        incremental: bool,
    ) -> Result<Vec<u64>> {
        self.folder(
            account,
            repo_type,
            repo_id,
            remote_dir,
            local_dir,
            Some(incremental),
        )
    }

    fn folder(
        &self,
        account: &str,
        repo_type: &str,
        repo_id: &str,
        remote_dir: &str,
        local_dir: &Path,
        backup: Option<bool>,
    ) -> Result<Vec<u64>> {
        let root = std::path::absolute(local_dir)?;
        ensure!(
            root.is_dir() && !linked(&root.symlink_metadata()?),
            "请选择普通文件夹"
        );
        let mut known = HashMap::new();
        let mut remote = remote_dir.trim_matches('/').to_owned();
        let key = format!("{}/{}", remote, backup == Some(true));
        if backup.is_some() {
            for job in self.0.records.lock().unwrap().jobs.values() {
                if job.account == account
                    && job.repo_id == repo_id
                    && job.repo_type == repo_type
                    && !matches!(job.status, Status::Failed | Status::Cancelled)
                    && let Some((old, mtime)) = &job.backup_key
                    && old == &key
                {
                    known.insert(job.local.clone(), (job.total, *mtime));
                }
            }
        }
        if backup == Some(true) {
            let t = local_time();
            remote = join_remote(
                &remote,
                &format!(
                    "{:04}{:02}{:02}-{:02}{:02}{:02}",
                    t.year(),
                    t.month() as u8,
                    t.day(),
                    t.hour(),
                    t.minute(),
                    t.second()
                ),
            );
        }
        let mut jobs = Vec::new();
        let group = uuid::Uuid::new_v4().to_string();
        for entry in WalkDir::new(&root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| e.path().symlink_metadata().is_ok_and(|m| !linked(&m)))
        {
            let entry = entry?;
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let metadata = entry.metadata()?;
            let mtime = metadata
                .modified()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64;
            if known.get(path) == Some(&(metadata.len(), mtime)) {
                continue;
            }
            let relative = path
                .strip_prefix(&root)?
                .to_str()
                .context("无法编码文件名")?;
            // A literal backslash in a Unix name cannot be represented by the repository.
            #[cfg(unix)]
            ensure!(!relative.contains('\\'), "无效的仓库相对路径");
            #[cfg(windows)]
            let relative = &relative.replace('\\', "/");
            let mut job = Job::upload(
                account,
                repo_type,
                repo_id,
                &join_remote(&remote, relative),
                path,
            );
            if let Some(name) = root.file_name() {
                let dir = relative.rsplit_once('/').map_or("", |(dir, _)| dir);
                job.folder = Some((
                    group.clone(),
                    join_remote(&name.to_string_lossy(), dir)
                        .trim_end_matches('/')
                        .into(),
                ));
            }
            if backup.is_some() {
                job.backup_key = Some((key.clone(), mtime));
            }
            jobs.push(job);
        }
        self.enqueue_many(jobs)
    }

    pub fn image(
        &self,
        account: &str,
        repo_type: &str,
        repo_id: &str,
        remote_dir: &str,
        source: &Path,
        options: Option<&crate::AvifOptions>,
    ) -> Result<u64> {
        let ext = source
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        ensure!(is_image_path(source), "不支持的图片格式");
        let id = Uuid::new_v4().simple().to_string();
        let cache = self.0.data.join("image_cache");
        fs::create_dir_all(&cache)?;
        let mut name = PathBuf::from(source.file_name().context("缺少文件名")?);
        let mut path = cache.join(format!("{id}.{ext}"));
        if let Some(options) = options
            && ext != "avif"
        {
            name.set_extension("avif");
            path.set_extension("avif");
            let tools = self
                .0
                .exe
                .parent()
                .and_then(Path::parent)
                .context("缺少工具目录")?;
            let ffmpeg = manager_integrations::find_ffmpeg(tools).context("无法启动 FFmpeg")?;
            options.convert(&ffmpeg, source, &path)?;
        } else if source.parent() == Some(cache.as_path()) {
            path = source.to_owned();
        } else {
            fs::copy(source, &path)?;
        }
        let t = local_time();
        let filename = format!(
            "{:04}/{:02}/{}_{}",
            t.year(),
            t.month() as u8,
            &id[..8],
            name.display()
        );
        let mut job = Job::upload(
            account,
            repo_type,
            repo_id,
            &join_remote(remote_dir, &filename),
            &path,
        );
        job.is_image = true;
        self.enqueue(job).inspect_err(|_| {
            if path != source {
                let _ = fs::remove_file(path);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn unix_paths_allow_local_names_but_not_traversal_or_links() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::os::unix::fs::symlink(dir.path(), dir.path().join("link"))?;
        for name in [
            "../x",
            "x/../a",
            "x/./a",
            "/etc/passwd",
            "a//b",
            "dir\\file",
            "link/file",
            "a\0b",
        ] {
            assert!(local_target(dir.path(), name).is_err(), "{name}");
        }
        for name in ["AUX", "x/COM1", "x/a:b", "a.", "图片 1.png"] {
            assert_eq!(local_target(dir.path(), name)?, dir.path().join(name));
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn reject_unsafe_windows_paths() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "../x",
            "x/.../a",
            "\\host\\file",
            "a/b:secret",
            "a/CON.txt",
            "AUX",
            "x/COM1",
            "a.",
            "bad?",
            "x//y",
        ] {
            assert!(local_target(dir.path(), name).is_err(), "{name}");
        }
        assert_eq!(
            local_target(dir.path(), "a/图片 1.png").unwrap(),
            dir.path().join("a/图片 1.png")
        );
    }
}
