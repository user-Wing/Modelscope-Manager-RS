use super::{Conflict, Direction, Job, Phase, Queue, aria::Aria};
use anyhow::{Context, Result, bail, ensure};
use modelscope_client::Repo;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

#[cfg(windows)]
pub(super) fn protect_url(bytes: &[u8], decrypt: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into()?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI 分配的结果由 LocalFree 释放，原始输入只读且仅在调用期间使用。
    unsafe {
        let ok = if decrypt {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

#[cfg(target_os = "linux")]
pub(super) fn protect_url(bytes: &[u8], decrypt: bool) -> Result<Vec<u8>> {
    super::linux_secret(bytes, decrypt, b"import-url")
}

fn verify(q: &Queue, job: &Job, path: &Path) -> Result<bool> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if job.total > 0 && job.total != len {
        return Ok(false);
    }
    if job.sha256.is_empty() {
        return Ok(true);
    }
    let mut digest = Sha256::new();
    let mut buf = vec![0; 1024 * 1024];
    let mut done = 0;
    loop {
        q.wait(job.id)?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
        done += n as u64;
        q.progress(job.id, Phase::Verify, done, len, 0);
    }
    Ok(format!("{:x}", digest.finalize()).eq_ignore_ascii_case(&job.sha256))
}

pub(super) fn run(q: &Queue, job: &Job) -> Result<()> {
    q.wait(job.id)?;
    let repo = Repo::new(&job.repo_id, &job.repo_type);
    let client = (q.0.client)(&job.account)?;
    if job.direction != Direction::Upload {
        let dir = job.local.parent().context("下载目录无效")?;
        fs::create_dir_all(dir)?;
        if job.local.is_file() && job.direction == Direction::Download {
            match job.conflict {
                Conflict::Skip => return Ok(()),
                Conflict::Resume if !job.sha256.is_empty() && verify(q, job, &job.local)? => {
                    return Ok(());
                }
                _ => {}
            }
        }
        let (url, headers) = if job.direction == Direction::Import {
            (
                String::from_utf8(protect_url(&job.import_source, true)?)?,
                Vec::new(),
            )
        } else {
            let url = client.download_url_at(&repo, &job.remote, &job.revision)?;
            let headers = client.download_headers(&url)?;
            (url, headers)
        };
        // 留住原有目标，直至新文件完整并通过校验。在同一卷内原子替换。
        let partial = dir.join(format!(".msm-{}-{}.part", job.created_at, job.id));
        if let Ok(meta) = partial.symlink_metadata() {
            ensure!(meta.file_type().is_file(), "临时文件路径已被占用");
        }
        Aria::get(q)?.download(q, job, &url, headers, &partial)?;
        q.wait(job.id)?;
        if !verify(q, job, &partial)? {
            fs::remove_file(&partial)?;
            bail!("文件大小或 SHA-256 校验失败");
        }
        if job.conflict == Conflict::Skip && job.local.exists() {
            fs::remove_file(partial)?;
        } else {
            fs::rename(partial, &job.local).context("无法保存下载文件")?;
        }
        if job.direction == Direction::Download {
            return Ok(());
        }
    }

    q.wait(job.id)?;
    let size = job.local.metadata()?.len();
    let id = job.id;
    q.progress(id, Phase::Upload, 0, size, 0);
    let queue = q.clone();
    let mut bytes = 0u64;
    let mut last = Instant::now();
    let mut last_bytes = 0;
    let mut budget = Instant::now();
    let mut speed = 0;
    let result = client.upload_file_resumable(
        &repo,
        &job.local,
        &job.remote,
        Some(&q.0.data),
        move |delta| {
            queue.wait(id)?;
            let limit = queue.0.upload_limit.load(Ordering::Relaxed);
            if limit > 0 && delta > 0 {
                let start = budget.max(Instant::now());
                loop {
                    let current = queue.0.upload_limit.load(Ordering::Relaxed);
                    if current == 0 {
                        break;
                    }
                    let delay = Duration::from_secs_f64(delta as f64 / current as f64);
                    let left = delay.saturating_sub(start.elapsed());
                    if left.is_zero() {
                        break;
                    }
                    thread::sleep(left.min(Duration::from_millis(100)));
                    queue.wait(id)?;
                }
                budget = Instant::now();
            }
            bytes = bytes.saturating_add(delta).min(size);
            if last.elapsed() >= Duration::from_millis(250) {
                speed = ((bytes - last_bytes) as f64 / last.elapsed().as_secs_f64()) as u64;
                last = Instant::now();
                last_bytes = bytes;
            }
            queue.progress(id, Phase::Upload, bytes, size, speed);
            Ok(())
        },
    );
    if job.direction == Direction::Import {
        let _ = fs::remove_file(&job.local);
    }
    result
}
