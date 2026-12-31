//! Blocking ModelScope client. Run network calls on a worker thread.
use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    Method, Url,
    blocking::{Client as Http, RequestBuilder, Response},
    header::HeaderValue,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    sync::{Mutex, OnceLock},
    time::Duration,
};

mod copy;
mod dates;
mod git;
mod resumable;
mod upload;

pub use copy::{CopyOptions, CopyReport};
pub use resumable::{BatchUploadReport, MULTIPART_THRESHOLD};

const HOST: &str = "https://www.modelscope.cn";
static WRITES: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Repo {
    pub id: String,
    pub kind: String,
    pub visibility: String,
    pub updated: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RevisionInfo {
    pub name: String,
    /// `branch` or `tag`
    pub kind: String,
    pub created_at: i64,
    pub commit_id: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoMeta {
    pub display_name: String,
    pub description: String,
    pub private: bool,
    pub gated: bool,
    pub file_size: u64,
    pub downloads: u64,
    pub license: String,
    pub created_at: String,
    pub last_modified: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CommitInfo {
    pub id: String,
    pub timestamp: i64,
    pub subject: String,
    pub paths: Vec<String>,
}

impl Repo {
    pub fn new(id: &str, kind: &str) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
            ..Self::default()
        }
    }

    fn segment(&self) -> Result<String> {
        ensure!(
            matches!(self.kind.as_str(), "model" | "dataset"),
            "无效仓库类型"
        );
        ensure!(
            self.id.split('/').count() == 2 && !self.id.contains(['?', '#', '%']),
            "无效仓库名"
        );
        check_path(&self.id)?;
        Ok(format!("{}s/{}", self.kind, self.id))
    }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub blob_id: String,
    pub is_dir: bool,
    pub lfs: bool,
    pub last_modified: String,
}

#[derive(Clone)]
enum Auth {
    Public,
    Token(String),
}

#[derive(Clone)]
pub struct Client {
    auth: Auth,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Client(..)")
    }
}

fn check_path(path: &str) -> Result<()> {
    ensure!(
        !path.contains('\\')
            && !path.chars().any(char::is_control)
            && path
                .split('/')
                .all(|s| !matches!(s, "" | ".." | ".") && !s.eq_ignore_ascii_case(".git")),
        "无效的仓库相对路径"
    );
    Ok(())
}

fn http() -> Result<&'static Http> {
    static HTTP: OnceLock<Http> = OnceLock::new();
    if let Some(client) = HTTP.get() {
        return Ok(client);
    }
    let client = Http::builder()
        .user_agent(concat!("ModelScope-Manager/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    Ok(HTTP.get_or_init(|| client))
}

fn checked(body: Value) -> Result<Value> {
    let code = body.get("Code").or_else(|| body.get("code"));
    if body["Success"] == false
        || body["success"] == false
        || code.is_some_and(|c| c != 200 && c != "200" && c != 0 && c != "0" && !c.is_null())
    {
        let msg = string_field(&body, &["Message", "message", "error"]);
        bail!("ModelScope 请求失败：{msg}");
    }
    ensure!(
        body.is_object() || body.is_array(),
        "ModelScope 响应格式不正确"
    );
    Ok(body)
}

fn response_json(response: Response) -> Result<Value> {
    let status = response.status();
    if status.as_u16() == 403 {
        bail!("权限不足，请检查仓库授权，写入需 Write 或 Admin Token (HTTP 403)");
    }
    if status.as_u16() == 401 {
        bail!("Token 无效或已过期 (HTTP 401)");
    }
    let body = response
        .json::<Value>()
        .with_context(|| format!("ModelScope 返回非 JSON 响应 ({status})"))?;
    let body = checked(body)?;
    ensure!(status.is_success(), "ModelScope HTTP {status}");
    Ok(body)
}

fn data(body: &Value) -> &Value {
    body.get("Data")
        .or_else(|| body.get("data"))
        .unwrap_or(body)
}

fn string_field(body: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|k| body[*k].as_str().filter(|s| !s.is_empty()))
        .unwrap_or_default()
        .to_owned()
}

fn unix_date(seconds: i64) -> Option<String> {
    let t = time::OffsetDateTime::from_unix_timestamp(seconds).ok()?;
    (t.year() > 1970)
        .then_some(t)?
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

fn parse_date(date: &Value) -> Option<String> {
    if let Some(n) = date.as_i64().or_else(|| date.as_str()?.parse().ok()) {
        return unix_date(if n >= 1_000_000_000_000 { n / 1_000 } else { n });
    }
    let t = time::OffsetDateTime::parse(
        date.as_str()?,
        &time::format_description::well_known::Rfc3339,
    )
    .ok()?;
    unix_date(t.unix_timestamp())
}

fn entry(item: &Value) -> Result<FileEntry> {
    let path = string_field(item, &["Path", "path"]);
    check_path(&path)?;
    let last_modified = ["CommittedDate", "last_modified"]
        .iter()
        .find_map(|k| parse_date(&item[*k]))
        .unwrap_or_default();
    let lfs = item.get("Lfs").or_else(|| item.get("lfs"));
    Ok(FileEntry {
        path,
        size: item
            .get("Size")
            .or_else(|| item.get("size"))
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        sha256: string_field(item, &["Sha256", "sha256"]),
        blob_id: string_field(item, &["BlobId", "blob_id"]),
        is_dir: matches!(
            string_field(item, &["Type", "type"]).as_str(),
            "tree" | "dir" | "directory" | "folder"
        ),
        lfs: item["IsLFS"] == true
            || item["is_lfs"] == true
            || lfs.is_some_and(|v| v == true || v.is_object()),
        last_modified,
    })
}

impl Client {
    pub fn public() -> Self {
        Self { auth: Auth::Public }
    }

    pub fn token(token: &str) -> Self {
        Self {
            auth: Auth::Token(token.trim().into()),
        }
    }

    pub fn download_headers(&self, url: &str) -> Result<Vec<(String, String)>> {
        let url = Url::parse(url)?;
        let host = url.host_str().unwrap_or_default();
        if url.scheme() != "https"
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || !(host == "modelscope.cn" || host.ends_with(".modelscope.cn"))
        {
            return Ok(Vec::new());
        }
        let headers = match &self.auth {
            Auth::Public => vec![],
            Auth::Token(t) => {
                ensure!(!t.is_empty() && !t.contains(';'), "无效令牌");
                vec![
                    ("Authorization".into(), format!("Bearer {t}")),
                    ("Cookie".into(), format!("m_session_id={t}")),
                ]
            }
        };
        for (_, value) in &headers {
            HeaderValue::from_str(value).context("身份凭据格式不正确")?;
        }
        Ok(headers)
    }

    fn request(&self, method: Method, url: &str) -> Result<RequestBuilder> {
        let mut request = http()?.request(method, url);
        for (name, value) in self.download_headers(url)? {
            if name == "Cookie" && url.starts_with("https://www.modelscope.cn/openapi/") {
                continue;
            }
            let mut value = HeaderValue::from_str(&value)?;
            value.set_sensitive(true);
            request = request.header(name, value);
        }
        Ok(request)
    }

    pub fn whoami(&self) -> Result<String> {
        self.require_auth()?;
        let endpoint = "openapi/v1/users/me";
        let body = response_json(
            self.request(Method::GET, &format!("{HOST}/{endpoint}"))?
                .send()?,
        )?;
        let user = string_field(
            data(&body),
            &[
                "username",
                "user_name",
                "Username",
                "UserName",
                "preferred_username",
                "name",
            ],
        );
        ensure!(!user.is_empty(), "无法读取用户名，请重新登录");
        Ok(user)
    }

    pub fn list_repos(&self) -> Result<Vec<Repo>> {
        let owner = self.whoami()?;
        let mut repos = Vec::new();
        for kind in ["model", "dataset"] {
            let plural = format!("{kind}s");
            for page in 1.. {
                ensure!(page <= 60, "ModelScope 仅支持列出前 3000 个仓库");
                let request = self.request(Method::GET, &format!("{HOST}/openapi/v1/{plural}"))?;
                let body = response_json(
                    request
                        .query(&[
                            ("owner", owner.as_str()),
                            ("page_size", "50"),
                            ("page_number", &page.to_string()),
                        ])
                        .send()?,
                )?;
                let d = data(&body);
                let items = d
                    .get(&plural)
                    .or_else(|| d.get("items"))
                    .and_then(Value::as_array)
                    .context("仓库列表响应格式不正确")?;
                for item in items {
                    let mut id = string_field(item, &["id", "repo_id"]);
                    if !id.contains('/') {
                        let name = string_field(item, &["name", "repo_name"]);
                        ensure!(!name.is_empty(), "未取得仓库名称");
                        id = format!("{owner}/{name}");
                    }
                    repos.push(Repo {
                        id,
                        kind: kind.to_owned(),
                        visibility: if item["private"] == true || item["visibility"] == "private" {
                            "private"
                        } else {
                            "public"
                        }
                        .into(),
                        updated: string_field(item, &["last_modified", "updated_at"]),
                    });
                }
                if items.len() < 50
                    || d["total_count"]
                        .as_u64()
                        .is_some_and(|total| page * 50 >= total)
                {
                    break;
                }
            }
        }
        Ok(repos)
    }

    fn tree_page(
        &self,
        repo: &Repo,
        revision: &str,
        page: u64,
        root: &str,
        recursive: bool,
        timeout: Option<Duration>,
    ) -> Result<(Vec<FileEntry>, Option<u64>)> {
        let dataset = repo.kind == "dataset";
        let endpoint = if dataset { "tree" } else { "files" };
        let url = format!("{HOST}/api/v1/{}/repo/{endpoint}", repo.segment()?);
        let mut request = self.request(Method::GET, &url)?.query(&[
            ("Revision", revision),
            ("Recursive", if recursive { "True" } else { "False" }),
        ]);
        if let Some(timeout) = timeout {
            request = request.timeout(timeout);
        }
        if !root.is_empty() {
            request = request.query(&[("Root", root)]);
        }
        if dataset {
            request = request.query(&[("PageNumber", page), ("PageSize", 3000)]);
        }
        let body = response_json(request.send()?)?;
        let d = data(&body);
        let total = d["TotalCount"]
            .as_u64()
            .or_else(|| body["TotalCount"].as_u64());
        let items = d
            .get("Files")
            .or_else(|| d.get("files"))
            .unwrap_or(d)
            .as_array()
            .context("文件列表响应格式不正确")?;
        Ok((items.iter().map(entry).collect::<Result<_>>()?, total))
    }

    pub fn list_files(&self, repo: &Repo) -> Result<Vec<FileEntry>> {
        self.list_files_at(repo, "master")
    }

    /// List all files at a branch, tag, or commit without changing any state.
    pub fn list_files_at(&self, repo: &Repo, revision: &str) -> Result<Vec<FileEntry>> {
        self.list_tree(repo, revision, "", true)
    }

    /// Fetch one level of a repository without walking its descendants.
    pub fn list_children_at(
        &self,
        repo: &Repo,
        revision: &str,
        root: &str,
    ) -> Result<Vec<FileEntry>> {
        if !root.is_empty() {
            check_path(root)?;
        }
        self.list_tree(repo, revision, root, false)
    }

    fn list_tree(
        &self,
        repo: &Repo,
        revision: &str,
        root: &str,
        recursive: bool,
    ) -> Result<Vec<FileEntry>> {
        check_revision(revision)?;
        let mut entries = BTreeMap::new();
        for page in 1.. {
            let (items, total) = self.tree_page(repo, revision, page, root, recursive, None)?;
            let count = items.len();
            let previous = entries.len();
            for item in items {
                entries.insert(item.path.clone(), item);
            }
            if repo.kind != "dataset" || total.map_or(count < 3000, |n| n <= entries.len() as u64) {
                break;
            }
            ensure!(
                previous < entries.len(),
                "数据集分页返回重复或空页面，列表不完整"
            );
        }
        Ok(entries.into_values().collect())
    }

    pub fn download_url(&self, repo: &Repo, path: &str) -> Result<String> {
        self.download_url_at(repo, path, "master")
    }

    pub fn download_url_at(&self, repo: &Repo, path: &str, revision: &str) -> Result<String> {
        check_revision(revision)?;
        check_path(path)?;
        let mut url = Url::parse(&format!("{HOST}/api/v1/{}/repo", repo.segment()?))?;
        url.query_pairs_mut()
            .append_pair("Revision", revision)
            .append_pair("FilePath", path);
        Ok(url.into())
    }

    /// Branches and tags exposed by the legacy revision endpoint.
    pub fn revisions(&self, repo: &Repo) -> Result<Vec<RevisionInfo>> {
        let url = format!("{HOST}/api/v1/{}/revisions", repo.segment()?);
        let body = response_json(self.request(Method::GET, &url)?.send()?)?;
        let map = data(&body)
            .get("RevisionMap")
            .cloned()
            .unwrap_or(Value::Null);
        let mut revisions = Vec::new();
        for (key, kind) in [("Branches", "branch"), ("Tags", "tag")] {
            let Some(items) = map.get(key).and_then(Value::as_array) else {
                continue;
            };
            for item in items {
                let name = string_field(item, &["Revision", "Name", "name", "TagName"]);
                if name.is_empty() {
                    continue;
                }
                revisions.push(RevisionInfo {
                    name,
                    kind: kind.into(),
                    created_at: item["CreatedAt"]
                        .as_i64()
                        .or_else(|| item["created_at"].as_i64())
                        .unwrap_or(0),
                    commit_id: string_field(item, &["CommitId", "commit_id", "Sha", "sha"]),
                });
            }
        }
        Ok(revisions)
    }

    /// Public repository metadata from the OpenAPI surface.
    pub fn repo_meta(&self, repo: &Repo) -> Result<RepoMeta> {
        let url = format!("{HOST}/openapi/v1/{}", repo.segment()?);
        let body = response_json(self.request(Method::GET, &url)?.send()?)?;
        let d = data(&body);
        Ok(RepoMeta {
            display_name: string_field(d, &["display_name", "name"]),
            description: string_field(d, &["description"]),
            private: d["private"] == true,
            gated: d["gated"] == true,
            file_size: d["file_size"].as_u64().unwrap_or_default(),
            downloads: d["downloads"].as_u64().unwrap_or_default(),
            license: string_field(d, &["license"]),
            created_at: string_field(d, &["created_at"]),
            last_modified: string_field(d, &["last_modified"]),
        })
    }

    fn require_auth(&self) -> Result<()> {
        ensure!(
            !matches!(self.auth, Auth::Public),
            "公共仓库只读，请使用具有写权限的账户登录"
        );
        Ok(())
    }

    fn commit(&self, repo: &Repo, message: &str, actions: &[Value]) -> Result<()> {
        let url = format!("{HOST}/api/v1/repos/{}/commit/master", repo.segment()?);
        let body = response_json(
            self.request(Method::POST, &url)?
                .json(&json!({"commit_message":message,"actions":actions}))
                .send()?,
        )?;
        ensure!(
            body["Success"] == true
                || body["success"] == true
                || body["Code"] == 200
                || body["Code"] == "200",
            "服务端未确认提交成功，请刷新仓库"
        );
        Ok(())
    }

    pub fn delete(&self, repo: &Repo, paths: &[String]) -> Result<()> {
        self.require_auth()?;
        let mut seen = HashSet::new();
        for path in paths {
            check_path(path)?;
            ensure!(seen.insert(path), "不能重复删除同一路径");
        }
        ensure!(!paths.is_empty(), "请选择要删除的文件");
        let _guard = WRITES.lock().map_err(|_| anyhow::anyhow!("提交锁不可用"))?;
        for (n, batch) in paths.chunks(100).enumerate() {
            if let Err(err) = self.delete_batch(repo, batch) {
                bail!("删除失败，已完成 {} 个文件，请刷新仓库。{err:#}", n * 100);
            }
        }
        Ok(())
    }

    fn delete_batch(&self, repo: &Repo, paths: &[String]) -> Result<()> {
        let url = format!("{HOST}/openapi/v1/{}/files", repo.segment()?);
        let body = response_json(self.request(Method::DELETE, &url)?
            .json(&json!({"file_paths":paths,"revision":"master","commit_message":"Delete files via ModelScope Manager"})).send()?)?;
        ensure!(
            body["success"] == true || data(&body)["commit_sha"].is_string(),
            "服务端未确认删除成功，请刷新仓库"
        );
        Ok(())
    }
}

fn check_revision(revision: &str) -> Result<()> {
    ensure!(
        !revision.is_empty()
            && revision.len() <= 200
            && !revision.contains(['\\', '\0', ' ', '\t', '\n', '\r', '?', '#', '%'])
            && !revision.split('/').any(|s| matches!(s, "" | "." | "..")),
        "无效的版本引用"
    );
    Ok(())
}

fn delete_action(path: &str) -> Value {
    json!({"action":"delete","type":"normal","path":path,"size":0,"content":"","sha256":"","encoding":""})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_metadata_shape() {
        let raw = json!({
            "Type":"blob", "Path":"weights/model.safetensors", "IsLFS":true,
            "Size":988097824, "CommittedDate":1726437558
        });
        let item = entry(&raw).unwrap();
        assert!(item.lfs);
        assert!(!item.is_dir);
        assert_eq!(item.size, 988097824);
        assert!(item.last_modified.starts_with("2024-"));
        assert!(checked(json!({"Code":400,"Message":"failure"})).is_err());
        assert!(checked(json!({"success":false})).is_err());
    }

    #[test]
    fn public_read_only_and_scoped_auth() {
        let repo = Repo::new("u/name", "model");
        let public = Client::public();
        assert!(public.delete(&repo, &["test".into()]).is_err());
        assert!(public.download_url(&repo, "../bad").is_err());
        assert!(
            public
                .download_url(&Repo::new("u/%2e%2e", "dataset"), "a")
                .is_err()
        );
        let url = public.download_url(&repo, "文件 name/&+?#.bin").unwrap();
        let parsed = Url::parse(&url).unwrap();
        assert_eq!(parsed.query_pairs().last().unwrap().1, "文件 name/&+?#.bin");
        let client = Client::token("secret");
        assert_eq!(client.download_headers(&url).unwrap().len(), 2);
        for url in [
            "https://modelscope.cn.example.org/",
            "https://othermodelscope.cn/",
            "http://modelscope.cn",
            "https://modelscope.cn:8080",
        ] {
            assert!(client.download_headers(url).unwrap().is_empty());
        }
        assert!(!format!("{client:?}").contains("secret"));
        assert!(Client::token("one\r\ntwo").download_headers(&url).is_err());
    }

    #[test]
    #[ignore = "read-only network test against public ModelScope repositories"]
    fn public_smoke() -> Result<()> {
        let client = Client::public();
        let dataset = client.list_files(&Repo::new("ARXChem/Software-List", "dataset"))?;
        assert!(
            dataset
                .iter()
                .any(|e| e.path.starts_with("ModelScope-Manager/"))
        );
        let model = client.list_files(&Repo::new("Qwen/Qwen2.5-0.5B", "model"))?;
        assert!(
            model
                .iter()
                .any(|e| e.path == "model.safetensors" && e.lfs && e.sha256.len() == 64)
        );
        Ok(())
    }
}
