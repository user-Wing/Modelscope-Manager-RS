use super::*;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Access {
    None,
    Read,
    Upload,
    Write,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Root,
    Group,
    Repository,
    Mapping,
    Link,
    Folder,
    Parent,
    MissingSource,
    MissingAccount,
    Duplicate,
    Drive,
}

pub(super) struct Node {
    pub path: String,
    pub kind: Kind,
    pub access: Access,
    pub source: String,
    pub edit: Option<(usize, usize)>,
    pub branch: bool,
    pub letters: String,
}

impl Node {
    fn new(path: &str, kind: Kind, access: Access, source: String) -> Self {
        Self {
            path: path.into(),
            kind,
            access,
            source,
            edit: None,
            branch: false,
            letters: String::new(),
        }
    }

    pub fn depth(&self) -> usize {
        if self.path.is_empty() {
            0
        } else {
            self.path.split('/').count()
        }
    }

    pub fn url(&self, host: &str) -> String {
        format!("{host}/dav/{}", integration::encode_dav_path(&self.path))
    }
}

fn rights(public: bool, read_only: bool, builtin: bool) -> Access {
    if public || read_only {
        Access::Read
    } else if builtin {
        Access::Upload
    } else {
        Access::Write
    }
}

pub(super) fn build(
    config: &Config,
    host: &str,
    drives: impl IntoIterator<Item = (char, String)>,
) -> Vec<Node> {
    let mut nodes = HashMap::<String, Node>::new();
    let mut push = |node: Node| {
        nodes.insert(node.path.clone(), node);
    };
    push(Node::new(
        "",
        Kind::Root,
        Access::None,
        format!("{host}/dav/"),
    ));
    for group in ["models", "datasets", "public"] {
        let access = if group == "public" {
            Access::Read
        } else {
            Access::None
        };
        push(Node::new(
            group,
            Kind::Group,
            access,
            format!("{host}/dav/{group}/"),
        ));
    }

    let accounts: HashMap<_, _> = config.accounts.iter().map(|a| (&a.id, &a.label)).collect();
    let mut sources = BTreeMap::new();
    // Tree::new keeps the first source for each public or account repository path.
    for mount in &config.mounts {
        let key = source_path(mount);
        let entry = sources.entry(key).or_insert((mount, 0usize));
        entry.1 += 1;
    }
    for (path, (mount, count)) in &sources {
        let account = accounts.get(&mount.account);
        let mut origin = join(&mount.repo.id, &mount.root);
        if let Some(label) = account {
            origin = format!("{label}  ·  {origin}");
        }
        let (kind, access) = if !mount.public() && account.is_none() {
            (Kind::MissingAccount, Access::None)
        } else {
            (
                if *count > 1 {
                    Kind::Duplicate
                } else {
                    Kind::Repository
                },
                rights(mount.public(), false, true),
            )
        };
        push(Node::new(path, kind, access, origin));
    }

    for (mi, mapping) in config.mappings.iter().enumerate() {
        let root = mapping.name.trim_matches('/');
        let mut top = Node::new(
            root,
            Kind::Mapping,
            rights(false, mapping.read_only, false),
            mapping_url(host, root),
        );
        top.edit = Some((mi, 0));
        push(top);
        for (i, folder) in mapping.folders.iter().enumerate() {
            let mut node = Node::new(
                &join(root, folder),
                Kind::Folder,
                Access::None,
                String::new(),
            );
            node.edit = Some((mi, mapping.mounts.len() + i));
            push(node);
        }
        for (i, mount) in mapping.mounts.iter().enumerate() {
            let source = mount.source.trim_matches('/');
            let path = join(root, &mount.target);
            let public = source == "public" || source.starts_with("public/");
            let depth = if public { 2 } else { 3 };
            let prefix = source.split('/').take(depth).collect::<Vec<_>>().join("/");
            let mut node = Node::new(
                &path,
                Kind::Link,
                rights(public, mapping.read_only, false),
                format!("/{source}"),
            );
            node.edit = Some((mi, i));
            if let Some((origin, _)) = sources.get(&prefix) {
                if !origin.public() && !accounts.contains_key(&origin.account) {
                    node.kind = Kind::MissingAccount;
                    node.access = Access::None;
                }
            } else {
                // A mapping can point to an entire namespace or account, in which
                // case the gateway exposes each matching repository underneath.
                let mut found = matches!(source, "public" | "models" | "datasets");
                let start = format!("{source}/");
                for (key, (origin, _)) in sources
                    .range(start.clone()..)
                    .take_while(|(key, _)| key.starts_with(&start))
                {
                    found = true;
                    let target = join(&mount.target, &key[start.len()..]);
                    if mapping.mounts.iter().any(|nested| {
                        let n = nested.target.trim_matches('/');
                        inside(n, mount.target.trim_matches('/'))
                            && (target == n || inside(&target, n))
                    }) {
                        continue;
                    }
                    let mut child = Node::new(
                        &join(root, &target),
                        Kind::Repository,
                        node.access,
                        format!("/{key}"),
                    );
                    if !origin.public() && !accounts.contains_key(&origin.account) {
                        child.kind = Kind::MissingAccount;
                        child.access = Access::None;
                    }
                    child.edit = node.edit;
                    push(child);
                }
                if !found {
                    node.kind = Kind::MissingSource;
                    node.access = Access::None;
                }
            }
            push(node);
        }
    }
    for (letter, path) in drives {
        let node = nodes
            .entry(path.clone())
            .or_insert_with(|| Node::new(&path, Kind::Drive, Access::None, String::new()));
        node.letters.push_str(&format!("{letter}: "));
    }
    // Build parents independently of insertion order; a mount can itself be a parent.
    for path in nodes.keys().cloned().collect::<Vec<_>>() {
        let mut current = path.as_str();
        while !current.is_empty() {
            let next = parent(current);
            let node = nodes
                .entry(next.into())
                .or_insert_with(|| Node::new(next, Kind::Parent, Access::None, String::new()));
            if node.branch {
                break;
            }
            node.branch = true;
            current = next;
        }
    }
    let mut rows: Vec<_> = nodes.into_values().collect();
    // Keep custom mappings visible even with hundreds of account repositories.
    let rank = |key: &str| match key.split('/').next() {
        Some("") => 0,
        Some("models") => 2,
        Some("datasets") => 3,
        Some("public") => 4,
        _ => 1,
    };
    rows.sort_by(|a, b| {
        rank(&a.path)
            .cmp(&rank(&b.path))
            .then_with(|| a.path.split('/').cmp(b.path.split('/')))
    });
    rows
}

pub(super) fn visible(mut rows: Vec<Node>, collapsed: &HashSet<String>) -> Vec<Node> {
    let mut hidden = None;
    rows.retain(|node| {
        let depth = node.depth();
        if hidden.is_some_and(|limit| depth > limit) {
            return false;
        }
        hidden = (node.branch && collapsed.contains(&node.path)).then_some(depth);
        true
    });
    rows
}
