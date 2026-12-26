use crate::{
    tools::RemoteFile,
    tree::{DavMapping, DavSource, Meta, Tree, clean_path, join},
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use std::{
    collections::HashMap,
    io::{self, Read},
    net::{IpAddr, TcpListener},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tiny_http::{Header, Request, Response, ResponseBox, Server, StatusCode};
use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::HSTRING};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DavConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub mappings: Vec<DavMapping>,
}

impl Default for DavConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 9867,
            username: "admin".into(),
            password: String::new(),
            mappings: vec![],
        }
    }
}

pub struct Gateway {
    pub(crate) config: DavConfig,
    state: Arc<Mutex<Arc<State>>>,
    server: Arc<Server>,
    running: Arc<AtomicBool>,
    receiver: Option<JoinHandle<()>>,
}

impl Gateway {
    pub fn port(&self) -> u16 {
        self.config.port
    }

    pub fn refresh(&mut self, sources: Vec<DavSource>, mappings: Vec<DavMapping>) -> Result<()> {
        let tree = Tree::new(sources, &mappings)?;
        self.config.mappings = mappings;
        *self.state.lock().unwrap() = Arc::new(State::new(self.config.clone(), tree));
        Ok(())
    }

    pub fn start(mut config: DavConfig, sources: Vec<DavSource>) -> Result<Self> {
        ensure!(
            !config.username.is_empty()
                && !config.username.contains(':')
                && !config.password.is_empty()
                && !config
                    .username
                    .chars()
                    .chain(config.password.chars())
                    .any(char::is_control),
            "WebDAV requires a valid username and password"
        );
        let tree = Tree::new(sources, &config.mappings)?;
        let mut port = config.port;
        let listener = loop {
            match TcpListener::bind((config.host.as_str(), port)) {
                Ok(s) => break s,
                Err(e)
                    if e.kind() == io::ErrorKind::AddrInUse
                        && port < config.port.saturating_add(20) =>
                {
                    port += 1
                }
                Err(e) => return Err(e.into()),
            }
        };
        config.port = listener.local_addr()?.port();
        let server =
            Arc::new(Server::from_listener(listener, None).map_err(anyhow::Error::from_boxed)?);
        let running = Arc::new(AtomicBool::new(true));
        let state = Arc::new(Mutex::new(Arc::new(State::new(config.clone(), tree))));
        let receiver = {
            let server = server.clone();
            let running = running.clone();
            let state = state.clone();
            thread::Builder::new()
                .name("webdav".into())
                .spawn(move || {
                    while running.load(Ordering::Relaxed) {
                        let Ok(mut request) = server.recv() else {
                            break;
                        };
                        let state = state.lock().unwrap().clone();
                        if state.clients.load(Ordering::Relaxed) >= 32 {
                            let _ = request.respond(Response::empty(503));
                            continue;
                        }
                        state.clients.fetch_add(1, Ordering::Relaxed);
                        thread::spawn(move || {
                            let response =
                                state.handle(&mut request).unwrap_or_else(|_| empty(502));
                            let _ = request.respond(
                                response.with_header(header("Cache-Control", "private, no-store")),
                            );
                            state.clients.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                })?
        };
        Ok(Self {
            config,
            server,
            running,
            state,
            receiver: Some(receiver),
        })
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        self.server.unblock();
        if let Some(handle) = self.receiver.take() {
            let _ = handle.join();
        }
    }
}

struct State {
    config: DavConfig,
    tree: Tree,
    failures: Mutex<HashMap<IpAddr, (Instant, u8)>>,
    uploads: Mutex<(u8, u64)>,
    clients: AtomicUsize,
}

fn equal(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("ASCII header")
}

fn field<'a>(request: &'a Request, name: &'static str) -> &'a str {
    request
        .headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map_or("", |h| h.value.as_str())
}

fn empty(status: u16) -> ResponseBox {
    Response::empty(status).boxed()
}

fn alist(code: u16, data: Value) -> ResponseBox {
    let message = StatusCode(code).default_reason_phrase();
    Response::from_string(
        json!({"code":code,"message":if code==200 {"success"} else {message},"data":data})
            .to_string(),
    )
    .with_header(header("Content-Type", "application/json; charset=utf-8"))
    .boxed()
}

fn object(name: &str, meta: Meta) -> Value {
    let mut item = json!({"name":name,"size":meta.size,"is_dir":meta.dir,
        "sign":"","thumb":"","type":0,"hashinfo":""});
    if let Some(date) = meta.modified
        && let Ok(text) = date.format(&time::format_description::well_known::Rfc3339)
    {
        item["modified"] = Value::String(text);
    }
    item
}

fn http_date(meta: Meta) -> Option<String> {
    meta.modified.map(|t| httpdate::fmt_http_date(t.into()))
}

fn with_modified(response: ResponseBox, meta: Meta) -> ResponseBox {
    if let Some(value) = http_date(meta) {
        response.with_header(header("Last-Modified", &value))
    } else {
        response
    }
}

pub fn encode_path(path: &str) -> String {
    const ALLOWED: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    utf8_percent_encode(path, ALLOWED).to_string()
}

fn xml(path: &str, prefix: bool, meta: Meta) -> String {
    let href = if prefix {
        join("dav", path)
    } else {
        path.to_string()
    };
    let trailing = if meta.dir && !href.is_empty() {
        "/"
    } else {
        ""
    };
    let href = encode_path(&href);
    let name = if path.is_empty() {
        "ModelScope"
    } else {
        path.rsplit('/').next().unwrap()
    };
    let name = name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let collection = if meta.dir { "<d:collection/>" } else { "" };
    let date = http_date(meta)
        .map(|text| format!("<d:getlastmodified>{text}</d:getlastmodified>"))
        .unwrap_or_default();
    format!(
        "<d:response><d:href>/{href}{trailing}</d:href><d:propstat><d:prop>\
        <d:displayname>{name}</d:displayname><d:resourcetype>{collection}</d:resourcetype>\
        <d:getcontentlength>{}</d:getcontentlength>{date}\
        </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>",
        meta.size
    )
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl State {
    fn new(config: DavConfig, tree: Tree) -> Self {
        Self {
            config,
            tree,
            failures: Mutex::default(),
            uploads: Mutex::default(),
            clients: AtomicUsize::new(0),
        }
    }
    fn sign(&self, purpose: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.config.password.as_bytes()).unwrap();
        mac.update(self.config.username.as_bytes());
        mac.update(&[0]);
        mac.update(purpose.as_bytes());
        format!("{:x}", mac.finalize().into_bytes())
    }

    fn accepted(&self, req: &Request, valid: bool) -> bool {
        if let Some(addr) = req.remote_addr() {
            let mut failures = self.failures.lock().unwrap();
            if valid {
                failures.remove(&addr.ip());
            } else {
                let record = failures.entry(addr.ip()).or_insert((Instant::now(), 0));
                record.1 += 1;
                if record.1 == 8 {
                    record.0 = Instant::now();
                }
            }
        }
        valid
    }

    fn handle(&self, req: &mut Request) -> Result<ResponseBox> {
        let method = req.method().as_str().to_string();
        if method == "OPTIONS" {
            return Ok(empty(200)
                .with_header(header("DAV", "1"))
                .with_header(header(
                    "Allow",
                    "OPTIONS, PROPFIND, GET, HEAD, POST, PUT, MKCOL, DELETE, MOVE, COPY",
                )));
        }
        let (route, query) = req.url().split_once('?').unwrap_or((req.url(), ""));
        let route = route.trim_end_matches('/').to_string();
        let api = route.starts_with("/api/");
        if let Some(addr) = req.remote_addr() {
            let mut failures = self.failures.lock().unwrap();
            failures.retain(|_, (stamp, _)| stamp.elapsed() < Duration::from_secs(60));
            if failures
                .get(&addr.ip())
                .is_some_and(|(_, count)| *count >= 8)
            {
                return Ok(if api {
                    alist(429, Value::Null)
                } else {
                    empty(429)
                });
            }
        }
        if api {
            return self.api(req, &route, &method);
        }
        let Ok(raw) = percent_decode_str(&route).decode_utf8() else {
            return Ok(empty(400));
        };
        let prefix = raw == "/dav" || raw.starts_with("/dav/");
        let Ok(path) = clean_path(if prefix { &raw[4..] } else { &raw }) else {
            return Ok(empty(400));
        };
        let basic = format!(
            "Basic {}",
            STANDARD.encode(format!("{}:{}", self.config.username, self.config.password))
        );
        let mut authorized = equal(field(req, "Authorization"), &basic);
        if !authorized
            && matches!(method.as_str(), "GET" | "HEAD")
            && let Some((until, signature)) = query
                .strip_prefix("access=")
                .and_then(|q| q.split_once('.'))
            && until.parse::<u64>().is_ok_and(|n| n >= timestamp())
        {
            authorized = equal(signature, &self.sign(&format!("read/{until}/{path}")));
        }
        if !self.accepted(req, authorized) {
            return Ok(empty(401).with_header(header(
                "WWW-Authenticate",
                "Basic realm=\"ModelScope Manager\"",
            )));
        }
        match method.as_str() {
            "PROPFIND" => {
                if io::copy(&mut req.as_reader().take(262145), &mut io::sink())? > 262144 {
                    return Ok(empty(413));
                }
                let Some(meta) = self.tree.stat(path)? else {
                    return Ok(empty(404));
                };
                let mut doc = String::from(
                    "<?xml version=\"1.0\" encoding=\"utf-8\"?><d:multistatus xmlns:d=\"DAV:\">",
                );
                doc += &xml(path, prefix, meta);
                if meta.dir && field(req, "Depth") != "0" {
                    for (name, child) in self.tree.children(path)? {
                        doc += &xml(&join(path, &name), prefix, child);
                    }
                }
                doc += "</d:multistatus>";
                Ok(Response::from_string(doc)
                    .with_status_code(207)
                    .with_header(header("Content-Type", "application/xml; charset=utf-8"))
                    .boxed())
            }
            "GET" | "HEAD" => self.serve(req, path),
            "MKCOL" | "PUT" => self.write(req, path),
            "DELETE" | "COPY" | "MOVE" => self.mutate(req, path),
            _ => Ok(empty(405)),
        }
    }

    fn mutate(&self, req: &Request, path: &str) -> Result<ResponseBox> {
        let Some(from) = self.tree.mutable_alias(path) else {
            return Ok(empty(403));
        };
        let src = from.source();
        let method = req.method().as_str();
        let delete = method == "DELETE";
        let destination = if delete {
            String::new()
        } else {
            let raw = field(req, "Destination");
            let raw = if let Some(uri) = raw.strip_prefix("http://") {
                let Some((host, rest)) = uri.split_once('/') else {
                    return Ok(empty(400));
                };
                if !host.eq_ignore_ascii_case(field(req, "Host")) {
                    return Ok(empty(502));
                }
                rest
            } else if let Some(path) = raw.strip_prefix('/') {
                path
            } else {
                return Ok(empty(400));
            };
            if raw.contains(['?', '#']) {
                return Ok(empty(400));
            }
            let Ok(decoded) = percent_decode_str(raw).decode_utf8() else {
                return Ok(empty(400));
            };
            let Ok(path) = clean_path(decoded.strip_prefix("dav/").unwrap_or(&decoded)) else {
                return Ok(empty(400));
            };
            path.to_owned()
        };
        let target = if delete {
            None
        } else {
            let Some(to) = self.tree.mutable_alias(&destination) else {
                return Ok(empty(403));
            };
            if !std::ptr::eq(src, to.source()) {
                return Ok(empty(409));
            }
            if self.tree.stat(&destination)?.is_some() {
                return Ok(empty(412));
            }
            Some(to)
        };
        let Some(meta) = self.tree.stat(path)? else {
            return Ok(empty(404));
        };
        if meta.dir && !matches!(field(req, "Depth"), "" | "infinity") {
            return Ok(empty(400));
        }
        let files = src.client.list_files(&src.repo)?;
        let matched: Vec<_> = files
            .iter()
            .filter(|f| {
                !f.is_dir
                    && (f.path == from.remote
                        || f.path
                            .strip_prefix(&from.remote)
                            .is_some_and(|s| s.starts_with('/')))
            })
            .map(|f| f.path.clone())
            .collect();
        if matched.is_empty() {
            if !meta.dir {
                return Ok(empty(404));
            }
            if let Some(to) = &target {
                to.mkdir();
            }
        } else {
            let result = if let Some(to) = &target {
                src.client.copy_or_move(
                    &src.repo,
                    &files,
                    &from.remote,
                    &to.remote,
                    method == "MOVE",
                )
            } else {
                src.client.delete(&src.repo, &matched)
            };
            from.invalidate();
            result?;
        }
        if method != "COPY" {
            from.clear_folders();
        }
        Ok(empty(if delete { 204 } else { 201 }))
    }

    fn serve(&self, req: &Request, path: &str) -> Result<ResponseBox> {
        let Some(meta) = self.tree.stat(path)? else {
            return Ok(empty(404));
        };
        if meta.dir {
            return Ok(empty(404));
        }
        if req.method().as_str() == "HEAD" {
            return Ok(with_modified(empty(200), meta)
                .with_header(header("Content-Length", &meta.size.to_string()))
                .with_header(header("Accept-Ranges", "bytes"))
                .with_chunked_threshold(usize::MAX));
        }
        let loc = self.tree.locate(path).context("Not a remote file")?;
        let src = loc.source();
        let file = RemoteFile::new(&src.client, &src.repo, &loc.remote)?;
        let range = field(req, "Range");
        let resp = file.get((!range.is_empty()).then_some(range))?;
        if file.url != resp.url().as_str() || src.public {
            return Ok(with_modified(empty(302), meta)
                .with_header(header("Location", resp.url().as_str()))
                .with_header(header("Accept-Ranges", "bytes")));
        }
        let mut headers = vec![];
        for name in ["Content-Type", "Content-Range", "Accept-Ranges", "ETag"] {
            if let Some(value) = resp.headers().get(name)
                && let Ok(header) = Header::from_bytes(name.as_bytes(), value.as_bytes())
            {
                headers.push(header);
            }
        }
        let length = resp.content_length().map(|n| n as usize);
        Ok(with_modified(
            Response::new(
                StatusCode(resp.status().as_u16()),
                headers,
                resp,
                length,
                None,
            )
            .with_chunked_threshold(usize::MAX)
            .boxed(),
            meta,
        ))
    }

    fn write(&self, req: &mut Request, path: &str) -> Result<ResponseBox> {
        let Some(loc) = self.tree.locate(path).filter(|l| l.writable) else {
            return Ok(empty(403));
        };
        let meta = self.tree.stat(path)?;
        if req.method().as_str() == "MKCOL" {
            if meta.is_some() {
                return Ok(empty(405));
            }
            loc.mkdir();
            return Ok(empty(201));
        }
        if meta.is_some_and(|m| m.dir) {
            return Ok(empty(409));
        }
        let Some(length) = req.body_length().map(|n| n as u64) else {
            return Ok(empty(411));
        };
        if length >= 100 * 1024u64.pow(3) {
            return Ok(empty(413));
        }
        {
            let mut uploads = self.uploads.lock().unwrap();
            if uploads.0 >= 2 {
                return Ok(empty(503));
            }
            let mut free = 0;
            unsafe {
                GetDiskFreeSpaceExW(
                    &HSTRING::from(std::env::temp_dir().as_os_str()),
                    Some(&mut free),
                    None,
                    None,
                )?;
            }
            if length + uploads.1 + 512 * 1024 * 1024 > free {
                return Ok(empty(507));
            }
            uploads.0 += 1;
            uploads.1 += length;
        }
        let result = (|| -> Result<ResponseBox> {
            let ext = Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .filter(|e| e.len() < 32 && e.chars().all(|c| c.is_ascii_alphanumeric()))
                .unwrap_or("bin");
            let mut temp = tempfile::Builder::new()
                .suffix(&format!(".{ext}"))
                .tempfile()?;
            let copied = io::copy(&mut req.as_reader().take(length), &mut temp)?;
            if copied != length {
                return Ok(empty(400));
            }
            let src = loc.source();
            src.client
                .upload_file(&src.repo, temp.path(), &loc.remote, |_| Ok(()))?;
            loc.invalidate();
            Ok(empty(if meta.is_some() { 204 } else { 201 }))
        })();
        let mut uploads = self.uploads.lock().unwrap();
        uploads.0 -= 1;
        uploads.1 -= length;
        result
    }

    fn api(&self, req: &mut Request, route: &str, method: &str) -> Result<ResponseBox> {
        if route == "/api/public/settings" && method == "GET" {
            return Ok(alist(200, json!({"allow_mounted":"true"})));
        }
        let token = self.sign("modelscope-manager-alist-v3");
        let login = method == "POST" && route == "/api/auth/login";
        if !login {
            let supplied = field(req, "Authorization");
            if !self.accepted(
                req,
                equal(&token, supplied.strip_prefix("Bearer ").unwrap_or(supplied)),
            ) {
                return Ok(alist(401, Value::Null));
            }
        }
        if route == "/api/me" && method == "GET" {
            return Ok(alist(
                200,
                json!({"id":1,"username":self.config.username,"base_path":"/",
                "role":2,"disabled":false,"permission":0}),
            ));
        }
        if method != "POST" || !matches!(route, "/api/auth/login" | "/api/fs/list" | "/api/fs/get")
        {
            return Ok(alist(404, Value::Null));
        }
        let mut body = Vec::new();
        req.as_reader().take(65537).read_to_end(&mut body)?;
        if body.len() > 65536 {
            return Ok(alist(413, Value::Null));
        }
        let Ok(Value::Object(payload)) = serde_json::from_slice::<Value>(&body) else {
            return Ok(alist(400, Value::Null));
        };
        let param = |key| payload.get(key).and_then(Value::as_str).unwrap_or_default();
        if login {
            let valid = equal(param("username"), &self.config.username)
                & equal(param("password"), &self.config.password);
            return Ok(if self.accepted(req, valid) {
                alist(200, json!({"token":token}))
            } else {
                alist(401, Value::Null)
            });
        }
        let Ok(path) = clean_path(param("path")) else {
            return Ok(alist(400, Value::Null));
        };
        let Some(meta) = self.tree.stat(path)? else {
            return Ok(alist(404, Value::Null));
        };
        if route == "/api/fs/list" {
            if !meta.dir {
                return Ok(alist(400, Value::Null));
            }
            let nodes = self.tree.children(path)?;
            let total = nodes.len();
            let page = payload
                .get("page")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .max(1) as usize;
            let page_size = payload
                .get("per_page")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(10_000) as usize;
            let content = nodes
                .into_iter()
                .skip((page - 1).saturating_mul(page_size))
                .take(if page_size == 0 { total } else { page_size })
                .map(|(name, meta)| object(&name, meta))
                .collect::<Vec<_>>();
            return Ok(alist(
                200,
                json!({"content":content,"total":total,"readme":"",
                "write":false,"provider":"ModelScope Manager"}),
            ));
        }
        let mut data = object(path.rsplit('/').next().unwrap_or_default(), meta);
        data["provider"] = json!("ModelScope Manager");
        data["readme"] = json!("");
        data["raw_url"] = json!(if meta.dir {
            String::new()
        } else {
            self.direct_link(path, meta.size)?
        });
        Ok(alist(200, data))
    }

    fn direct_link(&self, path: &str, size: u64) -> Result<String> {
        let loc = self.tree.locate(path).context("No repository")?;
        let src = loc.source();
        let file = RemoteFile::new(&src.client, &src.repo, &loc.remote)?;
        if src.public
            || matches!(
                src.repo.visibility.to_lowercase().as_str(),
                "public" | "open"
            )
        {
            return Ok(file.url);
        }
        let response = file.get((size > 0).then_some("bytes=0-0"))?;
        if response.url().as_str() != file.url {
            return Ok(response.url().to_string());
        }
        // The upstream served private bytes itself. Give AList a short-lived
        // GET-only link bound to this path, never the account's headers.
        let until = timestamp() + 300;
        let signature = self.sign(&format!("read/{until}/{path}"));
        let host = if self.config.host == "0.0.0.0" {
            "127.0.0.1"
        } else {
            &self.config.host
        };
        Ok(format!(
            "http://{host}:{}/dav/{}?access={until}.{signature}",
            self.config.port,
            encode_path(path)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::DavMount;
    use reqwest::{Method, blocking::Client};

    #[test]
    fn gateway_end_to_end() -> Result<()> {
        let config = DavConfig {
            port: 0,
            password: "local-test".into(),
            mappings: vec![DavMapping {
                name: "影片".into(),
                mounts: vec![DavMount {
                    target: "公共池".into(),
                    source: "public".into(),
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let gateway = Gateway::start(config, vec![])?;
        let url = format!("http://127.0.0.1:{}", gateway.port());
        let http = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .build()?;
        let dav = |path| {
            http.request(
                Method::from_bytes(b"PROPFIND").unwrap(),
                format!("{url}{path}"),
            )
        };
        assert_eq!(dav("/dav/").send()?.status(), 401);
        let reply = dav("/dav/")
            .basic_auth("admin", Some("local-test"))
            .body("<propfind/>")
            .send()?;
        assert_eq!(reply.status(), 207);
        let xml = reply.text()?;
        assert!(xml.contains("/dav/models/") && xml.contains("影片"));
        let bad = http
            .put(format!("{url}/dav/影片/公共池/no.txt"))
            .basic_auth("admin", Some("local-test"))
            .body("test")
            .send()?;
        assert_eq!(bad.status(), 403);
        let post = |route: &str| http.post(format!("{url}/api/{route}"));
        let login = post("auth/login")
            .json(&json!({"username":"admin","password":"local-test"}))
            .send()?
            .json::<Value>()?;
        let token = login["data"]["token"].as_str().unwrap();
        let list = post("fs/list")
            .bearer_auth(token)
            .json(&json!({"path":"/","per_page":2}))
            .send()?
            .json::<Value>()?;
        assert_eq!(list["data"]["total"], 4);
        assert_eq!(list["data"]["content"].as_array().unwrap().len(), 2);
        let invalid = post("fs/get")
            .bearer_auth(token)
            .json(&json!({"path":"../secret"}))
            .send()?
            .json::<Value>()?;
        assert_eq!(invalid["code"], 400);
        let me = http.get(format!("{url}/api/me")).send()?.json::<Value>()?;
        assert_eq!(me["code"], 401);
        Ok(())
    }

    #[test]
    fn destructive_operations_require_explicit_writable_aliases() -> Result<()> {
        let mut mapping = DavMapping {
            name: "media".into(),
            mounts: vec![DavMount {
                target: "share".into(),
                source: "datasets/account/album".into(),
            }],
            ..Default::default()
        };
        let source = DavSource {
            client: modelscope_client::Client::public(),
            repo: modelscope_client::Repo::new("account/album", "dataset"),
            public: false,
            root: String::new(),
        };
        let tree = Tree::new(vec![source.clone()], &[mapping.clone()])?;
        assert!(tree.mutable_alias("media/share/x").is_none());
        mapping.read_only = false;
        let tree = Tree::new(vec![source.clone()], &[mapping.clone()])?;
        assert!(tree.mutable_alias("media/share").is_none());
        assert!(tree.mutable_alias("datasets/account/album/x").is_none());
        assert!(tree.mutable_alias("media/share/x").is_some());
        let config = DavConfig {
            port: 0,
            password: "local-test".into(),
            mappings: vec![mapping],
            ..Default::default()
        };
        let gateway = Gateway::start(config, vec![source])?;
        let http = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .build()?;
        let url = format!("http://127.0.0.1:{}", gateway.port());
        for (method, path, status) in [
            ("DELETE", "datasets/account/album/x", 403),
            ("MOVE", "media/share/x", 502),
            ("COPY", "media/share", 403),
        ] {
            let response = http
                .request(
                    Method::from_bytes(method.as_bytes())?,
                    format!("{url}/dav/{path}"),
                )
                .basic_auth("admin", Some("local-test"))
                .header("Destination", "http://elsewhere/dav/media/share/y")
                .send()?;
            assert_eq!(response.status(), status);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires public ModelScope access"]
    fn public_gateway_uses_range_and_alist_returns_public_url() -> Result<()> {
        let cfg = DavConfig {
            port: 0,
            password: "local-test".into(),
            ..Default::default()
        };
        let mut gateway = Gateway::start(cfg, vec![])?;
        let source = DavSource {
            client: modelscope_client::Client::public(),
            repo: modelscope_client::Repo::new("ARXChem/Software-List", "dataset"),
            public: true,
            root: "rclone".into(),
        };
        let alias = DavMapping {
            name: "media".into(),
            mounts: vec![DavMount {
                target: "files".into(),
                source: "public/ARXChem@Software-List [dataset] [rclone]".into(),
            }],
            ..Default::default()
        };
        gateway.refresh(vec![source], vec![alias])?;
        let url = format!("http://127.0.0.1:{}", gateway.port());
        let file = format!("{url}/dav/media/files/rclone.7z");
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(12))
            .build()?;
        let head = http
            .head(&file)
            .basic_auth("admin", Some("local-test"))
            .send()?;
        assert_eq!(head.status(), 200);
        assert_eq!(head.headers()["content-length"], "20144750");
        const HTTP_DATE: &str = "Mon, 21 Sep 2026 09:04:30 GMT";
        const DATE: &str = "2026-09-21T09:04:30Z";
        assert_eq!(head.headers()["last-modified"], HTTP_DATE);
        let doc = http
            .request(
                Method::from_bytes(b"PROPFIND")?,
                format!("{url}/dav/media/files"),
            )
            .basic_auth("admin", Some("local-test"))
            .header("Depth", "1")
            .send()?
            .text()?;
        assert_eq!(
            doc.matches(&format!(
                "<d:getlastmodified>{HTTP_DATE}</d:getlastmodified>"
            ))
            .count(),
            2
        );
        let get = http
            .get(&file)
            .basic_auth("admin", Some("local-test"))
            .header("Range", "bytes=0-15")
            .send()?;
        assert_eq!(get.status(), 302);
        assert_eq!(get.headers()["last-modified"], HTTP_DATE);
        assert!(get.headers()["location"].to_str()?.starts_with("https://"));
        let auth = http
            .post(format!("{url}/api/auth/login"))
            .json(&json!({"username":"admin","password":"local-test"}))
            .send()?
            .json::<Value>()?;
        let info = http
            .post(format!("{url}/api/fs/get"))
            .bearer_auth(auth["data"]["token"].as_str().unwrap())
            .json(&json!({"path":"media/files/rclone.7z"}))
            .send()?
            .json::<Value>()?;
        assert_eq!(info["code"], 200);
        assert_eq!(info["data"]["modified"], DATE);
        for path in ["media", "media/files"] {
            let listing = http
                .post(format!("{url}/api/fs/list"))
                .bearer_auth(auth["data"]["token"].as_str().unwrap())
                .json(&json!({"path":path}))
                .send()?
                .json::<Value>()?;
            assert_eq!(listing["data"]["content"][0]["modified"], DATE);
        }
        assert!(
            info["data"]["raw_url"]
                .as_str()
                .unwrap()
                .starts_with("https://www.modelscope.cn/")
        );
        // Exercise the proxied (non-LFS) response on the built-in tree, still
        // using only anonymous read access to the same public repository.
        gateway.refresh(
            vec![DavSource {
                client: modelscope_client::Client::public(),
                repo: modelscope_client::Repo::new("ARXChem/Software-List", "dataset"),
                public: false,
                root: String::new(),
            }],
            vec![],
        )?;
        let readme = http
            .get(format!(
                "{url}/dav/datasets/ARXChem/Software-List/README.md"
            ))
            .basic_auth("admin", Some("local-test"))
            .send()?;
        assert_eq!(readme.status(), 200);
        assert_eq!(
            readme.headers()["last-modified"],
            "Sat, 12 Sep 2026 05:23:53 GMT"
        );
        assert_eq!(readme.bytes()?.len(), 43);
        Ok(())
    }

    #[test]
    fn deny_missing_credentials() {
        assert!(Gateway::start(DavConfig::default(), vec![]).is_err());
    }

    #[test]
    fn xml_and_url_escape_names() {
        let row = xml("中文/a&b?.txt", true, Meta::default());
        assert!(row.contains("a&amp;b?.txt"));
        assert!(!row.contains("getlastmodified"));
        let unknown = object("folder", Meta::default());
        assert!(unknown.get("modified").is_none() && unknown.get("created").is_none());
        assert!(http_date(Meta::default()).is_none());
        assert!(row.contains("/dav/%E4%B8%AD%E6%96%87/a%26b%3F.txt"));
    }
}
