//! Built-in loopback WebUI. It serves a small dark single-page app that mirrors
//! the desktop explorer, search, transfers, storage and operation pages. Every
//! API call is authorised by a random header token embedded in the page; file
//! bodies are streamed through the same localhost range proxy used for video
//! playback, which lets browser workers download chunks in parallel.
use super::*;
use std::{
    io::{Read, Write},
    thread,
};
use tiny_http::{Header, Request, Response, ResponseBox, Server, StatusCode};

struct State {
    host: String,
    data: PathBuf,
    queue: Queue,
    token: String,
    html: String,
}

const WORKERS: usize = 4;
const MAX_UPLOAD: u64 = 16 * 1024 * 1024 * 1024;

pub struct WebUi {
    pub url: String,
    server: Arc<Server>,
    _state: Arc<State>,
}

impl Drop for WebUi {
    fn drop(&mut self) {
        for _ in 0..WORKERS {
            self.server.unblock();
        }
    }
}

fn hdr(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}

fn json_response(value: serde_json::Value, status: u16) -> ResponseBox {
    Response::from_data(serde_json::to_vec(&value).unwrap_or_default())
        .with_status_code(StatusCode(status))
        .with_header(hdr("Content-Type", "application/json; charset=utf-8"))
        .with_header(hdr("Cache-Control", "no-store"))
        .with_header(hdr("X-Content-Type-Options", "nosniff"))
        .boxed()
}

fn error(status: u16, message: impl Into<String>) -> ResponseBox {
    json_response(
        serde_json::json!({"ok": false, "error": message.into()}),
        status,
    )
}

fn ok(value: serde_json::Value) -> ResponseBox {
    json_response(serde_json::json!({"ok": true, "data": value}), 200)
}

fn client_for(cfg: &Config, mount: &Mount) -> Result<Client> {
    cfg.client(&mount.account)
}

pub fn start(data: PathBuf, queue: Queue, port: u16) -> Result<WebUi> {
    let server = Arc::new(
        Server::http(("127.0.0.1", port))
            .or_else(|_| Server::http("127.0.0.1:0"))
            .map_err(|e| anyhow::anyhow!("无法启动 Web 管理端：{e}"))?,
    );
    let host = server
        .server_addr()
        .to_ip()
        .context("Web 管理端端口无效")?
        .to_string();
    let token = uuid::Uuid::new_v4().simple().to_string();
    let html = include_str!("../assets/webui.html").replace("__MSM_TOKEN__", &token);
    let ui = WebUi {
        url: format!("http://{host}/"),
        server,
        _state: Arc::new(State {
            host,
            data,
            queue,
            token,
            html,
        }),
    };
    for _ in 0..WORKERS {
        let state = Arc::downgrade(&ui._state);
        let server = ui.server.clone();
        thread::Builder::new()
            .name("modelscope-webui".into())
            .spawn(move || {
                for mut request in server.incoming_requests() {
                    let Some(state) = state.upgrade() else { break };
                    let response = handle(&mut request, &state)
                        .unwrap_or_else(|e| error(500, format!("{e:#}")));
                    let _ = request.respond(response);
                }
            })
            .context("无法启动 Web 管理端线程")?;
    }
    Ok(ui)
}

fn handle(request: &mut Request, st: &State) -> Result<ResponseBox> {
    let origin = format!("http://{}", st.host);
    let headers = request.headers();
    if !headers
        .iter()
        .any(|h| h.field.equiv("Host") && h.value.as_str() == st.host)
        || headers
            .iter()
            .any(|h| h.field.equiv("Origin") && h.value.as_str() != origin)
        || !request.url().starts_with('/')
    {
        return Ok(error(403, "仅允许本机管理页面访问"));
    }
    let url = url::Url::parse(&format!("{origin}{}", request.url()))?;
    let path = url.path().to_owned();
    let method = request.method().as_str().to_ascii_uppercase();
    if path == "/" || path == "/index.html" {
        ensure!(method == "GET" || method == "HEAD", "只支持 GET");
        return Ok(Response::from_data(st.html.clone().into_bytes())
            .with_header(hdr("Content-Type", "text/html; charset=utf-8"))
            .with_header(hdr(
                "Content-Security-Policy",
                "frame-ancestors 'none'; base-uri 'none'",
            ))
            .with_header(hdr("Referrer-Policy", "no-referrer"))
            .with_header(hdr("Cache-Control", "no-store"))
            .with_header(hdr("X-Content-Type-Options", "nosniff"))
            .boxed());
    }
    if !path.starts_with("/api/") {
        return Ok(Response::from_string("Not Found")
            .with_status_code(404)
            .boxed());
    }
    let supplied = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("X-MSM-Token"))
        .map(|h| h.value.as_str().to_owned())
        .unwrap_or_default();
    if supplied != st.token {
        return Ok(error(401, "未授权的 WebUI 请求"));
    }
    let params = url.query_pairs().into_owned().collect();
    if method == "GET" && path == "/api/jobs" {
        let jobs: Vec<_> = st.queue.jobs().iter().map(|j| serde_json::json!({
            "id": j.id, "direction": j.direction, "status": j.status, "repo_id": j.repo_id,
            "remote": j.remote, "total": j.total, "completed": j.completed, "error": j.error,
        })).collect();
        return Ok(ok(jobs.into()));
    }
    let cfg = Config::load(&st.data)?;
    match (method.as_str(), path.as_str()) {
        ("GET", "/api/state") => Ok(ok(state_json(&cfg, st))),
        ("GET", "/api/files") => files_json(&cfg, st, &params),
        ("GET", "/api/search") => search_json(&cfg, st, &params),
        ("GET", "/api/download") => download_json(&cfg, st, &params),
        ("GET", "/api/open") => open_download(&cfg, st, &params),
        ("POST", "/api/job") => job_action(&params, st),
        ("POST", "/api/upload") => upload_file(&cfg, st, request, &params),
        ("GET", "/api/analytics") => {
            let a = insight::analyze(&st.data, &cfg)?;
            Ok(ok(serde_json::json!({
                "files": a.files,
                "dirs": a.dirs,
                "size": a.size,
                "lfs_files": a.lfs_files,
                "lfs_size": a.lfs_size,
                "no_hash": a.no_hash,
                "no_date": a.no_date,
                "trash_files": a.trash_files,
                "trash_size": a.trash_size,
                "duplicate_bytes": a.duplicate_bytes,
                "duplicate_files": a.duplicate_files,
                "duplicates": a.duplicates.len(),
                "repos": a.repos.iter().map(|r| serde_json::json!({
                    "label": r.label, "repo": r.repo_label, "kind": r.repo_kind, "id": r.repo_id,
                    "files": r.files, "size": r.size, "lfs_size": r.lfs_size,
                    "no_hash": r.no_hash, "no_date": r.no_date,
                })).collect::<Vec<_>>(),
                "extensions": a.extensions.iter().map(|e| serde_json::json!({
                    "ext": e.ext, "files": e.files, "size": e.size
                })).collect::<Vec<_>>(),
            })))
        }
        ("GET", "/api/operations") => Ok(ok(serde_json::Value::Array(
            insight::list_operations(&st.data, 100)
                .into_iter()
                .map(|op| {
                    serde_json::json!({
                        "id": op.id, "ts": op.ts, "kind": op.kind, "title": op.title,
                        "repo": if op.repo_id.is_empty() { String::new() } else { format!("{} / {}", op.repo_kind, op.repo_id) },
                        "state": op.state,
                    })
                })
                .collect(),
        ))),
        _ => Ok(error(404, "未知的接口")),
    }
}

fn state_json(cfg: &Config, st: &State) -> serde_json::Value {
    let account_label = |id: &str| -> String {
        if id.is_empty() {
            "公共池".into()
        } else {
            cfg.accounts
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.label.clone())
                .unwrap_or_else(|| "已移除账户".into())
        }
    };
    let jobs = st.queue.jobs();
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "platform": PLATFORM,
        "active": cfg.active,
        "download": cfg.settings.download.display().to_string(),
        "mounts": cfg.mounts.iter().map(|m| serde_json::json!({
            "key": m.key(),
            "label": account_label(&m.account),
            "kind": m.repo.kind,
            "id": m.repo.id,
            "root": m.root,
            "writable": !m.public(),
            "visibility": if m.public() { "public" } else { "account" },
            "url": m.url(&m.root, true),
        })).collect::<Vec<_>>(),
        "jobs": jobs.len(),
        "active_jobs": jobs.iter().filter(|j| !j.status.finished()).count(),
        "webui": cfg.settings.webui_enabled,
    })
}

fn find_mount<'a>(cfg: &'a Config, key: &str) -> Result<&'a Mount> {
    cfg.mounts
        .iter()
        .find(|m| m.key() == key)
        .context("仓库挂载不存在，请刷新")
}

fn files_json(
    cfg: &Config,
    st: &State,
    params: &std::collections::HashMap<String, String>,
) -> Result<ResponseBox> {
    let mount = find_mount(cfg, params.get("mount").map(String::as_str).unwrap_or(""))?;
    let folder = params
        .get("path")
        .map(|s| s.trim_matches('/').to_owned())
        .unwrap_or_default();
    if !folder.is_empty() {
        validate_path(&folder)?;
    }
    ensure!(
        inside(&folder, &mount.root) || folder == mount.root,
        "路径不在挂载范围内"
    );
    let refresh = params.get("refresh").is_some_and(|v| v == "1");
    let mut files = if refresh {
        Vec::new()
    } else {
        cache(&st.data, mount, None).unwrap_or_default()
    };
    if files.is_empty() {
        let client = client_for(cfg, mount)?;
        files = index::reload(&st.data, mount, &client)?;
    }
    tree(&mut files, &mount.root);
    let mut entries: Vec<&FileEntry> = files.iter().filter(|e| parent(&e.path) == folder).collect();
    entries.sort_by_cached_key(|e| (!e.is_dir, basename(&e.path).to_lowercase()));
    let truncated = entries.len() > 5000;
    entries.truncate(5000);
    let list: Vec<serde_json::Value> = entries
        .iter()
        .map(|e| {
            serde_json::json!({
                "name": basename(&e.path),
                "path": e.path,
                "is_dir": e.is_dir,
                "size": e.size,
                "sha256": e.sha256,
                "lfs": e.lfs,
                "modified": e.last_modified,
            })
        })
        .collect();
    Ok(ok(serde_json::json!({
        "folder": folder,
        "root": mount.root,
        "truncated": truncated,
        "entries": list,
    })))
}

fn compat_terms(query: &str) -> Vec<(String, regex::Regex)> {
    regex::Regex::new(r#"([^\s"]|"[^"]*")+"#)
        .unwrap()
        .find_iter(query)
        .filter_map(|m| {
            let raw = m.as_str().replace('"', "");
            let (key, value) = raw
                .split_once(':')
                .filter(|(k, _)| matches!(*k, "path" | "name" | "ext" | "type" | "repo"))
                .unwrap_or(("", raw.as_str()));
            let pattern = regex::escape(value)
                .replace(r"\*", ".*")
                .replace(r"\?", ".");
            Some((
                key.to_owned(),
                regex::RegexBuilder::new(&pattern)
                    .case_insensitive(true)
                    .build()
                    .ok()?,
            ))
        })
        .collect()
}

fn search_json(
    cfg: &Config,
    st: &State,
    params: &std::collections::HashMap<String, String>,
) -> Result<ResponseBox> {
    let query = params.get("q").cloned().unwrap_or_default();
    if query.trim().is_empty() {
        return Ok(ok(serde_json::json!({"hits": [], "total": 0})));
    }
    let terms = compat_terms(&query);
    let limit: usize = params
        .get("limit")
        .and_then(|s| s.parse().ok())
        .unwrap_or(200)
        .min(500);
    let mut hits = Vec::new();
    let mut total = 0usize;
    'mounts: for mount in &cfg.mounts {
        let mut files = cache(&st.data, mount, None).unwrap_or_default();
        if files.is_empty() {
            continue;
        }
        tree(&mut files, &mount.root);
        for file in files {
            let name = basename(&file.path);
            let ok = terms.iter().all(|(key, re)| {
                re.is_match(match key.as_str() {
                    "path" => &file.path,
                    "repo" => &mount.repo.id,
                    "type" => file_type(&file),
                    "ext" => name.rsplit_once('.').map(|x| x.1).unwrap_or(""),
                    _ => name,
                })
            });
            if ok {
                total += 1;
                if hits.len() < limit {
                    hits.push(serde_json::json!({
                        "mount": mount.key(),
                        "repo": format!("{} / {}", mount.repo.kind, mount.repo.id),
                        "name": name,
                        "path": file.path,
                        "is_dir": file.is_dir,
                        "size": file.size,
                    }));
                }
                if total > 20000 {
                    break 'mounts;
                }
            }
        }
    }
    Ok(ok(
        serde_json::json!({"hits": hits, "total": total, "truncated": total > hits.len()}),
    ))
}

fn proxy_url(cfg: &Config, params: &std::collections::HashMap<String, String>) -> Result<String> {
    let mount = find_mount(cfg, params.get("mount").map(String::as_str).unwrap_or(""))?;
    let path = params.get("path").context("缺少文件路径")?;
    validate_path(path)?;
    ensure!(inside(path, &mount.root), "路径不在挂载范围内");
    let size: u64 = params
        .get("size")
        .and_then(|s| s.parse().ok())
        .context("缺少文件大小")?;
    let client = client_for(cfg, mount)?;
    integration::start_download_proxy(&client, &mount.repo, path, size)
}

fn download_json(
    cfg: &Config,
    _st: &State,
    params: &std::collections::HashMap<String, String>,
) -> Result<ResponseBox> {
    Ok(ok(serde_json::json!({"url": proxy_url(cfg, params)?})))
}

fn open_download(
    cfg: &Config,
    _st: &State,
    params: &std::collections::HashMap<String, String>,
) -> Result<ResponseBox> {
    let url = proxy_url(cfg, params)?;
    Ok(Response::from_string("")
        .with_status_code(StatusCode(302))
        .with_header(hdr("Location", &url))
        .with_header(hdr("Cache-Control", "no-store"))
        .boxed())
}

fn job_action(
    params: &std::collections::HashMap<String, String>,
    st: &State,
) -> Result<ResponseBox> {
    let id: u64 = params.get("id").context("缺少任务编号")?.parse()?;
    match params.get("action").map(String::as_str).unwrap_or("") {
        "pause" => st.queue.pause(id)?,
        "resume" => st.queue.resume(id)?,
        "cancel" => st.queue.cancel(id)?,
        other => bail!("不支持的任务操作：{other}"),
    }
    Ok(ok(serde_json::json!({})))
}

fn upload_file(
    cfg: &Config,
    st: &State,
    request: &mut Request,
    params: &std::collections::HashMap<String, String>,
) -> Result<ResponseBox> {
    let mount = find_mount(cfg, params.get("mount").map(String::as_str).unwrap_or(""))?;
    ensure!(
        !mount.public(),
        "公共池只读，请选择已保存凭据的可写账户仓库"
    );
    let folder = params
        .get("path")
        .map(|s| s.trim_matches('/'))
        .unwrap_or("");
    let name = params.get("name").context("缺少文件名")?;
    ensure!(
        !name.is_empty() && !name.contains(['/', '\\']),
        "文件名无效"
    );
    let remote = join(folder, name);
    validate_path(&remote)?;
    ensure!(inside(&remote, &mount.root), "路径不在挂载范围内");
    let declared = request.body_length().map(|n| n as u64);
    if declared.is_some_and(|n| n > MAX_UPLOAD) {
        return Ok(error(413, "Web 上传单文件上限为 16 GiB，请使用桌面端"));
    }
    let mut temp = tempfile::Builder::new()
        .prefix("msm-webui-")
        .tempfile_in(&st.data)?;
    let mut limited = request.as_reader().take(MAX_UPLOAD + 1);
    let size = std::io::copy(&mut limited, temp.as_file_mut())?;
    if size > MAX_UPLOAD {
        return Ok(error(413, "Web 上传单文件上限为 16 GiB，请使用桌面端"));
    }
    if declared.is_some_and(|n| n != size) {
        return Ok(error(400, "上传文件不完整"));
    }
    temp.as_file_mut().flush()?;
    let client = client_for(cfg, mount)?;
    client.upload_file_resumable(
        &mount.repo,
        temp.path(),
        &remote,
        Some(&st.data),
        |_| Ok(()),
    )?;
    Ok(ok(serde_json::json!({"path": remote, "size": size})))
}

#[cfg(test)]
mod tests {
    use super::start;
    use crate::data::Config;
    use anyhow::{Context, Result, ensure};
    use manager_transfers::Queue;
    use std::fs;

    #[test]
    fn webui_serves_authenticated_api() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let data = tmp.path().join("data");
        fs::create_dir_all(&data)?;
        let cfg = Config::load(&data)?;
        cfg.save(&data)?;
        let queue = Queue::open(&data, tmp.path().join("aria2-next.exe"), |_| {
            Err(anyhow::anyhow!("no account in test"))
        })?;
        let ui = start(data.clone(), queue, 0)?;
        let http = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()?;
        let base = ui.url.trim_end_matches('/').to_owned();
        assert_eq!(
            http.get(&ui.url)
                .header("Host", "invalid.example")
                .send()?
                .status(),
            403
        );
        assert_eq!(
            http.get(&ui.url)
                .header("Origin", "https://invalid.example")
                .send()?
                .status(),
            403
        );
        let html = http.get(&ui.url).send()?.text()?;
        let marker = "const TOKEN = \"";
        let start = html.find(marker).with_context(|| {
            format!(
                "WebUI token marker missing; html prefix: {:?}",
                &html[..html.len().min(100)]
            )
        })? + marker.len();
        let end = html[start..]
            .find('"')
            .context("WebUI token terminator missing")?;
        let token = &html[start..start + end];
        ensure!(token.len() >= 32, "WebUI token too short");
        let unauthorized = http.get(format!("{base}/api/state")).send()?;
        assert_eq!(unauthorized.status().as_u16(), 401);
        let state_response = http
            .get(format!("{base}/api/state"))
            .header("X-MSM-Token", token)
            .send()?;
        assert!(state_response.status().is_success());
        let state_body: serde_json::Value = state_response.json()?;
        assert_eq!(state_body["ok"], true);
        assert_eq!(state_body["data"]["version"], env!("CARGO_PKG_VERSION"));
        assert!(
            state_body["data"]["mounts"]
                .as_array()
                .is_some_and(|a| a.is_empty())
        );
        let jobs = http
            .get(format!("{base}/api/jobs"))
            .header("X-MSM-Token", token)
            .send()?;
        assert!(jobs.status().is_success());
        let ops = http
            .get(format!("{base}/api/operations"))
            .header("X-MSM-Token", token)
            .send()?;
        assert!(ops.status().is_success());
        Ok(())
    }
}
