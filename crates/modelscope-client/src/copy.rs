//! Cross-repository and revision-restore copies.
//!
//! ModelScope LFS stores blobs per owner rather than per repository: a blob
//! already present in one repository of the account is reported in the batch
//! response's `reused-objects` list for another repository. The client uploads
//! only the blobs the destination does not hold, then commits `lfs` actions in
//! batches and verifies every destination entry (size and SHA-256).
use super::*;
use crate::upload::lfs_action;
use reqwest::blocking::{Body, Client as DownloadClient, Response};
use reqwest::header::CONTENT_TYPE;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};

type CopyProgress = Arc<dyn Fn(u64, u64) -> Result<()> + Send + Sync>;

struct Relay<R> {
    reader: R,
    downloading: bool,
    progress: CopyProgress,
}

impl<R: Read> Read for Relay<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.reader.read(buf)?;
        (self.progress)(if self.downloading { n as u64 } else { 0 }, n as u64)
            .map_err(std::io::Error::other)?;
        Ok(n)
    }
}

#[derive(Clone, Debug)]
pub struct CopyOptions {
    /// Replace existing destination files instead of refusing the operation.
    pub overwrite: bool,
    /// Delete the source paths only after every destination entry verified.
    pub move_source: bool,
    pub message: String,
    /// New root name for a single selected file or directory at the destination.
    pub target_name: Option<String>,
}

impl Default for CopyOptions {
    fn default() -> Self {
        Self {
            overwrite: false,
            move_source: false,
            message: "Copy via ModelScope Manager".into(),
            target_name: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CopyReport {
    pub files: usize,
    pub bytes: u64,
    /// Unique blobs that already existed for the destination owner.
    pub reused: usize,
    /// Unique blobs transferred to the destination.
    pub uploaded: usize,
    /// Source files deleted after verification (move only).
    pub moved: usize,
}

#[derive(Clone, Debug)]
struct SourceFile {
    path: String,
    size: u64,
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn join(a: &str, b: &str) -> String {
    [a.trim_matches('/'), b.trim_matches('/')]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(path), |p| p.rsplit_once('/').map(|(prefix, _)| prefix))
        .filter(|p| !p.is_empty())
}

fn download_http() -> Result<&'static DownloadClient> {
    static HTTP: OnceLock<DownloadClient> = OnceLock::new();
    if let Some(c) = HTTP.get() {
        return Ok(c);
    }
    let client = DownloadClient::builder()
        .user_agent(concat!("ModelScope-Manager/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(6 * 3600))
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()?;
    Ok(HTTP.get_or_init(|| client))
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Expand selected files/directories into leaf file pairs. A selected directory
/// keeps its own name below `dst_folder`; selected files keep their base names.
fn plan_pairs(
    listing: &[FileEntry],
    selected: &[String],
    dst_folder: &str,
    target_name: Option<&str>,
) -> Result<Vec<(String, String, u64, String)>> {
    ensure!(!selected.is_empty(), "请选择要复制的源文件或目录");
    let by_path: BTreeMap<&str, &FileEntry> =
        listing.iter().map(|e| (e.path.as_str(), e)).collect();
    let mut pairs = Vec::new();
    let mut seen = HashSet::new();
    for path in selected {
        check_path(path)?;
        let entry = by_path
            .get(path.as_str())
            .with_context(|| format!("源路径不存在：{path}"))?;
        let root_name = if selected.len() == 1 {
            target_name.unwrap_or_else(|| basename(&entry.path))
        } else {
            basename(&entry.path)
        };
        ensure!(
            !root_name.is_empty() && !root_name.contains('/'),
            "目标名称无效：{root_name}"
        );
        check_path(root_name)?;
        if entry.is_dir {
            let prefix = format!("{}/", entry.path);
            let root = join(dst_folder, root_name);
            let mut found = false;
            for (_, item) in by_path
                .range(prefix.as_str()..)
                .take_while(|(p, _)| p.starts_with(&prefix))
                .filter(|(_, e)| !e.is_dir)
            {
                found = true;
                let suffix = &item.path[prefix.len()..];
                let dest = join(&root, suffix);
                ensure!(seen.insert(dest.clone()), "目标路径重复：{dest}");
                pairs.push((item.path.clone(), dest, item.size, item.sha256.clone()));
            }
            ensure!(found, "源目录为空：{path}");
        } else {
            let dest = join(dst_folder, root_name);
            ensure!(seen.insert(dest.clone()), "目标路径重复：{dest}");
            pairs.push((entry.path.clone(), dest, entry.size, entry.sha256.clone()));
        }
    }
    for (_, dest, _, _) in &pairs {
        check_path(dest)?;
    }
    Ok(pairs)
}

fn validate_destinations(
    existing: &BTreeMap<String, FileEntry>,
    pairs: &[(String, String, u64, String)],
    overwrite: bool,
) -> Result<()> {
    let planned: HashSet<_> = pairs.iter().map(|(_, dst, _, _)| dst.as_str()).collect();
    for (_, dest, _, _) in pairs {
        if let Some(entry) = existing.get(dest) {
            ensure!(overwrite, "目标已存在：{dest}");
            ensure!(!entry.is_dir, "目标已存在同名目录：{dest}");
        }
        for ancestor in ancestors(parent(dest)) {
            ensure!(
                !planned.contains(ancestor),
                "目标上级路径与另一目标冲突：{ancestor}"
            );
            if let Some(entry) = existing.get(ancestor) {
                ensure!(entry.is_dir, "目标上级路径是文件：{ancestor}");
            }
        }
    }
    Ok(())
}

impl Client {
    /// Read a source file into a temporary file and return its SHA-256.
    fn hash_source(
        &self,
        repo: &Repo,
        revision: &str,
        file: &SourceFile,
        progress: &CopyProgress,
    ) -> Result<(String, tempfile::TempPath, u64)> {
        let url = self.download_url_at(repo, &file.path, revision)?;
        let mut response = self.open_download(&url)?;
        let mut temp = tempfile::NamedTempFile::new()?;
        let mut hash = Sha256::new();
        let mut buf = vec![0u8; 1024 * 1024];
        let mut read = 0u64;
        loop {
            let n = response.read(&mut buf)?;
            if n == 0 {
                break;
            }
            progress(n as u64, 0)?;
            read += n as u64;
            if file.size > 0 {
                ensure!(read <= file.size, "源文件大小已变化：{}", file.path);
            }
            hash.update(&buf[..n]);
            temp.write_all(&buf[..n])?;
        }
        if file.size > 0 {
            ensure!(read == file.size, "源文件大小已变化：{}", file.path);
        }
        temp.flush()?;
        Ok((
            format!("{:x}", hash.finalize()),
            temp.into_temp_path(),
            read,
        ))
    }

    /// Stream one file from a fixed revision. The endpoint is always built by the client.
    pub fn read_at(&self, repo: &Repo, path: &str, revision: &str) -> Result<impl Read + use<>> {
        self.open_download(&self.download_url_at(repo, path, revision)?)
    }

    fn open_download(&self, url: &str) -> Result<Response> {
        let mut request = download_http()?.get(url);
        for (name, value) in self.download_headers(url)? {
            let mut value = HeaderValue::from_str(&value)?;
            value.set_sensitive(true);
            request = request.header(name, value);
        }
        let response = request.send().map_err(|e| e.without_url())?;
        ensure!(
            response.status().is_success(),
            "读取源文件失败 (HTTP {})",
            response.status()
        );
        Ok(response)
    }

    fn put_stream<R: Read + Send + 'static>(&self, href: &str, size: u64, reader: R) -> Result<()> {
        let url = Url::parse(href)?;
        ensure!(
            url.scheme() == "https" && url.username().is_empty() && url.password().is_none(),
            "LFS 地址不安全"
        );
        let response = self
            .request(Method::PUT, href)?
            .header(CONTENT_TYPE, "application/octet-stream")
            .timeout(Duration::from_secs(24 * 3600))
            .body(Body::sized(reader, size))
            .send()
            .map_err(|e| e.without_url())?;
        ensure!(
            response.status().is_success(),
            "LFS 上传失败 ({})",
            response.status()
        );
        if let Ok(value) = response.json::<Value>() {
            checked(value)?;
        }
        Ok(())
    }

    /// Copy (or move) selected files/directories into another repository, or
    /// restore them from an older revision. Unlike same-repository paste this
    /// works across accounts and repository types because the destination
    /// client owns the write credentials.
    ///
    /// The destination must not contain any target path unless `overwrite` is
    /// set. Source files are deleted for a move only after a full read-back of
    /// every destination entry has confirmed size and SHA-256.
    pub fn copy_entries_to(
        &self,
        src_repo: &Repo,
        src_revision: &str,
        selected: &[String],
        dst_client: &Client,
        dst_repo: &Repo,
        dst_folder: &str,
        options: CopyOptions,
    ) -> Result<CopyReport> {
        dst_client.require_auth()?;
        check_revision(src_revision)?;
        dst_repo.segment()?;
        src_repo.segment()?;
        if !dst_folder.is_empty() {
            check_path(dst_folder)?;
        }
        let source_head;
        let src_revision = if options.move_source {
            self.require_auth()?;
            ensure!(src_revision == "master", "不能从历史版本移动源文件");
            ensure!(
                !same_repo(src_repo, dst_repo),
                "同一仓库移动请使用仓库内移动"
            );
            source_head = self.master_revision(src_repo)?;
            &source_head
        } else {
            src_revision
        };
        let listing = self.list_files_at(src_repo, src_revision)?;
        let pairs = plan_pairs(
            &listing,
            selected,
            dst_folder,
            options.target_name.as_deref(),
        )?;
        let dst_head = dst_client.master_revision(dst_repo)?;
        self.copy_pairs(
            (src_repo, src_revision),
            dst_client,
            (dst_repo, &dst_head),
            pairs,
            options,
            Arc::new(|_, _| Ok(())),
        )
    }

    /// Copy an exact comparison selection, retaining the relative subdirectories.
    pub fn copy_paths_at(
        &self,
        source: (&Repo, &str),
        dst_client: &Client,
        target: (&Repo, &str),
        paths: &[(String, String)],
        progress: impl Fn(u64, u64) -> Result<()> + Send + Sync + 'static,
    ) -> Result<CopyReport> {
        dst_client.require_auth()?;
        ensure!(!paths.is_empty(), "未选择文件");
        let files = self
            .snapshot_files(source.0, source.1)?
            .into_iter()
            .map(|e| (e.path.clone(), e))
            .collect::<HashMap<_, _>>();
        let mut seen = HashSet::new();
        let mut pairs = Vec::with_capacity(paths.len());
        for (src, dst) in paths {
            check_path(src)?;
            check_path(dst)?;
            let f = files.get(src).context("源路径不存在")?;
            ensure!(!f.is_dir && seen.insert(dst), "目标路径重复或源路径为目录");
            pairs.push((src.clone(), dst.clone(), f.size, f.sha256.clone()));
        }
        self.copy_pairs(
            source,
            dst_client,
            target,
            pairs,
            CopyOptions {
                overwrite: true,
                message: "Sync files via ModelScope Manager".into(),
                ..Default::default()
            },
            Arc::new(progress),
        )
    }

    fn copy_pairs(
        &self,
        (src_repo, src_revision): (&Repo, &str),
        dst_client: &Client,
        (dst_repo, dst_head): (&Repo, &str),
        pairs: Vec<(String, String, u64, String)>,
        options: CopyOptions,
        progress: CopyProgress,
    ) -> Result<CopyReport> {
        let existing = dst_client
            .list_files_at(dst_repo, dst_head)?
            .into_iter()
            .map(|e| (e.path.clone(), e))
            .collect();
        validate_destinations(&existing, &pairs, options.overwrite)?;
        drop(existing);

        // Resolve content identity. Entries that already carry a SHA-256 are
        // not downloaded; regular Git blobs are read once into a temp file.
        struct Item {
            src: String,
            dst: String,
            size: u64,
            sha: String,
            temp: Option<PathBuf>,
        }
        let mut items = Vec::with_capacity(pairs.len());
        let mut temps = Vec::new();
        for (src, dst, size, sha) in &pairs {
            if is_sha256(sha) && *size > 0 {
                items.push(Item {
                    src: src.clone(),
                    dst: dst.clone(),
                    size: *size,
                    sha: sha.to_ascii_lowercase(),
                    temp: None,
                });
            } else {
                let file = SourceFile {
                    path: src.clone(),
                    size: *size,
                };
                let (hash, temp, read) =
                    self.hash_source(src_repo, src_revision, &file, &progress)?;
                let temp_path = temp.to_path_buf();
                temps.push(temp);
                items.push(Item {
                    src: src.clone(),
                    dst: dst.clone(),
                    size: read,
                    sha: hash,
                    temp: Some(temp_path),
                });
            }
        }

        let mut blobs = BTreeMap::new();
        for item in &items {
            if let Some(old) = blobs.insert(item.sha.clone(), item) {
                ensure!(
                    old.size == item.size,
                    "相同 SHA-256 出现不同大小：{}",
                    item.src
                );
            }
        }
        let objects: Vec<_> = blobs.iter().map(|(o, i)| (o.clone(), i.size)).collect();
        let targets = dst_client.batch_upload_hrefs(dst_repo, &objects)?;
        let mut uploaded = 0usize;
        let mut reused = 0usize;
        for (oid, item) in &blobs {
            match targets.get(oid).and_then(|v| v.as_ref()) {
                Some(href) => {
                    if let Some(path) = &item.temp {
                        dst_client.put_stream(
                            href,
                            item.size,
                            Relay {
                                reader: File::open(path)?,
                                downloading: false,
                                progress: progress.clone(),
                            },
                        )?;
                    } else {
                        let url = self.download_url_at(src_repo, &item.src, src_revision)?;
                        let response = self.open_download(&url)?;
                        dst_client.put_stream(
                            href,
                            item.size,
                            Relay {
                                reader: response,
                                downloading: true,
                                progress: progress.clone(),
                            },
                        )?;
                    }
                    uploaded += 1;
                }
                None => reused += 1,
            }
        }
        progress(0, 0)?;
        let base = if options.message.trim().is_empty() {
            "Copy via ModelScope Manager"
        } else {
            options.message.trim()
        };
        {
            let _guard = WRITES.lock().map_err(|_| anyhow::anyhow!("提交锁不可用"))?;
            ensure!(
                dst_client.master_revision(dst_repo)? == dst_head,
                "目标仓库已变化，请刷新后重试"
            );
            let mut done = 0usize;
            for (n, chunk) in items.chunks(100).enumerate() {
                let actions: Vec<Value> = chunk
                    .iter()
                    .map(|i| lfs_action(&i.dst, i.size, &i.sha))
                    .collect();
                let message = if items.len() > 100 {
                    format!("{base} ({}/{})", n + 1, items.len().div_ceil(100))
                } else {
                    base.to_owned()
                };
                dst_client
                    .commit(dst_repo, &message, &actions)
                    .with_context(|| format!("已创建 {done} 个目标文件，剩余提交失败"))?;
                done += chunk.len();
            }
        }
        // Commit visibility can trail the write by a few seconds on the
        // mirror gateway. Poll the tree read before declaring failure.
        let mut last_error: Option<anyhow::Error> = None;
        for _ in 0..12 {
            let check = (|| -> Result<()> {
                let after = dst_client.list_files(dst_repo)?;
                let by_path: HashMap<&str, &FileEntry> =
                    after.iter().map(|e| (e.path.as_str(), e)).collect();
                for item in &items {
                    let entry = by_path
                        .get(item.dst.as_str())
                        .with_context(|| format!("目标回读缺失：{}", item.dst))?;
                    ensure!(
                        !entry.is_dir
                            && entry.size == item.size
                            && entry.sha256.eq_ignore_ascii_case(&item.sha),
                        "目标回读校验失败：{}",
                        item.dst
                    );
                }
                Ok(())
            })();
            match check {
                Ok(()) => {
                    last_error = None;
                    break;
                }
                Err(e) => last_error = Some(e),
            }
            std::thread::sleep(Duration::from_millis(700));
        }
        if let Some(e) = last_error {
            return Err(e).context("目标回读校验失败，已写入的提交可能需要稍后刷新确认");
        }
        let mut moved = 0usize;
        if options.move_source {
            let mut paths: Vec<String> = items.iter().map(|i| i.src.clone()).collect();
            paths.sort();
            paths.dedup();
            self.delete_at(src_repo, &paths, src_revision)
                .with_context(|| "目标已回读校验，但删除源文件失败，请刷新仓库")?;
            moved = paths.len();
        }
        Ok(CopyReport {
            files: items.len(),
            bytes: items.iter().map(|i| i.size).sum(),
            reused,
            uploaded,
            moved,
        })
    }
}

fn same_repo(a: &Repo, b: &Repo) -> bool {
    a.id.eq_ignore_ascii_case(&b.id) && a.kind == b.kind
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, size: u64, sha: &str) -> FileEntry {
        FileEntry {
            path: path.into(),
            size,
            sha256: sha.into(),
            ..Default::default()
        }
    }

    #[test]
    fn directory_and_file_selection_map_below_the_destination() {
        let listing = vec![
            FileEntry {
                path: "docs".into(),
                is_dir: true,
                ..Default::default()
            },
            file("docs/a.txt", 3, "aaa"),
            file("docs/sub/b.txt", 5, "bbb"),
            file("one.bin", 7, "ccc"),
        ];
        let pairs = plan_pairs(
            &listing,
            &["docs".into(), "one.bin".into()],
            "test/落点",
            None,
        )
        .unwrap();
        assert_eq!(pairs.len(), 3);
        assert_eq!(pairs[0].1, "test/落点/docs/a.txt");
        assert_eq!(pairs[1].1, "test/落点/docs/sub/b.txt");
        assert_eq!(pairs[2].1, "test/落点/one.bin");
        assert!(plan_pairs(&listing, &["missing".into()], "x", None).is_err());
        assert!(plan_pairs(&listing, &["docs".into()], "../x", None).is_err());
        let renamed = plan_pairs(&listing, &["docs".into()], "dst", Some("新名字")).unwrap();
        assert_eq!(renamed[0].1, "dst/新名字/a.txt");
        assert_eq!(renamed[1].1, "dst/新名字/sub/b.txt");
    }

    #[test]
    fn regression_historical_moves_rejected_before_io() {
        let c = Client::token("fixture");
        let src = Repo::new("u/a", "dataset");
        let dst = Repo::new("u/b", "dataset");
        let opts = CopyOptions {
            move_source: true,
            ..Default::default()
        };
        let error = c
            .copy_entries_to(&src, "old-tag", &["f".into()], &c, &dst, "", opts)
            .unwrap_err();
        assert!(error.to_string().contains("历史版本"));
    }

    #[test]
    fn regression_conflicting_file_and_directory_targets() {
        let pairs = vec![
            ("a/x".into(), "dst/x".into(), 1, String::new()),
            ("b/x/z".into(), "dst/x/z".into(), 2, String::new()),
        ];
        assert!(validate_destinations(&BTreeMap::new(), &pairs, false).is_err());
    }

    #[test]
    fn conflicts_are_refused_unless_overwrite_is_enabled() {
        let pairs = plan_pairs(&[file("a.txt", 1, "")], &["a.txt".into()], "dst", None).unwrap();
        let existing = BTreeMap::from([("dst/a.txt".to_string(), file("dst/a.txt", 1, ""))]);
        assert!(validate_destinations(&existing, &pairs, false).is_err());
        assert!(validate_destinations(&existing, &pairs, true).is_ok());
        let existing_dir = BTreeMap::from([(
            "dst".to_string(),
            FileEntry {
                path: "dst".into(),
                is_dir: true,
                ..Default::default()
            },
        )]);
        let nested = plan_pairs(
            &[
                FileEntry {
                    path: "d".into(),
                    is_dir: true,
                    ..Default::default()
                },
                file("d/a", 1, ""),
            ],
            &["d".into()],
            "dst",
            None,
        )
        .unwrap();
        // `dst` itself is a directory, which is a valid parent for its children.
        assert!(validate_destinations(&existing_dir, &nested, false).is_ok());
        let file_parent = BTreeMap::from([("dst".to_string(), file("dst", 1, ""))]);
        assert!(validate_destinations(&file_parent, &nested, false).is_err());
    }
}
