use super::*;
use operations::{reader, safe_path};

impl Manager {
    pub(crate) fn filter_comparison(&mut self, cx: &mut Cx) {
        let q = self.compare_query.read(cx).value().trim().to_lowercase();
        let ui = &mut self.compare;
        ui.visible.clear();
        ui.scope.clear();
        ui.selection.clear();
        ui.anchor = 0;
        ui.scroll = Default::default();
        cx.notify();
        let Some(result) = &ui.result else { return };
        if !ui.folder.is_empty() && !result.index.contains_key(&ui.folder) {
            ui.folder.clear();
        }
        let flat = !q.is_empty() || ui.filter != 0;
        let mut children = HashMap::<&str, Vec<usize>>::new();
        for (i, row) in result.rows.iter().enumerate() {
            if !inside(&row.key, &ui.folder) || under(&ui.excluded, &row.key) {
                continue;
            }
            if flat
                && ((row.dir() && row.kind != Diff::Conflict)
                    || (!q.is_empty() && !row.name().to_lowercase().contains(&q))
                    || !match ui.filter {
                        1 => row.kind != Diff::Same,
                        2 => row.kind == Diff::Left,
                        3 => row.kind == Diff::Right,
                        4 => row.kind == Diff::Same,
                        5 => row.kind == Diff::Unknown,
                        _ => true,
                    })
            {
                continue;
            }
            ui.scope.push(i);
            if flat {
                ui.visible.push(i);
            } else {
                let dir = parent(&row.key);
                if dir == ui.folder || ui.expanded.contains(dir) {
                    children.entry(dir).or_default().push(i);
                }
            }
        }
        if flat {
            return;
        }
        let mut stack = Vec::new();
        let push = |dir: &str, stack: &mut Vec<usize>| {
            if let Some(items) = children.get(dir) {
                for folders in [false, true] {
                    stack.extend(
                        items
                            .iter()
                            .rev()
                            .copied()
                            .filter(|&i| result.rows[i].dir() == folders),
                    );
                }
            }
        };
        push(&ui.folder, &mut stack);
        while let Some(i) = stack.pop() {
            ui.visible.push(i);
            push(&result.rows[i].key, &mut stack);
        }
    }

    fn reselect_comparison(&mut self, keys: &HashSet<String>, cx: &mut Cx) {
        let scroll = self.compare.scroll.clone();
        self.filter_comparison(cx);
        let ui = &mut self.compare;
        let Some(result) = &ui.result else { return };
        ui.scroll = scroll;
        for (pos, &i) in ui.visible.iter().enumerate() {
            if keys.contains(&result.rows[i].key) {
                if ui.selection.is_empty() {
                    ui.anchor = pos;
                    ui.scroll.scroll_to_item(pos, ScrollStrategy::Center);
                }
                ui.selection.insert(i);
            }
        }
    }

    fn refresh_comparison(&mut self, selected_only: bool) {
        let ui = &mut self.compare;
        let previous = if selected_only {
            ui.result.take()
        } else {
            None
        };
        let keys: HashSet<_> = previous
            .as_ref()
            .map(|r| {
                ui.selection
                    .iter()
                    .map(|&i| r.rows[i].key.clone())
                    .collect()
            })
            .unwrap_or_default();
        ui.generation += 1;
        let generation = ui.generation;
        ui.dismiss();
        ui.result = None;
        ui.visible.clear();
        ui.selection.clear();
        ui.scope.clear();
        ui.loading = false;
        let [Some(left), Some(right)] = ui.ends.clone() else {
            return;
        };
        let fold = ui.fold_case;
        ui.loading = true;
        let cfg = self.c.clone();
        let data = self.data.clone();
        self.work(
            "正在比较目录…",
            move || {
                let res = scan(
                    &cfg,
                    &data,
                    [left, right],
                    fold,
                    previous.as_deref().map(|r| (r, &keys)),
                );
                Ok((res, keys))
            },
            move |s, (r, keys), cx| {
                if s.compare.generation != generation {
                    return Ok(());
                }
                s.compare.loading = false;
                let result = r?;
                s.compare.ends = result.ends.clone().map(Some);
                s.compare.result = Some(Arc::new(result));
                if keys.is_empty() {
                    s.filter_comparison(cx);
                } else {
                    s.reselect_comparison(&keys, cx);
                }
                s.note("目录比较完成");
                Ok(())
            },
        );
    }

    fn pick_folder(&mut self, side: usize, target: Option<Action>, w: &mut Window, cx: &mut Cx) {
        self.folder_query.update(cx, |q, cx| q.set_value("", w, cx));
        self.compare.picker = Some(Picker {
            side,
            target,
            repositories: self
                .c
                .mounts
                .iter()
                .map(|m| {
                    let account = self
                        .c
                        .accounts
                        .iter()
                        .find(|a| a.id == m.account)
                        .map(|a| a.label.as_str())
                        .unwrap_or("公共池");
                    format!(
                        "{account}  ·  {}  ·  {} /{}",
                        m.repo.kind, m.repo.id, m.root
                    )
                })
                .collect(),
            ..Default::default()
        });
        self.filter_cloud_dirs(cx);
    }

    pub(crate) fn filter_cloud_dirs(&mut self, cx: &mut Cx) {
        if let Some(p) = &mut self.compare.picker {
            let q = self.folder_query.read(cx).value().trim().to_lowercase();
            p.hits = p
                .names()
                .iter()
                .enumerate()
                .filter_map(|(i, n)| (q.is_empty() || n.to_lowercase().contains(&q)).then_some(i))
                .collect();
            p.scroll = Default::default();
            cx.notify();
        }
    }

    pub(super) fn choose_cloud_dir(
        &mut self,
        index: usize,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        let p = self.compare.picker.as_mut().context("请重新选择目录")?;
        let dir = if p.mount.is_some() {
            let name = p.names().get(index).context("目录已变化")?;
            join(&p.dir, name)
        } else {
            let m = self.c.mounts.get(index).context("挂载已移除")?.clone();
            ensure!(p.target.is_none() || !m.public(), "目标仓库只读");
            let root = m.root.clone();
            p.mount = Some(m);
            root
        };
        self.browse_cloud_dir(dir, w, cx)
    }

    pub(super) fn browse_cloud_dir(
        &mut self,
        dir: String,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        let p = self.compare.picker.as_mut().context("请重新选择目录")?;
        let m = p.mount.clone().context("请先选择仓库")?;
        ensure!(contains(&m.root, &dir), "目录超出挂载范围");
        if !dir.is_empty() {
            validate_path(&dir)?;
        }
        self.compare.picker_generation += 1;
        let generation = self.compare.picker_generation;
        p.dir.clone_from(&dir);
        p.error = None;
        let cached = p.levels.contains_key(&dir);
        p.loading = !cached;
        self.folder_query.update(cx, |q, cx| q.set_value("", w, cx));
        self.filter_cloud_dirs(cx);
        if cached {
            self.note("请选择云端目录");
            return Ok(());
        }
        let cfg = self.c.clone();
        self.work(
            "正在读取当前层的子目录…",
            move || {
                let read = || -> Result<_> {
                    let items = cfg
                        .client(&m.account)?
                        .list_children_at(&m.repo, "master", &dir)?;
                    Ok(child_folders(
                        &dir,
                        items,
                        cfg.settings.trash_root.trim_matches('/'),
                    ))
                };
                Ok(read())
            },
            move |s, dirs, cx| {
                if s.compare.picker_generation != generation {
                    return Ok(());
                }
                let Some(p) = &mut s.compare.picker else {
                    return Ok(());
                };
                if p.mount.is_none() {
                    return Ok(());
                }
                p.loading = false;
                match dirs {
                    Ok(names) => {
                        p.levels.insert(p.dir.clone(), names);
                    }
                    Err(err) => {
                        p.error = Some(err.to_string());
                        return Err(err);
                    }
                }
                s.filter_cloud_dirs(cx);
                s.note("请选择云端目录");
                Ok(())
            },
        );
        Ok(())
    }

    fn set_comparison_end(&mut self, end: Location, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let picker = self.compare.picker.take().context("请重新选择目录")?;
        if let Some(action) = picker.target {
            let side = 1 - picker.side;
            let result = self.compare.result()?;
            let mut ends = result.ends.clone();
            ends[picker.side] = end;
            let keys = self
                .compare
                .targets(false)?
                .into_iter()
                .map(|i| result.rows[i].key.clone())
                .collect::<Vec<_>>();
            let cfg = self.c.clone();
            let data = self.data.clone();
            let fold = self.compare.fold_case;
            let generation = self.compare.generation;
            self.compare.busy = true;
            self.work(
                "正在检查指定目标目录…",
                move || {
                    Ok((|| -> Result<_> {
                        let target = scan(&cfg, &data, ends, fold, None)?;
                        ensure!(
                            target.heads[side] == result.heads[side],
                            "来源仓库已变化，请重新比较"
                        );
                        let mut indices = Vec::new();
                        for key in keys {
                            let &i = target.index.get(&key).context("来源已变化")?;
                            if target.rows[i].sides[side].is_some() {
                                indices.push(i);
                            }
                        }
                        Ok((target, indices))
                    })())
                },
                move |s, res, cx| {
                    s.compare.busy = false;
                    if s.page == 9 && generation == s.compare.generation {
                        let (target, indices) = res?;
                        s.compare.plan(Arc::new(target), &indices, action)?;
                        s.note("请核对目标目录与变更清单");
                        cx.notify();
                    }
                    Ok(())
                },
            );
        } else {
            self.compare.ends[picker.side] = Some(end);
            self.compare.folder.clear();
            self.compare.expanded.clear();
            self.compare.ignored.clear();
            self.compare.excluded.clear();
            self.compare.filter = 0;
            self.compare_query
                .update(cx, |q, cx| q.set_value("", w, cx));
            self.refresh_comparison(false);
        }
        self.focus.focus(w, cx);
        Ok(())
    }

    fn comparison_write(
        &mut self,
        job: impl FnOnce(&Config, &Path) -> Result<()> + Send + 'static,
    ) {
        let cfg = self.c.clone();
        let data = self.data.clone();
        self.compare.busy = true;
        self.compare.dismiss();
        self.work(
            "正在更新目录…",
            move || Ok(job(&cfg, &data)),
            |s, res, _| {
                s.compare.busy = false;
                s.analytics = None;
                s.refresh_operations();
                if res.is_ok() {
                    s.refresh_comparison(false);
                    if let Some(m) = s.current.clone()
                        && s.compare
                            .ends
                            .iter()
                            .flatten()
                            .any(|e| matches!(e,Location::Cloud(x,_) if same_repo(x,&m)))
                    {
                        s.load_listing(m, true);
                    }
                } else {
                    s.compare.result = None;
                    s.compare.visible.clear();
                    s.compare.selection.clear();
                    s.compare.scope.clear();
                    res.context("操作中止，已完成的变更可能保留，请重新比较")?;
                }
                Ok(())
            },
        );
    }

    pub(crate) fn compare_submit(&mut self, id: &'static str, v: &[String]) -> Result<()> {
        ensure!(!self.compare.busy, "请等待当前操作完成");
        let ui = &self.compare;
        let result = ui.result()?;
        let s = ui.side;
        let name = v.first().cloned().unwrap_or_default();
        if id != "cmp-touch" {
            validate_path(&name)?;
            ensure!(
                !name.contains('/') && !protected(&name, ""),
                "请输入有效的单级名称"
            );
        }
        let rel = if id == "cmp-mkdir" {
            if ui.folder.is_empty() {
                String::new()
            } else {
                result.rel(result.index[&ui.folder], s)
            }
        } else {
            let i = ui.single()?;
            let key = &result.rows[i].key;
            ensure!(
                !under(&ui.ignored, key)
                    && !ui
                        .ignored
                        .iter()
                        .chain(&ui.excluded)
                        .any(|k| inside(k, key)),
                "所选范围包含忽略或排除的项目，请先重置筛选"
            );
            operations::check_local(&result, i, s)?;
            result.rows[i].file(s)?.path.clone()
        };
        self.comparison_write(move |cfg, data| {
            operations::edit(cfg, data, &result, s, &rel, id, &name)
        });
        Ok(())
    }

    pub(crate) fn compare_shortcut(&self, e: &KeyDownEvent) -> Option<&'static str> {
        let key = &e.keystroke;
        let m = key.modifiers;
        if self.compare.panel.is_some() || self.compare.picker.is_some() || self.popup.is_some() {
            return None;
        }
        Some(match (m.control, m.shift, key.key.as_str()) {
            (true, _, "a") => "cmp-all",
            (true, true, "r") => "cmp-mirror-r",
            (true, true, "l") => "cmp-mirror-l",
            (true, false, "r") => "cmp-copy-r",
            (true, false, "l") => "cmp-copy-l",
            (true, _, "c") => "cmp-name",
            (_, _, "enter") => "cmp-open",
            (_, _, "backspace") => "cmp-up",
            (_, _, "f2") => "cmp-rename",
            (_, true, "f5") => "cmp-refresh-selected",
            (_, false, "f5") => "cmp-refresh",
            (_, _, "f6") => "cmp-align",
            (_, _, "f7") => "cmp-diff",
            (_, _, "delete") => "cmp-delete",
            (_, _, "insert") => "cmp-mkdir",
            _ => return None,
        })
    }
    pub(crate) fn compare_action(
        &mut self,
        id: &'static str,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        use Action::*;
        if id == "cmp-close" {
            self.compare.dismiss();
            self.focus.focus(w, cx);
            return Ok(());
        }
        ensure!(!self.compare.busy, "请等待当前操作完成");
        let ui = &mut self.compare;
        let side = ui.side;
        let dest = 1 - side;
        match id {
            "cmp-cloud-l" | "cmp-cloud-r" => {
                self.pick_folder(usize::from(id == "cmp-cloud-r"), None, w, cx);
            }
            "cmp-local-l" | "cmp-local-r" | "cmp-browse-local" => {
                let side = usize::from(id == "cmp-local-r");
                let dialog = AsyncFileDialog::new().set_parent(w);
                Self::choose(w, cx, dialog.pick_folder(), move |s, f, w, cx| {
                    if id != "cmp-browse-local" {
                        s.compare.picker = Some(Picker {
                            side,
                            ..Default::default()
                        });
                    }
                    s.set_comparison_end(Location::Local(f.path().to_owned()), w, cx)
                });
            }
            "cmp-use-folder" => {
                let p = ui.picker.as_ref().context("未打开选择器")?;
                let m = p.mount.clone().context("请先选择仓库")?;
                ensure!(p.levels.contains_key(&p.dir), "请等待目录加载完成");
                let end = Location::Cloud(m, p.dir.clone());
                self.set_comparison_end(end, w, cx)?;
            }
            "cmp-picker-up" | "cmp-picker-retry" => {
                let p = ui.picker.as_ref().context("未打开选择器")?;
                let dir = if id == "cmp-picker-up" {
                    parent(&p.dir).to_owned()
                } else {
                    p.dir.clone()
                };
                self.browse_cloud_dir(dir, w, cx)?;
            }
            "cmp-mounts" => {
                let p = ui.picker.as_ref().context("未打开选择器")?;
                let (s, t) = (p.side, p.target);
                self.pick_folder(s, t, w, cx);
            }
            "cmp-swap" => {
                ui.ends.swap(0, 1);
                ui.side = dest;
                self.refresh_comparison(false);
            }
            "cmp-refresh" => self.refresh_comparison(false),
            "cmp-refresh-selected" => {
                ensure!(!ui.selection.is_empty(), "请选择项目");
                self.refresh_comparison(true);
            }
            "cmp-align" => {
                ui.fold_case = !ui.fold_case;
                ui.folder.clear();
                ui.expanded.clear();
                ui.excluded.clear();
                ui.ignored.clear();
                self.refresh_comparison(false);
            }
            "cmp-all" => ui.selection = ui.visible.iter().copied().collect(),
            "cmp-up" | "cmp-root" => {
                ui.folder = if id == "cmp-root" {
                    String::new()
                } else {
                    parent(&ui.folder).to_owned()
                };
                ui.filter = 0;
                self.compare_query
                    .update(cx, |q, cx| q.set_value("", w, cx));
                self.filter_comparison(cx);
            }
            "cmp-reset" => {
                ui.excluded.clear();
                ui.ignored.clear();
                ui.filter = 0;
                self.compare_query
                    .update(cx, |q, cx| q.set_value("", w, cx));
                self.filter_comparison(cx);
            }
            "cmp-apply" => {
                let (r, plan) = ui.preview.take().context("请先预览变更")?;
                let jobs = plan.into_jobs(&r)?;
                let count = self.queue.enqueue_many(jobs)?.len();
                self.compare.dismiss();
                self.jobs = self.queue.jobs();
                self.note(format!("已添加任务 · {count} 个批次，完成后请刷新比较"));
            }
            "cmp-sync" => {
                ui.sync_menu = true;
                self.popup = Some(w.mouse_position());
            }
            "cmp-copy-to" | "cmp-move-to" => {
                let result = ui.result()?;
                ensure!(
                    ui.targets(false)?
                        .iter()
                        .any(|&i| result.rows[i].sides[side].is_some()),
                    "当前侧未选择文件"
                );
                self.pick_folder(
                    dest,
                    Some(if id == "cmp-copy-to" {
                        Copy(side)
                    } else {
                        Move(side)
                    }),
                    w,
                    cx,
                );
            }
            "cmp-ignore" | "cmp-exclude" => {
                let r = ui.result()?;
                ensure!(!ui.selection.is_empty(), "请选择项目");
                for &i in &ui.selection {
                    let key = &r.rows[i].key;
                    if id == "cmp-exclude" {
                        ui.excluded.insert(key.clone());
                    } else if !ui.ignored.remove(key) {
                        ui.ignored.insert(key.clone());
                    }
                }
                self.filter_comparison(cx);
            }
            "cmp-report" => {
                let result = ui.result()?;
                let indices = ui.targets(true)?;
                let dialog = AsyncFileDialog::new()
                    .set_parent(w)
                    .set_file_name("comparison.html")
                    .add_filter("HTML", &["html"]);
                Self::choose(w, cx, dialog.save_file(), move |s, f, _, _| {
                    let path = f.path().to_owned();
                    s.work(
                        "正在写入报告…",
                        move || operations::report(&result, &indices, &path),
                        |s, (), _| {
                            s.note("比较报告已保存");
                            Ok(())
                        },
                    );
                    Ok(())
                });
            }
            "cmp-open" | "cmp-with" | "cmp-reveal" | "cmp-properties" | "cmp-name" | "cmp-path"
            | "cmp-mkdir" | "cmp-touch" | "cmp-rename" => self.compare_file_action(id, w, cx)?,
            "cmp-diff" | "cmp-verify" => self.compare_content(id == "cmp-diff")?,
            "cmp-queue-l" | "cmp-queue-r" => {
                let result = ui.result()?;
                let scope = ui.targets(true)?;
                let from = usize::from(id == "cmp-queue-l");
                let plan = Plan::build(&result, &scope, Copy(from))?;
                ensure!(
                    plan.overwrite == 0,
                    "所选范围包含覆盖项，请用复制并确认预览"
                );
                let cfg = self.c.clone();
                let queue = self.queue.clone();
                self.work(
                    "正在生成传输任务…",
                    move || {
                        let jobs = operations::jobs(&cfg, &result, from, &plan.copy[from])?;
                        Ok(queue.enqueue_many(jobs)?.len())
                    },
                    |s, count, _| {
                        s.note(format!("已添加任务 · {count} 个文件"));
                        Ok(())
                    },
                );
            }
            _ => {
                let action = match id {
                    "cmp-copy-l" => Copy(1),
                    "cmp-copy-r" => Copy(0),
                    "cmp-move" => Move(side),
                    "cmp-delete" => Delete(side),
                    "cmp-update-l" => Update(Some(1)),
                    "cmp-update-r" => Update(Some(0)),
                    "cmp-both" => Update(None),
                    "cmp-mirror-l" => Mirror(1),
                    "cmp-mirror-r" => Mirror(0),
                    _ => bail!("未知比较操作"),
                };
                let selection = ui.targets(matches!(action, Update(_) | Mirror(_)))?;
                ui.plan(ui.result()?, &selection, action)?;
            }
        }
        Ok(())
    }

    fn compare_file_action(&mut self, id: &'static str, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let ui = &mut self.compare;
        let result = ui.result()?;
        let s = ui.side;
        let end = &result.ends[s];
        if id == "cmp-mkdir" {
            ensure!(end.writable(), "该侧只读");
            self.ask(
                id,
                "新建文件夹",
                if matches!(end, Location::Cloud(..)) {
                    "在当前云端目录中添加 .gitkeep 以保存新目录。"
                } else {
                    "在当前本地目录中新建文件夹。"
                },
                vec![("文件夹名称", String::new())],
                false,
                w,
                cx,
            );
            return Ok(());
        }
        if matches!(id, "cmp-name" | "cmp-path") {
            let list = ui
                .selection
                .iter()
                .filter_map(|&i| result.rows[i].sides[s].as_ref())
                .map(|f| {
                    if id == "cmp-name" {
                        basename(&f.path).to_owned()
                    } else {
                        end.path(&f.path)
                    }
                })
                .collect::<Vec<_>>();
            ensure!(!list.is_empty(), "请选择非空侧");
            cx.write_to_clipboard(ClipboardItem::new_string(list.join("\n")));
            self.note("已复制到剪贴板");
            return Ok(());
        }
        let i = ui.single()?;
        let row = &result.rows[i];
        if id == "cmp-open" && row.dir() && row.kind != Diff::Conflict {
            ui.folder = row.key.clone();
            ui.filter = 0;
            self.compare_query
                .update(cx, |q, cx| q.set_value("", w, cx));
            self.filter_comparison(cx);
            return Ok(());
        }
        if id == "cmp-properties" {
            let mut text = String::new();
            for (side, end) in result.ends.iter().enumerate() {
                if let Some(f) = &row.sides[side] {
                    text.push_str(&format!(
                        "{}\n{}\n{} 字节    {}\nSHA-256  {}\n提交  {}\n\n",
                        end.label(),
                        f.path,
                        f.size,
                        local_time(&f.last_modified),
                        f.sha256,
                        result.heads[side]
                    ));
                }
            }
            self.ask("details", "两侧属性", &text, vec![], false, w, cx);
            return Ok(());
        }
        let f = row.file(s)?;
        match id {
            "cmp-rename" => {
                ensure!(end.writable(), "该侧只读");
                self.ask(
                    id,
                    "重命名",
                    &end.path(&f.path),
                    vec![("新名称", basename(&f.path).into())],
                    false,
                    w,
                    cx,
                );
            }
            "cmp-touch" => {
                ensure!(
                    matches!(end, Location::Local(_)) && !f.is_dir,
                    "仅本地文件可修改时间，云端使用提交时间"
                );
                self.ask(
                    id,
                    "更新修改时间",
                    &format!("将 {} 的修改时间设为现在", end.path(&f.path)),
                    vec![],
                    true,
                    w,
                    cx,
                );
            }
            "cmp-reveal" => match end {
                Location::Local(root) => cx.reveal_path(&safe_path(root, &f.path)?),
                Location::Cloud(m, _) => {
                    let path = end.path(&f.path);
                    let m = m.clone();
                    self.open(m, false, cx);
                    self.folder = if f.is_dir {
                        path
                    } else {
                        parent(&path).to_owned()
                    };
                    self.relist(cx);
                }
            },
            "cmp-open" => match end {
                Location::Local(root) => {
                    cx.open_with_system(display_path(&safe_path(root, &f.path)?));
                }
                Location::Cloud(m, _) => cx.open_url(&m.url(&end.path(&f.path), f.is_dir)),
            },
            "cmp-with" => {
                ensure!(!f.is_dir, "请选择文件");
                let cfg = self.c.clone();
                let side = s;
                Self::choose(
                    w,
                    cx,
                    AsyncFileDialog::new().set_parent(w).pick_file(),
                    move |s, file, _, _| {
                        let exe = file.path().to_owned();
                        s.work(
                            "正在准备文件…",
                            move || {
                                let f = result.rows[i].file(side)?;
                                let mut temp = None;
                                let path = match &result.ends[side] {
                                    Location::Local(root) => safe_path(root, &f.path)?,
                                    Location::Cloud(..) => {
                                        let dir = tempfile::tempdir()?;
                                        let path = safe_path(dir.path(), basename(&f.path))?;
                                        let mut out = fs::File::create_new(&path)?;
                                        let n = std::io::copy(
                                            &mut reader(&cfg, &result, i, side)?,
                                            &mut out,
                                        )?;
                                        ensure!(n == f.size, "文件未完整下载");
                                        temp = Some(dir);
                                        path
                                    }
                                };
                                std::process::Command::new(exe).arg(path).spawn()?;
                                Ok(temp)
                            },
                            |s, temp, _| {
                                s.compare.opened.extend(temp);
                                s.note("已交给所选程序，云端副本修改不会自动上传");
                                Ok(())
                            },
                        );
                        Ok(())
                    },
                );
            }
            _ => bail!("不支持的文件操作"),
        }
        Ok(())
    }
    fn compare_content(&mut self, show: bool) -> Result<()> {
        let r = self.compare.result()?;
        let scope = if show {
            vec![self.compare.single()?]
        } else {
            self.compare.targets(true)?
        };
        let cfg = self.c.clone();
        self.compare.busy = true;
        let generation = self.compare.generation;
        self.work(
            "正在按内容校验…",
            move || {
                Ok((|| -> Result<_> {
                    let mut lines = vec![];
                    let mut changes = vec![];
                    let mut buf = vec![0; 1024 * 1024];
                    let mut subtitle = String::new();
                    for i in scope {
                        let row = &r.rows[i];
                        if row.dir() || row.sides.iter().any(Option::is_none) {
                            continue;
                        }
                        let mut text = [String::new(), String::new()];
                        let mut hashes = [String::new(), String::new()];
                        let mut textual =
                            show && row.sides.iter().flatten().all(|f| f.size <= 512 * 1024);
                        for s in 0..2 {
                            let f = row.file(s)?;
                            let input = reader(&cfg, &r, i, s)?;
                            if textual {
                                let mut bytes = Vec::new();
                                input.take(f.size + 1).read_to_end(&mut bytes)?;
                                ensure!(bytes.len() as u64 == f.size, "文件大小发生变化");
                                hashes[s] = format!("{:x}", Sha256::digest(&bytes));
                                match String::from_utf8(bytes) {
                                    Ok(t) if !t.contains('\0') => text[s] = t,
                                    _ => textual = false,
                                }
                            } else {
                                hashes[s] = digest(input, f.size, &mut buf)?;
                            }
                            operations::check_local(&r, i, s)?;
                        }
                        if show {
                            subtitle = format!(
                                "{}    ·    {}\n左  {}\n右  {}",
                                row.name(),
                                if hashes[0] == hashes[1] {
                                    "内容一致"
                                } else {
                                    "内容不同"
                                },
                                hashes[0],
                                hashes[1]
                            );
                            if textual {
                                let diff = similar::TextDiff::configure()
                                    .timeout(Duration::from_millis(500))
                                    .diff_lines(&text[0], &text[1]);
                                let parts = [diff.old_slices(), diff.new_slices()];
                                for op in diff.ops() {
                                    let ranges = [op.old_range(), op.new_range()];
                                    for n in 0..ranges[0].len().max(ranges[1].len()) {
                                        let line = std::array::from_fn(|s| {
                                            let idx = ranges[s].start + n;
                                            if idx >= ranges[s].end {
                                                return String::new();
                                            }
                                            let line = parts[s][idx];
                                            let ending = if line.ends_with("\r\n") {
                                                " ↵"
                                            } else if line.ends_with('\n') {
                                                ""
                                            } else {
                                                " ⏹"
                                            };
                                            format!(
                                                "{:>4}  {}{}",
                                                idx + 1,
                                                line.trim_end_matches(['\r', '\n'])
                                                    .replace('\t', "    "),
                                                ending
                                            )
                                        });
                                        lines.push((line, op.tag() != similar::DiffTag::Equal));
                                    }
                                }
                            } else {
                                lines.push((
                                    ["二进制或超过 512 KiB".into(), "已流式比对完整内容".into()],
                                    hashes[0] != hashes[1],
                                ));
                            }
                        }
                        changes.push((i, hashes));
                    }
                    ensure!(!changes.is_empty(), "请选择两侧均存在的文件");
                    Ok((changes, subtitle, lines))
                })())
            },
            move |s, res, cx| {
                s.compare.busy = false;
                if generation != s.compare.generation {
                    return Ok(());
                }
                let (changes, subtitle, lines) = res?;
                let count = changes.len();
                let result = s
                    .compare
                    .result
                    .as_mut()
                    .map(Arc::make_mut)
                    .context("请重新比较")?;
                let selected = s
                    .compare
                    .selection
                    .iter()
                    .map(|&i| result.rows[i].key.clone())
                    .collect();
                for (i, hashes) in changes {
                    let row = &mut result.rows[i];
                    row.kind = if hashes[0] == hashes[1] {
                        Diff::Same
                    } else {
                        Diff::Different
                    };
                    for (entry, hash) in row.sides.iter_mut().zip(hashes) {
                        if let Some(e) = entry {
                            e.sha256 = hash
                        }
                    }
                }
                result.summarize();
                s.reselect_comparison(&selected, cx);
                if show && s.page == 9 {
                    s.compare.panel = Some(Panel {
                        title: "文件比较".into(),
                        subtitle,
                        lines,
                        scroll: Default::default(),
                    });
                }
                s.note(format!("已按内容比较 {count} 个文件"));
                Ok(())
            },
        );
        Ok(())
    }
}
