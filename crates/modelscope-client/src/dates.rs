//! ModelScope can omit all commit data on large recursive listings.
use super::*;
use std::time::Instant;

fn missing(e: &FileEntry) -> bool {
    !e.is_dir && e.last_modified.is_empty()
}

fn index_total(dataset: bool, total: Option<u64>, received: usize) -> Result<usize> {
    ensure!(
        !dataset || total.is_some() || received < 3000,
        "数据集分页缺少总数，无法确认列表完整性"
    );
    Ok(total.map_or(received, |n| n as usize))
}

fn parents(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(i, _)| &path[..i])
}

// Batch siblings into the largest small subtree. For large flat folders
// request only their immediate children, including files at the root.
fn subtrees(entries: &[FileEntry]) -> Vec<(String, bool)> {
    let mut counts = BTreeMap::<_, usize>::new();
    for entry in entries {
        for dir in parents(&entry.path) {
            *counts.entry(dir).or_default() += 1;
        }
    }
    let mut requests = BTreeMap::<_, usize>::new();
    for entry in entries.iter().filter(|e| missing(e)) {
        let key = if let Some(dir) = parents(&entry.path).find(|dir| counts[dir] <= 200) {
            (dir, true)
        } else {
            (
                entry.path.rsplit_once('/').map_or("", |(dir, _)| dir),
                false,
            )
        };
        *requests.entry(key).or_default() += 1;
    }
    let mut requests: Vec<_> = requests.into_iter().collect();
    requests.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    requests
        .into_iter()
        .take(96)
        .map(|((dir, recursive), _)| (dir.to_string(), recursive))
        .collect()
}

fn aggregate_folders(entries: &mut [FileEntry]) {
    let mut dates = BTreeMap::<String, String>::new();
    for entry in entries.iter().filter(|e| !e.last_modified.is_empty()) {
        for dir in parents(&entry.path) {
            if dates.get(dir).is_none_or(|old| old < &entry.last_modified) {
                dates.insert(dir.to_string(), entry.last_modified.clone());
            }
        }
    }
    for entry in entries.iter_mut().filter(|e| e.is_dir) {
        if let Some(date) = dates.remove(&entry.path)
            && date > entry.last_modified
        {
            entry.last_modified = date;
        }
    }
}

impl Client {
    /// Return UTC RFC3339 commit times, leaving unavailable dates empty.
    /// File content is never fetched. Supplemental metadata is best effort.
    pub fn list_files_with_dates(&self, repo: &Repo) -> Result<Vec<FileEntry>> {
        let mut entries = self.list_files(repo)?;
        let dates = (entries.iter().filter(|e| missing(e)).count() > 200)
            .then(|| self.recent_commit_dates(repo, None).ok())
            .flatten();
        self.complete_dates(repo, "master", &mut entries, dates);
        Ok(entries)
    }

    /// Use one immutable commit for the complete listing, including dates. Pages
    /// can be fetched concurrently without shifting offsets during remote edits.
    pub fn index_files(
        &self,
        repo: &Repo,
        revision: &str,
        progress: &(dyn Fn(usize, usize) + Sync),
    ) -> Result<Vec<FileEntry>> {
        self.immutable_files(repo, revision, progress, true)
    }

    /// Parallel immutable listing for history, without supplemental date requests.
    pub fn snapshot_files(&self, repo: &Repo, revision: &str) -> Result<Vec<FileEntry>> {
        self.immutable_files(repo, revision, &|_, _| {}, false)
    }

    fn immutable_files(
        &self,
        repo: &Repo,
        revision: &str,
        progress: &(dyn Fn(usize, usize) + Sync),
        with_dates: bool,
    ) -> Result<Vec<FileEntry>> {
        ensure!(
            revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()),
            "仓库提交 ID 无效"
        );
        let (mut entries, total) = self.index_page(repo, revision, 1)?;
        let total = index_total(repo.kind == "dataset", total, entries.len())?;
        progress(entries.len(), total);
        std::thread::scope(|scope| -> Result<()> {
            // Large datasets can start with several pages containing only directories.
            let git = (with_dates
                && (entries.iter().filter(|e| missing(e)).count() > 200
                    || (total > entries.len() && entries.iter().all(|e| e.is_dir))))
            .then(|| scope.spawn(|| self.recent_commit_dates(repo, Some(revision))));
            if repo.kind == "dataset" && entries.len() < total {
                ensure!(!entries.is_empty(), "数据集首个分页为空");
                let pages = total.div_ceil(entries.len());
                let next = std::sync::atomic::AtomicUsize::new(2);
                let output = Mutex::new(&mut entries);
                std::thread::scope(|scope| -> Result<()> {
                    let tasks: Vec<_> = (0..4.min(pages - 1))
                        .map(|_| {
                            scope.spawn(|| -> Result<()> {
                                loop {
                                    let page =
                                        next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    if page > pages {
                                        break;
                                    }
                                    let (page, expected) =
                                        self.index_page(repo, revision, page as u64)?;
                                    ensure!(
                                        !page.is_empty() && expected == Some(total as u64),
                                        "数据集分页总数异常"
                                    );
                                    let mut entries = output.lock().unwrap();
                                    entries.extend(page);
                                    progress(entries.len(), total);
                                }
                                Ok(())
                            })
                        })
                        .collect();
                    for task in tasks {
                        task.join()
                            .map_err(|_| anyhow::anyhow!("数据集分页任务异常"))??;
                    }
                    Ok(())
                })?;
            }
            entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
            ensure!(
                (repo.kind != "dataset" || entries.len() == total)
                    && !entries.windows(2).any(|w| w[0].path == w[1].path),
                "数据集分页重复或不完整"
            );
            if with_dates {
                let dates = git.and_then(|task| task.join().ok()?.ok());
                self.complete_dates(repo, revision, &mut entries, dates);
            }
            Ok(())
        })?;
        Ok(entries)
    }

    fn index_page(
        &self,
        repo: &Repo,
        revision: &str,
        page: u64,
    ) -> Result<(Vec<FileEntry>, Option<u64>)> {
        let fetch = || self.tree_page(repo, revision, page, "", true, None);
        match fetch() {
            Err(e)
                if e.downcast_ref::<reqwest::Error>()
                    .is_some_and(|e| e.is_connect() || e.is_timeout() || e.is_body()) =>
            {
                std::thread::sleep(Duration::from_millis(300));
                fetch()
            }
            other => other,
        }
    }

    /// Retry only missing commit times in a cached, immutable index. Previously
    /// verified times survive temporary server errors. No supplementary fetches
    /// are needed for already complete snapshots.
    pub fn retry_index_dates(&self, repo: &Repo, revision: &str, entries: &mut [FileEntry]) {
        let unknown = entries.iter().filter(|e| missing(e)).count();
        if unknown == 0 {
            return;
        }
        entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        let dates = if unknown > 200 && unknown > entries.len() / 2 {
            self.recent_commit_dates(repo, Some(revision)).ok()
        } else {
            None
        };
        self.complete_dates(repo, revision, entries, dates);
    }

    fn complete_dates(
        &self,
        repo: &Repo,
        revision: &str,
        entries: &mut [FileEntry],
        dates: Option<BTreeMap<String, String>>,
    ) {
        if let Some(mut dates) = dates {
            for entry in entries.iter_mut() {
                if missing(entry)
                    && let Some(date) = dates.remove(&entry.path)
                {
                    entry.last_modified = date;
                }
            }
        }
        if entries.iter().any(missing) {
            self.fill_subtrees(repo, revision, entries);
        }
        aggregate_folders(entries);
    }

    fn fill_subtrees(&self, repo: &Repo, revision: &str, entries: &mut [FileEntry]) {
        let requests = subtrees(entries);
        let start = Instant::now();
        let queue = Mutex::new(requests.iter());
        let entries = Mutex::new(entries);
        std::thread::scope(|scope| {
            for _ in 0..requests.len().min(6) {
                scope.spawn(|| {
                    while start.elapsed() < Duration::from_secs(10) {
                        let Some((root, recursive)) = queue.lock().unwrap().next() else {
                            break;
                        };
                        let Ok((items, _)) = self.tree_page(
                            repo,
                            revision,
                            1,
                            root,
                            *recursive,
                            Some(Duration::from_secs(4)),
                        ) else {
                            continue;
                        };
                        let mut entries = entries.lock().unwrap();
                        for item in items {
                            if item.is_dir || item.last_modified.is_empty() {
                                continue;
                            }
                            // Entries are sorted by path. Ignore concurrent changes.
                            let Ok(i) = entries.binary_search_by(|e| e.path.cmp(&item.path)) else {
                                continue;
                            };
                            let old = &mut entries[i];
                            if missing(old)
                                && old.size == item.size
                                && old.sha256 == item.sha256
                                && old.blob_id == item.blob_id
                            {
                                old.last_modified = item.last_modified;
                            }
                        }
                    }
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_dataset_page_without_count_must_not_replace_the_index() {
        assert!(index_total(true, None, 3000).is_err());
        assert!(index_total(true, None, 3001).is_err());
        assert_eq!(index_total(true, None, 2999).unwrap(), 2999);
        assert_eq!(index_total(true, Some(72000), 3000).unwrap(), 72000);
        assert_eq!(index_total(false, None, 3000).unwrap(), 3000);
    }

    #[test]
    fn normalize_dates() {
        for v in [
            json!(0),
            json!("0"),
            json!(null),
            json!("1970-01-01T00:00:00Z"),
            json!("no date"),
        ] {
            assert_eq!(parse_date(&v), None);
        }
        for v in [
            json!(1726437558),
            json!("1726437558000"),
            json!("2024-09-16T05:59:18+08:00"),
        ] {
            assert_eq!(parse_date(&v), unix_date(1726437558));
        }
        let entry = entry(&json!({"Path":"test", "CommittedDate":0, "last_modified":"1726437558"}))
            .unwrap();
        assert_eq!(entry.last_modified, unix_date(1726437558).unwrap());
    }

    #[test]
    fn group_queries_and_aggregate_only_real_children() {
        let mut entries: Vec<_> = ["a", "a/b", "a/b/one", "a/two", "ab/other", "root"]
            .into_iter()
            .map(|path| FileEntry {
                path: path.into(),
                is_dir: matches!(path, "a" | "a/b"),
                ..Default::default()
            })
            .collect();
        assert_eq!(
            subtrees(&entries),
            vec![("a".into(), true), ("".into(), false), ("ab".into(), true)]
        );
        for (i, entry) in entries.iter_mut().enumerate().skip(2) {
            entry.last_modified = unix_date(1726437558 + i as i64).unwrap();
        }
        aggregate_folders(&mut entries);
        assert_eq!(entries[0].last_modified, entries[3].last_modified);
        assert_eq!(entries[1].last_modified, entries[2].last_modified);
    }

    #[test]
    #[ignore = "read-only fallback test against public ModelScope dataset"]
    fn public_dates_without_git() -> Result<()> {
        let repo = Repo::new("ARXChem/Pictures-Share", "dataset");
        let client = Client::public();
        let mut files = client.list_files(&repo)?;
        // Exercise both recursive and non-recursive fallback in two requests.
        files.retain(|f| f.path.starts_with("images/") || f.path == ".gitattributes");
        for f in &mut files {
            f.last_modified.clear();
        }
        client.fill_subtrees(&repo, "master", &mut files);
        let image = files
            .iter()
            .find(|f| f.path == "images/2026/08/3x3-comparison.png")
            .unwrap();
        assert_eq!(image.last_modified, unix_date(1787561151).unwrap());
        assert!(files.iter().all(|f| !missing(f)));
        Ok(())
    }

    #[test]
    #[ignore = "read-only network test against public ModelScope dataset"]
    fn large_public_dates() -> Result<()> {
        let start = Instant::now();
        let files = Client::public()
            .list_files_with_dates(&Repo::new("ARXChem/Pictures-Share", "dataset"))?;
        let n = files.iter().filter(|f| !f.is_dir).count();
        let unknown = files.iter().filter(|e| missing(e)).count();
        eprintln!(
            "{n} files, {unknown} without timestamps, {:?}",
            start.elapsed()
        );
        for (path, seconds) in [
            ("images/2026/08/3x3-comparison.png", 1787561151),
            ("Blog/plugins/files/http-status/app.js", 1789138746),
        ] {
            let f = files.iter().find(|f| f.path == path).unwrap();
            assert_eq!(f.last_modified, unix_date(seconds).unwrap());
        }
        assert_eq!(unknown, 0);
        Ok(())
    }
}
