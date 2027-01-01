//! Multi-file batch uploads and resumable large-file LFS uploads.
//!
//! The resumable path speaks the public ModelScope resumable-multipart protocol
//! (`?resumable_multipart=true&action=init|status|part|complete`). Deployments
//! that do not enable it answer the init request with a size/business error; the
//! client then falls back to the ordinary single PUT for that blob. Small files
//! are committed together (up to 100 actions per commit) after one LFS
//! validation pass, which avoids one Git commit per file.
use super::*;
use crate::upload::{lfs_action, normal_action, use_lfs};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::blocking::Body;
use reqwest::header::CONTENT_TYPE;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

pub const MULTIPART_THRESHOLD: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BatchUploadReport {
    pub files: usize,
    pub bytes: u64,
    pub commits: usize,
}

struct VerifyReader<F> {
    file: File,
    remaining: u64,
    hash: Sha256,
    expected: String,
    progress: Arc<Mutex<F>>,
}

impl<F: FnMut(u64) -> Result<()>> Read for VerifyReader<F> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.remaining == 0 || buf.is_empty() {
            return Ok(0);
        }
        let cap = self.remaining.min(buf.len() as u64) as usize;
        let count = self.file.read(&mut buf[..cap])?;
        if count == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "上传时源文件变短",
            ));
        }
        self.hash.update(&buf[..count]);
        self.remaining -= count as u64;
        if self.remaining == 0 && format!("{:x}", self.hash.clone().finalize()) != self.expected {
            return Err(std::io::Error::other("上传时源文件已改变"));
        }
        self.progress
            .lock()
            .map_err(|_| std::io::Error::other("进度锁不可用"))?(count as u64)
        .map_err(std::io::Error::other)?;
        Ok(count)
    }
}

fn hash_file_shared<F: FnMut(u64) -> Result<()>>(
    local: &Path,
    size: u64,
    progress: &Arc<Mutex<F>>,
) -> Result<String> {
    let mut file =
        File::open(local).with_context(|| format!("无法读取上传文件 {}", local.display()))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut read = 0u64;
    loop {
        progress
            .lock()
            .map_err(|_| anyhow::anyhow!("进度锁不可用"))?(0)?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        read += n as u64;
        hash.update(&buf[..n]);
    }
    ensure!(read == size, "计算哈希时源文件已改变");
    Ok(format!("{:x}", hash.finalize()))
}

#[derive(Default, Serialize, Deserialize)]
struct MpStateFile {
    token: String,
}

#[derive(Clone, Debug)]
struct MpPlan {
    token: String,
    part_size: u64,
    total_parts: u32,
    uploaded: Vec<u32>,
}

enum MpReply {
    Completed,
    Plan(MpPlan),
    Unsupported,
}

enum MpOutcome {
    Uploaded,
    Fallback,
}

impl Client {
    fn put_checked<F: FnMut(u64) -> Result<()> + Send + 'static>(
        &self,
        href: &str,
        local: &Path,
        size: u64,
        oid: &str,
        progress: Arc<Mutex<F>>,
    ) -> Result<()> {
        let file = File::open(local)?;
        let reader = VerifyReader {
            file,
            remaining: size,
            hash: Sha256::new(),
            expected: oid.to_owned(),
            progress: progress.clone(),
        };
        let response = self
            .request(Method::PUT, href)?
            .timeout(Duration::from_secs(24 * 3600))
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(Body::sized(reader, size))
            .send()
            .map_err(|e| e.without_url())
            .context("LFS 数据传输失败")?;
        ensure!(
            response.status().is_success(),
            "LFS 上传失败 ({})",
            response.status()
        );
        if let Ok(value) = response.json::<Value>() {
            checked(value)?;
        }
        progress
            .lock()
            .map_err(|_| anyhow::anyhow!("进度锁不可用"))?(0)?;
        Ok(())
    }

    /// Validate LFS objects and return oid → upload href (None = already stored).
    pub(super) fn batch_upload_hrefs(
        &self,
        repo: &Repo,
        objects: &[(String, u64)],
    ) -> Result<HashMap<String, Option<String>>> {
        let segment = repo.segment()?;
        let url = format!("{HOST}/api/v1/repos/{segment}/info/lfs/objects/batch");
        let mut result = HashMap::new();
        for chunk in objects.chunks(64) {
            let items: Vec<Value> = chunk
                .iter()
                .map(|(oid, size)| json!({"oid": oid, "size": size}))
                .collect();
            let body = response_json(
                self.request(Method::POST, &url)?
                    .json(&json!({"operation": "upload", "objects": items}))
                    .send()?,
            )?;
            let d = data(&body);
            for obj in d["objects"].as_array().context("LFS 服务未返回对象列表")? {
                let oid = obj["oid"].as_str().context("LFS 对象缺少 OID")?;
                let (_, size) = chunk
                    .iter()
                    .find(|(o, _)| o == oid)
                    .context("LFS 服务返回了未知对象")?;
                ensure!(
                    obj["error"].is_null() && obj.get("size").is_none_or(|n| *n == *size),
                    "LFS 对象信息不符"
                );
                let href = upload::object_href(obj)?.map(str::to_owned);
                ensure!(
                    result.insert(oid.to_owned(), href).is_none(),
                    "LFS 对象重复"
                );
            }
            // Existing objects may be absent from objects or listed in reused-objects.
            for (oid, _) in chunk {
                result.entry(oid.clone()).or_insert(None);
            }
        }
        Ok(result)
    }

    fn batch_single_upload(&self, repo: &Repo, oid: &str, size: u64) -> Result<Option<String>> {
        let segment = repo.segment()?;
        let url = format!("{HOST}/api/v1/repos/{segment}/info/lfs/objects/batch");
        let object = json!({"oid": oid, "size": size, "upload_type": "http"});
        let body = response_json(
            self.request(Method::POST, &url)?
                .json(&json!({"operation": "upload", "objects": [object]}))
                .send()?,
        )?;
        Ok(upload::upload_href(&body, oid, size)?.map(str::to_owned))
    }

    /// Upload several files with shared LFS validation and batched commits.
    /// Normal files (small, non-LFS extensions) are inlined in the same commit
    /// as LFS pointer actions. Maximum 100 actions per commit.
    pub fn upload_files_batch<F>(
        &self,
        repo: &Repo,
        files: &[(PathBuf, String)],
        progress: F,
    ) -> Result<BatchUploadReport>
    where
        F: FnMut(u64) -> Result<()> + Send + 'static,
    {
        self.upload_files_batch_at(repo, files, None, progress)
    }

    /// Recheck a comparison's target after staging the objects, before committing paths.
    pub fn upload_files_batch_at<F>(
        &self,
        repo: &Repo,
        files: &[(PathBuf, String)],
        expected_master: Option<&str>,
        progress: F,
    ) -> Result<BatchUploadReport>
    where
        F: FnMut(u64) -> Result<()> + Send + 'static,
    {
        self.require_auth()?;
        repo.segment()?;
        ensure!(!files.is_empty(), "没有可上传的文件");
        let shared = Arc::new(Mutex::new(progress));
        let mut paths = HashSet::new();
        let mut items = Vec::with_capacity(files.len());
        let mut blobs = BTreeMap::new();
        let mut total_bytes = 0u64;
        for (local, remote) in files {
            check_path(remote)?;
            ensure!(paths.insert(remote.as_str()), "上传目标重复：{remote}");
            let meta = local
                .metadata()
                .with_context(|| format!("无法读取上传文件 {}", local.display()))?;
            ensure!(meta.is_file(), "上传源不是普通文件");
            let size = meta.len();
            total_bytes += size;
            let oid = if use_lfs(&repo.kind, remote, size) {
                let oid = hash_file_shared(local, size, &shared)?;
                blobs.entry(oid.clone()).or_insert((size, local));
                Some(oid)
            } else {
                None
            };
            items.push((local, remote, size, oid));
        }
        let objects: Vec<(String, u64)> = blobs
            .iter()
            .map(|(oid, (size, _))| (oid.clone(), *size))
            .collect();
        let hrefs = self.batch_upload_hrefs(repo, &objects)?;
        for (oid, (size, local)) in &blobs {
            if let Some(Some(href)) = hrefs.get(oid) {
                self.put_checked(href, local, *size, oid, shared.clone())?;
            }
        }
        // Encode inline bodies only for the current commit.
        let chunks = items.len().div_ceil(100);
        let mut expected = expected_master.map(str::to_owned);
        for (index, chunk) in items.chunks(100).enumerate() {
            let mut actions = Vec::with_capacity(chunk.len());
            for (local, remote, size, oid) in chunk {
                if let Some(oid) = oid {
                    actions.push(lfs_action(remote, *size, oid));
                } else {
                    let mut bytes = Vec::with_capacity(*size as usize);
                    File::open(local)?.take(size + 1).read_to_end(&mut bytes)?;
                    ensure!(bytes.len() as u64 == *size, "上传时源文件已改变：{remote}");
                    actions.push(normal_action(remote, &bytes));
                }
            }
            shared.lock().map_err(|_| anyhow::anyhow!("进度锁不可用"))?(0)?;
            let message = format!(
                "Upload {} files via ModelScope Manager ({}/{chunks})",
                files.len(),
                index + 1
            );
            let _guard = WRITES.lock().map_err(|_| anyhow::anyhow!("提交锁不可用"))?;
            if let Some(head) = &expected {
                ensure!(
                    self.master_revision(repo)? == *head,
                    "目标仓库已变化，请重新比较"
                );
            }
            self.commit(repo, &message, &actions)
                .with_context(|| format!("批量上传失败，之前已提交 {} 个文件", index * 100))?;
            drop(_guard);
            let inline = chunk
                .iter()
                .filter(|(_, _, _, oid)| oid.is_none())
                .map(|(_, _, size, _)| *size)
                .sum::<u64>();
            if inline > 0 {
                shared.lock().map_err(|_| anyhow::anyhow!("进度锁不可用"))?(inline)?;
            }
            if expected.is_some() && index + 1 < chunks {
                expected = Some(self.master_revision(repo)?);
            }
        }
        Ok(BatchUploadReport {
            files: files.len(),
            bytes: total_bytes,
            commits: chunks,
        })
    }

    fn mp_action_url(href: &str, action: &str, extra: &[(&str, String)]) -> Result<String> {
        let mut url = Url::parse(href)?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("resumable_multipart", "true");
            pairs.append_pair("action", action);
            for (key, value) in extra {
                pairs.append_pair(key, value);
            }
        }
        Ok(url.into())
    }

    fn mp_control(
        &self,
        href: &str,
        action: &str,
        token: Option<&str>,
    ) -> Result<reqwest::blocking::Response> {
        let url = Self::mp_action_url(href, action, &[])?;
        let mut request = self
            .request(Method::PUT, &url)?
            .timeout(Duration::from_secs(90))
            .body(Vec::new());
        if let Some(token) = token {
            request = request.header("X-Upload-Token", token);
        }
        Ok(request.send().map_err(|e| e.without_url())?)
    }

    fn mp_parse(response: reqwest::blocking::Response, action: &str) -> Result<MpReply> {
        let status = response.status();
        let text = response.text().unwrap_or_default();
        let body: Option<Value> = serde_json::from_str(&text).ok();
        if let Some(value) = &body {
            let code = value.get("Code").or_else(|| value.get("code"));
            let code_ok = code.is_none_or(|c| {
                c.as_i64() == Some(200) || c.as_str() == Some("200") || c.as_u64() == Some(200)
            });
            let success = value.get("Success").or_else(|| value.get("success"));
            let ok = status.is_success() && success != Some(&Value::Bool(false)) && code_ok;
            let message = value
                .get("Message")
                .or_else(|| value.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if ok {
                let data = value
                    .get("Data")
                    .or_else(|| value.get("data"))
                    .cloned()
                    .unwrap_or(Value::Null);
                if data.is_object() && data.as_object().is_some_and(|m| m.is_empty()) {
                    return Ok(MpReply::Completed);
                }
                if let Some(token) = data["uploadToken"].as_str() {
                    let part_size = data["partSize"].as_u64().context("分片大小无效")?;
                    let total_parts = data["totalParts"].as_u64().context("分片数量无效")?;
                    ensure!(
                        data["resumableMultipart"] == true
                            && total_parts > 0
                            && total_parts <= 10_000
                            && part_size > 0
                            && part_size % 64 == 0,
                        "服务端分片会话无效"
                    );
                    let uploaded = data["uploadedParts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|item| item["partNumber"].as_u64().map(|n| n as u32))
                        .collect();
                    return Ok(MpReply::Plan(MpPlan {
                        token: token.to_owned(),
                        part_size,
                        total_parts: total_parts as u32,
                        uploaded,
                    }));
                }
                if action == "complete" {
                    return Ok(MpReply::Completed);
                }
                return Ok(MpReply::Unsupported);
            }
            let unsupported = message.contains("invalid size")
                || message.contains("not support")
                || message.contains("unsupported")
                || code.and_then(Value::as_i64) == Some(10030000001)
                || matches!(status.as_u16(), 404 | 405 | 409 | 422);
            if unsupported {
                return Ok(MpReply::Unsupported);
            }
            bail!("分片上传失败：{message}");
        }
        if matches!(status.as_u16(), 404 | 405) {
            return Ok(MpReply::Unsupported);
        }
        bail!(
            "分片上传返回非 JSON 响应 (HTTP {status}): {}",
            text.chars().take(160).collect::<String>()
        )
    }

    fn multipart_try<F: FnMut(u64) -> Result<()> + Send + 'static>(
        &self,
        local: &Path,
        oid: &str,
        size: u64,
        href: &str,
        state_dir: &Path,
        progress: Arc<Mutex<F>>,
    ) -> Result<MpOutcome> {
        let dir = state_dir.join("mp");
        fs::create_dir_all(&dir)?;
        let state_path = dir.join(format!("{oid}.json"));
        let saved: Option<MpStateFile> = fs::read(&state_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        let token = saved.map(|s| s.token).unwrap_or_default();
        let mut plan: Option<MpPlan> = None;
        // Existing local session: ask for its plan first.
        if !token.is_empty() {
            let response = self.mp_control(href, "status", Some(&token))?;
            match Self::mp_parse(response, "status")? {
                MpReply::Completed => {
                    let _ = fs::remove_file(&state_path);
                    return Ok(MpOutcome::Uploaded);
                }
                MpReply::Plan(p) => plan = Some(p),
                MpReply::Unsupported => {
                    let _ = fs::remove_file(&state_path);
                }
            }
        }
        // A session may exist on the server even if local state was lost.
        if plan.is_none() {
            let response = self.mp_control(href, "status", None)?;
            match Self::mp_parse(response, "status")? {
                MpReply::Completed => {
                    let _ = fs::remove_file(&state_path);
                    return Ok(MpOutcome::Uploaded);
                }
                MpReply::Plan(p) => plan = Some(p),
                MpReply::Unsupported => {
                    let response = self.mp_control(href, "init", None)?;
                    match Self::mp_parse(response, "init")? {
                        MpReply::Completed => return Ok(MpOutcome::Uploaded),
                        MpReply::Plan(p) => plan = Some(p),
                        MpReply::Unsupported => return Ok(MpOutcome::Fallback),
                    }
                }
            }
        }
        let plan = plan.context("分片会话缺少上传计划")?;
        ensure!(
            size.div_ceil(plan.part_size) == u64::from(plan.total_parts)
                && plan
                    .uploaded
                    .iter()
                    .all(|n| (1..=plan.total_parts).contains(n)),
            "服务端分片计划与文件大小不匹配"
        );
        let state = MpStateFile {
            token: plan.token.clone(),
        };
        let state_file = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer(state_file.as_file(), &state)?;
        state_file.persist(&state_path)?;
        let uploaded: HashSet<u32> = plan.uploaded.iter().copied().collect();
        let mut prefix = ShaPrefix::new();
        let mut file = File::open(local)?;
        let mut hash = Sha256::new();
        for number in 1..=plan.total_parts {
            progress
                .lock()
                .map_err(|_| anyhow::anyhow!("进度锁不可用"))?(0)?;
            let offset = (number as u64 - 1) * plan.part_size;
            ensure!(offset < size, "分片范围超出文件大小");
            let len = plan.part_size.min(size - offset);
            let mut bytes = vec![0u8; len as usize];
            file.read_exact(&mut bytes)?;
            hash.update(&bytes);
            let context = prefix.header(offset);
            if number < plan.total_parts {
                prefix.update(&bytes)?;
            }
            if !uploaded.contains(&number) {
                let part_sha = format!("{:x}", Sha256::digest(&bytes));
                let url =
                    Self::mp_action_url(href, "part", &[("part_number", number.to_string())])?;
                let response = self
                    .request(Method::PUT, &url)?
                    .timeout(Duration::from_secs(3600))
                    .header("X-Upload-Token", &plan.token)
                    .header("X-Part-SHA256", part_sha)
                    .header("X-Oss-Hash-Ctx", context)
                    .header(CONTENT_TYPE, "application/octet-stream")
                    .body(bytes)
                    .send()
                    .map_err(|e| e.without_url())?;
                let status = response.status();
                let text = response.text().unwrap_or_default();
                if !status.is_success() {
                    bail!(
                        "分片 {number}/{} 上传失败 (HTTP {status})：{}；进度已保留，可重试续传",
                        plan.total_parts,
                        text.chars().take(200).collect::<String>()
                    );
                }
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    let code = value.get("Code").and_then(Value::as_i64);
                    if value["Success"] == false
                        || value["success"] == false
                        || code.is_some_and(|c| c != 200)
                    {
                        bail!(
                            "分片 {number} 被服务端拒绝：{}",
                            value["Message"].as_str().unwrap_or("未知错误")
                        );
                    }
                }
                progress
                    .lock()
                    .map_err(|_| anyhow::anyhow!("进度锁不可用"))?(len)?;
            }
        }
        ensure!(
            file.metadata()?.len() == size && format!("{:x}", hash.finalize()) == oid,
            "上传时源文件已改变"
        );
        let complete = self.mp_control(href, "complete", Some(&plan.token))?;
        ensure!(
            !matches!(Self::mp_parse(complete, "complete")?, MpReply::Unsupported),
            "服务端未确认合并分片"
        );
        let mut done = false;
        for attempt in 0..25 {
            progress
                .lock()
                .map_err(|_| anyhow::anyhow!("进度锁不可用"))?(0)?;
            let response = self.mp_control(href, "status", Some(&plan.token))?;
            match Self::mp_parse(response, "status")? {
                MpReply::Completed => {
                    done = true;
                    break;
                }
                MpReply::Plan(_) | MpReply::Unsupported => {}
            }
            if attempt < 24 {
                std::thread::sleep(Duration::from_millis(1500));
            }
        }
        ensure!(
            done,
            "分片已上传，但合并确认超时；会话与已完成分片已保留，可重试续传"
        );
        let _ = fs::remove_file(&state_path);
        Ok(MpOutcome::Uploaded)
    }

    /// Upload one file. Large LFS files ask for the resumable-multipart
    /// protocol and keep completed parts across retries in `<data>/mp`; when the
    /// server does not offer it, the ordinary single PUT is used.
    pub fn upload_file_resumable<F>(
        &self,
        repo: &Repo,
        local: &Path,
        remote: &str,
        state_dir: Option<&Path>,
        progress: F,
    ) -> Result<()>
    where
        F: FnMut(u64) -> Result<()> + Send + 'static,
    {
        self.require_auth()?;
        repo.segment()?;
        check_path(remote)?;
        let meta = local
            .metadata()
            .with_context(|| format!("无法读取上传文件 {}", local.display()))?;
        ensure!(meta.is_file(), "上传源不是普通文件");
        let size = meta.len();
        let Some(dir) = state_dir.filter(|_| size >= MULTIPART_THRESHOLD) else {
            return self.upload_file(repo, local, remote, progress);
        };
        let shared = Arc::new(Mutex::new(progress));
        let oid = hash_file_shared(local, size, &shared)?;
        if let Some(href) = self.batch_single_upload(repo, &oid, size)? {
            let url = Url::parse(&href)?;
            if url.host_str() != Some("lfs.modelscope.cn")
                || url.port().is_some()
                || matches!(
                    self.multipart_try(local, &oid, size, &href, dir, shared.clone())?,
                    MpOutcome::Fallback
                )
            {
                self.put_checked(&href, local, size, &oid, shared.clone())?;
            }
        }
        shared.lock().map_err(|_| anyhow::anyhow!("进度锁不可用"))?(0)?;
        let _guard = WRITES.lock().map_err(|_| anyhow::anyhow!("提交锁不可用"))?;
        self.commit(
            repo,
            "Upload via ModelScope Manager",
            &[lfs_action(remote, size, &oid)],
        )
    }
}

// ---------------------------------------------------------------------------
// SHA-256 prefix state for `X-Oss-Hash-Ctx`
// ---------------------------------------------------------------------------

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

struct ShaPrefix {
    h: [u32; 8],
    blocks: u64,
}

impl ShaPrefix {
    fn new() -> Self {
        Self {
            h: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            blocks: 0,
        }
    }

    fn compress(h: &mut [u32; 8], block: &[u8]) {
        debug_assert_eq!(block.len(), 64);
        let mut w = [0u32; 64];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, value) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(value);
        }
    }

    /// Feed bytes in multiples of 64 (all non-final parts).
    fn update(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(bytes.len() % 64 == 0, "分片边界未按 64 字节对齐");
        for block in bytes.as_chunks::<64>().0 {
            Self::compress(&mut self.h, block);
            self.blocks += 1;
        }
        Ok(())
    }

    /// Base64 of the SHA-256 context JSON expected by `X-Oss-Hash-Ctx`.
    fn header(&self, offset: u64) -> String {
        debug_assert_eq!(offset, self.blocks * 64);
        let bits = offset * 8;
        // Field order matches the reference SDK output; the server decodes
        // this JSON after base64, but keeping the canonical order makes the
        // header comparable in tests and logs.
        let payload = format!(
            concat!(
                "{{\"hash_type\":\"sha256\",\"Nl\":\"{}\",\"Nh\":\"{}\",",
                "\"num\":\"0\",\"md_len\":\"32\",\"h0\":\"{}\",\"h1\":\"{}\",",
                "\"h2\":\"{}\",\"h3\":\"{}\",\"h4\":\"{}\",\"h5\":\"{}\",",
                "\"h6\":\"{}\",\"h7\":\"{}\"}}"
            ),
            bits & 0xffff_ffff,
            bits >> 32,
            self.h[0],
            self.h[1],
            self.h[2],
            self.h[3],
            self.h[4],
            self.h[5],
            self.h[6],
            self.h[7]
        );
        STANDARD.encode(payload.into_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regression_resume_skips_stored_part_and_sends_short_tail() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("data");
        let bytes = [7u8; 67];
        fs::write(&file, bytes)?;
        let oid = format!("{:x}", Sha256::digest(bytes));
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let href = format!("http://{}/object", server.server_addr());
        let worker = std::thread::spawn(move || {
            for (index, action) in ["status", "part", "complete", "status"].iter().enumerate() {
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                assert!(req.url().contains(&format!("action={action}")));
                let mut body = Vec::new();
                req.as_reader().read_to_end(&mut body).unwrap();
                if *action == "part" {
                    assert!(req.url().contains("part_number=2"));
                    assert_eq!(body, [7; 3]);
                }
                let data = if index == 0 {
                    json!({"resumableMultipart":true, "uploadToken":"test", "partSize":64,
                        "totalParts":2, "uploadedParts":[{"partNumber":1}]})
                } else {
                    json!({})
                };
                req.respond(tiny_http::Response::from_string(
                    json!({"Code":200, "Data":data}).to_string(),
                ))
                .unwrap();
            }
        });
        let progress = Arc::new(Mutex::new(|_| Ok(())));
        let result =
            Client::public().multipart_try(&file, &oid, 67, &href, dir.path(), progress)?;
        assert!(matches!(result, MpOutcome::Uploaded));
        worker.join().unwrap();
        assert_eq!(fs::read_dir(dir.path().join("mp"))?.count(), 0);
        Ok(())
    }

    #[test]
    fn sha_prefix_matches_reference_vectors() {
        let mut state = ShaPrefix::new();
        assert_eq!(
            state.header(0),
            "eyJoYXNoX3R5cGUiOiJzaGEyNTYiLCJObCI6IjAiLCJOaCI6IjAiLCJudW0iOiIwIiwibWRfbGVuIjoiMzIiLCJoMCI6IjE3NzkwMzM3MDMiLCJoMSI6IjMxNDQxMzQyNzciLCJoMiI6IjEwMTM5MDQyNDIiLCJoMyI6IjI3NzM0ODA3NjIiLCJoNCI6IjEzNTk4OTMxMTkiLCJoNSI6IjI2MDA4MjI5MjQiLCJoNiI6IjUyODczNDYzNSIsImg3IjoiMTU0MTQ1OTIyNSJ9"
        );
        state.update(&[0u8; 64]).unwrap();
        assert_eq!(
            state.header(64),
            "eyJoYXNoX3R5cGUiOiJzaGEyNTYiLCJObCI6IjUxMiIsIk5oIjoiMCIsIm51bSI6IjAiLCJtZF9sZW4iOiIzMiIsImgwIjoiMzY2MzEwODI4NiIsImgxIjoiMzk4MDQ2MzEzIiwiaDIiOiIxNjQ3NTMxOTI5IiwiaDMiOiIyMDA2OTU3NzcwIiwiaDQiOiIyMzYzODcyNDAxIiwiaDUiOiIzMjM1MDEzMTg3IiwiaDYiOiIzMTM3MjcyMjk4IiwiaDciOiI0MDYzMDExNDQifQ=="
        );
        let mut abc = ShaPrefix::new();
        let mut block = [0u8; 64];
        block[..3].copy_from_slice(b"abc");
        abc.update(&block).unwrap();
        assert_eq!(
            abc.header(64),
            "eyJoYXNoX3R5cGUiOiJzaGEyNTYiLCJObCI6IjUxMiIsIk5oIjoiMCIsIm51bSI6IjAiLCJtZF9sZW4iOiIzMiIsImgwIjoiNDkxNzA1NDQ3IiwiaDEiOiIxNzM2MjA0NjQ3IiwiaDIiOiIxMTQxOTI5NTEwIiwiaDMiOiIyMDE0Mzc5OTYwIiwiaDQiOiIxMDg2ODg4NTA1IiwiaDUiOiIxOTMwODQ2MzQ4IiwiaDYiOiIyNzkxNDI5NjM3IiwiaDciOiIyNDQ4NTkxOTI1In0="
        );
    }
}
