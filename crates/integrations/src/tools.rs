use anyhow::{Context, Result, ensure};
use modelscope_client::{Client, FileEntry, Repo};
use reqwest::{
    Url,
    blocking::{Client as Http, Response},
    redirect::Policy,
};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};
#[cfg(windows)]
use std::{io::SeekFrom, os::windows::process::CommandExt};

#[cfg(windows)]
pub(crate) const SEVEN: &str = "7zip-zstd/7z.exe";
#[cfg(not(windows))]
pub(crate) const SEVEN: &str = "7zip/7zz";
const FFMPEG: &str = if cfg!(windows) {
    "ffmpeg.exe"
} else {
    "ffmpeg"
};

pub fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}

/// Use the same FFmpeg for AVIF previews and conversion, regardless of the working directory.
pub fn find_ffmpeg(tools: &Path) -> Option<PathBuf> {
    let paths = env::var_os("PATH").unwrap_or_default();
    let dirs = std::iter::once(tools.join("ffmpeg"))
        .chain(env::split_paths(&paths).filter(|p| p.is_absolute()));
    #[cfg(unix)]
    let dirs = dirs
        .chain(env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/bin")))
        .chain(["/usr/local/bin", "/usr/bin", "/bin", "/snap/bin"].map(PathBuf::from));
    dirs.map(|dir| dir.join(FFMPEG))
        .find(|path| is_executable(path))
}

pub(crate) fn hidden(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

/// Send account headers only to the SDK's original URL, never to storage redirects.
pub(crate) struct RemoteFile {
    http: Http,
    pub url: String,
    headers: Vec<(String, String)>,
}

impl RemoteFile {
    pub fn new(client: &Client, repo: &Repo, path: &str) -> Result<Self> {
        let url = client.download_url(repo, path)?;
        let headers = client.download_headers(&url)?;
        let http = Http::builder()
            .user_agent(concat!("ModelScope-Manager/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(7200))
            .build()?;
        Ok(Self { url, http, headers })
    }

    pub fn get(&self, range: Option<&str>) -> Result<Response> {
        let mut url = Url::parse(&self.url)?;
        for hop in 0..=5 {
            let mut request = self.http.get(url.clone());
            if hop == 0 {
                for (name, value) in &self.headers {
                    request = request.header(name, value);
                }
            }
            if let Some(range) = range {
                request = request.header("Range", range);
            }
            let response = request.send().map_err(|e| e.without_url())?;
            if !response.status().is_redirection() {
                return response
                    .error_for_status()
                    .map_err(|e| e.without_url().into());
            }
            url = url.join(
                response
                    .headers()
                    .get("location")
                    .context("Missing redirect")?
                    .to_str()?,
            )?;
            ensure!(
                url.scheme() == "https" && url.username().is_empty() && url.password().is_none(),
                "Unsafe redirect"
            );
        }
        anyhow::bail!("Too many storage redirects")
    }
}

pub fn play(player: &Path, client: &Client, repo: &Repo, path: &str, size: u64) -> Result<()> {
    ensure!(is_executable(player), "请选择有效的播放器程序");
    let url = start_media_proxy(client, repo, path, size)?;
    let mut cmd = Command::new(player);
    #[cfg(windows)]
    if player
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("VS-Player.exe"))
        && let Some(dir) = player.parent()
    {
        // Single-file VS-Player unpacks beside its launcher and loads shared FFmpeg
        // from PATH. Only the child process inherits this extra directory.
        let dir = std::path::absolute(dir)?;
        cmd.current_dir(&dir);
        if let Some(tools) = dir.parent()
            && let ffmpeg = tools.join("ffmpeg")
            && ffmpeg.join("ffmpeg.exe").is_file()
        {
            let paths = env::var_os("PATH").unwrap_or_default();
            cmd.env(
                "PATH",
                env::join_paths(std::iter::once(ffmpeg).chain(env::split_paths(&paths)))?,
            );
        }
    }
    let child = cmd.arg(&url).spawn()?;
    #[cfg(unix)]
    thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    #[cfg(windows)]
    drop(child);
    Ok(())
}

fn media_mime(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "ts" | "m2ts" | "mts" => "video/mp2t",
        "flv" => "video/x-flv",
        "wmv" => "video/x-ms-wmv",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "aac" => "audio/aac",
        "m4a" => "audio/mp4",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        _ => "application/octet-stream",
    }
}

fn parse_range_header(value: &str, size: u64) -> std::result::Result<Option<(u64, u64)>, ()> {
    let value = value.trim();
    let Some(spec) = value.strip_prefix("bytes=") else {
        return Ok(None);
    };
    if spec.contains(',') {
        // Multiple ranges are not needed by media players; serve the full file.
        return Ok(None);
    }
    let Some((start, end)) = spec.split_once('-') else {
        return Err(());
    };
    if size == 0 {
        return Err(());
    }
    if start.is_empty() {
        let suffix: u64 = end.parse().map_err(|_| ())?;
        if suffix == 0 {
            return Err(());
        }
        let start = size.saturating_sub(suffix);
        return Ok(Some((start, size - 1)));
    }
    let start: u64 = start.parse().map_err(|_| ())?;
    if start >= size {
        return Err(());
    }
    let end = if end.is_empty() {
        size - 1
    } else {
        end.parse::<u64>().map_err(|_| ())?.min(size - 1)
    };
    if end < start {
        return Err(());
    }
    Ok(Some((start, end)))
}

/// Serve one file behind an unpredictable loopback URL. The player never receives credentials.
pub fn start_media_proxy(client: &Client, repo: &Repo, path: &str, size: u64) -> Result<String> {
    start_proxy(client, repo, path, size, false)
}

pub fn start_download_proxy(client: &Client, repo: &Repo, path: &str, size: u64) -> Result<String> {
    start_proxy(client, repo, path, size, true)
}

fn start_proxy(
    client: &Client,
    repo: &Repo,
    path: &str,
    size: u64,
    download: bool,
) -> Result<String> {
    use std::sync::Arc;
    let file = Arc::new(RemoteFile::new(client, repo, path)?);
    let mime = media_mime(path);
    let server = tiny_http::Server::http("127.0.0.1:0")
        .map_err(|e| anyhow::anyhow!("无法启动本地媒体代理：{e}"))?;
    let host = server
        .server_addr()
        .to_ip()
        .context("媒体代理端口无效")?
        .to_string();
    let prefix = format!("/media/{}", uuid::Uuid::new_v4().simple());
    let url = format!("http://{host}{prefix}");
    let disposition = download.then(|| {
        let name = path.rsplit('/').next().unwrap_or(path);
        let encoded =
            percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC);
        format!("attachment; filename*=UTF-8''{encoded}")
    });
    thread::Builder::new()
        .name("modelscope-media".into())
        .spawn(move || {
            loop {
                let request = match server.recv_timeout(Duration::from_secs(300)) {
                    Ok(Some(req)) => req,
                    Ok(None) if Arc::strong_count(&file) > 1 => continue,
                    _ => break,
                };
                if request.url() != prefix
                    || !request
                        .headers()
                        .iter()
                        .any(|h| h.field.equiv("Host") && h.value.as_str() == host)
                {
                    let _ = request.respond(tiny_http::Response::empty(404));
                    continue;
                }
                if !matches!(request.method().as_str(), "GET" | "HEAD") {
                    let _ = request.respond(tiny_http::Response::empty(405));
                    continue;
                }
                if Arc::strong_count(&file) > 12 {
                    let _ = request.respond(tiny_http::Response::empty(503));
                    continue;
                }
                let file = file.clone();
                let disposition = disposition.clone();
                thread::spawn(move || {
                    let _ = serve_media_request(request, &file, size, mime, disposition.as_deref());
                });
            }
        })
        .context("无法启动媒体代理线程")?;
    Ok(url)
}

fn serve_media_request(
    request: tiny_http::Request,
    file: &RemoteFile,
    size: u64,
    mime: &str,
    disposition: Option<&str>,
) -> io::Result<()> {
    use tiny_http::{Header, Response as LocalResponse, StatusCode};
    let hdr =
        |name: &str, value: &str| Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap();
    let mut headers = vec![
        hdr("Content-Type", mime),
        hdr("Accept-Ranges", "bytes"),
        hdr("Cache-Control", "no-store"),
        hdr("X-Content-Type-Options", "nosniff"),
        hdr("Access-Control-Allow-Origin", "*"),
        hdr("Access-Control-Expose-Headers", "Content-Range"),
    ];
    if let Some(value) = disposition {
        headers.push(hdr("Content-Disposition", value));
    }
    let range = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Range"))
        .map_or(Ok(None), |h| parse_range_header(h.value.as_str(), size));
    let (status, start, len, range_header) = match range {
        Err(()) => {
            headers.push(hdr("Content-Range", &format!("bytes */{size}")));
            return request.respond(LocalResponse::new(
                StatusCode(416),
                headers,
                io::empty(),
                Some(0),
                None,
            ));
        }
        Ok(Some((start, end))) => {
            headers.push(hdr("Content-Range", &format!("bytes {start}-{end}/{size}")));
            (
                206,
                start,
                end - start + 1,
                Some(format!("bytes={start}-{end}")),
            )
        }
        Ok(None) => (200, 0, size, None),
    };
    if request.method() == &tiny_http::Method::Head || size == 0 {
        return request.respond(
            LocalResponse::new(
                StatusCode(status),
                headers,
                io::empty(),
                Some(len as usize),
                None,
            )
            .with_chunked_threshold(usize::MAX),
        );
    }
    let Ok(mut upstream) = file.get(range_header.as_deref()) else {
        return request.respond(LocalResponse::empty(502));
    };
    // The CDN can reply with either a 206, a 200 slice, or a full 200 response.
    let sliced = upstream.status().as_u16() == 206 || upstream.content_length() == Some(len);
    if upstream
        .content_length()
        .is_some_and(|n| n != if sliced { len } else { size })
    {
        return request.respond(LocalResponse::empty(502));
    }
    if !sliced
        && start != 0
        && io::copy(&mut upstream.by_ref().take(start), &mut io::sink())? != start
    {
        return request.respond(LocalResponse::empty(502));
    }
    request.respond(
        LocalResponse::new(
            StatusCode(status),
            headers,
            upstream.take(len),
            Some(len as usize),
            None,
        )
        .with_chunked_threshold(usize::MAX),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plugin {
    #[cfg(windows)]
    VsPlayer,
    Ffmpeg,
    #[cfg(windows)]
    Rclone,
    #[cfg(windows)]
    WinFsp,
}

#[cfg(windows)]
const PLAYER: &str = "VS-GUI/VS-Player.exe";

struct Package {
    path: String,
    size: u64,
    sha256: String,
    name: &'static str,
}

fn ffmpeg_date(path: &str, linux: bool) -> Option<u32> {
    let name = path.strip_prefix("ffmpeg/")?.to_ascii_lowercase();
    let stem = if linux {
        if name.contains("shared")
            || !(name.contains("linux64")
                || name.contains("linux-x64")
                || name.contains("linux-x86_64"))
        {
            return None;
        }
        name.strip_suffix(".tar.xz")?
    } else {
        if name.contains("linux") || name.contains("arm64") || name.contains("macos") {
            return None;
        }
        name.strip_suffix(".7z")
            .or_else(|| name.strip_suffix(".zip"))?
    };
    if !stem.starts_with("ffmpeg") || stem.contains(['/', '\\', ':']) {
        return None;
    }
    stem.split(|c: char| !c.is_ascii_digit())
        .filter(|s| s.len() == 8)
        .filter_map(|s| s.parse::<u32>().ok())
        .filter(|date| {
            let (year, month, day) = (date / 10000, date / 100 % 100, date % 100);
            let days = match month {
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                4 | 6 | 9 | 11 => 30,
                2 if year.is_multiple_of(4)
                    && (!year.is_multiple_of(100) || year.is_multiple_of(400)) =>
                {
                    29
                }
                2 => 28,
                _ => 0,
            };
            year >= 2000 && (1..=days).contains(&day)
        })
        .max()
}

impl Plugin {
    fn package(self, entries: &[FileEntry]) -> Result<Package> {
        let (entry, name) = match self {
            #[cfg(windows)]
            Self::VsPlayer => (
                entries
                    .iter()
                    .find(|file| !file.is_dir && file.path == PLAYER)
                    .context("VS-GUI/VS-Player.exe not found")?,
                "VS-Player.exe",
            ),
            Self::Ffmpeg => (
                entries
                    .iter()
                    .filter(|file| !file.is_dir)
                    .filter_map(|file| {
                        Some((ffmpeg_date(&file.path, cfg!(target_os = "linux"))?, file))
                    })
                    .max_by_key(|(date, file)| {
                        (
                            *date,
                            file.path.to_lowercase().contains("shared"),
                            &file.path,
                        )
                    })
                    .context("No dated FFmpeg archive found")?
                    .1,
                FFMPEG,
            ),
            #[cfg(windows)]
            Self::Rclone => {
                return Ok(Package {
                    path: "rclone/rclone.7z".into(),
                    size: 20_144_750,
                    sha256: "6e44994065454e8aca1b92f5654a7d372028dffe2295a8e35c726d7248af610f"
                        .into(),
                    name: "rclone.exe",
                });
            }
            #[cfg(windows)]
            Self::WinFsp => {
                return Ok(Package {
                    path: "winfsp/winfsp2025.msi".into(),
                    size: 2_191_360,
                    sha256: "073a70e00f77423e34bed98b86e600def93393ba5822204fac57a29324db9f7a"
                        .into(),
                    name: "winfsp-x64.dll",
                });
            }
        };
        ensure!(
            entry.size > 0
                && entry.sha256.len() == 64
                && entry.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "Missing size or SHA-256 for {}",
            entry.path
        );
        Ok(Package {
            path: entry.path.clone(),
            size: entry.size,
            sha256: entry.sha256.to_ascii_lowercase(),
            name,
        })
    }
}

fn find_binary(dir: &Path, name: &str) -> Option<PathBuf> {
    let candidate = dir.join(name);
    if candidate.is_file() {
        return Some(candidate);
    }
    for entry in fs::read_dir(dir).ok()?.flatten() {
        if entry.file_type().ok()?.is_dir()
            && let Some(binary) = find_binary(&entry.path(), name)
        {
            return Some(binary);
        }
    }
    None
}

fn verify(package: &Package, file: &mut fs::File) -> Result<()> {
    ensure!(
        file.metadata()?.len() == package.size,
        "Plugin file size mismatch"
    );
    file.rewind()?;
    let mut hash = Sha256::new();
    io::copy(file, &mut hash)?;
    ensure!(
        format!("{:x}", hash.finalize()) == package.sha256,
        "Plugin SHA-256 mismatch"
    );
    Ok(())
}

fn download(repo: &Repo, pkg: &Package, path: &Path) -> Result<()> {
    let mut file = fs::File::options()
        .create_new(true)
        .read(true)
        .write(true)
        .open(path)?;
    let response = RemoteFile::new(&Client::public(), repo, &pkg.path)?.get(None)?;
    io::copy(&mut response.take(pkg.size.saturating_add(1)), &mut file)?;
    verify(pkg, &mut file)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(windows)]
fn check_x64(path: &Path) -> Result<()> {
    let mut file = fs::File::open(path)?;
    let mut dos = [0; 64];
    file.read_exact(&mut dos)?;
    ensure!(&dos[..2] == b"MZ", "Invalid Windows executable");
    let offset = u32::from_le_bytes(dos[60..].try_into().unwrap());
    file.seek(SeekFrom::Start(offset as u64))?;
    let mut pe = [0; 6];
    file.read_exact(&mut pe)?;
    ensure!(
        &pe == b"PE\0\0\x64\x86",
        "Expected a Windows x64 executable"
    );
    Ok(())
}

#[cfg(windows)]
fn install_player(path: &Path, tools: &Path) -> Result<PathBuf> {
    check_x64(path)?;
    let dir = tools.join("vs-player");
    fs::create_dir_all(&dir)?;
    let dest = dir.join("VS-Player.exe");
    // A same-volume rename replaces only the launcher and preserves player.ini,
    // user themes and every other installed player.
    fs::rename(path, &dest).context("Close VS-Player before replacing it")?;
    Ok(dest)
}

#[cfg(any(target_os = "linux", test))]
fn extract_linux_ffmpeg(seven: &Path, archive: &Path, staging: &Path) -> Result<()> {
    // Stream xz into the tar reader. A full intermediate tar costs over 500 MiB.
    let mut xz = hidden(seven)
        .args(["x", "-txz", "-so"])
        .arg(archive)
        .stdout(Stdio::piped())
        .spawn()?;
    let status = hidden(seven)
        .args([
            "e",
            "-ttar",
            "-si",
            "-y",
            "-ir!ffmpeg",
            "-ir!ffprobe",
            "-ir!LICENSE.txt",
        ])
        .stdin(xz.stdout.take().unwrap())
        .current_dir(staging)
        .status();
    let complete = xz.wait()?.success();
    ensure!(
        status?.success() && complete,
        "FFmpeg archive extraction failed"
    );
    for tool in ["ffmpeg", "ffprobe"] {
        let path = staging.join(tool);
        ensure!(path.symlink_metadata()?.is_file(), "Invalid FFmpeg file");
        let mut header = [0; 20];
        fs::File::open(&path)?.read_exact(&mut header)?;
        ensure!(
            header.starts_with(b"\x7fELF\x02\x01") && header[18..20] == [0x3e, 0],
            "Expected a Linux x86-64 executable"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

pub fn install_plugin(app_dir: &Path, plugin: Plugin) -> Result<PathBuf> {
    let tools = app_dir.join("embedded-tools");
    #[cfg(target_os = "linux")]
    if let Some(existing) = find_ffmpeg(&tools) {
        return Ok(existing);
    }
    fs::create_dir_all(&tools)?;
    let temp = tempfile::tempdir_in(&tools)?;
    let repo = Repo::new("ARXChem/Software-List", "dataset");
    let entries = match plugin {
        #[cfg(windows)]
        Plugin::Rclone | Plugin::WinFsp => vec![],
        _ => Client::public().list_files(&repo)?,
    };
    let pkg = plugin.package(&entries)?;
    let path = temp.path().join(Path::new(&pkg.path).file_name().unwrap());
    download(&repo, &pkg, &path)?;
    #[cfg(windows)]
    if plugin == Plugin::VsPlayer {
        return install_player(&path, &tools);
    }
    #[cfg(windows)]
    if plugin == Plugin::WinFsp {
        let status = Command::new("msiexec.exe")
            .arg("/i")
            .arg(&path)
            .arg("/norestart")
            .status()?;
        ensure!(
            matches!(status.code(), Some(0 | 3010)),
            "WinFsp installation cancelled or failed"
        );
        return ["ProgramFiles(x86)", "ProgramFiles"]
            .into_iter()
            .filter_map(std::env::var_os)
            .find_map(|root| find_binary(&PathBuf::from(root).join("WinFsp/bin"), pkg.name))
            .context("WinFsp runtime missing. Restart Windows and try again.");
    }
    let staging = temp.path().join("unpacked");
    fs::create_dir(&staging)?;
    #[cfg(target_os = "linux")]
    extract_linux_ffmpeg(&tools.join(SEVEN), &path, &staging)?;
    #[cfg(windows)]
    let status = hidden(&tools.join(SEVEN))
        .arg("x")
        .arg(path.canonicalize()?)
        .arg("-y")
        .current_dir(&staging)
        .status()?;
    #[cfg(windows)]
    ensure!(status.success(), "Plugin archive extraction failed");
    let exe = find_binary(&staging, pkg.name).context("Plugin executable missing")?;
    #[cfg(windows)]
    check_x64(&exe)?;
    #[cfg(windows)]
    if plugin == Plugin::Rclone {
        ensure!(
            hidden(&exe).arg("version").status()?.success(),
            "Plugin failed its version check"
        );
    }
    let dest = tools.join(format!("{plugin:?}").to_ascii_lowercase());
    let backup = if plugin == Plugin::Ffmpeg {
        tools.join(format!(
            "ffmpeg-previous-{}",
            temp.path().file_name().unwrap().to_string_lossy()
        ))
    } else {
        temp.path().join("previous")
    };
    if dest.exists() {
        fs::rename(&dest, &backup)?;
    }
    if let Err(e) = fs::rename(exe.parent().unwrap(), &dest) {
        if backup.exists() && fs::rename(&backup, &dest).is_err() {
            if backup.starts_with(temp.path()) {
                let _ = temp.keep();
            }
            anyhow::bail!("Install failed. Previous files are in {}", backup.display());
        }
        return Err(e.into());
    }
    Ok(dest.join(exe.file_name().unwrap()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[cfg(windows)]
    #[test]
    #[ignore = "requires ModelScope connectivity, public data only"]
    fn public_plugin_archive_range() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let repo = Repo::new("ARXChem/Software-List", "dataset");
        let files = Client::public().list_files(&repo)?;
        let package = Plugin::Ffmpeg.package(&files)?;
        let entries =
            crate::archive_entries(&root, &Client::public(), &repo, &package.path, package.size)?;
        assert!(entries.iter().any(|entry| entry.path.ends_with(FFMPEG)));
        Ok(())
    }

    #[test]
    fn media_head_and_ranges_do_not_require_an_upstream_body() -> Result<()> {
        let repo = Repo::new("u/r", "dataset");
        let url = start_download_proxy(&Client::public(), &repo, "test/甲.mp4", 100000)?;
        let http = Http::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()?;
        let head = http.head(&url).send()?;
        assert_eq!(head.headers()["content-length"], "100000");
        assert!(
            head.headers()["content-disposition"]
                .to_str()?
                .contains("%E7%94%B2")
        );
        let suffix = http.head(&url).header("Range", "bytes=-65536").send()?;
        assert_eq!(suffix.status(), 206);
        assert_eq!(
            suffix.headers()["content-range"],
            "bytes 34464-99999/100000"
        );
        assert_eq!(suffix.headers()["content-length"], "65536");
        assert_eq!(
            http.get(&url)
                .header("Range", "bytes=100000-")
                .send()?
                .status(),
            416
        );
        assert_eq!(http.head(format!("{url}extra")).send()?.status(), 404);
        Ok(())
    }

    fn entry(path: &str) -> FileEntry {
        FileEntry {
            path: path.into(),
            size: 128,
            sha256: "A".repeat(64),
            ..Default::default()
        }
    }

    #[test]
    fn linux_catalog_requires_the_right_architecture_and_archive() {
        let valid = "ffmpeg/ffmpeg-master-20261225-linux64-gpl.tar.xz";
        assert_eq!(ffmpeg_date(valid, true), Some(20261225));
        assert_eq!(ffmpeg_date(valid, false), None);
        for name in [
            "ffmpeg/ffmpeg-20261231-shared.7z",
            "ffmpeg/ffmpeg-20261231-linuxarm64-gpl.tar.xz",
            "ffmpeg/ffmpeg-20261231-linux64-gpl-shared.tar.xz",
            "ffmpeg/ffmpeg-20261231-linux64-gpl.tar.xz.sha256",
            "ffmpeg/ffmpeg-20260229-linux64-gpl.tar.xz",
            "ffmpeg/ffmpeg-20261231-linux64/../file.tar.xz",
        ] {
            assert_eq!(ffmpeg_date(name, true), None);
        }
        #[cfg(target_os = "linux")]
        {
            let mut files = [entry(valid), entry("ffmpeg/ffmpeg-20261231-shared.7z")];
            assert_eq!(Plugin::Ffmpeg.package(&files).unwrap().path, valid);
            files[0].sha256.clear();
            assert!(Plugin::Ffmpeg.package(&files).is_err());
        }
    }

    #[test]
    fn portable_ffmpeg_is_found_before_path() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let tools = tmp.path().join("embedded-tools");
        fs::create_dir_all(tools.join("ffmpeg"))?;
        let executable = tools.join("ffmpeg").join(FFMPEG);
        fs::write(&executable, b"fixture")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(find_ffmpeg(&tools).as_ref(), Some(&executable));
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))?;
        }
        assert_eq!(find_ffmpeg(&tools).as_ref(), Some(&executable));
        #[cfg(target_os = "linux")]
        assert_eq!(install_plugin(tmp.path(), Plugin::Ffmpeg)?, executable);
        Ok(())
    }

    #[test]
    #[ignore = "requires a local Linux FFmpeg tar.xz specified by FFMPEG_LINUX_ARCHIVE"]
    fn unpack_linux_package_without_running_it() -> Result<()> {
        let archive = env::var_os("FFMPEG_LINUX_ARCHIVE").context("FFMPEG_LINUX_ARCHIVE")?;
        let staging = tempfile::tempdir()?;
        let seven = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../embedded-tools")
            .join(SEVEN);
        extract_linux_ffmpeg(&seven, Path::new(&archive), staging.path())?;
        assert!(staging.path().join("LICENSE.txt").is_file());
        assert!(!staging.path().join("ffplay").exists());
        Ok(())
    }

    #[test]
    #[ignore = "read-only public Linux FFmpeg catalog and archive, no execution"]
    fn public_linux_ffmpeg_metadata_and_download() -> Result<()> {
        let repo = Repo::new("ARXChem/Software-List", "dataset");
        let files = Client::public().list_files(&repo)?;
        let (_, file) = files
            .iter()
            .filter(|f| !f.is_dir)
            .filter_map(|f| Some((ffmpeg_date(&f.path, true)?, f)))
            .max_by_key(|(date, _)| *date)
            .context("No Linux FFmpeg archive in catalog")?;
        let root = tempfile::tempdir()?;
        let archive = root.path().join("ffmpeg.tar.xz");
        let package = Package {
            path: file.path.clone(),
            size: file.size,
            sha256: file.sha256.to_ascii_lowercase(),
            name: "ffmpeg",
        };
        ensure!(
            package.size > 0 && package.sha256.len() == 64,
            "Missing archive metadata"
        );
        download(&repo, &package, &archive)?;
        let staging = root.path().join("bin");
        fs::create_dir(&staging)?;
        let seven = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../embedded-tools")
            .join(SEVEN);
        extract_linux_ffmpeg(&seven, &archive, &staging)?;
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn catalog_prefers_latest_valid_date_not_name_or_first_result() -> Result<()> {
        let mut files = vec![
            entry("ffmpeg/ffmpeg-zzz-20260228.7z"),
            entry("ffmpeg/ffmpeg-full-20261115.7z"),
            entry("ffmpeg/ffmpeg-full-20260229.7z"),
            entry("ffmpeg/ffmpeg-full-20270230.7z"),
            entry("ffmpeg/test/ffmpeg-new-20271212.7z"),
            entry("ffmpeg/ffmpeg-new-20271212.7z.sha256"),
            entry("ffmpegfreeui/ffmpeg-new-20271212.zip"),
            entry("VS-GUI/1.2.6.7z"),
            entry(PLAYER),
            entry("ffmpeg/ffmpeg-master-20261225-linux64-gpl.tar.xz"),
            entry("ffmpeg/ffmpeg-master-20261225-linux64-gpl.7z"),
            entry("ffmpeg/ffmpeg-master-20261225-linux-x64.zip"),
        ];
        assert_eq!(Plugin::VsPlayer.package(&files)?.path, PLAYER);
        assert_eq!(Plugin::Ffmpeg.package(&files)?.path, files[1].path);
        assert_eq!(
            ffmpeg_date("ffmpeg/ffmpeg-20240229.7z", false),
            Some(20240229)
        );
        files[1].sha256.clear();
        assert!(Plugin::Ffmpeg.package(&files).is_err());
        files[8].size = 0;
        assert!(Plugin::VsPlayer.package(&files).is_err());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn single_file_update_preserves_preferences_and_other_tools() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let player_dir = folder.path().join("vs-player");
        fs::create_dir(&player_dir)?;
        fs::write(player_dir.join("player.ini"), b"settings")?;
        fs::write(folder.path().join("other.exe"), b"other")?;
        let dest = player_dir.join("VS-Player.exe");
        fs::write(&dest, b"old")?;
        let file = folder.path().join("staging.exe");
        fs::write(&file, b"not an executable")?;
        assert!(install_player(&file, folder.path()).is_err());
        assert_eq!(fs::read(&dest)?, b"old");
        let mut pe = vec![0u8; 70];
        pe[..2].copy_from_slice(b"MZ");
        pe[60] = 64;
        pe[64..].copy_from_slice(b"PE\0\0\x64\x86");
        fs::write(&file, &pe)?;
        assert_eq!(install_player(&file, folder.path())?, dest);
        assert_eq!(fs::read(dest)?, pe);
        assert_eq!(fs::read(player_dir.join("player.ini"))?, b"settings");
        assert_eq!(fs::read(folder.path().join("other.exe"))?, b"other");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "downloads two public packages to a temporary directory, never launches either program"]
    fn verify_public_player_and_ffmpeg_without_running_them() -> Result<()> {
        let app = tempfile::tempdir()?;
        let tools = app.path().join("embedded-tools");
        let seven = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../embedded-tools/7zip-zstd");
        fs::create_dir_all(tools.join("7zip-zstd"))?;
        for name in ["7z.exe", "7z.dll"] {
            fs::copy(seven.join(name), tools.join("7zip-zstd").join(name))?;
        }
        let player = install_plugin(app.path(), Plugin::VsPlayer)?;
        assert_eq!(player, tools.join("vs-player/VS-Player.exe"));
        fs::create_dir(tools.join("ffmpeg"))?;
        fs::write(tools.join("ffmpeg/ffmpeg.exe"), b"previous")?;
        let ffmpeg = install_plugin(app.path(), Plugin::Ffmpeg)?;
        assert_eq!(ffmpeg, tools.join("ffmpeg/ffmpeg.exe"));
        let backup = fs::read_dir(&tools)?
            .flatten()
            .find(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("ffmpeg-previous-")
            })
            .context("Previous FFmpeg directory was not backed up")?;
        assert_eq!(fs::read(backup.path().join("ffmpeg.exe"))?, b"previous");
        let shared = fs::read_dir(ffmpeg.parent().unwrap())?
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("avcodec-"));
        assert!(
            shared,
            "The current FFmpeg archive lacks shared avcodec DLLs"
        );
        Ok(())
    }

    #[test]
    fn reject_modified_plugin() -> Result<()> {
        let pkg = Package {
            path: String::new(),
            size: 3,
            name: "",
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        let mut file = tempfile::tempfile()?;
        assert!(verify(&pkg, &mut file).is_err());
        file.write_all(b"abc")?;
        verify(&pkg, &mut file)?;
        file.rewind()?;
        file.write_all(b"def")?;
        assert!(verify(&pkg, &mut file).is_err());
        Ok(())
    }
}
