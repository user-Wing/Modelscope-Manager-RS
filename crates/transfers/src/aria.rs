use super::{Job, Phase, Queue, Status};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{blocking::Client, redirect::Policy};
use serde_json::{Value, json};
use std::{
    fs,
    net::TcpListener,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, atomic::Ordering},
    thread,
    time::Duration,
};
use uuid::Uuid;

pub(super) struct Aria {
    process: Child,
    endpoint: String,
    token: String,
    http: Client,
    limit: Mutex<u64>,
}

impl Aria {
    fn start(q: &Queue) -> Result<Self> {
        let state = q.0.data.join("aria2_state");
        fs::create_dir_all(&state)?;
        let http = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(3))
            .build()?;
        let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        let secret = Uuid::new_v4().simple().to_string();
        let mut command = Command::new(&q.0.exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let process = command
            .args([
                "--no-conf",
                "--no-netrc",
                concat!(
                    "--user-agent=ModelScope-Manager/",
                    env!("CARGO_PKG_VERSION")
                ),
                "--enable-rpc=true",
                "--rpc-listen-all=false",
                "--media=file",
                "--follow-torrent=false",
                "--follow-metalink=false",
                "--file-allocation=none",
                "--auto-file-renaming=false",
                "--continue=true",
                "--http-accept-gzip=false",
                "--state-save-interval=2",
                "--max-tries=5",
                "--connect-timeout=10",
                "--timeout=30",
                "--show-console-readout=false",
                "--summary-interval=0",
                "--download-result=hide",
            ])
            .arg(format!("--rpc-listen-port={port}"))
            .arg(format!("--rpc-secret={secret}"))
            .arg(format!("--state-dir={}", state.display()))
            .arg(format!("--stop-with-process={}", std::process::id()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("无法启动 {}", q.0.exe.display()))?;
        let mut aria = Self {
            process,
            endpoint: format!("http://127.0.0.1:{port}/jsonrpc"),
            token: format!("token:{secret}"),
            http,
            limit: Mutex::new(0),
        };
        for _ in 0..75 {
            ensure!(aria.process.try_wait()?.is_none(), "aria2-next 提前退出");
            if aria.rpc("getVersion", json!([])).is_ok() {
                return Ok(aria);
            }
            thread::sleep(Duration::from_millis(70));
        }
        bail!("aria2-next 控制接口未就绪")
    }

    fn rpc(&self, method: &str, mut params: Value) -> Result<Value> {
        params
            .as_array_mut()
            .unwrap()
            .insert(0, Value::String(self.token.clone()));
        let body = json!({"jsonrpc":"2.0","id":"manager","method":format!("aria2.{method}"),"params":params});
        let response: Value = self.http.post(&self.endpoint).json(&body).send()?.json()?;
        ensure!(
            response.get("error").is_none(),
            "aria2.{method} 请求失败 ({})",
            response["error"]["code"]
        );
        response
            .get("result")
            .cloned()
            .context("aria2-next 返回格式无效")
    }

    fn update_limit(&self, q: &Queue) -> Result<()> {
        let mut current = self.limit.lock().unwrap();
        let limit = q.0.download_limit.load(Ordering::Relaxed);
        if limit != *current {
            self.rpc(
                "changeGlobalOption",
                json!([{"max-overall-download-limit":limit.to_string()}]),
            )?;
            *current = limit;
        }
        Ok(())
    }

    pub(super) fn get(q: &Queue) -> Result<Arc<Self>> {
        let mut shared = q.0.aria.lock().unwrap();
        if let Some(aria) = shared.as_mut()
            && let Some(proc) = Arc::get_mut(aria)
            && proc.process.try_wait()?.is_some()
        {
            *shared = None;
        }
        if shared.is_none() {
            *shared = Some(Arc::new(Self::start(q)?));
        }
        Ok(shared.as_ref().unwrap().clone())
    }

    pub(super) fn download(
        &self,
        q: &Queue,
        job: &Job,
        url: &str,
        headers: Vec<(String, String)>,
        output: &Path,
    ) -> Result<()> {
        self.update_limit(q)?;
        let splits = job
            .stats
            .map_or_else(|| q.segments(job.total), |s| s.segments)
            .to_string();
        let mut options = json!({
            "dir":output.parent().context("目录无效")?,
            "out":output.file_name().and_then(|s|s.to_str()).context("文件名无效")?,
            "split":splits, "max-connection-per-server":splits,
            "expected-length":job.total.to_string(),
        });
        // libcurl 会在跨站重定向时移除 Authorization 和 Cookie。
        let headers: Vec<String> = headers
            .into_iter()
            .filter(|(name, _)| matches!(name.as_str(), "Authorization" | "Cookie"))
            .map(|(key, val)| format!("{key}: {val}"))
            .collect();
        if !headers.is_empty() {
            options["header"] = json!(headers);
        }
        let gid = self.rpc("addUri", json!([[url], options]))?;
        ensure!(gid.is_string(), "aria2-next 未返回任务编号");
        let result = self.monitor(q, job, &gid);
        if result.is_err() {
            let _ = self.rpc("forceRemove", json!([gid]));
        }
        let _ = self.rpc("removeDownloadResult", json!([gid]));
        result
    }

    fn monitor(&self, q: &Queue, job: &Job, gid: &Value) -> Result<()> {
        loop {
            if q.status(job.id)? == Status::Paused {
                let _ = self.rpc("pause", json!([gid]));
                q.wait(job.id)?;
                let _ = self.rpc("unpause", json!([gid]));
            }
            self.update_limit(q)?;
            let state = self.rpc(
                "tellStatus",
                json!([
                    gid,
                    [
                        "status",
                        "completedLength",
                        "totalLength",
                        "downloadSpeed",
                        "errorCode"
                    ]
                ]),
            )?;
            let n = |key: &str| {
                state[key]
                    .as_str()
                    .and_then(|s| s.parse().ok())
                    .or_else(|| state[key].as_u64())
                    .unwrap_or(0)
            };
            q.progress(
                job.id,
                Phase::Download,
                n("completedLength"),
                job.total.max(n("totalLength")),
                n("downloadSpeed"),
            );
            match state["status"].as_str() {
                Some("complete") => return Ok(()),
                Some("error" | "removed") => {
                    bail!("aria2-next 下载失败 (错误码 {})", n("errorCode"))
                }
                Some("paused") => {
                    self.rpc("unpause", json!([gid]))?;
                }
                _ => {}
            }
            thread::sleep(Duration::from_millis(250));
        }
    }
}

impl Drop for Aria {
    fn drop(&mut self) {
        if self.process.try_wait().ok().flatten().is_none() {
            let _ = self.rpc("forceShutdown", json!([]));
            for _ in 0..30 {
                if self.process.try_wait().ok().flatten().is_some() {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}
