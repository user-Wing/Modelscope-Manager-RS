use super::*;

/// Files at or below this size are uploaded in shared commits (up to 100
/// actions per commit) instead of becoming one queue entry each.
const SMALL_BATCH_LIMIT: u64 = 4 * 1024 * 1024;

fn gather_upload_dir(
    local: &Path,
    remote: &str,
    small: &mut Vec<(PathBuf, String)>,
    large: &mut Vec<(PathBuf, String)>,
) -> Result<()> {
    for entry in fs::read_dir(local).with_context(|| format!("无法读取目录 {}", local.display()))?
    {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".msm-") && name.ends_with(".part") {
            continue;
        }
        let child_remote = join(remote, &name);
        validate_path(&child_remote)?;
        if kind.is_dir() {
            gather_upload_dir(&entry.path(), &child_remote, small, large)?;
        } else if kind.is_file() {
            let size = entry.metadata()?.len();
            if size <= SMALL_BATCH_LIMIT {
                small.push((entry.path(), child_remote));
            } else {
                large.push((entry.path(), child_remote));
            }
        }
    }
    Ok(())
}

impl Manager {
    // Running a Win32 modal loop inside a GPUI event handler re-enters App::update.
    pub(super) fn choose<T: 'static>(
        w: &Window,
        cx: &mut Cx,
        dialog: impl Future<Output = Option<T>> + 'static,
        selected: impl FnOnce(&mut Self, T, &mut Window, &mut Cx) -> Result<()> + 'static,
    ) {
        cx.spawn_in(w, async move |this, cx| {
            let Some(value) = dialog.await else { return };
            let _ = this.update_in(cx, |s, w, cx| {
                if let Err(err) = selected(s, value, w, cx) {
                    s.error(err);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn ask(
        &mut self,
        action: &'static str,
        title: &str,
        info: &str,
        fields: Vec<(&str, String)>,
        danger: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.popup = None;
        self.failure = false;
        let password_field = fields.iter().position(|(name, _)| name.contains("密码"));
        let fields: Vec<_> = fields
            .into_iter()
            .map(|(name, value)| {
                let ent = cx.new(|cx| {
                    InputState::new(w, cx)
                        .masked(name.contains("密码") || name.contains("Token"))
                        .default_value(value)
                });
                cx.subscribe_in(&ent, w, |s, _, ev, w, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        s.dispatch("ok", w, cx)
                    }
                })
                .detach();
                (i18n::tr(name.to_string()), ent)
            })
            .collect();
        if let Some((_, f)) = fields.first() {
            f.update(cx, |v, cx| v.focus(w, cx));
        }
        self.form = Some(Form {
            action,
            title: i18n::tr(title.into()),
            info: i18n::tr(info.into()),
            fields,
            password_field,
            danger,
        });
        cx.notify();
    }
    pub(super) fn mount(&self, write: bool) -> Result<Mount> {
        ensure!(self.archive.is_none(), "请先退出压缩包浏览");
        let m = self.current.clone().context("请在资源管理中选择仓库")?;
        ensure!(
            !write || !m.public(),
            "公共池为只读，请先添加有写权限的 Token 并打开其仓库"
        );
        Ok(m)
    }
    fn one(&self) -> Result<FileEntry> {
        ensure!(self.selected.len() == 1, "请选择一个项目");
        Ok(self.files[*self.selected.first().unwrap()].clone())
    }
    pub(super) fn upload_paths(&mut self, paths: Vec<PathBuf>) -> Result<()> {
        if self.page == 5 {
            return self.image_drop(paths);
        }
        self.upload_to(paths, self.folder.clone())
    }
    pub(super) fn upload_to(&mut self, paths: Vec<PathBuf>, folder: String) -> Result<()> {
        ensure!(self.page == 1, "请将文件拖入仓库目录或图床");
        let m = self.mount(true)?;
        ensure!(
            folder == m.root || inside(&folder, &m.root),
            "无法跳出当前挂载目录"
        );
        let q = self.queue.clone();
        let client = self.c.client(&m.account)?;
        self.work(
            "正在整理上传文件…",
            move || {
                let mut small: Vec<(PathBuf, String)> = Vec::new();
                let mut large: Vec<(PathBuf, String)> = Vec::new();
                let group = uuid::Uuid::new_v4().to_string();
                let upload = |local: &Path, remote: &str| {
                    let mut j = Job::upload(&m.account, &m.repo.kind, &m.repo.id, remote, local);
                    let relative = remote
                        .strip_prefix(&folder)
                        .unwrap_or(remote)
                        .trim_start_matches('/');
                    if let Some((dir, _)) = relative.rsplit_once('/') {
                        j.folder = Some((group.clone(), dir.into()));
                    }
                    j
                };
                for p in paths {
                    let name = p
                        .file_name()
                        .context("无效名称")?
                        .to_string_lossy()
                        .into_owned();
                    let remote = join(&folder, &name);
                    validate_path(&remote)?;
                    if p.is_dir() {
                        gather_upload_dir(&p, &remote, &mut small, &mut large)?;
                    } else if p.is_file() {
                        let size = p.metadata()?.len();
                        if size <= SMALL_BATCH_LIMIT {
                            small.push((p, remote));
                        } else {
                            large.push((p, remote));
                        }
                    }
                }
                let queued = large.len();
                if queued > 0 {
                    q.enqueue_many(
                        large
                            .into_iter()
                            .map(|(local, remote)| upload(&local, &remote))
                            .collect(),
                    )?;
                }
                let report = if small.is_empty() {
                    None
                } else {
                    let mut commits = 0;
                    for chunk in small.chunks(100) {
                        let records = chunk
                            .iter()
                            .map(|(local, remote)| -> Result<Job> {
                                let mut job = upload(local, remote);
                                job.total = local.metadata()?.len();
                                Ok(job)
                            })
                            .collect::<Result<Vec<_>>>()?;
                        commits += client
                            .upload_files_batch(&m.repo, chunk, |_| Ok(()))?
                            .commits;
                        q.record_uploads(records)
                            .context("已上传，但无法保存历史记录")?;
                    }
                    Some((small.len(), commits))
                };
                Ok((report, queued))
            },
            |s, (report, queued), cx| {
                s.analytics = None;
                let (mut parts, batched) = (Vec::new(), report.map_or(0, |r| r.0));
                if let Some((files, commits)) = report {
                    parts.push(format!(
                        "{} 个小文件已批量提交（{} 个提交）",
                        files, commits
                    ));
                }
                if queued > 0 {
                    parts.push(format!("{queued} 个大文件已加入传输队列"));
                }
                s.note(if parts.is_empty() {
                    "没有可上传的文件".into()
                } else {
                    parts.join("，")
                });
                if batched > 0 {
                    s.reload(cx);
                }
                Ok(())
            },
        );
        Ok(())
    }
    fn login(&mut self, account: Account) -> Result<()> {
        let client = account.client()?;
        self.work(
            "正在验证账户与读取仓库…",
            move || Ok((client.whoami()?, client.list_repos()?)),
            move |s, (name, repos), _| {
                let mut a = account;
                if a.label.is_empty() {
                    a.label = name.clone()
                }
                let id = a.id.clone();
                s.c.accounts.retain(|x| x.id != id);
                s.c.accounts.push(a);
                s.c.mounts.retain(|x| x.account != id);
                let n = repos.len();
                for repo in repos {
                    s.c.add_mount(Mount {
                        account: id.clone(),
                        repo,
                        root: String::new(),
                    })
                }
                if s.current.as_ref().is_some_and(|x| {
                    x.account == id && !s.c.mounts.iter().any(|m| m.key() == x.key())
                }) {
                    s.clear_current()
                }
                s.save();
                s.refresh_gateway()?;
                s.note(format!("{name} 已登录，共 {n} 个仓库"));
                s.go(1);
                Ok(())
            },
        );
        Ok(())
    }
    pub(super) fn clear_current(&mut self) {
        self.seq += 1;
        self.current = None;
        self.files = Default::default();
        self.folder.clear();
        self.visible.clear();
        self.selected.clear();
        self.archive = None;
        self.c.active.clear()
    }
    pub(super) fn navigate(&mut self, path: String, w: &mut Window, cx: &mut Cx) {
        self.locate = None;
        self.editing = false;
        self.focus.focus(w, cx);
        self.folder = path;
        self.find.update(cx, |i, cx| i.set_value("", w, cx));
        self.relist(cx);
        if self.grid && self.archive.is_none() {
            let _ = self.load_thumbs();
        }
        cx.notify()
    }
    pub(super) fn dispatch(&mut self, id: &'static str, w: &mut Window, cx: &mut Cx) {
        self.popup = None;
        if let Err(e) = self.action(id, w, cx) {
            self.error(e)
        }
        cx.notify()
    }
    pub(super) fn play_with(
        &mut self,
        program: PathBuf,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        let file = self.one()?;
        ensure!(preview::playable(&file), "仅支持播放音视频或图片");
        let mount = self.mount(false)?;
        let client = self.c.client(&mount.account)?;
        let launch = move |s: &mut Self, player: PathBuf| {
            s.work(
                "正在打开播放器…",
                move || integration::play(&player, &client, &mount.repo, &file.path, file.size),
                |s, _, _| {
                    s.note("已交给播放器");
                    Ok(())
                },
            );
        };
        if integration::is_executable(&program) {
            launch(self, program);
            return Ok(());
        }
        // 兼容 1.x 中已经移动的程序。只修复本次选中的条目，取消时不修改任何设置。
        let dialog = AsyncFileDialog::new().set_parent(w);
        #[cfg(windows)]
        let dialog = dialog.add_filter("应用程序", &["exe"]);
        Self::choose(w, cx, dialog.pick_file(), move |s, file, _, _| {
            let path = PathBuf::from(file);
            ensure!(integration::is_executable(&path), "请选择有效的播放器程序");
            if program.as_os_str().is_empty() {
                s.c.settings.select_player(path.clone());
            } else {
                let mut item =
                    s.c.settings
                        .external_players
                        .iter()
                        .find(|p| p.path == program)
                        .context("请选择播放器")?
                        .clone();
                item.path = path.clone();
                s.c.settings.replace_player(&program, item)?;
            }
            s.c.save(&s.data)?;
            launch(s, path);
            Ok(())
        });
        Ok(())
    }

    fn action(&mut self, id: &'static str, w: &mut Window, cx: &mut Cx) -> Result<()> {
        match id {
            "toggle-rail" | "toggle-tree" => {
                let state = if id == "toggle-rail" {
                    &mut self.c.settings.rail_collapsed
                } else {
                    &mut self.c.settings.tree_collapsed
                };
                *state = !*state;
                self.save();
                self.focus.focus(w, cx);
            }
            "cancel" => {
                self.compare.dismiss();
                self.column_menu = false;
                self.form = None;
                self.preview = None;
                self.focus.focus(w, cx)
            }
            "ok" => {
                let Some(f) = self.form.take() else {
                    return Ok(());
                };
                let values = f
                    .fields
                    .iter()
                    .map(|(_, i)| i.read(cx).value().trim().to_string())
                    .collect::<Vec<_>>();
                if let Err(e) = self.submit(f.action, &values, w, cx) {
                    self.form = Some(f);
                    return Err(e);
                }
                if self.form.is_none() {
                    self.focus.focus(w, cx)
                }
            }
            "token" => self.ask(
                id,
                "添加账户",
                if cfg!(windows) { "读取、写入和 Admin 令牌使用同一入口。令牌由 Windows DPAPI 加密，仅当前用户可用。" } else { "读取、写入和 Admin 令牌使用同一入口。加密密钥保存在系统密钥环中。" },
                vec![
                    ("账户备注（可选）", String::new()),
                    ("ModelScope Token", String::new()),
                ],
                false,
                w,
                cx,
            ),
            "public" => self.ask(
                id,
                "打开公共仓库",
                "支持模型、数据集和子目录链接。公共仓库仅提供只读访问。",
                vec![("ModelScope 链接", String::new())],
                false,
                w,
                cx,
            ),
            "collection" => {
                self.clear_current();
                self.go(1);
                self.save()
            }
            "remove-mount" => self.ask(
                id,
                "移出公共池",
                "只移除此处的仓库入口。远端文件会保留。",
                vec![],
                true,
                w,
                cx,
            ),
            "account-refresh" => self.login(
                self.c
                    .accounts
                    .get(self.account_idx)
                    .context("请选择账户")?
                    .clone(),
            )?,
            "account-remove" => self.ask(
                id,
                "移除本地账户",
                "会清除本地令牌并停止该账户的自动备份，远端文件会保留。",
                vec![],
                true,
                w,
                cx,
            ),
            "reload" => self.reload(cx),
            "index" => self.index_all(),
            "up" => {
                if self.folder.is_empty() && self.archive.is_some() {
                    self.dispatch("exit-archive", w, cx)
                } else if self.archive.is_none()
                    && self.current.as_ref().is_some_and(|m| m.root == self.folder)
                {
                    self.dispatch("collection", w, cx)
                } else {
                    self.navigate(parent(&self.folder).into(), w, cx)
                }
            }
            "exit-archive" => {
                if let Some(p) = self.archive.take() {
                    self.folder = parent(&p).into();
                    self.archive_size = 0;
                    self.files = Default::default();
                    if let Some(m) = self.current.clone() {
                        self.open(m, false, cx)
                    }
                }
            }

            "mkdir" => {
                self.mount(true)?;
                self.ask(
                    id,
                    "新建目录",
                    "Git 在首次上传文件后才会保存这个目录。",
                    vec![("目录名称", String::new())],
                    false,
                    w,
                    cx,
                )
            }
            "upload" | "upload-dir" => {
                let key = self.mount(true)?.key();
                let folder = self.folder.clone();
                let dialog = AsyncFileDialog::new().set_parent(w);
                Self::choose(
                    w,
                    cx,
                    async move {
                        if id == "upload-dir" {
                            Some(vec![dialog.pick_folder().await?.into()])
                        } else {
                            Some(
                                dialog
                                    .pick_files()
                                    .await?
                                    .into_iter()
                                    .map(Into::into)
                                    .collect(),
                            )
                        }
                    },
                    move |s, paths, _, _| {
                        ensure!(s.c.active == key, "仓库已切换，请重新选择文件");
                        s.upload_to(paths, folder)
                    },
                );
            }
            "import-url" => {
                self.mount(true)?;
                self.ask(
                    id,
                    "从链接导入",
                    "先下载至临时目录，校验完成后再上传至当前仓库。",
                    vec![
                        ("HTTP / HTTPS 链接", String::new()),
                        ("目标文件名", String::new()),
                    ],
                    false,
                    w,
                    cx,
                )
            }
            "select-all" => self.selected = self.visible.iter().copied().collect(),
            "clipboard-copy" | "clipboard-cut" => self.copy_files(id == "clipboard-cut")?,
            "clipboard-paste" => self.paste_files()?,
            "download" | "download-as" => {
                let m = self.mount(false)?;
                ensure!(!self.selected.is_empty(), "请选择要下载的文件或文件夹");
                let dest = self.c.settings.download.clone();
                let q = self.queue.clone();
                let files = self.files.clone();
                let ids = self.selected.clone();
                let conflict = match self.c.settings.conflict {
                    1 => Conflict::Skip,
                    2 => Conflict::Overwrite,
                    _ => Conflict::Resume,
                };
                let enqueue = move |s: &mut Self, dest: PathBuf| {
                    s.work(
                        "正在添加下载…",
                        move || {
                            fs::create_dir_all(&dest)?;
                            let mut n = 0;
                            for idx in ids {
                                n += q
                                    .download_tree(
                                        &m.account,
                                        &m.repo,
                                        &files,
                                        &files[idx].path,
                                        &dest,
                                        conflict,
                                    )?
                                    .len()
                            }
                            Ok(n)
                        },
                        |s, n, _| {
                            s.note(format!("已加入 {n} 个下载任务"));
                            s.go(3);
                            s.filter = 0;
                            Ok(())
                        },
                    )
                };
                if id == "download-as" {
                    let dialog = AsyncFileDialog::new().set_parent(w).set_directory(dest);
                    Self::choose(w, cx, dialog.pick_folder(), move |s, folder, _, _| {
                        enqueue(s, folder.into());
                        Ok(())
                    });
                } else {
                    enqueue(self, dest);
                }
            }
            "link" | "site" => {
                let m = self.mount(false)?;
                let links = if self.selected.is_empty() {
                    m.url(&self.folder, true)
                } else {
                    self.selected
                        .iter()
                        .map(|i| {
                            let f = &self.files[*i];
                            m.url(&f.path, f.is_dir)
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                if id == "site" {
                    cx.open_url(&m.url(&self.folder, true))
                } else {
                    cx.write_to_clipboard(ClipboardItem::new_string(links));
                    self.note("已复制链接")
                }
            }
            "rename" => {
                self.mount(true)?;
                let f = self.one()?;
                let name = basename(&f.path);
                self.ask(
                    id, "重命名（区分大小写）",
                    "仓库区分大小写。File.txt 和 file.txt 是不同路径，可以只修改大小写。目标已存在时不会覆盖。",
                    vec![("新名称", name.into())], false, w, cx
                );
                let end = if f.is_dir {
                    name.len()
                } else {
                    name.rfind('.').filter(|i| *i > 0).unwrap_or(name.len())
                };
                if let Some(form) = &self.form {
                    form.fields[0]
                        .1
                        .update(cx, |input, cx| input.set_selected_range(0..end, cx));
                }
            }
            "copy" | "move" => {
                self.mount(true)?;
                let f = self.one()?;
                let targets = self.cross_targets();
                let verb = if id == "copy" { "复制" } else { "移动" };
                let mut info = format!(
                    "留空“目标仓库序号”表示在当前仓库内{verb}（不传正文）。\n填写下方序号可跨仓库{verb}，只允许本机已保存凭据的可写账户仓库；公共池只读，不能作为目标。\n跨仓库目标默认不覆盖，移动会在回读校验目标大小与 SHA-256 后才删除源文件。\n\n"
                );
                if targets.is_empty() {
                    info.push_str("（当前没有可写入的其他账户仓库）\n");
                } else {
                    info.push_str("可写目标仓库：\n");
                    for (i, m) in targets.iter().take(20).enumerate() {
                        let label = self
                            .c
                            .accounts
                            .iter()
                            .find(|a| a.id == m.account)
                            .map(|a| a.label.as_str())
                            .unwrap_or("账户");
                        info.push_str(&format!(
                            "{i}  {label} · {} · {}  根目录 /{}\n",
                            m.repo.kind, m.repo.id, m.root
                        ));
                    }
                    if targets.len() > 20 {
                        info.push_str("… 仅显示前 20 个\n");
                    }
                }
                info.push_str("\n目标完整路径相对于所选仓库（序号留空时为当前仓库路径）。");
                self.ask(
                    id,
                    if id == "copy" { "复制到" } else { "移动到" },
                    &info,
                    vec![
                        ("目标仓库序号（留空=当前仓库）", String::new()),
                        ("目标完整路径（含文件名）", f.path.clone()),
                    ],
                    false,
                    w,
                    cx,
                )
            }
            "delete" => {
                self.mount(true)?;
                ensure!(!self.selected.is_empty(), "请先选择项目");
                let first = &self.files[*self.selected.first().unwrap()].path;
                if self.c.settings.trash_enabled {
                    let root = self.c.settings.trash_root.trim();
                    let root = if root.is_empty() { ".manager-trash" } else { root };
                    self.ask(
                        id,
                        "移入回收站",
                        &format!(
                            "将把「{first}」等 {} 个项目及其目录内文件移入回收站 {root}，可在“操作与回收站”恢复。此操作只移动文件引用，不下载正文。",
                            self.selected.len()
                        ),
                        vec![],
                        true,
                        w,
                        cx,
                    )
                } else {
                    self.ask(id,"确认从远端删除", &format!("将删除「{first}」等 {} 个项目及所选目录内的文件。此操作会直接修改远端仓库。",self.selected.len()),vec![],true,w,cx)
                }
            }
            "tags" => {
                let m = self.mount(false)?;
                let f = self.one()?;
                let key = format!("{}:{}", m.key(), f.path);
                self.ask(
                    id,
                    "编辑标签",
                    "多个标签用空格分隔。可在搜索页使用 tag:标签 查找。",
                    vec![("标签", self.c.tags.get(&key).cloned().unwrap_or_default())],
                    false,
                    w,
                    cx,
                )
            }
            "details" => {
                let f = self.one()?;
                self.ask(
                    id,
                    "文件信息",
                    &format!(
                        "{}   ·   {}   ·   {}",
                        f.path,
                        bytes(f.size),
                        local_time(&f.last_modified)
                    ),
                    vec![("SHA-256", f.sha256), ("Blob ID", f.blob_id)],
                    false,
                    w,
                    cx,
                )
            }
            "archive-extract" => {
                let m = self.current.clone().context("请在资源管理中选择仓库")?;
                let archive = self.archive.clone().context("请先进入压缩包浏览")?;
                ensure!(!self.selected.is_empty(), "请先选择压缩包内文件");
                let mut members: Vec<String> = Vec::new();
                for index in &self.selected {
                    let entry = &self.files[*index];
                    if entry.is_dir {
                        let prefix = format!("{}/", entry.path);
                        members.extend(
                            self.files
                                .iter()
                                .filter(|f| !f.is_dir && f.path.starts_with(&prefix))
                                .map(|f| f.path.clone()),
                        );
                    } else {
                        members.push(entry.path.clone());
                    }
                }
                members.sort();
                members.dedup();
                ensure!(!members.is_empty(), "所选目录为空");
                let total = self.archive_size;
                let app = self.app.clone();
                let client = self.c.client(&m.account)?;
                let dialog = AsyncFileDialog::new()
                    .set_parent(w)
                    .set_directory(self.c.settings.download.clone());
                Self::choose(w, cx, dialog.pick_folder(), move |s, folder, _, _| {
                    ensure!(
                        s.current.as_ref().is_some_and(|cur| cur.key() == m.key()),
                        "仓库已切换，请重新选择目录"
                    );
                    let dest: PathBuf = folder.path().into();
                    let archive = archive.clone();
                    let members = members.clone();
                    let m = m.clone();
                    let app = app.clone();
                    let client = client.clone();
                    let dest_worker = dest.clone();
                    s.work(
                        "正在提取压缩包内文件…",
                        move || {
                            let mut targets = Vec::with_capacity(members.len());
                            for member in &members {
                                let mut target = dest_worker.clone();
                                for part in member.split('/') {
                                    validate_path(part)?;
                                    target.push(part);
                                }
                                targets.push((member.clone(), target));
                            }
                            integration::extract_archive_members(
                                &app,
                                &client,
                                &m.repo,
                                &archive,
                                total,
                                &targets,
                            )
                        },
                        move |s, count, _| {
                            s.note(format!(
                                "已从压缩包提取 {count} 个文件到 {}",
                                dest.display()
                            ));
                            Ok(())
                        },
                    );
                    Ok(())
                });
            }
            "open" | "play" | "archive" => {
                let f = self.one()?;
                if f.is_dir {
                    self.navigate(f.path, w, cx);
                    return Ok(());
                }
                if id == "play" || file_type(&f) == "video" {
                    return self.play_with(self.c.settings.player.clone(), w, cx);
                }
                let m = self.mount(false)?;
                let client = self.c.client(&m.account)?;
                if id == "archive" || file_type(&f) == "archive" {
                    let app = self.app.clone();
                    let path = f.path.clone();
                    let archive_size = f.size;
                    let seq = self.seq;
                    self.work(
                        "正在按需读取压缩包目录…",
                        move || {
                            integration::archive_entries(&app, &client, &m.repo, &f.path, f.size)
                        },
                        move |s, mut files, cx| {
                            if seq == s.seq {
                                s.seq += 1;
                                tree(&mut files, "");
                                s.archive = Some(path);
                                s.archive_size = archive_size;
                                s.files = Arc::new(files);
                                s.folder.clear();
                                s.relist(cx);
                                s.note("压缩包只读浏览")
                            }
                            Ok(())
                        },
                    )
                } else if file_type(&f) == "image" {
                    let data = self.data.clone();
                    self.work(
                        "正在获取图片…",
                        move || preview::preview(&data, &client, &m.repo, &f),
                        |s, p, _| {
                            s.preview = Some(p);
                            s.note("预览图片");
                            Ok(())
                        },
                    )
                } else {
                    self.dispatch("details", w, cx)
                }
            }
            "columns" => self.column_menu = !self.column_menu,
            "grid" => {
                self.grid = !self.grid;
                if self.grid {
                    self.load_thumbs()?
                }
            }
            "new-backup" => {
                let m = self.mount(true)?;
                let dialog = AsyncFileDialog::new().set_parent(w);
                Self::choose(w, cx, dialog.pick_folder(), move |s, p, w, cx| {
                    ensure!(s.c.active == m.key(), "仓库已切换，请重新选择目录");
                    s.ask(
                        id,
                        "新建备份",
                        &format!("目标仓库  {}", m.repo.id),
                        vec![
                            ("本地目录", p.path().display().to_string()),
                            ("远端目录", s.folder.clone()),
                            ("间隔分钟（0 表示手动）", "0".into()),
                            (
                                "模式（增量 / 覆盖）",
                                if s.c.settings.english {
                                    "incremental".into()
                                } else {
                                    "增量".into()
                                },
                            ),
                        ],
                        false,
                        w,
                        cx,
                    );
                    Ok(())
                });
            }
            "backup-remove" => self.ask(
                id,
                "移除备份计划",
                "本地和远端已存在的文件都会保留。",
                vec![],
                true,
                w,
                cx,
            ),
            "backup-restore" => self.ask(
                id,
                "同步到本地",
                "将仓库目录中的文件下载到备份源目录，保留同名文件。",
                vec![],
                false,
                w,
                cx,
            ),
            a if a.starts_with("job-") => self.transfer_action(a, w, cx)?,
            a if a.starts_with("dav-") || a == "gateway" => self.dav_action(a, w, cx)?,
            a if a.starts_with("cmp-") => self.compare_action(a, w, cx)?,
            "analytics-refresh" | "batch-rename" | "snapshot-new"
            | "history-refresh" | "dedup-clean" | "operations-refresh" | "smart-save" => {
                self.insight_action(id, w, cx)?
            }
            _ => self.settings_action(id, w, cx)?,
        }
        Ok(())
    }
    pub(super) fn download_hit(&mut self, h: Hit) {
        let q = self.queue.clone();
        let data = self.data.clone();
        let dest = self.c.settings.download.clone();
        let conflict = match self.c.settings.conflict {
            1 => Conflict::Skip,
            2 => Conflict::Overwrite,
            _ => Conflict::Resume,
        };
        self.work(
            "正在添加下载…",
            move || {
                fs::create_dir_all(&dest)?;
                let m = h.mount;
                let mut files = cache(&data, &m, None)?;
                tree(&mut files, &m.root);
                q.download_tree(&m.account, &m.repo, &files, &h.file.path, &dest, conflict)
            },
            |s, ids, _| {
                s.note(format!("已加入 {} 个下载任务", ids.len()));
                s.filter = 0;
                s.go(3);
                Ok(())
            },
        )
    }
    pub(super) fn load_thumbs(&mut self) -> Result<()> {
        let m = self.mount(false)?;
        let client = self.c.client(&m.account)?;
        let data = self.data.clone();
        let files: Vec<_> = self
            .visible
            .iter()
            .map(|&i| &self.files[i])
            .filter(|f| {
                file_type(f) == "image"
                    && !self.thumbs.contains_key(&format!("{}:{}", m.key(), f.path))
            })
            .take(60)
            .cloned()
            .collect();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for f in files {
                if let Ok(p) = preview::thumbnail(&data, &client, &m.repo, &f) {
                    let key = format!("{}:{}", m.key(), f.path);
                    if tx
                        .send((
                            false,
                            Ok(Box::new(move |s, _| {
                                s.thumbs.insert(key, p);
                                Ok(())
                            })),
                        ))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        });
        Ok(())
    }

    fn submit(
        &mut self,
        id: &'static str,
        v: &[String],
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        if id.starts_with("cmp-") {
            return self.compare_submit(id, v);
        }
        if self.insight_submit(id, v, w, cx)? {
            return Ok(());
        }
        let a = v.first().map(String::as_str).unwrap_or("");
        match id {
            "token" => {
                ensure!(!v[1].is_empty(), "请输入 Token");
                self.login(Account {
                    id: uuid::Uuid::new_v4().to_string(),
                    label: a.into(),
                    cipher: seal(&v[1])?,
                })?
            }
            "public" => {
                let m = Mount::parse(a)?;
                self.c.add_mount(m.clone());
                self.open(m, true, cx);
                self.refresh_gateway()?
            }
            "remove-mount" => {
                let m = self.mount(false)?;
                ensure!(m.public(), "只能移出公共池");
                self.c.mounts.retain(|x| x.key() != m.key());
                self.clear_current();
                self.save();
                self.refresh_gateway()?
            }
            "account-remove" => {
                let id = self
                    .c
                    .accounts
                    .get(self.account_idx)
                    .context("找不到该账户")?
                    .id
                    .clone();
                self.c.accounts.remove(self.account_idx);
                self.clipboard = None;
                self.c.mounts.retain(|m| m.account != id);
                self.c.backups.retain(|b| b.target.account != id);
                if self.current.as_ref().is_some_and(|m| m.account == id) {
                    self.clear_current()
                }
                if self
                    .c
                    .image_target
                    .as_ref()
                    .is_some_and(|m| m.account == id)
                {
                    self.c.image_target = None
                }
                self.hits.clear();
                self.drives.clear();
                self.gateway = None;
                self.save()
            }
            "mkdir" => {
                let p = join(&self.folder, a);
                if !p.is_empty() {
                    validate_path(&p)?
                }
                if self.archive.is_none() {
                    let m = self.mount(false)?;
                    ensure!(p == m.root || inside(&p, &m.root), "无法跳出当前挂载目录")
                }
                ensure!(!a.is_empty() && !a.contains('/'), "请输入单级目录名");
                ensure!(!self.files.iter().any(|f| f.path == p), "已有同名文件");
                Arc::make_mut(&mut self.files).push(FileEntry {
                    path: p.clone(),
                    is_dir: true,
                    ..Default::default()
                });
                self.folder = p;
                self.relist(cx)
            }
            "import-url" => {
                let m = self.mount(true)?;
                validate_path(&v[1])?;
                let j = Job::import_url(
                    &m.account,
                    &m.repo.kind,
                    &m.repo.id,
                    &join(&self.folder, &v[1]),
                    a,
                )?;
                self.queue.enqueue(j)?;
                self.go(3)
            }
            "tags" => {
                let m = self.mount(false)?;
                let f = self.one()?;
                self.c
                    .tags
                    .insert(format!("{}:{}", m.key(), f.path), a.to_owned());
                self.save()
            }
            "details" => {}
            "copy" | "move" | "rename" => {
                let m = self.mount(true)?;
                let f = self.one()?;
                if id == "rename" {
                    ensure!(!a.contains('/'), "请输入名称");
                    ensure!(basename(&f.path) != a, "名称未更改，请输入新名称");
                    validate_path(a)?;
                    let dest = join(parent(&f.path), a);
                    self.change_paths(m, vec![(f.path, dest)], true)?
                } else {
                    let selector = v.first().map(|s| s.trim()).unwrap_or("");
                    let target = v.get(1).map(|s| s.trim()).unwrap_or("");
                    ensure!(!target.is_empty(), "请输入目标完整路径");
                    if selector.is_empty() {
                        validate_path(target)?;
                        self.change_paths(m, vec![(f.path, target.to_owned())], id == "move")?
                    } else {
                        let index: usize = selector.parse().context("目标仓库序号应为数字")?;
                        let targets = self.cross_targets();
                        let dst = targets
                            .get(index)
                            .cloned()
                            .context("目标仓库序号超出范围")?;
                        ensure!(
                            dst.key() != m.key(),
                            "目标与当前仓库相同，请留空序号以使用同仓库操作"
                        );
                        ensure!(
                            !dst.account.is_empty()
                                && self.c.accounts.iter().any(|a| a.id == dst.account),
                            "目标必须是本机已保存凭据的可写账户仓库，不能是公共池"
                        );
                        let rel = target.trim_matches('/');
                        validate_path(rel)?;
                        let dest = join(&dst.root, rel);
                        validate_path(&dest)?;
                        self.submit_copy_move_cross(m, f, dst, dest, id == "move")?
                    }
                }
            }
            "delete" => {
                let m = self.mount(true)?;
                if self.c.settings.trash_enabled {
                    self.submit_trash_delete(m, cx)?;
                    return Ok(());
                }
                let client = self.c.client(&m.account)?;
                let key = m.key();
                let selected: Vec<_> = self.selected.iter().map(|i| &self.files[*i]).collect();
                let paths: Vec<_> = self
                    .files
                    .iter()
                    .filter(|x| {
                        !x.is_dir
                            && selected
                                .iter()
                                .any(|f| x.path == f.path || (f.is_dir && inside(&x.path, &f.path)))
                    })
                    .map(|f| f.path.clone())
                    .collect();
                ensure!(!paths.is_empty(), "未选择远端文件");
                self.work(
                    "正在删除已确认的远端文件…",
                    move || client.delete(&m.repo, &paths),
                    move |s, _, cx| {
                        s.note("已提交删除");
                        if s.c.active == key {
                            s.reload(cx)
                        }
                        Ok(())
                    },
                )
            }
            "new-backup" => {
                let m = self.mount(true)?;
                let local = PathBuf::from(a);
                ensure!(local.is_dir(), "本地目录不存在");
                let folder = v[1].trim_matches('/').to_string();
                if !folder.is_empty() {
                    validate_path(&folder)?
                }
                let minutes = v[2].parse()?;
                ensure!(
                    minutes >= 0
                        && matches!(v[3].as_str(), "增量" | "覆盖" | "incremental" | "overwrite"),
                    "请检查备份间隔和模式"
                );
                self.c.backups.push(Backup {
                    target: m,
                    folder,
                    local,
                    minutes,
                    last: now(),
                    incremental: matches!(v[3].as_str(), "增量" | "incremental"),
                });
                self.save()
            }
            "backup-remove" => {
                self.c.backups.remove(self.backup_idx);
                self.save()
            }
            "backup-restore" => {
                let b = self.c.backups[self.backup_idx].clone();
                let q = self.queue.clone();
                let m = b.target;
                let client = self.c.client(&m.account)?;
                self.work(
                    "正在同步到本地…",
                    move || {
                        let mut files = client.list_files(&m.repo)?;
                        tree(&mut files, &b.folder);
                        let mut n = 0;
                        for f in files.iter().filter(|f| parent(&f.path) == b.folder) {
                            n += q
                                .download_tree(
                                    &m.account,
                                    &m.repo,
                                    &files,
                                    &f.path,
                                    &b.local,
                                    Conflict::Skip,
                                )?
                                .len();
                        }
                        Ok(n)
                    },
                    |s, n, _| {
                        s.note(format!("加入 {n} 个下载任务"));
                        s.go(3);
                        Ok(())
                    },
                )
            }
            x if x.starts_with("job-") => self.transfer_submit(id, v, cx)?,
            x if x.starts_with("dav-") || x == "gateway" => self.dav_submit(id, v, cx)?,
            _ => self.settings_submit(id, v, cx)?,
        }
        Ok(())
    }
}
