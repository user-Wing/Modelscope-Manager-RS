//! 从 1.x 的 SQLite 和 QSettings 导入。始终只读旧库，不恢复旧 URL 或凭据。
use super::{
    Conflict, Direction, Job, Queue, Status,
    folders::{join_remote, linked},
    is_image_path, save,
};
use anyhow::{Context, Result, ensure};
use modelscope_client::Repo;
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Pending {
    path: PathBuf,
    target: String,
    completed_files: HashSet<PathBuf>,
    account_id: String,
    repo_id: String,
    repo_type: String,
    remote_path: String,
    local_path: PathBuf,
    sha256: String,
    size: u64,
    conflict_mode: String,
}

fn pending(raw: &str) -> Result<Vec<Pending>> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let text = if raw.starts_with('"') {
        serde_json::from_str::<String>(raw)?
    } else {
        raw.to_owned()
    };
    Ok(serde_json::from_str(&text)?)
}

fn read_queues(path: &Path, rows: &mut Vec<(String, Job)>) -> Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    let ini = fs::read_to_string(path)?;
    let mut group = false;
    let keep_name = !ini.lines().any(|s| s.trim() == "keep_folder_name=false");
    for line in ini.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with('[') {
            group = line == "[transfer]";
            continue;
        }
        if !group {
            continue;
        }
        if let Some(raw) = line.strip_prefix("pending_downloads=") {
            for item in pending(raw)? {
                if !item.local_path.is_absolute()
                    || item.remote_path.is_empty()
                    || item.repo_id.is_empty()
                {
                    continue;
                }
                let mut job = Job::download(
                    &account(&item.account_id),
                    &item.repo_type,
                    &item.repo_id,
                    &item.remote_path,
                    item.local_path,
                    item.size,
                    &item.sha256,
                );
                job.conflict = match item.conflict_mode.as_str() {
                    "overwrite" => Conflict::Overwrite,
                    "skip" => Conflict::Skip,
                    _ => Conflict::Resume,
                };
                job.status = Status::Paused;
                rows.push((
                    format!(
                        "download:{}",
                        serde_json::to_string(&(
                            &job.account,
                            &job.repo_type,
                            &job.repo_id,
                            &job.remote,
                            &job.local,
                            &job.sha256
                        ))?
                    ),
                    job,
                ));
            }
        }
        if let Some(raw) = line.strip_prefix("pending_uploads=") {
            for item in pending(raw)? {
                // 旧版未记录上传任务的账户及仓库。保留为未绑定任务，禁止自动上传。
                if !item.path.is_absolute()
                    || !item.path.exists()
                    || linked(&item.path.symlink_metadata()?)
                {
                    continue;
                }
                let base = if !keep_name && item.path.is_dir() {
                    item.path.as_path()
                } else {
                    item.path.parent().context("旧版上传路径无效")?
                };
                for entry in WalkDir::new(&item.path)
                    .follow_links(false)
                    .into_iter()
                    .filter_entry(|e| e.path().symlink_metadata().is_ok_and(|m| !linked(&m)))
                {
                    let entry = entry?;
                    let path = entry.path();
                    if !entry.file_type().is_file() || item.completed_files.contains(path) {
                        continue;
                    }
                    let relative = path
                        .strip_prefix(base)?
                        .to_string_lossy()
                        .replace('\\', "/");
                    let mut job =
                        Job::upload("", "", "", &join_remote(&item.target, &relative), path);
                    job.status = Status::Paused;
                    job.error = "请确认上传目标账户和仓库".into();
                    rows.push((
                        format!(
                            "upload:{}",
                            serde_json::to_string(&(&job.local, &job.remote))?
                        ),
                        job,
                    ));
                }
            }
        }
    }
    Ok(())
}

fn account(raw: &str) -> String {
    if raw == "__public__" {
        String::new()
    } else {
        raw.into()
    }
}

fn read_history(
    old: &Path,
    data: &Path,
    db: &Connection,
    rows: &mut Vec<(String, Job)>,
) -> Result<()> {
    if db.table_exists(None, "transfer_history")? {
        let mut stmt=db.prepare("SELECT transfer_id,direction,source,destination,success,message,started_at,completed_at,account_id,repo_type,repo_id FROM transfer_history")?;
        let mut history = stmt.query([])?;
        while let Some(row) = history.next()? {
            let upload = row.get::<_, String>(1)? == "upload";
            let local = PathBuf::from(row.get::<_, String>(if upload { 2 } else { 3 })?);
            let mut remote = row.get::<_, String>(if upload { 3 } else { 2 })?;
            if upload {
                remote = join_remote(
                    &remote,
                    &local.file_name().unwrap_or_default().to_string_lossy(),
                );
            }
            let id = account(&row.get::<_, String>(8)?);
            let mut job = Job::download(
                &id,
                &row.get::<_, String>(9)?,
                &row.get::<_, String>(10)?,
                &remote,
                local,
                0,
                "",
            );
            if upload {
                job.direction = Direction::Upload;
            }
            job.status = if row.get(4)? {
                Status::Completed
            } else {
                Status::Failed
            };
            if job.status == Status::Failed {
                job.error = row.get(5)?;
            }
            job.created_at = row.get(6)?;
            job.finished_at = row.get(7)?;
            rows.push((format!("history:{}", row.get::<_, String>(0)?), job));
        }
    }
    if db.table_exists(None, "image_records")? {
        let mut stmt=db.prepare("SELECT image_id,account_id,repo_type,repo_id,remote_path,cache_path,size,created_at FROM image_records")?;
        let mut images = stmt.query([])?;
        let cache = old.join("image_cache");
        let target = data.join("image_cache");
        while let Some(row) = images.next()? {
            let mut local = PathBuf::from(row.get::<_, String>(5)?);
            if let Some(name) = local.file_name() {
                let source = cache.join(name);
                if is_image_path(&source)
                    && source.is_file()
                    && !linked(&cache.symlink_metadata()?)
                    && !linked(&source.symlink_metadata()?)
                {
                    fs::create_dir_all(&target)?;
                    let copied = target.join(name);
                    if !copied.try_exists()? {
                        fs::copy(&source, &copied)?;
                    }
                    local = copied;
                }
            }
            let id = account(&row.get::<_, String>(1)?);
            let mut job = Job::download(
                &id,
                &row.get::<_, String>(2)?,
                &row.get::<_, String>(3)?,
                &row.get::<_, String>(4)?,
                local,
                row.get(6)?,
                "",
            );
            job.direction = Direction::Upload;
            job.is_image = true;
            job.status = Status::Completed;
            job.completed = job.total;
            job.created_at = row.get(7)?;
            job.finished_at = job.created_at;
            rows.push((format!("image:{}", row.get::<_, String>(0)?), job));
        }
    }
    Ok(())
}

impl Queue {
    pub fn import_legacy(&self, old_data: &Path) -> Result<usize> {
        let old = if old_data.join("data").is_dir() {
            old_data.join("data")
        } else {
            old_data.to_path_buf()
        };
        ensure!(
            old.canonicalize()? != self.0.data.canonicalize()?,
            "请指定旧版数据目录"
        );
        let db = Connection::open_with_flags(
            old.join("manager.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let mut rows = Vec::new();
        read_history(&old, &self.0.data, &db, &mut rows)?;
        read_queues(&old.join("settings.ini"), &mut rows)?;
        rows.sort_by_key(|(_, j)| j.created_at);
        let mut records = self.0.records.lock().unwrap();
        let tx = records.db.transaction()?;
        tx.execute(
            "CREATE TABLE IF NOT EXISTS legacy_imports(source TEXT PRIMARY KEY)",
            [],
        )?;
        let mut imported = Vec::new();
        for (key, mut job) in rows {
            if tx.execute(
                "INSERT OR IGNORE INTO legacy_imports(source) VALUES(?1)",
                [key],
            )? == 0
            {
                continue;
            }
            tx.execute("INSERT INTO jobs(payload) VALUES('')", [])?;
            job.id = tx.last_insert_rowid() as u64;
            save(&tx, &job)?;
            imported.push(job);
        }
        tx.commit()?;
        let count = imported.len();
        for job in imported {
            records.jobs.insert(job.id, job);
        }
        Ok(count)
    }

    pub fn bind_upload(&self, id: u64, account: &str, repo: &Repo) -> Result<()> {
        let mut records = self.0.records.lock().unwrap();
        let mut job = records.jobs.get(&id).context("任务不存在")?.clone();
        ensure!(
            job.direction == Direction::Upload
                && job.repo_id.is_empty()
                && !records.active.contains(&id),
            "只能为未绑定的上传任务选择仓库"
        );
        ensure!(
            !account.is_empty()
                && !repo.id.is_empty()
                && matches!(repo.kind.as_str(), "model" | "dataset"),
            "请选择有写权限的账户和仓库"
        );
        job.account = account.to_string();
        job.repo_id = repo.id.clone();
        job.repo_type = repo.kind.clone();
        job.error.clear();
        save(&records.db, &job)?;
        records.jobs.insert(id, job);
        Ok(())
    }
}
