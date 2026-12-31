//! UI and actions for the 2.1 workspace pages: storage analytics, history and
//! snapshots, local ↔ cloud comparison, and the operation / recycle-bin center.
use super::*;
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use modelscope_client::{CopyOptions, Repo};

fn fmt_ts(ts: i64) -> String {
    let Some(dt) = time::OffsetDateTime::from_unix_timestamp(ts).ok() else {
        return "—".into();
    };
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let dt = dt.to_offset(offset);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute()
    )
}

fn short_id(id: &str) -> String {
    id.chars().take(10).collect()
}

fn op_state_label(op: &insight::OpRecord) -> &'static str {
    match op.state {
        1 => "已恢复 / 已撤销",
        2 => "已彻底删除",
        _ => match op.kind.as_str() {
            "trash" => "回收站中",
            "rename" | "move" => "可撤销",
            _ => "已记录",
        },
    }
}

fn op_files(payload: &str) -> Vec<(String, String)> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(payload) else {
        return Vec::new();
    };
    value["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| Some((f["src"].as_str()?.to_owned(), f["dst"].as_str()?.to_owned())))
        .collect()
}

impl Manager {
    pub(super) fn refresh_analytics(&mut self) {
        if self.analytics_loading {
            return;
        }
        self.analytics_loading = true;
        let data = self.data.clone();
        let c = self.c.clone();
        self.work(
            "正在分析本地索引…",
            move || Ok(insight::analyze(&data, &c)),
            |s, result, cx| {
                s.analytics_loading = false;
                match result {
                    Ok(a) => {
                        s.analytics = Some(a);
                        s.note("存储分析已更新");
                    }
                    Err(e) => s.error(e),
                }
                cx.notify();
                Ok(())
            },
        );
    }

    pub(super) fn refresh_operations(&mut self) {
        self.ops_loaded = false;
        if self.page != 10 || self.ops_loading {
            return;
        }
        self.ops_loading = true;
        self.ops_loaded = true;
        let data = self.data.clone();
        self.work(
            "正在读取操作记录…",
            move || Ok(insight::list_operations(&data, 300)),
            |s, records, _| {
                s.ops_loading = false;
                s.operations = records;
                s.note("操作记录已刷新");
                Ok(())
            },
        );
    }

    // ------------------------------------------------------------------
    // History and snapshots
    // ------------------------------------------------------------------

    pub(super) fn ensure_history_if_needed(&mut self, cx: &mut Cx) {
        if let Some(m) = self.current.clone()
            && (self.history.key != m.key() || self.history.needs_refresh)
        {
            self.load_history(&m, cx);
        }
    }

    fn read_bookmarks(&mut self, m: &Mount, cx: &mut Cx) {
        let data = self.data.clone();
        let m = m.clone();
        let task = cx.background_spawn(async move {
            insight::list_snapshots(&data, &m.account, &m.repo.kind, &m.repo.id)
        });
        self.history.bookmarks = Some(cx.spawn(async move |this, cx| {
            let snapshots = task.await;
            let _ = this.update(cx, |s, cx| {
                s.history.snapshots = snapshots;
                s.history.bookmarks = None;
                s.filter_history(cx);
            });
        }));
    }

    fn load_history(&mut self, m: &Mount, cx: &mut Cx) {
        // Dropping the old tasks prevents responses from a previous mount or refresh winning.
        if self.history.key != m.key() {
            self.history = HistoryUi {
                key: m.key(),
                ..Default::default()
            };
        }
        self.history.needs_refresh = false;
        self.history.requests.clear();
        self.history.master.clear();
        self.read_bookmarks(m, cx);
        let client = self.c.client(&m.account);
        self.history.loading_refs = client.is_ok();
        self.history.loading_commits = client.is_ok();
        self.filter_history(cx);
        let client = match client {
            Ok(client) => client,
            Err(e) => return self.error(e),
        };
        let (c, repo) = (client.clone(), m.repo.clone());
        let meta = cx.background_spawn(async move { c.repo_meta(&repo) });
        self.history.requests.push(cx.spawn(async move |this, cx| {
            if let Ok(meta) = meta.await {
                let _ = this.update(cx, |s, cx| {
                    s.history.meta = Some(meta);
                    cx.notify();
                });
            }
        }));
        let (c, repo) = (client.clone(), m.repo.clone());
        let refs = cx.background_spawn(async move { c.revisions(&repo) });
        self.history.requests.push(cx.spawn(async move |this, cx| {
            let result = refs.await;
            let _ = this.update(cx, |s, cx| {
                s.history.loading_refs = false;
                match result {
                    Ok(refs) => s.history.revisions = refs,
                    Err(e) => s.error(e),
                }
                s.filter_history(cx);
            });
        }));
        let repo = m.repo.clone();
        self.history.requests.push(cx.spawn(async move |this, cx| {
            let (c, r) = (client.clone(), repo.clone());
            let head = cx
                .background_spawn(async move { c.master_revision(&r) })
                .await;
            if let Ok(head) = head {
                let refresh = this.update(cx, |s, cx| {
                    let h = &mut s.history;
                    h.loading_commits = h.commits.first().is_none_or(|c| c.id != head);
                    h.master = head;
                    let refresh = h.loading_commits;
                    s.filter_history(cx);
                    refresh
                });
                if !matches!(refresh, Ok(true)) {
                    return;
                }
            }
            let result = cx
                .background_spawn(async move { client.commits(&repo, 24) })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.history.loading_commits = false;
                match result {
                    Ok(commits) => {
                        if let Some(first) = commits.first() {
                            s.history.master.clone_from(&first.id);
                        }
                        s.history.commits = commits;
                    }
                    Err(e) => s.error(e),
                }
                s.filter_history(cx);
            });
        }));
    }

    pub(super) fn filter_history(&mut self, cx: &mut Cx) {
        use HistoryRow::*;
        let q = self.history_query.read(cx).value().trim().to_lowercase();
        let matches = |v: &str| q.is_empty() || v.to_lowercase().contains(&q);
        let h = &mut self.history;
        let rows = &mut h.rows;
        rows.clear();
        rows.push(Label("本地快照书签"));
        for (i, snap) in h.snapshots.iter().enumerate() {
            if matches(&snap.name) || matches(&snap.note) || matches(&snap.revision) {
                rows.push(Snapshot(i));
            }
        }
        if rows.len() == 1 {
            rows.push(Label(if h.bookmarks.is_some() {
                "正在读取书签…"
            } else if q.is_empty() {
                "还没有本地快照，点击右上角新建快照。"
            } else {
                "没有匹配的快照"
            }));
        }
        rows.push(Label("分支与标签"));
        let start = rows.len();
        for (i, r) in h.revisions.iter().enumerate() {
            if matches(&r.name)
                || matches(&r.commit_id)
                || (r.name == "master" && matches(&h.master))
            {
                rows.push(Revision(i));
            }
        }
        if rows.len() == start {
            rows.push(Label(if h.loading_refs {
                "正在读取分支和标签…"
            } else if q.is_empty() {
                "未读取到远端分支或标签"
            } else {
                "没有匹配的分支或标签"
            }));
        }
        rows.push(Label("最近提交"));
        let start = rows.len();
        for (i, c) in h.commits.iter().enumerate() {
            if matches(&c.subject) || matches(&c.id) || c.paths.iter().any(|p| matches(p)) {
                rows.push(Commit(i));
            }
        }
        if rows.len() == start {
            rows.push(Label(if h.loading_commits {
                "正在读取提交…"
            } else if q.is_empty() {
                "未读取到提交历史，请检查 Git 或刷新。"
            } else {
                "没有匹配的提交"
            }));
        }
        cx.notify();
    }

    pub(super) fn filter_history_files(&mut self, cx: &mut Cx) {
        let h = &mut self.history;
        h.filter_task = None;
        h.file_hits = None;
        h.file_scroll = Default::default();
        let q = self.history_path.read(cx).value().trim().to_lowercase();
        if !q.is_empty() && !h.browse_files.is_empty() {
            let files = h.browse_files.clone();
            let task = cx.background_spawn(async move {
                let hash_query = q.len() <= 64 && q.bytes().all(|b| b.is_ascii_hexdigit());
                files
                    .iter()
                    .enumerate()
                    .filter_map(|(i, f)| {
                        (f.path.to_lowercase().contains(&q)
                            || (hash_query && f.sha256.to_ascii_lowercase().contains(&q)))
                        .then_some(i)
                    })
                    .collect()
            });
            h.filter_task = Some(cx.spawn(async move |this, cx| {
                let hits = task.await;
                let _ = this.update(cx, |s, cx| {
                    s.history.file_hits = Some(hits);
                    s.history.filter_task = None;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    pub(super) fn history_browse(&mut self, rev: String, cx: &mut Cx) {
        let Some(m) = self.current.clone() else {
            return;
        };
        let h = &mut self.history;
        if h.key != m.key() {
            return;
        }
        let fixed = |id: &str| id.len() == 40 && id.bytes().all(|c| c.is_ascii_hexdigit());
        if h.browse_rev == rev && !h.browse_failed && (h.browse_task.is_some() || fixed(&rev)) {
            return;
        }
        let cached = h.previous.take().filter(|(id, _)| *id == rev);
        if fixed(&h.browse_rev) && !h.browse_failed && h.browse_task.is_none() {
            h.previous = Some((h.browse_rev.clone(), h.browse_files.clone()));
        }
        h.browse_task = None;
        h.browse_failed = false;
        h.browse_rev = rev.clone();
        h.browse_files = cached
            .as_ref()
            .map(|(_, files)| files.clone())
            .unwrap_or_default();
        self.filter_history_files(cx);
        if cached.is_some() {
            return;
        }

        let data = self.data.clone();
        let client = self.c.client(&m.account);
        let task = cx.background_spawn(async move {
            let rev = if fixed(&rev) {
                rev
            } else {
                client
                    .as_ref()
                    .map_err(|_| anyhow::anyhow!("账户凭据不可用"))?
                    .resolve_reference(&m.repo, &rev)?
            };
            let mut files = match gateway_snapshot(&data, &m, &rev) {
                Some(files) => files,
                None => client?.snapshot_files(&m.repo, &rev)?,
            };
            files.retain(|f| !f.is_dir && inside(&f.path, &m.root));
            Ok((rev, files))
        });
        self.history.browse_task = Some(cx.spawn(async move |this, cx| {
            let result: Result<(String, Vec<FileEntry>)> = task.await;
            let _ = this.update(cx, |s, cx| {
                s.history.browse_task = None;
                match result {
                    Ok((rev, files)) => {
                        s.history.browse_rev = rev;
                        s.history.browse_files = Arc::new(files);
                    }
                    Err(e) => {
                        s.history.browse_failed = true;
                        s.error(e);
                    }
                }
                s.filter_history_files(cx);
            });
        }));
    }

    fn history_remove_snapshot(&mut self, id: i64, cx: &mut Cx) {
        if let Err(e) = insight::remove_snapshot(&self.data, id) {
            self.error(e);
            return;
        }
        self.history.bookmarks = None;
        self.history.snapshots.retain(|snap| snap.id != id);
        self.filter_history(cx);
    }

    fn history_restore_ask(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let Some(m) = self.current.clone() else {
            return;
        };
        let Some(entry) = self.history.browse_files.get(index).cloned() else {
            return;
        };
        if self.history.key != m.key() || !inside(&entry.path, &m.root) || entry.is_dir {
            self.error(anyhow::anyhow!("仓库已切换，请重新选择文件"));
            return;
        }
        if m.public() {
            self.error(anyhow::anyhow!("公共仓库只读，不能恢复文件"));
            return;
        }
        let rev = self.history.browse_rev.clone();
        let info = format!(
            "将用版本 {} 中的文件\n{}\n覆盖当前仓库的同名文件。\n\n恢复会创建一次新提交。请确认该文件没有其他人正在编辑。",
            short_id(&rev),
            entry.path
        );
        self.pending_restore = Some((m.account.clone(), m.repo.clone(), rev, entry.path.clone()));
        self.ask(
            "history-restore",
            "恢复历史版本",
            &info,
            vec![],
            true,
            w,
            cx,
        );
    }

    fn submit_restore(&mut self, _cx: &mut Cx) -> Result<()> {
        let (account, repo, rev, path) = self.pending_restore.take().context("没有待恢复的文件")?;
        ensure!(!account.is_empty(), "公共仓库只读，不能恢复文件");
        let client = self.c.client(&account)?;
        let data = self.data.clone();
        let mount = self.mount(true)?;
        ensure!(
            mount.account == account && mount.repo == repo && inside(&path, &mount.root),
            "仓库已切换，请重新选择文件"
        );
        let key = Some(mount.key());
        let path2 = path.clone();
        let rev2 = rev.clone();
        self.work(
            "正在恢复历史版本…",
            move || {
                let target_folder = parent(&path2).to_owned();
                insight::check_journal(&data)?;
                let report = client.copy_entries_to(
                    &repo,
                    &rev2,
                    std::slice::from_ref(&path2),
                    &client,
                    &repo,
                    &target_folder,
                    CopyOptions {
                        overwrite: true,
                        move_source: false,
                        message: "Restore from history via ModelScope Manager".into(),
                        ..Default::default()
                    },
                )?;
                insight::add_operation(
                    &data,
                    "restore",
                    Some(&mount),
                    &format!("恢复历史版本 · {path2}"),
                    &serde_json::json!({"revision": rev2, "path": path2}),
                )?;
                Ok(report)
            },
            move |s, report, cx| {
                s.note(format!(
                    "已恢复 {} 个文件（{} 字节），旧内容已写成新的提交",
                    report.files, report.bytes
                ));
                s.analytics = None;
                s.refresh_operations();
                if let Some(m) = s.current.clone()
                    && Some(m.key()) == key
                {
                    s.load_listing(m.clone(), true);
                    s.load_history(&m, cx);
                }
                Ok(())
            },
        );
        Ok(())
    }

    fn submit_snapshot(&mut self, v: &[String], cx: &mut Cx) -> Result<()> {
        let name = v.first().map(|s| s.trim()).unwrap_or("");
        let note = v.get(1).map(|s| s.trim()).unwrap_or("");
        ensure!(!name.is_empty(), "请输入快照名称");
        let m = self.mount(false)?;
        ensure!(self.history.key == m.key(), "仓库已切换，请刷新历史");
        let rev = self.history.snapshot_rev.clone();
        ensure!(
            rev.len() == 40,
            "尚未取得当前提交 ID，请稍等历史加载完成后重试"
        );
        insight::add_snapshot(
            &self.data,
            &insight::Snapshot {
                account: m.account.clone(),
                repo_kind: m.repo.kind.clone(),
                repo_id: m.repo.id.clone(),
                name: name.to_owned(),
                revision: rev,
                note: note.to_owned(),
                ..Default::default()
            },
        )?;
        self.read_bookmarks(&m, cx);
        self.note("已保存本地快照书签");
        Ok(())
    }

    // ------------------------------------------------------------------
    // Batch rename
    // ------------------------------------------------------------------

    fn begin_batch_rename(&mut self, w: &mut Window, cx: &mut Cx) -> Result<()> {
        self.mount(true)?;
        ensure!(!self.selected.is_empty(), "请先选择要重命名的文件或目录");
        ensure!(self.archive.is_none(), "请先退出压缩包浏览");
        let info = format!(
            "对当前目录选中的 {} 个项目应用同一规则；文件夹会连同内部文件一起改名。\n\
             字段顺序：查找、替换、前缀、后缀、编号起始（空=不编号，可用 {{n}}）、编号位数、大小写（原样/大写/小写）、正则（0/1）、保留扩展名（0/1）。\n\
             提交前会显示新旧名称预览与冲突检查；变换只移动文件引用，不传输正文。",
            self.selected.len()
        );
        self.ask(
            "batch-rename",
            "批量重命名",
            &info,
            vec![
                ("查找", String::new()),
                ("替换", String::new()),
                ("前缀", String::new()),
                ("后缀", String::new()),
                ("编号起始（可空）", String::new()),
                ("编号位数", "1".into()),
                ("大小写（原样 / 大写 / 小写）", "原样".into()),
                ("正则（0 / 1）", "0".into()),
                ("保留扩展名（0 / 1）", "1".into()),
            ],
            false,
            w,
            cx,
        );
        Ok(())
    }

    fn submit_batch_rename(&mut self, v: &[String], w: &mut Window, cx: &mut Cx) -> Result<()> {
        let mount = self.mount(true)?;
        let rule = insight::RenameRule::from_fields(v)?;
        let selected: Vec<String> = self
            .selected
            .iter()
            .filter_map(|i| self.files.get(*i))
            .map(|f| f.path.clone())
            .collect();
        let pairs = insight::plan_rename(&self.files, &selected, &rule)?;
        let mut preview = String::new();
        for (src, dst) in pairs.iter().take(14) {
            preview.push_str(&format!("{src}\n  → {dst}\n"));
        }
        if pairs.len() > 14 {
            preview.push_str(&format!("… 共 {} 个文件需要移动\n", pairs.len()));
        }
        preview.push_str("\n确认后将创建一次远端提交，可在“操作与回收站”撤销。");
        self.pending_rename = Some((mount, pairs));
        self.ask(
            "batch-rename-apply",
            "确认批量重命名",
            &preview,
            vec![],
            false,
            w,
            cx,
        );
        Ok(())
    }

    fn apply_pending_rename(&mut self, _cx: &mut Cx) -> Result<()> {
        let (m, pairs) = self
            .pending_rename
            .take()
            .context("没有待应用的重命名计划")?;
        ensure!(self.mount(true)?.key() == m.key(), "仓库已切换，请重新预览");
        let client = self.c.client(&m.account)?;
        let key = m.key();
        let data = self.data.clone();
        let payload = serde_json::json!({"changes": pairs});
        let count = pairs.len();
        self.work(
            "正在提交批量重命名…",
            move || {
                insight::check_journal(&data)?;
                client.change_files(&m.repo, &pairs, true)?;
                insight::add_operation(
                    &data,
                    "rename",
                    Some(&m),
                    &format!("批量重命名 · {count} 个文件"),
                    &payload,
                )?;
                let mut entries = client.list_files_with_dates(&m.repo)?;
                cache(&data, &m, Some(&entries))?;
                tree(&mut entries, &m.root);
                Ok(entries)
            },
            move |s, entries, cx| {
                if s.c.active == key {
                    s.seq += 1;
                    s.files = Arc::new(entries);
                    s.relist(cx);
                }
                s.analytics = None;
                s.refresh_operations();
                s.note(format!("批量重命名完成 · {count} 个文件"));
                Ok(())
            },
        );
        Ok(())
    }

    // ------------------------------------------------------------------
    // Cross-repository copy / move
    // ------------------------------------------------------------------

    pub(super) fn cross_targets(&self) -> Vec<Mount> {
        self.c
            .mounts
            .iter()
            .filter(|m| {
                !m.account.is_empty()
                    && self.c.accounts.iter().any(|a| a.id == m.account)
                    && self.current.as_ref().is_none_or(|cur| {
                        cur.repo.kind != m.repo.kind
                            || !cur.repo.id.eq_ignore_ascii_case(&m.repo.id)
                    })
            })
            .cloned()
            .collect()
    }

    pub(super) fn submit_copy_move_cross(
        &mut self,
        src: Mount,
        file: FileEntry,
        dst: Mount,
        dest: String,
        moving: bool,
    ) -> Result<()> {
        ensure!(
            !dst.public(),
            "目标必须是本机已保存凭据的可写账户仓库，不能是公共池"
        );
        ensure!(
            inside(&file.path, &src.root) && inside(&dest, &dst.root),
            "路径不在挂载范围内"
        );
        let src_client = self.c.client(&src.account)?;
        let dst_client = self.c.client(&dst.account)?;
        let dest_folder = parent(&dest).to_owned();
        let target_name = basename(&dest).to_owned();
        ensure!(!target_name.is_empty(), "目标名称无效");
        let selected = vec![file.path.clone()];
        let data = self.data.clone();
        let src_key = src.key();
        let dst_label = format!("{} / {}", dst.repo.kind, dst.repo.id);
        let message = if moving {
            "Move across repositories via ModelScope Manager"
        } else {
            "Copy across repositories via ModelScope Manager"
        };
        self.work(
            if moving {
                "正在跨仓库移动（先复制并校验，再删除源）…"
            } else {
                "正在跨仓库复制（复用已有 LFS 对象）…"
            },
            move || {
                insight::check_journal(&data)?;
                let report = src_client.copy_entries_to(
                    &src.repo,
                    "master",
                    &selected,
                    &dst_client,
                    &dst.repo,
                    &dest_folder,
                    CopyOptions {
                        overwrite: false,
                        move_source: moving,
                        message: message.into(),
                        target_name: Some(target_name),
                    },
                )?;
                insight::add_operation(
                    &data,
                    if moving { "move" } else { "copy" },
                    Some(&src),
                    &format!(
                        "跨仓库{} · {} · {} 个文件",
                        if moving { "移动" } else { "复制" },
                        dst_label,
                        report.files
                    ),
                    &serde_json::json!({
                        "target": dst_label,
                        "dest": dest,
                        "files": report.files,
                        "reused": report.reused,
                        "uploaded": report.uploaded,
                    }),
                )?;
                Ok(report)
            },
            move |s, report, _| {
                s.analytics = None;
                s.refresh_operations();
                s.note(format!(
                    "跨仓库完成：{} 个文件，{}；复用 {} 个对象，上传 {} 个对象{}",
                    report.files,
                    bytes(report.bytes),
                    report.reused,
                    report.uploaded,
                    if report.moved > 0 {
                        format!("，已删除 {} 个源文件", report.moved)
                    } else {
                        String::new()
                    }
                ));
                if moving
                    && let Some(m) = s.current.clone()
                    && m.key() == src_key
                {
                    s.load_listing(m, true);
                }
                Ok(())
            },
        );
        Ok(())
    }

    // ------------------------------------------------------------------
    // Recycle bin and operation undo
    // ------------------------------------------------------------------

    pub(super) fn submit_trash_delete(&mut self, m: Mount, _cx: &mut Cx) -> Result<()> {
        let client = self.c.client(&m.account)?;
        ensure!(!self.selected.is_empty(), "请先选择要删除的项目");
        let selected: Vec<String> = self
            .selected
            .iter()
            .filter_map(|i| self.files.get(*i))
            .map(|f| f.path.clone())
            .collect();
        let root = self
            .c
            .settings
            .trash_root
            .trim()
            .trim_matches('/')
            .to_owned();
        let root = if root.is_empty() {
            insight::DEFAULT_TRASH_ROOT.to_owned()
        } else {
            root
        };
        let date = insight::trash_date();
        let task = insight::trash_task_id();
        let pairs = insight::trash_pairs(&self.files, &selected, &root, &date, &task)?;
        let key = m.key();
        let data = self.data.clone();
        let count = pairs.len();
        let payload = serde_json::json!({
            "files": pairs.iter().map(|(src, dst)| serde_json::json!({"src": src, "dst": dst})).collect::<Vec<_>>()
        });
        self.work(
            "正在移入回收站…",
            move || {
                insight::check_journal(&data)?;
                client.change_files(&m.repo, &pairs, true)?;
                insight::add_operation(
                    &data,
                    "trash",
                    Some(&m),
                    &format!("移入回收站 · {count} 个文件"),
                    &payload,
                )?;
                let mut entries = client.list_files_with_dates(&m.repo)?;
                cache(&data, &m, Some(&entries))?;
                tree(&mut entries, &m.root);
                Ok(entries)
            },
            move |s, entries, cx| {
                if s.c.active == key {
                    s.seq += 1;
                    s.files = Arc::new(entries);
                    s.relist(cx);
                }
                s.analytics = None;
                s.refresh_operations();
                s.note(format!(
                    "已移入回收站 · {count} 个文件，可在“操作与回收站”恢复"
                ));
                Ok(())
            },
        );
        Ok(())
    }

    fn op_undo(&mut self, id: i64, _cx: &mut Cx) -> Result<()> {
        let rec = self
            .operations
            .iter()
            .find(|o| o.id == id)
            .cloned()
            .context("操作记录不存在，请刷新记录")?;
        ensure!(rec.state == 0, "该操作已处理");
        let payload: serde_json::Value =
            serde_json::from_str(&rec.payload).unwrap_or(serde_json::Value::Null);
        let is_trash = rec.kind == "trash";
        let pairs: Vec<(String, String)> = match rec.kind.as_str() {
            "rename" | "move" => {
                let changes: Vec<(String, String)> =
                    serde_json::from_value(payload["changes"].clone())
                        .context("操作记录缺少变更清单")?;
                changes.into_iter().rev().map(|(a, b)| (b, a)).collect()
            }
            "trash" => {
                let files: Vec<serde_json::Value> =
                    payload["files"].as_array().cloned().unwrap_or_default();
                let mut out = Vec::new();
                for f in files {
                    out.push((
                        f["dst"].as_str().context("记录缺少回收站路径")?.to_owned(),
                        f["src"].as_str().context("记录缺少原路径")?.to_owned(),
                    ));
                }
                out
            }
            _ => bail!("该操作不可撤销"),
        };
        ensure!(!pairs.is_empty(), "没有可恢复的文件");
        let repo = Repo::new(&rec.repo_id, &rec.repo_kind);
        let client = self.c.client(&rec.account)?;
        let data = self.data.clone();
        let rec_id = rec.id;
        let repo_id = rec.repo_id.clone();
        let repo_kind = rec.repo_kind.clone();
        self.work(
            "正在恢复 / 撤销操作…",
            move || {
                insight::check_journal(&data)?;
                client.change_files(&repo, &pairs, true)?;
                insight::set_operation_state(&data, rec_id, 1)?;
                Ok(())
            },
            move |s, _, _| {
                s.analytics = None;
                s.refresh_operations();
                s.note(if is_trash {
                    "已从回收站恢复文件"
                } else {
                    "已撤销操作"
                });
                if let Some(m) = s.current.clone()
                    && m.repo.id == repo_id
                    && m.repo.kind == repo_kind
                {
                    s.load_listing(m, true);
                }
                Ok(())
            },
        );
        Ok(())
    }

    fn op_purge(&mut self, id: i64, _cx: &mut Cx) -> Result<()> {
        let rec = self
            .operations
            .iter()
            .find(|o| o.id == id)
            .cloned()
            .context("操作记录不存在，请刷新记录")?;
        ensure!(
            rec.kind == "trash" && rec.state == 0,
            "只有未恢复的回收站批次可以彻底删除"
        );
        let pairs = op_files(&rec.payload);
        let paths: Vec<String> = pairs.into_iter().map(|(_, dst)| dst).collect();
        ensure!(
            !paths.is_empty() && paths.len() == rec.file_count,
            "回收站批次清单不完整"
        );
        let repo = Repo::new(&rec.repo_id, &rec.repo_kind);
        let client = self.c.client(&rec.account)?;
        let data = self.data.clone();
        let mount = Mount {
            account: rec.account.clone(),
            repo: repo.clone(),
            root: String::new(),
        };
        let count = paths.len();
        let rec_id = rec.id;
        let repo_id = rec.repo_id.clone();
        let repo_kind = rec.repo_kind.clone();
        self.work(
            "正在彻底删除回收站批次…",
            move || {
                insight::check_journal(&data)?;
                client.delete(&repo, &paths)?;
                insight::set_operation_state(&data, rec_id, 2)?;
                insight::add_operation(
                    &data,
                    "purge",
                    Some(&mount),
                    &format!("彻底删除回收站批次 · {count} 个文件"),
                    &serde_json::json!({}),
                )?;
                Ok(())
            },
            move |s, _, _| {
                s.analytics = None;
                s.refresh_operations();
                s.note("回收站批次已彻底删除");
                if let Some(m) = s.current.clone()
                    && m.repo.id == repo_id
                    && m.repo.kind == repo_kind
                {
                    s.load_listing(m, true);
                }
                Ok(())
            },
        );
        Ok(())
    }

    // ------------------------------------------------------------------
    // Duplicate cleanup
    // ------------------------------------------------------------------

    fn dedup_confirm(&mut self, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let analytics = self.analytics.as_ref().context("尚无分析结果")?;
        let plan = insight::dedup_plan(analytics, &self.c)?;
        let files: usize = plan.iter().map(|b| b.changes.len()).sum();
        let bytes_value: u64 = plan.iter().map(|b| b.bytes).sum();
        let mut info = format!(
            "将把 {files} 个重复副本移入回收站（每组保留最新的一份），逻辑上约释放 {}。\n只处理可写账户仓库；不可写仓库的重复组会被跳过。\n移入回收站只移动文件引用，可在“操作与回收站”恢复。\n\n",
            bytes(bytes_value)
        );
        for batch in plan.iter().filter(|b| !b.changes.is_empty()).take(6) {
            info.push_str(&format!(
                "{} · {} 个文件\n",
                batch.mount.repo.id,
                batch.changes.len()
            ));
        }
        if plan.len() > 6 {
            info.push_str(&format!("… 共 {} 个仓库\n", plan.len()));
        }
        self.pending_dedup = Some(plan);
        self.ask(
            "dedup-clean-confirm",
            "确认清理重复项",
            &info,
            vec![],
            true,
            w,
            cx,
        );
        Ok(())
    }

    fn dedup_run(&mut self, _cx: &mut Cx) -> Result<()> {
        let plan = self.pending_dedup.take().context("没有待执行的清理计划")?;
        let c = self.c.clone();
        let data = self.data.clone();
        self.work(
            "正在核验重复文件并移入回收站…",
            move || {
                insight::check_journal(&data)?;
                let mut heads = Vec::new();
                for batch in &plan {
                    let mount = &batch.mount;
                    let client = c.client(&mount.account)?;
                    let head = client.master_revision(&mount.repo)?;
                    batch.verify(&client.list_files_at(&mount.repo, &head)?)?;
                    heads.push(head);
                }
                let mut moved = 0usize;
                for (batch, head) in plan.iter().zip(heads) {
                    let mount = &batch.mount;
                    let pairs = &batch.changes;
                    if pairs.is_empty() { continue; }
                    let client = c.client(&mount.account)?;
                    client.change_files_at(&mount.repo, pairs, true, Some(&head))?;
                    let payload = serde_json::json!({
                        "files": pairs.iter().map(|(src, dst)| serde_json::json!({"src": src, "dst": dst})).collect::<Vec<_>>()
                    });
                    insight::add_operation(
                        &data,
                        "trash",
                        Some(mount),
                        &format!("清理重复项 · {} 个文件", pairs.len()),
                        &payload,
                    )?;
                    moved += pairs.len();
                    let revision = client.master_revision(&mount.repo)?;
                    let entries = client.list_files_at(&mount.repo, &revision)?;
                    cache(&data, mount, Some(&entries))?;
                }
                Ok(moved)
            },
            move |s, moved, _| {
                s.analytics = None;
                s.refresh_analytics();
                s.refresh_operations();
                s.note(format!("已清理 {moved} 个重复副本，移入回收站"));
                if let Some(m) = s.current.clone() {
                    s.load_listing(m, true);
                }
                Ok(())
            },
        );
        Ok(())
    }

    // ------------------------------------------------------------------
    // Smart folders
    // ------------------------------------------------------------------

    pub(super) fn apply_smart(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let Some(folder) = self.c.smart.get(index).cloned() else {
            return;
        };
        self.query
            .update(cx, |input, cx| input.set_value(folder.query, w, cx));
        if self.page != 2 {
            self.go(2);
        }
        self.load_search(cx);
        self.search_now(cx);
    }

    pub(super) fn remove_smart(&mut self, index: usize) {
        if index < self.c.smart.len() {
            self.c.smart.remove(index);
            self.save();
            self.note("已移除智能文件夹");
        }
    }

    // ------------------------------------------------------------------
    // Dispatch
    // ------------------------------------------------------------------

    pub(super) fn insight_action(
        &mut self,
        id: &'static str,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        match id {
            "analytics-refresh" => self.refresh_analytics(),
            "batch-rename" => self.begin_batch_rename(w, cx)?,
            "snapshot-new" => {
                let m = self.mount(false)?;
                let info = format!(
                    "把当前 master 提交 {} 保存为本地快照书签。\n快照不修改远端分支或标签，只记录提交 ID 与备注；以后可在“版本与快照”中浏览文件或恢复单个文件。",
                    short_id(&self.history.master)
                );
                ensure!(
                    self.history.key == m.key() && !self.history.master.is_empty(),
                    "请等待历史加载完成"
                );
                self.history.snapshot_rev.clone_from(&self.history.master);
                self.ask(
                    "snapshot-new",
                    "新建快照书签",
                    &info,
                    vec![("快照名称", String::new()), ("备注（可选）", String::new())],
                    false,
                    w,
                    cx,
                );
            }
            "history-refresh" => {
                if let Some(m) = self.current.clone() {
                    self.load_history(&m, cx);
                }
            }
            "dedup-clean" => self.dedup_confirm(w, cx)?,
            "operations-refresh" => {
                self.refresh_operations();
            }
            "smart-save" => {
                ensure!(
                    !self.query.read(cx).value().trim().is_empty(),
                    "请先在搜索框输入查询条件"
                );
                self.ask(
                    "smart-save",
                    "保存为智能文件夹",
                    "保存当前查询条件；之后点击搜索页的智能文件夹即可重新执行。",
                    vec![("名称", String::new())],
                    false,
                    w,
                    cx,
                );
            }
            _ => bail!("无法执行该操作"),
        }
        self.save();
        Ok(())
    }

    pub(super) fn insight_submit(
        &mut self,
        id: &'static str,
        v: &[String],
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<bool> {
        match id {
            "batch-rename" => {
                self.submit_batch_rename(v, w, cx)?;
                Ok(true)
            }
            "batch-rename-apply" => {
                self.apply_pending_rename(cx)?;
                Ok(true)
            }
            "snapshot-new" => {
                self.submit_snapshot(v, cx)?;
                Ok(true)
            }
            "history-restore" => {
                self.submit_restore(cx)?;
                Ok(true)
            }
            "purge-op" => {
                let id = self.pending_op.take().context("未选择回收站批次")?;
                self.op_purge(id, cx)?;
                Ok(true)
            }
            "dedup-clean-confirm" => {
                self.dedup_run(cx)?;
                Ok(true)
            }
            "smart-save" => {
                let name = v.first().map(|s| s.trim()).unwrap_or("");
                ensure!(!name.is_empty(), "请输入智能文件夹名称");
                let query = self.query.read(cx).value().trim().to_owned();
                ensure!(!query.is_empty(), "搜索条件为空");
                if let Some(existing) = self.c.smart.iter_mut().find(|f| f.name == name) {
                    existing.query = query;
                } else {
                    self.c.smart.push(SmartFolder {
                        name: name.to_owned(),
                        query,
                    });
                }
                self.save();
                self.note("已保存智能文件夹");
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

fn section_label(text: &str, p: &Palette) -> Div {
    txt(text.to_owned(), 12., p.muted).mt_2()
}

fn metric_card(label: &str, value: String, sub: String, p: &Palette) -> Div {
    col()
        .flex_1()
        .min_w(px(165.))
        .p_3()
        .rounded_lg()
        .bg(rgb(p.panel))
        .border_1()
        .border_color(rgb(p.line))
        .gap_1()
        .child(txt(label.to_owned(), 12., p.muted))
        .child(strong(value, 20., p.fg))
        .child(txt(sub, 11., p.muted))
}

impl Manager {
    pub(super) fn storage_view(&self, cx: &Cx) -> Stateful<Div> {
        let p = self.pal(cx);
        let mut d = col()
            .id("storage-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_6()
            .py_4()
            .gap_3();
        let Some(a) = &self.analytics else {
            return d.child(
                col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(ico("chart-pie", 40., p.accent))
                    .child(txt(
                        i18n::tr(
                            if self.analytics_loading {
                                "正在分析本地索引…"
                            } else {
                                "尚无分析结果，点击右上角“重新分析”"
                            }
                            .into(),
                        ),
                        14.,
                        p.muted,
                    )),
            );
        };
        let lfs_pct = if a.size > 0 {
            a.lfs_size as f64 * 100.0 / a.size as f64
        } else {
            0.0
        };
        d = d.child(
            row()
                .gap_3()
                .flex_wrap()
                .child(metric_card(
                    "文件（不含回收站）",
                    a.files.to_string(),
                    format!("{} 个目录", a.dirs),
                    &p,
                ))
                .child(metric_card(
                    "逻辑容量",
                    bytes(a.size),
                    format!("LFS {} · {:.1}%", bytes(a.lfs_size), lfs_pct),
                    &p,
                ))
                .child(metric_card(
                    "重复可省（逻辑）",
                    bytes(a.duplicate_bytes),
                    format!("{} 组 · {} 个文件", a.duplicates.len(), a.duplicate_files),
                    &p,
                ))
                .child(metric_card(
                    "回收站",
                    bytes(a.trash_size),
                    format!("{} 个文件待恢复或清理", a.trash_files),
                    &p,
                ))
                .child(metric_card(
                    "健康提示",
                    format!("{} 缺哈希", a.no_hash),
                    format!("{} 缺日期 · {} 深层路径", a.no_date, a.deep),
                    &p,
                )),
        );
        if self.analytics_loading {
            d = d.child(txt("正在后台刷新分析…", 12., p.muted));
        }
        d = d.child(
            row()
                .gap_2()
                .items_center()
                .child(strong("仓库用量", 16., p.fg))
                .child(spacer())
                .child(txt(
                    format!("基于本地索引 · {}", fmt_ts(a.generated_at)),
                    11.,
                    p.muted,
                )),
        );
        if a.repos.is_empty() {
            d = d.child(txt(
                "本地索引为空。请先在资源管理或“更新索引”同步仓库。",
                13.,
                p.muted,
            ));
        }
        let max_repo = a.repos.iter().map(|r| r.size).max().unwrap_or(0).max(1);
        for r in a.repos.iter().take(24) {
            let ratio = (r.size as f64 / max_repo as f64) as f32;
            let pct = if r.size > 0 {
                r.lfs_size as f64 * 100.0 / r.size as f64
            } else {
                0.0
            };
            d = d.child(
                row()
                    .gap_3()
                    .items_center()
                    .h(px(44.))
                    .px_2()
                    .rounded_md()
                    .hover(move |e| e.bg(rgb(p.hover)))
                    .child(
                        col()
                            .w(px(255.))
                            .min_w_0()
                            .child(txt(r.repo_label.clone(), 13., p.fg).truncate())
                            .child(
                                txt(format!("{} · {}", r.label, r.mount_key), 10., p.muted)
                                    .truncate(),
                            ),
                    )
                    .child(
                        row()
                            .w(px(210.))
                            .h(px(7.))
                            .bg(rgb(p.hover))
                            .rounded_full()
                            .child(
                                div()
                                    .w(px((ratio * 210.0).max(2.0)))
                                    .h(px(7.))
                                    .rounded_full()
                                    .bg(rgb(p.accent)),
                            ),
                    )
                    .child(txt(bytes(r.size), 12., p.fg).w(px(88.)))
                    .child(txt(format!("{} 个文件", r.files), 12., p.muted).w(px(90.)))
                    .child(txt(format!("LFS {:.0}%", pct), 12., p.muted).w(px(74.)))
                    .child(
                        txt(
                            format!("缺哈希 {} · 缺日期 {}", r.no_hash, r.no_date),
                            11.,
                            p.muted,
                        )
                        .flex_1(),
                    )
                    .when(r.trash_files > 0, |e| {
                        e.child(txt(format!("回收站 {}", r.trash_files), 11., p.muted))
                    }),
            );
        }
        d = d.child(section_label("扩展名分布（按逻辑容量）", &p));
        let max_ext = a.extensions.first().map(|e| e.size).unwrap_or(0).max(1);
        for e in &a.extensions {
            let ratio = (e.size as f64 / max_ext as f64) as f32;
            let label = if e.ext == "(none)" {
                "无扩展名".to_string()
            } else {
                format!(".{}", e.ext)
            };
            d = d.child(
                row()
                    .gap_3()
                    .items_center()
                    .h(px(28.))
                    .child(txt(label, 12., p.fg).w(px(95.)).truncate())
                    .child(
                        row()
                            .w(px(260.))
                            .h(px(6.))
                            .bg(rgb(p.hover))
                            .rounded_full()
                            .child(
                                div()
                                    .w(px((ratio * 260.0).max(2.0)))
                                    .h(px(6.))
                                    .rounded_full()
                                    .bg(rgb(p.accent)),
                            ),
                    )
                    .child(txt(bytes(e.size), 12., p.fg).w(px(88.)))
                    .child(txt(format!("{} 个文件", e.files), 12., p.muted)),
            );
        }
        d = d.child(section_label("最大的文件（点击定位）", &p));
        for (i, f) in a.largest.iter().enumerate() {
            let mount = f.mount.clone();
            let path = f.path.clone();
            d = d.child(
                row()
                    .id(("largest-file", i))
                    .gap_2()
                    .items_center()
                    .h(px(32.))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |e| e.bg(rgb(p.hover)))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.find.update(cx, |v, cx| v.set_value("", w, cx));
                        s.open(mount.clone(), false, cx);
                        s.folder = parent(&path).into();
                        s.locate = Some(path.clone());
                        s.relist(cx);
                        cx.notify()
                    }))
                    .child(ico("file", 14., p.accent))
                    .child(txt(if f.lfs { "LFS" } else { "Git" }, 11., p.muted))
                    .child(txt(f.path.clone(), 12., p.fg).flex_1().min_w_0().truncate())
                    .child(txt(bytes(f.size), 12., p.muted).w(px(90.)))
                    .child(
                        txt(
                            format!("{} / {}", f.mount.repo.kind, f.mount.repo.id),
                            11.,
                            p.muted,
                        )
                        .w(px(230.))
                        .truncate(),
                    ),
            );
        }
        d = d.child(
            row()
                .gap_2()
                .items_center()
                .child(strong(
                    format!(
                        "重复文件 · {} 组 · 逻辑可省 {}",
                        a.duplicates.len(),
                        bytes(a.duplicate_bytes)
                    ),
                    16.,
                    p.fg,
                ))
                .child(spacer())
                .when(!a.duplicates.is_empty(), |r| {
                    r.child(self.btn(
                        "清理重复项（保留每组最新）",
                        "trash",
                        "dedup-clean",
                        true,
                        cx,
                    ))
                }),
        );
        if a.duplicates.is_empty() {
            d = d.child(txt("未发现 SHA-256 完全相同的重复组。", 13., p.muted));
        }
        for (i, g) in a.duplicates.iter().take(14).enumerate() {
            let f0 = &g.files[0];
            d = d.child(
                col()
                    .id(("dup-group", i))
                    .gap_1()
                    .pb_2()
                    .border_b_1()
                    .border_color(rgb(p.line))
                    .child(
                        row()
                            .gap_2()
                            .items_center()
                            .child(txt(
                                format!("{} × {}", bytes(g.size), g.files.len()),
                                13.,
                                p.fg,
                            ))
                            .child(txt(format!("sha256 {}", short_id(&g.sha256)), 11., p.muted)),
                    )
                    .child(
                        txt(
                            format!(
                                "{}  ·  {} / {}",
                                f0.path, f0.mount.repo.kind, f0.mount.repo.id
                            ),
                            11.,
                            p.muted,
                        )
                        .truncate(),
                    )
                    .when(g.files.len() > 1, |c| {
                        c.child(txt(
                            format!("+ {} 个较早副本（同名或不同目录）", g.files.len() - 1),
                            11.,
                            p.muted,
                        ))
                    }),
            );
        }
        if a.duplicates.len() > 14 {
            d = d.child(txt(
                format!("… 仅显示前 14 组，共 {} 组", a.duplicates.len()),
                12.,
                p.muted,
            ));
        }
        d = d.child(section_label("健康提示", &p));
        d = d
            .child(txt(
                format!(
                    "缺少 SHA-256 的文件 {} 个（普通 Git 文件可能没有服务端哈希，不等同于损坏）。",
                    a.no_hash
                ),
                12.,
                p.muted,
            ))
            .child(txt(
                format!(
                    "缺少提交时间的文件 {} 个；目录层级超过 8 的文件 {} 个。",
                    a.no_date, a.deep
                ),
                12.,
                p.muted,
            ))
            .child(txt(
                "重复容量是逻辑值：底层 LFS 对象通常已去重，删除副本不一定释放同等物理空间。",
                12.,
                p.muted,
            ));
        d
    }

    fn history_row(&self, index: usize, p: Palette, cx: &Cx) -> Div {
        let h = &self.history;
        let line = row().w_full().h(px(46.)).items_center().pr(px(16.));
        let (rev, title, detail) = match h.rows[index] {
            HistoryRow::Label(label) => return line.child(txt(label, 12., p.muted)),
            HistoryRow::Snapshot(i) => {
                let snap = &h.snapshots[i];
                let id = snap.id;
                let rev = snap.revision.clone();
                return line
                    .gap_2()
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(txt(snap.name.clone(), 13., p.fg).truncate())
                            .child(
                                txt(
                                    format!(
                                        "{} · {} · {}",
                                        short_id(&rev),
                                        fmt_ts(snap.ts),
                                        snap.note
                                    ),
                                    11.,
                                    p.muted,
                                )
                                .truncate(),
                            ),
                    )
                    .child(
                        txt("浏览", 12., p.accent)
                            .id(("snap-open", id as u64))
                            .debug_selector(|| format!("snap-open-{id}"))
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |s, _, _, cx| s.history_browse(rev.clone(), cx)),
                            ),
                    )
                    .child(
                        txt("删除", 12., p.red)
                            .id(("snap-delete", id as u64))
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |s, _, _, cx| s.history_remove_snapshot(id, cx)),
                            ),
                    );
            }
            HistoryRow::Revision(i) => {
                let r = &h.revisions[i];
                let rev = if r.commit_id.len() == 40 {
                    r.commit_id.clone()
                } else if r.kind == "tag" {
                    format!("refs/tags/{}", r.name)
                } else if r.name == "master" && !h.master.is_empty() {
                    h.master.clone()
                } else {
                    format!("refs/heads/{}", r.name)
                };
                let kind = if r.kind == "tag" { "标签" } else { "分支" };
                let detail = if r.created_at > 0 {
                    fmt_ts(r.created_at)
                } else {
                    String::new()
                };
                (rev, format!("{kind} · {}", r.name), detail)
            }
            HistoryRow::Commit(i) => {
                let c = &h.commits[i];
                (
                    c.id.clone(),
                    c.subject.clone(),
                    format!(
                        "{} · {} · {} 个路径",
                        short_id(&c.id),
                        fmt_ts(c.timestamp),
                        c.paths.len()
                    ),
                )
            }
        };
        let selected = h.browse_rev == rev;
        line.child(
            row()
                .id(("history-entry", index))
                .w_full()
                .h_full()
                .items_center()
                .gap_2()
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |e| e.bg(rgb(p.hover)))
                .hover(move |e| e.bg(rgb(p.hover)))
                .on_click(cx.listener(move |s, _, _, cx| s.history_browse(rev.clone(), cx)))
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .child(txt(title, 13., p.fg).truncate())
                        .when(!detail.is_empty(), |e| {
                            e.child(txt(detail, 11., p.muted).truncate())
                        }),
                )
                .child(ico("chevron-right", 14., p.muted)),
        )
    }

    pub(super) fn history_view(&self, cx: &Cx) -> Div {
        let p = self.pal(cx);
        let Some(m) = &self.current else {
            return col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_3()
                .child(ico("clock", 40., p.accent))
                .child(txt(
                    "在资源管理中选择一个仓库目录，再查看版本、快照与提交历史。",
                    14.,
                    p.muted,
                ));
        };
        let h = &self.history;
        let mut d = col().flex_1().min_h_0().p_5().gap_2();
        let repo_label = format!("{} / {}", m.repo.kind, m.repo.id);
        let mut head = row()
            .gap_3()
            .items_center()
            .child(strong(repo_label, 17., p.fg));
        if let Some(meta) = &h.meta {
            head = head.child(txt(
                format!(
                    "{} · {} · {} 次下载 · {}",
                    if meta.private { "私有" } else { "公开" },
                    if meta.license.is_empty() {
                        "许可未标注"
                    } else {
                        meta.license.as_str()
                    },
                    meta.downloads,
                    bytes(meta.file_size)
                ),
                12.,
                p.muted,
            ));
        }
        d = d.child(head);
        if let Some(meta) = &h.meta
            && !meta.description.is_empty()
        {
            d = d.child(txt(meta.description.clone(), 12., p.muted).max_w(px(920.)));
        }
        let left = col()
            .w(px(364.))
            .flex_none()
            .h_full()
            .gap_2()
            .child(Input::new(&self.history_query).cleanable(true))
            .child(
                col()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .debug_selector(|| "history-left-list".into())
                    .child(
                        uniform_list(
                            "history-side",
                            h.rows.len(),
                            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                                range.map(|i| s.history_row(i, p, cx)).collect()
                            }),
                        )
                        .track_scroll(&h.side_scroll)
                        .flex_1()
                        .min_h_0(),
                    )
                    .child(Scrollbar::vertical(&h.side_scroll).mode(ScrollbarMode::Always)),
            );
        let mut right = col().flex_1().min_w_0().min_h_0().h_full().gap_2();
        if h.browse_rev.is_empty() {
            right = right.child(
                col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(ico("clock", 38., p.accent))
                    .child(txt(
                        "选择快照、分支、标签或提交，浏览该版本的文件。",
                        13.,
                        p.muted,
                    )),
            );
        } else {
            let total = h.browse_files.len();
            let count = h.file_hits.as_ref().map_or(total, Vec::len);
            right = right
                .child(Input::new(&self.history_path).cleanable(true))
                .child(
                    row()
                        .items_center()
                        .gap_2()
                        .flex_none()
                        .child(strong(
                            format!("版本 {}", short_id(&h.browse_rev)),
                            14.,
                            p.fg,
                        ))
                        .child(txt(
                            if h.browse_task.is_some() || h.filter_task.is_some() {
                                String::new()
                            } else if h.file_hits.is_some() {
                                format!("{count} / {total} 个文件")
                            } else {
                                format!("{total} 个文件")
                            },
                            12.,
                            p.muted,
                        ))
                        .child(spacer())
                        .child(txt("恢复会覆盖同名文件并创建新提交", 11., p.muted).truncate()),
                );
            let message = if h.browse_task.is_some() {
                "正在读取版本文件清单…"
            } else if h.browse_failed {
                "读取失败，请重新点击该版本。"
            } else if h.filter_task.is_some() {
                "正在搜索…"
            } else if total == 0 {
                "该版本在当前挂载目录下没有文件。"
            } else if count == 0 {
                "没有匹配的文件。"
            } else {
                ""
            };
            if !message.is_empty() {
                right = right.child(txt(message, 12., p.muted));
            } else {
                right = right.child(
                    col()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .debug_selector(|| "history-right-list".into())
                        .child(
                            uniform_list(
                                "history-files",
                                count,
                                cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                                    range
                                        .map(|row_index| {
                                            let i = s
                                                .history
                                                .file_hits
                                                .as_ref()
                                                .map_or(row_index, |hits| hits[row_index]);
                                            let f = &s.history.browse_files[i];
                                            row()
                                                .id(("history-file", i))
                                                .w_full()
                                                .gap_2()
                                                .items_center()
                                                .h(px(30.))
                                                .pl_2()
                                                .pr(px(18.))
                                                .rounded_md()
                                                .hover(move |e| e.bg(rgb(p.hover)))
                                                .child(
                                                    txt(f.path.clone(), 12., p.fg)
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate(),
                                                )
                                                .child(txt(bytes(f.size), 11., p.muted).w(px(78.)))
                                                .child(
                                                    txt(
                                                        if f.lfs { "LFS" } else { "Git" },
                                                        11.,
                                                        p.muted,
                                                    )
                                                    .w(px(30.)),
                                                )
                                                .child(
                                                    txt("恢复", 12., p.accent)
                                                        .id(("history-restore", i))
                                                        .debug_selector(|| {
                                                            format!("history-restore-{i}")
                                                        })
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(
                                                            move |s, _, w, cx| {
                                                                s.history_restore_ask(i, w, cx);
                                                                cx.notify()
                                                            },
                                                        )),
                                                )
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .track_scroll(&h.file_scroll)
                            .flex_1()
                            .min_h_0(),
                        )
                        .child(Scrollbar::vertical(&h.file_scroll).mode(ScrollbarMode::Always)),
                );
            }
        }
        d.child(
            row()
                .gap_4()
                .flex_1()
                .min_h_0()
                .items_start()
                .child(left)
                .child(right),
        )
    }

    pub(super) fn operations_view(&self, cx: &Cx) -> Stateful<Div> {
        let p = self.pal(cx);
        let mut d = col()
            .id("operations-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_5()
            .gap_3();
        d = d.child(txt(
            "批量重命名、跨仓库移动和回收站批次只记录在本机 data/operations.sqlite3。撤销会在远端创建反向提交；“彻底删除”使用删除接口清理回收站文件，无法恢复。",
            12.,
            p.muted,
        ));
        if self.ops_loading && self.operations.is_empty() {
            return d.child(txt("正在读取操作记录…", 12., p.muted));
        }
        if self.operations.is_empty() {
            return d.child(
                col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(ico("trash", 38., p.accent))
                    .child(txt(
                        "还没有操作记录。删除文件会先进入回收站，批量整理和跨仓库操作也会记录在这里。",
                        14.,
                        p.muted,
                    )),
            );
        }
        for op in self.operations.iter().take(200) {
            let file_count = op.file_count;
            let show_undo = op.state == 0
                && file_count > 0
                && matches!(op.kind.as_str(), "trash" | "rename" | "move");
            let show_purge = show_undo && op.kind == "trash";
            let state_text = op_state_label(op);
            let state_color = if op.state == 0 { p.accent } else { p.muted };
            let repo_label = if op.repo_id.is_empty() {
                String::new()
            } else {
                format!("{} / {}", op.repo_kind, op.repo_id)
            };
            let mut row_el = row()
                .id(("operation", op.id as u64))
                .gap_3()
                .items_center()
                .min_h(px(46.))
                .px_2()
                .rounded_md()
                .border_b_1()
                .border_color(rgb(p.line))
                .child(
                    txt(
                        match op.kind.as_str() {
                            "rename" => "重命名",
                            "move" => "移动",
                            "copy" => "复制",
                            "trash" => "回收站",
                            "restore" => "恢复",
                            "purge" => "已清除",
                            _ => "操作",
                        },
                        11.,
                        p.muted,
                    )
                    .w(px(52.)),
                )
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .child(txt(op.title.clone(), 13., p.fg).truncate())
                        .child(
                            txt(
                                format!(
                                    "{} · {}{}",
                                    fmt_ts(op.ts),
                                    repo_label,
                                    if file_count > 0 {
                                        format!(" · {file_count} 个文件")
                                    } else {
                                        String::new()
                                    }
                                ),
                                11.,
                                p.muted,
                            )
                            .truncate(),
                        ),
                )
                .child(txt(state_text, 11., state_color).w(px(108.)));
            if show_undo {
                let id = op.id;
                let is_trash = op.kind == "trash";
                row_el = row_el.child(
                    txt(if is_trash { "恢复" } else { "撤销" }, 12., p.accent)
                        .id(("op-undo", id as u64))
                        .cursor_pointer()
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Err(e) = s.op_undo(id, cx) {
                                s.error(e);
                            }
                            cx.notify()
                        })),
                );
            }
            if show_purge {
                let id = op.id;
                row_el = row_el.child(
                    txt("彻底删除", 12., p.red)
                        .id(("op-purge", id as u64))
                        .cursor_pointer()
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.pending_op = Some(id);
                            s.ask(
                                "purge-op",
                                "彻底删除回收站批次",
                                &format!(
                                    "将永久删除该回收站批次中的 {file_count} 个文件，无法恢复。"
                                ),
                                vec![],
                                true,
                                w,
                                cx,
                            );
                            cx.notify()
                        })),
                );
            }
            d = d.child(row_el);
        }
        d
    }
}
