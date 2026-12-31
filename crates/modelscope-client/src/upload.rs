use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::blocking::Body;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Seek},
    path::Path,
    sync::Arc,
};

pub(super) fn use_lfs(kind: &str, path: &str, size: u64) -> bool {
    if size > 64 * 1024 {
        return true;
    }
    let Some((_, ext)) = path.rsplit_once('.') else {
        return false;
    };
    let suffixes = if kind == "dataset" {
        "7z aac arrow audio bmp bin bz2 flac ftz gif gz h5 jack jpeg jpg png jsonl joblib lz4 msgpack npy npz ot parquet pb pickle pcm pkl raw rar sam tar tgz wasm wav webm webp zip zst tiff mp3 mp4 ogg"
    } else {
        "7z arrow bin bz2 ckpt ftz gz h5 joblib mlmodel model msgpack npy npz onnx ot parquet pb pickle pkl pt pth rar safetensors tar tflite tgz wasm xz zip zst"
    };
    suffixes
        .split_whitespace()
        .any(|s| s.eq_ignore_ascii_case(ext))
}

pub(super) fn lfs_action(path: &str, size: u64, oid: &str) -> Value {
    json!({"action":"create","type":"lfs","path":path,"size":size,"sha256":oid,"content":"","encoding":""})
}

pub(super) fn normal_action(path: &str, bytes: &[u8]) -> Value {
    json!({"action":"create","type":"normal","path":path,"size":bytes.len(),"sha256":"","content":STANDARD.encode(bytes),"encoding":"base64"})
}

pub(super) fn upload_href<'a>(body: &'a Value, oid: &str, size: u64) -> Result<Option<&'a str>> {
    let objects = data(body)["objects"]
        .as_array()
        .context("LFS 服务未返回对象列表")?;
    // ModelScope may omit objects already stored, or echo them without an upload action.
    if objects.is_empty() {
        return Ok(None);
    }
    let obj = &objects[0];
    ensure!(
        objects.len() == 1
            && obj["oid"] == oid
            && obj["error"].is_null()
            && obj.get("size").is_none_or(|n| *n == size),
        "LFS 对象信息不符"
    );
    object_href(obj)
}

pub(super) fn object_href(obj: &Value) -> Result<Option<&str>> {
    let Some(upload) = obj["actions"].get("upload") else {
        return Ok(None);
    };
    let href = upload["href"].as_str().context("缺少 LFS 上传地址")?;
    let url = Url::parse(href)?;
    ensure!(
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none(),
        "LFS 地址不安全"
    );
    Ok(Some(href))
}

struct ProgressReader<F> {
    file: File,
    progress: Arc<Mutex<F>>,
    remaining: u64,
    hash: Sha256,
    expected: String,
}

impl<F: FnMut(u64) -> Result<()>> Read for ProgressReader<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 || buf.is_empty() {
            return Ok(0);
        }
        let cap = self.remaining.min(buf.len() as u64) as usize;
        let count = self.file.read(&mut buf[..cap])?;
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "上传时源文件变短",
            ));
        }
        self.hash.update(&buf[..count]);
        self.remaining -= count as u64;
        if self.remaining == 0 && format!("{:x}", self.hash.clone().finalize()) != self.expected {
            return Err(io::Error::other("上传时源文件已改变"));
        }
        self.progress
            .lock()
            .map_err(|_| io::Error::other("进度锁不可用"))?(count as u64)
        .map_err(io::Error::other)?;
        Ok(count)
    }
}

impl Client {
    /// Reports byte deltas. Zero-byte callbacks are cancellation points during hashing.
    pub fn upload_file(
        &self,
        repo: &Repo,
        local: &Path,
        remote: &str,
        mut progress: impl FnMut(u64) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        self.require_auth()?;
        let segment = repo.segment()?;
        check_path(remote)?;
        let mut file = File::open(local).context("无法读取上传文件")?;
        let meta = file.metadata()?;
        ensure!(meta.is_file(), "上传源不是普通文件");
        let size = meta.len();
        let action = if use_lfs(&repo.kind, remote, size) {
            let mut hash = Sha256::new();
            let mut buf = vec![0; 1024 * 1024];
            let mut read = 0;
            loop {
                progress(0)?;
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                read += n as u64;
                hash.update(&buf[..n]);
            }
            ensure!(read == size, "计算哈希时源文件已改变");
            let oid = format!("{:x}", hash.finalize());
            let url = format!("{HOST}/api/v1/repos/{segment}/info/lfs/objects/batch");
            let batch = response_json(
                self.request(Method::POST, &url)?
                    .json(&json!({"operation":"upload","objects":[{"oid":oid,"size":size}]}))
                    .send()?,
            )?;
            if let Some(href) = upload_href(&batch, &oid, size)? {
                file.rewind()?;
                let shared = Arc::new(Mutex::new(progress));
                let reader = ProgressReader {
                    file,
                    remaining: size,
                    progress: shared.clone(),
                    hash: Sha256::new(),
                    expected: oid.clone(),
                };
                let response = self
                    .request(Method::PUT, href)?
                    .timeout(Duration::from_secs(24 * 3600))
                    .body(Body::sized(reader, size))
                    .send()
                    .map_err(|err| err.without_url())
                    .context("LFS 数据传输失败")?;
                ensure!(
                    response.status().is_success(),
                    "LFS 上传失败 ({})",
                    response.status()
                );
                if let Ok(value) = response.json::<Value>() {
                    checked(value)?;
                }
                shared.lock().map_err(|_| anyhow::anyhow!("进度锁不可用"))?(0)?;
            } else {
                // Already stored on the server. Do not charge the transfer rate limiter.
                progress(0)?;
            }
            lfs_action(remote, size, &oid)
        } else {
            let mut bytes = Vec::with_capacity(size as usize);
            file.take(size + 1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() as u64 == size, "上传时源文件已改变");
            progress(size)?;
            normal_action(remote, &bytes)
        };
        let _guard = WRITES.lock().map_err(|_| anyhow::anyhow!("提交锁不可用"))?;
        self.commit(repo, "Upload via ModelScope Manager", &[action])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_and_commit() {
        assert!(use_lfs("model", "a.PT", 3));
        assert!(!use_lfs("model", "a.jpg", 65_536));
        assert!(use_lfs("model", "a", 65_537));
        assert!(use_lfs("dataset", "a.jpg", 1));
        let action = normal_action("a", b"123");
        assert_eq!(action["size"], 3);
        assert_eq!(action["content"], "MTIz");
        let action = lfs_action("b", 19, "oid");
        assert_eq!(action["content"], "");
        assert_eq!(action["sha256"], "oid");
    }

    #[test]
    fn lfs_batch_contract() {
        assert!(
            upload_href(&json!({"objects":[]}), "a", 1)
                .unwrap()
                .is_none()
        );
        assert!(upload_href(&json!({"objects":[{"oid":"b"}]}), "a", 1).is_err());
        let mut reply = json!({"objects":[{"oid":"a","size":1,"actions":{"upload":{"href":"https://storage.test/obj"}}}]});
        assert_eq!(
            upload_href(&reply, "a", 1).unwrap(),
            Some("https://storage.test/obj")
        );
        reply["objects"][0]["actions"]["upload"]["href"] = "http://storage.test".into();
        assert!(upload_href(&reply, "a", 1).is_err());
    }
}
