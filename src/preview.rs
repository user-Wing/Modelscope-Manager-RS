use anyhow::{Context, Result, bail, ensure};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use modelscope_client::{Client, FileEntry, Repo};
use reqwest::{Url, blocking::Client as Http, header::LOCATION, redirect::Policy};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

const MIB: u64 = 1024 * 1024;

pub fn playable(entry: &FileEntry) -> bool {
    !entry.is_dir
        && (crate::data::file_type(entry) == "video"
            || manager_transfers::is_image_path(Path::new(&entry.path)))
}

pub fn thumbnail(data: &Path, client: &Client, repo: &Repo, entry: &FileEntry) -> Result<PathBuf> {
    render(data, client, repo, entry, 256, 12 * MIB)
}

pub fn preview(data: &Path, client: &Client, repo: &Repo, entry: &FileEntry) -> Result<PathBuf> {
    render(data, client, repo, entry, 2560, 48 * MIB)
}

fn cache_key(url: &str, headers: &[(String, String)], entry: &FileEntry, edge: u32) -> String {
    // Namespace cached private images by the account credential without storing it.
    let mut key = Sha256::new();
    key.update(url);
    for (_, value) in headers {
        key.update(value);
    }
    key.update(&entry.sha256);
    key.update(&entry.blob_id);
    key.update(&entry.last_modified);
    key.update(entry.size.to_le_bytes());
    key.update(edge.to_le_bytes());
    format!("{:x}.png", key.finalize())
}

fn render(
    data: &Path,
    client: &Client,
    repo: &Repo,
    entry: &FileEntry,
    edge: u32,
    limit: u64,
) -> Result<PathBuf> {
    ensure!(
        !entry.is_dir && entry.size <= limit,
        "图片预览上限为 {} MiB",
        limit / MIB
    );
    let url = client.download_url(repo, &entry.path)?;
    let headers = client.download_headers(&url)?;
    let cache = data.join("previews");
    let target = cache.join(cache_key(&url, &headers, entry, edge));
    if target.is_file() && (!entry.sha256.is_empty() || !entry.blob_id.is_empty()) {
        return Ok(target);
    }
    let bytes = fetch(Url::parse(&url)?, headers, limit)?;
    if !entry.sha256.is_empty() {
        ensure!(
            format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(&entry.sha256),
            "图片校验失败，请刷新仓库"
        );
    }
    fs::create_dir_all(&cache)?;
    let img = if matches!(bytes.get(4..12), Some(b"ftypavif" | b"ftypavis")) {
        decode_avif(data, &bytes, edge)?
    } else {
        decode(&bytes)?
    };
    let img = if img.width().max(img.height()) > edge {
        img.thumbnail(edge, edge)
    } else {
        img
    };
    let mut temp = tempfile::NamedTempFile::new_in(&cache)?;
    img.write_to(&mut temp, ImageFormat::Png)?;
    temp.persist(&target)?;
    Ok(target)
}

fn fetch(mut url: Url, headers: Vec<(String, String)>, limit: u64) -> Result<Vec<u8>> {
    static HTTP: std::sync::OnceLock<Http> = std::sync::OnceLock::new();
    let http = if let Some(http) = HTTP.get() {
        http
    } else {
        let client = Http::builder()
            .user_agent(concat!("ModelScope-Manager/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(45))
            .build()?;
        HTTP.get_or_init(|| client)
    };
    for hop in 0..6 {
        let mut req = http.get(url.clone());
        // Signed object-storage redirects never receive identity headers.
        if hop == 0 {
            for (k, v) in &headers {
                req = req.header(k, v);
            }
        }
        let response = req.send().map_err(|e| e.without_url())?;
        if response.status().is_redirection() {
            url = url.join(
                response
                    .headers()
                    .get(LOCATION)
                    .context("图片重定向缺少地址")?
                    .to_str()?,
            )?;
            continue;
        }
        ensure!(
            response.status().is_success(),
            "无法读取图片 ({})",
            response.status()
        );
        ensure!(
            response.content_length().is_none_or(|n| n <= limit),
            "图片文件过大"
        );
        let mut bytes = Vec::new();
        response.take(limit + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= limit, "图片文件过大");
        return Ok(bytes);
    }
    bail!("图片重定向次数过多")
}

fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(192 * MIB);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    ensure!(decoder.total_bytes() <= 192 * MIB, "图片解码尺寸过大");
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    Ok(img)
}

// FFmpeg only sees local files. No URLs or credentials.
fn decode_avif(data: &Path, bytes: &[u8], edge: u32) -> Result<DynamicImage> {
    let tools = data
        .parent()
        .context("数据目录无效")?
        .join("embedded-tools");
    let ffmpeg =
        manager_integrations::find_ffmpeg(&tools).context("预览 AVIF 请先安装 FFmpeg 插件")?;
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("image.avif");
    let dest = dir.path().join("frame.png");
    fs::write(&source, bytes)?;
    let mut cmd = Command::new(ffmpeg);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let output = cmd
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-max_alloc",
            "201326592",
            "-max_pixels",
            "50331648",
            "-f",
            "mov",
            "-i",
        ])
        .arg(source)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &format!("scale={edge}:{edge}:force_original_aspect_ratio=decrease"),
        ])
        .arg(&dest)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    ensure!(
        output.success() && dest.metadata()?.len() <= 48 * MIB,
        "AVIF 解码失败"
    );
    decode(&fs::read(dest)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_key_is_account_and_size_specific() {
        let entry = FileEntry::default();
        let token = [("Authorization".into(), "token".into())];
        let key = cache_key("https://example.org/a", &token, &entry, 256);
        assert_ne!(key, cache_key("https://example.org/a", &[], &entry, 256));
        assert_ne!(
            key,
            cache_key("https://example.org/a", &token, &entry, 2560)
        );
        assert!(!key.contains("token"));
    }

    #[test]
    fn cache_hit_and_size_rejection_require_no_network() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let client = Client::public();
        let repo = Repo::new("owner/repo", "model");
        let mut entry = FileEntry {
            path: "file.png".into(),
            sha256: "digest".into(),
            ..Default::default()
        };
        let dir = temp.path().join("previews");
        fs::create_dir(&dir)?;
        let path = dir.join(cache_key(
            &client.download_url(&repo, &entry.path)?,
            &[],
            &entry,
            256,
        ));
        DynamicImage::new_rgba8(4, 3).save(&path)?;
        assert_eq!(thumbnail(temp.path(), &client, &repo, &entry)?, path);
        assert_eq!(decode(&fs::read(path)?)?.width(), 4);
        entry.size = 100 * MIB;
        assert!(preview(temp.path(), &client, &repo, &entry).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "read-only public PNG from ModelScope"]
    fn public_preview_smoke() -> Result<()> {
        let client = Client::public();
        let repo = Repo::new("AI-ModelScope/stable-diffusion-xl-base-1.0", "model");
        let entry = client
            .list_files(&repo)?
            .into_iter()
            .find(|e| e.path == "pipeline.png")
            .context("缺少公开测试图片")?;
        let temp = tempfile::tempdir()?;
        let small = thumbnail(temp.path(), &client, &repo, &entry)?;
        let large = preview(temp.path(), &client, &repo, &entry)?;
        assert!(image::image_dimensions(small)?.0 <= 256);
        assert!(image::image_dimensions(large)?.0 <= 2560);
        Ok(())
    }
}
