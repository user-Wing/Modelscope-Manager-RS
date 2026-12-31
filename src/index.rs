//! Refresh repository snapshots off the UI thread. Each group shares one
//! authenticated listing and commits the cache atomically for all its roots.
use crate::data::{Config, Mount, cached_revision, gateway_snapshot, store_index};
use anyhow::{Context, Result};
use modelscope_client::{Client, FileEntry};
use std::{collections::HashMap, path::Path, sync::Mutex, time::Instant};

#[derive(Default)]
pub struct Report {
    pub updated: usize,
    pub reused: usize,
    pub entries: usize,
    pub missing: usize,
    pub failures: Vec<(Mount, &'static str)>,
    pub seconds: f64,
}

pub fn reload(data: &Path, m: &Mount, client: &Client) -> Result<Vec<FileEntry>> {
    let revision = client.master_revision(&m.repo).ok();
    let mounts = std::slice::from_ref(m);
    if let Some(rev) = revision.as_deref()
        && let Some(mut files) = gateway_snapshot(data, m, rev)
    {
        if files
            .iter()
            .any(|f| !f.is_dir && f.last_modified.is_empty())
        {
            client.retry_index_dates(&m.repo, rev, &mut files);
            store_index(data, mounts, &files, Some(rev))?;
        }
        return Ok(files);
    }
    let files = match revision.as_deref() {
        Some(rev) => client.index_files(&m.repo, rev, &|_, _| {})?,
        None => client.list_files_with_dates(&m.repo)?,
    };
    store_index(data, mounts, &files, revision.as_deref())?;
    Ok(files)
}

struct Counts {
    entries: usize,
    missing: usize,
    reused: bool,
}

fn reason(e: &anyhow::Error) -> &'static str {
    if e.downcast_ref::<rusqlite::Error>().is_some() {
        return "本地索引写入失败，请检查磁盘和数据库占用";
    }
    if let Some(http) = e.downcast_ref::<reqwest::Error>() {
        if http.is_timeout() {
            return "网络超时，请重试";
        }
        if http.is_connect() || http.is_body() {
            return "网络中断，请重试";
        }
    }
    let message = format!("{e:#}");
    for (key, text) in [
        ("凭据", "账户凭据不可用，请重新登录"),
        ("401", "登录已失效，请重新登录"),
        ("403", "没有读取权限"),
        ("404", "仓库或版本不存在"),
        ("429", "请求受限，请稍后重试"),
        ("分页", "仓库分页不完整，请重试"),
        ("无效", "仓库信息或文件路径无效"),
        ("任务异常", "索引工作线程异常"),
    ] {
        if message.contains(key) {
            return text;
        }
    }
    "仓库响应异常，请稍后重试"
}

fn refresh(
    data: &Path,
    c: &Config,
    mounts: &[Mount],
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<Counts> {
    let m = &mounts[0];
    let client = c.client(&m.account).context("账户凭据不可用")?;
    // No cache reuse when the server cannot confirm the exact commit.
    let revision = client.master_revision(&m.repo).ok();
    if let Some(rev) = revision.as_deref() {
        let mut cached = None;
        for mount in mounts {
            cached = cached_revision(data, mount, rev)?;
            if cached.is_none() {
                break;
            }
        }
        if let Some((entries, missing)) = cached {
            return Ok(Counts {
                entries,
                missing,
                reused: true,
            });
        }
    }
    let files = match revision.as_deref() {
        Some(rev) => client.index_files(&m.repo, rev, progress)?,
        None => client.list_files_with_dates(&m.repo)?,
    };
    let missing = store_index(data, mounts, &files, revision.as_deref())?;
    Ok(Counts {
        entries: files.len(),
        missing,
        reused: false,
    })
}

pub fn run(data: &Path, c: &Config, notify: impl Fn(usize, usize, usize, usize) + Sync) -> Report {
    run_with(
        &c.mounts,
        |group, progress| refresh(data, c, group, progress),
        notify,
    )
}

fn run_with(
    mounts: &[Mount],
    refresh: impl Fn(&[Mount], &(dyn Fn(usize, usize) + Sync)) -> Result<Counts> + Sync,
    notify: impl Fn(usize, usize, usize, usize) + Sync,
) -> Report {
    let start = Instant::now();
    let mut groups = Vec::<Vec<Mount>>::new();
    let mut keys = HashMap::new();
    for m in mounts {
        let key = (&m.account, &m.repo.kind, &m.repo.id);
        let i = *keys.entry(key).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[i].push(m.clone());
    }
    let total = groups.len();
    let queue = Mutex::new(groups.iter().enumerate());
    let report = Mutex::new(Report::default());
    std::thread::scope(|scope| {
        for _ in 0..total.min(3) {
            scope.spawn(|| {
                loop {
                    let Some((index, group)) = queue.lock().unwrap().next() else {
                        break;
                    };
                    let progress = |done, count| notify(index + 1, total, done, count);
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        refresh(group, &progress)
                    }))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("索引任务异常")));
                    let mut report = report.lock().unwrap();
                    match result {
                        Ok(counts) => {
                            report.entries += counts.entries;
                            report.missing += counts.missing;
                            if counts.reused {
                                report.reused += 1;
                            } else {
                                report.updated += 1;
                            }
                        }
                        Err(e) => {
                            report.failures.push((group[0].clone(), reason(&e)));
                        }
                    }
                    notify(
                        report.updated + report.reused + report.failures.len(),
                        total,
                        0,
                        0,
                    );
                }
            });
        }
    });
    let mut report = report.into_inner().unwrap();
    report.seconds = start.elapsed().as_secs_f64();
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::cache;
    use modelscope_client::{FileEntry, Repo};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn failed_repository_retains_previous_index_and_remaining_groups_continue() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let data = tmp.path();
        let mut failed = Mount {
            repo: Repo::new("u/a", "dataset"),
            ..Default::default()
        };
        let good = failed.clone();
        let child = Mount {
            root: "sub".into(),
            ..good.clone()
        };
        failed.account = "removed".into();
        let other = Mount {
            repo: Repo::new("u/a", "model"),
            ..good.clone()
        };
        let file = FileEntry {
            path: "old".into(),
            ..Default::default()
        };
        cache(data, &failed, Some(&[file]))?;
        let calls = AtomicUsize::new(0);
        let report = run_with(
            &[failed.clone(), good.clone(), child.clone(), other.clone()],
            |group, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                Config::default()
                    .client(&group[0].account)
                    .context("凭据")?;
                let entry = FileEntry {
                    path: "sub/new".into(),
                    ..Default::default()
                };
                let missing = store_index(data, group, &[entry], Some("current"))?;
                Ok(Counts {
                    entries: 1,
                    missing,
                    reused: false,
                })
            },
            |_, _, _, _| {},
        );
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        assert_eq!(report.updated, 2);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].0.key(), failed.key());
        assert_eq!(report.failures[0].1, "账户凭据不可用，请重新登录");
        assert_eq!(cache(data, &failed, None)?[0].path, "old");
        for m in [&good, &child, &other] {
            assert_eq!(cache(data, m, None)?[0].path, "sub/new");
            assert_eq!(cached_revision(data, m, "current")?, Some((1, 1)));
            assert_eq!(cached_revision(data, m, "stale")?, None);
        }
        cache(data, &good, Some(&[]))?;
        assert_eq!(cached_revision(data, &good, "current")?, None);
        Ok(())
    }
}
