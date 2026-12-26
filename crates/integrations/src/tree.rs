use anyhow::{Result, ensure};
use modelscope_client::{Client, FileEntry, Repo};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DavMount {
    pub target: String,
    pub source: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DavMapping {
    pub name: String,
    pub read_only: bool,
    pub folders: Vec<String>,
    pub mounts: Vec<DavMount>,
}

impl Default for DavMapping {
    fn default() -> Self {
        Self {
            name: String::new(),
            read_only: true,
            folders: vec![],
            mounts: vec![],
        }
    }
}

type SnapshotReader = Arc<dyn Fn(&str) -> Option<Vec<FileEntry>> + Send + Sync>;

#[derive(Clone)]
pub struct DavSource {
    pub client: Client,
    pub repo: Repo,
    pub public: bool,
    pub root: String,
    pub snapshot: Option<SnapshotReader>,
}

/// Logical path shared by the gateway, mapping editor and offline preview.
pub fn dav_source_path(repo: &Repo, public: bool, root: &str) -> String {
    if !public {
        return format!("{}s/{}", repo.kind, repo.id);
    }
    let root = root.trim_matches('/');
    let mut path = format!("public/{} [{}]", repo.id.replace('/', "@"), repo.kind);
    if !root.is_empty() {
        path.push_str(&format!(" [{}]", root.replace('/', "@")));
    }
    path
}

pub(crate) fn clean_path(value: &str) -> Result<&str> {
    let path = value.trim_matches('/');
    ensure!(
        path.len() <= 8192 && !path.contains('\\') && !path.chars().any(char::is_control),
        "Invalid path"
    );
    if !path.is_empty() {
        ensure!(
            path.split('/').all(|p| !matches!(p, "" | "." | "..")),
            "Invalid path"
        );
    }
    Ok(path)
}

fn builtin(path: &str) -> bool {
    matches!(
        path.split('/').next(),
        Some("models" | "datasets" | "public")
    )
}

fn virtual_path(value: &str) -> Result<String> {
    let path = clean_path(value)?;
    ensure!(
        !path.is_empty()
            && !path.contains([':', '*', '?', '"', '<', '>', '|'])
            && !path.split('/').any(|p| p.ends_with([' ', '.'])),
        "Invalid Windows WebDAV path"
    );
    Ok(path.to_string())
}

impl DavMapping {
    pub fn validate(&self) -> Result<()> {
        self.normalized().map(|_| ())
    }

    fn normalized(&self) -> Result<Self> {
        let name = virtual_path(&self.name)?;
        let key = name.to_lowercase();
        ensure!(
            !name.contains('/') && !builtin(&key) && key != "dav" && key != "api",
            "Invalid or reserved mapping name"
        );
        let mut output = Self {
            name,
            read_only: self.read_only,
            ..Default::default()
        };
        let mut keys = BTreeSet::new();
        for m in &self.mounts {
            let source = clean_path(&m.source)?;
            let target = virtual_path(&m.target)?;
            ensure!(
                builtin(source) && keys.insert(target.to_lowercase()),
                "Invalid source or duplicate mount"
            );
            output.mounts.push(DavMount {
                target,
                source: source.to_string(),
            });
        }
        output.folders = self
            .folders
            .iter()
            .map(|p| virtual_path(p))
            .collect::<Result<_>>()?;
        Ok(output)
    }
}

pub(crate) fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.into()
    } else if name.is_empty() {
        parent.into()
    } else {
        format!("{parent}/{name}")
    }
}

fn relative<'a>(path: &'a str, parent: &str) -> Option<&'a str> {
    if parent.is_empty() {
        return Some(path);
    }
    let suffix = path.strip_prefix(parent)?;
    if suffix.is_empty() {
        Some("")
    } else {
        suffix.strip_prefix('/')
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Meta {
    pub size: u64,
    pub dir: bool,
    pub modified: Option<OffsetDateTime>,
}
const DIR: Meta = Meta {
    dir: true,
    size: 0,
    modified: None,
};

type Index = BTreeMap<String, Meta>;
struct Cached {
    checked: Instant,
    revision: Option<String>,
    index: Arc<Index>,
}
struct Source {
    config: DavSource,
    cache: Mutex<Option<Cached>>,
    folders: Mutex<BTreeSet<String>>,
}

fn index_of(entries: Vec<FileEntry>) -> Index {
    let mut tree = BTreeMap::from([(String::new(), DIR)]);
    for entry in entries {
        let Ok(path) = clean_path(&entry.path) else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        let size = if entry.is_dir { 0 } else { entry.size };
        let modified = OffsetDateTime::parse(&entry.last_modified, &Rfc3339)
            .ok()
            .map(|t| t.to_offset(time::UtcOffset::UTC))
            .filter(|t| t.year() > 1970 && t.year() <= 9999);
        let node = tree.entry(path.into()).or_insert(Meta {
            size,
            dir: entry.is_dir,
            modified,
        });
        node.modified = node.modified.max(modified);
        let mut parent = path;
        while !parent.is_empty() {
            parent = parent.rsplit_once('/').map_or("", |(p, _)| p);
            let folder = tree.entry(parent.to_string()).or_insert(DIR);
            folder.size = folder.size.saturating_add(size);
            folder.modified = folder.modified.max(modified);
        }
    }
    tree
}

impl Source {
    fn index(&self) -> Result<Arc<Index>> {
        self.index_with(|| self.config.client.master_revision(&self.config.repo).ok())
    }

    fn index_with(&self, check: impl FnOnce() -> Option<String>) -> Result<Arc<Index>> {
        let mut cache = self.cache.lock().unwrap();
        if let Some(current) = &*cache
            && current.checked.elapsed() < Duration::from_secs(15)
        {
            return Ok(current.index.clone());
        }
        // Only trust a snapshot after the mounted client confirms access to that commit.
        let config = &self.config;
        let revision = config.snapshot.as_ref().and_then(|_| check());
        if let Some(current) = &mut *cache
            && revision.is_some()
            && current.revision == revision
        {
            current.checked = Instant::now();
            return Ok(current.index.clone());
        }
        *cache = None;
        let mut entries = match (&config.snapshot, revision.as_deref()) {
            (Some(read), Some(rev)) => match read(rev) {
                Some(files) => files,
                None => config.client.index_files(&config.repo, rev, &|_, _| {})?,
            },
            _ => config.client.list_files_with_dates(&config.repo)?,
        };
        for path in self.folders.lock().unwrap().iter() {
            entries.push(FileEntry {
                path: path.clone(),
                is_dir: true,
                ..Default::default()
            });
        }
        let index = Arc::new(index_of(entries));
        *cache = Some(Cached {
            checked: Instant::now(),
            revision,
            index: index.clone(),
        });
        Ok(index)
    }
}

pub(crate) struct Location<'a> {
    source: &'a Source,
    pub remote: String,
    pub writable: bool,
}

impl Location<'_> {
    pub fn source(&self) -> &DavSource {
        &self.source.config
    }
    pub fn invalidate(&self) {
        self.source.cache.lock().unwrap().take();
    }
    pub fn clear_folders(&self) {
        self.source
            .folders
            .lock()
            .unwrap()
            .retain(|p| relative(p, &self.remote).is_none());
        self.invalidate();
    }
    pub fn mkdir(&self) {
        self.source
            .folders
            .lock()
            .unwrap()
            .insert(self.remote.clone());
        self.invalidate();
    }
}

pub(crate) struct Tree {
    sources: BTreeMap<String, Source>,
    aliases: BTreeMap<String, (String, bool)>,
    folders: BTreeSet<String>,
}

impl Tree {
    pub fn new(configs: Vec<DavSource>, mappings: &[DavMapping]) -> Result<Self> {
        let mut tree = Self {
            sources: BTreeMap::new(),
            aliases: BTreeMap::new(),
            folders: ["models", "datasets", "public"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        };
        let mut names = BTreeSet::new();
        for mapping in mappings {
            let m = mapping.normalized()?;
            ensure!(
                names.insert(m.name.to_lowercase()),
                "Duplicate WebDAV mapping"
            );
            tree.folders.insert(m.name.clone());
            for folder in &m.folders {
                tree.folders.insert(join(&m.name, folder));
            }
            for mount in m.mounts {
                tree.aliases
                    .insert(join(&m.name, &mount.target), (mount.source, m.read_only));
            }
        }
        for mut config in configs {
            let repo = &config.repo;
            ensure!(
                matches!(repo.kind.as_str(), "dataset" | "model")
                    && clean_path(&repo.id)?.split('/').count() == 2,
                "Invalid repository"
            );
            config.root = clean_path(&config.root)?.to_string();
            if config.public {
                // Public trees must never inherit credentials from another view of the same repository.
                config.client = Client::public();
            }
            let key = dav_source_path(repo, config.public, &config.root);
            tree.sources.entry(key).or_insert_with(|| Source {
                config,
                cache: Mutex::new(None),
                folders: Mutex::new(BTreeSet::new()),
            });
        }
        Ok(tree)
    }

    fn translate(&self, path: &str) -> (String, bool) {
        self.aliases
            .iter()
            .filter_map(|(target, (source, ro))| {
                relative(path, target)
                    .map(|suffix| (target.len(), join(source, suffix), *ro || suffix.is_empty()))
            })
            .max_by_key(|item| item.0)
            .map_or_else(|| (path.to_string(), false), |(_, source, ro)| (source, ro))
    }

    pub fn locate(&self, path: &str) -> Option<Location<'_>> {
        let (builtin, ro) = self.translate(path);
        let depth = if builtin.starts_with("public/") { 2 } else { 3 };
        let prefix = builtin.split('/').take(depth).collect::<Vec<_>>().join("/");
        let source = self.sources.get(&prefix)?;
        let suffix = relative(&builtin, &prefix)?;
        Some(Location {
            source,
            remote: join(&source.config.root, suffix),
            writable: !suffix.is_empty() && !source.config.public && !ro,
        })
    }

    // Restrict deletion and relocation to a path *inside* an explicitly
    // writable mapping. Alias roots and folders hiding nested mounts are not
    // repository objects, and operating on them could affect unseen children.
    pub fn mutable_alias(&self, path: &str) -> Option<Location<'_>> {
        if builtin(path)
            || self
                .aliases
                .keys()
                .chain(self.folders.iter())
                .any(|key| relative(key, path).is_some())
        {
            return None;
        }
        self.locate(path).filter(|loc| loc.writable)
    }

    fn roots(&self) -> impl Iterator<Item = &String> {
        self.folders
            .iter()
            .chain(self.sources.keys())
            .chain(self.aliases.keys())
    }

    pub fn stat(&self, path: &str) -> Result<Option<Meta>> {
        if let Some(location) = self.locate(path) {
            let actual = location.source.index()?.get(&location.remote).copied();
            if actual.is_some() {
                return Ok(actual);
            }
        }
        let (builtin, _) = self.translate(path);
        Ok(self
            .roots()
            .any(|key| relative(key, &builtin).is_some() || relative(key, path).is_some())
            .then_some(DIR))
    }

    pub fn children(&self, path: &str) -> Result<Index> {
        let (builtin, _) = self.translate(path);
        let mut nodes = Index::new();
        if let Some(location) = self.locate(path) {
            let index = location.source.index()?;
            let prefix = if location.remote.is_empty() {
                String::new()
            } else {
                format!("{}/", location.remote)
            };
            for (key, meta) in index.range(prefix.clone()..) {
                let Some(name) = key.strip_prefix(&prefix) else {
                    break;
                };
                if !name.is_empty() && !name.contains('/') {
                    nodes.insert(name.to_string(), *meta);
                }
            }
        }
        for key in self.roots() {
            let Some(tail) = relative(key, path).or_else(|| relative(key, &builtin)) else {
                continue;
            };
            let name = tail.split('/').next().unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let child = join(path, name);
            let meta = if self.aliases.contains_key(&child) {
                self.stat(&child)?.unwrap_or(DIR)
            } else if let Some(location) = self.locate(&child) {
                // Listing the public pool must not load every remote repository.
                location
                    .source
                    .cache
                    .try_lock()
                    .ok()
                    .and_then(|cache| cache.as_ref()?.index.get(&location.remote).copied())
                    .unwrap_or(DIR)
            } else {
                DIR
            };
            nodes.insert(name.to_string(), meta);
        }
        Ok(nodes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<FileEntry> {
        [("a/b/c.txt", 3), ("a/bb/other.zip", 7), ("one", 4)]
            .into_iter()
            .map(|(path, size)| FileEntry {
                path: path.into(),
                size,
                last_modified: format!("2026-11-{size:02}T03:00:00Z"),
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn mapping_and_nested_alias() -> Result<()> {
        let source = DavSource {
            client: Client::public(),
            repo: Repo::new("user/files", "dataset"),
            public: false,
            root: String::new(),
            snapshot: Some(Arc::new(|_| Some(files()))),
        };
        let mapping = DavMapping {
            name: "media".into(),
            mounts: vec![
                DavMount {
                    target: "folder".into(),
                    source: "/datasets/user/files/a/b".into(),
                },
                DavMount {
                    target: "folder/extra".into(),
                    source: "datasets/user/files/one".into(),
                },
            ],
            ..Default::default()
        };
        let tree = Tree::new(vec![source], &[mapping])?;
        let loc = tree.locate("media/folder/c.txt").unwrap();
        loc.source.index_with(|| Some("v1".into()))?;
        assert_eq!(loc.remote, "a/b/c.txt");
        assert!(!loc.writable);
        let list = tree.children("media/folder")?;
        assert_eq!(list.len(), 2);
        assert_eq!(list["extra"].size, 4);
        assert_eq!(list["extra"].modified.unwrap().day(), 4);
        assert_eq!(
            tree.stat("media/folder")?.unwrap().modified.unwrap().day(),
            3
        );
        assert_eq!(
            tree.stat("datasets/user/files")?
                .unwrap()
                .modified
                .unwrap()
                .day(),
            7
        );
        assert_eq!(
            tree.children("datasets/user")?["files"]
                .modified
                .unwrap()
                .day(),
            7
        );
        assert_eq!(tree.stat("datasets/user/files/a")?.unwrap().size, 10);
        assert!(tree.stat("media/folder/other.zip")?.is_none());
        assert!(tree.locate("datasets/user/files/a").unwrap().writable);
        Ok(())
    }

    #[test]
    fn gateway_revalidates_expired_trees_and_discards_invalidated_entries() -> Result<()> {
        let source = DavSource {
            client: Client::public(),
            repo: Repo::new("user/files", "dataset"),
            public: true,
            root: "a/b".into(),
            snapshot: Some(Arc::new(|rev| {
                let mut entries = files();
                if rev == "v2" {
                    entries[0].path = "a/b/new.txt".into();
                }
                Some(entries)
            })),
        };
        let path = dav_source_path(&source.repo, true, &source.root);
        let tree = Tree::new(vec![source], &[])?;
        let loc = tree.locate(&path).unwrap();
        let src = loc.source;
        let expire = || {
            src.cache.lock().unwrap().as_mut().unwrap().checked -= Duration::from_secs(16);
        };
        let first = src.index_with(|| Some("v1".into()))?;
        let warm = src.index_with(|| panic!("hot requests must not access the network"))?;
        assert!(Arc::ptr_eq(&first, &warm));
        expire();
        let checked = src.index_with(|| Some("v1".into()))?;
        assert!(Arc::ptr_eq(&first, &checked));
        expire();
        let changed = src.index_with(|| Some("v2".into()))?;
        assert!(!Arc::ptr_eq(&first, &changed));
        let children = tree.children(&path)?;
        assert_eq!(children.len(), 1);
        assert!(children.contains_key("new.txt"));
        loc.invalidate();
        let rebuilt = src.index_with(|| Some("v2".into()))?;
        assert!(!Arc::ptr_eq(&changed, &rebuilt));
        Ok(())
    }

    #[test]
    fn directory_times_preserve_newest_child_and_ignore_epoch() {
        let mut entries = files();
        entries.push(FileEntry {
            path: "a".into(),
            is_dir: true,
            last_modified: "1970-01-01T00:00:00Z".into(),
            ..Default::default()
        });
        entries.push(FileEntry {
            path: "other".into(),
            last_modified: "1970-01-01T00:00:00Z".into(),
            ..Default::default()
        });
        let index = index_of(entries);
        assert_eq!(index["a"].modified.unwrap().day(), 7);
        assert_eq!(index["a/b"].modified.unwrap().day(), 3);
        assert_eq!(index[""].modified.unwrap().day(), 7);
        assert!(index["other"].modified.is_none());
    }

    #[test]
    fn malformed_paths() {
        for path in ["a/../b", "folder/.", "a\\b", "a//b", "a\nb"] {
            assert!(clean_path(path).is_err());
        }
        for name in ["", "dav", "Public", "d/e", "path.", "x:y"] {
            assert!(
                DavMapping {
                    name: name.into(),
                    ..Default::default()
                }
                .validate()
                .is_err()
            );
        }
    }
}
