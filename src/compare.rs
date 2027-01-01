//! Directory comparison uses independent, immutable source listings.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

mod controls;
mod operations;
pub(super) use operations::run_queued;
mod view;
use operations::{Action, Plan};
#[cfg(test)]
mod tests;

const LOCAL_BIN: &str = ".msm-recycle";

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) enum Location {
    Local(PathBuf),
    Cloud(Mount, String),
}

fn display_path(path: &Path) -> &Path {
    #[cfg(windows)]
    let path = dunce::simplified(path);
    path
}

impl Location {
    fn label(&self) -> String {
        match self {
            Self::Local(p) => display_path(p).display().to_string(),
            Self::Cloud(m, dir) => format!("{} / {} /{}", m.repo.kind, m.repo.id, dir),
        }
    }

    fn writable(&self) -> bool {
        !matches!(self, Self::Cloud(m, _) if m.public())
    }

    fn path(&self, rel: &str) -> String {
        match self {
            Self::Local(p) => display_path(&p.join(rel)).display().to_string(),
            Self::Cloud(_, dir) => join(dir, rel),
        }
    }

    fn check(&self, cfg: &Config, head: &str) -> Result<()> {
        match self {
            Self::Cloud(m, _) => {
                ensure!(
                    cfg.mounts.iter().any(|x| x.key() == m.key()),
                    "仓库已移除，请重新选择"
                );
                ensure!(
                    cfg.client(&m.account)?.master_revision(&m.repo)? == head,
                    "云端已变化，请重新比较"
                );
            }
            Self::Local(dir) => ensure!(dir.canonicalize()? == *dir, "本地目录已变化"),
        }
        Ok(())
    }
}

fn same_repo(a: &Mount, b: &Mount) -> bool {
    a.repo.kind == b.repo.kind && a.repo.id.eq_ignore_ascii_case(&b.repo.id)
}

fn contains(root: &str, path: &str) -> bool {
    path == root || inside(path, root)
}

fn check_roots(ends: &[Location; 2]) -> Result<()> {
    for end in ends {
        if let Location::Cloud(m, dir) = end {
            if !dir.is_empty() {
                validate_path(dir)?;
            }
            ensure!(contains(&m.root, dir), "目录超出挂载范围");
        }
    }
    let overlap = match ends {
        [Location::Local(a), Location::Local(b)] => a.starts_with(b) || b.starts_with(a),
        [Location::Cloud(a, x), Location::Cloud(b, y)] if same_repo(a, b) => {
            contains(x, y) || contains(y, x)
        }
        _ => false,
    };
    ensure!(!overlap, "请选择两个互不包含的目录");
    Ok(())
}

fn protected(path: &str, trash: &str) -> bool {
    path.split('/').any(|part| {
        [LOCAL_BIN, ".git", ".manager-trash"]
            .iter()
            .any(|name| part.eq_ignore_ascii_case(name))
            || part.starts_with(".msm-") && part.ends_with(".part")
    }) || (!trash.is_empty() && contains(trash, path))
}

fn local_entry(path: &Path, rel: &str) -> Result<FileEntry> {
    let meta = path.symlink_metadata()?;
    ensure!(
        !linked(&meta) && (meta.is_file() || meta.is_dir()),
        "不支持链接或特殊文件：{rel}"
    );
    Ok(FileEntry {
        path: rel.to_owned(),
        is_dir: meta.is_dir(),
        size: if meta.is_file() { meta.len() } else { 0 },
        last_modified: OffsetDateTime::from(meta.modified()?).format(&Rfc3339)?,
        ..Default::default()
    })
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.is_symlink()
}

fn local_files(root: &Path) -> Result<Vec<FileEntry>> {
    let mut stack = vec![(root.to_owned(), String::new())];
    let mut files = vec![];
    while let Some((folder, prefix)) = stack.pop() {
        for entry in
            fs::read_dir(&folder).with_context(|| format!("无法读取 {}", folder.display()))?
        {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("存在非 UTF-8 文件名，无法安全比较"))?;
            if protected(&name, "") || linked(&entry.metadata()?) {
                continue;
            }
            let rel = join(&prefix, &name);
            validate_path(&rel)?;
            let item = local_entry(&entry.path(), &rel)?;
            if item.is_dir {
                stack.push((entry.path(), rel))
            }
            files.push(item);
        }
    }
    Ok(files)
}

fn cloud_files(end: &Location, entries: Vec<FileEntry>, trash: &str) -> Result<Vec<FileEntry>> {
    let Location::Cloud(m, dir) = end else {
        bail!("需要云端目录")
    };
    ensure!(contains(&m.root, dir), "目录超出挂载范围");
    let mut files = Vec::new();
    let mut dirs = HashSet::new();
    let mut found = dir.is_empty();
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    for mut f in entries {
        if f.path == *dir {
            ensure!(f.is_dir, "请选择目录");
            found = true;
            continue;
        }
        let Some(rel) = f.path.strip_prefix(&prefix) else {
            continue;
        };
        found = true;
        if protected(&f.path, trash) {
            continue;
        }
        validate_path(rel)?;
        let mut p = parent(rel);
        while !p.is_empty() && dirs.insert(p.to_owned()) {
            p = parent(p);
        }
        if f.is_dir {
            dirs.insert(rel.to_owned());
        } else {
            f.path = rel.to_owned();
            files.push(f)
        }
    }
    ensure!(found, "云端目录不存在，请重新选择");
    files.extend(dirs.into_iter().map(|path| FileEntry {
        path,
        is_dir: true,
        ..Default::default()
    }));
    Ok(files)
}

fn listing(cfg: &Config, data: &Path, m: &Mount) -> Result<(String, Vec<FileEntry>)> {
    let client = cfg.client(&m.account)?;
    let head = client.master_revision(&m.repo)?;
    let entries = match gateway_snapshot(data, m, &head) {
        Some(v) => v,
        None => client.snapshot_files(&m.repo, &head)?,
    };
    Ok((head, entries))
}

fn scan(
    cfg: &Config,
    data: &Path,
    mut ends: [Location; 2],
    fold_case: bool,
    refresh: Option<(&Comparison, &HashSet<String>)>,
) -> Result<Comparison> {
    for end in &mut ends {
        if let Location::Local(p) = end {
            *p = p.canonicalize()?;
        }
    }
    check_roots(&ends)?;
    let trash = cfg.settings.trash_root.trim_matches('/');
    let read = |end: &Location| -> Result<_> {
        match end {
            Location::Local(dir) => Ok((String::new(), local_files(dir)?)),
            Location::Cloud(m, _) => {
                let (head, items) = listing(cfg, data, m)?;
                Ok((head, cloud_files(end, items, trash)?))
            }
        }
    };
    let [(lh, left), (rh, right)] = if let [Location::Cloud(l, left_dir), Location::Cloud(r, _)] =
        &ends
        && same_repo(l, r)
        && l.account == r.account
    {
        let (head, items) = listing(cfg, data, l)?;
        let subset = items
            .iter()
            .filter(|f| contains(left_dir, &f.path))
            .cloned()
            .collect();
        [
            (head.clone(), cloud_files(&ends[0], subset, trash)?),
            (head, cloud_files(&ends[1], items, trash)?),
        ]
    } else {
        std::thread::scope(|s| -> Result<_> {
            let l = s.spawn(|| read(&ends[0]));
            let right = read(&ends[1])?;
            Ok([
                l.join()
                    .map_err(|_| anyhow::anyhow!("目录读取任务异常"))??,
                right,
            ])
        })?
    };
    let heads = [lh, rh];
    let mut files = [left, right];
    // Refresh both manifests together. Only reuse prior hashes outside the selected subtrees.
    if let Some((old, selected)) = refresh {
        for (side, items) in files.iter_mut().enumerate() {
            if heads[side] != old.heads[side] {
                continue;
            }
            for item in items
                .iter_mut()
                .filter(|f| !f.is_dir && !insight::is_sha(&f.sha256))
            {
                let key = if fold_case {
                    item.path.to_lowercase()
                } else {
                    item.path.clone()
                };
                if !under(selected, &key)
                    && let Some(f) = old
                        .index
                        .get(&key)
                        .and_then(|&i| old.rows[i].sides[side].as_ref())
                    && f.path == item.path
                    && f.size == item.size
                    && f.last_modified == item.last_modified
                {
                    item.sha256.clone_from(&f.sha256);
                }
            }
        }
    }
    align(ends, heads, files, fold_case)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Diff {
    Same,
    Different,
    Left,
    Right,
    Unknown,
    Conflict,
}

impl Diff {
    fn label(self) -> &'static str {
        ["一致", "不同", "仅左", "仅右", "待校验", "冲突"][self as usize]
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Row {
    key: String,
    sides: [Option<FileEntry>; 2],
    kind: Diff,
}

impl Row {
    fn name(&self) -> &str {
        &self.sides[0]
            .as_ref()
            .or(self.sides[1].as_ref())
            .unwrap()
            .path
    }
    fn dir(&self) -> bool {
        self.sides.iter().flatten().any(|e| e.is_dir)
    }
    fn file(&self, side: usize) -> Result<&FileEntry> {
        self.sides[side].as_ref().context("所选侧没有此项目")
    }
}

#[derive(Clone)]
struct Comparison {
    ends: [Location; 2],
    heads: [String; 2],
    rows: Vec<Row>,
    counts: [usize; 6],
    index: HashMap<String, usize>,
}

impl Comparison {
    fn rel(&self, i: usize, side: usize) -> String {
        let row = &self.rows[i];
        if let Some(e) = &row.sides[side] {
            return e.path.clone();
        }
        let mut key = parent(&row.key);

        let mut rest = row.name();
        while !key.is_empty() {
            rest = parent(rest);
            let suffix = &row.name()[rest.len() + 1..];
            if let Some(dir) = &self.rows[self.index[key]].sides[side] {
                return join(&dir.path, suffix);
            }
            key = parent(key);
        }
        row.name().to_owned()
    }
}

fn digest(mut reader: impl Read, size: u64, buf: &mut [u8]) -> Result<String> {
    let mut hash = Sha256::new();
    let mut n = 0;
    loop {
        let len = reader.read(buf)?;
        if len == 0 {
            break;
        }
        hash.update(&buf[..len]);
        n += len as u64;
        ensure!(n <= size, "文件内容在读取时发生变化");
    }
    ensure!(n == size, "读取长度与清单不符");
    Ok(format!("{:x}", hash.finalize()))
}

fn classify(
    sides: &mut [Option<FileEntry>; 2],
    ends: &[Location; 2],
    buf: &mut [u8],
) -> Result<Diff> {
    let [Some(a), Some(b)] = sides else {
        return Ok(if sides[0].is_some() {
            Diff::Left
        } else {
            Diff::Right
        });
    };
    if a.is_dir != b.is_dir {
        return Ok(Diff::Conflict);
    }
    if a.is_dir {
        return Ok(Diff::Same);
    }
    if a.size != b.size {
        return Ok(Diff::Different);
    }
    if a.size == 0 {
        return Ok(Diff::Same);
    }
    if !a.blob_id.is_empty() && a.blob_id == b.blob_id {
        return Ok(Diff::Same);
    }
    if (matches!(ends[0], Location::Local(_)) || insight::is_sha(&a.sha256))
        && (matches!(ends[1], Location::Local(_)) || insight::is_sha(&b.sha256))
    {
        for (f, end) in [(&mut *a, &ends[0]), (&mut *b, &ends[1])] {
            if let Location::Local(p) = end
                && !insight::is_sha(&f.sha256)
            {
                f.sha256 = digest(
                    fs::File::open(operations::safe_path(p, &f.path)?)?,
                    f.size,
                    buf,
                )?;
            }
        }
        return Ok(if a.sha256.eq_ignore_ascii_case(&b.sha256) {
            Diff::Same
        } else {
            Diff::Different
        });
    }
    Ok(Diff::Unknown)
}

fn align(
    ends: [Location; 2],
    heads: [String; 2],
    files: [Vec<FileEntry>; 2],
    fold_case: bool,
) -> Result<Comparison> {
    let mut pairs = BTreeMap::<String, [Option<FileEntry>; 2]>::new();
    for (side, items) in files.into_iter().enumerate() {
        for file in items {
            let key = if fold_case {
                file.path.to_lowercase()
            } else {
                file.path.clone()
            };
            let entry = &mut pairs.entry(key).or_default()[side];
            ensure!(
                entry.is_none(),
                "存在重名路径，无法按当前规则对齐：{}",
                file.path
            );
            *entry = Some(file);
        }
    }
    let mut rows = Vec::with_capacity(pairs.len());
    let mut buf = vec![0; 1024 * 1024];
    let mut index = HashMap::new();

    for (key, mut sides) in pairs {
        let mut kind = classify(&mut sides, &ends, &mut buf)?;
        if let Some(&p) = index.get(parent(&key)) {
            let ancestor: &Row = &rows[p];
            if ancestor.kind == Diff::Conflict {
                kind = Diff::Conflict;
            }
        }
        index.insert(key.clone(), rows.len());
        let row = Row { key, sides, kind };

        rows.push(row);
    }
    let mut result = Comparison {
        ends,
        heads,
        rows,
        counts: [0; 6],
        index,
    };
    result.summarize();
    Ok(result)
}

impl Comparison {
    fn summarize(&mut self) {
        let Self {
            rows,
            counts,
            index,
            ..
        } = self;
        *counts = [0; 6];
        for row in rows.iter_mut() {
            if !row.dir() || row.kind == Diff::Conflict {
                counts[row.kind as usize] += 1;
            } else if row.sides.iter().all(Option::is_some) {
                row.kind = Diff::Same;
            }
        }
        for i in (0..rows.len()).rev() {
            let row = &rows[i];
            let kind = row.kind;
            if let Some(&p) = index.get(parent(&row.key)) {
                let folder = &mut rows[p];
                if matches!(folder.kind, Diff::Same | Diff::Unknown) && kind != Diff::Same {
                    folder.kind = if kind == Diff::Unknown {
                        Diff::Unknown
                    } else {
                        Diff::Different
                    };
                }
            }
        }
    }
}

#[derive(Default)]
struct Picker {
    side: usize,
    target: Option<Action>,
    mount: Option<Mount>,
    dir: String,
    levels: HashMap<String, Vec<String>>,
    loading: bool,
    error: Option<String>,
    repositories: Vec<String>,
    hits: Vec<usize>,
    scroll: UniformListScrollHandle,
}

impl Picker {
    fn names(&self) -> &[String] {
        if self.mount.is_some() {
            self.levels
                .get(&self.dir)
                .map(Vec::as_slice)
                .unwrap_or_default()
        } else {
            &self.repositories
        }
    }
}

fn child_folders(dir: &str, entries: Vec<FileEntry>, trash: &str) -> Vec<String> {
    let mut names = BTreeSet::new();
    for entry in entries {
        let path = if entry.is_dir {
            entry.path.as_str()
        } else {
            parent(&entry.path)
        };
        if !inside(path, dir) || path.is_empty() {
            continue;
        }
        let name = path[dir.len()..]
            .trim_start_matches('/')
            .split('/')
            .next()
            .unwrap();
        if validate_path(name).is_ok() && !protected(&join(dir, name), trash) {
            names.insert(name.to_owned());
        }
    }
    names.into_iter().collect()
}

#[derive(Default)]
pub(super) struct CompareUi {
    pub(super) ends: [Option<Location>; 2],
    result: Option<Arc<Comparison>>,
    generation: u64,
    picker_generation: u64,
    loading: bool,
    busy: bool,
    folder: String,
    expanded: HashSet<String>,
    fold_case: bool,
    filter: usize,
    visible: Vec<usize>,
    scope: Vec<usize>,
    selection: BTreeSet<usize>,
    anchor: usize,
    side: usize,
    ignored: HashSet<String>,
    excluded: HashSet<String>,
    scroll: UniformListScrollHandle,
    picker: Option<Picker>,
    sync_menu: bool,
    panel: Option<Panel>,
    preview: Option<(Arc<Comparison>, Plan)>,
    opened: Vec<tempfile::TempDir>,
}

struct Panel {
    title: String,
    subtitle: String,
    lines: Vec<([String; 2], bool)>,
    scroll: UniformListScrollHandle,
}

fn under(set: &HashSet<String>, key: &str) -> bool {
    if set.is_empty() {
        return false;
    }
    let mut p = key;
    while !p.is_empty() {
        if set.contains(p) {
            return true;
        }
        p = parent(p);
    }
    false
}

impl CompareUi {
    pub(super) fn dismiss(&mut self) {
        self.panel = None;
        self.preview = None;
        self.picker = None;
        self.sync_menu = false;
    }

    fn result(&self) -> Result<Arc<Comparison>> {
        self.result.clone().context("请先选择两个目录并比较")
    }

    fn single(&self) -> Result<usize> {
        ensure!(self.selection.len() == 1, "请选择一项");
        Ok(*self.selection.first().unwrap())
    }

    fn targets(&self, all: bool) -> Result<Vec<usize>> {
        let result = self.result()?;
        ensure!(all || !self.selection.is_empty(), "请先选择项目");
        let selected = self
            .selection
            .iter()
            .map(|&i| result.rows[i].key.clone())
            .collect();
        let indices = self
            .scope
            .iter()
            .copied()
            .filter(|&i| {
                let key = &result.rows[i].key;
                (self.selection.is_empty() || under(&selected, key)) && !under(&self.ignored, key)
            })
            .collect::<Vec<_>>();
        ensure!(!indices.is_empty(), "没有可操作的项目");
        Ok(indices)
    }

    fn plan(&mut self, result: Arc<Comparison>, indices: &[usize], action: Action) -> Result<()> {
        let plan = Plan::build(&result, indices, action)?;
        let mut lines = vec![];
        for side in 0..2 {
            for &i in &plan.copy[side] {
                let r = &result.rows[i];
                let mut line = [String::new(), String::new()];
                let arrow = if side == 0 { "→" } else { "←" };
                line[side] = format!("{arrow}  {}", r.file(side)?.path);
                let effect = if r.sides[1 - side].is_some() {
                    "覆盖"
                } else {
                    "新增"
                };
                line[1 - side] = format!("{effect}  {}", result.rel(i, 1 - side));
                lines.push((line, true));
            }
            for &i in &plan.remove[side] {
                let mut line = [String::new(), String::new()];
                line[side] = format!("回收  {}", result.rows[i].file(side)?.path);
                lines.push((line, true));
            }
        }
        self.panel = Some(Panel {
            title: "确认同步范围".into(),
            subtitle: format!(
                "左侧  {}\n右侧  {}\n{}\n本地回收至 .msm-recycle，云端回收至比较目录下的 .manager-trash。",
                result.ends[0].label(),
                result.ends[1].label(),
                plan.summary()
            ),
            lines,
            scroll: Default::default(),
        });
        self.preview = Some((result, plan));
        Ok(())
    }
}
