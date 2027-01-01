use super::*;
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Copy(usize),
    Move(usize),
    Delete(usize),
    Update(Option<usize>),
    Mirror(usize),
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Plan {
    pub copy: [Vec<usize>; 2],
    pub remove: [Vec<usize>; 2],
    moving: bool,
    pub skipped: usize,
    pub overwrite: usize,
}

fn newer(row: &Row) -> Option<usize> {
    let a = commit_time(&row.sides[0].as_ref()?.last_modified)?.unix_timestamp();
    let b = commit_time(&row.sides[1].as_ref()?.last_modified)?.unix_timestamp();
    if a == b {
        None
    } else {
        Some(usize::from(b > a))
    }
}

impl Plan {
    pub fn build(result: &Comparison, scope: &[usize], action: Action) -> Result<Self> {
        use Action::*;
        let mut plan = Self {
            moving: matches!(action, Move(_)),
            copy: Default::default(),
            remove: Default::default(),
            skipped: 0,
            overwrite: 0,
        };
        for &i in scope {
            let row = &result.rows[i];
            ensure!(
                row.kind != Diff::Conflict,
                "文件与目录冲突，请先处理：{}",
                row.name()
            );
            let present = |side: usize| row.sides[side].is_some();
            let mut remove = None;
            let from = match action {
                Copy(s) | Move(s) | Mirror(s) if present(s) => {
                    if matches!(action, Move(_)) {
                        remove = Some(s)
                    }
                    if row.kind == Diff::Same || (row.dir() && present(1 - s)) {
                        None
                    } else {
                        Some(s)
                    }
                }
                Mirror(s) if present(1 - s) => {
                    remove = Some(1 - s);
                    None
                }
                Delete(s) if present(s) => {
                    remove = Some(s);
                    None
                }
                Update(direction) => {
                    let s = match row.kind {
                        Diff::Left => Some(0),
                        Diff::Right => Some(1),
                        Diff::Different if !row.dir() => newer(row),
                        _ => None,
                    };
                    let candidate = s.filter(|s| direction.is_none_or(|d| d == *s));
                    if candidate.is_none()
                        && !row.dir()
                        && matches!(row.kind, Diff::Different | Diff::Unknown)
                    {
                        plan.skipped += 1
                    }
                    candidate
                }
                _ => None,
            };
            if let Some(s) = from {
                ensure!(result.ends[1 - s].writable(), "目标仓库只读");
                if !row.dir() || matches!(result.ends[1 - s], Location::Local(_)) {
                    plan.copy[s].push(i);
                    if present(1 - s) {
                        plan.overwrite += 1;
                    }
                }
            }
            if let Some(s) = remove {
                ensure!(result.ends[s].writable(), "来源仓库只读");
                if !row.dir() || matches!(result.ends[s], Location::Local(_)) {
                    plan.remove[s].push(i);
                }
            }
        }
        #[cfg(windows)]
        for s in 0..2 {
            if !matches!(result.ends[1 - s], Location::Local(_)) {
                continue;
            }
            let mut targets = HashMap::new();
            for &i in &plan.copy[s] {
                let dest = result.rel(i, 1 - s);
                let mut name = dest.as_str();
                while !name.is_empty() {
                    if let Some(previous) = targets.insert(name.to_lowercase(), name.to_owned()) {
                        ensure!(previous == name, "Windows 目标路径存在大小写冲突：{name}");
                        break;
                    }
                    name = parent(name);
                }
            }
        }
        if let Move(s) = action
            && matches!(result.ends[1 - s], Location::Cloud(..))
        {
            // Git has no empty directories. Retire only parents of files that will exist there.
            let mut parents = HashSet::new();
            for &i in &plan.remove[s] {
                let f = result.rows[i].file(s)?;
                if !f.is_dir {
                    let mut p = parent(&f.path);
                    while !p.is_empty() && parents.insert(p) {
                        p = parent(p);
                    }
                }
            }
            plan.remove[s].retain(|&i| {
                let f = result.rows[i].sides[s].as_ref().unwrap();
                !f.is_dir || parents.contains(f.path.as_str())
            });
        }
        ensure!(
            plan.copy.iter().chain(&plan.remove).any(|v| !v.is_empty()),
            "没有可执行的变更。时间相同、时间未知或待校验的差异可明确选择复制方向。"
        );
        Ok(plan)
    }

    pub fn summary(&self) -> String {
        format!(
            "左 → 右 {} 项    右 → 左 {} 项    覆盖 {} 个文件\n移入回收站    左 {} 项    右 {} 项    跳过差异 {} 项",
            self.copy[0].len(),
            self.copy[1].len(),
            self.overwrite,
            self.remove[0].len(),
            self.remove[1].len(),
            self.skipped
        )
    }

    #[cfg(test)]
    pub fn run(&self, cfg: &Config, data: &Path, result: &Comparison) -> Result<()> {
        self.execute(cfg, data, result, None)
    }

    fn execute(
        &self,
        cfg: &Config,
        data: &Path,
        result: &Comparison,
        mut meter: Option<manager_transfers::Meter>,
    ) -> Result<()> {
        let tick = |meter: &mut Option<manager_transfers::Meter>, bytes| match meter {
            Some(m) if bytes == 0 => m.wait(),
            Some(m) => m.advance(bytes),
            None => Ok(()),
        };
        tick(&mut meter, 0)?;
        if (0..2)
            .any(|s| !self.remove[s].is_empty() && matches!(result.ends[s], Location::Cloud(..)))
        {
            insight::check_journal(data).context("无法写入回收记录，已停止操作")?;
        }
        for s in 0..2 {
            if meter.is_none() || matches!(result.ends[s], Location::Local(_)) {
                result.ends[s].check(cfg, &result.heads[s])?;
            }
            for &i in self.copy[s].iter().chain(&self.remove[s]) {
                check_local(result, i, s)?;
            }
            for &i in &self.copy[1 - s] {
                check_local(result, i, s)?;
            }
        }
        let batch = insight::trash_task_id();
        let mut heads = result.heads.clone();
        let shared =
            matches!(&result.ends,[Location::Cloud(a,_),Location::Cloud(b,_)] if same_repo(a,b));
        for s in 0..2 {
            let d = 1 - s;
            let selected = &self.copy[s];
            if selected.is_empty() {
                continue;
            }
            let paths = |i: usize| -> Result<(String, String)> {
                Ok((
                    result.ends[s].path(&result.rows[i].file(s)?.path),
                    result.ends[d].path(&result.rel(i, d)),
                ))
            };
            match (&result.ends[s], &result.ends[d]) {
                (_, Location::Local(root)) => {
                    for &i in selected {
                        let file = result.rows[i].file(s)?;
                        let path = result.rel(i, d);
                        let dest = safe_path(root, &path)?;
                        if file.is_dir {
                            fs::create_dir_all(dest)?;
                            continue;
                        }
                        fs::create_dir_all(dest.parent().context("目标目录无效")?)?;
                        let mut tmp = tempfile::NamedTempFile::new_in(dest.parent().unwrap())?;
                        let mut r = reader(cfg, result, i, s)?;
                        let mut buf = vec![0u8; 256 * 1024];
                        let mut n = 0;
                        loop {
                            let count = r.read(&mut buf)?;
                            if count == 0 {
                                break;
                            }
                            tmp.write_all(&buf[..count])?;
                            n += count as u64;
                            tick(
                                &mut meter,
                                if matches!(result.ends[s], Location::Cloud(..)) {
                                    count as u64
                                } else {
                                    0
                                },
                            )?;
                        }
                        tick(&mut meter, 0)?;
                        ensure!(n == file.size, "源文件大小已变化：{path}");
                        tmp.flush()?;
                        if insight::is_sha(&file.sha256) {
                            ensure!(
                                hash_path(tmp.path(), n)?.eq_ignore_ascii_case(&file.sha256),
                                "下载校验失败：{path}"
                            );
                        }
                        if let Some(t) = commit_time(&file.last_modified) {
                            tmp.as_file().set_modified(t.into())?;
                        }
                        check_local(result, i, s)?;
                        check_local(result, i, d)?;
                        if result.rows[i].sides[d].is_some() {
                            let backup = local_bin(root, &path, &batch)?;
                            fs::hard_link(&dest, &backup)
                                .or_else(|_| fs::copy(&dest, &backup).map(|_| ()))?;
                            tmp.persist(&dest)?;
                        } else {
                            tmp.persist_noclobber(dest)?;
                        }
                    }
                }
                (Location::Local(root), Location::Cloud(m, _)) => {
                    let files = selected
                        .iter()
                        .map(|&i| {
                            Ok((
                                safe_path(root, &result.rows[i].file(s)?.path)?,
                                result.ends[d].path(&result.rel(i, d)),
                            ))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let mut upload = meter.clone();
                    cfg.client(&m.account)?.upload_files_batch_at(
                        &m.repo,
                        &files,
                        Some(&heads[d]),
                        move |bytes| match &mut upload {
                            Some(m) => m.advance(bytes),
                            None => Ok(()),
                        },
                    )?;
                }
                (Location::Cloud(src, _), Location::Cloud(dst, _)) => {
                    let pairs = selected
                        .iter()
                        .map(|&i| paths(i))
                        .collect::<Result<Vec<_>>>()?;
                    let client = cfg.client(&dst.account)?;
                    if shared && selected.iter().all(|&i| result.rows[i].sides[d].is_none()) {
                        client.change_files_at(&dst.repo, &pairs, false, Some(&heads[d]))?;
                    } else {
                        let meters = std::sync::Mutex::new(
                            meter.as_ref().map(|m| (m.download_side(), m.clone())),
                        );
                        cfg.client(&src.account)?.copy_paths_at(
                            (&src.repo, &result.heads[s]),
                            &client,
                            (&dst.repo, &heads[d]),
                            &pairs,
                            move |down, up| {
                                if let Some((download, upload)) = meters.lock().unwrap().as_mut() {
                                    if down > 0 {
                                        download.advance(down)?;
                                    }
                                    upload.advance(up)?;
                                }
                                Ok(())
                            },
                        )?;
                    }
                }
            }
            if let Location::Cloud(m, _) = &result.ends[d] {
                heads[d] = cfg.client(&m.account)?.master_revision(&m.repo)?;
                if shared {
                    heads[s] = heads[d].clone();
                }
            }
        }
        tick(&mut meter, 0)?;
        // Confirm every transfer before any move or mirror can retire an original.
        for s in 0..2 {
            let d = 1 - s;
            let verify = if self.moving {
                &self.remove[s]
            } else {
                &self.copy[s]
            };
            if verify.is_empty() {
                continue;
            }
            let remote = match &result.ends[d] {
                Location::Cloud(m, _) => Some(
                    cfg.client(&m.account)?
                        .snapshot_files(&m.repo, &heads[d])?
                        .into_iter()
                        .map(|f| (f.path.clone(), f))
                        .collect::<HashMap<_, _>>(),
                ),
                _ => None,
            };
            for &i in verify {
                let file = result.rows[i].file(s)?;
                if file.is_dir {
                    continue;
                }
                let dest = result.ends[d].path(&result.rel(i, d));
                let target = match &remote {
                    Some(files) => files
                        .get(&dest)
                        .context("目标文件尚不可见，已停止移除源文件，请重新比较")?
                        .clone(),
                    None => local_entry(Path::new(&dest), &result.rel(i, d))?,
                };
                ensure!(
                    target.size == file.size && !target.is_dir,
                    "目标大小校验失败：{dest}"
                );
                if !self.remove.iter().all(Vec::is_empty) {
                    let source =
                        content_hash(cfg, &result.ends[s], &result.heads[s], file, &file.path)?;
                    let actual =
                        content_hash(cfg, &result.ends[d], &heads[d], &target, &result.rel(i, d))?;
                    ensure!(source == actual, "目标内容校验失败，保留源文件：{dest}");
                }
            }
        }
        for s in 0..2 {
            tick(&mut meter, 0)?;
            let retiring = &self.remove[s];
            if retiring.is_empty() {
                continue;
            }
            match &result.ends[s] {
                Location::Local(root) => {
                    for &i in retiring.iter().rev() {
                        tick(&mut meter, 0)?;
                        let file = result.rows[i].file(s)?;
                        let path = safe_path(root, &file.path)?;
                        if file.is_dir {
                            if path.read_dir()?.next().is_none() {
                                fs::create_dir_all(safe_path(
                                    root,
                                    &format!("{LOCAL_BIN}/{batch}/{}", file.path),
                                )?)?;
                                fs::remove_dir(path)?;
                            }
                        } else {
                            check_local(result, i, s)?;
                            fs::rename(path, local_bin(root, &file.path, &batch)?)?;
                        }
                    }
                }
                Location::Cloud(m, dir) => {
                    let client = cfg.client(&m.account)?;
                    let tree = client
                        .snapshot_files(&m.repo, &heads[s])?
                        .into_iter()
                        .map(|f| (f.path.clone(), f))
                        .collect::<HashMap<_, _>>();
                    let mut pairs = Vec::new();
                    for &i in retiring {
                        let f = result.rows[i].file(s)?;
                        let path = join(dir, &f.path);
                        let actual = tree.get(&path).context("源文件已不存在")?;
                        // A content check can populate a SHA that the Git tree does not expose.
                        ensure!(
                            !actual.is_dir
                                && f.size == actual.size
                                && (heads[s] == result.heads[s]
                                    || (!f.blob_id.is_empty() && f.blob_id == actual.blob_id)
                                    || content_hash(
                                        cfg,
                                        &result.ends[s],
                                        &result.heads[s],
                                        f,
                                        &f.path
                                    )? == content_hash(
                                        cfg,
                                        &result.ends[s],
                                        &heads[s],
                                        actual,
                                        &f.path
                                    )?),
                            "源文件已变化，请重新比较"
                        );
                        pairs.push((
                            path,
                            join(
                                dir,
                                &format!(
                                    ".manager-trash/{}/{batch}/{}",
                                    insight::trash_date(),
                                    f.path
                                ),
                            ),
                        ));
                    }
                    tick(&mut meter, 0)?;
                    trash_cloud(&client, m, &heads[s], data, &pairs)?;
                }
            }
        }
        Ok(())
    }
}

/// Check every existing component so skipped symlinks cannot become write targets.
pub(super) fn safe_path(root: &Path, rel: &str) -> Result<PathBuf> {
    validate_path(rel)?;
    let mut path = root.to_owned();
    for component in rel.split('/') {
        #[cfg(windows)]
        ensure!(
            !component.contains(['<', '>', '"', '|', '?', '*'])
                && !matches!(
                    component
                        .split('.')
                        .next()
                        .unwrap()
                        .to_ascii_uppercase()
                        .as_str(),
                    "CON"
                        | "PRN"
                        | "AUX"
                        | "NUL"
                        | "COM1"
                        | "COM2"
                        | "COM3"
                        | "COM4"
                        | "COM5"
                        | "COM6"
                        | "COM7"
                        | "COM8"
                        | "COM9"
                        | "LPT1"
                        | "LPT2"
                        | "LPT3"
                        | "LPT4"
                        | "LPT5"
                        | "LPT6"
                        | "LPT7"
                        | "LPT8"
                        | "LPT9"
                ),
            "不支持的 Windows 文件名：{component}"
        );
        path.push(component);
        match path.symlink_metadata() {
            Ok(meta) => ensure!(!linked(&meta), "路径包含链接：{rel}"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(path)
}

fn local_bin(root: &Path, rel: &str, batch: &str) -> Result<PathBuf> {
    let dest = safe_path(root, &format!("{LOCAL_BIN}/{batch}/{rel}"))?;
    ensure!(!dest.try_exists()?, "回收站已存在同名项");
    fs::create_dir_all(dest.parent().context("缺少回收目录")?)?;
    Ok(dest)
}

pub(super) fn check_local(result: &Comparison, i: usize, s: usize) -> Result<()> {
    if let Location::Local(root) = &result.ends[s] {
        let rel = result.rel(i, s);
        let path = safe_path(root, &rel)?;
        if let Some(f) = &result.rows[i].sides[s] {
            let now = local_entry(&path, &rel)?;
            ensure!(
                now.is_dir == f.is_dir
                    && now.size == f.size
                    && (f.is_dir || now.last_modified == f.last_modified),
                "本地项目已变化：{rel}"
            );
        } else {
            ensure!(!path.try_exists()?, "本地目标已存在：{rel}");
        }
    }
    Ok(())
}

fn hash_path(path: &Path, size: u64) -> Result<String> {
    digest(fs::File::open(path)?, size, &mut vec![0; 1024 * 1024])
}

fn content_hash(
    cfg: &Config,
    end: &Location,
    head: &str,
    f: &FileEntry,
    rel: &str,
) -> Result<String> {
    match end {
        Location::Local(root) => hash_path(&safe_path(root, rel)?, f.size),
        Location::Cloud(_, _) if insight::is_sha(&f.sha256) => Ok(f.sha256.to_ascii_lowercase()),
        Location::Cloud(m, dir) => digest(
            cfg.client(&m.account)?
                .read_at(&m.repo, &join(dir, rel), head)?,
            f.size,
            &mut vec![0; 1024 * 1024],
        ),
    }
}

pub(super) fn reader(
    cfg: &Config,
    result: &Comparison,
    i: usize,
    s: usize,
) -> Result<Box<dyn Read>> {
    check_local(result, i, s)?;
    let f = result.rows[i].file(s)?;
    ensure!(!f.is_dir, "请选择文件");
    Ok(match &result.ends[s] {
        Location::Local(root) => Box::new(fs::File::open(safe_path(root, &f.path)?)?),
        Location::Cloud(m, dir) => Box::new(cfg.client(&m.account)?.read_at(
            &m.repo,
            &join(dir, &f.path),
            &result.heads[s],
        )?),
    })
}

fn trash_cloud(
    client: &Client,
    m: &Mount,
    head: &str,
    data: &Path,
    pairs: &[(String, String)],
) -> Result<()> {
    client.change_files_at(&m.repo, pairs, true, Some(head))?;
    let payload = serde_json::json!({"files":pairs.iter().map(|(src,dst)|serde_json::json!({"src":src,"dst":dst})).collect::<Vec<_>>()});
    insight::add_operation(
        data,
        "trash",
        Some(m),
        &format!("目录比较 · 移入回收站 {} 个文件", pairs.len()),
        &payload,
    )?;
    Ok(())
}

pub(super) fn edit(
    cfg: &Config,
    data: &Path,
    result: &Comparison,
    s: usize,
    rel: &str,
    action: &str,
    name: &str,
) -> Result<()> {
    let end = &result.ends[s];
    ensure!(end.writable(), "该侧只读");
    end.check(cfg, &result.heads[s])?;
    let renaming = action == "cmp-rename";
    let dest = if action == "cmp-touch" {
        String::new()
    } else {
        validate_path(name)?;
        ensure!(
            !name.contains('/') && !protected(name, ""),
            "请输入有效的单级名称"
        );
        join(if renaming { parent(rel) } else { rel }, name)
    };
    match end {
        Location::Local(root) => {
            if action == "cmp-mkdir" {
                fs::create_dir(safe_path(root, &dest)?)?;
            } else {
                let src = safe_path(root, rel)?;
                if action == "cmp-touch" {
                    fs::File::options()
                        .write(true)
                        .open(src)?
                        .set_modified(std::time::SystemTime::now())?;
                } else {
                    let target = safe_path(root, &dest)?;
                    ensure!(!target.try_exists()?, "目标已存在");
                    fs::rename(src, target)?;
                }
            }
        }
        Location::Cloud(m, dir) => {
            let client = cfg.client(&m.account)?;
            let new = join(dir, &dest);
            ensure!(
                !result
                    .rows
                    .iter()
                    .filter_map(|r| r.sides[s].as_ref())
                    .any(|e| contains(&dest, &e.path)),
                "目标已存在"
            );
            if action == "cmp-mkdir" {
                let tmp = tempfile::NamedTempFile::new()?;
                client.upload_file(&m.repo, tmp.path(), &join(&new, ".gitkeep"), |_| Ok(()))?;
            } else {
                ensure!(renaming, "云端时间由提交生成，无法单独设置");
                let changes: Vec<_> = result
                    .rows
                    .iter()
                    .filter_map(|r| r.sides[s].as_ref())
                    .filter(|e| !e.is_dir && contains(rel, &e.path))
                    .map(|e| {
                        (
                            join(dir, &e.path),
                            format!("{}{}", new, &e.path[rel.len()..]),
                        )
                    })
                    .collect();
                insight::check_journal(data)?;
                client.change_files_at(&m.repo, &changes, true, Some(&result.heads[s]))?;
                insight::add_operation(
                    data,
                    "rename",
                    Some(m),
                    "目录比较 · 重命名",
                    &serde_json::json!({"changes":changes}),
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn report(result: &Comparison, scope: &[usize], out: &Path) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(out.parent().context("输出目录无效")?)?;
    let mut file = std::io::BufWriter::new(&mut temp);
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    writeln!(
        file,
        "<!doctype html><meta charset=utf-8><title>目录比较报告</title><style>body{{font:14px system-ui;margin:2rem}}table{{border-collapse:collapse;width:100%}}td,th{{padding:6px;border:1px solid #ccd4de;text-align:left}}tr:nth-child(even){{background:#f5f7fa}}</style><h2>目录比较报告</h2><p>{} ⇄ {}</p><table><tr><th>左侧路径<th>字节<th>修改时间<th>状态<th>右侧路径<th>字节<th>修改时间",
        escape(&result.ends[0].label()),
        escape(&result.ends[1].label())
    )?;
    for &i in scope {
        let row = &result.rows[i];
        let cell = |s: usize| {
            row.sides[s]
                .as_ref()
                .map(|f| {
                    format!(
                        "<td>{}<td>{}<td>{}",
                        escape(&f.path),
                        if f.is_dir {
                            "目录".into()
                        } else {
                            f.size.to_string()
                        },
                        local_time(&f.last_modified)
                    )
                })
                .unwrap_or_else(|| "<td><td><td>".to_string())
        };
        writeln!(file, "<tr>{}<td>{}{}", cell(0), row.kind.label(), cell(1))?;
    }
    writeln!(file, "</table>")?;
    file.flush()?;
    drop(file);
    temp.persist(out)?;
    Ok(())
}

pub(super) fn jobs(cfg: &Config, r: &Comparison, s: usize, items: &[usize]) -> Result<Vec<Job>> {
    let d = 1 - s;
    for i in 0..2 {
        r.ends[i].check(cfg, &r.heads[i])?;
    }
    let mut jobs = Vec::new();
    for &i in items {
        let f = r.rows[i].file(s)?;
        if f.is_dir {
            continue;
        }
        check_local(r, i, s)?;
        check_local(r, i, d)?;
        let job = match &r.ends[s] {
            Location::Local(root) => {
                let Location::Cloud(m, _) = &r.ends[d] else {
                    bail!("队列适用于本地与云端之间的传输")
                };
                Job::upload(
                    &m.account,
                    &m.repo.kind,
                    &m.repo.id,
                    &r.ends[d].path(&r.rel(i, d)),
                    &safe_path(root, &f.path)?,
                )
            }
            Location::Cloud(m, _) => {
                let Location::Local(root) = &r.ends[d] else {
                    bail!("队列适用于本地与云端之间的传输")
                };
                let mut job = Job::download(
                    &m.account,
                    &m.repo.kind,
                    &m.repo.id,
                    &r.ends[s].path(&f.path),
                    &safe_path(root, &r.rel(i, d))?,
                    f.size,
                    &f.sha256,
                )
                .with_revision(&r.heads[s]);
                job.conflict = Conflict::Skip;
                job
            }
        };
        jobs.push(job);
    }
    ensure!(!jobs.is_empty(), "没有可加入的文件");
    Ok(jobs)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Batch {
    ends: [Location; 2],
    heads: [String; 2],
    rows: Vec<Row>,
    plan: Plan,
}

impl Plan {
    pub fn into_jobs(self, r: &Comparison) -> Result<Vec<Job>> {
        let mut jobs = Vec::new();
        for s in 0..2 {
            let d = 1 - s;
            if self.copy[s].is_empty() && (!self.copy[d].is_empty() || self.remove[s].is_empty()) {
                continue;
            }
            let mut plan = self.clone();
            plan.copy[d].clear();
            // Keep ancestor spellings for case-insensitive comparisons.
            let mut indices = BTreeSet::new();
            for &i in plan.copy.iter().chain(&plan.remove).flatten() {
                indices.insert(i);
                let mut key = parent(&r.rows[i].key);
                while !key.is_empty() {
                    indices.insert(r.index[key]);
                    key = parent(key);
                }
            }
            let remap: HashMap<_, _> = indices
                .iter()
                .copied()
                .enumerate()
                .map(|(new, old)| (old, new))
                .collect();
            let items = if plan.copy[s].is_empty() {
                &plan.remove[s]
            } else {
                &plan.copy[s]
            };
            let total = plan.copy[s]
                .iter()
                .map(|&i| r.rows[i].sides[s].as_ref().unwrap().size)
                .sum();
            let first = items[0];
            let mut local = PathBuf::new();
            let mut remote = r.rows[first].name().to_owned();
            let mut cloud = None;
            for side in [s, d] {
                let relative = r.rel(first, side);
                match &r.ends[side] {
                    Location::Local(root) => local = root.join(relative),
                    Location::Cloud(m, dir) => {
                        cloud = Some(m);
                        remote = join(dir, &relative);
                    }
                }
            }
            let (account, kind, repo) = cloud
                .map(|m| (m.account.as_str(), m.repo.kind.as_str(), m.repo.id.as_str()))
                .unwrap_or(("", "local", "本地比较"));
            if items.len() > 1 {
                remote = format!("{remote} 等 {} 项", items.len());
            }
            let mut job = Job::download(account, kind, repo, &remote, local, total, "");
            if matches!(r.ends[d], Location::Cloud(..)) {
                job.direction = Direction::Upload;
            }
            for i in plan.copy.iter_mut().chain(&mut plan.remove).flatten() {
                *i = remap[i];
            }
            let batch = Batch {
                ends: r.ends.clone(),
                heads: r.heads.clone(),
                rows: indices.into_iter().map(|i| r.rows[i].clone()).collect(),
                plan,
            };
            job.comparison = Some(serde_json::to_string(&batch)?.into());
            jobs.push(job);
        }
        ensure!(!jobs.is_empty(), "没有可添加的任务");
        Ok(jobs)
    }
}

pub(crate) fn run_queued(
    data: &Path,
    payload: &str,
    meter: manager_transfers::Meter,
) -> Result<()> {
    let Batch {
        ends,
        heads,
        rows,
        plan,
    } = serde_json::from_str(payload)?;
    check_roots(&ends)?;
    let cfg = Config::load(data)?;
    let index = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.key.clone(), i))
        .collect();
    let mut result = Comparison {
        ends,
        heads,
        rows,
        index,
        counts: [0; 6],
    };
    // Earlier jobs may have committed unrelated files since the preview.
    for s in 0..2 {
        let Location::Cloud(m, dir) = &result.ends[s] else {
            continue;
        };
        ensure!(
            cfg.mounts.iter().any(|x| x.key() == m.key()),
            "仓库已移除，请重新选择"
        );
        let client = cfg.client(&m.account)?;
        let head = client.master_revision(&m.repo)?;
        if head == result.heads[s] {
            continue;
        }
        let tree: HashMap<_, _> = client
            .snapshot_files(&m.repo, &head)?
            .into_iter()
            .map(|f| (f.path.clone(), f))
            .collect();
        for &i in plan.copy.iter().chain(&plan.remove).flatten() {
            let path = join(dir, &result.rel(i, s));
            let same = match (&result.rows[i].sides[s], tree.get(&path)) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    a.is_dir == b.is_dir
                        && a.size == b.size
                        && (a.is_dir
                            || !a.blob_id.is_empty() && a.blob_id == b.blob_id
                            || insight::is_sha(&a.sha256) && a.sha256 == b.sha256)
                }
                _ => false,
            };
            ensure!(same, "云端项目已变化，请重新比较：{path}");
        }
        result.heads[s] = head;
    }
    plan.execute(&cfg, data, &result, Some(meter))
}
