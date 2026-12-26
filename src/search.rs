use super::*;

fn load_index(
    data: &Path,
    mounts: Vec<Mount>,
    tags: std::collections::HashMap<String, String>,
) -> Result<Vec<Hit>> {
    let mut index = Vec::new();
    for m in mounts {
        let mut files = cache(data, &m, None)?;
        tree(&mut files, &m.root);
        let key = m.key();
        let mount = Arc::new(m);
        for file in files {
            let tag = if tags.is_empty() {
                String::new()
            } else {
                tags.get(&format!("{key}:{}", file.path))
                    .cloned()
                    .unwrap_or_default()
            };
            index.push(Hit {
                mount: mount.clone(),
                file,
                tag,
            });
        }
    }
    Ok(index)
}

fn matching(rows: &[Hit], query: &str, column: usize, desc: bool) -> Vec<usize> {
    let terms = data::search(query);
    if terms.is_empty() {
        return vec![];
    }
    let mut hits: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, h)| {
            let f = &h.file;
            let name = basename(&f.path);
            terms.iter().all(|(key, pattern)| {
                pattern.is_match(match key.as_str() {
                    "path" => &f.path,
                    "repo" => &h.mount.repo.id,
                    "type" => file_type(f),
                    "tag" => &h.tag,
                    "ext" => name.rsplit_once('.').map(|x| x.1).unwrap_or(""),
                    _ => name,
                })
            })
        })
        .map(|(i, _)| i)
        .collect();
    match column {
        0 => hits.sort_by_cached_key(|&i| basename(&rows[i].file.path).to_lowercase()),
        1 => hits.sort_by_key(|&i| rows[i].file.size),
        2 => hits.sort_by_key(|&i| file_type(&rows[i].file)),
        3 => hits.sort_by_key(|&i| &rows[i].mount.repo.id),
        _ => hits.sort_by_key(|&i| &rows[i].file.path),
    }
    if desc {
        hits.reverse();
    }
    hits
}

impl Manager {
    pub(super) fn search_hit(&self, pos: usize) -> Option<Hit> {
        self.search_index.get(*self.hits.get(pos)?).cloned()
    }

    pub(super) fn load_search(&mut self, cx: &mut Cx) {
        self.search_task = None;
        let data = self.data.clone();
        let mounts = self.c.mounts.clone();
        let tags = self.c.tags.clone();
        let task = cx.background_spawn(async move { load_index(&data, mounts, tags) });
        self.search_load = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.search_load = None;
                match result {
                    Ok(rows) => {
                        s.search_index = Arc::new(rows);
                        s.hits.clear();
                        s.search_now(cx);
                    }
                    Err(e) => s.error(e),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn search_now(&mut self, cx: &mut Cx) {
        // Dropping the previous task also discards any late results from older queries.
        self.search_task = None;
        let query = self.query.read(cx).value();
        if query.trim().is_empty() || self.search_load.is_some() {
            self.hits.clear();
            cx.notify();
            return;
        }
        let rows = self.search_index.clone();
        let (col, desc) = (self.hit_sort, self.hit_desc);
        let task = cx.background_spawn(async move { matching(&rows, &query, col, desc) });
        self.search_task = Some(cx.spawn(async move |this, cx| {
            let hits = task.await;
            let _ = this.update(cx, |s, cx| {
                s.hits = hits;
                s.search_task = None;
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, FileEntry, Hit, Mount, matching};

    #[test]
    fn plain_terms_ignore_ancestor_names_but_path_is_explicit() {
        let rows = ["Model/other.bin", "src/MODEL.bin", "Model"].map(|path| Hit {
            mount: Arc::new(Mount::default()),
            file: FileEntry {
                path: path.into(),
                is_dir: path == "Model",
                ..Default::default()
            },
            tag: "assets".into(),
        });
        assert_eq!(matching(&rows, "model", 0, false), [2, 1]);
        assert_eq!(matching(&rows, "path:Model/ ext:bin", 0, false), [0]);
        assert_eq!(matching(&rows, "name:mod*.bin tag:assets", 0, false), [1]);
        assert!(matching(&rows, "  ", 0, false).is_empty());
    }
}
