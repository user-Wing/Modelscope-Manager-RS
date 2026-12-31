//! Move/copy without reading file contents. LFS commits reuse existing object IDs.
//! For regular Git blobs, operate on a filtered, bare repository's index.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    collections::HashMap,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}

fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(path), |p| p.rsplit_once('/').map(|(prefix, _)| prefix))
}

// Sources are siblings, as are destinations. Index their full paths once,
// so selecting many items does not rescan a large repository for every item.
struct Batch<'a> {
    paths: BTreeMap<&'a str, &'a str>,
    targets: HashSet<&'a str>,
    target_dir: &'a str,
}

impl<'a> Batch<'a> {
    fn new(paths: &'a [(String, String)]) -> Result<Self> {
        let (src, dst) = paths.first().context("请选择源文件或目录")?;
        let mut batch = Self {
            paths: BTreeMap::new(),
            targets: HashSet::new(),
            target_dir: parent(dst),
        };
        for (from, to) in paths {
            check_path(from)?;
            check_path(to)?;
            ensure!(
                parent(from) == parent(src) && parent(to) == batch.target_dir,
                "批量操作要求源和目标各自位于同一目录"
            );
            ensure!(
                batch.paths.insert(from, to).is_none() && batch.targets.insert(to),
                "批量操作存在重复源或目标"
            );
        }
        for (from, to) in paths {
            ensure!(
                !ancestors(to).any(|p| batch.paths.contains_key(p))
                    && !ancestors(from).any(|p| batch.targets.contains(p)),
                "源和目标路径不能重叠"
            );
        }
        Ok(batch)
    }

    fn mapping(&self, path: &str, is_dir: bool) -> Result<Option<(&str, &str)>> {
        ensure!(
            is_dir || !ancestors(self.target_dir).any(|dir| dir == path),
            "目标的上级路径是文件"
        );
        for prefix in ancestors(path) {
            ensure!(!self.targets.contains(prefix), "目标已存在");
            if let Some(pair) = self.paths.get_key_value(prefix) {
                return Ok(Some((*pair.0, *pair.1)));
            }
        }
        Ok(None)
    }

    fn plan<'b>(&self, entries: &'b [FileEntry]) -> Result<Vec<(&'b FileEntry, String)>> {
        let mut matched = HashSet::new();
        let mut files = Vec::new();
        for entry in entries {
            if let Some((from, to)) = self.mapping(&entry.path, entry.is_dir)?
                && !entry.is_dir
            {
                check_path(&entry.path)?;
                matched.insert(from);
                files.push((entry, format!("{to}{}", &entry.path[from.len()..])));
            }
        }
        ensure!(
            matched.len() == self.paths.len(),
            "部分源文件不存在或目录为空"
        );
        Ok(files)
    }
}

fn actions(files: &[(&FileEntry, String)], move_source: bool) -> Vec<Value> {
    let mut actions: Vec<_> = files
        .iter()
        .map(|(src, dest)| upload::lfs_action(dest, src.size, &src.sha256))
        .collect();
    if move_source {
        actions.extend(files.iter().map(|(src, _)| delete_action(&src.path)));
    }
    actions
}

impl Client {
    /// Change a batch of leaf paths together, including across directories.
    pub fn change_files(
        &self,
        repo: &Repo,
        changes: &[(String, String)],
        move_source: bool,
    ) -> Result<()> {
        self.change_files_at(repo, changes, move_source, None)
    }

    /// A caller acting on an earlier snapshot can require that exact parent.
    pub fn change_files_at(
        &self,
        repo: &Repo,
        changes: &[(String, String)],
        move_source: bool,
        expected_master: Option<&str>,
    ) -> Result<()> {
        self.require_auth()?;
        repo.segment()?;
        ensure!(!changes.is_empty(), "没有需要变更的文件");
        let mut sources = HashSet::new();
        let mut targets = HashSet::new();
        for (src, dst) in changes {
            check_path(src)?;
            check_path(dst)?;
            ensure!(sources.insert(src.as_str()), "源路径重复");
            ensure!(targets.insert(dst.as_str()), "目标路径重复");
        }
        for (_, dst) in changes {
            ensure!(
                !ancestors(dst).skip(1).any(|p| targets.contains(p)),
                "目标路径与另一目标重叠"
            );
        }
        let _guard = WRITES.lock().map_err(|_| anyhow::anyhow!("提交锁不可用"))?;
        // A multi-commit move can leave part of a recycling operation unrecorded.
        if expected_master.is_none() && changes.len() <= 100 {
            let listing = self.list_files(repo)?;
            let by_path: HashMap<_, _> = listing.iter().map(|e| (e.path.as_str(), e)).collect();
            let mut files = Vec::with_capacity(changes.len());
            for (src, dst) in changes {
                let entry = *by_path
                    .get(src.as_str())
                    .with_context(|| format!("源文件不存在：{src}"))?;
                ensure!(!entry.is_dir, "只能变更文件路径：{src}");
                ensure!(!by_path.contains_key(dst.as_str()), "目标已存在：{dst}");
                ensure!(
                    ancestors(dst)
                        .skip(1)
                        .all(|p| by_path.get(p).is_none_or(|e| e.is_dir)),
                    "目标的上级路径是文件"
                );
                files.push((entry, dst.clone()));
            }
            if files.iter().all(|(e, _)| {
                e.lfs && e.sha256.len() == 64 && e.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            }) {
                let message = if move_source {
                    "Move files via ModelScope Manager"
                } else {
                    "Copy files via ModelScope Manager"
                };
                return self.commit(repo, message, &actions(&files, move_source));
            }
        }
        let (git, url) = self.git_remote(repo)?;
        git.change_pairs(&url, changes, move_source, expected_master)
    }

    /// Delete only from the exact branch tip whose contents were copied.
    pub(super) fn delete_at(&self, repo: &Repo, paths: &[String], revision: &str) -> Result<()> {
        self.require_auth()?;
        let _guard = WRITES.lock().map_err(|_| anyhow::anyhow!("提交锁不可用"))?;
        let (git, url) = self.git_remote(repo)?;
        git.delete_at(&url, paths, revision)
    }

    /// Same repository only. Both names are full relative paths, not parent folders.
    pub fn copy_or_move(
        &self,
        repo: &Repo,
        entries: &[FileEntry],
        from: &str,
        to: &str,
        move_source: bool,
    ) -> Result<()> {
        self.copy_or_move_many(
            repo,
            entries,
            &[(from.to_owned(), to.to_owned())],
            move_source,
        )
    }

    /// Commit an entire selection together, including mixed Git and LFS files.
    pub fn copy_or_move_many(
        &self,
        repo: &Repo,
        entries: &[FileEntry],
        paths: &[(String, String)],
        move_source: bool,
    ) -> Result<()> {
        self.require_auth()?;
        repo.segment()?;
        let batch = Batch::new(paths)?;
        let files = batch.plan(entries)?;
        let _guard = WRITES.lock().map_err(|_| anyhow::anyhow!("提交锁不可用"))?;
        if files.iter().all(|(e, _)| {
            e.lfs && e.sha256.len() == 64 && e.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            // Never delete based only on a cached listing or commit a partially built plan.
            let latest = self.list_files(repo)?;
            let current = batch.plan(&latest)?;
            let expected: BTreeMap<_, _> = files
                .iter()
                .map(|(e, _)| (&e.path, (&e.sha256, e.size)))
                .collect();
            ensure!(
                current.len() == files.len()
                    && current
                        .iter()
                        .all(|(e, _)| e.lfs && expected.get(&e.path) == Some(&(&e.sha256, e.size))),
                "源文件已变化，请刷新后重试"
            );
            let message = if move_source {
                "Move files via ModelScope Manager"
            } else {
                "Copy files via ModelScope Manager"
            };
            return self.commit(repo, message, &actions(&files, move_source));
        }

        let (git, url) = self.git_remote(repo)?;
        git.change(&url, &batch, move_source, &files)
    }

    fn git_refs(&self, repo: &Repo) -> Result<(String, Vec<u8>)> {
        repo.segment()?;
        let token = match &self.auth {
            Auth::Public => None,
            Auth::Token(t) => Some(t.as_str()),
        };
        let prefix = if repo.kind == "dataset" {
            "datasets/"
        } else {
            ""
        };
        let url = format!("{HOST}/{prefix}{}.git", repo.id);
        let mut request = http()?
            .get(format!("{url}/info/refs?service=git-upload-pack"))
            .timeout(Duration::from_secs(10));
        if let Some(t) = token {
            request = request.basic_auth("oauth2", Some(t));
        }
        let advertised = request.send()?.error_for_status()?.bytes()?;
        Ok((url, advertised.to_vec()))
    }

    /// Authenticate independently for each account, including anonymous mounts.
    pub fn master_revision(&self, repo: &Repo) -> Result<String> {
        self.resolve_reference(repo, "refs/heads/master")
    }

    /// Pin a branch or a tag before browsing or restoring from it.
    pub fn resolve_reference(&self, repo: &Repo, reference: &str) -> Result<String> {
        ensure!(
            reference.starts_with("refs/heads/") || reference.starts_with("refs/tags/"),
            "无效的分支或标签"
        );
        let (_, refs) = self.git_refs(repo)?;
        ref_target(&refs, reference)
    }

    fn git_remote(&self, repo: &Repo) -> Result<(Git<'_>, String)> {
        let git = Git::init(match &self.auth {
            Auth::Public => None,
            Auth::Token(t) => Some(t.as_str()),
        })?;
        let (url, advertised) = self.git_refs(repo)?;
        ensure!(
            supports_filter(&advertised),
            "仓库未声明 Git blob 过滤能力，已中止以避免下载正文"
        );
        Ok((git, url))
    }

    pub(super) fn recent_commit_dates(
        &self,
        repo: &Repo,
        revision: Option<&str>,
    ) -> Result<BTreeMap<String, String>> {
        let (git, url) = self.git_remote(repo)?;
        git.fetch(&url, 1536)?;
        if let Some(revision) = revision {
            ensure!(
                git.oid(&["rev-parse", "FETCH_HEAD"])? == revision,
                "仓库版本已变化"
            );
        }
        git.commit_dates()
    }

    /// Recent first-parent commits, fetched with a blob filter so no file bodies are downloaded.
    pub fn commits(&self, repo: &Repo, limit: usize) -> Result<Vec<CommitInfo>> {
        let (git, url) = self.git_remote(repo)?;
        // Keep the oldest displayed commit's parent so --name-only computes a real diff.
        git.fetch(&url, limit.clamp(1, 200) + 1)?;
        git.history(limit)
    }
}

fn ref_target(refs: &[u8], reference: &str) -> Result<String> {
    let find = |name: &str| {
        let mark = format!(" {name}");
        refs.split(|b| *b == b'\n').find_map(|line| {
            let prefix = line
                .split(|b| *b == 0)
                .next()?
                .strip_suffix(mark.as_bytes())?;
            let hash = prefix.get(prefix.len().checked_sub(40)?..)?;
            hash.iter().all(u8::is_ascii_hexdigit).then_some(hash)
        })
    };
    let hash = if reference.starts_with("refs/tags/") {
        find(&format!("{reference}^{{}}")).or_else(|| find(reference))
    } else {
        find(reference)
    }
    .context("未获取分支或标签的提交 ID")?;
    Ok(std::str::from_utf8(hash)?.to_owned())
}

fn supports_filter(advertisement: &[u8]) -> bool {
    advertisement.split(|&b| b == 0).nth(1).is_some_and(|caps| {
        caps.split(|&b| b == b'\n')
            .next()
            .unwrap_or_default()
            .split(|&b| b == b' ')
            .any(|cap| cap == b"filter")
    })
}

fn git_executable() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        // Do not resolve git.exe relative to the portable application's directory.
        for (var, path) in [
            ("ProgramFiles", "Git/cmd/git.exe"),
            ("LOCALAPPDATA", "Programs/Git/cmd/git.exe"),
        ] {
            if let Some(root) = std::env::var_os(var) {
                let p = PathBuf::from(root).join(path);
                if p.is_file() {
                    return Ok(p);
                }
            }
        }
        bail!("普通文件远端复制或移动需要安装 Git for Windows");
    }
    #[cfg(not(windows))]
    Ok(PathBuf::from("git"))
}

struct Git<'a> {
    dir: tempfile::TempDir,
    exe: PathBuf,
    token: Option<&'a str>,
}

impl<'a> Git<'a> {
    fn init(token: Option<&'a str>) -> Result<Self> {
        let git = Self {
            dir: tempfile::tempdir()?,
            exe: git_executable()?,
            token,
        };
        git.run(
            &["init", "--bare", "--initial-branch=master", "--template="],
            b"",
        )?;
        Ok(git)
    }

    fn run(&self, args: &[&str], stdin: &[u8]) -> Result<Vec<u8>> {
        let mut cmd = Command::new(&self.exe);
        cmd.current_dir(self.dir.path()).env_clear();
        for key in [
            "SystemRoot",
            "PATH",
            "TEMP",
            "TMP",
            "TMPDIR",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "NO_PROXY",
        ] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd.env("HOME", self.dir.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_HTTP_LOW_SPEED_LIMIT", "1024")
            .env(
                "GIT_HTTP_LOW_SPEED_TIME",
                // The server may spend more than 12s preparing a large
                // history pack, even though no file contents are requested.
                if args[0] == "fetch" && !args.contains(&"--depth=1") {
                    "24"
                } else {
                    "12"
                },
            )
            .args([
                "-c",
                "user.name=ModelScope Manager",
                "-c",
                "user.email=modelscope-manager@localhost",
                "-c",
                "credential.helper=",
                "-c",
                "http.followRedirects=false",
                "-c",
                "protocol.version=0",
            ]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        if let Some(token) = self.token.filter(|_| args[0] == "fetch") {
            let basic = STANDARD.encode(format!("oauth2:{token}"));
            cmd.env("GIT_CONFIG_COUNT", "1")
                .env(
                    "GIT_CONFIG_KEY_0",
                    "http.https://www.modelscope.cn/.extraheader",
                )
                .env(
                    "GIT_CONFIG_VALUE_0",
                    format!("Authorization: Basic {basic}"),
                );
        }
        let mut child = cmd
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("无法启动 Git")?;
        if !stdin.is_empty() {
            child.stdin.take().unwrap().write_all(stdin)?;
        }
        let result = child.wait_with_output()?;
        // Never propagate remote error text or credential-bearing diagnostics.
        #[cfg(test)]
        if self.token.is_none() && !result.status.success() {
            eprintln!("{}", String::from_utf8_lossy(&result.stderr));
        }
        ensure!(
            result.status.success(),
            "Git {} 失败，请检查权限、网络或刷新仓库",
            args[0]
        );
        Ok(result.stdout)
    }

    fn oid(&self, args: &[&str]) -> Result<String> {
        let output = String::from_utf8(self.run(args, b"")?)?;
        let hash = output.trim();
        ensure!(
            hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "Git 对象 ID 无效"
        );
        Ok(hash.into())
    }

    fn fetch(&self, url: &str, depth: usize) -> Result<()> {
        self.run(&["remote", "add", "origin", url], b"")?;
        self.run(
            &[
                "fetch",
                "--no-tags",
                "--no-recurse-submodules",
                &format!("--depth={depth}"),
                "--filter=blob:none",
                "origin",
                "refs/heads/master",
            ],
            b"",
        )?;
        Ok(())
    }

    fn commit_dates(&self) -> Result<BTreeMap<String, String>> {
        let mut args = vec![
            "log",
            "--first-parent",
            "--no-renames",
            "--format=%x1f%ct",
            "--name-only",
            "-z",
            "FETCH_HEAD",
        ];
        // Git reports the complete snapshot as added on each shallow boundary.
        // Excluding those commits avoids attributing their date to unrelated files.
        let shallow = self.dir.path().join("shallow");
        let boundaries = if shallow.exists() {
            std::fs::read_to_string(shallow)?
        } else {
            String::new()
        };
        let excluded: Vec<_> = boundaries.lines().map(|hash| format!("^{hash}")).collect();
        args.extend(excluded.iter().map(String::as_str));
        let log = self.run(&args, b"")?;
        let mut dates = BTreeMap::new();
        let mut stamp = String::new();
        for field in log.split(|&b| b == 0) {
            if let Some(time) = field.strip_prefix(&[0x1f]) {
                stamp = std::str::from_utf8(time)?
                    .parse()
                    .ok()
                    .and_then(super::unix_date)
                    .unwrap_or_default();
            } else if !stamp.is_empty()
                && let Ok(path) = std::str::from_utf8(field)
                && !path.is_empty()
            {
                dates
                    .entry(path.trim_start_matches('\n').to_string())
                    .or_insert_with(|| stamp.clone());
            }
        }
        Ok(dates)
    }

    /// First-parent history in the already fetched shallow range. Records are
    /// separated by ASCII RS so commit subjects may contain any punctuation.
    fn history(&self, limit: usize) -> Result<Vec<CommitInfo>> {
        let count = limit.clamp(1, 200).to_string();
        let log = self.run(
            &[
                "log",
                "--first-parent",
                "--no-renames",
                "-n",
                &count,
                "--format=%x1e%H%x1f%ct%x1f%s",
                "--name-only",
                "-z",
                "FETCH_HEAD",
            ],
            b"",
        )?;
        let text = String::from_utf8_lossy(&log);
        let mut commits = Vec::new();
        for record in text.split('\x1e') {
            let record = record.trim_start_matches('\n');
            if record.is_empty() {
                continue;
            }
            let mut lines = record.split('\0');
            let Some(meta) = lines.next() else {
                continue;
            };
            let mut fields = meta.split('\x1f');
            let id = fields.next().unwrap_or_default().trim().to_owned();
            if id.len() != 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let timestamp = fields
                .next()
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or_default();
            let subject = fields.next().unwrap_or_default().trim().to_owned();
            let paths = lines
                .map(|p| p.trim_start_matches('\n'))
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect();
            commits.push(CommitInfo {
                id,
                timestamp,
                subject,
                paths,
            });
        }
        Ok(commits)
    }

    fn change(
        &self,
        url: &str,
        batch: &Batch<'_>,
        move_source: bool,
        files: &[(&FileEntry, String)],
    ) -> Result<()> {
        self.fetch(url, 1)?;
        let parent = self.oid(&["rev-parse", "FETCH_HEAD"])?;
        let listing = self.run(&["ls-tree", "-r", "-z", &parent], b"")?;
        let mut items = BTreeMap::new();
        for record in std::str::from_utf8(&listing)?.split_terminator('\0') {
            let (object, path) = record.split_once('\t').context("无效 Git 树")?;
            if batch.mapping(path, false)?.is_some() {
                ensure!(object.contains(" blob "), "不支持移动子模块");
                items.insert(path, object);
            }
        }
        ensure!(items.len() == files.len(), "源目录已变化，请刷新后重试");
        let mut update = Vec::new();
        for (entry, dest) in files {
            let object = items
                .get(entry.path.as_str())
                .context("源文件已变化，请刷新后重试")?;
            write!(update, "{object}\t{dest}\0")?;
            if move_source {
                write!(update, "0 {}\t{}\0", "0".repeat(40), entry.path)?;
            }
        }
        let action = if move_source { "Move" } else { "Copy" };
        self.commit_update(url, &parent, &update, action)
    }

    fn change_pairs(
        &self,
        url: &str,
        changes: &[(String, String)],
        move_source: bool,
        expected_master: Option<&str>,
    ) -> Result<()> {
        self.fetch(url, 1)?;
        let parent = self.oid(&["rev-parse", "FETCH_HEAD"])?;
        ensure!(
            expected_master.is_none_or(|id| id == parent),
            "仓库已变化，请刷新后重试"
        );
        let targets: HashSet<_> = changes.iter().map(|(_, dst)| dst.as_str()).collect();
        let parents: HashSet<_> = targets
            .iter()
            .flat_map(|dst| ancestors(dst).skip(1))
            .collect();
        let listing = self.run(&["ls-tree", "-r", "-z", &parent], b"")?;
        let wanted: HashMap<&str, &str> = changes
            .iter()
            .map(|(src, dst)| (src.as_str(), dst.as_str()))
            .collect();
        let mut update = Vec::new();
        let mut found = 0usize;
        for record in std::str::from_utf8(&listing)?.split_terminator('\0') {
            let (object, path) = record.split_once('\t').context("无效 Git 树")?;
            ensure!(
                !ancestors(path).any(|p| targets.contains(p)) && !parents.contains(path),
                "目标路径冲突：{path}"
            );
            if let Some(dst) = wanted.get(path) {
                ensure!(object.contains(" blob "), "不支持变更子模块");
                write!(update, "{object}\t{dst}\0")?;
                if move_source {
                    write!(update, "0 {}\t{path}\0", "0".repeat(40))?;
                }
                found += 1;
            }
        }
        ensure!(found == changes.len(), "源文件已变化，请刷新后重试");
        let action = if move_source { "Move" } else { "Copy" };
        self.commit_update(url, &parent, &update, action)
    }

    fn delete_at(&self, url: &str, paths: &[String], revision: &str) -> Result<()> {
        self.fetch(url, 1)?;
        let parent = self.oid(&["rev-parse", "FETCH_HEAD"])?;
        ensure!(parent == revision, "复制期间源仓库已变化，已保留源文件");
        let mut update = Vec::new();
        for path in paths {
            check_path(path)?;
            write!(update, "0 {}\t{path}\0", "0".repeat(40))?;
        }
        self.commit_update(url, &parent, &update, "Move")
    }

    fn commit_update(&self, url: &str, parent: &str, update: &[u8], action: &str) -> Result<()> {
        self.run(&["read-tree", parent], b"")?;
        self.run(&["update-index", "-z", "--index-info"], update)?;
        let tree = self.oid(&["write-tree", "--missing-ok"])?;
        let commit = self.oid(&[
            "commit-tree",
            &tree,
            "-p",
            parent,
            "-m",
            &format!("{action} via ModelScope Manager"),
        ])?;
        // A normal git push can fetch the missing blobs while planning its pack.
        // Explicitly send only the new trees and commit. The old ID is a lease:
        // receive-pack rejects the entire update if master changed in the meantime.
        let objects = self.run(
            &[
                "rev-list",
                "--objects",
                "--no-object-names",
                "--filter=blob:none",
                &commit,
                &format!("^{parent}"),
            ],
            b"",
        )?;
        let pack = self.run(&["pack-objects", "--stdout"], &objects)?;
        let change = format!("{parent} {commit} refs/heads/master\0report-status\n");
        let mut packet = format!("{:04x}{change}0000", change.len() + 4).into_bytes();
        packet.extend_from_slice(&pack);
        let response = self.receive_pack(url, packet)?;
        let status = String::from_utf8_lossy(&response);
        ensure!(
            status.contains("unpack ok\n") && status.contains("ok refs/heads/master\n"),
            "Git 提交未获确认，分支可能已变化，请刷新仓库"
        );
        Ok(())
    }

    fn receive_pack(&self, url: &str, packet: Vec<u8>) -> Result<Vec<u8>> {
        #[cfg(test)]
        if self.token.is_none() {
            let path = Url::parse(url)?.to_file_path().unwrap();
            return self.run(
                &["receive-pack", "--stateless-rpc", path.to_str().unwrap()],
                &packet,
            );
        }
        let token = self.token.context("需要 Token")?;
        let reply = http()?
            .post(format!("{url}/git-receive-pack"))
            .basic_auth("oauth2", Some(token))
            .header("Content-Type", "application/x-git-receive-pack-request")
            .header("Accept", "application/x-git-receive-pack-result")
            .body(packet)
            .send()?
            .error_for_status()?;
        Ok(reply.bytes()?.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> FileEntry {
        FileEntry {
            path: path.into(),
            ..Default::default()
        }
    }

    #[test]
    fn revision_targets_use_the_exact_ref_and_peel_annotated_tags() {
        let first = "a".repeat(40);
        let second = "b".repeat(40);
        let refs = format!(
            "0050{first} refs/heads/master\0filter\n0050{first} refs/tags/发布\n0050{second} refs/tags/发布^{{}}\n"
        );
        assert_eq!(
            ref_target(refs.as_bytes(), "refs/heads/master").unwrap(),
            first
        );
        assert_eq!(
            ref_target(refs.as_bytes(), "refs/tags/发布").unwrap(),
            second
        );
        assert!(ref_target(refs.as_bytes(), "refs/heads/aster").is_err());
    }

    #[test]
    fn filter_must_be_advertised() {
        assert!(supports_filter(b"0000HEAD\0foo filter bar\n"));
        assert!(!supports_filter(b"0000HEAD\0foo filterx bar\n"));
        assert!(!supports_filter(b"0000HEAD\0foo bar\n filter "));
    }

    #[test]
    fn secure_plan_and_lfs_reuse() {
        let entries = [
            file("a/1.txt"),
            file("a/子目录/2.txt"),
            file("b/3"),
            file("ab"),
        ];
        let files = Batch::new(&[("a".into(), "c".into())])
            .unwrap()
            .plan(&entries)
            .unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[1].1, "c/子目录/2.txt");
        for to in ["a", "a/new", "b", "../a", "ab/d"] {
            assert!(
                Batch::new(&[("a".into(), to.into())])
                    .and_then(|b| b.plan(&entries))
                    .is_err()
            );
        }
        assert_eq!(actions(&files, false).len(), 2);
        let moves = actions(&files, true);
        assert_eq!(moves.len(), 4);
        assert_eq!(moves[0]["action"], "create");
        assert_eq!(moves[2]["action"], "delete");
    }

    #[test]
    fn selection_is_validated_before_writes() -> Result<()> {
        let entries = [file("a/x"), file("b"), file("d/occupied")];
        for invalid in [
            [("a", "d/x"), ("a", "d/y")],
            [("a", "d/x"), ("b", "d/x")],
            [("a", "b"), ("b", "a")],
            [("a", "a/x"), ("b", "a/y")],
            [("a", "d/x"), ("a/x", "d/y")],
            [("a", "d/x"), ("b", "other/y")],
            [("a", "d/x"), ("missing", "d/y")],
            [("a", "d/x"), ("b", "d/occupied")],
        ] {
            let pairs = invalid.map(|(a, b)| (a.to_owned(), b.to_owned()));
            assert!(Batch::new(&pairs).and_then(|b| b.plan(&entries)).is_err());
        }
        let pairs = [("a".into(), "A".into()), ("b".into(), "B".into())];
        let planned = Batch::new(&pairs)?.plan(&entries)?;
        assert_eq!(planned[0].1, "A/x");
        assert_eq!(planned[1].1, "B");
        let payload = actions(&planned, true);
        assert_eq!(payload.len(), 4);
        assert_eq!(payload[2]["path"], "a/x");
        assert_eq!(payload[3]["path"], "b");
        Ok(())
    }

    #[test]
    fn copy_then_move_in_filtered_bare_repository() -> Result<()> {
        let remote = Git::init(None)?;
        let url = Url::from_directory_path(remote.dir.path()).unwrap();
        remote.run(&["config", "uploadpack.allowFilter", "true"], b"")?;
        let hash = String::from_utf8(
            remote.run(&["hash-object", "-w", "--stdin"], b"Only on the server")?,
        )?;
        let hash = hash.trim();
        remote.run(
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("100644,{hash},a/foo.txt"),
            ],
            b"",
        )?;
        let tree = remote.oid(&["write-tree"])?;
        let parent = remote.oid(&["commit-tree", &tree, "-m", "fixture"])?;
        remote.run(&["update-ref", "refs/heads/master", &parent], b"")?;
        for (from, to, moving) in [("a", "副本", false), ("副本/foo.txt", "renamed.txt", true)]
        {
            let git = Git::init(None)?;
            let files = [file("a/foo.txt"), file("副本/foo.txt")];
            let pairs = [(from.to_owned(), to.to_owned())];
            let batch = Batch::new(&pairs)?;
            let planned = batch.plan(if moving { &files } else { &files[..1] })?;
            git.change(url.as_str(), &batch, moving, &planned)?;
            assert!(
                git.run(&["cat-file", "-e", hash], b"").is_err(),
                "client fetched the original blob"
            );
        }
        let shallow = Git::init(None)?;
        shallow.fetch(url.as_str(), 2)?;
        let dates = shallow.commit_dates()?;
        assert!(dates.contains_key("renamed.txt"));
        let history = shallow.history(1)?;
        assert_eq!(history[0].paths, ["renamed.txt", "副本/foo.txt"]);
        assert!(
            !dates.contains_key("a/foo.txt"),
            "a shallow boundary has no reliable file timestamps"
        );
        assert!(shallow.run(&["cat-file", "-e", hash], b"").is_err());
        let listing = remote.run(&["ls-tree", "-r", "--name-only", "HEAD"], b"")?;
        assert_eq!(listing, b"a/foo.txt\nrenamed.txt\n");
        assert_eq!(remote.oid(&["rev-parse", "HEAD:renamed.txt"])?, hash);

        let head = remote.oid(&["rev-parse", "HEAD"])?;
        let source = "a/foo.txt".to_string();
        let stale = Git::init(None)?;
        assert!(
            stale
                .delete_at(url.as_str(), std::slice::from_ref(&source), &parent)
                .is_err()
        );
        for dest in ["renamed.txt", "renamed.txt/child", "a"] {
            let git = Git::init(None)?;
            assert!(
                git.change_pairs(
                    url.as_str(),
                    &[(source.clone(), dest.into())],
                    true,
                    Some(&head)
                )
                .is_err()
            );
        }
        assert_eq!(remote.oid(&["rev-parse", "HEAD"])?, head);
        let files = [file("a/foo.txt"), file("renamed.txt")];
        let paths = [
            ("a".into(), "dest/copied".into()),
            ("renamed.txt".into(), "dest/other".into()),
        ];
        let batch = Batch::new(&paths)?;
        let git = Git::init(None)?;
        git.change(url.as_str(), &batch, true, &batch.plan(&files)?)?;
        assert_eq!(
            remote.oid(&["rev-parse", "HEAD^"])?,
            head,
            "a batch must create exactly one commit"
        );
        assert_eq!(
            remote.run(&["ls-tree", "-r", "--name-only", "HEAD"], b"")?,
            b"dest/copied/foo.txt\ndest/other\n"
        );
        assert!(git.run(&["cat-file", "-e", hash], b"").is_err());
        Ok(())
    }
}
