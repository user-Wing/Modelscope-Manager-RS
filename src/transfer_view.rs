use super::*;
use crate::i18n::tr;

enum HistoryRow {
    File(usize, usize),
    Folder {
        key: (String, String),
        depth: usize,
        count: usize,
        size: u64,
        first: usize,
    },
}

fn history_rows(
    jobs: &[Job],
    indices: Vec<usize>,
    open: &HashSet<(String, String)>,
) -> Vec<HistoryRow> {
    let mut folders = std::collections::HashMap::new();
    let mut rows = Vec::new();
    let mut children = vec![Vec::new()];
    'file: for i in indices {
        let mut parent = 0;
        let mut depth = 0;
        if let Some((group, dir)) = &jobs[i].folder {
            for end in dir.match_indices('/').map(|(i, _)| i).chain([dir.len()]) {
                let key = (group.clone(), dir[..end].to_owned());
                let index = *folders.entry(key.clone()).or_insert_with(|| {
                    let index = rows.len();
                    children[parent].push(index);
                    children.push(Vec::new());
                    rows.push(HistoryRow::Folder {
                        key: key.clone(),
                        depth,
                        count: 0,
                        size: 0,
                        first: i,
                    });
                    index
                });
                if let HistoryRow::Folder { count, size, .. } = &mut rows[index] {
                    *count += 1;
                    *size += jobs[i].total;
                }
                if !open.contains(&key) {
                    continue 'file;
                }
                parent = index + 1;
                depth += 1;
            }
        }
        children[parent].push(rows.len());
        rows.push(HistoryRow::File(i, depth));
        children.push(Vec::new());
    }
    let mut nodes: Vec<_> = rows.into_iter().map(Some).collect();
    let mut stack = children[0].iter().rev().copied().collect::<Vec<_>>();
    let mut result = Vec::with_capacity(nodes.len());
    while let Some(i) = stack.pop() {
        result.push(nodes[i].take().unwrap());
        stack.extend(children[i + 1].iter().rev().copied());
    }
    result
}

fn state(job: &Job) -> &'static str {
    match job.status {
        Status::Queued => "等待中",
        Status::Paused => "已暂停",
        Status::Verifying => "校验中",
        Status::Failed => "失败",
        Status::Cancelled => "已取消",
        Status::Completed => "已完成",
        Status::Running => match job.direction {
            Direction::Upload => "上传中",
            Direction::Download => "下载中",
            Direction::Import => "导入中",
        },
    }
}

fn ratio(job: &Job) -> f32 {
    if job.status == Status::Completed {
        1.
    } else if job.total == 0 {
        0.
    } else {
        (job.completed as f32 / job.total as f32).min(1.)
    }
}

fn elapsed(seconds: u64) -> String {
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

fn eta(job: &Job) -> u64 {
    if job.speed == 0 || job.total == 0 {
        u64::MAX
    } else {
        job.total.saturating_sub(job.completed).div_ceil(job.speed)
    }
}

fn date_time(timestamp: i64) -> String {
    if timestamp <= 0 {
        return "—".into();
    }
    let Ok(t) = time::OffsetDateTime::from_unix_timestamp(timestamp) else {
        return "—".into();
    };
    let t = t.to_offset(time::UtcOffset::local_offset_at(t).unwrap_or(time::UtcOffset::UTC));
    format!(
        "{:02}-{:02} {:02}:{:02}",
        t.month() as u8,
        t.day(),
        t.hour(),
        t.minute()
    )
}

fn in_filter(j: &Job, filter: usize) -> bool {
    let current = !j.status.finished();
    match filter {
        0 => current,
        1 => current && j.direction == Direction::Download,
        2 => current && j.direction != Direction::Download,
        3 => j.status == Status::Paused,
        4 => !current,
        5 => j.status == Status::Failed,
        _ => true,
    }
}

fn duration_ms(j: &Job) -> Option<u64> {
    j.elapsed_ms().or_else(|| {
        (j.created_at > 0 && j.finished_at >= j.created_at)
            .then(|| (j.finished_at - j.created_at) as u64 * 1000)
    })
}

fn duration_label(j: &Job) -> String {
    match duration_ms(j) {
        None => "—".into(),
        Some(ms) if ms < 1000 => format!("{ms} ms"),
        Some(ms) => elapsed(ms / 1000),
    }
}

fn rate(n: u64) -> String {
    if n > 0 {
        format!("{}/s", bytes(n))
    } else {
        "—".into()
    }
}

fn details(j: &Job, english: bool) -> String {
    let t = |cn, en| if english { en } else { cn };
    let direction = match j.direction {
        Direction::Download => t("下载", "Download"),
        Direction::Upload => t("上传", "Upload"),
        Direction::Import => t("导入", "Import"),
    };
    let mut lines = vec![
        format!(
            "#{}   {direction}  ·  {}  ·  {} / {}",
            j.id,
            tr(state(j).into()),
            bytes(j.completed),
            bytes(j.total)
        ),
        format!("{}    {} / {}", t("远端", "Remote"), j.repo_id, j.remote),
    ];
    if j.direction != Direction::Import {
        lines.push(format!("{}    {}", t("本地", "Local"), j.local.display()));
    }
    lines.push(format!(
        "{}    {}     {}    {}",
        t("创建", "Created"),
        date_time(j.created_at),
        t("结束", "Ended"),
        date_time(j.finished_at)
    ));
    if let Some(stats) = j.stats {
        lines.push(format!(
            "{}    {}     {}    {}",
            t("开始", "Started"),
            date_time(stats.started_at),
            t("用时（不含暂停）", "Active time"),
            duration_label(j)
        ));
        lines.push(format!(
            "{}    {}     {}    {}",
            t("平均速度", "Average"),
            rate(j.average_speed().unwrap_or(0)),
            t("采样峰值", "Sampled peak"),
            rate(stats.peak_speed)
        ));
        let limit = |v| {
            if v == 0 {
                t("不限", "Unlimited").to_owned()
            } else {
                rate(v)
            }
        };
        if j.direction != Direction::Upload {
            lines.push(format!(
                "{}    {}     {}    {}",
                t("启动连接数", "Initial connections"),
                stats.segments,
                t("下载限速", "Initial download limit"),
                limit(stats.download_limit)
            ));
        }
        if j.direction != Direction::Download {
            lines.push(format!(
                "{}    {}",
                t("启动上传限速", "Initial upload limit"),
                limit(stats.upload_limit)
            ));
        }
    } else {
        lines.push(format!(
            "{}    {}     {}",
            t("用时", "Elapsed"),
            duration_label(j),
            t(
                "未记录启动参数与速度",
                "No speed or start settings recorded"
            )
        ));
    }
    if j.direction == Direction::Download {
        let policy = match j.conflict {
            Conflict::Resume => t("断点续传", "Resume"),
            Conflict::Overwrite => t("覆盖", "Overwrite"),
            Conflict::Skip => t("跳过", "Skip"),
        };
        lines.push(format!("{}    {policy}", t("同名文件", "Existing files")));
        if !j.sha256.is_empty() {
            lines.push(format!("SHA-256    {}", j.sha256));
        }
    }
    if !j.error.is_empty() {
        lines.push(format!("{}    {}", t("错误", "Error"), tr(j.error.clone())));
    }
    lines.join("\n")
}

const COLUMNS: [(&str, f32); 7] = [
    ("名称", 0.),
    ("大小", 86.),
    ("进度", 124.),
    ("状态", 68.),
    ("速度", 97.),
    ("剩余", 70.),
    ("仓库", 125.),
];

fn cell(text: impl Into<String>, width: f32, color: u32) -> Div {
    let text: String = text.into();
    txt(text, 12., color)
        .truncate()
        .w(px(width))
        .flex_shrink_0()
        .pr(px(6.))
}

fn job_actions(jobs: &[&Job], english: bool) -> Vec<(&'static str, &'static str, &'static str)> {
    let t = |cn, en| if english { en } else { cn };
    let mut items = vec![];
    let can_retry = jobs
        .iter()
        .any(|j| matches!(j.status, Status::Failed | Status::Cancelled));
    let can_resume = jobs.iter().any(|j| j.status == Status::Paused);
    if can_retry || can_resume {
        let title = match jobs {
            [j] if can_retry => match j.direction {
                Direction::Download => t("重新下载", "Retry download"),
                Direction::Upload => t("重新上传", "Retry upload"),
                Direction::Import => t("重新导入", "Retry import"),
            },
            _ if can_retry && can_resume => t("继续或重试", "Resume or retry"),
            _ if can_retry => t("重试未完成项", "Retry unsuccessful"),
            _ => t("继续传输", "Resume"),
        };
        items.push((
            title,
            if can_retry { "refresh-cw" } else { "play" },
            "job-resume",
        ));
    }
    if jobs
        .iter()
        .any(|j| !j.status.finished() && j.status != Status::Paused)
    {
        items.push(("暂停", "pause", "job-pause"));
    }
    if let [j] = jobs {
        items.push((
            t("传输参数与详情", "Transfer details"),
            "info",
            "job-details",
        ));
        if j.direction != Direction::Import {
            items.push((
                t("定位本地文件", "Show in Explorer"),
                "folder-open",
                "job-reveal",
            ));
        }
    }
    if jobs.iter().any(|j| !j.error.is_empty()) {
        items.push((
            t("复制错误信息", "Copy errors"),
            "circle-alert",
            "job-copy-error",
        ));
    }
    if jobs
        .iter()
        .all(|j| j.status == Status::Completed || j.direction == Direction::Download)
    {
        items.push(("复制链接", "link", "job-copy"));
        if jobs.iter().all(|j| j.is_image) {
            items.push(("Markdown", "copy", "job-markdown"));
        }
    }
    if jobs.iter().all(|j| j.direction != Direction::Import) {
        items.push((
            t("复制本地路径", "Copy local paths"),
            "copy",
            "job-copy-path",
        ));
    }
    items.push((
        t("复制仓库内路径", "Copy repository paths"),
        "copy",
        "job-copy-remote",
    ));
    items.push(("全选", "list-checks", "job-all"));
    items.push((t("反选", "Invert selection"), "list-checks", "job-invert"));
    if jobs.iter().any(|j| !j.status.finished()) {
        items.push(("取消任务", "circle-stop", "job-cancel"));
    }
    if jobs
        .iter()
        .all(|j| j.status.finished() || j.status == Status::Paused)
    {
        items.push(("移除任务记录", "trash", "job-remove"));
    }
    items
}

impl Manager {
    pub(super) fn job_popup(&self, at: Point<Pixels>, w: &Window, cx: &Cx) -> Div {
        let p = self.pal(cx);
        let jobs: Vec<_> = self
            .visible_jobs(cx)
            .into_iter()
            .map(|i| &self.jobs[i])
            .filter(|j| self.job_selection.contains(&j.id))
            .collect();
        if jobs.is_empty() {
            return div();
        }
        let actions = job_actions(&jobs, self.c.settings.english);
        let size = w.viewport_size();
        let mut menu = col()
            .id("transfer-popup")
            .absolute()
            .occlude()
            .left(at.x.min(size.width - px(236.)).max(px(4.)))
            .top(
                at.y.min(size.height - px(34. * actions.len() as f32 + 16.))
                    .max(px(4.)),
            )
            .max_h(size.height - px(8.))
            .overflow_y_scroll()
            .w(px(228.))
            .p_1()
            .bg(rgb(p.panel))
            .border_1()
            .border_color(rgb(p.line))
            .rounded_lg()
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (label, icon, action) in actions {
            let color = if matches!(action, "job-cancel" | "job-remove") {
                p.red
            } else {
                p.fg
            };
            menu = menu.child(
                row()
                    .id(SharedString::from(format!("ctx-{action}")))
                    .debug_selector(move || format!("ctx-{action}"))
                    .gap_2()
                    .rounded_md()
                    .px_3()
                    .h(px(32.))
                    .flex_none()
                    .cursor_pointer()
                    .hover(move |el| el.bg(rgb(p.hover)))
                    .child(ico(icon, 15., color))
                    .child(txt(tr(label.into()), 13., color))
                    .on_click(cx.listener(move |s, _, w, cx| s.dispatch(action, w, cx))),
            );
        }
        let close = |s: &mut Self, _: &MouseDownEvent, _: &mut Window, cx: &mut Cx| {
            s.popup = None;
            cx.notify();
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(close))
            .on_mouse_down(MouseButton::Right, cx.listener(close))
            .child(menu)
    }

    pub(super) fn sync_job_selection(&mut self) {
        if !matches!(self.page, 3 | 5) || self.job_selection.is_empty() && self.job.is_none() {
            return;
        }
        let visible = self
            .jobs
            .iter()
            .filter(|j| {
                if self.page == 5 {
                    j.is_image
                } else {
                    in_filter(j, self.filter)
                }
            })
            .map(|j| j.id)
            .collect::<HashSet<_>>();
        self.job_selection.retain(|id| visible.contains(id));
        if self.job.is_some_and(|id| !self.job_selection.contains(&id)) {
            self.popup = None;
            self.job = self.job_selection.last().copied();
            self.show_details = self.job.is_some();
        }
    }

    fn history(&self) -> bool {
        self.page == 3 && matches!(self.filter, 4 | 5)
    }

    fn visible_jobs(&self, cx: &Cx) -> Vec<usize> {
        self.job_rows(cx)
            .into_iter()
            .filter_map(|row| match row {
                HistoryRow::File(i, _) => Some(i),
                _ => None,
            })
            .collect()
    }

    fn job_rows(&self, cx: &Cx) -> Vec<HistoryRow> {
        let list = self.filtered_jobs(cx);
        if self.history() {
            history_rows(&self.jobs, list, &self.history_open)
        } else {
            list.into_iter().map(|i| HistoryRow::File(i, 0)).collect()
        }
    }

    fn filtered_jobs(&self, cx: &Cx) -> Vec<usize> {
        let terms = search(self.task_query.read(cx).value().as_ref());
        let images = self.page == 5;
        let mut list: Vec<_> = self
            .jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| {
                if images && !j.is_image || !images && !in_filter(j, self.filter) {
                    return false;
                }
                terms.iter().all(|(field, re)| {
                    let direction = match j.direction {
                        Direction::Upload => "upload 上传",
                        Direction::Download => "download 下载",
                        Direction::Import => "import 导入",
                    };
                    match field.as_str() {
                        "repo" => re.is_match(&j.repo_id),
                        "name" => re.is_match(basename(&j.remote)),
                        "path" => re.is_match(&j.remote) || re.is_match(&j.local.to_string_lossy()),
                        "direction" => re.is_match(direction),
                        "status" => {
                            re.is_match(state(j)) || re.is_match(&format!("{:?}", j.status))
                        }
                        "ext" => re.is_match(j.remote.rsplit('.').next().unwrap_or("")),
                        _ => {
                            re.is_match(&j.remote)
                                || re.is_match(&j.repo_id)
                                || re.is_match(&j.local.to_string_lossy())
                                || re.is_match(state(j))
                                || re.is_match(direction)
                                || re.is_match(&j.error)
                        }
                    }
                })
            })
            .map(|(i, _)| i)
            .collect();
        if !images {
            list.sort_by(|&ia, &ib| {
                let (a, b) = (&self.jobs[ia], &self.jobs[ib]);
                let cmp = match self.job_sort {
                    1 => basename(&a.remote).cmp(basename(&b.remote)),
                    2 => a.total.cmp(&b.total),
                    3 if self.history() => a.finished_at.cmp(&b.finished_at),
                    3 => ratio(a).total_cmp(&ratio(b)),
                    4 => state(a).cmp(state(b)),
                    5 if self.history() => a.average_speed().cmp(&b.average_speed()),
                    5 => a.speed.cmp(&b.speed),
                    6 if self.history() => duration_ms(a).cmp(&duration_ms(b)),
                    6 => eta(a).cmp(&eta(b)),
                    7 => a.repo_id.cmp(&b.repo_id),
                    _ if self.history() => (a.finished_at, a.id).cmp(&(b.finished_at, b.id)),
                    _ => a.id.cmp(&b.id),
                };
                if self.job_desc { cmp.reverse() } else { cmp }
            });
        }
        list
    }

    fn selected_jobs(&self, cx: &Cx) -> Vec<u64> {
        self.visible_jobs(cx)
            .into_iter()
            .map(|i| self.jobs[i].id)
            .filter(|id| self.job_selection.contains(id))
            .collect()
    }

    fn job_row(&self, j: &Job, depth: usize, cx: &Cx) -> Stateful<Div> {
        let p = self.pal(cx);
        let id = j.id;
        let selected = self.job_selection.contains(&id);
        let images = self.page == 5;
        let (icon, kind) = match j.direction {
            Direction::Download => ("arrow-down", p.accent),
            Direction::Upload => ("arrow-up", p.green),
            Direction::Import => ("cloud-download", p.accent),
        };
        let color = match j.status {
            Status::Completed => p.green,
            Status::Failed => p.red,
            Status::Paused | Status::Queued | Status::Cancelled => p.muted,
            _ => kind,
        };
        let mut line = row()
            .id(("transfer-row", id))
            .debug_selector(move || format!("job-row-{id}"))
            .w_full()
            .px(px(9.))
            .h(px(if images {
                49.
            } else if self.c.settings.compact {
                30.
            } else {
                37.
            }))
            .border_b_1()
            .border_color(rgb(p.line))
            .cursor_pointer()
            .when(selected, |el| p.selected_row(el))
            .when(!selected, |el| el.hover(move |el| el.bg(rgb(p.hover))))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    if !s.job_selection.contains(&id) {
                        s.job_selection = BTreeSet::from([id]);
                    }
                    s.job = Some(id);
                    s.popup = Some(e.position);
                    s.focus.focus(w, cx);
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                s.focus.focus(w, cx);
                s.popup = None;
                let mods = e.modifiers();
                if mods.shift
                    && let Some(anchor) = s.job
                {
                    let ids: Vec<_> = s
                        .visible_jobs(cx)
                        .into_iter()
                        .map(|i| s.jobs[i].id)
                        .collect();
                    if let (Some(a), Some(b)) = (
                        ids.iter().position(|n| *n == anchor),
                        ids.iter().position(|n| *n == id),
                    ) {
                        s.job_selection = ids[a.min(b)..=a.max(b)].iter().copied().collect();
                    } else {
                        s.job_selection = BTreeSet::from([id]);
                    }
                } else if mods.control {
                    if !s.job_selection.remove(&id) {
                        s.job_selection.insert(id);
                    }
                } else {
                    s.job_selection = BTreeSet::from([id]);
                }
                s.job = if s.job_selection.contains(&id) {
                    Some(id)
                } else {
                    s.job_selection.last().copied()
                };
                s.show_details = true;
                if e.click_count() > 1 {
                    s.dispatch(if images { "job-copy" } else { "job-reveal" }, w, cx);
                }
                cx.notify();
            }));
        if images {
            let preview = if j.local.is_file()
                && matches!(
                    j.local.extension().and_then(|s| s.to_str()),
                    Some("png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif")
                ) {
                img(j.local.clone())
                    .size(px(33.))
                    .rounded_md()
                    .into_any_element()
            } else {
                ico("file-image", 22., p.muted).into_any_element()
            };
            line = line
                .child(row().w(px(43.)).child(preview))
                .child(
                    col()
                        .min_w_0()
                        .flex_1()
                        .gap(px(1.))
                        .child(txt(basename(&j.remote).to_owned(), 13., p.fg).truncate())
                        .child(
                            txt(
                                format!("{} / {}", j.repo_id, parent(&j.remote)),
                                11.,
                                p.muted,
                            )
                            .truncate(),
                        ),
                )
                .child(cell(bytes(j.total), 90., p.muted))
                .child(cell(date_time(j.created_at), 110., p.muted))
                .child(cell(tr(state(j).into()), 73., color))
                .child(
                    row()
                        .id(("copy-link", id))
                        .w(px(82.))
                        .gap(px(5.))
                        .justify_center()
                        .h(px(27.))
                        .rounded_md()
                        .when(j.status == Status::Completed, |el| {
                            el.cursor_pointer()
                                .hover(move |el| el.bg(rgb(p.light)))
                                .child(ico("copy", 13., p.accent))
                                .child(txt(i18n::tr("复制链接".into()), 12., p.accent))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    cx.stop_propagation();
                                    s.job = Some(id);
                                    s.job_selection = BTreeSet::from([id]);
                                    s.dispatch("job-copy", w, cx)
                                }))
                        }),
                );
        } else {
            let speed = rate(if self.history() {
                j.average_speed().unwrap_or(0)
            } else {
                j.speed
            });
            let left = if self.history() {
                duration_label(j)
            } else if eta(j) == u64::MAX {
                "—".to_owned()
            } else {
                elapsed(eta(j))
            };
            let done = ratio(j);
            line = line
                .child(
                    row()
                        .min_w_0()
                        .flex_1()
                        .gap(px(7.))
                        .pr(px(6.))
                        .pl(px(depth.min(10) as f32 * 15.))
                        .child(ico(icon, 15., kind))
                        .child(
                            txt(basename(&j.remote).to_owned(), 13., p.fg)
                                .min_w_0()
                                .truncate(),
                        ),
                )
                .child(cell(bytes(j.total), COLUMNS[1].1, p.muted))
                .when(self.history(), |el| {
                    el.child(cell(date_time(j.finished_at), COLUMNS[2].1, p.muted))
                })
                .when(!self.history(), |el| {
                    el.child(
                        row()
                            .w(px(COLUMNS[2].1))
                            .gap(px(7.))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .h(px(6.))
                                    .w(px(64.))
                                    .bg(rgb(p.line))
                                    .rounded_full()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(done))
                                            .rounded_full()
                                            .bg(rgb(color)),
                                    ),
                            )
                            .child(txt(format!("{:.0}%", done * 100.), 11., p.fg)),
                    )
                })
                .child(cell(tr(state(j).into()), COLUMNS[3].1, color))
                .child(cell(speed, COLUMNS[4].1, p.fg))
                .child(cell(left, COLUMNS[5].1, p.muted))
                .child(cell(&j.repo_id, COLUMNS[6].1, p.muted));
        }
        line
    }

    pub(super) fn job_table(&self, cx: &Cx) -> Div {
        let p = self.pal(cx);
        let images = self.page == 5;
        let shown = self.filtered_jobs(cx);
        let count = shown.len();
        let size = shown.iter().map(|&i| self.jobs[i].total).sum::<u64>();
        let complete = shown.iter().map(|&i| self.jobs[i].completed).sum::<u64>();
        let selected = shown
            .iter()
            .filter(|&&i| self.job_selection.contains(&self.jobs[i].id))
            .count();
        let shown = if self.history() {
            history_rows(&self.jobs, shown, &self.history_open)
        } else {
            shown.into_iter().map(|i| HistoryRow::File(i, 0)).collect()
        };
        let mut table = col().flex_1().min_h_0().min_w_0().overflow_hidden();
        if !images {
            table = table.child(
                row()
                    .w_full()
                    .h(px(32.))
                    .flex_shrink_0()
                    .px(px(9.))
                    .bg(rgb(p.hover))
                    .border_b_1()
                    .border_color(rgb(p.line))
                    .children(COLUMNS.into_iter().enumerate().map(|(i, (title, width))| {
                        let n = i + 1;
                        let title = match (self.history(), i, self.c.settings.english) {
                            (true, 2, false) => "结束时间",
                            (true, 2, true) => "Finished",
                            (true, 4, false) => "平均速度",
                            (true, 4, true) => "Avg. speed",
                            (true, 5, _) => "用时",
                            _ => title,
                        };
                        let sorted = self.job_sort == n;
                        row()
                            .id(("job-column", i))
                            .gap(px(3.))
                            .cursor_pointer()
                            .h_full()
                            .when(i == 0, |el| el.flex_1().min_w_0().pl(px(2.)))
                            .when(i != 0, |el| el.w(px(width)).flex_shrink_0())
                            .child(txt(
                                tr(title.into()),
                                12.,
                                if sorted { p.accent } else { p.muted },
                            ))
                            .when(sorted, |el| {
                                el.child(ico(
                                    if self.job_desc {
                                        "chevron-down"
                                    } else {
                                        "chevron-up"
                                    },
                                    12.,
                                    p.accent,
                                ))
                            })
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.job_desc = s.job_sort == n && !s.job_desc;
                                s.job_sort = n;
                                cx.notify()
                            }))
                    })),
            );
        }
        if count == 0 {
            table = table.child(
                col()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .gap(px(9.))
                    .child(ico(
                        if images { "images" } else { "arrow-down-up" },
                        29.,
                        p.muted,
                    ))
                    .child(txt(
                        tr(if !self.task_query.read(cx).value().is_empty() {
                            "没有匹配的记录"
                        } else if images {
                            "上传的图片会显示在这里"
                        } else {
                            "暂无符合条件的传输任务"
                        }
                        .into()),
                        13.,
                        p.muted,
                    )),
            );
        } else {
            table = table.child(
                uniform_list(
                    if images { "image-list" } else { "job-list" },
                    shown.len(),
                    cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|i| match &shown[i] {
                                HistoryRow::File(index, depth) => {
                                    s.job_row(&s.jobs[*index], *depth, cx)
                                }
                                HistoryRow::Folder {
                                    key,
                                    depth,
                                    count,
                                    size,
                                    first,
                                } => {
                                    let key = key.clone();
                                    let expanded = s.history_open.contains(&key);
                                    let job = &s.jobs[*first];
                                    row()
                                        .id(("history-folder", i))
                                        .debug_selector(move || format!("history-folder-{i}"))
                                        .w_full()
                                        .px(px(9.))
                                        .gap_2()
                                        .h(px(if s.c.settings.compact { 30. } else { 37. }))
                                        .border_b_1()
                                        .border_color(rgb(p.line))
                                        .cursor_pointer()
                                        .hover(move |el| el.bg(rgb(p.hover)))
                                        .child(
                                            row()
                                                .min_w_0()
                                                .flex_1()
                                                .gap_1()
                                                .pl(px((*depth).min(10) as f32 * 15.))
                                                .child(ico(
                                                    if expanded {
                                                        "chevron-down"
                                                    } else {
                                                        "chevron-right"
                                                    },
                                                    14.,
                                                    p.muted,
                                                ))
                                                .child(ico("folder", 15., p.accent))
                                                .child(
                                                    txt(
                                                        format!("{} ({count})", basename(&key.1)),
                                                        13.,
                                                        p.fg,
                                                    )
                                                    .truncate(),
                                                ),
                                        )
                                        .child(txt(bytes(*size), 12., p.muted))
                                        .child(ico(
                                            if job.direction == Direction::Download {
                                                "arrow-down"
                                            } else {
                                                "arrow-up"
                                            },
                                            14.,
                                            p.accent,
                                        ))
                                        .child(cell(&job.repo_id, COLUMNS[6].1, p.muted))
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            if !s.history_open.remove(&key) {
                                                s.history_open.insert(key.clone());
                                            }
                                            s.job_selection.clear();
                                            s.job = None;
                                            s.popup = None;
                                            cx.notify();
                                        }))
                                }
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0()
                .w_full(),
            );
        }
        table.child(
            row()
                .flex_shrink_0()
                .px(px(10.))
                .h(px(32.))
                .border_t_1()
                .border_color(rgb(p.line))
                .gap(px(12.))
                .child(txt(
                    if self.c.settings.english {
                        format!("Total {count} · Selected {selected}")
                    } else {
                        format!("{count} 项 · 已选 {selected}")
                    },
                    12.,
                    p.muted,
                ))
                .child(txt(
                    tr(if images {
                        "双击复制图片链接"
                    } else {
                        "Ctrl / Shift 多选"
                    }
                    .into()),
                    11.,
                    p.muted,
                ))
                .child(spacer())
                .child(txt(
                    format!("{} / {}", bytes(complete), bytes(size)),
                    12.,
                    p.muted,
                )),
        )
    }

    pub(super) fn transfer_view(&self, cx: &mut Cx) -> impl IntoElement {
        let p = self.pal(cx);
        let en = self.c.settings.english;
        let mut page = col().flex_1().min_h_0().min_w_0().p_5().gap(px(12.));
        let tools = row()
            .gap(px(6.))
            .flex_shrink_0()
            .when(!self.history(), |r| {
                r.child(self.btn("开始", "play", "job-resume", true, cx))
                    .child(self.btn("暂停", "pause", "job-pause", false, cx))
                    .child(self.btn("取消", "circle-stop", "job-cancel", false, cx))
            })
            .when(self.history(), |r| {
                r.child(self.btn(
                    if en { "Retry" } else { "重试" },
                    "refresh-cw",
                    "job-resume",
                    true,
                    cx,
                ))
                .child(self.btn("详细信息", "info", "job-details", false, cx))
                .child(self.btn("复制链接", "copy", "job-copy", false, cx))
            })
            .child(self.btn("移除", "trash", "job-remove", false, cx))
            .child(self.btn("全选", "list-checks", "job-all", false, cx))
            .child(spacer())
            .child(
                div()
                    .w(px(213.))
                    .min_w_0()
                    .child(Input::new(&self.task_query)),
            );
        let tabs = [
            if en { "In progress" } else { "正在进行" },
            "下载",
            "上传",
            "暂停",
            if en { "History" } else { "历史记录" },
            "失败",
            "全部",
        ];
        let filters = row()
            .gap(px(3.))
            .flex_shrink_0()
            .h(px(41.))
            .px(px(7.))
            .children(tabs.into_iter().enumerate().map(|(i, label)| {
                let color = if self.filter == i { p.accent } else { p.muted };
                let count = self.jobs.iter().filter(|j| in_filter(j, i)).count();
                row()
                    .id(("job-filter", i))
                    .debug_selector(move || format!("job-filter-{i}"))
                    .cursor_pointer()
                    .px(px(8.))
                    .h(px(28.))
                    .rounded_md()
                    .gap(px(5.))
                    .when(i == self.filter, |el| p.selected_tab(el))
                    .when(i != self.filter, |el| {
                        el.hover(move |el| el.bg(rgb(p.hover)))
                    })
                    .child(txt(tr(label.into()), 12., color))
                    .child(txt(count.to_string(), 11., color))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.filter = i;
                        s.job = None;
                        s.job_selection.clear();
                        s.show_details = false;
                        cx.notify();
                    }))
            }));
        let panel = col()
            .flex_1()
            .min_h_0()
            .bg(rgb(p.panel))
            .border_1()
            .border_color(rgb(p.line))
            .rounded_lg()
            .overflow_hidden()
            .child(filters)
            .child(self.job_table(cx));
        page = page.child(tools).child(panel);
        if self.show_details
            && let Some(j) = self
                .jobs
                .iter()
                .find(|j| self.job == Some(j.id) && in_filter(j, self.filter))
        {
            let duration = duration_label(j);
            let details = col()
                .p(px(12.))
                .flex_shrink_0()
                .gap(px(5.))
                .rounded_lg()
                .border_1()
                .border_color(rgb(p.line))
                .bg(rgb(p.panel))
                .child(
                    row()
                        .gap(px(10.))
                        .child(txt(
                            format!("{} / {}", bytes(j.completed), bytes(j.total)),
                            13.,
                            p.fg,
                        ))
                        .child(txt(
                            format!(
                                "{} · {} {duration}",
                                date_time(j.created_at),
                                tr("用时".into())
                            ),
                            12.,
                            p.muted,
                        ))
                        .child(spacer())
                        .when(j.direction != Direction::Import, |r| {
                            r.child(self.btn("定位", "folder-open", "job-reveal", false, cx))
                        })
                        .child(self.btn("链接", "copy", "job-copy", false, cx))
                        .child(self.btn("收起", "chevron-down", "job-hide", false, cx)),
                )
                .when(j.direction != Direction::Import, |r| {
                    r.child(
                        txt(
                            format!("{}    {}", tr("本地".into()), j.local.display()),
                            12.,
                            p.muted,
                        )
                        .truncate(),
                    )
                })
                .child(
                    txt(
                        format!("{}    {} / {}", tr("远端".into()), j.repo_id, j.remote),
                        12.,
                        p.muted,
                    )
                    .truncate(),
                )
                .when(!j.error.is_empty(), |el| {
                    el.child(txt(tr(j.error.clone()), 12., p.red).truncate())
                });
            page = page.child(details);
        }
        page
    }

    fn apply_jobs(&mut self, id: &'static str, ids: Vec<u64>) -> Result<()> {
        ensure!(!ids.is_empty(), "请选择任务");
        let mut done = 0;
        let mut resumed = BTreeSet::new();
        for n in ids {
            let Some(job) = self.queue.job(n) else {
                continue;
            };
            match id {
                "job-pause"
                    if matches!(
                        job.status,
                        Status::Queued | Status::Running | Status::Verifying
                    ) =>
                {
                    self.queue.pause(n)?
                }
                "job-resume" | "job-bind"
                    if matches!(
                        job.status,
                        Status::Paused | Status::Cancelled | Status::Failed
                    ) =>
                {
                    if job.repo_id.is_empty() {
                        let target = self.current.as_ref().context("请先选择上传目标仓库")?;
                        self.queue.bind_upload(n, &target.account, &target.repo)?;
                    }
                    if job.status == Status::Paused {
                        self.queue.resume(n)?;
                        resumed.insert(n);
                    } else {
                        resumed.insert(self.queue.retry(n)?);
                    }
                }
                "job-cancel" if !job.status.finished() => self.queue.cancel(n)?,
                "job-remove" if job.status.finished() || job.status == Status::Paused => {
                    self.queue.remove(n)?
                }
                _ => continue,
            }
            done += 1;
        }
        ensure!(done > 0, "所选任务当前无法执行该操作");
        self.jobs = self.queue.jobs();
        if !resumed.is_empty() {
            if self.page == 3 {
                self.filter = 0;
            }
            self.job = resumed.last().copied();
            self.job_selection = resumed;
        }
        if id == "job-remove" {
            self.job = None;
            self.job_selection.clear();
        }
        self.sync_job_selection();
        self.note(if self.c.settings.english {
            format!("Updated {done} task{}", if done == 1 { "" } else { "s" })
        } else {
            format!("已处理 {done} 个任务")
        });
        Ok(())
    }

    pub(super) fn transfer_action(
        &mut self,
        id: &'static str,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        match id {
            "job-hide" => self.show_details = false,
            "job-details" => {
                let ids = self.selected_jobs(cx);
                ensure!(ids.len() == 1, "请选择一个任务");
                let job = self.queue.job(ids[0]).context("任务不存在")?;
                let info = details(&job, self.c.settings.english);
                self.ask("details", "详细信息", &info, vec![], false, w, cx);
            }
            "job-all" | "job-invert" => {
                let ids = self
                    .visible_jobs(cx)
                    .into_iter()
                    .map(|i| self.jobs[i].id)
                    .collect::<BTreeSet<_>>();
                self.job_selection = if id == "job-invert" {
                    ids.difference(&self.job_selection).copied().collect()
                } else if ids == self.job_selection {
                    BTreeSet::new()
                } else {
                    ids
                };
                self.job = self.job_selection.last().copied();
            }
            "job-pause" | "job-resume" | "job-cancel" | "job-remove" => {
                let ids = self.selected_jobs(cx);
                ensure!(!ids.is_empty(), "请先选中任务，可按 Ctrl 或 Shift 多选");
                if id == "job-remove" || id == "job-cancel" {
                    let remove = id == "job-remove";
                    if remove {
                        ensure!(
                            ids.iter().all(|id| {
                                self.queue.job(*id).is_some_and(|j| {
                                    j.status.finished() || j.status == Status::Paused
                                })
                            }),
                            "请先取消运行中的任务"
                        );
                    }
                    let detail = tr(if remove {
                        "移除后无法从此列表恢复"
                    } else {
                        "中断尚未完成的传输"
                    }
                    .into());
                    let info = if self.c.settings.english {
                        format!(
                            "{} selected. {detail}. Original files on disk and in the repository will remain.",
                            ids.len()
                        )
                    } else {
                        format!(
                            "已选 {} 项。{detail}。本地和远端的原始文件都会保留。",
                            ids.len()
                        )
                    };
                    self.ask(
                        id,
                        if remove {
                            "移除任务记录"
                        } else {
                            "取消任务"
                        },
                        &info,
                        vec![],
                        true,
                        w,
                        cx,
                    );
                } else if id == "job-resume"
                    && ids
                        .iter()
                        .any(|id| self.queue.job(*id).is_some_and(|j| j.repo_id.is_empty()))
                {
                    let target = self
                        .current
                        .as_ref()
                        .filter(|m| !m.public())
                        .context("请先在资源管理中打开要上传到的仓库")?;
                    let info = if self.c.settings.english {
                        format!(
                            "The previous version did not save an upload destination. Unassigned uploads will go to {}. Other selected transfers will resume.",
                            target.repo.id
                        )
                    } else {
                        format!(
                            "旧版没有记录上传目标。确认后，未绑定的任务将上传到 {}，其余所选任务将继续传输。",
                            target.repo.id
                        )
                    };
                    self.ask("job-bind", "确认旧版上传目标", &info, vec![], false, w, cx);
                } else {
                    self.apply_jobs(id, ids)?;
                }
            }
            "job-reveal" => {
                let ids = self.selected_jobs(cx);
                ensure!(ids.len() == 1, "请选择一个任务");
                let job = self.queue.job(ids[0]).context("任务不存在")?;
                let path = if job.local.exists() {
                    job.local.as_path()
                } else {
                    job.local.parent().context("未找到本地路径")?
                };
                ensure!(path.exists(), "本地文件或目录不存在");
                cx.reveal_path(path);
            }
            "job-copy-path" | "job-copy-error" | "job-copy-remote" => {
                let lines = self
                    .selected_jobs(cx)
                    .into_iter()
                    .filter_map(|id| self.queue.job(id))
                    .map(|j| match id {
                        "job-copy-path" => j.local.display().to_string(),
                        "job-copy-error" => j.error,
                        _ => j.remote,
                    })
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>();
                ensure!(!lines.is_empty(), "请选择任务");
                cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
                self.note(if self.c.settings.english {
                    "Copied"
                } else {
                    "已复制"
                });
            }
            "job-copy" | "job-markdown" => {
                let links = self
                    .selected_jobs(cx)
                    .into_iter()
                    .filter_map(|id| self.queue.job(id))
                    .filter(|j| j.direction == Direction::Download || j.status == Status::Completed)
                    .map(|j| {
                        if id == "job-markdown" {
                            format!("![]({})", j.direct_url())
                        } else {
                            j.direct_url()
                        }
                    })
                    .collect::<Vec<_>>();
                ensure!(!links.is_empty(), "请选择已上传的图片或文件");
                cx.write_to_clipboard(ClipboardItem::new_string(links.join("\n")));
                self.note(if self.c.settings.english {
                    format!(
                        "Copied {} link{}",
                        links.len(),
                        if links.len() == 1 { "" } else { "s" }
                    )
                } else {
                    format!("已复制 {} 个链接", links.len())
                });
            }
            "job-image-target" | "job-image-settings" => self.image_options(id, w, cx)?,
            "job-image-select" => {
                let dialog = AsyncFileDialog::new().set_parent(w).add_filter(
                    tr("图片".into()),
                    &[
                        "png", "jpg", "jpeg", "webp", "avif", "gif", "bmp", "svg", "ico", "tif",
                        "tiff", "heic", "heif", "jxl",
                    ],
                );
                Self::choose(w, cx, dialog.pick_files(), |s, files, _, _| {
                    s.image_drop(files.into_iter().map(Into::into).collect())
                });
            }
            "job-paste" => {
                let paths = images::paste(&self.data)?;
                self.image_drop(paths)?;
            }
            "job-command" => {
                ensure!(self.c.image_target.is_some(), "请先设置图床目标");
                let s = &self.c.settings;
                let flags = if s.avif {
                    let options = images::avif_options(s);
                    options.validate()?;
                    images::flags(&options)
                } else {
                    "--original".into()
                };
                let cmd = format!("\"{}\" upload {flags}", std::env::current_exe()?.display());
                cx.write_to_clipboard(ClipboardItem::new_string(cmd));
                self.note("已复制 Typora 自定义命令，运行时使用当前图床仓库");
            }
            _ => bail!("未知传输操作"),
        }
        Ok(())
    }

    pub(super) fn transfer_submit(
        &mut self,
        id: &'static str,
        _values: &[String],
        cx: &mut Cx,
    ) -> Result<()> {
        match id {
            "job-remove" | "job-cancel" | "job-bind" => {
                self.apply_jobs(id, self.selected_jobs(cx))?
            }
            _ => bail!("未知传输操作"),
        }
        Ok(())
    }

    pub(super) fn image_drop(&mut self, paths: Vec<PathBuf>) -> Result<()> {
        let mount = self
            .c
            .image_target
            .clone()
            .context("请先设置图床目标仓库")?;
        ensure!(
            self.c.accounts.iter().any(|a| a.id == mount.account),
            "请重新选择图床账户"
        );
        ensure!(
            !paths.is_empty()
                && paths
                    .iter()
                    .all(|p| p.is_file() && manager_transfers::is_image_path(p)),
            "请选择支持的本地图片"
        );
        let q = self.queue.clone();
        let dir = self.c.settings.image_dir.clone();
        let avif = self
            .c
            .settings
            .avif
            .then(|| images::avif_options(&self.c.settings));
        self.work(
            "正在处理图片…",
            move || {
                let mut ids = Vec::new();
                for path in paths {
                    ids.push(q.image(
                        &mount.account,
                        &mount.repo.kind,
                        &mount.repo.id,
                        &dir,
                        &path,
                        avif.as_ref(),
                    )?);
                }
                Ok(ids)
            },
            |s, ids, _| {
                s.note(if s.c.settings.english {
                    format!(
                        "Queued {} image{}",
                        ids.len(),
                        if ids.len() == 1 { "" } else { "s" }
                    )
                } else {
                    format!("已将 {} 张图片加入上传队列", ids.len())
                });
                s.jobs = s.queue.jobs();
                s.job = ids.last().copied();
                s.job_selection = ids.into_iter().collect();
                Ok(())
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Job, Status, details, duration_label, elapsed, eta, in_filter, job_actions, ratio,
    };
    #[test]
    fn progress_and_filters() {
        let mut job = Job::download("", "model", "user/repo", "file.txt", "test", 999, "");
        job.completed = 777;
        job.speed = 100;
        assert_eq!(eta(&job), 3);
        assert!(in_filter(&job, 0) && in_filter(&job, 1) && !in_filter(&job, 4));
        job.status = Status::Paused;
        assert!(in_filter(&job, 0) && in_filter(&job, 3));
        job.status = Status::Completed;
        assert_eq!(ratio(&job), 1.);
        for status in [Status::Completed, Status::Failed, Status::Cancelled] {
            job.status = status;
            assert!(!in_filter(&job, 0) && !in_filter(&job, 1));
            assert!(in_filter(&job, 4) && in_filter(&job, 6));
            assert_eq!(in_filter(&job, 5), status == Status::Failed);
        }
        assert_eq!(elapsed(3723), "1:02:03");
    }

    #[test]
    fn history_actions_and_missing_legacy_data() {
        let mut j = Job::download(
            "account-marker",
            "model",
            "user/repo",
            "file.txt",
            "test",
            999,
            "",
        );
        j.status = Status::Failed;
        j.created_at = 100;
        j.finished_at = 172;
        j.error = "offline".to_owned();
        let items = job_actions(&[&j], false);
        assert_eq!(items[0].0, "重新下载");
        for id in [
            "job-details",
            "job-reveal",
            "job-copy-error",
            "job-remove",
            "job-invert",
        ] {
            assert!(items.iter().any(|i| i.2 == id));
        }
        assert_eq!(duration_label(&j), "01:12");
        let info = details(&j, false);
        assert!(info.contains("未记录") && info.contains("offline"));
        assert!(!info.contains("account-marker"));
        j.status = Status::Completed;
        j.error.clear();
        assert!(
            !job_actions(&[&j], false)
                .iter()
                .any(|i| i.2 == "job-resume")
        );
        let mut up = Job::upload("id", "dataset", "user/repo", "file", "local");
        up.status = Status::Failed;
        assert_eq!(job_actions(&[&up], false)[0].0, "重新上传");
        let multi = job_actions(&[&up, &j], false);
        assert!(multi.iter().any(|i| i.2 == "job-resume"));
        assert!(!multi.iter().any(|i| i.2 == "job-details"));
    }

    #[cfg(debug_assertions)]
    #[gpui_kit::test]
    fn history_context_menu_retries_without_replacing_the_failure(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::ui_tests::{click, with_explorer};
        use gpui_kit::{Modifiers, MouseButton, test::TestWindowExt};
        use std::time::{Duration, Instant};

        with_explorer(cx, |ui, manager| {
            let q = ui.update(|_, cx| manager.read(cx).queue.clone());
            let mut j = Job::download(
                "fixture",
                "dataset",
                "test/files",
                "a.txt",
                "unused.txt",
                7,
                "",
            );
            let first = q.enqueue(j.clone()).unwrap();
            let wait = |id| {
                let end = Instant::now() + Duration::from_secs(5);
                while !q.job(id).unwrap().status.finished() {
                    assert!(Instant::now() < end);
                    std::thread::sleep(Duration::from_millis(10));
                }
            };
            wait(first);
            assert_eq!(first, 1);
            let original = q.job(first).unwrap();
            assert_eq!(original.status, Status::Failed);
            j.id = first;
            j.status = Status::Running;
            ui.update(|window, cx| {
                manager.update(cx, |s, cx| {
                    s.go(3);
                    assert_eq!(s.filter, 0);
                    s.jobs = vec![j];
                    cx.notify();
                });
                window.render_frame(cx);
            });
            click(ui, "job-row-1");
            ui.update(|window, cx| {
                manager.update(cx, |s, cx| {
                    s.jobs = s.queue.jobs();
                    s.sync_job_selection();
                    assert!(s.job.is_none() && s.job_selection.is_empty());
                    cx.notify();
                });
                window.render_frame(cx);
            });
            assert!(ui.debug_bounds("job-row-1").is_none());
            click(ui, "job-filter-4");
            for action in ["ctx-job-details", "ctx-job-resume"] {
                let point = ui.debug_bounds("job-row-1").unwrap().center();
                ui.simulate_mouse_move(point, None, Modifiers::none());
                ui.simulate_mouse_down(point, MouseButton::Right, Modifiers::none());
                ui.simulate_mouse_up(point, MouseButton::Right, Modifiers::none());
                ui.update(|window, cx| window.render_frame(cx));
                assert!(ui.debug_bounds("ctx-job-copy-error").is_some());
                click(ui, action);
                if action == "ctx-job-details" {
                    ui.update(|window, cx| {
                        let form = manager.read(cx).form.as_ref().unwrap();
                        assert!(form.info.contains(&original.error));
                        assert!(form.info.contains("平均速度"));
                        window.press("escape", cx);
                        window.render_frame(cx);
                    });
                }
            }
            ui.update(|_, cx| assert_eq!(manager.read(cx).filter, 0));
            assert_eq!(q.jobs().len(), 2);
            wait(2);
            assert_eq!(q.job(first).unwrap().error, original.error);
        });
    }
    use super::{HashSet, HistoryRow, history_rows};
    #[cfg(debug_assertions)]
    #[gpui_kit::test]
    fn history_expands_one_level_at_a_time(cx: &mut gpui_kit::TestAppContext) {
        use crate::ui_tests::{click, with_explorer};
        use gpui_kit::test::TestWindowExt;
        with_explorer(cx, |ui, manager| {
            ui.update(|w, cx| {
                manager.update(cx, |s, cx| {
                    let mut job = Job::upload("fixture", "dataset", "test/r", "a/b/c", "c");
                    job.folder = Some(("group".into(), "a/b".into()));
                    job.total = 42;
                    s.queue.record_uploads(vec![job]).unwrap();
                    s.go(3);
                    s.filter = 4;
                    s.jobs = s.queue.jobs();
                    cx.notify();
                });
                w.render_frame(cx);
            });
            assert!(ui.debug_bounds("job-row-1").is_none());
            click(ui, "history-folder-0");
            assert!(ui.debug_bounds("job-row-1").is_none());
            click(ui, "history-folder-1");
            assert!(ui.debug_bounds("job-row-1").is_some());
            click(ui, "history-folder-0");
            assert!(ui.debug_bounds("job-row-1").is_none());
        })
    }

    #[test]
    fn history_keeps_separate_drops_and_single_files() {
        let mut a = Job::upload("", "dataset", "test/a", "a/b/c", "c");
        let single = a.clone();
        a.folder = Some(("one".into(), "a/b".into()));
        let mut b = a.clone();
        b.folder = Some(("two".into(), "a/b".into()));
        let jobs = [a, b, single];
        let mut open = HashSet::new();
        let rows = |open: &HashSet<_>| history_rows(&jobs, vec![0, 1, 2], open);
        assert_eq!(rows(&open).len(), 3);
        open.insert(("one".to_string(), "a".to_string()));
        assert_eq!(rows(&open).len(), 4);
        open.insert(("one".to_string(), "a/b".to_string()));
        assert_eq!(rows(&open).len(), 5);
        assert!(matches!(rows(&open)[2], HistoryRow::File(0, 2)));
        assert!(matches!(rows(&open)[4], HistoryRow::File(2, 0)));
    }
}
