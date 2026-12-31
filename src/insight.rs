//! Local workspace tools: operation journal, recycle bin, snapshots, analytics,
//! batch rename planning. All planning is pure so the
//! UI can preview before touching a remote repository.
use super::*;
use regex::Regex;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const DEFAULT_TRASH_ROOT: &str = ".manager-trash";

fn in_trash(path: &str, root: &str) -> bool {
    path == root || inside(path, root) || path.split('/').any(|part| part == DEFAULT_TRASH_ROOT)
}

#[derive(Clone, Debug, Default)]
pub struct OpRecord {
    pub id: i64,
    pub ts: i64,
    pub kind: String,
    pub account: String,
    pub repo_kind: String,
    pub repo_id: String,
    pub title: String,
    pub payload: String,
    pub file_count: usize,
    /// 0 active, 1 restored/undone, 2 permanently deleted
    pub state: i64,
}

fn ops_db(data: &Path) -> Result<Connection> {
    fs::create_dir_all(data)?;
    let db = Connection::open(data.join("operations.sqlite3"))?;
    db.busy_timeout(std::time::Duration::from_secs(8))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS operations(
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             ts INTEGER NOT NULL,
             kind TEXT NOT NULL,
             account TEXT NOT NULL,
             repo_kind TEXT NOT NULL,
             repo_id TEXT NOT NULL,
             title TEXT NOT NULL,
             payload TEXT NOT NULL,
             state INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS snapshots(
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             ts INTEGER NOT NULL,
             account TEXT NOT NULL,
             repo_kind TEXT NOT NULL,
             repo_id TEXT NOT NULL,
             name TEXT NOT NULL,
             revision TEXT NOT NULL,
             note TEXT NOT NULL
         );",
    )?;
    Ok(db)
}

/// Detect missing write access before a remote change needs an undo record.
pub(super) fn check_journal(data: &Path) -> Result<()> {
    ops_db(data)?.execute_batch("BEGIN IMMEDIATE; ROLLBACK;")?;
    Ok(())
}

pub fn add_operation(
    data: &Path,
    kind: &str,
    mount: Option<&Mount>,
    title: &str,
    payload: &serde_json::Value,
) -> Result<i64> {
    let db = ops_db(data)?;
    let (account, kind_name, repo_id) = match mount {
        Some(m) => (m.account.as_str(), m.repo.kind.as_str(), m.repo.id.as_str()),
        None => ("", "", ""),
    };
    db.execute(
        "INSERT INTO operations(ts,kind,account,repo_kind,repo_id,title,payload) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![now(), kind, account, kind_name, repo_id, title, payload.to_string()],
    )?;
    Ok(db.last_insert_rowid())
}

pub fn list_operations(data: &Path, limit: usize) -> Vec<OpRecord> {
    let Ok(db) = ops_db(data) else {
        return Vec::new();
    };
    let Ok(mut stmt) = db.prepare(
        "SELECT id,ts,kind,account,repo_kind,repo_id,title,payload,state,
         CASE WHEN json_valid(payload) THEN coalesce(json_array_length(payload,'$.files'), json_array_length(payload,'$.changes'), 0) ELSE 0 END
         FROM operations ORDER BY id DESC LIMIT ?1",
    ) else {
        return Vec::new();
    };
    stmt.query_map([limit as i64], |row| {
        Ok(OpRecord {
            id: row.get(0)?,
            ts: row.get(1)?,
            kind: row.get(2)?,
            account: row.get(3)?,
            repo_kind: row.get(4)?,
            repo_id: row.get(5)?,
            title: row.get(6)?,
            payload: row.get(7)?,
            state: row.get(8)?,
            file_count: row.get(9)?,
        })
    })
    .map(|rows| rows.filter_map(|r| r.ok()).collect())
    .unwrap_or_default()
}

pub fn set_operation_state(data: &Path, id: i64, state: i64) -> Result<()> {
    ops_db(data)?.execute(
        "UPDATE operations SET state=?1 WHERE id=?2",
        params![state, id],
    )?;
    Ok(())
}

/// File-level trash pairs. Original repository-relative paths are preserved
/// below `<root>/<date>/<task>/`, so a later restore is an exact inverse move.
pub fn trash_pairs(
    listing: &[FileEntry],
    selected: &[String],
    root: &str,
    date: &str,
    task: &str,
) -> Result<Vec<(String, String)>> {
    let root = root.trim_matches('/');
    ensure!(
        !root.is_empty() && validate_path(root).is_ok(),
        "回收站目录无效"
    );
    validate_path(task)?;
    validate_path(date)?;
    ensure!(!selected.is_empty(), "请选择要删除的文件");
    let paths: HashSet<_> = selected.iter().map(String::as_str).collect();
    ensure!(paths.len() == selected.len(), "重复选择了源路径");
    for path in selected {
        validate_path(path)?;
        ensure!(!in_trash(path, root), "所选项目已在回收站中");
        let mut dir = parent(path);
        while !dir.is_empty() {
            ensure!(!paths.contains(dir), "重复选择了目录及其子项");
            dir = parent(dir);
        }
    }
    let mut pairs = Vec::new();
    let mut matched = HashSet::new();
    for entry in listing.iter().filter(|e| !e.is_dir) {
        let mut path = entry.path.as_str();
        while !path.is_empty() {
            if paths.contains(path) {
                ensure!(!in_trash(&entry.path, root), "所选目录包含回收站");
                let dest = format!("{root}/{date}/{task}/{}", entry.path);
                validate_path(&dest)?;
                matched.insert(path);
                pairs.push((entry.path.clone(), dest));
                break;
            }
            path = parent(path);
        }
    }
    ensure!(matched.len() == paths.len(), "所选项目为空或不存在");
    Ok(pairs)
}

pub fn trash_task_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

pub fn trash_date() -> String {
    let t = time::OffsetDateTime::now_utc();
    format!("{:04}-{:02}-{:02}", t.year(), u8::from(t.month()), t.day())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub id: i64,
    pub ts: i64,
    pub account: String,
    pub repo_kind: String,
    pub repo_id: String,
    pub name: String,
    pub revision: String,
    pub note: String,
}

pub fn add_snapshot(data: &Path, snapshot: &Snapshot) -> Result<i64> {
    ensure!(!snapshot.name.trim().is_empty(), "请输入快照名称");
    ensure!(
        snapshot.revision.len() == 40 && snapshot.revision.bytes().all(|b| b.is_ascii_hexdigit()),
        "不是有效的提交 ID"
    );
    let db = ops_db(data)?;
    db.execute(
        "INSERT INTO snapshots(ts,account,repo_kind,repo_id,name,revision,note) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            now(),
            snapshot.account,
            snapshot.repo_kind,
            snapshot.repo_id,
            snapshot.name.trim(),
            snapshot.revision,
            snapshot.note
        ],
    )?;
    Ok(db.last_insert_rowid())
}

pub fn list_snapshots(data: &Path, account: &str, kind: &str, repo_id: &str) -> Vec<Snapshot> {
    let Ok(db) = ops_db(data) else {
        return Vec::new();
    };
    let Ok(mut stmt) = db.prepare(
        "SELECT id,ts,account,repo_kind,repo_id,name,revision,note FROM snapshots
         WHERE account=?1 AND repo_kind=?2 AND repo_id=?3 ORDER BY id DESC",
    ) else {
        return Vec::new();
    };
    stmt.query_map(params![account, kind, repo_id], |row| {
        Ok(Snapshot {
            id: row.get(0)?,
            ts: row.get(1)?,
            account: row.get(2)?,
            repo_kind: row.get(3)?,
            repo_id: row.get(4)?,
            name: row.get(5)?,
            revision: row.get(6)?,
            note: row.get(7)?,
        })
    })
    .map(|rows| rows.filter_map(|r| r.ok()).collect())
    .unwrap_or_default()
}

pub fn remove_snapshot(data: &Path, id: i64) -> Result<()> {
    ops_db(data)?.execute("DELETE FROM snapshots WHERE id=?1", [id])?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Storage analytics
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
pub struct FileRef {
    pub mount: Mount,
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub lfs: bool,
    pub modified: String,
}

#[derive(Clone, Debug, Default)]
pub struct RepoStat {
    pub mount_key: String,
    pub label: String,
    pub repo_label: String,
    pub repo_kind: String,
    pub repo_id: String,
    pub files: usize,
    pub size: u64,
    pub lfs_files: usize,
    pub lfs_size: u64,
    pub no_hash: usize,
    pub no_date: usize,
    pub trash_files: usize,
    pub trash_size: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ExtStat {
    pub ext: String,
    pub files: usize,
    pub size: u64,
}

#[derive(Clone, Default)]
pub struct DupGroup {
    pub sha256: String,
    pub size: u64,
    pub files: Vec<FileRef>,
}

#[derive(Clone, Default)]
pub struct Analytics {
    pub repos: Vec<RepoStat>,
    pub files: usize,
    pub dirs: usize,
    pub size: u64,
    pub lfs_files: usize,
    pub lfs_size: u64,
    pub no_hash: usize,
    pub no_date: usize,
    pub deep: usize,
    pub trash_files: usize,
    pub trash_size: u64,
    pub extensions: Vec<ExtStat>,
    pub largest: Vec<FileRef>,
    pub duplicates: Vec<DupGroup>,
    pub duplicate_files: usize,
    pub duplicate_bytes: u64,
    pub generated_at: i64,
}

pub struct DedupBatch {
    pub mount: Mount,
    pub expected: HashMap<String, (String, u64)>,
    pub changes: Vec<(String, String)>,
    pub bytes: u64,
}

impl DedupBatch {
    pub fn verify(&self, files: &[FileEntry]) -> Result<()> {
        let mut matched = 0;
        for file in files {
            if let Some((sha, size)) = self.expected.get(&file.path) {
                ensure!(
                    !file.is_dir && file.size == *size && file.sha256.eq_ignore_ascii_case(sha),
                    "重复项已变化，请更新索引：{}",
                    file.path
                );
                matched += 1;
            }
        }
        ensure!(
            matched == self.expected.len(),
            "保留文件或副本已变化，请更新索引"
        );
        Ok(())
    }
}

pub fn dedup_plan(analytics: &Analytics, config: &Config) -> Result<Vec<DedupBatch>> {
    let writable: HashSet<_> = config
        .mounts
        .iter()
        .filter(|m| !m.public() && config.accounts.iter().any(|a| a.id == m.account))
        .map(Mount::key)
        .collect();
    let root = config.settings.trash_root.trim().trim_matches('/');
    let root = if root.is_empty() {
        DEFAULT_TRASH_ROOT
    } else {
        root
    };
    validate_path(root)?;
    let prefix = format!("{root}/{}/{}", trash_date(), trash_task_id());
    let mut batches = BTreeMap::new();
    for group in &analytics.duplicates {
        if group.files.len() < 2
            || group
                .files
                .iter()
                .any(|f| !writable.contains(&f.mount.key()))
        {
            continue;
        }
        for (i, file) in group.files.iter().enumerate() {
            validate_path(&file.path)?;
            ensure!(
                inside(&file.path, &file.mount.root) && !in_trash(&file.path, root),
                "重复项不在清理范围内"
            );
            let key = (&file.mount.repo.kind, file.mount.repo.id.to_lowercase());
            let batch = batches.entry(key).or_insert_with(|| DedupBatch {
                mount: file.mount.clone(),
                expected: HashMap::new(),
                changes: Vec::new(),
                bytes: 0,
            });
            ensure!(
                batch
                    .expected
                    .insert(file.path.clone(), (group.sha256.clone(), group.size))
                    .is_none(),
                "重复项指向同一文件"
            );
            if i > 0 {
                batch
                    .changes
                    .push((file.path.clone(), format!("{prefix}/{}", file.path)));
                batch.bytes += file.size;
            }
        }
    }
    ensure!(
        !batches.is_empty(),
        "没有可安全清理的重复项（需要可写账户仓库）"
    );
    Ok(batches.into_values().collect())
}

pub fn is_sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn analyze(data: &Path, c: &Config) -> Result<Analytics> {
    let mut a = Analytics {
        generated_at: now(),
        ..Default::default()
    };
    let trash_root = {
        let r = c.settings.trash_root.trim_matches('/');
        if r.is_empty() { DEFAULT_TRASH_ROOT } else { r }
    };
    // A public mount and an account mount can refer to the very same file.
    let mut groups: BTreeMap<_, Vec<&Mount>> = BTreeMap::new();
    for m in &c.mounts {
        groups
            .entry((&m.repo.kind, m.repo.id.to_lowercase()))
            .or_default()
            .push(m);
    }
    let account_label = |id: &str| {
        if id.is_empty() {
            "公共池".to_string()
        } else {
            c.accounts
                .iter()
                .find(|x| x.id == id)
                .map(|x| x.label.clone())
                .unwrap_or_else(|| "已移除账户".to_string())
        }
    };
    let mut ext: HashMap<String, (usize, u64)> = HashMap::new();
    let mut dup: HashMap<(String, u64), Vec<FileRef>> = HashMap::new();
    for mounts in groups.values_mut() {
        mounts.sort_by_key(|m| (m.public(), m.root.len()));
        let mut dirs_seen = HashSet::new();
        let mut seen = HashSet::new();
        let mut covered: Vec<&str> = Vec::new();
        for &mount in mounts.iter() {
            if covered
                .iter()
                .any(|r| mount.root == *r || inside(&mount.root, r))
            {
                continue;
            }
            let files = cache(data, mount, None)?;
            if files.is_empty() {
                continue;
            }
            covered.push(&mount.root);
            let mut stat = RepoStat {
                mount_key: mount.key(),
                label: account_label(&mount.account),
                repo_label: format!("{} / {}", mount.repo.kind, mount.repo.id),
                repo_kind: mount.repo.kind.clone(),
                repo_id: mount.repo.id.clone(),
                ..Default::default()
            };
            for f in &files {
                if !inside(&f.path, &mount.root) || validate_path(&f.path).is_err() {
                    continue;
                }
                if mounts.len() > 1 && !seen.insert(f.path.clone()) {
                    continue;
                }
                let in_trash = in_trash(&f.path, trash_root);
                if f.is_dir {
                    if !in_trash && dirs_seen.insert(f.path.clone()) {
                        a.dirs += 1;
                    }
                    continue;
                }
                if in_trash {
                    stat.trash_files += 1;
                    stat.trash_size += f.size;
                    a.trash_files += 1;
                    a.trash_size += f.size;
                    continue;
                }
                stat.files += 1;
                stat.size += f.size;
                a.files += 1;
                a.size += f.size;
                if f.last_modified.is_empty() {
                    stat.no_date += 1;
                    a.no_date += 1;
                }
                if f.lfs {
                    stat.lfs_files += 1;
                    stat.lfs_size += f.size;
                    a.lfs_files += 1;
                    a.lfs_size += f.size;
                }
                if f.sha256.is_empty() {
                    stat.no_hash += 1;
                    a.no_hash += 1;
                }
                if f.path.matches('/').count() > 8 {
                    a.deep += 1;
                }
                // Parent directories, including ones the server did not list explicitly.
                let mut p = parent(&f.path);
                while !p.is_empty() && p != mount.root {
                    if !dirs_seen.contains(p) && dirs_seen.insert(p.to_string()) {
                        a.dirs += 1;
                    }
                    p = parent(p);
                }
                let e = basename(&f.path)
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_lowercase())
                    .filter(|e| !e.is_empty())
                    .unwrap_or_else(|| "(none)".into());
                let slot = ext.entry(e).or_default();
                slot.0 += 1;
                slot.1 += f.size;
                let reference = FileRef {
                    mount: mount.clone(),
                    path: f.path.clone(),
                    size: f.size,
                    sha256: f.sha256.to_ascii_lowercase(),
                    lfs: f.lfs,
                    modified: f.last_modified.clone(),
                };
                if a.largest.len() < 20 || a.largest[19].size < f.size {
                    let pos = a.largest.partition_point(|e| e.size >= f.size);
                    a.largest.insert(pos, reference.clone());
                    a.largest.truncate(20);
                }
                if is_sha(&f.sha256) && f.size > 0 {
                    dup.entry((reference.sha256.clone(), f.size))
                        .or_default()
                        .push(reference);
                }
            }
            a.repos.push(stat);
        }
    }
    a.repos.sort_by_key(|x| std::cmp::Reverse(x.size));
    a.extensions = ext
        .into_iter()
        .map(|(ext, (files, size))| ExtStat { ext, files, size })
        .collect();
    a.extensions.sort_by_key(|x| std::cmp::Reverse(x.size));
    a.extensions.truncate(14);
    let mut duplicates: Vec<DupGroup> = dup
        .into_iter()
        .filter(|(_, files)| files.len() > 1)
        .map(|((sha256, _), mut files)| {
            files.sort_by_cached_key(|f| std::cmp::Reverse(commit_time(&f.modified)));
            DupGroup {
                sha256,
                size: files[0].size,
                files,
            }
        })
        .collect();
    duplicates.sort_by(|x, y| {
        (y.files.len() as u64 * y.size)
            .saturating_sub(y.size)
            .cmp(&(x.files.len() as u64 * x.size).saturating_sub(x.size))
    });
    a.duplicate_files = duplicates.iter().map(|g| g.files.len()).sum();
    a.duplicate_bytes = duplicates
        .iter()
        .map(|g| g.size.saturating_mul(g.files.len() as u64 - 1))
        .sum();
    a.duplicates = duplicates;
    Ok(a)
}

// ---------------------------------------------------------------------------
// Batch rename
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct RenameRule {
    pub find: String,
    pub replace: String,
    pub prefix: String,
    pub suffix: String,
    pub start: Option<u32>,
    pub pad: usize,
    pub case_mode: String,
    pub regex: bool,
    pub keep_ext: bool,
}

impl RenameRule {
    /// Nine form fields: find, replace, prefix, suffix, start, pad, case, regex, keep-ext.
    pub fn from_fields(v: &[String]) -> Result<Self> {
        ensure!(v.len() >= 9, "重命名参数不完整");
        let start = if v[4].trim().is_empty() {
            None
        } else {
            Some(v[4].trim().parse::<u32>().context("编号起始应为数字")?)
        };
        let pad = if v[5].trim().is_empty() {
            1
        } else {
            v[5].trim().parse::<usize>().context("编号位数应为数字")?
        };
        ensure!(pad <= 8, "编号位数最多 8 位");
        let truthy = |s: &str| {
            matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "是" | "正则"
            )
        };
        Ok(Self {
            find: v[0].clone(),
            replace: v[1].clone(),
            prefix: v[2].clone(),
            suffix: v[3].clone(),
            start,
            pad: pad.max(1),
            case_mode: v[6].trim().to_ascii_lowercase(),
            regex: truthy(&v[7]),
            keep_ext: truthy(&v[8]),
        })
    }
}

fn rename_one(
    rule: &RenameRule,
    regex: Option<&Regex>,
    name: &str,
    is_dir: bool,
    seq: usize,
) -> Result<String> {
    let (stem, ext) = if rule.keep_ext
        && !is_dir
        && let Some((s, e)) = name.rsplit_once('.')
        && !s.is_empty()
    {
        (s.to_string(), format!(".{e}"))
    } else {
        (name.to_string(), String::new())
    };
    let mut stem = if let Some(re) = regex {
        re.replace_all(&stem, rule.replace.as_str()).into_owned()
    } else if rule.find.is_empty() {
        stem
    } else {
        stem.replace(&rule.find, &rule.replace)
    };
    if let Some(start) = rule.start {
        let number = format!("{:0width$}", start as usize + seq, width = rule.pad);
        if stem.contains("{n}") {
            stem = stem.replace("{n}", &number);
        } else {
            stem.push('-');
            stem.push_str(&number);
        }
    }
    stem = format!("{}{}{}", rule.prefix, stem, rule.suffix);
    let mut name = format!("{stem}{ext}");
    match rule.case_mode.as_str() {
        "upper" | "大写" => name = name.to_uppercase(),
        "lower" | "小写" => name = name.to_lowercase(),
        _ => {}
    }
    ensure!(!name.is_empty(), "重命名结果为空");
    ensure!(
        !name.contains(['/', '\\', '\0'])
            && !name.chars().any(char::is_control)
            && !matches!(name.as_str(), "." | "..")
            && !name.ends_with(['.', ' ']),
        "重命名结果含不安全名称：{name}"
    );
    Ok(name)
}

/// Plan a batch rename for entries selected in one directory. Directories are
/// expanded to their descendant files; destinations keep the same tree shape.
pub fn plan_rename(
    listing: &[FileEntry],
    selected: &[String],
    rule: &RenameRule,
) -> Result<Vec<(String, String)>> {
    ensure!(!selected.is_empty(), "请先选择要重命名的文件或目录");
    let regex = (rule.regex && !rule.find.is_empty())
        .then(|| Regex::new(&rule.find))
        .transpose()
        .context("正则表达式无效")?;
    let by_path: BTreeMap<&str, &FileEntry> =
        listing.iter().map(|e| (e.path.as_str(), e)).collect();
    let parent_dir = parent(selected[0].as_str());
    let mut selected_sorted: Vec<&String> = selected.iter().collect();
    selected_sorted.sort();
    let mut renames: Vec<(String, String)> = Vec::new();
    let mut targets: HashSet<String> = HashSet::new();
    let mut changed = 0usize;
    for (seq, chosen) in selected_sorted.iter().enumerate() {
        validate_path(chosen)?;
        ensure!(
            parent(chosen) == parent_dir,
            "批量重命名要求所选项目位于同一目录"
        );
        let entry = by_path
            .get(chosen.as_str())
            .with_context(|| format!("所选项目不存在：{chosen}"))?;
        let new_name = rename_one(
            rule,
            regex.as_ref(),
            basename(&entry.path),
            entry.is_dir,
            seq,
        )?;
        if new_name == basename(&entry.path) {
            continue;
        }
        changed += 1;
        let new_root = join(parent_dir, &new_name);
        ensure!(
            !by_path.contains_key(new_root.as_str()),
            "目标已存在：{new_root}"
        );
        ensure!(
            targets.insert(new_root.clone()),
            "重命名结果重复：{new_root}"
        );
        if entry.is_dir {
            let prefix = format!("{}/", entry.path);
            for (_, item) in by_path
                .range(prefix.as_str()..)
                .take_while(|(p, _)| p.starts_with(&prefix))
                .filter(|(_, e)| !e.is_dir)
            {
                let suffix = &item.path[prefix.len()..];
                let dest = format!("{new_root}/{suffix}");
                validate_path(&dest)?;
                ensure!(targets.insert(dest.clone()), "重命名结果重复：{dest}");
                renames.push((item.path.clone(), dest));
            }
        } else {
            validate_path(&new_root)?;
            renames.push((entry.path.clone(), new_root));
        }
    }
    ensure!(changed > 0, "没有名称会发生变化");
    ensure!(!renames.is_empty(), "所选目录为空，无法重命名");
    // A destination may not already exist (case-sensitive comparison), nor may
    // any destination collide with another destination.
    for (src, dest) in &renames {
        if dest != src {
            ensure!(!by_path.contains_key(dest.as_str()), "目标已存在：{dest}");
        }
    }
    Ok(renames)
}

#[cfg(test)]
mod tests {
    use super::{
        Config, FileEntry, Mount, RenameRule, Settings, analyze, cache, plan_rename, rename_one,
        trash_pairs,
    };
    use modelscope_client::Repo;

    fn file(path: &str, size: u64, sha: &str) -> FileEntry {
        FileEntry {
            path: path.into(),
            size,
            sha256: sha.into(),
            ..Default::default()
        }
    }

    fn rule_fields(values: [&str; 9]) -> Vec<String> {
        values.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn rename_rule_handles_regex_numbering_and_conflicts() {
        let rule = RenameRule::from_fields(&rule_fields([
            r"^\[.*\] (.*) - (\d+)$",
            "$1 S01E$2",
            "",
            "",
            "",
            "",
            "",
            "1",
            "1",
        ]))
        .unwrap();
        assert_eq!(
            rename_one(
                &rule,
                Some(&regex::Regex::new(&rule.find).unwrap()),
                "[x] Show - 1.mkv",
                false,
                0
            )
            .unwrap(),
            "Show S01E1.mkv"
        );
        let rule =
            RenameRule::from_fields(&rule_fields(["", "", "", "", "5", "3", "lower", "0", "1"]))
                .unwrap();
        assert_eq!(
            rename_one(&rule, None, "Ep {n}.MKV", false, 2).unwrap(),
            "ep 007.mkv"
        );
        let listing = vec![
            file("a/one.txt", 1, ""),
            file("a/two.txt", 1, ""),
            file("a/three.txt", 1, ""),
        ];
        let rule =
            RenameRule::from_fields(&rule_fields(["", "", "", "", "", "", "upper", "0", "1"]))
                .unwrap();
        let plan = plan_rename(&listing, &["a/one.txt".into()], &rule).unwrap();
        assert_eq!(
            plan,
            vec![("a/one.txt".to_string(), "a/ONE.TXT".to_string())]
        );
        let rule = RenameRule::from_fields(&rule_fields(["o", "x", "", "", "", "", "", "0", "1"]))
            .unwrap();
        let plan = plan_rename(&listing, &["a/one.txt".into(), "a/two.txt".into()], &rule).unwrap();
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].1, "a/xne.txt");
        assert_eq!(plan[1].1, "a/twx.txt");
        let rule = RenameRule::from_fields(&rule_fields([
            "^(one|two)$",
            "same",
            "",
            "",
            "",
            "",
            "",
            "1",
            "1",
        ]))
        .unwrap();
        assert!(plan_rename(&listing, &["a/one.txt".into(), "a/two.txt".into()], &rule).is_err());
    }

    #[test]
    fn trash_pairs_preserve_tree_and_skip_empty_selection() {
        let listing = vec![
            FileEntry {
                path: "dir".into(),
                is_dir: true,
                ..Default::default()
            },
            file("dir/a.txt", 2, ""),
            file("dir/sub/b.txt", 3, ""),
            file("other.txt", 1, ""),
            file(".manager-trash/2026-12-31/task/old.txt", 1, ""),
        ];
        let pairs = trash_pairs(
            &listing,
            &["dir".into(), "other.txt".into()],
            ".manager-trash",
            "2026-12-31",
            "task",
        )
        .unwrap();
        assert_eq!(pairs.len(), 3);
        assert_eq!(pairs[0].1, ".manager-trash/2026-12-31/task/dir/a.txt");
        assert_eq!(pairs[1].1, ".manager-trash/2026-12-31/task/dir/sub/b.txt");
        assert_eq!(pairs[2].1, ".manager-trash/2026-12-31/task/other.txt");
        assert!(
            trash_pairs(
                &listing,
                &[".manager-trash/2026-12-31/task/old.txt".into()],
                ".manager-trash",
                "2026-12-31",
                "task2"
            )
            .is_err()
        );
        assert!(
            trash_pairs(
                &listing,
                &["missing".into()],
                ".manager-trash",
                "2026-12-31",
                "t"
            )
            .is_err()
        );
    }

    #[test]
    fn journal_handles_missing_data_directory_and_rejects_invalid_database() {
        use super::{add_operation, list_operations};
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        add_operation(&data, "trash", None, "test", &serde_json::json!({})).unwrap();
        assert_eq!(list_operations(&data, 5).len(), 1);
        let blocked = temp.path().join("blocked");
        std::fs::create_dir_all(blocked.join("operations.sqlite3")).unwrap();
        assert!(super::check_journal(&blocked).is_err());
        assert!(add_operation(&blocked, "trash", None, "test", &serde_json::json!({})).is_err());
    }

    #[test]
    fn regression_journal_counts_only_undoable_file_lists() {
        let tmp = tempfile::tempdir().unwrap();
        for (kind, payload) in [
            (
                "rename",
                serde_json::json!({"changes":[["a","b"],["c","d"]]}),
            ),
            (
                "trash",
                serde_json::json!({"files":[{"src":"a","dst":"b"}]}),
            ),
            ("move", serde_json::json!({"files":123})),
        ] {
            super::add_operation(tmp.path(), kind, None, "op", &payload).unwrap();
        }
        let ops = super::list_operations(tmp.path(), 10);
        assert_eq!(
            ops.iter().map(|o| o.file_count).collect::<Vec<_>>(),
            [0, 1, 2]
        );
    }

    #[test]
    fn regression_dedup_keeps_each_source_in_its_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = Config::default();
        c.accounts.push(crate::data::Account {
            id: "user".into(),
            label: "user".into(),
            cipher: String::new(),
        });
        let sha = "a".repeat(64);
        for (id, name, day) in [
            ("u/a", "keep", 3),
            ("u/b", "second", 2),
            ("u/c", "third", 1),
        ] {
            let m = Mount {
                account: "user".into(),
                repo: Repo::new(id, "dataset"),
                root: String::new(),
            };
            let mut f = file(name, 12, &sha);
            f.last_modified = format!("2026-01-0{day}T00:00:00Z");
            cache(tmp.path(), &m, Some(&[f])).unwrap();
            c.mounts.push(m);
        }
        let plan = super::dedup_plan(&analyze(tmp.path(), &c).unwrap(), &c).unwrap();
        assert_eq!(plan.len(), 3);
        assert!(plan[0].changes.is_empty());
        assert!(plan[0].verify(&[]).is_err());
        assert_eq!(plan[1].mount.repo.id, "u/b");
        assert_eq!(plan[1].changes[0].0, "second");
        assert_eq!(plan[2].mount.repo.id, "u/c");
        assert_eq!(plan[2].changes[0].0, "third");
        assert!(
            plan[2]
                .verify(&[file("third", 12, &"b".repeat(64))])
                .is_err()
        );
        plan[2].verify(&[file("third", 12, &sha)]).unwrap();
    }

    #[test]
    fn regression_analytics_scopes_and_identity() {
        let temp = tempfile::tempdir().unwrap();
        let repo = Repo::new("u/repo", "dataset");
        let m = Mount {
            account: "one".into(),
            repo,
            root: "docs".into(),
        };
        let m2 = Mount {
            account: "two".into(),
            ..m.clone()
        };
        let hash = "a".repeat(64);
        let files = [file("docs/one", 1, &hash), file("other/hidden", 2, &hash)];
        for mount in [&m, &m2] {
            cache(temp.path(), mount, Some(&files)).unwrap();
        }
        let c = Config {
            mounts: vec![m, m2],
            ..Default::default()
        };
        let a = analyze(temp.path(), &c).unwrap();
        assert_eq!(a.files, 1);
        assert!(a.duplicates.is_empty());
    }

    #[test]
    fn regression_rename_refuses_existing_directory() {
        let dir = |name: &str| FileEntry {
            path: name.into(),
            is_dir: true,
            ..Default::default()
        };
        let listing = [
            dir("a"),
            file("a/one", 1, ""),
            dir("b"),
            file("b/two", 2, ""),
        ];
        let rule = RenameRule {
            find: "a".into(),
            replace: "b".into(),
            ..Default::default()
        };
        assert!(plan_rename(&listing, &["a".into()], &rule).is_err());
    }

    #[test]
    fn analytics_counts_lfs_duplicates_and_excludes_trash() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let c = "c".repeat(64);
        let item = |path: &str, size: u64, sha: &str, lfs: bool| FileEntry {
            path: path.into(),
            size,
            sha256: sha.into(),
            lfs,
            ..Default::default()
        };
        let m1 = Mount {
            account: "acc".into(),
            repo: Repo::new("u/one", "dataset"),
            root: String::new(),
        };
        let m2 = Mount {
            account: "acc".into(),
            repo: Repo::new("u/two", "dataset"),
            root: String::new(),
        };
        let files1 = vec![
            FileEntry {
                path: "dir".into(),
                is_dir: true,
                ..Default::default()
            },
            item("dir/c.txt", 5, &b, false),
            item("a.bin", 10, &a, true),
            item("b.bin", 10, &a, true),
            item(".manager-trash/2026-12-31/t/x.bin", 3, &c, true),
            item("dir/.manager-trash/2026-12-31/t/backup.bin", 10, &a, true),
        ];
        let files2 = vec![item("x.bin", 10, &a, true), item("no.txt", 2, "", false)];
        cache(data, &m1, Some(&files1)).unwrap();
        cache(data, &m2, Some(&files2)).unwrap();
        let config = Config {
            mounts: vec![m1, m2],
            settings: Settings {
                trash_root: ".manager-trash".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let result = analyze(data, &config).unwrap();
        assert_eq!(result.files, 5);
        assert_eq!(result.size, 37);
        assert_eq!(result.lfs_files, 3);
        assert_eq!(result.lfs_size, 30);
        assert_eq!(result.trash_files, 2);
        assert_eq!(result.trash_size, 13);
        assert_eq!(result.no_hash, 1);
        assert_eq!(result.no_date, 5);
        assert_eq!(result.duplicates.len(), 1);
        assert_eq!(result.duplicates[0].files.len(), 3);
        assert_eq!(result.duplicate_files, 3);
        assert_eq!(result.duplicate_bytes, 20);
        assert_eq!(result.extensions[0].ext, "bin");
        assert_eq!(result.extensions[0].size, 30);
        assert_eq!(result.repos.len(), 2);
        assert_eq!(result.largest[0].size, 10);
    }
}
