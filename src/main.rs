#![cfg_attr(windows, windows_subsystem = "windows")]
#![recursion_limit = "256"]
mod actions;
mod address;
mod compare;
mod data;
#[cfg(test)]
mod data_tests;
mod dav;
mod drag;
mod file_clipboard;
mod i18n;
mod images;
mod index;
mod insight;
mod insight_view;
mod preview;
mod search;
mod settings;
#[cfg(windows)]
mod shell_clipboard;
mod skin;
#[cfg_attr(target_os = "linux", path = "system_linux.rs")]
mod system;
mod transfer_view;
mod tray;
#[cfg(test)]
mod ui_tests;
#[cfg(windows)]
mod update;
mod webui;
#[cfg(windows)]
const PLATFORM: &str = "Windows x64";
#[cfg(target_os = "linux")]
const PLATFORM: &str = "Linux x86_64";
mod view;
use anyhow::{Context as _, Result, bail, ensure};
use data::*;
use gpui_kit::{
    component::{
        ActiveTheme, Theme, ThemeMode, TitleBar,
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder as _,
    *,
};
use manager_integrations as integration;
use manager_transfers::{Conflict, Direction, Job, Queue, Status};
use modelscope_client::{Client, FileEntry};
use rfd::AsyncFileDialog;
use skin::Skin;
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use view::*;

type Cx<'a> = Context<'a, Manager>;
type Callback = Box<dyn FnOnce(&mut Manager, &mut Cx) -> Result<()> + Send>;
struct Form {
    action: &'static str,
    title: String,
    info: String,
    fields: Vec<(String, Entity<InputState>)>,
    password_field: Option<usize>,
    danger: bool,
}
#[derive(Clone)]
struct Hit {
    mount: Arc<Mount>,
    account: String,
    file: FileEntry,
    tag: String,
}

#[derive(Clone, Copy)]
enum HistoryRow {
    Label(&'static str),
    Snapshot(usize),
    Revision(usize),
    Commit(usize),
}

#[derive(Default)]
struct HistoryUi {
    key: String,
    requests: Vec<Task<()>>,
    needs_refresh: bool,
    snapshot_rev: String,
    bookmarks: Option<Task<()>>,
    loading_commits: bool,
    loading_refs: bool,
    master: String,
    meta: Option<modelscope_client::RepoMeta>,
    revisions: Vec<modelscope_client::RevisionInfo>,
    commits: Vec<modelscope_client::CommitInfo>,
    snapshots: Vec<insight::Snapshot>,
    rows: Vec<HistoryRow>,
    side_scroll: UniformListScrollHandle,
    browse_rev: String,
    browse_files: Arc<Vec<FileEntry>>,
    previous: Option<(String, Arc<Vec<FileEntry>>)>,
    browse_task: Option<Task<()>>,
    browse_failed: bool,
    file_scroll: UniformListScrollHandle,
    file_hits: Option<Vec<usize>>,
    filter_task: Option<Task<()>>,
}

struct Manager {
    app: PathBuf,
    data: PathBuf,
    c: Config,
    skin: Skin,
    page: i32,
    settings_tab: usize,
    settings_inputs: std::collections::HashMap<&'static str, Vec<Entity<InputState>>>,
    segments_open: bool,
    schedule_open: bool,
    seed: usize,
    dav_link: usize,
    dav_overview: dav::Overview,
    dav_selected: usize,
    history_open: HashSet<(String, String)>,
    job_selection: BTreeSet<u64>,
    jobs: Vec<Job>,
    queue: Queue,
    tray: tray::Tray,
    filter: usize,
    job: Option<u64>,
    job_sort: usize,
    job_desc: bool,
    gateway: Option<integration::Gateway>,
    drives: Vec<(char, integration::Drive)>,
    current: Option<Mount>,
    folder: String,
    files: Arc<Vec<FileEntry>>,
    visible: Vec<usize>,
    selected: BTreeSet<usize>,
    clipboard: Option<file_clipboard::Selection>,
    clipboard_busy: bool,
    anchor: usize,
    sort: usize,
    desc: bool,
    archive: Option<String>,
    archive_size: u64,
    collapsed: HashSet<String>,
    search_index: Arc<Vec<Hit>>,
    search_load: Option<Task<()>>,
    search_task: Option<Task<()>>,
    hits: Vec<usize>,
    hit_sort: usize,
    hit_desc: bool,
    locate: Option<String>,
    scroll: UniformListScrollHandle,
    editing: bool,
    address: Entity<InputState>,
    query: Entity<InputState>,
    find: Entity<InputState>,
    task_query: Entity<InputState>,
    form: Option<Form>,
    popup: Option<Point<Pixels>>,
    focus: FocusHandle,
    tx: mpsc::Sender<(bool, Result<Callback>)>,
    rx: mpsc::Receiver<(bool, Result<Callback>)>,
    pending: u32,
    status: String,
    failure: bool,
    seq: u64,
    transfer_sample: Instant,
    last_tick: i64,
    started: Instant,
    last_index: i64,
    indexing: bool,
    down: u64,
    up: u64,
    #[cfg(windows)]
    updating: Option<PathBuf>,
    gpu: Option<(u64, u64)>,
    rss: u64,
    cpu: f64,
    cpu_time: u64,
    prev_time: Instant,
    show_details: bool,
    preview: Option<PathBuf>,
    account_idx: usize,
    backup_idx: usize,
    skin_idx: usize,
    grid: bool,
    column_menu: bool,
    thumbs: std::collections::HashMap<String, PathBuf>,
    analytics: Option<insight::Analytics>,
    analytics_loading: bool,
    history: HistoryUi,
    history_query: Entity<InputState>,
    history_path: Entity<InputState>,
    compare: compare::CompareUi,
    compare_query: Entity<InputState>,
    folder_query: Entity<InputState>,
    operations: Vec<insight::OpRecord>,
    ops_loaded: bool,
    ops_loading: bool,
    pending_rename: Option<(Mount, Vec<(String, String)>)>,
    pending_restore: Option<(String, modelscope_client::Repo, String, String)>,
    pending_op: Option<i64>,
    pending_dedup: Option<Vec<insight::DedupBatch>>,
    webui: Option<webui::WebUi>,
}
impl Drop for Manager {
    fn drop(&mut self) {
        self.stop_services();
    }
}
impl Manager {
    fn new(app: PathBuf, c: Config, queue: Queue, w: &mut Window, cx: &mut Cx) -> Self {
        queue.set_comparison_runner(compare::run_queued);
        i18n::set_english(c.settings.english);
        w.set_window_title("ModelScope Manager");
        let data = data_dir(&app);
        let skin = Skin::load(&data, &c.skin);
        let (tx, rx) = mpsc::channel();
        let address = cx.new(|cx| InputState::new(w, cx));
        cx.subscribe_in(&address, w, |s, _, event: &InputEvent, w, cx| match event {
            InputEvent::PressEnter { .. } if s.editing => s.enter_address(w, cx),
            InputEvent::Blur => {
                s.editing = false;
                cx.notify()
            }
            _ => {}
        })
        .detach();
        let query = cx.new(|cx| {
            InputState::new(w, cx).placeholder(i18n::tr(
                "搜索文件、目录或标签，支持 ext:、type:、path:".into(),
            ))
        });
        let find = cx.new(|cx| InputState::new(w, cx).placeholder(i18n::tr("筛选当前目录".into())));
        let task_query = cx
            .new(|cx| InputState::new(w, cx).placeholder(i18n::tr("筛选任务、路径或仓库".into())));
        let history_query = cx.new(|cx| {
            InputState::new(w, cx).placeholder(i18n::tr("搜索快照、备注、分支、标签或提交".into()))
        });
        let history_path = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(i18n::tr("搜索版本内的文件名、路径或 SHA-256".into()))
        });
        cx.subscribe(&history_query, |s, _, e, cx| {
            if matches!(e, InputEvent::Change) {
                s.history.side_scroll = Default::default();
                s.filter_history(cx);
            }
        })
        .detach();
        cx.subscribe(&history_path, |s, _, e, cx| {
            if matches!(e, InputEvent::Change) {
                s.filter_history_files(cx);
            }
        })
        .detach();
        let compare_query = cx.new(|cx| InputState::new(w, cx).placeholder("搜索相对路径"));
        let folder_query =
            cx.new(|cx| InputState::new(w, cx).placeholder("搜索当前层的仓库或子目录"));
        cx.subscribe(&compare_query, |s, _, e, cx| {
            if matches!(e, InputEvent::Change) {
                s.filter_comparison(cx);
            }
        })
        .detach();
        cx.subscribe(&folder_query, |s, _, e, cx| {
            if matches!(e, InputEvent::Change) {
                s.filter_cloud_dirs(cx);
            }
        })
        .detach();
        cx.subscribe(&query, |s, _, e, cx| {
            if matches!(e, InputEvent::Change) {
                s.search_now(cx);
            }
        })
        .detach();
        cx.subscribe(&find, |s, _, e, cx| {
            if matches!(e, InputEvent::Change) {
                s.relist(cx);
                cx.notify()
            }
        })
        .detach();
        cx.subscribe(&task_query, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                if this.update(cx, |s, cx| s.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let jobs = queue.jobs();
        let webui = if c.settings.webui_enabled {
            webui::start(data.clone(), queue.clone(), c.settings.webui_port).ok()
        } else {
            None
        };
        let mut s = Self {
            app,
            data,
            c,
            skin,
            page: 1,
            settings_tab: 0,
            settings_inputs: Default::default(),
            segments_open: false,
            schedule_open: false,
            seed: now() as usize,
            dav_link: 0,
            dav_overview: Default::default(),
            dav_selected: 0,
            history_open: Default::default(),
            job_selection: Default::default(),
            jobs,
            queue,
            tray: tray::Tray::new(w, cx),
            filter: 0,
            job: None,
            job_sort: 0,
            job_desc: true,
            gateway: None,
            drives: vec![],
            current: None,
            folder: String::new(),
            files: Default::default(),
            visible: vec![],
            selected: Default::default(),
            clipboard: None,
            clipboard_busy: false,
            anchor: 0,
            sort: 0,
            desc: false,
            archive: None,
            archive_size: 0,
            collapsed: HashSet::new(),
            search_index: Default::default(),
            search_task: None,
            search_load: None,
            hits: vec![],
            hit_sort: 0,
            hit_desc: false,
            locate: None,
            scroll: Default::default(),
            editing: false,
            address,
            query,
            find,
            task_query,
            history_query,
            history_path,
            form: None,
            popup: None,
            focus,
            tx,
            rx,
            pending: 0,
            status: "就绪".into(),
            failure: false,
            seq: 0,
            transfer_sample: Instant::now(),
            last_tick: 0,
            started: Instant::now(),
            last_index: now(),
            indexing: false,
            down: 0,
            up: 0,
            #[cfg(windows)]
            updating: None,
            gpu: None,
            rss: 0,
            cpu: 0.,
            cpu_time: 0,
            prev_time: Instant::now(),
            show_details: false,
            preview: None,
            account_idx: 0,
            backup_idx: 0,
            skin_idx: 0,
            grid: false,
            column_menu: false,
            thumbs: Default::default(),
            analytics: None,
            analytics_loading: false,
            history: Default::default(),
            compare: Default::default(),
            compare_query,
            folder_query,
            operations: Vec::new(),
            ops_loaded: false,
            ops_loading: false,
            pending_rename: None,
            pending_restore: None,
            pending_op: None,
            pending_dedup: None,
            webui,
        };
        s.theme(cx);
        s.configure().unwrap_or_else(|e| s.error(e));
        if let Some(m) = s.c.mounts.iter().find(|x| x.key() == s.c.active).cloned() {
            s.open(m, false, cx);
        }
        if s.c.settings.dav_auto {
            s.dispatch("gateway", w, cx)
        }
        if cfg!(windows) && s.c.settings.auto_update {
            s.dispatch("update", w, cx)
        }
        s
    }
    fn theme(&self, cx: &mut Cx) {
        match self.skin.mode.as_str() {
            "dark" => Theme::change(ThemeMode::Dark, None, cx),
            "light" => Theme::change(ThemeMode::Light, None, cx),
            _ => Theme::sync_system_appearance(None, cx),
        }
        self.pal(cx).apply(cx);
    }
    fn configure(&self) -> Result<()> {
        let s = &self.c.settings;
        let [a, b, c] = s.segments;
        self.queue.set_segments(a, b, c)?;
        self.queue.set_thresholds(s.limits[0], s.limits[1])?;
        let (d, u) = limits(s);
        self.queue
            .set_limits(d.saturating_mul(1024), u.saturating_mul(1024));
        Ok(())
    }
    fn note(&mut self, s: impl Into<String>) {
        self.status = s.into();
        self.failure = false
    }
    fn error(&mut self, e: anyhow::Error) {
        self.status = format!("{e:#}");
        self.failure = true
    }
    fn save(&mut self) {
        if let Err(e) = self.c.save(&self.data) {
            self.error(e)
        }
    }
    fn work<T: Send + 'static>(
        &mut self,
        msg: &str,
        job: impl FnOnce() -> Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Cx) -> Result<()> + Send + 'static,
    ) {
        self.note(msg);
        self.pending += 1;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = job().map(|value| {
                Box::new(move |s: &mut Self, cx: &mut Cx| done(s, value, cx)) as Callback
            });
            let _ = tx.send((true, result));
        });
    }
    fn tick(&mut self, cx: &mut Cx) {
        self.poll_tray(cx);
        while let Ok((counted, r)) = self.rx.try_recv() {
            if counted {
                self.pending = self.pending.saturating_sub(1);
            }
            if let Err(e) = r.and_then(|f| f(self, cx)) {
                self.error(e)
            }
            cx.notify()
        }
        let t = now();
        if t == self.last_tick {
            return;
        }
        if self.last_tick / 60 != t / 60 {
            let _ = self.configure();
        }
        self.last_tick = t;
        if self.clipboard.as_ref().is_some_and(|c| !c.is_current()) {
            self.clipboard = None;
        }
        let old = std::mem::replace(&mut self.jobs, self.queue.jobs());
        self.sync_job_selection();
        let seconds = self.transfer_sample.elapsed().as_secs_f64().max(0.001);
        self.transfer_sample = Instant::now();
        [self.down, self.up] = self
            .queue
            .take_comparison_bytes()
            .map(|n| (n as f64 / seconds) as u64);
        let completed: HashSet<_> = old
            .iter()
            .filter(|j| j.status == Status::Completed && j.finished_at >= t - 5)
            .map(|j| j.id)
            .collect();
        let mut refresh = false;
        for j in &self.jobs {
            if j.comparison.is_none() {
                if j.direction == Direction::Download {
                    self.down += j.speed
                } else {
                    self.up += j.speed
                }
            }
            if j.finished_at >= t - 5 && j.status == Status::Completed && !completed.contains(&j.id)
            {
                if j.is_image {
                    cx.write_to_clipboard(ClipboardItem::new_string(j.direct_url()));
                    self.status = "图片已上传，直链已复制".into();
                }
                if j.direction != Direction::Download
                    && self
                        .current
                        .as_ref()
                        .is_some_and(|m| m.repo.id == j.repo_id)
                {
                    refresh = true
                }
            }
        }
        if refresh
            && self.archive.is_none()
            && self.form.is_none()
            && let Some(m) = self.current.clone()
        {
            self.load_listing(m, true)
        }
        for i in 0..self.c.backups.len() {
            let b = &self.c.backups[i];
            if b.minutes > 0 && t - b.last >= b.minutes.saturating_mul(60) {
                self.backup(i)
            }
        }
        let minutes = self.c.settings.index_mins;
        if minutes > 0 && t - self.last_index >= minutes.saturating_mul(60) && self.pending == 0 {
            self.index_all()
        }
        self.resources();
        #[cfg(windows)]
        if self.page == 0 && self.settings_tab == 5 && t % 2 == 0 {
            self.gpu = system::gpu_bytes()
        }
        cx.notify();
    }
    #[cfg(target_os = "linux")]
    fn resources(&mut self) {
        if let Some((rss, micros)) = system::usage() {
            self.rss = rss;
            if self.cpu_time > 0 {
                self.cpu = micros.saturating_sub(self.cpu_time) as f64
                    / 10_000.
                    / self.prev_time.elapsed().as_secs_f64()
                    / std::thread::available_parallelism().map_or(1, usize::from) as f64;
            }
            self.cpu_time = micros;
            self.prev_time = Instant::now();
            if self.c.settings.auto_trim
                && self.rss > self.c.settings.threshold.max(128).saturating_mul(1048576)
                && self.pending == 0
                && self.down + self.up == 0
                && self.last_tick % 60 == 0
            {
                system::trim();
            }
        }
    }
    #[cfg(windows)]
    fn resources(&mut self) {
        use windows_sys::Win32::{
            Foundation::FILETIME,
            System::{ProcessStatus::*, Threading::*},
        };
        unsafe {
            let handle = GetCurrentProcess();
            let mut stats = PROCESS_MEMORY_COUNTERS::default();
            if K32GetProcessMemoryInfo(
                handle,
                &mut stats,
                size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ) != 0
            {
                self.rss = stats.WorkingSetSize as u64;
                if self.c.settings.auto_trim
                    && self.rss > self.c.settings.threshold.max(128).saturating_mul(1048576)
                    && self.pending == 0
                    && self.down + self.up == 0
                    && self.last_tick % 60 == 0
                {
                    K32EmptyWorkingSet(handle);
                }
            }
            let [mut a, mut b, mut k, mut u] = [FILETIME::default(); 4];
            if GetProcessTimes(handle, &mut a, &mut b, &mut k, &mut u) != 0 {
                let val = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) + t.dwLowDateTime as u64;
                let total = val(k) + val(u);
                if self.cpu_time > 0 {
                    self.cpu = (total - self.cpu_time) as f64
                        / 100000.
                        / self.prev_time.elapsed().as_secs_f64()
                        / std::thread::available_parallelism().map_or(1, usize::from) as f64;
                }
                self.cpu_time = total;
                self.prev_time = Instant::now();
            }
        }
    }
    fn go(&mut self, p: i32) {
        if p == 3 && self.page != 3 {
            self.filter = 0;
        }
        if self.page == 2 {
            self.search_task = None;
            self.search_load = None;
            self.hits.clear();
            self.search_index = Default::default();
        }
        self.column_menu = false;
        self.editing = false;
        if self.page == 9 {
            self.compare.dismiss();
        }
        if p == 9
            && self.compare.ends[1].is_none()
            && self.archive.is_none()
            && let Some(m) = self.current.clone()
        {
            self.compare.ends[1] = Some(compare::Location::Cloud(m, self.folder.clone()));
        }
        self.page = p;
        if p == 7 && self.analytics.is_none() {
            self.refresh_analytics();
        }
        self.seed = self.seed.wrapping_add(31);
        self.popup = None;
        self.form = None;
    }
    fn open(&mut self, m: Mount, reload: bool, cx: &mut Cx) {
        self.go(1);
        self.locate = None;
        let same = self.current.as_ref().is_some_and(|x| x.key() == m.key());
        if !same {
            self.folder = m.root.clone();
            self.files = Default::default();
        }
        self.archive = None;
        self.current = Some(m.clone());
        self.c.active = m.key();
        self.save();
        self.relist(cx);
        self.load_listing(m, reload);
    }
    fn load_listing(&mut self, m: Mount, reload: bool) {
        self.load_listing_after(m, reload, None)
    }
    fn load_listing_after(&mut self, m: Mount, reload: bool, summary: Option<(String, bool)>) {
        if reload && self.history.key == m.key() {
            self.history.needs_refresh = true;
        }
        self.seq += 1;
        let seq = self.seq;
        let indexed = summary.is_some();
        let data = self.data.clone();
        let account = self.c.accounts.iter().find(|a| a.id == m.account).cloned();
        self.work(
            "正在读取仓库…",
            move || {
                if !reload {
                    let mut v = cache(&data, &m, None)?;
                    if indexed || !v.is_empty() {
                        tree(&mut v, &m.root);
                        return Ok((v, true));
                    }
                }
                let client = if m.public() {
                    Client::public()
                } else {
                    account.context("缺少账户")?.client()?
                };
                let mut v = index::reload(&data, &m, &client)?;
                tree(&mut v, &m.root);
                Ok((v, false))
            },
            move |s, (v, cached), cx| {
                if seq == s.seq {
                    let missing_dates = cached
                        && v.iter().any(|e| !e.is_dir)
                        && !v
                            .iter()
                            .any(|e| !e.is_dir && commit_time(&e.last_modified).is_some());
                    let selected: HashSet<_> = s
                        .selected
                        .iter()
                        .filter_map(|i| s.files.get(*i).map(|entry| entry.path.clone()))
                        .collect();
                    s.files = Arc::new(v);
                    s.relist(cx);
                    if !selected.is_empty() {
                        s.selected.extend(
                            s.visible
                                .iter()
                                .copied()
                                .filter(|&i| selected.contains(&s.files[i].path)),
                        );
                    }
                    if let Some(path) = s.locate.take()
                        && let Some(pos) = s.visible.iter().position(|i| s.files[*i].path == path)
                    {
                        s.selected.insert(s.visible[pos]);
                        s.anchor = pos;
                        s.scroll.scroll_to_item(pos, ScrollStrategy::Center);
                    }
                    if s.grid {
                        s.load_thumbs()?;
                    }
                    if let Some((message, failed)) = summary {
                        s.note(message);
                        s.failure = failed;
                        return Ok(());
                    }
                    s.note(format!(
                        "{} · 共 {} 项",
                        if cached {
                            "已载入本地索引"
                        } else {
                            "已同步"
                        },
                        s.files.len()
                    ));
                    if missing_dates && let Some(m) = s.current.clone() {
                        s.load_listing(m, true);
                    } else if !cached && s.page == 2 {
                        s.load_search(cx);
                    }
                }
                Ok(())
            },
        )
    }
    fn reload(&mut self, cx: &mut Cx) {
        if let Some(m) = self.current.clone() {
            self.open(m, true, cx)
        }
    }
    fn relist(&mut self, cx: &App) {
        self.selected.clear();
        self.anchor = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        let query = self.find.read(cx).value().to_lowercase();
        self.visible = self
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                parent(&f.path) == self.folder
                    && (query.is_empty() || basename(&f.path).to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect();
        let files = &self.files;
        // All visible entries share a parent. Fold each name once per listing.
        if self.sort == 0 {
            let name = |i: usize| basename(&files[i].path).to_lowercase();
            if self.desc {
                self.visible
                    .sort_by_cached_key(|&i| (!files[i].is_dir, std::cmp::Reverse(name(i))));
            } else {
                self.visible
                    .sort_by_cached_key(|&i| (!files[i].is_dir, name(i)));
            }
            return;
        }
        self.visible.sort_by(|&a, &b| {
            let (a, b) = (&files[a], &files[b]);
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                let cmp = match self.sort {
                    1 => a.size.cmp(&b.size),
                    2 => a.last_modified.cmp(&b.last_modified),
                    3 => a.lfs.cmp(&b.lfs),
                    4 => a.sha256.cmp(&b.sha256),
                    5 => a.blob_id.cmp(&b.blob_id),
                    6 => file_type(a).cmp(file_type(b)),
                    _ => unreachable!(),
                };
                if self.desc { cmp.reverse() } else { cmp }
            })
        })
    }
    fn index_all(&mut self) {
        if self.indexing {
            return;
        }
        self.indexing = true;
        self.last_index = now();
        let c = self.c.clone();
        let data = self.data.clone();
        let tx = self.tx.clone();
        self.work(
            "正在更新全部仓库索引…",
            move || {
                Ok(index::run(&data, &c, |i, total, n, count| {
                    let text = if count == 0 {
                        format!("更新索引 · 已处理 {i}/{total} 个仓库")
                    } else if n == count {
                        format!("更新索引 · 仓库 {i}/{total} · {n} 项，正在核对提交时间…")
                    } else {
                        format!("更新索引 · 仓库 {i}/{total} · 已读取 {n}/{count} 项")
                    };
                    let _ = tx.send((
                        false,
                        Ok(Box::new(move |s, _| {
                            s.note(text);
                            Ok(())
                        })),
                    ));
                }))
            },
            |s, report, cx| {
                s.indexing = false;
                s.last_index = now();
                let failed = !report.failures.is_empty();
                let mut message = format!(
                    "索引完成 · 更新 {}，未变化 {} · {} 项 · {:.1} 秒",
                    report.updated, report.reused, report.entries, report.seconds
                );
                if failed {
                    let errors = report
                        .failures
                        .iter()
                        .map(|(mount, reason)| {
                            let scope = if mount.public() { "公共" } else { "账户" };
                            format!("{scope} {}：{reason}", mount.repo.id)
                        })
                        .collect::<Vec<_>>()
                        .join("，");
                    message = format!(
                        "{} 个仓库失败，保留原索引 · {errors} · {message}",
                        report.failures.len()
                    );
                }
                if report.missing > 0 {
                    message.push_str(&format!(
                        " · {} 项暂无提交时间，按 F5 可补查当前仓库",
                        report.missing
                    ));
                }
                if s.page == 2 {
                    s.load_search(cx);
                }
                if report.updated > 0
                    && s.archive.is_none()
                    && let Some(m) = s.current.clone()
                    && !report.failures.iter().any(|(failed, _)| {
                        failed.account == m.account
                            && failed.repo.kind == m.repo.kind
                            && failed.repo.id == m.repo.id
                    })
                {
                    s.load_listing_after(m, false, Some((message, failed)));
                    return Ok(());
                }
                s.note(message);
                s.failure = failed;
                Ok(())
            },
        )
    }
    fn backup(&mut self, i: usize) {
        self.c.backups[i].last = now();
        self.save();
        let q = self.queue.clone();
        let b = self.c.backups[i].clone();
        self.work(
            "正在扫描备份目录…",
            move || {
                q.backup(
                    &b.target.account,
                    &b.target.repo.kind,
                    &b.target.repo.id,
                    &b.folder,
                    &b.local,
                    b.incremental,
                )
            },
            |s, j, _| {
                s.note(format!("已加入 {} 个备份文件", j.len()));
                Ok(())
            },
        )
    }
}
fn limits(settings: &Settings) -> (u64, u64) {
    let t = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    settings.limits_at(t.hour() as u16 * 60 + t.minute() as u16)
}
fn run() -> Result<()> {
    let mut app = std::env::current_exe()?.parent().unwrap().to_path_buf();
    if !app.join("embedded-tools").exists()
        && app
            .parent()
            .and_then(Path::parent)
            .is_some_and(|p| p.join("Cargo.toml").is_file())
    {
        app = app.parent().unwrap().parent().unwrap().into()
    }
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let background = cfg!(windows) && args.iter().any(|arg| arg == "--background");
    if args.first().is_some_and(|a| a == "upload") {
        return images::cli(&app, args[1..].to_vec());
    }
    let data = data_dir(&app);
    let c = Config::load(&data)?;
    let queue = Queue::open(&data, aria_path(&app), {
        let data = data.clone();
        move |id| Config::load(&data)?.client(id)
    })?;
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let opts = WindowOptions {
                show: !background,
                focus: !background,
                window_bounds: Some(WindowBounds::centered(
                    None,
                    cx.primary_display()
                        .map(|d| {
                            let b = d.visible_bounds().size;
                            size(
                                px(1240.).min(b.width - px(48.)),
                                px(800.).min(b.height - px(32.)),
                            )
                        })
                        .unwrap_or(size(px(1150.), px(720.))),
                    cx,
                )),
                window_min_size: Some(size(px(970.), px(610.))),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(opts, cx, move |w, cx| {
                cx.new(move |cx| {
                    let manager = Manager::new(app, c, queue, w, cx);
                    #[cfg(windows)]
                    if background {
                        let mut manager = manager;
                        manager.tray.start_background(w);
                        return manager;
                    }
                    manager
                })
            })
            .detach_and_log_err(cx);
            if !background {
                cx.activate(true)
            }
        });
    Ok(())
}
fn main() {
    #[cfg(target_os = "linux")]
    if std::env::var_os("VK_ICD_FILENAMES").is_none()
        && std::env::var_os("VK_DRIVER_FILES").is_none()
        && fs::read_to_string("/proc/sys/kernel/osrelease")
            .is_ok_and(|v| v.trim().ends_with("-Microsoft"))
    {
        // Legacy WSL1 advertises Vulkan but cannot present its frames to X11.
        // Select wgpu's GL backend before any worker threads or libraries start.
        unsafe { std::env::set_var("VK_ICD_FILENAMES", "/dev/null") };
    }
    if let Err(e) = run() {
        eprintln!("{e:#}");
        if std::env::args().len() == 1 {
            rfd::MessageDialog::new()
                .set_title("ModelScope Manager")
                .set_description(format!("{e:#}"))
                .set_level(rfd::MessageLevel::Error)
                .show();
        }
        std::process::exit(1)
    }
}
