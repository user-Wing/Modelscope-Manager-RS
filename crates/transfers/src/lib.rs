//! 持久化传输队列。凭据仅在工作线程启动时按账户标识查询。
mod aria;
mod avif;
pub use avif::AvifOptions;
mod folders;
mod legacy;
pub use folders::is_image_path;
#[cfg(target_os = "linux")]
mod secret;
mod task;
#[cfg(target_os = "linux")]
pub use secret::{linux_data_dir, linux_secret};
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use modelscope_client::Client;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use url::Url;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Direction {
    Download,
    Upload,
    Import,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Download,
    Verify,
    Upload,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Status {
    Queued,
    Running,
    Verifying,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl Status {
    pub fn finished(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Conflict {
    #[default]
    Resume,
    Overwrite,
    Skip,
}

/// 仅记录任务开始时的设置与实际采样值，不保存认证信息或下载地址。
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct RunStats {
    pub started_at: i64,
    pub segments: u32,
    pub download_limit: u64,
    pub upload_limit: u64,
    pub peak_speed: u64,
    pub transferred: u64,
    elapsed_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: u64,
    pub direction: Direction,
    pub status: Status,
    pub account: String,
    pub repo_type: String,
    pub repo_id: String,
    pub remote: String,
    pub local: PathBuf,
    pub total: u64,
    pub completed: u64,
    #[serde(skip)]
    pub speed: u64,
    pub sha256: String,
    pub error: String,
    pub created_at: i64,
    pub finished_at: i64,
    #[serde(default)]
    pub stats: Option<RunStats>,
    #[serde(skip)]
    active_since: Option<Instant>,
    pub is_image: bool,
    pub conflict: Conflict,
    /// Branch, tag, or commit to download from. Uploads always target master.
    #[serde(default = "default_revision")]
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<Arc<str>>,
    /// Unique selection ID and parent relative to the original selection base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<(String, String)>,
    import_source: Vec<u8>,
    backup_key: Option<(String, u64)>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn default_revision() -> String {
    "master".into()
}

impl Job {
    pub fn download(
        account: &str,
        repo_type: &str,
        repo_id: &str,
        remote: &str,
        local: impl Into<PathBuf>,
        total: u64,
        sha256: &str,
    ) -> Self {
        Self {
            id: 0,
            direction: Direction::Download,
            status: Status::Queued,
            account: account.into(),
            repo_type: repo_type.into(),
            repo_id: repo_id.into(),
            remote: remote.into(),
            local: local.into(),
            total,
            completed: 0,
            speed: 0,
            sha256: sha256.into(),
            error: String::new(),
            created_at: now(),
            finished_at: 0,
            stats: None,
            active_since: None,
            is_image: false,
            conflict: Conflict::Resume,
            revision: default_revision(),
            comparison: None,
            folder: None,
            import_source: Vec::new(),
            backup_key: None,
        }
    }

    /// Pin a download job to an older commit, branch, or tag.
    pub fn with_revision(mut self, revision: &str) -> Self {
        self.revision = revision.to_owned();
        self
    }
    pub fn upload(
        account: &str,
        repo_type: &str,
        repo_id: &str,
        remote: &str,
        local: impl Into<PathBuf>,
    ) -> Self {
        let mut job = Self::download(account, repo_type, repo_id, remote, local, 0, "");
        job.direction = Direction::Upload;
        job.total = job.local.metadata().map(|m| m.len()).unwrap_or_default();
        job
    }
    pub fn import_url(
        account: &str,
        repo_type: &str,
        repo_id: &str,
        remote: &str,
        url: &str,
    ) -> Result<Self> {
        let url = Url::parse(url)?;
        ensure!(
            matches!(url.scheme(), "https" | "http")
                && url.username().is_empty()
                && url.password().is_none(),
            "需要不含用户信息的 HTTP(S) 链接"
        );
        let mut job = Self::download(account, repo_type, repo_id, remote, PathBuf::new(), 0, "");
        job.direction = Direction::Import;
        job.import_source = task::protect_url(url.as_str().as_bytes(), false)?;
        Ok(job)
    }
    pub fn direct_url(&self) -> String {
        let kind = if self.repo_type == "dataset" {
            "datasets"
        } else {
            "models"
        };
        let mut url = Url::parse("https://modelscope.cn").unwrap();
        url.path_segments_mut()
            .unwrap()
            .push(kind)
            .extend(self.repo_id.split('/'))
            .extend(["resolve", self.revision.as_str()])
            .extend(self.remote.trim_matches('/').split('/'));
        url.to_string()
    }

    pub fn elapsed_ms(&self) -> Option<u64> {
        let elapsed = self.stats?.elapsed_ms;
        Some(
            elapsed
                + self
                    .active_since
                    .map_or(0, |t| t.elapsed().as_millis() as u64),
        )
    }

    pub fn average_speed(&self) -> Option<u64> {
        let bytes = self.stats?.transferred;
        let ms = self.elapsed_ms()?;
        (ms > 0 && bytes > 0).then(|| ((u128::from(bytes) * 1000) / u128::from(ms)) as u64)
    }

    fn stop_clock(&mut self) {
        if let (Some(stats), Some(begin)) = (&mut self.stats, self.active_since.take()) {
            stats.elapsed_ms += begin.elapsed().as_millis() as u64;
        }
    }
}

struct Records {
    db: Connection,
    jobs: BTreeMap<u64, Job>,
    active: HashSet<u64>,
    stopped: bool,
    version: i64,
}

impl Records {
    // Typora 用单独进程上传。只在其他连接提交后读取新增的已结束任务，
    // 不接管其他进程的在途任务，也不覆盖本进程尚未写盘的字节进度。
    fn sync_history(&mut self) -> Result<()> {
        let version = self
            .db
            .query_row("PRAGMA data_version", [], |row| row.get(0))?;
        if self.version == version {
            return Ok(());
        }
        let mut stmt = self.db.prepare("SELECT id, payload FROM jobs")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id = row.get::<_, u64>(0)?;
            if self.jobs.contains_key(&id) {
                continue;
            }
            let job: Job = serde_json::from_str(&row.get::<_, String>(1)?)?;
            if job.status.finished() {
                self.jobs.insert(id, job);
            }
        }
        self.version = version;
        Ok(())
    }
}

fn save(db: &Connection, job: &Job) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO jobs(id, payload) VALUES (?1, ?2)",
        params![job.id, serde_json::to_string(job)?],
    )?;
    Ok(())
}

type Provider = dyn Fn(&str) -> Result<Client> + Send + Sync;
type ComparisonRunner = fn(&Path, &str, Meter) -> Result<()>;

/// A comparison batch shares queue controls and rate limits with regular jobs.
#[derive(Clone)]
pub struct Meter {
    queue: Queue,
    id: u64,
    phase: Phase,
    total: u64,
    done: u64,
    sampled: u64,
    since: Instant,
}

impl Meter {
    pub fn download_side(&self) -> Self {
        Self {
            phase: Phase::Download,
            ..self.clone()
        }
    }

    pub fn wait(&self) -> Result<()> {
        self.queue.wait(self.id)
    }

    pub fn advance(&mut self, bytes: u64) -> Result<()> {
        let q = &self.queue;
        q.wait(self.id)?;
        let limit = if self.phase == Phase::Upload {
            &q.0.upload_limit
        } else {
            &q.0.download_limit
        };
        self.done += bytes;
        let delta = self.done - self.sampled;
        loop {
            let rate = limit.load(Ordering::Relaxed);
            if rate == 0 || self.since.elapsed().as_secs_f64() * rate as f64 >= delta as f64 {
                break;
            }
            thread::sleep(Duration::from_millis(25));
            q.wait(self.id)?;
        }
        if bytes > 0 {
            q.0.comparison_bytes[usize::from(self.phase == Phase::Upload)]
                .fetch_add(bytes, Ordering::Relaxed);
        }
        let elapsed = self.since.elapsed().as_secs_f64();
        if elapsed >= 0.25 || bytes == 0 && delta > 0 {
            q.progress(
                self.id,
                self.phase,
                self.done.min(self.total),
                self.total,
                (delta as f64 / elapsed.max(0.001)) as u64,
            );
            self.since = Instant::now();
            self.sampled = self.done;
        }
        Ok(())
    }
}

struct Engine {
    comparison_bytes: [AtomicU64; 2],
    comparison: std::sync::OnceLock<ComparisonRunner>,
    data: PathBuf,
    exe: PathBuf,
    client: Box<Provider>,
    records: Mutex<Records>,
    aria: Mutex<Option<Arc<aria::Aria>>>,
    download_limit: AtomicU64,
    upload_limit: AtomicU64,
    segments: Mutex<[u32; 3]>,
    thresholds: Mutex<[u32; 2]>,
}

#[derive(Clone)]
pub struct Queue(Arc<Engine>);

impl Queue {
    pub fn open(
        data_dir: impl AsRef<Path>,
        aria2_exe: impl AsRef<Path>,
        client: impl Fn(&str) -> Result<Client> + Send + Sync + 'static,
    ) -> Result<Self> {
        fs::create_dir_all(data_dir.as_ref())?;
        let data = std::path::absolute(data_dir)?;
        let db = Connection::open(data.join("transfers.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS jobs(id INTEGER PRIMARY KEY AUTOINCREMENT, payload TEXT NOT NULL);")?;
        let version = db.query_row("PRAGMA data_version", [], |row| row.get(0))?;
        let mut jobs = BTreeMap::new();
        {
            let mut stmt = db.prepare("SELECT payload FROM jobs ORDER BY id")?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                let mut job: Job = serde_json::from_str(&row?)?;
                if !job.status.finished() {
                    job.status = Status::Paused;
                }
                jobs.insert(job.id, job);
            }
        }
        Ok(Self(Arc::new(Engine {
            data,
            exe: std::path::absolute(aria2_exe)?,
            comparison_bytes: Default::default(),
            comparison: Default::default(),
            client: Box::new(client),
            records: Mutex::new(Records {
                db,
                jobs,
                active: HashSet::new(),
                stopped: false,
                version,
            }),
            aria: Mutex::new(None),
            download_limit: AtomicU64::new(0),
            upload_limit: AtomicU64::new(0),
            segments: Mutex::new([1, 32, 64]),
            thresholds: Mutex::new([1, 100]),
        })))
    }

    pub fn take_comparison_bytes(&self) -> [u64; 2] {
        self.0
            .comparison_bytes
            .each_ref()
            .map(|n| n.swap(0, Ordering::Relaxed))
    }

    pub fn set_comparison_runner(&self, runner: ComparisonRunner) {
        let _ = self.0.comparison.set(runner);
    }

    fn execute(&self, job: &Job) -> Result<()> {
        let Some(payload) = &job.comparison else {
            return task::run(self, job);
        };
        let runner = self.0.comparison.get().context("当前进程不支持目录比较")?;
        runner(
            &self.0.data,
            payload,
            Meter {
                queue: self.clone(),
                id: job.id,
                total: job.total,
                done: 0,
                sampled: 0,
                since: Instant::now(),
                phase: if job.direction == Direction::Download {
                    Phase::Download
                } else {
                    Phase::Upload
                },
            },
        )
    }

    pub fn jobs(&self) -> Vec<Job> {
        let mut records = self.0.records.lock().unwrap();
        let _ = records.sync_history();
        records.jobs.values().rev().cloned().collect()
    }

    pub fn enqueue(&self, job: Job) -> Result<u64> {
        Ok(self.enqueue_many(vec![job])?[0])
    }

    /// 重新加入队列时分配新编号，原任务和它的错误、统计数据留在历史中。
    pub fn retry(&self, id: u64) -> Result<u64> {
        let mut job = self.job(id).context("任务不存在")?;
        ensure!(
            matches!(job.status, Status::Failed | Status::Cancelled),
            "任务无需恢复"
        );
        ensure!(!job.repo_id.is_empty(), "请先为旧版任务确认账户和目标仓库");
        if job.direction == Direction::Import {
            job.total = 0;
        }
        self.enqueue(job)
    }

    pub fn enqueue_many(&self, jobs: Vec<Job>) -> Result<Vec<u64>> {
        self.insert_jobs(jobs, false)
    }

    /// Record files already committed in a shared small-file upload.
    pub fn record_uploads(&self, jobs: Vec<Job>) -> Result<()> {
        ensure!(
            jobs.iter().all(|j| j.direction == Direction::Upload),
            "需要上传记录"
        );
        self.insert_jobs(jobs, true).map(|_| ())
    }

    fn insert_jobs(&self, mut jobs: Vec<Job>, committed: bool) -> Result<Vec<u64>> {
        for job in &mut jobs {
            ensure!(
                !job.remote.is_empty()
                    && !job
                        .remote
                        .split(['/', '\\'])
                        .any(|p| matches!(p, "." | "..")),
                "远端路径无效"
            );
            if job.direction != Direction::Import && !job.local.as_os_str().is_empty() {
                job.local = std::path::absolute(&job.local)?;
            }
            if !committed && job.direction == Direction::Upload && job.comparison.is_none() {
                ensure!(job.local.is_file(), "上传的文件不存在");
                job.total = job.local.metadata()?.len();
            }
        }
        let mut r = self.0.records.lock().unwrap();
        ensure!(!r.stopped, "传输队列已关闭");
        let tx = r.db.transaction()?;
        for job in &mut jobs {
            tx.execute("INSERT INTO jobs(payload) VALUES ('')", [])?;
            job.id = tx.last_insert_rowid() as u64;
            if job.direction == Direction::Import {
                let ext = Path::new(&job.remote)
                    .extension()
                    .and_then(|s| s.to_str())
                    .filter(|s| s.chars().all(|ch| ch.is_ascii_alphanumeric()))
                    .unwrap_or("bin");
                job.local = self
                    .0
                    .data
                    .join("imports")
                    .join(format!("{}.{}", job.id, ext));
            }
            job.created_at = now();
            job.status = Status::Queued;
            job.finished_at = 0;
            job.completed = 0;
            job.stats = None;
            job.active_since = None;
            job.error.clear();
            job.speed = 0;
            if committed {
                job.status = Status::Completed;
                job.finished_at = job.created_at;
                job.completed = job.total;
            }
            save(&tx, job)?;
        }
        tx.commit()?;
        let ids = jobs
            .into_iter()
            .map(|j| {
                let id = j.id;
                r.jobs.insert(id, j);
                id
            })
            .collect();
        drop(r);
        self.dispatch();
        Ok(ids)
    }

    pub fn set_limits(&self, download_bps: u64, upload_bps: u64) {
        self.0.download_limit.store(download_bps, Ordering::Relaxed);
        self.0.upload_limit.store(upload_bps, Ordering::Relaxed);
    }

    pub fn set_segments(&self, small: u32, medium: u32, large: u32) -> Result<()> {
        let segments = [small, medium, large];
        ensure!(
            segments.iter().all(|v| (1..=128).contains(v)),
            "连接数应在 1 到 128 之间"
        );
        *self.0.segments.lock().unwrap() = segments;
        Ok(())
    }

    pub fn set_thresholds(&self, small_mib: u32, large_mib: u32) -> Result<()> {
        ensure!(
            small_mib > 0 && large_mib > small_mib,
            "大文件阈值必须高于小文件阈值，且均大于零"
        );
        *self.0.thresholds.lock().unwrap() = [small_mib, large_mib];
        Ok(())
    }

    fn segments(&self, total: u64) -> u32 {
        let [small, large] = *self.0.thresholds.lock().unwrap();
        let index = if total <= u64::from(small) * 1048576 {
            0
        } else if total >= u64::from(large) * 1048576 {
            2
        } else {
            1
        };
        self.0.segments.lock().unwrap()[index]
    }

    pub fn job(&self, id: u64) -> Option<Job> {
        self.0.records.lock().unwrap().jobs.get(&id).cloned()
    }

    fn change(&self, id: u64, action: Status) -> Result<()> {
        let mut r = self.0.records.lock().unwrap();
        ensure!(!r.stopped, "传输队列已关闭");
        let mut job = r.jobs.get(&id).context("任务不存在")?.clone();
        match action {
            Status::Queued => {
                ensure!(!job.repo_id.is_empty(), "请先为旧版任务确认账户和目标仓库");
                ensure!(
                    matches!(
                        job.status,
                        Status::Paused | Status::Failed | Status::Cancelled
                    ),
                    "任务无需恢复"
                );
                if r.active.contains(&id) {
                    ensure!(job.status == Status::Paused, "任务正在结束");
                    job.status = Status::Running;
                    job.active_since = Some(Instant::now());
                } else {
                    job.status = Status::Queued;
                }
                job.finished_at = 0;
                job.error.clear();
            }
            Status::Paused | Status::Cancelled => {
                ensure!(!job.status.finished(), "任务已结束");
                job.stop_clock();
                job.status = action;
                if action == Status::Cancelled {
                    job.finished_at = now();
                }
            }
            _ => unreachable!(),
        }
        job.speed = 0;
        save(&r.db, &job)?;
        r.jobs.insert(id, job);
        drop(r);
        self.dispatch();
        Ok(())
    }

    pub fn pause(&self, id: u64) -> Result<()> {
        self.change(id, Status::Paused)
    }
    pub fn resume(&self, id: u64) -> Result<()> {
        self.change(id, Status::Queued)
    }
    pub fn cancel(&self, id: u64) -> Result<()> {
        self.change(id, Status::Cancelled)
    }

    pub fn remove(&self, id: u64) -> Result<()> {
        let mut r = self.0.records.lock().unwrap();
        ensure!(!r.active.contains(&id), "请先取消任务并等待结束");
        r.db.execute("DELETE FROM jobs WHERE id=?1", [id])?;
        r.jobs.remove(&id);
        Ok(())
    }

    pub fn shutdown(&self) {
        let mut r = self.0.records.lock().unwrap();
        r.stopped = true;
        let Records { jobs, db, .. } = &mut *r;
        for j in jobs
            .values_mut()
            .filter(|j| !j.status.finished() && j.status != Status::Paused)
        {
            j.stop_clock();
            j.status = Status::Paused;
            j.speed = 0;
            let _ = save(db, j);
        }
    }

    fn dispatch(&self) {
        let mut r = self.0.records.lock().unwrap();
        if r.stopped {
            return;
        }
        // 共享同一个 aria2 进程，串行提交上传，避免同分支提交竞争。
        loop {
            let downloading = r
                .active
                .iter()
                .filter(|id| r.jobs[id].direction == Direction::Download)
                .count();
            let uploading = r.active.len() > downloading;
            let Some(id) = r
                .jobs
                .values()
                .find(|job| {
                    if job.status != Status::Queued {
                        return false;
                    }
                    if job.direction != Direction::Download {
                        return !uploading;
                    }
                    downloading < 3 && !r.active.iter().any(|id| r.jobs[id].local == job.local)
                })
                .map(|job| job.id)
            else {
                break;
            };
            r.active.insert(id);
            let job = r.jobs.get_mut(&id).unwrap();
            job.status = Status::Running;
            job.active_since = Some(Instant::now());
            job.stats.get_or_insert_with(|| RunStats {
                started_at: now(),
                segments: self.segments(job.total),
                download_limit: self.0.download_limit.load(Ordering::Relaxed),
                upload_limit: self.0.upload_limit.load(Ordering::Relaxed),
                ..Default::default()
            });
            let job = job.clone();
            let q = self.clone();
            thread::spawn(move || {
                let result = q.execute(&job);
                q.finish(job.id, result);
            });
        }
    }

    fn finish(&self, id: u64, result: Result<()>) {
        let mut r = self.0.records.lock().unwrap();
        r.active.remove(&id);
        let stopped = r.stopped;
        let Records { jobs, db, .. } = &mut *r;
        let job = jobs.get_mut(&id).unwrap();
        job.stop_clock();
        job.speed = 0;
        if job.status != Status::Cancelled && !(stopped && result.is_err()) {
            job.finished_at = now();
            match result {
                Ok(()) => {
                    job.status = Status::Completed;
                    job.completed = job.total;
                }
                Err(err) => {
                    job.status = Status::Failed;
                    job.error = err.to_string();
                }
            }
        }
        if let Err(error) = save(db, job) {
            job.error = format!("无法保存历史记录，{error}");
        }
        drop(r);
        self.dispatch();
    }

    fn status(&self, id: u64) -> Result<Status> {
        let r = self.0.records.lock().unwrap();
        let status = r.jobs[&id].status;
        if r.stopped || status == Status::Cancelled {
            bail!("传输已中断");
        }
        Ok(status)
    }

    fn wait(&self, id: u64) -> Result<()> {
        while self.status(id)? == Status::Paused {
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    fn progress(&self, id: u64, phase: Phase, completed: u64, total: u64, speed: u64) {
        let mut r = self.0.records.lock().unwrap();
        let job = r.jobs.get_mut(&id).unwrap();
        if matches!(job.status, Status::Running | Status::Verifying) {
            if phase != Phase::Verify
                && let Some(stats) = &mut job.stats
            {
                // 按各阶段的最高有效进度统计，不重复计入重传和本地校验。
                let downloaded = if job.direction == Direction::Import && phase == Phase::Upload {
                    total
                } else {
                    0
                };
                stats.transferred = stats.transferred.max(downloaded.saturating_add(completed));
                stats.peak_speed = stats.peak_speed.max(speed);
            }
            job.status = if phase == Phase::Verify {
                Status::Verifying
            } else {
                Status::Running
            };
            job.completed = completed;
            job.total = total;
            job.speed = speed;
        }
    }
}
